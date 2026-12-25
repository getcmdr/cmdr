/**
 * Enter with several files selected (`selection-open.ts`, #2192): with the setting off it's
 * today's Enter plus one notice, and with it on every selected file opens, each app started
 * once by the backend. Every "acts on the cursor alone" case is pinned with the setting ON,
 * since that's where a drift would open something nobody asked for.
 */
import { beforeEach, describe, expect, it, vi, type Mock } from 'vitest'
import type { FileEntry } from '../../types'
import type { ActivationKind } from './entry-activation'
import type { SelectedEntriesWant } from './selected-entries'
import type { OpenSelectionReport } from '#lib/tauri-commands/index.js'

const m = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  setSetting: vi.fn(),
  openSelection: vi.fn(),
  addToast: vi.fn(),
  askToOpenMany: vi.fn(),
  rowHasFileOnThisMac: vi.fn(),
}))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: (id: string) => m.settings[id],
  setSetting: (id: string, value: unknown) => {
    m.settings[id] = value
    m.setSetting(id, value)
  },
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ openSelection: m.openSelection }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: m.addToast }))
vi.mock('./open-many-prompt.svelte', () => ({ askToOpenMany: m.askToOpenMany }))
vi.mock('../volume/row-capabilities', () => ({ rowHasFileOnThisMac: m.rowHasFileOnThisMac }))
vi.mock('./SelectionHintToastContent.svelte', () => ({ default: 'hint-body' }))
vi.mock('./SelectionProblemsToastContent.svelte', () => ({ default: 'problems-body' }))

import { ASK_ABOVE_FILES, createSelectionOpen, MAX_FILES_AT_ONCE } from './selection-open'

const SETTING = 'behavior.enterOpensSelection'
const HINT_SEEN = 'behavior.enterOpensSelectionHintSeen'

function file(name: string, over: Partial<FileEntry> = {}): FileEntry {
  return {
    name,
    path: `/dir/${name}`,
    isDirectory: false,
    isSymlink: false,
    permissions: 0o644,
    owner: 'user',
    group: 'staff',
    iconId: 'file',
    ...over,
  }
}

const opensAll = (paths: string[]): Promise<OpenSelectionReport> =>
  Promise.resolve({ opened: paths.length, stayedClosed: [] })

let selected: FileEntry[]
let openCursorEntry: Mock<(entry: FileEntry) => void>
let readSelectedEntries: Mock<(want: SelectedEntriesWant) => Promise<FileEntry[] | null>>
/** What opening a row does, by name; a plain launch when not named. */
let activations: Record<string, ActivationKind>
/** Rows whose slow look (a link's target, a RAR set) says they step in rather than launch. */
let stepIn: Set<string>

function enter(cursor: FileEntry): Promise<void> {
  return createSelectionOpen({
    getSelectedCount: () => selected.length,
    readSelectedEntries,
    getVolumeId: () => 'root',
    activationOf: (entry) => activations[entry.name] ?? 'launch',
    goesToAnApp: (entry) => Promise.resolve(!stepIn.has(entry.name)),
    openCursorEntry,
  }).open(cursor)
}

const sentPaths = (): unknown => m.openSelection.mock.calls.map((call: unknown[]) => call[0])
const toastBodies = (): unknown[] => m.addToast.mock.calls.map((call: unknown[]) => call[0])

beforeEach(() => {
  vi.clearAllMocks()
  m.settings = { [SETTING]: true, [HINT_SEEN]: false }
  m.openSelection.mockImplementation(opensAll)
  m.askToOpenMany.mockResolvedValue(true)
  m.rowHasFileOnThisMac.mockReturnValue(true)
  selected = [file('a.mkv'), file('b.mkv'), file('c.pdf')]
  activations = {}
  stepIn = new Set()
  openCursorEntry = vi.fn()
  readSelectedEntries = vi.fn(({ limit }: SelectedEntriesWant) => Promise.resolve(selected.slice(0, limit)))
})

