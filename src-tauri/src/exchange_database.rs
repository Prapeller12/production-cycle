//! The file contains a complete SQLCipher database. Only data from these native
//! tables may be installed on a workstation. No SQL supplied by the file is run.
use crate::{
    audit,
    exchange_core::{err, Packet, R},
    production::initialize_schema,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::{
    params, params_from_iter,
    types::{ToSql, ValueRef},
    Connection,
};
#[cfg(not(feature="server"))]
use rusqlite::types::{ToSqlOutput, Value};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const TABLES: &[&str] = &[
    "audit_user",
    "production_cycle",
    "production_stage",
    "audit_event",
    "audit_user_change",
    "exchange_store",
    "exchange_project",
    "exchange_outbox",
    "exchange_inbox",
    "exchange_keys",
    "exchange_mapping",
    "exchange_files",
    "exchange_issued",
    "exchange_delivery",
    "exchange_note",
    "exchange_history",
    "sqlite_sequence",
];

#[derive(Clone, Debug, Serialize, PartialEq)]
enum Cell {
    Null,
    Integer(i64),
    Text(String),
}

impl Cell {
    fn text(&self) -> R<&str> {
        match self {
            Self::Text(s) => Ok(s),
            _ => Err("Неверное текстовое поле архива.".into()),
        }
    }
    fn number(&self) -> R<i64> {
        match self {
            Self::Integer(n) => Ok(*n),
            _ => Err("Неверное числовое поле архива.".into()),
        }
    }
}

#[cfg(feature="server")]
impl ToSql for Cell {
    fn to_sql(&self, out: rusqlite::types::Assign) -> rusqlite::Result<()> {
        match self {
            Self::Null => ValueRef::Null,
            Self::Integer(n) => ValueRef::Integer(*n),
            Self::Text(s) => ValueRef::Text(s.as_bytes()),
        }.to_sql(out)
    }
}

#[cfg(not(feature="server"))]
impl ToSql for Cell {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Null => ToSqlOutput::Owned(Value::Null),
            Self::Integer(n) => ToSqlOutput::Owned(Value::Integer(*n)),
            Self::Text(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
        })
    }
}

