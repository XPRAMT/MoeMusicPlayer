<script module lang="ts">
  // OpenRGB music lighting settings (ADR 0061). Settings -> 輸出 -> RGB (connection and devices) and Settings -> 播放 -> RGB
  // (the look) are both this component, and the settings page and the quick-settings drawer each mount it: everything
  // it shows or edits lives here, once, and each mounted copy only draws it. The first mounted copy reads the settings
  // and the status and listens for status changes until the last copy is gone.
  import { isTauri } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import {
    OPENRGB_STATUS_EVENT,
    getErrorText,
    getOpenRgbSettings,
    getOpenRgbStatus,
    reconnectOpenRgb,
    setOpenRgbSettings,
  } from './ipc';
  import type { OpenRgbDeviceStatus, OpenRgbEffectSettings, OpenRgbSettings, OpenRgbStatus } from './ipc';
  import { DEFAULT_OPENRGB_SETTINGS } from './openrgb-settings.js';
  import { createNowPlayingAppearanceWriter } from './now-playing-appearance.js';
  import { tr } from './i18n.js';

  const s = $state({
    settings: structuredClone(DEFAULT_OPENRGB_SETTINGS) as unknown as OpenRgbSettings,
    status: null as OpenRgbStatus | null,
    /** The last device list the server gave (shown while not connected). */
    lastDevices: [] as OpenRgbDeviceStatus[],
    /** What is typed in the address and port fields until it is saved (null: show the saved value). */
    hostDraft: null as string | null,
    portDraft: null as string | null,
    fieldError: null as string | null,
    error: null as string | null,
  });
  let settingsRevision = 0;
  let settingsLoaded = false;
  const liveInstances = new Set<symbol>();
  let unlistenStatus: (() => void) | null = null;

  const writer = createNowPlayingAppearanceWriter<OpenRgbSettings>({
    write: setOpenRgbSettings,
    normalize: (value) => value,
    onSaved(saved) {
      s.settings = saved;
      s.error = null;
    },
    onError(error) {
      s.error = tr('無法保存 RGB 燈效設定：{0}', [getErrorText(error)]);
    },
  });

  function acceptStatus(status: OpenRgbStatus): void {
    s.status = status;
    if (status.devices.length > 0) s.lastDevices = status.devices;
  }

  async function loadSettings(): Promise<void> {
    const revision = settingsRevision;
    try {
      const stored = await getOpenRgbSettings();
      if (revision === settingsRevision) s.settings = stored;
      settingsLoaded = true;
    } catch (error) {
      s.error = tr('無法讀取 RGB 燈效設定：{0}', [getErrorText(error)]);
    }
  }

  async function refreshStatus(): Promise<void> {
    try {
      acceptStatus(await getOpenRgbStatus());
    } catch {
      // The worker is not running (the status stays empty); the settings can still be edited.
    }
  }

  function attach(instance: symbol): void {
    liveInstances.add(instance);
    if (liveInstances.size > 1 || !isTauri()) return;
    if (!settingsLoaded) void loadSettings();
    void refreshStatus();
    void listen<OpenRgbStatus>(OPENRGB_STATUS_EVENT, (event) => acceptStatus(event.payload)).then((unlisten) => {
      if (liveInstances.size === 0) unlisten();
      else unlistenStatus = unlisten;
    });
  }

  function detach(instance: symbol): void {
    liveInstances.delete(instance);
    if (liveInstances.size > 0) return;
    unlistenStatus?.();
    unlistenStatus = null;
  }

  /** Every change goes through here: shown at once, saved (and applied by the backend) by the shared writer. */
  function saveSettings(next: OpenRgbSettings, immediate: boolean): void {
    settingsRevision += 1;
    s.settings = next;
    s.error = null;
    if (!isTauri()) {
      s.error = tr('瀏覽器預覽不會保存 RGB 燈效設定。');
      return;
    }
    writer.schedule($state.snapshot(next) as OpenRgbSettings, immediate);
  }

  function saveEffect(patch: Partial<OpenRgbEffectSettings>, immediate: boolean): void {
    saveSettings({ ...s.settings, effect: { ...s.settings.effect, ...patch } }, immediate);
  }
</script>

