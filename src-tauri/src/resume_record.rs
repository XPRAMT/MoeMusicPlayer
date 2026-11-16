//! The record of whether audio plays (settings.json `resumePlayback`), one rule for Windows and Android (ADR 0064).
//!
//! A restart must not change the user's state: the record follows every change between playing and not playing as it
//! happens, so whatever ends the process (a normal close, an update, a crash, the system or a script killing it) the
//! next launch restores the saved session and plays it when it was playing, or leaves it paused when it was paused.
//!
//! - Inputs are the engine's state (mapped per engine to [`Activity`]: the engines name their states differently),
//!   the end of the queue, and whether the queue holds a track of the temporary library (ADR 0062).
//! - The record is written only when its value changes, never per position update: the position is in the database
//!   (`persist_playback_checkpoint`).
//! - A queue with a temporary track is never saved as the session, so a restart brings back the last library queue;
//!   while such a queue is current the record says "not playing", so that restart does not suddenly play the older,
//!   unrelated library queue.
//! - Writes go to a writer thread (the Windows engine's state listener runs on the audio worker and must not block).
//!   The shutdown paths seal the record and wait for the writer, so their own pause is not recorded.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::settings::SettingsStore;

/// What an engine state says about playing, in the shared vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    /// Audio plays, or is about to play on its own (buffering with play intent).
    Playing,
    /// The user (or an error) has stopped it: paused, stopped, failed.
    NotPlaying,
    /// A state between two others that says nothing about the user's choice: starting up, nothing loaded yet, a track
    /// loading or loaded before it is told to play, the end of one track before the next starts.
    Unchanged,
}

/// The rule: what the record says, from whether audio plays and whether the current queue holds a temporary track.
pub(crate) fn recorded_value(playing: bool, queue_holds_temporary: bool) -> bool {
    playing && !queue_holds_temporary
}

/// After the startup restore: a resume that was asked for but did not start (no session, the track could not be
/// loaded) leaves the player not playing, and the record says so.
pub(crate) fn restore_outcome(wanted: bool, playing_now: bool) -> Activity {
    if wanted && !playing_now {
        Activity::NotPlaying
    } else {
        Activity::Unchanged
    }
}

/// Windows engine (`player_audio_windows::PlaybackState`). `Ready` is a track loaded before it is told to play (every
/// start passes through it), `Ended` also lies between two tracks of a queue: neither is a choice of the user. The
/// end of the whole queue comes through [`ResumeRecord::queue_ended`].
#[cfg(target_os = "windows")]
pub(crate) fn windows_activity(state: player_audio_windows::PlaybackState) -> Activity {
    use player_audio_windows::PlaybackState;
    match state {
        PlaybackState::Playing => Activity::Playing,
        PlaybackState::Paused | PlaybackState::Stopped | PlaybackState::Error => {
            Activity::NotPlaying
        }
        PlaybackState::Initializing
        | PlaybackState::Empty
        | PlaybackState::Loading
        | PlaybackState::Ready
        | PlaybackState::Ended => Activity::Unchanged,
    }
}

/// Android service (`PlaybackService.kt` `playbackStateName`). `"buffering"` is play intent while filling (after a
/// seek, ADR 0036); `"ready"` there means an item with play intent off (paused while filling), unlike the Windows
/// engine's `Ready`. `"ended"` also lies between two tracks; the end of the queue comes through
/// [`ResumeRecord::queue_ended`].
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_activity(state: &str) -> Activity {
    match state {
        "playing" | "buffering" => Activity::Playing,
        "paused" | "stopped" | "error" | "ready" => Activity::NotPlaying,
        _ => Activity::Unchanged,
    }
}

/// The in-memory side of the record: the inputs last seen and the value last handed to the writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecordState {
    playing: bool,
    queue_holds_temporary: bool,
    written: bool,
    sealed: bool,
}

impl RecordState {
    /// Starts from the value in settings.json, so nothing is written until something changes.
    pub(crate) fn new(recorded: bool) -> Self {
        Self {
            playing: recorded,
            queue_holds_temporary: false,
            written: recorded,
            sealed: false,
        }
    }

