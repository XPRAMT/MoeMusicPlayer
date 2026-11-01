//! 「暫停時隱藏」 (ADR 0034): whether a lyrics window shows while its setting is on. A pure state machine fed with the
//! playback activity and a clock (ms on any monotonic base), shared by the taskbar and the floating windows; the
//! Android overlay has the same rules in Kotlin (`PauseHide.kt`). On Windows the activity comes from the audio engine
//! itself: its state listener wakes the renderer at every state change, which then reads the engine's state (never
//! the main window's page, whose timers can be throttled in the background).
//!
//! Only a real pause or stop hides a shown window at once. The states the players pass through while one track
//! makes way for the next (Windows: `ready` after the new file opened, `ended` while the next one is checked, `loading`
//! when nothing was loaded; Android: buffering, ended) never hide it at once: buffering, loading and seeking hold the
//! current visibility, and the other not-playing states hide only once they lasted [`IDLE_HIDE_DELAY_MS`]
//! (the end of the queue, a track that was stopped at its end, a restored session that does not play).

/// How long a not-playing state other than paused or stopped must last before it hides a shown window.
pub const IDLE_HIDE_DELAY_MS: f64 = 3000.0;
/// The hide / show fade (the project's animation length).
pub const FADE_MS: f64 = 200.0;

/// What the player is doing, as far as hiding is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Playing: show.
    Playing,
    /// Buffering, loading, seeking, or opening a file while the user wants it to play: keep what is shown.
    Transient,
    /// Paused or stopped by the user: hide.
    Paused,
    /// Any other not-playing state (ready, ended, empty, error, no player): hide after [`IDLE_HIDE_DELAY_MS`].
    Idle,
}

impl Activity {
    /// From a playback state name (the snapshot's `state`, as the IPC names it) and whether it really plays. The
    /// Windows bridge maps the audio engine's state through this (`native_lyrics::engine_activity`).
    pub fn from_state(state: &str, playing: bool) -> Self {
        match state {
            "playing" if playing => Activity::Playing,
            // "playing" without the flag (a sample taken mid-change), buffering and opening: on the way to playing.
            "playing" | "buffering" | "loading" | "opening" | "initializing" => Activity::Transient,
            "paused" | "stopped" => Activity::Paused,
            _ => Activity::Idle,
        }
    }
}

/// The visibility one window would have with 「暫停時隱藏」 on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PauseGate {
    shown: bool,
    activity: Option<Activity>,
    /// Since when (ms) the current [`Activity::Idle`] lasts while the window is shown.
    idle_since: Option<f64>,
}

impl PauseGate {
    /// Nothing observed yet: hidden (a window that opens while nothing plays does not flash).
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the activity observed at `now_ms`; returns whether the window shows.
    pub fn observe(&mut self, activity: Activity, now_ms: f64) -> bool {
        match activity {
            Activity::Playing => {
                self.shown = true;
                self.idle_since = None;
            }
            Activity::Transient => self.idle_since = None,
            Activity::Paused => {
                self.shown = false;
                self.idle_since = None;
            }
            Activity::Idle => {
                if self.shown && self.idle_since.is_none() {
                    self.idle_since = Some(now_ms);
                }
            }
        }
        self.activity = Some(activity);
        self.tick(now_ms)
    }

    /// Re-evaluates at `now_ms` with the last activity (call at [`Self::due_at`]); returns whether the window shows.
    pub fn tick(&mut self, now_ms: f64) -> bool {
        if let Some(since) = self.idle_since {
            if now_ms - since >= IDLE_HIDE_DELAY_MS {
                self.shown = false;
                self.idle_since = None;
            }
        }
        self.shown
    }

