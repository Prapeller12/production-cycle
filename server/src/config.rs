use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{fs::{self, File, OpenOptions}, path::{Component, Path, PathBuf}, time::Duration};

fn default_idle() -> u64 { 15 * 60 }
fn default_lifetime() -> u64 { 8 * 60 * 60 }

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub listen: String,
    pub public_url: String,
    pub tls: bool,
    pub certificate: String,
    pub private_key: String,
    pub data_directory: String,
    pub max_clients: usize,
    pub session_timeout_seconds: u64,
    #[serde(default = "default_idle")]
    pub idle_timeout_seconds: u64,
    #[serde(default = "default_lifetime")]
    pub session_lifetime_seconds: u64,
    #[serde(default)]
    pub allow_insecure_lan: bool,
    #[serde(default)]
    pub offline_workstation: bool,
}

pub fn io_error(operation: &str, path: &Path, error: impl std::fmt::Display) -> String {
    format!("{operation}\nПуть: {}\nПричина: {error}", path.display())
}

pub fn local_path(path: &Path) -> bool {
    #[cfg(windows)] {
        use std::os::windows::ffi::OsStrExt;
        use std::path::Prefix;
        let Some(Component::Prefix(p)) = path.components().next() else { return false };
        let letter = match p.kind() { Prefix::Disk(l) | Prefix::VerbatimDisk(l) => l, _ => return false };
        let drive: Vec<u16> = std::ffi::OsStr::new(&format!("{}:\\", letter as char)).encode_wide().chain(Some(0)).collect();
        #[link(name = "kernel32")]
        extern "system" { fn GetDriveTypeW(root: *const u16) -> u32; }
        return unsafe { GetDriveTypeW(drive.as_ptr()) } == 3;
    }
    #[cfg(not(windows))] { path.is_absolute() }
}

pub fn inside(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.is_empty() || Path::new(relative).components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("Путь должен быть относительным и находиться внутри серверной папки: {relative}"));
    }
    Ok(root.join(relative))
}

pub fn lock_data(directory: &Path) -> Result<File, String> {
    fs::create_dir_all(directory).map_err(|e| io_error("Не удалось создать папку данных сервера", directory, e))?;
    let path = directory.join("server.lock");
    let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)
        .map_err(|e| io_error("Нет доступа к блокировке сервера", &path, e))?;
    lock.try_lock_exclusive().map_err(|e| io_error("Эта папка данных уже используется другим процессом сервера", &path, e))?;
    Ok(lock)
}

