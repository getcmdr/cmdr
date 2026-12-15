/**
 * The AI suggestions list's cursor (#1929), over the REAL state slice: the arrows move it, Enter
 * and a double-click close the dialog and reveal the row's file, and reopening lands on the same
 * row (the place memory, here with its store faked in memory).
 */

import { describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import type { SuggestedOpPage, SuggestedSweepView } from '#lib/tauri-commands/index.js'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  listSuggestedOps: () =>
    Promise.resolve([
      {
        sweepId: 1,
        createdAt: 1_780_000_000,
        rationale: 'Ten new files in Downloads.',
        groups: [
          {
            groupId: 7,
            sweepId: 1,
            verb: 'move',
            status: 'pending',
            displayName: 'Installers to the NAS',
            rationale: 'They all look like installers to me.',
            sourceVolumeId: 'root',
            sourceFolder: '/Users/someone/Downloads',
            destination: '/backups/Installers',
            destinationVolumeName: 'Testnas',
            reversible: 'restoreMove',
            runsAs: null,
            destinationState: 'exists',
            destinationLandsOn: null,
            liveOpCount: 3,
            totalOpCount: 3,
            retiredOpCount: 0,
            fromSelector: false,
            server: null,
            revision: 1,
          },
        ],
      },
    ] as unknown as SuggestedSweepView[]),
  pageSuggestedOps: (_groupId: number, offset: number) =>
    Promise.resolve({
      offset,
      total: 3,
      ops: [1, 2, 3].map((opId) => ({
        opId,
        sourcePath: `/Users/someone/Downloads/setup-${String(opId)}.dmg`,
        newName: null,
        status: 'pending',
        snapshotSize: 1024,
        snapshotModified: 1_780_000_000,
      })),
    } as unknown as SuggestedOpPage),
  liveSuggestedOpFacts: () => Promise.resolve([]),
  onSuggestionsChanged: () => Promise.resolve(() => {}),
}))
vi.mock('#lib/icon-cache.js', async () => {
  const { writable } = await import('svelte/store')
  return { getCachedIcon: () => undefined, iconCacheVersion: writable(0), prefetchIcons: () => Promise.resolve() }
})

vi.mock('#lib/app-status-store.js', async (importOriginal) => {
  let place: unknown = null
  return {
    ...(await importOriginal<object>()),
    loadSuggestedOpsPlace: () => Promise.resolve(place ?? { activeGroupId: null, groups: {} }),
    saveSuggestedOpsPlace: (next: unknown) => {
      place = structuredClone(next)
      return Promise.resolve()
    },
  }
})

import { tick } from 'svelte'
import { withPlatform } from '#lib/platform/test-platform.js'
import { closeSuggestedOps, openSuggestedOps, suggestedOpsState } from './suggested-ops-trigger.svelte'
import { cursorOf } from './suggested-ops-place.svelte'
import SuggestedOpsDialog from './SuggestedOpsDialog.svelte'

withPlatform('macos')

const PATH = (n: number) => `/Users/someone/Downloads/setup-${String(n)}.dmg`

async function openDialog(revealPath = vi.fn(() => Promise.resolve())) {
  await openSuggestedOps()
  const host = document.createElement('div')
  document.body.appendChild(host)
  const dialog = mount(SuggestedOpsDialog, { target: host, props: { revealPath } })
  flushSync()
  await tick()
  flushSync()
  const grid = host.querySelector<HTMLElement>('[role="grid"]')
  if (!grid) throw new Error('no grid')
  return { host, dialog, grid, revealPath }
}

function press(grid: HTMLElement, init: KeyboardEventInit) {
  grid.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }))
  flushSync()
}

describe('the file list cursor', () => {
  it('moves with the arrows, reveals on Enter, and comes back on reopen', async () => {
    const first = await openDialog()
    expect(cursorOf(7)).toBe(0)
    press(first.grid, { key: 'ArrowDown', code: 'ArrowDown' })
    expect(cursorOf(7)).toBe(1)

    press(first.grid, { key: 'Enter', code: 'Enter' })
    await tick()
    expect(suggestedOpsState.open).toBe(false)
    expect(first.revealPath).toHaveBeenCalledWith({ path: PATH(2), kind: 'file' })
    await unmount(first.dialog)

    const second = await openDialog()
    expect(cursorOf(7)).toBe(1)
    closeSuggestedOps()
    await unmount(second.dialog)
  })

  it('reveals the row a double-click lands on', async () => {
    const { host, dialog, revealPath } = await openDialog()
    const row = host.querySelector<HTMLElement>('.op-row[data-index="2"]')
    row?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    row?.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
    flushSync()
    await tick()
    expect(revealPath).toHaveBeenCalledWith({ path: PATH(3), kind: 'file' })
    expect(suggestedOpsState.open).toBe(false)
    await unmount(dialog)
  })
})
