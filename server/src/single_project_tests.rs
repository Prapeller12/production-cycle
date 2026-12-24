use super::*;
use crate::exchange_core::clean;
const PIN:&str="674083";
const PASS:&str="qa-temporary-test-file";

fn actor(db:&ProductionDb,admin:Option<i64>)->audit::AuditUserSummary{
    db.create_audit_user(audit::CreateAuditUserInput{
        enterprise:String::new(),display_name:if admin.is_some(){"Проверяющий"}else{"Администратор"}.into(),
        pin:PIN.into(),role:Some(if admin.is_some(){"reviewer"}else{"admin"}.into()),
        is_admin:admin.is_none(),admin_user_id:admin,admin_pin:admin.map(|_|PIN.into())
    }).unwrap()
}

fn accept(plan:&Value,ids:&[&str])->Option<Approval>{
    Some((plan["token"].as_str().unwrap().into(),PIN.into(),"Проверка отдельных полей".into(),true,ids.iter().map(|v|v.to_string()).collect()))
}

fn age(c:&Connection,id:i64){
    for stmt in ["UPDATE production_cycle SET updated_at='2023-01-02T00:00:01Z' WHERE id=?",
                 "UPDATE production_stage SET updated_at='2023-01-02T00:00:01Z' WHERE cycle_id=?"]{
        c.execute(stmt,[id]).unwrap();
    }
}

#[test]
fn single_project_roundtrip_scoped_export_replay_role_and_field_controls(){
    let db=ProductionDb::memory().unwrap();
    let admin=actor(&db,None);
    let staff=actor(&db,Some(admin.id));
    let mut source=super::tests::fixture();
    source.project.order_no="924".into();
    source.stages[0].status=StageStatus::Work;
    source.stages[0].deadline="2026-12-17".into();
    let save=db.save_signed_snapshot(&source,admin.id,PIN,"Тестовый заказ",None).unwrap();
    let mut extra=source.clone();extra.project.name="NeverPartOfFile".into();
    db.save_signed_snapshot(&extra,admin.id,PIN,"Второй заказ",None).unwrap();
    age(&db.conn.lock().unwrap(),save.project_id);
    let dir=tempfile::tempdir().unwrap();
    assert!(single::export(&db,&staff,save.project_id,PIN,PASS,dir.path()).is_err());
    let path=single::export(&db,&admin,save.project_id,PIN,PASS,dir.path()).unwrap();
    let raw=std::fs::read(path).unwrap();
    assert!(!raw.starts_with(b"SQLite"));
    exchange_file::with_reader(&raw,PASS,|c|{
        assert_eq!(c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        let body:String=c.query_row("SELECT body FROM single_project",[],|r|r.get(0)).unwrap();
        assert!(!body.contains("NeverPartOfFile")&&!body.contains("encrypted_private_key"));
        Ok(())
    }).unwrap();
    let data=STANDARD.encode(&raw);
    assert!(exchange_file::read(&raw,PASS).is_err());
    assert!(single::inspect(&staff,data.clone(),PASS.into()).is_err());
    assert!(single::inspect(&admin,data.clone(),"incorrect-passphrase".into()).is_err());
    let target=ProductionDb::memory().unwrap();
    let a=actor(&target,None);
    assert!(one(&target,&staff,data.clone(),PASS.into(),1,None,None).is_err());
    let preview=one(&target,&a,data.clone(),PASS.into(),1,None,None).unwrap();
    assert_eq!(preview["summary"]["newProjects"],1);
    one(&target,&a,data.clone(),PASS.into(),1,None,accept(&preview,&[])).unwrap();
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,accept(&preview,&[])).is_err());
    let prior=target.load_snapshot_by_id(1).unwrap().unwrap();
    assert_eq!(prior.stages,source.stages);
    let mut changed=prior.clone();changed.stages[0].status=StageStatus::Hold;
    changed.stages[0].comment="Локальное примечание".into();changed.stages[0].deadline="2026-12-28".into();
    target.save_signed_snapshot(&changed,a.id,PIN,"Локальное изменение",None).unwrap();
    let preview=one(&target,&a,data.clone(),PASS.into(),1,None,None).unwrap();
    assert_eq!(preview["singleProject"]["fields"].as_array().unwrap().len(),2);
    for ids in [vec![],vec!["1:status","1:status"],vec!["1:title"]] {
        assert!(one(&target,&a,data.clone(),PASS.into(),1,None,accept(&preview,&ids)).is_err());
    }
    let mut wrong=accept(&preview,&["1:status"]).unwrap();
    wrong.3=false;
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,Some(wrong)).is_err());
    one(&target,&a,data.clone(),PASS.into(),1,None,accept(&preview,&["1:status"])).unwrap();
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,accept(&preview,&["1:deadline"])).is_err());
    let actual=target.load_snapshot_by_id(1).unwrap().unwrap();changed.stages[0].status=StageStatus::Work;
    assert_eq!(actual.stages,changed.stages);
    assert_eq!(target.list_projects().unwrap().len(),1);
    assert_eq!(target.list_audit_users().unwrap().len(),1);
    assert_eq!(target.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    target.delete_project_signed(1,&actual.base_revision.unwrap(),a.id,PIN).unwrap();
    let copy=one(&target,&a,data.clone(),PASS.into(),1,None,None).unwrap();
    assert_eq!(copy["singleProject"]["createAfterDeletion"],true);
    assert_eq!(copy["singleProject"]["historySeparate"],true);
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,accept(&copy,&[])).is_err());
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,accept(&copy,&["1:status"])).is_err());
    let explicit=||accept(&copy,&["createAfterDeletion"]);
    let result=one(&target,&a,data.clone(),PASS.into(),1,None,explicit()).unwrap();
    assert_eq!(result["projects"][0]["target"],2);
    assert!(target.load_snapshot_by_id(1).unwrap().is_none());
    assert_eq!(target.load_snapshot_by_id(2).unwrap().unwrap().stages,source.stages);
    assert!(one(&target,&a,data.clone(),PASS.into(),1,None,explicit()).is_err());
    let mut rename=target.load_snapshot_by_id(2).unwrap().unwrap();
    rename.project.name="Уточнённое название".into();
    target.save_signed_snapshot(&rename,a.id,PIN,"Уточнение названия",None).unwrap();
    let again=one(&target,&a,data.clone(),PASS.into(),1,None,None).unwrap();
    assert_eq!(again["singleProject"]["candidates"][0]["id"],2);
    assert_eq!(target.list_projects().unwrap().len(),1);
    assert_eq!(target.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
}

