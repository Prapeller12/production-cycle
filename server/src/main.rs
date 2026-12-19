#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod config;
#[cfg(feature="autonomous")]
mod autonomous;
#[cfg(feature="test-edition")]
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/test_assets.rs"));
}
mod sessions;
mod pin_limit;
mod split_store;
mod project_sync;
mod backup_schedule;
mod http;
mod service;
mod launcher;
mod excel_import;
mod vault;
mod windows_key;
#[path = "../../src-tauri/src/exchange_core.rs"]
mod exchange_core;
#[path = "../../src-tauri/src/exchange_file.rs"]
mod exchange_file;
#[path = "../../src-tauri/src/exchange_database.rs"]
mod exchange_database;
#[path = "../../src-tauri/src/db_exchange.rs"]
mod db_exchange;
#[path = "../../src-tauri/src/statistics_preferences.rs"]
mod statistics_preferences;
mod browser_context;
use browser_context::{infrastructure, local_desktop};
mod ui_preferences;
#[path = "../../src-tauri/src/production/mod.rs"]
mod production;
#[path = "../../src-tauri/src/audit.rs"]
mod audit;
#[path = "../../src-tauri/src/backup.rs"]
mod backup;

use std::{path::PathBuf, sync::{Arc, atomic::AtomicBool}};

fn main() {
    if let Err(error) = entry() {
        eprintln!("Производственный цикл — ошибка сервера\n{error}");
        if std::env::args().skip(1).all(|arg| arg == "--offline-workstation") {
            #[cfg(feature="autonomous")]
            launcher::notice(&format!("Не удалось открыть автономную программу.\n\n{error}"), true);
            #[cfg(not(feature="autonomous"))]
            launcher::notice(&format!("Не удалось открыть программу.\n\n{error}\n\nПроверьте, что ZIP распакован целиком на локальный диск."), true);
        }
        std::process::exit(1);
    }
}

#[cfg(feature="autonomous")]
fn entry() -> Result<(), String> { autonomous::entry() }

#[cfg(not(feature="autonomous"))]
fn entry() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    // The isolated EXE may not be redirected to a production root, config or service.
    if cfg!(feature="test-edition") && args.iter().skip(1).any(|x| !matches!(x.as_str(),"--serve"|"--stop"|"--check")) {
        return Err("Тестовая версия запускается только на этом ПК из своей папки.".into());
    }
    if args.iter().any(|a| a == "--service") { return service::dispatch(); }
    let root = args.windows(2).find(|a| a[0] == "--root")
        .map(|a| PathBuf::from(&a[1]))
        .unwrap_or(std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("Нет папки EXE")?.to_path_buf());
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    #[cfg(not(feature="test-edition"))]
    let mut config = config::Config::load(&root)?;
    #[cfg(feature="test-edition")]
    let mut config = config::Config::local_test(&root)?;
    if args.iter().any(|arg|arg=="--offline-workstation"){
        config.listen="127.0.0.1:8081".into();
        config.public_url="http://127.0.0.1:8081".into();
        config.tls=false;config.offline_workstation=true;config.data_directory="offline-data".into();
    }
    if args.iter().any(|a| a == "--init") {
        config.prepare_tls(&root)?;
        println!("Конфигурация проверена. Адрес: {}", config.public_url);
        return Ok(());
    }
    if args.iter().any(|a| a == "--import-database") {
        return Err("Перенесите базу через окно первичной настройки или «Экспорт/импорт базы».".into());
    }
    if args.iter().any(|a| a == "--check") {
        return launcher::check(&root, &config);
    }
    if args.iter().any(|a| a == "--stop") { return launcher::stop(&root, &config); }
    if args.iter().any(|a| a == "--serve") {
        println!("Производственный цикл — сервер\nАдрес: {}", config.public_url);
        return http::run(&root, config, Arc::new(AtomicBool::new(false)));
    }
    if launcher::running(&root, &config) { return launcher::open_browser(&config); }
    let (sender, receiver) = std::sync::mpsc::channel();
    let browser_config = config.clone();
    let opener = std::thread::spawn(move || {
        if receiver.recv().is_ok() {
            if let Err(error) = launcher::open_browser(&browser_config) { launcher::notice(&error, true); }
        }
    });
    let result = http::run_with_ready(&root, config.clone(), Arc::new(AtomicBool::new(false)), "manual", Some(sender));
    let _ = opener.join();
    if result.as_ref().err().map(|e| e.contains("уже используется другим процессом")).unwrap_or(false) {
        // Two simultaneous clicks may race before the first process binds its port.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if launcher::running(&root, &config) { return launcher::open_browser(&config); }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    result
}
