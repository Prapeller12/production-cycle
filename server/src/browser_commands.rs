//! Browser transport for commands whose business rules live in the native modules.
use super::{arg, value, App, Reply};
use crate::{audit::AuditUserSummary, db_exchange as exchange, local_desktop::LocalSession};
use serde_json::Value;

impl App {
    pub(super) fn exchange(&mut self, command:&str, args:&Value, token:&str, local:bool) -> Result<Reply,String> {
        let user = if matches!(command,"exchange_bootstrap_preview"|"exchange_bootstrap_commit") {
            if !local || self.sessions.user(token)?.is_some() || !self.db.list_audit_users()?.is_empty() {
                return Err("Первичный перенос выполняется на пустом сервере с его локального адреса.".into());
            }
            None
        } else { Some(self.signed_user(token)?) };
        if command.starts_with("exchange_single_") {
            use crate::project_sync::single;
            let actor=user.as_ref().ok_or("Войдите под профилем администратора.")?;
            return match command {
                "exchange_single_list"=>value(single::list(&self.db,actor)?),
                "exchange_single_catalog"=>value(single::inspect(actor,arg(args,"data")?,arg(args,"passphrase")?)?),
                "exchange_single_preview" | "exchange_single_commit"=>{
                    let approval=if command=="exchange_single_commit" {
                        Some((arg(args,"token")?,arg(args,"pin")?,arg(args,"comment")?,arg(args,"trust")?,
                            arg::<Option<Vec<String>>>(args,"selectedFields")?.unwrap_or_default()))
                    }else{None};
                    value(crate::project_sync::one(&self.db,actor,arg(args,"data")?,arg(args,"passphrase")?,arg(args,"projectId")?,approval)?)
                }
                _=>Err("Неизвестная операция с проектом.".into())
            }
        }
        if matches!(command, "exchange_sync_preview" | "exchange_sync_commit") {
            let actor=user.as_ref().ok_or("Войдите под профилем администратора.")?;
            if command=="exchange_sync_preview" && args.get("compareIfStale").and_then(Value::as_bool)==Some(true) {
                return value(crate::project_sync::inspect(&self.db,actor,arg(args,"data")?,arg(args,"passphrase")?)?)
            }
            let approval=if command=="exchange_sync_commit" {
                let selected:Option<Vec<String>>=arg(args,"confirmedDone")?;
                Some((arg(args,"token")?,arg(args,"pin")?,arg(args,"comment")?,arg(args,"trust")?,selected.unwrap_or_default()))
            }else{None};
            return value(crate::project_sync::run(&self.db, actor, arg(args,"data")?, arg(args,"passphrase")?, approval)?)
        }
        if matches!(command, "exchange_preview" | "exchange_commit" | "exchange_resolve") {
            return Err("Для записи из файла используйте проверку свежести базы в разделе администратора. Обновите страницу.".into())
        }
        let session=LocalSession::new(user);
        let db=&self.db;
        let net=&self.mode;
        match command {
            "exchange_preview" => value(exchange::exchange_preview(arg(args,"data")?,arg(args,"passphrase")?,arg(args,"choices")?,arg(args,"addProfiles")?,db,&session,net)?),
            "exchange_commit" => value(exchange::exchange_commit(arg(args,"data")?,arg(args,"passphrase")?,arg(args,"choices")?,arg(args,"addProfiles")?,arg(args,"token")?,arg(args,"trust")?,arg(args,"pin")?,arg(args,"comment")?,db,&session,net)?),
            "exchange_bootstrap_preview" => value(exchange::exchange_bootstrap_preview(arg(args,"data")?,arg(args,"passphrase")?,&session,net,db)?),
            "exchange_bootstrap_commit" => value(exchange::exchange_bootstrap_commit(arg(args,"data")?,arg(args,"passphrase")?,arg(args,"token")?,arg(args,"trust")?,arg(args,"adminId")?,arg(args,"pin")?,db,net,&session)?),
            "exchange_notes" => value(exchange::exchange_notes(arg(args,"project")?,arg(args,"stage")?,db,&session,net)?),
            "exchange_add_note" => value(exchange::exchange_add_note(arg(args,"project")?,arg(args,"stage")?,arg(args,"text")?,arg(args,"pin")?,db,&session,net)?),
            "exchange_reviews" => value(exchange::exchange_reviews(db,&session,net)?),
            "exchange_resolve" => value(exchange::exchange_resolve(arg(args,"op")?,arg(args,"revision")?,arg(args,"accept")?,arg(args,"pin")?,arg(args,"comment")?,db,&session,net)?),
            _=>Err("Неизвестная операция обмена.".into())
        }
    }
    pub(super) fn download(&mut self, args:&Value, token:&str)->Result<(std::fs::File,String,tempfile::TempDir),String>{
        let actor=self.signed_user(token)?;
        if actor.role!="admin" {
            return Err("Полную базу может скачать только администратор.".into());
        }
        let actor_id=actor.id;
        let project:Option<i64>=match args.get("scope").and_then(Value::as_str){
            Some("project")=>Some(arg(args,"projectId")?),
            Some("database")|None if args.get("projectId").is_none() && (args.get("scope").is_none()||args["scope"]=="database")=>None,
            _=>return Err("Укажите состав выгрузки.".into())
        };
        let directory=tempfile::tempdir_in(&self.data).map_err(|e|e.to_string())?;
        let paths=crate::infrastructure::portable::Paths{exports:directory.path().to_owned()};
        let name=if let Some(id)=project {
            crate::project_sync::single::export(&self.db,&actor,id,&arg::<String>(args,"pin")?,&arg::<String>(args,"passphrase")?,directory.path())?
        } else {
            let session=LocalSession::new(Some(actor));
            exchange::exchange_export(arg(args,"pin")?,arg(args,"passphrase")?,&self.db,&session,&self.mode,&paths)?
        };
        let path=std::path::Path::new(&name);
        let file=std::fs::File::open(path).map_err(|e|e.to_string())?;
        let name=path.file_name().and_then(|v|v.to_str()).ok_or("Нет имени файла")?.to_owned();
        // This records preparation for release, not completion of a browser download.
        // Never log a passphrase or a PIN. Fail closed if writing the receipt fails.
        use std::io::Write;
        let mut record=serde_json::json!({"at":chrono::Utc::now().to_rfc3339(),"actorId":actor_id,
            "event":"full_export_prepared","bytes":file.metadata().map_err(|e|e.to_string())?.len()});
        if let Some(id)=project{record["event"]=serde_json::json!("project_export_prepared");record["projectId"]=serde_json::json!(id);}
        let mut history=std::fs::OpenOptions::new().create(true).append(true)
            .open(self.data.join("export-history.jsonl"))
            .map_err(|_|"Не удалось открыть журнал выдачи базы.".to_string())?;
        writeln!(history,"{record}").and_then(|_|history.sync_data())
            .map_err(|_|"Не удалось зарегистрировать выдачу базы.".to_string())?;
        Ok((file,name,directory))
    }
    pub(super) fn stats(&self, command:&str, args:&Value, current:&AuditUserSummary, cookie:&str)->Result<Reply,String>{
        use sha2::{Digest,Sha256};
        let fingerprint=&current.key_fingerprint;
        let bytes=Sha256::digest(cookie.as_bytes());
        let generation=u64::from_be_bytes(bytes[..8].try_into().map_err(|_|"Нет ключа сеанса")?);
        let owner=self.preferences.owner_token(fingerprint,generation)?;
        if command!="statistics_preferences_load" && args["ownerToken"].as_str()!=Some(owner.as_str()){
            return Err("Сеанс настроек изменился. Откройте Статистику повторно.".into());
        }
        match command {
            "statistics_preferences_load"=>value(self.preferences.load(fingerprint,&owner,None)?),
            "statistics_preferences_save"=>value(self.preferences.save(fingerprint,arg(args,"settings")?,arg(args,"expectedRevision")?)?),
            "statistics_preferences_save_draft"=>value(self.preferences.save_draft(fingerprint,&owner,arg(args,"settings")?,arg(args,"expectedRevision")?)?),
            "statistics_preferences_clear_draft"=>value(self.preferences.clear_draft(fingerprint,&owner)?),
            _=>Err("Неизвестная операция настроек.".into())
        }
    }
}
