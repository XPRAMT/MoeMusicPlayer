//! One guard for the output changes that reopen the loaded track (ADR 0026).
//!
//! A new device, the exclusive/shared switch, DSEE HX, the channel map, the DSD rate or a change of the system default
//! all end in the backend opening the current track again at the current position, on the audio worker. For a remote
//! track whose server is unreachable that open can sit on the network until the reader gives up, and pause, volume and
//! the next track wait behind it. So before such a reopen the backend asks [`must_hold`]: a track that is local, or whole
//! in the disk cache, reopens as ever; an uncached track whose server is known to be unreachable (the provider's own
//! backoff record, `RemoteContent::is_unreachable`: a cheap question that never connects) is NOT reopened. The old
//! output stays as it is, the change is skipped and the reason is shown ([`HOLD_TEXT`]). It is applied by the next
//! trigger of the shared retry rule (a new track, a resume, a setting change, a device notification); there is no timer
//! and nothing that notices the server coming back.
//!
//! Deliberate non-goal: a server that is reachable but slow still opens synchronously on the worker. Warming the cache
//! off the worker first would fix that too; it is left out of this guard on purpose.
//!
//! Not guarded, because no old output is left to keep: the rebuild after a lost stream (`supervise_output`, which drops
//! the backend first, then `restore_track`) opens the track as it always did.

use std::path::Path;
use std::sync::Arc;

/// Why an output change is waiting. Shown next to the output status (the device message, the exclusive fallback reason).
pub(crate) const HOLD_TEXT: &str = "伺服器無法連線，輸出變更等伺服器恢復後再套用";

/// Whether reopening `path` is held back, as a backend asks it (replaceable in tests).
pub(crate) type HoldProbe = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// The probe the real backends use: the installed remote provider.
pub(crate) fn default_probe() -> HoldProbe {
    Arc::new(must_hold)
}

/// The decision: only a remote track that is not whole in the disk cache and whose server is known unreachable is held.
pub(crate) fn hold_reopen(is_remote: bool, available_offline: bool, unreachable: bool) -> bool {
    is_remote && !available_offline && unreachable
}

/// [`hold_reopen`] for the track at `path`, asked of the installed provider (no provider: the open fails on its own).
pub(crate) fn must_hold(path: &Path) -> bool {
    must_hold_with(path, player_core::remote_content().as_deref())
}

pub(crate) fn must_hold_with(
    path: &Path,
    content: Option<&dyn player_core::RemoteContent>,
) -> bool {
    if !crate::remote_input::is_remote(path) {
        return false;
    }
    let (Some(content), Some(text)) = (content, path.to_str()) else {
        return false;
    };
    let Some(player_core::MediaLocator::Remote {
        source_id,
        path: relative,
    }) = player_core::parse_remote_locator_uri(text)
    else {
        return false;
    };
    // The cache question first: a song that plays from the disk cache never needs its server.
    let offline = content.available_offline(source_id, &relative);
    hold_reopen(true, offline, !offline && content.is_unreachable(source_id))
}

/// A change of the output that was asked for and not applied, and what it was asked under. Held until a trigger: another
/// device-notification generation, or a different choice (`wanted`). Looking again never asks the server.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HeldRebuild {
    generation: u64,
    wanted: (bool, Option<String>),
}

impl HeldRebuild {
    /// The choice (exclusive mode on, chosen device) the held rebuild was asked under.
    pub(crate) fn asked_under(&self) -> (bool, Option<String>) {
        self.wanted.clone()
    }

