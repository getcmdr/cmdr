/**
 * #2260: an agent asked `select` for `list.txt` in a folder that was changing, and `plan.txt`
 * got selected, with an OK. A tool that turns a name into a row acts on that file or answers
 * with an error, whatever the folder does between the lookup and the write.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { PaneAccess } from './pane-access'
import type { FilePaneAPI } from './types'
import { createBusyFolder, type FolderChange } from './listing/busy-folder.test-fixtures'

const ipc = vi.hoisted(() => ({ findFileIndex: vi.fn(), findFileIndices: vi.fn(), getSelectionSnapshot: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', async () => ({
  asListingLookupError: (
    await vi.importActual<typeof import('#lib/tauri-commands/listing-gone.js')>('#lib/tauri-commands/listing-gone.js')
  ).asListingLookupError,
  ...ipc,
}))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: vi.fn() }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ error: vi.fn(), warn: vi.fn(), info: vi.fn(), debug: vi.fn() }),
}))

import { createPaneCommands } from './pane-commands'

type Commands = ReturnType<typeof createPaneCommands>

const NAMES = ['draft.txt', 'kept.txt', 'list.txt', 'plan.txt', 'zebra.txt']

function setup(options: Partial<Parameters<typeof createBusyFolder>[0]> = {}) {
  const folder = createBusyFolder({ names: NAMES, hasParent: true, ...options })
  ipc.findFileIndex.mockImplementation(folder.findFileIndex)
  ipc.findFileIndices.mockImplementation(folder.findFileIndices)
  ipc.getSelectionSnapshot.mockImplementation(folder.getSelectionSnapshot)
  const syncStateToMcpNow = vi.fn(() => Promise.resolve(true))
  const ref = {
    ...folder.pane,
    whenLoadSettles: () => Promise.resolve(),
    trailingRowIndexNamed: () => null,
    syncStateToMcpNow,
  } as unknown as FilePaneAPI
  const access = { getPaneRef: () => ref, getShowHiddenFiles: () => true } as unknown as PaneAccess
  const commands = createPaneCommands(access, {} as Parameters<typeof createPaneCommands>[1])
  return { folder, ref, commands, syncStateToMcpNow }
}

/** Runs `work` through every retry wait. */
async function finishing<T>(work: Promise<T>): Promise<T> {
  const settled = work.then(
    (value) => ({ value }),
    (error: unknown) => ({ error }),
  )
  await vi.advanceTimersByTimeAsync(10_000)
  const outcome = await settled
  if ('error' in outcome) throw outcome.error
  return outcome.value
}

beforeEach(() => {
  vi.useFakeTimers()
})
afterEach(() => {
  vi.useRealTimers()
  vi.clearAllMocks()
})

const CHANGES: [string, FolderChange][] = [
  ['a file appears above it', { insert: 'aardvark.txt' }],
  ['a file above it goes', { remove: 'draft.txt' }],
]
const HEARD = ['atOnce', 'afterRefusal'] as const
const CASES = CHANGES.flatMap(([what, change]) => HEARD.map((paneHears) => ({ what, change, paneHears })))

