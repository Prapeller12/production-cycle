use crate::audit::AuditUserSummary;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand_core::{OsRng, RngCore};
use serde_json::{json, Value};
use std::{collections::HashMap, time::{Duration, Instant}};

pub struct Session {
    pub user: Option<AuditUserSummary>,
    pub started: Instant,
    pub seen: Instant,
    input: Instant,
    pub eviction: bool,
    pub admin_authorized: bool,
}
pub struct Sessions {
    entries: HashMap<String, Session>,
    timeout: Duration,
    idle: Duration,
    lifetime: Duration,
    pub maximum: usize,
}
impl Sessions {
    #[cfg(test)]
    pub fn new(maximum: usize, timeout: Duration) -> Self {
        Self::with_limits(maximum,timeout,Duration::from_secs(900),Duration::from_secs(28800))
    }
    pub fn with_limits(maximum: usize, timeout: Duration, idle: Duration, lifetime: Duration) -> Self {
        Self { entries: HashMap::new(), timeout, idle, lifetime, maximum }
    }
    pub fn expire(&mut self, now: Instant) {
        self.entries.retain(|_, s| now.saturating_duration_since(s.seen) < self.timeout
            && now.saturating_duration_since(s.input) < self.idle
            && now.saturating_duration_since(s.started) < self.lifetime);
    }
    // A timed-out session must not be revived by input arriving after the deadline.
    pub fn input(&mut self, token:&str, owner:i64) {
        let now=Instant::now();
        self.expire(now);
        if let Some(s)=self.entries.get_mut(token) {
            if s.user.as_ref().is_some_and(|u|u.id==owner) {s.input=now;}
        }
    }
    pub fn user(&mut self, token: &str) -> Result<Option<AuditUserSummary>, String> {
        self.expire(Instant::now());
        let s = self.entries.get_mut(token).ok_or("Сеанс завершён. Войдите повторно.")?;
        s.seen = Instant::now(); Ok(s.user.clone())
    }
    pub fn status(&mut self, token: &str) -> Value {
        self.expire(Instant::now());
        let count = self.entries.len();
        if let Some(s) = self.entries.get_mut(token) {
            s.seen = Instant::now();
            let idle=self.idle.saturating_sub(s.seen.saturating_duration_since(s.input)).as_secs();
            let lifetime=self.lifetime.saturating_sub(s.seen.saturating_duration_since(s.started)).as_secs();
            json!({"enabled":true,"active":true,"idleRemaining":idle,"lifetimeRemaining":lifetime,"occupied":count,"maximum":self.maximum,"evictionRequested":s.eviction,
                "userId":s.user.as_ref().map(|u|u.id),"displayName":s.user.as_ref().map(|u|u.display_name.clone()).unwrap_or("Первичная настройка".into()),
                "role":s.user.as_ref().map(|u|u.role.clone()),"sessionId":null})
        } else { json!({"enabled":true,"active":false,"occupied":count,"maximum":self.maximum,"evictionRequested":false}) }
    }
    // Called after status() prunes expired sessions. Reading another user's entry
    // must never refresh that user's timeout.
    pub fn online_user_ids(&self, profiles: &[AuditUserSummary]) -> Vec<i64> {
        profiles.iter().filter(|profile| {
            profile.active && !profile.deleted && self.entries.values().any(|session| {
                session.user.as_ref().is_some_and(|user| {
                    user.id == profile.id && user.key_fingerprint == profile.key_fingerprint && user.role == profile.role
                })
            })
        }).map(|profile| profile.id).collect()
    }

    pub fn login(&mut self, old: &str, user: Option<AuditUserSummary>) -> Result<(Value, Option<String>), String> {
        self.expire(Instant::now());
        if let Some(s) = self.entries.get(old) {
            if s.user.as_ref().map(|u|u.id) == user.as_ref().map(|u|u.id) {
                return Ok((json!({"state":"active","occupied":self.entries.len(),"maximum":self.maximum}), None));
            }
            return Err("Перед сменой профиля завершите текущий сеанс через кнопку «Выйти».".into());
        }
        if self.entries.len() >= self.maximum {
            if user.as_ref().map(|u| u.role.as_str()) == Some("admin") {
                if let Some((_, s)) = self.entries.iter_mut().filter(|(_, s)|s.user.as_ref().map(|u|u.role.as_str()) != Some("admin")).max_by_key(|(_,s)|s.started) {
                    s.eviction = true;
                    return Ok((json!({"state":"waitingRelease","occupied":self.entries.len(),"maximum":self.maximum}), None));
                }
            }
            return Ok((json!({"state":"full","occupied":self.entries.len(),"maximum":self.maximum}), None));
        }
        let mut bytes = [0u8; 32]; OsRng.fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let admin_authorized = user.as_ref().map(|u|u.role.as_str()) == Some("admin");
        self.entries.insert(token.clone(), Session { user, started: Instant::now(), seen: Instant::now(), input: Instant::now(), eviction: false, admin_authorized });
        Ok((json!({"state":"active","occupied":self.entries.len(),"maximum":self.maximum}), Some(token)))
    }
    pub fn bind(&mut self, token: &str, user: AuditUserSummary) -> Result<(), String> {
        let s=self.entries.get_mut(token).ok_or("Первичный сеанс завершён")?;
        s.admin_authorized=user.role=="admin";s.user = Some(user); Ok(())
    }
    pub fn elevate(&mut self, token: &str) { if let Some(s)=self.entries.get_mut(token){s.admin_authorized=true;} }
    pub fn admin(&self, token: &str)->bool {self.entries.get(token).map(|s|s.admin_authorized).unwrap_or(false)}
    pub fn logout(&mut self, token: &str) { self.entries.remove(token); }
    pub fn invalidate(&mut self) { self.entries.clear(); }
    pub fn retain_current(&mut self, token:&str) { self.entries.retain(|key,_|key==token); }
}

