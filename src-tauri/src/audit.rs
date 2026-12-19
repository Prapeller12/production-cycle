use argon2::Argon2;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chacha20poly1305::{aead::Aead, ChaCha20Poly1305, KeyInit, Nonce};
use chrono::Local;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
#[cfg(not(feature = "server"))]
use tauri::State;
use uuid::Uuid;
#[cfg(not(feature = "server"))]
use crate::infrastructure::network::NetworkRuntime;

use crate::production::{
    load_snapshot_by_id_conn, load_snapshot_for_audit, project_is_deleted, save_snapshot_tx, validate_snapshot, validate_snapshot_revision, DictionaryKind,
    DictionaryReplaceResult, ProductionDb, ProductionReport, ProductionSnapshot, StageStatus,
};

#[path="audit/user_administration.rs"]
pub(crate) mod user_administration;

#[path="audit/transfer_history.rs"]
pub(crate) mod transfer_history;

pub(crate) const MAX_REGISTERED_USERS: i64 = 100;
pub(crate) const MAX_ADMINISTRATORS: i64 = 2;

const OFFICIAL_EVIDENCE_TYPES: [&str; 5] = [
    "Входящее письмо",
    "Инвойс",
    "Накладная",
    "Акт приёмки",
    "Иной официальный документ",
];

pub fn initialize_audit_schema(conn: &Connection) -> std::result::Result<(), String> {
    let users: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='audit_user')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let events: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='audit_event')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !users || !events {
        return Err("Не удалось создать таблицы пользователей и журнала подтверждений.".into());
    }
    let mut stmt = conn.prepare("PRAGMA table_info(audit_event)").map_err(|e| e.to_string())?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1)).map_err(|e| e.to_string())?
        .collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    drop(stmt);
    if !columns.iter().any(|name| name == "changes_json") {
        conn.execute_batch("ALTER TABLE audit_event ADD COLUMN changes_json TEXT NOT NULL DEFAULT '[]';").map_err(|e| e.to_string())?;
    }
    migrate_audit_user_roles(conn)?;
    user_administration::initialize(conn)?;
    Ok(())
}

