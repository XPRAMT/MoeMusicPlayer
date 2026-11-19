// 「預覽」 on the song details panel: reading the backend's binary preview response and the info line it shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { coverFormatLabel, coverPreviewText, formatCoverBytes, parseCoverPreviewResponse } from '../src/lib/cover-preview.js';

/** The layout `encode_cover_preview` (src-tauri/src/track_details.rs) writes: u32 LE length, JSON header, image. */
function response(header, image) {
  const json = new TextEncoder().encode(JSON.stringify(header));
  const out = new Uint8Array(4 + json.length + image.length);
  new DataView(out.buffer).setUint32(0, json.length, true);
  out.set(json, 4);
  out.set(image, 4 + json.length);
  return out.buffer;
}

const header = {
  source: { width: 3000, height: 3000, mime: 'image/png', bytes: 5 * 1048576 },
  width: 2160, height: 2160, mime: 'image/jpeg', bytes: 900 * 1024, reencode: true,
};

test('the preview response splits into the facts and the processed image bytes', () => {
  const parsed = parseCoverPreviewResponse(response(header, new Uint8Array([0xff, 0xd8, 0xff])));
  assert.deepEqual(parsed.source, header.source);
  assert.equal(parsed.width, 2160);
  assert.equal(parsed.reencode, true);
  assert.deepEqual([...parsed.image], [0xff, 0xd8, 0xff]);
});

test('a truncated preview response is an error, not a broken image', () => {
  const full = new Uint8Array(response(header, new Uint8Array([1])));
  assert.throws(() => parseCoverPreviewResponse(full.slice(0, 10).buffer));
  assert.throws(() => parseCoverPreviewResponse(new ArrayBuffer(2)));
});

test('the info line shows original and processed size, format and file size', () => {
  assert.equal(coverPreviewText(header), '原始 3000×3000 · PNG · 5.00 MB → 處理後 2160×2160 · JPG · 900 KB');
  assert.equal(
    coverPreviewText({ ...header, source: { width: 800, height: 800, mime: 'image/jpeg', bytes: 204800 }, width: 800, height: 800, bytes: 204800, reencode: false }),
    '原始 800×800 · JPEG · 200 KB → 處理後 800×800 · JPG · 200 KB（原檔寫入）',
  );
  assert.match(coverPreviewText({ ...header, mime: 'image/png' }), /處理後 2160×2160 · PNG/);
});

test('sizes and format names match the rest of the panel', () => {
  assert.equal(formatCoverBytes(1048576), '1.00 MB');
  assert.equal(formatCoverBytes(1536), '2 KB');
  assert.equal(coverFormatLabel('image/webp'), 'WEBP');
});

test('預覽 is a one-shot action: no toggle state, busy while processing, any later change clears it', async () => {
  const { readFileSync } = await import('node:fs');
  const source = readFileSync(new URL('../src/lib/TrackDetailsDialog.svelte', import.meta.url), 'utf8');
  const button = source.match(/<button[^>]*onclick=\{previewCover\}[^>]*>/)?.[0] ?? '';
  assert.ok(button, 'the 預覽 button calls previewCover');
  assert.doesNotMatch(button, /aria-pressed/);
  assert.match(button, /disabled=\{!canPreviewCover \|\| coverPreviewBusy\}/);
  // No effect re-runs the preview when the options change; changing them clears it instead.
  assert.doesNotMatch(source, /coverPreviewOn/);
  assert.match(source, /function updateCoverOptions[^}]*endCoverPreview\(\);/);
  for (const fn of ['pasteCover', 'pickCover', 'resetAll', 'load']) {
    const body = source.match(new RegExp(String.raw`function ${fn}\(\)[\s\S]*?\n  \}`))?.[0] ?? '';
    assert.match(body, /endCoverPreview\(\)/, `${fn} clears the preview`);
  }
  assert.match(source, /onDestroy\([^\n]*endCoverPreview\(\)/);
});