    /// When a pending idle hide is due (ms), so the caller can wake for it; `None` when nothing is pending.
    pub fn due_at(&self) -> Option<f64> {
        self.idle_since.map(|since| since + IDLE_HIDE_DELAY_MS)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn activity(&self) -> Option<Activity> {
        self.activity
    }

    /// Whether the window shows given its setting.
    pub fn visible(&self, hide_when_paused: bool) -> bool {
        !hide_when_paused || self.shown
    }
}

/// The root opacity a lyrics window must end at: 0 while 「暫停時隱藏」 hides it, 1 otherwise. Also what a freshly
/// created or re-attached root starts at, so a new composition target never keeps a stale value.
pub fn root_opacity(pause_hidden: bool) -> f32 {
    if pause_hidden {
        0.0
    } else {
        1.0
    }
}

/// Whether a window's root must be committed again (self-healing): `committed` is the hide state whose opacity was
/// last committed successfully, `None` when that is unknown (no root yet, or the last commit failed). Compared on
/// every gate update with what the window should show, so a failed commit is retried instead of taken for done.
pub fn commit_needed(desired_hidden: bool, committed: Option<bool>) -> bool {
    committed != Some(desired_hidden)
}

/// What is committed after trying to commit `hidden`: that state when it succeeded, unknown when it failed.
pub fn committed_after(hidden: bool, succeeded: bool) -> Option<bool> {
    succeeded.then_some(hidden)
}

/// Orders a window's hide / show fades. Each fade takes a ticket; when one finishes, its final value is committed
/// again as a plain value (the animation is stopped), unless a later fade replaced it. So a show always ends at
/// opacity 1 even if its animation was dropped, and a fade-out that ends after a later show cannot win.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FadeTickets {
    latest: u64,
}

impl FadeTickets {
    /// A new fade replaces any pending one.
    pub fn start(&mut self) -> u64 {
        self.latest = self.latest.wrapping_add(1);
        self.latest
    }

    /// Whether the fade with `ticket` is still the latest one (so its end may be committed).
    pub fn is_latest(latest: u64, ticket: u64) -> bool {
        latest == ticket
    }

