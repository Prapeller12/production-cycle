//! HTTP requests are serialized against a single local store. The exchange
//! commands receive the authenticated cookie identity and use their native transactions.
pub mod local_desktop {
    use crate::audit::AuditUserSummary;
    use std::sync::{Mutex, MutexGuard};
    pub struct LocalSession(Mutex<Option<AuditUserSummary>>, bool);
    impl LocalSession {
        pub fn new(user: Option<AuditUserSummary>) -> Self { let bootstrap=user.is_none(); Self(Mutex::new(user),bootstrap) }
        pub fn exchange_identity(&self) -> Result<MutexGuard<'_, Option<AuditUserSummary>>, String> {
            self.0.lock().map_err(|_| "Сеанс занят".into())
        }
        // This context is created for a bootstrap call only after the HTTP layer verifies its cookie.
        pub fn is_bootstrapping(&self) -> bool { self.1 }
    }
}
pub mod infrastructure {
    pub mod portable { pub struct Paths { pub exports: std::path::PathBuf } }
    pub mod network {
        use crate::production::ProductionDb;
        use std::path::Path;
        pub struct NetworkRuntime(pub bool);
        impl NetworkRuntime {
            pub fn enabled(&self)->bool { self.0 }
            pub fn with_read<T>(&self,_db:&ProductionDb,op:impl FnOnce()->Result<T,String>)->Result<T,String>{op()}
            pub fn with_write<T>(&self,_db:&ProductionDb,op:impl FnOnce()->Result<T,String>)->Result<T,String>{op()}
        }
        pub fn is_local_disk(path:&Path)->bool{crate::config::local_path(path)}
        pub(crate) use crate::http::{atomic_replace, atomic_write};
    }
}
