use crate::{audit::{AuditUserSummary, CreateAuditUserInput}, config::{self, Config}, production::{self, ProductionDb, ProductionSnapshot}, sessions::Sessions};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::{Read, Write}, path::{Component, Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}, time::Duration};
use tiny_http::{Header, Method, Request, Response, Server, SslConfig, StatusCode};

const MAX_BODY: u64 = 32 * 1024 * 1024;
const COOKIE: &str = "production_cycle_session";

#[path="browser_commands.rs"]
mod browser_commands;
#[path="browser_vault.rs"]
mod browser_vault;
use browser_vault::Host;

pub struct App {
    mode: crate::infrastructure::network::NetworkRuntime,
    preferences: crate::statistics_preferences::StatisticsPreferences,
    pub db: Arc<ProductionDb>,
    backups: crate::backup_schedule::BackupSchedule,
    sessions: Sessions,
    data: PathBuf,
    limits: crate::pin_limit::Limits,
    revisions: std::collections::HashMap<i64,String>,
}
struct Reply { value: Value, cookie: Option<String> }
fn value<T: serde::Serialize>(value: T) -> Result<Reply, String> { Ok(Reply { value: serde_json::to_value(value).map_err(|e|e.to_string())?, cookie: None }) }
fn arg<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(args.get(name).cloned().unwrap_or(Value::Null)).map_err(|_|format!("Некорректное поле {name}"))
}

