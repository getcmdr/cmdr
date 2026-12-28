/**
 * Image indexing with indexing ON, for the i18n screenshot-capture driver (`i18n-capture.spec.ts`):
 * the Settings panel's states (scope, chosen folders, the importance slider's buckets and preview
 * lines, progress and reclaim lines, the semantic-search model card) and the pane-side badges
 * (`fileExplorer.imageIndex.*`).
 *
 * Every count comes from a stubbed IPC answer (`i18n-capture-ipc-stub.ts`): no fixture tree holds an
 * indexed photo library, and the model card's states would otherwise need a real model download.
 * The download itself is stubbed to refuse, which is also how the "didn't download" note shows.
 * Everything the frontend does with the answers is the real code.
 *
 * Two network drives come from a stubbed `list_volumes` (the Settings window lists volumes as it
 * opens), the first opted in so its switches and status line show. The progress summary comes from
 * a synthetic enrichment event on the local disk, ended again after its shot.
 *
 * Not reachable here, so the coupler's representative rules cover them
 * (`scripts/representative-screenshots.ts`): the native confirm dialogs (and the deleting, freed,
 * and could-not-delete states behind them), the drag-only delta hint, and the download spinner.
 *
 * Like every main-pass step it leaves the shared app as it found it: stubs cleared, the settings it
 * wrote back at their defaults, and the panes back on the fixture tree.
 */

import { expect } from './fixtures.js'
import { waitBudget } from './wait-budget.js'
import {
  closeScopedWindow,
  emitBackendEvent,
  ensureAppReady,
  getFixtureRoot,
  openSettingsWindowViaProd,
} from './helpers.js'
import { initMcpClient, mcpCall } from '../e2e-shared/mcp-client.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'
import {
  type SurfaceEntry,
  captureCall,
  captureSurface,
  focusWindow,
  hideSettingsFlash,
} from './i18n-capture-helpers.js'
import { type StubbedAnswer, stubIpcAnswer } from './i18n-capture-ipc-stub.js'

type Report = Record<string, SurfaceEntry>

const SECTION = '[data-section-id="indexing-image-indexing"]'
const IMAGE_INDEXING_PATH = ['Indexing', 'Image indexing']
const DRIVE_INDEXING_PATH = ['Indexing', 'Drive indexing']

/** The settings this step writes, with the defaults it puts back (`definitions/indexing.ts`). */
const SETTING_DEFAULTS: Record<string, unknown> = {
  'mediaIndex.enabled': false,
  'mediaIndex.scope': 'chosen',
  'mediaIndex.importanceThreshold': 0,
  'mediaIndex.alwaysIndexFolders': [],
  'mediaIndex.semanticSearch.enabled': true,
  'mediaIndex.networkVolumes': [],
}

/** Two network drives for the per-drive rows: the first opted into image indexing, the second not. */
const NETWORK_DRIVES = [
  { id: 'i18n-capture-testnas-photos', name: 'Testnas photos', path: '/Volumes/testnas-photos' },
  { id: 'i18n-capture-testnas-archive', name: 'Testnas archive', path: '/Volumes/testnas-archive' },
]

/** The local disk's id (`ROOT_VOLUME_ID`), named in the enrichment event behind the progress summary. */
const ROOT_VOLUME = 'root'

/** A model the size of the real one, so the "~X MB" copy reads true to life. */
const MODEL_BYTES = 352_000_000

function clipStatus(over: { supported?: boolean; installed?: boolean; configured?: boolean }): StubbedAnswer {
  return { ok: { supported: true, installed: false, configured: true, downloadBytes: MODEL_BYTES, ...over } }
}

/** A `MediaIndexVolumeState` for the local disk; each surface overrides what its line reads. */
function volumeState(over: Record<string, unknown>): StubbedAnswer {
  return {
    ok: {
      enabled: true,
      indexing: false,
      enrichedCount: 0,
      qualifyingCount: null,
      networkOptIn: false,
      alwaysIndexed: false,
      paused: false,
      waitingForImportance: false,
      coveredQualifyingCount: null,
      keptCount: null,
      onlineOnlyCount: null,
      ...over,
    },
  }
}

/** Nothing worth reclaiming, so a surface that isn't about reclaiming doesn't show the offer. */
const NO_RECLAIM: StubbedAnswer = {
  ok: { totalStored: 0, coveredStored: 0, doomedCount: 0, estimatedBytes: 0, pending: false },
}

