import assert from 'node:assert/strict';
import test from 'node:test';

import {
  LOADING_NOTICE_DELAY_MS,
  createLoadingNotice,
  shouldShowLoadingNotice,
} from '../src/lib/loading-notice.js';

test('the delay is 500 ms from the click', () => {
  assert.equal(LOADING_NOTICE_DELAY_MS, 500);
  assert.equal(shouldShowLoadingNotice(1000, 1499), false);
  assert.equal(shouldShowLoadingNotice(1000, 1500), true);
});

test('a start that answers inside the delay never shows the notice', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  assert.equal(notice.result(1), false);
  // The timer of the finished start fires late: nothing shows.
  assert.equal(notice.expire(1), false);
  assert.equal(notice.pendingToken(), null);
});

test('a start still pending when the delay runs out shows the notice, with no auto-dismiss', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  assert.equal(notice.isVisible(), false);
  assert.equal(notice.expire(1), true);
  assert.equal(notice.isVisible(), true);
  assert.equal(notice.pendingToken(), 1);
});

test('success clears the notice at once', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.expire(1);
  assert.equal(notice.result(1), false);
});

test('failure clears the notice too (the failure notice takes over elsewhere)', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.expire(1);
  assert.equal(notice.result(1), false);
  assert.equal(notice.pendingToken(), null);
});

test('a late result of an older command changes nothing', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.expire(1);
  notice.begin(2, 700, true);
  assert.equal(notice.result(1), true);
  assert.equal(notice.pendingToken(), 2);
  assert.equal(notice.result(2), false);
});

test('a newer choice keeps a visible notice and is reduced to the single newest token', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.expire(1);
  notice.begin(2, 800, true);
  assert.equal(notice.isVisible(), true);
  assert.equal(notice.pendingToken(), 2);
  assert.equal(notice.pendingSinceMs(), 0);
  // The older start's timer must not matter; the newest is still pending.
  assert.equal(notice.expire(1), true);
  assert.equal(notice.result(2), false);
});

test('a newer choice before the notice showed restarts the delay from its own click', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.begin(2, 300, true);
  assert.equal(notice.pendingSinceMs(), 300);
  // The first start's timer runs out: it is no longer the newest, so nothing shows.
  assert.equal(notice.expire(1), false);
  assert.equal(notice.expire(2), true);
});

test('another command (not a track start) supersedes the pending start and ends the notice', () => {
  const notice = createLoadingNotice();
  notice.begin(1, 0, true);
  notice.expire(1);
  assert.equal(notice.begin(2, 900, false), false);
  assert.equal(notice.pendingToken(), null);
  assert.equal(notice.result(1), false);
});
