/**
 * Tier-3 tests for `NavigationAndFileOpsSection.svelte`
 * (Behavior › Navigation & file ops).
 *
 * Labeled cards: "Navigation" (the double-click-to-parent switch, the typing mode, and Space sizing folders), "File
 * operations" (the file-extension-change radio, paste as a file, and the copy/move
 * dialog's starting "files already exist" choice), "Text editor" (which app F4
 * opens files in) and "Terminal" (which app "Open terminal here" launches), both
 * macOS-only, and "Operation log" (the retention limits). The conflict-preview/progress
 * tuning settings live in Advanced (their single home), never mirrored here.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { mount, tick } from 'svelte'
import { clearSearchIndex } from '#lib/settings/settings-search.js'
import NavigationAndFileOpsSection from './NavigationAndFileOpsSection.svelte'
import { setSetting } from '#lib/settings/settings-store.js'

const confirmMock = vi.hoisted(() =>
  // eslint-disable-next-line cmdr/no-confusable-callback-params -- mirrors the real `confirmDialog(message, title, confirmLabel)`
  vi.fn<(message: string, title?: string, confirmLabel?: string) => Promise<boolean>>(() => Promise.resolve(false)),
)
vi.mock('#lib/utils/confirm-dialog.js', () => ({ confirmDialog: confirmMock }))

/** "Use the trash" as the store holds it; the tests below flip it. */
const stored = vi.hoisted(() => ({ useTrash: true }))

vi.mock('#lib/settings/settings-store.js', () => ({
  getSetting: vi.fn((key: string) => {
    if (key === 'fileOperations.allowFileExtensionChanges') return 'ask'
    if (key === 'fileOperations.defaultConflictPolicy') return 'stop'
    if (key === 'behavior.doubleClickPaneNavigatesToParent') return true
    if (key === 'fileOperations.useTrash') return stored.useTrash
    if (key === 'behavior.textEditorApp') return 'system'
    if (key === 'behavior.openTerminalHereApp') return 'com.apple.Terminal'
    if (key === 'operationLog.enabled') return true
    if (key === 'operationLog.maxAge') return 0
    if (key === 'operationLog.maxSize') return 3221225472
    return undefined
  }),
  setSetting: vi.fn(() => Promise.resolve()),
  resetSetting: vi.fn(),
  isModified: vi.fn(() => false),
  onSpecificSettingChange: vi.fn(() => () => {}),
  onSettingChange: vi.fn(() => () => {}),
}))

// macOS by default (the platform at module load; the capabilities per test, below).
vi.hoisted(() => vi.stubGlobal('__CMDR_PLATFORM__', 'macos'))

// The Text editor and Terminal rows ask the backend which apps are on this Mac on
// mount. The Show in Finder card asks macOS too; `null` keeps it hidden here.
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  listTextEditors: vi.fn(() =>
    Promise.resolve({
      data: { defaultAppName: 'TextEdit', defaultAppIcon: null, apps: [], chosenId: 'system' },
      timedOut: false,
    }),
  ),
  listTerminalApps: vi.fn(() =>
    Promise.resolve({
      data: {
        apps: [{ id: 'com.apple.Terminal', displayName: 'Terminal', icon: null, isRunning: false }],
        chosenId: 'com.apple.Terminal',
        defaultId: 'com.apple.Terminal',
      },
      timedOut: false,
    }),
  ),
  getRevealHandlerState: vi.fn(() => Promise.resolve(null)),
}))

async function mountSection(searchQuery = ''): Promise<HTMLDivElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(NavigationAndFileOpsSection, { target, props: { searchQuery } })
  await tick()
  return target
}

function cardLabels(target: HTMLElement): string[] {
  return Array.from(target.querySelectorAll('.section-card-label')).map((el) => el.textContent.trim())
}

function labelFors(target: HTMLElement): (string | null)[] {
  return Array.from(target.querySelectorAll('label.setting-label')).map((el) => el.getAttribute('for'))
}

beforeEach(() => {
  withCapabilities('textEditorChoice', 'openTerminalHere')
  // The index drops capability-gated settings without their capability, and it memoizes.
  clearSearchIndex()
})

