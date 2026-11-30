//! The standalone EXE opens one local store per extracted installation.
use std::{fs::{File, OpenOptions}, path::Path};
use base64::{Engine, engine::general_purpose::STANDARD};
use fs2::FileExt;
use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;
use crate::{vault, windows_key};

pub fn open(path: &Path) -> Result<File, String> {
    let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true)
        .open(path.with_extension("desktop.lock")).map_err(|e| e.to_string())?;
    FileExt::try_lock_exclusive(&lock).map_err(|e| {
        if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
            "Эта база уже открыта. Перейдите к запущенному окну программы.".to_owned()
        } else { format!("Не удалось заблокировать рабочую базу: {e}") }
    })?;
    let has_data = vault::store_file_has_data(path)?;
    let key = path.with_file_name("vault-key.dpapi");
    if key.try_exists().map_err(|e| e.to_string())? {
        vault::unlock_store(path, windows_key::load(&key)?)?;
    } else if vault::uses_windows_key(path)? {
        return Err("Отсутствует vault-key.dpapi. Восстановите ключ этой установки под прежней учётной записью Windows или перенесите полную выгрузку в отдельную установку.".into());
    } else {
        let secret = if has_data && !vault::plaintext(path) {
            crate::infrastructure::startup::update("Введите прежнюю фразу хранилища один раз…");
            crate::key_dialog::prompt(false)?
        } else {
            let mut random = Zeroizing::new([0u8; 32]);
            OsRng.try_fill_bytes(&mut *random).map_err(|e| e.to_string())?;
            Zeroizing::new(STANDARD.encode(&random[..]))
        };
        vault::unlock_store(path, secret.clone())?;
        windows_key::save(&key, &secret)?;
    }
    Ok(lock)
}
