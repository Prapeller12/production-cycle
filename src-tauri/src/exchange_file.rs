use crate::{
    exchange_core::*,
    production::{load_snapshot_by_id_conn, table_has_column, SCHEMA_VERSION},
    vault,
};
use rusqlite::{params, Connection, OpenFlags};
use std::{io::Write, path::Path};
pub const MAX: usize = 256 * 1024 * 1024;
const LEGACY_LIMIT: usize = 48 * 1024 * 1024;
pub(crate) fn ordinary(c: &Connection, name: &str) -> R<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?1)",[name],|r|r.get(0)).map_err(err)
}
pub fn write(path: &Path, p: &Packet, signature: &str, pass: &str) -> R<()> {
    vault::validate_phrase(pass)?;
    let tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("Нет папки назначения.")?)
        .map_err(err)?;
    let mut c = vault::keyed(tmp.path(), OpenFlags::SQLITE_OPEN_READ_WRITE, Some(pass))?;
    if let Some(image) = &p.image {
        image.write_new(&mut c)?;
    }
    c.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE exchange_header(header TEXT NOT NULL,signature TEXT NOT NULL); CREATE TABLE projects(position INTEGER PRIMARY KEY,body TEXT NOT NULL);").map_err(err)?;
    let tx = c.transaction().map_err(err)?;
    let header = Packet {
        format: p.format.clone(),
        id: p.id.clone(),
        kind: p.kind.clone(),
        store: p.store.clone(),
        epoch: p.epoch.clone(),
        exporter: p.exporter.clone(),
        key: p.key.clone(),
        parts: vec![],
        image: None,
        image_hash: p.image_hash.clone(),
    };
    tx.execute(
        "INSERT INTO exchange_header VALUES(?,?)",
        params![serde_json::to_string(&header).map_err(err)?, signature],
    )
    .map_err(err)?;
    for (index, part) in p.parts.iter().enumerate() {
        tx.execute(
            "INSERT INTO projects VALUES(?,?)",
            params![index, serde_json::to_string(part).map_err(err)?],
        )
        .map_err(err)?;
    }
    tx.commit().map_err(err)?;
    drop(c);
    tmp.as_file().sync_all().map_err(err)?;
    if tmp.as_file().metadata().map_err(err)?.len() > MAX as u64 {
        return Err("Размер полной базы превышает поддерживаемые 256 МиБ. Файл не записан.".into());
    }
    tmp.persist_noclobber(path).map_err(err)?;
    Ok(())
}
fn legacy(c: &Connection, id: String) -> R<Packet> {
    if ordinary(c, "store_pair")? {
        return Err("Выбран один из файлов рабочего хранилища. Скачайте полную базу через окно обмена или выберите согласованную резервную копию.".into());
    }
    if !ordinary(c, "production_cycle")? || !ordinary(c, "production_stage")? {
        return Err("Файл не является базой «Производственный цикл».".into());
    }
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(err)?;
    if v > SCHEMA_VERSION {
        return Err("База создана более новой версией программы.".into());
    }
    let sql = if table_has_column(c, "production_cycle", "deleted_at").map_err(err)? {
        "SELECT id FROM production_cycle WHERE deleted_at IS NULL ORDER BY id LIMIT 1001"
    } else {
        "SELECT id FROM production_cycle ORDER BY id LIMIT 1001"
    };
    let mut s = c.prepare(sql).map_err(err)?;
    let ids = s
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    if ids.len() > 1000 {
        return Err("Превышен предел в 1000 проектов.".into());
    }
    let mut parts = vec![];
    for n in ids {
        let snapshot=load_snapshot_by_id_conn(c,n).map_err(|_|"Неизвестный вариант схемы старой базы. Откройте резервную копию в совместимой прежней версии.".to_string())?.ok_or("Проект отсутствует.")?;
        check(&snapshot)?;
        parts.push(Part {
            guid: format!("legacy-{n}"),
            authority: None,
            epoch: None,
            base: None,
            current: clean(snapshot),
            ops: vec![],
            notes: vec![],
            results: vec![],
            history: vec![],
        })
    }
    let has_profiles = ordinary(c, "audit_user")?
        && table_has_column(c, "audit_user", "role").map_err(err)?
        && table_has_column(c, "audit_user", "active").map_err(err)?
        && c.query_row(
        "SELECT EXISTS(SELECT 1 FROM audit_user WHERE active=1 AND role='admin')", [], |r|r.get::<_,bool>(0)
    ).map_err(err)?;
    if parts.is_empty() && !has_profiles { return Err("В файле нет проектов и действующего администратора.".into()); }
    let image = if has_profiles { Some(crate::exchange_database::Image::from_desktop(c)?) } else { None };
    Ok(Packet {
        format: "legacy".into(),
        id: id.clone(),
        kind: "legacy".into(),
        store: id,
        epoch: String::new(),
        exporter: "Старая база, автор не подтверждён".into(),
        key: String::new(),
        parts,
        image_hash: None,
        image,
    })
}
pub fn read(raw: &[u8], pass: &str) -> R<Packet> {
    with_reader(raw, pass, |c| read_database(c, raw))
}