describe('select by name in a changing folder', () => {
  it.each(CASES)('replaces with the named file when $what (pane hears $paneHears)', async ({ change, paneHears }) => {
    const { folder, commands, syncStateToMcpNow } = setup({ paneHears, selected: ['zebra.txt'] })
    folder.changeDuring([change])
    await finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'replace'))
    expect(folder.selectedNames()).toEqual(['list.txt'])
    expect(syncStateToMcpNow).toHaveBeenCalledOnce()
  })

  it.each(CASES)('adds the named file to what is selected when $what (pane hears $paneHears)', async (row) => {
    const { folder, commands } = setup({ paneHears: row.paneHears, selected: ['kept.txt', 'zebra.txt'] })
    folder.changeDuring([row.change])
    await finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'add'))
    expect(folder.selectedNames().sort()).toEqual(['kept.txt', 'list.txt', 'zebra.txt'])
  })

  it.each(CASES)('takes only the named file out when $what (pane hears $paneHears)', async (row) => {
    const { folder, commands } = setup({ paneHears: row.paneHears, selected: ['kept.txt', 'list.txt', 'zebra.txt'] })
    folder.changeDuring([row.change])
    await finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'subtract'))
    expect(folder.selectedNames().sort()).toEqual(['kept.txt', 'zebra.txt'])
  })

  it.each(['replace', 'add', 'subtract'] as const)(
    'ends in an error and leaves the selection alone when the rows never hold still (%s)',
    async (mode) => {
      const { folder, commands } = setup({ selected: ['kept.txt', 'list.txt'] })
      folder.changeDuring('endless')
      await expect(finishing(commands.handleMcpSelectNames('left', ['list.txt'], mode))).rejects.toThrow()
      expect(folder.selectedNames().sort()).toEqual(['kept.txt', 'list.txt'])
      expect(folder.lookups()).toBeGreaterThan(1)
    },
  )

  it('answers with an error when the mirror a follow-up tool reads could not be trusted', async () => {
    const { commands, syncStateToMcpNow } = setup()
    syncStateToMcpNow.mockResolvedValue(false)
    await expect(finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'replace'))).rejects.toThrow()
  })

  it('names a file that went away meanwhile as missing', async () => {
    const { folder, commands } = setup({ selected: ['kept.txt'] })
    folder.changeDuring([{ remove: 'list.txt' }])
    await expect(finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'replace'))).rejects.toThrow(
      'Not found in the left pane: list.txt',
    )
    expect(folder.selectedNames()).toEqual(['kept.txt'])
  })

  it('never looks the name up in another folder the pane walked to', async () => {
    const { folder, commands } = setup()
    ipc.findFileIndices.mockImplementation((...args: Parameters<typeof folder.findFileIndices>) => {
      const answer = folder.findFileIndices(...args)
      folder.leave()
      return answer
    })
    await expect(finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'replace'))).rejects.toThrow()
    expect(ipc.findFileIndices).toHaveBeenCalledOnce()
    expect(folder.selectedNames()).toEqual([])
  })

  it('says a name every object answers to is missing, never selects a row for it', async () => {
    const { commands } = setup()
    await expect(finishing(commands.handleMcpSelectNames('left', ['toString'], 'replace'))).rejects.toThrow(
      'Not found in the left pane: toString',
    )
  })
})

describe('select while the pane re-sorts', () => {
  const EVERYTHING = ['draft.txt', 'kept.txt', 'list.txt', 'plan.txt', 'zebra.txt']
  it.each([
    ['by name', (c: Commands) => c.handleMcpSelectNames('left', ['list.txt'], 'replace'), ['list.txt']],
    ['by index', (c: Commands) => c.handleMcpSelect('left', 3, 1, 'replace'), ['list.txt']],
    ['everything', (c: Commands) => c.handleMcpSelect('left', 0, 'all', 'replace'), EVERYTHING],
    ['nothing', (c: Commands) => c.handleMcpSelect('left', 0, 0, 'replace'), []],
  ])('keeps what it selected (%s): the re-sort lands with the selection it was sent', async (_what, select, left) => {
    const { folder, commands } = setup({ selected: ['kept.txt'] })
    folder.resortFor(250)
    await finishing(select(commands))
    expect(folder.selectedNames()).toEqual(left)
  })

  it('selects everything again when a re-sort started under the first try', async () => {
    const { folder, ref, commands } = setup({ selected: ['kept.txt'] })
    const selectAll = folder.pane.selectAll
    ref.selectAll = vi.fn(selectAll).mockImplementationOnce(() => {
      folder.resortFor(50)
      return selectAll()
    })
    await finishing(commands.handleMcpSelect('left', 0, 'all', 'replace'))
    expect(folder.selectedNames()).toEqual(EVERYTHING)
  })

  it.each([
    ['by index', (c: Commands) => c.handleMcpSelect('left', 3, 1, 'replace')],
    ['nothing', (c: Commands) => c.handleMcpSelect('left', 0, 0, 'replace')],
  ])('refuses with a token when the re-sort outlasts the tool (%s)', async (_what, select) => {
    const { folder, commands } = setup({ selected: ['kept.txt'] })
    folder.resortFor(8000)
    await expect(finishing(select(commands))).rejects.toMatchObject({ refusal: 'rowsUnsettled' })
    expect(folder.selectedNames()).toEqual(['kept.txt'])
  })
})