#[test]
#[ignore="read-only fixture outside repository, all writes in independent memory databases"]
fn private_project_rehearsal(){
    let raw=std::fs::read(std::env::var("CYCLE_TEST_LEGACY").unwrap()).unwrap();
    let id:i64=std::env::var("CYCLE_SOURCE_ID").unwrap().parse().unwrap();
    let data=STANDARD.encode(&raw);
    let source=single::read(&raw,"",true).unwrap();
    let expected=clean(snapshot(&source.c,id).unwrap());
    let target=ProductionDb::memory().unwrap();
    let a=actor(&target,None);
    let mut extra=super::tests::fixture();extra.project.name="Контрольный проект".into();
    target.save_signed_snapshot(&extra,a.id,PIN,"Контрольный проект",None).unwrap();
    let keep=bytes(&target.load_snapshot_by_id(1).unwrap().unwrap()).unwrap();
    let full=run(&target,&a,data.clone(),String::new(),None).unwrap_err();
    assert!(full.contains("строго более новая"));
    let plan=one(&target,&a,data.clone(),String::new(),id,None,None).unwrap();
    let result=one(&target,&a,data.clone(),String::new(),id,None,accept(&plan,&[])).unwrap();
    let saved_id=result["projects"][0]["target"].as_i64().unwrap();
    let saved=target.load_snapshot_by_id(saved_id).unwrap().unwrap();
    assert_eq!(saved.stages,expected.stages);
    let i=saved.stages.iter().position(|v|v.status==StageStatus::Done).unwrap();
    let target_seq=saved.stages[i].seq;
    let mut modified=saved.clone();
    modified.stages[i].status=StageStatus::Work;
    modified.stages[i].deadline="2030-01-01".into();
    target.save_signed_snapshot(&modified,a.id,PIN,"Локальное уточнение сроков",None).unwrap();
    let preview=one(&target,&a,data.clone(),String::new(),id,None,None).unwrap();
    assert!(preview["singleProject"]["manual"]==true);
    one(&target,&a,data.clone(),String::new(),id,None,accept(&preview,&[&format!("{target_seq}:status")])).unwrap();
    let mid=target.load_snapshot_by_id(saved_id).unwrap().unwrap();
    assert_eq!(mid.stages[i].status,StageStatus::Done);assert_eq!(mid.stages[i].deadline,"2030-01-01");
    let next=one(&target,&a,data.clone(),String::new(),id,None,None).unwrap();
    one(&target,&a,data.clone(),String::new(),id,None,accept(&next,&[&format!("{target_seq}:deadline")])).unwrap();
    assert_eq!(target.load_snapshot_by_id(saved_id).unwrap().unwrap().stages,expected.stages);
    assert_eq!(bytes(&target.load_snapshot_by_id(1).unwrap().unwrap()).unwrap(),keep);
    assert_eq!(target.list_projects().unwrap().len(),2);
    assert_eq!(target.list_audit_users().unwrap().len(),1);
    assert_eq!(target.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    assert!(run(&target,&a,data,String::new(),None).unwrap_err().contains("строго более новая"));
    println!("PASS exact stages={} done={} whole blocked before/after, status and deadline independent, protected other project, log verified",saved.stages.len(),done_count(&saved));
}

// Independent projects, identical order and title, no shared signatures.
// Never deliver the generated fixture to a production installation.
fn ambiguous_fixture()->String {
    let src=ProductionDb::memory().unwrap();
    let admin=actor(&src,None);
    let mut input=super::tests::fixture();
    let sample=input.stages.remove(0);
    for i in 1..=24 {
        let mut row=sample.clone();
        row.seq=i;row.sort=i;row.uid=format!("demo-{i}");row.title=format!("Проверка {i}");
        if i<=21{row.status=StageStatus::Done;}
        input.stages.push(row);
    }
    input.next_seq=25;
    let evidence=crate::audit::CompletionEvidenceInput{document_type:"Акт приёмки".into(),
        document_reference:"№ DEMO-21".into(),comment:"Учебный пример".into(),
        stage_uids:input.stages[..21].iter().map(|s|s.uid.clone()).collect()};
    src.save_signed_snapshot(&input,admin.id,PIN,"Проверка одинаковых заказов",Some(evidence)).unwrap();
    let dir=tempfile::tempdir().unwrap();
    let path=dir.path().join("test.db");
    let mut out=Connection::open(&path).unwrap();
    crate::vault::copy(&src.conn.lock().unwrap(),&mut out).unwrap();
    drop(out);
    STANDARD.encode(std::fs::read(path).unwrap())
}
fn two_targets(target:&ProductionDb,a:&audit::AuditUserSummary,from:&ProductionSnapshot){
    let mut local=clean(from.clone());
    for row in &mut local.stages{row.status=StageStatus::Work}
    local.stages[0].deadline="2030-01-01".into();
    for site in ["Площадка А","Площадка Б"]{
        local.project.enterprise=site.into();
        target.save_signed_snapshot(&local,a.id,PIN,"Независимая карточка",None).unwrap();
    }
}

#[test]
fn choose_one_of_two_identical_cards_protect_peer_and_transfer_21_completions(){
    let data=ambiguous_fixture();
    let src=single::read(&STANDARD.decode(&data).unwrap(),"",true).unwrap();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    let staff=actor(&db,Some(a.id));
    let from=snapshot(&src.c,1).unwrap();
    two_targets(&db,&a,&from);
    let mut other=clean(from.clone());
    other.project.name="Другая карточка с тем же номером".into();
    for s in &mut other.stages {s.status=StageStatus::Work}
    db.save_signed_snapshot(&other,a.id,PIN,"Другой проект",None).unwrap();
    let read=|id|db.load_snapshot_by_id(id).unwrap().unwrap();
    let keep=bytes(&read(1)).unwrap();
    let unrelated=bytes(&read(3)).unwrap();
    let submit=|id,decision|one(&db,&a,data.clone(),String::new(),1,id,decision);
    assert!(one(&db,&staff,data.clone(),String::new(),1,Some(2),None).is_err());
    let select=submit(None,None).unwrap();
    assert_eq!(select["singleProject"]["needsTarget"],true);
    assert_eq!(select["canApply"],false);assert!(select.get("token").is_none());
    assert_eq!(select["summary"]["sourceDone"],21);
    let candidates=select["singleProject"]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(),2);
    assert_eq!(candidates[1]["id"],2);assert_eq!(candidates[1]["matched"],24);
    assert_eq!(candidates[1]["availableDone"],21);
    assert!(run(&db,&a,data.clone(),String::new(),None).unwrap_err().contains("строго более новая"));
    assert!(submit(Some(3),None).is_err());
    assert!(submit(Some(0),None).is_err());
    let review=submit(Some(2),None).unwrap();
    assert_eq!(review["singleProject"]["chosenTarget"],2);
    let approve=||accept(&review,&["1:status"]);
    assert!(submit(None,approve()).is_err());
    assert!(submit(Some(1),approve()).is_err());
    assert!(submit(Some(3),approve()).is_err());
    assert!(submit(Some(2),accept(&review,&[])).is_err());
    let mut blank=approve().unwrap();blank.2=" ".into();
    assert!(submit(Some(2),Some(blank)).is_err());
    let mut wrong=approve().unwrap();wrong.1="111111".into();
    assert!(submit(Some(2),Some(wrong)).is_err());
    let mut newer=read(2);newer.stages[0].comment="Местная правка".into();
    db.save_signed_snapshot(&newer,a.id,PIN,"Другая сессия",None).unwrap();
    assert!(submit(Some(2),approve()).is_err());
    let check=submit(Some(2),None).unwrap();
    let fields:Vec<_>=(1..=21).map(|i|format!("{i}:status")).collect();
    let selections:Vec<_>=fields.iter().map(String::as_str).collect();
    let approval=||accept(&check,&selections);
    let result=submit(Some(2),approval()).unwrap();
    assert_eq!(result["savedDone"],21);assert_eq!(result["savedStages"],24);
    assert_eq!(result["projects"][0]["target"],2);
    assert_eq!(result["summary"]["importedDone"],21);
    assert_eq!(result["appliedFields"],21);
    assert!(submit(Some(2),approval()).is_err());
    for row in newer.stages.iter_mut().take(21){row.status=StageStatus::Done;}
    assert_eq!(newer.stages,read(2).stages);
    assert_eq!(keep,bytes(&read(1)).unwrap());
    assert_eq!(unrelated,bytes(&read(3)).unwrap());
    assert_eq!(db.list_projects().unwrap().len(),3);
    assert_eq!(db.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    assert!(run(&db,&a,data.clone(),String::new(),None).unwrap_err().contains("строго более новая"));
    println!("PASS selected destination, 21 completed, two untouched peers, stale review rejected");
}

#[test]
fn deleted_duplicate_requires_active_choice_and_no_resurrection(){
    let data=ambiguous_fixture();
    let src=single::read(&STANDARD.decode(&data).unwrap(),"",true).unwrap();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    two_targets(&db,&a,&snapshot(&src.c,1).unwrap());
    let submit=|id,decision|one(&db,&a,data.clone(),String::new(),1,id,decision);
    let remove=|id| {
        let rev=db.load_snapshot_by_id(id).unwrap().unwrap().base_revision.unwrap();
        db.delete_project_signed(id,&rev,a.id,PIN).unwrap();
    };
    let preview=submit(Some(2),None).unwrap();
    remove(1);
    assert!(submit(Some(2),accept(&preview,&["1:status"])).is_err());
    let select=submit(None,None).unwrap();
    assert_eq!(select["singleProject"]["removedMatches"],1);
    assert_eq!(select["singleProject"]["candidates"].as_array().unwrap().len(),1);
    assert!(submit(Some(1),None).is_err());
    let active=submit(Some(2),None).unwrap();
    assert_eq!(active["singleProject"]["target"],2);
    submit(Some(2),accept(&active,&["1:deadline"])).unwrap();
    assert_eq!(db.list_projects().unwrap().len(),1);
    remove(2);
    let offer=submit(None,None).unwrap();
    assert_eq!(offer["singleProject"]["createAfterDeletion"],true);
    assert_eq!(offer["singleProject"]["removedMatches"],2);
    assert!(submit(None,accept(&offer,&[])).is_err());
    assert!(submit(Some(2),accept(&active,&["1:status"])).is_err());
    assert_eq!(db.list_projects().unwrap().len(),0);
    // Another session adds a live destination. The archived preview now expires.
    let mut current=clean(snapshot(&src.c,1).unwrap());
    for stage in &mut current.stages {stage.status=StageStatus::Work;}
    db.save_signed_snapshot(&current,a.id,PIN,"Новая карточка",None).unwrap();
    assert!(submit(None,accept(&offer,&["createAfterDeletion"])).is_err());
    assert_eq!(db.list_projects().unwrap().len(),1);
    assert_eq!(submit(None,None).unwrap()["singleProject"]["candidates"][0]["id"],3);
}
#[test]
#[ignore="local read-only file, all target records in memory"]
fn private_duplicate_rehearsal(){
    let raw=std::fs::read(std::env::var("CYCLE_TEST_LEGACY").unwrap()).unwrap();
    let id:i64=std::env::var("CYCLE_SOURCE_ID").unwrap().parse().unwrap();
    let src=single::read(&raw,"",true).unwrap();
    let from=snapshot(&src.c,id).unwrap();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    two_targets(&db,&a,&from);
    let before=bytes(&db.load_snapshot_by_id(1).unwrap().unwrap()).unwrap();
    let submit=|target,approval|one(&db,&a,STANDARD.encode(&raw),String::new(),id,target,approval);
    assert!(submit(None,None).unwrap()["singleProject"]["needsTarget"]==true);
    let review=submit(Some(2),None).unwrap();
    let keys:Vec<_>=from.stages.iter().filter(|s|s.status==StageStatus::Done).map(|s|format!("{}:status",s.seq)).collect();
    let fields:Vec<_>=keys.iter().map(String::as_str).collect();
    let result=submit(Some(2),accept(&review,&fields)).unwrap();
    let written=db.load_snapshot_by_id(2).unwrap().unwrap();
    assert_eq!(result["savedDone"],keys.len());
    assert_eq!(done_count(&written),done_count(&from));
    assert_eq!(written.stages[0].deadline,"2030-01-01");
    assert_eq!(before,bytes(&db.load_snapshot_by_id(1).unwrap().unwrap()).unwrap());
    assert_eq!(db.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    assert_eq!(db.list_projects().unwrap().len(),2);
    println!("PASS duplicate destination stages={} done={} peer unchanged, dates and log verified",from.stages.len(),keys.len());
}
#[test]
#[ignore="standalone synthetic browser fixture"]
fn generate_browser_transfer_fixture_duplicate(){
    let dir=std::path::PathBuf::from(std::env::var("CYCLE_QA_FIXTURES").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("same-name.db"),STANDARD.decode(ambiguous_fixture()).unwrap()).unwrap();
    std::fs::write(dir.join("archived.pcproj"),STANDARD.decode(archived_fixture().0).unwrap()).unwrap();
}
#[test]
fn a_deleted_history_owner_keeps_its_signatures_during_independent_correction(){
    let data=ambiguous_fixture();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    let submit=|id,decision|one(&db,&a,data.clone(),String::new(),1,id,decision);
    let incoming=submit(None,None).unwrap();
    submit(None,accept(&incoming,&[])).unwrap();
    let original=db.load_snapshot_by_id(1).unwrap().unwrap();
    let mut new=clean(original.clone());
    for row in &mut new.stages{row.status=StageStatus::Work}
    db.save_signed_snapshot(&new,a.id,PIN,"Независимая запись",None).unwrap();
    db.delete_project_signed(1,&original.base_revision.unwrap(),a.id,PIN).unwrap();
    let owners=||{
        let c=db.conn.lock().unwrap();
        c.query_row("SELECT count(*),min(project_id),max(project_id) FROM exchange_history",[],
            |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?))).unwrap()
    };
    let previous=owners();assert!(previous.0>0);assert_eq!((previous.1,previous.2),(1,1));
    assert_eq!(submit(None,None).unwrap()["singleProject"]["needsTarget"],true);
    let plan=submit(Some(2),None).unwrap();
    assert_eq!(plan["singleProject"]["historySeparate"],true);
    submit(Some(2),accept(&plan,&["1:status"])).unwrap();
    assert_eq!(owners(),previous);
    assert_eq!(db.list_projects().unwrap().len(),1);
    assert_eq!(done_count(&db.load_snapshot_by_id(2).unwrap().unwrap()),1);
    assert_eq!(db.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
}

#[test]
#[ignore="all source records, read-only operator input and disposable memory databases"]
fn private_all_projects_and_destinations(){
    let raw=std::fs::read(std::env::var("CYCLE_TEST_LEGACY").unwrap()).unwrap();
    let source=single::read(&raw,"",true).unwrap();
    let data=STANDARD.encode(&raw);
    let mut totals=(0usize,0usize,0usize,0usize);
    let mut orders=BTreeSet::new();
    for s in entries(&source.c).unwrap().into_iter().filter(|p| !p.removed) {
        let expected=clean(snapshot(&source.c,s.id).unwrap());
        let db=ProductionDb::memory().unwrap();
        let admin=actor(&db,None);
        let call=|target,approval|one(&db,&admin,data.clone(),String::new(),s.id,target,approval);
        let get=|id|db.load_snapshot_by_id(id).unwrap().unwrap();
        let plan=call(None,None).unwrap();
        assert_eq!(plan["summary"]["newProjects"],1);
        call(None,accept(&plan,&[])).unwrap();
        assert!(get(1).stages==expected.stages);
        assert_eq!(db.verify_audit_log(admin.id,PIN,None).unwrap().invalid_events,0);
        let db=ProductionDb::memory().unwrap();
        let admin=actor(&db,None);
        let mut local=expected.clone();
        local.project.deadline=if local.project.deadline=="2099-12-31"{"2099-12-30"}else{"2099-12-31"}.into();
        for row in &mut local.stages {
            row.status=if row.status==StageStatus::Work {StageStatus::Hold}else{StageStatus::Work};
            row.deadline=if row.deadline=="2099-12-31"{"2099-12-30"}else{"2099-12-31"}.into();
        }
        for _ in 0..2 {db.save_signed_snapshot(&local,admin.id,PIN,"Тест сопоставления",None).unwrap();}
        let get=|id|db.load_snapshot_by_id(id).unwrap().unwrap();
        let before=bytes(&get(1)).unwrap();
        let review=|target,approval|one(&db,&admin,data.clone(),String::new(),s.id,target,approval);
        let select=review(None,None).unwrap();
        assert_eq!(select["singleProject"]["candidates"].as_array().unwrap().len(),2);
        let plan=review(Some(2),None).unwrap();
        let entry=&plan["singleProject"];
        assert_eq!(entry["matched"],expected.stages.len());
        assert!(entry["blocked"].as_array().unwrap().is_empty());
        let picks:Vec<_>=entry["fields"].as_array().unwrap().iter().map(|v|v["id"].as_str().unwrap()).collect();
        assert_eq!(picks.len(),1+2*expected.stages.len());
        let result=review(Some(2),accept(&plan,&picks)).unwrap();
        let actual=get(2);
        assert_eq!(result["savedDone"],done_count(&expected));
        assert!(actual.stages==expected.stages && actual.project.deadline==expected.project.deadline);
        assert!(before==bytes(&get(1)).unwrap());
        assert_eq!(db.list_projects().unwrap().len(),2);
        assert_eq!(db.list_audit_users().unwrap().len(),1);
        assert_eq!(db.verify_audit_log(admin.id,PIN,None).unwrap().invalid_events,0);
        assert!(run(&db,&admin,data.clone(),String::new(),None).unwrap_err().contains("строго более новая"));
        totals.0+=1;totals.1+=actual.stages.len();totals.2+=done_count(&actual);totals.3+=picks.len();
        orders.insert(s.order);
    }
    assert!(totals.0>0);
    println!("PASS all source cards both new and ambiguous. orders={} cards={} stages={} done={} reviewed={} other cards untouched, histories verified",orders.len(),totals.0,totals.1,totals.2,totals.3);
}

// The encrypted source contains synthetic rows only. Its time predates the deletions.
fn archived_fixture()->(String,ProductionSnapshot) {
    let src=ProductionDb::memory().unwrap();
    let admin=actor(&src,None);
    let mut card=super::tests::fixture();
    let row=card.stages.remove(0);
    card.project.name="Учебное изделие".into();
    card.project.order_no="924".into();
    for n in 1..=76 {
        let mut item=row.clone();
        item.seq=n;item.sort=n;item.title=format!("Работа {n}");item.uid=format!("demo-{n}");
        if n%2==0 {item.parent_uid=Some(format!("demo-{}",n-1));}
        item.comment=format!("Комментарий {n}");
        if n<=21 {item.status=StageStatus::Done;}
        card.stages.push(item);
    }
    card.next_seq=77;
    let evidence=crate::audit::CompletionEvidenceInput{document_type:"Акт приёмки".into(),
        document_reference:"№ QA-21".into(),comment:"Тестовая подпись".into(),
        stage_uids:card.stages[..21].iter().map(|s|s.uid.clone()).collect()};
    src.save_signed_snapshot(&card,admin.id,PIN,"Синтетический проект",Some(evidence)).unwrap();
    age(&src.conn.lock().unwrap(),1);
    let dir=tempfile::tempdir().unwrap();
    let path=single::export(&src,&admin,1,PIN,PASS,dir.path()).unwrap();
    (STANDARD.encode(std::fs::read(path).unwrap()),card)
}

#[test]
fn archived_only_encrypted_76_21_new_id_explicit_consent_rollback_and_replay(){
    let (file,card)=archived_fixture();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    let reviewer=actor(&db,Some(a.id));
    two_targets(&db,&a,&card);
    for id in 1..=2 {
        let previous=db.load_snapshot_by_id(id).unwrap().unwrap();
        db.delete_project_signed(id,previous.base_revision.as_deref().unwrap(),a.id,PIN).unwrap();
    }
    let mut other=super::tests::fixture();other.project.order_no=card.project.order_no.clone();
    db.save_signed_snapshot(&other,a.id,PIN,"Другое изделие",None).unwrap();
    let untouched=bytes(&snapshot(&db.conn.lock().unwrap(),3).unwrap()).unwrap();
    let archived=||{
        let c=db.conn.lock().unwrap();
        (1..=2).map(|id|bytes(&crate::production::load_snapshot_for_audit(&c,id).unwrap().unwrap()).unwrap()).collect::<Vec<_>>()
    };
    let old=archived();
    let call=|approval|one(&db,&a,file.clone(),PASS.into(),1,None,approval);
    let plan=call(None).unwrap();
    assert_eq!(plan["singleProject"]["removedMatches"],2);
    assert_eq!(plan["singleProject"]["createAfterDeletion"],true);
    assert_eq!(plan["singleProject"]["historySeparate"],false);
    assert_eq!(plan["singleProject"]["stages"],76);
    assert_eq!(plan["summary"]["sourceDone"],21);
    let permit=||accept(&plan,&["createAfterDeletion"]);
    assert!(one(&db,&reviewer,file.clone(),PASS.into(),1,None,permit()).is_err());
    assert!(one(&db,&a,file.clone(),PASS.into(),1,Some(1),permit()).is_err());
    assert!(call(accept(&plan,&[])).is_err());
    assert!(call(accept(&plan,&["createAfterDeletion","1:status"])).is_err());
    let mut bad=permit().unwrap();bad.1="654321".into();assert!(call(Some(bad)).is_err());
    let mut bad=permit().unwrap();bad.3=false;assert!(call(Some(bad)).is_err());
    let mut bad=permit().unwrap();bad.2="  ".into();assert!(call(Some(bad)).is_err());
    let mut bad=permit().unwrap();bad.0="different".into();assert!(call(Some(bad)).is_err());
    // Force a late failure inside the signing transaction, after the INSERTs.
    let mut bad=permit().unwrap();bad.2="X".repeat(2001);assert!(call(Some(bad)).is_err());
    assert_eq!(db.list_projects().unwrap().len(),1);
    assert_eq!(archived(),old);
    let result=call(permit()).unwrap();
    assert_eq!(result["projects"][0]["target"],4);
    assert_eq!(result["savedDone"],21);assert_eq!(result["savedStages"],76);
    assert_eq!(db.load_snapshot_by_id(4).unwrap().unwrap().stages,card.stages);
    assert_eq!(archived(),old);
    for id in 1..=2 {assert!(db.load_snapshot_by_id(id).unwrap().is_none());}
    assert_eq!(bytes(&snapshot(&db.conn.lock().unwrap(),3).unwrap()).unwrap(),untouched);
    assert!(call(permit()).is_err());
    assert_eq!(db.list_projects().unwrap().len(),2);
    let repeat=call(None).unwrap();
    assert_eq!(repeat["singleProject"]["candidates"][0]["id"],4);
    let audit=db.list_audit_events(Some(4)).unwrap();
    assert_eq!(audit.iter().filter(|e|e.event_type=="stage_completed").count(),21);
    assert_eq!(db.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    let dir=tempfile::tempdir().unwrap();
    let file=single::export(&db,&a,4,PIN,PASS,dir.path()).unwrap();
    let data=std::fs::read(file).unwrap();
    let exported=single::read(&data,PASS,true).unwrap();
    assert_eq!(snapshot(&exported.c,1).unwrap().stages,card.stages);
    println!("PASS encrypted file, two archived matches, 76 stages, 21 done, rollback, signatures, export and replay");
}

#[test]
fn older_source_adds_only_selected_missing_stages_and_requires_parent(){
    let (file,source)=archived_fixture();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    let mut partial=source.clone();
    partial.stages.truncate(2);
    for stage in &mut partial.stages {stage.status=StageStatus::Work;}
    partial.stages[0].deadline="2029-05-19".into();
    db.save_signed_snapshot(&partial,a.id,PIN,"Действующая карточка",None).unwrap();
    let call=|approval|one(&db,&a,file.clone(),PASS.into(),1,None,approval);
    let p=call(None).unwrap();
    assert!(p["targetTime"].as_str().unwrap()>p["sourceTime"].as_str().unwrap());
    assert_eq!(p["singleProject"]["fields"].as_array().unwrap().iter().filter(|f| f["field"]=="add" && f["older"]==true).count(),74);
    assert!(call(accept(&p,&["4:add"])).is_err());
    assert!(call(accept(&p,&["createAfterDeletion"])).is_err());
    assert_eq!(db.load_snapshot_by_id(1).unwrap().unwrap().stages,partial.stages);
    let result=call(accept(&p,&["4:add","3:add","1:status"])).unwrap();
    assert_eq!(result["savedStages"],4);assert_eq!(result["savedDone"],3);
    let mut expected=partial.stages;expected[0].status=StageStatus::Done;
    expected.extend_from_slice(&source.stages[2..4]);
    assert_eq!(db.load_snapshot_by_id(1).unwrap().unwrap().stages,expected);
    assert_eq!(db.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
}

#[test]
#[ignore="private source opened read-only, no production data in the repository"]
fn private_recovery_all_cards(){
    let raw=std::fs::read(std::env::var("CYCLE_TEST_LEGACY").unwrap()).unwrap();
    let source=single::read(&raw,"",true).unwrap();
    let data=STANDARD.encode(&raw);
    let mut counts=(0,0,0);
    for s in entries(&source.c).unwrap().into_iter().filter(|p|!p.removed){
        let expected=clean(snapshot(&source.c,s.id).unwrap());
        let db=ProductionDb::memory().unwrap();
        let admin=actor(&db,None);
        let call=|approval|one(&db,&admin,data.clone(),String::new(),s.id,None,approval);
        let initial=call(None).unwrap();
        call(accept(&initial,&[])).unwrap();
        let old=db.load_snapshot_by_id(1).unwrap().unwrap();
        db.delete_project_signed(1,old.base_revision.as_deref().unwrap(),admin.id,PIN).unwrap();
        let preview=call(None).unwrap();
        assert_eq!(preview["singleProject"]["createAfterDeletion"],true);
        let approve=||accept(&preview,&["createAfterDeletion"]);
        let result=call(approve()).unwrap();
        assert_eq!(result["projects"][0]["target"],2);
        let saved=db.load_snapshot_by_id(2).unwrap().unwrap();
        assert!(saved.stages==expected.stages && bytes(&saved.project).unwrap()==bytes(&expected.project).unwrap());
        assert!(db.load_snapshot_by_id(1).unwrap().is_none());
        assert!(call(approve()).is_err());
        assert!(run(&db,&admin,data.clone(),String::new(),None).unwrap_err().contains("строго более новая"));
        assert_eq!(db.verify_audit_log(admin.id,PIN,None).unwrap().invalid_events,0);
        counts.0+=1;counts.1+=saved.stages.len();counts.2+=done_count(&saved);
    }
    println!("PASS create after deletion. cards={} stages={} done={} no duplicates, old bulk blocked",counts.0,counts.1,counts.2);
}