impl App {
    fn open(data:PathBuf, config:&Config)->Result<Self,String>{
        let db=Arc::new(crate::split_store::open(&data.join("production-cycle.db")).map_err(|e|e.to_string())?);
        let backups=crate::backup_schedule::BackupSchedule::start(Arc::clone(&db))?;
        let preferences=crate::statistics_preferences::StatisticsPreferences::from_folders(data.join("preferences"),Ok(data.join("recovery/statistics-preferences")),!config.offline_workstation);
        let maximum=if config.offline_workstation{1}else{config.max_clients};
        Ok(Self{db,backups,sessions:Sessions::with_limits(maximum,
            Duration::from_secs(config.session_timeout_seconds),
            Duration::from_secs(config.idle_timeout_seconds),
            Duration::from_secs(config.session_lifetime_seconds)),data,revisions:Default::default(),limits:Default::default(),preferences,mode:crate::infrastructure::network::NetworkRuntime(!config.offline_workstation)})
    }
    fn signed_user(&mut self, token: &str) -> Result<AuditUserSummary, String> {
        let old=self.sessions.user(token)?.ok_or("Сначала создайте администратора программы.")?;
        self.db.list_audit_users()?.into_iter().find(|u|u.id==old.id && u.active && u.key_fingerprint==old.key_fingerprint && u.role==old.role)
            .ok_or_else(||"Профиль сеанса изменён. Войдите повторно.".into())
    }
    fn invoke(&mut self, command: &str, args: Value, token: &str, local: bool) -> Result<Reply, String> {
        // All project writes run under this host's mutex. Invalidate on every
        // write path, even if a partially completed operation returns an error.
        if matches!(command,"audit_save_snapshot"|"audit_delete_project"|"audit_replace_dictionary_value"
            |"exchange_single_commit"|"exchange_sync_commit"|"exchange_bootstrap_commit"|"backup_restore") {
            self.revisions.clear();
        }
        if command.starts_with("exchange_") {return self.exchange(command,&args,token,local);}
        match command {
            "network_status" => {
                if let Some(owner)=args.get("inputOwner").and_then(Value::as_i64) {
                    self.sessions.input(token,owner);
                }
                let mut status=self.sessions.status(token);
                if status["active"]==true {
                    let users=self.db.list_audit_users()?;
                    match self.sessions.user(token)? {
                        Some(old)=>{
                            if let Some(user)=users.iter().find(|u|u.id==old.id && u.active && u.key_fingerprint==old.key_fingerprint && u.role==old.role){
                                if user.role == "admin" {
                                    let (profiles,addresses)=self.limits.summary();
                                    status["pinLimits"]=json!({"profiles":profiles,"addresses":addresses});
                                    status["onlineUserIds"] = json!(self.sessions.online_user_ids(&users));
                                }
                                if let Some(id)=args.get("watchProjectId").and_then(Value::as_i64).filter(|id|*id>0) {
                                    if !self.revisions.contains_key(&id) {
                                        if let Some(revision)=self.db.load_snapshot_by_id(id)
                                            .map_err(|e|e.to_string())?.and_then(|p|p.base_revision) {
                                            self.revisions.insert(id,revision);
                                        }
                                    }
                                    status["watchedProjectId"]=json!(id);
                                    status["currentRevision"]=json!(self.revisions.get(&id));
                                }
                                status["enterprise"]=json!(user.enterprise);
                                status["displayName"]=json!(user.display_name);
                            }else{self.sessions.logout(token);status=self.sessions.status(token);}
                        }
                        None if !users.is_empty()=>{self.sessions.logout(token);status=self.sessions.status(token);}
                        None=>{}
                    }
                }
                return value(status);
            }
            "audit_admin_directory" => {
                let user=self.signed_user(token)?;
                if user.role!="admin"{return Err("Состояние сети доступно администратору.".into())}
                let users=self.db.list_audit_users()?;
                let online=self.sessions.online_user_ids(&users);
                return value(json!({"users":users,"onlineUserIds":online}));
            }
            "audit_list_users" => return value(self.db.list_audit_users()?),
            "network_login" => {
                let id: Option<i64> = arg(&args,"userId")?;
                let users = self.db.list_audit_users()?;
                let user = if users.is_empty() {
                    if !local { return Err("Первичная настройка выполняется на самом сервере: откройте https://localhost:8443 и создайте администратора.".into()); }
                    if id.is_some() { return Err("Сначала создайте администратора.".into()); } None
                } else { Some(self.db.authorize_user(id.ok_or("Выберите профиль")?, &arg::<String>(&args,"pin")?)?) };
                let profile=user.as_ref().map(|u| (u.role.clone(),u.enterprise.clone(),u.display_name.clone()));
                let (mut result, cookie) = self.sessions.login(token, user)?;
                if result["state"]=="active" {
                    if let Some((role,enterprise,name))=profile {
                        result["role"]=json!(role);
                        result["enterprise"]=json!(enterprise);
                        result["displayName"]=json!(name);
                    }
                }
                return Ok(Reply { value: result, cookie });
            }
            "network_logout" | "network_finish_eviction" => {
                self.sessions.logout(token); return Ok(Reply { value: Value::Null, cookie: Some(String::new()) });
            }
            "audit_create_user" => {
                let current = self.sessions.user(token)?;
                let input: CreateAuditUserInput = arg(&args,"input")?;
                if current.is_none() && (!local || !self.db.list_audit_users()?.is_empty()) { return Err("Первичная настройка доступна только локально до создания администратора.".into()); }
                if let Some(connected)=current.as_ref(){
                    let actor=self.signed_user(token)?;
                    if actor.role!="admin" || input.admin_user_id!=Some(connected.id){return Err("Создавать пользователей может только вошедший администратор.".into());}
                } else if input.admin_user_id.is_some(){return Err("Неверный профиль первичной настройки.".into());}
                let user = self.db.create_audit_user(input)?;
                if current.is_none() { self.sessions.bind(token,user.clone())?; }
                return value(user);
            }
            _ => {}
        }
        let current = self.signed_user(token)?;
        if command.starts_with("statistics_preferences_"){return self.stats(command,&args,&current,token);}
        if ["audit_verify_log","audit_authorize_admin","audit_admin_update_user","audit_admin_delete_user","audit_admin_user_statistics","audit_delete_project","backup_list","backup_schedule_status","backup_create","backup_restore"].contains(&command) && current.role!="admin" {
            return Err("Действие доступно только вошедшему администратору.".into());
        }
        let identity=match command {
            "audit_save_snapshot"|"audit_authorize_admin"|"audit_replace_dictionary_value"=>args.get("userId"),
            "audit_admin_update_user"|"audit_admin_delete_user"=>args["input"].get("adminUserId"),
            "audit_verify_log"|"audit_admin_user_statistics"|"backup_create"|"backup_restore"=>args.get("adminUserId"),
            _=>None
        };
        if identity.is_some_and(|id|id.as_i64()!=Some(current.id)){return Err("Подтвердите действие под своим действующим профилем.".into());}
        match command {
            "validate_statistics_export"=>{crate::statistics_preferences::validate_export(&arg::<String>(&args,"name")?,&arg::<String>(&args,"text")?)?;value(())},
            "local_change_personal_pin"=>value(self.db.change_personal_pin(current.id,&arg::<String>(&args,"currentPin")?,&arg::<String>(&args,"newPin")?)?),
            "audit_delete_project"=>value(self.db.delete_project_signed(arg(&args,"projectId")?,&arg::<String>(&args,"revision")?,current.id,&arg::<String>(&args,"pin")?)?),
            "audit_admin_update_user"=>value(self.db.update_audit_user(arg(&args,"input")?)?),
            "audit_admin_delete_user"=>value(self.db.delete_audit_user(arg(&args,"input")?)?),
            "audit_admin_user_statistics"=>value(self.db.audit_user_statistics(arg(&args,"targetUserId")?,current.id,&arg::<String>(&args,"adminPin")?,arg(&args,"from")?,arg(&args,"to")?,arg(&args,"offset")?)?),
            "production_validate" => value(production::validate_snapshot(&arg(&args,"snapshot")?).map_err(|e|e.to_string())?),
            "production_load_snapshot" => value(self.db.load_snapshot(&arg::<String>(&args,"orderNo")?).map_err(|e|e.to_string())?),
            "production_load_snapshot_by_id" => value(self.db.load_snapshot_by_id(arg(&args,"projectId")?).map_err(|e|e.to_string())?),
            "production_list_projects" => value(self.db.list_projects().map_err(|e|e.to_string())?),
            "production_list_deadline_control" => value(self.db.list_deadline_control(chrono::Local::now().date_naive()).map_err(|e|e.to_string())?),
            "production_list_dictionary" => value(self.db.list_dictionary(arg(&args,"kind")?).map_err(|e|e.to_string())?),
            "production_export_txt" => {
                if current.role!="admin"{return Err("Экспорт для Реестра доступен только администратору.".into())}
                value(production::build_txt_export(&arg(&args,"snapshot")?).map_err(|e|e.to_string())?)
            }
            "production_excel_template" => value(crate::excel_import::template()?),
            "production_import_excel" => {
                if !matches!(current.role.as_str(),"admin"|"reviewer"|"project_manager"){return Err("Импорт доступен ответственным сотрудникам.".into())}
                let encoded=arg::<String>(&args,"base64")?;let name=arg::<String>(&args,"fileName")?;
                let parsed=std::panic::catch_unwind(||crate::excel_import::parse(&encoded,&name)).map_err(|_|"Не удалось разобрать Excel. Сохраните книгу по образцу программы.".to_string())??;
                value(parsed)
            }
            "ui_claim_onboarding" => value(json!({"show":crate::ui_preferences::claim_onboarding(&self.db,&current.key_fingerprint)?})),
            "production_get_management_report" => {
                let snapshot: ProductionSnapshot = arg(&args,"snapshot")?;
                let mut report = production::build_report(&snapshot,chrono::Local::now().date_naive()).map_err(|e|e.to_string())?;
                if let Some(id)=snapshot.database_id { crate::audit::attach_completion_confirmations(&self.db,id,&mut report)?; }
                value(report)
            }
            "audit_authorize_admin" => { self.db.authorize_admin(arg(&args,"userId")?,&arg::<String>(&args,"pin")?)?;self.sessions.elevate(token);value(()) }
            "audit_save_snapshot" => value(self.db.save_signed_snapshot(&arg(&args,"snapshot")?,arg(&args,"userId")?,&arg::<String>(&args,"pin")?,&arg::<String>(&args,"comment")?,arg(&args,"evidence")?)?),
            "audit_list_events" => {
                value(self.db.list_audit_events(arg(&args,"projectId")?)?)
            }
            "audit_verify_log" => value(self.db.verify_audit_log(arg(&args,"adminUserId")?,&arg::<String>(&args,"adminPin")?,arg(&args,"projectId")?)?),
            "audit_replace_dictionary_value" => value(self.db.replace_dictionary_value_signed(arg(&args,"kind")?,&arg::<String>(&args,"fromValue")?,&arg::<String>(&args,"toValue")?,arg(&args,"userId")?,&arg::<String>(&args,"pin")?,&arg::<String>(&args,"comment")?)?),
            "backup_list" | "backup_schedule_status" => {
                if !self.sessions.admin(token) { return Err("Список резервных копий доступен в административном интерфейсе.".into()); }
                if command=="backup_schedule_status" {return value(json!({"intervalSeconds":crate::backup_schedule::INTERVAL.as_secs(),"lastError":self.backups.last_error()}));}
                value(self.db.list_backups()?)
            }
            "backup_create" => value(self.db.create_backup_as_admin(arg(&args,"adminUserId")?,&arg::<String>(&args,"adminPin")?)?),
            "backup_restore" => {
                let seen: Option<String> = arg(&args,"expectedCreatedAt")?;
                let result=self.db.restore_backup_if_current(&arg::<String>(&args,"fileName")?,arg(&args,"adminUserId")?,&arg::<String>(&args,"adminPin")?,seen.as_deref())?;
                self.sessions.retain_current(token);
                value(result)
            }
            "network_save_draft" => {
                // Older clients omit the owner. Current browser tabs bind queued drafts to the active profile.
                if let Some(owner) = args.get("ownerId") {
                    if owner.as_i64() != Some(current.id) {
                        return Err("Профиль изменился. Черновик не записан.".into());
                    }
                }
                let snapshot: ProductionSnapshot = arg(&args,"snapshot")?;
                let session = format!("{:x}",Sha256::digest(token.as_bytes()));
                let folder=self.data.join("drafts").join(current.id.to_string()).join(&session[..16]);
                fs::create_dir_all(&folder).map_err(|e|config::io_error("Не удалось сохранить черновик",&folder,e))?;
                let filename=draft_name(snapshot.database_id,args.get("windowId"))?;
                let path=folder.join(filename);
                atomic_write(&path,&crate::vault::seal_draft(&serde_json::to_vec(&json!({"format":"production-cycle-browser-draft-v1","userId":current.id,"savedAt":chrono::Local::now().to_rfc3339(),"snapshot":snapshot})).map_err(|e|e.to_string())?)?)?;
                value(json!({"location":"shared","savedAt":chrono::Local::now().to_rfc3339()}))
            }
            _ => Err("Неизвестная или запрещённая операция. Изменения базы требуют подписанного сохранения.".into()),
        }
    }
}

