import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  BROWSE_HOLD_MS,
  WHEEL_RESET_MS,
  accumulateWheelSteps,
  browseButtonIndex,
  browseButtonOpacity,
  browseCueAction,
  browseHoldAfterScroll,
  browseSeekPositionMs,
  centredRowScrollTop,
  clampScrollTop,
  findBrowseCentreRow,
  initialWheelStepState,
  shouldPlayAfterBrowseSeek,
  wheelNotches,
  wheelTargetRow,
} from '../src/lib/lyrics-browse.js';
import { buildLyricsLayout, buildTimedLyricTimeline, getLyricsOffset, timedCueScrollTop } from '../src/lib/lyrics-window.js';

const preferences = { primaryFontSizePx: 20, auxiliaryScalePercent: 90, showTranslation: false, showRomanization: false, primaryLineHeight: 1, auxiliaryLineHeight: 1 };

function layoutOf(texts) {
  const timeline = buildTimedLyricTimeline(texts.map((text, index) => ({ text, startMs: index * 1000 })));
  return buildLyricsLayout(timeline, preferences, 0);
}

test('the centre row is the row under the viewport centre, the head spacer excluded', () => {
  const layout = layoutOf(['a', 'b', 'c', 'd']);
  const row = layout.heights[0];
  const edge = 200; // head spacer = half the viewport height
  // scrollTop 0: the centre sits on the first row's top edge.
  assert.equal(findBrowseCentreRow(layout, 0, 400, edge), 0);
  assert.equal(findBrowseCentreRow(layout, row * 1.5, 400, edge), 1);
  assert.equal(findBrowseCentreRow(layout, row * 2.5, 400, edge), 2);
  // Past the end: the last row.
  assert.equal(findBrowseCentreRow(layout, row * 100, 400, edge), 3);
});

test('empty rows are skipped and an empty layout has no centre row', () => {
  const layout = layoutOf(['a', '', 'c']);
  const row = layout.heights[0];
  assert.equal(findBrowseCentreRow(layout, row * 1.5, 400, 200), 2);
  assert.equal(findBrowseCentreRow(layoutOf([]), 0, 400, 200), -1);
});

test('the play button shows on the centre row only while browsing and never on the current line', () => {
  assert.equal(browseButtonIndex({ browsing: true, centreIndex: 5, currentIndex: 2 }), 5);
  assert.equal(browseButtonIndex({ browsing: true, centreIndex: 2, currentIndex: 2 }), -1);
  assert.equal(browseButtonIndex({ browsing: false, centreIndex: 5, currentIndex: 2 }), -1);
  assert.equal(browseButtonIndex({ browsing: true, centreIndex: -1, currentIndex: 2 }), -1);
  assert.equal(browseButtonIndex({ browsing: true, centreIndex: 0, currentIndex: -1 }), 0);
});

test('a line whose seek target is at or past the end of the track gets no play button', () => {
  const base = { browsing: true, centreIndex: 5, currentIndex: 2 };
  // The reported case: the last line starts at 3:49 in a 228 250 ms track.
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 229_000, durationMs: 228_250 }), -1);
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 228_250, durationMs: 228_250 }), -1, 'exactly the end');
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 228_249, durationMs: 228_250 }), 5);
  // Unknown or zero duration: not limited.
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 229_000, durationMs: null }), 5);
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 229_000, durationMs: 0 }), 5);
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 229_000, durationMs: Number.NaN }), 5);
  assert.equal(browseButtonIndex({ ...base, seekPositionMs: 229_000 }), 5);
});

test('the play button opacity is the 次要透明度 setting', () => {
  assert.equal(browseButtonOpacity(50), 0.5);
  assert.equal(browseButtonOpacity(80), 0.8);
  assert.equal(browseButtonOpacity(100), 1);
  assert.equal(browseButtonOpacity(0), 0.01, 'clamped to the setting range');
  assert.equal(browseButtonOpacity(150), 1);
  assert.equal(browseButtonOpacity(undefined), 0.5, 'default');
  assert.equal(browseButtonOpacity(Number.NaN), 0.5);
});

