//! "Spectrogram only" start (`--spectrum` when the app was not running, e.g. the spectrum shortcut): the main window
//! stays hidden and the lyrics windows wait; closing the spectrogram window then quits. A plain second start turns
//! it into a normal session: the main window shows, the deferred start-up work runs, and the spectrogram window
//! closes like any other window from then on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

type Deferred = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct SpectrumLaunch {
    spectrum_only: AtomicBool,
    deferred: Mutex<Vec<Deferred>>,
}

impl SpectrumLaunch {
    pub const fn new() -> Self {
        Self {
            spectrum_only: AtomicBool::new(false),
            deferred: Mutex::new(Vec::new()),
        }
    }

    pub fn begin_spectrum_only(&self) {
        self.spectrum_only.store(true, Ordering::SeqCst);
    }

    pub fn is_spectrum_only(&self) -> bool {
        self.spectrum_only.load(Ordering::SeqCst)
    }

    /// Run now in a normal session, or keep until it becomes one.
    pub fn run_when_normal(&self, work: impl FnOnce() + Send + 'static) {
        if self.is_spectrum_only() {
            if let Ok(mut deferred) = self.deferred.lock() {
                if self.is_spectrum_only() {
                    deferred.push(Box::new(work));
                    return;
                }
            }
        }
        work();
    }

    /// Leave spectrogram-only mode (once): runs the deferred work. False when it was already normal.
    pub fn become_normal(&self) -> bool {
        let work = match self.deferred.lock() {
            Ok(mut deferred) => {
                if !self.spectrum_only.swap(false, Ordering::SeqCst) {
                    return false;
                }
                std::mem::take(&mut *deferred)
            }
            Err(_) => {
                return self.spectrum_only.swap(false, Ordering::SeqCst);
            }
        };
        for item in work {
            item();
        }
        true
    }
}

pub static SPECTRUM_LAUNCH: SpectrumLaunch = SpectrumLaunch::new();

#[cfg(test)]
mod tests {
    use super::SpectrumLaunch;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn normal_session_runs_work_at_once() {
        let launch = SpectrumLaunch::new();
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        launch.run_when_normal(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(!launch.is_spectrum_only());
        assert!(!launch.become_normal());
    }

    #[test]
    fn spectrum_only_defers_work_until_it_becomes_normal_once() {
        let launch = SpectrumLaunch::new();
        launch.begin_spectrum_only();
        let count = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let c = Arc::clone(&count);
            launch.run_when_normal(move || {
                c.fetch_add(1, Ordering::SeqCst);
            });
        }
        assert!(launch.is_spectrum_only());
        assert_eq!(count.load(Ordering::SeqCst), 0);
        assert!(launch.become_normal());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(!launch.is_spectrum_only());
        assert!(!launch.become_normal());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
