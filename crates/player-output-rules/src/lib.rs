//! The single retry rule for audio-output changes, shared by Windows and Android (no per-feature timers).
//!
//! An output change (device, exclusive mode, sample rate, route, ...) applies immediately. When it fails, a retry
//! happens only after an event that could change the outcome (a [`Trigger`]); there is no periodic polling. Each
//! trigger gets exactly one attempt. Automatic triggers (device notifications) are settled for [`SETTLE_MS`] and
//! spaced by [`MIN_GAP_MS`]; after [`MAX_AUTO_FAILURES`] failures in a row they stop until a user action.
//!
//! The reference implementation: `examples/generate_vectors.rs` writes `tests/fixtures/output-retry-vectors.json`
//! (`cargo run -p player-output-rules --example generate_vectors`); the Kotlin mirror `OutputRetryRules.kt` is
//! checked against the same file. Time is always passed in explicitly (milliseconds on any monotonic clock).

/// The shared rate choice (which rate a track plays at on an output that takes only some rates).
pub mod rates;

/// Advancing a position read at one instant to a later one (the snapshots of both platforms).
pub mod position;

/// The playback clock shown between position readings (page, Windows native lyrics, Android floating lyrics).
pub mod clock;

/// Minimum spacing between two attempts caused by automatic triggers.
pub const MIN_GAP_MS: u64 = 1000;
/// How long an automatic trigger waits, so a burst of device notifications settles into one attempt.
pub const SETTLE_MS: u64 = 500;
/// Automatic attempts that may fail in a row before automatic triggers stop retrying.
pub const MAX_AUTO_FAILURES: u32 = 3;

/// An event after which a failed output change may be tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Resume,
    NewTrack,
    SettingChanged,
    PermissionGranted,
    DevicesChanged,
    RouteChanged,
    DeviceFreed,
    /// An open stream is running but the device consumes frames far below the nominal rate (Windows exclusive,
    /// `player-audio-windows` `exclusive/slowdown.rs`): the stream is reopened where it is, like a pause and play.
    StreamSlowed,
}

impl Trigger {
    pub const ALL: [Trigger; 8] = [
        Trigger::Resume,
        Trigger::NewTrack,
        Trigger::SettingChanged,
        Trigger::PermissionGranted,
        Trigger::DevicesChanged,
        Trigger::RouteChanged,
        Trigger::DeviceFreed,
        Trigger::StreamSlowed,
    ];

    /// The wire name (camelCase) used in the shared vectors.
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::Resume => "resume",
            Trigger::NewTrack => "newTrack",
            Trigger::SettingChanged => "settingChanged",
            Trigger::PermissionGranted => "permissionGranted",
            Trigger::DevicesChanged => "devicesChanged",
            Trigger::RouteChanged => "routeChanged",
            Trigger::DeviceFreed => "deviceFreed",
            Trigger::StreamSlowed => "streamSlowed",
        }
    }

    pub fn parse(name: &str) -> Option<Trigger> {
        Trigger::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// User-triggered (resume, new track, setting change, permission granted) retry at once; the others are
    /// automatic and are settled and counted.
    pub fn is_user(self) -> bool {
        matches!(
            self,
            Trigger::Resume
                | Trigger::NewTrack
                | Trigger::SettingChanged
                | Trigger::PermissionGranted
        )
    }
}

/// How the last attempt failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureClass {
    /// No failure: nothing to retry.
    None,
    /// May succeed later without any change on our side (device busy, not ready yet).
    Transient,
    /// Will fail again unless the setting, the track or the target changes.
    Permanent,
}