// A cookie identifies a session, not a tab. Keep earlier clients compatible.
fn draft_name(id:Option<i64>,window:Option<&Value>)->Result<String,String>{
    let project=id.map(|v|v.to_string()).unwrap_or_else(||"new".into());
    let Some(window)=window else {return Ok(format!("{project}.json"))};
    let key=window.as_str().filter(|k|k.len()==32&&k.bytes().all(|b|b.is_ascii_hexdigit()))
        .ok_or("Некорректный идентификатор окна.")?;
    Ok(format!("{project}-{}.json",key.to_ascii_lowercase()))
}

#[test]
fn same_session_drafts_have_distinct_files_per_tab() {
    let a=json!("12345678123456781234567812345678");
    let b=json!("12345678123456781234567812345679");
    assert_ne!(draft_name(Some(3),Some(&a)),draft_name(Some(3),Some(&b)));
    assert_ne!(draft_name(None,Some(&a)),draft_name(None,Some(&b)));
    assert_eq!(draft_name(Some(3),None).unwrap(),"3.json");
    assert!(draft_name(Some(3),Some(&json!("../other"))).is_err());
}

pub(crate) fn atomic_write(path:&Path,bytes:&[u8])->Result<(),String>{
    let temp=path.with_extension(format!("{}.tmp",uuid::Uuid::new_v4()));
    let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&temp).map_err(|e|e.to_string())?;
    file.write_all(bytes).and_then(|_|file.sync_all()).map_err(|e|e.to_string())?;drop(file);
    let result=atomic_replace(&temp,path);
    if result.is_err(){let _=fs::remove_file(temp);}result
}
pub(crate) fn atomic_replace(temp:&Path,path:&Path)->Result<(),String>{
    #[cfg(not(windows))] let result=fs::rename(temp,path).map_err(|e|e.to_string());
    #[cfg(windows)] let result={
        use std::os::windows::ffi::OsStrExt;
        #[link(name="kernel32")] extern "system" {fn MoveFileExW(from:*const u16,to:*const u16,flags:u32)->i32;}
        let from:Vec<_>=temp.as_os_str().encode_wide().chain(Some(0)).collect();let to:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
        if unsafe{MoveFileExW(from.as_ptr(),to.as_ptr(),9)}!=0{Ok(())}else{Err(std::io::Error::last_os_error().to_string())}
    };
    result
}

