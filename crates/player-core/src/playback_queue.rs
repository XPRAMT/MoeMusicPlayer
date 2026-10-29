use std::time::{SystemTime, UNIX_EPOCH};

use crate::{TrackFieldFilter, TrackId, TrackListSort};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueRepeatMode {
    Off,
    One,
    All,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlaybackQueueContext {
    Library {
        query: Option<String>,
        #[serde(default)]
        field_filter: Option<TrackFieldFilter>,
        #[serde(default)]
        sort: TrackListSort,
    },
    Playlist {
        playlist_id: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlaybackQueueEntry {
    pub track_id: TrackId,
    /// Original playlist entry position, retained to identify duplicate tracks.
    pub source_position: Option<u64>,
}

/// Listening totals used to calculate a track's relative shuffle weight.
/// Missing or zero duration counts as an unplayed ratio of 0 in `play_ratio`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct QueueTrackListeningStats {
    pub played_ms: u64,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlaybackQueueSnapshot {
    pub context: PlaybackQueueContext,
    pub entries: Vec<PlaybackQueueEntry>,
    pub play_order: Vec<usize>,
    /// Traversal to restore when shuffle is disabled. It is kept separate from
    /// `play_order` so manual queue dragging while shuffled does not overwrite it.
    #[serde(default)]
    pub shuffle_restore_order: Option<Vec<usize>>,
    pub cursor: usize,
    pub shuffle: bool,
    /// Last queue-header sort indicator, retained while shuffle is active.
    #[serde(default)]
    pub queue_sort: Option<TrackListSort>,
    pub repeat: QueueRepeatMode,
    pub random_state: u64,
}

impl PlaybackQueueSnapshot {
    /// Whether both snapshots persist the same queue layout: every field but
    /// the cursor. A position-only checkpoint is valid only for the layout
    /// that was last written in full.
    pub fn same_layout(&self, other: &Self) -> bool {
        self.context == other.context
            && self.entries == other.entries
            && self.play_order == other.play_order
            && self.shuffle_restore_order == other.shuffle_restore_order
            && self.shuffle == other.shuffle
            && self.queue_sort == other.queue_sort
            && self.repeat == other.repeat
            && self.random_state == other.random_state
    }
}

/// A stable, session-local traversal over entries. `entries` retain source
/// order; `play_order` stores the active shuffled or natural traversal.
#[derive(Clone, Debug)]
pub struct PlaybackQueue {
    context: PlaybackQueueContext,
    entries: Vec<PlaybackQueueEntry>,
    play_order: Vec<usize>,
    shuffle_restore_order: Option<Vec<usize>>,
    cursor: usize,
    shuffle: bool,
    queue_sort: Option<TrackListSort>,
    repeat: QueueRepeatMode,
    random_state: u64,
    /// Shuffle + Repeat All: the next round, planned from the latest statistics
    /// while the last slot plays. Addressed by cursors `len..2*len`.
    pending_round: Option<Vec<usize>>,
    /// Shuffle + Repeat All: the round before the active one, so Previous from
    /// the first slot returns to it. Addressed by cursors `2*len..3*len`.
    previous_round: Option<Vec<usize>>,
}

impl PlaybackQueue {
    pub fn new(track_ids: Vec<TrackId>, selected_index: usize) -> Option<Self> {
        Self::with_seed(track_ids, selected_index, random_seed())
    }

    pub fn with_seed(
        track_ids: Vec<TrackId>,
        selected_index: usize,
        random_state: u64,
    ) -> Option<Self> {
        let entries = track_ids
            .into_iter()
            .map(|track_id| PlaybackQueueEntry {
                track_id,
                source_position: None,
            })
            .collect();
        Self::with_entries_and_seed(
            entries,
            PlaybackQueueContext::Library {
                query: None,
                field_filter: None,
                sort: TrackListSort::default(),
            },
            selected_index,
            random_state,
        )
    }

    pub fn with_entries(
        entries: Vec<PlaybackQueueEntry>,
        context: PlaybackQueueContext,
        selected_index: usize,
    ) -> Option<Self> {
        Self::with_entries_and_seed(entries, context, selected_index, random_seed())
    }

    fn with_entries_and_seed(
        entries: Vec<PlaybackQueueEntry>,
        context: PlaybackQueueContext,
        selected_index: usize,
        random_state: u64,
    ) -> Option<Self> {
        if entries.is_empty() || selected_index >= entries.len() {
            return None;
        }
        let length = entries.len();
        Some(Self {
            context,
            entries,
            play_order: (0..length).collect(),
            shuffle_restore_order: None,
            cursor: selected_index,
            shuffle: false,
            queue_sort: None,
            repeat: QueueRepeatMode::Off,
            random_state: random_state.max(1),
            pending_round: None,
            previous_round: None,
        })
    }

    pub fn current(&self) -> TrackId {
        self.entries[self.play_order[self.cursor]].track_id
    }

    pub fn current_entry_index(&self) -> usize {
        self.play_order[self.cursor]
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Track at a traversal cursor. `None` when the cursor is outside the queue.
    /// Cursors `len..2*len` address the planned next round and `2*len..3*len`
    /// the previous round (Shuffle + Repeat All, see `prepare_next_round`).
    pub fn track_at_cursor(&self, cursor: usize) -> Option<TrackId> {
        let length = self.play_order.len();
        let index = if cursor < length {
            *self.play_order.get(cursor)?
        } else if cursor < 2 * length {
            *self.pending_round.as_ref()?.get(cursor - length)?
        } else {
            *self
                .previous_round
                .as_ref()?
                .get(cursor.checked_sub(2 * length)?)?
        };
        self.entries.get(index).map(|entry| entry.track_id)
    }

    /// Whether Shuffle + Repeat All sits on the last slot without a planned
    /// next round; the caller then reads the latest statistics and calls
    /// `prepare_next_round`.
    pub fn needs_next_round(&self) -> bool {
        self.shuffle
            && self.repeat == QueueRepeatMode::All
            && self.play_order.len() > 1
            && self.cursor + 1 == self.play_order.len()
            && self.pending_round.is_none()
    }

    /// Plan the next Shuffle + Repeat All round with the rank-window order.
    /// Its first track differs from the current (last) track whenever the
    /// queue holds another track. The active traversal is unchanged until the
    /// wrap is committed through `set_cursor`.
    pub fn prepare_next_round(
        &mut self,
        stats_by_track: &HashMap<TrackId, QueueTrackListeningStats>,
    ) {
        if !self.needs_next_round() {
            return;
        }
        let last_track = self.current();
        let mut order =
            rank_window_order(&self.entries, None, stats_by_track, &mut self.random_state);
        if let Some(position) = order
            .iter()
            .position(|index| self.entries[*index].track_id != last_track)
        {
            order.swap(0, position);
        }
        self.pending_round = Some(order);
    }

    /// Map a natural-walk cursor onto the planned next round: positions before
    /// the current slot are reached by wrapping, so they belong to that round.
    pub fn wrapped_cursor(&self, cursor: usize) -> usize {
        if self.pending_round.is_some() && cursor < self.cursor {
            cursor + self.play_order.len()
        } else {
            cursor
        }
    }

    fn clear_rounds(&mut self) {
        self.pending_round = None;
        self.previous_round = None;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn repeat_mode(&self) -> QueueRepeatMode {
        self.repeat
    }

    pub fn queue_sort(&self) -> Option<TrackListSort> {
        self.queue_sort
    }

    pub fn can_next(&self) -> bool {
        self.cursor + 1 < self.play_order.len() || self.repeat == QueueRepeatMode::All
    }

    pub fn can_previous(&self) -> bool {
        self.cursor > 0 || self.repeat == QueueRepeatMode::All
    }

    pub fn set_repeat_mode(&mut self, repeat: QueueRepeatMode) {
        if self.repeat != repeat {
            self.clear_rounds();
        }
        self.repeat = repeat;
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle == enabled {
            return;
        }
        self.clear_rounds();
        if enabled {
            let current_source_index = self.play_order[self.cursor];
            self.shuffle_restore_order = Some(self.play_order.clone());
            self.play_order = (0..self.entries.len()).collect();
            self.shuffle_from(current_source_index);
            self.shuffle = true;
        } else {
            self.restore_pre_shuffle_order();
        }
    }

    /// Enable or disable shuffle, using the latest listening statistics when
    /// enabling it. Calling this with the current state does not reorder an
    /// existing traversal.
    pub fn set_shuffle_with_stats(
        &mut self,
        enabled: bool,
        stats_by_track: &HashMap<TrackId, QueueTrackListeningStats>,
    ) {
        if !enabled || self.shuffle == enabled {
            self.set_shuffle(enabled);
            return;
        }

        self.clear_rounds();
        let current_source_index = self.play_order[self.cursor];
        self.shuffle_restore_order = Some(self.play_order.clone());
        self.play_order = rank_window_order(
            &self.entries,
            Some(current_source_index),
            stats_by_track,
            &mut self.random_state,
        );
        self.cursor = 0;
        self.shuffle = true;
    }

    /// Move to the next queue entry. Natural completion repeats the current
    /// entry in Repeat One; manual navigation always proceeds through the queue.
    pub fn next(&mut self, manual: bool) -> Option<TrackId> {
        let (_, target_cursor) = self.preview_next(manual)?;
        self.cursor = target_cursor;
        Some(self.current())
    }

    pub fn preview_next(&self, manual: bool) -> Option<(TrackId, usize)> {
        if self.repeat == QueueRepeatMode::One && !manual {
            return Some((self.current(), self.cursor));
        }

        if self.cursor + 1 < self.play_order.len() {
            let cursor = self.cursor + 1;
            return Some((self.entries[self.play_order[cursor]].track_id, cursor));
        }

        if self.repeat == QueueRepeatMode::All {
            if let Some(round) = &self.pending_round {
                let length = self.play_order.len();
                return Some((self.entries[round[0]].track_id, length));
            }
            return Some((self.entries[self.play_order[0]].track_id, 0));
        }

        None
    }

    pub fn previous(&mut self) -> Option<TrackId> {
        let (_, target_cursor) = self.preview_previous()?;
        self.cursor = target_cursor;
        Some(self.current())
    }

    pub fn preview_previous(&self) -> Option<(TrackId, usize)> {
        if self.cursor > 0 {
            let cursor = self.cursor - 1;
            return Some((self.entries[self.play_order[cursor]].track_id, cursor));
        }
        if let Some(round) = &self.previous_round {
            let length = self.play_order.len();
            let last = length - 1;
            return Some((self.entries[round[last]].track_id, 2 * length + last));
        }
        if self.repeat == QueueRepeatMode::All {
            let cursor = self.play_order.len() - 1;
            return Some((self.entries[self.play_order[cursor]].track_id, cursor));
        }
        None
    }

    pub fn snapshot(&self) -> PlaybackQueueSnapshot {
        PlaybackQueueSnapshot {
            context: self.context.clone(),
            entries: self.entries.clone(),
            play_order: self.play_order.clone(),
            shuffle_restore_order: self.shuffle_restore_order.clone(),
            cursor: self.cursor,
            shuffle: self.shuffle,
            queue_sort: self.queue_sort,
            repeat: self.repeat,
            random_state: self.random_state,
        }
    }

    pub fn restore(snapshot: PlaybackQueueSnapshot) -> Result<Self, &'static str> {
        let length = snapshot.entries.len();
        if length == 0 || snapshot.play_order.len() != length || snapshot.cursor >= length {
            return Err("queue size or cursor is invalid");
        }
        let mut seen = vec![false; length];
        for index in &snapshot.play_order {
            let Some(slot) = seen.get_mut(*index) else {
                return Err("queue traversal index is out of range");
            };
            if *slot {
                return Err("queue traversal index is duplicated");
            }
            *slot = true;
        }
        if seen.iter().any(|value| !value) || snapshot.random_state == 0 {
            return Err("queue snapshot is incomplete");
        }
        if let Some(order) = &snapshot.shuffle_restore_order {
            if !snapshot.shuffle || !is_permutation(order, length) {
                return Err("queue shuffle restore traversal is invalid");
            }
        }
        match &snapshot.context {
            PlaybackQueueContext::Library { .. }
                if snapshot
                    .entries
                    .iter()
                    .any(|entry| entry.source_position.is_some()) =>
            {
                return Err("library queue entries cannot have playlist positions");
            }
            PlaybackQueueContext::Playlist { .. } => {
                // Entries follow the list the user clicked in (a sorted playlist page, the clicked entry put
                // first when the page no longer shows it), so positions are not ascending. Each entry is one
                // distinct playlist slot, though, so a position must not repeat.
                let mut positions = Vec::with_capacity(snapshot.entries.len());
                for entry in &snapshot.entries {
                    let Some(position) = entry.source_position else {
                        return Err("playlist queue entry has no source position");
                    };
                    positions.push(position);
                }
                positions.sort_unstable();
                if positions.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err("playlist queue positions are duplicated");
                }
            }
            _ => {}
        }
        Ok(Self {
            context: snapshot.context,
            entries: snapshot.entries,
            play_order: snapshot.play_order,
            shuffle_restore_order: snapshot.shuffle_restore_order,
            cursor: snapshot.cursor,
            shuffle: snapshot.shuffle,
            queue_sort: snapshot.queue_sort,
            repeat: snapshot.repeat,
            random_state: snapshot.random_state,
            pending_round: None,
            previous_round: None,
        })
    }

    /// Move the cursor. A cursor from `preview_next` / `wrapped_cursor` in
    /// `len..2*len` commits the planned round (the finished one becomes the
    /// previous round); one from `preview_previous` in `2*len..3*len` goes
    /// back to the previous round.
    pub fn set_cursor(&mut self, cursor: usize) -> Result<(), &'static str> {
        let length = self.play_order.len();
        if cursor < length {
            self.cursor = cursor;
            if cursor + 1 != length {
                self.pending_round = None;
            }
            return Ok(());
        }
        if cursor < 2 * length {
            let round = self
                .pending_round
                .take()
                .ok_or("queue cursor is out of range")?;
            self.previous_round = Some(std::mem::replace(&mut self.play_order, round));
            self.cursor = cursor - length;
            return Ok(());
        }
        if cursor < 3 * length {
            let round = self
                .previous_round
                .take()
                .ok_or("queue cursor is out of range")?;
            self.pending_round = Some(std::mem::replace(&mut self.play_order, round));
            self.cursor = cursor - 2 * length;
            return Ok(());
        }
        Err("queue cursor is out of range")
    }

    /// Move one item in the active traversal so it ends at `to`.
    /// Keeps the same current entry selected when the dragged slot moves.
    pub fn move_traversal(&mut self, from: usize, to: usize) -> Result<(), &'static str> {
        let length = self.play_order.len();
        if from >= length || to >= length {
            return Err("queue traversal index is out of range");
        }
        if from == to {
            return Ok(());
        }
        self.clear_rounds();
        let moved = self.play_order.remove(from);
        self.play_order.insert(to, moved);
        if self.cursor == from {
            self.cursor = to;
        } else if from < self.cursor && self.cursor <= to {
            self.cursor -= 1;
        } else if to <= self.cursor && self.cursor < from {
            self.cursor += 1;
        }
        Ok(())
    }

    /// Replace the active traversal while keeping the same queue entry selected.
    /// Entries are identified by their source indices so repeated tracks remain distinct.
    pub fn set_traversal_order(
        &mut self,
        order: Vec<usize>,
        sort: TrackListSort,
    ) -> Result<(), &'static str> {
        let length = self.play_order.len();
        if order.len() != length {
            return Err("queue traversal order has the wrong length");
        }
        let mut seen = vec![false; length];
        for index in order.iter().copied() {
            let Some(seen_index) = seen.get_mut(index) else {
                return Err("queue traversal order contains an invalid entry");
            };
            if *seen_index {
                return Err("queue traversal order contains a duplicate entry");
            }
            *seen_index = true;
        }
        let current_entry = self
            .play_order
            .get(self.cursor)
            .copied()
            .ok_or("queue cursor is invalid")?;
        self.cursor = order
            .iter()
            .position(|index| *index == current_entry)
            .ok_or("queue traversal order omitted the current entry")?;
        self.clear_rounds();
        self.play_order = order;
        self.shuffle = false;
        self.shuffle_restore_order = None;
        self.queue_sort = Some(sort);
        Ok(())
    }

    fn restore_pre_shuffle_order(&mut self) {
        let current_entry = self.play_order[self.cursor];
        let order = self
            .shuffle_restore_order
            .take()
            .unwrap_or_else(|| (0..self.entries.len()).collect());
        self.cursor = order
            .iter()
            .position(|entry| *entry == current_entry)
            .unwrap_or(0);
        self.play_order = order;
        self.shuffle = false;
    }

    fn shuffle_from(&mut self, current_source_index: usize) {
        self.play_order.swap(0, current_source_index);
        for upper in (2..self.play_order.len()).rev() {
            let swap_index = 1 + (self.next_random() as usize % upper);
            self.play_order.swap(upper, swap_index);
        }
        self.cursor = 0;
    }

    fn next_random(&mut self) -> u64 {
        // xorshift64* is sufficient for local song ordering and avoids another
        // dependency on the playback hot path.
        let mut value = self.random_state;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        self.random_state = value;
        value.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

fn is_permutation(order: &[usize], length: usize) -> bool {
    if order.len() != length {
        return false;
    }
    let mut seen = vec![false; length];
    for index in order {
        let Some(slot) = seen.get_mut(*index) else {
            return false;
        };
        if *slot {
            return false;
        }
        *slot = true;
    }
    true
}

/// Window size `k` of the rank-window shuffle: a quarter of the queue's
/// entries (the current one included), at least 1.
fn shuffle_window(queue_length: usize) -> usize {
    (queue_length / 4).max(1)
}

/// Rank-window shuffle (ADR 0005). Slots are ranked 0.. by ascending play
/// ratio, ties in random order; each slot scores `rank + U * k` with
/// `U ~ Uniform(0, 1)` and `k = shuffle_window(entries.len())`, and ascending
/// scores form the traversal. `pinned` (the current entry) stays first.
fn rank_window_order(
    entries: &[PlaybackQueueEntry],
    pinned: Option<usize>,
    stats_by_track: &HashMap<TrackId, QueueTrackListeningStats>,
    random_state: &mut u64,
) -> Vec<usize> {
    let mut random = QueueRandom(random_state);
    let mut ranked = entries
        .iter()
        .enumerate()
        .filter(|(source_index, _)| Some(*source_index) != pinned)
        .map(|(source_index, entry)| {
            let ratio = stats_by_track
                .get(&entry.track_id)
                .copied()
                .unwrap_or_default()
                .play_ratio();
            (ratio, random.next_random(), source_index)
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| left.0.total_cmp(&right.0).then(left.1.cmp(&right.1)));
    let window = shuffle_window(entries.len()) as f64;
    let mut scored = ranked
        .into_iter()
        .enumerate()
        .map(|(rank, (_, _, source_index))| {
            (rank as f64 + random.next_unit() * window, source_index)
        })
        .collect::<Vec<_>>();
    scored.sort_by(|left, right| left.0.total_cmp(&right.0).then(left.1.cmp(&right.1)));
    let mut order = Vec::with_capacity(entries.len());
    order.extend(pinned);
    order.extend(scored.into_iter().map(|(_, source_index)| source_index));
    order
}

impl QueueTrackListeningStats {
    /// Listening time relative to duration. Missing or zero duration counts as 0.
    fn play_ratio(self) -> f64 {
        match self.duration_ms.filter(|duration_ms| *duration_ms > 0) {
            Some(duration_ms) => self.played_ms as f64 / duration_ms as f64,
            None => 0.0,
        }
    }
}

struct QueueRandom<'a>(&'a mut u64);

impl QueueRandom<'_> {
    fn next_random(&mut self) -> u64 {
        let mut value = *self.0;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        *self.0 = value;
        value.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_unit(&mut self) -> f64 {
        const UNIT_RANGE: f64 = (1_u64 << 53) as f64;
        ((self.next_random() >> 11) as f64 + 1.0) / (UNIT_RANGE + 2.0)
    }
}

fn random_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(1)
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(count: usize) -> Vec<TrackId> {
        (0..count).map(|_| TrackId::new()).collect()
    }

    #[test]
    fn queue_validates_selected_index_and_keeps_source_order() {
        assert!(PlaybackQueue::new(Vec::new(), 0).is_none());
        let tracks = ids(3);
        assert!(PlaybackQueue::new(tracks.clone(), 3).is_none());
        let mut queue = PlaybackQueue::new(tracks.clone(), 1).unwrap();
        assert_eq!(queue.current(), tracks[1]);
        assert_eq!(queue.next(true), Some(tracks[2]));
        assert_eq!(queue.next(true), None);
        assert_eq!(queue.previous(), Some(tracks[1]));
        assert_eq!(queue.previous(), Some(tracks[0]));
        assert_eq!(queue.previous(), None);
    }

    #[test]
    fn repeat_modes_distinguish_natural_end_from_manual_next() {
        let tracks = ids(2);
        let mut queue = PlaybackQueue::new(tracks.clone(), 1).unwrap();
        queue.set_repeat_mode(QueueRepeatMode::One);
        assert_eq!(queue.next(false), Some(tracks[1]));
        assert_eq!(queue.next(true), None);
        queue.set_repeat_mode(QueueRepeatMode::All);
        assert_eq!(queue.next(true), Some(tracks[0]));
        assert_eq!(queue.previous(), Some(tracks[1]));
        assert_eq!(queue.previous(), Some(tracks[0]));
    }

    #[test]
    fn shuffle_visits_every_entry_and_previous_follows_the_shuffled_history() {
        let tracks = ids(12);
        let mut queue = PlaybackQueue::with_seed(tracks.clone(), 7, 12_345).unwrap();
        queue.set_shuffle(true);
        assert_eq!(queue.current(), tracks[7]);
        let mut visited = vec![queue.current()];
        while let Some(next) = queue.next(true) {
            visited.push(next);
        }
        assert_eq!(visited.len(), tracks.len());
        let unique = visited
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), tracks.len());
        for expected in visited.iter().rev().skip(1) {
            assert_eq!(queue.previous(), Some(*expected));
        }
        assert_eq!(queue.previous(), None);
    }

    #[test]
    fn move_traversal_reorders_play_order_and_keeps_current_entry() {
        let tracks = ids(4);
        let mut queue = PlaybackQueue::new(tracks.clone(), 1).unwrap();
        assert_eq!(queue.current(), tracks[1]);
        queue.move_traversal(1, 3).unwrap();
        assert_eq!(queue.snapshot().play_order, vec![0, 2, 3, 1]);
        assert_eq!(queue.cursor(), 3);
        assert_eq!(queue.current(), tracks[1]);
        queue.move_traversal(3, 0).unwrap();
        assert_eq!(queue.snapshot().play_order, vec![1, 0, 2, 3]);
        assert_eq!(queue.cursor(), 0);
        assert_eq!(queue.current(), tracks[1]);
        assert_eq!(
            queue.move_traversal(0, 4).unwrap_err(),
            "queue traversal index is out of range"
        );
    }

    #[test]
    fn manual_move_preserves_shuffle_and_disabling_restores_pre_shuffle_order() {
        let mut queue = PlaybackQueue::with_seed(ids(5), 2, 89).unwrap();
        queue.set_shuffle(true);
        assert!(queue.shuffle());
        let pre_shuffle = queue.snapshot().shuffle_restore_order.clone().unwrap();
        queue.move_traversal(0, 1).unwrap();
        assert!(queue.shuffle());
        let moved_order = queue.snapshot().play_order;
        assert_eq!(
            queue.snapshot().shuffle_restore_order.as_ref(),
            Some(&pre_shuffle)
        );
        let current_entry = queue.current_entry_index();
        queue.set_shuffle(false);
        assert!(!queue.shuffle());
        assert_eq!(queue.snapshot().play_order, pre_shuffle);
        assert_eq!(queue.current_entry_index(), current_entry);
        assert_eq!(queue.snapshot().shuffle_restore_order, None);
        queue.set_shuffle_with_stats(true, &HashMap::new());
        assert!(queue.shuffle());
        assert_ne!(queue.snapshot().play_order, moved_order);
    }

    #[test]
    fn move_traversal_shifts_cursor_when_other_items_cross_it() {
        let tracks = ids(5);
        let mut queue = PlaybackQueue::new(tracks.clone(), 2).unwrap();
        queue.move_traversal(0, 3).unwrap();
        assert_eq!(queue.snapshot().play_order, vec![1, 2, 3, 0, 4]);
        assert_eq!(queue.cursor(), 1);
        assert_eq!(queue.current(), tracks[2]);
        queue.move_traversal(4, 0).unwrap();
        assert_eq!(queue.snapshot().play_order, vec![4, 1, 2, 3, 0]);
        assert_eq!(queue.cursor(), 2);
        assert_eq!(queue.current(), tracks[2]);
    }

    #[test]
    fn set_traversal_order_changes_playback_order_and_keeps_duplicate_current_slot() {
        let duplicate = TrackId::new();
        let mut queue = PlaybackQueue::with_entries(
            vec![
                PlaybackQueueEntry {
                    track_id: duplicate,
                    source_position: Some(0),
                },
                PlaybackQueueEntry {
                    track_id: TrackId::new(),
                    source_position: Some(1),
                },
                PlaybackQueueEntry {
                    track_id: duplicate,
                    source_position: Some(2),
                },
            ],
            PlaybackQueueContext::Library {
                query: None,
                field_filter: None,
                sort: TrackListSort::default(),
            },
            2,
        )
        .unwrap();

        let sort = TrackListSort {
            field: crate::TrackSortField::Artist,
            direction: crate::TrackSortDirection::Desc,
        };
        queue.set_traversal_order(vec![1, 2, 0], sort).unwrap();
        assert_eq!(queue.snapshot().play_order, [1, 2, 0]);
        assert_eq!(queue.snapshot().cursor, 1);
        assert_eq!(queue.current_entry_index(), 2);
        assert_eq!(queue.queue_sort(), Some(sort));
        assert_eq!(queue.next(true), Some(duplicate));

        assert!(queue.set_traversal_order(vec![0, 0, 2], sort).is_err());
        assert!(queue.set_traversal_order(vec![0, 1], sort).is_err());
    }

    #[test]
    fn disabling_shuffle_restores_source_order_at_the_current_track() {
        let tracks = ids(10);
        let mut queue = PlaybackQueue::with_seed(tracks.clone(), 5, 88).unwrap();
        queue.set_shuffle(true);
        assert_eq!(queue.current(), tracks[5]);
        assert_ne!(queue.next(true), Some(tracks[6]));
        queue.previous();
        queue.set_shuffle(false);
        assert_eq!(queue.current(), tracks[5]);
        assert_eq!(queue.next(true), Some(tracks[6]));
        assert_eq!(queue.previous(), Some(tracks[5]));
    }

    #[test]
    fn shuffle_restores_sorted_order_and_keeps_sort_indicator() {
        let tracks = ids(6);
        let mut queue = PlaybackQueue::with_seed(tracks, 3, 99).unwrap();
        let sort = TrackListSort {
            field: crate::TrackSortField::Year,
            direction: crate::TrackSortDirection::Desc,
        };
        queue
            .set_traversal_order(vec![3, 1, 5, 0, 4, 2], sort)
            .unwrap();
        queue.set_shuffle(true);
        let randomized = queue.snapshot().play_order.clone();
        assert_eq!(
            queue.snapshot().shuffle_restore_order,
            Some(vec![3, 1, 5, 0, 4, 2])
        );
        queue.move_traversal(0, 4).unwrap();
        let current_entry = queue.current_entry_index();
        queue.set_shuffle(false);
        assert_eq!(queue.snapshot().play_order, [3, 1, 5, 0, 4, 2]);
        assert_eq!(queue.current_entry_index(), current_entry);
        assert_eq!(queue.queue_sort(), Some(sort));
        assert_ne!(randomized, queue.snapshot().play_order);
    }

    #[test]
    fn weighted_shuffle_is_seed_reproducible_and_favors_lower_play_ratio() {
        let tracks = ids(3);
        let stats = HashMap::from([
            (
                tracks[1],
                QueueTrackListeningStats {
                    played_ms: 0,
                    duration_ms: Some(100),
                },
            ),
            (
                tracks[2],
                QueueTrackListeningStats {
                    played_ms: 400,
                    duration_ms: Some(100),
                },
            ),
        ]);
        let mut favorable_first = 0;
        for seed in 1..=2_000 {
            let mut queue_a = PlaybackQueue::with_seed(tracks.clone(), 0, seed).unwrap();
            queue_a.set_shuffle_with_stats(true, &stats);
            let snapshot = queue_a.snapshot();

            let mut queue_b = PlaybackQueue::with_seed(tracks.clone(), 0, seed).unwrap();
            queue_b.set_shuffle_with_stats(true, &stats);
            assert_eq!(queue_b.snapshot(), snapshot);
            assert_eq!(queue_a.current(), tracks[0]);
            if queue_a.next(true) == Some(tracks[1]) {
                favorable_first += 1;
            }
        }

        let observed = favorable_first as f64 / 2_000.0;
        assert!(
            observed > 0.90,
            "lower-ratio track was first in {observed:.3} of trials"
        );
    }

    #[test]
    fn weighted_shuffle_keeps_duplicate_entries_as_distinct_slots() {
        let duplicate = TrackId::new();
        let entries = vec![
            PlaybackQueueEntry {
                track_id: TrackId::new(),
                source_position: Some(0),
            },
            PlaybackQueueEntry {
                track_id: duplicate,
                source_position: Some(1),
            },
            PlaybackQueueEntry {
                track_id: duplicate,
                source_position: Some(2),
            },
            PlaybackQueueEntry {
                track_id: TrackId::new(),
                source_position: Some(3),
            },
        ];
        let stats = HashMap::from([(
            duplicate,
            QueueTrackListeningStats {
                played_ms: 100,
                duration_ms: Some(100),
            },
        )]);
        let mut queue = PlaybackQueue::with_entries_and_seed(
            entries,
            PlaybackQueueContext::Playlist {
                playlist_id: "playlist-id".into(),
            },
            0,
            0x1234,
        )
        .unwrap();
        queue.set_shuffle_with_stats(true, &stats);
        assert_eq!(queue.play_order[0], 0);
        let mut visited = queue.play_order.clone();
        visited.sort_unstable();
        assert_eq!(visited, vec![0, 1, 2, 3]);
        assert!(queue.play_order.contains(&1));
        assert!(queue.play_order.contains(&2));
        assert_eq!(queue.entries[1].track_id, queue.entries[2].track_id);
    }

    #[test]
    fn weighted_shuffle_extreme_weights_remain_finite_and_preserve_every_slot() {
        let extreme = TrackId::new();
        let neutral = TrackId::new();
        let entries = (0..128)
            .map(|position| PlaybackQueueEntry {
                track_id: if position % 3 == 0 { extreme } else { neutral },
                source_position: Some(position),
            })
            .collect::<Vec<_>>();
        let stats = HashMap::from([
            (
                extreme,
                QueueTrackListeningStats {
                    played_ms: u64::MAX,
                    duration_ms: Some(1),
                },
            ),
            (
                neutral,
                QueueTrackListeningStats {
                    played_ms: 0,
                    duration_ms: Some(1),
                },
            ),
        ]);
        let extreme_ratio = stats[&extreme].play_ratio();
        assert!(extreme_ratio.is_finite() && extreme_ratio > 0.0);

        for seed in 1..=64 {
            let mut queue = PlaybackQueue::with_entries_and_seed(
                entries.clone(),
                PlaybackQueueContext::Playlist {
                    playlist_id: "extreme-ratios".into(),
                },
                37,
                seed,
            )
            .unwrap();
            queue.set_shuffle_with_stats(true, &stats);
            assert_eq!(queue.play_order[0], 37);
            let mut visited = queue.play_order.clone();
            visited.sort_unstable();
            assert_eq!(visited, (0..entries.len()).collect::<Vec<_>>());
        }
    }

    #[test]
    fn queue_random_unit_values_are_strictly_between_zero_and_one() {
        let mut state = 0x5eed;
        let mut random = QueueRandom(&mut state);
        for _ in 0..10_000 {
            let unit = random.next_unit();
            assert!(unit > 0.0 && unit < 1.0, "unit sample was {unit}");
        }
    }

    #[test]
    fn missing_or_zero_duration_counts_as_unplayed_ratio() {
        let ratio = |played_ms, duration_ms| {
            QueueTrackListeningStats {
                played_ms,
                duration_ms,
            }
            .play_ratio()
        };
        assert_eq!(ratio(50_000, None), 0.0);
        assert_eq!(ratio(50_000, Some(0)), 0.0);
        assert_eq!(ratio(400, Some(100)), 4.0);
    }

    #[test]
    fn shuffle_window_is_a_quarter_of_the_queue_and_at_least_one() {
        assert_eq!(shuffle_window(1), 1);
        assert_eq!(shuffle_window(3), 1);
        assert_eq!(shuffle_window(4), 1);
        assert_eq!(shuffle_window(7), 1);
        assert_eq!(shuffle_window(8), 2);
        assert_eq!(shuffle_window(200), 50);
        assert_eq!(shuffle_window(201), 50);
    }

    fn ratio_stats(
        tracks: &[TrackId],
        plays: impl Fn(usize) -> u64,
    ) -> HashMap<TrackId, QueueTrackListeningStats> {
        tracks
            .iter()
            .enumerate()
            .map(|(index, track_id)| {
                (
                    *track_id,
                    QueueTrackListeningStats {
                        played_ms: plays(index) * 1_000,
                        duration_ms: Some(1_000),
                    },
                )
            })
            .collect()
    }

    /// Mean traversal position (0 = right after the pinned track, 1 = last)
    /// of the tracks selected by `group`, over `trials` seeds.
    fn mean_position(
        tracks: &[TrackId],
        stats: &HashMap<TrackId, QueueTrackListeningStats>,
        group: impl Fn(usize) -> bool,
        trials: u64,
    ) -> f64 {
        let span = (tracks.len() - 2) as f64;
        let mut total = 0.0;
        let mut count = 0.0;
        for seed in 1..=trials {
            let mut queue = PlaybackQueue::with_seed(tracks.to_vec(), 0, seed * 7_919).unwrap();
            queue.set_shuffle_with_stats(true, stats);
            assert_eq!(queue.play_order[0], 0, "current entry stays first");
            for (position, index) in queue.play_order.iter().enumerate().skip(1) {
                if group(*index) {
                    total += (position - 1) as f64 / span;
                    count += 1.0;
                }
            }
        }
        total / count
    }

    #[test]
    fn rank_window_shuffle_puts_less_played_tracks_earlier() {
        let tracks = ids(201);
        let plays = |index: usize| [0, 1, 5, 30][index % 4];
        let stats = ratio_stats(&tracks, plays);
        let means = [0, 1, 5, 30].map(|target| {
            mean_position(
                &tracks,
                &stats,
                |index| index != 0 && plays(index) == target,
                300,
            )
        });
        assert!(
            means[0] < means[1] && means[1] < means[2] && means[2] < means[3],
            "{means:?}"
        );
        assert!(means[0] < 0.25 && means[3] > 0.75, "{means:?}");
    }

    #[test]
    fn rank_window_shuffle_separates_ten_and_eleven_plays() {
        let tracks = ids(201);
        let plays = |index: usize| if index % 2 == 0 { 10 } else { 11 };
        let stats = ratio_stats(&tracks, plays);
        let ten = mean_position(
            &tracks,
            &stats,
            |index| index != 0 && plays(index) == 10,
            300,
        );
        let eleven = mean_position(&tracks, &stats, |index| plays(index) == 11, 300);
        assert!(
            eleven - ten > 0.3,
            "10 plays {ten:.3}, 11 plays {eleven:.3}"
        );
    }

    #[test]
    fn rank_window_shuffle_orders_equal_ratios_randomly() {
        let tracks = ids(9);
        let stats = ratio_stats(&tracks, |_| 2);
        let mut first_after_current = std::collections::HashSet::new();
        let mut orders = std::collections::HashSet::new();
        for seed in 1..=200 {
            let mut queue = PlaybackQueue::with_seed(tracks.clone(), 4, seed).unwrap();
            queue.set_shuffle_with_stats(true, &stats);
            assert_eq!(queue.play_order[0], 4);
            first_after_current.insert(queue.play_order[1]);
            orders.insert(queue.play_order.clone());
        }
        assert_eq!(first_after_current.len(), 8, "every tied track can follow");
        assert!(orders.len() > 150, "{} distinct orders", orders.len());
    }

    #[test]
    fn repeat_all_shuffle_replans_each_round_and_previous_returns_to_the_last_round() {
        let tracks = ids(8);
        let mut queue = PlaybackQueue::with_seed(tracks.clone(), 3, 0xabc).unwrap();
        queue.set_repeat_mode(QueueRepeatMode::All);
        queue.set_shuffle_with_stats(true, &HashMap::new());
        let first_round = queue.play_order.clone();
        for _ in 0..7 {
            let (_, cursor) = queue.preview_next(true).unwrap();
            queue.set_cursor(cursor).unwrap();
        }
        assert!(queue.needs_next_round());
        // The round just heard is now the most played; it moves back.
        let heard = ratio_stats(&tracks, |_| 1);
        let mut stats = heard.clone();
        stats.insert(
            tracks[first_round[7]],
            QueueTrackListeningStats {
                played_ms: 0,
                duration_ms: Some(1_000),
            },
        );
        queue.prepare_next_round(&stats);
        assert!(!queue.needs_next_round());
        let last = queue.current();
        let (next_track, wrap_cursor) = queue.preview_next(true).unwrap();
        assert_ne!(
            next_track, last,
            "a new round never repeats the last track first"
        );
        assert_eq!(queue.track_at_cursor(wrap_cursor), Some(next_track));
        assert_eq!(
            queue.play_order, first_round,
            "display order is unchanged before the wrap"
        );
        queue.set_cursor(wrap_cursor).unwrap();
        assert_eq!(queue.cursor(), 0);
        assert_eq!(queue.current(), next_track);
        let mut visited = queue.play_order.clone();
        visited.sort_unstable();
        assert_eq!(visited, (0..8).collect::<Vec<_>>());

        let (previous, back_cursor) = queue.preview_previous().unwrap();
        assert_eq!(previous, last);
        queue.set_cursor(back_cursor).unwrap();
        assert_eq!(queue.play_order, first_round);
        assert_eq!(queue.cursor(), 7);
        let (forward, forward_cursor) = queue.preview_next(true).unwrap();
        assert_eq!(
            forward, next_track,
            "going forward again reuses the planned round"
        );
        queue.set_cursor(forward_cursor).unwrap();
        assert_eq!(queue.current(), next_track);
    }

    #[test]
    fn next_round_avoids_the_last_track_and_walk_cursors_wrap_into_it() {
        for seed in 1..=200 {
            let tracks = ids(2);
            let mut queue = PlaybackQueue::with_seed(tracks.clone(), 0, seed).unwrap();
            queue.set_repeat_mode(QueueRepeatMode::All);
            queue.set_shuffle_with_stats(true, &HashMap::new());
            queue.set_cursor(1).unwrap();
            let last = queue.current();
            queue.prepare_next_round(&HashMap::new());
            assert_eq!(queue.wrapped_cursor(0), 2);
            assert_eq!(queue.wrapped_cursor(1), 1);
            assert_ne!(queue.track_at_cursor(2), Some(last));
            queue.set_cursor(queue.wrapped_cursor(0)).unwrap();
            assert_ne!(queue.current(), last);
        }
        let mut single = PlaybackQueue::with_seed(ids(1), 0, 9).unwrap();
        single.set_repeat_mode(QueueRepeatMode::All);
        single.set_shuffle(true);
        assert!(!single.needs_next_round());
    }

    #[test]
    fn rounds_are_not_planned_without_repeat_all_and_clear_on_mode_change() {
        let tracks = ids(4);
        let mut queue = PlaybackQueue::with_seed(tracks, 0, 5).unwrap();
        queue.set_shuffle_with_stats(true, &HashMap::new());
        queue.set_cursor(3).unwrap();
        assert!(!queue.needs_next_round());
        queue.set_repeat_mode(QueueRepeatMode::All);
        queue.prepare_next_round(&HashMap::new());
        assert_eq!(queue.preview_next(true).unwrap().1, 4);
        queue.set_repeat_mode(QueueRepeatMode::Off);
        assert_eq!(queue.track_at_cursor(4), None);
        assert_eq!(queue.preview_next(true), None);
    }

    #[test]
    fn one_hundred_thousand_entry_queue_stores_only_compact_ids_and_indices() {
        let tracks = ids(100_000);
        let stats = tracks
            .iter()
            .copied()
            .enumerate()
            .map(|(index, track_id)| {
                (
                    track_id,
                    QueueTrackListeningStats {
                        played_ms: if index % 2 == 0 { u64::MAX } else { 0 },
                        duration_ms: Some(if index % 2 == 0 { 1 } else { 300_000 }),
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let mut queue = PlaybackQueue::new(tracks, 50_000).unwrap();
        let storage_bytes = queue.entries.capacity() * std::mem::size_of::<PlaybackQueueEntry>()
            + queue.play_order.capacity() * std::mem::size_of::<usize>();
        assert_eq!(queue.len(), 100_000);
        assert!(storage_bytes <= 4 * 1024 * 1024, "{storage_bytes} bytes");
        let started = std::time::Instant::now();
        queue.set_shuffle_with_stats(true, &stats);
        let elapsed = started.elapsed();
        eprintln!("100,000-entry weighted shuffle: {elapsed:?}");
        assert!(elapsed < std::time::Duration::from_secs(5));
        assert_eq!(queue.play_order.first(), Some(&50_000));
        let mut visited = queue.play_order.clone();
        visited.sort_unstable();
        assert_eq!(visited, (0..100_000).collect::<Vec<_>>());
        let shuffled_bytes = queue.entries.capacity() * std::mem::size_of::<PlaybackQueueEntry>()
            + queue.play_order.capacity() * std::mem::size_of::<usize>();
        assert_eq!(shuffled_bytes, storage_bytes);
    }

    #[test]
    fn snapshot_restores_duplicate_playlist_entries_and_exact_shuffle_cursor() {
        let duplicate = TrackId::new();
        let entries = vec![
            PlaybackQueueEntry {
                track_id: TrackId::new(),
                source_position: Some(0),
            },
            PlaybackQueueEntry {
                track_id: duplicate,
                source_position: Some(1),
            },
            PlaybackQueueEntry {
                track_id: duplicate,
                source_position: Some(2),
            },
            PlaybackQueueEntry {
                track_id: TrackId::new(),
                source_position: Some(3),
            },
        ];
        let context = PlaybackQueueContext::Playlist {
            playlist_id: "playlist-id".into(),
        };
        let mut queue = PlaybackQueue::with_entries_and_seed(entries, context, 1, 0x1234).unwrap();
        queue.set_shuffle(true);
        queue.next(true);
        let before = queue.snapshot();
        let restored = PlaybackQueue::restore(before.clone()).unwrap();
        assert_eq!(restored.snapshot(), before);
        assert_eq!(restored.entries[1].track_id, restored.entries[2].track_id);
        assert_ne!(
            restored.entries[1].source_position,
            restored.entries[2].source_position
        );
        assert_eq!(
            restored.current(),
            before.entries[before.play_order[before.cursor]].track_id
        );
    }

    #[test]
    fn restore_rejects_out_of_range_cursor_and_invalid_traversal() {
        let queue = PlaybackQueue::new(ids(3), 0).unwrap();
        let mut snapshot = queue.snapshot();
        snapshot.cursor = 3;
        assert!(PlaybackQueue::restore(snapshot).is_err());

        let mut snapshot = queue.snapshot();
        snapshot.play_order[1] = 0;
        assert!(PlaybackQueue::restore(snapshot).is_err());
    }

    #[test]
    fn one_hundred_thousand_entry_snapshot_restores_exact_order() {
        let mut queue = PlaybackQueue::new(ids(100_000), 51_234).unwrap();
        queue.set_shuffle(true);
        for _ in 0..321 {
            queue.next(true);
        }
        let snapshot = queue.snapshot();
        let restored = PlaybackQueue::restore(snapshot.clone()).unwrap();
        assert_eq!(restored.snapshot(), snapshot);
    }

    fn playlist_queue(positions: &[u64]) -> PlaybackQueue {
        let entries = positions
            .iter()
            .map(|position| PlaybackQueueEntry {
                track_id: TrackId::new(),
                source_position: Some(*position),
            })
            .collect();
        PlaybackQueue::with_entries(
            entries,
            PlaybackQueueContext::Playlist {
                playlist_id: "playlist-id".into(),
            },
            0,
        )
        .unwrap()
    }

    /// A playlist page sorted by a column lists the entries in that order, so their playlist positions are not
    /// ascending; saving the session used to fail with "playlist queue positions are not strictly increasing".
    #[test]
    fn restore_accepts_a_sorted_playlist_queue_whose_positions_are_not_ascending() {
        let queue = playlist_queue(&[2, 0, 3, 1]);
        let snapshot = queue.snapshot();
        let restored = PlaybackQueue::restore(snapshot.clone()).unwrap();
        assert_eq!(restored.snapshot(), snapshot);
    }

    /// The clicked entry is put first when the list no longer shows it, whatever its position is.
    #[test]
    fn restore_accepts_a_clicked_entry_placed_first_with_a_larger_position() {
        let queue = playlist_queue(&[9, 0, 1, 2]);
        assert!(PlaybackQueue::restore(queue.snapshot()).is_ok());
    }

    #[test]
    fn restore_rejects_duplicate_playlist_positions() {
        let queue = playlist_queue(&[0, 1, 1, 2]);
        assert_eq!(
            PlaybackQueue::restore(queue.snapshot()).err(),
            Some("playlist queue positions are duplicated")
        );
    }
}