describe('a tool whose caller stopped waiting', () => {
  // The round trip gives up after 5 s and says so. A selection written later would sit there unannounced.
  const later = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms))

  it('selects nothing once a slow load lands', async () => {
    const { folder, ref, commands } = setup({ selected: ['kept.txt'] })
    ref.whenLoadSettles = () => later(6000)
    for (const select of [
      () => commands.handleMcpSelectNames('left', ['list.txt'], 'replace'),
      () => commands.handleMcpSelect('left', 3, 1, 'replace'),
    ]) {
      await expect(finishing(select())).rejects.toMatchObject({ refusal: 'rowsUnsettled' })
    }
    expect(folder.selectedNames()).toEqual(['kept.txt'])
  })

  it('selects nothing once a slow lookup answers', async () => {
    const { folder, commands } = setup({ selected: ['kept.txt'] })
    ipc.findFileIndices.mockImplementation(async (...args: Parameters<typeof folder.findFileIndices>) => {
      await later(6000)
      return folder.findFileIndices(...args)
    })
    await expect(finishing(commands.handleMcpSelectNames('left', ['list.txt'], 'replace'))).rejects.toMatchObject({
      refusal: 'rowsUnsettled',
    })
    expect(folder.selectedNames()).toEqual(['kept.txt'])
  })
})

describe('the cursor a tab switch puts back', () => {
  it('leaves the cursor where the person moved it meanwhile', async () => {
    const { folder, ref, commands } = setup({ hasParent: false })
    ipc.findFileIndex.mockImplementationOnce((...args: Parameters<typeof folder.findFileIndex>) => {
      const answer = folder.findFileIndex(...args)
      void folder.pane.setCursorIndex(1)
      return answer
    })
    await finishing(commands.restoreCursorByName(ref, 'list.txt'))
    expect(folder.cursorName()).toBe('kept.txt')
  })

  it('lands as soon as the view change under it does, with no retry wait', async () => {
    const { folder, ref, commands } = setup()
    folder.resortFor(5)
    const restored = commands.restoreCursorByName(ref, 'list.txt')
    await vi.advanceTimersByTimeAsync(10)
    expect(folder.cursorName()).toBe('list.txt')
    await restored
  })
})

describe('move_cursor by name in a changing folder', () => {
  it.each(CASES)('lands on the named file when $what (pane hears $paneHears)', async ({ change, paneHears }) => {
    const { folder, ref, commands } = setup({ paneHears })
    folder.changeDuring([change])
    await expect(finishing(commands.moveCursorByName(ref, 'list.txt'))).resolves.toBe(true)
    expect(folder.cursorName()).toBe('list.txt')
  })

  it('ends in an error and leaves the cursor alone when the rows never hold still', async () => {
    const { folder, ref, commands } = setup({ hasParent: false })
    folder.changeDuring('endless')
    await expect(finishing(commands.moveCursorByName(ref, 'list.txt'))).rejects.toThrow()
    expect(folder.cursorName()).toBe('draft.txt')
  })

  it('reports a file that went away meanwhile as not found', async () => {
    const { folder, ref, commands } = setup()
    folder.changeDuring([{ remove: 'list.txt' }])
    await expect(finishing(commands.moveCursorByName(ref, 'list.txt'))).resolves.toBe(false)
  })
})
