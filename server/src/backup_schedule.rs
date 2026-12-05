use crate::production::ProductionDb;
use std::{sync::{mpsc, Arc, Mutex}, thread, time::{Duration, Instant}};

pub(crate) const INTERVAL: Duration = Duration::from_secs(10 * 60);

pub(crate) struct BackupSchedule {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl BackupSchedule {
    pub(crate) fn start(db: Arc<ProductionDb>) -> Result<Self, String> {
        Self::with_writer(move || db.create_backup("auto-save").map(|_| ()))
    }

    pub(crate) fn with_writer(write: impl Fn() -> Result<(), String> + Send + 'static) -> Result<Self, String> {
        let (stop, receiver) = mpsc::channel();
        let last_error = Arc::new(Mutex::new(None));
        let errors = Arc::clone(&last_error);
        let worker = thread::Builder::new().name("database-backup".into()).spawn(move || {
            let mut due = Instant::now() + INTERVAL;
            while let Err(mpsc::RecvTimeoutError::Timeout) = receiver.recv_timeout(due.saturating_duration_since(Instant::now())) {
                let result = write();
                if let Ok(mut previous) = errors.lock() { *previous = result.err(); }
                due += INTERVAL;
                if due <= Instant::now() { due = Instant::now() + INTERVAL; }
            }
        }).map_err(|e| format!("Не удалось запустить автоматическое копирование базы: {e}"))?;
        Ok(Self { stop: Some(stop), thread: Some(worker), last_error })
    }

    pub(crate) fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|e| e.clone())
    }
}

impl Drop for BackupSchedule {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.thread.take() { let _ = worker.join(); }
    }
}
