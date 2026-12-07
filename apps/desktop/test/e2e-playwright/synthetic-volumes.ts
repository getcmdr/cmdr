/**
 * Putting a volume the backend has never heard of into the frontend's store, and
 * taking it back out.
 *
 * ⚠️ `volumes-changed` REPLACES the whole list, so a publisher that emitted only
 * the fake row would take every disk off screen and strand both panes. Every
 * function here reads the REAL list first and appends.
 *
 * ⚠️ The app is shared by every spec in the shard, so a synthetic row outlives
 * the test that made it: each caller hands the list back with `refresh_volumes`
 * in its own `afterEach`, and every id used here is one no real backend can mint.
 *
 * Two specs need this (`servers.spec.ts` for a saved server, `adb.spec.ts` for a
 * phone), which is why it is a module rather than a copy in each: the reading of
 * `volumes-changed` is one thing, and two copies would drift the moment the
 * payload grows a field.
 */

import { waitBudget } from './wait-budget.js'
import type { TauriPage, BrowserPageAdapter } from '@srsholmes/tauri-playwright'
import type { LocationInfo, VolumesChanged } from '../../src/lib/ipc/bindings.js'
import { expect } from './fixtures.js'
import { emitBackendEvent } from './helpers.js'

type PageLike = TauriPage | BrowserPageAdapter

/**
 * One row of `volumes-changed`, typed as the backend's own `LocationInfo`: a field
 * the Rust row gains fails the e2e typecheck here.
 *
 * ❗ The webview's emit reaches Rust listeners too (`listen_any` hears every
 * source), so a row missing a non-`Option` field would fail a typed Rust read of the
 * event. Rust reads `volumes-changed` untyped for that reason
 * (`src-tauri/src/network/servers_relist.rs::subscribe`), and this type keeps the
 * harness honest anyway.
 */
export type SyntheticVolume = LocationInfo

/** Everything a row carries besides who it is, at its most boring. Callers spread and override. */
export const SYNTHETIC_VOLUME_DEFAULTS: Omit<LocationInfo, 'id' | 'name' | 'path' | 'category'> = {
  icon: null,
  isEjectable: false,
  fsType: null,
  supportsTrash: false,
  mountIsReadOnly: false,
  isDiskImage: false,
  sharesDiskWithOthers: false,
  isCloudMount: false,
  caseSensitive: false,
  connectionState: null,
  pinned: null,
  landingPath: null,
  deviceReadiness: null,
  usbSpeed: null,
  capabilities: null,
  favoriteTarget: null,
  rootLabel: null,
  mountAccount: null,
  aliasRoots: [],
}

/** Re-broadcasts the real volume list with `rows` appended. */
export async function publishSyntheticVolumes(tauriPage: PageLike, rows: SyntheticVolume[]): Promise<void> {
  const real = await tauriPage.evaluate<VolumesChanged>(`window.__TAURI_INTERNALS__.invoke('list_volumes')`)
  const payload: VolumesChanged = {
    ...real,
    data: [...real.data, ...rows],
    timedOut: false,
    discoveryPending: false,
  }
  await emitBackendEvent(tauriPage, 'volumes-changed', payload)
}

/**
 * Hands the list back to the backend, which re-broadcasts the real one, and
 * waits until `goneName` has actually left the switcher.
 */
export async function restoreRealVolumes(tauriPage: PageLike, goneName: string): Promise<void> {
  await tauriPage.evaluate(`window.__TAURI_INTERNALS__.invoke('refresh_volumes')`)
  await expect
    .poll(async () => !(await switcherNames(tauriPage)).includes(goneName), { timeout: waitBudget(5000) })
    .toBeTruthy()
}

const PICKER_TRIGGER = '.volume-name'
const PICKER_DROPDOWN = '[data-menu]'

/** Opens the volume switcher, or leaves it open. */
export async function openVolumePicker(tauriPage: PageLike): Promise<void> {
  if (await tauriPage.isVisible(PICKER_DROPDOWN)) return
  await tauriPage.click(PICKER_TRIGGER)
  await tauriPage.waitForSelector(PICKER_DROPDOWN, 5000)
}

/** Every label the switcher is showing right now. Opens the picker to read it. */
export async function switcherNames(tauriPage: PageLike): Promise<string[]> {
  await openVolumePicker(tauriPage)
  return tauriPage.evaluate<string[]>(`(function () {
    var out = [];
    document.querySelectorAll('[data-menu-row] .volume-label').forEach(function (el) { out.push(el.textContent || ''); });
    return out;
  })()`)
}

/** One row's own DOM, so a test can read the controls and the state classes on it. */
export async function switcherRowHtml(tauriPage: PageLike, label: string): Promise<string> {
  await openVolumePicker(tauriPage)
  return tauriPage.evaluate<string>(`(function () {
    var items = document.querySelectorAll('[data-menu-row]');
    for (var i = 0; i < items.length; i++) {
      var el = items[i].querySelector('.volume-label');
      if (el && el.textContent === ${JSON.stringify(label)}) return items[i].outerHTML;
    }
    return '';
  })()`)
}
