pub(crate) use crate::exchange_core::capture;
use crate::{
    audit,
    exchange_core::*,
    exchange_file,
    infrastructure::{network::NetworkRuntime, portable::Paths},
    local_desktop::LocalSession,
    production::{load_snapshot_by_id_conn, save_snapshot_tx, ProductionDb, ProductionSnapshot},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(feature = "server"))]
use tauri::State;
#[cfg(feature = "server")]
type State<'a, T> = &'a T;

fn rows(c: &Connection, sql: &str, id: i64) -> R<Vec<String>> {
    let mut st = c.prepare(sql).map_err(err)?;
    let items = st.query_map([id], |r| r.get(0)).map_err(err)?;
    items.collect::<Result<Vec<_>, _>>().map_err(err)
}
fn active(c: &Connection, user: &audit::AuditUserSummary) -> R<()> {
    let ok:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM audit_user WHERE id=? AND key_fingerprint=? AND active=1 AND role IN ('admin','reviewer','project_manager'))",params![user.id,user.key_fingerprint],|r|r.get(0)).map_err(err)?;
    if ok {
        Ok(())
    } else {
        Err("Войдите под действующим профилем.".into())
    }
}
fn loaded(c: &Connection, id: i64) -> R<ProductionSnapshot> {
    load_snapshot_by_id_conn(c, id)
        .map_err(err)?
        .ok_or_else(|| "Проект не найден.".into())
}
fn make_packet(
    tx: &Transaction,
    selection: Option<&[i64]>,
    kind: &str,
    user: &audit::AuditUserSummary,
    pin: &str,
) -> R<(Packet, String)> {
    active(tx, user)?;
    let key = audit::exchange_signer(tx, user.id, pin)?;
    let (origin, epoch) = store(tx)?;
    let complete = selection.is_none();
    let all_ids;
    let ids = match selection {
        Some(ids) => ids,
        None => {
            let mut q = tx
                .prepare("SELECT id FROM production_cycle WHERE deleted_at IS NULL ORDER BY id")
                .map_err(err)?;
            all_ids = q
                .query_map([], |r| r.get(0))
                .map_err(err)?
                .collect::<Result<Vec<i64>, _>>()
                .map_err(err)?;
            &all_ids
        }
    };
    if !complete
        && (ids.is_empty()
            || ids.len() > 1000
            || ids.iter().collect::<BTreeSet<_>>().len() != ids.len())
    {
        return Err("Выберите проекты для передачи.".into());
    }
    let mut parts = vec![];
    for &id in ids {
        let current = clean(loaded(tx, id)?);
        let (guid,authority,old_epoch,baseline):(String,Option<String>,Option<String>,Option<String>)=tx.query_row("SELECT guid,authority,generation,baseline FROM exchange_project WHERE project_id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).map_err(err)?;
        let (base, auth, generation) = if kind == "changes" {
            (
                baseline
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(err)?,
                authority,
                old_epoch,
            )
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO exchange_issued VALUES(?,?)",
                params![id, hash(&bytes(&current)?)],
            )
            .map_err(err)?;
            (
                Some(current.clone()),
                Some(origin.clone()),
                Some(epoch.clone()),
            )
        };
        let mut ops = vec![];
        let mut results = vec![];
        if kind == "changes" {
            for s in rows(
                tx,
                "SELECT body FROM exchange_outbox WHERE project_id=? ORDER BY seq",
                id,
            )? {
                ops.push(serde_json::from_str(&s).map_err(err)?);
            }
        }
        if kind == "receipt" {
            let mut st = tx
                .prepare(
                    "SELECT op,state,reason FROM exchange_inbox WHERE project_id=? ORDER BY rowid",
                )
                .map_err(err)?;
            results = st
                .query_map([id], |r| {
                    Ok(Outcome {
                        id: r.get(0)?,
                        state: r.get(1)?,
                        reason: r.get(2)?,
                    })
                })
                .map_err(err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(err)?;
        }
        let mut notes = vec![];
        if kind != "changes" || complete {
            for item in rows(
                tx,
                "SELECT body FROM exchange_note WHERE project_id=? ORDER BY rowid",
                id,
            )? {
                let note: Signed = serde_json::from_str(&item).map_err(err)?;
                notes.push(note);
            }
        }
        if kind == "changes" && complete {
            let pending: BTreeSet<_> = ops.iter().map(|s: &Signed| s.change.id.as_str()).collect();
            notes.retain(|s| !pending.contains(s.change.id.as_str()));
        }
        parts.push(Part {
            notes,
            guid,
            authority: auth,
            epoch: generation,
            base,
            current,
            ops,
            results,
            history: vec![],
        });
    }
    let public_key = pubkey(&key);
    let image = if complete {
        let audit = ProductionDb::verify_stored_audit(tx, None)?;
        if let Some(error) = audit.errors.first() {
            return Err(format!("Не удалось подтвердить исходный журнал: {error}"));
        }
        let image = crate::exchange_database::Image::read(tx)?;
        image.validate_profiles(&public_key, &user.display_name)?;
        Some(image)
    } else {
        None
    };
    let image_hash = image.as_ref().map(|i| i.digest()).transpose()?;
    let p = Packet {
        format: if complete {
            COMPLETE_FORMAT
        } else {
            "production-cycle-exchange-1"
        }
        .into(),
        image,
        image_hash,
        id: uid(),
        kind: kind.into(),
        store: origin,
        epoch,
        exporter: user.display_name.clone(),
        key: public_key,
        parts,
    };
    let sig = sign(&key, &p)?;
    Ok((p, sig))
}
fn validate_route(shared: bool, kind: &str, sending: bool) -> R<()> {
    let allowed = match (shared, sending) {
        (true, true) | (false, false) => {
            matches!(kind, "assignment" | "receipt") || (!sending && kind == "legacy")
        }
        (false, true) => kind == "changes",
        (true, false) => matches!(kind, "changes" | "legacy"),
    };
    if allowed {
        Ok(())
    } else {
        Err("Этот тип передачи предназначен для другого рабочего места. Проверьте сетевой или автономный режим запуска.".into())
    }
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_export(
    pin: String,
    passphrase: String,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
    paths: State<Paths>,
) -> R<String> {
    let session_guard = session.exchange_identity()?;
    let user = session_guard
        .as_ref()
        .ok_or("Войдите под своим профилем.")?;
    #[cfg(feature = "server")]
    if user.role != "admin" || !user.active || user.deleted {
        return Err("Полную базу может скачать только администратор.".into());
    }
    let kind=if network.enabled(){"receipt"}else{"changes"};
    crate::vault::validate_phrase(&passphrase)?;
    let (p, sig) = network.with_write(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        let result = make_packet(&tx, None, kind, user, &pin)?;
        tx.commit().map_err(err)?;
        Ok(result)
    })?;
    let path = paths.exports.join(format!("ProductionCycle-{}.pcdb", p.id));
    std::fs::create_dir_all(&paths.exports).map_err(err)?;
    exchange_file::write(&path, &p, &sig, &passphrase)?;
    Ok(path.display().to_string())
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default, rename="confirmIndependent")]
    confirm_independent: bool,
    guid: String,
    target: i64,
    #[serde(default, rename = "stageLinks")]
    stage_links: BTreeMap<String, Option<String>>,
} // -1 skip, 0 new, positive explicit existing id
fn parse(encoded: &str, pass: &str) -> R<Packet> {
    if encoded.len() > exchange_file::MAX * 4 / 3 + 8 {
        return Err("Слишком большой файл.".into());
    }
    exchange_file::read(&B64.decode(encoded).map_err(err)?, pass)
}
fn target(c: &Connection, p: &Packet, part: &Part) -> R<Option<i64>> {
    if let Some(id) = c
        .query_row(
            "SELECT project_id FROM exchange_mapping WHERE source=? AND remote_id=?",
            params![p.store, part.guid],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?
    {
        return Ok(Some(id));
    }
    if p.kind == "legacy" {
        return Ok(None);
    }
    let guid_match:Option<i64> = c.query_row(
        "SELECT project_id FROM exchange_project WHERE guid=?",
        [&part.guid],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)?;
    if guid_match.is_some() || !p.complete() {return Ok(guid_match);}
    // The first transfer of an older SQLite file can assign fresh project GUIDs.
    // An identical signed event still identifies its project across installations.
    let mut ids=BTreeSet::new();
    let mut find=c.prepare("SELECT project_id FROM audit_event WHERE event_hash=?1 UNION SELECT project_id FROM exchange_history WHERE event_hash=?1").map_err(err)?;
    for proof in &part.history {
        for row in find.query_map([&proof.hash],|r|r.get::<_,i64>(0)).map_err(err)? { ids.insert(row.map_err(err)?); }
    }
    if ids.len()>1 {return Err("Подписанная история относится к нескольким проектам принимающей базы. Приём остановлен.".into());}
    Ok(ids.into_iter().next())
}

fn collision(c:&Connection, part:&Part)->R<bool>{
    let mut q=c.prepare("SELECT name,order_no FROM production_cycle WHERE deleted_at IS NULL").map_err(err)?;
    let rows=q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(err)?;
    let name=part.current.project.name.trim().to_lowercase();
    let order=part.current.project.order_no.trim().to_lowercase();
    for row in rows {let (n,o)=row.map_err(err)?; if n.trim().to_lowercase()==name && o.trim().to_lowercase()==order {return Ok(true);}}
    Ok(false)
}
fn keys(c: &Connection, p: &Packet) -> R<Vec<Value>> {
    let mut all = BTreeMap::new();
    if !p.key.is_empty() {
        all.insert(p.key.clone(), p.exporter.clone());
    }
    for part in &p.parts {
        for signed in part.ops.iter().chain(&part.notes) {
            all.insert(signed.key.clone(), signed.change.author.clone());
        }
    }
    let mut result = vec![];
    for (key, name) in all {
        if !known(c, &key)? {
            result.push(
                json!({"key":key,"name":name,"fingerprint":hash(&B64.decode(&key).map_err(err)?)}),
            );
        }
    }
    Ok(result)
}
// A complete file can contain records from several sources. An ineligible project
// must not block unrelated projects, and must never be restored over a tombstone.
fn skip_reason(
    c: &Connection,
    p: &Packet,
    part: &Part,
    target: Option<i64>,
    home: &str,
    epoch: &str,
) -> R<Option<&'static str>> {
    if let Some(id) = target {
        if crate::production::project_is_deleted(c, id).map_err(err)? {
            return Ok(Some("Связанный проект удалён в принимающей базе."));
        }
    }
    if !p.complete() {
        return Ok(None);
    }
    if p.store == home {
        return Ok(Some(
            "Проект принадлежит этому рабочему месту. Повторное применение не требуется.",
        ));
    }
    if p.kind == "changes" {
        if part.authority.as_deref().is_some_and(|v| v != home) {
            return Ok(Some("Проект был выдан другим сервером."));
        }
        if part.authority.is_some() && part.epoch.as_deref() != Some(epoch) {
            return Ok(Some(
                "Сервер восстановлен. Сначала передайте автономному ПК актуальную базу.",
            ));
        }
    } else if let Some(id) = target {
        let owner: Option<String> = c
            .query_row(
                "SELECT authority FROM exchange_project WHERE project_id=?",
                [id],
                |r| r.get(0),
            )
            .map_err(err)?;
        if owner.as_deref().is_some_and(|v| v != p.store) {
            return Ok(Some("Проект уже связан с другим сервером."));
        }
    }
    Ok(None)
}
fn discover(c: &Connection, p: &Packet) -> R<Value> {
    let mut projects = vec![];
    let (home, epoch) = store(c)?;
    for part in &p.parts {
        let stage_refs: Vec<_> = if p.kind == "legacy" {
            part.current
                .stages
                .iter()
                .map(|s| json!({"uid":s.uid,"seq":s.seq,"title":s.title}))
                .collect()
        } else {
            vec![]
        };
        let destination = target(c, p, part)?;
        let reason = skip_reason(c, p, part, destination, &home, &epoch)?;
        let partial_legacy = if p.kind == "legacy" {
            if let Some(id) = destination {
                let delivered: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM exchange_delivery WHERE packet=? AND guid=?)",
                    params![p.id,part.guid], |r|r.get(0)).map_err(err)?;
                let count: i64 = c.query_row("SELECT COUNT(*) FROM production_stage WHERE cycle_id=?", [id], |r|r.get(0)).map_err(err)?;
                delivered && count < part.current.stages.len() as i64
            } else { false }
        } else { false };
        projects.push(json!({"collision":p.complete() && destination.is_none() && collision(c,part)?,"partialLegacy":partial_legacy,"removed":reason.is_some(),"skipReason":reason,"stageRefs":stage_refs,"guid":part.guid,"name":part.current.project.name,"order":part.current.project.order_no,"stages":part.current.stages.len(),"target":destination}));
    }
    Ok(
        json!({"projects":projects,"complete":p.complete(),"profiles":p.image.as_ref().map(|i|i.profile_count()),"isAdmin":false,"kind":p.kind,"sender":p.exporter,"keys":keys(c,p)?,"legacy":p.kind=="legacy"}),
    )
}
fn existing(c: &Connection, id: &str) -> R<Option<(String, String, String)>> {
    c.query_row(
        "SELECT digest,state,reason FROM exchange_inbox WHERE op=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(err)
}
fn classify(
    tx: &Transaction,
    project: i64,
    snap: &mut ProductionSnapshot,
    signed: &Signed,
    uncertain: bool,
    blocked: &mut BTreeSet<(Option<String>, String)>,
) -> R<Value> {
    let op = &signed.change;
    let dig = hash(&bytes(signed)?);
    let field_key = (op.stage.clone(), op.field.clone());
    if let Some((prior, state, reason)) = existing(tx, &op.id)? {
        if prior != dig {
            return Err(
                "Код ранее полученной операции имеет другое содержимое. Приём остановлен.".into(),
            );
        }
        if state == "needs_review" {
            blocked.insert(field_key);
        }
        return Ok(
            json!({"id":op.id,"field":op.field,"stage":op.stage,"state":state,"reason":reason,"repeat":true}),
        );
    }
    let server = field(snap, op)?;
    let (state, reason) = if op.field == "$note" {
        add_note(tx, project, snap, signed)?
    } else if blocked.contains(&field_key) {
        (
            "needs_review",
            "Предыдущая правка этого поля ожидает решения.".into(),
        )
    } else if uncertain && server != op.after {
        (
            "needs_review",
            "Исходная версия не подтверждена. Проверьте предложение.".into(),
        )
    } else {
        apply(snap, op, false)?
    };
    if state == "needs_review" {
        blocked.insert(field_key);
    }
    tx.execute(
        "INSERT INTO exchange_inbox(op,digest,project_id,body,state,reason) VALUES(?,?,?,?,?,?)",
        params![
            op.id,
            dig,
            project,
            serde_json::to_string(signed).map_err(err)?,
            state,
            reason
        ],
    )
    .map_err(err)?;
    Ok(
        json!({"id":op.id,"field":op.field,"stage":op.stage,"author":op.author,"before":op.before,"server":server,"incoming":op.after,"state":state,"reason":reason,"repeat":false}),
    )
}
/// An unsigned old database has no shared stage namespace, even if local codes look alike.
fn map_legacy_stages(
    selection: &Choice,
    packet: &Packet,
    part: &Part,
    existing: &ProductionSnapshot,
) -> R<ProductionSnapshot> {
    if selection.stage_links.len() != part.current.stages.len() {
        return Err("Укажите назначение каждого этапа старой базы.".into());
    }
    let targets: BTreeSet<_> = existing.stages.iter().map(|s| s.uid.as_str()).collect();
    let mut chosen = BTreeSet::new();
    let mut linked = BTreeMap::new();
    for s in &part.current.stages {
        let decision = selection
            .stage_links
            .get(&s.uid)
            .ok_or("Укажите соответствие для каждого этапа.")?;
        let uid = match decision {
            Some(uid) if targets.contains(uid.as_str()) => uid.clone(),
            Some(_) => return Err("Связанный этап изменился. Обновите список.".into()),
            None => {
                let uid = format!(
                    "legacy-{}",
                    hash(&bytes(&json!([
                        packet.id,
                        part.guid,
                        selection.target,
                        s.uid
                    ]))?)
                );
                if targets.contains(uid.as_str()) {
                    return Err("Этап уже создан. Выберите его в списке.".into());
                }
                uid
            }
        };
        if !chosen.insert(uid.clone()) {
            return Err("Два разных этапа нельзя связать с одним этапом проекта.".into());
        }
        linked.insert(s.uid.clone(), uid);
    }
    let mut snapshot = part.current.clone();
    for stage in &mut snapshot.stages {
        stage.uid = linked.get(&stage.uid).ok_or("Неизвестный этап.")?.clone();
        if let Some(parent) = &stage.parent_uid {
            stage.parent_uid = Some(
                linked
                    .get(parent)
                    .ok_or("Неизвестный вышестоящий этап.")?
                    .clone(),
            )
        }
    }
    Ok(snapshot)
}
/// Earlier releases split an accepted desktop snapshot into individual proposals.
/// Only finish creates still pending for the original independent project and file.
fn repair_legacy_delivery(tx:&Transaction, part:&Part, id:i64, replay:&mut Value, user:&audit::AuditUserSummary, signature:Option<(&str,&str)>) -> R<()> {
    if !replay["priorRevision"].is_null() || replay["stageLinks"].as_object().is_some_and(|links|!links.is_empty()) { return Ok(()); }
    let before=loaded(tx,id)?;
    let mut after=before.clone();
    let source:BTreeMap<_,_>=part.current.stages.iter().map(|s|(s.uid.as_str(),s)).collect();
    let mut repaired=Vec::new();
    let Some(rows)=replay["rows"].as_array_mut() else { return Ok(()) };
    for row in rows {
        if row["state"]!="needs_review" || row["field"]!="$create" { continue; }
        let Some(op)=row["id"].as_str() else {continue};
        let Some(uid)=row["stage"].as_str() else {continue};
        let Some(stage)=source.get(uid) else {continue};
        if after.stages.iter().any(|s|s.uid==uid) {continue;}
        let mut incoming=(*stage).clone();
        // Preserve register numbers that employees already use on this installation.
        if after.stages.iter().any(|s|s.seq==incoming.seq) {
            incoming.seq=after.next_seq.max(part.current.next_seq);
        }
        after.next_seq=after.next_seq.max(incoming.seq+1);
        after.stages.push(incoming);
        repaired.push(op.to_owned());
        row["state"]=json!("applied");
        row["reason"]=json!("Восстановлен пропущенный этап из исходного снимка.");
        row["repeat"]=json!(false);
    }
    if repaired.is_empty(){ return Ok(()); }
    // Validate the complete tree so a child can precede its parent in the report.
    check(&after)?;
    save_snapshot_tx(tx,&after).map_err(err)?;
    for op in &repaired {
        tx.execute("UPDATE exchange_inbox SET state='applied',reason='Восстановлен из исходного снимка' WHERE op=? AND project_id=? AND state='needs_review'",params![op,id]).map_err(err)?;
    }
    if let Some((pin,comment))=signature {
        audit::record_exchange(tx,user.id,pin,id,comment,Some(&before),&after)?;
    }
    replay["changed"]=json!(true);
    replay["repairRevision"]=json!(before.base_revision);
    replay["recoveredStages"]=json!(repaired.len());
    Ok(())
}
fn transfer(
    tx: &Transaction,
    p: &Packet,
    choices: &[Choice],
    user: &audit::AuditUserSummary,
    signature: Option<(&str, &str)>,
) -> R<Value> {
    active(tx, user)?;
    let (home, epoch) = store(tx)?;
    let packet_hash = hash(&bytes(p)?);
    if let Some(d) = tx
        .query_row(
            "SELECT digest FROM exchange_files WHERE id=?",
            [&p.id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(err)?
    {
        if d != packet_hash {
            return Err("Подменён файл с прежним кодом.".into());
        }
    }
    if (!p.complete() && (choices.is_empty() || choices.iter().all(|x| x.target < 0)))
        || choices
            .iter()
            .map(|v| &v.guid)
            .collect::<BTreeSet<_>>()
            .len()
            != choices.len()
    {
        return Err("Выберите хотя бы один проект и его назначение.".into());
    }
    if p.complete(){
        if choices.len()!=p.parts.len(){return Err("Состав файла изменился. Повторите предпросмотр.".into())}
        for part in &p.parts {
            let matched=target(tx,p,part)?;
            let expected=if skip_reason(tx,p,part,matched,&home,&epoch)?.is_some(){-1}else{matched.unwrap_or(0)};
            let duplicate = expected==0 && collision(tx,part)?;
            if !choices.iter().any(|v|v.guid==part.guid && v.stage_links.is_empty() && if duplicate {
                v.target == -1 || v.target==0 && v.confirm_independent
            }else{v.target==expected && !v.confirm_independent}){
                return Err("Сопоставление проектов изменилось. Повторите предпросмотр.".into());
            }
        }
    }
    let mut touched = BTreeSet::new();
    let mut projects = vec![];
    for selection in choices.iter().filter(|c| c.target >= 0) {
        let part = p
            .parts
            .iter()
            .find(|x| x.guid == selection.guid)
            .ok_or("Неизвестный проект в выборе.")?;
        let matched = target(tx, p, part)?;
        if let Some(id) = matched {
            if crate::production::project_is_deleted(tx,id).map_err(err)?{
                return Err("Этот проект удалён в принимающей базе. Пропустите его при импорте.".into());
            }
            if id != selection.target {
                return Err("Связь проекта изменилась. Повторите предпросмотр.".into());
            }
        }
        if let Some(report) = tx
            .query_row(
                "SELECT report FROM exchange_delivery WHERE packet=? AND guid=?",
                params![p.id, part.guid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(err)?
        {
            let mut replay: Value = serde_json::from_str(&report).map_err(err)?;
            replay["changed"] = Value::Bool(false);
            replay["historyAdded"]=json!(0);
            if let Some(rows) = replay["rows"].as_array_mut() {
                for row in rows {
                    row["repeat"] = Value::Bool(true);
                    if let Some(id) = row["id"].as_str() {
                        if let Some((_, state, reason)) = existing(tx, id)? {
                            row["state"] = json!(state);
                            row["reason"] = json!(reason);
                        }
                    }
                }
            }
            if p.kind=="legacy" {
                repair_legacy_delivery(tx,part,selection.target,&mut replay,user,signature)?;
            }
            projects.push(replay);
            continue;
        }
        let is_new = selection.target == 0;
        if !is_new && !touched.insert(selection.target) {
            return Err("Две карточки нельзя записать в один проект за один приём.".into());
        }
        if p.kind == "changes" && part.authority.as_ref().is_some_and(|v| v != &home) {
            return Err("Проект выдан другой общей базой.".into());
        }
        if p.kind == "changes" && part.authority.is_some() && part.epoch.as_deref() != Some(&epoch)
        {
            return Err("Общая база была восстановлена. Требуется повторная выдача.".into());
        }
        let old = if is_new {
            None
        } else {
            Some(loaded(tx, selection.target)?)
        };
        let mut snap = old.clone().unwrap_or_else(|| empty(&part.current));
        let mut report = vec![];
        let id = if is_new {
            // An assignment is an explicitly accepted, signed reference snapshot. Keep its original statuses.
            if p.complete() || matches!(p.kind.as_str(), "assignment" | "receipt" | "legacy") {
                snap = clean(part.current.clone());
            }
            let n = save_snapshot_tx(tx, &snap).map_err(err)?;
            if p.kind != "legacy" {
                tx.execute(
                    "UPDATE exchange_project SET guid=? WHERE project_id=?",
                    params![part.guid, n],
                )
                .map_err(err)?;
            }
            snap = loaded(tx, n)?;
            n
        } else {
            selection.target
        };
        let (bound, bound_epoch, baseline): (Option<String>, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT authority,generation,baseline FROM exchange_project WHERE project_id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(err)?;
        let is_reply = p.kind == "receipt" || p.kind == "assignment";
        if is_reply && bound.as_ref().is_some_and(|v| v != &p.store) {
            return Err("Ответ создан другой общей базой.".into());
        }
        let new_generation=bound_epoch.as_ref().is_some_and(|v|v!=&p.epoch);
        if p.kind == "receipt" && new_generation && !p.complete() {
            return Err("Поколение базы изменилось. Получите новую выдачу.".into());
        }
        let verified_base = if let Some(b) = &part.base {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM exchange_issued WHERE project_id=? AND digest=?)",
                params![id, hash(&bytes(b)?)],
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?
        } else {
            false
        };
        let mut blocked = BTreeSet::new();
        if is_reply {
            if !is_new {
                let base: Option<ProductionSnapshot> = baseline
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(err)?;
                let from = base.as_ref().or(old.as_ref());
                let proposals = synthetic(
                    part,
                    from,
                    &part.current,
                    &format!("{}-{}", p.store, p.epoch),
                )?;
                for s in proposals {
                    report.push(classify(
                        tx,
                        id,
                        &mut snap,
                        &s,
                        base.is_none(),
                        &mut blocked,
                    )?);
                }
            }
            if p.kind == "receipt" && !new_generation {
                for result in &part.results {
                    // Open disputes stay in the sending outbox until a final decision arrives.
                    if ["applied", "already_accounted", "rejected"].contains(&result.state.as_str())
                    {
                        tx.execute(
                            "DELETE FROM exchange_outbox WHERE project_id=? AND op=?",
                            params![id, result.id],
                        )
                        .map_err(err)?;
                    }
                }
            }
            tx.execute("UPDATE exchange_project SET authority=?,generation=?,baseline=? WHERE project_id=?",params![p.store,p.epoch,serde_json::to_string(&part.current).map_err(err)?,id]).map_err(err)?;
        } else {
            // Snapshot-only legacy records have no trustworthy base. Exact repeats are mapped by file digest.
            let mut proposals = part.ops.clone();
            if p.kind == "legacy" || proposals.is_empty() && part.base.is_none() {
                let source = if p.kind == "legacy" {
                    format!("old-to-{id}-{}", part.guid)
                } else {
                    p.store.clone()
                };
                let remapped;
                let current = if let Some(existing) = old.as_ref().filter(|_| p.kind == "legacy") {
                    remapped = map_legacy_stages(selection, p, part, existing)?;
                    &remapped
                } else {
                    &part.current
                };
                if p.kind == "legacy" && is_new {
                    report.push(json!({"state":"applied","field":"$create","reason":format!("Полный снимок: {} этапов",current.stages.len())}));
                } else {
                    proposals = synthetic(part, old.as_ref(), current, &source)?;
                }
                if p.kind == "legacy" {
                    proposals.retain(|s| s.change.field != "$delete");
                }
            }
            if p.kind == "changes" && is_new && !part.ops.is_empty() && part.base.is_none() {
                let covered: BTreeSet<_> = proposals
                    .iter()
                    .filter(|s| s.change.field == "$create")
                    .filter_map(|s| s.change.stage.clone())
                    .collect();
                // Old native projects may have stages created before the operation journal existed.
                let mut initial: Vec<_> = synthetic(part, None, &part.current, &p.store)?
                    .into_iter()
                    .filter(|s| {
                        s.change
                            .stage
                            .as_ref()
                            .is_some_and(|id| !covered.contains(id))
                    })
                    .collect();
                initial.append(&mut proposals);
                proposals = initial;
            }
            for s in proposals {
                if is_new && p.complete() && !s.key.is_empty() && s.change.field!="$note"{
                    let reason="Перенесено в составе исходного состояния проекта.";
                    tx.execute("INSERT INTO exchange_inbox(op,digest,project_id,body,state,reason) VALUES(?,?,?,?, 'already_accounted',?)",
                        params![s.change.id,hash(&bytes(&s)?),id,serde_json::to_string(&s).map_err(err)?,reason]).map_err(err)?;
                    report.push(json!({"id":s.change.id,"field":s.change.field,"stage":s.change.stage,"state":"already_accounted","reason":reason,"repeat":false}));
                    continue
                }
                let uncertain = !is_new
                    && (!verified_base && (matched.is_none() || part.base.is_some())
                        || p.kind == "legacy");
                report.push(classify(tx, id, &mut snap, &s, uncertain, &mut blocked)?);
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO exchange_mapping VALUES(?,?,?)",
            params![p.store, part.guid, id],
        )
        .map_err(err)?;
        for note in &part.notes {
            if (!is_reply && !p.complete()) || note.change.field != "$note" {
                return Err("Некорректная коллекция примечаний.".into());
            }
            report.push(classify(tx, id, &mut snap, note, false, &mut blocked)?);
        }
        let changed = old.as_ref().map(|r| bytes(&clean(r.clone()))).transpose()?
            != Some(bytes(&clean(snap.clone()))?);
        let received_events=audit::transfer_history::import(tx,id,&part.history)?;
        let fresh = is_new || received_events>0 || report.iter().any(|x| x["repeat"] == false);
        if changed {
            check(&snap)?;
            save_snapshot_tx(tx, &snap).map_err(err)?;
        }
        if let Some((pin, comment)) = signature {
            if changed || fresh {
                let current = loaded(tx, id)?;
                audit::record_exchange(
                    tx,
                    user.id,
                    pin,
                    id,
                    &format!("Обмен • {} • {}", p.id, comment),
                    old.as_ref(),
                    &current,
                )?;
            }
        }
        let result = json!({"historyAdded":received_events,"stageLinks":selection.stage_links,"project":part.current.project.name,"target":id,"guid":part.guid,"priorRevision":old.as_ref().and_then(|s|s.base_revision.clone()),"changed":changed,"rows":report,"receipt":part.results});
        tx.execute(
            "INSERT INTO exchange_delivery VALUES(?,?,?,?)",
            params![
                p.id,
                part.guid,
                id,
                serde_json::to_string(&result).map_err(err)?
            ],
        )
        .map_err(err)?;
        projects.push(result);
    }
    tx.execute(
        "INSERT OR IGNORE INTO exchange_files VALUES(?,?)",
        params![p.id, packet_hash],
    )
    .map_err(err)?;
    Ok(json!({"projects":projects,"packet":p.id}))
}
fn profile_plan(
    c: &Transaction,
    p: &Packet,
    u: &audit::AuditUserSummary,
    requested: bool,
    pin: Option<&str>,
) -> R<Value> {
    if !requested {
        return Ok(json!([]));
    }
    let admin:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM audit_user WHERE id=? AND public_key!='' AND active=1 AND deleted_at IS NULL AND role='admin' AND key_fingerprint=?)",params![u.id,u.key_fingerprint],|r|r.get(0)).map_err(err)?;
    if !admin {
        return Err("Добавлять профили при импорте может только вошедший администратор.".into());
    }
    let image = p
        .image
        .as_ref()
        .ok_or("В этом файле нет полных профилей.")?;
    Ok(json!(image.add_missing_profiles(c,u.id,pin)?))
}

#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_preview(
    data: String,
    passphrase: String,
    choices: Option<Vec<Choice>>,
    add_profiles: Option<bool>,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<Value> {
    let session_guard = session.exchange_identity()?;
    let u = session_guard
        .as_ref()
        .ok_or("Войдите под своим профилем.")?;
    let p = parse(&data, &passphrase)?;
    if !p.complete(){validate_route(network.enabled(), &p.kind, false)?;}
    network.with_read(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        active(&c, &u)?;
        let mut v = discover(&c, &p)?;
        v["isAdmin"]=json!(u.role=="admin");
        if let Some(choices) = choices {
            let tx = c.transaction().map_err(err)?;
            let mut plan = transfer(&tx, &p, &choices, &u, None)?;
            plan["newProfiles"]=profile_plan(&tx,&p,u,add_profiles.unwrap_or(false),None)?;
            let token = hash(&bytes(&json!([
                &plan,
                &choices,
                &u.key_fingerprint,
                &v["keys"]
            ]))?);
            v["plan"] = plan;
            v["token"] = json!(token);
            tx.rollback().map_err(err)?;
        }
        Ok(v)
    })
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_commit(
    data: String,
    passphrase: String,
    choices: Vec<Choice>,
    add_profiles: Option<bool>,
    token: String,
    trust: bool,
    pin: String,
    comment: String,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<Value> {
    let session_guard = session.exchange_identity()?;
    let u = session_guard
        .as_ref()
        .ok_or("Войдите под своим профилем.")?;
    let p = parse(&data, &passphrase)?;
    if !p.complete(){validate_route(network.enabled(), &p.kind, false)?;}
    if comment.trim().is_empty() {
        return Err("Введите комментарий к подписанному приёму.".into());
    }
    network.with_write(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        active(&tx, &u)?;
        audit::exchange_signer(&tx, u.id, &pin)?;
        let unknown = keys(&tx, &p)?;
        if (!unknown.is_empty() || p.kind == "legacy") && !trust {
            return Err("Подтвердите сверку источника перед приёмом.".into());
        }
        let mut result = transfer(&tx, &p, &choices, &u, Some((&pin, &comment)))?;
        result["newProfiles"]=profile_plan(&tx,&p,u,add_profiles.unwrap_or(false),Some(&pin))?;
        if token
            != hash(&bytes(&json!([
                &result,
                &choices,
                &u.key_fingerprint,
                &unknown
            ]))?)
        {
            return Err("Проект или полномочия изменились. Повторите предпросмотр.".into());
        }
        for k in unknown {
            tx.execute(
                "INSERT OR IGNORE INTO exchange_keys VALUES(?,?)",
                params![k["key"].as_str(), k["name"].as_str()],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        drop(c);
        let mut result = result;
        if let Err(e) = db.backup_after_change("exchange") {
            result["backupWarning"] = json!(e);
        }
        Ok(result)
    })
}
fn empty_destination(c: &Connection) -> R<()> {
    let occupied: bool = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM audit_user) OR EXISTS(SELECT 1 FROM production_cycle)",
            [],
            |r| r.get(0),
        )
        .map_err(err)?;
    if occupied {
        return Err("Здесь уже есть профили или проекты. Используйте обычный импорт базы.".into());
    }
    Ok(())
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_bootstrap_preview(
    data: String,
    passphrase: String,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
    db: State<ProductionDb>,
) -> R<Value> {
    let identity = session.exchange_identity()?;
    if identity.is_some() || !session.is_bootstrapping() {
        return Err("Перенос рабочего места доступен только при первом запуске.".into());
    }
    network.with_read(&db, || {
        let c = db.conn.lock().map_err(err)?;
        empty_destination(&c)
    })?;
    let p = parse(&data, &passphrase)?;
    let image = p
        .image
        .as_ref()
        .ok_or("Для первого запуска нужен файл, созданный кнопкой «Скачать базу».")?;
    let desktop = p.kind == "legacy";
    let fingerprint = if desktop { p.id.clone() } else { hash(&B64.decode(&p.key).map_err(err)?) };
    Ok(json!({"token":hash(&bytes(&p)?),"sender":p.exporter,"desktop":desktop,"fingerprint":fingerprint,"admins":image.admins()?,"profiles":image.profile_count(),"projects":image.project_count(),"stages":image.stage_count(),"completedStages":p.parts.iter().flat_map(|part|part.current.stages.iter()).filter(|s|s.status==crate::production::StageStatus::Done).count(),"events":image.event_count()}))
}
fn seed(tx: &Transaction, p: &Packet, shared: bool, admin_id: i64, pin: &str) -> R<()> {
    empty_destination(tx)?;
    let image = p.image.as_ref().ok_or("В файле нет полной базы.")?;
    image.install(tx)?;
    audit::authenticate_admin(tx, admin_id, pin)?;
    if p.kind=="legacy" {
        for part in &p.parts {
            let id:i64=part.guid.strip_prefix("legacy-").ok_or("Неизвестный код проекта.")?.parse().map_err(err)?;
            let report=json!({"project":part.current.project.name,"target":id,"guid":part.guid,"changed":false,"rows":[],"receipt":[]});
            tx.execute("INSERT OR IGNORE INTO exchange_mapping VALUES(?,?,?)",params![p.store,part.guid,id]).map_err(err)?;
            tx.execute("INSERT OR IGNORE INTO exchange_delivery VALUES(?,?,?,?)",params![p.id,part.guid,id,report.to_string()]).map_err(err)?;
        }
    }
    crate::exchange_database::Image::bind_workstation(tx, p, shared)?;
    image.verify_stage_copy(tx)
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_bootstrap_commit(
    data: String,
    passphrase: String,
    token: String,
    trust: bool,
    admin_id: i64,
    pin: String,
    db: State<ProductionDb>,
    network: State<NetworkRuntime>,
    session: State<LocalSession>,
) -> R<()> {
    let identity = session.exchange_identity()?;
    if identity.is_some() || !session.is_bootstrapping() {
        return Err("Первичная настройка уже завершена.".into());
    }
    let p = parse(&data, &passphrase)?;
    if !trust || token != hash(&bytes(&p)?) {
        return Err("Проверьте источник выбранного файла повторно.".into());
    }
    network.with_write(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        let tx = c
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(err)?;
        seed(&tx, &p, network.enabled(), admin_id, &pin)?;
        tx.commit().map_err(err)
    })
}
pub(crate) fn add_note(
    tx: &Transaction,
    id: i64,
    snap: &ProductionSnapshot,
    signed: &Signed,
) -> R<(&'static str, String)> {
    let stage = signed
        .change
        .stage
        .as_ref()
        .ok_or("Не указан этап примечания.")?;
    let body = signed
        .change
        .after
        .as_str()
        .ok_or("Не указан текст примечания.")?;
    if body.trim().is_empty() || body.len() > 16000 {
        return Err("Примечание пустое или слишком длинное.".into());
    }
    if !snap.stages.iter().any(|s| &s.uid == stage) {
        return Ok(("needs_review", "Этап примечания отсутствует.".into()));
    }
    let payload = serde_json::to_string(signed).map_err(err)?;
    if let Some(existing) = tx
        .query_row(
            "SELECT body FROM exchange_note WHERE op=?",
            [&signed.change.id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(err)?
    {
        if existing != payload {
            return Err("Код примечания использован для другого содержимого.".into());
        }
        return Ok(("already_accounted", "Примечание уже есть.".into()));
    }
    tx.execute(
        "INSERT INTO exchange_note VALUES(?,?,?,?)",
        params![signed.change.id, id, stage, payload],
    )
    .map_err(err)?;
    Ok(("applied", "Примечание добавлено отдельной записью.".into()))
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_notes(
    project: i64,
    stage: String,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<Vec<Change>> {
    let guard = session.exchange_identity()?;
    let user = guard.as_ref().ok_or("Войдите под своим профилем.")?;
    network.with_read(&db, || {
        let c = db.conn.lock().map_err(err)?;
        active(&c, user)?;
        let mut s = c
            .prepare("SELECT body FROM exchange_note WHERE project_id=? AND stage=? ORDER BY rowid")
            .map_err(err)?;
        let it = s
            .query_map(params![project, stage], |r| r.get::<_, String>(0))
            .map_err(err)?;
        it.map(|v| {
            Ok(serde_json::from_str::<Signed>(&v.map_err(err)?)
                .map_err(err)?
                .change)
        })
        .collect()
    })
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_add_note(
    project: i64,
    stage: String,
    text: String,
    pin: String,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<()> {
    let guard = session.exchange_identity()?;
    let user = guard.as_ref().ok_or("Войдите под своим профилем.")?;
    network.with_write(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        active(&tx, user)?;
        let key = audit::exchange_signer(&tx, user.id, &pin)?;
        let snap = loaded(&tx, project)?;
        let guid = tx
            .query_row(
                "SELECT guid FROM exchange_project WHERE project_id=?",
                [project],
                |r| r.get::<_, String>(0),
            )
            .map_err(err)?;
        let op = Change {
            id: uid(),
            project: guid,
            stage: Some(stage),
            field: "$note".into(),
            before: Value::Null,
            after: json!(text.trim()),
            author: user.display_name.clone(),
            at: chrono::Utc::now().to_rfc3339(),
        };
        let signed = Signed {
            key: pubkey(&key),
            signature: sign(&key, &op)?,
            change: op,
        };
        let (state, msg) = add_note(&tx, project, &snap, &signed)?;
        if state != "applied" {
            return Err(msg);
        }
        tx.execute(
            "INSERT INTO exchange_outbox(project_id,op,body) VALUES(?,?,?)",
            params![
                project,
                signed.change.id,
                serde_json::to_string(&signed).map_err(err)?
            ],
        )
        .map_err(err)?;
        audit::record_exchange(
            &tx,
            user.id,
            &pin,
            project,
            &format!("Добавлено примечание {}", signed.change.id),
            Some(&snap),
            &snap,
        )?;
        tx.commit().map_err(err)?;
        Ok(())
    })
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_reviews(
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<Vec<Value>> {
    let session_guard = session.exchange_identity()?;
    let u = session_guard
        .as_ref()
        .ok_or("Войдите под своим профилем.")?;
    network.with_read(&db,||{let c=db.conn.lock().map_err(err)?;active(&c,&u)?;
        let mut st=c.prepare("SELECT i.project_id,i.body,i.reason FROM exchange_inbox i JOIN production_cycle p ON p.id=i.project_id WHERE i.state='needs_review' AND p.deleted_at IS NULL ORDER BY i.rowid").map_err(err)?;
        let mut out=vec![];let rows=st.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(err)?;
        for row in rows{let(id,body,reason)=row.map_err(err)?;let s:Signed=serde_json::from_str(&body).map_err(err)?;let snapshot=loaded(&c,id)?;
            out.push(json!({"project":snapshot.project.name,"stage":s.change.stage,"op":s.change,"server":field(&snapshot,&s.change)?,"revision":snapshot.base_revision,"reason":reason}));}Ok(out)})
}
#[cfg_attr(not(feature = "server"), tauri::command)]
pub fn exchange_resolve(
    op: String,
    revision: String,
    accept: bool,
    pin: String,
    comment: String,
    db: State<ProductionDb>,
    session: State<LocalSession>,
    network: State<NetworkRuntime>,
) -> R<()> {
    let session_guard = session.exchange_identity()?;
    let u = session_guard
        .as_ref()
        .ok_or("Войдите под своим профилем.")?;
    if comment.trim().is_empty() {
        return Err("Введите основание решения.".into());
    }
    network.with_write(&db, || {
        let mut c = db.conn.lock().map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        active(&tx, &u)?;
        let (id, body): (i64, String) = tx
            .query_row(
                "SELECT project_id,body FROM exchange_inbox WHERE op=? AND state='needs_review'",
                [&op],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| "Решение уже принято или запись не найдена.")?;
        let old = loaded(&tx, id)?;
        if old.base_revision.as_deref() != Some(&revision) {
            return Err("Проект изменился. Обновите список решений.".into());
        }
        let signed: Signed = serde_json::from_str(&body).map_err(err)?;
        if !signed.key.is_empty() {
            known(&tx, &signed.key)?;
        }
        let mut next = old.clone();
        let status = if accept {
            let (state, reason) = if signed.change.field == "$note" {
                add_note(&tx, id, &next, &signed)?
            } else {
                apply(&mut next, &signed.change, true)?
            };
            if state == "needs_review" {
                return Err(reason);
            }
            state
        } else {
            "rejected"
        };
        if status == "applied" {
            save_snapshot_tx(&tx, &next).map_err(err)?;
        }
        let current = loaded(&tx, id)?;
        audit::record_exchange(
            &tx,
            u.id,
            &pin,
            id,
            &format!("Согласование {} • {}", op, comment),
            Some(&old),
            &current,
        )?;
        tx.execute(
            "UPDATE exchange_inbox SET state=?,reason=? WHERE op=?",
            params![status, comment, op],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(())
    })
}

#[cfg(test)]
mod exchange_tests {
    use super::*;
    use crate::audit::CreateAuditUserInput;
    const PIN: &str = "837492";
    fn operator(
        db: &ProductionDb,
        name: &str,
        role: &str,
        admin: Option<i64>,
    ) -> audit::AuditUserSummary {
        db.create_audit_user(CreateAuditUserInput {
            enterprise: String::new(), display_name: name.into(),
            pin: PIN.into(),
            role: Some(role.into()),
            is_admin: admin.is_none(),
            admin_user_id: admin,
            admin_pin: admin.map(|_| PIN.into()),
        })
        .unwrap()
    }
    fn sample() -> ProductionSnapshot {
        serde_json::from_value(json!({"project":{"name":"Образец","orderNo":"001","initiator":"Цех","executor":"Сборка","enterprise":"Площадка","start":"2026-12-01","deadline":"2026-12-31"},"stages":[{"uid":"S1","seq":1,"sort":1,"parentUid":null,"title":"Контроль","executor":"Цех","addressees":"ОТК","start":"2026-12-01","deadline":"2026-12-15","status":"new","comment":""}],"nextSeq":2})).unwrap()
    }
    #[test]
    #[ignore = "writes synthetic input for browser acceptance"]
    fn generate_browser_transfer_fixture() {
        let dir = std::path::PathBuf::from(std::env::var("CYCLE_QA_FIXTURES").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        let db = ProductionDb::memory().unwrap();
        let admin = operator(&db, "Администратор стенда", "admin", None);
        let reviewer = operator(&db, "Проверяющий стенда", "reviewer", Some(admin.id));
        for (number, count) in [51usize, 34, 15].into_iter().enumerate() {
            let mut snapshot = sample();
            snapshot.project.name = format!("Стенд {}", number + 1);
            snapshot.project.order_no = "167".into();
            let template = snapshot.stages.remove(0);
            for seq in 1..=count {
                let mut stage = template.clone();
                stage.uid = format!("S{seq}");
                stage.seq = seq as _;
                stage.sort = seq as _;
                stage.parent_uid = (seq > 1).then(||"S1".to_owned());
                stage.title = if number==0 && seq==count {"Контрольная операция с длинным наименованием для проверки печати документа на нескольких страницах EDGE-LAST-51".into()}else{format!("Операция {seq}")};
                snapshot.stages.push(stage);
            }
            snapshot.next_seq = (count + 1) as _;
            db.save_signed_snapshot(&snapshot, reviewer.id, PIN, "Исходный проект стенда", None).unwrap();
        }
        let mut output = Connection::open(dir.join("desktop.db")).unwrap();
        crate::vault::copy(&db.conn.lock().unwrap(), &mut output).unwrap();
        let mut newer=db.load_snapshot_by_id(1).unwrap().unwrap();
        let mut child=newer.stages[0].clone();
        child.uid="QA-SYNC-CHILD".into();child.seq=newer.next_seq;child.sort=newer.next_seq;
        child.parent_uid=Some("S1".into());child.title="Дополнительная проверка".into();
        newer.next_seq+=1;newer.stages.push(child);
        newer.stages[0].status=crate::production::StageStatus::Work;newer.stages[0].deadline="2026-12-24".into();
        for stage in &mut newer.stages {
            if matches!(stage.uid.as_str(),"S2"|"S3"|"QA-SYNC-CHILD") {
                stage.status=crate::production::StageStatus::Done;
            }
        }
        let evidence=serde_json::from_value(json!({"documentType":"Акт приёмки","documentReference":"№ QA-703",
            "comment":"Приняты три операции","stageUids":["S2","S3","QA-SYNC-CHILD"]})).unwrap();
        db.save_signed_snapshot(&newer,admin.id,PIN,"Обновление тестового снимка",Some(evidence)).unwrap();
        let mut out=Connection::open(dir.join("newer.db")).unwrap();
        crate::vault::copy(&db.conn.lock().unwrap(), &mut out).unwrap();
        std::fs::write(dir.join("fingerprint.txt"),reviewer.key_fingerprint).unwrap();
        let old = crate::vault::keyed(&dir.join("prior.db"),rusqlite::OpenFlags::default(),Some("Previous fixture 837492")).unwrap();
        crate::production::initialize_schema(&old).unwrap();
    }
    #[cfg(feature="server")]
    #[test]
    fn completed_child_roundtrip_db_and_pcdb_into_existing_server() {
        use crate::production::StageStatus;
        let db=ProductionDb::memory().unwrap();
        let admin=operator(&db,"Администратор","admin",None);
        let mut original=sample();
        let mut child=original.stages[0].clone();
        child.uid="child".into(); child.seq=2; child.sort=2;
        child.parent_uid=Some("S1".into()); child.title="Зависимый этап".into();
        original.stages.push(child); original.next_seq=3;
        db.save_signed_snapshot(&original,admin.id,PIN,"Создание проекта",None).unwrap();
        let initial={
            let mut c=db.conn.lock().unwrap();
            c.execute_batch("UPDATE production_cycle SET updated_at='2026-01-02T00:00:00Z';
                UPDATE production_stage SET created_at='2026-01-01T00:00:00Z',updated_at='2026-01-02T00:00:00Z'").unwrap();
            let raw=c.serialize(rusqlite::MAIN_DB).unwrap().to_vec();
            exchange_file::read(&raw,"").unwrap()
        };
        let mut snapshot=db.load_snapshot_by_id(1).unwrap().unwrap();
        snapshot.stages[1].status=StageStatus::Done;
        let evidence=serde_json::from_value(json!({"documentType":"Акт приёмки","documentReference":"№ 703",
            "comment":"Приёмка","stageUids":["child"]})).unwrap();
        db.save_signed_snapshot(&snapshot,admin.id,PIN,"Завершение",Some(evidence)).unwrap();
        let (raw,packet,sig)={
            let mut c=db.conn.lock().unwrap();
            let stamps: (String,String)=c.query_row("SELECT created_at, updated_at FROM production_stage WHERE uid='S1'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert_eq!(stamps,("2026-01-01T00:00:00Z".to_string(),"2026-01-02T00:00:00Z".to_string()));
            let raw=c.serialize(rusqlite::MAIN_DB).unwrap().to_vec();
            let tx=c.transaction().unwrap();
            let (packet,sig)=make_packet(&tx,None,"receipt",&admin,PIN).unwrap();
            tx.commit().unwrap();
            (raw,packet,sig)
        };
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("test.pcdb");
        let phrase="Synthetic transfer QA 703";
        exchange_file::write(&path,&packet,&sig,phrase).unwrap();
        for (data,pass) in [(raw,""),(std::fs::read(&path).unwrap(),phrase)] {
            let imported=exchange_file::read(&data,pass).unwrap();
            let fresh=ProductionDb::memory().unwrap();
            // A site with its own administrator and no projects uses the
            // incremental endpoint even for the very first desktop file.
            let configured=ProductionDb::memory().unwrap();
            let local=operator(&configured,"Локальный администратор","admin",None);
            let sync=|approval|crate::project_sync::run(&configured,&local,B64.encode(&data),pass.to_string(),approval);
            let check=sync(None).unwrap();
            assert_eq!(check["summary"]["importedDone"],1);
            let commit=||Some((check["token"].as_str().unwrap().to_owned(),PIN.to_owned(),"Первый перенос".to_owned(),true,vec![]));
            {
                let c=configured.conn.lock().unwrap();
                c.execute_batch("CREATE TEMP TRIGGER qa_incomplete AFTER INSERT ON production_stage
                    WHEN new.status='done' BEGIN UPDATE production_stage SET status='work' WHERE id=new.id; END;").unwrap();
            }
            assert!(sync(commit()).unwrap_err().contains("выполненные этапы"));
            assert!(configured.list_projects().unwrap().is_empty());
            configured.conn.lock().unwrap().execute_batch("DROP TRIGGER qa_incomplete").unwrap();
            sync(commit()).unwrap();
            let first=configured.load_snapshot_by_id(1).unwrap().unwrap();
            assert_eq!(first.stages[1].status,StageStatus::Done);
            assert_eq!(first.stages[1].parent_uid.as_deref(),Some("S1"));
            assert!(sync(None).is_err());
            let read_only=crate::project_sync::inspect(&configured,&local,B64.encode(&data),pass.to_string()).unwrap();
            assert_eq!(read_only["readOnly"],true);
            assert_eq!(read_only["summary"]["alreadyDone"],1);
            assert_eq!(read_only["summary"]["skippedDone"],0);
            assert!(read_only.get("token").is_none());
            {
                let mut c=fresh.conn.lock().unwrap();
                let tx=c.transaction().unwrap();
                seed(&tx,&imported,true,admin.id,PIN).unwrap();
                tx.commit().unwrap();
            }
            assert_eq!(fresh.load_snapshot_by_id(1).unwrap().unwrap().stages[1].status,StageStatus::Done);
            let target=ProductionDb::memory().unwrap();
            {
                let mut c=target.conn.lock().unwrap();
                let tx=c.transaction().unwrap();
                seed(&tx,&initial,true,admin.id,PIN).unwrap();
                tx.commit().unwrap();
            }
            let apply=|approval|crate::project_sync::run(&target,&admin,B64.encode(&data),pass.to_string(),approval);
            let preview=apply(None).unwrap();
            assert_eq!(preview["summary"]["sourceDone"],1);
            assert_eq!(preview["summary"]["importedDone"],1);
            let token=preview["token"].as_str().unwrap().to_string();
            let approve=|ids|Some((token.clone(),PIN.to_owned(),"Перенос".to_owned(),true,ids));
            assert!(apply(approve(vec!["unknown".to_string()])).is_err());
            assert_eq!(target.load_snapshot_by_id(1).unwrap().unwrap().stages[1].status,StageStatus::New);
            apply(approve(vec![])).unwrap();
            let after=target.load_snapshot_by_id(1).unwrap().unwrap();
            assert_eq!(after.stages[1].status,StageStatus::Done);
            assert_eq!(after.stages[1].parent_uid.as_deref(),Some("S1"));
            assert_eq!(after.stages[0].status,StageStatus::New);
            let mut report=crate::production::build_report(&after,chrono::Local::now().date_naive()).unwrap();
            audit::attach_completion_confirmations(&target,1,&mut report).unwrap();
            let proof=report.stages[1].completion_confirmation.as_ref().unwrap();
            assert!(proof.signature_valid);assert_eq!(proof.document_reference,"№ 703");
            assert_eq!(target.verify_audit_log(admin.id,PIN,None).unwrap().invalid_events,0);
            assert!(apply(None).unwrap_err().contains("строго более нов"));
        }
    }
    fn outgoing(
        db: &ProductionDb,
        id: i64,
        kind: &str,
        u: &audit::AuditUserSummary,
    ) -> (Packet, String) {
        let mut c = db.conn.lock().unwrap();
        let tx = c.transaction().unwrap();
        let p = make_packet(&tx, Some(&[id]), kind, u, PIN).unwrap();
        tx.commit().unwrap();
        p
    }
    fn receive(db: &ProductionDb, p: &Packet, target: i64, u: &audit::AuditUserSummary) -> Value {
        let mut c = db.conn.lock().unwrap();
        let tx = c.transaction().unwrap();
        let choices = [Choice {
            confirm_independent:false, guid: p.parts[0].guid.clone(),
            target,
            stage_links: BTreeMap::new(),
        }];
        let v = transfer(&tx, p, &choices, u, Some((PIN, "Испытание"))).unwrap();
        tx.commit().unwrap();
        v
    }
    fn verify_repair(packet:&Packet, part:&Part) -> (usize,usize) {
        let dst=ProductionDb::memory().unwrap();
        let user=operator(&dst,"Испытатель","admin",None);
        let mut c=dst.conn.lock().unwrap();
        let tx=c.transaction().unwrap();
        let id=save_snapshot_tx(&tx,&empty(&part.current)).unwrap();
        let mut current=loaded(&tx,id).unwrap();
        let mut rows=vec![];
        let mut blocked=BTreeSet::new();
        for op in synthetic(part,None,&part.current,"old-format").unwrap(){
            rows.push(classify(&tx,id,&mut current,&op,false,&mut blocked).unwrap());
        }
        // The recipient can make legitimate edits after the partial transfer.
        current.project.name="Местная редакция".into();
        let initial=current.stages.len();
        save_snapshot_tx(&tx,&current).unwrap();
        tx.execute("INSERT INTO exchange_mapping VALUES(?,?,?)",params![packet.store,part.guid,id]).unwrap();
        let report=json!({"project":part.current.project.name,"target":id,"guid":part.guid,"priorRevision":null,"stageLinks":{},"rows":rows});
        tx.execute("INSERT INTO exchange_delivery VALUES(?,?,?,?)",params![packet.id,part.guid,id,report.to_string()]).unwrap();
        tx.commit().unwrap();
        let choices=[Choice{guid:part.guid.clone(),confirm_independent:false,target:id,stage_links:BTreeMap::new()}];
        let tx=c.transaction().unwrap();
        let plan=transfer(&tx,packet,&choices,&user,None).unwrap();
        tx.rollback().unwrap();
        assert_eq!(loaded(&c,id).unwrap().stages.len(),initial);
        let tx=c.transaction().unwrap();
        let result=transfer(&tx,packet,&choices,&user,Some((PIN,"Перенос пропущенных этапов"))).unwrap();
        assert_eq!(result,plan);
        tx.commit().unwrap();
        let after=loaded(&c,id).unwrap();
        assert_eq!(after.project.name,"Местная редакция");
        assert_eq!(after.stages.len(),part.current.stages.len());
        for incoming in &part.current.stages {
            let stage=after.stages.iter().find(|s|s.uid==incoming.uid).unwrap();
            assert_eq!(stage.status,incoming.status);
            assert_eq!(stage.parent_uid,incoming.parent_uid);
        }
        let tx=c.transaction().unwrap();
        let repeat=transfer(&tx,packet,&choices,&user,Some((PIN,"Повтор"))).unwrap();
        assert_eq!(repeat["projects"][0]["changed"],false);
        (initial,after.stages.len())
    }

    #[test]
    fn signed_repair_of_partial_legacy_delivery_is_idempotent() {
        let source=ProductionDb::memory().unwrap();
        let mut snap=sample();
        let mut stage=snap.stages[0].clone();
        stage.seq=2;stage.uid="in-work".into();stage.status=crate::production::StageStatus::Work;
        stage.title="В работе".into();snap.next_seq=3;snap.stages.push(stage);
        source.save_snapshot(&snap).unwrap();
        let mut c=source.conn.lock().unwrap();
        let p=exchange_file::read(&c.serialize(rusqlite::MAIN_DB).unwrap(),"").unwrap();
        assert_eq!(verify_repair(&p,&p.parts[0]),(1,2));
    }

    #[cfg(feature="server")]
    #[test]
    fn two_independent_desktop_projects_with_same_label_and_uids_remain_separate() {
        let src=ProductionDb::memory().unwrap();
        let signer=operator(&src,"Источник","admin",None);
        let mut original=sample();
        original.stages[0].status=crate::production::StageStatus::Done;
        for _ in 0..2 {
            let evidence=serde_json::from_value(json!({"documentType":"Акт приёмки","documentReference":"№ 1",
                "comment":"Принято","stageUids":["S1"]})).unwrap();
            src.save_signed_snapshot(&original,signer.id,PIN,"Самостоятельный проект",Some(evidence)).unwrap();
        }
        let data=B64.encode(src.conn.lock().unwrap().serialize(rusqlite::MAIN_DB).unwrap().to_vec());
        let dst=ProductionDb::memory().unwrap();
        let admin=operator(&dst,"Получатель","admin",None);
        let plan=crate::project_sync::inspect(&dst,&admin,data.clone(),String::new()).unwrap();
        assert_eq!(plan["summary"]["newProjects"],2);
        assert_eq!(plan["summary"]["importedDone"],2);
        let approval=Some((plan["token"].as_str().unwrap().to_string(),PIN.into(),"Два проекта".into(),true,vec![]));
        crate::project_sync::run(&dst,&admin,data.clone(),String::new(),approval).unwrap();
        let projects=dst.list_projects().unwrap();
        assert_eq!(projects.len(),2);
        assert!(projects.iter().all(|p|p.done_count==1));
        let check=crate::project_sync::inspect(&dst,&admin,data,String::new()).unwrap();
        assert_eq!(check["readOnly"],true);
        assert_eq!(check["summary"]["alreadyDone"],2);
    }

    #[cfg(feature="server")]
    #[test]
    #[ignore = "offline read-only external database, in-memory destination"]
    fn local_legacy_statuses() {
        let path=std::env::var("CYCLE_TEST_LEGACY").unwrap();
        let bytes=std::fs::read(&path).unwrap();
        let packet=exchange_file::read(&bytes,"").expect("read");
        let dst=ProductionDb::memory().unwrap();
        let user=operator(&dst,"Локальная проверка","admin",None);
        let sync=|approval|crate::project_sync::run(&dst,&user,B64.encode(&bytes),String::new(),approval);
        let plan=sync(None).expect("preview");
        let s=&plan["summary"];
        println!("projects={} stages={} done={} skipped={}",s["newProjects"],s["addedStages"],s["importedDone"],s["skippedDone"]);
        assert_eq!(s["newProjects"],packet.parts.len());
        let changes=sync(Some((plan["token"].as_str().unwrap().into(),PIN.to_string(),"Проверка в памяти".into(),true,vec![]))).expect("write");
        let ids=changes["projects"].as_array().unwrap();
        assert_eq!(ids.len(),packet.parts.len());
        let mut checked=0;
        let mut done=0;
        let mut nested=0;
        for (part,result) in packet.parts.iter().zip(ids) {
            let id=result["target"].as_i64().unwrap();
            let snapshot=dst.load_snapshot_by_id(id).unwrap().unwrap();
            assert_eq!(snapshot.stages.len(),part.current.stages.len());
            for src in &part.current.stages {
                let saved=snapshot.stages.iter().find(|x|x.uid==src.uid).unwrap();
                assert!(saved.seq==src.seq && saved.parent_uid==src.parent_uid);
                assert!(saved.start==src.start && saved.deadline==src.deadline);
                assert_eq!(saved.status,src.status);
                if saved.status==crate::production::StageStatus::Done {
                    done+=1;
                    if saved.parent_uid.is_some() {nested+=1;}
                }
                checked+=1;
            }
        }
        let audit=dst.verify_audit_log(user.id,PIN,None).unwrap();
        println!("checked={checked} done={done} nested={nested} invalid_events={}",audit.invalid_events);
        assert_eq!(audit.invalid_events,0);
        let comparison=crate::project_sync::inspect(&dst,&user,B64.encode(&bytes),String::new()).unwrap();
        assert_eq!(comparison["readOnly"],true);
        println!("repeat_matched={} repeat_skipped={}",comparison["summary"]["alreadyDone"],comparison["summary"]["skippedDone"]);
        assert_eq!(comparison["summary"]["alreadyDone"],done);
        assert!(std::fs::read(path).unwrap()==bytes);
    }

    #[test]
    #[ignore = "requires an external legacy database and an order number"]
    fn external_partial_import_regression() {
        let bytes=std::fs::read(std::env::var("CYCLE_TEST_LEGACY").unwrap()).unwrap();
        let order=std::env::var("CYCLE_TEST_ORDER").unwrap();
        let packet=exchange_file::read(&bytes,"").unwrap();
        let part=packet.parts.iter().find(|p|p.current.project.order_no==order).unwrap();
        let (before,after)=verify_repair(&packet,part);
        println!("before={before} after={after} source={}",part.current.stages.len());
    }

    #[test]
    fn complete_file_restores_profiles_evidence_and_merges_without_duplicates() {
        let source = ProductionDb::memory().unwrap();
        let admin = operator(&source, "Администратор источника", "admin", None);
        let signer = operator(&source, "Подписант", "project_manager", Some(admin.id));
        let mut project = sample();
        project.stages[0].status = crate::production::StageStatus::Done;
        let evidence=serde_json::from_value(json!({"documentType":"Акт приёмки","documentReference":"№ 707","comment":"Акт принят","stageUids":["S1"]})).unwrap();
        let saved = source
            .save_signed_snapshot(&project, signer.id, PIN, "Завершение", Some(evidence))
            .unwrap();
        let extra = source
            .save_signed_snapshot(
                &sample(),
                admin.id,
                PIN,
                "Другой проект с тем же заказом",
                None,
            )
            .unwrap();
        let removed = source
            .save_signed_snapshot(&sample(), admin.id, PIN, "Архив", None)
            .unwrap();
        source
            .delete_project_signed(removed.project_id, &removed.base_revision, admin.id, PIN)
            .unwrap();
        let (p, sig) = {
            let mut c = source.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            let value = make_packet(&tx, None, "receipt", &signer, PIN).unwrap();
            tx.commit().unwrap();
            value
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("full.pcdb");
        let pass = "complete-test-file-phrase";
        exchange_file::write(&path, &p, &sig, pass).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(exchange_file::read(&raw, "wrong-test-file-phrase").is_err());
        let file = exchange_file::read(&raw, pass).unwrap();
        assert_eq!(file.parts.len(), 2);
        let fresh = ProductionDb::memory().unwrap();
        {
            let mut c = fresh.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            assert!(seed(&tx, &file, false, admin.id, "000000").is_err());
            tx.rollback().unwrap();
            empty_destination(&c).unwrap();
            let tx = c.transaction().unwrap();
            seed(&tx, &file, false, admin.id, PIN).unwrap();
            tx.commit().unwrap();
            assert_ne!(store(&c).unwrap().0, file.store);
            assert!(crate::production::project_is_deleted(&c, removed.project_id).unwrap());
        }
        assert_eq!(
            fresh
                .authorize_user(signer.id, PIN)
                .unwrap()
                .key_fingerprint,
            signer.key_fingerprint
        );
        assert!(fresh
            .load_snapshot_by_id(extra.project_id)
            .unwrap()
            .is_some());
        assert_eq!(
            fresh
                .verify_audit_log(admin.id, PIN, None)
                .unwrap()
                .invalid_events,
            0
        );
        assert!(fresh
            .list_audit_events(Some(saved.project_id))
            .unwrap()
            .iter()
            .any(|e| e.evidence_reference.as_deref() == Some("№ 707")));
        let mut edited = fresh
            .load_snapshot_by_id(extra.project_id)
            .unwrap()
            .unwrap();
        edited.stages[0].comment = "Изменено на новом ПК".into();
        fresh
            .save_signed_snapshot(&edited, signer.id, PIN, "Правка на новом ПК", None)
            .unwrap();
        let (reply, signature) = {
            let mut c = fresh.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            let result = make_packet(&tx, None, "changes", &signer, PIN).unwrap();
            tx.commit().unwrap();
            result
        };
        let return_file = dir.path().join("return.pcdb");
        exchange_file::write(&return_file, &reply, &signature, pass).unwrap();
        let reply = exchange_file::read(&std::fs::read(return_file).unwrap(), pass).unwrap();
        {
            let mut c = source.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            let targets = reply
                .parts
                .iter()
                .map(|part| Choice {
                    confirm_independent:false, guid: part.guid.clone(),
                    target: target(&tx, &reply, part).unwrap().unwrap(),
                    stage_links: BTreeMap::new(),
                })
                .collect::<Vec<_>>();
            transfer(
                &tx,
                &reply,
                &targets,
                &admin,
                Some((PIN, "Приём с нового ПК")),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            source
                .load_snapshot_by_id(extra.project_id)
                .unwrap()
                .unwrap()
                .stages[0]
                .comment,
            edited.stages[0].comment
        );
        let returned = source.list_audit_events(Some(extra.project_id)).unwrap();
        assert!(returned
            .iter()
            .any(|e| e.comment == "Правка на новом ПК"
                && e.key_fingerprint == signer.key_fingerprint));
        assert_eq!(
            source
                .verify_audit_log(admin.id, PIN, None)
                .unwrap()
                .invalid_events,
            0
        );
        let receiver = ProductionDb::memory().unwrap();
        let owner = operator(&receiver, "Другой администратор", "admin", None);
        let worker = operator(&receiver, "Местный проверяющий", "reviewer", Some(owner.id));
        let (local_id, choices) = {
            let mut c = receiver.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            assert!(profile_plan(&tx, &file, &worker, true,None).is_err());
            let choices: Vec<_> = file
                .parts
                .iter()
                .map(|part| Choice {
                    confirm_independent:false, guid: part.guid.clone(),
                    target: 0,
                    stage_links: BTreeMap::new(),
                })
                .collect();
            let plan = transfer(&tx, &file, &choices, &worker, Some((PIN, "Принято"))).unwrap();
            let local_id = plan["projects"][0]["target"].as_i64().unwrap();
            let keys = profile_plan(&tx, &file, &owner, true,None).unwrap();
            assert!(keys
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row.as_str().unwrap().contains("Подписант")));
            let choices = file
                .parts
                .iter()
                .map(|part| Choice {
                    confirm_independent:false, guid: part.guid.clone(),
                    target: target(&tx, &file, part).unwrap().unwrap(),
                    stage_links: BTreeMap::new(),
                })
                .collect::<Vec<_>>();
            tx.commit().unwrap();
            (local_id, choices)
        };
        let events = receiver.list_audit_events(Some(local_id)).unwrap();
        assert!(events
            .iter()
            .any(|e| e.evidence_reference.as_deref() == Some("№ 707")));
        let user = receiver
            .list_audit_users()
            .unwrap()
            .into_iter()
            .find(|u| u.display_name == "Подписант")
            .unwrap();
        assert_eq!(
            receiver
                .authorize_user(user.id, PIN)
                .unwrap()
                .key_fingerprint,
            signer.key_fingerprint
        );
        {
            let mut c = receiver.conn.lock().unwrap();
            let tx = c.transaction().unwrap();
            let replay = transfer(&tx, &file, &choices, &worker, Some((PIN, "Повтор"))).unwrap();
            assert!(replay["projects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["historyAdded"] == 0));
            tx.commit().unwrap();
        }
        assert_eq!(
            receiver.list_audit_events(Some(local_id)).unwrap().len(),
            events.len()
        );
        assert_eq!(
            receiver
                .verify_audit_log(owner.id, PIN, None)
                .unwrap()
                .invalid_events,
            0
        );
        let c = crate::vault::keyed(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
            Some(pass),
        )
        .unwrap();
        c.execute(
            "UPDATE audit_user SET display_name='Изменённое имя' WHERE id=?",
            [signer.id],
        )
        .unwrap();
        drop(c);
        assert!(exchange_file::read(&std::fs::read(&path).unwrap(), pass).is_err());
    }

    #[test]
    fn unsigned_database_explicitly_maps_stages_and_preserves_unrelated_data() {
        let central = ProductionDb::memory().unwrap();
        let user = operator(&central, "Испытатель", "admin", None);
        let base = sample();
        let number = central
            .save_signed_snapshot(&base, user.id, PIN, "Основание", None)
            .unwrap()
            .project_id;
        let source = ProductionDb::memory().unwrap();
        let mut imported = base.clone();
        imported.stages[0].uid = "other-local-code".into();
        imported.stages[0].executor = "Новый цех".into();
        source.save_snapshot(&imported).unwrap();
        let mut conn = source.conn.lock().unwrap();
        let raw = conn.serialize(rusqlite::MAIN_DB).unwrap();
        let p = exchange_file::read(&raw, "").unwrap();
        assert_eq!(p.kind, "legacy");
        let mut c = central.conn.lock().unwrap();
        let tx = c.transaction().unwrap();
        let mut choice = Choice {
            confirm_independent:false, guid: p.parts[0].guid.clone(),
            target: number,
            stage_links: BTreeMap::new(),
        };
        assert!(transfer(&tx, &p, std::slice::from_ref(&choice), &user, None).is_err());
        choice
            .stage_links
            .insert("other-local-code".into(), Some("S1".into()));
        let plan = transfer(&tx, &p, &[choice], &user, Some((PIN, "Сверил этапы"))).unwrap();
        let rows = plan["projects"][0]["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["stage"], "S1");
        assert_eq!(rows[0]["state"], "needs_review");
        assert_eq!(
            loaded(&tx, number).unwrap().stages[0].executor,
            base.stages[0].executor
        );
    }
    #[test]
    fn field_roundtrip_parallel_change_replay_receipt_and_all_roles() {
        let server = ProductionDb::memory().unwrap();
        let offline = ProductionDb::memory().unwrap();
        let a = operator(&server, "Администратор", "admin", None);
        let r = operator(&server, "Проверяющий", "reviewer", Some(a.id));
        let m = operator(&server, "Руководитель", "project_manager", Some(a.id));
        let b = operator(&offline, "Автономный оператор", "admin", None);
        let id = server
            .save_signed_snapshot(&sample(), a.id, PIN, "Исходный", None)
            .unwrap()
            .project_id;
        for u in [&a, &r, &m] {
            let (p, s) = outgoing(&server, id, "assignment", u);
            verify(&p.key, &s, &p).unwrap();
        }
        let (issued, sig) = outgoing(&server, id, "assignment", &r);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("issue.pcdb");
        exchange_file::write(&path, &issued, &sig, "separate-test-phrase").unwrap();
        let raw = std::fs::read(path).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"));
        assert!(exchange_file::read(&raw, "wrong-test-phrase").is_err());
        let issued = exchange_file::read(&raw, "separate-test-phrase").unwrap();
        let v = receive(&offline, &issued, 0, &b);
        let lid = v["projects"][0]["target"].as_i64().unwrap();
        let mut left = server.load_snapshot_by_id(id).unwrap().unwrap();
        left.stages[0].deadline = "2026-12-19".into();
        server
            .save_signed_snapshot(&left, a.id, PIN, "Срок сервера", None)
            .unwrap();
        let mut right = offline.load_snapshot_by_id(lid).unwrap().unwrap();
        right.stages[0].deadline = "2026-12-17".into();
        right.stages[0].executor = "Новый цех".into();
        let mut extra = right.stages[0].clone();
        extra.uid = "S2".into();
        extra.seq = 2;
        extra.sort = 2;
        extra.title = "Новый этап".into();
        right.stages.push(extra);
        right.next_seq = 3;
        offline
            .save_signed_snapshot(&right, b.id, PIN, "Работа без связи", None)
            .unwrap();
        let (changes, _) = outgoing(&offline, lid, "changes", &b);
        let accepted = receive(&server, &changes, id, &m);
        let rows = accepted["projects"][0]["rows"].as_array().unwrap();
        assert_eq!(rows.iter().filter(|v| v["state"] == "applied").count(), 2);
        assert_eq!(
            rows.iter().filter(|v| v["state"] == "needs_review").count(),
            1
        );
        let replay = receive(&server, &changes, id, &r);
        assert!(replay["projects"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["repeat"] == true));
        let s = server.load_snapshot_by_id(id).unwrap().unwrap();
        assert_eq!(s.stages.len(), 2);
        assert_eq!(s.stages[0].deadline, "2026-12-19");
        assert_eq!(s.stages[0].executor, "Новый цех");
        let (receipt, _) = outgoing(&server, id, "receipt", &a);
        receive(&offline, &receipt, lid, &b);
        let (changes, _) = outgoing(&offline, lid, "changes", &b);
        assert_eq!(changes.parts[0].ops.len(), 1);
    }
}
