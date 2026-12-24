/**
 * Which commands mean nothing where the focused pane is, and the menu-bar sync that greys them.
 *
 * The sync is chrome, not a guard (the module doc says why), so what matters here is that it
 * follows the FOCUSED pane's place, doesn't chatter, and stops when torn down.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync } from 'svelte'
import {
  commandAvailableHere,
  commandsUnavailableHere,
  startFocusedPaneMenuGate,
} from './focused-pane-availability.svelte'
import { setCommandsUnavailableHere } from '#lib/tauri-commands/index.js'
import { explorerState } from '#lib/file-explorer/pane/explorer-state.svelte.js'
import { getActiveTab } from '#lib/file-explorer/tabs/tab-state-manager.svelte.js'

// Partial: `explorer-state.svelte.ts` reaches for `DEFAULT_VOLUME_ID` from the same
// barrel while building its default tab managers.
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/tauri-commands/index.js')>()),
  setCommandsUnavailableHere: vi.fn(() => Promise.resolve()),
}))

// An empty volume store means every real id falls to the `local` default, which is
// what makes the device ids below the interesting cases.
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

let stop: (() => void) | null = null

/** Points the focused pane's active tab at a place, the way navigation does. */
function focus(volumeId: string, path = '/Users/test_user_1'): void {
  const tab = getActiveTab(explorerState.getTabMgr(explorerState.getFocusedPane()))
  tab.volumeId = volumeId
  tab.path = path
  flushSync()
}

beforeEach(() => {
  vi.clearAllMocks()
  explorerState.setFocusedPane('left')
  focus('root')
})

afterEach(() => {
  stop?.()
  stop = null
})

/** Starts the sync and settles the initial push. */
function start(): void {
  stop = startFocusedPaneMenuGate()
  flushSync()
}

describe('commandAvailableHere', () => {
  it('offers every place-gated command on a local folder', () => {
    expect(commandAvailableHere('file.openTerminalHere')).toBe(true)
    expect(commandAvailableHere('file.changeAttributes')).toBe(true)
    expect(commandAvailableHere('pane.filterByTag')).toBe(true)
    expect(commandsUnavailableHere()).toEqual([])
  })

  it('takes them away on a phone', () => {
    focus('mtp-1', '/DCIM')
    expect(commandAvailableHere('file.openTerminalHere')).toBe(false)
    expect(commandAvailableHere('file.changeAttributes')).toBe(false)
  })

  it('takes Change attributes away inside an archive, where the drive around it still opens a terminal', () => {
    focus('root', '/Users/test_user_1/trip.zip/photos')
    expect(commandAvailableHere('file.changeAttributes')).toBe(false)
    expect(commandAvailableHere('file.openTerminalHere')).toBe(true)
    expect(commandsUnavailableHere()).toEqual(['file.changeAttributes', 'pane.filterByTag'])
  })

  it('answers yes for a command no place decides', () => {
    focus('mtp-1', '/DCIM')
    expect(commandAvailableHere('file.copy')).toBe(true)
  })
})

describe('what the menu bar is told', () => {
  it('starts by greying nothing on a local pane', () => {
    start()
    expect(setCommandsUnavailableHere).toHaveBeenCalledWith([])
  })

  it('greys them out when the focused pane moves to a phone, and restores them on the way back', () => {
    start()
    vi.mocked(setCommandsUnavailableHere).mockClear()

    focus('mtp-1', '/DCIM')
    expect(setCommandsUnavailableHere).toHaveBeenLastCalledWith([
      'file.openTerminalHere',
      'file.changeAttributes',
      'pane.filterByTag',
    ])

    focus('root')
    expect(setCommandsUnavailableHere).toHaveBeenLastCalledWith([])
  })

  it('greys them out on the network browser and the search-results snapshot', () => {
    start()
    for (const volumeId of ['network', 'search-results']) {
      vi.mocked(setCommandsUnavailableHere).mockClear()
      focus(volumeId, volumeId === 'network' ? 'smb://' : 'search-results://1')
      expect(setCommandsUnavailableHere, volumeId).toHaveBeenLastCalledWith([
        'file.openTerminalHere',
        'file.changeAttributes',
        'pane.filterByTag',
        // A snapshot's columns aren't the user's to set (`autoColumnWidthsOf`, `visibleColumnsOf`).
        ...(volumeId === 'search-results'
          ? [
              'view.toggleAutoColumnWidths',
              'view.toggleColumnTags',
              'view.toggleColumnSize',
              'view.toggleColumnDate',
              'view.toggleColumnAttributes',
            ]
          : []),
      ])
      focus('root')
    }
  })

  it('stays quiet while the verdict is unchanged', () => {
    // Switching tabs inside one volume would otherwise cross IPC on every move.
    start()
    vi.mocked(setCommandsUnavailableHere).mockClear()

    focus('some-other-local-drive', '/Volumes/test_disk')
    focus('root', '/tmp')

    expect(setCommandsUnavailableHere).not.toHaveBeenCalled()
  })

  it('stops pushing once torn down', () => {
    start()
    stop?.()
    stop = null
    vi.mocked(setCommandsUnavailableHere).mockClear()

    focus('mtp-1', '/DCIM')

    expect(setCommandsUnavailableHere).not.toHaveBeenCalled()
  })
})
