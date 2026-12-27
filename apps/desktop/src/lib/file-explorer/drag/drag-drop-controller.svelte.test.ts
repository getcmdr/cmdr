/**
 * Characterization tests for `drag-drop-controller.svelte.ts`, the native
 * drag-and-drop band lifted out of `DualPaneExplorer`. They pin the
 * headless-testable handler logic — overlay file-info assembly, target-path /
 * display-name resolution, the `handleDragOver` state transitions (invalid
 * self-drop, folder vs pane vs null, self-pane suppression), the
 * `pushSelfDragOpIfChanged` dedupe, and the `handleDrop` guard chain — so the
 * verbatim move from the component is provably behavior-preserving.
 *
 * The three Tauri listener registrations (`init()`) and the folder-highlight
 * `$effect` need a real webview / DOM and aren't exercised here; coverage comes
 * from the handlers, which is where the hard-won native-drag behavior lives.
 *
 * This file uses Svelte runes (`$effect.root`), so the filename carries the
 * `.svelte.` infix vite-plugin-svelte's compile-module looks for: the factory
 * creates the folder-highlight `$effect` in its body and must run in a reactive
 * root.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { withConventions } from '#lib/platform/test-platform.js'

// Finder's keys: these cells hold Option for a forced copy.
beforeEach(() => withConventions('macos'))
import type { DropTarget } from './drop-target-hit-testing'
import type { DragFileInfo } from './drag-drop'
import type { VolumeInfo } from '../types'
import {
  type DragDropPayload,
  type AccessConfig,
  SAME_VOL_PATH_A,
  SAME_VOL_PATH_B,
  EXT_VOL_PATH,
  ROOT_VOLUME,
  EXT_VOLUME,
  SD_CARD_VOLUME,
  MTP_VOLUME,
  SMB_VOLUME,
  buildAccess,
  buildDialogs,
  flushDrop,
  paneTarget,
  folderTarget,
} from './drag-drop-controller.test-fixtures'

const {
  resolveDropTargetSpy,
  getIsDraggingFromSelfSpy,
  getSelfDragIdentitySpy,
  clearSelfDragIdentitySpy,
  setSelfDragResolvedOperationSpy,
  getCachedIconSpy,
  getCachedCustomFolderIconSpy,
  showOverlaySpy,
  updateOverlaySpy,
  hideOverlaySpy,
  startModifierTrackingSpy,
  stopModifierTrackingSpy,
  getModifierStateSpy,
  statPathsKindsSpy,
  storedSpellingsSpy,
  addToastSpy,
  operationStartIsBlockedSpy,
  trackEventSpy,
  listenHandlers,
  dragDropHandlerRef,
  askDropChoiceSpy,
} = vi.hoisted(() => ({
  askDropChoiceSpy: vi.fn<(at: { x: number; y: number }, suggested: 'copy' | 'move') => Promise<unknown>>(),
  resolveDropTargetSpy: vi.fn<() => DropTarget | null>(),
  getIsDraggingFromSelfSpy: vi.fn<() => boolean>(),
  getSelfDragIdentitySpy: vi.fn<
    () => {
      sourceVolumeId: string
      sourcePaths: string[]
      fileInfos?: DragFileInfo[]
      startedAt: number
    } | null
  >(),
  clearSelfDragIdentitySpy: vi.fn(),
  setSelfDragResolvedOperationSpy: vi.fn<() => Promise<void>>(),
  statPathsKindsSpy: vi.fn<(paths: string[]) => Promise<(boolean | null)[]>>(),
  storedSpellingsSpy: vi.fn<(volumeId: string, paths: string[]) => Promise<string[]>>(),
  getCachedIconSpy: vi.fn<(iconId: string) => string | undefined>(),
  getCachedCustomFolderIconSpy: vi.fn<(path: string) => string | undefined>(),
  showOverlaySpy: vi.fn(),
  updateOverlaySpy: vi.fn(),
  hideOverlaySpy: vi.fn(),
  startModifierTrackingSpy: vi.fn(),
  stopModifierTrackingSpy: vi.fn(),
  getModifierStateSpy: vi.fn<() => { altHeld: boolean; cmdHeld: boolean; ctrlHeld: boolean; shiftHeld: boolean }>(),
  addToastSpy: vi.fn(),
  operationStartIsBlockedSpy: vi.fn<() => boolean>(),
  trackEventSpy: vi.fn<(name: string, props: Record<string, unknown>) => Promise<void>>(() => Promise.resolve()),
  // Captured event-name → handler map, for driving the native listeners in `init()`.
  listenHandlers: new Map<string, (event: { payload: unknown }) => void>(),
  dragDropHandlerRef: { current: null as ((event: { payload: DragDropPayload }) => void) | null },
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  DEFAULT_VOLUME_ID: 'root',
  // The drop path reports one PII-free event per drop (`drag/drag-analytics.ts`).
  trackEvent: trackEventSpy,
  itemCountBucket: (n: number) => String(n),
  setSelfDragResolvedOperation: setSelfDragResolvedOperationSpy,
  statPathsKinds: statPathsKindsSpy,
  storedSpellings: storedSpellingsSpy,
  // The drop door (`native-paths.ts`, pinned in its own suite) hands app paths over; here
  // the test fires them already crossed, with a `refused` count of 0 unless it names one.
  onAppPathDragDrop: vi.fn((handler: (event: DragDropPayload & { refused?: number }) => void) => {
    dragDropHandlerRef.current = ({ payload }) => {
      handler(payload.type === 'enter' || payload.type === 'drop' ? { refused: 0, ...payload } : payload)
    }
    return Promise.resolve(vi.fn())
  }),
  // `resolvePathVolume` is the controller's default fallback. Tests that want it
  // to fire inject a per-test spy via `create(..., resolvePathVolume)`; this stub
  // keeps the import resolvable for the default path (no registered-root miss in
  // the common test volumes, so it's never actually called).
  resolvePathVolume: vi.fn(() => Promise.resolve({ volume: null, timedOut: false })),
  listen: vi.fn((eventName: string, handler: (event: { payload: unknown }) => void) => {
    listenHandlers.set(eventName, handler)
    return Promise.resolve(vi.fn())
  }),
  onDragImageSize: vi.fn((handler: (payload: unknown) => void) => {
    listenHandlers.set('drag-image-size', (event) => {
      handler(event.payload)
    })
    return Promise.resolve(vi.fn())
  }),
  onDragModifiers: vi.fn((handler: (payload: unknown) => void) => {
    listenHandlers.set('drag-modifiers', (event) => {
      handler(event.payload)
    })
    return Promise.resolve(vi.fn())
  }),
}))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: addToastSpy }))

// The right-button drop's menu (`#lib/context-menu/drop-choice-menu.ts`, pinned in its own suite).
vi.mock('#lib/context-menu/window-context-menu.js', () => ({ askDropChoice: askDropChoiceSpy }))

// The shared operation-start gate. Mocked so this suite can drive the verdict;
// the gate's own behavior (which dialogs block, the toast, the MCP reply) is
// pinned in `operation-start-gate.test.ts`.
vi.mock('../pane/file-operations/operation-start-gate', () => ({ operationStartIsBlocked: operationStartIsBlockedSpy }))

vi.mock('./drag-position', () => ({ toViewportPosition: (p: { x: number; y: number }) => p }))

vi.mock('./drop-target-hit-testing', () => ({ resolveDropTarget: resolveDropTargetSpy }))

vi.mock('./drag-drop', () => ({
  getIsDraggingFromSelf: getIsDraggingFromSelfSpy,
  resetDraggingFromSelf: vi.fn(),
  matchesSelfDragFingerprint: vi.fn(() => false),
  markAsSelfDrag: vi.fn(),
  storeSelfDragFingerprint: vi.fn(),
  clearSelfDragFingerprint: vi.fn(),
  getSelfDragIdentity: getSelfDragIdentitySpy,
  clearSelfDragIdentity: clearSelfDragIdentitySpy,
  endSelfDragSession: vi.fn(() => Promise.resolve()),
}))

vi.mock('./drag-overlay.svelte.js', () => ({
  showOverlay: showOverlaySpy,
  updateOverlay: updateOverlaySpy,
  hideOverlay: hideOverlaySpy,
}))

vi.mock('#lib/icon-cache.js', () => ({
  getCachedIcon: getCachedIconSpy,
  getCachedCustomFolderIcon: getCachedCustomFolderIconSpy,
}))

vi.mock('../modifier-key-tracker.svelte', () => ({
  startModifierTracking: startModifierTrackingSpy,
  stopModifierTracking: stopModifierTrackingSpy,
  getModifierState: getModifierStateSpy,
  setModifiers: vi.fn(),
}))

// Keep `drop-operation` and `drop-target-validation` real (pure helpers), and
// `transfer-operations` real so `handleFileDrop`'s props assembly is exercised
// end-to-end through the actual builder.

import { createDragDropController } from './drag-drop-controller.svelte'
import { createPendingPressKeys } from '../pane/file-operations/pending-press-keys'

/**
 * Outlasts every await a dispatched drop would take (`handleFileDrop` awaits the
 * backend volume resolver, then the kind probe). A "nothing was dispatched"
 * assertion needs this: `flushDrop`'s two turns end before the dialog would open,
 * so a suppression test would pass against a broken guard.
 */