// Project files and complete databases share the read-only SQLCipher reader.
// Keep the encrypted temporary file alive until its last statement has closed.
pub(crate) fn with_reader<T>(raw:&[u8],pass:&str,reader:impl FnOnce(&Connection)->R<T>)->R<T> {
    if raw.is_empty() || raw.len() > MAX {
        return Err("Размер файла должен быть от 1 байта до 256 МиБ.".into());
    }
    let plain = raw.starts_with(b"SQLite format 3\0");
    let tmp;
    let c = if plain {
        // Read the legacy snapshot in RAM. No plaintext staging file.
        if raw.get(18) == Some(&2) || raw.get(19) == Some(&2) {
            return Err(
                "Снимок в режиме WAL. Создайте согласованную резервную копию в исходной программе."
                    .into(),
            );
        }
        let mut c = Connection::open_in_memory().map_err(err)?;
        #[cfg(feature = "server")]
        c.deserialize_read_exact(rusqlite::MAIN_DB, raw, raw.len(), true).map_err(err)?;
        #[cfg(not(feature = "server"))]
        {
            let ptr = std::ptr::NonNull::new(
                unsafe { rusqlite::ffi::sqlite3_malloc64(raw.len() as u64) }.cast::<u8>(),
            )
            .ok_or("Недостаточно памяти.")?;
            // sqlite3 owns this exact allocation once deserialize takes OwnedData.
            let owned = unsafe {
                std::ptr::copy_nonoverlapping(raw.as_ptr(), ptr.as_ptr(), raw.len());
                rusqlite::serialize::OwnedData::from_raw_nonnull(ptr, raw.len())
            };
            c.deserialize(rusqlite::DatabaseName::Main, owned, true)
                .map_err(err)?;
        }
        c
    } else {
        vault::validate_phrase(pass)?;
        tmp = {
            let mut f = tempfile::NamedTempFile::new().map_err(err)?;
            f.write_all(raw).map_err(err)?;
            f.into_temp_path()
        };
        vault::keyed(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY, Some(pass))?
    };
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;")
        .map_err(err)?;
    #[cfg(feature="server")]
    c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, MAX as i32).map_err(err)?;
    #[cfg(not(feature="server"))]
    c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, MAX as i32);
    let health: String = c
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(err)?;
    if health != "ok" {
        return Err("Копия повреждена.".into());
    }
    reader(&c)
}

