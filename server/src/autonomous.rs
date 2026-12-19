//! Standalone Windows edition. Only program resources travel with the EXE.
//! Use the actual signed-in profile even when the parent provides a custom environment.
use crate::{config::{self, Config}, http, launcher};
use std::{
    fs, net::{Ipv4Addr, TcpListener}, path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool}, time::{Duration, Instant},
};

const PREFERRED_PORT:u16=18081;
const DATA:&str="data";

#[cfg(windows)]
fn local_profile() -> Result<PathBuf,String> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    #[link(name="kernel32")]
    extern "system" {
        fn GetCurrentProcess()->isize;
        fn CloseHandle(handle:isize)->i32;
    }
    #[link(name="advapi32")]
    extern "system" {
        fn OpenProcessToken(process:isize,rights:u32,token:*mut isize)->i32;
    }
    #[link(name="userenv")]
    extern "system" {
        fn GetUserProfileDirectoryW(token:isize,directory:*mut u16,size:*mut u32)->i32;
    }
    // Resolve the account from the process, even for Run as different user.
    // The launcher's USERPROFILE/LOCALAPPDATA may belong to a different login.
    const TOKEN_QUERY:u32=0x0008;
    let mut token=0;
    if unsafe{OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut token)}==0{
        return Err(format!("Не удалось определить пользователя Windows. {}",std::io::Error::last_os_error()));
    }
    let mut directory=vec![0u16;32768];
    let mut size=directory.len() as u32;
    let ok=unsafe{GetUserProfileDirectoryW(token,directory.as_mut_ptr(),&mut size)};
    let error=std::io::Error::last_os_error();
    unsafe {CloseHandle(token);}
    let end=directory.iter().position(|&v|v==0).unwrap_or(0);
    if ok==0 || end==0 {return Err(format!("Не удалось открыть профиль пользователя Windows. {error}"))}
    let base=PathBuf::from(OsString::from_wide(&directory[..end]));
    if !base.is_absolute() {return Err("Требуется локальный профиль Windows.".into())}
    Ok(base)
}
#[cfg(not(windows))]
fn local_profile()->Result<PathBuf,String>{
    Err("Автономная версия предназначена для Windows x64.".to_owned())
}

fn prepare(base:&Path)->Result<PathBuf,String>{
    let mut current=base.canonicalize().map_err(|e|config::io_error("Недоступна папка Windows",base,e))?;
    if !config::local_path(&current){return Err("Для данных требуется локальный диск этого компьютера.".into())}
    for dir in ["AppData","Local","ProductionCycle","Autonomous",DATA] {
        let next=current.join(dir);
        if !next.try_exists().map_err(|e|e.to_string())? {
            if let Err(e)=fs::create_dir(&next) {
                if e.kind()!=std::io::ErrorKind::AlreadyExists {
                    return Err(config::io_error("Не удалось создать папку программы",&next,e))
                }
            }
        }
        let real=next.canonicalize().map_err(|e|config::io_error("Недоступна папка программы",&next,e))?;
        if real!=next || !real.is_dir() {
            return Err(config::io_error("Нужна локальная папка без перенаправлений",&next,"проверьте расположение данных"));
        }
        current=real;
    }
    current.pop();
    Ok(current)
}

fn settings(port:u16)->Result<Config,String>{
    if port==0{return Err("Не выбран локальный порт.".into())}
    let mut c:Config=serde_json::from_str(include_str!("../../config/server.json")).map_err(|e|e.to_string())?;
    c.listen=format!("127.0.0.1:{port}");
    c.public_url=format!("http://{}",c.listen);
    c.data_directory=DATA.into();
    c.tls=false;
    c.allow_insecure_lan=false;
    // Keep the same per-profile permissions and multi-browser editing as the latest server.
    c.offline_workstation=false;
    c.validate()?;
    Ok(c)
}