fn header(request:&Request,name:&str)->Option<String>{request.headers().iter().find(|h|h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h|h.value.as_str().to_string())}
fn token(request:&Request,cookie_name:&str)->String{header(request,"Cookie").unwrap_or_default().split(';').find_map(|v|{let (k,v)=v.trim().split_once('=')?;if k==cookie_name{Some(v.to_string())}else{None}}).unwrap_or_default()}
fn response(body:Vec<u8>,status:u16,mime:&str)->Response<std::io::Cursor<Vec<u8>>>{
    let mut r=Response::from_data(body).with_status_code(StatusCode(status)).with_chunked_threshold(usize::MAX);
    for (key,value) in [("Content-Type",mime),("Cache-Control","no-store"),("X-Content-Type-Options","nosniff"),("X-Frame-Options","DENY"),("Referrer-Policy","same-origin"),("Content-Security-Policy","default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'")] {
        if let Ok(h)=Header::from_bytes(key,value){r.add_header(h);}
    }r
}
fn error(request:Request,status:u16,message:&str){let _=request.respond(response(serde_json::to_vec(&json!({"ok":false,"error":message})).unwrap_or_default(),status,"application/json; charset=utf-8"));}
fn allowed_host(request:&Request,config:&Config)->bool{
    let Some(host)=header(request,"Host") else{return false};
    let scheme=if config.tls{"https"}else{"http"};let Ok(url)=url::Url::parse(&format!("{scheme}://{host}"))else{return false};
    let Ok(public)=url::Url::parse(&config.public_url)else{return false};
    let port=public.port_or_known_default();
    url.origin()==public.origin() || (url.port_or_known_default()==port&&matches!(url.host_str(),Some("localhost"|"127.0.0.1"|"[::1]")))
}
fn same_origin(request:&Request,config:&Config)->bool{
    match header(request,"Origin") {
        None=>true,
        Some(origin)=>{
            let scheme=if config.tls{"https"}else{"http"};let host=header(request,"Host").unwrap_or_default();
            match (url::Url::parse(&origin),url::Url::parse(&format!("{scheme}://{host}"))){(Ok(a),Ok(b))=>a.origin()==b.origin(),_=>false}
        }
    }
}

