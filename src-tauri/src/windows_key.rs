//! Only the protected blob is persisted. Windows owns the wrapping key.
use std::path::Path;
use zeroize::Zeroizing;

pub fn load(path: &Path) -> Result<Zeroizing<String>, String> {
    let wrapped = std::fs::read(path).map_err(|e| format!("Не удалось прочитать ключ Windows: {e}"))?;
    let plain = transform(&wrapped, false)?;
    std::str::from_utf8(&plain).map(|s| Zeroizing::new(s.to_owned()))
        .map_err(|_| "Формат ключа хранилища повреждён.".into())
}

pub fn save(path: &Path, secret: &str) -> Result<(), String> {
    let wrapped = transform(secret.as_bytes(), true)?;
    crate::infrastructure::network::atomic_write(path, &wrapped)
}

#[cfg(windows)]
fn transform(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    use std::{ffi::c_void, ptr::{null, null_mut}};
    use zeroize::Zeroize;
    #[repr(C)]
    struct Blob { size: u32, data: *mut u8 }
    #[link(name="crypt32")]
    extern "system" {
        fn CryptProtectData(input: *const Blob, description: *const u16, entropy: *const Blob,
            reserved: *mut c_void, prompt: *mut c_void, flags: u32, output: *mut Blob) -> i32;
        fn CryptUnprotectData(input: *const Blob, description: *mut *mut u16, entropy: *const Blob,
            reserved: *mut c_void, prompt: *mut c_void, flags: u32, output: *mut Blob) -> i32;
    }
    #[link(name="kernel32")]
    extern "system" { fn LocalFree(memory: *mut c_void) -> *mut c_void; }
    if bytes.is_empty() || bytes.len() > 65536 { return Err("Некорректная длина ключа.".into()); }
    let input = Blob { size: bytes.len() as u32, data: bytes.as_ptr().cast_mut() };
    let mut output = Blob { size: 0, data: null_mut() };
    // CRYPTPROTECT_UI_FORBIDDEN, current Windows account (including a service identity).
    let ok = unsafe {
        if protect { CryptProtectData(&input, null(), null(), null_mut(), null_mut(), 1, &mut output) }
        else { CryptUnprotectData(&input, null_mut(), null(), null_mut(), null_mut(), 1, &mut output) }
    };
    if ok == 0 {
        return Err(format!("Windows не смогла открыть или сохранить ключ. Используйте учётную запись запуска этой базы. {}", std::io::Error::last_os_error()));
    }
    // On success both functions return a LocalAlloc allocation owned by the caller.
    let slice = unsafe { std::slice::from_raw_parts_mut(output.data, output.size as usize) };
    let result = Zeroizing::new(slice.to_vec());
    slice.zeroize();
    unsafe { LocalFree(output.data.cast()); }
    Ok(result)
}

#[cfg(not(windows))]
fn transform(_: &[u8], _: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    Err("Автоматический ключ серверной поставки требует Windows DPAPI.".into())
}