<script lang="ts">
  import { onDestroy } from 'svelte';
  import { ensureAndroidLocalNetworkAccess } from './android-local-network-permission.js';
  import {
    OPENRGB_BRIGHTNESS_PERCENT_RANGE,
    OPENRGB_FLOOR_PERCENT_RANGE,
    OPENRGB_SENSITIVITY_PERCENT_RANGE,
    OPENRGB_SMOOTHING_PERCENT_RANGE,
    describeOpenRgbDevice,
    isOpenRgbDeviceChecked,
    parseOpenRgbHost,
    parseOpenRgbPort,
    withOpenRgbDeviceChoice,
  } from './openrgb-settings.js';

  interface Props {
    /** `connection`: Settings -> 輸出 -> RGB; `effect`: Settings -> 播放 -> RGB. */
    view: 'connection' | 'effect';
    /** The header button: show the other RGB page (the element is the pressed button). */
    onjump: (from: HTMLElement) => void;
  }

  let { view, onjump }: Props = $props();

  const instance = Symbol('openrgb-settings');
  attach(instance);
  onDestroy(() => detach(instance));

  const COLOR_CHOICES = [
    ['accent', tr('主色'), tr('整組燈都用主色，開啟自動主色時跟著封面變化')],
    ['gradient', tr('漸層'), tr('低音到高音由文字顏色漸變到主色，與播放頁特效相同')],
    ['rainbow', tr('彩虹'), tr('低音紅、高音紫，依頻率排成彩虹')],
  ] as const;
  const SLIDERS = [
    { key: 'brightnessPercent', label: tr('亮度'), hint: tr('燈光最亮時的亮度'), range: OPENRGB_BRIGHTNESS_PERCENT_RANGE },
    { key: 'sensitivityPercent', label: tr('聲音靈敏度'), hint: tr('越高，小聲也有明顯的變化'), range: OPENRGB_SENSITIVITY_PERCENT_RANGE },
    { key: 'smoothingPercent', label: tr('回落柔和度'), hint: tr('0% 立刻跟著聲音，越高回落越慢、越柔和'), range: OPENRGB_SMOOTHING_PERCENT_RANGE },
    { key: 'floorPercent', label: tr('底光'), hint: tr('安靜時保留的亮度，0% 時沒有聲音就全暗'), range: OPENRGB_FLOOR_PERCENT_RANGE },
  ] as const;

  let shownDevices = $derived(s.status?.devices.length ? s.status.devices : s.lastDevices);
  let statusText = $derived.by(() => {
    const status = s.status;
    if (!status) return null;
    if (status.state === 'disabled') return tr('未啟用');
    if (status.state === 'connecting') return tr('連線中…');
    if (status.state === 'connected') return tr('已連線 · {0} 台裝置', [status.devices.length]);
    return status.error ? tr('無法連線：{0}', [status.error]) : tr('無法連線');
  });

  function localNetworkPermissionError(): string {
    return tr('請允許 Android 的「本機網路」權限，MoeMusicPlayer 才能連線到區域網路伺服器。若已拒絕，請到 Android 設定中的應用程式權限開啟本機網路存取。');
  }

  async function setEnabled(input: HTMLInputElement): Promise<void> {
    const enabled = input.checked;
    if (enabled && !(await ensureAndroidLocalNetworkAccess())) {
      input.checked = false;
      s.error = localNetworkPermissionError();
      return;
    }
    saveSettings({ ...s.settings, enabled }, true);
  }

  async function reconnect(): Promise<void> {
    if (!(await ensureAndroidLocalNetworkAccess())) {
      s.error = localNetworkPermissionError();
      return;
    }
    try {
      await reconnectOpenRgb();
    } catch (error) {
      s.error = getErrorText(error);
    }
  }

  function commitHost(): void {
    if (s.hostDraft === null) return;
    const host = parseOpenRgbHost(s.hostDraft);
    if (host === null) {
      s.fieldError = tr('伺服器位址不可空白，也不能含空白字元。');
      return;
    }
    s.hostDraft = null;
    s.fieldError = null;
    if (host !== s.settings.host) saveSettings({ ...s.settings, host }, true);
  }

  function commitPort(): void {
    if (s.portDraft === null) return;
    const port = parseOpenRgbPort(s.portDraft);
    if (port === null) {
      s.fieldError = tr('連接埠必須是 1 到 65535 的整數。');
      return;
    }
    s.portDraft = null;
    s.fieldError = null;
    if (port !== s.settings.port) saveSettings({ ...s.settings, port }, true);
  }

  function commitOnEnter(event: KeyboardEvent, commit: () => void): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      commit();
    }
  }

  function setDeviceChecked(device: OpenRgbDeviceStatus, enabled: boolean): void {
    saveSettings({ ...s.settings, devices: withOpenRgbDeviceChoice(s.settings.devices, device, enabled) }, true);
  }
</script>