async function flushSettled(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve()
}

/** Returns the args of the most recent `updateOverlay` call: [x, y, targetName, canDrop, operation]. */
function lastOverlayArgs(): [number, number, string | null, boolean, 'copy' | 'move'] {
  const calls = updateOverlaySpy.mock.calls
  expect(calls.length).toBeGreaterThan(0)
  return calls[calls.length - 1] as [number, number, string | null, boolean, 'copy' | 'move']
}

describe('drag-drop-controller', () => {
  let dispose: (() => void) | undefined

  function create(
    config: AccessConfig = {},
    paneWrapperEls?: Record<'left' | 'right', HTMLDivElement | undefined>,
    resolvePathVolume?: Parameters<typeof createDragDropController>[0]['resolvePathVolume'],
    home = '/Users/nobody',
  ) {
    const access = buildAccess(config)
    const { dialogs, showTransfer, showAlert } = buildDialogs()
    let controller!: ReturnType<typeof createDragDropController>
    dispose = $effect.root(() => {
      controller = createDragDropController({
        access,
        dialogs,
        pendingPressKeys: createPendingPressKeys(),
        getPaneWrapperEls: () => paneWrapperEls ?? { left: undefined, right: undefined },
        resolvePathVolume,
        homeDir: () => Promise.resolve(home),
      })
    })
    return { controller, showTransfer, showAlert }
  }

  beforeEach(() => {
    vi.clearAllMocks()
    vi.stubGlobal(
      'requestAnimationFrame',
      vi.fn(() => 1),
    )
    vi.stubGlobal('cancelAnimationFrame', vi.fn())
    listenHandlers.clear()
    dragDropHandlerRef.current = null
    getModifierStateSpy.mockReturnValue({ altHeld: false, cmdHeld: false, ctrlHeld: false, shiftHeld: false })
    getIsDraggingFromSelfSpy.mockReturnValue(false)
    getSelfDragIdentitySpy.mockReturnValue(null)
    getCachedIconSpy.mockReturnValue(undefined)
    getCachedCustomFolderIconSpy.mockReturnValue(undefined)
    operationStartIsBlockedSpy.mockReturnValue(false)
    // Default: kinds unknown so the props builder uses today's approximate
    // shape unless a test opts into a specific split.
    statPathsKindsSpy.mockResolvedValue([])
    // Default: every path is already the volume's own spelling.
    storedSpellingsSpy.mockImplementation((_volumeId, paths) => Promise.resolve(paths))
  })

  afterEach(() => {
    dispose?.()
    dispose = undefined
    vi.unstubAllGlobals()
  })

  describe('extractFolderName', () => {
    it('returns the last path segment', () => {
      const { controller } = create()
      expect(controller.extractFolderName('/Users/x/Projects')).toBe('Projects')
    })

    it('falls back to the whole path when there is no last segment', () => {
      const { controller } = create()
      expect(controller.extractFolderName('/')).toBe('/')
    })
  })

  describe('buildOverlayFileInfos', () => {
    function dragOwn(sourcePaths: string[], fileInfos: DragFileInfo[]) {
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({ sourceVolumeId: 'root', sourcePaths, fileInfos, startedAt: 1 })
      getCachedIconSpy.mockImplementation((id) => `icon:${id}`)
    }

    it('shows the rows of our own drag with the icons the pane shows', () => {
      const paths = ['/a/a.txt', '/a/sub', '/a/painted']
      dragOwn(paths, [
        { name: 'a.txt', isDirectory: false, iconId: 'ext:txt' },
        { name: 'sub', isDirectory: true, iconId: 'dir' },
        { name: 'painted', isDirectory: true, iconId: 'dir' },
      ])
      getCachedCustomFolderIconSpy.mockImplementation((path) => (path === '/a/painted' ? 'icon:custom' : undefined))
      const { controller } = create()
      expect(controller.buildOverlayFileInfos(paths)).toEqual([
        { name: 'a.txt', iconUrl: 'icon:ext:txt', isDirectory: false },
        { name: 'sub', iconUrl: 'icon:dir', isDirectory: true },
        { name: 'painted', iconUrl: 'icon:custom', isDirectory: true },
      ])
    })

    // The pane knows only the rows it has loaded, and it read them on the press.
    it('names what is dragged, never a row the pane noted that is not in the drag', () => {
      dragOwn(['/a/not-loaded.png'], [{ name: 'gone', isDirectory: true, iconId: 'dir' }])
      const { controller } = create()
      expect(controller.buildOverlayFileInfos(['/a/not-loaded.png'])).toEqual([
        { name: 'not-loaded.png', iconUrl: 'icon:ext:png', isDirectory: false },
      ])
    })

    it("ignores our last drag's rows when another app drags the same name in", () => {
      dragOwn(['/a/sub'], [{ name: 'sub', isDirectory: true, iconId: 'dir' }])
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      const { controller } = create()
      expect(controller.buildOverlayFileInfos(['/b/sub'])[0].isDirectory).toBe(false)
    })

    it('derives names and extension icons from raw paths for external drags', () => {
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      getCachedIconSpy.mockImplementation((id) => `icon:${id}`)
      const { controller } = create()
      const infos = controller.buildOverlayFileInfos(['/a/photo.png', '/a/noext'])
      expect(infos).toEqual([
        { name: 'photo.png', iconUrl: 'icon:ext:png', isDirectory: false },
        { name: 'noext', iconUrl: undefined, isDirectory: false },
      ])
    })

    it('caps external overlay infos at 20 entries', () => {
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      const { controller } = create()
      const paths = Array.from({ length: 25 }, (_, i) => `/a/f${String(i)}.txt`)
      expect(controller.buildOverlayFileInfos(paths)).toHaveLength(20)
    })
  })

  describe('targetPathOf', () => {
    it('returns null for a null target', () => {
      const { controller } = create()
      expect(controller.targetPathOf(null)).toBeNull()
    })

    it('returns the folder path for a folder target', () => {
      const { controller } = create()
      expect(controller.targetPathOf(folderTarget('/Users/x/sub'))).toBe('/Users/x/sub')
    })

    it("returns the pane's current path for a pane target", () => {
      const { controller } = create({ paths: { right: '/right/here' } })
      expect(controller.targetPathOf(paneTarget('right'))).toBe('/right/here')
    })

    // A first-run pane and the Home shortcut sit at `~`: spelled that way, no volume root
    // matched it, so a same-disk drop preselected Copy and the descendant guard missed.
    it('spells a `~` pane path out from the home folder', async () => {
      const { controller } = create({ paths: { right: '~/Downloads' } }, undefined, undefined, '/Users/x')
      await flushDrop()
      expect(controller.targetPathOf(paneTarget('right'))).toBe('/Users/x/Downloads')
    })

    it('picks Move for a same-disk drop onto a `~` pane', async () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create(
        { focusedPane: 'left', paths: { right: '~/Downloads' }, volumes: [ROOT_VOLUME] },
        undefined,
        undefined,
        '/Users/x',
      )
      await flushDrop()
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()
      expect(showTransfer.mock.calls[0][0].operationType).toBe('move')
    })
  })

  describe('resolveTargetDisplayName', () => {
    it('returns null for a null target', () => {
      const { controller } = create()
      expect(controller.resolveTargetDisplayName(null, null)).toBeNull()
    })

    it('returns the folder basename for a folder target with a path', () => {
      const { controller } = create()
      expect(controller.resolveTargetDisplayName(folderTarget('/a/b'), '/a/b')).toBe('b')
    })

    it("returns the pane path's basename for a pane target", () => {
      const { controller } = create({ paths: { left: '/Users/x/Downloads' } })
      expect(controller.resolveTargetDisplayName(paneTarget('left'), null)).toBe('Downloads')
    })
  })

  describe('handleDragOver state transitions', () => {
    it('highlights a folder target (no pane highlight)', () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget('/Users/x/sub'))
      const { controller } = create()

      controller.handleDragOver({ x: 5, y: 5 })

      expect(controller.getDropTargetPane()).toBeNull()
      const lastCall = lastOverlayArgs()
      expect(lastCall[2]).toBe('sub')
      expect(lastCall[3]).toBe(true)
    })

    it('highlights a pane target', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller } = create()

      controller.handleDragOver({ x: 5, y: 5 })

      expect(controller.getDropTargetPane()).toBe('right')
    })

    it('suppresses the highlight when a self-drag targets the source pane', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('left'))
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      const { controller } = create({ focusedPane: 'left' })

      controller.handleDragOver({ x: 5, y: 5 })

      expect(controller.getDropTargetPane()).toBeNull()
      const lastCall = lastOverlayArgs()
      expect(lastCall[3]).toBe(false) // self-pane no-op disallows drop
    })

    it('highlights the source pane for an Option-held self-drag, which duplicates', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('left'))
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getModifierStateSpy.mockReturnValue({ altHeld: true, cmdHeld: false, ctrlHeld: false, shiftHeld: false })
      const { controller } = create({ focusedPane: 'left' })

      controller.handleDragOver({ x: 5, y: 5 })

      // The overlay has to promise exactly what the drop delivers.
      expect(controller.getDropTargetPane()).toBe('left')
      expect(lastOverlayArgs()[3]).toBe(true)
    })

    it('clears targets when nothing resolves', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller } = create()
      controller.handleDragOver({ x: 5, y: 5 })
      expect(controller.getDropTargetPane()).toBe('right')

      resolveDropTargetSpy.mockReturnValue(null)
      controller.handleDragOver({ x: 999, y: 999 })
      expect(controller.getDropTargetPane()).toBeNull()
    })
  })

  describe('drag auto-scroll', () => {
    it('runs for a same-pane self-drag even though the pane-level drop is a no-op', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('left'))
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      const autoScrollDuringDrag = vi.fn(() => ({ active: false, scrolled: false }))
      const { controller } = create({
        focusedPane: 'left',
        paneRefs: { left: { autoScrollDuringDrag } },
      })

      controller.handleDragOver({ x: 5, y: 5 })
      controller.runDragAutoScrollFrame(100)

      expect(autoScrollDuringDrag).toHaveBeenCalledWith({ x: 5, y: 5 }, 16.67)
      expect(lastOverlayArgs()[3]).toBe(false)
    })

    it('re-hit-tests after a scroll frame reveals a new target under a stationary cursor', () => {
      resolveDropTargetSpy
        .mockReturnValueOnce(paneTarget('right'))
        .mockReturnValueOnce(folderTarget('/right/dir/revealed', 'right'))
      const autoScrollDuringDrag = vi.fn(() => ({ active: false, scrolled: true }))
      const { controller } = create({
        paths: { right: '/right/dir' },
        paneRefs: { right: { autoScrollDuringDrag } },
      })

      controller.handleDragOver({ x: 5, y: 5 })
      controller.runDragAutoScrollFrame(100)

      expect(resolveDropTargetSpy).toHaveBeenCalledTimes(2)
      expect(lastOverlayArgs()[2]).toBe('revealed')
      expect(lastOverlayArgs()[3]).toBe(true)
    })
  })

  describe('pushSelfDragOpIfChanged', () => {
    // Windows' drop target draws its cursor from it for another app's drag too; macOS ignores
    // it outside a self-drag.
    it("pushes for another app's drag too, and `none` where nothing can be dropped", () => {
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      const { controller } = create()
      controller.pushSelfDragOpIfChanged('move')
      controller.pushSelfDragOpIfChanged('none')
      expect(setSelfDragResolvedOperationSpy.mock.calls).toEqual([['move'], ['none']])
    })

    it('pushes once and dedupes repeats of the same op', () => {
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      const { controller } = create()

      controller.pushSelfDragOpIfChanged('move')
      controller.pushSelfDragOpIfChanged('move')
      expect(setSelfDragResolvedOperationSpy).toHaveBeenCalledTimes(1)
      expect(setSelfDragResolvedOperationSpy).toHaveBeenLastCalledWith('move')

      controller.pushSelfDragOpIfChanged('copy')
      expect(setSelfDragResolvedOperationSpy).toHaveBeenCalledTimes(2)
      expect(setSelfDragResolvedOperationSpy).toHaveBeenLastCalledWith('copy')
    })
  })

  // A drop that lands nowhere feels identical to one that works, so a
  // transfer-only metric would report a smoothly working feature while people
  // keep missing the target. These pin that every arm of the chain reports.
  describe('every drop reports, refusals included', () => {
    /** The props of the single `drop_received` event this drop produced. */
    function dropEventProps(): Record<string, unknown> {
      const calls = trackEventSpy.mock.calls.filter(([name]) => name === 'drop_received')
      expect(calls).toHaveLength(1)
      return calls[0][1]
    }

    it('reports noTarget when the drop resolves to nothing', () => {
      resolveDropTargetSpy.mockReturnValue(null)
      const { controller } = create()
      controller.handleDrop(['/a/file'], { x: 1, y: 1 })
      expect(dropEventProps()).toMatchObject({ outcome: 'noTarget', origin: 'external' })
    })

    it('reports selfDescendant when the target sits inside the source', () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(`${SAME_VOL_PATH_A}/inner`, 'right'))
      const { controller } = create({ volumes: [ROOT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      expect(dropEventProps()).toMatchObject({ outcome: 'selfDescendant' })
    })

    it('reports transfer with the resolved operation when the drop lands', async () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(EXT_VOL_PATH, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME, EXT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()
      expect(showTransfer).toHaveBeenCalled()
      expect(dropEventProps()).toMatchObject({ outcome: 'transfer', op: 'copy' })
    })

    it('copies out of an archive, and the drag label said so first', async () => {
      // The label once read the pasteboard path (Copy) while the drop read the source
      // volume's root (Move, the zip sits on the target's disk), so the Move dialog opened.
      const inZip = '/Users/x/backup.zip/a.txt'
      resolveDropTargetSpy.mockReturnValue(folderTarget('/Users/x/dest', 'right'))
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({ sourceVolumeId: 'root', sourcePaths: [inZip], startedAt: 1 })
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })

      controller.handleDragOver({ x: 5, y: 5 })
      expect(lastOverlayArgs()[4]).toBe('copy')

      controller.handleDrop([inZip], { x: 5, y: 5 })
      await flushDrop()
      expect(showTransfer.mock.calls[0][0].operationType).toBe('copy')
    })

    it.each([
      ['onto a zip row', '/Users/x/backup.zip'],
      ['into an open zip', '/Users/x/backup.zip/inner'],
    ])('copies %s on the same disk, and the drag label said so first', async (_, target) => {
      // A Move into an archive removes the original from the disk, which Finder never does.
      resolveDropTargetSpy.mockReturnValue(folderTarget(target, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })

      controller.handleDragOver({ x: 5, y: 5 })
      expect(lastOverlayArgs()[4]).toBe('copy')

      controller.handleDrop([SAME_VOL_PATH_A], { x: 5, y: 5 })
      await flushDrop()
      expect(showTransfer.mock.calls[0][0].operationType).toBe('copy')
    })

    it('calls a self-drag self, so drag is readable as an input path', () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(EXT_VOL_PATH, 'right'))
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'root',
        sourcePaths: [SAME_VOL_PATH_A],
        startedAt: 1,
      })
      const { controller } = create({ volumes: [ROOT_VOLUME, EXT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      expect(dropEventProps()).toMatchObject({ origin: 'self' })
    })
  })

  // Explorer's right-drag: the drop asks Copy here, Move here, or Cancel (`rightDrag: asksOnDrop`).
  describe('a right-button drop', () => {
    function dropEvents(): Record<string, unknown>[] {
      return trackEventSpy.mock.calls.filter(([name]) => name === 'drop_received').map(([, props]) => props)
    }

    it('asks first on Windows, offering the plain drop’s operation, and runs the pick', async () => {
      withConventions('windows')
      askDropChoiceSpy.mockResolvedValue('copy')
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 7, y: 9 }, true)
      expect(askDropChoiceSpy).toHaveBeenCalledWith({ x: 7, y: 9 }, 'move')
      await flushSettled()
      expect(showTransfer).toHaveBeenCalledWith(expect.objectContaining({ operationType: 'copy' }))
      expect(dropEvents()).toEqual([expect.objectContaining({ outcome: 'transfer', op: 'copy' })])
    })

    it('does nothing but report when the person cancels', async () => {
      withConventions('windows')
      askDropChoiceSpy.mockResolvedValue(null)
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 }, true)
      await flushSettled()
      expect(showTransfer).not.toHaveBeenCalled()
      expect(dropEvents()).toEqual([expect.objectContaining({ outcome: 'cancelled' })])
    })

    it('runs the plain drop when the window draws no menu', async () => {
      withConventions('windows')
      askDropChoiceSpy.mockResolvedValue('noMenu')
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 }, true)
      await flushSettled()
      expect(showTransfer).toHaveBeenCalledWith(expect.objectContaining({ operationType: 'move' }))
    })

    it('never asks where the right button doesn’t drag (macOS)', async () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'right'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 }, true)
      await flushSettled()
      expect(askDropChoiceSpy).not.toHaveBeenCalled()
      expect(showTransfer).toHaveBeenCalledWith(expect.objectContaining({ operationType: 'move' }))
    })

    it('never asks for a refused drop', () => {
      withConventions('windows')
      resolveDropTargetSpy.mockReturnValue(null)
      const { controller } = create()
      controller.handleDrop(['/a/file'], { x: 1, y: 1 }, true)
      expect(askDropChoiceSpy).not.toHaveBeenCalled()
    })
  })

  describe('handleDrop guard chain', () => {
    it('bails when nothing resolves (no transfer dialog)', () => {
      resolveDropTargetSpy.mockReturnValue(null)
      const { controller, showTransfer } = create()
      controller.handleDrop(['/a/file'], { x: 1, y: 1 })
      expect(showTransfer).not.toHaveBeenCalled()
      // It still tears down overlay + modifier tracking.
      expect(hideOverlaySpy).toHaveBeenCalled()
      expect(stopModifierTrackingSpy).toHaveBeenCalled()
    })

    // The three-case rule for a background drop, spelled out in `./DETAILS.md`
    // § "A background drop duplicates only when it means to".
    describe('a background drop duplicates only when it means to', () => {
      // Both panes sit on the folder the dragged item lives in, so every case
      // below is the same self-collision and only the gesture differs.
      const SOURCE_FOLDER = '/Users/x'
      const DRAGGED = SAME_VOL_PATH_A // '/Users/x/a', an item of SOURCE_FOLDER

      function dropFromLeftPane(opts: { onto: 'left' | 'right'; optionHeld?: boolean; volumes?: VolumeInfo[] }) {
        resolveDropTargetSpy.mockReturnValue(paneTarget(opts.onto))
        getIsDraggingFromSelfSpy.mockReturnValue(true)
        if (opts.optionHeld)
          getModifierStateSpy.mockReturnValue({ altHeld: true, cmdHeld: false, ctrlHeld: false, shiftHeld: false })
        const created = create({
          focusedPane: 'left',
          paths: { left: SOURCE_FOLDER, right: SOURCE_FOLDER },
          volumes: opts.volumes ?? [ROOT_VOLUME],
        })
        created.controller.handleDrop([DRAGGED], { x: 1, y: 1 })
        return created
      }

      it('stays silent when a plain drag ends on the background of the pane it started in', async () => {
        const { showTransfer } = dropFromLeftPane({ onto: 'left' })
        await flushSettled()
        expect(showTransfer).not.toHaveBeenCalled()
      })

      it('stays silent when the source volume is unresolvable, which resolves Copy by fallback', async () => {
        // `pickDropOperation` answers Copy for an unknown source volume, so a
        // verdict keyed on the resolved operation would turn this slip into a
        // duplicate. Only Option says the user meant it.
        const { showTransfer } = dropFromLeftPane({ onto: 'left', volumes: [EXT_VOLUME] })
        await flushSettled()
        expect(showTransfer).not.toHaveBeenCalled()
      })

      it('duplicates when an Option-held drag ends on the background of its own pane', async () => {
        const { showTransfer } = dropFromLeftPane({ onto: 'left', optionHeld: true })
        await flushDrop()

        expect(showTransfer).toHaveBeenCalledTimes(1)
        const props = showTransfer.mock.calls[0][0]
        expect(props.operationType).toBe('copy')
        expect(props.sourcePaths).toEqual([DRAGGED])
        expect(props.destinationPath).toBe(SOURCE_FOLDER)
        expect(props.direction).toBe('left')
        // A drop ends with the mouse, so even the same-folder duplicate it now
        // allows never steals focus into the rename editor.
        expect(props.duplicateFollowUp).toBe('nothing')
        // A drag is a person's, so "Skip confirmation" applies.
        expect(props.initiator).toBe('user')
      })

      it('reaches the transfer dialog when the drag crosses into the other pane showing the same folder', async () => {
        const { showTransfer } = dropFromLeftPane({ onto: 'right' })
        await flushDrop()

        expect(showTransfer).toHaveBeenCalledTimes(1)
        const props = showTransfer.mock.calls[0][0]
        expect(props.destinationPath).toBe(SOURCE_FOLDER)
        expect(props.direction).toBe('right')
        // Crossing panes is deliberate, so it dispatches. With no modifier the
        // same-volume rule preselects Move, which the backend counts as done and
        // writes nothing for an item already in the destination.
        expect(props.operationType).toBe('move')
      })

      it('duplicates when an Option-held drag crosses into the other pane showing the same folder', async () => {
        const { showTransfer } = dropFromLeftPane({ onto: 'right', optionHeld: true })
        await flushDrop()

        expect(showTransfer).toHaveBeenCalledTimes(1)
        const props = showTransfer.mock.calls[0][0]
        expect(props.operationType).toBe('copy')
        expect(props.destinationPath).toBe(SOURCE_FOLDER)
        expect(props.duplicateFollowUp).toBe('nothing')
      })
    })

    it('bails on a descendant drop', () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget('/src/child'))
      const { controller, showTransfer } = create()
      controller.handleDrop(['/src'], { x: 1, y: 1 })
      expect(showTransfer).not.toHaveBeenCalled()
    })

    it('opens the transfer dialog with a copy op for a cross-volume pane drop', async () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        paths: { right: EXT_VOL_PATH },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()

      expect(showTransfer).toHaveBeenCalledTimes(1)
      const props = showTransfer.mock.calls[0][0]
      expect(props.operationType).toBe('copy')
      expect(props.sourcePaths).toEqual([SAME_VOL_PATH_A])
      expect(props.destinationPath).toBe(EXT_VOL_PATH)
      expect(props.direction).toBe('right')
      // A drop ends with the mouse, so it never asks for the rename editor a
      // paste or an F5 duplicate ends in.
      expect(props.duplicateFollowUp).toBe('nothing')
    })

    it('picks move for a same-volume drop into a folder target', async () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'left'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumes: [ROOT_VOLUME],
      })

      // handleDrop uses the final hit test's folder path, so stationary-cursor
      // auto-scroll cannot leave it pointing at an older highlighted row.
      controller.handleDragOver({ x: 1, y: 1 })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()

      expect(showTransfer).toHaveBeenCalledTimes(1)
      const props = showTransfer.mock.calls[0][0]
      expect(props.operationType).toBe('move')
      expect(props.destinationPath).toBe(SAME_VOL_PATH_B)
    })

    it('uses the freshly resolved folder path on drop, not stale highlight state', async () => {
      resolveDropTargetSpy
        .mockReturnValueOnce(folderTarget('/left/old', 'left'))
        .mockReturnValueOnce(folderTarget('/left/fresh', 'left'))
      const { controller, showTransfer } = create({ volumes: [ROOT_VOLUME] })

      controller.handleDragOver({ x: 1, y: 1 })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()

      expect(showTransfer.mock.calls[0][0].destinationPath).toBe('/left/fresh')
    })

    it('forces copy when Alt is held even on a same-volume drop', async () => {
      resolveDropTargetSpy.mockReturnValue(folderTarget(SAME_VOL_PATH_B, 'left'))
      getModifierStateSpy.mockReturnValue({ altHeld: true, cmdHeld: false, ctrlHeld: false, shiftHeld: false })
      const { controller, showTransfer } = create()

      controller.handleDragOver({ x: 1, y: 1 })
      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()

      expect(showTransfer.mock.calls[0][0].operationType).toBe('copy')
    })
  })

  describe('handleFileDrop', () => {
    it('no-ops on an empty path list', async () => {
      const { controller, showTransfer } = create()
      await controller.handleFileDrop([], 'left')
      expect(showTransfer).not.toHaveBeenCalled()
    })

    it('targets the folder path when one is supplied, else the pane path', async () => {
      const { controller, showTransfer } = create({ paths: { right: '/right/dir' } })

      await controller.handleFileDrop(['/a/f'], 'right', '/right/dir/sub', 'copy')
      expect(showTransfer.mock.calls[0][0].destinationPath).toBe('/right/dir/sub')

      await controller.handleFileDrop(['/a/f'], 'right', undefined, 'move')
      expect(showTransfer.mock.calls[1][0].destinationPath).toBe('/right/dir')
      expect(showTransfer.mock.calls[1][0].operationType).toBe('move')
    })

    it('threads the real file/folder split when statPathsKinds resolves all-known (3 folders)', async () => {
      statPathsKindsSpy.mockResolvedValue([true, true, true])
      const { controller, showTransfer } = create({ paths: { right: '/right/dir' } })

      await controller.handleFileDrop(['/a/one', '/a/two', '/a/three'], 'right', undefined, 'copy')

      expect(statPathsKindsSpy).toHaveBeenCalledWith(['/a/one', '/a/two', '/a/three'])
      const props = showTransfer.mock.calls[0][0]
      expect(props.fileCount).toBe(0)
      expect(props.folderCount).toBe(3)
    })

    it('falls back to the approximate shape when statPathsKinds rejects', async () => {
      statPathsKindsSpy.mockRejectedValue(new Error('stat failed'))
      const { controller, showTransfer } = create({ paths: { right: '/right/dir' } })

      await controller.handleFileDrop(['/a/x', '/a/y'], 'right', undefined, 'copy')

      const props = showTransfer.mock.calls[0][0]
      expect(props.fileCount).toBe(2)
      expect(props.folderCount).toBe(0)
    })
  })

  describe('shared destination guard (a drop must hit the same read-only guard F5 does)', () => {
    it('refuses a drop onto a read-only volume with the exact "Read-only device" alert and no transfer dialog', async () => {
      const { controller, showTransfer, showAlert } = create({
        focusedPane: 'left',
        // Dropping onto the right pane, which is the read-only MTP SD card.
        volumeIds: { left: 'root', right: 'mtp-dev:65538' },
        paths: { right: 'mtp://dev/65538/DCIM' },
        volumes: [ROOT_VOLUME, SD_CARD_VOLUME],
      })

      await controller.handleFileDrop(['/Users/x/photo.jpg'], 'right', undefined, 'copy')

      expect(showAlert).toHaveBeenCalledWith(
        'Read-only device',
        '“Virtual Pixel 9 - SD Card” is read-only. You can copy files from it, but not to it.',
      )
      expect(showTransfer).not.toHaveBeenCalled()
      // The guard short-circuits before any stat / volume-resolution work.
      expect(statPathsKindsSpy).not.toHaveBeenCalled()
    })

    it('allows a drop onto a writable volume (guard passes, dialog opens)', async () => {
      const { controller, showTransfer, showAlert } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'ext' },
        paths: { right: EXT_VOL_PATH },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      await controller.handleFileDrop(['/Users/x/photo.jpg'], 'right', undefined, 'copy')

      expect(showAlert).not.toHaveBeenCalled()
      expect(showTransfer).toHaveBeenCalledTimes(1)
    })
  })

  describe('the operation-start gate (a drop is one more way to start an operation)', () => {
    it('refuses the drop while a blocking dialog is open, before any stat or volume work', async () => {
      operationStartIsBlockedSpy.mockReturnValue(true)
      const { controller, showTransfer, showAlert } = create({
        volumeIds: { left: 'root', right: 'ext' },
        paths: { right: EXT_VOL_PATH },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      await controller.handleFileDrop(['/Users/x/photo.jpg'], 'right', undefined, 'copy')

      // The gate announces (a toast, and an MCP reply when there's a request id);
      // stacking a second dialog under the one on screen is the bug being closed.
      expect(showTransfer).not.toHaveBeenCalled()
      expect(showAlert).not.toHaveBeenCalled()
      expect(statPathsKindsSpy).not.toHaveBeenCalled()
    })

    it('lets the drop through when nothing is in the way', async () => {
      const { controller, showTransfer } = create({
        volumeIds: { left: 'root', right: 'ext' },
        paths: { right: EXT_VOL_PATH },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      await controller.handleFileDrop(['/Users/x/photo.jpg'], 'right', undefined, 'copy')

      expect(showTransfer).toHaveBeenCalledTimes(1)
    })

    it('asks the gate at the drop and again before the dialog, never per dropped path', async () => {
      const { controller } = create({ volumes: [ROOT_VOLUME] })

      await controller.handleFileDrop(['/a/one', '/a/two', '/a/three'], 'left', undefined, 'copy')

      expect(operationStartIsBlockedSpy).toHaveBeenCalledTimes(2)
    })
  })

  describe('resolved source volume (a wrong source volume id makes the preview report zeros)', () => {
    it('resolves an MTP source dropped onto a local dest to the MTP volume (not the dest)', async () => {
      // Drop an MTP-shaped path onto a local destination. The source volume must
      // be the MTP volume so the scan preview stats the right shape; the old
      // `sourceVolumeId = destVolumeId` placeholder reported the local dest and
      // the counters came back empty.
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, MTP_VOLUME],
      })

      await controller.handleFileDrop(['mtp://dev/65537/DCIM/IMG_0001.JPG'], 'right', undefined, 'copy')

      expect(showTransfer).toHaveBeenCalledTimes(1)
      const props = showTransfer.mock.calls[0][0]
      expect(props.sourceVolumeId).toBe('mtp-dev:65537')
      expect(props.destVolumeId).toBe('root')
    })

    it('resolves a local source dropped onto an MTP dest to the local volume', async () => {
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'mtp-dev:65537' },
        paths: { right: 'mtp://dev/65537/DCIM' },
        volumes: [ROOT_VOLUME, MTP_VOLUME],
      })

      await controller.handleFileDrop(['/Users/x/photo.jpg'], 'right', undefined, 'copy')

      const props = showTransfer.mock.calls[0][0]
      expect(props.sourceVolumeId).toBe('root')
      expect(props.destVolumeId).toBe('mtp-dev:65537')
    })

    it('falls back to the backend resolver when the dropped path matches no registered root', async () => {
      const resolvePathVolume = vi.fn(() => Promise.resolve({ volume: EXT_VOLUME, timedOut: false }))
      const { controller, showTransfer } = create(
        {
          focusedPane: 'left',
          volumeIds: { left: 'root', right: 'root' },
          paths: { right: '/Users/x/dest' },
          // No `/`-rooted volume registered, so the FE longest-prefix can't match
          // the SMB path; the controller asks the backend.
          volumes: [EXT_VOLUME, MTP_VOLUME],
        },
        undefined,
        resolvePathVolume,
      )

      await controller.handleFileDrop(['smb://server/share/file.txt'], 'right', undefined, 'copy')

      expect(resolvePathVolume).toHaveBeenCalledWith('smb://server/share')
      expect(showTransfer.mock.calls[0][0].sourceVolumeId).toBe('ext')
    })

    it('reports the honest unknown (root) when sources span volumes', async () => {
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      // One path on Ext, one on root → spanning → honest-unknown source (root).
      await controller.handleFileDrop(['/Volumes/Ext/a.txt', '/Users/x/b.txt'], 'right', undefined, 'copy')

      expect(showTransfer.mock.calls[0][0].sourceVolumeId).toBe('root')
    })
  })

  describe('self-drag identity (recorded at drag start, consumed on drop — never the pasteboard round-trip)', () => {
    it('an MTP self-drag onto a local pane builds the transfer from the recorded MTP identity, ignoring the pasteboard paths', async () => {
      // The live failure: in-app drag from the virtual-MTP pane. The MTP listing's
      // RELATIVE path (`/photos/sunset.jpg`) lands on the pasteboard and round-trips
      // through wry's drop event looking exactly like a local absolute path. The
      // resolver can't match it to the MTP volume and falls back to local, so the
      // dialog showed 0 bytes / 0 files. With a recorded identity, the drop builds
      // the request from the MTP volume id + the relative paths the volume knows.
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'mtp-dev:65537',
        sourcePaths: ['/photos/sunset.jpg'],
        startedAt: 1000,
      })
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'mtp-dev:65537', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, MTP_VOLUME],
      })

      // The pasteboard carries the bare relative path (the bug's exact shape).
      controller.handleDrop(['/photos/sunset.jpg'], { x: 1, y: 1 })
      await flushDrop()

      expect(showTransfer).toHaveBeenCalledTimes(1)
      const props = showTransfer.mock.calls[0][0]
      // Built from the RECORDED identity, not the resolver (which would say root).
      expect(props.sourceVolumeId).toBe('mtp-dev:65537')
      expect(props.sourcePaths).toEqual(['/photos/sunset.jpg'])
      expect(props.destVolumeId).toBe('root')
      // The resolver/stat path must NOT run for a recorded self-drag.
      expect(statPathsKindsSpy).not.toHaveBeenCalled()
    })

    it('an SMB-native self-drag onto local uses the recorded SMB identity (same class — no local paths)', async () => {
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'smb-server-share',
        sourcePaths: ['/dir/report.pdf', '/dir/notes.txt'],
        startedAt: 2000,
      })
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'smb-server-share', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, SMB_VOLUME],
      })

      controller.handleDrop(['/dir/report.pdf', '/dir/notes.txt'], { x: 1, y: 1 })
      await flushDrop()

      const props = showTransfer.mock.calls[0][0]
      expect(props.sourceVolumeId).toBe('smb-server-share')
      expect(props.sourcePaths).toEqual(['/dir/report.pdf', '/dir/notes.txt'])
    })

    it('a search-results self-drag (virtual id, real absolute paths) falls through to the resolver, not the recorded identity', async () => {
      // Search-results drags carry the snapshot's REAL absolute paths, which may
      // span volumes. The recorded `sourceVolumeId: 'search-results'` is a virtual
      // volume the backend can't dispatch against and isn't in the volume
      // registry, so the consume must decline it and let the resolver match each
      // absolute path to its real volume.
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'search-results',
        sourcePaths: ['/Users/x/found.txt'],
        startedAt: 5000,
      })
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'search-results', right: 'root' },
        paths: { right: '/Users/y/dest' },
        volumes: [ROOT_VOLUME], // no 'search-results' volume registered
      })

      controller.handleDrop(['/Users/x/found.txt'], { x: 1, y: 1 })
      await flushDrop()

      const props = showTransfer.mock.calls[0][0]
      // Resolver wins: the real absolute path resolves to root, not the virtual id.
      expect(props.sourceVolumeId).toBe('root')
      expect(props.sourcePaths).toEqual(['/Users/x/found.txt'])
      // The resolver path runs the kind probe; the identity path skips it.
      expect(statPathsKindsSpy).toHaveBeenCalled()
    })

    it('a local self-drag with a recorded identity is unaffected (identity matches what the resolver would say)', async () => {
      getIsDraggingFromSelfSpy.mockReturnValue(true)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'root',
        sourcePaths: [SAME_VOL_PATH_A],
        startedAt: 3000,
      })
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'ext' },
        paths: { right: EXT_VOL_PATH },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      controller.handleDrop([SAME_VOL_PATH_A], { x: 1, y: 1 })
      await flushDrop()

      const props = showTransfer.mock.calls[0][0]
      expect(props.sourceVolumeId).toBe('root')
      expect(props.sourcePaths).toEqual([SAME_VOL_PATH_A])
      expect(props.operationType).toBe('copy') // root → ext is cross-volume
    })

    it('an external drop (no self-drag, no recorded identity) keeps the resolver path', async () => {
      // Genuine Finder drop: not a self-drag, no recorded identity. The paths are
      // real local absolute paths, so the resolver runs as before.
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      getSelfDragIdentitySpy.mockReturnValue(null)
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, MTP_VOLUME],
      })

      controller.handleDrop(['mtp://dev/65537/DCIM/IMG_0001.JPG'], { x: 1, y: 1 })
      await flushDrop()

      const props = showTransfer.mock.calls[0][0]
      // Resolver matched the MTP root via longest-prefix (the pasteboard carried a
      // full mtp:// path, as a genuine external drop of such a path would).
      expect(props.sourceVolumeId).toBe('mtp-dev:65537')
      expect(props.sourcePaths).toEqual(['mtp://dev/65537/DCIM/IMG_0001.JPG'])
      expect(statPathsKindsSpy).toHaveBeenCalled()
    })

    it("an external drop hands the transfer the source volume's own spelling of each path", async () => {
      // Finder spells an accented name the way the macOS kernel mount does
      // (decomposed); a direct SMB connection stores it composed and would miss.
      // The respell runs once, here, so the scan, the transfer, and its journal
      // all carry the stored spelling.
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      getSelfDragIdentitySpy.mockReturnValue(null)
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      storedSpellingsSpy.mockResolvedValue(['/Volumes/Ext/fot\u00f3k.jpg'])
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      controller.handleDrop(['/Volumes/Ext/foto\u0301k.jpg'], { x: 1, y: 1 })
      await flushDrop()

      expect(storedSpellingsSpy).toHaveBeenCalledWith('ext', ['/Volumes/Ext/foto\u0301k.jpg'])
      const props = showTransfer.mock.calls[0][0]
      expect(props.sourcePaths).toEqual(['/Volumes/Ext/fot\u00f3k.jpg'])
    })

    it('a stale-cleared record (self-drag flag reset) falls back to the resolver, never claiming a later external drop', async () => {
      // The drag ended (resetDraggingFromSelf ran), so the flag is false even
      // though a record might linger. The consume is tied to the self-drag flag,
      // so the resolver runs for this genuine external drop.
      getIsDraggingFromSelfSpy.mockReturnValue(false)
      getSelfDragIdentitySpy.mockReturnValue({
        sourceVolumeId: 'mtp-dev:65537',
        sourcePaths: ['/photos/old.jpg'],
        startedAt: 4000,
      })
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller, showTransfer } = create({
        focusedPane: 'left',
        volumeIds: { left: 'root', right: 'root' },
        paths: { right: '/Users/x/dest' },
        volumes: [ROOT_VOLUME, EXT_VOLUME],
      })

      controller.handleDrop(['/Volumes/Ext/genuine.txt'], { x: 1, y: 1 })
      await flushDrop()

      const props = showTransfer.mock.calls[0][0]
      // Resolver wins: the real dropped path on Ext, not the stale MTP record.
      expect(props.sourceVolumeId).toBe('ext')
      expect(props.sourcePaths).toEqual(['/Volumes/Ext/genuine.txt'])
    })
  })

  describe('clearDropTargets', () => {
    it('clears the pane highlight', () => {
      resolveDropTargetSpy.mockReturnValue(paneTarget('right'))
      const { controller } = create()
      controller.handleDragOver({ x: 1, y: 1 })
      expect(controller.getDropTargetPane()).toBe('right')

      controller.clearDropTargets()
      expect(controller.getDropTargetPane()).toBeNull()
    })
  })
})