test('a seek lands where the line becomes current: its start shifted by the display offset, never before it', () => {
  assert.equal(browseSeekPositionMs(161_000, 0), 161_000);
  // findActiveLyricIndex: current when position + offset >= start.
  assert.equal(browseSeekPositionMs(161_000, 500), 160_500);
  assert.equal(browseSeekPositionMs(161_000, -500), 161_500);
  assert.equal(browseSeekPositionMs(1000.4, 0), 1001, 'rounded up, so the line is already current');
  assert.equal(browseSeekPositionMs(200, 1000), 0);
  assert.equal(browseSeekPositionMs(Number.NaN, 0), 0);
});

test('the hold starts when the user is idle after a scroll and is not extended by later signals of it', () => {
  assert.equal(BROWSE_HOLD_MS, 1500);
  assert.equal(browseHoldAfterScroll(null, { userActive: true, now: 1000 }), null, 'still scrolling: no hold yet');
  assert.equal(browseHoldAfterScroll(null, { userActive: false, now: 1000 }), 2500);
  assert.equal(browseHoldAfterScroll(2500, { userActive: false, now: 1300 }), 2500, 'scrollend after the guard timer');
  assert.equal(browseHoldAfterScroll(2500, { userActive: true, now: 1300 }), null);
});

test('only the first line change after the hold returns (fake clock, the reported example)', () => {
  // A small simulation of LyricsView: scroll signals and line changes on one fake clock, no timers.
  const view = { browsing: true, holdUntil: null, returnedAt: null };
  const scroll = () => { view.holdUntil = null; };
  const scrollEnded = (now) => { view.holdUntil = browseHoldAfterScroll(view.holdUntil, { userActive: false, now }); };
  const lineChange = (now, options = {}) => {
    const action = browseCueAction({ browsing: view.browsing, cueChanged: true, userActive: false, holdUntil: view.holdUntil, now, ...options });
    if (action === 'return') { view.browsing = false; view.returnedAt = now; }
    return action;
  };
  scroll();
  scrollEnded(10_000); // scroll ends 0:10
  assert.equal(lineChange(11_000), 'keep', 'inside the hold: ignored');
  // The hold ends at 0:11.5 by itself: nothing happens (no timer, no return).
  assert.equal(view.browsing, true);
  assert.equal(lineChange(20_000), 'return', 'the next line after the hold pulls back');
  assert.equal(view.returnedAt, 20_000);
});

test('each new scroll restarts the hold', () => {
  let holdUntil = browseHoldAfterScroll(null, { userActive: false, now: 10_000 });
  holdUntil = null; // scrolled again at 0:12
  holdUntil = browseHoldAfterScroll(holdUntil, { userActive: false, now: 12_500 });
  assert.equal(browseCueAction({ browsing: true, cueChanged: true, userActive: false, holdUntil, now: 13_500 }), 'keep');
  assert.equal(browseCueAction({ browsing: true, cueChanged: true, userActive: false, holdUntil, now: 14_000 }), 'return');
});

test('line changes never return while the user scrolls or before the scroll has ended; seeks return at once', () => {
  const at = { browsing: true, cueChanged: true, now: 50_000 };
  assert.equal(browseCueAction({ ...at, userActive: true, holdUntil: 1000 }), 'keep');
  assert.equal(browseCueAction({ ...at, userActive: false, holdUntil: null }), 'keep', 'scroll not ended yet');
  assert.equal(browseCueAction({ ...at, cueChanged: false, userActive: false, holdUntil: 1000 }), 'keep');
  assert.equal(browseCueAction({ ...at, jumped: true, userActive: false, holdUntil: 60_000 }), 'return', 'a seek or track change');
  assert.equal(browseCueAction({ ...at, browsing: false, userActive: false, holdUntil: null }), 'none');
});

// Wheel steps one line per notch.

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** Viewport-centre offset (layout coordinates) at which row `index` is centred. */
function centreOf(layout, index) {
  return getLyricsOffset(layout, index) + layout.heights[index] / 2;
}

