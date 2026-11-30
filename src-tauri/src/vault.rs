//! All on-disk business connections in the native application pass through this module.
use chacha20poly1305::{aead::Aead, KeyInit, XChaCha20Poly1305, XNonce};
use rand_core::{OsRng, RngCore};
use rusqlite::{backup::Backup, Connection, OpenFlags};
use std::{fs, io::Read, path::Path, sync::OnceLock, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

static SECRET: OnceLock<Zeroizing<String>> = OnceLock::new();
type Result<T> = std::result::Result<T, String>;
pub fn validate_phrase(s: &str) -> Result<()> {
    if s.chars().count() < 12 || s.len() > 1024 || s.contains('\0') {
        return Err(
            "Введите отдельную парольную фразу длиной от 12 символов (до 1024 байт).".into(),
        );
    }
    Ok(())
}
fn secret() -> Result<Option<&'static str>> {
    match SECRET.get() {
        Some(v) => Ok(Some(v.as_str())),
        None if cfg!(test) => Ok(None),
        None => Err("Хранилище не разблокировано.".into()),
    }
}
#[cfg(all(windows, not(feature="server")))]
pub fn unlock(confirm_new: bool) -> Result<()> {
    let phrase = crate::key_dialog::prompt(confirm_new)?;
    SECRET
        .set(phrase)
        .map_err(|_| "Хранилище уже открыто.".into())
}
#[cfg(not(windows))]
pub fn unlock(_confirm_new: bool) -> Result<()> {
    Err("Нативный комплект предназначен для Windows.".into())
}

/// Check an existing SQLCipher file before installing the secret for this process.
#[cfg(any(feature="server", feature="local-desktop"))]
pub fn unlock_store(path: &Path, phrase: Zeroizing<String>) -> Result<()> {
    validate_phrase(&phrase)?;
    if path.is_file() && !plaintext(path) && fs::metadata(path).map_err(|e|e.to_string())?.len() > 0 {
        keyed(path, OpenFlags::SQLITE_OPEN_READ_ONLY, Some(&phrase))?;
    }
    if let Some(current) = SECRET.get() {
        if current.as_str() == phrase.as_str() { return Ok(()); }
        return Err("Хранилище уже разблокировано. Перезапустите сервер.".into());
    }
    SECRET.set(phrase).map_err(|_|"Хранилище уже открыто.".into())
}

