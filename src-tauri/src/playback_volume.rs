//! 播放音量 persistence: the volume slider sends many commands while it is dragged, so the value is written to
//! `settings.json` once the drag settles (a trailing write), and `flush` forces the latest value to disk at shutdown.
//! Windows and Android share this one implementation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long the volume has to stay unchanged before it is written.
pub const WRITE_DELAY: Duration = Duration::from_millis(250);

type Writer = Arc<dyn Fn(f64) + Send + Sync>;

pub struct VolumePersister {
    pending: Mutex<Option<f64>>,
    writer_running: AtomicBool,
    delay: Duration,
    write: Writer,
}

impl VolumePersister {
    pub fn new(delay: Duration, write: Writer) -> Arc<Self> {
        Arc::new(Self {
            pending: Mutex::new(None),
            writer_running: AtomicBool::new(false),
            delay,
            write,
        })
    }

    /// Remember `volume` as the one to save; a trailing writer thread saves the latest value after `delay`.
    pub fn schedule(self: &Arc<Self>, volume: f64) {
        *self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(volume);
        if self.writer_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("moe-volume-save".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(this.delay);
                    this.flush();
                    this.writer_running.store(false, Ordering::Release);
                    // A value that arrived between the flush and the release has no writer yet: take it over.
                    let has_pending = this
                        .pending
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .is_some();
                    if !has_pending || this.writer_running.swap(true, Ordering::AcqRel) {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            self.writer_running.store(false, Ordering::Release);
            self.flush();
        }
    }

    /// Write the latest pending value now (shutdown, or the writer's turn). Nothing pending writes nothing.
    pub fn flush(&self) {
        let volume = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(volume) = volume {
            (self.write)(volume);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder() -> (Writer, Arc<Mutex<Vec<f64>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        (
            Arc::new(move |volume| sink.lock().unwrap().push(volume)),
            log,
        )
    }

    #[test]
    fn a_drag_is_saved_once_with_the_final_value() {
        let (write, log) = recorder();
        let persister = VolumePersister::new(Duration::from_millis(40), write);
        for step in 1..=20 {
            persister.schedule(f64::from(step) / 20.0);
        }
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(*log.lock().unwrap(), vec![1.0]);
    }

    #[test]
    fn flush_writes_the_latest_value_at_once_and_only_once() {
        let (write, log) = recorder();
        let persister = VolumePersister::new(Duration::from_secs(60), write);
        persister.flush();
        assert!(log.lock().unwrap().is_empty());
        persister.schedule(0.2);
        persister.schedule(0.35);
        persister.flush();
        persister.flush();
        assert_eq!(*log.lock().unwrap(), vec![0.35]);
    }

    #[test]
    fn a_later_change_after_a_save_is_saved_too() {
        let (write, log) = recorder();
        let persister = VolumePersister::new(Duration::from_millis(30), write);
        persister.schedule(0.5);
        std::thread::sleep(Duration::from_millis(200));
        persister.schedule(0.1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*log.lock().unwrap(), vec![0.5, 0.1]);
    }
}
