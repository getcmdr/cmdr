/**
 * Tests for the "Open with" notices: what the person is told when they picked an app
 * for a file inside an archive, and either nothing opened or the app got a read-only copy,
 * and when the file has no path any app can open. A locked archive asks for its password
 * instead, and retries the launch once it has it.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import type {
  OpenWithCopyLaunched,
  OpenWithCopyRefusal,
  OpenWithCopyRefused,
  OpenWithCopySource,
  OpenWithNoPlainPath,
  OpenWithNotOnThisMac,
  OpenWithUnlock,
} from '#lib/ipc/bindings.js'
import type { BrowseUnlockRequest } from './pane/dialogs/dialog-props'
import type { ExplorerAPI } from '../../routes/(main)/explorer-api'

/** Only the fields these cells assert on; the real options type is wider. */
type ToastOptions = { level: string; timeoutMs: number; id: string }

const addToast = vi.hoisted(() => vi.fn<(message: string, options: ToastOptions) => string>())
vi.mock('#lib/ui/toast/index.js', () => ({ addToast }))
const liveShortcuts = vi.hoisted(() => vi.fn<(commandId: string) => string[]>())
vi.mock(import('#lib/shortcuts/shortcuts-store.js'), async (importOriginal) => ({
  ...(await importOriginal()),
  getLiveShortcuts: liveShortcuts,
}))

let emitRefused: (payload: OpenWithCopyRefused) => void
let emitLaunched: (payload: OpenWithCopyLaunched) => void
const unlisten = vi.fn()
const unlistenLaunched = vi.fn()
let emitNotOnThisMac: (payload: OpenWithNotOnThisMac) => void
const unlistenNotOnThisMac = vi.fn()
let emitNoPlainPath: (payload: OpenWithNoPlainPath) => void
let emitPickerRefused: () => void
const unlistenPickerRefused = vi.fn()
const retryOpenWith = vi.hoisted(() => vi.fn<(retryId: string) => Promise<{ type: 'expired' } | null>>())
vi.mock('#lib/tauri-commands/index.js', () => ({
  retryOpenWith,
  onOpenWithNoPlainPath: (handler: (payload: OpenWithNoPlainPath) => void) => {
    emitNoPlainPath = handler
    return Promise.resolve(vi.fn())
  },
  onOpenWithNotOnThisMac: (handler: (payload: OpenWithNotOnThisMac) => void) => {
    emitNotOnThisMac = handler
    return Promise.resolve(unlistenNotOnThisMac)
  },
  onOpenWithCopyRefused: (handler: (payload: OpenWithCopyRefused) => void) => {
    emitRefused = handler
    return Promise.resolve(unlisten)
  },
  onOpenWithCopyLaunched: (handler: (payload: OpenWithCopyLaunched) => void) => {
    emitLaunched = handler
    return Promise.resolve(unlistenLaunched)
  },
  onNativePickerRefused: (handler: () => void) => {
    emitPickerRefused = handler
    return Promise.resolve(unlistenPickerRefused)
  },
}))

import { formatByteSize } from '#lib/units/index.js'
import { startOpenWithCopyBridge } from './open-with-copy-bridge'

const TWO_GIB = 2 * 1024 * 1024 * 1024

function refused(reason: OpenWithCopyRefusal, source: OpenWithCopySource = 'archive'): OpenWithCopyRefused {
  return { fileName: 'holiday.mov', appName: 'QuickTime Player', reason, source, unlock: null }
}

const LOCKED_ROW = '/Users/test_user_1/trip.zip/holiday.mov'

function unlockFor(retryId: string): OpenWithUnlock {
  return { retryId, parentVolumeId: 'root', path: LOCKED_ROW }
}

/** A locked archive's refusal: none tried yet, or `wrongAttempt`, parked under `retryId`. */
function locked(retryId: string, wrongAttempt = false): OpenWithCopyRefused {
  return {
    ...refused({ kind: 'needsPassword', container: 'archive', wrongAttempt }),
    unlock: unlockFor(retryId),
  }
}

const promptUnlock = vi.fn<(info: BrowseUnlockRequest) => void>()
let explorer: ExplorerAPI | undefined

beforeEach(async () => {
  addToast.mockClear()
  promptUnlock.mockClear()
  retryOpenWith.mockReset()
  retryOpenWith.mockResolvedValue(null)
  explorer = { promptUnlock } as unknown as ExplorerAPI
  liveShortcuts.mockImplementation((commandId) => (commandId === 'file.view' ? ['F3'] : []))
  unlisten.mockClear()
  unlistenLaunched.mockClear()
  await startOpenWithCopyBridge(() => explorer)
})

