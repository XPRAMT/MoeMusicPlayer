import type { Readable } from 'svelte/store';

export type TrackTextOverflowMode = 'middle' | 'end' | 'marquee';

export const TRACK_TEXT_OVERFLOW_CONTEXT = 'moemusicplayer:track-text-overflow-mode';
export type TrackTextOverflowStore = Readable<TrackTextOverflowMode>;

/** Unknown or missing values fall back to the default `marquee` (same as the Rust default). */
export function normalizeTrackTextOverflowMode(value: unknown): TrackTextOverflowMode {
  return value === 'middle' || value === 'end' ? value : 'marquee';
}