    /// Whether the rebuild asked for now must wait. `held` remembers a decision to wait: it stays until the device
    /// generation or `wanted` (exclusive mode, chosen device) differs, then the track is judged again.
    pub(crate) fn wait(
        held: &mut Option<HeldRebuild>,
        probe: &HoldProbe,
        track: Option<&Path>,
        generation: u64,
        wanted: (bool, Option<String>),
    ) -> bool {
        let now = HeldRebuild { generation, wanted };
        if held.as_ref() == Some(&now) {
            return true;
        }
        *held = None;
        if track.is_some_and(|path| probe(path)) {
            *held = Some(now);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider whose cache and link state are set by the test.
    struct Fake {
        cached: bool,
        unreachable: bool,
        asked_reachable: std::sync::atomic::AtomicUsize,
    }

    impl Fake {
        fn new(cached: bool, unreachable: bool) -> Self {
            Self {
                cached,
                unreachable,
                asked_reachable: Default::default(),
            }
        }
    }

    impl player_core::RemoteContent for Fake {
        fn open(
            &self,
            _: player_core::SourceId,
            _: &str,
        ) -> std::io::Result<player_core::RemoteFileHandle> {
            panic!("the guard must not open anything");
        }

        fn available_offline(&self, _: player_core::SourceId, _: &str) -> bool {
            self.cached
        }

        fn is_unreachable(&self, _: player_core::SourceId) -> bool {
            self.asked_reachable
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.unreachable
        }
    }

    fn remote() -> std::path::PathBuf {
        std::path::PathBuf::from(player_core::remote_locator_uri(
            player_core::SourceId::new(),
            "Music/a.flac",
        ))
    }

    #[test]
    fn only_an_uncached_track_of_an_unreachable_server_is_held() {
        // (remote, whole in the cache, server unreachable) -> held
        assert!(!hold_reopen(false, false, true), "a local file");
        assert!(!hold_reopen(true, true, true), "wholly cached");
        assert!(!hold_reopen(true, false, false), "uncached, reachable");
        assert!(hold_reopen(true, false, true), "uncached, unreachable");
    }

    #[test]
    fn the_decision_reads_the_provider_and_the_path() {
        let local = Path::new(r"C:\Music\a.flac");
        let down = Fake::new(false, true);
        assert!(!must_hold_with(local, Some(&down)), "local: reopen as ever");
        assert_eq!(
            down.asked_reachable
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a local file asks nobody"
        );
        assert!(must_hold_with(&remote(), Some(&down)));
        assert!(!must_hold_with(&remote(), Some(&Fake::new(true, true))));
        assert!(!must_hold_with(&remote(), Some(&Fake::new(false, false))));
        // No provider installed: nothing to ask, the open reports its own failure.
        assert!(!must_hold_with(&remote(), None));
        // A cached track does not even ask whether the link is down.
        let cached = Fake::new(true, true);
        assert!(!must_hold_with(&remote(), Some(&cached)));
        assert_eq!(
            cached
                .asked_reachable
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    #[test]
    fn a_held_rebuild_waits_for_a_trigger_and_never_asks_again_before_it() {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let probe: HoldProbe = {
            let (asked, down) = (Arc::clone(&asked), Arc::clone(&down));
            Arc::new(move |_| {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                down.load(std::sync::atomic::Ordering::SeqCst)
            })
        };
        let track = remote();
        let wanted = (false, None::<String>);
        let mut held = None;
        assert!(HeldRebuild::wait(
            &mut held,
            &probe,
            Some(&track),
            1,
            wanted.clone()
        ));
        // The server is back, but nothing triggered: still waiting, and the provider was not asked again.
        down.store(false, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..3 {
            assert!(HeldRebuild::wait(
                &mut held,
                &probe,
                Some(&track),
                1,
                wanted.clone()
            ));
        }
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        // A device notification is a trigger: judged again, and now it goes ahead.
        assert!(!HeldRebuild::wait(
            &mut held,
            &probe,
            Some(&track),
            2,
            wanted.clone()
        ));
        assert!(held.is_none());
        // A different choice (exclusive mode switched) is a trigger too.
        down.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(HeldRebuild::wait(
            &mut held,
            &probe,
            Some(&track),
            2,
            wanted
        ));
        assert!(HeldRebuild::wait(
            &mut held,
            &probe,
            Some(&track),
            2,
            (true, None)
        ));
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 4);
        // No track: nothing to hold.
        let mut none = None;
        assert!(!HeldRebuild::wait(&mut none, &probe, None, 9, (true, None)));
    }
}