fn browser_config(config:&Config)->String{
    if cfg!(feature="autonomous"){
        "window.__PRODUCTION_SERVER__={enabled:true,offline:true,testEdition:false,autonomous:true};".to_string()
    }else{
        format!("window.__PRODUCTION_SERVER__={{enabled:true,offline:{},testEdition:{}}};",config.offline_workstation,cfg!(feature="test-edition"))
    }
}
#[derive(Deserialize)] struct Invocation {command:String, #[serde(default)] args:Value}
fn handle(mut request:Request,root:&Path,config:&Config,host:&Mutex<Host>,runtime:&crate::launcher::Runtime,stop:&AtomicBool){
    if !allowed_host(&request,config){error(request,400,"Адрес запроса не соответствует настройке publicUrl сервера.");return;}
    let path=request.url().split('?').next().unwrap_or("/").to_string();
    if path=="/__local/stop" {
        if request.method()!=&Method::Post || !same_origin(&request,config)
            || !request.remote_addr().map(|a|a.ip().is_loopback()).unwrap_or(false)
            || header(&request,"X-Production-Control").as_deref()!=Some(runtime.token.as_str()) {
            error(request,403,"Локальное управление недоступно этому запросу.");return;
        }
        if runtime.mode=="service" { error(request,409,"Программа работает как служба. Для остановки используйте Службы Windows или Remove-Service.ps1.");return; }
        stop.store(true,Ordering::SeqCst);
        let _=request.respond(response(b"{\"stopping\":true}".to_vec(),200,"application/json"));return;
    }
    let local=request.remote_addr().is_some_and(|a|a.ip().is_loopback());
    if path=="/api/vault" || path=="/vault/open" {
        browser_vault::handle(request,host,config,local,path=="/vault/open");
        return;
    }
    if path.starts_with("/api/"){
        if request.method()!=&Method::Post || !same_origin(&request,config){error(request,403,"Запрос отклонён.");return;}
        let logout=path=="/api/logout";
        let exchange=path=="/api/exchange";
        let single=path=="/api/download/project";
        let download=path=="/api/download" || single;
        if !logout && ((!exchange && !download && path!="/api/invoke") || header(&request,"X-Production-Request").as_deref()!=Some("1") || !header(&request,"Content-Type").unwrap_or_default().starts_with("application/json")) {error(request,403,"Некорректный запрос приложения.");return;}
        // Browsers share cookies across ports. Central and offline workspaces can
        // be open side by side on the same hostname and must keep distinct sessions.
        let cookie_name=format!("{COOKIE}_{}",&runtime.instance[..16]);
        let token=token(&request,&cookie_name);
        // An upload can take minutes on a remote workstation. Keep database access
        // serialized, but let other sessions read and save while bytes are arriving.
        let limit={
            let mut state=match host.lock(){Ok(v)=>v,Err(_)=>{error(request,503,"Сервер временно недоступен.");return}};
            let Some(app)=state.app.as_mut()else{error(request,423,"Хранилище требует разблокировки на сервере.");return;};
            let connected=app.sessions.user(&token).is_ok();
            if (exchange||download)&&!connected{error(request,403,"Войдите в программу.");return;}
            if exchange {(crate::exchange_file::MAX as u64)*4/3+1024*1024}
            else if download||!connected {8192}
            else {MAX_BODY}
        };
        if request.body_length().is_some_and(|n|n as u64>limit){error(request,413,"Файл превышает допустимый размер.");return;}
        let mut bytes=Vec::new();
        if request.as_reader().take(limit+1).read_to_end(&mut bytes).is_err()||bytes.len()as u64>limit {error(request,413,"Не удалось прочитать запрос в допустимом размере.");return;}
        let mut state=match host.lock(){Ok(v)=>v,Err(_)=>{error(request,503,"Сервер временно недоступен.");return}};
        let Some(app)=state.app.as_mut()else{error(request,423,"Хранилище требует разблокировки на сервере.");return;};
        let Some(peer)=request.remote_addr().map(|addr|addr.ip().to_canonical()) else {
            error(request,400,"Не определён адрес клиента."); return;
        };
        let pin_scope=app.limits.enter(peer);
        if download {
            let parsed=serde_json::from_slice::<Value>(&bytes);
            let result=parsed.map_err(|_|"Неверный запрос скачивания.".to_string()).and_then(|args|app.download(&args,&token,single));
            match result {
                Ok((file,name,directory))=>{
                    drop(state);
                    let mut r=Response::from_file(file).with_chunked_threshold(usize::MAX);
                    for (key,val) in [("Content-Type","application/octet-stream".to_owned()),("Cache-Control","no-store".into()),("X-Content-Type-Options","nosniff".into()),("Content-Disposition",format!("attachment; filename=\"{name}\""))] {
                        if let Ok(h)=Header::from_bytes(key,val.as_bytes()){r.add_header(h);}
                    }
                    let _=request.respond(r);
                    drop(directory);
                }
                Err(e)=>error(request,if pin_scope.throttled(){429}else{400},&e)
            }
            return;
        }
        let result=if logout{app.sessions.logout(&token);Ok(Reply{value:Value::Null,cookie:Some(String::new())})}else{
            let input:Invocation=match serde_json::from_slice(&bytes){Ok(v)=>v,Err(_)=>{error(request,400,"Некорректный JSON запроса.");return;}};
            drop(bytes);
            if exchange && !input.command.starts_with("exchange_"){error(request,403,"Метод не разрешён.");return;}
            app.invoke(&input.command,input.args,&token,local)
        };
        drop(state);
        match result{
            Ok(reply)=>{
                let mut r=response(serde_json::to_vec(&json!({"ok":true,"result":reply.value})).unwrap_or_default(),200,"application/json; charset=utf-8");
                if let Some(cookie)=reply.cookie{let secure=if config.tls{"; Secure"}else{""};let expiry=if cookie.is_empty(){"; Max-Age=0"}else{""};let value=format!("{cookie_name}={cookie}; Path=/api; HttpOnly; SameSite=Strict{secure}{expiry}");if let Ok(h)=Header::from_bytes("Set-Cookie",value){r.add_header(h);}}
                let _=request.respond(r);
            }
            Err(message)=>error(request,if pin_scope.throttled(){429}else{400},&message),
        }
        return;
    }
    if request.method()!=&Method::Get && request.method()!=&Method::Head{error(request,405,"Метод не поддерживается.");return;}
    if path=="/health"{let _=request.respond(response(serde_json::to_vec(&runtime.health()).unwrap_or_default(),200,"application/json"));return;}
    if path=="/server-config.js"{let _=request.respond(response(browser_config(config).into_bytes(),200,"text/javascript; charset=utf-8"));return;}
    let mut relative=path.trim_start_matches('/').to_string();
    if relative.is_empty()||relative=="index.html"||relative=="browser.html"{
        let mut state=match host.lock(){Ok(v)=>v,Err(_)=>{error(request,503,"Сервер занят.");return;}};
        if state.app.is_none(){browser_vault::page(request,&mut state,local);return;}
        relative=if cfg!(feature="test-edition")||root.join("frontend/browser.html").is_file(){"browser.html"}else{"index.html"}.into();
    }
    if Path::new(&relative).components().any(|c|!matches!(c,Component::Normal(_)))||relative.contains('%')||relative.contains('\\'){error(request,404,"Файл не найден.");return;}
    #[cfg(not(feature="test-edition"))]
    let real={
        let frontend=root.join("frontend");
        let Some(real)=frontend.join(&relative).canonicalize().ok().filter(|p|p.starts_with(&frontend)&&p.is_file())else{
            error(request,404,"Файл не найден. Распакуйте серверный ZIP целиком.");return;
        };
        real
    };
    #[cfg(not(feature="test-edition"))]
    let extension=real.extension().and_then(|x|x.to_str()).unwrap_or("");
    #[cfg(feature="test-edition")]
    let extension=Path::new(&relative).extension().and_then(|x|x.to_str()).unwrap_or("");
    let mime=match extension{"html"=>"text/html; charset=utf-8","js"=>"text/javascript; charset=utf-8","css"=>"text/css; charset=utf-8","json"=>"application/json; charset=utf-8","svg"=>"image/svg+xml","woff2"=>"font/woff2","woff"=>"font/woff","png"=>"image/png",_=>{error(request,404,"Файл не найден.");return;}};
    #[cfg(feature="test-edition")]
    let Some(mut bytes)=crate::bundled::asset(&relative).map(|x|x.to_vec()) else {error(request,404,"Файл не найден.");return;};
    #[cfg(not(feature="test-edition"))]
    let Ok(mut bytes)=fs::read(&real)else{error(request,500,"Не удалось прочитать файл интерфейса.");return;};
    if relative=="browser-app.js"{
        let mut script=browser_config(config).into_bytes();script.push(10);
        script.append(&mut bytes);bytes=script;
    }else if relative=="index.html"{
        let html=String::from_utf8_lossy(&bytes).replace("</head>","<script defer src=\"/server-config.js\"></script></head>");
        bytes=html.into_bytes();
    }
    let _=request.respond(response(bytes,200,mime));
}