/** The prompt the bridge raised last. */
function lastPrompt(): BrowseUnlockRequest {
  const call = promptUnlock.mock.calls.at(-1)
  if (!call) throw new Error('no prompt was raised')
  return call[0]
}

describe('the open-with password prompt', () => {
  it('asks for the password instead of a toast, naming the container by the locked row', () => {
    emitRefused(locked('retry-1'))

    expect(addToast).not.toHaveBeenCalled()
    expect(promptUnlock).toHaveBeenCalledTimes(1)
    expect(lastPrompt()).toMatchObject({
      volumeId: 'root',
      path: LOCKED_ROW,
      container: 'archive',
      wrongAttempt: false,
    })
  })

  it('retries the parked launch once the password is in', () => {
    emitRefused(locked('retry-1'))

    lastPrompt().retry()

    expect(retryOpenWith).toHaveBeenCalledExactlyOnceWith('retry-1')
  })

  // A wrong password only shows on the retry: the backend parks the launch again under a
  // new id and refuses it as a wrong attempt, which brings the prompt back saying so.
  it('asks again, as a wrong attempt, when the retry is refused again', () => {
    emitRefused(locked('retry-1'))
    lastPrompt().retry()

    emitRefused(locked('retry-2', true))

    expect(promptUnlock).toHaveBeenCalledTimes(2)
    expect(lastPrompt().wrongAttempt).toBe(true)
    lastPrompt().retry()
    expect(retryOpenWith).toHaveBeenLastCalledWith('retry-2')
    expect(addToast).not.toHaveBeenCalled()
  })

  it('keeps quiet when a retry has nothing parked any more', async () => {
    retryOpenWith.mockResolvedValue({ type: 'expired' })
    emitRefused(locked('retry-1'))

    lastPrompt().retry()
    await vi.waitFor(() => {
      expect(retryOpenWith).toHaveBeenCalled()
    })

    expect(addToast).not.toHaveBeenCalled()
  })

  it('raises nothing when there is no explorer to ask in', () => {
    explorer = undefined

    emitRefused(locked('retry-1'))

    expect(promptUnlock).not.toHaveBeenCalled()
    expect(addToast).not.toHaveBeenCalled()
  })
})

describe('the open-with refusal notice', () => {
  it.each<[string, OpenWithCopyRefusal]>([
    ['too large', { kind: 'tooLarge', cap: TWO_GIB }],
    ['out of disk space', { kind: 'notEnoughSpace', needed: TWO_GIB }],
    ['a damaged archive', { kind: 'archiveUnreadable' }],
    ['an archive too large to read', { kind: 'archiveTooLarge' }],
    ['anything else', { kind: 'unreadable' }],
  ])('names the file and the app when it is %s', (_label, reason) => {
    emitRefused(refused(reason))

    expect(addToast).toHaveBeenCalledTimes(1)
    const [message] = addToast.mock.calls[0]
    expect(message).toContain('holiday.mov')
    expect(message).toContain('QuickTime Player')
  })

  it('says an archive too large to read may be fine, never that it is damaged', () => {
    emitRefused(refused({ kind: 'archiveTooLarge' }))

    const [message] = addToast.mock.calls[0]
    expect(message).toContain('it may be fine')
    expect(message).not.toContain('damaged')
  })

  it('says the limit a file is over, so the person knows what "too big" means', () => {
    emitRefused(refused({ kind: 'tooLarge', cap: TWO_GIB }))

    const [message] = addToast.mock.calls[0]
    expect(message).toContain(formatByteSize(TWO_GIB))
  })

  it('says where a too-big file sits: an archive, or a repo’s history', () => {
    emitRefused(refused({ kind: 'tooLarge', cap: TWO_GIB }, 'archive'))
    emitRefused(refused({ kind: 'tooLarge', cap: TWO_GIB }, 'repoHistory'))

    const [[fromArchive], [fromRepo]] = addToast.mock.calls
    expect(fromArchive).toContain('archive')
    expect(fromRepo).toContain('repo’s history')
    expect(fromRepo).not.toContain('archive')
    expect(fromRepo).toContain('holiday.mov')
    expect(fromRepo).toContain(formatByteSize(TWO_GIB))
  })

  it('says a too-big file sits in a backup, not an archive', () => {
    emitRefused(refused({ kind: 'tooLarge', cap: TWO_GIB }, 'backup'))

    const [message] = addToast.mock.calls[0]
    expect(message).toContain('backup')
    expect(message).not.toContain('archive')
    expect(message).toContain('holiday.mov')
  })

  it('says how big a copy the disk has no room for', () => {
    emitRefused(refused({ kind: 'notEnoughSpace', needed: TWO_GIB }))

    const [message] = addToast.mock.calls[0]
    expect(message).toContain(formatByteSize(TWO_GIB))
    expect(message).toContain('space')
  })

  /// A second click on the same refused file replaces its notice rather than stacking
  /// a second copy of the same sentence.
  it('reuses one id per file, as a warning that times out', () => {
    emitRefused(refused({ kind: 'unreadable' }))
    emitRefused(refused({ kind: 'unreadable' }))

    const [[, first], [, second]] = addToast.mock.calls
    expect(first.id).toBe(second.id)
    expect(first.level).toBe('warn')
    expect(first.timeoutMs).toBeGreaterThan(0)
  })

  it('hands back the unsubscribe it was given', async () => {
    const stop = await startOpenWithCopyBridge(() => explorer)
    stop()
    expect(unlisten).toHaveBeenCalled()
    expect(unlistenLaunched).toHaveBeenCalled()
    expect(unlistenNotOnThisMac).toHaveBeenCalled()
    expect(unlistenPickerRefused).toHaveBeenCalled()
  })
})