{#if view === 'connection'}
  <div class="settings-panel-header">
    <div>
      <h3>OpenRGB</h3>
      <p>{tr("播放時依頻譜控制 OpenRGB 管理的燈光；暫停或停止時漸暗，再還原裝置原本的燈效。")}</p>
    </div>
    <button class="soft-button" type="button" onclick={(event) => onjump(event.currentTarget)}>{tr("燈效設定")}</button>
  </div>
  <label class="settings-check">
    <input type="checkbox" checked={s.settings.enabled} onchange={(event) => void setEnabled(event.currentTarget)} />
    <span class="settings-check-copy">
      <strong>{tr("啟用 RGB 音樂燈效")}</strong>
      <small>{tr("需要先開啟 OpenRGB 並啟動 SDK 伺服器（OpenRGB「SDK 伺服器」分頁）")}</small>
    </span>
  </label>
  <div class="layout-choice-row">
    <label class="cover-corner-setting">
      <span class="cover-corner-setting-label"><strong>{tr("伺服器位址")}</strong></span>
      <input
        class="text-field"
        type="text"
        value={s.hostDraft ?? s.settings.host}
        autocapitalize="off"
        autocorrect="off"
        spellcheck="false"
        oninput={(event) => (s.hostDraft = event.currentTarget.value)}
        onblur={commitHost}
        onkeydown={(event) => commitOnEnter(event, commitHost)}
      />
    </label>
    <label class="cover-corner-setting">
      <span class="cover-corner-setting-label"><strong>{tr("連接埠")}</strong></span>
      <input
        class="text-field"
        type="text"
        inputmode="numeric"
        value={s.portDraft ?? String(s.settings.port)}
        oninput={(event) => (s.portDraft = event.currentTarget.value)}
        onblur={commitPort}
        onkeydown={(event) => commitOnEnter(event, commitPort)}
      />
    </label>
  </div>
  {#if s.fieldError}<p class="source-error-message" role="alert">{s.fieldError}</p>{/if}
  {#if statusText}<p class="source-muted-note" role="status">{statusText}</p>{/if}
  {#if s.status?.state === 'disconnected'}
    <div class="choice-button-row">
      <button class="soft-button" type="button" onclick={() => void reconnect()}>{tr("重新連線")}</button>
    </div>
  {/if}
  {#if s.error}<p class="source-error-message" role="alert">{s.error}</p>{/if}
  <div class="settings-panel-header">
    <div>
      <h3>{tr("裝置")}</h3>
      <p>{tr("勾選要跟著音樂變化的裝置；新發現的裝置預設勾選。")}</p>
    </div>
  </div>
  {#if shownDevices.length === 0}
    <p class="source-muted-note">{tr("還沒有讀到任何裝置；連線到 OpenRGB 後會列出它管理的裝置。")}</p>
  {:else}
    {#if s.status?.state !== 'connected'}
      <p class="source-muted-note">{tr("目前沒有連線，以下是上次讀到的裝置。")}</p>
    {/if}
    {#each shownDevices as device (`${device.name}\u0000${device.location}`)}
      <label class="settings-check">
        <input
          type="checkbox"
          checked={isOpenRgbDeviceChecked(s.settings.devices, device)}
          onchange={(event) => setDeviceChecked(device, event.currentTarget.checked)}
        />
        <span class="settings-check-copy">
          <strong>{device.name}</strong>
          <small>{describeOpenRgbDevice(device, tr)}</small>
        </span>
      </label>
    {/each}
  {/if}
  <p class="source-muted-note">{tr("若 OpenRGB Effects 外掛也在控制同一台裝置，請先在外掛停用該裝置的效果，否則燈光會互相覆蓋。")}</p>
{:else}
  <div class="settings-panel-header">
    <div>
      <h3>{tr("RGB 燈效")}</h3>
      <p>{tr("播放時讓 OpenRGB 裝置跟著頻譜變化：單顆燈依響度與低音明暗，燈條由左到右是低音到高音，矩陣（例如鍵盤）畫成柱狀頻譜。連線與要控制的裝置在「輸出 › RGB」設定。")}</p>
    </div>
    <button class="soft-button" type="button" onclick={(event) => onjump(event.currentTarget)}>{tr("連線與裝置")}</button>
  </div>
  <div class="cover-corner-setting" role="group" aria-label={tr("RGB 燈效顏色")}>
    <span class="cover-corner-setting-label"><strong>{tr("顏色")}</strong></span>
    <div class="layout-choice-row">
      {#each COLOR_CHOICES as [colorMode, label, hint] (colorMode)}
        <button
          type="button"
          aria-pressed={s.settings.effect.colorMode === colorMode}
          class:is-active={s.settings.effect.colorMode === colorMode}
          onclick={() => saveEffect({ colorMode }, true)}
        >
          <strong>{label}</strong><span>{hint}</span>
        </button>
      {/each}
    </div>
  </div>
  {#each SLIDERS as slider (slider.key)}
    <div class="lyrics-preference-range">
      <span><strong>{slider.label}</strong><output>{s.settings.effect[slider.key]}%</output></span>
      <input
        type="range"
        min={slider.range[0]}
        max={slider.range[1]}
        step="1"
        value={s.settings.effect[slider.key]}
        aria-label={slider.label}
        oninput={(event) => saveEffect({ [slider.key]: Number(event.currentTarget.value) }, false)}
        onchange={() => saveEffect({}, true)}
      />
      <p class="source-muted-note">{slider.hint}</p>
    </div>
  {/each}
  {#if s.error}<p class="source-error-message" role="alert">{s.error}</p>{/if}
{/if}
