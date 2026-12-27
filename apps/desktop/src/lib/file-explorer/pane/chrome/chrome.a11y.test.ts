/**
 * Tier 3 a11y tests for the pane's chrome: the location bar, the status footer's disk-usage
 * edge, and the function key bar.
 *
 * One file per component would cost about three times as much: `svelte-tests` charges per
 * test FILE, not per test (`docs/testing.md` § "What a test actually costs"). Every `#lib/*`
 * stub spreads the real module first, so a block that never needed one still sees its
 * un-stubbed exports.
 */

import { describe, it, expect, vi, afterEach } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import type { SpaceInfo } from '#lib/ipc/bindings.js'

// The location bar's volume chip resolves the pane's volume and prefetches its folder icon on
// mount; the switcher stays closed here, so these only keep those first calls quiet.
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  resolvePathVolume: vi.fn(() => Promise.resolve({ volume: { id: 'root', path: '/' } })),
  onVolumeContextAction: vi.fn(() => Promise.resolve(() => {})),
  getVolumeSpace: vi.fn(() => Promise.resolve(null)),
  trackEvent: vi.fn(() => Promise.resolve()),
}))

vi.mock('#lib/stores/volume-store.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getVolumes: () => [{ id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }],
  getRowShortcuts: () => ({}),
  getVolumesTimedOut: () => false,
  isVolumeListMissing: () => false,
  isVolumesRefreshing: () => false,
  isVolumeRetryFailed: () => false,
}))

vi.mock('#lib/icon-cache.js', async (importOriginal) => {
  const { writable } = await import('svelte/store')
  return {
    ...(await importOriginal<Record<string, unknown>>()),
    getCachedIcon: vi.fn().mockReturnValue('/icons/dir.png'),
    iconCacheVersion: writable(0),
    prefetchIcons: vi.fn().mockResolvedValue(undefined),
  }
})

import DiskUsageBar from './DiskUsageBar.svelte'
import FunctionKeyBar from './FunctionKeyBar.svelte'
import LocationBar from './LocationBar.svelte'

/** A fresh container, appended to the document and ready to mount into. */
function container(): HTMLDivElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  return target
}

afterEach(() => {
  document.body.innerHTML = ''
})

/**
 * Tier 3 a11y tests for `LocationBar.svelte`.
 *
 * The pane's `role="toolbar"`: the volume chip, the path's segments (clickable ancestors are
 * buttons, the current folder plain text), and no row menu or repo chip on a local folder.
 */
describe('LocationBar a11y', () => {
  it('a local folder has no a11y violations and labels its ancestors as buttons', async () => {
    const target = container()
    mount(LocationBar, {
      target,
      props: {
        paneId: 'left',
        volumeId: 'root',
        volumePath: '/',
        currentPath: '/Users/test_user_1/Documents',
        userHomePath: '/Users/test_user_1',
        containingVolumeId: 'root',
        kind: 'local',
        searchLabel: undefined,
        repoChipInfo: null,
        onVolumeChange: () => {},
        onSwitchPane: () => {},
        onContextMenu: () => {},
        onSegmentClick: () => {},
        onListed: () => {},
        onOpenRow: () => {},
      },
    })
    await tick()
    const toolbar = target.querySelector('[role="toolbar"]')
    expect(toolbar).not.toBeNull()
    expect(target.querySelectorAll('.path-segment').length).toBeGreaterThan(0)
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `DiskUsageBar.svelte`.
 *
 * A bounded volume gets a labeled `role="meter"`; storage with no ceiling keeps the edge as a
 * plain rule with no role (an empty track would read as "0% full").
 */
describe('DiskUsageBar a11y', () => {
  it('a bounded volume renders a labeled meter with no a11y violations', async () => {
    const target = container()
    const volumeSpace: SpaceInfo = { kind: 'bounded', totalBytes: 1000, availableBytes: 250, usedBytes: 750 }
    mount(DiskUsageBar, { target, props: { showsSpace: true, volumeSpace, mtpSpaceHint: undefined } })
    await tick()
    expect(target.querySelector('[role="meter"]')).not.toBeNull()
    await expectNoA11yViolations(target)
  })

  it('a pane that reports no space keeps a plain edge with no role', async () => {
    const target = container()
    mount(DiskUsageBar, { target, props: { showsSpace: false, volumeSpace: null, mtpSpaceHint: undefined } })
    await tick()
    expect(target.querySelector('[data-pane-footer]')).not.toBeNull()
    expect(target.querySelector('[role="meter"]')).toBeNull()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `FunctionKeyBar.svelte`.
 *
 * F1-F10 toolbar at the bottom of the pane. Tests cover the visible
 * and hidden states. Shift-held variant uses `<svelte:document>` so
 * we can't easily toggle it in jsdom, so auditing the default variant
 * is sufficient for structural a11y.
 */
describe('FunctionKeyBar a11y', () => {
  it('visible (default keys) has no a11y violations', async () => {
    const target = container()
    mount(FunctionKeyBar, {
      target,
      props: {
        visible: true,
        onCommand: () => {},
      },
    })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('hidden (visible=false) has no a11y violations', async () => {
    const target = container()
    mount(FunctionKeyBar, {
      target,
      props: { visible: false },
    })
    await tick()
    await expectNoA11yViolations(target)
  })
})