impl FailureClass {
    pub fn as_str(self) -> &'static str {
        match self {
            FailureClass::None => "none",
            FailureClass::Transient => "transient",
            FailureClass::Permanent => "permanent",
        }
    }

    pub fn parse(name: &str) -> Option<FailureClass> {
        [
            FailureClass::None,
            FailureClass::Transient,
            FailureClass::Permanent,
        ]
        .into_iter()
        .find(|f| f.as_str() == name)
    }
}

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    RetryNow,
    /// Ask again after this many milliseconds.
    Defer {
        ms: u64,
    },
    Stop,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::RetryNow => "retryNow",
            Action::Defer { .. } => "defer",
            Action::Stop => "stop",
        }
    }

    /// `Some(ms)` for [`Action::Defer`].
    pub fn delay_ms(self) -> Option<u64> {
        match self {
            Action::Defer { ms } => Some(ms),
            _ => None,
        }
    }
}

/// Everything [`decide`] looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecideInput {
    pub trigger: Trigger,
    pub failure: FailureClass,
    /// Whether the target device / route exists now; `None` = unknown.
    pub target_present: Option<bool>,
    /// The target (device, setting value, track) differs from the one that failed.
    pub target_changed: bool,
    pub ms_since_trigger: u64,
    pub ms_since_last_attempt: Option<u64>,
    pub attempts_for_trigger: u32,
    pub auto_failures_in_row: u32,
}

/// The decision, evaluated in this order: nothing failed -> stop; this trigger already had its attempt -> stop;
/// target known to be absent -> stop (wait for the next event); a permanent failure only continues for a setting
/// change, a new track or a changed target; user triggers retry now; automatic triggers stop after
/// [`MAX_AUTO_FAILURES`] failures in a row, otherwise wait until both [`SETTLE_MS`] since the trigger and
/// [`MIN_GAP_MS`] since the last attempt have passed.
pub fn decide(input: &DecideInput) -> Action {
    if input.failure == FailureClass::None {
        return Action::Stop;
    }
    if input.attempts_for_trigger >= 1 {
        return Action::Stop;
    }
    if input.target_present == Some(false) {
        return Action::Stop;
    }
    if input.failure == FailureClass::Permanent
        && !(matches!(input.trigger, Trigger::SettingChanged | Trigger::NewTrack)
            || input.target_changed)
    {
        return Action::Stop;
    }
    if input.trigger.is_user() {
        return Action::RetryNow;
    }
    if input.auto_failures_in_row >= MAX_AUTO_FAILURES {
        return Action::Stop;
    }
    let settle = SETTLE_MS.saturating_sub(input.ms_since_trigger);
    let gap = input
        .ms_since_last_attempt
        .map_or(0, |since| MIN_GAP_MS.saturating_sub(since));
    match settle.max(gap) {
        0 => Action::RetryNow,
        ms => Action::Defer { ms },
    }
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    trigger: Trigger,
    at_ms: u64,
    failure: FailureClass,
    target_present: Option<bool>,
    target_changed: bool,
    attempts: u32,
}

/// Pure state machine around [`decide`]; the caller feeds events and the time.
///
/// - [`on_trigger`](Self::on_trigger): a trigger arrived. An automatic trigger that arrives within [`SETTLE_MS`] of
///   the pending automatic trigger (which has not been attempted yet) is merged into it (the newest failure and
///   target facts win, `target_changed` accumulates), so a burst of device notifications yields one attempt. Any
///   other trigger starts a new pending trigger with zero attempts.
/// - [`poll`](Self::poll): what to do at `now_ms` (call it again after a `Defer`).
/// - [`on_attempt`](Self::on_attempt): the attempt that `poll` allowed has finished. A user-triggered attempt resets
///   the automatic-failure counter first; success also resets it; an automatic failure increments it.
#[derive(Clone, Debug, Default)]
pub struct RetryTracker {
    pending: Option<Pending>,
    last_attempt_ms: Option<u64>,
    auto_failures_in_row: u32,
}