test('a notch is 120 wheelDeltaY units whatever the deltaY; without wheelDeltaY deltaY is converted', () => {
  // The user's mouse: deltaY 66.7 px (Windows lines-per-notch) but wheelDeltaY -120 → one line down.
  assert.equal(wheelNotches({ wheelDeltaY: -120, deltaY: 66.7, deltaMode: 0 }, 400), 1);
  assert.equal(wheelNotches({ wheelDeltaY: 120, deltaY: -66.7 }, 400), -1);
  assert.equal(wheelNotches({ wheelDeltaY: -40 }, 400), 1 / 3);
  // Fallbacks: pixels / 100, lines x40, pages x the viewport height.
  assert.equal(wheelNotches({ deltaY: 100, deltaMode: 0 }, 400), 1);
  assert.equal(wheelNotches({ deltaY: 5, deltaMode: 1 }, 400), 2);
  assert.equal(wheelNotches({ deltaY: -1, deltaMode: 2 }, 400), -4);
});

test('ctrl + wheel (zoom) is not handled', () => {
  assert.equal(wheelNotches({ ctrlKey: true, wheelDeltaY: -120, deltaY: 100 }, 400), 0);
  const view = readFileSync(path.join(root, 'src/lib/LyricsView.svelte'), 'utf8');
  // Both lists: ctrl returns before preventDefault, the listener is not passive.
  assert.equal(view.match(/if \(event\.ctrlKey\) return; \/\/ the zoom gesture\n\s*event\.preventDefault\(\);/g)?.length, 2);
  assert.equal(view.match(/addEventListener\('wheel', onWheel, \{ passive: false \}\)/g)?.length, 2);
});

test('one notch is one line; fractions add up to whole lines', () => {
  let state = initialWheelStepState();
  let result = accumulateWheelSteps(state, { notches: 1, now: 0 });
  assert.equal(result.steps, 1);
  state = result.state;
  const steps = [];
  for (let i = 0; i < 3; i += 1) {
    result = accumulateWheelSteps(state, { notches: 1 / 3, now: 10 + i * 10 });
    state = result.state;
    steps.push(result.steps);
  }
  assert.deepEqual(steps, [0, 0, 1]);
  result = accumulateWheelSteps(state, { notches: 2.5, now: 50 });
  assert.equal(result.steps, 2);
  assert.ok(Math.abs(result.state.remainder - 0.5) < 1e-9);
  // 0 notches change nothing.
  assert.deepEqual(accumulateWheelSteps(result.state, { notches: 0, now: 60 }), { state: result.state, steps: 0 });
});

test('the carried fraction is dropped after a pause or a change of direction', () => {
  let { state } = accumulateWheelSteps(initialWheelStepState(), { notches: 0.6, now: 0 });
  // Later than WHEEL_RESET_MS: starts again from 0.
  let result = accumulateWheelSteps(state, { notches: 0.6, now: WHEEL_RESET_MS + 1 });
  assert.equal(result.steps, 0);
  // Within it: 0.6 + 0.6 is a line.
  result = accumulateWheelSteps(result.state, { notches: 0.6, now: WHEEL_RESET_MS + 100 });
  assert.equal(result.steps, 1);
  ({ state } = accumulateWheelSteps(initialWheelStepState(), { notches: 0.6, now: 0 }));
  // Direction changed: the 0.6 down is dropped, -0.6 alone is no line.
  result = accumulateWheelSteps(state, { notches: -0.6, now: 10 });
  assert.equal(result.steps, 0);
  result = accumulateWheelSteps(result.state, { notches: -0.6, now: 20 });
  assert.equal(result.steps, -1);
});

test('the target is the next / previous row of the centred one, empty rows skipped, clamped at both ends', () => {
  const layout = layoutOf(['a', 'b', '', 'd', 'e']);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1), steps: 1 }), 3);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 3), steps: -1 }), 1);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 0), steps: 2 }), 3);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 0), steps: -1 }), 0);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 4), steps: 3 }), 4);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1), steps: 0 }), -1);
  assert.equal(wheelTargetRow(layoutOf([]), { centreOffset: 0, steps: 1 }), -1);
});

test('quick notches while the glide runs count from the previous target, not from where the list is', () => {
  const layout = layoutOf(['a', 'b', 'c', 'd', 'e', 'f']);
  // The list is still near row 1, the glide goes to row 3: the next notch goes to row 4.
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 3, steps: 1, anchorIndex: 3 }), 4);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 3, steps: -2, anchorIndex: 3 }), 1);
  // An anchor that is not a visible row is ignored.
  const withEmpty = layoutOf(['a', '', 'c']);
  assert.equal(wheelTargetRow(withEmpty, { centreOffset: centreOf(withEmpty, 0), steps: 1, anchorIndex: 1 }), 2);
});

