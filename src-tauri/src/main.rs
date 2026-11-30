#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod commands;
mod audit;
mod backup;
mod backup_schedule;
#[cfg(all(windows, feature = "local-desktop"))]
mod desktop_store;
#[cfg(all(windows, feature = "local-desktop"))]
mod windows_key;

mod vault;
#[cfg(windows)]
mod key_dialog;
mod db_exchange;
mod exchange_core;
mod exchange_file;
mod exchange_database;
mod smoke;
mod infrastructure;
mod production;
mod local_desktop;
mod statistics_preferences;
#[path="../../server/src/excel_import.rs"]
mod excel_import;
#[path="../../server/src/ui_preferences.rs"]
mod ui_preferences;
use infrastructure::portable::Paths;
use infrastructure::network::NetworkRuntime;
use production::ProductionDb;
use tauri::{Manager,WebviewUrl,WebviewWindowBuilder,http::Response};

fn startup_failure(message:&str)->!{
    let detailed=format!("Причина остановки:\n{}\n\n{}",message,infrastructure::startup::diagnostics());
    let message=detailed.as_str();
    let detail=serde_json::json!({"state":"failed","processId":std::process::id(),"error":message,"executable":std::env::current_exe().ok()});
    infrastructure::launch::signal_status(detail.clone());
    infrastructure::launch::diagnostic_report(&detail);
    if let Some(path)=std::env::var_os("PRODUCTION_CYCLE_SMOKE_REPORT").map(std::path::PathBuf::from){
        if !path.is_file(){
            if let Some(parent)=path.parent(){let _=std::fs::create_dir_all(parent);}
            let body=serde_json::json!({"ok":false,"error":message,"phase":"startup"});
            let _=std::fs::write(path,serde_json::to_vec_pretty(&body).unwrap_or_default());
        }
    }
    infrastructure::startup::stop();
    if std::env::var_os(infrastructure::launch::STATUS_ENV).is_some(){std::process::exit(1)}
    infrastructure::startup::show_error(message);
    eprintln!("{message}");std::process::exit(1)
}

#[tauri::command]
fn backup_schedule_status(
    schedule: tauri::State<'_, std::sync::Mutex<Option<backup_schedule::BackupSchedule>>>,
    session: tauri::State<'_, local_desktop::LocalSession>,
) -> Result<Option<serde_json::Value>, String> {
    let schedule = schedule.lock().map_err(|_| "Состояние автоматического копирования недоступно.")?;
    let Some(schedule) = schedule.as_ref() else { return Ok(None); };
    if session.user()?.role != "admin" { return Err("Резервные копии доступны администратору.".into()); }
    Ok(Some(serde_json::json!({"intervalSeconds":backup_schedule::INTERVAL.as_secs(),"lastError":schedule.last_error()})))
}

