//! Use the desktop SQLCipher store and the same encrypted backup format.
#[path = "../../src-tauri/src/vault.rs"]
mod shared;
pub use shared::*;

pub fn check_browser_files(db: &std::path::Path) -> Result<(), String> {
    if db.with_extension("cipher-v1").try_exists().map_err(|e|e.to_string())?
        && (!db.try_exists().map_err(|e|e.to_string())? || plaintext(db)) {
        return Err("Ранее зашифрованная база исчезла или заменена. Восстановите проверенную копию.".into());
    }
    Ok(())
}
