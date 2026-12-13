//! PIN checks run synchronously in a single request thread, including nested
//! signature checks. Associate that thread with the actual peer for the duration
//! of dispatch. No PIN, request body or translated error message is retained.
use std::{cell::RefCell, collections::HashMap, net::IpAddr, sync::{Arc, Mutex}, time::{Duration, Instant}};

const WINDOW: Duration = Duration::from_secs(60);
const ACCOUNT: usize = 5;
const ADDRESS: usize = 20;
const LIMIT: &str = "Слишком много неверных PIN. Повторите вход через минуту.";

#[derive(Default)]
struct Counts {
    users: HashMap<i64, Vec<Instant>>,
    peers: HashMap<IpAddr, Vec<Instant>>,
}
impl Counts {
    fn prune(&mut self, now: Instant) {
        let recent = |times: &mut Vec<Instant>| {
            times.retain(|instant| now.saturating_duration_since(*instant) < WINDOW);
            !times.is_empty()
        };
        self.users.retain(|_, v| recent(v));
        self.peers.retain(|_, v| recent(v));
    }
    fn blocked(&self, user: i64, peer: IpAddr) -> bool {
        self.users.get(&user).is_some_and(|v| v.len() >= ACCOUNT)
            || self.peers.get(&peer).is_some_and(|v| v.len() >= ADDRESS)
    }
}
#[derive(Default, Clone)]
pub(crate) struct Limits(Arc<Mutex<Counts>>);
struct Context {
    limits: Limits,
    peer: IpAddr,
    rejected: bool,
}
thread_local! {
    static REQUEST: RefCell<Option<Context>> = const { RefCell::new(None) };
}
pub(crate) struct Scope;
impl Drop for Scope {
    fn drop(&mut self) { REQUEST.with(|r| { r.take(); }); }
}
impl Scope {
    pub fn throttled(&self) -> bool {
        REQUEST.with(|r| r.borrow().as_ref().is_some_and(|ctx| ctx.rejected))
    }
}
impl Limits {
    pub(crate) fn enter(&self, peer: IpAddr) -> Scope {
        REQUEST.with(|r| {
            let previous = r.replace(Some(Context { limits:self.clone(), peer, rejected:false }));
            debug_assert!(previous.is_none());
        });
        Scope
    }
    pub fn summary(&self) -> (usize,usize) {
        let Ok(mut c)=self.0.lock() else { return (0,0) };
        c.prune(Instant::now());
        (c.users.values().filter(|v| v.len()>=ACCOUNT).count(),
         c.peers.values().filter(|v| v.len()>=ADDRESS).count())
    }
}
pub(crate) fn verify<T>(id: i64, check: impl FnOnce() -> Result<T,String>) -> Result<T,String> {
    REQUEST.with(|r| {
        let mut current=r.borrow_mut();
        let Some(ctx)=current.as_mut() else {return check()};
        let mut counts=ctx.limits.0.lock().map_err(|_|"Проверка PIN временно недоступна.".to_string())?;
        counts.prune(Instant::now());
        if counts.blocked(id,ctx.peer) {
            ctx.rejected=true;
            return Err(LIMIT.into());
        }
        let result=check();
        if result.is_err() {
            let now=Instant::now();
            counts.users.entry(id).or_default().push(now);
            counts.peers.entry(ctx.peer).or_default().push(now);
        } else {
            counts.users.remove(&id);
        }
        result
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn attempt(l:&Limits, ip:u8, id:i64, ok:bool) -> bool {
        let scope=l.enter(IpAddr::from([192,0,2,ip]));
        let result=verify(id,|| if ok {Ok(())} else {Err("arbitrary translated message".into())});
        if scope.throttled() { assert!(result.is_err()); }
        scope.throttled()
    }
    #[test]
    fn separate_limits_expire_and_apply_before_pin_check() {
        let l=Limits::default();
        for n in 1..=5 {assert!(!attempt(&l,n,7,false));}
        assert!(attempt(&l,9,7,true));
        assert_eq!(l.summary(),(1,0));
        assert!(!attempt(&l,1,8,true));
        for n in 100..120 {assert!(!attempt(&l,11,n,false));}
        assert!(attempt(&l,11,9,true));
        assert_eq!(l.summary(),(1,1));
        l.0.lock().unwrap().prune(Instant::now()+WINDOW);
        assert!(!attempt(&l,11,7,true));
        assert_eq!(l.summary(),(0,0));
    }
    #[test]
    fn successful_authentication_clears_the_account_but_not_the_peer() {
        let l=Limits::default();
        for _ in 0..4 {assert!(!attempt(&l,1,1,false));}
        assert!(!attempt(&l,1,1,true));
        for _ in 0..4 {assert!(!attempt(&l,1,1,false));}
        assert_eq!(l.summary(),(0,0));
        assert_eq!(l.0.lock().unwrap().peers.values().next().unwrap().len(),8);
    }
}
