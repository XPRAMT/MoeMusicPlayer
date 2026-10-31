import { mount } from 'svelte';
import App from './App.svelte';
import SpectrogramView from './lib/SpectrogramView.svelte';
import './app.css';
import { installPointerFocusRelease } from './lib/pointer-focus.js';

// One rule for the whole app: pointer presses do not leave keyboard focus on controls (AGENTS.md).
installPointerFocusRelease(document);

// The desktop spectrogram opens as a separate window (ADR 0013) that loads this same
// bundle with `?view=spectrogram&track=<id>` (or `&files=<JSON paths>` from `--spectrum <file> [<file>]`).
const params = new URLSearchParams(window.location.search);
const target = document.getElementById('app')!;

function parseFiles(value: string | null): string[] {
  try {
    const parsed: unknown = JSON.parse(value ?? '[]');
    return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === 'string') : [];
  } catch {
    return [];
  }
}

const view = params.get('view');
const app =
  view === 'spectrogram'
    ? mount(SpectrogramView, { target, props: { trackId: params.get('track') ?? '', files: parseFiles(params.get('files')) } })
    : mount(App, { target });

export default app;