describe('NavigationAndFileOpsSection', () => {
  it('renders Navigation, File operations, Text editor, Terminal, and Operation log cards in that order', async () => {
    const target = await mountSection()
    expect(cardLabels(target)).toEqual(['Navigation', 'File operations', 'Text editor', 'Terminal', 'Operation log'])
    target.remove()
  })

  it('renders neither the Text editor nor the Terminal card where the OS offers neither', async () => {
    withCapabilities()
    const target = await mountSection()
    expect(cardLabels(target)).toEqual(['Navigation', 'File operations', 'Operation log'])
    const fors = labelFors(target)
    expect(fors).not.toContain('behavior.textEditorApp')
    expect(fors).not.toContain('behavior.openTerminalHereApp')
    target.remove()
  })

  it('puts each setting in its card', async () => {
    const target = await mountSection()
    const fors = labelFors(target)
    expect(fors).toContain('behavior.doubleClickPaneNavigatesToParent')
    expect(fors).toContain('fileOperations.allowFileExtensionChanges')
    expect(fors).toContain('fileOperations.defaultConflictPolicy')
    expect(fors).toContain('fileOperations.runInBackground')
    expect(fors).toContain('fileOperations.useTrash')
    expect(fors).toContain('fileOperations.undatedOriginals')
    expect(fors).toContain('behavior.textEditorApp')
    expect(fors).toContain('behavior.openTerminalHereApp')
    expect(fors).toContain('operationLog.enabled')
    expect(fors).toContain('operationLog.maxAge')
    expect(fors).toContain('operationLog.maxSize')
    target.remove()
  })

  it('holds the typing mode and Space-sizes-folders rows in the Navigation card', async () => {
    const target = await mountSection()
    const navigation = Array.from(target.querySelectorAll('section.section-card-wrap')).find(
      (card) => card.querySelector('.section-card-label')?.textContent.trim() === 'Navigation',
    )
    const fors = Array.from(navigation?.querySelectorAll('label.setting-label') ?? []).map((el) =>
      el.getAttribute('for'),
    )
    expect(fors).toEqual([
      'behavior.doubleClickPaneNavigatesToParent',
      'fileExplorer.typeToJump.mode',
      'listing.spaceCalculatesFolderSize',
    ])
    target.remove()
  })

  it('surfaces the Navigation card under a search for the quick filter', async () => {
    const target = await mountSection('filter')
    expect(cardLabels(target)).toContain('Navigation')
    expect(labelFors(target)).toContain('fileExplorer.typeToJump.mode')
    target.remove()
  })

  it('surfaces the Text editor card under a search for an editor', async () => {
    const target = await mountSection('Sublime Text')
    expect(cardLabels(target)).toEqual(['Text editor'])
    target.remove()
  })

  it('surfaces the Terminal card under a search for a terminal app', async () => {
    const target = await mountSection('Ghostty')
    expect(cardLabels(target)).toEqual(['Terminal'])
    target.remove()
  })

  it('does not render the former Advanced mirror rows', async () => {
    const target = await mountSection()
    const fors = labelFors(target)
    expect(fors).not.toContain('fileOperations.maxConflictsToShow')
    expect(fors).not.toContain('fileOperations.progressUpdateInterval')
    target.remove()
  })

  it('hides every card when the search matches nothing on this page', async () => {
    const target = await mountSection('zzznomatch')
    expect(target.querySelectorAll('.section-card')).toHaveLength(0)
    target.remove()
  })

  it('shows only the matching card under a scoped search', async () => {
    const target = await mountSection('double-click')
    expect(cardLabels(target)).toEqual(['Navigation'])
    target.remove()
  })

  it('surfaces the File operations card under a search for the conflict choice', async () => {
    const target = await mountSection('overwrite')
    expect(cardLabels(target)).toEqual(['File operations'])
    expect(labelFors(target)).toEqual(['fileOperations.defaultConflictPolicy'])
    target.remove()
  })

  it('surfaces the trash switch in the File operations card under a search for deleting for good', async () => {
    const target = await mountSection('for good')
    expect(cardLabels(target)).toContain('File operations')
    expect(labelFors(target)).toContain('fileOperations.useTrash')
    target.remove()
  })

  it('surfaces the Operation log card under a retention search', async () => {
    const target = await mountSection('retention')
    expect(cardLabels(target)).toEqual(['Operation log'])
    target.remove()
  })
})

/** Turning "Use the trash" off is the one switch that makes later deletes irreversible, so it asks first. */
describe('the "Use the trash" switch', () => {
  const TURN_OFF_WARNING =
    'With the trash off, Delete removes files for good. You can’t get them back: Undo and Rollback can’t restore them either. Cmdr still asks before each delete.'

  function trashSwitch(target: HTMLElement): HTMLInputElement {
    const input = target.querySelector<HTMLInputElement>('[id="setting-fileOperations.useTrash"] input')
    if (!input) throw new Error('no switch in the "Use the trash" row')
    return input
  }

  async function flip(target: HTMLElement): Promise<void> {
    trashSwitch(target).click()
    for (let i = 0; i < 5; i++) await tick()
  }

  beforeEach(() => {
    stored.useTrash = true
    confirmMock.mockClear()
    vi.mocked(setSetting).mockClear()
  })

  it('says under the row that nothing brings deleted files back, Undo included', async () => {
    const target = await mountSection()
    const row = target.querySelector('[id="setting-fileOperations.useTrash"]')
    expect(row?.textContent).toContain('nothing brings them back, not even Undo')
    target.remove()
  })

  it('warns before turning the trash off, and stores nothing on Cancel', async () => {
    const target = await mountSection()
    await flip(target)

    expect(confirmMock).toHaveBeenCalledWith(TURN_OFF_WARNING, 'Turn off the trash?', 'Turn off')
    expect(setSetting).not.toHaveBeenCalled()
    expect(trashSwitch(target).checked).toBe(true)
    target.remove()
  })

  it('turns the trash off once the person agrees', async () => {
    confirmMock.mockResolvedValueOnce(true)
    const target = await mountSection()
    await flip(target)

    expect(setSetting).toHaveBeenCalledWith('fileOperations.useTrash', false)
    target.remove()
  })

  it('keeps the trash when the question can’t be shown', async () => {
    confirmMock.mockRejectedValueOnce(new Error('no dialog'))
    const target = await mountSection()
    await flip(target)

    expect(setSetting).not.toHaveBeenCalled()
    expect(trashSwitch(target).checked).toBe(true)
    target.remove()
  })

  it('turns the trash back on without asking', async () => {
    stored.useTrash = false
    const target = await mountSection()
    await flip(target)

    expect(confirmMock).not.toHaveBeenCalled()
    expect(setSetting).toHaveBeenCalledWith('fileOperations.useTrash', true)
    target.remove()
  })
})
