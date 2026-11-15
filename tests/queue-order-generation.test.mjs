import './helpers/untr-fs.mjs';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  PLAYBACK_QUEUE_CHANGED_EVENT,
  PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT,
  QUEUE_CHANGED_ERROR_MARKER,
  decideQueueOrderReset,
  readOrderGeneration,
} from '../src/lib/queue-order-generation.js';
import { classifyStartError } from '../src/lib/start-failure-notice.js';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

test('the same generation never resets; a different one resets once and is remembered', () => {
  assert.deepEqual(decideQueueOrderReset(3, 3), { known: 3, reset: false });
  assert.deepEqual(decideQueueOrderReset(3, 4), { known: 4, reset: true });
  assert.deepEqual(decideQueueOrderReset(4, 4), { known: 4, reset: false });
  // The queue was cleared (generation 0): also a different order.
  assert.deepEqual(decideQueueOrderReset(4, 0), { known: 0, reset: true });
});

test('the first generation seen is only a baseline', () => {
  assert.deepEqual(decideQueueOrderReset(null, 7), { known: 7, reset: false });
});

test('a missing or malformed generation (an older backend) never resets', () => {
  for (const value of [undefined, null, -1, 1.5, NaN, '3', Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(readOrderGeneration(value), null);
    assert.deepEqual(decideQueueOrderReset(5, value), { known: 5, reset: false });
    assert.deepEqual(decideQueueOrderReset(null, value), { known: null, reset: false });
  }
});

test('event, snapshot and page reports share one remembered generation', () => {
  let known = null;
  const report = (value) => {
    const decision = decideQueueOrderReset(known, value);
    known = decision.known;
    return decision.reset;
  };
  assert.equal(report(1), false); // first snapshot
  assert.equal(report(2), true); // event
  assert.equal(report(2), false); // the snapshot that follows the event
  assert.equal(report(2), false); // a page of the new order
  assert.equal(report(3), true); // a missed event: the next snapshot finds it
});

test('a rejected start for an entry of an old order is classified, never swallowed', () => {
  assert.equal(classifyStartError('播放佇列項目已變更，請重新整理。'), 'queue-changed');
  assert.equal(QUEUE_CHANGED_ERROR_MARKER, '播放佇列項目已變更');
  // One shared check makes the message for both platforms (`plan_play_request`), and both call it.
  assert.ok(read('../src-tauri/src/lib.rs').includes(`"${QUEUE_CHANGED_ERROR_MARKER}，請重新整理。"`));
  for (const file of ['../src-tauri/src/lib.rs', '../src-tauri/src/android_playback.rs']) {
    assert.match(read(file), /plan_play_request\(/, file);
  }
});

test('App listens to the event, checks the snapshot field and tells the user when a start is rejected', () => {
  const app = read('../src/App.svelte');
  assert.match(app, /listen<PlaybackQueueChangedPayload>\(PLAYBACK_QUEUE_CHANGED_EVENT/);
  assert.equal(PLAYBACK_QUEUE_CHANGED_EVENT, 'playback-queue-changed');
  assert.match(app, /observeQueueOrderGeneration\(resolved\.queueOrderGeneration\)/);
  assert.match(app, /onOrderGeneration=\{observeQueueOrderGeneration\}/);
  assert.match(app, /kind === 'queue-changed'/);
  assert.ok(app.includes('播放佇列已更新，請再選一次。'));
  // Only a mounted queue page resets, and resets coalesce into one per frame.
  assert.match(app, /decision\.reset && activeView === 'queue'/);
  assert.match(app, /requestAnimationFrame\(\(\) => \{\s*queueResetFrame = 0;/);
  const list = read('../src/lib/PlaybackQueueList.svelte');
  assert.match(list, /onOrderGeneration\?\.\(page\.orderGeneration\)/);
});

test('the new notice text is in every language catalog', () => {
  const key = '播放佇列已更新，請再選一次。';
  for (const lang of ['zh-CN', 'ja', 'en']) {
    const catalog = JSON.parse(read(`../src/lib/i18n/${lang}.json`));
    assert.ok(catalog[key], lang);
  }
});

test('Android raises the same announcement as a window event that reaches the same handler, with no platform check', () => {
  const app = read('../src/App.svelte');
  assert.equal(PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT, 'moe:playback-queue-changed');
  assert.match(
    app,
    /window\.addEventListener\(PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT, handleWindowEvent\)/,
  );
  assert.match(
    app,
    /window\.removeEventListener\(PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT, handleWindowEvent\)/,
  );
  assert.match(
    app,
    /handleWindowEvent = [^]*?observeQueueOrderGeneration\(\(event as CustomEvent<PlaybackQueueChangedPayload>\)\.detail\?\.orderGeneration\)/,
  );
  // Both transports are registered unconditionally.
  const effect = app.slice(app.indexOf('listen<PlaybackQueueChangedPayload>'), app.indexOf('PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT, handleWindowEvent)'));
  assert.ok(!/platform|isAndroid/i.test(effect));
  // The activity raises it through the bridge the playback service feeds; the script is the one the Kotlin test pins.
  const activity = read('../src-tauri/gen/android/app/src/main/java/com/moemusicplayer/app/MainActivity.kt');
  assert.match(activity, /QueueOrderBridge\.setListener\(queueOrderListener\)/);
  assert.match(activity, /QueueOrderBridge\.clearListener\(queueOrderListener\)/);
  const bridge = read('../plugins/tauri-plugin-media-index/android/src/main/java/com/moemusicplayer/mediaindex/QueueOrderBridge.kt');
  assert.ok(bridge.includes(`'${PLAYBACK_QUEUE_CHANGED_WINDOW_EVENT}'`));
  const service = read('../plugins/tauri-plugin-media-index/android/src/main/java/com/moemusicplayer/mediaindex/PlaybackService.kt');
  assert.match(service, /"queue_order_changed" -> \{[^]*?QueueOrderBridge\.publish/);
});
