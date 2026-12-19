//! Use the desktop SQLCipher store and the same encrypted backup format.
#[path = "../../src-tauri/src/vault.rs"]
mod shared;
pub use shared::*;

use std::{fs, io::ErrorKind, path::Path};
const AUTOMATIC_MARKER: &[u8] = b"production-cycle-dpapi-v1";

/// A zero-length file left before the first successful creation contains no database.
pub fn browser_file_has_data(db: &Path) -> Result<bool, String> {
    let has_data = match fs::metadata(db) {
        Ok(info) if info.is_file() => info.len() > 0,
        Ok(_) => return Err("Путь рабочей базы должен указывать на файл.".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => false,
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
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

pub fn remember_windows_key(db: &Path) -> Result<(),String> {
    if !uses_windows_key(db)? {
        crate::http::atomic_write(&db.with_extension("cipher-v1"),AUTOMATIC_MARKER)?;
    }
    Ok(())
}

#[cfg(test)]
mod browser_file_tests {
    use super::*;
    #[test]
    fn unfinished_first_creation_and_truncated_encrypted_store_are_distinct() {
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("production-cycle.db");
        assert!(!browser_file_has_data(&db).unwrap());
        fs::write(&db,b"").unwrap();
        assert!(!browser_file_has_data(&db).unwrap());
        remember_windows_key(&db).unwrap();
        assert!(uses_windows_key(&db).unwrap());
        assert!(browser_file_has_data(&db).is_err());
        fs::remove_file(&db).unwrap();
        assert!(browser_file_has_data(&db).is_err());
    }
}
