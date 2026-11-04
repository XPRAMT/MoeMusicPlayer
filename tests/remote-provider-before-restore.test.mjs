import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

// The track that was playing when the app closed may be a remote one. Restoring it opens the file through the remote
// provider, so the provider must be installed first; otherwise the open fails at once ("remote playback is not
// available") and the player shows 無法播放這首歌 after every start, until the user presses play.
test('the remote provider is installed before the saved session is restored', async () => {
  const lib = await readFile(new URL('../src-tauri/src/lib.rs', import.meta.url), 'utf8');
  const install = lib.indexOf('player_core::set_remote_content(Arc::new(remote_connections::RemoteFiles {');
  assert.ok(install > 0, 'the app installs the remote provider');
  assert.equal(lib.indexOf('player_core::set_remote_content(Arc::new(remote_connections::RemoteFiles {', install + 1), -1, 'installed once');
  const windowsRestore = lib.indexOf('restore_session_and_resume(database, &service, &settings);');
  assert.ok(windowsRestore > 0);
  assert.ok(install < windowsRestore, 'Windows: the provider comes before the restore of the saved session');
  const androidStart = lib.indexOf('android_playback::AndroidPlaybackService::start(');
  assert.ok(androidStart > 0);
  assert.ok(install < androidStart, 'Android: the provider comes before the playback service restores its session');
});
