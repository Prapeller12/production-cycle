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
    assert!(one(&target,&staff,data.clone(),PASS.into(),1,None).is_err());
    let preview=one(&target,&a,data.clone(),PASS.into(),1,None).unwrap();
    assert_eq!(preview["summary"]["newProjects"],1);
    one(&target,&a,data.clone(),PASS.into(),1,accept(&preview,&[])).unwrap();
    assert!(one(&target,&a,data.clone(),PASS.into(),1,accept(&preview,&[])).is_err());
    let prior=target.load_snapshot_by_id(1).unwrap().unwrap();
    assert_eq!(prior.stages,source.stages);
    let mut changed=prior.clone();changed.stages[0].status=StageStatus::Hold;
    changed.stages[0].comment="Локальное примечание".into();changed.stages[0].deadline="2026-12-28".into();
    target.save_signed_snapshot(&changed,a.id,PIN,"Локальное изменение",None).unwrap();
    let preview=one(&target,&a,data.clone(),PASS.into(),1,None).unwrap();
    assert_eq!(preview["singleProject"]["fields"].as_array().unwrap().len(),2);
    for ids in [vec![],vec!["1:status","1:status"],vec!["1:title"]] {
        assert!(one(&target,&a,data.clone(),PASS.into(),1,accept(&preview,&ids)).is_err());
    }
    let mut wrong=accept(&preview,&["1:status"]).unwrap();
    wrong.3=false;
    assert!(one(&target,&a,data.clone(),PASS.into(),1,Some(wrong)).is_err());
    one(&target,&a,data.clone(),PASS.into(),1,accept(&preview,&["1:status"])).unwrap();
    assert!(one(&target,&a,data.clone(),PASS.into(),1,accept(&preview,&["1:deadline"])).is_err());
    let actual=target.load_snapshot_by_id(1).unwrap().unwrap();changed.stages[0].status=StageStatus::Work;
    assert_eq!(actual.stages,changed.stages);
    assert_eq!(target.list_projects().unwrap().len(),1);
    assert_eq!(target.list_audit_users().unwrap().len(),1);
    assert_eq!(target.verify_audit_log(a.id,PIN,None).unwrap().invalid_events,0);
    target.delete_project_signed(1,&actual.base_revision.unwrap(),a.id,PIN).unwrap();
    assert!(one(&target,&a,data,PASS.into(),1,None).is_err());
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
    let plan=one(&target,&a,data.clone(),String::new(),id,None).unwrap();
    let result=one(&target,&a,data.clone(),String::new(),id,accept(&plan,&[])).unwrap();
    let saved_id=result["projects"][0]["target"].as_i64().unwrap();
    let saved=target.load_snapshot_by_id(saved_id).unwrap().unwrap();
    assert_eq!(saved.stages,expected.stages);
    let i=saved.stages.iter().position(|v|v.status==StageStatus::Done).unwrap();
    let target_seq=saved.stages[i].seq;
    let mut modified=saved.clone();
    modified.stages[i].status=StageStatus::Work;
    modified.stages[i].deadline="2030-01-01".into();
    target.save_signed_snapshot(&modified,a.id,PIN,"Локальное уточнение сроков",None).unwrap();
    let preview=one(&target,&a,data.clone(),String::new(),id,None).unwrap();
    assert!(preview["singleProject"]["manual"]==true);
    one(&target,&a,data.clone(),String::new(),id,accept(&preview,&[&format!("{target_seq}:status")])).unwrap();
    let mid=target.load_snapshot_by_id(saved_id).unwrap().unwrap();
    assert_eq!(mid.stages[i].status,StageStatus::Done);assert_eq!(mid.stages[i].deadline,"2030-01-01");
    let next=one(&target,&a,data.clone(),String::new(),id,None).unwrap();
    one(&target,&a,data.clone(),String::new(),id,accept(&next,&[&format!("{target_seq}:deadline")])).unwrap();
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
fn reproduce_ambiguous_document_before_review(){
    let data=ambiguous_fixture();
    let src=single::read(&STANDARD.decode(&data).unwrap(),"",true).unwrap();
    let db=ProductionDb::memory().unwrap();
    let a=actor(&db,None);
    two_targets(&db,&a,&snapshot(&src.c,1).unwrap());
    let error=one(&db,&a,data,String::new(),1,None).unwrap_err();
    println!("REPRODUCED {error}");
    assert!(error.contains("неоднозначное совпадение проектов. Выполненных в файле: 21"));
    assert_eq!(db.list_projects().unwrap().len(),2);
}