pub fn run(root:&Path,config:Config,stop:Arc<AtomicBool>)->Result<(),String>{
    run_with_ready(root,config,stop,"console",None)
}
pub fn run_with_ready(root:&Path,config:Config,stop:Arc<AtomicBool>,mode:&str,ready:Option<std::sync::mpsc::Sender<()>>)->Result<(),String>{
    run_bound(root,config,stop,mode,ready,None)
}
pub fn run_bound(root:&Path,config:Config,stop:Arc<AtomicBool>,mode:&str,ready:Option<std::sync::mpsc::Sender<()>>,listener:Option<std::net::TcpListener>)->Result<(),String>{
    let root=root.canonicalize().map_err(|e|e.to_string())?;config.validate()?;config.prepare_tls(&root)?;
    let state=Host::open(&root,&config)?;
    let legacy=root.join("frontend").join("ui").join("db-exchange.js");
    if !cfg!(feature="test-edition") && !legacy.is_file(){return Err(format!("В поставке отсутствует файл интерфейса: {}. Распакуйте готовый серверный ZIP целиком.",legacy.display()));}
    let server=if let Some(socket)=listener{
        let addr=socket.local_addr().map_err(|e|e.to_string())?;
        if config.tls || !addr.ip().is_loopback() || addr.to_string()!=config.listen {return Err("Неверный локальный адрес.".into())}
        Server::from_listener(socket,None)
    }else if config.tls{Server::https(&config.listen,SslConfig{certificate:fs::read(config::inside(&root,&config.certificate)?).map_err(|e|e.to_string())?,private_key:fs::read(config::inside(&root,&config.private_key)?).map_err(|e|e.to_string())?})}else{Server::http(&config.listen)}.map_err(|e|format!("Не удалось открыть {}: {e}. Проверьте, не занят ли порт.",config.listen))?;
    let runtime=Arc::new(crate::launcher::Runtime::create(&root,&config,mode)?);
    if let Some(ready)=ready { let _=ready.send(()); }
    let state=Arc::new(Mutex::new(state));let workers=Arc::new(AtomicUsize::new(0));let mut handles=Vec::new();
    while !stop.load(Ordering::SeqCst){
        if let Some(request)=server.recv_timeout(Duration::from_millis(200)).map_err(|e|e.to_string())?{
            if workers.load(Ordering::SeqCst)>=16{error(request,503,"Сервер занят. Повторите запрос.");continue;}
            workers.fetch_add(1,Ordering::SeqCst);let workers=workers.clone();let state=state.clone();let root=root.clone();let config=config.clone();let runtime=runtime.clone();let stop=stop.clone();
            handles.retain(|handle: &std::thread::JoinHandle<()>|!handle.is_finished());
            handles.push(std::thread::spawn(move||{handle(request,&root,&config,&state,&runtime,&stop);workers.fetch_sub(1,Ordering::SeqCst);}));
        }
    }
    // Finish in-flight saves before releasing the exclusive database ownership.
    for handle in handles { let _=handle.join(); }
    Ok(())
}
