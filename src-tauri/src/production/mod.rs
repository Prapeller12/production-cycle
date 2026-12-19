use chrono::{Local, NaiveDate};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::Mutex};
#[cfg(not(feature = "server"))]
use tauri::State;
#[cfg(not(feature = "server"))]
use crate::infrastructure::network::NetworkRuntime;

const MIGRATION: &str = include_str!("../../migrations/001_production_cycle.sql");
pub(crate) const SCHEMA_VERSION: i64 = 9;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub const OUT_HEADER: [&str; 9] = [
    "Количество связей, поясняющих суть документа",
    "Регистрационный номер",
    "Дата",
    "Получатель исходящего",
    "Заголовок",
    "Подписант",
    "Срок исполнения",
    "Адресаты",
    "Ссылка",
];
pub const IN_HEADER: [&str; 8] = [
    "Количество связей, поясняющих суть документа",
    "Краткое содержание",
    "Рег. номер",
    "Дата регистрации",
    "Корреспондент",
    "Адресаты",
    "Срок исполнения",
    "Ссылка",
];

#[derive(Debug, thiserror::Error)]
pub enum ProductionError {
    #[error("{0}")]
    Validation(String),
    #[error("SQLite: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("Дата имеет неверный формат: {0}")]
    Date(String),
}
type Result<T> = std::result::Result<T, ProductionError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus { New, Work, Hold, Done }
impl StageStatus {
    pub(crate) fn as_str(self) -> &'static str { match self { Self::New=>"new", Self::Work=>"work", Self::Hold=>"hold", Self::Done=>"done" } }
    fn parse(v:&str) -> Result<Self> { match v { "new"=>Ok(Self::New), "work"=>Ok(Self::Work), "hold"=>Ok(Self::Hold), "done"=>Ok(Self::Done), _=>Err(ProductionError::Validation(format!("Неизвестный статус: {v}"))) } }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageVisualStatus { New, Work, Hold, Done, Overdue }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionProjectInput {
    // Omit an unassigned topic so pre-migration project signatures remain valid.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    pub name: String,
    pub order_no: String,
    pub initiator: String,
    pub executor: String,
    pub enterprise: String,
    pub start: String,
    pub deadline: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(PartialEq, Eq)]
pub struct ProductionStageInput {
    pub uid: String,
    pub seq: i64,
    pub sort: i64,
    pub parent_uid: Option<String>,
    pub title: String,
    pub executor: String,
    pub addressees: String,
    pub start: String,
    pub deadline: String,
    pub status: StageStatus,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionSnapshot {
    #[serde(default)]
    pub database_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<String>,
    pub project: ProductionProjectInput,
    pub stages: Vec<ProductionStageInput>,
    pub next_seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationIssue { pub field: Option<String>, pub code: String, pub message: String, pub entity_id: Option<String> }
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationResult { pub valid: bool, pub errors: Vec<ValidationIssue>, pub warnings: Vec<ValidationIssue> }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TxtExportBundle { pub outgoing_file_name:String, pub outgoing_text:String, pub incoming_file_name:String, pub incoming_text:String }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportCounts { pub total:usize, pub done:usize, pub work:usize, pub overdue:usize, pub new_count:usize, pub hold:usize, pub done_percent:u8, pub due_within_7_days:usize }
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportStageRow {
    pub stage:ProductionStageInput,
    pub depth:usize,
    pub visual_status:StageVisualStatus,
    pub days_remaining:i64,
    #[serde(default)]
    pub completion_confirmation:Option<crate::audit::CompletionConfirmation>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionReport {
    pub project:ProductionProjectInput,
    pub counts:ReportCounts,
    pub stages:Vec<ReportStageRow>,
    pub status:StageVisualStatus,
    pub project_days:i64,
    pub project_overdue:bool,
    pub overdue_held:usize,
    pub generated_at:String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    #[serde(default)]
    pub topic: String,
    pub project_id:i64,
    pub order_no:String,
    pub name:String,
    pub enterprise:String,
    pub deadline:String,
    pub updated_at:String,
    pub stage_count:usize,
    pub done_count:usize,
    pub done_percent:u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeadlineControlItem {
    pub project_id:i64,
    pub order_no:String,
    pub project_name:String,
    pub stage_uid:String,
    pub stage_reg_number:String,
    pub stage_title:String,
    pub executor:String,
    pub deadline:String,
    pub visual_status:StageVisualStatus,
    pub days_remaining:i64,
    pub risk_group:String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DictionaryKind { Enterprise, Executor, Initiator, ProjectName, StageTitle }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry { pub value:String, pub usage_count:usize, pub project_count:usize }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryReplaceResult { pub affected_project_rows:usize, pub affected_stage_rows:usize }

pub struct ProductionDb {
    pub(crate) conn: Mutex<Connection>,
    pub(crate) backup_dir: Option<PathBuf>,
}
fn has_unique_order_index(conn:&Connection)->Result<bool>{
    let mut stmt=conn.prepare("PRAGMA index_list('production_cycle')")?;let indexes=stmt.query_map([],|r|Ok((r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?.collect::<std::result::Result<Vec<_>,_>>()?;drop(stmt);
    for (name,unique) in indexes{if unique!=1{continue}let quoted=name.replace('"',"\"\"");let mut info=conn.prepare(&format!("PRAGMA index_info(\"{quoted}\")"))?;let columns=info.query_map([],|r|r.get::<_,String>(2))?.collect::<std::result::Result<Vec<_>,_>>()?;if columns==["order_no"]{return Ok(true)}}Ok(false)
}
fn allow_duplicate_orders(conn:&Connection)->Result<()>{
    if !has_unique_order_index(conn)?{return Ok(())}
    let migration="PRAGMA foreign_keys=OFF;PRAGMA legacy_alter_table=ON;BEGIN IMMEDIATE;ALTER TABLE production_cycle RENAME TO production_cycle_unique_legacy;CREATE TABLE production_cycle(id INTEGER PRIMARY KEY AUTOINCREMENT,order_no TEXT NOT NULL,root_reg_number TEXT NOT NULL,name TEXT NOT NULL,initiator TEXT NOT NULL,executor TEXT NOT NULL,enterprise TEXT NOT NULL,start_date TEXT NOT NULL,deadline TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);INSERT INTO production_cycle(id,order_no,root_reg_number,name,initiator,executor,enterprise,start_date,deadline,created_at,updated_at) SELECT id,order_no,root_reg_number,name,initiator,executor,enterprise,start_date,deadline,created_at,updated_at FROM production_cycle_unique_legacy;DROP TABLE production_cycle_unique_legacy;COMMIT;PRAGMA legacy_alter_table=OFF;PRAGMA foreign_keys=ON;CREATE INDEX IF NOT EXISTS idx_production_cycle_order ON production_cycle(order_no);";
    if let Err(error)=conn.execute_batch(migration){let _=conn.execute_batch("ROLLBACK;PRAGMA legacy_alter_table=OFF;PRAGMA foreign_keys=ON;");return Err(error.into())}Ok(())
}
fn table_exists(conn:&Connection,name:&str)->Result<bool>{
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",[name],|row|row.get(0))?)
}
pub(crate) fn table_has_column(conn:&Connection,table:&str,column:&str)->Result<bool>{
    if !table_exists(conn,table)?{return Ok(false)}
    let quoted=table.replace('"',"\"\"");
    let mut stmt=conn.prepare(&format!("PRAGMA table_info(\"{quoted}\")"))?;
    let columns=stmt.query_map([],|row|row.get::<_,String>(1))?.collect::<std::result::Result<Vec<_>,_>>()?;
    Ok(columns.iter().any(|name|name==column))
}
fn schema_needs_migration(conn:&Connection)->Result<bool>{
    if !table_exists(conn,"production_cycle")?{return Ok(false)}
    let version:i64=conn.query_row("PRAGMA user_version",[],|row|row.get(0))?;
    Ok(version<SCHEMA_VERSION
        || !table_has_column(conn,"production_cycle","topic")?
        || !table_has_column(conn,"production_cycle","deleted_at")?
        || !table_has_column(conn,"production_stage","comment")?
        || !table_has_column(conn,"audit_event","changes_json")?
        || has_unique_order_index(conn)?)
}
fn ensure_supported_schema(conn:&Connection)->Result<()> {
    let version:i64=conn.query_row("PRAGMA user_version",[],|row|row.get(0))?;
    if version>SCHEMA_VERSION{return Err(ProductionError::Validation(format!("База создана более новой версией программы: схема {version}, поддерживается {SCHEMA_VERSION}. Используйте актуальную версию приложения.")))}
    Ok(())
}
pub(crate) fn initialize_schema(conn:&Connection)->Result<()> {
    ensure_supported_schema(conn)?;
    #[cfg(feature="server")]
    if crate::split_store::attached(conn)? {return Ok(());}
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    conn.execute_batch(MIGRATION)?;
    let mut stmt=conn.prepare("PRAGMA table_info(production_stage)")?;
    let columns=stmt.query_map([],|row|row.get::<_,String>(1))?.collect::<std::result::Result<Vec<_>,_>>()?;
    drop(stmt);
    if !columns.iter().any(|name|name=="comment") {conn.execute_batch("ALTER TABLE production_stage ADD COLUMN comment TEXT NOT NULL DEFAULT '';")?;}
    allow_duplicate_orders(conn)?;
    if !table_has_column(conn, "production_cycle", "topic")? {
        conn.execute_batch("ALTER TABLE production_cycle ADD COLUMN topic TEXT NOT NULL DEFAULT ''")?;
    }
    if !table_has_column(conn, "production_cycle", "deleted_at")? {
        conn.execute_batch("ALTER TABLE production_cycle ADD COLUMN deleted_at TEXT NULL")?;
    }
    crate::audit::initialize_audit_schema(conn).map_err(ProductionError::Validation)?;
    {
        conn.execute_batch(include_str!("../../migrations/006_db_exchange.sql"))?;
        conn.execute_batch(include_str!("../../migrations/009_exchange_history.sql"))?;
    }
    conn.pragma_update(None,"user_version",SCHEMA_VERSION)?;
    Ok(())
}
impl ProductionDb {
    pub fn open(path:&Path) -> Result<Self> {
        Self::open_with_backup_dir(path,None)
    }
    pub fn open_with_backup_dir(path:&Path,backup_dir_override:Option<PathBuf>) -> Result<Self> {
        let existed=path.is_file()&&std::fs::metadata(path).map(|value|value.len()>0).unwrap_or(false);
        crate::vault::check_store_marker(path).map_err(ProductionError::Validation)?;
        crate::vault::migrate_plain(path).map_err(ProductionError::Validation)?;
        let conn=crate::vault::open(path, OpenFlags::default()).map_err(ProductionError::Validation)?;
        ensure_supported_schema(&conn)?;
        if backup_dir_override.is_none(){if let Some(parent)=path.parent(){crate::vault::protect_backup_history(&parent.join("backups")).map_err(ProductionError::Validation)?;}}
        let backup_dir=backup_dir_override.or_else(||path.parent().map(|parent|parent.join("backups")));
        if existed&&schema_needs_migration(&conn)?{
            if let Some(dir)=backup_dir.as_deref(){crate::backup::create_backup_from_connection(&conn,dir,"before-migration",true).map_err(ProductionError::Validation)?;}
        }
        initialize_schema(&conn)?;
        crate::vault::mark_store(path).map_err(ProductionError::Validation)?;
        Ok(Self{conn:Mutex::new(conn),backup_dir})
    }
    pub(crate) fn export_database(&self,path:&Path)->Result<()> {
        if path.exists(){std::fs::remove_file(path).map_err(|e|ProductionError::Validation(e.to_string()))?;}
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        crate::vault::backup(&conn,path).map_err(ProductionError::Validation)?;
        Ok(())
    }
    pub(crate) fn restore_database(&self,path:&Path)->Result<()> {
        let source=crate::vault::read(path).map_err(ProductionError::Validation)?;
        ensure_supported_schema(&source)?;drop(source);
        let mut conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        crate::vault::restore(&mut conn,path).map_err(ProductionError::Validation)?;
        initialize_schema(&conn)?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn memory() -> Result<Self> {
        let conn=Connection::open_in_memory()?;
        initialize_schema(&conn)?;
        Ok(Self{conn:Mutex::new(conn),backup_dir:None})
    }
    pub fn save_snapshot(&self, snapshot:&ProductionSnapshot) -> Result<i64> {
        let validation=validate_snapshot(snapshot)?;
        if !validation.valid { return Err(ProductionError::Validation("Проект не прошёл валидацию".into())); }
        let mut conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        let tx=conn.transaction()?;
        let project_id=save_snapshot_tx(&tx,snapshot)?;
        tx.commit()?;
        Ok(project_id)
    }
    pub fn load_snapshot(&self, order_no:&str) -> Result<Option<ProductionSnapshot>> {
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        load_snapshot_conn(&conn,order_no)
    }
    pub fn load_snapshot_by_id(&self,project_id:i64)->Result<Option<ProductionSnapshot>>{
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;load_snapshot_by_id_conn(&conn,project_id)
    }
    pub fn list_projects(&self) -> Result<Vec<ProjectSummary>> {
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        let mut stmt=conn.prepare(
            "SELECT c.id,c.order_no,c.name,c.enterprise,c.deadline,c.updated_at,COUNT(s.id),COALESCE(SUM(CASE WHEN s.status='done' THEN 1 ELSE 0 END),0),c.topic \
             FROM production_cycle c LEFT JOIN production_stage s ON s.cycle_id=c.id \
             WHERE c.deleted_at IS NULL GROUP BY c.id ORDER BY c.updated_at DESC,c.order_no"
        )?;
        let rows=stmt.query_map([],|r|{
            let stage_count:i64=r.get(6)?;let done_count:i64=r.get(7)?;
            let done_percent=if stage_count>0{((done_count*100+stage_count/2)/stage_count) as u8}else{0};
            Ok(ProjectSummary{topic:r.get(8)?,project_id:r.get(0)?,order_no:r.get(1)?,name:r.get(2)?,enterprise:r.get(3)?,deadline:r.get(4)?,updated_at:r.get(5)?,stage_count:stage_count as usize,done_count:done_count as usize,done_percent})
        })?;
        rows.collect::<std::result::Result<Vec<_>,_>>().map_err(ProductionError::from)
    }
    pub fn list_deadline_control(&self,today:NaiveDate)->Result<Vec<DeadlineControlItem>>{
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        let mut stmt=conn.prepare(
            "SELECT c.id,c.order_no,c.name,s.uid,s.reg_number,s.title,s.executor,s.start_date,s.deadline,s.status \
             FROM production_stage s JOIN production_cycle c ON c.id=s.cycle_id WHERE c.deleted_at IS NULL AND s.status<>'done'"
        )?;
        let rows=stmt.query_map([],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,String>(5)?,row.get::<_,String>(6)?,row.get::<_,String>(7)?,row.get::<_,String>(8)?,row.get::<_,String>(9)?)))?;
        let mut items=Vec::new();
        for row in rows{
            let (project_id,order_no,project_name,stage_uid,stage_reg_number,stage_title,executor,start,deadline,status)=row?;
            let deadline_date=parse_date(&deadline)?;let days=(deadline_date-today).num_days();let parsed_status=StageStatus::parse(&status)?;
            let visual=visual_status(parsed_status,today,parse_date(&start)?,deadline_date);
            let risk_group=if parsed_status==StageStatus::Hold&&days<0{"held_overdue"}else if days<0{"overdue"}else if days==0{"today"}else if days<=7{"next_7_days"}else{continue};
            items.push(DeadlineControlItem{project_id,order_no,project_name,stage_uid,stage_reg_number,stage_title,executor,deadline,visual_status:visual,days_remaining:days,risk_group:risk_group.into()});
        }
        let rank=|value:&str|match value{"held_overdue"=>0,"overdue"=>1,"today"=>2,"next_7_days"=>3,_=>4};
        items.sort_by(|a,b|(rank(&a.risk_group),a.deadline.as_str(),a.order_no.as_str(),a.stage_reg_number.as_str()).cmp(&(rank(&b.risk_group),b.deadline.as_str(),b.order_no.as_str(),b.stage_reg_number.as_str())));
        Ok(items)
    }
    pub fn list_dictionary(&self,kind:DictionaryKind)->Result<Vec<DictionaryEntry>>{
        let conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;
        let sql=match kind{
            DictionaryKind::Enterprise=>"SELECT value,COUNT(*),COUNT(DISTINCT cycle_id) FROM (SELECT id cycle_id,enterprise value FROM production_cycle WHERE deleted_at IS NULL UNION ALL SELECT s.cycle_id,s.addressees FROM production_stage s JOIN production_cycle c ON c.id=s.cycle_id WHERE c.deleted_at IS NULL) WHERE TRIM(value)<>'' GROUP BY value ORDER BY value",
            DictionaryKind::Executor=>"SELECT value,COUNT(*),COUNT(DISTINCT cycle_id) FROM (SELECT id cycle_id,executor value FROM production_cycle WHERE deleted_at IS NULL UNION ALL SELECT s.cycle_id,s.executor FROM production_stage s JOIN production_cycle c ON c.id=s.cycle_id WHERE c.deleted_at IS NULL) WHERE TRIM(value)<>'' GROUP BY value ORDER BY value",
            DictionaryKind::Initiator=>"SELECT initiator,COUNT(*),COUNT(*) FROM production_cycle WHERE deleted_at IS NULL AND TRIM(initiator)<>'' GROUP BY initiator ORDER BY initiator",
            DictionaryKind::ProjectName=>"SELECT name,COUNT(*),COUNT(*) FROM production_cycle WHERE deleted_at IS NULL AND TRIM(name)<>'' GROUP BY name ORDER BY name",
            DictionaryKind::StageTitle=>"SELECT s.title,COUNT(*),COUNT(DISTINCT s.cycle_id) FROM production_stage s JOIN production_cycle c ON c.id=s.cycle_id WHERE c.deleted_at IS NULL AND TRIM(s.title)<>'' GROUP BY title ORDER BY title",
        };
        let mut stmt=conn.prepare(sql)?;let rows=stmt.query_map([],|r|Ok(DictionaryEntry{value:r.get(0)?,usage_count:r.get::<_,i64>(1)? as usize,project_count:r.get::<_,i64>(2)? as usize}))?;
        rows.collect::<std::result::Result<Vec<_>,_>>().map_err(ProductionError::from)
    }
    pub fn replace_dictionary_value(&self,kind:DictionaryKind,from_value:&str,to_value:&str)->Result<DictionaryReplaceResult>{
        let from=clean(from_value);let to=clean(to_value);
        if from.is_empty()||to.is_empty(){return Err(ProductionError::Validation("Старое и новое наименование должны быть заполнены.".into()));}
        if has_tsv_breaker(&to){return Err(ProductionError::Validation("Новое наименование не должно содержать TAB или перенос строки.".into()));}
        if from==to{return Err(ProductionError::Validation("Новое наименование совпадает с текущим.".into()));}
        let mut conn=self.conn.lock().map_err(|_|ProductionError::Validation("База данных занята".into()))?;let tx=conn.transaction()?;let now=Local::now().to_rfc3339();
        let (project_sql,stage_sql,touch_sql)=match kind{
            DictionaryKind::Enterprise=>(Some("UPDATE production_cycle SET enterprise=?1,updated_at=?3 WHERE deleted_at IS NULL AND enterprise=?2"),Some("UPDATE production_stage SET addressees=?1,updated_at=?3 WHERE addressees=?2 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)"),Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE addressees=?2)")),
            DictionaryKind::Executor=>(Some("UPDATE production_cycle SET executor=?1,updated_at=?3 WHERE deleted_at IS NULL AND executor=?2"),Some("UPDATE production_stage SET executor=?1,updated_at=?3 WHERE deleted_at IS NULL AND executor=?2"),Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE executor=?2)")),
            DictionaryKind::Initiator=>(Some("UPDATE production_cycle SET initiator=?1,updated_at=?3 WHERE deleted_at IS NULL AND initiator=?2"),None,None),
            DictionaryKind::ProjectName=>(Some("UPDATE production_cycle SET name=?1,updated_at=?3 WHERE deleted_at IS NULL AND name=?2"),None,None),
            DictionaryKind::StageTitle=>(None,Some("UPDATE production_stage SET title=?1,updated_at=?3 WHERE title=?2 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)"),Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE title=?2)")),
        };
        if let Some(sql)=stage_sql{if let Some(touch)=touch_sql{tx.execute(touch,params![now,from])?;}let stage_rows=tx.execute(sql,params![to,from,now])?;let project_rows=if let Some(sql)=project_sql{tx.execute(sql,params![to,from,now])?}else{0};tx.commit()?;return Ok(DictionaryReplaceResult{affected_project_rows:project_rows,affected_stage_rows:stage_rows});}
        let project_rows=if let Some(sql)=project_sql{tx.execute(sql,params![to,from,now])?}else{0};tx.commit()?;Ok(DictionaryReplaceResult{affected_project_rows:project_rows,affected_stage_rows:0})
    }
}

fn clean(v:&str)->String{v.trim().to_string()}
fn has_tsv_breaker(v:&str)->bool{v.contains('\t')||v.contains('\r')||v.contains('\n')}
fn parse_date(v:&str)->Result<NaiveDate>{NaiveDate::parse_from_str(v,"%Y-%m-%d").map_err(|_|ProductionError::Date(v.into()))}
fn format_date(v:&str,fmt:&str)->Result<String>{Ok(parse_date(v)?.format(fmt).to_string())}
fn issue(field:&str,code:&str,message:&str,entity:Option<&str>)->ValidationIssue{ValidationIssue{field:Some(field.into()),code:code.into(),message:message.into(),entity_id:entity.map(str::to_string)}}

pub fn validate_snapshot(snapshot:&ProductionSnapshot)->Result<ValidationResult>{
    let mut r=ValidationResult::default();
    let p=&snapshot.project;
    if p.topic.chars().count() > 120 || p.topic.chars().any(char::is_control) {
        r.errors.push(issue("Тематика", "INVALID_TOPIC", "Введите тематику одной строкой до 120 символов.", None));
    }
    let fields=[("Название проекта",p.name.as_str()),("Номер заказа",p.order_no.as_str()),("Инициатор",p.initiator.as_str()),("Исполнитель",p.executor.as_str()),("Предприятие",p.enterprise.as_str()),("Начало",p.start.as_str()),("Срок исполнения",p.deadline.as_str())];
    for (name,v) in fields { if clean(v).is_empty(){r.errors.push(issue(name,"REQUIRED",&format!("Поле «{name}» обязательно."),None));} else if has_tsv_breaker(v){r.errors.push(issue(name,"TSV_BREAKER",&format!("Поле «{name}» содержит TAB/перенос строки."),None));} }
    if !p.start.is_empty()&&!p.deadline.is_empty(){match(parse_date(&p.start),parse_date(&p.deadline)){(Ok(a),Ok(b)) if a>b=>r.errors.push(issue("Срок исполнения","DATE_ORDER","Дата начала проекта не может быть позже срока исполнения.",None)),(Err(_),_)|(_,Err(_))=>r.errors.push(issue("Дата","DATE_FORMAT","Используйте формат YYYY-MM-DD.",None)),_=>{}}}
    let mut uids=HashSet::new();let mut seqs=HashSet::new();
    for s in &snapshot.stages {
        if !uids.insert(s.uid.clone()){r.errors.push(issue("uid","DUPLICATE_UID","Повторяющийся UID этапа.",Some(&s.uid)));}
        if !(1..=MAX_SAFE_INTEGER).contains(&s.seq){r.errors.push(issue("seq","INVALID_SEQ","Порядковый номер этапа должен быть положительным безопасным целым числом.",Some(&s.uid)));}
        if !seqs.insert(s.seq){r.errors.push(issue("seq","DUPLICATE_SEQ","Повторяющийся порядковый номер этапа.",Some(&s.uid)));}
        for (name,v) in [("Название этапа",s.title.as_str()),("Исполнитель",s.executor.as_str()),("Адресаты",s.addressees.as_str()),("Начало",s.start.as_str()),("Срок исполнения",s.deadline.as_str())] { if clean(v).is_empty(){r.errors.push(issue(name,"REQUIRED",&format!("Поле «{name}» обязательно."),Some(&s.uid)));} else if has_tsv_breaker(v){r.errors.push(issue(name,"TSV_BREAKER",&format!("Поле «{name}» содержит TAB/перенос строки."),Some(&s.uid)));} }
        if !s.start.is_empty()&&!s.deadline.is_empty(){match(parse_date(&s.start),parse_date(&s.deadline)){(Ok(a),Ok(b)) if a>b=>r.errors.push(issue("Срок исполнения","DATE_ORDER","Дата начала этапа не может быть позже срока исполнения.",Some(&s.uid))),(Err(_),_)|(_,Err(_))=>r.errors.push(issue("Дата","DATE_FORMAT","Используйте формат YYYY-MM-DD.",Some(&s.uid))),_=>{}}}
    }
    let max_seq=snapshot.stages.iter().map(|stage|stage.seq).max().unwrap_or(0);
    if !(1..=MAX_SAFE_INTEGER).contains(&snapshot.next_seq)||snapshot.next_seq<=max_seq{r.errors.push(issue("nextSeq","INVALID_NEXT_SEQ","Счётчик следующего этапа должен быть безопасным целым числом и превышать все номера этапов.",None));}
    let uid_set:HashSet<_>=snapshot.stages.iter().map(|s|s.uid.as_str()).collect();
    for s in &snapshot.stages {if let Some(parent)=s.parent_uid.as_deref(){if parent==s.uid{r.errors.push(issue("Головной этап / основной проект","SELF_PARENT","Этап не может быть выбран в качестве собственного головного этапа.",Some(&s.uid)));}else if !uid_set.contains(parent){r.errors.push(issue("Головной этап / основной проект","MISSING_PARENT","Головной этап не найден.",Some(&s.uid)));}}}
    if has_cycle(&snapshot.stages){r.errors.push(issue("Головной этап / основной проект","CYCLE","Обнаружен цикл в иерархии этапов.",None));}
    if snapshot.stages.is_empty(){r.warnings.push(issue("Этапы","NO_STAGES","Проект не содержит этапов.",None));}
    r.valid=r.errors.is_empty();
    Ok(r)
}

fn has_cycle(stages:&[ProductionStageInput])->bool{
    let parents:HashMap<&str,Option<&str>>=stages.iter().map(|s|(s.uid.as_str(),s.parent_uid.as_deref())).collect();
    let mut finished=HashSet::new();
    for s in stages {let mut seen=HashSet::new();let mut cur=Some(s.uid.as_str());while let Some(id)=cur{if finished.contains(id){break}if !seen.insert(id){return true;}cur=parents.get(id).copied().flatten();}finished.extend(seen);}
    false
}

pub fn preorder(stages:&[ProductionStageInput])->Vec<(ProductionStageInput,usize)>{
    let mut children:HashMap<Option<&str>,Vec<&ProductionStageInput>>=HashMap::new();
    for s in stages {children.entry(s.parent_uid.as_deref()).or_default().push(s);}
    for values in children.values_mut(){values.sort_by_key(|s|(s.sort,s.seq));}
    let mut pending=Vec::new();let mut out=Vec::new();let mut visited=HashSet::new();
    if let Some(roots)=children.get(&None){pending.extend(roots.iter().rev().map(|stage|(*stage,0)));}
    while let Some((stage,depth))=pending.pop(){
        if !visited.insert(stage.uid.as_str()){continue}
        out.push((stage.clone(),depth));
        if let Some(items)=children.get(&Some(stage.uid.as_str())){pending.extend(items.iter().rev().map(|child|(*child,depth+1)));}
    }
    out
}
fn child_count(stages:&[ProductionStageInput],parent:Option<&str>)->usize{stages.iter().filter(|s|s.parent_uid.as_deref()==parent).count()}
fn stage_reg(order_no:&str,seq:i64)->String{format!("{}-{seq:03}",clean(order_no))}

pub fn visual_status(status:StageStatus,today:NaiveDate,start:NaiveDate,deadline:NaiveDate)->StageVisualStatus{
    if status==StageStatus::Done{return StageVisualStatus::Done;}if status==StageStatus::Hold{return StageVisualStatus::Hold;}if today<start{return StageVisualStatus::New;}if today>deadline{return StageVisualStatus::Overdue;}if status==StageStatus::New{return StageVisualStatus::New;}StageVisualStatus::Work
}

pub fn build_txt_export(snapshot:&ProductionSnapshot)->Result<TxtExportBundle>{
    let validation=validate_snapshot(snapshot)?;if !validation.valid{return Err(ProductionError::Validation("Проект не прошёл валидацию".into()));}
    let p=&snapshot.project;let mut out=OUT_HEADER.join("\t");out.push_str("\r\n");
    let outgoing=[child_count(&snapshot.stages,None).to_string(),clean(&p.order_no),format_date(&p.start,"%d.%m.%y")?,clean(&p.executor),clean(&p.name),clean(&p.initiator),format_date(&p.deadline,"%d.%m.%Y")?,clean(&p.enterprise),String::new()];out.push_str(&outgoing.join("\t"));out.push_str("\r\n");
    let mut incoming=IN_HEADER.join("\t");incoming.push_str("\r\n");
    for (s,_) in preorder(&snapshot.stages){let row=[child_count(&snapshot.stages,Some(&s.uid)).to_string(),clean(&s.title),stage_reg(&p.order_no,s.seq),format_date(&s.start,"%d.%m.%Y")?,clean(&s.executor),clean(&s.addressees),format_date(&s.deadline,"%d.%m.%Y")?,String::new()];incoming.push_str(&row.join("\t"));incoming.push_str("\r\n");}
    Ok(TxtExportBundle{outgoing_file_name:format!("Список исх. Заказ {}.txt",clean(&p.order_no)),outgoing_text:out,incoming_file_name:format!("Список вхд. Заказ {}.txt",clean(&p.order_no)),incoming_text:incoming})
}

pub fn build_report(snapshot:&ProductionSnapshot,today:NaiveDate)->Result<ProductionReport>{
    let validation=validate_snapshot(snapshot)?;if !validation.valid{return Err(ProductionError::Validation("Проект не прошёл валидацию".into()));}
    let mut counts=ReportCounts{total:snapshot.stages.len(),done:0,work:0,overdue:0,new_count:0,hold:0,done_percent:0,due_within_7_days:0};let mut rows=Vec::new();let mut overdue_held=0;
    for (s,depth) in preorder(&snapshot.stages){let deadline=parse_date(&s.deadline)?;let vs=visual_status(s.status,today,parse_date(&s.start)?,deadline);let days=(deadline-today).num_days();match vs{StageVisualStatus::Done=>counts.done+=1,StageVisualStatus::Work=>counts.work+=1,StageVisualStatus::Overdue=>counts.overdue+=1,StageVisualStatus::New=>counts.new_count+=1,StageVisualStatus::Hold=>counts.hold+=1}if vs!=StageVisualStatus::Done&&vs!=StageVisualStatus::Overdue&&days>=0&&days<=7{counts.due_within_7_days+=1;}if vs==StageVisualStatus::Hold&&days<0{overdue_held+=1;}rows.push(ReportStageRow{stage:s,depth,visual_status:vs,days_remaining:days,completion_confirmation:None});}
    if counts.total>0{counts.done_percent=((counts.done*100+counts.total/2)/counts.total) as u8;}
    let project_start=parse_date(&snapshot.project.start)?;let project_deadline=parse_date(&snapshot.project.deadline)?;let project_days=(project_deadline-today).num_days();
    let status=if !snapshot.stages.is_empty()&&snapshot.stages.iter().all(|s|s.status==StageStatus::Done){StageVisualStatus::Done}else if counts.overdue>0{StageVisualStatus::Overdue}else if today<project_start{StageVisualStatus::New}else{StageVisualStatus::Work};
    let project_overdue=status!=StageVisualStatus::Done&&project_days<0;
    Ok(ProductionReport{project:snapshot.project.clone(),counts,stages:rows,status,project_days,project_overdue,overdue_held,generated_at:Local::now().to_rfc3339()})
}

pub(crate) fn save_snapshot_tx(tx:&Transaction<'_>,snapshot:&ProductionSnapshot)->Result<i64> {
    let previous=validated_previous(tx,snapshot)?;
    // A project save rewrites all rows for the parent links. Keep per-stage
    // timestamps independent from that physical rewrite, including for children.
    let mut prior=HashMap::new();
    if let Some(id)=snapshot.database_id {
        let mut q=tx.prepare("SELECT uid,created_at,updated_at FROM production_stage WHERE cycle_id=?")?;
        let mut rows=q.query([id])?;
        while let Some(row)=rows.next()? {
            prior.insert(row.get::<_,String>(0)?,(row.get::<_,String>(1)?,row.get::<_,String>(2)?));
        }
    }
    let old: HashMap<_,_>=previous.iter().flat_map(|v|v.stages.iter()).map(|s|(s.uid.as_str(),s)).collect();
    let now=Local::now().to_rfc3339();
    let cycle_id=if let Some(id)=snapshot.database_id{let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM production_cycle WHERE id=?1 AND deleted_at IS NULL)",[id],|r|r.get(0))?;if !exists{return Err(ProductionError::Validation("Проект удалён или больше не найден в базе данных.".into()))}tx.execute("UPDATE production_cycle SET order_no=?1,root_reg_number=?1,name=?2,initiator=?3,executor=?4,enterprise=?5,start_date=?6,deadline=?7,updated_at=?8,topic=?10 WHERE id=?9",params![clean(&snapshot.project.order_no),clean(&snapshot.project.name),clean(&snapshot.project.initiator),clean(&snapshot.project.executor),clean(&snapshot.project.enterprise),snapshot.project.start,snapshot.project.deadline,now,id,snapshot.project.topic.trim()])?;tx.execute("DELETE FROM production_stage WHERE cycle_id=?1",[id])?;id}else{tx.execute("INSERT INTO production_cycle(order_no,root_reg_number,name,initiator,executor,enterprise,start_date,deadline,created_at,updated_at,topic) VALUES(?1,?1,?2,?3,?4,?5,?6,?7,?8,?8,?9)",params![clean(&snapshot.project.order_no),clean(&snapshot.project.name),clean(&snapshot.project.initiator),clean(&snapshot.project.executor),clean(&snapshot.project.enterprise),snapshot.project.start,snapshot.project.deadline,now,snapshot.project.topic.trim()])?;tx.last_insert_rowid()};
    let mut id_by_uid=HashMap::<String,i64>::new();
    for (s,_) in preorder(&snapshot.stages) {
        let parent_id=s.parent_uid.as_ref().and_then(|u|id_by_uid.get(u)).copied();
        let (created,updated)=match prior.get(&s.uid) {
            Some((created,updated)) if old.get(s.uid.as_str()).copied()==Some(&s) => (created,updated),
            Some((created,_)) => (created,&now),
            None => (&now,&now),
        };
        tx.execute("INSERT INTO production_stage(cycle_id,uid,seq,reg_number,parent_stage_id,sort_order,title,executor,addressees,start_date,deadline,status,comment,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",params![cycle_id,s.uid,s.seq,stage_reg(&snapshot.project.order_no,s.seq),parent_id,s.sort,clean(&s.title),clean(&s.executor),clean(&s.addressees),s.start,s.deadline,s.status.as_str(),clean(&s.comment),created,updated])?;
        id_by_uid.insert(s.uid,tx.last_insert_rowid());
    }
    Ok(cycle_id)
}

fn load_snapshot_conn(conn:&Connection,order_no:&str)->Result<Option<ProductionSnapshot>>{
    let id=conn.query_row("SELECT id FROM production_cycle WHERE order_no=?1 AND deleted_at IS NULL ORDER BY updated_at DESC,id DESC LIMIT 1",[clean(order_no)],|r|r.get(0)).optional()?;match id{Some(id)=>load_snapshot_by_id_conn(conn,id),None=>Ok(None)}
}
// Raw imports can come from versions before there was a deletion marker.
pub(crate) fn project_is_deleted(conn:&Connection,project_id:i64)->Result<bool>{
    if !table_has_column(conn,"production_cycle","deleted_at")? { return Ok(false); }
    Ok(conn.query_row("SELECT deleted_at IS NOT NULL FROM production_cycle WHERE id=?1",[project_id],|row|row.get(0)).optional()?.unwrap_or(false))
}
pub(crate) fn load_snapshot_by_id_conn(conn:&Connection,project_id:i64)->Result<Option<ProductionSnapshot>>{
    if project_is_deleted(conn,project_id)? {return Ok(None);}
    load_snapshot_for_audit(conn,project_id)
}
pub(crate) fn load_snapshot_for_audit(conn:&Connection,project_id:i64)->Result<Option<ProductionSnapshot>>{
    let project_sql=if table_has_column(conn,"production_cycle","topic")?{"SELECT id,name,order_no,initiator,executor,enterprise,start_date,deadline,topic FROM production_cycle WHERE id=?1"}else{"SELECT id,name,order_no,initiator,executor,enterprise,start_date,deadline,'' FROM production_cycle WHERE id=?1"};
    let project=conn.query_row(project_sql,[project_id],|r|Ok((r.get::<_,i64>(0)?,ProductionProjectInput{topic:r.get(8)?,name:r.get(1)?,order_no:r.get(2)?,initiator:r.get(3)?,executor:r.get(4)?,enterprise:r.get(5)?,start:r.get(6)?,deadline:r.get(7)?}))).optional()?;let Some((cycle_id,project))=project else{return Ok(None)};
    let stage_sql=if table_has_column(conn,"production_stage","comment")?{"SELECT id,uid,seq,sort_order,parent_stage_id,title,executor,addressees,start_date,deadline,status,comment FROM production_stage WHERE cycle_id=?1 ORDER BY seq"}else{"SELECT id,uid,seq,sort_order,parent_stage_id,title,executor,addressees,start_date,deadline,status,'' FROM production_stage WHERE cycle_id=?1 ORDER BY seq"};
    let mut stmt=conn.prepare(stage_sql)?;let rows=stmt.query_map([cycle_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,Option<i64>>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,String>(10)?,r.get::<_,String>(11)?)))?;let mut raw=Vec::new();let mut uid_by_id=HashMap::new();for row in rows{let v=row?;uid_by_id.insert(v.0,v.1.clone());raw.push(v)}let mut stages=Vec::new();let mut max_seq=0;for (_id,uid,seq,sort,parent,title,executor,addressees,start,deadline,status,comment) in raw{if !(1..MAX_SAFE_INTEGER).contains(&seq){return Err(ProductionError::Validation("В базе обнаружен недопустимый порядковый номер этапа.".into()))}max_seq=max_seq.max(seq);stages.push(ProductionStageInput{uid,seq,sort,parent_uid:parent.and_then(|p|uid_by_id.get(&p).cloned()),title,executor,addressees,start,deadline,status:StageStatus::parse(&status)?,comment});}
    let mut snapshot=ProductionSnapshot{database_id:Some(cycle_id),base_revision:None,project,stages,next_seq:max_seq+1};
    snapshot.base_revision=Some(snapshot_revision(&snapshot)?);
    Ok(Some(snapshot))
}

// A revision describes the persisted project, rather than the client's edited
// form. It has no database migration or clock-resolution dependency.
fn snapshot_revision(snapshot:&ProductionSnapshot)->Result<String>{
    let mut content=snapshot.clone();content.base_revision=None;
    let bytes=serde_json::to_vec(&content).map_err(|error|ProductionError::Validation(error.to_string()))?;
    Ok(format!("{:x}",Sha256::digest(bytes)))
}

pub(crate) fn validate_snapshot_revision(conn:&Connection,snapshot:&ProductionSnapshot)->Result<()>{
    validated_previous(conn,snapshot).map(|_|())
}
fn validated_previous(conn:&Connection,snapshot:&ProductionSnapshot)->Result<Option<ProductionSnapshot>>{
    let Some(project_id)=snapshot.database_id else{return Ok(None)};
    let current=load_snapshot_by_id_conn(conn,project_id)?.ok_or_else(||ProductionError::Validation("Проект удалён или больше не найден в базе данных.".into()))?;
    if snapshot.base_revision.as_deref()!=current.base_revision.as_deref(){
        return Err(ProductionError::Validation("Проект изменён другим пользователем или восстановлен из резервной копии. Ваши изменения не записаны. Сохраните текущий черновик и повторно откройте актуальную версию проекта перед сохранением.".into()))
    }
    Ok(Some(current))
}

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_validate(snapshot:ProductionSnapshot)->std::result::Result<ValidationResult,String>{validate_snapshot(&snapshot).map_err(|e|e.to_string())}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_save_snapshot(snapshot:ProductionSnapshot,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<i64,String>{network.with_write(&db,||db.save_snapshot(&snapshot).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_load_snapshot(order_no:String,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<Option<ProductionSnapshot>,String>{network.with_read(&db,||db.load_snapshot(&order_no).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_load_snapshot_by_id(project_id:i64,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<Option<ProductionSnapshot>,String>{network.with_read(&db,||db.load_snapshot_by_id(project_id).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_list_projects(db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<Vec<ProjectSummary>,String>{network.with_read(&db,||db.list_projects().map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_list_deadline_control(db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<Vec<DeadlineControlItem>,String>{network.with_read(&db,||db.list_deadline_control(Local::now().date_naive()).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_list_dictionary(kind:DictionaryKind,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<Vec<DictionaryEntry>,String>{network.with_read(&db,||db.list_dictionary(kind).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_replace_dictionary_value(kind:DictionaryKind,from_value:String,to_value:String,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<DictionaryReplaceResult,String>{network.with_write(&db,||db.replace_dictionary_value(kind,&from_value,&to_value).map_err(|e|e.to_string()))}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_export_txt(snapshot:ProductionSnapshot)->std::result::Result<TxtExportBundle,String>{build_txt_export(&snapshot).map_err(|e|e.to_string())}
#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn production_get_management_report(snapshot:ProductionSnapshot,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>)->std::result::Result<ProductionReport,String>{
    network.with_read(&db,||{let mut report=build_report(&snapshot,Local::now().date_naive()).map_err(|e|e.to_string())?;
    if let Some(project_id)=snapshot.database_id{crate::audit::attach_completion_confirmations(&db,project_id,&mut report)?;}Ok(report)})
}

#[cfg(test)]
mod tests{
    use super::*;
    fn sample()->ProductionSnapshot{ProductionSnapshot{database_id:None,base_revision:None,project:ProductionProjectInput{topic:String::new(),name:"Изделие".into(),order_no:"916".into(),initiator:"Инициатор".into(),executor:"Исполнитель".into(),enterprise:"Предприятие".into(),start:"2026-09-01".into(),deadline:"2026-10-01".into()},stages:vec![ProductionStageInput{uid:"a".into(),seq:1,sort:1,parent_uid:None,title:"A".into(),executor:"E".into(),addressees:"A".into(),start:"2026-09-01".into(),deadline:"2026-09-20".into(),status:StageStatus::Work,comment:"Контрольный комментарий".into()},ProductionStageInput{uid:"b".into(),seq:2,sort:1,parent_uid:Some("a".into()),title:"B".into(),executor:"E".into(),addressees:"A".into(),start:"2026-09-02".into(),deadline:"2026-09-18".into(),status:StageStatus::Done,comment:String::new()}],next_seq:3}}
    #[test]fn txt_contract_and_empty_link(){let b=build_txt_export(&sample()).unwrap();assert_eq!(OUT_HEADER.len(),9);assert_eq!(IN_HEADER.len(),8);let incoming:Vec<_>=b.incoming_text.split("\r\n").collect();assert!(incoming[1].ends_with('\t'));assert!(incoming[1].contains("A\t916-001"));assert!(incoming[2].contains("B\t916-002"));}
    #[test]fn sqlite_roundtrip(){let db=ProductionDb::memory().unwrap();let s=sample();db.save_snapshot(&s).unwrap();let loaded=db.load_snapshot("916").unwrap().unwrap();assert_eq!(loaded.project.enterprise,"Предприятие");assert_eq!(loaded.stages.len(),2);assert_eq!(loaded.stages[0].comment,"Контрольный комментарий");assert_eq!(loaded.stages[1].parent_uid.as_deref(),Some("a"));}
    #[test]fn existing_database_gets_comment_column(){let conn=Connection::open_in_memory().unwrap();conn.execute_batch("CREATE TABLE production_stage(id INTEGER PRIMARY KEY,cycle_id INTEGER,parent_stage_id INTEGER,sort_order INTEGER,comment_placeholder TEXT);").unwrap();initialize_schema(&conn).unwrap();let columns=conn.prepare("PRAGMA table_info(production_stage)").unwrap().query_map([],|row|row.get::<_,String>(1)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();assert!(columns.iter().any(|name|name=="comment"));}
    #[test]fn project_list_has_progress_and_latest_metadata(){let db=ProductionDb::memory().unwrap();db.save_snapshot(&sample()).unwrap();let list=db.list_projects().unwrap();assert_eq!(list.len(),1);assert_eq!(list[0].order_no,"916");assert_eq!(list[0].stage_count,2);assert_eq!(list[0].done_count,1);assert_eq!(list[0].done_percent,50);}
    #[test]fn deadline_control_combines_projects_and_excludes_completed_stages(){let db=ProductionDb::memory().unwrap();let mut first=sample();first.stages[0].deadline="2026-09-07".into();first.stages[0].status=StageStatus::Hold;first.stages[1].status=StageStatus::Done;db.save_snapshot(&first).unwrap();let mut second=sample();second.project.order_no="917".into();second.project.name="Второй проект".into();second.stages[0].uid="c".into();second.stages[0].seq=1;second.stages[0].deadline="2026-09-12".into();second.stages.truncate(1);db.save_snapshot(&second).unwrap();let items=db.list_deadline_control(NaiveDate::from_ymd_opt(2026,9,8).unwrap()).unwrap();assert_eq!(items.len(),2);assert_eq!(items[0].risk_group,"held_overdue");assert_eq!(items[0].order_no,"916");assert_eq!(items[0].days_remaining,-1);assert_eq!(items[1].risk_group,"next_7_days");assert_eq!(items[1].order_no,"917");assert_eq!(items[1].days_remaining,4);assert!(items.iter().all(|item|item.stage_uid!="b"));}
    #[test]fn duplicate_order_numbers_are_distinct_and_resave_by_database_id(){let db=ProductionDb::memory().unwrap();let mut first=sample();first.project.name="Проект А".into();let first_id=db.save_snapshot(&first).unwrap();let mut second=sample();second.project.name="Проект Б".into();let second_id=db.save_snapshot(&second).unwrap();assert_ne!(first_id,second_id);assert_eq!(db.list_projects().unwrap().len(),2);assert_eq!(db.load_snapshot_by_id(first_id).unwrap().unwrap().project.name,"Проект А");assert_eq!(db.load_snapshot_by_id(second_id).unwrap().unwrap().project.name,"Проект Б");first=db.load_snapshot_by_id(first_id).unwrap().unwrap();first.project.name="Проект А — изменён".into();assert_eq!(db.save_snapshot(&first).unwrap(),first_id);assert_eq!(db.list_projects().unwrap().len(),2);assert_eq!(db.load_snapshot_by_id(first_id).unwrap().unwrap().project.name,"Проект А — изменён");assert_eq!(db.load_snapshot_by_id(second_id).unwrap().unwrap().project.name,"Проект Б");}
    #[test]fn legacy_unique_order_schema_migrates_without_losing_project(){let conn=Connection::open_in_memory().unwrap();conn.execute_batch("CREATE TABLE production_cycle(id INTEGER PRIMARY KEY AUTOINCREMENT,order_no TEXT NOT NULL UNIQUE,root_reg_number TEXT NOT NULL,name TEXT NOT NULL,initiator TEXT NOT NULL,executor TEXT NOT NULL,enterprise TEXT NOT NULL,start_date TEXT NOT NULL,deadline TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);INSERT INTO production_cycle(order_no,root_reg_number,name,initiator,executor,enterprise,start_date,deadline,created_at,updated_at) VALUES('916','916','Старый проект','И','И','П','2026-09-01','2026-09-30','2026-09-01','2026-09-01');").unwrap();initialize_schema(&conn).unwrap();assert!(!has_unique_order_index(&conn).unwrap());let db=ProductionDb{conn:Mutex::new(conn),backup_dir:None};let new_id=db.save_snapshot(&sample()).unwrap();let list=db.list_projects().unwrap();assert_eq!(list.len(),2);assert!(list.iter().any(|p|p.name=="Старый проект"));assert_eq!(db.load_snapshot_by_id(new_id).unwrap().unwrap().project.name,"Изделие");}
    #[test]fn dictionary_merges_case_variants_in_all_enterprise_fields(){let db=ProductionDb::memory().unwrap();let mut a=sample();a.stages.truncate(1);a.project.enterprise="ООО \"фрегат\"".into();a.stages[0].addressees="ООО \"фрегат\"".into();db.save_snapshot(&a).unwrap();let mut b=sample();b.stages.truncate(1);b.project.order_no="917".into();b.project.enterprise="ООО \"Фрегат\"".into();b.stages[0].addressees="ООО \"Фрегат\"".into();db.save_snapshot(&b).unwrap();let before=db.list_dictionary(DictionaryKind::Enterprise).unwrap();assert_eq!(before.len(),2);let result=db.replace_dictionary_value(DictionaryKind::Enterprise,"ООО \"фрегат\"","ООО \"Фрегат\"").unwrap();assert_eq!(result.affected_project_rows,1);assert_eq!(result.affected_stage_rows,1);let after=db.list_dictionary(DictionaryKind::Enterprise).unwrap();assert_eq!(after,vec![DictionaryEntry{value:"ООО \"Фрегат\"".into(),usage_count:4,project_count:2}]);assert_eq!(db.load_snapshot("916").unwrap().unwrap().project.enterprise,"ООО \"Фрегат\"");}
    #[test]fn status_is_derived(){let today=NaiveDate::from_ymd_opt(2026,9,8).unwrap();let start=NaiveDate::from_ymd_opt(2026,9,1).unwrap();let deadline=NaiveDate::from_ymd_opt(2026,9,7).unwrap();assert_eq!(visual_status(StageStatus::Work,today,start,deadline),StageVisualStatus::Overdue);assert_eq!(visual_status(StageStatus::Done,today,start,deadline),StageVisualStatus::Done);}
    #[test]fn report_contains_management_risks(){let mut s=sample();s.project.deadline="2026-09-07".into();s.stages[0].status=StageStatus::Hold;s.stages[0].deadline="2026-09-07".into();let today=NaiveDate::from_ymd_opt(2026,9,8).unwrap();let r=build_report(&s,today).unwrap();assert_eq!(r.overdue_held,1);assert_eq!(r.project_days,-1);assert!(r.project_overdue);assert_eq!(r.status,StageVisualStatus::Work);}
    #[test]fn cycle_is_rejected(){let mut s=sample();s.stages[0].parent_uid=Some("b".into());let r=validate_snapshot(&s).unwrap();assert!(!r.valid);assert!(r.errors.iter().any(|e|e.code=="CYCLE"));}
    #[test]fn stale_or_missing_revision_cannot_overwrite_another_edit(){
        let db=ProductionDb::memory().unwrap();let id=db.save_snapshot(&sample()).unwrap();
        let mut first=db.load_snapshot_by_id(id).unwrap().unwrap();
        let mut second=first.clone();
        first.stages[0].title="Правка первого пользователя".into();db.save_snapshot(&first).unwrap();
        second.stages[1].title="Правка второго пользователя".into();
        let error=db.save_snapshot(&second).unwrap_err().to_string();assert!(error.contains("Проект изменён"));
        let current=db.load_snapshot_by_id(id).unwrap().unwrap();
        assert_eq!(current.stages[0].title,"Правка первого пользователя");assert_eq!(current.stages[1].title,"B");
        let mut missing=current.clone();missing.base_revision=None;
        assert!(db.save_snapshot(&missing).is_err());
        let mut refreshed=current;refreshed.stages[1].title="Повторная правка".into();db.save_snapshot(&refreshed).unwrap();
        assert_eq!(db.load_snapshot_by_id(id).unwrap().unwrap().stages[1].title,"Повторная правка");
    }
    #[test]fn dictionary_change_invalidates_open_project_revision(){
        let db=ProductionDb::memory().unwrap();let id=db.save_snapshot(&sample()).unwrap();
        let open=db.load_snapshot_by_id(id).unwrap().unwrap();
        db.replace_dictionary_value(DictionaryKind::Enterprise,"Предприятие","Новое предприятие").unwrap();
        assert!(db.save_snapshot(&open).is_err());
        assert_eq!(db.load_snapshot_by_id(id).unwrap().unwrap().project.enterprise,"Новое предприятие");
    }
    #[test]fn legacy_json_snapshot_omits_revision_without_changing_its_shape(){
        let encoded=serde_json::to_value(sample()).unwrap();assert!(encoded.get("baseRevision").is_none());
        let decoded:ProductionSnapshot=serde_json::from_value(encoded).unwrap();assert!(decoded.base_revision.is_none());
    }
    #[test]fn future_schema_is_rejected_before_migration_or_restore(){
        let root=std::env::temp_dir().join(format!("production-future-schema-{}",uuid::Uuid::new_v4()));std::fs::create_dir_all(&root).unwrap();
        let source=root.join("future.db");let conn=Connection::open(&source).unwrap();
        initialize_schema(&conn).unwrap();conn.pragma_update(None,"user_version",SCHEMA_VERSION+1).unwrap();
        assert!(initialize_schema(&conn).is_err());
        assert_eq!(conn.query_row("PRAGMA user_version",[],|row|row.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION+1);drop(conn);
        assert!(ProductionDb::open(&source).is_err());
        let db=ProductionDb::memory().unwrap();let id=db.save_snapshot(&sample()).unwrap();
        assert!(db.restore_database(&source).is_err());
        assert_eq!(db.load_snapshot_by_id(id).unwrap().unwrap().project.name,"Изделие");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]fn unsafe_or_nonpositive_stage_counters_are_rejected(){
        for seq in [0,-1,MAX_SAFE_INTEGER+1,i64::MAX]{let mut snapshot=sample();snapshot.stages[0].seq=seq;assert!(!validate_snapshot(&snapshot).unwrap().valid);}
        for next in [0,-1,2,MAX_SAFE_INTEGER+1,i64::MAX]{let mut snapshot=sample();snapshot.next_seq=next;assert!(validate_snapshot(&snapshot).unwrap().errors.iter().any(|issue|issue.code=="INVALID_NEXT_SEQ"));}
    }
    #[test]fn deeply_nested_tree_is_validated_and_walked_without_recursion(){
        let mut snapshot=sample();snapshot.stages.clear();
        for seq in 1..=10_000{snapshot.stages.push(ProductionStageInput{uid:format!("s{seq}"),seq,sort:seq,parent_uid:if seq>1{Some(format!("s{}",seq-1))}else{None},title:"Этап".into(),executor:"Исполнитель".into(),addressees:"Предприятие".into(),start:"2026-09-01".into(),deadline:"2026-09-20".into(),status:StageStatus::Work,comment:String::new()});}
        snapshot.next_seq=10_001;assert!(validate_snapshot(&snapshot).unwrap().valid);
        let rows=preorder(&snapshot.stages);assert_eq!(rows.len(),10_000);assert_eq!(rows.last().unwrap().1,9_999);
        assert_eq!(rows.first().unwrap().0.uid,"s1");assert_eq!(rows.last().unwrap().0.uid,"s10000");
    }
}