/** One state of the panel: the settings it needs, the answers its commands give, and what proves it rendered. */
interface PanelState {
  label: string
  /** Written before the panel mounts; semantic search defaults to on for every state. */
  settings: Record<string, unknown>
  stubs: Record<string, StubbedAnswer>
  /** Selectors that must all be present before the shot; the last is re-checked in the photographed frame. */
  ready: string[]
  /** Optional interaction after the panel is up (the refused download). */
  act?: (settings: TauriPage) => Promise<void>
  /** Whether a pass runs on the local disk, so the top card shows its progress summary. */
  enriching?: boolean
}

function panelStates(chosenFolders: string[]): PanelState[] {
  const [wholeFolder, partFolder] = chosenFolders
  return [
    {
      // The fresh state: the narrow scope with no folders yet, the model not downloaded, and
      // leftovers from a broader past setting offered for reclaiming.
      label: 'settings-image-indexing-on',
      settings: { 'mediaIndex.scope': 'chosen', 'mediaIndex.alwaysIndexFolders': [] },
      stubs: {
        media_index_clip_model_status: clipStatus({}),
        media_index_reclaim_preview: {
          ok: {
            totalStored: 4_200,
            coveredStored: 1_800,
            doomedCount: 2_400,
            estimatedBytes: 96_000_000,
            pending: false,
          },
        },
        // The opted-in network drive's line: paused while it's disconnected.
        media_index_volume_state: volumeState({ paused: true, enrichedCount: 600, qualifyingCount: 2_000 }),
      },
      enriching: true,
      ready: [
        `${SECTION} .mi-folders-empty`,
        `${SECTION} .clip-model button`,
        `${SECTION} .mi-progress-rows`,
        `${SECTION} .net-status`,
        `${SECTION} .mi-reclaim`,
      ],
    },
    {
      // Two chosen folders, one fully indexed and one partway, and the model ready.
      label: 'settings-image-indexing-chosen-folders',
      settings: { 'mediaIndex.scope': 'chosen', 'mediaIndex.alwaysIndexFolders': chosenFolders },
      stubs: {
        media_index_clip_model_status: clipStatus({ installed: true }),
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_folder_coverage: {
          ok: [
            { path: wholeFolder, eligible: 1_240, accounted: 1_240, onlineOnly: null },
            { path: partFolder, eligible: 3_800, accounted: 2_150, onlineOnly: null },
          ],
        },
        // The network drive's index can't count its photos yet, so its line gives a plain count.
        media_index_volume_state: volumeState({ enrichedCount: 2_340 }),
      },
      ready: [
        `${SECTION} .cm-ready`,
        `${SECTION} .net-status`,
        `${SECTION} .mi-folders-row:nth-child(2) .mi-folders-coverage`,
      ],
    },
    {
      // The automatic scope mid-pass: a preview still counting up, and the covered-folders progress.
      // The model is downloaded but semantic search is off.
      label: 'settings-image-indexing-importance',
      settings: {
        'mediaIndex.scope': 'importance',
        'mediaIndex.importanceThreshold': 0.6,
        'mediaIndex.semanticSearch.enabled': false,
      },
      stubs: {
        media_index_clip_model_status: clipStatus({ installed: true }),
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_covered_count: { ok: { folders: 312, images: 18_450, pending: true } },
        media_index_volume_state: volumeState({
          indexing: true,
          enrichedCount: 9_200,
          qualifyingCount: 40_000,
          coveredQualifyingCount: 18_450,
          keptCount: 0,
          onlineOnlyCount: null,
        }),
      },
      ready: [
        `${SECTION} .mi-preview-pending`,
        `${SECTION} [data-clip-note="offButInstalled"]`,
        `${SECTION} .mi-progress`,
      ],
    },
    {
      // Nothing scores this high, the covered folders are done, and a few rows from a broader past
      // setting stay searchable (too few to offer reclaiming). This Mac can't run the model.
      label: 'settings-image-indexing-importance-done',
      settings: { 'mediaIndex.scope': 'importance', 'mediaIndex.importanceThreshold': 0.4 },
      stubs: {
        media_index_clip_model_status: clipStatus({ supported: false }),
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_covered_count: { ok: { folders: 0, images: 0, pending: false } },
        // `qualifyingCount: 0` gives the network drive its "nothing indexed yet" line; the slider's
        // lines read the covered count.
        media_index_volume_state: volumeState({
          enrichedCount: 5_150,
          qualifyingCount: 0,
          coveredQualifyingCount: 5_000,
          keptCount: 150,
          onlineOnlyCount: null,
        }),
      },
      ready: [
        `${SECTION} [data-preview-state="none"]`,
        `${SECTION} [data-clip-note="notSupported"]`,
        `${SECTION} .mi-kept`,
      ],
    },
    {
      // Importance hasn't scored the drive yet, so the whole-drive count shows. The model isn't out yet.
      label: 'settings-image-indexing-importance-waiting',
      settings: { 'mediaIndex.scope': 'importance', 'mediaIndex.importanceThreshold': 0.2 },
      stubs: {
        media_index_clip_model_status: clipStatus({ configured: false }),
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_covered_count: { err: 'Scripted: importance not scored' },
        media_index_volume_state: volumeState({
          indexing: true,
          enrichedCount: 1_200,
          qualifyingCount: 40_000,
          waitingForImportance: true,
        }),
      },
      ready: [
        `${SECTION} [data-preview-state="waitingForImportance"]`,
        `${SECTION} [data-clip-note="comingSoon"]`,
        `${SECTION} .mi-progress`,
      ],
    },
    {
      // The drive scan is still running, and a model download didn't go through.
      label: 'settings-image-indexing-importance-scanning',
      settings: { 'mediaIndex.scope': 'importance', 'mediaIndex.importanceThreshold': 0 },
      stubs: {
        media_index_clip_model_status: clipStatus({}),
        media_index_download_clip_model: { err: 'Scripted: download refused' },
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_covered_count: { ok: { folders: 0, images: 0, pending: true } },
        media_index_volume_state: volumeState({ indexing: true }),
      },
      ready: [
        `${SECTION} [data-preview-state="waitingForDriveIndex"]`,
        `${SECTION} .net-status`,
        `${SECTION} [data-clip-note="failed"]`,
      ],
      act: async (settings) => {
        await settings.waitForSelector(`${SECTION} .clip-model button`, waitBudget(5000))
        await settings.evaluate(`document.querySelector('${SECTION} .clip-model button').click()`)
      },
    },
    {
      // Still counting how much the setting covers, with the whole drive already indexed.
      label: 'settings-image-indexing-importance-counting',
      settings: { 'mediaIndex.scope': 'importance', 'mediaIndex.importanceThreshold': 0.8 },
      stubs: {
        media_index_clip_model_status: clipStatus({ installed: true }),
        media_index_reclaim_preview: NO_RECLAIM,
        media_index_covered_count: { ok: { folders: 0, images: 0, pending: true } },
        media_index_volume_state: volumeState({ enrichedCount: 40_000, qualifyingCount: 40_000 }),
      },
      ready: [`${SECTION} [data-preview-state="counting"]`, `${SECTION} .mi-progress`],
    },
  ]
}