describe('the open-with picker-refused notice', () => {
  // Regression anchor for CRASH-466RV: after a silent update replaced the bundle, macOS
  // returned no panel for "Other…", which read as a cancel, so the picker silently never
  // appeared. A restart onto the installed update fixes it, so the toast stays until closed.
  it('says a restart fixes it, in one persistent toast', () => {
    emitPickerRefused()
    emitPickerRefused()

    expect(addToast).toHaveBeenCalledTimes(2)
    const [[, first], [, second]] = addToast.mock.calls as unknown as [
      [unknown, ToastOptions & { dismissal: string }],
      [unknown, ToastOptions],
    ]
    expect(first.id).toBe('picker-refused')
    expect(second.id).toBe(first.id)
    expect(first.dismissal).toBe('persistent')
  })
})

describe('the open-with read-only copy notice', () => {
  it('says the app got a read-only copy whose changes stay there', () => {
    emitLaunched({ fileName: 'notes.txt', appName: 'TextEdit', copyCount: 1 })

    expect(addToast).toHaveBeenCalledTimes(1)
    const [message, options] = addToast.mock.calls[0]
    expect(message).toContain('TextEdit')
    expect(message).toContain('notes.txt')
    expect(message).toContain('read-only copy')
    expect(message).toContain('won’t go back')
    expect(options.level).toBe('info')
  })

  it('counts the copies when several rows were copied', () => {
    emitLaunched({ fileName: 'a.pdf', appName: 'Preview', copyCount: 3 })

    const [message] = addToast.mock.calls[0]
    expect(message).toContain('3 files')
    expect(message).not.toContain('a.pdf')
  })
})

describe('the open-with not-on-this-Mac notice', () => {
  // A direct SMB share whose macOS mount is gone, a phone, a server: the app would
  // have opened on a path that leads nowhere.
  it('names the app and points at the viewer instead', () => {
    emitNotOnThisMac({ appName: 'Preview' })

    expect(addToast).toHaveBeenCalledTimes(1)
    const [message, options] = addToast.mock.calls[0]
    expect(message).toContain('Preview')
    expect(message).toContain('F3')
    expect(options.level).toBe('info')
  })

  it('names the View command once no key runs it', () => {
    liveShortcuts.mockReturnValue([])

    emitNotOnThisMac({ appName: 'Preview' })

    const [message] = addToast.mock.calls[0]
    expect(message).toBe(
      'Preview can’t open this file, because it isn’t a regular file on your computer. View it in Cmdr with the View command instead.',
    )
  })

  // Windows' "Choose another app" hadn't picked an app yet, so the notice names none.
  it('words it without an app when the OS dialog was asked', () => {
    emitNotOnThisMac({ appName: null })

    const [message, options] = addToast.mock.calls[0]
    expect(message).toContain('Cmdr can’t open this file in another app yet')
    expect(message).toContain('F3')
    expect(options.level).toBe('info')
  })
})

describe('the open-with no-plain-path notice', () => {
  // Windows: past 259 characters, a name ending in a dot or space, or a device name like CON.
  it('names the file in Enter’s own words, as a warning', () => {
    emitNoPlainPath({ fileName: 'CON.txt' })

    expect(addToast).toHaveBeenCalledTimes(1)
    const [message, options] = addToast.mock.calls[0]
    expect(message).toContain('Other apps can’t open CON.txt by its path.')
    expect(options.level).toBe('warn')
    expect(options.id).toBe('open-with-no-plain-path')
  })
})
