/**
 * Unit coverage for the arg-carrying dispatch shape.
 *
 * `view.setMode` is the first command that carries typed args (`{ pane, mode }`).
 * This pins that `handleCommandExecute('view.setMode', ctx, args)` reaches the
 * right per-pane primitive (`setViewModeFromMenu`) with the args intact — the
 * native-menu `view-mode-changed` event's path onto the bus. The routes file has
 * no coverage gate, so this is a behavioral guard, not a coverage filler.
 */
import { describe, it, expect, vi, beforeEach, afterEach, onTestFinished } from 'vitest'

// `getAppLogger('user-action')` runs at module top-level in command-dispatch,
// and the dispatch preamble fires `record_breadcrumb` via `invoke`. Mock both so
// the import is side-effect-free and the breadcrumb IPC is a no-op.
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ info: vi.fn(), debug: vi.fn(), warn: vi.fn(), error: vi.fn() }),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }))
// The capability guard reads the focused pane's volume id; `getVolumeId` is a
// reconfigurable mock so each test picks the kind (`local` keeps dispatch flowing
// to the handler; `search-results` / `network` exercise the guard).
const getVolumeId = vi.fn<() => string>(() => 'local')
vi.mock('#lib/file-explorer/pane/focused-pane-reads.js', () => ({
  getFocusedPaneVolumeId: () => getVolumeId(),
  getFocusedPanePath: () => '/Users/test',
}))
// `capabilitiesFor` resolves a real volumeId's fsType/category from the store;
// the virtual ids (`search-results` / `network`) short-circuit before this. An
// empty store makes `local` fall to the listable default (canWrite: true).
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))
const addToast = vi.fn()
vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: (...args: unknown[]) => {
    addToast(...args)
  },
}))

const openSettingsWindow = vi.fn()
vi.mock('#lib/settings/settings-window.js', () => ({
  openSettingsWindow: (...args: unknown[]) => {
    openSettingsWindow(...args)
    return Promise.resolve()
  },
}))

const openOperationLog = vi.fn()
vi.mock('#lib/operation-log/operation-log-trigger.svelte.js', () => ({
  openOperationLog: (...args: unknown[]) => {
    openOperationLog(...args)
    return Promise.resolve()
  },
}))

import { handleCommandExecute, type CommandDispatchContext } from './command-dispatch'
import { _resetDedupForTests } from './dispatch-dedup'
import { noteMouseGesture, _resetGestureCopyGuardForTests } from './gesture-copy-guard'
import { claimMenuCommand } from '#lib/commands/menu-claims.js'
import type { DialogsOnScreen, DispatchSource } from './command-dispatch-context'
import { searchResultsNotAFolderToast } from '#lib/search/capabilities.js'
import type { ExplorerAPI } from './explorer-api'

const NOTHING_OPEN: DialogsOnScreen = { dialogOpen: false, paletteOpen: false }
const DIALOG_OPEN: DialogsOnScreen = { dialogOpen: true, paletteOpen: false }

function makeCtx(
  explorer: Partial<ExplorerAPI>,
  { source = 'palette', onScreen = NOTHING_OPEN }: { source?: DispatchSource; onScreen?: DialogsOnScreen } = {},
): CommandDispatchContext {
  return {
    getExplorer: () => explorer as ExplorerAPI,
    dialogs: {
      showCommandPalette: vi.fn(),
      showSearchDialog: vi.fn(),
      showGoToPathDialog: vi.fn(),
      showAboutWindow: vi.fn(),
      showLicenseKeyDialog: vi.fn(),
      showSelectionDialog: vi.fn(),
      showMultiRename: vi.fn(),
      showSynchronizeFolders: vi.fn(),
      openOnboarding: vi.fn(),
    },
    source,
    getDialogsOnScreen: () => onScreen,
  }
}

/**
 * The dialog gate in the core. Before it, only the keyboard road knew about dialogs, so a
 * native-menu accelerator (⌘T, ⌘W, ⌘K) reached its handler behind an open one.
 */
