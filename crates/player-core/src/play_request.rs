//! A play request (ADR 0009, ADR 0036): whether it goes on with the queue that is there or builds a new one.
//!
//! Windows and Android both decide here; neither has a rule of its own. Pressing Play (a request without a list it
//! came from: the play key, the system media Play key, playing a song again after its details were saved) for the
//! track that is current keeps the queue exactly as it is and goes on from where it is (from the paused position when
//! paused) — whatever made the queue, a list, a folder opened from the file manager or an "Open with" file. Nothing is
//! read from the library for it. A row of the queue moves the queue's cursor; a row of any other list builds the
//! queue from that list.

use crate::TrackId;

/// Where a play request came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayRequestSource {
    /// No list: Play for a track (the play key, the system media Play key, playing a track again).
    Play,
    /// A row of the current queue, at this cursor (traversal position).
    QueueEntry { cursor: usize },
    /// A row of another list (the library, an artist, an album, a playlist).
    List,
}

/// What a play request does with the queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayRequestPlan {
    /// The requested track is the current one at the current place: the queue stays as it is and the track goes on
    /// (resumes when it is loaded, is opened again when it is not).
    ContinueCurrent,
    /// The queue stays as it is; its cursor moves to this entry, which is started.
    JumpInQueue { cursor: usize },
    /// A new queue is built from the list the request came from (the whole library for `Play` of a track that is not
    /// the current one).
    BuildQueue,
}

/// Decide a play request. `current_track` is the track the player holds now (playing, paused or loaded), and
/// `queue_cursor` the cursor of the queue now; `requested` is the track asked for. A `QueueEntry` request is checked by
/// the caller first: the queue's entry at that cursor must be the requested track.
pub fn play_request_plan(
    source: PlayRequestSource,
    current_track: Option<TrackId>,
    queue_cursor: Option<usize>,
    requested: TrackId,
) -> PlayRequestPlan {
    let is_current = current_track == Some(requested);
    match source {
        PlayRequestSource::Play if is_current => PlayRequestPlan::ContinueCurrent,
        PlayRequestSource::Play => PlayRequestPlan::BuildQueue,
        PlayRequestSource::QueueEntry { cursor } if is_current && queue_cursor == Some(cursor) => {
            PlayRequestPlan::ContinueCurrent
        }
        PlayRequestSource::QueueEntry { cursor } => PlayRequestPlan::JumpInQueue { cursor },
        PlayRequestSource::List => PlayRequestPlan::BuildQueue,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_for_the_current_track_keeps_the_queue_whatever_the_cursor() {
        let current = TrackId::new();
        for cursor in [None, Some(0), Some(7)] {
            assert_eq!(
                play_request_plan(PlayRequestSource::Play, Some(current), cursor, current),
                PlayRequestPlan::ContinueCurrent
            );
        }
    }

    #[test]
    fn play_for_another_track_or_with_nothing_current_builds_a_queue() {
        let current = TrackId::new();
        let other = TrackId::new();
        assert_eq!(
            play_request_plan(PlayRequestSource::Play, Some(current), Some(0), other),
            PlayRequestPlan::BuildQueue
        );
        assert_eq!(
            play_request_plan(PlayRequestSource::Play, None, None, other),
            PlayRequestPlan::BuildQueue
        );
    }

    #[test]
    fn the_current_queue_row_continues_and_another_row_moves_the_cursor() {
        let current = TrackId::new();
        let other = TrackId::new();
        assert_eq!(
            play_request_plan(
                PlayRequestSource::QueueEntry { cursor: 3 },
                Some(current),
                Some(3),
                current
            ),
            PlayRequestPlan::ContinueCurrent
        );
        // The same track at another place of the queue (a duplicate entry) is that entry.
        assert_eq!(
            play_request_plan(
                PlayRequestSource::QueueEntry { cursor: 5 },
                Some(current),
                Some(3),
                current
            ),
            PlayRequestPlan::JumpInQueue { cursor: 5 }
        );
        assert_eq!(
            play_request_plan(
                PlayRequestSource::QueueEntry { cursor: 4 },
                Some(current),
                Some(3),
                other
            ),
            PlayRequestPlan::JumpInQueue { cursor: 4 }
        );
    }

    #[test]
    fn a_row_of_another_list_always_builds_the_queue_from_that_list() {
        let current = TrackId::new();
        assert_eq!(
            play_request_plan(PlayRequestSource::List, Some(current), Some(0), current),
            PlayRequestPlan::BuildQueue
        );
        assert_eq!(
            play_request_plan(PlayRequestSource::List, None, None, current),
            PlayRequestPlan::BuildQueue
        );
    }
}
