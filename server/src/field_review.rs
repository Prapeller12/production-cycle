//! An existing project is never replaced by a single-project import. Generate
//! the choices from persisted snapshots again inside the write transaction.
//! The browser sends only IDs. Values, row identity and dates stay server-side.
use super::*;
use crate::production::ProductionStageInput;

struct ReviewFields<'a>{
    requested:BTreeSet<&'a str>, fields:Vec<Value>, blocked:Vec<String>,
    changed:BTreeSet<i64>, added:usize, done:usize,
}

impl ReviewFields<'_>{
    fn choose(&mut self,stage:Option<&ProductionStageInput>,field:&str,before:&str,after:&str,older:bool)->bool{
        if before==after{return false}
        let seq=stage.map_or(0,|s|s.seq);
        let id=format!("{seq}:{field}");
        self.fields.push(json!({"id":id,"seq":seq,"title":stage.map(|s|&s.title),"field":field,
                                  "before":before,"after":after,"older":older}));
        let selected=self.requested.remove(id.as_str());
        if seq>0 && selected && field!="add"{self.changed.insert(seq);}
        selected
    }
}

pub(super) fn compare(s:&Entry,from:&ProductionSnapshot,d:&Entry,before:ProductionSnapshot,
        file:&str,admin:i64,picks:&[String],history:Vec<audit::transfer_history::Proof>,separate_history:bool,other_active:bool)->R<(Value,Vec<Write>)>{
    let mut changes=ReviewFields{requested:picks.iter().map(String::as_str).collect(),fields:vec![],blocked:vec![],
        changed:BTreeSet::new(),added:0,done:0};
    if changes.requested.len()!=picks.len(){return Err("Одно поле указано несколько раз.".into())}
    let mut after=before.clone();
    let mut matched=0usize;
    let mut same_done=0usize;
    let older=s.stamp.time<=d.stamp.time;
    if changes.choose(None,"start",&before.project.start,&from.project.start,older){after.project.start=from.project.start.clone()}
    if changes.choose(None,"deadline",&before.project.deadline,&from.project.deadline,older){after.project.deadline=from.project.deadline.clone()}

    let uids:BTreeMap<_,_>=before.stages.iter().enumerate().map(|(i,x)|(x.uid.as_str(),i)).collect();
    let seqs:BTreeMap<_,_>=before.stages.iter().enumerate().map(|(i,x)|(x.seq,i)).collect();
    let incoming:BTreeSet<_>=from.stages.iter().map(|x|x.uid.as_str()).collect();
    let mut resolved=BTreeMap::<String,String>::new();
    let mut absent=BTreeSet::new();
    // Traversal processes the parent before its children. A number by itself
    // is never enough evidence of identity, even for the same order.
    for (stage,_) in crate::production::preorder(&from.stages){
        let label=format!("№ {} · {}",stage.seq,stage.title);
        let parent=if let Some(p)=&stage.parent_uid{
            if let Some(uid)=resolved.get(p){Some(uid.clone())}
            else {changes.blocked.push(format!("{label} — не сопоставлен головной этап"));continue}
        }else{None};
        let by_uid=uids.get(stage.uid.as_str()).copied();
        let by_seq=seqs.get(&stage.seq).copied();
        if let Some(index)=by_uid.or(by_seq){
            let local=&before.stages[index];
            if by_seq!=Some(index) || local.title.trim()!=stage.title.trim() || local.parent_uid!=parent
                || (by_uid.is_none() && incoming.contains(local.uid.as_str())){
                changes.blocked.push(format!("{label} — расходятся номер, название или подчинённость"));
                continue
            }
            matched+=1;
            if stage.status==StageStatus::Done && local.status==StageStatus::Done {same_done+=1;}
            resolved.insert(stage.uid.clone(),local.uid.clone());
            let stale=s.stages[&stage.uid].time<=d.stages[&local.uid].time;
            let out=&mut after.stages[index];
            if changes.choose(Some(&stage),"status",local.status.as_str(),stage.status.as_str(),stale){
                out.status=stage.status;
                if out.status==StageStatus::Done{changes.done+=1;}
            }
            if changes.choose(Some(&stage),"start",&local.start,&stage.start,stale){out.start=stage.start.clone()}
            if changes.choose(Some(&stage),"deadline",&local.deadline,&stage.deadline,stale){out.deadline=stage.deadline.clone()}
        }else{
            if other_active {
                changes.blocked.push(format!("{label} — при раздельных журналах разрешена только сверка имеющихся этапов"));
                continue
            }
            if before.stages.iter().any(|x|x.title.trim()==stage.title.trim()&&!incoming.contains(x.uid.as_str())){
                changes.blocked.push(format!("{label} — уже есть одноимённый этап с другим номером"));
                continue
            }
            resolved.insert(stage.uid.clone(),stage.uid.clone());
            // Only explicitly selected additions. Restoring an absent row from
            // an older file is a new signed correction, never a bulk update.
            if changes.choose(Some(&stage),"add","",stage.status.as_str(),s.time<=d.time){
                if parent.as_ref().is_some_and(|uid|absent.contains(uid)){
                    return Err(format!("Для добавления «{label}» отметьте также головной этап."))
                }
                let mut new=stage.clone();new.parent_uid=parent;
                if new.status==StageStatus::Done {changes.done+=1;}
                after.next_seq=after.next_seq.max(new.seq+1);
                after.stages.push(new);
                changes.added+=1;
            }else{absent.insert(stage.uid.clone());}
            if let Some(row)=changes.fields.last_mut(){
                row["start"]=json!(stage.start);row["deadline"]=json!(stage.deadline);
                row["parentSeq"]=json!(stage.parent_uid.as_ref().and_then(|uid|from.stages.iter().find(|p|&p.uid==uid)).map(|p|p.seq));
            }
        }
    }
    if !changes.requested.is_empty(){return Err("Список различий изменился. Повторите проверку проекта.".into())}
    if !picks.is_empty(){check(&after)?;}
    let available_done=changes.fields.iter().filter(|v|(v["field"]=="status" || v["field"]=="add") && v["after"]=="done").count();
    let total=done_count(from);
    let missing=total.checked_sub(same_done+available_done).ok_or("Не удалось сверить выполнение этапов.")?;
    let summary=Summary{source_done:total,already_done:same_done,skipped_done:missing,updated_projects:usize::from(!picks.is_empty()),
        updated_stages:changes.changed.len(),added_stages:changes.added,imported_done:changes.done,..Summary::default()};
    let selection=json!({"id":s.id,"name":s.name,"order":s.order,"stages":from.stages.len(),"manual":true,
        "matched":matched,"availableDone":available_done,"historySeparate":separate_history,
        "enterprise":before.project.enterprise,"targetStart":before.project.start,"targetDeadline":before.project.deadline,
        "targetStages":before.stages.len(),"targetDone":done_count(&before),
        "target":d.id,"targetName":d.name,"targetOrder":d.order,"fields":changes.fields,"blocked":changes.blocked});
    let token=hash(&bytes(&("field-review-v2",file,admin,&selection,&before.base_revision,s.time,d.time))?);
    let report=json!({"token":token,"singleProject":selection,"sourceTime":s.time,"targetTime":d.time,
        "summary":summary,"appliedFields":picks.len(),"canApply":!changes.fields.is_empty()});
    if picks.is_empty(){return Ok((report,vec![]))}
    // Source evidence is archived only when importing a completion. No author
    // or official document is invented by the receiving administrator.
    let hashes=if changes.done>0{history}else{vec![]};
    Ok((report,vec![Write{before:Some(before),after,project:d.stamp.clone(),stages:d.stages.clone(),
        automatic:true,choices:vec![],hashes,source_key:s.guid.clone()}]))
}