    pub fn latest(&self) -> u64 {
        self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_states_map_to_activities() {
        assert_eq!(Activity::from_state("playing", true), Activity::Playing);
        assert_eq!(Activity::from_state("playing", false), Activity::Transient);
        for state in ["buffering", "loading", "opening", "initializing"] {
            assert_eq!(
                Activity::from_state(state, false),
                Activity::Transient,
                "{state}"
            );
        }
        assert_eq!(Activity::from_state("paused", false), Activity::Paused);
        assert_eq!(Activity::from_state("stopped", false), Activity::Paused);
        for state in ["ready", "ended", "empty", "error", "whatever"] {
            assert_eq!(
                Activity::from_state(state, false),
                Activity::Idle,
                "{state}"
            );
        }
    }

    #[test]
    fn a_pause_hides_at_once_and_play_shows_again() {
        let mut gate = PauseGate::new();
        assert!(!gate.shown(), "nothing seen yet: hidden");
        assert!(gate.visible(false), "the setting off always shows");
        assert!(gate.observe(Activity::Playing, 0.0));
        assert!(!gate.observe(Activity::Paused, 10.0));
        assert_eq!(gate.due_at(), None);
        assert!(gate.observe(Activity::Playing, 20.0));
    }

    #[test]
    fn a_track_switch_never_hides() {
        // Windows: playing -> ready (the new file opened) -> playing.
        let mut gate = PauseGate::new();
        gate.observe(Activity::Playing, 0.0);
        assert!(gate.observe(Activity::from_state("ready", false), 100.0));
        assert!(gate.tick(600.0));
        assert!(gate.observe(Activity::Playing, 700.0));
        assert_eq!(gate.due_at(), None);
        // Natural end: ended while the next track is checked, ready, then playing.
        assert!(gate.observe(Activity::from_state("ended", false), 1000.0));
        assert_eq!(gate.due_at(), Some(1000.0 + IDLE_HIDE_DELAY_MS));
        assert!(gate.observe(Activity::from_state("ready", false), 2500.0));
        assert_eq!(
            gate.due_at(),
            Some(1000.0 + IDLE_HIDE_DELAY_MS),
            "the idle time runs on"
        );
        assert!(gate.observe(Activity::Playing, 2900.0));
        // Android: buffering after the load, ended between tracks.
        assert!(gate.observe(Activity::Transient, 3000.0));
        assert!(gate.tick(60_000.0), "buffering holds however long it takes");
        assert!(gate.observe(Activity::Playing, 60_001.0));
    }

    #[test]
    fn a_lasting_idle_state_hides_after_the_delay() {
        let mut gate = PauseGate::new();
        gate.observe(Activity::Playing, 0.0);
        assert!(gate.observe(Activity::Idle, 1000.0));
        assert!(gate.tick(1000.0 + IDLE_HIDE_DELAY_MS - 1.0));
        assert!(!gate.tick(1000.0 + IDLE_HIDE_DELAY_MS));
        assert_eq!(gate.due_at(), None);
        // Still idle later: stays hidden; playing shows.
        assert!(!gate.observe(Activity::Idle, 9000.0));
        assert!(gate.observe(Activity::Playing, 9001.0));
    }

    #[test]
    fn buffering_in_between_restarts_the_idle_time() {
        let mut gate = PauseGate::new();
        gate.observe(Activity::Playing, 0.0);
        gate.observe(Activity::Idle, 0.0);
        gate.observe(Activity::Transient, 2000.0);
        assert!(gate.observe(Activity::Idle, 2500.0));
        assert!(gate.tick(2500.0 + IDLE_HIDE_DELAY_MS - 1.0));
    }

    #[test]
    fn a_window_that_opens_while_nothing_plays_stays_hidden() {
        for first in [Activity::Paused, Activity::Idle, Activity::Transient] {
            let mut gate = PauseGate::new();
            assert!(!gate.observe(first, 0.0), "{first:?}");
            assert_eq!(gate.due_at(), None);
            assert!(gate.observe(Activity::Playing, 5.0));
        }
    }
    #[test]
    fn pause_hide_then_play_ends_shown() {
        let mut tickets = FadeTickets::default();
        let hide = tickets.start();
        assert_eq!(root_opacity(true), 0.0);
        let show = tickets.start();
        assert!(!FadeTickets::is_latest(tickets.latest(), hide));
        assert!(FadeTickets::is_latest(tickets.latest(), show));
        assert_eq!(root_opacity(false), 1.0);
    }

    #[test]
    fn play_during_fade_out_ignores_the_late_fade_out_end() {
        let mut tickets = FadeTickets::default();
        let hide = tickets.start();
        let show = tickets.start();
        // The fade-out's completion arrives after the show started: it must not commit 0.
        assert!(!FadeTickets::is_latest(tickets.latest(), hide));
        assert!(FadeTickets::is_latest(tickets.latest(), show));
    }

    #[test]
    fn a_commit_is_needed_until_one_succeeded() {
        // Nothing committed yet (no root): commit whatever is wanted.
        assert!(commit_needed(false, None));
        assert!(commit_needed(true, None));
        // Committed as wanted: nothing to do.
        assert!(!commit_needed(true, Some(true)));
        assert!(!commit_needed(false, Some(false)));
        // Wanted changed: commit.
        assert!(commit_needed(false, Some(true)));
        assert!(commit_needed(true, Some(false)));
        // A failed show leaves it unknown, so the next update (even with the same wish) retries.
        let committed = committed_after(false, false);
        assert_eq!(committed, None);
        assert!(commit_needed(false, committed));
        let committed = committed_after(false, true);
        assert_eq!(committed, Some(false));
        assert!(!commit_needed(false, committed));
    }

    /// One window as the renderer keeps it: the gate, the logical hide flag and the committed root state, with
    /// commits that can be made to fail.
    struct Window {
        gate: PauseGate,
        hidden: bool,
        committed: Option<bool>,
        fail: bool,
        tickets: FadeTickets,
        pending_fade: Option<(u64, bool)>,
    }

    impl Window {
        fn new() -> Self {
            Self {
                gate: PauseGate::new(),
                hidden: false,
                committed: Some(false),
                fail: false,
                tickets: FadeTickets::default(),
                pending_fade: None,
            }
        }
        /// `apply_pause_hide` for a window with the setting on.
        fn apply(&mut self) {
            let hidden = !self.gate.visible(true);
            if hidden == self.hidden && !commit_needed(hidden, self.committed) {
                return;
            }
            self.hidden = hidden;
            let ticket = self.tickets.start();
            let ok = !self.fail;
            if ok {
                self.pending_fade = Some((ticket, hidden));
            }
            self.committed = committed_after(hidden, ok);
        }
        fn observe(&mut self, activity: Activity, now: f64) {
            self.gate.observe(activity, now);
            self.apply();
        }
        /// A fade's completion: whether its end may be committed (only while it is still the latest).
        fn fade_end_commits(&self, ticket: u64) -> bool {
            FadeTickets::is_latest(self.tickets.latest(), ticket)
        }
    }

    #[test]
    fn a_long_pause_then_resume_shows_and_a_resume_during_the_fade_out_wins() {
        let mut w = Window::new();
        w.observe(Activity::Playing, 0.0);
        assert!(!w.hidden);
        w.observe(Activity::Paused, 1000.0);
        assert!(w.hidden);
        let (fade_out, _) = w.pending_fade.unwrap();
        // Resume while the fade-out runs: shown, and the late fade-out end is ignored.
        w.observe(Activity::Playing, 1100.0);
        assert!(!w.hidden);
        assert!(!w.fade_end_commits(fade_out));
        let (fade_in, hidden) = w.pending_fade.unwrap();
        assert!(w.fade_end_commits(fade_in));
        assert_eq!(root_opacity(hidden), 1.0);
        // A long pause (no updates in between), then resume.
        w.observe(Activity::Paused, 2000.0);
        assert!(w.hidden);
        w.observe(Activity::Playing, 2000.0 + 30.0 * 60_000.0);
        assert!(!w.hidden);
        assert_eq!(w.committed, Some(false));
    }

    #[test]
    fn a_failed_show_is_retried_at_the_next_update() {
        let mut w = Window::new();
        w.observe(Activity::Playing, 0.0);
        w.observe(Activity::Paused, 10.0);
        w.fail = true;
        w.observe(Activity::Playing, 20.0);
        assert!(!w.hidden);
        assert_eq!(w.committed, None, "the failed show is not taken for done");
        w.fail = false;
        // The same activity again (or a periodic heal) commits it.
        w.apply();
        assert_eq!(w.committed, Some(false));
    }

    #[test]
    fn a_track_change_or_seek_while_paused_stays_hidden() {
        let mut w = Window::new();
        w.observe(Activity::Playing, 0.0);
        w.observe(Activity::Paused, 10.0);
        // Loading the next track keeps the pause: loading, ready, paused (or a seek: no state change at all).
        for (activity, at) in [
            (Activity::Transient, 20.0),
            (Activity::Idle, 30.0),
            (Activity::Paused, 40.0),
            (Activity::Idle, 50.0 + IDLE_HIDE_DELAY_MS),
        ] {
            w.observe(activity, at);
            assert!(w.hidden, "{activity:?}");
        }
        w.observe(Activity::Playing, 10_000.0);
        assert!(!w.hidden);
    }

    #[test]
    fn a_window_that_starts_while_playing_shows_at_once() {
        // The renderer reads the engine's state when it starts following it.
        let mut w = Window::new();
        w.committed = Some(false);
        w.observe(Activity::Playing, 0.0);
        assert!(!w.hidden);
        assert_eq!(w.committed, Some(false));
    }

    #[test]
    fn hidden_reattach_then_show() {
        // A root re-attached while hidden starts transparent, one attached while shown starts opaque.
        assert_eq!(root_opacity(true), 0.0);
        let mut tickets = FadeTickets::default();
        let show = tickets.start();
        assert!(FadeTickets::is_latest(tickets.latest(), show));
        assert_eq!(root_opacity(false), 1.0);
    }
}
