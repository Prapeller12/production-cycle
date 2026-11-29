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
    pub(super) fn download(&mut self, args:&Value, token:&str)->Result<(std::fs::File,String),String>{
        let session=LocalSession::new(Some(self.signed_user(token)?));
        let directory=tempfile::tempdir_in(&self.data).map_err(|e|e.to_string())?;
        let paths=crate::infrastructure::portable::Paths{exports:directory.path().to_owned()};
        let name=exchange::exchange_export(arg(args,"pin")?,arg(args,"passphrase")?,&self.db,&session,&self.mode,&paths)?;
        let path=std::path::Path::new(&name);
        let file=std::fs::File::open(path).map_err(|e|e.to_string())?;
        let name=path.file_name().and_then(|v|v.to_str()).ok_or("Нет имени файла")?.to_owned();
        // Windows and Unix allow the handle to be streamed after the temporary pathname is unlinked.
        drop(directory);
        Ok((file,name))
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