fn migrate_audit_user_roles(conn: &Connection) -> std::result::Result<(), String> {
    let sql: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='audit_user'",
        [],
        |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if !sql.contains("project_manager") || !sql.contains("reviewer") {
        let migration =
            "PRAGMA foreign_keys=OFF;
             BEGIN IMMEDIATE;
             CREATE TABLE audit_user_v4 (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               display_name TEXT NOT NULL UNIQUE,
               role TEXT NOT NULL CHECK(role IN ('admin','reviewer','project_manager')),
               public_key TEXT NOT NULL,
               encrypted_private_key TEXT NOT NULL,
               kdf_salt TEXT NOT NULL,
               encryption_nonce TEXT NOT NULL,
               key_fingerprint TEXT NOT NULL UNIQUE,
               active INTEGER NOT NULL DEFAULT 1 CHECK(active IN (0,1)),
               created_at TEXT NOT NULL,
               revoked_at TEXT NULL
             );
             INSERT INTO audit_user_v4
               (id,display_name,role,public_key,encrypted_private_key,kdf_salt,encryption_nonce,key_fingerprint,active,created_at,revoked_at)
             SELECT id,display_name,
               CASE
                 WHEN id=(SELECT COALESCE(MIN(CASE WHEN role='admin' THEN id END),MIN(id)) FROM audit_user) THEN 'admin'
                 WHEN role IN ('admin','signer','reviewer') THEN 'reviewer'
                 ELSE 'project_manager'
               END,
               public_key,encrypted_private_key,kdf_salt,encryption_nonce,key_fingerprint,active,created_at,revoked_at
             FROM audit_user;
             DROP TABLE audit_user;
             ALTER TABLE audit_user_v4 RENAME TO audit_user;
             COMMIT;
             PRAGMA foreign_keys=ON;";
        if let Err(error) = conn.execute_batch(migration) {
            let _ = conn.execute_batch("ROLLBACK; PRAGMA foreign_keys=ON;");
            return Err(error.to_string());
        }
    }
    conn.execute_batch("DROP INDEX IF EXISTS idx_audit_user_single_admin;").map_err(|e|e.to_string())?;
    let mut violations = conn.prepare("PRAGMA foreign_key_check").map_err(|e| e.to_string())?;
    if violations.exists([]).map_err(|e| e.to_string())? {
        return Err("Миграция ролей нарушила связи журнала подтверждений.".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditUserSummary {
    pub enterprise: String,
    pub id: i64,
    pub display_name: String,
    pub role: String,
    pub key_fingerprint: String,
    pub active: bool,
    pub deleted: bool,
    pub created_at: String,
}

#[derive(Debug)]
struct AuditUserSecret {
    id: i64,
    display_name: String,
    role: String,
    public_key: String,
    encrypted_private_key: String,
    kdf_salt: String,
    encryption_nonce: String,
    key_fingerprint: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAuditUserInput {
    #[serde(default)]
    pub enterprise: String,
    pub display_name: String,
    pub pin: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub admin_user_id: Option<i64>,
    #[serde(default)]
    pub admin_pin: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionEvidenceInput {
    pub document_type: String,
    pub document_reference: String,
    pub comment: String,
    #[serde(default)]
    pub stage_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedSaveResult {
    pub project_id: i64,
    pub base_revision: String,
    pub change_event_id: String,
    pub completion_event_ids: Vec<String>,
    pub backup: Option<crate::backup::BackupSummary>,
    pub backup_warning: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeletionResult {
    pub project_id: i64,
    pub event_id: String,
    pub backup_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEventSummary {
    pub seq: i64,
    pub event_id: String,
    pub project_id: i64,
    pub stage_uid: Option<String>,
    pub stage_reg_number: Option<String>,
    pub event_type: String,
    pub actor_name: String,
    pub key_fingerprint: String,
    pub comment: String,
    pub evidence_type: Option<String>,
    pub evidence_reference: Option<String>,
    pub changes: Vec<AuditChange>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditChange {
    pub entity: String,
    pub entity_id: Option<String>,
    pub field: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditVerificationReport {
    pub checked_events: usize,
    pub valid_events: usize,
    pub invalid_events: usize,
    pub chain_heads: Vec<String>,
    pub errors: Vec<String>,
    pub verified_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionConfirmation {
    pub confirmer: String,
    pub key_fingerprint: String,
    pub created_at: String,
    pub document_type: String,
    pub document_reference: String,
    pub comment: String,
    pub signature_valid: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditPayload<'a> {
    event_id: &'a str,
    project_id: i64,
    stage_uid: Option<&'a str>,
    stage_reg_number: Option<&'a str>,
    event_type: &'a str,
    actor_user_id: i64,
    actor_name: &'a str,
    key_fingerprint: &'a str,
    comment: &'a str,
    evidence_type: Option<&'a str>,
    evidence_reference: Option<&'a str>,
    changes: &'a [AuditChange],
    snapshot_hash: &'a str,
    previous_hash: &'a str,
    created_at: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAuditPayload {
    event_id: String,
    project_id: i64,
    stage_uid: Option<String>,
    stage_reg_number: Option<String>,
    event_type: String,
    actor_user_id: i64,
    actor_name: String,
    key_fingerprint: String,
    comment: String,
    evidence_type: Option<String>,
    evidence_reference: Option<String>,
    #[serde(default)]
    changes: Vec<AuditChange>,
    snapshot_hash: String,
    previous_hash: String,
    created_at: String,
}

fn clean(value: &str) -> String {
    value.trim().to_string()
}

fn validate_comment(value: &str, label: &str) -> std::result::Result<String, String> {
    let value = clean(value);
    if value.is_empty() {
        return Err(format!("Поле «{label}» обязательно."));
    }
    if value.chars().count() > 2000 {
        return Err(format!("Поле «{label}» не должно превышать 2000 символов."));
    }
    Ok(value)
}

fn shown(value: &str) -> String {
    let value = clean(value);
    if value.is_empty() { "—".into() } else { value }
}

fn status_label(status: StageStatus) -> &'static str {
    match status {
        StageStatus::New => "Не начато",
        StageStatus::Work => "В работе",
        StageStatus::Hold => "Приостановлено",
        StageStatus::Done => "Выполнено",
    }
}

fn stage_number(snapshot: &ProductionSnapshot, uid: &str) -> String {
    snapshot.stages.iter().find(|stage| stage.uid == uid)
        .map(|stage| format!("{}-{:03}", clean(&snapshot.project.order_no), stage.seq))
        .unwrap_or_else(|| uid.to_string())
}

fn parent_label(snapshot: &ProductionSnapshot, parent_uid: Option<&str>) -> String {
    parent_uid.map(|uid| stage_number(snapshot, uid))
        .unwrap_or_else(|| format!("Заказ № {}", clean(&snapshot.project.order_no)))
}

fn add_change(changes: &mut Vec<AuditChange>, entity: &str, entity_id: Option<String>, field: &str, before: String, after: String) {
    if before != after {
        changes.push(AuditChange { entity: entity.into(), entity_id, field: field.into(), before, after });
    }
}

fn snapshot_changes(previous: Option<&ProductionSnapshot>, current: &ProductionSnapshot) -> Vec<AuditChange> {
    let Some(previous) = previous else {
        return vec![AuditChange {
            entity: "Проект".into(),
            entity_id: None,
            field: "Создание".into(),
            before: "—".into(),
            after: shown(&current.project.name),
        }];
    };
    let mut changes = Vec::new();
    let before_project = &previous.project;
    let after_project = &current.project;
    for (field, before, after) in [
        ("Тематика", before_project.topic.as_str(), after_project.topic.as_str()),
        ("Название", before_project.name.as_str(), after_project.name.as_str()),
        ("Номер заказа", before_project.order_no.as_str(), after_project.order_no.as_str()),
        ("Инициатор / подписант", before_project.initiator.as_str(), after_project.initiator.as_str()),
        ("Исполнитель / получатель", before_project.executor.as_str(), after_project.executor.as_str()),
        ("Предприятие", before_project.enterprise.as_str(), after_project.enterprise.as_str()),
        ("Начало", before_project.start.as_str(), after_project.start.as_str()),
        ("Срок исполнения", before_project.deadline.as_str(), after_project.deadline.as_str()),
    ] {
        add_change(&mut changes, "Проект", None, field, shown(before), shown(after));
    }
    let before_by_uid = previous.stages.iter().map(|stage| (stage.uid.as_str(), stage)).collect::<HashMap<_, _>>();
    let after_by_uid = current.stages.iter().map(|stage| (stage.uid.as_str(), stage)).collect::<HashMap<_, _>>();
    for stage in &current.stages {
        let entity_id = Some(stage_number(current, &stage.uid));
        let Some(before) = before_by_uid.get(stage.uid.as_str()).copied() else {
            changes.push(AuditChange { entity: "Этап".into(), entity_id, field: "Создание".into(), before: "—".into(), after: shown(&stage.title) });
            continue;
        };
        for (field, old, new) in [
            ("Название", shown(&before.title), shown(&stage.title)),
            ("Головной этап / основной проект", parent_label(previous, before.parent_uid.as_deref()), parent_label(current, stage.parent_uid.as_deref())),
            ("Исполнитель", shown(&before.executor), shown(&stage.executor)),
            ("Адресат", shown(&before.addressees), shown(&stage.addressees)),
            ("Начало", shown(&before.start), shown(&stage.start)),
            ("Срок исполнения", shown(&before.deadline), shown(&stage.deadline)),
            ("Статус", status_label(before.status).into(), status_label(stage.status).into()),
            ("Комментарий", shown(&before.comment), shown(&stage.comment)),
            ("Порядок", before.sort.to_string(), stage.sort.to_string()),
        ] {
            add_change(&mut changes, "Этап", entity_id.clone(), field, old, new);
        }
    }
    for stage in &previous.stages {
        if !after_by_uid.contains_key(stage.uid.as_str()) {
            changes.push(AuditChange {
                entity: "Этап".into(),
                entity_id: Some(stage_number(previous, &stage.uid)),
                field: "Удаление".into(),
                before: shown(&stage.title),
                after: "Удалён".into(),
            });
        }
    }
    changes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn fixed<const N: usize>(bytes: Vec<u8>, label: &str) -> std::result::Result<[u8; N], String> {
    bytes
        .try_into()
        .map_err(|_| format!("Повреждён размер поля «{label}»."))
}

fn derive_key(pin: &str, salt: &[u8]) -> std::result::Result<[u8; 32], String> {
    if pin.chars().count() < 6 {
        return Err("PIN должен содержать не менее 6 символов.".into());
    }
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(pin.as_bytes(), salt, &mut key)
        .map_err(|_| "Не удалось сформировать ключ защиты PIN.".to_string())?;
    Ok(key)
}

fn encrypt_signing_key(
    signing_key: &SigningKey,
    pin: &str,
) -> std::result::Result<(String, String, String), String> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);
    let mut key = derive_key(pin, &salt)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|_| "Не удалось создать шифр защиты ключа.".to_string())?;
    let encrypted = cipher
        .encrypt(Nonce::from_slice(&nonce), signing_key.to_bytes().as_ref())
        .map_err(|_| "Не удалось зашифровать закрытый ключ.".to_string())?;
    key.fill(0);
    Ok((B64.encode(encrypted), B64.encode(salt), B64.encode(nonce)))
}

fn decrypt_signing_key(user: &AuditUserSecret, pin: &str) -> std::result::Result<SigningKey, String> {
    let salt = B64
        .decode(&user.kdf_salt)
        .map_err(|_| "Повреждена соль ключа пользователя.".to_string())?;
    let nonce = fixed::<12>(
        B64.decode(&user.encryption_nonce)
            .map_err(|_| "Повреждён nonce ключа пользователя.".to_string())?,
        "nonce",
    )?;
    let encrypted = B64
        .decode(&user.encrypted_private_key)
        .map_err(|_| "Повреждён закрытый ключ пользователя.".to_string())?;
    let mut key = derive_key(pin, &salt)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|_| "Не удалось создать шифр проверки PIN.".to_string())?;
    let decrypted = cipher
        .decrypt(Nonce::from_slice(&nonce), encrypted.as_ref())
        .map_err(|_| "Неверный PIN или повреждён закрытый ключ.".to_string())?;
    key.fill(0);
    let secret = fixed::<32>(decrypted, "закрытый ключ")?;
    let signing_key = SigningKey::from_bytes(&secret);
    if B64.encode(signing_key.verifying_key().to_bytes()) != user.public_key {
        return Err("Закрытый и открытый ключ пользователя не совпадают.".into());
    }
    Ok(signing_key)
}

fn validate_personal_pin(pin:&str)->Result<(),String>{
    if pin.chars().count()<6 || pin.len()>1024 || pin.contains('\0') || pin.trim().is_empty() {
        return Err("PIN должен содержать не менее 6 символов (до 1024 байт).".into());
    }
    Ok(())
}

fn active_admin_count(conn:&Connection)->Result<i64,String>{
    conn.query_row("SELECT count(*) FROM audit_user WHERE active=1 AND role='admin'",[],|row|row.get(0)).map_err(|e|e.to_string())
}

pub(super) fn enterprise_name(value: &str) -> Result<String,String> {
    let name = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count()>160 {return Err("Название предприятия должно содержать до 160 символов.".into());}
    Ok(name)
}

fn ensure_user_slot(conn:&Connection)->Result<(),String>{
    let count:i64=conn.query_row("SELECT count(*) FROM audit_user WHERE deleted_at IS NULL",[],|row|row.get(0)).map_err(|e|e.to_string())?;
    if count>=MAX_REGISTERED_USERS{return Err(format!("Достигнут предел: {MAX_REGISTERED_USERS} зарегистрированных пользователей, включая администраторов."));}
    Ok(())
}

fn load_user(conn: &Connection, user_id: i64) -> std::result::Result<AuditUserSecret, String> {
    conn.query_row(
        "SELECT id,display_name,role,public_key,encrypted_private_key,kdf_salt,encryption_nonce,key_fingerprint FROM audit_user WHERE id=?1 AND active=1 AND deleted_at IS NULL",
        [user_id],
        |row| {
            Ok(AuditUserSecret {
                id: row.get(0)?,
                display_name: row.get(1)?,
                role: row.get(2)?,
                public_key: row.get(3)?,
                encrypted_private_key: row.get(4)?,
                kdf_salt: row.get(5)?,
                encryption_nonce: row.get(6)?,
                key_fingerprint: row.get(7)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Активный пользователь подписи не найден.".to_string())
}

fn authenticate(
    conn: &Connection,
    user_id: i64,
    pin: &str,
    requirement: RoleRequirement,
) -> std::result::Result<(AuditUserSecret, SigningKey), String> {
    let user = load_user(conn, user_id)?;
    let allowed = match requirement {
        RoleRequirement::AnySigner => matches!(user.role.as_str(), "admin" | "reviewer" | "project_manager"),
        RoleRequirement::Reviewer => matches!(user.role.as_str(), "admin" | "reviewer"),
        RoleRequirement::Admin => user.role == "admin",
    };
    if !allowed {
        return Err(match requirement {
            RoleRequirement::AnySigner => "Для этой операции требуется действующий профиль подписи.",
            RoleRequirement::Reviewer => "Для этой операции требуется ключ проверяющего или администратора.",
            RoleRequirement::Admin => "Для этой операции требуется профиль администратора.",
        }.into());
    }
    #[cfg(feature = "server")]
    let signing_key = crate::pin_limit::verify(user.id, || decrypt_signing_key(&user, pin))?;
    #[cfg(not(feature = "server"))]
    let signing_key = decrypt_signing_key(&user, pin)?;
    Ok((user, signing_key))
}

#[derive(Clone, Copy)]
enum RoleRequirement { AnySigner, Reviewer, Admin }

pub(crate) fn authenticate_admin(conn: &Connection, user_id: i64, pin: &str) -> std::result::Result<(), String> {
    authenticate(conn, user_id, pin, RoleRequirement::Admin).map(|_| ())
}

pub(crate) fn exchange_signer(conn:&Connection,id:i64,pin:&str)->Result<SigningKey,String>{
    authenticate(conn,id,pin,RoleRequirement::AnySigner).map(|(_,key)|key)
}
pub(crate) fn record_exchange(tx:&Transaction,id:i64,pin:&str,project:i64,comment:&str,before:Option<&ProductionSnapshot>,after:&ProductionSnapshot)->Result<(),String>{
    let (user,key)=authenticate(tx,id,pin,RoleRequirement::AnySigner)?;
    let message=validate_comment(comment,"Комментарий к обмену")?;
    let changes=snapshot_changes(before,after);
    append_event(tx,&user,&key,project,None,None,"database_exchange",&message,None,None,&changes,&snapshot_hash(after)?)?;
    Ok(())
}
fn snapshot_hash(snapshot: &ProductionSnapshot) -> std::result::Result<String, String> {
    // Concurrency metadata is not part of the historically signed domain data.
    let mut content = snapshot.clone();
    content.base_revision = None;
    serde_json::to_vec(&content)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|e| e.to_string())
}

fn append_event(
    tx: &Transaction<'_>,
    user: &AuditUserSecret,
    signing_key: &SigningKey,
    project_id: i64,
    stage_uid: Option<&str>,
    stage_reg_number: Option<&str>,
    event_type: &str,
    comment: &str,
    evidence_type: Option<&str>,
    evidence_reference: Option<&str>,
    changes: &[AuditChange],
    snapshot_hash: &str,
) -> std::result::Result<String, String> {
    let previous_hash: String = tx
        .query_row(
            "SELECT event_hash FROM audit_event WHERE project_id=?1 ORDER BY seq DESC LIMIT 1",
            [project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let event_id = Uuid::new_v4().to_string();
    let created_at = Local::now().to_rfc3339();
    let payload = AuditPayload {
        event_id: &event_id,
        project_id,
        stage_uid,
        stage_reg_number,
        event_type,
        actor_user_id: user.id,
        actor_name: &user.display_name,
        key_fingerprint: &user.key_fingerprint,
        comment,
        evidence_type,
        evidence_reference,
        changes,
        snapshot_hash,
        previous_hash: &previous_hash,
        created_at: &created_at,
    };
    let payload_json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let mut digest_input = previous_hash.as_bytes().to_vec();
    digest_input.extend_from_slice(payload_json.as_bytes());
    let event_hash = sha256_hex(&digest_input);
    let signature = signing_key.sign(event_hash.as_bytes());
    let changes_json = serde_json::to_string(changes).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO audit_event(event_id,project_id,stage_uid,stage_reg_number,event_type,actor_user_id,actor_name,key_fingerprint,comment,evidence_type,evidence_reference,changes_json,snapshot_hash,previous_hash,event_hash,payload_json,signature,public_key,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
        params![event_id,project_id,stage_uid,stage_reg_number,event_type,user.id,user.display_name,user.key_fingerprint,comment,evidence_type,evidence_reference,changes_json,snapshot_hash,previous_hash,event_hash,payload_json,B64.encode(signature.to_bytes()),user.public_key,created_at],
    ).map_err(|e| e.to_string())?;
    Ok(event_id)
}

impl ProductionDb {
    pub fn list_audit_users(&self) -> std::result::Result<Vec<AuditUserSummary>, String> {
        let conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let mut stmt = conn
            .prepare("SELECT id,display_name,role,key_fingerprint,active,created_at,deleted_at IS NOT NULL, COALESCE((SELECT json_extract(payload_json,'$.enterpriseAfter') FROM audit_user_change WHERE target_user_id=audit_user.id AND json_type(payload_json,'$.enterpriseAfter')='text' ORDER BY seq DESC LIMIT 1),'') FROM audit_user ORDER BY active DESC,display_name")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AuditUserSummary {
                    id: row.get(0)?,
                    display_name: row.get(1)?,
                    role: row.get(2)?,
                    key_fingerprint: row.get(3)?,
                    active: row.get::<_, i64>(4)? == 1,
                    created_at: row.get(5)?, deleted: row.get(6)?, enterprise:row.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn authorize_admin(&self, user_id: i64, pin: &str) -> std::result::Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        authenticate(&conn, user_id, pin, RoleRequirement::Admin).map(|_| ())
    }

    pub fn authorize_user(&self, user_id: i64, pin: &str) -> std::result::Result<AuditUserSummary, String> {
        let conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let (user, _) = authenticate(&conn, user_id, pin, RoleRequirement::AnySigner)?;
        conn.query_row(
            "SELECT id,display_name,role,key_fingerprint,active,created_at,deleted_at IS NOT NULL, COALESCE((SELECT json_extract(payload_json,'$.enterpriseAfter') FROM audit_user_change WHERE target_user_id=audit_user.id AND json_type(payload_json,'$.enterpriseAfter')='text' ORDER BY seq DESC LIMIT 1),'') FROM audit_user WHERE id=?1",
            [user.id],
            |row| Ok(AuditUserSummary {
                id: row.get(0)?, display_name: row.get(1)?, role: row.get(2)?,
                key_fingerprint: row.get(3)?, active: row.get::<_, i64>(4)? == 1,
                created_at: row.get(5)?, deleted: row.get(6)?, enterprise:row.get(7)?,
            }),
        ).map_err(|e| e.to_string())
    }

    pub fn create_audit_user(
        &self,
        input: CreateAuditUserInput,
    ) -> std::result::Result<AuditUserSummary, String> {
        let enterprise = enterprise_name(&input.enterprise)?;
        let display_name = clean(&input.display_name);
        if display_name.is_empty() {
            return Err("ФИО подтверждающего обязательно.".into());
        }
        if display_name.chars().count() > 160 {
            return Err("ФИО не должно превышать 160 символов.".into());
        }
        validate_personal_pin(&input.pin)?;
        let mut conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM audit_user", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if count > 0 {
            let authorizing_user_id = input
                .admin_user_id
                .ok_or_else(|| "Выберите действующего администратора, создающего профиль.".to_string())?;
            let authorizing_pin = input
                .admin_pin
                .as_deref()
                .ok_or_else(|| "Введите PIN администратора.".to_string())?;
            authenticate(&tx, authorizing_user_id, authorizing_pin, RoleRequirement::Admin)?;
            ensure_user_slot(&tx)?;
        }
        let mut rng = OsRng;
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        rng.try_fill_bytes(&mut *seed).map_err(|_| "Не удалось создать ключ подписи.".to_string())?;
        let signing_key = SigningKey::from_bytes(&seed);
        drop(seed);
        let public_key = signing_key.verifying_key().to_bytes();
        let fingerprint = sha256_hex(&public_key)[..16].to_uppercase();
        let (encrypted, salt, nonce) = encrypt_signing_key(&signing_key, &input.pin)?;
        let requested_role = input.role.as_deref().unwrap_or(if input.is_admin { "admin" } else { "project_manager" });
        let role = if count == 0 {
            "admin"
        } else {
            match requested_role {
                "project_manager" => "project_manager",
                "reviewer" => "reviewer",
                "admin" => {
                    if active_admin_count(&tx)? >= MAX_ADMINISTRATORS { return Err(format!("В программе допускается не более {MAX_ADMINISTRATORS} действующих администраторов.")); }
                    "admin"
                },
                _ => return Err("Неизвестная роль профиля подписи.".into()),
            }
        };
        let now = Local::now().to_rfc3339();
        tx.execute(
            "INSERT INTO audit_user(display_name,role,public_key,encrypted_private_key,kdf_salt,encryption_nonce,key_fingerprint,active,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8)",
            params![display_name,role,B64.encode(public_key),encrypted,salt,nonce,fingerprint,now],
        ).map_err(|e| if e.to_string().contains("UNIQUE") {"Пользователь с таким ФИО уже существует.".to_string()} else {e.to_string()})?;
        let id = tx.last_insert_rowid();
        if !enterprise.is_empty() {
            user_administration::set_initial_enterprise(&tx,id,&enterprise,input.admin_user_id.unwrap_or(id),input.admin_pin.as_deref().unwrap_or(&input.pin))?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(AuditUserSummary { enterprise, id, display_name, role: role.into(), key_fingerprint: fingerprint, active: true, deleted: false, created_at: now })
    }

    pub fn change_personal_pin(&self, user_id:i64, current_pin:&str, new_pin:&str) -> Result<(),String> {
        validate_personal_pin(new_pin)?;
        if current_pin==new_pin { return Err("Новый PIN должен отличаться от текущего.".into()); }
        let mut conn=self.conn.lock().map_err(|_|"База данных занята")?;
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        let (_,key)=authenticate(&tx,user_id,current_pin,RoleRequirement::AnySigner)?;
        let (encrypted,salt,nonce)=encrypt_signing_key(&key,new_pin)?;
        tx.execute("UPDATE audit_user SET encrypted_private_key=?1,kdf_salt=?2,encryption_nonce=?3 WHERE id=?4",
            params![encrypted,salt,nonce,user_id]).map_err(|e|e.to_string())?;
        tx.commit().map_err(|e|e.to_string())
    }

    pub fn save_signed_snapshot(
        &self,
        snapshot: &ProductionSnapshot,
        user_id: i64,
        pin: &str,
        comment: &str,
        evidence: Option<CompletionEvidenceInput>,
    ) -> std::result::Result<SignedSaveResult, String> {
        let validation = validate_snapshot(snapshot).map_err(|e| e.to_string())?;
        if !validation.valid {
            return Err("Проект не прошёл проверку.".into());
        }
        let comment = validate_comment(comment, "Комментарий к изменению")?;
        let mut conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let (user, signing_key) = authenticate(&conn, user_id, pin, RoleRequirement::AnySigner)?;
        validate_snapshot_revision(&conn, snapshot).map_err(|e| e.to_string())?;
        let previous = match snapshot.database_id {
            Some(project_id) => load_snapshot_by_id_conn(&conn, project_id).map_err(|e| e.to_string())?,
            None => None,
        };
        let old_statuses = previous.as_ref().map(|value| value.stages.iter()
            .map(|stage| (stage.uid.clone(), stage.status.as_str().to_string())).collect::<HashMap<_, _>>())
            .unwrap_or_default();
        let changes = snapshot_changes(previous.as_ref(), snapshot);
        let completed: Vec<_> = snapshot
            .stages
            .iter()
            .filter(|stage| {
                stage.status == StageStatus::Done
                    && old_statuses.get(&stage.uid).map(String::as_str) != Some("done")
            })
            .collect();
        // A removed or replaced UID must not bypass the administrator-only
        // transition from a completed stage. Check the persisted stages as well.
        let current_statuses = snapshot.stages.iter()
            .map(|stage| (stage.uid.as_str(), stage.status))
            .collect::<HashMap<_, _>>();
        let changed_completed_stage = old_statuses.iter().any(|(uid, status)| {
            status == "done" && current_statuses.get(uid.as_str()) != Some(&StageStatus::Done)
        });
        if changed_completed_stage && user.role != "admin" {
            return Err("Возвратить выполненный этап в работу, удалить его или изменить его идентификатор может только администратор.".into());
        }
        let completed_uids = completed.iter().map(|stage| stage.uid.as_str()).collect::<std::collections::HashSet<_>>();
        let evidence = if completed.is_empty() {
            if evidence.as_ref().is_some_and(|value| !value.stage_uids.is_empty()) {
                return Err("Указаны этапы для завершения, но их статус не изменён на «Выполнено».".into());
            }
            None
        } else {
            let value = evidence.ok_or_else(|| {
                "Для перевода этапа в «Выполнено» укажите официальный документ и комментарий."
                    .to_string()
            })?;
            let requested_uids = value.stage_uids.iter().map(String::as_str).collect::<std::collections::HashSet<_>>();
            if requested_uids.len() != value.stage_uids.len() || requested_uids != completed_uids {
                return Err("Состав подтверждаемых этапов не совпадает с фактическими изменениями. Закройте один этап либо явно выберите закрытие головного и всех зависимых этапов.".into());
            }
            let document_type = clean(&value.document_type);
            let document_reference = validate_comment(&value.document_reference, "Номер и дата документа")?;
            let evidence_comment = validate_comment(&value.comment, "Основание выполнения")?;
            if !OFFICIAL_EVIDENCE_TYPES.contains(&document_type.as_str()) {
                return Err("Выберите допустимый тип официального документа.".into());
            }
            Some((document_type, document_reference, evidence_comment))
        };
        let is_new = snapshot.database_id.is_none();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let project_id = save_snapshot_tx(&tx, snapshot).map_err(|e| e.to_string())?;
        let persisted = load_snapshot_by_id_conn(&tx, project_id).map_err(|e| e.to_string())?
            .ok_or_else(|| "Сохранённый проект не найден.".to_string())?;
        let base_revision = persisted.base_revision.clone()
            .ok_or_else(|| "Не удалось определить версию сохранённого проекта.".to_string())?;
        let hash = snapshot_hash(&persisted)?;
        let change_event_id = append_event(
            &tx,
            &user,
            &signing_key,
            project_id,
            None,
            None,
            if is_new { "project_created" } else { "project_changed" },
            &comment,
            None,
            None,
            &changes,
            &hash,
        )?;
        let mut completion_event_ids = Vec::new();
        if let Some((document_type, document_reference, evidence_comment)) = evidence {
            for stage in completed {
                let reg = format!("{}-{:03}", clean(&snapshot.project.order_no), stage.seq);
                completion_event_ids.push(append_event(
                    &tx,
                    &user,
                    &signing_key,
                    project_id,
                    Some(&stage.uid),
                    Some(&reg),
                    "stage_completed",
                    &evidence_comment,
                    Some(&document_type),
                    Some(&document_reference),
                    &[],
                    &hash,
                )?);
            }
        }
        crate::db_exchange::capture(&tx, project_id, previous.as_ref(), &persisted, &user.display_name, &signing_key)?;
        tx.commit().map_err(|e| e.to_string())?;
        drop(conn);
        let (backup, backup_warning) = match self.backup_after_change("auto-save") {
            Ok(value) => (value, None),
            Err(error) => (None, Some(format!("Проект сохранён, но резервная копия не создана: {error}"))),
        };
        Ok(SignedSaveResult { project_id, base_revision, change_event_id, completion_event_ids, backup, backup_warning })
    }

    pub fn delete_project_signed(&self,project_id:i64,revision:&str,admin_id:i64,pin:&str)->Result<ProjectDeletionResult,String>{
        let mut conn=self.conn.lock().map_err(|_|"База данных занята")?;
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        let (admin,key)=authenticate(&tx,admin_id,pin,RoleRequirement::Admin)?;
        let project=load_snapshot_by_id_conn(&tx,project_id).map_err(|e|e.to_string())?
            .ok_or("Проект уже удалён или не найден.")?;
        if project.base_revision.as_deref()!=Some(revision){
            return Err("Проект изменился после открытия подтверждения. Отмените операцию и снова нажмите «Удалить проект».".into());
        }
        let now=Local::now().to_rfc3339();
        tx.execute("UPDATE production_cycle SET deleted_at=?1 WHERE id=?2 AND deleted_at IS NULL",params![now,project_id]).map_err(|e|e.to_string())?;
        let change=AuditChange{entity:"Проект".into(),entity_id:Some(project_id.to_string()),field:"Доступность проекта".into(),before:"В работе с проектом".into(),after:"Удалён из рабочего списка".into()};
        let event_id=append_event(&tx,&admin,&key,project_id,None,None,"project_deleted",
            "Проект удалён администратором без изменения статусов этапов.",None,None,&[change],&snapshot_hash(&project)?)?;
        tx.commit().map_err(|e|e.to_string())?;
        drop(conn);
        let backup_warning=self.backup_after_change("auto-save").err().map(|e|format!("Проект удалён, но резервную копию создать не удалось: {e}"));
        Ok(ProjectDeletionResult{project_id,event_id,backup_warning})
    }

    pub fn list_audit_events(
        &self,
        project_id: Option<i64>,
    ) -> std::result::Result<Vec<AuditEventSummary>, String> {
        let conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let sql = "SELECT seq,event_id,project_id,stage_uid,stage_reg_number,event_type,actor_name,key_fingerprint,comment,evidence_type,evidence_reference,changes_json,created_at FROM audit_event WHERE (?1 IS NULL OR project_id=?1) ORDER BY seq DESC";
        let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![project_id], |row| {
                Ok(AuditEventSummary {
                    seq: row.get(0)?,
                    event_id: row.get(1)?,
                    project_id: row.get(2)?,
                    stage_uid: row.get(3)?,
                    stage_reg_number: row.get(4)?,
                    event_type: row.get(5)?,
                    actor_name: row.get(6)?,
                    key_fingerprint: row.get(7)?,
                    comment: row.get(8)?,
                    evidence_type: row.get(9)?,
                    evidence_reference: row.get(10)?,
                    changes: serde_json::from_str(&row.get::<_, String>(11)?).unwrap_or_default(),
                    created_at: row.get(12)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut events=rows.collect::<std::result::Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
        transfer_history::append_summaries(&conn,project_id,&mut events)?;
        Ok(events)
    }

    pub fn verify_audit_log(
        &self,
        admin_user_id: i64,
        admin_pin: &str,
        project_id: Option<i64>,
    ) -> std::result::Result<AuditVerificationReport, String> {
        let conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        authenticate(&conn, admin_user_id, admin_pin, RoleRequirement::Admin)?;
        Self::verify_stored_audit(&conn,project_id)
    }

    pub(crate) fn verify_stored_audit(conn:&Connection,project_id:Option<i64>)->Result<AuditVerificationReport,String>{
        let mut stmt = conn.prepare("SELECT seq,project_id,event_id,stage_uid,stage_reg_number,event_type,actor_user_id,actor_name,key_fingerprint,comment,evidence_type,evidence_reference,changes_json,snapshot_hash,previous_hash,event_hash,payload_json,signature,public_key,created_at FROM audit_event WHERE (?1 IS NULL OR project_id=?1) ORDER BY project_id,seq").map_err(|e| e.to_string())?;
        let events = stmt.query_map(params![project_id], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,Option<String>>(4)?,row.get::<_,String>(5)?,row.get::<_,i64>(6)?,row.get::<_,String>(7)?,row.get::<_,String>(8)?,row.get::<_,String>(9)?,row.get::<_,Option<String>>(10)?,row.get::<_,Option<String>>(11)?,row.get::<_,String>(12)?,row.get::<_,String>(13)?,row.get::<_,String>(14)?,row.get::<_,String>(15)?,row.get::<_,String>(16)?,row.get::<_,String>(17)?,row.get::<_,String>(18)?,row.get::<_,String>(19)?))).map_err(|e| e.to_string())?.collect::<std::result::Result<Vec<_>,_>>().map_err(|e| e.to_string())?;
        let mut previous_by_project = HashMap::<i64, String>::new();
        let mut snapshot_by_project = HashMap::<i64, (String,bool)>::new();
        let mut valid_events = 0usize;
        let mut errors = Vec::new();
        for (seq,pid,event_id,stage_uid,stage_reg_number,event_type,actor_user_id,actor_name,key_fingerprint,comment,evidence_type,evidence_reference,changes_json,snapshot_hash,previous_hash,event_hash,payload_json,signature,public_key,created_at) in &events {
            let expected_previous = previous_by_project.get(pid).cloned().unwrap_or_default();
            let mut event_errors = Vec::new();
            if *previous_hash != expected_previous { event_errors.push("нарушена цепочка предыдущих хешей".to_string()); }
            let mut digest_input = previous_hash.as_bytes().to_vec();
            digest_input.extend_from_slice(payload_json.as_bytes());
            if sha256_hex(&digest_input) != *event_hash { event_errors.push("контрольная сумма события не совпадает".to_string()); }
            if verify_signature(event_hash, signature, public_key).is_err() { event_errors.push("криптографическая подпись недействительна".to_string()); }
            if let Err(error) = verify_event_signer(&conn, *actor_user_id, key_fingerprint, public_key) { event_errors.push(error); }
            let stored_changes = serde_json::from_str::<Vec<AuditChange>>(changes_json).ok();
            match serde_json::from_str::<StoredAuditPayload>(payload_json) {
                Ok(payload) if payload.event_id==event_id.as_str()&&payload.project_id==*pid&&payload.stage_uid.as_deref()==stage_uid.as_deref()&&payload.stage_reg_number.as_deref()==stage_reg_number.as_deref()&&payload.event_type==event_type.as_str()&&payload.actor_user_id==*actor_user_id&&payload.actor_name==actor_name.as_str()&&payload.key_fingerprint==key_fingerprint.as_str()&&payload.comment==comment.as_str()&&payload.evidence_type.as_deref()==evidence_type.as_deref()&&payload.evidence_reference.as_deref()==evidence_reference.as_deref()&&stored_changes.as_ref()==Some(&payload.changes)&&payload.snapshot_hash==snapshot_hash.as_str()&&payload.previous_hash==previous_hash.as_str()&&payload.created_at==created_at.as_str() => {},
                Ok(_) => event_errors.push("поля журнала не совпадают с подписанными данными".to_string()),
                Err(_) => event_errors.push("подписанные данные события повреждены".to_string()),
            }
            if event_errors.is_empty() { valid_events += 1; } else { errors.push(format!("Событие #{seq} {event_id}: {}.", event_errors.join(", "))); }
            previous_by_project.insert(*pid, event_hash.clone());
            snapshot_by_project.insert(*pid, (snapshot_hash.clone(),event_type=="project_deleted"));
        }
        for (pid, (expected_snapshot_hash,signed_deletion)) in snapshot_by_project {
            if project_is_deleted(&conn,pid).map_err(|e|e.to_string())?!=signed_deletion {
                errors.push(format!("Проект {pid}: отметка удаления не совпадает с подписанным журналом."));
            }
            match load_snapshot_for_audit(&conn,pid).map_err(|e|e.to_string())? {
                Some(snapshot) if snapshot_hash(&snapshot)?==expected_snapshot_hash => {},
                Some(_) => errors.push(format!("Проект {pid}: текущее содержимое базы не совпадает с последним подписанным состоянием.")),
                None => errors.push(format!("Проект {pid}: подписанный проект удалён из базы данных.")),
            }
        }
        let chain_heads = previous_by_project.into_iter().map(|(pid,hash)|format!("Проект {pid}: {hash}")).collect::<Vec<_>>();
        let profile_log=user_administration::verify_registered_changes(&conn)?;
        let invalid_events=events.len()-valid_events+errors.iter().filter(|value|value.starts_with("Проект ")).count()+profile_log.errors.len();
        valid_events+=profile_log.valid;
        errors.extend(profile_log.errors);
        let (imported,archive_errors)=transfer_history::verify_archive(&conn,project_id)?;
        let invalid_events=invalid_events+archive_errors.len();
        valid_events+=imported.saturating_sub(archive_errors.len());
        errors.extend(archive_errors);
        Ok(AuditVerificationReport { checked_events: events.len()+profile_log.checked+imported, valid_events, invalid_events, chain_heads, errors, verified_at: Local::now().to_rfc3339() })
    }

    pub fn replace_dictionary_value_signed(
        &self,
        kind: DictionaryKind,
        from_value: &str,
        to_value: &str,
        user_id: i64,
        pin: &str,
        comment: &str,
    ) -> std::result::Result<DictionaryReplaceResult, String> {
        let from = clean(from_value);
        let to = clean(to_value);
        let comment = validate_comment(comment, "Комментарий к изменению справочника")?;
        if from.is_empty() || to.is_empty() {
            return Err("Старое и новое наименование должны быть заполнены.".into());
        }
        if from == to {
            return Err("Новое наименование совпадает с текущим.".into());
        }
        if to.chars().any(|value| matches!(value, '\t' | '\r' | '\n')) {
            return Err("Новое наименование не должно содержать TAB или перенос строки.".into());
        }
        let mut conn = self.conn.lock().map_err(|_| "База данных занята".to_string())?;
        let (user, signing_key) = authenticate(&conn, user_id, pin, RoleRequirement::Reviewer)?;
        let project_query = match kind {
            DictionaryKind::Enterprise => "SELECT id FROM production_cycle WHERE deleted_at IS NULL AND enterprise=?1 UNION SELECT cycle_id FROM production_stage WHERE addressees=?1 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)",
            DictionaryKind::Executor => "SELECT id FROM production_cycle WHERE deleted_at IS NULL AND executor=?1 UNION SELECT cycle_id FROM production_stage WHERE executor=?1 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)",
            DictionaryKind::Initiator => "SELECT id FROM production_cycle WHERE deleted_at IS NULL AND initiator=?1",
            DictionaryKind::ProjectName => "SELECT id FROM production_cycle WHERE deleted_at IS NULL AND name=?1",
            DictionaryKind::StageTitle => "SELECT cycle_id FROM production_stage WHERE title=?1 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)",
        };
        let project_ids = {
            let mut stmt = conn.prepare(project_query).map_err(|e| e.to_string())?;
            let values = stmt.query_map([&from], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            values
        };
        if project_ids.is_empty() {
            return Err("Совпадающие записи справочника не найдены.".into());
        }
        let now = Local::now().to_rfc3339();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let (project_sql, stage_sql, touch_sql) = match kind {
            DictionaryKind::Enterprise => (Some("UPDATE production_cycle SET enterprise=?1,updated_at=?3 WHERE deleted_at IS NULL AND enterprise=?2"), Some("UPDATE production_stage SET addressees=?1,updated_at=?3 WHERE addressees=?2 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)"), Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE addressees=?2)")),
            DictionaryKind::Executor => (Some("UPDATE production_cycle SET executor=?1,updated_at=?3 WHERE deleted_at IS NULL AND executor=?2"), Some("UPDATE production_stage SET executor=?1,updated_at=?3 WHERE deleted_at IS NULL AND executor=?2"), Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE executor=?2)")),
            DictionaryKind::Initiator => (Some("UPDATE production_cycle SET initiator=?1,updated_at=?3 WHERE deleted_at IS NULL AND initiator=?2"), None, None),
            DictionaryKind::ProjectName => (Some("UPDATE production_cycle SET name=?1,updated_at=?3 WHERE deleted_at IS NULL AND name=?2"), None, None),
            DictionaryKind::StageTitle => (None, Some("UPDATE production_stage SET title=?1,updated_at=?3 WHERE title=?2 AND cycle_id IN (SELECT id FROM production_cycle WHERE deleted_at IS NULL)"), Some("UPDATE production_cycle SET updated_at=?1 WHERE deleted_at IS NULL AND id IN (SELECT DISTINCT cycle_id FROM production_stage WHERE title=?2)")),
        };
        if let Some(sql) = touch_sql { tx.execute(sql, params![now, from]).map_err(|e| e.to_string())?; }
        let affected_stage_rows = if let Some(sql) = stage_sql { tx.execute(sql, params![to, from, now]).map_err(|e| e.to_string())? } else { 0 };
        let affected_project_rows = if let Some(sql) = project_sql { tx.execute(sql, params![to, from, now]).map_err(|e| e.to_string())? } else { 0 };
        let kind_name = match kind { DictionaryKind::Enterprise=>"предприятие/адресат",DictionaryKind::Executor=>"исполнитель",DictionaryKind::Initiator=>"инициатор",DictionaryKind::ProjectName=>"название проекта",DictionaryKind::StageTitle=>"название этапа" };
        let dictionary_change = vec![AuditChange { entity:"Справочник".into(),entity_id:None,field:kind_name.into(),before:from.clone(),after:to.clone() }];
        for project_id in project_ids {
            let snapshot = load_snapshot_by_id_conn(&tx, project_id).map_err(|e| e.to_string())?.ok_or_else(|| "Изменённый проект не найден.".to_string())?;
            let hash = snapshot_hash(&snapshot)?;
            append_event(&tx,&user,&signing_key,project_id,None,None,"dictionary_replaced",&format!("{comment} [{kind_name}: «{from}» → «{to}»]"),None,None,&dictionary_change,&hash)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(DictionaryReplaceResult { affected_project_rows, affected_stage_rows })
    }
}

fn verify_signature(event_hash: &str, signature: &str, public_key: &str) -> std::result::Result<(), String> {
    let key_bytes = fixed::<32>(B64.decode(public_key).map_err(|_| "Открытый ключ повреждён.".to_string())?, "открытый ключ")?;
    let signature_bytes = B64.decode(signature).map_err(|_| "Подпись повреждена.".to_string())?;
    let verifying_key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| "Открытый ключ недействителен.".to_string())?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| "Подпись имеет неверный размер.".to_string())?;
    verifying_key.verify(event_hash.as_bytes(), &signature).map_err(|_| "Подпись не прошла проверку.".to_string())
}

fn verify_event_signer(
    conn: &Connection,
    actor_user_id: i64,
    key_fingerprint: &str,
    public_key: &str,
) -> std::result::Result<(), String> {
    let key_bytes = fixed::<32>(B64.decode(public_key).map_err(|_| "Открытый ключ повреждён.".to_string())?, "открытый ключ")?;
    if sha256_hex(&key_bytes)[..16].to_uppercase() != key_fingerprint {
        return Err("отпечаток подписавшего ключа не совпадает с открытым ключом".into());
    }
    // Historical signatures remain valid after a profile is deactivated or
    // migrated to another role. Its original key must still match the event.
    let profile: Option<(String, String)> = conn.query_row(
        "SELECT public_key,key_fingerprint FROM audit_user WHERE id=?1",
        [actor_user_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional().map_err(|e| e.to_string())?;
    match profile {
        Some((stored_key, stored_fingerprint)) if stored_key == public_key && stored_fingerprint == key_fingerprint => Ok(()),
        _ => Err("ключ события не соответствует зарегистрированному профилю автора".into()),
    }
}

pub fn attach_completion_confirmations(
    db: &ProductionDb,
    project_id: i64,
    report: &mut ProductionReport,
) -> std::result::Result<(), String> {
    let conn = db.conn.lock().map_err(|_| "База данных занята".to_string())?;
    let mut stmt = conn.prepare("SELECT payload_json,previous_hash,event_hash,signature,public_key FROM audit_event WHERE project_id=?1 AND event_type='stage_completed' ORDER BY seq DESC").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([project_id], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?))).map_err(|e| e.to_string())?.collect::<std::result::Result<Vec<_>,_>>().map_err(|e| e.to_string())?;
    let mut latest = HashMap::new();
    for (payload_json,previous_hash,event_hash,signature,public_key) in rows {
        let Ok(payload)=serde_json::from_str::<StoredAuditPayload>(&payload_json) else { continue };
        let Some(uid)=payload.stage_uid.clone() else { continue };
        let mut digest_input=previous_hash.as_bytes().to_vec();digest_input.extend_from_slice(payload_json.as_bytes());
        let signature_valid=sha256_hex(&digest_input)==event_hash
            &&verify_signature(&event_hash,&signature,&public_key).is_ok()
            &&verify_event_signer(&conn,payload.actor_user_id,&payload.key_fingerprint,&public_key).is_ok();
        latest.entry(uid).or_insert_with(|| CompletionConfirmation { confirmer:payload.actor_name,key_fingerprint:payload.key_fingerprint,created_at:payload.created_at,document_type:payload.evidence_type.unwrap_or_default(),document_reference:payload.evidence_reference.unwrap_or_default(),comment:payload.comment,signature_valid });
    }
    transfer_history::append_confirmations(&conn,project_id,&mut latest)?;
    for row in &mut report.stages {
        row.completion_confirmation = if row.stage.status==StageStatus::Done {
            latest.remove(&row.stage.uid)
        } else { None };
    }
    Ok(())
}

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_list_users(db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<Vec<AuditUserSummary>, String> { network.with_read(&db, || db.list_audit_users()) }

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_authorize_admin(user_id: i64, pin: String, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<(), String> { network.with_read(&db, || db.authorize_admin(user_id,&pin)) }

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_create_user(input: CreateAuditUserInput, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>, session: State<'_,crate::local_desktop::LocalSession>) -> Result<AuditUserSummary,String> {
    let identity=session.exchange_identity()?;
    match identity.as_ref(){
        Some(user) if user.role=="admin" && input.admin_user_id==Some(user.id)=>{},
        None if session.is_bootstrapping() && input.admin_user_id.is_none()=>{},
        _=>return Err("Создавать пользователей может только вошедший администратор.".into()),
    }
    network.with_write(&db, || db.create_audit_user(input))
}

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_save_snapshot(snapshot: ProductionSnapshot, user_id: i64, pin: String, comment: String, evidence: Option<CompletionEvidenceInput>, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<SignedSaveResult, String> { network.with_write(&db, || db.save_signed_snapshot(&snapshot,user_id,&pin,&comment,evidence)) }

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_delete_project(project_id:i64,revision:String,pin:String,db:State<'_,ProductionDb>,network:State<'_,NetworkRuntime>,session:State<'_,crate::local_desktop::LocalSession>)->Result<ProjectDeletionResult,String>{
    let identity=session.exchange_identity()?;
    let admin=identity.as_ref().filter(|user|user.role=="admin")
        .ok_or("Удалить проект может только вошедший администратор.")?;
    network.with_write(&db,||db.delete_project_signed(project_id,&revision,admin.id,&pin))
}

#[cfg(not(feature="server"))]
#[tauri::command]
pub fn audit_list_events(project_id: Option<i64>, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<Vec<AuditEventSummary>, String> { network.with_read(&db, || db.list_audit_events(project_id)) }

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_verify_log(admin_user_id: i64, admin_pin: String, project_id: Option<i64>, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<AuditVerificationReport, String> { network.with_read(&db, || db.verify_audit_log(admin_user_id,&admin_pin,project_id)) }

#[cfg(not(feature = "server"))]
#[tauri::command]
pub fn audit_replace_dictionary_value(kind: DictionaryKind, from_value: String, to_value: String, user_id: i64, pin: String, comment: String, db: State<'_, ProductionDb>, network: State<'_, NetworkRuntime>) -> std::result::Result<DictionaryReplaceResult, String> { network.with_write(&db, || db.replace_dictionary_value_signed(kind,&from_value,&to_value,user_id,&pin,&comment)) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production::{ProductionProjectInput, ProductionStageInput};

    fn sample(status: StageStatus) -> ProductionSnapshot {
        ProductionSnapshot {
            database_id: None,
            base_revision: None,
            project: ProductionProjectInput { topic:String::new(),name:"Подписываемый проект".into(),order_no:"AUD-1".into(),initiator:"Инициатор".into(),executor:"Исполнитель".into(),enterprise:"Предприятие".into(),start:"2026-09-01".into(),deadline:"2026-09-30".into() },
            stages: vec![ProductionStageInput { uid:"stage-1".into(),seq:1,sort:1,parent_uid:None,title:"Приёмка".into(),executor:"Исполнитель".into(),addressees:"Предприятие".into(),start:"2026-09-01".into(),deadline:"2026-09-20".into(),status,comment:String::new() }],
            next_seq: 2,
        }
    }

    fn admin(db: &ProductionDb) -> AuditUserSummary {
        db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Владелец".into(),pin:"739201".into(),is_admin:false,role:None,admin_user_id:None,admin_pin:None }).unwrap()
    }

    #[test]
    fn administrator_can_delete_unfinished_project_without_changing_stages(){
        let db=ProductionDb::memory().unwrap();
        let owner=admin(&db);
        let reviewer=db.create_audit_user(CreateAuditUserInput {enterprise: String::new(), display_name:"Проверяющий удаления".into(),pin:"222222".into(),is_admin:false,role:Some("reviewer".into()),admin_user_id:Some(owner.id),admin_pin:Some("739201".into())}).unwrap();
        let mut other=sample(StageStatus::Work);other.project.name="Другой проект того же заказа".into();
        let other_id=db.save_signed_snapshot(&other,owner.id,"739201","Другой проект",None).unwrap().project_id;
        let mut original=sample(StageStatus::Work);
        original.project.enterprise="Только в удалённом проекте".into();
        let id=db.save_signed_snapshot(&original,owner.id,"739201","Создание проекта",None).unwrap().project_id;
        let mut current=db.load_snapshot_by_id(id).unwrap().unwrap();
        let previous=current.base_revision.clone().unwrap();
        assert!(db.delete_project_signed(id,&previous,reviewer.id,"222222").is_err());
        assert!(db.delete_project_signed(id,&previous,owner.id,"000000").is_err());
        current.project.name="Обновлённый незавершённый проект".into();
        let revision=db.save_signed_snapshot(&current,owner.id,"739201","Правка перед удалением",None).unwrap().base_revision;
        assert_ne!(previous,revision);
        assert!(db.delete_project_signed(id,&previous,owner.id,"739201").is_err());
        current.base_revision=Some(revision.clone());
        let removed=db.delete_project_signed(id,&revision,owner.id,"739201").unwrap();
        assert_eq!(removed.project_id,id);
        assert_eq!(db.list_projects().unwrap().iter().map(|p|p.project_id).collect::<Vec<_>>(),vec![other_id]);
        assert!(db.load_snapshot_by_id(id).unwrap().is_none());
        assert_eq!(db.load_snapshot(&original.project.order_no).unwrap().unwrap().database_id,Some(other_id));
        assert!(db.list_deadline_control(chrono::NaiveDate::from_ymd_opt(2026,9,18).unwrap()).unwrap().iter().all(|entry|entry.project_id!=id));
        assert!(!db.list_dictionary(DictionaryKind::Enterprise).unwrap().iter().any(|entry|entry.value=="Только в удалённом проекте"));
        assert!(db.save_signed_snapshot(&current,owner.id,"739201","Устаревшее окно",None).is_err());
        assert!(db.delete_project_signed(id,&revision,owner.id,"739201").is_err());
        assert_eq!(db.list_audit_events(Some(id)).unwrap()[0].event_type,"project_deleted");
        assert_eq!(db.verify_audit_log(owner.id,"739201",Some(id)).unwrap().invalid_events,0);
        let conn=db.conn.lock().unwrap();
        assert_eq!(load_snapshot_for_audit(&conn,id).unwrap().unwrap().stages[0].status,StageStatus::Work);
        conn.execute("UPDATE production_cycle SET deleted_at=NULL WHERE id=?1",[id]).unwrap();
        drop(conn);
        assert!(db.verify_audit_log(owner.id,"739201",Some(id)).unwrap().invalid_events>0);
    }

    #[test]
    fn old_project_signatures_survive_topic_migration_and_stale_topic_edits_fail() {
        let db = ProductionDb::memory().unwrap();
        let owner = admin(&db);
        let saved = db.save_signed_snapshot(&sample(StageStatus::Work), owner.id, "739201", "Создание", None).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch("ALTER TABLE production_cycle DROP COLUMN topic; PRAGMA user_version=4;").unwrap();
            crate::production::initialize_schema(&conn).unwrap();
        }
        let mut model = db.load_snapshot_by_id(saved.project_id).unwrap().unwrap();
        let stale = model.clone();
        assert!(model.project.topic.is_empty());
        assert!(serde_json::to_value(&model.project).unwrap().get("topic").is_none());
        assert_eq!(db.verify_audit_log(owner.id, "739201", None).unwrap().invalid_events, 0);
        model.project.topic = "Оснастка".into();
        db.save_signed_snapshot(&model, owner.id, "739201", "Назначение тематики", None).unwrap();
        assert!(db.save_signed_snapshot(&stale, owner.id, "739201", "Устаревшая форма", None).is_err());
        assert_eq!(db.list_projects().unwrap()[0].topic, "Оснастка");
        assert_eq!(db.verify_audit_log(owner.id, "739201", None).unwrap().invalid_events, 0);
    }

    #[test]
    fn roles_require_admin_for_profile_creation_and_admin_reopen() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let manager=db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Руководитель".into(),pin:"111111".into(),is_admin:false,role:Some("project_manager".into()),admin_user_id:Some(owner.id),admin_pin:Some("739201".into()) }).unwrap();
        let reviewer=db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Заместитель директора".into(),pin:"222222".into(),is_admin:false,role:Some("reviewer".into()),admin_user_id:Some(owner.id),admin_pin:Some("739201".into()) }).unwrap();
        assert_eq!(manager.role,"project_manager");assert_eq!(reviewer.role,"reviewer");
        let duplicate_admin=db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Второй администратор".into(),pin:"333333".into(),is_admin:false,role:Some("admin".into()),admin_user_id:Some(reviewer.id),admin_pin:Some("222222".into()) }).unwrap_err();
        assert!(duplicate_admin.contains("профиль администратора"));
        let mut snapshot=sample(StageStatus::Work);
        let created=db.save_signed_snapshot(&snapshot,manager.id,"111111","Создание руководителем",None).unwrap();
        snapshot=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();snapshot.stages[0].status=StageStatus::Done;
        let evidence=CompletionEvidenceInput{document_type:"Акт приёмки".into(),document_reference:"№21".into(),comment:"Этап принят".into(),stage_uids:vec!["stage-1".into()]};
        assert_eq!(db.save_signed_snapshot(&snapshot,manager.id,"111111","Завершение руководителем",Some(evidence)).unwrap().completion_event_ids.len(),1);
        snapshot=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        snapshot.stages[0].status=StageStatus::Work;
        assert!(db.save_signed_snapshot(&snapshot,reviewer.id,"222222","Возврат проверяющим",None).unwrap_err().contains("только администратор"));
        assert!(db.save_signed_snapshot(&snapshot,owner.id,"739201","Возврат администратором",None).is_ok());
    }

    #[test]
    fn legacy_signers_and_extra_admins_migrate_without_breaking_event_links() {
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;
          CREATE TABLE audit_user(id INTEGER PRIMARY KEY AUTOINCREMENT,display_name TEXT NOT NULL UNIQUE,role TEXT NOT NULL CHECK(role IN ('admin','signer')),public_key TEXT NOT NULL,encrypted_private_key TEXT NOT NULL,kdf_salt TEXT NOT NULL,encryption_nonce TEXT NOT NULL,key_fingerprint TEXT NOT NULL UNIQUE,active INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,revoked_at TEXT NULL);
          CREATE TABLE audit_event(id INTEGER PRIMARY KEY,actor_user_id INTEGER NOT NULL,changes_json TEXT NOT NULL DEFAULT '[]',FOREIGN KEY(actor_user_id) REFERENCES audit_user(id) ON DELETE RESTRICT);
          INSERT INTO audit_user(display_name,role,public_key,encrypted_private_key,kdf_salt,encryption_nonce,key_fingerprint,active,created_at) VALUES
            ('Администратор 1','admin','a','a','a','a','a',1,'2026-01-01'),
            ('Администратор 2','admin','b','b','b','b','b',1,'2026-01-02'),
            ('Подтверждающий','signer','c','c','c','c','c',1,'2026-01-03');
          INSERT INTO audit_event(id,actor_user_id,changes_json) VALUES(1,3,'[]');").unwrap();
        initialize_audit_schema(&conn).unwrap();
        let admin_count:i64=conn.query_row("SELECT COUNT(*) FROM audit_user WHERE role='admin'",[],|row|row.get(0)).unwrap();
        let reviewer_count:i64=conn.query_row("SELECT COUNT(*) FROM audit_user WHERE role='reviewer'",[],|row|row.get(0)).unwrap();
        let actor:i64=conn.query_row("SELECT actor_user_id FROM audit_event WHERE id=1",[],|row|row.get(0)).unwrap();
        assert_eq!(admin_count,1);assert_eq!(reviewer_count,2);assert_eq!(actor,3);
    }

    #[test]
    fn completion_requires_evidence_and_creates_verifiable_signature() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let mut initial=sample(StageStatus::Work);
        let created=db.save_signed_snapshot(&initial,owner.id,"739201","Создание",None).unwrap();
        initial=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();initial.stages[0].status=StageStatus::Done;
        assert!(db.save_signed_snapshot(&initial,owner.id,"739201","Завершение",None).is_err());
        let saved=db.save_signed_snapshot(&initial,owner.id,"739201","Завершение",Some(CompletionEvidenceInput{document_type:"Акт приёмки".into(),document_reference:"№15 от 18.09.2026".into(),comment:"Работы приняты".into(),stage_uids:vec!["stage-1".into()]})).unwrap();
        assert_eq!(saved.completion_event_ids.len(),1);
        let report=db.verify_audit_log(owner.id,"739201",Some(saved.project_id)).unwrap();
        assert_eq!(report.invalid_events,0);assert_eq!(report.checked_events,3);
        let mut printable=crate::production::build_report(&initial,chrono::NaiveDate::from_ymd_opt(2026,9,18).unwrap()).unwrap();
        attach_completion_confirmations(&db,saved.project_id,&mut printable).unwrap();
        assert!(printable.stages[0].completion_confirmation.as_ref().unwrap().signature_valid);
    }

    #[test]
    fn completion_scope_must_match_exactly_and_branch_requires_explicit_targets() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let mut snapshot=sample(StageStatus::Work);
        snapshot.stages.push(ProductionStageInput { uid:"stage-2".into(),seq:2,sort:1,parent_uid:Some("stage-1".into()),title:"Зависимый этап".into(),executor:"Исполнитель".into(),addressees:"Предприятие".into(),start:"2026-09-02".into(),deadline:"2026-09-19".into(),status:StageStatus::Work,comment:String::new() });
        snapshot.next_seq=3;
        let created=db.save_signed_snapshot(&snapshot,owner.id,"739201","Создание",None).unwrap();
        snapshot=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        snapshot.stages.iter_mut().for_each(|stage| stage.status=StageStatus::Done);
        let one_stage=CompletionEvidenceInput { document_type:"Акт приёмки".into(),document_reference:"№16".into(),comment:"Подтверждён один этап".into(),stage_uids:vec!["stage-1".into()] };
        let error=db.save_signed_snapshot(&snapshot,owner.id,"739201","Завершение",Some(one_stage)).unwrap_err();
        assert!(error.contains("Состав подтверждаемых этапов"));
        let branch=CompletionEvidenceInput { document_type:"Акт приёмки".into(),document_reference:"№17".into(),comment:"Подтверждена вся ветка".into(),stage_uids:vec!["stage-1".into(),"stage-2".into()] };
        let saved=db.save_signed_snapshot(&snapshot,owner.id,"739201","Завершение ветки",Some(branch)).unwrap();
        assert_eq!(saved.completion_event_ids.len(),2);
    }

    #[test]
    fn wrong_pin_empty_comment_and_tampering_are_detected() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);let snapshot=sample(StageStatus::Work);
        assert!(db.save_signed_snapshot(&snapshot,owner.id,"bad-pin","Создание",None).is_err());
        assert!(db.save_signed_snapshot(&snapshot,owner.id,"739201","",None).is_err());
        let saved=db.save_signed_snapshot(&snapshot,owner.id,"739201","Создание",None).unwrap();
        { let conn=db.conn.lock().unwrap();conn.execute("UPDATE audit_event SET comment='Подмена' WHERE event_id=?1",[saved.change_event_id]).unwrap(); }
        let report=db.verify_audit_log(owner.id,"739201",Some(saved.project_id)).unwrap();
        assert_eq!(report.invalid_events,1);assert!(report.errors[0].contains("не совпадают"));
    }

    #[test]
    fn completed_stage_cannot_be_deleted_or_reidentified_without_admin() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let manager=db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Руководитель".into(),pin:"111111".into(),is_admin:false,role:Some("project_manager".into()),admin_user_id:Some(owner.id),admin_pin:Some("739201".into()) }).unwrap();
        let created=db.save_signed_snapshot(&sample(StageStatus::Done),owner.id,"739201","Создание выполненного этапа",Some(CompletionEvidenceInput { document_type:"Акт приёмки".into(),document_reference:"№18".into(),comment:"Работы приняты".into(),stage_uids:vec!["stage-1".into()] })).unwrap();
        let original=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        let mut removed=original.clone();removed.stages.clear();
        assert!(db.save_signed_snapshot(&removed,manager.id,"111111","Удаление выполненного этапа",None).unwrap_err().contains("только администратор"));
        let mut replaced=original.clone();replaced.stages[0].uid="replacement-stage".into();replaced.stages[0].status=StageStatus::Work;
        assert!(db.save_signed_snapshot(&replaced,manager.id,"111111","Замена идентификатора",None).unwrap_err().contains("только администратор"));
        assert_eq!(db.load_snapshot_by_id(created.project_id).unwrap().unwrap().stages[0].status,StageStatus::Done);
        let saved=db.save_signed_snapshot(&removed,owner.id,"739201","Удаление администратором",None).unwrap();
        let loaded=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        assert!(loaded.stages.is_empty());
        assert_eq!(loaded.base_revision.as_deref(),Some(saved.base_revision.as_str()));
        assert_eq!(db.verify_audit_log(owner.id,"739201",Some(created.project_id)).unwrap().invalid_events,0);
    }

    #[test]
    fn event_cannot_use_an_unregistered_signing_key_even_with_a_matching_fingerprint() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let created=db.save_signed_snapshot(&sample(StageStatus::Done),owner.id,"739201","Создание",Some(CompletionEvidenceInput { document_type:"Акт приёмки".into(),document_reference:"№19".into(),comment:"Работы приняты".into(),stage_uids:vec!["stage-1".into()] })).unwrap();
        let completion_id=&created.completion_event_ids[0];
        let forged_key=SigningKey::from_bytes(&[77;32]);
        let forged_public=B64.encode(forged_key.verifying_key().to_bytes());
        {
            let conn=db.conn.lock().unwrap();
            let event_hash:String=conn.query_row("SELECT event_hash FROM audit_event WHERE event_id=?1",[completion_id],|row|row.get(0)).unwrap();
            let forged_signature=B64.encode(forged_key.sign(event_hash.as_bytes()).to_bytes());
            conn.execute("UPDATE audit_event SET public_key=?1,signature=?2 WHERE event_id=?3",params![forged_public,forged_signature,completion_id]).unwrap();
        }
        let report=db.verify_audit_log(owner.id,"739201",Some(created.project_id)).unwrap();
        assert_eq!(report.invalid_events,1);
        assert!(report.errors.iter().any(|error|error.contains("отпечаток")));
        // Re-sign the payload with the attacker's matching fingerprint as well.
        // Cryptographic self-consistency must not establish the author's identity.
        {
            let conn=db.conn.lock().unwrap();
            let (payload_json,previous_hash):(String,String)=conn.query_row("SELECT payload_json,previous_hash FROM audit_event WHERE event_id=?1",[completion_id],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();
            let mut payload:serde_json::Value=serde_json::from_str(&payload_json).unwrap();
            let fingerprint=sha256_hex(&forged_key.verifying_key().to_bytes())[..16].to_uppercase();
            payload["keyFingerprint"]=serde_json::Value::String(fingerprint.clone());
            let payload_json=serde_json::to_string(&payload).unwrap();
            let mut digest_input=previous_hash.as_bytes().to_vec();digest_input.extend_from_slice(payload_json.as_bytes());
            let event_hash=sha256_hex(&digest_input);
            let signature=B64.encode(forged_key.sign(event_hash.as_bytes()).to_bytes());
            conn.execute("UPDATE audit_event SET key_fingerprint=?1,payload_json=?2,event_hash=?3,signature=?4 WHERE event_id=?5",params![fingerprint,payload_json,event_hash,signature,completion_id]).unwrap();
        }
        let report=db.verify_audit_log(owner.id,"739201",Some(created.project_id)).unwrap();
        assert_eq!(report.invalid_events,1);
        assert!(report.errors.iter().any(|error|error.contains("зарегистрированному профилю")));
        let loaded=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        let mut printable=crate::production::build_report(&loaded,chrono::NaiveDate::from_ymd_opt(2026,9,18).unwrap()).unwrap();
        attach_completion_confirmations(&db,created.project_id,&mut printable).unwrap();
        assert!(!printable.stages[0].completion_confirmation.as_ref().unwrap().signature_valid);
    }

    #[test]
    fn legacy_event_without_changes_survives_profile_deactivation_and_revision_metadata() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let signer=db.create_audit_user(CreateAuditUserInput { enterprise: String::new(), display_name:"Прежний проверяющий".into(),pin:"111111".into(),is_admin:false,role:Some("reviewer".into()),admin_user_id:Some(owner.id),admin_pin:Some("739201".into()) }).unwrap();
        let created=db.save_signed_snapshot(&sample(StageStatus::Work),signer.id,"111111","Создание",None).unwrap();
        {
            let conn=db.conn.lock().unwrap();
            let (_,key)=authenticate(&conn,signer.id,"111111",RoleRequirement::AnySigner).unwrap();
            let payload_json:String=conn.query_row("SELECT payload_json FROM audit_event WHERE event_id=?1",[&created.change_event_id],|row|row.get(0)).unwrap();
            let mut payload:serde_json::Value=serde_json::from_str(&payload_json).unwrap();
            payload.as_object_mut().unwrap().remove("changes");
            let payload_json=serde_json::to_string(&payload).unwrap();
            let event_hash=sha256_hex(payload_json.as_bytes());
            let signature=B64.encode(key.sign(event_hash.as_bytes()).to_bytes());
            conn.execute("UPDATE audit_event SET payload_json=?1,event_hash=?2,signature=?3,changes_json='[]' WHERE event_id=?4",params![payload_json,event_hash,signature,created.change_event_id]).unwrap();
            conn.execute("UPDATE audit_user SET active=0,revoked_at='2026-10-01' WHERE id=?1",[signer.id]).unwrap();
        }
        let report=db.verify_audit_log(owner.id,"739201",Some(created.project_id)).unwrap();
        assert_eq!(report.invalid_events,0);
        let mut loaded=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        let signed_hash=snapshot_hash(&loaded).unwrap();
        loaded.base_revision=None;
        assert!(!serde_json::to_string(&loaded).unwrap().contains("baseRevision"));
        assert_eq!(snapshot_hash(&loaded).unwrap(),signed_hash);
    }

    #[test]
    fn signed_change_event_contains_automatic_before_after_values() {
        let db=ProductionDb::memory().unwrap();let owner=admin(&db);
        let mut snapshot=sample(StageStatus::Work);
        let created=db.save_signed_snapshot(&snapshot,owner.id,"739201","Создание",None).unwrap();
        snapshot=db.load_snapshot_by_id(created.project_id).unwrap().unwrap();
        snapshot.project.deadline="2026-10-15".into();
        snapshot.stages[0].executor="Новый исполнитель".into();
        snapshot.stages[0].comment="Получено письмо".into();
        db.save_signed_snapshot(&snapshot,owner.id,"739201","Уточнение графика",None).unwrap();
        let events=db.list_audit_events(Some(created.project_id)).unwrap();
        let changed=&events[0];
        assert!(changed.changes.iter().any(|change|change.entity=="Проект"&&change.field=="Срок исполнения"&&change.before=="2026-09-30"&&change.after=="2026-10-15"));
        assert!(changed.changes.iter().any(|change|change.entity=="Этап"&&change.field=="Исполнитель"&&change.before=="Исполнитель"&&change.after=="Новый исполнитель"));
        assert!(changed.changes.iter().any(|change|change.entity=="Этап"&&change.field=="Комментарий"&&change.before=="—"&&change.after=="Получено письмо"));
        let report=db.verify_audit_log(owner.id,"739201",Some(created.project_id)).unwrap();
        assert_eq!(report.invalid_events,0);
    }
}
