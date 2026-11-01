import { formatAudioFormat } from './track-columns.js';

/** m:ss, as the info row always showed it. */
/** @param {number} durationMs */
export function spectrogramDuration(durationMs) {
  const ms = Number.isFinite(durationMs) && durationMs > 0 ? durationMs : 0;
  return `${Math.floor(ms / 60000)}:${String(Math.floor((ms / 1000) % 60)).padStart(2, '0')}`;
}

/**
 * The format string of a spectrogram source, exactly the Now Playing top bar's (`formatAudioFormat`: codec, kHz or MHz
 * for DSD, source bit depth, bitrate, joined by `．`). Nothing is shown when every part is unknown. `sampleRate` of the
 * data is the analysis rate and is never shown.
 * @param {{ codec?: string | null, sourceSampleRateHz?: number | null, bitDepth?: number | null, bitrateBps?: number | null }} data
 */
export function spectrogramFormatText(data) {
  const text = formatAudioFormat({
    codec: data.codec,
    sampleRateHz: data.sourceSampleRateHz,
    bitDepth: data.bitDepth,
    bitrateBps: data.bitrateBps,
  });
  return text === '—' ? '' : text;
}

/**
 * The info row's detail text: `{format} · {channels} ch · m:ss` (the format and its separator are left out when unknown).
 * @param {{ codec?: string | null, sourceSampleRateHz?: number | null, bitDepth?: number | null, bitrateBps?: number | null, channels: number, durationMs: number }} data
 */
export function spectrogramInfoText(data) {
  const rest = `${data.channels} ch · ${spectrogramDuration(data.durationMs)}`;
  const format = spectrogramFormatText(data);
  return format ? `${format} · ${rest}` : rest;
}