/** The real volume list plus the two network drives, each cloned from a real row so its shape stays whole. */
async function volumesWithNetworkDrives(main: TauriPage): Promise<unknown> {
  const listed = await main.evaluate<{ data: Record<string, unknown>[] }>(
    `window.__TAURI_INTERNALS__.invoke('list_volumes')`,
  )
  const template = listed.data[0]
  const drives = NETWORK_DRIVES.map((drive) => ({ ...template, ...drive, category: 'network', isEjectable: true }))
  return { ...listed, data: [...listed.data, ...drives] }
}

/** A pass running on the local disk, which the progress summary shows. */
async function startEnriching(page: TauriPage): Promise<void> {
  await emitBackendEvent(page, 'media-enrich-progress', {
    volumeId: ROOT_VOLUME,
    done: 1_830,
    total: 5_200,
    bytesDone: 2_100_000_000,
    bytesTotal: 6_000_000_000,
  })
}

/** Ends the synthetic pass, so no window keeps showing it. */
async function stopEnriching(page: TauriPage): Promise<void> {
  await emitBackendEvent(page, 'media-enrich-terminal', { volumeId: ROOT_VOLUME, reason: { kind: 'cancelled' } })
}

async function setSettings(values: Record<string, unknown>): Promise<void> {
  for (const [id, value] of Object.entries(values)) await mcpCall('set_setting', { id, value })
}