describe('handleCommandExecute — the dialog gate', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    getVolumeId.mockReturnValue('local')
  })

  it('refuses a pane command from the native menu while a dialog is up', async () => {
    const newTab = vi.fn(() => true)
    await handleCommandExecute('tab.new', makeCtx({ newTab }, { source: 'menu', onScreen: DIALOG_OPEN }))
    expect(newTab).not.toHaveBeenCalled()
  })

  it('runs the same command from the native menu with nothing open', async () => {
    const newTab = vi.fn(() => true)
    await handleCommandExecute('tab.new', makeCtx({ newTab }, { source: 'menu', onScreen: NOTHING_OPEN }))
    expect(newTab).toHaveBeenCalledOnce()
  })

  it('runs Settings over a dialog, since it opens its own window', async () => {
    await handleCommandExecute('app.settings', makeCtx({}, { source: 'menu', onScreen: DIALOG_OPEN }))
    expect(openSettingsWindow).toHaveBeenCalledOnce()
  })

  it('lets MCP through, since its tools answer for themselves', async () => {
    const newTab = vi.fn(() => true)
    await handleCommandExecute('tab.new', makeCtx({ newTab }, { source: 'mcp', onScreen: DIALOG_OPEN }))
    expect(newTab).toHaveBeenCalledOnce()
  })

  it("doesn't count the palette against its own row", async () => {
    const newTab = vi.fn(() => true)
    const onScreen: DialogsOnScreen = { dialogOpen: false, paletteOpen: true }
    await handleCommandExecute('tab.new', makeCtx({ newTab }, { source: 'palette', onScreen }))
    expect(newTab).toHaveBeenCalledOnce()
  })
})

/** The usage count: every command that ran says how it was triggered, and only those. */
describe('handleCommandExecute — the usage count', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    getVolumeId.mockReturnValue('local')
  })

  async function countsSent(): Promise<unknown[]> {
    const { invoke } = await import('@tauri-apps/api/core')
    return vi
      .mocked(invoke)
      .mock.calls.filter(([command]) => command === 'record_command_use')
      .map(([, args]) => args)
  }

  it('counts a command that ran, with its road as the trigger', async () => {
    await handleCommandExecute('tab.new', makeCtx({ newTab: vi.fn(() => true) }, { source: 'contextMenu' }))
    expect(await countsSent()).toEqual([{ commandId: 'tab.new', trigger: 'context_menu', caller: null }])
  })

  it('names who asked for an MCP command whose tool said', async () => {
    const openCopyDialog = vi.fn(() => Promise.resolve())
    await handleCommandExecute('file.copy', makeCtx({ openCopyDialog }, { source: 'mcp' }), { initiator: 'agent' })
    expect(await countsSent()).toEqual([{ commandId: 'file.copy', trigger: 'mcp', caller: 'agent' }])
  })

  it("doesn't count a command a gate refused", async () => {
    await handleCommandExecute(
      'tab.new',
      makeCtx({ newTab: vi.fn(() => true) }, { source: 'menu', onScreen: DIALOG_OPEN }),
    )
    expect(await countsSent()).toEqual([])
  })
})

/**
 * A dialog that owns a key the native menu also binds (the Multi-rename sheet's F2, which
 * is File > Rename's accelerator) claims that menu command while it's open, so the
 * accelerator reaches the dialog wherever AppKit takes the key before the webview.
 */
describe("handleCommandExecute — a dialog's claim on a menu command", () => {
  let release: () => void = () => {}
  beforeEach(() => {
    vi.clearAllMocks()
    _resetDedupForTests()
    getVolumeId.mockReturnValue('local')
  })
  afterEach(() => {
    release()
  })

  it('hands the menu road’s command to the claim, past the dialog gate, instead of its handler', async () => {
    const claim = vi.fn()
    release = claimMenuCommand('file.rename', claim)
    const startRename = vi.fn()
    await handleCommandExecute('file.rename', makeCtx({ startRename }, { source: 'menu', onScreen: DIALOG_OPEN }))
    expect(claim).toHaveBeenCalledOnce()
    expect(startRename).not.toHaveBeenCalled()
  })

  it('leaves the other roads to the command itself', async () => {
    const claim = vi.fn()
    release = claimMenuCommand('file.rename', claim)
    const startRename = vi.fn()
    await handleCommandExecute('file.rename', makeCtx({ startRename }, { source: 'palette' }))
    expect(claim).not.toHaveBeenCalled()
    expect(startRename).toHaveBeenCalledOnce()
  })

  it('runs the command as before once the claim is released', async () => {
    release = claimMenuCommand('file.rename', vi.fn())
    release()
    const startRename = vi.fn()
    await handleCommandExecute('file.rename', makeCtx({ startRename }, { source: 'menu' }))
    expect(startRename).toHaveBeenCalledOnce()
  })
})