describe('with the setting on', () => {
  it('opens every selected file in one call, in the pane’s order, and says so', async () => {
    await enter(selected[0])
    expect(m.openSelection).toHaveBeenCalledExactlyOnceWith(['/dir/a.mkv', '/dir/b.mkv', '/dir/c.pdf'], 'root')
    expect(openCursorEntry).not.toHaveBeenCalled()
    expect(toastBodies()).toEqual(['Opening 3 files…'])
  })

  it('opens the selection from an unselected file too, where selecting by keyboard leaves the cursor', async () => {
    await enter(file('next.mkv'))
    expect(sentPaths()).toEqual([['/dir/a.mkv', '/dir/b.mkv', '/dir/c.pdf']])
  })

  it.each([0, 1])('is today’s Enter with %i files selected', async (count) => {
    selected = selected.slice(0, count)
    await enter(file('a.mkv'))
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it.each<[string, ActivationKind]>([
    ['a folder or an archive Enter browses', 'browse'],
    ['an archive Enter asks about', 'choose'],
    ['a file inside an archive, which Cmdr’s viewer shows', 'viewer'],
  ])('is today’s Enter with the cursor on %s', async (_what, kind) => {
    activations['cursor'] = kind
    await enter(file('cursor'))
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(readSelectedEntries).not.toHaveBeenCalled()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it('goes up from the `..` row, whatever is selected', async () => {
    await enter(file('..', { isDirectory: true }))
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it.each<ActivationKind>(['browse', 'choose', 'viewer'])(
    'is today’s Enter with a row in the selection that Enter doesn’t launch (%s)',
    async (kind) => {
      activations['b.mkv'] = kind
      await enter(selected[0])
      expect(openCursorEntry).toHaveBeenCalledExactlyOnceWith(selected[0])
      expect(m.openSelection).not.toHaveBeenCalled()
    },
  )

  it('is today’s Enter when a selected link turns out to lead to a folder', async () => {
    stepIn.add('b.mkv')
    await enter(selected[0])
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it('steps into an unselected link to a folder under the cursor, leaving the selection alone', async () => {
    stepIn.add('projects')
    const link = file('projects', { isSymlink: true })
    await enter(link)
    expect(openCursorEntry).toHaveBeenCalledExactlyOnceWith(link)
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it('is today’s Enter, refusal included, when no selected row is a file here (a phone, a server)', async () => {
    m.rowHasFileOnThisMac.mockReturnValue(false)
    await enter(selected[0])
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it('opens nothing when the rows never settled, since the pane already said why', async () => {
    readSelectedEntries.mockResolvedValue(null)
    await enter(selected[0])
    expect(openCursorEntry).not.toHaveBeenCalled()
    expect(m.openSelection).not.toHaveBeenCalled()
  })

  it('opens the reachable rows of a mixed list and names the others', async () => {
    m.rowHasFileOnThisMac.mockImplementation((_volume: string, path: string) => path !== '/dir/b.mkv')
    await enter(selected[0])
    expect(sentPaths()).toEqual([['/dir/a.mkv', '/dir/c.pdf']])
    expect(toastBodies()).toEqual(['Opening 2 files…', 'problems-body'])
    expect(m.addToast.mock.calls[1][1]).toMatchObject({
      dismissal: 'persistent',
      props: {
        total: 3,
        closed: [{ path: '/dir/b.mkv', reason: { type: 'notOnThisMac' } }],
      },
    })
  })

  it('raises one message for what stayed closed, on the opening toast’s id so it replaces it', async () => {
    const closed = [
      { path: '/dir/a.mkv', reason: { type: 'gone' } },
      { path: '/dir/c.pdf', reason: { type: 'noApp' } },
    ]
    m.openSelection.mockResolvedValue({ opened: 1, stayedClosed: closed })
    await enter(selected[0])
    expect(toastBodies()).toEqual(['Opening 3 files…', 'problems-body'])
    const [opening, problems] = m.addToast.mock.calls
    expect(problems[1]).toMatchObject({ level: 'warn', dismissal: 'persistent', props: { total: 3, closed } })
    expect((problems[1] as { id: string }).id).toBe((opening[1] as { id: string }).id)
  })

  it('names every file when the backend never answers', async () => {
    m.openSelection.mockRejectedValue(new Error('ipc gone'))
    await enter(selected[0])
    expect(m.addToast.mock.calls[1][1]).toMatchObject({
      props: { closed: selected.map(({ path }) => ({ path, reason: { type: 'notOpened' } })) },
    })
  })

  it('ignores a second Enter until the first has opened its files', async () => {
    let answer: (report: OpenSelectionReport) => void = () => {}
    m.openSelection.mockReturnValue(
      new Promise<OpenSelectionReport>((resolve) => {
        answer = resolve
      }),
    )
    const pane = createSelectionOpen({
      getSelectedCount: () => selected.length,
      readSelectedEntries,
      getVolumeId: () => 'root',
      activationOf: () => 'launch',
      goesToAnApp: () => Promise.resolve(true),
      openCursorEntry,
    })
    const first = pane.open(selected[0])
    await pane.open(selected[0])
    await vi.waitFor(() => {
      expect(m.openSelection).toHaveBeenCalledOnce()
    })
    answer({ opened: 3, stayedClosed: [] })
    await first
    await pane.open(selected[0])
    expect(m.openSelection).toHaveBeenCalledTimes(2)
    expect(openCursorEntry).not.toHaveBeenCalled()
  })

  it('never raises the notice', async () => {
    await enter(selected[0])
    expect(toastBodies()).not.toContain('hint-body')
    expect(m.setSetting).not.toHaveBeenCalled()
  })
})

describe('a big selection', () => {
  const many = (count: number): FileEntry[] => Array.from({ length: count }, (_, i) => file(`${String(i)}.jpg`))

  it('opens without asking up to the limit', async () => {
    selected = many(ASK_ABOVE_FILES)
    await enter(selected[0])
    expect(m.askToOpenMany).not.toHaveBeenCalled()
    expect(m.openSelection).toHaveBeenCalledOnce()
  })

  it('asks above it, naming how many, and opens on a yes', async () => {
    selected = many(ASK_ABOVE_FILES + 1)
    await enter(selected[0])
    expect(m.askToOpenMany).toHaveBeenCalledExactlyOnceWith(ASK_ABOVE_FILES + 1)
    expect(m.openSelection).toHaveBeenCalledOnce()
  })

  it('opens nothing on a no, the file under the cursor included', async () => {
    selected = many(ASK_ABOVE_FILES + 1)
    m.askToOpenMany.mockResolvedValue(false)
    await enter(selected[0])
    expect(m.openSelection).not.toHaveBeenCalled()
    expect(openCursorEntry).not.toHaveBeenCalled()
    expect(m.addToast).not.toHaveBeenCalled()
  })

  it('refuses more than Cmdr opens at once, reading only that many rows', async () => {
    selected = many(MAX_FILES_AT_ONCE + 1)
    await enter(selected[0])
    expect(readSelectedEntries).toHaveBeenCalledExactlyOnceWith({ limit: MAX_FILES_AT_ONCE, quiet: false })
    expect(m.askToOpenMany).not.toHaveBeenCalled()
    expect(m.openSelection).not.toHaveBeenCalled()
    expect(openCursorEntry).not.toHaveBeenCalled()
    expect(toastBodies()).toEqual(['Cmdr opens up to 1,000 files at once. Select fewer, then try again.'])
  })

  it('is today’s Enter past that limit too when a folder is selected', async () => {
    selected = many(MAX_FILES_AT_ONCE + 1)
    activations['0.jpg'] = 'browse'
    await enter(selected[5])
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.addToast).not.toHaveBeenCalled()
  })
})

describe('with the setting off', () => {
  beforeEach(() => {
    m.settings[SETTING] = false
  })

  it('is today’s Enter, in the same tick as the key, and opens nothing else', async () => {
    const done = enter(selected[1])
    expect(openCursorEntry).toHaveBeenCalledExactlyOnceWith(selected[1])
    await done
    expect(m.openSelection).not.toHaveBeenCalled()
    expect(openCursorEntry).toHaveBeenCalledOnce()
  })

  it('points to the setting once ever, in a notice that stays until it’s closed', async () => {
    await enter(selected[0])
    expect(readSelectedEntries).toHaveBeenCalledExactlyOnceWith({ limit: MAX_FILES_AT_ONCE, quiet: true })
    expect(m.addToast).toHaveBeenCalledOnce()
    expect(m.addToast.mock.calls[0]).toMatchObject(['hint-body', { dismissal: 'persistent', once: true }])
    expect(m.settings[HINT_SEEN]).toBe(true)
    await enter(selected[0])
    expect(m.addToast).toHaveBeenCalledOnce()
  })

  it('shows it again after Settings > Advanced brings it back', async () => {
    await enter(selected[0])
    m.settings[HINT_SEEN] = false
    await enter(selected[0])
    expect(m.addToast).toHaveBeenCalledTimes(2)
  })

  it('reads no rows once the notice is spent', async () => {
    m.settings[HINT_SEEN] = true
    await enter(selected[0])
    expect(readSelectedEntries).not.toHaveBeenCalled()
  })

  it.each([
    ['one file is selected', () => selected.splice(1)],
    ['the cursor is on a folder', () => (activations['a.mkv'] = 'browse')],
    ['a folder is selected', () => (activations['c.pdf'] = 'browse')],
    ['no selected row is a file here', () => m.rowHasFileOnThisMac.mockReturnValue(false)],
  ])('stays quiet and unspent when the setting wouldn’t help: %s', async (_when, arrange) => {
    arrange()
    await enter(file('a.mkv'))
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.addToast).not.toHaveBeenCalled()
    expect(m.settings[HINT_SEEN]).toBe(false)
  })

  it('stays quiet and unspent when Enter stepped into a link under the cursor instead of opening a file', async () => {
    stepIn.add('projects')
    await enter(file('projects', { isSymlink: true }))
    expect(m.addToast).not.toHaveBeenCalled()
    expect(m.settings[HINT_SEEN]).toBe(false)
  })

  it('stays quiet and unspent when the cursor’s own file has no way to an app', async () => {
    m.rowHasFileOnThisMac.mockImplementation((_volume: string, path: string) => path !== '/dir/phone.jpg')
    await enter(file('phone.jpg'))
    expect(m.addToast).not.toHaveBeenCalled()
    expect(m.settings[HINT_SEEN]).toBe(false)
  })

  it('never lets the notice’s own read get in the way of the open', async () => {
    readSelectedEntries.mockRejectedValue(new Error('listing gone'))
    await expect(enter(selected[0])).resolves.toBeUndefined()
    expect(openCursorEntry).toHaveBeenCalledOnce()
    expect(m.addToast).not.toHaveBeenCalled()
  })
})