#[cfg(test)] mod tests {
    use super::*;
    fn user(id:i64, role:&str)->AuditUserSummary { AuditUserSummary {enterprise: String::new(), id, display_name:format!("U{id}"),role:role.into(),key_fingerprint:"test".into(),active:true,deleted:false,created_at:String::new()} }
    #[test]
    fn presence_tracks_valid_profiles_until_the_last_session_ends() {
        let mut sessions = Sessions::new(8, Duration::from_secs(30));
        let profile = user(7, "reviewer");
        let peers = vec![profile.clone(), user(8, "project_manager")];
        let login = |sessions: &mut Sessions, profile| sessions.login("", profile).unwrap().1.unwrap();
        let first = login(&mut sessions, Some(profile.clone()));
        let last = login(&mut sessions, Some(profile.clone()));
        login(&mut sessions, None);
        assert_eq!(sessions.online_user_ids(&peers), vec![7]);
        sessions.logout(&first);
        assert_eq!(sessions.online_user_ids(&peers), vec![7]);
        for changed in [
            AuditUserSummary { active: false, ..profile.clone() },
            AuditUserSummary { deleted: true, ..profile.clone() },
            AuditUserSummary { role: "admin".into(), ..profile.clone() },
            AuditUserSummary { key_fingerprint: "new".into(), ..profile.clone() },
        ] {
            assert!(sessions.online_user_ids(&[changed]).is_empty());
        }
        sessions.entries.get_mut(&last).unwrap().seen = Instant::now() - Duration::from_secs(31);
        sessions.status("another client");
        assert!(sessions.online_user_ids(&peers).is_empty());
    }

    #[test]
    fn background_polls_do_not_extend_idle_or_absolute_lifetime() {
        let mut s=Sessions::new(15,Duration::from_secs(120));
        let id=s.login("",Some(user(7,"reviewer"))).unwrap().1.unwrap();
        s.entries.get_mut(&id).unwrap().input=Instant::now()-Duration::from_secs(890);
        assert!(s.status(&id)["idleRemaining"].as_u64().unwrap()<=10);
        s.input(&id,9);
        assert!(s.status(&id)["idleRemaining"].as_u64().unwrap()<=10);
        s.input(&id,7);
        assert!(s.status(&id)["idleRemaining"].as_u64().unwrap()>850);
        s.entries.get_mut(&id).unwrap().input=Instant::now()-Duration::from_secs(901);
        s.input(&id,7);
        assert_eq!(s.status(&id)["active"],false);
        assert_eq!(s.status(&id)["occupied"],0);
        let id=s.login("",Some(user(7,"reviewer"))).unwrap().1.unwrap();
        s.entries.get_mut(&id).unwrap().started=Instant::now()-Duration::from_secs(28801);
        s.input(&id,7);
        assert!(s.user(&id).is_err());
    }
    #[test] fn admission_eviction_expiry_and_identity_are_server_owned() {
        let mut s = Sessions::new(3,Duration::from_secs(30));
        let (_,a)=s.login("",Some(user(1,"reviewer"))).unwrap();let a=a.unwrap();
        let (_,b)=s.login("",Some(user(2,"reviewer"))).unwrap();let b=b.unwrap();
        let (_,c)=s.login("",Some(user(3,"project_manager"))).unwrap();let c=c.unwrap();
        assert_eq!(s.login("",Some(user(4,"reviewer"))).unwrap().0["state"],"full");
        assert_eq!(s.login("",Some(user(5,"admin"))).unwrap().0["state"],"waitingRelease");
        assert_eq!(s.status(&c)["evictionRequested"],true);
        assert_eq!(s.status(&a)["evictionRequested"],false);
        assert!(s.login(&a,Some(user(5,"admin"))).is_err());
        s.logout(&c);assert_eq!(s.login("",Some(user(5,"admin"))).unwrap().0["state"],"active");
        assert!(s.user(&b).is_ok());s.expire(Instant::now()+Duration::from_secs(31));assert_eq!(s.status(&a)["active"],false);
    }
}

#[cfg(test)]
mod capacity {
    use super::*;
    #[test]
    fn sixteen_clients_cannot_hold_more_than_fifteen_sessions() {
        let mut s=Sessions::new(15,Duration::from_secs(120));
        let mut tokens=Vec::new();
        for _ in 0..15 {tokens.push(s.login("",None).unwrap().1.unwrap());}
        let (full,token)=s.login("",None).unwrap();
        assert_eq!(full["state"],"full");
        assert!(token.is_none());
        s.logout(&tokens[6]);
        assert_eq!(s.login("",None).unwrap().0["occupied"],15);
    }
}