pub fn keyed(path: &Path, flags: OpenFlags, pass: Option<&str>) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
    if let Some(s) = pass {
        let version: String = conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .map_err(|_| "В сборке отсутствует SQLCipher.")?;
        if version.is_empty() {
            return Err("В сборке отсутствует SQLCipher.".into());
        }
        conn.pragma_update(None, "key", s)
            .map_err(|_| "Не удалось открыть ключ базы.")?;
    }
    conn.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA trusted_schema=OFF;")
        .map_err(|e| e.to_string())?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map_err(|_| {
        "Неверная парольная фраза, неподдерживаемый формат или повреждённая база.".to_string()
    })?;
    Ok(conn)
}
pub fn open(path: &Path, flags: OpenFlags) -> Result<Connection> {
    keyed(path, flags, secret()?)
}
pub struct ReadSource {
    connection: Connection,
    _temporary: Option<tempfile::TempPath>,
}
impl std::ops::Deref for ReadSource {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.connection
    }
}
pub fn read(path: &Path) -> Result<ReadSource> {
    let temp = if crate::infrastructure::network::is_local_disk(path) {
        None
    } else {
        let t = tempfile::NamedTempFile::new()
            .map_err(|e| e.to_string())?
            .into_temp_path();
        fs::copy(path, &t).map_err(|e| e.to_string())?;
        Some(t)
    };
    let local = temp.as_deref().unwrap_or(path);
    let connection = open(local, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(ReadSource {
        connection,
        _temporary: temp,
    })
}
fn publish_copy(local: &Path, target: &Path) -> Result<()> {
    let tmp = target.with_extension(format!("secured-{}", Uuid::new_v4()));
    let result = (|| {
        fs::copy(local, &tmp).map_err(|e| e.to_string())?;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&tmp)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        crate::infrastructure::network::atomic_replace(&tmp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
pub fn copy(source: &Connection, dest: &mut Connection) -> Result<()> {
    Backup::new(source, dest)
        .map_err(|e| e.to_string())?
        .run_to_completion(128, Duration::from_millis(1), None)
        .map_err(|e| e.to_string())
}
pub fn backup(source: &Connection, path: &Path) -> Result<()> {
    if crate::infrastructure::network::is_local_disk(path) {
        let mut dest = open(path, OpenFlags::default())?;
        return copy(source, &mut dest);
    }
    let t = tempfile::NamedTempFile::new()
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let mut dest = open(&t, OpenFlags::default())?;
    copy(source, &mut dest)?;
    drop(dest);
    publish_copy(&t, path)
}
pub fn restore(dest: &mut Connection, path: &Path) -> Result<()> {
    let src = read(path)?;
    copy(&src, dest)
}
pub fn protect_backup_history(dir: &Path) -> Result<()> {
    if secret()?.is_none() || !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let p = entry.map_err(|e| e.to_string())?.path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !name.starts_with("production-cycle_") || !name.ends_with(".db") || !plaintext(&p) {
            continue;
        }
        if crate::infrastructure::network::is_local_disk(&p) {
            migrate_plain(&p)?;
        } else {
            let t = tempfile::NamedTempFile::new()
                .map_err(|e| e.to_string())?
                .into_temp_path();
            fs::copy(&p, &t).map_err(|e| e.to_string())?;
            migrate_plain(&t)?;
            publish_copy(&t, &p)?;
        }
    }
    Ok(())
}
pub fn plaintext(path: &Path) -> bool {
    let mut bytes = [0u8; 16];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok()
        && &bytes == b"SQLite format 3\0"
}
// Convert only a verified, quiescent old production file on local disk; replace it after verification.
pub fn check_store_marker(path: &Path) -> Result<()> {
    if secret()?.is_some()
        && path
            .with_extension("cipher-v1")
            .try_exists()
            .map_err(|e| e.to_string())?
        && (!path.try_exists().map_err(|e| e.to_string())? || plaintext(path))
    {
        return Err("Ранее зашифрованная база исчезла или заменена открытым файлом. Работа остановлена. Сверьте источник и восстановите проверенную копию.".into());
    }
    Ok(())
}
pub fn mark_store(path: &Path) -> Result<()> {
    if secret()?.is_none() {
        return Ok(());
    }
    let marker = path.with_extension("cipher-v1");
    if !marker.try_exists().map_err(|e| e.to_string())? {
        crate::infrastructure::network::atomic_write(&marker, b"production-cycle-sqlcipher-v1")?
    }
    Ok(())
}
pub fn migrate_plain(path: &Path) -> Result<()> {
    let Some(pass) = secret()? else { return Ok(()) };
    migrate_with(path, pass)
}
fn migrate_with(path: &Path, pass: &str) -> Result<()> {
    if !plaintext(path) {
        return Ok(());
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(path.with_extension("upgrade.lock"))
        .map_err(|e| e.to_string())?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| "Эту базу уже обновляет другой процесс.")?;
    if !plaintext(path) {
        return Ok(());
    }
    for suffix in ["-wal", "-journal", "-shm"] {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        if Path::new(&s).exists() {
            return Err("У старой базы есть незавершённый журнал. Закройте прежнее приложение и подготовьте согласованную резервную копию.".into());
        }
    }
    let temp = path.with_extension(format!("encrypt-{}", Uuid::new_v4()));
    let result = (|| {
        let source = keyed(path, OpenFlags::SQLITE_OPEN_READ_ONLY, None)?;
        let n:i64=source.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('production_cycle','production_stage')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        let ver: i64 = source
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let check: String = source
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if n != 2 || ver > crate::production::SCHEMA_VERSION || check != "ok" {
            return Err("Исходная база не прошла проверку совместимости.".into());
        }
        // A read-only main connection also makes attached databases read-only on some SQLite versions.
        drop(source);
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|e| e.to_string())?;
        c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
            .map_err(|e| e.to_string())?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        c.execute(
            "ATTACH DATABASE ?1 AS secured KEY ?2",
            rusqlite::params![temp.to_str().ok_or("Путь файла не поддерживается.")?, pass],
        )
        .map_err(|_| "Не удалось подготовить зашифрованную копию.")?;
        c.query_row("SELECT sqlcipher_export('secured')", [], |_| Ok(()))
            .map_err(|e| e.to_string())?;
        c.pragma_update(
            Some(rusqlite::DatabaseName::Attached("secured")),
            "user_version",
            ver,
        )
        .map_err(|e| e.to_string())?;
        c.execute_batch("DETACH DATABASE secured")
            .map_err(|e| e.to_string())?;
        drop(c);
        let protected = keyed(&temp, OpenFlags::SQLITE_OPEN_READ_ONLY, Some(pass))?;
        let check: String = protected
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if check != "ok" || plaintext(&temp) {
            return Err("Не прошла проверка шифрования копии.".into());
        }
        drop(protected);
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&temp)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        crate::infrastructure::network::atomic_replace(&temp, path)
    })();
    if temp.exists() {
        let _ = fs::remove_file(temp);
    }
    result
}
const DRAFT_HEADER: &[u8] = b"PCDRAFT1";
fn draft_key(pass: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0u8; 32]);
    argon2::Argon2::default()
        .hash_password_into(pass.as_bytes(), salt, &mut *key)
        .map_err(|_| "Ошибка защиты черновика.")?;
    Ok(key)
}
pub fn seal_draft(data: &[u8]) -> Result<Vec<u8>> {
    let Some(pass) = secret()? else {
        return Ok(data.to_vec());
    };
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);
    let cipher = XChaCha20Poly1305::new((&*draft_key(pass, &salt)?).into());
    let sealed = cipher
        .encrypt(XNonce::from_slice(&nonce), data)
        .map_err(|_| "Не удалось защитить черновик.")?;
    Ok([DRAFT_HEADER, &salt, &nonce, &sealed].concat())
}
pub fn read_draft(data: &[u8]) -> Result<Vec<u8>> {
    let Some(pass) = secret()? else {
        return Ok(data.to_vec());
    };
    if !data.starts_with(DRAFT_HEADER) || data.len() < 64 {
        return Err("Черновик прежнего формата требует отдельного переноса.".into());
    }
    let key = draft_key(pass, &data[8..24])?;
    let cipher = XChaCha20Poly1305::new((&*key).into());
    cipher
        .decrypt(XNonce::from_slice(&data[24..48]), &data[48..])
        .map_err(|_| "Черновик не прошёл проверку.".into())
}

