/**
 * The drive commands act on the focused pane's drive through its status menu's own rows, and do
 * nothing where the menu offers no such row (a rebound key, pressed on any drive).
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { DriveStatusAction } from '#lib/file-explorer/navigation/drive-status.js'
import { registerDriveStatus } from '#lib/file-explorer/navigation/focused-drive-status.svelte.js'
import type { ExplorerAPI } from '../explorer-api'
import type { CommandHandlerContext } from './types'
import { driveHandlers } from './drive-handlers'

const closeHeaderMenus = vi.fn()
const context: CommandHandlerContext = {
  explorerRef: { closeHeaderMenus } as unknown as ExplorerAPI,
  ctx: {} as CommandHandlerContext['ctx'],
  dispatchArgs: undefined,
}

let unregister: (() => void)[] = []

/** A pane's button offering these actions. */
function pane(focused: boolean, offered: DriveStatusAction[]) {
  const run = vi.fn<(action: DriveStatusAction) => void>()
  const openMenu = vi.fn()
  unregister.push(
    registerDriveStatus({
      isFocused: () => focused,
      hasStatus: () => true,
      openMenu,
      offerOf: (action) =>
        offered.includes(action)
          ? {
              label: action,
              run: () => {
                run(action)
              },
            }
          : null,
    }),
  )
  return { run, openMenu }
}

afterEach(() => {
  for (const stop of unregister) stop()
  unregister = []
  vi.clearAllMocks()
})

describe('drive commands', () => {
  it('show the focused pane’s status, after closing any other header menu', () => {
    const other = pane(false, [])
    const focused = pane(true, [])
    driveHandlers['drive.showStatus'](context)
    expect(closeHeaderMenus).toHaveBeenCalledBefore(focused.openMenu)
    expect(focused.openMenu).toHaveBeenCalledOnce()
    expect(other.openMenu).not.toHaveBeenCalled()
  })

  it('run the focused drive’s own row', () => {
    const { run } = pane(true, ['rescan', 'disable', 'forget', 'connect-directly'])
    driveHandlers['drive.rescan']()
    driveHandlers['drive.toggleIndexing']()
    driveHandlers['drive.connectDirectly']()
    expect(run.mock.calls).toEqual([['rescan'], ['disable'], ['connect-directly']])
  })

  it('do nothing on a drive that doesn’t offer it, or with no drive at all', () => {
    const { run } = pane(true, ['forget'])
    const other = pane(false, ['rescan', 'enable', 'connect-directly'])
    driveHandlers['drive.rescan']()
    driveHandlers['drive.toggleIndexing']()
    driveHandlers['drive.connectDirectly']()
    expect(run).not.toHaveBeenCalled()
    expect(other.run).not.toHaveBeenCalled()
    for (const stop of unregister) stop()
    driveHandlers['drive.showStatus'](context)
    driveHandlers['drive.rescan']()
  })
})