describe('handleCommandExecute — view.setMode (arg-carrying dispatch)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('fromMenu: true routes to setViewModeFromMenu, not setViewMode', async () => {
    const setViewModeFromMenu = vi.fn()
    const setViewMode = vi.fn()
    const ctx = makeCtx({ setViewModeFromMenu, setViewMode })

    await handleCommandExecute('view.setMode', ctx, { pane: 'right', mode: 'brief', fromMenu: true })

    expect(setViewModeFromMenu).toHaveBeenCalledExactlyOnceWith('right', 'brief')
    // The menu already toggled its CheckMenuItem, so the focused-pane setter
    // (which would push menu state) must NOT run.
    expect(setViewMode).not.toHaveBeenCalled()
  })

  it('fromMenu: false routes to setViewMode (the MCP path that pushes menu state)', async () => {
    const setViewModeFromMenu = vi.fn()
    const setViewMode = vi.fn()
    const ctx = makeCtx({ setViewModeFromMenu, setViewMode })

    await handleCommandExecute('view.setMode', ctx, { pane: 'left', mode: 'full', fromMenu: false })

    // `setViewMode(mode, pane)` — note arg order — pushes the menu state since
    // nothing toggled it (the MCP `set_view_mode` tool's byte-identical path).
    expect(setViewMode).toHaveBeenCalledExactlyOnceWith('full', 'left')
    expect(setViewModeFromMenu).not.toHaveBeenCalled()
  })
})

/**
 * The capability guard (`blockedByCapabilities`): destination-side ops are blocked
 * on a `search-results` pane (with the L10 toast), allowed on a `local` pane, and
 * — the PR3 edge — silently allowed-through on a `network` pane (its caps are also
 * false, but the toast is search-results-only; network historically fell through
 * to the explorer no-op). The blocked set is paste / pasteAsMove / newFolder /
 * newFile / rename; copy/move/delete (source ops) stay enabled on every kind.
 */