    /// The value to write after an engine state, when it changed.
    pub(crate) fn engine(&mut self, activity: Activity) -> Option<bool> {
        if self.sealed {
            return None;
        }
        match activity {
            Activity::Playing => self.playing = true,
            Activity::NotPlaying => self.playing = false,
            Activity::Unchanged => {}
        }
        self.settle()
    }

    /// The value to write after the current queue was seen (on every session checkpoint), when it changed.
    pub(crate) fn queue(&mut self, holds_temporary: bool) -> Option<bool> {
        if self.sealed {
            return None;
        }
        self.queue_holds_temporary = holds_temporary;
        self.settle()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn recorded(&self) -> bool {
        self.written
    }

    fn settle(&mut self) -> Option<bool> {
        let value = recorded_value(self.playing, self.queue_holds_temporary);
        if value == self.written {
            return None;
        }
        self.written = value;
        Some(value)
    }
}

type Sink = Arc<dyn Fn(bool) + Send + Sync>;

/// The record with the place its changes go (the settings writer, or a test's collector). The sink is called under
/// the record's lock, so changes reach it in order; it must not block.
pub(crate) struct ResumeRecord {
    state: Mutex<RecordState>,
    sink: Sink,
}

impl ResumeRecord {
    pub(crate) fn new(recorded: bool, sink: Sink) -> Self {
        Self {
            state: Mutex::new(RecordState::new(recorded)),
            sink,
        }
    }

    pub(crate) fn engine(&self, activity: Activity) {
        self.apply(|state| state.engine(activity));
    }

    /// Nothing follows the track that ended (the queue played to its end, or no later entry could start).
    pub(crate) fn queue_ended(&self) {
        self.engine(Activity::NotPlaying);
    }

    pub(crate) fn queue(&self, holds_temporary: bool) {
        self.apply(|state| state.queue(holds_temporary));
    }

    /// From now on nothing changes the record: the process is closing or restarting for an update, and the pause that
    /// path makes is not the user's.
    pub(crate) fn seal(&self) {
        self.lock().sealed = true;
    }