pub(crate) fn read_database(c:&Connection, raw:&[u8])->R<Packet> {
    let plain=raw.starts_with(b"SQLite format 3\0");
    if ordinary(c, "single_project")? {
        return Err("Выбран отдельный проект. Откройте «Импорт проекта» после входа администратором.".into());
    }
    if !ordinary(&c, "exchange_header")? {
        if ordinary(&c, "projects")? {
            return Err("В файле полной базы отсутствует подписанный заголовок.".into());
        }
        return legacy(&c, hash(raw));
    }
    if plain || !ordinary(&c, "projects")? {
        return Err("Штатный пакет должен быть зашифрован и содержать таблицу проектов.".into());
    }
    let (header, sig): (String, String) = c
        .query_row("SELECT header,signature FROM exchange_header", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(err)?;
    let mut p: Packet = serde_json::from_str(&header).map_err(err)?;
    let complete = p.complete();
    if (!complete && p.format != "production-cycle-exchange-1")
        || !["assignment", "changes", "receipt"].contains(&p.kind.as_str())
        || complete != p.image_hash.is_some()
        || !p.parts.is_empty()
    {
        return Err("Версия файла обмена не поддерживается.".into());
    }
    if !complete && raw.len() > LEGACY_LIMIT {
        return Err("Файл прежнего формата превышает 48 МиБ.".into());
    }
    let sql = if complete {
        "SELECT body FROM projects ORDER BY position"
    } else {
        "SELECT body FROM projects ORDER BY position LIMIT 1001"
    };
    let mut stmt = c.prepare(sql).map_err(err)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
    let mut projects = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let part: Part = serde_json::from_str(&row.map_err(err)?).map_err(err)?;
        if !projects.insert(part.guid.clone()) || (!complete && p.parts.len() >= 1000) {
            return Err("Повтор проекта или превышен лимит пакета.".into());
        }
        check(&part.current)?;
        if let Some(b) = &part.base {
            check(b)?
        }
        for s in part.ops.iter().chain(&part.notes) {
            if s.change.project != part.guid || !seen.insert(s.change.id.clone()) {
                return Err("Неверная привязка или повтор кода операции.".into());
            }
            verify(&s.key, &s.signature, &s.change)?
        }
        p.parts.push(part)
    }
    verify(&p.key, &sig, &p)?;
    if complete {
        let image = crate::exchange_database::Image::read(&c)?;
        if p.image_hash.as_deref() != Some(image.digest()?.as_str()) {
            return Err("Подпись не соответствует содержимому полной базы.".into());
        }
        let version: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(err)?;
        if version != SCHEMA_VERSION {
            return Err("Версия полной базы не поддерживается этой сборкой.".into());
        }
        image.validate_profiles(&p.key, &p.exporter)?;
        let audit = crate::production::ProductionDb::verify_stored_audit(&c, None)?;
        if !audit.errors.is_empty() {
            return Err(format!(
                "Не удалось подтвердить исходный журнал: {}",
                audit.errors[0]
            ));
        }
        let mut history = image.project_proofs()?;
        for proofs in history.values() {
            crate::audit::transfer_history::verify_chain(proofs)?;
        }
        for part in &mut p.parts {
            part.history = history.remove(&part.guid).unwrap_or_default();
        }
        p.image = Some(image);
    }
    if !complete && p.parts.is_empty() {
        return Err("Нет проектов для обмена.".into());
    }
    Ok(p)
}

#[cfg(test)]
mod desktop_file_checks {
    use super::*;

    /// Manual acceptance input stays outside the repository and the release.
    #[test]
    #[ignore = "requires an operator-supplied desktop backup"]
    fn compare_local_desktop_backup() {
        let path = std::env::var("CYCLE_VERIFY_DESKTOP_DB").unwrap();
        let raw = std::fs::read(&path).unwrap();
        let packet = read(&raw, "").unwrap();
        let image = packet.image.unwrap();
        let original = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut restored = Connection::open_in_memory().unwrap();
        image.write_new(&mut restored).unwrap();
        let mut names = original.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").unwrap();
        for name in names.query_map([], |r|r.get::<_,String>(0)).unwrap() {
            let name = name.unwrap();
            assert!(name.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_'));
            let columns = original.prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid").unwrap()
                .query_map([&name], |r|r.get::<_,String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
            let fields = columns.iter().map(|c|format!("\"{}\"",c.replace('"',"\"\""))).collect::<Vec<_>>().join(",");
            let sql = format!("SELECT {fields} FROM \"{name}\" ORDER BY {fields}");
            let contents = |db:&Connection| {
                let mut query=db.prepare(&sql).unwrap();
                let rows=query.query_map([], |r| (0..columns.len()).map(|i|r.get::<_,rusqlite::types::Value>(i)).collect::<rusqlite::Result<Vec<_>>>()).unwrap();
                rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
            };
            let before=contents(&original); let after=contents(&restored);
            assert!(before==after,"Rows or values differ in {name}: {} vs {}",before.len(),after.len());
        }
        let audit = crate::production::ProductionDb::verify_stored_audit(&restored, None).unwrap();
        println!("Audit verification issues: {}",audit.errors.len());
        println!("Verified source columns and rows: projects={}, stages={}, profiles={}, events={}",image.project_count(),image.stage_count(),image.profile_count(),image.event_count());
    }
}