impl Config {
    #[cfg(feature="test-edition")]
    pub fn local_test(root:&Path) -> Result<Self,String> {
        if !local_path(root) {return Err("Распакуйте тестовую программу на локальный диск ПК.".into());}
        let mut c: Self = serde_json::from_str(include_str!("../../config/server.json")).map_err(|e|e.to_string())?;
        c.listen = "127.0.0.1:18080".to_owned();
        c.public_url = format!("http://{}",c.listen);
        c.data_directory = "test-data".to_owned();
        c.offline_workstation = false;
        c.tls = false;
        // Never use a folder redirected to a production store.
        let data=root.join(&c.data_directory);
        if data.try_exists().map_err(|e|e.to_string())? && data.canonicalize().map_err(|e|e.to_string())?!=data {
            return Err("Папка test-data должна находиться рядом с тестовой программой без перенаправлений.".into());
        }
        c.validate()?;
        Ok(c)
    }
    pub fn load(root: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|e| io_error("Не удалось открыть серверную папку", root, e))?;
        if !local_path(&root) { return Err("Сервер нужно запускать с локального диска сервера, а не по UNC или с подключённого сетевого диска.".into()); }
        let path = root.join("config/server.json");
        let bytes=fs::read(&path).map_err(|e| io_error("Не удалось прочитать настройки", &path, e))?;
        let value: Self = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            .map_err(|e| io_error("Некорректный config/server.json", &path, e))?;
        value.validate()?;
        for relative in [&value.data_directory, &value.certificate, &value.private_key] { inside(&root, relative)?; }
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), String> {
        let listen: std::net::SocketAddr = self.listen.parse().map_err(|_| "listen должен содержать IP и порт, например 0.0.0.0:8443")?;
        let public = url::Url::parse(&self.public_url).map_err(|_| "Некорректный publicUrl")?;
        if public.scheme() != if self.tls { "https" } else { "http" } || public.host_str().is_none()
            || !public.username().is_empty() || public.password().is_some() || public.path() != "/"
            || public.query().is_some() || public.fragment().is_some() || public.port_or_known_default() != Some(listen.port()) {
            return Err("publicUrl должен задавать адрес сервера с тем же портом и протоколом, что listen/tls, без пути и пароля.".into());
        }
        if !self.tls && !listen.ip().is_loopback()  {
            return Err("HTTP разрешён только на loopback. Для сетевого доступа настройте HTTPS.".into());
        }
        if !(1..=15).contains(&self.max_clients) || !(30..=3600).contains(&self.session_timeout_seconds) {
            return Err("maxClients должен быть от 1 до 15, sessionTimeoutSeconds — от 30 до 3600.".into());
        }
        if !(60..=3600).contains(&self.idle_timeout_seconds)
            || !(self.idle_timeout_seconds..=86400).contains(&self.session_lifetime_seconds) {
            return Err("Проверьте время бездействия (60–3600 секунд) и срок сеанса (от времени бездействия до 86400 секунд).".into());
        }
        Ok(())
    }
    pub fn prepare_tls(&self, root: &Path) -> Result<(), String> {
        if !self.tls { return Ok(()); }
        let cert = inside(root, &self.certificate)?;
        let key = inside(root, &self.private_key)?;
        if cert.try_exists().map_err(|e| io_error("Не удалось проверить сертификат", &cert, e))?
            && key.try_exists().map_err(|e| io_error("Не удалось проверить ключ TLS", &key, e))? {
            let bytes = fs::read(&cert).map_err(|e| io_error("Не удалось прочитать сертификат", &cert, e))?;
            use rustls::pki_types::{CertificateDer, pem::PemObject};
            let public = CertificateDer::from_pem_slice(&bytes).map_err(|e|format!("Неверный сертификат PEM: {e}"))?;
            let exported = root.join("server.cer");
            // Service has read-only access to application files; --init exports before installation.
            if fs::read(&exported).ok().as_deref() != Some(public.as_ref()) {
                fs::write(exported, public).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        if cert.exists() || key.exists() { return Err("Найден только один из файлов сертификата/ключа TLS. Исправьте комплект; существующий ключ автоматически не заменяется.".into()); }
        let host = url::Url::parse(&self.public_url).map_err(|e| e.to_string())?.host_str().ok_or("Нет адреса сервера")?.to_string();
        let mut hosts = vec![host, "localhost".into(), "127.0.0.1".into()]; hosts.sort(); hosts.dedup();
        let mut params=rcgen::CertificateParams::new(hosts).map_err(|e|e.to_string())?;
        params.not_before=time::OffsetDateTime::now_utc()-time::Duration::days(1);
        params.not_after=time::OffsetDateTime::now_utc()+time::Duration::days(365);
        params.distinguished_name.push(rcgen::DnType::CommonName,"ProductionCycle Server");
        params.extended_key_usages=vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let key_pair=rcgen::KeyPair::generate().map_err(|e|e.to_string())?;
        let generated=params.self_signed(&key_pair).map_err(|e|e.to_string())?;
        for p in [&cert, &key] { fs::create_dir_all(p.parent().ok_or("Нет папки TLS")?).map_err(|e| io_error("Не удалось создать папку TLS", p, e))?; }
        let mut options = OpenOptions::new(); options.create_new(true).write(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        use std::io::Write;
        options.open(&key).and_then(|mut f| f.write_all(key_pair.serialize_pem().as_bytes())).map_err(|e| io_error("Не удалось создать ключ TLS", &key, e))?;
        fs::write(&cert, generated.pem()).map_err(|e| io_error("Не удалось сохранить сертификат", &cert, e))?;
        fs::write(root.join("server.cer"), generated.der()).map_err(|e| e.to_string())?;
        println!("Создан сертификат server.cer. Для штатного HTTPS установите доверие к нему на клиентских ПК либо используйте сертификат вашей организации.");
        Ok(())
    }
}

#[cfg(test)]
mod session_policy {
    use super::*;
    #[test]
    fn old_config_gets_finite_idle_and_lifetime_limits() {
        let mut cfg:Config=serde_json::from_str(include_str!("../../config/server.json")).unwrap();
        cfg.validate().unwrap();
        assert_eq!((cfg.idle_timeout_seconds,cfg.session_lifetime_seconds),(900,28800));
        cfg.session_lifetime_seconds=100;
        assert!(cfg.validate().is_err());
        cfg.session_lifetime_seconds=28800;
        cfg.idle_timeout_seconds=0;
        assert!(cfg.validate().is_err());
    }
}