#[cfg(test)]
mod encryption_tests {
    use super::*;
    const TEST_PHRASE: &str = "test-only-not-a-deployment-key";
    #[test]
    fn migrates_a_plain_working_copy_and_rejects_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("working.db");
        let c = Connection::open(&path).unwrap();
        crate::production::initialize_schema(&c).unwrap();
        c.execute_batch("CREATE TABLE migration_probe(value TEXT); INSERT INTO migration_probe VALUES('контрольный маркер');").unwrap();
        drop(c);
        assert!(plaintext(&path));
        migrate_with(&path, TEST_PHRASE).unwrap();
        assert!(!plaintext(&path));
        assert!(keyed(&path, OpenFlags::SQLITE_OPEN_READ_ONLY, None).is_err());
        assert!(keyed(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            Some("wrong test-only password")
        )
        .is_err());
        let c = keyed(&path, OpenFlags::SQLITE_OPEN_READ_ONLY, Some(TEST_PHRASE)).unwrap();
        let value: String = c
            .query_row("SELECT value FROM migration_probe", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, "контрольный маркер");
        let backup_path = dir.path().join("copy.db");
        let mut dest = keyed(&backup_path, OpenFlags::default(), Some(TEST_PHRASE)).unwrap();
        copy(&c, &mut dest).unwrap();
        drop(dest);
        let b = keyed(
            &backup_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            Some(TEST_PHRASE),
        )
        .unwrap();
        assert_eq!(
            b.query_row("SELECT value FROM migration_probe", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            value
        );
    }
}

const AUTOMATIC_MARKER: &[u8] = b"production-cycle-dpapi-v1";

/// A zero-length file left before the first successful creation contains no database.
pub fn store_file_has_data(db: &Path) -> Result<bool, String> {
    let has_data = match fs::metadata(db) {
        Ok(info) if info.is_file() => info.len() > 0,
        Ok(_) => return Err("Путь рабочей базы должен указывать на файл.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    let marker = db.with_extension("cipher-v1");
    if marker.try_exists().map_err(|e|e.to_string())? && (!has_data || plaintext(db)) {
        return Err("Ранее зашифрованная база исчезла или заменена. Восстановите проверенную копию.".into());
    }
    Ok(has_data)
}

pub fn uses_windows_key(db: &Path) -> Result<bool,String> {
    match fs::read(db.with_extension("cipher-v1")) {
        Ok(marker) => Ok(marker == AUTOMATIC_MARKER),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

pub fn remember_windows_key(db: &Path) -> Result<(),String> {
    if !uses_windows_key(db)? {
        crate::infrastructure::network::atomic_write(&db.with_extension("cipher-v1"),AUTOMATIC_MARKER)?;
    }
    Ok(())
}

#[cfg(test)]
mod automatic_store_tests {
    use super::*;
    #[test]
    fn unfinished_first_creation_and_truncated_encrypted_store_are_distinct() {
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("production-cycle.db");
        assert!(!store_file_has_data(&db).unwrap());
        fs::write(&db,b"").unwrap();
        assert!(!store_file_has_data(&db).unwrap());
        remember_windows_key(&db).unwrap();
        assert!(uses_windows_key(&db).unwrap());
        assert!(store_file_has_data(&db).is_err());
        fs::remove_file(&db).unwrap();
        assert!(store_file_has_data(&db).is_err());
    }
}
