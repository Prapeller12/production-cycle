//! Re-import after a signed deletion. A copy is a new local project. It must
//! never reactivate a row, reuse an archived GUID or take over an event/annotation.
use super::*;
use crate::exchange_core::{clean, Signed};

const NAMESPACE: &str = "single-project:after-deletion:v1";
const ACTION: &str = "createAfterDeletion";

fn remote(legacy: bool, file: &str, id: i64, guid: &str) -> String {
    // Legacy readers may assign transient GUIDs. Scope such a reference to the
    // exact bytes and selected row only. Never identify a project by order alone.
    if legacy { format!("legacy:{file}:{id}") } else { format!("guid:{guid}") }
}

pub(super) fn lookup(c: &Connection, legacy: bool, file: &str, source: &Entry) -> R<Option<i64>> {
    c.query_row("SELECT project_id FROM exchange_mapping WHERE source=? AND remote_id=?",
        params![NAMESPACE,remote(legacy,file,source.id,&source.guid)], |row|row.get(0))
        .optional().map_err(err)
}

pub(super) fn remember(c: &Connection, legacy: bool, file: &str, source: i64, guid: &str, id: i64) -> R<()> {
    c.execute("INSERT INTO exchange_mapping(source,remote_id,project_id) VALUES(?,?,?)
        ON CONFLICT(source,remote_id) DO UPDATE SET project_id=excluded.project_id",
        params![NAMESPACE,remote(legacy,file,source,guid),id]).map_err(err)?;
    Ok(())
}

pub(super) fn preview(source: &Entry, from: &ProductionSnapshot, retired: &[&Entry],
    owners: &BTreeSet<i64>, file: &str, admin: i64, fields: &[String],
    proofs: &[audit::transfer_history::Proof]) -> R<(Value,Vec<Write>)> {
    if retired.is_empty() || retired.iter().any(|p| !p.removed)
        || !owners.iter().all(|id|retired.iter().any(|p|p.id==*id)) {
        return Err("Состав карточек изменился. Повторите сравнение проекта.".into())
    }
    if !fields.is_empty() && (fields.len()!=1 || fields[0]!=ACTION) {
        return Err("Подтвердите создание новой карточки из файла отдельно от изменения полей.".into())
    }
    let after=clean(from.clone());
    check(&after)?;
    let done=done_count(&after);
    let separate=!owners.is_empty();
    let archive:Vec<_>=retired.iter().map(|d|(d.id,&d.guid,d.time)).collect();
    let token=hash(&bytes(&(NAMESPACE,ACTION,file,admin,source.id,source.time,archive,owners))?);
    let write=Write{before:None,after,project:source.stamp.clone(),stages:source.stages.clone(),
        hashes:if separate {vec![]}else{proofs.to_vec()},automatic:true,choices:vec![],source_key:source.guid.clone()};
    let summary=Summary{new_projects:1,added_stages:from.stages.len(),source_done:done,imported_done:done,..Summary::default()};
    let report=json!({"token":token,"canApply":true,"sourceTime":source.time,"summary":summary,
        "singleProject":{"id":source.id,"name":source.name,"order":source.order,"stages":from.stages.len(),
            "createAfterDeletion":true,"removedMatches":retired.len(),"historySeparate":separate,
            "sourceEnterprise":from.project.enterprise,"sourceStart":from.project.start,"sourceDeadline":from.project.deadline,
            "changes":single::changes(&write)}});
    // A normal create, old client or empty choice cannot confirm this plan.
    Ok((report,if fields.is_empty(){vec![]}else{vec![write]}))
}

pub(super) fn check_notes(c: &Connection, report: &mut Value, notes: &[Signed]) -> R<()> {
    let mut existing=Vec::<(String,i64)>::new();
    for note in notes {
        let found:Option<(String,i64)>=c.query_row("SELECT body,project_id FROM exchange_note WHERE op=?",
            [&note.change.id],|r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(err)?;
        if let Some((body,owner))=found {
            if body!=serde_json::to_string(note).map_err(err)? {
                return Err("Обнаружено расхождение подписанных примечаний. Перенос отменён.".into())
            }
            existing.push((note.change.id.clone(),owner));
        }
    }
    report["token"]=json!(hash(&bytes(&(&report["token"],&existing))?));
    report["singleProject"]["notesAlreadyStored"]=json!(existing.len());
    report["singleProject"]["notes"]=json!(notes.len()-existing.len());
    Ok(())
}