fn main(){
    let default_panic_hook=std::panic::take_hook();
    std::panic::set_hook(Box::new(move |error|{
        if !infrastructure::startup::is_ready(){
            let location=error.location().map(|loc|format!("{}:{}",loc.file(),loc.line())).unwrap_or_else(||"не определено".into());
            startup_failure(&format!("Непредвиденный сбой при запуске. Место ошибки: {location}"));
        }
        default_panic_hook(error);
    }));
    infrastructure::startup::start();
    match infrastructure::network::maybe_relaunch_network_client(){Ok(true)=>return,Ok(false)=>{},Err(_) if infrastructure::startup::cancelled()=>return,Err(e)=>startup_failure(&e)}
    infrastructure::startup::window_host();
    infrastructure::startup::update("Подготовка локального WebView2…");
    let paths=match Paths::load(){Ok(p)=>p,Err(e)=>startup_failure(&e)};
    infrastructure::startup::update("Подготовка подключения к базе…");
    let network=match NetworkRuntime::from_environment(paths.data.clone(),paths.recovery.clone()){Ok(value)=>value,Err(e)=>startup_failure(&e)};
    let local_db=paths.data.join("production-cycle.db");
    #[cfg(all(windows, feature = "local-desktop"))]
    let automatic = !network.enabled();
    #[cfg(not(all(windows, feature = "local-desktop")))]
    let automatic = false;
    #[cfg(all(windows, feature = "local-desktop"))]
    let _store_lock = if automatic {
        match desktop_store::open(&local_db) { Ok(lock) => Some(lock), Err(error) => startup_failure(&error) }
    } else { None };
    if !automatic {
        let setup=match network.needs_key_setup(&local_db){Ok(value)=>value,Err(e)=>startup_failure(&e)};
        infrastructure::startup::update("Ожидание парольной фразы хранилища");
        if let Err(e)=vault::unlock(setup){startup_failure(&e)}
    }
    infrastructure::startup::update("Проверка ключа и целостности базы…");
    if let Err(e)=network.prepare_local_database(&local_db){startup_failure(&e)}
    let db=match ProductionDb::open_with_backup_dir(&local_db,network.shared_backups()){Ok(db)=>db,Err(e)=>startup_failure(&e.to_string())};
    if let Err(e)=network.ensure_shared_database(&db){startup_failure(&e)}
    if infrastructure::startup::cancelled(){return}
    let backup_schedule = if automatic {
        if let Err(error) = vault::remember_windows_key(&local_db) { startup_failure(&error); }
        match backup_schedule::BackupSchedule::start(db.clone()) {
            Ok(schedule) => Some(schedule), Err(error) => startup_failure(&error)
        }
    } else { None };
    let preferences=statistics_preferences::StatisticsPreferences::new(&paths,&network);
    let network_enabled=network.enabled();
    let frontend=paths.frontend.clone();
    let smoke=std::env::args().any(|arg|arg=="--smoke-test");
    let run_embedded_smoke=smoke && !std::env::args().any(|a|a=="--external-ui-test");
    infrastructure::startup::update("Создание рабочего окна WebView2…");
    let result=tauri::Builder::default()
        .manage(paths)
        .manage(db)
        .manage(std::sync::Mutex::new(backup_schedule))
        .manage(network)
        .manage(preferences)
        .manage(local_desktop::LocalSession::default())
        .manage(smoke::Smoke(smoke))
        .register_uri_scheme_protocol("production",move |_context,request|{
            let relative=request.uri().path().trim_start_matches('/');
            let relative=if relative.is_empty(){"index.html"}else{relative};
            let path=frontend.join(relative);
            let body=path.canonicalize().ok().filter(|p|p.starts_with(&frontend)&&p.is_file()).and_then(|p|std::fs::read(p).ok());
            if body.is_none() && !infrastructure::startup::is_ready(){infrastructure::startup::detail("Недоступный ресурс интерфейса",&path.display().to_string());}
            let mime=match path.extension().and_then(|s|s.to_str()){Some("js")=>"text/javascript; charset=utf-8",Some("css")=>"text/css; charset=utf-8",Some("html")=>"text/html; charset=utf-8",Some("svg")=>"image/svg+xml",Some("woff2")=>"font/woff2",Some("woff")=>"font/woff",Some("png")=>"image/png",Some("jpg"|"jpeg")=>"image/jpeg",Some("ico")=>"image/x-icon",_=>"application/octet-stream"};
            Response::builder().status(if body.is_some(){200}else{404}).header("Content-Type",mime).header("Cache-Control","no-store").header("Content-Security-Policy", "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src ipc: http://ipc.localhost; object-src 'none'; frame-src 'none'").body(body.unwrap_or_default()).unwrap()
        })
        .invoke_handler(tauri::generate_handler![
            infrastructure::startup::frontend_ready,infrastructure::startup::frontend_failed,commands::save_file,commands::save_statistics_file,commands::print_report,smoke::finish_smoke,
            production::production_validate,production::production_load_snapshot,production::production_load_snapshot_by_id,
            production::production_list_projects,production::production_list_deadline_control,production::production_list_dictionary,
            production::production_export_txt,production::production_get_management_report,
            audit::audit_list_users,audit::audit_authorize_admin,audit::audit_create_user,audit::audit_save_snapshot,audit::audit_delete_project,
            audit::audit_list_events,audit::audit_verify_log,audit::audit_replace_dictionary_value,
            audit::user_administration::audit_admin_update_user,audit::user_administration::audit_admin_delete_user,audit::user_administration::audit_admin_user_statistics,
            backup::backup_list,backup::backup_create,backup::backup_restore,backup_schedule_status,
            infrastructure::network::network_status,infrastructure::network::network_login,infrastructure::network::network_logout,
            infrastructure::network::network_save_draft,infrastructure::network::network_finish_eviction,
            local_desktop::local_status,local_desktop::local_change_personal_pin,local_desktop::local_login,local_desktop::local_logout,local_desktop::local_finish_eviction,local_desktop::local_save_draft,
            db_exchange::exchange_bootstrap_preview,db_exchange::exchange_bootstrap_commit,db_exchange::exchange_export,db_exchange::exchange_preview,db_exchange::exchange_commit,db_exchange::exchange_notes,db_exchange::exchange_add_note,db_exchange::exchange_reviews,db_exchange::exchange_resolve,local_desktop::ui_claim_onboarding,local_desktop::save_excel_template,local_desktop::production_import_excel,
            local_desktop::statistics_preferences_load,local_desktop::statistics_preferences_save,
            local_desktop::statistics_preferences_save_draft,local_desktop::statistics_preferences_clear_draft
        ])
        .setup(move |app|{
            let paths=app.state::<Paths>();
            let initialization=format!("window.ProductionDesktop={};window.ProductionShared={};{}",cfg!(feature="local-desktop"),network_enabled,infrastructure::startup::FRONTEND_GUARD);
            WebviewWindowBuilder::new(app,"main",WebviewUrl::CustomProtocol("production://localhost/index.html".parse()?))
                // The native file-drop handler replaces WebView2 HTML5 drag/drop on Windows.
                .disable_drag_drop_handler()
                .title("Производственный цикл")
                .visible(false)
                .initialization_script(&initialization)
                .inner_size(1440.0,900.0).min_inner_size(700.0,500.0)
                .data_directory(infrastructure::launch::native_local_path(&paths.webview))
                .additional_browser_args(&if smoke {std::env::var("PRODUCTION_CYCLE_SMOKE_BROWSER_ARGS").unwrap_or_default()}else{String::new()})
                .on_page_load(move |window,payload|{if !infrastructure::startup::is_ready(){infrastructure::startup::update(if payload.event()==tauri::webview::PageLoadEvent::Started{"Загрузка интерфейса программы…"}else{"Ожидание готовности интерфейса…"});}if run_embedded_smoke && payload.event()==tauri::webview::PageLoadEvent::Finished {if cfg!(feature="local-desktop"){let _=window.eval(smoke::LOCAL_TRACE);}
                    let _=window.eval(if cfg!(feature="local-desktop"){smoke::LOCAL_SCRIPT}else if network_enabled{smoke::NETWORK_SCRIPT}else{smoke::SCRIPT});}})
                .on_navigation(|url|matches!(url.scheme(),"production") || url.host_str()==Some("production.localhost"))
                .build().map_err(|error|format!("Не удалось создать рабочее окно: {error}\nRuntime: {}\nПрофиль: {}\n{}",paths.runtime.display(),paths.webview.display(),paths.runtime_warning.as_deref().unwrap_or("")))?;
            Ok(())
        })
        .build(tauri::generate_context!());
    let app=match result{Ok(app)=>app,Err(error)=>startup_failure(&format!("Не удалось открыть окно программы: {error}"))};
    app.run(|app,event|{
        if matches!(event,tauri::RunEvent::Exit){
            // Tauri exits the process after this callback; managed-state Drop
            // is not guaranteed to run on that path.
            let _=app.state::<NetworkRuntime>().release();
            let state=app.state::<std::sync::Mutex<Option<backup_schedule::BackupSchedule>>>();
            if let Ok(mut schedule)=state.lock() { schedule.take(); };
        }
    });
    infrastructure::startup::stop();
}
