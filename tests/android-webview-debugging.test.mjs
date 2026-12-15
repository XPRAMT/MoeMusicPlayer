import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const script = read('scripts/build-android-release.ps1');
const gradle = read('src-tauri/gen/android/app/build.gradle.kts');
const activity = read('src-tauri/gen/android/app/src/main/java/com/moemusicplayer/app/MainActivity.kt');

test('the build script turns WebView debugging on for -Fast and -Debuggable and forces it off otherwise', () => {
  const lines = script.split('\n').filter((line) => line.includes("$overrides['MOE_ANDROID_WEBVIEW_DEBUGGING']"));
  assert.deepEqual(lines, ["$overrides['MOE_ANDROID_WEBVIEW_DEBUGGING'] = if ($Fast -or $Debuggable) { '1' } else { '0' }"]);
  // Set after the -Debuggable branch replaces $overrides, so every variant carries the value.
  assert.ok(script.indexOf(lines[0]) > script.indexOf('if ($Debuggable) { $overrides = [ordered]@{} }'));
  // Applied to the Gradle environment and restored afterwards like the other overrides.
  assert.match(script, /foreach \(\$name in \$overrides\.Keys\) \{ \$saved\[\$name\]/);
});

test('Gradle defaults WebView debugging to off unless the environment says exactly "1"', () => {
  assert.match(gradle, /providers\.environmentVariable\("MOE_ANDROID_WEBVIEW_DEBUGGING"\)\.orNull == "1"/);
  assert.match(gradle, /buildConfigField\("boolean", "WEBVIEW_DEBUGGING", webViewDebugging\.toString\(\)\)/);
  assert.match(gradle, /buildConfig = true/);
});

test('MainActivity is the only place that enables WebView debugging, gated by the build flag', () => {
  assert.match(activity, /if \(BuildConfig\.WEBVIEW_DEBUGGING\) WebView\.setWebContentsDebuggingEnabled\(true\)/);
  assert.equal(activity.match(/setWebContentsDebuggingEnabled/g).length, 1);
  assert.doesNotMatch(gradle, /setWebContentsDebuggingEnabled/);
});