    /// The update was called off: the record follows the engine again.
    pub(crate) fn unseal(&self) {
        self.lock().sealed = false;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn recorded(&self) -> bool {
        self.lock().recorded()
    }

    fn apply(&self, change: impl FnOnce(&mut RecordState) -> Option<bool>) {
        let mut state = self.lock();
        if let Some(value) = change(&mut state) {
            (self.sink)(value);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RecordState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Writes the latest value to settings.json on its own thread; values that pile up while one is written collapse to
/// the newest.
struct SettingsWriter {
    slot: Mutex<WriterSlot>,
    changed: Condvar,
}

#[derive(Default)]
struct WriterSlot {
    pending: Option<bool>,
    writing: bool,
}

impl SettingsWriter {
    fn submit(&self, value: bool) {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending = Some(value);
        self.changed.notify_all();
    }

    fn run(&self, settings: &SettingsStore) {
        loop {
            let value = {
                let mut slot = self
                    .slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    if let Some(value) = slot.pending.take() {
                        slot.writing = true;
                        break value;
                    }
                    slot = self
                        .changed
                        .wait(slot)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            };
            if let Err(error) = settings.update(|settings| {
                settings.resume_playback = value;
                Ok(())
            }) {
                eprintln!("無法記錄播放狀態：{error}");
            }
            self.slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .writing = false;
            self.changed.notify_all();
        }
    }

    /// Waits until every submitted value is on disk; false when `timeout` passed first.
    fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while slot.pending.is_some() || slot.writing {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            slot = self
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }
}

struct Installed {
    record: ResumeRecord,
    writer: Arc<SettingsWriter>,
    /// The value from the last run, handed once to the startup restore.
    startup: AtomicBool,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

/// Starts the record of this process from settings.json (at startup, before the playback engine can change state).
pub(crate) fn install(settings: Arc<SettingsStore>) {
    let recorded = settings
        .snapshot()
        .map(|snapshot| snapshot.resume_playback)
        .unwrap_or(false);
    let writer = Arc::new(SettingsWriter {
        slot: Mutex::new(WriterSlot::default()),
        changed: Condvar::new(),
    });
    let sink_writer = Arc::clone(&writer);
    let installed = Installed {
        record: ResumeRecord::new(recorded, Arc::new(move |value| sink_writer.submit(value))),
        writer: Arc::clone(&writer),
        startup: AtomicBool::new(recorded),
    };
    if INSTALLED.set(installed).is_err() {
        return;
    }
    if let Err(error) = std::thread::Builder::new()
        .name("moe-resume-record".to_owned())
        .spawn(move || writer.run(&settings))
    {
        eprintln!("無法啟動播放狀態記錄：{error}");
    }
}

/// Whether the last run ended while playing; true at most once per process (the startup restore, or the deferred one
/// of a spectrum-only start).
pub(crate) fn take_startup_resume() -> bool {
    INSTALLED
        .get()
        .is_some_and(|installed| installed.startup.swap(false, Ordering::AcqRel))
}

pub(crate) fn engine(activity: Activity) {
    if let Some(installed) = INSTALLED.get() {
        installed.record.engine(activity);
    }
}

pub(crate) fn queue_ended() {
    if let Some(installed) = INSTALLED.get() {
        installed.record.queue_ended();
    }
}

pub(crate) fn queue(holds_temporary: bool) {
    if let Some(installed) = INSTALLED.get() {
        installed.record.queue(holds_temporary);
    }
}

/// Seals the record and waits (up to `timeout`) until its last value is in settings.json.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn seal(timeout: Duration) {
    if let Some(installed) = INSTALLED.get() {
        installed.record.seal();
        if !installed.writer.flush(timeout) {
            eprintln!("播放狀態尚未寫入設定檔就逾時。");
        }
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn unseal() {
    if let Some(installed) = INSTALLED.get() {
        installed.record.unseal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collecting(recorded: bool) -> (ResumeRecord, Arc<Mutex<Vec<bool>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let sink_writes = Arc::clone(&writes);
        let record = ResumeRecord::new(
            recorded,
            Arc::new(move |value| sink_writes.lock().unwrap().push(value)),
        );
        (record, writes)
    }

    #[test]
    fn the_rule_records_playing_only_for_a_queue_without_temporary_tracks() {
        assert!(recorded_value(true, false));
        assert!(!recorded_value(false, false));
        assert!(!recorded_value(true, true));
        assert!(!recorded_value(false, true));
    }

    #[test]
    fn play_and_pause_are_recorded_once_each() {
        let (record, writes) = collecting(false);
        record.engine(Activity::Playing);
        record.engine(Activity::Playing);
        record.engine(Activity::NotPlaying);
        record.engine(Activity::NotPlaying);
        record.engine(Activity::Playing);
        assert_eq!(*writes.lock().unwrap(), vec![true, false, true]);
        assert!(record.recorded());
    }

    #[test]
    fn states_between_others_write_nothing() {
        let (record, writes) = collecting(true);
        // Startup restore while the last run was playing: loading, loaded, then playing again.
        for activity in [
            Activity::Unchanged,
            Activity::Unchanged,
            Activity::Playing,
            Activity::Unchanged,
            Activity::Playing,
        ] {
            record.engine(activity);
        }
        assert!(writes.lock().unwrap().is_empty());
        assert!(record.recorded());
    }

    #[test]
    fn position_checkpoints_of_the_same_queue_write_nothing() {
        let (record, writes) = collecting(false);
        record.engine(Activity::Playing);
        for _ in 0..10 {
            record.queue(false);
        }
        assert_eq!(*writes.lock().unwrap(), vec![true]);
    }

    #[test]
    fn a_queue_with_temporary_tracks_records_not_playing_until_a_library_queue_is_back() {
        let (record, writes) = collecting(true);
        // Playing the library queue, then an opened folder's files play.
        record.engine(Activity::Playing);
        record.queue(true);
        record.engine(Activity::Playing);
        record.engine(Activity::NotPlaying);
        record.engine(Activity::Playing);
        assert_eq!(*writes.lock().unwrap(), vec![false]);
        // Back to a library queue while playing.
        record.queue(false);
        assert_eq!(*writes.lock().unwrap(), vec![false, true]);
    }

    #[test]
    fn the_end_of_the_queue_records_not_playing() {
        let (record, writes) = collecting(false);
        record.engine(Activity::Playing);
        // One track ends and the next starts: nothing.
        record.engine(Activity::Unchanged);
        record.engine(Activity::Playing);
        record.queue_ended();
        assert_eq!(*writes.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn a_sealed_record_ignores_the_pause_of_the_closing_path() {
        let (record, writes) = collecting(false);
        record.engine(Activity::Playing);
        record.seal();
        record.engine(Activity::NotPlaying);
        record.queue(true);
        assert_eq!(*writes.lock().unwrap(), vec![true]);
        assert!(record.recorded());
        // The update was called off and playback goes on.
        record.unseal();
        record.engine(Activity::Playing);
        assert_eq!(*writes.lock().unwrap(), vec![true]);
        record.engine(Activity::NotPlaying);
        assert_eq!(*writes.lock().unwrap(), vec![true, false]);
    }

    #[test]
    fn a_resume_that_did_not_start_records_not_playing() {
        assert_eq!(restore_outcome(true, false), Activity::NotPlaying);
        assert_eq!(restore_outcome(true, true), Activity::Unchanged);
        assert_eq!(restore_outcome(false, false), Activity::Unchanged);
    }

    /// Both engines map the same situations to the same activity; only the names of their states differ.
    #[test]
    fn both_engines_share_one_vocabulary() {
        assert_eq!(android_activity("playing"), Activity::Playing);
        assert_eq!(android_activity("buffering"), Activity::Playing);
        for state in ["paused", "stopped", "error", "ready"] {
            assert_eq!(android_activity(state), Activity::NotPlaying, "{state}");
        }
        for state in ["empty", "ended", "idle", "loading"] {
            assert_eq!(android_activity(state), Activity::Unchanged, "{state}");
        }
        #[cfg(target_os = "windows")]
        {
            use player_audio_windows::PlaybackState;
            assert_eq!(windows_activity(PlaybackState::Playing), Activity::Playing);
            for state in [
                PlaybackState::Paused,
                PlaybackState::Stopped,
                PlaybackState::Error,
            ] {
                assert_eq!(windows_activity(state), Activity::NotPlaying, "{state:?}");
            }
            for state in [
                PlaybackState::Initializing,
                PlaybackState::Empty,
                PlaybackState::Loading,
                PlaybackState::Ready,
                PlaybackState::Ended,
            ] {
                assert_eq!(windows_activity(state), Activity::Unchanged, "{state:?}");
            }
        }
    }

    #[test]
    fn the_writer_puts_the_last_value_in_settings_and_flush_waits_for_it() {
        let directory =
            std::env::temp_dir().join(format!("moe-resume-record-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let settings = Arc::new(SettingsStore::open(&path, Default::default()).unwrap());
        let writer = Arc::new(SettingsWriter {
            slot: Mutex::new(WriterSlot::default()),
            changed: Condvar::new(),
        });
        let thread_writer = Arc::clone(&writer);
        let thread_settings = Arc::clone(&settings);
        std::thread::spawn(move || thread_writer.run(&thread_settings));
        writer.submit(true);
        assert!(writer.flush(Duration::from_secs(5)));
        // A process killed now: the next launch reads what is on disk.
        let reopened = SettingsStore::open(&path, Default::default()).unwrap();
        assert!(reopened.snapshot().unwrap().resume_playback);
        writer.submit(false);
        assert!(writer.flush(Duration::from_secs(5)));
        let reopened = SettingsStore::open(&path, Default::default()).unwrap();
        assert!(!reopened.snapshot().unwrap().resume_playback);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