test('not centred on a row: the first notch goes to the nearest row in its direction', () => {
  const layout = layoutOf(['a', 'b', 'c', 'd']);
  const between = (centreOf(layout, 1) + centreOf(layout, 2)) / 2;
  assert.equal(wheelTargetRow(layout, { centreOffset: between, steps: 1 }), 2);
  assert.equal(wheelTargetRow(layout, { centreOffset: between, steps: -1 }), 1);
  assert.equal(wheelTargetRow(layout, { centreOffset: between, steps: 2 }), 3);
  // Just past row 1's centre (more than the tolerance): down is row 2, up is row 1 itself.
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 3, steps: 1 }), 2);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 3, steps: -1 }), 1);
  // Within a pixel of row 1's centre it counts as centred.
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 0.5, steps: 1 }), 2);
  assert.equal(wheelTargetRow(layout, { centreOffset: centreOf(layout, 1) + 0.5, steps: -1 }), 0);
});

test('the target scroll position centres the row and stays within the scroll range', () => {
  const layout = layoutOf(['a', 'b', 'c', 'd']);
  const row = layout.heights[0];
  // Timed list: the head spacer is half the viewport, so this equals the cue scroll target.
  assert.equal(centredRowScrollTop(layout, 2, 400, 200, 1e6), timedCueScrollTop(layout, 2, 400, 400));
  // Plain list (no spacer): the first rows cannot be centred, the target is clamped at 0 and at the end.
  assert.equal(centredRowScrollTop(layout, 0, 400, 0, layout.totalHeight - 400), 0);
  assert.equal(centredRowScrollTop(layout, 3, 2 * row, 0, 2 * row), 2 * row);
  assert.equal(clampScrollTop(-5, 100), 0);
  assert.equal(clampScrollTop(150, 100), 100);
  assert.equal(clampScrollTop(50, -10), 0);
});

test('wheel glides are the user scroll: browsing, no cue pull, hold after they end', () => {
  const view = readFileSync(path.join(root, 'src/lib/LyricsView.svelte'), 'utf8');
  assert.match(view, /return pointerHeld \|\| touchHeld \|\| timedUserScrolling \|\| wheelGliding;/);
  assert.match(view, /runCueGlide\(element, retargetGlide\(running \? cueGlide : null, element\.scrollTop, top, now, LYRIC_OFFSET_GLIDE_MS\), true\);/);
  assert.match(view, /if \(endedWheel\) \{\s*noteBrowseScrollEnded\(\);/);
  assert.match(view, /browsing = true;\s*browseHoldUntil = null;/);
});

test('the play button plays after a successful seek when the track is not playing', () => {
  assert.equal(shouldPlayAfterBrowseSeek(true, false), true);
  assert.equal(shouldPlayAfterBrowseSeek(undefined, false), true);
  assert.equal(shouldPlayAfterBrowseSeek({ positionMs: 1 }, false), true); // seekPlayback resolves to a snapshot
  assert.equal(shouldPlayAfterBrowseSeek(false, false), false); // the shell's seek did not happen
  assert.equal(shouldPlayAfterBrowseSeek(true, true), false); // already playing: unchanged
  const view = readFileSync(path.join(root, 'src/lib/LyricsView.svelte'), 'utf8');
  // A seek that throws goes to catch, past the play.
  assert.match(view, /\.then\(\(result\) => \(shouldPlayAfterBrowseSeek\(result, isPlaying\) \? onPlay\(\) : undefined\)\)\s*\.catch\(\(\) => \{\}\)/);
  const app = readFileSync(path.join(root, 'src/App.svelte'), 'utf8');
  assert.match(app, /onSeek=\{commitPlaybackSeek\}\s*onPlay=\{playCurrentTrack\}/);
  const play = app.slice(app.indexOf('async function playCurrentTrack('), app.indexOf('async function controlPlayback('));
  assert.match(play, /isSendingPlaybackCommand \|\| isSeeking \|\| playback\?\.isPlaying\) return;/);
  assert.match(play, /sendPlaybackCommand\(\(\) =>\s*invokeCommand\('playback_play', \{ trackId \}\)/);
  assert.match(app.slice(app.indexOf('async function togglePlayback('), app.indexOf('async function playCurrentTrack(')), /await playCurrentTrack\(\);/);
});
