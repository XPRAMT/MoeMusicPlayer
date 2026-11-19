// 「預覽」 on the song details panel (ADR 0013): the cover as Save would write it under the current JPG quality /
// resize options. The backend (`track_details_cover_preview`) runs the same `player_tags` code as Save and answers
// with one binary response: a little-endian u32 length, that many bytes of JSON facts, then the processed image.
import { tr } from './i18n.js';

/**
 * @typedef {{ width: number, height: number, mime: string, bytes: number }} CoverImageFacts
 * @typedef {CoverImageFacts & { source: CoverImageFacts, reencode: boolean, image: Uint8Array<ArrayBuffer> }} CoverPreview
 */

/** @param {ArrayBuffer} buffer @returns {CoverPreview} */
export function parseCoverPreviewResponse(buffer) {
  const view = new DataView(buffer);
  if (buffer.byteLength < 4) throw new Error(tr('預覽資料不完整'));
  const length = view.getUint32(0, true);
  if (4 + length > buffer.byteLength) throw new Error(tr('預覽資料不完整'));
  const header = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 4, length)));
  return { ...header, image: new Uint8Array(buffer, 4 + length) };
}

/** File size as the details panel shows it (KB below 1 MB, MB with two decimals above). @param {number} bytes */
export function formatCoverBytes(bytes) {
  return bytes >= 1048576 ? `${(bytes / 1048576).toFixed(2)} MB` : `${Math.round(bytes / 1024)} KB`;
}

/** Format name of an image MIME type as the panel shows it (`image/jpeg` -> `JPEG`). @param {string} mime */
export function coverFormatLabel(mime) {
  return mime.replace('image/', '').toUpperCase();
}

/** The info line under the cover while the preview is shown. @param {CoverPreview} preview */
export function coverPreviewText(preview) {
  const { source } = preview;
  const values = [
    source.width, source.height, coverFormatLabel(source.mime), formatCoverBytes(source.bytes),
    preview.width, preview.height, preview.mime === 'image/png' ? 'PNG' : 'JPG', formatCoverBytes(preview.bytes),
  ];
  return preview.reencode
    ? tr('原始 {0}×{1} · {2} · {3} → 處理後 {4}×{5} · {6} · {7}', values)
    : tr('原始 {0}×{1} · {2} · {3} → 處理後 {4}×{5} · {6} · {7}（原檔寫入）', values);
}