describe('handleCommandExecute — blockedByCapabilities (search-results / network guard)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    getVolumeId.mockReturnValue('local')
  })

  /** A ctx whose explorer records whether each guarded destination op ran. */
  function makeGuardCtx() {
    const pasteFromClipboard = vi.fn()
    const openNewFolderDialog = vi.fn()
    const openNewFileDialog = vi.fn()
    const startRename = vi.fn()
    // Off the Servers list: Rename there is "Edit server…" (`servers-row-edit.test.ts`).
    const getFocusedPaneServerRow = () => Promise.resolve(null)
    const ctx = makeCtx({
      pasteFromClipboard,
      openNewFolderDialog,
      openNewFileDialog,
      startRename,
      getFocusedPaneServerRow,
    })
    return { ctx, pasteFromClipboard, openNewFolderDialog, openNewFileDialog, startRename }
  }

  it('blocks each destination-side id on a search-results pane and toasts the L10 string', async () => {
    getVolumeId.mockReturnValue('search-results')

    for (const id of ['edit.paste', 'edit.pasteAsMove', 'file.newFolder', 'file.newFile', 'file.rename'] as const) {
      addToast.mockClear()
      const g = makeGuardCtx()
      const ranBy = {
        'edit.paste': g.pasteFromClipboard,
        'edit.pasteAsMove': g.pasteFromClipboard,
        'file.newFolder': g.openNewFolderDialog,
        'file.newFile': g.openNewFileDialog,
        'file.rename': g.startRename,
      }[id]

      await handleCommandExecute(id, g.ctx)

      expect(ranBy, `${id} must be blocked before the explorer call`).not.toHaveBeenCalled()
      // The exact string, byte-for-byte.
      expect(addToast, `${id} must surface the toast`).toHaveBeenCalledExactlyOnceWith(
        searchResultsNotAFolderToast(),
        expect.objectContaining({
          level: 'info',
          timeoutMs: 15_000,
        }),
      )
    }
  })

  it('keeps source-side ops enabled on a search-results pane (canBeSource: true)', async () => {
    getVolumeId.mockReturnValue('search-results')
    const openCopyDialog = vi.fn()
    const openMoveDialog = vi.fn()
    const openDeleteDialog = vi.fn()
    const ctx = makeCtx({ openCopyDialog, openMoveDialog, openDeleteDialog })

    await handleCommandExecute('file.copy', ctx)
    await handleCommandExecute('file.move', ctx)
    await handleCommandExecute('file.delete', ctx)

    expect(openCopyDialog).toHaveBeenCalledOnce()
    expect(openMoveDialog).toHaveBeenCalledOnce()
    expect(openDeleteDialog).toHaveBeenCalledOnce()
    expect(addToast).not.toHaveBeenCalled()
  })

  it('allows each destination-side id on a local pane (no toast, explorer runs)', async () => {
    getVolumeId.mockReturnValue('local')
    const g = makeGuardCtx()

    await handleCommandExecute('edit.paste', g.ctx)
    await handleCommandExecute('file.newFolder', g.ctx)
    await handleCommandExecute('file.rename', g.ctx)

    expect(g.pasteFromClipboard).toHaveBeenCalledOnce()
    expect(g.openNewFolderDialog).toHaveBeenCalledOnce()
    expect(g.startRename).toHaveBeenCalledOnce()
    expect(addToast).not.toHaveBeenCalled()
  })

  it('exempts edit.paste into a focused text input, even on a search-results pane', async () => {
    // Pasting into a dialog's text field is a TEXT op: the pane behind it is
    // irrelevant, so neither the block nor the toast may fire. Before the modal
    // keydown fix WebKit's native paste papered over this; now the dispatch is
    // the only actor, so a block here would swallow the paste entirely.
    getVolumeId.mockReturnValue('search-results')
    const input = document.createElement('input')
    document.body.appendChild(input)
    input.focus()
    const g = makeGuardCtx()

    await handleCommandExecute('edit.paste', g.ctx)

    expect(addToast).not.toHaveBeenCalled()
    // The handler took its own text-input branch, so the pane paste never ran.
    expect(g.pasteFromClipboard).not.toHaveBeenCalled()
    input.remove()
  })

  it('neither moves nor toasts on edit.pasteAsMove from the menu with a text input focused (it moves nothing there)', async () => {
    getVolumeId.mockReturnValue('search-results')
    const input = document.createElement('input')
    document.body.appendChild(input)
    input.focus()
    onTestFinished(() => {
      input.remove()
    })
    const g = makeGuardCtx()

    await handleCommandExecute('edit.pasteAsMove', { ...g.ctx, source: 'menu' })

    expect(g.pasteFromClipboard).not.toHaveBeenCalled()
    expect(addToast).not.toHaveBeenCalled()
  })

  it('does NOT toast on a network pane and falls through to the explorer (PR3 byte-identical silence)', async () => {
    // network caps are also false for these ops, but the toast is search-results
    // only; the old string-compare guard never fired on network, so the keystroke
    // historically fell through to the explorer call (which no-ops deep down).
    getVolumeId.mockReturnValue('network')
    const g = makeGuardCtx()

    await handleCommandExecute('edit.paste', g.ctx)

    expect(addToast).not.toHaveBeenCalled()
    expect(g.pasteFromClipboard).toHaveBeenCalledOnce()
    // `file.rename` there is "Edit server…" (`servers-row-edit.test.ts`), and F7 "Add server"
    // (`file-handlers.servers-list.test.ts`), ❌ not the explorer's rename or New folder.
  })
})

/**
 * A selection utility (PopClip-style) posts a synthetic ⌘C right after a double-click or a
 * window drag, which put the cursor file on the clipboard and toasted "1 file copied"
 * (ERR-YTH9K). A FILE-scope copy is ignored for a moment after such a gesture; a text copy and
 * a copy from any road a keystroke can't take still run.
 */