fn existing(root:&Path)->Option<Config>{
    let path=root.join(DATA).join("running.json");
    let runtime:serde_json::Value=serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let active=settings(u16::try_from(runtime.get("port")?.as_u64()?).ok()?).ok()?;
    if runtime.get("instance")?.as_str()?!=launcher::identity(root,&active){return None}
    launcher::running(root,&active).then_some(active)
}

fn reserve(port:u16)->Result<TcpListener,String>{
    TcpListener::bind((Ipv4Addr::LOCALHOST,port))
        .or_else(|_|TcpListener::bind((Ipv4Addr::LOCALHOST,0)))
        .map_err(|e|format!("Windows не разрешила открыть локальный адрес на этом ПК. {e}"))
}

pub fn entry()->Result<(),String>{
    let args=std::env::args().skip(1).collect::<Vec<_>>();
    let op=match args.as_slice(){
        []=>"",
        [a] if matches!(a.as_str(),"--check"|"--serve"|"--stop")=>a.as_str(),
        _=>return Err("Автономная программа не принимает внешние настройки, пути и сетевые адреса.".into())
    };
    let root=prepare(&local_profile()?)?;
    let current=existing(&root);
    if op=="--stop" || op=="--check" {
        let active=current.ok_or("Автономная версия сейчас не запущена.")?;
        return if op=="--stop"{launcher::stop(&root,&active)}else{Ok(())}
    }
    if let Some(active)=current {
        if op=="--serve"{return Err("Программа уже запущена.".into())}
        return launcher::open_browser(&active)
    }
    // Keep this socket until it becomes the HTTP listener. Avoid a second bind.
    let listener=reserve(PREFERRED_PORT)?;
    let config=settings(listener.local_addr().map_err(|e|e.to_string())?.port())?;
    let (tx,rx)=std::sync::mpsc::channel();
    let browser_config=config.clone();
    let manual=op.is_empty();
    let opener=std::thread::spawn(move||{
        if rx.recv().is_ok() && manual {
            if let Err(error)=launcher::open_browser(&browser_config){launcher::notice(&error,true)}
        }
    });
    let result=http::run_bound(&root,config,Arc::new(AtomicBool::new(false)),"autonomous",Some(tx),Some(listener));
    let _=opener.join();
    if manual && result.as_ref().err().is_some_and(|e|e.contains("уже используется другим процессом")) {
        let until=Instant::now()+Duration::from_secs(10);
        while Instant::now()<until {
            if let Some(active)=existing(&root){return launcher::open_browser(&active)}
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    result
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn autonomous_uses_only_a_free_loopback_socket(){
        let busy=reserve(0).unwrap();
        let port=busy.local_addr().unwrap().port();
        let backup=reserve(port).unwrap();
        let address=backup.local_addr().unwrap();
        assert_ne!(address.port(),port);
        assert_eq!(address.ip(),Ipv4Addr::LOCALHOST);
        let cfg=settings(address.port()).unwrap();
        assert_eq!(cfg.public_url,format!("http://{address}"));
        assert_eq!(cfg.data_directory,"data");
        assert!(!cfg.allow_insecure_lan && !cfg.tls);
        assert!(settings(0).is_err());
    }
    #[test]
    fn autonomous_isolates_profiles_and_never_resets_saved_files(){
        let a=tempfile::tempdir().unwrap();
        let b=tempfile::tempdir().unwrap();
        let first=prepare(a.path()).unwrap();let second=prepare(b.path()).unwrap();
        fs::write(first.join("data/probe"),b"retained").unwrap();
        assert!(!second.join("data/probe").exists());
        assert_eq!(fs::read(prepare(a.path()).unwrap().join("data/probe")).unwrap(),b"retained");
        assert!(existing(&first).is_none());
    }
    #[cfg(unix)]
    #[test]
    fn autonomous_refuses_redirected_directories(){
        let a=tempfile::tempdir().unwrap();
        let b=tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(b.path(),a.path().join("AppData")).unwrap();
        assert!(prepare(a.path()).is_err());assert!(!b.path().join("Autonomous").exists());
    }
}