impl RetryTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn auto_failures_in_row(&self) -> u32 {
        self.auto_failures_in_row
    }

    pub fn on_trigger(
        &mut self,
        trigger: Trigger,
        now_ms: u64,
        failure: FailureClass,
        target_present: Option<bool>,
        target_changed: bool,
    ) {
        if let Some(p) = &mut self.pending {
            if !trigger.is_user()
                && !p.trigger.is_user()
                && p.attempts == 0
                && now_ms.saturating_sub(p.at_ms) < SETTLE_MS
            {
                p.failure = failure;
                p.target_present = target_present;
                p.target_changed |= target_changed;
                return;
            }
        }
        self.pending = Some(Pending {
            trigger,
            at_ms: now_ms,
            failure,
            target_present,
            target_changed,
            attempts: 0,
        });
    }

    pub fn poll(&self, now_ms: u64) -> Action {
        let Some(p) = &self.pending else {
            return Action::Stop;
        };
        decide(&DecideInput {
            trigger: p.trigger,
            failure: p.failure,
            target_present: p.target_present,
            target_changed: p.target_changed,
            ms_since_trigger: now_ms.saturating_sub(p.at_ms),
            ms_since_last_attempt: self.last_attempt_ms.map(|t| now_ms.saturating_sub(t)),
            attempts_for_trigger: p.attempts,
            auto_failures_in_row: self.auto_failures_in_row,
        })
    }

    pub fn on_attempt(&mut self, ok: bool, now_ms: u64) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if p.trigger.is_user() {
            self.auto_failures_in_row = 0;
        }
        if ok {
            self.auto_failures_in_row = 0;
        } else if !p.trigger.is_user() {
            self.auto_failures_in_row += 1;
        }
        p.attempts += 1;
        self.last_attempt_ms = Some(now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_of_device_notifications_is_one_attempt() {
        let mut t = RetryTracker::new();
        for at in [0, 30, 60, 100] {
            t.on_trigger(
                Trigger::DevicesChanged,
                at,
                FailureClass::Transient,
                None,
                false,
            );
        }
        assert_eq!(t.poll(100), Action::Defer { ms: 400 });
        assert_eq!(t.poll(500), Action::RetryNow);
        t.on_attempt(false, 500);
        assert_eq!(t.poll(501), Action::Stop);
    }

    #[test]
    fn a_slowed_stream_is_one_settled_attempt_per_trigger_spaced_by_the_gap() {
        let mut t = RetryTracker::new();
        t.on_trigger(
            Trigger::StreamSlowed,
            10_000,
            FailureClass::Transient,
            None,
            false,
        );
        assert_eq!(t.poll(10_000), Action::Defer { ms: SETTLE_MS });
        assert_eq!(t.poll(10_500), Action::RetryNow);
        t.on_attempt(true, 10_500);
        assert_eq!(t.poll(10_501), Action::Stop);
        // The next slowdown right after the reopen is a new trigger but waits for the minimum gap.
        t.on_trigger(
            Trigger::StreamSlowed,
            10_600,
            FailureClass::Transient,
            None,
            false,
        );
        assert_eq!(
            t.poll(10_600),
            Action::Defer {
                ms: MIN_GAP_MS - 100
            }
        );
        assert_eq!(t.poll(11_500), Action::RetryNow);
    }

    #[test]
    fn resume_after_three_auto_failures_retries_and_resets() {
        let mut t = RetryTracker::new();
        for (i, at) in [0u64, 2000, 4000].into_iter().enumerate() {
            t.on_trigger(
                Trigger::DevicesChanged,
                at,
                FailureClass::Transient,
                None,
                false,
            );
            assert_eq!(t.poll(at + 500), Action::RetryNow);
            t.on_attempt(false, at + 500);
            assert_eq!(t.auto_failures_in_row(), i as u32 + 1);
        }
        t.on_trigger(
            Trigger::DevicesChanged,
            6000,
            FailureClass::Transient,
            None,
            false,
        );
        assert_eq!(t.poll(6500), Action::Stop);
        t.on_trigger(Trigger::Resume, 7000, FailureClass::Transient, None, false);
        assert_eq!(t.poll(7000), Action::RetryNow);
        t.on_attempt(false, 7000);
        assert_eq!(t.auto_failures_in_row(), 0);
    }
}