/** Stubs each command, returning one function that clears them all. */
async function stubAll(page: TauriPage, stubs: Record<string, StubbedAnswer>): Promise<() => Promise<void>> {
  const restores: (() => Promise<void>)[] = []
  for (const [command, answer] of Object.entries(stubs)) restores.push(await stubIpcAnswer(page, command, answer))
  return async () => {
    for (const restore of restores) await restore()
  }
}

async function navigateSettings(settings: TauriPage, path: string[], ready: string): Promise<void> {
  await settings.evaluate(`window.__TAURI_INTERNALS__.invoke('plugin:event|emit_to', {
    target: { kind: 'WebviewWindow', label: 'settings' },
    event: 'navigate-to-section',
    payload: ${JSON.stringify({ section: path })}
  })`)
  await settings.waitForSelector(ready, waitBudget(5000))
}

/**
 * The Settings panel's states. Each one lands on Drive indexing first and comes back, so the panel
 * mounts afresh and every component reads its stubbed answer on mount.
 */
export async function captureImageIndexSettings(main: TauriPage, report: Report, failed: string[]): Promise<void> {
  await ensureAppReady(main)
  await initMcpClient(main)
  const root = getFixtureRoot()
  const states = panelStates([`${root}/left`, `${root}/left/sub-dir`])
  let settings: TauriPage | undefined
  let clearStubs: (() => Promise<void>) | undefined
  let clearVolumes: (() => Promise<void>) | undefined
  try {
    await setSettings({ 'mediaIndex.enabled': true, 'mediaIndex.networkVolumes': [NETWORK_DRIVES[0].id] })
    // The window lists volumes as it opens, so the drives go in before it does.
    clearVolumes = await stubIpcAnswer(main, 'list_volumes', { ok: await volumesWithNetworkDrives(main) })
    settings = await openSettingsWindowViaProd(main)
    const window = settings
    await window.waitForSelector('.settings-window', 5000)
    await focusWindow(window, 'settings')
    await window.waitForSelector('.settings-window .section-item', 10000)
    await hideSettingsFlash(window)
    await captureCall(window, 'reset')
    await captureCall<boolean>(window, 'enable')
    for (const state of states) {
      await captureSurface(state.label, report, failed, async () => {
        await navigateSettings(window, DRIVE_INDEXING_PATH, '[data-section-id="indexing-drive-indexing"]')
        // Before the panel mounts, so what it resolves only once (the scope's radio labels) records here too.
        await captureCall(window, 'setSurface', state.label)
        await clearStubs?.()
        clearStubs = await stubAll(window, state.stubs)
        // Semantic search on unless the state says otherwise, so one state's "off" doesn't leak into the next.
        await setSettings({ 'mediaIndex.semanticSearch.enabled': true, ...state.settings })
        if (state.enriching) await startEnriching(window)
        await navigateSettings(window, IMAGE_INDEXING_PATH, `${SECTION} .mi-scope`)
        await state.act?.(window)
        for (const selector of state.ready) await window.waitForSelector(selector, waitBudget(8000))
        return {
          page: window,
          focusLabel: 'settings',
          readySelector: state.ready.at(-1),
          fitSelector: '.settings-content-wrapper',
        }
      })
      if (state.enriching) await stopEnriching(window)
    }
    await captureCall(window, 'disable').catch(() => {})
  } finally {
    await clearStubs?.()
    await stopEnriching(main).catch(() => {})
    if (settings) await closeScopedWindow(main, settings, 'settings').catch(() => {})
    await clearVolumes?.()
    await setSettings(SETTING_DEFAULTS)
  }
}

// ── The pane ────────────────────────────────────────────────────────────────

/** A volume id no real drive has, for the enrichment events that make the pane re-read its drive state. */
const SYNTHETIC_VOLUME = 'i18n-capture-synthetic-volume'

/** One file per badge state, in the fixture's `bulk/` folder. */
const FILE_STATES: [string, string][] = [
  ['large-1.dat', 'indexed'],
  ['large-2.dat', 'pending'],
  ['large-3.dat', 'indexing'],
  ['medium-01.dat', 'stale'],
  ['medium-02.dat', 'failed'],
  ['medium-03.dat', 'excluded'],
]