describe('handleCommandExecute — edit.copy right after a mouse gesture', () => {
  beforeEach(() => {
    _resetDedupForTests()
    _resetGestureCopyGuardForTests()
    getVolumeId.mockReturnValue('local')
  })

  it.each(['menu', 'keyboard'] as const)(
    'leaves the clipboard alone when the %s road copies files right after a double-click',
    async (source) => {
      const copyToClipboard = vi.fn(() => Promise.resolve())
      noteMouseGesture('doubleClick')
      await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source }))
      expect(copyToClipboard).not.toHaveBeenCalled()
    },
  )

  it('leaves the clipboard alone right after a window drag', async () => {
    const copyToClipboard = vi.fn(() => Promise.resolve())
    noteMouseGesture('windowDrag')
    await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source: 'menu' }))
    expect(copyToClipboard).not.toHaveBeenCalled()
  })

  it('copies files as usual with no recent gesture', async () => {
    const copyToClipboard = vi.fn(() => Promise.resolve())
    await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source: 'menu' }))
    expect(copyToClipboard).toHaveBeenCalledOnce()
  })

  it('copies files from the palette right after a double-click', async () => {
    const copyToClipboard = vi.fn(() => Promise.resolve())
    noteMouseGesture('doubleClick')
    await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source: 'palette' }))
    expect(copyToClipboard).toHaveBeenCalledOnce()
  })

  it('still copies selected text right after a double-click (the text-scope copy is untouched)', async () => {
    const copyToClipboard = vi.fn(() => Promise.resolve())
    const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined)
    onTestFinished(() => {
      writeText.mockRestore()
    })
    const p = document.createElement('p')
    p.textContent = 'some selected words'
    document.body.appendChild(p)
    const range = document.createRange()
    range.selectNodeContents(p)
    window.getSelection()?.removeAllRanges()
    window.getSelection()?.addRange(range)
    onTestFinished(() => {
      window.getSelection()?.removeAllRanges()
      p.remove()
    })

    noteMouseGesture('doubleClick')
    await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source: 'menu' }))

    expect(writeText).toHaveBeenCalledExactlyOnceWith('some selected words')
    expect(copyToClipboard).not.toHaveBeenCalled()
  })

  it('still copies from a focused text field right after a double-click', async () => {
    const copyToClipboard = vi.fn(() => Promise.resolve())
    const execCommand = vi.fn()
    ;(document as unknown as { execCommand: unknown }).execCommand = execCommand
    const input = document.createElement('input')
    document.body.appendChild(input)
    input.focus()
    onTestFinished(() => {
      input.remove()
    })

    noteMouseGesture('doubleClick')
    await handleCommandExecute('edit.copy', makeCtx({ copyToClipboard }, { source: 'menu' }))

    expect(execCommand).toHaveBeenCalledExactlyOnceWith('copy')
    expect(copyToClipboard).not.toHaveBeenCalled()
  })
})

/**
 * Undo (⌘Z, Ctrl+Z, macOS's Edit > Undo) opens the operation log so a person picks what to roll
 * back, and ❌ never undoes a file operation by itself ("a sudden undo is a lot worse than having
 * to click one more", David, 2026-12-09). A focused text field keeps it as its own text undo: on
 * macOS the menu's Undo fires before the field sees the key, so this handler is its only road.
 */
describe('handleCommandExecute — edit.undo', () => {
  beforeEach(() => {
    _resetDedupForTests()
    openOperationLog.mockClear()
    getVolumeId.mockReturnValue('local')
  })

  function focusInput(): void {
    const input = document.createElement('input')
    document.body.appendChild(input)
    input.focus()
    onTestFinished(() => {
      input.remove()
    })
  }

  function stubExecCommand(): ReturnType<typeof vi.fn> {
    const execCommand = vi.fn()
    ;(document as unknown as { execCommand: unknown }).execCommand = execCommand
    return execCommand
  }

  it.each(['menu', 'keyboard'] as const)('opens the operation log from the %s outside a text field', async (source) => {
    const execCommand = stubExecCommand()
    await handleCommandExecute('edit.undo', makeCtx({}, { source }))
    expect(openOperationLog).toHaveBeenCalledExactlyOnceWith({ startAt: 'newestRollbackable' })
    expect(execCommand).not.toHaveBeenCalled()
  })

  it('leaves the log’s own command opening it at the top', async () => {
    await handleCommandExecute('log.operationLog', makeCtx({}, { source: 'keyboard' }))
    expect(openOperationLog).toHaveBeenCalledExactlyOnceWith()
  })

  it('undoes the focused field’s text and leaves the operation log shut', async () => {
    const execCommand = stubExecCommand()
    focusInput()
    await handleCommandExecute('edit.undo', makeCtx({}, { source: 'menu' }))
    expect(execCommand).toHaveBeenCalledExactlyOnceWith('undo')
    expect(openOperationLog).not.toHaveBeenCalled()
  })

  it('undoes the text of a field inside a dialog', async () => {
    const execCommand = stubExecCommand()
    focusInput()
    await handleCommandExecute('edit.undo', makeCtx({}, { source: 'menu', onScreen: DIALOG_OPEN }))
    expect(execCommand).toHaveBeenCalledExactlyOnceWith('undo')
    expect(openOperationLog).not.toHaveBeenCalled()
  })

  it('does nothing over a dialog outside a text field, the open operation log included', async () => {
    const execCommand = stubExecCommand()
    await handleCommandExecute('edit.undo', makeCtx({}, { source: 'menu', onScreen: DIALOG_OPEN }))
    expect(openOperationLog).not.toHaveBeenCalled()
    expect(execCommand).not.toHaveBeenCalled()
  })
})
