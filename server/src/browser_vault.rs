use super::{config, error, header, response, same_origin, App, Config};
use std::{fs::File, io::Read, path::{Path,PathBuf}, sync::Mutex, time::{Duration,Instant}};
use tiny_http::{Method,Request};
use zeroize::Zeroizing;

pub(super) struct Host {
    pub(super) app:Option<App>,
    data:PathBuf,
    _lock:File,
    failures:usize,
    since:Instant,
}
impl Host {
    pub(super) fn open(root:&Path,config:&Config)->Result<Self,String>{
        let data=config::inside(root,&config.data_directory)?;
        let lock=config::lock_data(&data)?;
        let data=data.canonicalize().map_err(|e|e.to_string())?;
        if !config::local_path(&data){return Err("Хранилище сервера должно быть на локальном диске.".into());}
        Ok(Self{app:None,data,_lock:lock,failures:0,since:Instant::now()})
    }
    fn is_new(&self)->bool {
        let db=self.data.join("production-cycle.db");
        !db.with_extension("cipher-v1").exists() && (!db.is_file()||crate::vault::plaintext(&db))
    }
    fn unlock(&mut self,config:&Config,phrase:Zeroizing<String>,confirm:Option<Zeroizing<String>>)->Result<(),String>{
        if self.app.is_some(){return Ok(());}
        if self.is_new()&&confirm.as_deref()!=Some(&*phrase){return Err("Повторите новую фразу хранилища, оба значения должны совпадать.".into());}
        let path=self.data.join("production-cycle.db");
        if path.with_extension("cipher-v1").is_file() && (!path.is_file()||crate::vault::plaintext(&path)){return Err("Зашифрованная база исчезла или заменена. Восстановите проверенную копию.".into());}
        crate::vault::unlock_browser(&path,phrase)?;
        self.app=Some(App::open(self.data.clone(),config)?);
        Ok(())
    }
}
fn local_operator(request:&Request,loopback:bool)->bool{
    loopback && header(request,"Host").and_then(|h|url::Url::parse(&format!("http://{h}")).ok()).is_some_and(|u|matches!(u.host_str(),Some("localhost"|"127.0.0.1"|"[::1]")))
}
pub(super) fn page(request:Request,host:&mut Host,local:bool) {
    let input=if local_operator(&request,local){
        if host.is_new(){r#"<label>Новая фраза хранилища<input id="phrase" type="password" required minlength="12" maxlength="1024" autocomplete="new-password"></label><label>Повторите фразу<input id="confirm" type="password" required autocomplete="new-password"></label><button>Создать хранилище</button>"#}
        else{r#"<label>Фраза хранилища<input id="phrase" type="password" required autocomplete="current-password"></label><button>Открыть хранилище</button>"#}
    }else{r#"<p>Администратору необходимо открыть хранилище на сервере через адрес localhost. После этого обновите страницу.</p><button type="button" id="reload">Обновить</button>"#};
    let html=format!(r#"<!doctype html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Производственный цикл</title><link rel="stylesheet" href="/styles/browser-unlock.css"><script defer src="/services/browser-unlock.js"></script></head><body><main><h1>Производственный цикл</h1><form>{input}<output aria-live="polite"></output></form></main></body></html>"#);
    let _=request.respond(response(html.into_bytes(),200,"text/html; charset=utf-8"));
}
pub(super) fn handle(mut request:Request,host:&Mutex<Host>,config:&Config,local:bool) {
    if request.method()!=&Method::Post||!same_origin(&request,config)||!local_operator(&request,local)||header(&request,"X-Production-Request").as_deref()!=Some("1")||!header(&request,"Content-Type").is_some_and(|v|v.starts_with("application/json")){error(request,403,"Разблокировка доступна только в браузере на сервере по локальному адресу.");return;}
    let mut data=Zeroizing::new(Vec::new());
    if request.as_reader().take(16385).read_to_end(&mut data).is_err()||data.len()>16384{error(request,413,"Слишком длинная фраза.");return;}
    #[derive(serde::Deserialize)]struct Unlock {phrase:String,confirm:Option<String>}
    let input:Unlock=match serde_json::from_slice(&data){Ok(v)=>v,Err(_)=>{error(request,400,"Ошибка формата запроса.");return}};
    let mut state=match host.lock(){Ok(v)=>v,Err(_)=>{error(request,500,"Сервер занят.");return}};
    if state.since.elapsed()>=Duration::from_secs(60){state.failures=0;state.since=Instant::now();}
    if state.failures>=5{error(request,429,"Повторите ввод через минуту.");return;}
    match state.unlock(config,Zeroizing::new(input.phrase),input.confirm.map(Zeroizing::new)){
        Ok(())=>{let _=request.respond(response(br#"{"ok":true}"#.to_vec(),200,"application/json"));},
        Err(e)=>{state.failures+=1;error(request,400,&e)}
    }
}
