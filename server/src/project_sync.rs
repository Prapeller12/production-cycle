//! Bulk reconciliation of complete snapshots on an occupied browser server.
use crate::{audit, exchange_core::{bytes, check, err, hash, R}, exchange_file,
    production::{load_snapshot_by_id_conn, save_snapshot_tx, ProductionDb, ProductionSnapshot, StageStatus}};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[path="single_project.rs"]
pub(crate) mod single;
#[path="field_review.rs"]
mod review;
#[path="destination.rs"]
mod destination;
#[path="recovery.rs"]
mod recovery;

type Time = DateTime<Utc>;
type Approval = (String,String,String,bool,Vec<String>);
const WATERMARK: &str = "project-sync:accepted-content-time:v1";

fn instant(s: &str) -> R<Time> {
    DateTime::parse_from_rfc3339(s).map(|t|t.with_timezone(&Utc)).map_err(|_|"В базе отсутствует достоверная дата изменения данных.".into())
}
#[derive(Clone)]
struct Stamp { created:String, updated:String, time:Time }
fn stamp(created:String, updated:String)->R<Stamp> {
    let time=instant(&updated)?;
    Ok(Stamp{created,updated,time})
}
struct Entry {
    id:i64, guid:String, name:String, order:String, removed:bool, stamp:Stamp,
    stages:BTreeMap<String,Stamp>, time:Time, hashes:Vec<String>,
}
fn entries(c:&Connection)->R<Vec<Entry>>{
    let mut all=BTreeMap::new();
    let mut q=c.prepare("SELECT p.id,x.guid,p.name,p.order_no,p.deleted_at,p.created_at,p.updated_at FROM production_cycle p JOIN exchange_project x ON x.project_id=p.id ORDER BY p.id").map_err(err)?;
    let mut rows=q.query([]).map_err(err)?;
    while let Some(r)=rows.next().map_err(err)? {
        let id=r.get(0).map_err(err)?;
        let deleted:Option<String>=r.get(4).map_err(err)?;
        let st=stamp(r.get(5).map_err(err)?,r.get(6).map_err(err)?)?;
        let time=deleted.as_deref().map(instant).transpose()?.map_or(st.time,|t|t.max(st.time));
        all.insert(id, Entry{id,guid:r.get(1).map_err(err)?,name:r.get(2).map_err(err)?,order:r.get(3).map_err(err)?,removed:deleted.is_some(),stamp:st,stages:BTreeMap::new(),time,hashes:vec![]});
    }
    let mut q=c.prepare("SELECT cycle_id,uid,created_at,updated_at FROM production_stage").map_err(err)?;
    let mut rows=q.query([]).map_err(err)?;
    while let Some(r)=rows.next().map_err(err)? {
        let e=all.get_mut(&r.get::<_,i64>(0).map_err(err)?).ok_or("Нарушена связь этапа с проектом.")?;
        let st=stamp(r.get(2).map_err(err)?,r.get(3).map_err(err)?)?;
        e.time=e.time.max(st.time);e.stages.insert(r.get(1).map_err(err)?,st);
    }
    let mut q=c.prepare("SELECT project_id,event_hash FROM audit_event UNION ALL SELECT project_id,event_hash FROM exchange_history").map_err(err)?;
    let mut rows=q.query([]).map_err(err)?;
    while let Some(r)=rows.next().map_err(err)? {
        if let Some(e)=all.get_mut(&r.get::<_,i64>(0).map_err(err)?) {e.hashes.push(r.get(1).map_err(err)?);}
    }
    Ok(all.into_values().collect())
}
fn key(e:&Entry)->(String,String){(e.order.trim().to_lowercase(),e.name.trim().to_lowercase())}
fn snapshot(c:&Connection,id:i64)->R<ProductionSnapshot>{
    load_snapshot_by_id_conn(c,id).map_err(err)?.ok_or_else(||"Состав проектов изменился.".into())
}
fn clock(c:&Connection, projects:&[Entry])->R<Option<Time>>{
    let accepted:Option<String>=c.query_row("SELECT digest FROM exchange_files WHERE id=?",[WATERMARK],|r|r.get(0)).optional().map_err(err)?;
    Ok(projects.iter().map(|e|e.time).chain(accepted.as_deref().map(instant).transpose()?).max())
}
fn fresh(source:Time, target:Option<Time>)->R<()> {
    if source>Utc::now(){return Err("Дата изменений в файле находится в будущем. Проверьте часы источника и сервера.".into())}
    if target.is_some_and(|t|source<=t){return Err(format!("Нужна строго более новая база. Изменения файла {} · рабочая база {} (UTC).",source.to_rfc3339(),target.unwrap().to_rfc3339()))}
    Ok(())
}
#[derive(Default,Serialize)]
#[serde(rename_all="camelCase")]
struct Summary {
    new_projects:usize, updated_projects:usize, added_stages:usize, updated_stages:usize,
    retained_done:usize, unchanged_projects:usize, skipped:Vec<String>, ambiguous:Vec<Value>,
    source_done:usize, already_done:usize, imported_done:usize, skipped_done:usize,
    review_done:Vec<Review>, blocked_done:Vec<String>, differences:Vec<Value>,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct Review {
    id:String, label:String, source_time:Time, local_time:Time, local_status:String,
}
impl Summary {
    fn skip(&mut self,label:&str,reason:&str,n:usize) {
        self.skipped.push(format!("{label} — {reason}. Выполненных в файле: {n}"));
        self.skipped_done+=n;
    }
}
fn done_count(snapshot:&ProductionSnapshot)->usize {
    snapshot.stages.iter().filter(|stage|stage.status==StageStatus::Done).count()
}
// Do not offer date-conflict recovery for a stage deliberately reopened here.
fn reopened(c:&Connection,id:i64)->R<BTreeSet<String>> {
    let mut out=BTreeSet::new();
    let mut q=c.prepare("SELECT stage_uid,changes_json FROM audit_event WHERE project_id=?").map_err(err)?;
    let mut rows=q.query([id]).map_err(err)?;
    while let Some(row)=rows.next().map_err(err)? {
        if let Some(uid)=row.get::<_,Option<String>>(0).map_err(err)? {out.insert(format!("uid:{uid}"));}
        let changes:Vec<audit::AuditChange>=serde_json::from_str(&row.get::<_,String>(1).map_err(err)?).map_err(err)?;
        for ch in changes {
            if ch.entity=="Этап" && ch.field=="Статус" && ch.before=="Выполнено" {
                if let Some(reg)=ch.entity_id {out.insert(format!("reg:{reg}"));}
            }
        }
    }
    Ok(out)
}
struct Write {
    before:Option<ProductionSnapshot>, after:ProductionSnapshot, project:Stamp,
    automatic:bool, choices:Vec<(String,usize)>,
    stages:BTreeMap<String,Stamp>, hashes:Vec<crate::audit::transfer_history::Proof>, source_key:String,
}
fn merge(source:&Entry, src:&ProductionSnapshot, target:&Entry, old:&ProductionSnapshot)->R<(ProductionSnapshot,BTreeMap<String,Stamp>,usize,usize,usize)> {
    let mut next=old.clone(); let mut stamps=target.stages.clone();
    let older_project=source.time<target.time;
    if !older_project && source.stamp.time>target.stamp.time {next.project=src.project.clone();}
    let by_uid:BTreeMap<_,_>=old.stages.iter().enumerate().map(|(i,s)|(s.uid.clone(),i)).collect();
    let by_seq:BTreeMap<_,_>=old.stages.iter().enumerate().map(|(i,s)|(s.seq,i)).collect();
    let source_uids:BTreeSet<_>=src.stages.iter().map(|stage|stage.uid.as_str()).collect();
    let unmatched_titles:BTreeSet<_>=old.stages.iter().filter(|stage|!source_uids.contains(stage.uid.as_str()))
        .map(|stage|stage.title.trim()).collect();
    let mut link=BTreeMap::new();let mut claimed=BTreeSet::new();
    for s in &src.stages {
        let matched=if let Some(index)=by_uid.get(&s.uid) {
            Some(index)
        }else if let Some(index)=by_seq.get(&s.seq) {
            let candidate=&old.stages[*index];
            if candidate.title.trim()!=s.title.trim() || source_uids.contains(candidate.uid.as_str()) {
                return Err(format!("у этапа № {} расходятся идентификаторы и название",s.seq));
            }
            Some(index)
        }else{
            if unmatched_titles.contains(s.title.trim()) {
                return Err(format!("для этапа № {} найдено одноимённое рабочее задание с другим номером",s.seq));
            }
            None
        };
        let uid=matched.map_or_else(||s.uid.clone(),|&i|old.stages[i].uid.clone());
        if !claimed.insert(uid.clone()){return Err("неоднозначное совпадение этапов".into())}
        link.insert(s.uid.clone(),uid);
    }
    next.next_seq=next.next_seq.max(src.next_seq);
    let (mut added,mut updated,mut retained)=(0,0,0);
    for s in &src.stages {
        let uid=&link[&s.uid]; let incoming=&source.stages[&s.uid];
        let parent=s.parent_uid.as_ref().map(|p|link.get(p).cloned().ok_or("неизвестный головной этап")).transpose()?;
        if let Some(&i)=by_uid.get(uid) {
            let local=&mut next.stages[i];
            if uid!=&s.uid && local.parent_uid!=parent {return Err("неоднозначная подчинённость этапов".into())}
            if incoming.time<=target.stages[uid].time {continue}
            // A later save elsewhere in this project cannot mask a newer row.
            // With an older project only reconcile the matching completion.
            if older_project && (s.status!=StageStatus::Done || uid!=&s.uid) {continue}
            let status=if local.status==StageStatus::Done && s.status!=StageStatus::Done {retained+=1;StageStatus::Done}else{s.status};
            if local.start!=s.start || local.deadline!=s.deadline || local.status!=status {
                local.start=s.start.clone();local.deadline=s.deadline.clone();local.status=status;updated+=1;
                let mut st=incoming.clone();st.created=target.stages[uid].created.clone();stamps.insert(uid.clone(),st);
            }
        }else{
            if older_project {continue}
            let mut new=s.clone();new.parent_uid=parent;
            stamps.insert(uid.clone(),incoming.clone());next.stages.push(new);added+=1;
        }
    }
    check(&next)?;
    Ok((next,stamps,added,updated,retained))
}
fn plan(src:&Connection,dst:&Connection,legacy:bool,source_id:&str,admin_id:i64,compare_if_stale:bool,
        proofs:&BTreeMap<String,Vec<crate::audit::transfer_history::Proof>>,only:Option<i64>,target:Option<i64>,fields:&[String])->R<(Value,Vec<Write>)> {
    let incoming=entries(src)?;let local=entries(dst)?;
    let selected=|e:&&Entry|!e.removed && only.is_none_or(|id|e.id==id);
    let latest=incoming.iter().filter(selected).map(|e|e.time).max().ok_or("Выбранный проект отсутствует или удалён.")?;
    // Never use the global watermark as the clock of an individual project.
    let previous=if only.is_some(){None}else{clock(dst,&local)?};
    let mut selection=Value::Null;
    let read_only=compare_if_stale && previous.is_some_and(|v|latest<=v);
    if !read_only {fresh(latest,previous)?;}
    let mut sources=BTreeMap::new();
    for e in &incoming{*sources.entry(key(e)).or_insert(0usize)+=1;}
    let mut hash_ids=BTreeMap::<&str,BTreeSet<i64>>::new();
    for e in &local{for h in &e.hashes{hash_ids.entry(h).or_default().insert(e.id);}}
    let mut summary=Summary::default();let mut writes=Vec::new();let mut occupied=BTreeSet::new();let mut revisions=Vec::new();
    for s in incoming.iter().filter(selected){
        let label=if sources[&key(s)]>1 {
            format!("{} · {} · проект № {} в файле",s.order,s.name,s.id)
        } else {format!("{} · {}",s.order,s.name)};
        let from=snapshot(src,s.id)?;
        let completed=done_count(&from);
        summary.source_done+=completed;
        let mut ids=BTreeSet::new();
        for h in &s.hashes {if let Some(found)=hash_ids.get(h.as_str()){ids.extend(found.iter().copied());}}
        let history_owners=ids.clone();
        if !legacy {ids.extend(local.iter().filter(|d|d.guid==s.guid).map(|d|d.id));}
        // This linkage is local to explicit recovery. Bulk reconciliation still
        // follows the original GUID/history and all of its recency safeguards.
        let recovered=if only.is_some(){recovery::lookup(dst,legacy,source_id,s)?}else{None};
        ids.extend(recovered);
        let matches:Vec<_>=local.iter().filter(|d|key(d)==key(s)).collect();
        let ambiguous=ids.len()>1 || (ids.is_empty() && !matches.is_empty()
            && (matches.len()>1 || sources[&key(s)]>1));
        let archived_link=ids.len()==1 && local.iter().any(|d|d.removed && ids.contains(&d.id));
        if only.is_some() {
            if ambiguous || archived_link || recovered.is_some() || (ids.is_empty() && matches.iter().any(|d|d.removed)) {
                return destination::resolve(dst,s,&from,&local,&ids,&history_owners,target,source_id,
                    admin_id,fields,proofs.get(&s.guid).map(Vec::as_slice).unwrap_or_default())
            }
            if target.is_some() {
                return Err("Состав подходящих карточек изменился. Повторите проверку проекта.".into())
            }
        }
        let dest=if ids.len()==1 {local.iter().find(|d|ids.contains(&d.id))}
            // With no possible local target, distinct source projects can safely
            // be inserted independently, even with identical names and orders.
            else if ids.is_empty() && matches.is_empty() {None}
            else if ids.is_empty() && matches.len()==1 && sources[&key(s)]==1 {Some(matches[0])}
            else {
                summary.ambiguous.push(json!({"id":s.id,"label":label,"done":completed}));
                summary.skip(&label,"неоднозначное совпадение проектов",completed);continue
            };
        if only.is_some() {
            if let Some(d)=dest {
                if d.removed {return Err("В принимающей базе этот проект удалён. Автоматическое восстановление запрещено.".into())}
                let before=snapshot(dst,d.id)?;
                return review::compare(s,&from,d,before,source_id,admin_id,fields,
                    proofs.get(&s.guid).cloned().unwrap_or_default(),false,false);
            }
            if !fields.is_empty(){return Err("Проект для сравнения больше не найден. Повторите проверку.".into())}
            selection=json!({"id":s.id,"name":s.name,"order":s.order,"stages":from.stages.len(),"target":null});
        }
        if read_only {
            if completed==0 {continue}
            let Some(d)=dest else {summary.skip(&label,"проект не найден",completed);continue};
            if d.removed || !occupied.insert(d.id) {
                summary.skip(&label,"проект удалён или не определён однозначно",completed);continue
            }
            let current=snapshot(dst,d.id)?;
            let lookup:BTreeMap<_,_>=current.stages.iter().map(|x|(x.uid.as_str(),x)).collect();
            let numbers:BTreeMap<_,_>=current.stages.iter().map(|x|(x.seq,x)).collect();
            for stage in from.stages.iter().filter(|x|x.status==StageStatus::Done) {
                let name=format!("{label} · № {} · {}",stage.seq,stage.title);
                let target=lookup.get(stage.uid.as_str()).or_else(||numbers.get(&stage.seq));
                let reason=match target {
                    None=>"этап не найден",
                    Some(x) if x.seq!=stage.seq || x.title.trim()!=stage.title.trim() || x.parent_uid!=stage.parent_uid
                        =>"различается номер, название или подчинённость",
                    Some(x) if x.status==StageStatus::Done=>{summary.already_done+=1;continue},
                    Some(x) if x.status==StageStatus::Work=>"на сервере «В работе»",
                    Some(x) if x.status==StageStatus::Hold=>"на сервере «Приостановлено»",
                    Some(_)=>"на сервере «Не начато»",
                };
                let detail=format!("{name} — {reason}");
                if let Some(x)=target.filter(|x|x.uid==stage.uid && x.seq==stage.seq && x.title.trim()==stage.title.trim()
                        && x.parent_uid==stage.parent_uid) {
                    summary.differences.push(json!({"projectId":d.id,"stageUid":x.uid,"label":detail}));
                } else {
                    summary.blocked_done.push(detail);
                }
                summary.skipped_done+=1;
            }
            continue
        }
        let history=proofs.get(&s.guid).cloned().unwrap_or_default();
        if let Some(d)=dest {
            if !occupied.insert(d.id){return Err("Два проекта из файла ссылаются на один рабочий проект. Проверьте состав снимка.".into())}
            if d.removed {summary.skip(&label,"проект удалён на сервере",completed);continue}
            let before=snapshot(dst,d.id)?;
            revisions.push((d.id,before.base_revision.clone(),d.time));
            let (after,stages,added,updated,retained)=match merge(s,&from,d,&before){
                Ok(result)=>result,Err(reason)=>{summary.skip(&label,&reason,completed);continue}
            };
            summary.retained_done+=retained;
            let automatic=added>0 || updated>0 || bytes(&before.project)?!=bytes(&after.project)?;
            let mut choices=Vec::new();
            // An exact match can be reviewed even when a legacy save rewrote every
            // timestamp. The server, not the browser, computes the possible choices.
            if completed>0 {
                let old_by_uid:BTreeMap<_,_>=before.stages.iter().map(|x|(x.uid.as_str(),x)).collect();
                let by_uid:BTreeMap<_,_>=after.stages.iter().enumerate().map(|(i,x)|(x.uid.as_str(),i)).collect();
                let by_seq:BTreeMap<_,_>=after.stages.iter().enumerate().map(|(i,x)|(x.seq,i)).collect();
                let reopened=reopened(dst,d.id)?;
                for stage in from.stages.iter().filter(|x|x.status==StageStatus::Done) {
                    let name=format!("{label} · № {} · {}",stage.seq,stage.title);
                    let Some(&i)=by_uid.get(stage.uid.as_str()).or_else(||by_seq.get(&stage.seq)) else {
                        summary.skipped_done+=1;
                        summary.blocked_done.push(format!("{name} — более ранняя версия проекта, этап отсутствует на сервере"));
                        continue;
                    };
                    let local_stage=&after.stages[i];
                    if local_stage.status==StageStatus::Done {
                        if old_by_uid.get(local_stage.uid.as_str()).is_some_and(|v|v.status==StageStatus::Done) {
                            summary.already_done+=1;
                        } else {summary.imported_done+=1;}
                        continue;
                    }
                    let same=local_stage.uid==stage.uid && local_stage.seq==stage.seq
                        && local_stage.title.trim()==stage.title.trim() && local_stage.parent_uid==stage.parent_uid;
                    let was_reopened=reopened.contains(&format!("uid:{}",stage.uid))
                        || reopened.contains(&format!("reg:{}-{:03}",d.order.trim(),stage.seq));
                    if !same || was_reopened {
                        summary.skipped_done+=1;
                        let why=if !same {"не совпадают данные этапа"}else{"этап возвращён в работу на сервере"};
                        summary.blocked_done.push(format!("{name} — {why}"));
                        continue;
                    }
                    let id=hash(&bytes(&(d.id,&stage.uid))?);
                    choices.push((id.clone(),i));
                    summary.review_done.push(Review{id,label:name,source_time:s.stages[&stage.uid].time,
                        local_time:d.stages[&stage.uid].time,local_status:local_stage.status.as_str().into()});
                }
            }
            if !automatic && choices.is_empty() {
                if s.time<d.time {summary.skipped.push(format!("{label} — на сервере есть более свежие данные"));}
                else {summary.unchanged_projects+=1;}
                continue
            }
            let mut project=if s.time>=d.time && s.stamp.time>d.stamp.time {s.stamp.clone()}else{d.stamp.clone()};
            project.created=d.stamp.created.clone();
            if automatic {summary.updated_projects+=1;}
            summary.added_stages+=added;summary.updated_stages+=updated;
            writes.push(Write{before:Some(before),after,project,stages,automatic,choices,hashes:history,source_key:s.guid.clone()});
        }else{
            let mut after=from;after.database_id=None;after.base_revision=None;check(&after)?;
            summary.imported_done+=completed;
            summary.new_projects+=1;summary.added_stages+=after.stages.len();
            writes.push(Write{before:None,after,automatic:true,choices:vec![],project:s.stamp.clone(),stages:s.stages.clone(),hashes:history,source_key:s.guid.clone()});
        }
    }
    if summary.source_done!=summary.already_done+summary.imported_done+summary.skipped_done+summary.review_done.len() {
        return Err("Не удалось сверить число выполненных этапов. Запись отменена.".into());
    }
    if read_only {
        return Ok((json!({"readOnly":true,"canApply":false,"summary":summary,"sourceTime":latest,"targetTime":previous}),vec![]))
    }
    if only.is_some() {
        if let Some(reason)=summary.skipped.first(){return Err(format!("Импорт остановлен. {reason}"))}
        if writes.len()!=1 || summary.new_projects!=1 {
            return Err("Для приёма требуется ровно один однозначно определённый проект.".into())
        }
        if let Some(w)=writes.first(){selection["changes"]=single::changes(w);}
    }
    let token=hash(&bytes(&(source_id,only,admin_id,latest,previous,&summary,revisions,&selection))?);
    Ok((json!({"token":token,"singleProject":selection,"sourceTime":latest,"targetTime":previous,"summary":summary,"canApply":writes.iter().any(|w|w.automatic)}),writes))
}

pub fn run(db:&ProductionDb,user:&audit::AuditUserSummary,data:String,pass:String,approval:Option<(String,String,String,bool,Vec<String>)>)->R<Value>{
    execute(db,user,data,pass,approval,false,None,None)
}

pub fn inspect(db:&ProductionDb,user:&audit::AuditUserSummary,data:String,pass:String)->R<Value>{
    execute(db,user,data,pass,None,true,None,None)
}

pub fn one(db:&ProductionDb,user:&audit::AuditUserSummary,data:String,pass:String,id:i64,target:Option<i64>,approval:Option<Approval>)->R<Value>{
    if target.is_some_and(|v|!(1..=9_007_199_254_740_991).contains(&v)){return Err("Выберите действующий проект в системе.".into())}
    if id<1 {return Err("Выберите один проект из файла.".into())}
    execute(db,user,data,pass,approval,false,Some(id),target)
}

fn execute(db:&ProductionDb,user:&audit::AuditUserSummary,data:String,pass:String,
           approval:Option<Approval>,compare_if_stale:bool,only:Option<i64>,target:Option<i64>)->R<Value>{
    if user.role!="admin"||!user.active||user.deleted{return Err("Обновлять базу проектов может только администратор.".into())}
    if data.len()>exchange_file::MAX*4/3+8{return Err("Превышен допустимый размер базы.".into())}
    let raw=STANDARD.decode(data).map_err(err)?;let file_id=hash(&raw);
    let source=single::read(&raw,&pass,only.is_some())?;
    let legacy=source.legacy;
    let notes=if let Some(id)=only { single::notes(&source.c,id)? } else {vec![]};
    let mut c=db.conn.lock().map_err(err)?;
    let tx=c.transaction_with_behavior(if approval.is_some(){TransactionBehavior::Immediate}else{TransactionBehavior::Deferred}).map_err(err)?;
    let fields=approval.as_ref().filter(|_|only.is_some()).map(|a|a.4.as_slice()).unwrap_or_default();
    let (mut report,writes)=plan(&source.c,&tx,legacy,&file_id,user.id,compare_if_stale && approval.is_none(),&source.proofs,only,target,fields)?;
    if approval.is_some() && report["singleProject"]["needsTarget"]==true {
        return Err("Выберите рабочую карточку и повторите проверку проекта.".into())
    }
    let manual=report["singleProject"]["manual"]==true;
    let recovery=report["singleProject"]["createAfterDeletion"]==true;
    let notes=if manual{vec![]}else{notes};
    if only.is_some() {
        if recovery {
            recovery::check_notes(&tx,&mut report,&notes)?;
            if approval.is_some() && fields.is_empty(){
                return Err("Подтвердите создание новой карточки вместо удалённой.".into())
            }
        }else{report["singleProject"]["notes"]=json!(notes.len());}
        report["singleProject"]["fingerprint"]=json!(source.fingerprint);
        report["singleProject"]["sender"]=json!(source.sender);
        report["singleProject"]["legacy"]=json!(source.legacy);
    }
    let Some((token,pin,comment,trust,selected))=approval else{return Ok(report)};
    if !trust||Some(token.as_str())!=report["token"].as_str()||writes.is_empty(){return Err("Состав базы изменился или нет изменений. Повторите предпросмотр и подтвердите источник.".into())}
    let selected=if only.is_some(){vec![]}else{selected};
    let mut picked:BTreeSet<_>=selected.iter().cloned().collect();
    if picked.len()!=selected.len(){return Err("Этап указан дважды.".into())}
    let mut confirmed=0usize;
    let mut pending_projects=0usize;
    let mut approved=Vec::new();
    for mut w in writes {
        let mut explicit=false;
        for (key,i) in &w.choices {
            if picked.remove(key) {
                // Keep the local dates, comments and hierarchy. Never turn an
                // administrator's approval into a fabricated completion event.
                w.after.stages[*i].status=StageStatus::Done;
                explicit=true;
                confirmed+=1;
            }
        }
        if explicit && !w.automatic {pending_projects+=1;}
        if explicit || w.automatic { approved.push(w); }
    }
    if !picked.is_empty() || approved.is_empty() {
        return Err("Проверьте выбранные этапы повторно. Изменения не записаны.".into())
    }
    for (field,n) in [("updatedStages",confirmed),("updatedProjects",pending_projects),("importedDone",confirmed)] {
        let old=report["summary"][field].as_u64().unwrap_or(0);
        report["summary"][field]=json!(old+n as u64);
    }
    report["summary"]["confirmedDone"]=json!(confirmed);
    let remaining=report["summary"]["reviewDone"].as_array().map_or(0,Vec::len)-confirmed;
    report["summary"]["unconfirmedDone"]=json!(remaining);
    audit::authenticate_admin(&tx,user.id,&pin)?;
    if comment.trim().is_empty(){return Err("Введите комментарий к обновлению.".into())}
    if let Some(dir)=&db.backup_dir {crate::backup::create_backup_from_connection(&tx,dir,"before-project-sync",true)?;}
    let mut changed=Vec::new();
    for w in approved{
        let id=save_snapshot_tx(&tx,&w.after).map_err(err)?;
        // An individually approved correction is a NEW local save. Never backdate it.
        if !manual && !recovery {
        tx.execute("UPDATE production_cycle SET created_at=?,updated_at=? WHERE id=?",params![w.project.created,w.project.updated,id]).map_err(err)?;
        for (uid,st) in w.stages{
            tx.execute("UPDATE production_stage SET created_at=?,updated_at=? WHERE cycle_id=? AND uid=?",params![st.created,st.updated,id,uid]).map_err(err)?;
        }
        }
        if recovery {
            let source=only.ok_or("Для создания новой карточки выберите один проект.")?;
            recovery::remember(&tx,legacy,&file_id,source,&w.source_key,id)?;
        }else if w.before.is_none() && !legacy {
            tx.execute("UPDATE exchange_project SET guid=? WHERE project_id=?",params![w.source_key,id]).map_err(err)?;
        }
        audit::transfer_history::import(&tx,id,&w.hashes)?;
        for note in &notes {
            let (state,_)=crate::db_exchange::add_note(&tx,id,&w.after,note)?;
            if state=="needs_review" {return Err("Не удалось сопоставить подписанное примечание с этапом. Изменения отменены.".into())}
        }
        changed.push(json!({"target":id,"changed":true}));
        let saved=snapshot(&tx,id)?;
        let completed=|p:&ProductionSnapshot|p.stages.iter().filter(|s|s.status==StageStatus::Done)
            .map(|s|s.uid.clone()).collect::<BTreeSet<_>>();
        if saved.stages.len()!=w.after.stages.len() || completed(&saved)!=completed(&w.after) {
            return Err("Не все выполненные этапы сохранены. Обновление отменено.".into())
        }
        if recovery {
            let mut expected=w.after.stages.clone();
            expected.sort_by_key(|s|s.seq);
            if saved.stages!=expected || bytes(&saved.project)?!=bytes(&w.after.project)? {
                return Err("Не совпали данные карточки или этапов. Создание отменено.".into())
            }
        }
        let reason=if let Some(source)=only {
            report["savedStages"]=json!(saved.stages.len());
            report["savedDone"]=json!(done_count(&saved));
            let mode=if recovery && report["singleProject"]["historySeparate"]==true {"Новая карточка после удаления, прежние подписи оставлены в архиве"}
                else if recovery {"Новая карточка после удаления"}
                else if report["singleProject"]["historySeparate"]==true {"Ручная сверка без переноса чужого журнала"}
                else if target.is_some() {"Ручной выбор карточки"} else {"Перенос проекта"};
            format!("{mode} · ID в файле {source} → ID в системе {id} · SHA-256 {file_id} · {}",comment.trim())
        }else{comment.clone()};
        audit::record_exchange(&tx,user.id,&pin,id,&reason,w.before.as_ref(),&saved)?;
    }
    if only.is_none(){
        tx.execute("INSERT OR REPLACE INTO exchange_files(id,digest) VALUES(?,?)",params![WATERMARK,report["sourceTime"].as_str()]).map_err(err)?;
    }
    tx.commit().map_err(err)?;report["projects"]=json!(changed);report["applied"]=json!(true);Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture()->ProductionSnapshot {
        serde_json::from_value(json!({
            "project":{"name":"Учебный проект","orderNo":"501","initiator":"Отдел","executor":"Группа","enterprise":"Площадка","start":"2026-01-01","deadline":"2026-12-31"},
            "stages":[{"uid":"alpha","seq":1,"sort":1,"parentUid":null,"title":"Проверка","executor":"Группа","addressees":"Служба","start":"2026-01-01","deadline":"2026-12-14","status":"new","comment":""}],"nextSeq":2
        })).unwrap()
    }
    fn entry(snapshot:&ProductionSnapshot, when:&str)->Entry {
        let version=stamp(when.into(),when.into()).unwrap();
        Entry{id:1,guid:"one".into(),name:snapshot.project.name.clone(),order:snapshot.project.order_no.clone(),
            removed:false,stamp:version.clone(),time:version.time,hashes:Vec::new(),
            stages:snapshot.stages.iter().map(|s|(s.uid.clone(),version.clone())).collect()}
    }
    #[test]
    fn compares_instants_strictly_and_refuses_a_future_clock(){
        let source=instant("2026-01-01T01:00:00.000001+01:00").unwrap();
        let equal=instant("2026-01-01T00:00:00.000001Z").unwrap();
        assert!(fresh(source,Some(equal)).is_err());
        assert!(fresh(equal,Some(instant("2026-01-01T00:00:00Z").unwrap())).is_ok());
        assert!(fresh(equal,Some(instant("2026-01-01T00:00:01Z").unwrap())).is_err());
        assert!(fresh(instant("2099-01-01T00:00:00Z").unwrap(),None).is_err());
    }
    #[test]
    fn merge_preserves_local_only_rows_done_and_local_comments(){
        let mut local=fixture();local.stages[0].status=StageStatus::Done;
        local.stages[0].comment="Местное примечание".into();
        let mut retained=local.stages[0].clone();retained.uid="local".into();retained.seq=2;
        local.stages.push(retained);local.next_seq=3;
        let mut incoming=fixture();incoming.stages[0].deadline="2026-12-22".into();
        let mut child=incoming.stages[0].clone();child.uid="child".into();child.seq=3;child.title="Сверка".into();
        child.parent_uid=Some("alpha".into());child.status=StageStatus::Hold;
        incoming.stages.push(child);incoming.next_seq=4;
        let target=entry(&local,"2026-01-01T00:00:00Z");
        let source=entry(&incoming,"2026-01-02T00:00:00Z");
        let (merged,_,added,updated,done)=merge(&source,&incoming,&target,&local).unwrap();
        assert_eq!((added,updated,done),(1,1,1));assert_eq!(merged.stages.len(),3);
        assert_eq!(merged.stages[0].status,StageStatus::Done);assert_eq!(merged.stages[0].deadline,"2026-12-22");
        assert_eq!(merged.stages[0].comment,"Местное примечание");
        assert_eq!(merged.stages[1].uid,"local");assert_eq!(merged.stages[2].parent_uid.as_deref(),Some("alpha"));
        assert_eq!(merged.stages[2].status,StageStatus::Hold);
    }
    #[test]
    fn a_later_unrelated_local_save_does_not_hide_a_newer_completion(){
        let local=fixture();
        let mut incoming=local.clone();
        incoming.stages[0].status=StageStatus::Done;
        incoming.project.name="Не менять карточку".into();
        let mut target=entry(&local,"2026-01-01T00:00:00Z");
        target.time=instant("2026-01-03T00:00:00Z").unwrap();
        let source=entry(&incoming,"2026-01-02T00:00:00Z");
        let (saved,_,_,changed,_)=merge(&source,&incoming,&target,&local).unwrap();
        assert_eq!(changed,1);
        assert_eq!(saved.stages[0].status,StageStatus::Done);
        assert_eq!(saved.project.name,local.project.name);
    }
    #[test]
    fn older_row_is_preserved_and_conflicting_identity_is_reported(){
        let local=fixture();let mut incoming=local.clone();incoming.stages[0].deadline="2026-12-22".into();
        let target=entry(&local,"2026-01-03T00:00:00Z");
        let source=entry(&incoming,"2026-01-01T00:00:00Z");
        let (saved,_,_,changed,_)=merge(&source,&incoming,&target,&local).unwrap();
        assert_eq!(changed,0);assert_eq!(saved.stages[0].deadline,"2026-12-14");
        incoming.stages[0].uid="unrelated".into();incoming.stages[0].title="Другое задание".into();
        let source=entry(&incoming,"2026-01-04T00:00:00Z");
        assert!(merge(&source,&incoming,&target,&local).is_err());
    }
}

#[cfg(test)]
#[path="single_project_tests.rs"]
mod single_tests;
