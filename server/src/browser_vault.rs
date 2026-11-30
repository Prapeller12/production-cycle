use super::{config, error, header, response, same_origin, App, Config};
use std::{fs::File, io::Read, path::{Path,PathBuf}, sync::Mutex, time::{Duration,Instant}};
use tiny_http::{Method,Request};
use zeroize::Zeroizing;

pub(super) struct Host {
    pub(super) app:Option<App>,
    data:PathBuf,
    _lock:File,
    form_token: uuid::Uuid,
    phrase_accepted: bool,
    failures:usize,
    since:Instant,
}
impl Host {
    pub(super) fn open(root:&Path,config:&Config)->Result<Self,String>{
        let data=config::inside(root,&config.data_directory)?;
        let lock=config::lock_data(&data)?;
        let data=data.canonicalize().map_err(|e|e.to_string())?;
        if !config::local_path(&data){return Err("Хранилище сервера должно быть на локальном диске.".into());}
        Ok(Self{app:None,data,_lock:lock,form_token:uuid::Uuid::new_v4(),phrase_accepted:false,failures:0,since:Instant::now()})
    }
    fn is_new(&self)->Result<bool,String> {
        let db=self.data.join("production-cycle.db");
        let exists = |p: &Path| p.try_exists().map_err(|e| format!("Не удалось проверить каталог базы: {e}"));
        Ok(!self.phrase_accepted && !exists(&db.with_extension("cipher-v1"))?
            && (!exists(&db)? || crate::vault::plaintext(&db)))
    }
    fn unlock(&mut self,config:&Config,phrase:Zeroizing<String>,confirm:Option<Zeroizing<String>>)->Result<(),String>{
        if self.app.is_some(){return Ok(());}
        if self.is_new()?&&confirm.as_deref()!=Some(&*phrase){return Err("Повторите новую фразу хранилища, оба значения должны совпадать.".into());}
        let path=self.data.join("production-cycle.db");
        if path.with_extension("cipher-v1").is_file() && (!path.is_file()||crate::vault::plaintext(&path)){return Err("Зашифрованная база исчезла или заменена. Восстановите проверенную копию.".into());}
        crate::vault::unlock_browser(&path,phrase)?;
        self.phrase_accepted=true;
        self.app=Some(App::open(self.data.clone(),config)?);
        Ok(())
    }
}
fn local_operator(request:&Request,loopback:bool)->bool{
    loopback && header(request,"Host").and_then(|h|url::Url::parse(&format!("http://{h}")).ok()).is_some_and(|u|matches!(u.host_str(),Some("localhost"|"127.0.0.1"|"[::1]")))
}
fn escape_text(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn show_page(request: Request, host: &Host, local: bool, status: u16, message: &str) {
    let body = if local_operator(&request, local) {
        let creating = match host.is_new() {
            Ok(creating) => creating,
            Err(e) => { error(request, 500, &e); return; }
        };
        let (label, action, autocomplete, confirmation) = if creating {
            ("Новая фраза хранилища", "Создать хранилище", "new-password",
             r#"<label>Повторите фразу<input id="confirm" name="confirm" type="password" required maxlength="1024" autocomplete="new-password"></label>"#)
        } else {
            ("Фраза хранилища", "Открыть хранилище", "current-password", "")
        };
        let hint = if creating {"Задайте фразу длиной от 12 символов и повторите её."} else {"Введите прежнюю фразу этой базы."};
        let message = escape_text(message);
        let token = host.form_token;
        format!(r#"<form method="post" action="/vault/open" accept-charset="UTF-8"><p>{hint}</p><input type="hidden" name="token" value="{token}"><label>{label}<input id="phrase" name="phrase" type="password" required maxlength="1024" autocomplete="{autocomplete}" autofocus></label>{confirmation}<output role="alert">{message}</output><button type="submit">{action}</button></form>"#)
    } else {
        r#"<p>Администратору необходимо открыть хранилище на сервере по локальному адресу. После этого обновите страницу.</p><a id="reload" href="/">Обновить</a>"#.to_owned()
    };
    let html = format!(r#"<!doctype html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Производственный цикл</title><link rel="stylesheet" href="/styles/browser-unlock.css"></head><body><main><h1>Производственный цикл</h1>{body}</main></body></html>"#);
    let _ = request.respond(response(html.into_bytes(), status, "text/html; charset=utf-8"));
}

pub(super) fn page(request: Request, host: &Host, local: bool) {
    show_page(request, host, local, 200, "");
}

fn workspace(request: Request) {
    let mut redirect = response(Vec::new(), 303, "text/plain; charset=utf-8");
    redirect.add_header(tiny_http::Header::from_bytes("Location", "/").unwrap());
    let _ = request.respond(redirect);
}

#[derive(serde::Deserialize)]
struct Unlock { phrase: String, confirm: Option<String> }

pub(super) fn handle(mut request: Request, host: &Mutex<Host>, config: &Config, local: bool, form: bool) {
    if form && request.method() == &Method::Get { workspace(request); return; }
    let content_type = header(&request, "Content-Type").unwrap_or_default();
    let mime = content_type.split(';').next().unwrap_or("").trim();
    let supported = if form { mime == "application/x-www-form-urlencoded" }
        else { mime == "application/json" && header(&request, "X-Production-Request").as_deref() == Some("1") };
    if request.method()!=&Method::Post || !same_origin(&request,config) || !local_operator(&request,local) || !supported {
        error(request,403,"Разблокировка доступна в браузере на сервере по локальному адресу.");return;
    }
    let mut data=Zeroizing::new(Vec::new());
    if request.as_reader().take(16385).read_to_end(&mut data).is_err() || data.len()>16384 {
        error(request,413,"Слишком длинная фраза.");return;
    }
    let mut state=match host.lock(){Ok(v)=>v,Err(_)=>{error(request,500,"Сервер занят.");return}};
    let input = if form {
        let mut phrase = None;
        let mut confirm = None;
        let mut valid_token = false;
        for (name, value) in url::form_urlencoded::parse(&data) {
            match name.as_ref() {
                "phrase" => phrase = Some(Zeroizing::new(value.into_owned())),
                "confirm" => confirm = Some(Zeroizing::new(value.into_owned())),
                "token" => valid_token = uuid::Uuid::parse_str(&value).ok() == Some(state.form_token),
                _ => {}
            }
        }
        if !valid_token {
            show_page(request, &state, local, 403, "Форма устарела. Введите фразу в открывшейся форме.");
            return;
        }
        (phrase.unwrap_or_default(), confirm)
    } else {
        let input: Unlock = match serde_json::from_slice(&data){Ok(v)=>v,Err(_)=>{error(request,400,"Ошибка формата запроса.");return}};
        (Zeroizing::new(input.phrase), input.confirm.map(Zeroizing::new))
    };
    if state.since.elapsed()>=Duration::from_secs(60){state.failures=0;state.since=Instant::now();}
    let result = if state.failures >= 5 { Err((429, "Повторите ввод через минуту.".to_owned())) }
        else { state.unlock(config,input.0,input.1).map_err(|message| { state.failures+=1; (400,message) }) };
    match result {
        Ok(()) if form => workspace(request),
        Ok(()) => { let _=request.respond(response(br#"{"ok":true}"#.to_vec(),200,"application/json")); }
        Err((code,message)) if form => show_page(request,&state,local,code,&message),
        Err((code,message)) => error(request,code,&message),
    }
}
