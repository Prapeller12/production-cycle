//! A project document is a fresh SQLCipher container. It never contains copies
//! of user tables, unrelated rows, free database pages or private signing keys.
use super::*;
use crate::{audit::transfer_history::Proof,exchange_core as core,vault};
use rusqlite::OpenFlags;
use serde::Deserialize;
use std::path::Path;

const FORMAT:&str="production-cycle-single-project/1";

#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format:String, guid:String, sender:String, key:String,
    snapshot:ProductionSnapshot, created:String, updated:String,
    dates:BTreeMap<String,(String,String)>, history:Vec<Proof>, notes:Vec<core::Signed>,
}
pub(super) struct Source {
    pub c:Connection, pub legacy:bool, pub sender:String, pub fingerprint:String,
    pub proofs:BTreeMap<String,Vec<Proof>>,
}

fn admin(user:&audit::AuditUserSummary)->R<()>{
    if user.role!="admin" || !user.active || user.deleted {
        return Err("Обмен отдельными проектами доступен только администратору.".into())
    }
    Ok(())
}

fn history(c:&Connection,id:i64)->R<Vec<Proof>> {
    let mut q=c.prepare("SELECT seq,payload_json,event_hash,signature,public_key FROM audit_event WHERE project_id=?1
             UNION ALL SELECT source_seq,payload,event_hash,signature,public_key FROM exchange_history WHERE project_id=?1").map_err(err)?;
    let proofs=q.query_map([id],|r|Ok(Proof{seq:r.get(0)?,payload:r.get(1)?,hash:r.get(2)?,signature:r.get(3)?,key:r.get(4)?}))
        .map_err(err)?.collect::<Result<Vec<_>,_>>().map_err(err)?;
    audit::transfer_history::verify_chain(&proofs)?;
    Ok(proofs)
}

pub(super) fn notes(c:&Connection,id:i64)->R<Vec<core::Signed>> {
    let mut q=c.prepare("SELECT body FROM exchange_note WHERE project_id=? ORDER BY op").map_err(err)?;
    let mut rows=q.query([id]).map_err(err)?;
    let mut out=vec![];
    while let Some(row)=rows.next().map_err(err)? {
        let note:core::Signed=serde_json::from_str(&row.get::<_,String>(0).map_err(err)?).map_err(err)?;
        validate_note(&note)?;
        out.push(note);
    }
    Ok(out)
}
fn validate_note(note:&core::Signed)->R<()> {
    if note.change.field!="$note" || note.change.stage.is_none(){return Err("Некорректное примечание проекта.".into())}
    core::verify(&note.key,&note.signature,&note.change)
}

pub fn export(db:&ProductionDb,user:&audit::AuditUserSummary,id:i64,pin:&str,pass:&str,dir:&Path)->R<String>{
    admin(user)?;
    vault::validate_phrase(pass)?;
    let (doc,sig)={
        let mut c=db.conn.lock().map_err(err)?;
        let tx=c.transaction().map_err(err)?;
        let key=audit::exchange_signer(&tx,user.id,pin)?;
        let e=entries(&tx)?.into_iter().find(|e|e.id==id&&!e.removed).ok_or("Проект отсутствует или был удалён.")?;
        fresh(e.time,None)?;
        let current=core::clean(snapshot(&tx,id)?);
        check(&current)?;
        let log=ProductionDb::verify_stored_audit(&tx,Some(id))?;
        if let Some(reason)=log.errors.first(){return Err(format!("Не удалось подтвердить журнал проекта. {reason}"))}
        let doc=Document{format:FORMAT.into(),guid:e.guid,sender:user.display_name.clone(),key:core::pubkey(&key),
            snapshot:current,created:e.stamp.created,updated:e.stamp.updated,
            dates:e.stages.into_iter().map(|(uid,t)|(uid,(t.created,t.updated))).collect(),
            history:history(&tx,id)?,notes:notes(&tx,id)?};
        let sig=core::sign(&key,&doc)?;
        tx.commit().map_err(err)?;
        (doc,sig)
    };
    let tmp=tempfile::NamedTempFile::new_in(dir).map_err(err)?;
    let c=vault::keyed(tmp.path(),OpenFlags::SQLITE_OPEN_READ_WRITE,Some(pass))?;
    c.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE single_project(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL, signature TEXT NOT NULL);").map_err(err)?;
    c.execute("INSERT INTO single_project VALUES(1,?,?)",params![serde_json::to_string(&doc).map_err(err)?,sig]).map_err(err)?;
    drop(c);
    tmp.as_file().sync_all().map_err(err)?;
    if tmp.as_file().metadata().map_err(err)?.len()>exchange_file::MAX as u64{return Err("Файл проекта превышает 256 МиБ.".into())}
    let order:String=doc.snapshot.project.order_no.chars().filter(|v|v.is_ascii_alphanumeric()).take(24).collect();
    let path=dir.join(format!("ProductionCycle-{}-{}.pcproj",if order.is_empty(){"project"}else{&order},core::uid()));
    tmp.persist_noclobber(&path).map_err(err)?;
    Ok(path.display().to_string())
}

fn single_document(file:&Connection)->R<Source>{
    if file.query_row("SELECT count(*) FROM single_project",[],|r|r.get::<_,i64>(0)).map_err(err)?!=1
        || exchange_file::ordinary(file,"exchange_header")? || exchange_file::ordinary(file,"production_cycle")? {
        return Err("Ожидается файл ровно одного проекта.".into())
    }
    let (body,sig):(String,String)=file.query_row("SELECT body,signature FROM single_project WHERE id=1",[],|row|Ok((row.get(0)?,row.get(1)?))).map_err(err)?;
    let doc:Document=serde_json::from_str(&body).map_err(|_|"Неверный формат данных проекта.")?;
    if doc.format!=FORMAT || doc.guid.is_empty() || doc.snapshot.database_id.is_some() || doc.snapshot.base_revision.is_some()
        || doc.snapshot.stages.len()!=doc.dates.len(){return Err("Неполный проект или несовместимый формат.".into())}
    core::verify(&doc.key,&sig,&doc)?;
    check(&doc.snapshot)?;
    audit::transfer_history::verify_chain(&doc.history)?;
    // Rehydrate only our own schema, with the signed source times. The time of
    // downloading or uploading a file must never make its contents newer.
    let mut c=Connection::open_in_memory().map_err(err)?;
    crate::production::initialize_schema(&c).map_err(err)?;
    let tx=c.transaction().map_err(err)?;
    let id=save_snapshot_tx(&tx,&doc.snapshot).map_err(err)?;
    tx.execute("UPDATE exchange_project SET guid=? WHERE project_id=?",params![doc.guid,id]).map_err(err)?;
    tx.execute("UPDATE production_cycle SET created_at=?,updated_at=? WHERE id=?",params![doc.created,doc.updated,id]).map_err(err)?;
    for stage in &doc.snapshot.stages{
        let (created,updated)=doc.dates.get(&stage.uid).ok_or("Для этапа не указана исходная дата.")?;
        tx.execute("UPDATE production_stage SET created_at=?,updated_at=? WHERE uid=? AND cycle_id=?",params![created,updated,stage.uid,id]).map_err(err)?;
    }
    audit::transfer_history::import(&tx,id,&doc.history)?;
    for note in doc.notes {
        validate_note(&note)?;
        if crate::db_exchange::add_note(&tx,id,&doc.snapshot,&note)?.0!="applied" {
            return Err("Повтор или неизвестный этап примечания.".into())
        }
    }
    tx.commit().map_err(err)?;
    Ok(Source{c,legacy:false,sender:doc.sender,fingerprint:hash(&STANDARD.decode(doc.key).map_err(err)?),
        proofs:BTreeMap::from([(doc.guid,doc.history)])})
}

pub(super) fn read(raw:&[u8],pass:&str,allow_single:bool)->R<Source> {
    exchange_file::with_reader(raw,pass,|file|{
        if allow_single && exchange_file::ordinary(file,"single_project")? {
            if raw.starts_with(b"SQLite format 3\0"){return Err("Отдельный проект должен быть зашифрован.".into())}
            return single_document(file);
        }
        let packet=exchange_file::read_database(file,raw)?;
        let legacy=packet.kind=="legacy";
        let image=packet.image.as_ref().ok_or("Выберите полную базу с датами сохранения проектов и этапов.")?;
        let mut c=Connection::open_in_memory().map_err(err)?;
        image.write_new(&mut c)?;
        let proofs:BTreeMap<_,_>=image.project_proofs()?.into_iter().collect();
        for list in proofs.values(){audit::transfer_history::verify_chain(list)?;}
        let fingerprint=if legacy {hash(raw)}else{hash(&STANDARD.decode(&packet.key).map_err(err)?)};
        Ok(Source{c,legacy,sender:packet.exporter,fingerprint,proofs})
    })
}

fn catalog(c:&Connection)->R<Value> {
    let mut projects=vec![];
    for e in entries(c)?.into_iter().filter(|e|!e.removed) {
        let done:i64=c.query_row("SELECT count(*) FROM production_stage WHERE cycle_id=? AND status='done'",[e.id],|r|r.get(0)).map_err(err)?;
        projects.push(json!({"id":e.id,"name":e.name,"order":e.order,"stages":e.stages.len(),"done":done,"updated":e.time}));
    }
    projects.sort_by(|a,b|b["updated"].as_str().cmp(&a["updated"].as_str()));
    Ok(json!({"projects":projects}))
}

pub fn list(db:&ProductionDb,user:&audit::AuditUserSummary)->R<Value>{
    admin(user)?;
    let c=db.conn.lock().map_err(err)?;
    catalog(&c)
}
pub fn inspect(user:&audit::AuditUserSummary,data:String,pass:String)->R<Value>{
    admin(user)?;
    if data.len()>exchange_file::MAX*4/3+8{return Err("Превышен допустимый размер базы.".into())}
    let source=read(&STANDARD.decode(data).map_err(err)?,&pass,true)?;
    catalog(&source.c)
}

pub(super) fn changes(w:&Write)->Value {
    let before:BTreeMap<_,_>=w.before.iter().flat_map(|s|&s.stages).map(|s|(&s.uid,s)).collect();
    let rows:Vec<_>=w.after.stages.iter().filter_map(|s|{
        let prior=before.get(&s.uid).copied();
        if prior==Some(s){return None}
        Some(json!({"seq":s.seq,"title":s.title,"status":s.status.as_str(),"start":s.start,"deadline":s.deadline,
              "before":prior.map(|p|json!({"status":p.status.as_str(),"start":p.start,"deadline":p.deadline}))}))
    }).collect();
    let mut fields=Vec::new();
    if let Some(old)=w.before.as_ref(){
        let a=json!(&old.project);let b=json!(&w.after.project);
        if let Some(values)=b.as_object(){for (k,v) in values{if v!=&a[k]{fields.push(json!({"name":k,"before":a[k],"after":v}))}}}
    }
    json!({"stages":rows,"fields":fields})
}