/** The left pane's drive status button, and its open menu's image search line. */
const STATUS_BUTTON = '.file-pane button[data-drive-status]'
const IMAGES_LINE = '[data-menu-row="fact:images"]'

/**
 * Opens the left pane's drive status menu on the stubbed image-index state. The pane caches each
 * drive's state and re-reads it on any enrichment change, so an enrichment that starts and ends on a
 * synthetic volume makes it pick up the stubbed one.
 */
async function openDriveStatus(main: TauriPage, before: string): Promise<string> {
  await emitBackendEvent(main, 'media-enrich-progress', {
    volumeId: SYNTHETIC_VOLUME,
    done: 1,
    total: 2,
    bytesDone: 1,
    bytesTotal: 2,
  })
  await emitBackendEvent(main, 'media-enrich-terminal', {
    volumeId: SYNTHETIC_VOLUME,
    reason: { kind: 'cancelled' },
  })
  const line = () => main.evaluate<string>(`document.querySelector('${IMAGES_LINE}')?.textContent ?? ''`)
  if ((await line()) === '') await main.evaluate(`document.querySelector('${STATUS_BUTTON}')?.click()`)
  // Whatever the language, the line reads differently for each answer.
  await expect.poll(async () => ['', before].includes(await line()), { timeout: waitBudget(5000) }).toBe(false)
  return line()
}

/**
 * The pane with image indexing on: one file per badge state, and the drive status menu with its
 * image search line in each of its three states. The badge words are tooltips and screen-reader names, so the pictures
 * show where they appear.
 */
export async function captureImageIndexPane(main: TauriPage, report: Report, failed: string[]): Promise<void> {
  await ensureAppReady(main)
  await initMcpClient(main)
  const bulk = `${getFixtureRoot()}/left/bulk`
  // The listing may name the folder through `/tmp` or its real `/private/tmp`, so answer for both.
  const statuses = FILE_STATES.flatMap(([name, state]) => [
    { path: `${bulk}/${name}`, state },
    { path: `/private${bulk}/${name}`, state },
  ])
  const restores: (() => Promise<void>)[] = []
  const restubDrive = async (answer: StubbedAnswer): Promise<void> => {
    restores.push(await stubIpcAnswer(main, 'media_index_volume_state', answer))
  }
  try {
    restores.push(await stubIpcAnswer(main, 'media_index_file_status', { ok: statuses }))
    restores.push(await stubIpcAnswer(main, 'media_index_folder_coverage', { ok: [] }))
    await restubDrive(volumeState({ indexing: true, enrichedCount: 1_830, qualifyingCount: 5_200 }))
    await setSettings({ 'mediaIndex.enabled': true, 'mediaIndex.showFileStatusIcons': true })
    await emitBackendEvent(main, 'mcp-nav-to-path', { pane: 'left', path: bulk })
    await expect
      .poll(
        () =>
          main.evaluate<number>(
            `document.querySelectorAll('.file-pane')[0]?.querySelectorAll('.image-index-badge').length ?? 0`,
          ),
        { timeout: waitBudget(8000) },
      )
      .toBeGreaterThanOrEqual(FILE_STATES.length)

    const drives: { label: string; answer: StubbedAnswer }[] = [
      {
        label: 'pane-image-index-badges',
        answer: volumeState({ indexing: true, enrichedCount: 1_830, qualifyingCount: 5_200 }),
      },
      {
        label: 'pane-image-index-drive-done',
        answer: volumeState({ enrichedCount: 5_200, qualifyingCount: 5_200 }),
      },
      {
        label: 'pane-image-index-drive-off',
        answer: volumeState({ enabled: false, qualifyingCount: 5_200 }),
      },
    ]
    let line = ''
    for (const drive of drives) {
      await captureSurface(drive.label, report, failed, async () => {
        await restubDrive(drive.answer)
        line = await openDriveStatus(main, line)
        await captureCall(main, 'reset')
        await captureCall<boolean>(main, 'enable')
        return { page: main, readySelector: IMAGES_LINE }
      })
      await captureCall(main, 'disable').catch(() => {})
    }
  } finally {
    for (const restore of restores.reverse()) await restore()
    await setSettings({ 'mediaIndex.enabled': false })
    await ensureAppReady(main)
  }
}