#[derive(Clone, Debug)]
struct Table {
    name: &'static str,
    columns: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

fn columns(c: &Connection, table: &str) -> R<Vec<String>> {
    let mut schema = "main";
    #[cfg(feature="server")]
    if matches!(table, "audit_user" | "audit_user_change") && crate::split_store::attached(c).map_err(err)? {
        schema = "profiles";
    }
    let ordinary: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema=?1 AND name=?2 AND type='table')", [schema,table], |r|r.get(0)).map_err(err)?;
    if !ordinary {
        return Err(format!("В архиве нет таблицы {table}."));
    }
    let mut q = c
        .prepare("SELECT name FROM pragma_table_info(?) ORDER BY name")
        .map_err(err)?;
    let list = q
        .query_map([table], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    if list.is_empty()
        || list
            .iter()
            .any(|s| !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return Err(format!("Неизвестная структура таблицы {table}."));
    }
    Ok(list)
}
fn names(list: &[String]) -> String {
    list.iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(",")
}

impl Table {
    fn read(c: &Connection, name: &'static str) -> R<Self> {
        let columns = columns(c, name)?;
        // Integer or composite primary keys provide a stable order across copies.
        let mut pk = c
            .prepare("SELECT name FROM pragma_table_info(?) WHERE pk>0 ORDER BY pk")
            .map_err(err)?;
        let order = pk
            .query_map([name], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?;
        let order = if order.is_empty() {
            "name".to_owned()
        } else {
            names(&order)
        };
        let mut sql = format!("SELECT {} FROM {name} ORDER BY {order}", names(&columns));
        #[cfg(feature="server")]
        if name == "sqlite_sequence" && crate::split_store::attached(c).map_err(err)? {
            sql = "SELECT name,seq FROM main.sqlite_sequence UNION ALL SELECT name,seq FROM profiles.sqlite_sequence ORDER BY name".into();
        }
        let mut select = c.prepare(&sql).map_err(err)?;
        let mut cursor = select.query([]).map_err(err)?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next().map_err(err)? {
            let mut values = Vec::with_capacity(columns.len());
            for i in 0..columns.len() {
                values.push(match row.get_ref(i).map_err(err)? {
                    ValueRef::Null => Cell::Null,
                    ValueRef::Integer(n) => Cell::Integer(n),
                    ValueRef::Text(v) => {
                        Cell::Text(std::str::from_utf8(v).map_err(err)?.to_owned())
                    }
                    _ => return Err(format!("Неизвестный тип данных в {name}.")),
                });
            }
            rows.push(values);
        }
        Ok(Self { name, columns, rows })
    }

    fn col(&self, name: &str) -> R<usize> {
        self.columns
            .iter()
            .position(|s| s == name)
            .ok_or_else(|| format!("Нет поля {}.{name}", self.name))
    }
    fn insert(&self, c: &Connection) -> R<()> {
        if columns(c, self.name)? != self.columns {
            return Err(format!(
                "Структура {} отличается от версии программы.",
                self.name
            ));
        }
        self.insert_rows(c)
    }
    fn insert_rows(&self, c: &Connection) -> R<()> {
        #[cfg(feature="server")]
        if self.name == "sqlite_sequence" && crate::split_store::attached(c).map_err(err)? {
            c.execute("DELETE FROM profiles.sqlite_sequence", []).map_err(err)?;
            for row in &self.rows {
                let table = row[self.col("name")?].text()?;
                let schema = if matches!(table, "audit_user"|"audit_user_change") {"profiles"} else {"main"};
                c.execute(&format!("INSERT INTO {schema}.sqlite_sequence(name,seq) VALUES(?,?)"), params![table,row[self.col("seq")?].number()?]).map_err(err)?;
            }
            return Ok(());
        }
        let marks = vec!["?"; self.columns.len()].join(",");
        let mut ins = c
            .prepare(&format!(
                "INSERT INTO {} ({}) VALUES ({marks})",
                self.name,
                names(&self.columns)
            ))
            .map_err(err)?;
        for row in &self.rows {
            ins.execute(params_from_iter(row)).map_err(err)?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct Image {
    tables: Vec<Table>,
    desktop_preferences: Option<Table>,
}
impl Image {
    pub fn read(c: &Connection) -> R<Self> {
        let mut tables = Vec::new();
        for &name in TABLES {
            tables.push(Table::read(c, name)?);
        }
        Ok(Self { tables, desktop_preferences: None })
    }
    #[cfg(feature="server")]
    pub fn read_backup(c:&Connection) -> R<Self> {
        let mut image=Self::read(c)?;
        let has_prefs:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='browser_user_preferences')", [], |r|r.get(0)).map_err(err)?;
        let desktop_preferences = if has_prefs {Some(Table::read(c, "browser_user_preferences")?)} else {None};
        image.desktop_preferences=desktop_preferences;
        Ok(image)
    }
    /// Copy values into the application's own schema. Never install SQL, triggers or views from an upload.
    pub fn from_desktop(source: &Connection) -> R<Self> {
        fn present(c: &Connection, name: &str) -> R<bool> {
            c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?)", [name], |r|r.get(0)).map_err(err)
        }
        let mut clean = Connection::open_in_memory().map_err(err)?;
        initialize_schema(&clean).map_err(err)?;
        let tx = clean.transaction().map_err(err)?;
        tx.execute_batch("PRAGMA defer_foreign_keys=ON").map_err(err)?;
        for &name in TABLES {
            if !present(source, name)? {
                if matches!(name, "production_stage" | "production_cycle" | "audit_user" | "audit_event") {
                    return Err(format!("В исходной базе отсутствует {name}."));
                }
                continue;
            }
            let table = Table::read(source, name)?;
            let target = columns(&tx, name)?;
            if table.columns.iter().any(|c| !target.contains(c)) {
                return Err(format!("Структура {name} новее поддерживаемой. Перенос остановлен."));
            }
            if matches!(name, "exchange_store" | "exchange_project" | "sqlite_sequence") {
                tx.execute(&format!("DELETE FROM {name}"), []).map_err(err)?;
            }
            table.insert_rows(&tx)?;
        }
        tx.commit().map_err(err)?;
        let mut image = Self::read(&clean)?;
        if present(source, "browser_user_preferences")? {
            let prefs = Table::read(source, "browser_user_preferences")?;
            if prefs.columns != ["key_fingerprint","onboarding_seen_at"] {
                return Err("Неизвестная структура настроек профиля.".into());
            }
            image.desktop_preferences = Some(prefs);
        }
        image.check_profiles(None)?;
        Ok(image)
    }
    // Both tables are read in primary-key order. Comparing full rows also
    // detects a changed deadline, parent or status when the counts match.
    pub fn verify_stage_copy(&self, c:&Connection) -> R<()> {
        let source = self.table("production_stage");
        let saved = Table::read(c,"production_stage")?;
        if source.columns != saved.columns || source.rows != saved.rows {
            return Err("Этапы исходной и записанной базы различаются. Перенос отменён.".into())
        }
        Ok(())
    }
    pub fn stage_count(&self) -> usize { self.table("production_stage").rows.len() }
    pub fn digest(&self) -> R<String> {
        let mut sum = Sha256::new();
        sum.update(b"ProductionCycle.WholeDatabase.v1");
        for t in &self.tables {
            let header = serde_json::to_vec(&(t.name, &t.columns, t.rows.len())).map_err(err)?;
            sum.update((header.len() as u64).to_be_bytes());
            sum.update(header);
            for row in &t.rows {
                let data = serde_json::to_vec(row).map_err(err)?;
                sum.update((data.len() as u64).to_be_bytes());
                sum.update(data);
            }
        }
        Ok(format!("{:x}", sum.finalize()))
    }
    fn table(&self, name: &str) -> &Table {
        self.tables
            .iter()
            .find(|t| t.name == name)
            .expect("all native tables are read together")
    }
    pub fn install(&self, c: &Connection) -> R<()> {
        let occupied: bool = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM audit_user) OR EXISTS(SELECT 1 FROM production_cycle)",
                [],
                |r| r.get(0),
            )
            .map_err(err)?;
        if occupied {
            return Err("Полное восстановление возможно только в пустой базе.".into());
        }
        c.execute_batch("PRAGMA defer_foreign_keys=ON")
            .map_err(err)?;
        for t in &self.tables {
            // The project trigger, the store initializer and AUTOINCREMENT populate these on a new DB.
            if matches!(
                t.name,
                "exchange_store" | "exchange_project" | "sqlite_sequence"
            ) {
                c.execute(&format!("DELETE FROM {}", t.name), [])
                    .map_err(err)?;
            }
            t.insert(c)?;
        }
        if let Some(prefs) = &self.desktop_preferences {
            c.execute_batch("CREATE TABLE IF NOT EXISTS browser_user_preferences(key_fingerprint TEXT PRIMARY KEY, onboarding_seen_at TEXT NOT NULL)").map_err(err)?;
            prefs.insert(c)?;
        }
        if c.prepare("PRAGMA foreign_key_check")
            .map_err(err)?
            .exists([])
            .map_err(err)?
        {
            return Err("При переносе нарушены связи между записями.".into());
        }
        Ok(())
    }
    #[cfg(feature="server")]
    pub fn replace_live(&self, c: &mut Connection) -> R<()> {
        let tx = c.transaction().map_err(err)?;
        tx.execute_batch("PRAGMA defer_foreign_keys=ON; DROP TABLE IF EXISTS main.browser_user_preferences;").map_err(err)?;
        for table in TABLES.iter().rev() {
            tx.execute(&format!("DELETE FROM {table}"), []).map_err(err)?;
        }
        self.install(&tx)?;
        tx.commit().map_err(err)
    }
    pub fn write_new(&self, c: &mut Connection) -> R<()> {
        initialize_schema(c).map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        self.install(&tx)?;
        tx.commit().map_err(err)
    }
    pub fn validate_profiles(&self, sender_key: &str, sender_name: &str) -> R<()> {
        self.check_profiles(Some((sender_key, sender_name)))
    }
    fn check_profiles(&self, sender: Option<(&str, &str)>) -> R<()> {
        let users = self.table("audit_user");
        let name = users.col("display_name")?;
        let public = users.col("public_key")?;
        let fingerprint = users.col("key_fingerprint")?;
        let active = users.col("active")?;
        let role = users.col("role")?;
        let deleted = users.col("deleted_at")?;
        let wrap = [
            (users.col("encrypted_private_key")?, 48),
            (users.col("kdf_salt")?, 16),
            (users.col("encryption_nonce")?, 12),
        ];
        let mut registered_count = 0;
        let mut admins = 0;
        let mut sender_is_active = sender.is_none();
        for row in &users.rows {
            let key = row[public].text()?;
            let raw = B64.decode(key).map_err(err)?;
            if raw.len() != 32
                || row[fingerprint].text()? != crate::exchange_core::hash(&raw)[..16].to_uppercase()
            {
                return Err("Открытый ключ не соответствует отпечатку профиля.".into());
            }
            if matches!(row[deleted], Cell::Null) { registered_count += 1; }
            if row[active].number()? == 1 {
                let role = row[role].text()?;
                if !matches!(role, "admin" | "reviewer" | "project_manager")
                    || !matches!(row[deleted], Cell::Null)
                {
                    return Err("Недопустимое состояние профиля в файле.".into());
                }
                admins += i64::from(role == "admin");
                sender_is_active |= sender == Some((key, row[name].text()?));
                for (column, size) in wrap {
                    if B64.decode(row[column].text()?).map_err(err)?.len() != size {
                        return Err("Повреждён защищённый ключ профиля.".into());
                    }
                }
            }
        }
        if !sender_is_active
            || admins == 0
            || admins > audit::MAX_ADMINISTRATORS
            || registered_count > audit::MAX_REGISTERED_USERS
        {
            return Err("Состав профилей или полномочия отправителя не подтверждены.".into());
        }
        Ok(())
    }
    pub fn admins(&self) -> R<Vec<serde_json::Value>> {
        let t = self.table("audit_user");
        let (id, name, role, active, fp) = (
            t.col("id")?,
            t.col("display_name")?,
            t.col("role")?,
            t.col("active")?,
            t.col("key_fingerprint")?,
        );
        t.rows.iter().filter(|r|matches!(&r[role],Cell::Text(v) if v=="admin") && matches!(r[active],Cell::Integer(1)))
            .map(|r|Ok(serde_json::json!({"id":r[id].number()?,"name":r[name].text()?,"fingerprint":r[fp].text()?}))).collect()
    }
    pub fn profile_count(&self) -> usize {
        self.table("audit_user").rows.len()
    }
    pub fn event_count(&self) -> usize {
        self.table("audit_event").rows.len() + self.table("exchange_history").rows.len()
    }
    pub fn project_count(&self) -> usize {
        self.table("production_cycle").rows.len()
    }
    pub fn add_missing_profiles(&self, c: &rusqlite::Transaction, actor:i64, pin:Option<&str>) -> R<Vec<String>> {
        let t = self.table("audit_user");
        let (id, key, name, role, active) = (
            t.col("id")?,
            t.col("public_key")?,
            t.col("display_name")?,
            t.col("role")?,
            t.col("active")?,
        );
        let history=self.table("audit_user_change");
        let owner=history.col("target_user_id")?;
        let payload=history.col("payload_json")?;
        let mut companies=HashMap::new();
        for row in &history.rows {
            let change:serde_json::Value=serde_json::from_str(row[payload].text()?).map_err(err)?;
            if let Some(name)=change["enterpriseAfter"].as_str() {
                companies.insert(row[owner].number()?,audit::enterprise_name(name)?);
            }
        }
        let mut report = Vec::new();
        let cols: Vec<_> = t
            .columns
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != id)
            .map(|(_, s)| s.clone())
            .collect();
        if t.columns != columns(c, "audit_user")? {
            return Err("Структура профилей несовместима.".into());
        }
        let sql = format!(
            "INSERT INTO audit_user ({}) VALUES ({})",
            names(&cols),
            vec!["?"; cols.len()].join(",")
        );
        for r in &t.rows {
            if r[active].number()? != 1 {
                continue;
            }
            let pubkey = r[key].text()?;
            let title = r[name].text()?;
            let exists: bool = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM audit_user WHERE public_key=?)",
                    [pubkey],
                    |r| r.get(0),
                )
                .map_err(err)?;
            if exists {
                continue;
            }
            let counts:(i64,i64,bool)=c.query_row("SELECT count(*),count(*) FILTER(WHERE role='admin' AND active=1),EXISTS(SELECT 1 FROM audit_user WHERE display_name=?) FROM audit_user WHERE deleted_at IS NULL",[title],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(err)?;
            let reason = if counts.2 {
                Some("это имя принадлежит другому ключу")
            } else if counts.0 >= audit::MAX_REGISTERED_USERS {
                Some("достигнут предел профилей")
            } else if r[role].text()? == "admin" && counts.1 >= audit::MAX_ADMINISTRATORS {
                Some("уже назначены два администратора")
            } else {
                None
            };
            if let Some(why) = reason {
                report.push(format!("{title} — пропущен: {why}"));
                continue;
            }
            c.execute(
                &sql,
                params_from_iter(
                    r.iter()
                        .enumerate()
                        .filter(|(i, _)| *i != id)
                        .map(|(_, v)| v),
                ),
            )
            .map_err(err)?;
            let company=companies.get(&r[id].number()?).map(String::as_str).unwrap_or("");
            if let Some(pin)=pin.filter(|_|!company.is_empty()) {
                audit::user_administration::set_initial_enterprise(c,c.last_insert_rowid(),company,actor,pin)?;
            }
            let role_name = match r[role].text()? {
                "admin" => "администратор",
                "reviewer" => "проверяющий",
                _ => "руководитель проекта",
            };
            let fp = r[t.col("key_fingerprint")?].text()?;
            let suffix=if company.is_empty(){String::new()}else{format!(" · {company}")};
            report.push(format!("{title} — добавлен, {role_name}, ключ {fp}{suffix}"));
        }
        Ok(report)
    }
    pub fn project_proofs(&self) -> R<HashMap<String, Vec<audit::transfer_history::Proof>>> {
        use audit::transfer_history::Proof;
        let projects = self.table("exchange_project");
        let (id, guid) = (projects.col("project_id")?, projects.col("guid")?);
        let by_id: HashMap<_, _> = projects
            .rows
            .iter()
            .map(|r| Ok((r[id].number()?, r[guid].text()?)))
            .collect::<R<_>>()?;
        let mut result: HashMap<String, Vec<Proof>> = HashMap::new();
        for (table, seq, payload) in [
            ("audit_event", "seq", "payload_json"),
            ("exchange_history", "source_seq", "payload"),
        ] {
            let t = self.table(table);
            let (pid, s, p, h, signature, key) = (
                t.col("project_id")?,
                t.col(seq)?,
                t.col(payload)?,
                t.col("event_hash")?,
                t.col("signature")?,
                t.col("public_key")?,
            );
            for r in &t.rows {
                let guid = by_id
                    .get(&r[pid].number()?)
                    .ok_or("В журнале неизвестный проект.")?;
                result.entry((*guid).to_owned()).or_default().push(Proof {
                    seq: r[s].number()?,
                    payload: r[p].text()?.into(),
                    hash: r[h].text()?.into(),
                    signature: r[signature].text()?.into(),
                    key: r[key].text()?.into(),
                });
            }
        }
        Ok(result)
    }
    pub fn bind_workstation(c: &Connection, p: &Packet, shared: bool) -> R<()> {
        // A second PC has its own identity. Reusing the sender's store ID would confuse replies.
        let (new_id, new_epoch) = (crate::exchange_core::uid(), crate::exchange_core::uid());
        c.execute(
            "UPDATE exchange_store SET uid=?,generation=? WHERE singleton=1",
            params![new_id, new_epoch],
        )
        .map_err(err)?;
        if !shared && p.kind == "receipt" {
            for part in &p.parts {
                c.execute(
                    "UPDATE exchange_project SET authority=?,generation=?,baseline=? WHERE guid=?",
                    params![
                        p.store,
                        p.epoch,
                        serde_json::to_string(&part.current).map_err(err)?,
                        part.guid
                    ],
                )
                .map_err(err)?;
            }
            // Already present on the parent. Only subsequent local edits need to travel upstream.
            c.execute("DELETE FROM exchange_outbox", []).map_err(err)?;
        } else if shared {
            c.execute(
                "UPDATE exchange_project SET authority=NULL,generation=NULL,baseline=NULL",
                [],
            )
            .map_err(err)?;
        }
        Ok(())
    }
}
