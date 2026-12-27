/**
 * The "Open with" menu minus its DOM: which rows it lists and on which keys, what a pick hands the
 * backend, and what the person is told when nothing opened.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'

const m = vi.hoisted(() => ({
  openWithMenuApps: vi.fn(),
  openWithMenuOffered: vi.fn(),
  openWithMenuRemembered: vi.fn(),
  openWithMenuPick: vi.fn(),
  openWithMenuPickOther: vi.fn(),
  sendToSetLetter: vi.fn(),
  sendToRemove: vi.fn(),
  addToast: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({
  ...m,
  setFavoriteShortcut: vi.fn(),
  setVolumeShortcut: vi.fn(),
  stripFavoritePrefix: (id: string) => id,
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: m.addToast }))
// The command's key can be any; F19 stands for whatever it's set to.
vi.mock('#lib/shortcuts/index.js', () => ({
  eventMatchesCommand: (event: KeyboardEvent, id: string) => id === 'file.openWith' && event.key === 'F19',
}))

import type { OpenWithMenuApps, RuleApp, SendToList, SendToView } from '#lib/ipc/bindings.js'
import { _resetDedupForTests, shouldDropCrossSourceDuplicate } from '../../../../routes/(main)/dispatch-dedup'
import { createOpenWithMenu, type OpenWithMenuController } from './open-with-menu.svelte'
import type { OpenWithRows } from './open-with-rows'

const app = (name: string): RuleApp => ({
  bundleId: `com.example.${name}`,
  path: `/Applications/${name}.app`,
  displayName: name,
})
const remembered = (name: string, letter: string | null = null, gone = false): SendToView => ({
  app: app(name),
  status: gone ? { kind: 'notFound' } : { kind: 'found', path: `/Applications/${name}.app` },
  icon: null,
  letter,
})
const list = (...views: SendToView[]): SendToList => ({ revision: 1, seq: 1, apps: views })
/** What macOS offers, the first one its default when `withDefault`. */
const offer = (names: string[], withDefault = false): OpenWithMenuApps => ({
  suggested: names.map((name, index) => ({ app: app(name), icon: null, isDefault: withDefault && index === 0 })),
  holdAFolder: false,
})
const ROWS: OpenWithRows = { paths: ['/dir/a', '/dir/b'], listingId: 'listing-1', fileCount: 2, folderCount: 0 }
const SENT = { paths: ROWS.paths, listingId: 'listing-1', holdAFolder: false }

let controller: OpenWithMenuController
let dispose: () => void
let rows: OpenWithRows | null

const key = (name: string, init: KeyboardEventInit = {}) =>
  new KeyboardEvent('keydown', {
    key: name,
    code: /^\d$/.test(name) ? `Digit${name}` : undefined,
    cancelable: true,
    ...init,
  })
const press = (name: string, init?: KeyboardEventInit) => controller.menu.handleKey(key(name, init))
const items = () => controller.menu.sections.flatMap((section) => section.items)
const labels = () => items().map((item) => item.label)
const settle = async () => {
  for (let i = 0; i < 10; i++) await Promise.resolve()
  flushSync()
}

beforeEach(() => {
  vi.resetAllMocks()
  rows = ROWS
  _resetDedupForTests()
  m.openWithMenuOffered.mockResolvedValue(true)
  m.openWithMenuRemembered.mockResolvedValue(list(remembered('Editor', 'E'), remembered('Old', 'O', true)))
  m.openWithMenuApps.mockResolvedValue(offer(['Viewer']))
  m.openWithMenuPick.mockResolvedValue('opened')
  m.openWithMenuPickOther.mockResolvedValue('opened')
  dispose = $effect.root(() => {
    controller = createOpenWithMenu({
      getPaneElement: () => null,
      readRows: () => Promise.resolve(rows),
      getShortcutInput: () => undefined,
      restoreFocus: vi.fn(),
    })
  })
})
afterEach(() => {
  controller.dispose()
  dispose()
})

async function open(): Promise<void> {
  // Not awaited: it settles only once the apps are in.
  void controller.toggle()
  await settle()
}

describe('the rows', () => {
  it('lists the remembered apps, then macOS’s, then Other…, on 1–9 and 0', async () => {
    await open()
    expect(m.openWithMenuApps).toHaveBeenCalledExactlyOnceWith(SENT)
    expect(labels()).toEqual(['Editor', 'Old (not installed)', 'Viewer', 'Other…'])
    expect(items().map((item) => item.accelerator)).toEqual(['1', '2', '3', '0'])
    expect(items().map((item) => item.shortcut)).toEqual(['E', 'O', undefined, undefined])
    expect(controller.menu.sections[0].heading).toBe('Open 2 files with')
  })

  it('gives no digit past nine', async () => {
    m.openWithMenuRemembered.mockResolvedValue(list())
    m.openWithMenuApps.mockResolvedValue(offer(Array.from('abcdefghijk')))
    await open()
    expect(items().map((item) => item.accelerator)).toEqual([...Array.from('123456789'), undefined, undefined, '0'])
  })

  it('says what opens: folders, items for a mix, and no number for one', async () => {
    rows = { ...ROWS, fileCount: 0, folderCount: 2 }
    await open()
    expect(controller.menu.sections[0].heading).toBe('Open 2 folders with')
    controller.menu.close()
    rows = { ...ROWS, fileCount: 1 }
    await open()
    expect(controller.menu.sections[0].heading).toBe('Open with')
    controller.menu.close()
    rows = { ...ROWS, fileCount: 2, folderCount: 1 }
    await open()
    expect(controller.menu.sections[0].heading).toBe('Open 3 items with')
  })

  it('lists a remembered app once, and marks macOS’s default wherever it sits', async () => {
    m.openWithMenuApps.mockResolvedValue(offer(['Editor', 'Viewer'], true))
    await open()
    expect(labels()).toEqual(['Editor (default)', 'Old (not installed)', 'Viewer', 'Other…'])
    controller.menu.close()
    m.openWithMenuApps.mockResolvedValue(offer(['Viewer'], true))
    await open()
    expect(labels()).toEqual(['Editor', 'Old (not installed)', 'Viewer (default)', 'Other…'])
    expect(controller.menu.sections[1].heading).toBe('Suggested by macOS')
  })

  it('says where apps will show while none is remembered', async () => {
    m.openWithMenuRemembered.mockResolvedValue(list())
    await open()
    expect(controller.menu.sections[0].emptyLabel).toBe('(Apps you pick with “Other…” or give a key will show here)')
    expect(controller.menu.highlightedValue).toBe(items()[0].value)
    expect(labels()).toEqual(['Viewer', 'Other…'])
  })

  it('says why, and shows no menu, over a folder no other app can be handed', async () => {
    m.openWithMenuOffered.mockResolvedValue(false)
    rows = { ...ROWS, fileCount: 0, folderCount: 1 }
    await open()
    expect(controller.menu.isOpen).toBe(false)
    expect(m.addToast.mock.calls.map(([message]) => message as string)).toEqual([
      'Other apps can’t open folders from here. Copy them to a regular folder on your Mac first.',
    ])
    // Files alone need no question.
    rows = ROWS
    await open()
    expect(controller.menu.isOpen).toBe(true)
    expect(m.openWithMenuOffered).toHaveBeenCalledOnce()
  })

  it('stays shut with nothing to open', async () => {
    rows = null
    await open()
    expect(controller.menu.isOpen).toBe(false)
  })

  it('offers Remove only on a remembered app', async () => {
    await open()
    const submenus = items().map((item) => item.submenu?.map((entry) => entry.label))
    expect(submenus).toEqual([
      ['Set shortcut key…', 'Remove'],
      ['Set shortcut key…', 'Remove'],
      ['Set shortcut key…'],
      undefined,
    ])
  })
})

describe('a pick', () => {
  it('opens the rows with the app on that digit or letter', async () => {
    await open()
    press('3')
    expect(m.openWithMenuPick).toHaveBeenLastCalledWith(app('Viewer'), SENT)
    expect(controller.menu.isOpen).toBe(false)
    await open()
    press('e')
    expect(m.openWithMenuPick).toHaveBeenLastCalledWith(app('Editor'), SENT)
  })

  it('hands 0 to macOS’s panel', async () => {
    await open()
    press('0')
    expect(m.openWithMenuPickOther).toHaveBeenCalledExactlyOnceWith(SENT)
  })

  it.each([
    ['notInstalled', 'Old isn’t installed'],
    ['notCheckedInTime', 'Cmdr couldn’t check on Old in time. Its disk may not be responding.'],
    [
      'folderOnlyCmdrReads',
      'Other apps can’t open folders from here. Copy them to a regular folder on your Mac first.',
    ],
  ])('says why nothing opened: %s', async (outcome, message) => {
    m.openWithMenuPick.mockResolvedValue(outcome)
    await open()
    press('o')
    await settle()
    expect(m.addToast).toHaveBeenCalledOnce()
    expect(m.addToast.mock.calls[0][0]).toBe(message)
  })

  it.each(['opened', 'notOpened'])('adds nothing when it opened or the backend said why: %s', async (outcome) => {
    m.openWithMenuPick.mockResolvedValue(outcome)
    await open()
    press('1')
    await settle()
    expect(m.addToast).not.toHaveBeenCalled()
  })
})

describe('while the apps are being found', () => {
  let rememberedAre: (apps: SendToList) => void
  let found: (apps: OpenWithMenuApps) => void
  beforeEach(() => {
    m.openWithMenuRemembered.mockReturnValue(new Promise((resolve) => (rememberedAre = resolve)))
    m.openWithMenuApps.mockReturnValue(new Promise((resolve) => (found = resolve)))
  })

  it('is up at once, with no row under the cursor, and Other… already works', async () => {
    await open()
    expect(controller.menu.sections[0].emptyLabel).toBe('Finding apps…')
    expect(controller.menu.highlightedValue).toBeNull()
    press('0')
    expect(m.openWithMenuPickOther).toHaveBeenCalledOnce()
  })

  it.each(['e', '1', 'Enter'])('opens a remembered app while macOS is still answering: %s', async (typed) => {
    await open()
    rememberedAre(list(remembered('Editor', 'E')))
    await settle()
    expect(controller.menu.sections[1]).toMatchObject({ heading: 'Suggested by macOS', emptyLabel: 'Finding apps…' })
    press(typed)
    expect(m.openWithMenuPick).toHaveBeenCalledExactlyOnceWith(app('Editor'), SENT)
  })

  it('keeps macOS’s apps back until the remembered ones are in, so no digit changes its app', async () => {
    await open()
    found(offer(['Viewer']))
    await settle()
    expect(labels()).toEqual(['Other…'])
    press('1')
    expect(m.openWithMenuPick).not.toHaveBeenCalled()
    rememberedAre(list(remembered('Editor')))
    await settle()
    expect(m.openWithMenuPick).toHaveBeenCalledExactlyOnceWith(app('Editor'), SENT)
  })

  it.each([
    ['e', 'Editor'],
    ['3', 'Viewer'],
    ['Enter', 'Editor'],
  ])('keeps a key typed early for when they arrive: %s', async (typed, picked) => {
    await open()
    press(typed)
    expect(m.openWithMenuPick).not.toHaveBeenCalled()
    rememberedAre(list(remembered('Editor', 'E')))
    await settle()
    found(offer(['Player', 'Viewer']))
    await settle()
    expect(m.openWithMenuPick).toHaveBeenCalledExactlyOnceWith(app(picked), SENT)
  })

  it('drops an early key and a late answer once closed', async () => {
    await open()
    press('1')
    press('Escape')
    rememberedAre(list(remembered('Editor')))
    found(offer([]))
    await settle()
    expect(m.openWithMenuPick).not.toHaveBeenCalled()
    expect(controller.menu.isOpen).toBe(false)
  })

  it('leaves Other… when they can’t be found', async () => {
    m.openWithMenuRemembered.mockRejectedValue(new Error('test: backend unavailable'))
    m.openWithMenuApps.mockRejectedValue(new Error('test: backend unavailable'))
    await open()
    expect(labels()).toEqual(['Other…'])
    expect(controller.menu.highlightedValue).toBe('other')
  })
})

describe('a key typed before the menu is up', () => {
  let rowsAre: (rows: OpenWithRows | null) => void
  const type = (name: string) => {
    const event = key(name, { bubbles: true })
    document.body.dispatchEvent(event)
    return event
  }
  const pane = vi.fn()
  beforeEach(() => {
    rows = new Promise((resolve) => (rowsAre = resolve)) as unknown as OpenWithRows
    document.body.addEventListener('keydown', pane)
  })
  afterEach(() => {
    document.body.removeEventListener('keydown', pane)
  })

  it('goes to the menu, never to the pane', async () => {
    void controller.toggle()
    expect(type('e').defaultPrevented).toBe(true)
    expect(pane).not.toHaveBeenCalled()
    rowsAre(ROWS)
    await settle()
    expect(m.openWithMenuPick).toHaveBeenCalledExactlyOnceWith(app('Editor'), SENT)
  })

  it('calls the menu off with Escape', async () => {
    void controller.toggle()
    type('Escape')
    rowsAre(ROWS)
    await settle()
    expect(controller.menu.isOpen).toBe(false)
  })

  it('leaves the pane its keys again once nothing opens', async () => {
    void controller.toggle()
    rowsAre(null)
    await settle()
    type('e')
    expect(pane).toHaveBeenCalledOnce()
  })
})

describe('letters and removal', () => {
  const choose = (row: number, entry: number) => {
    const item = items()[row]
    controller.menu.highlight(item.value)
    controller.menu.surface.openSubmenu(item.value, true)
    controller.menu.surface.activate(item.submenu?.[entry].value ?? '')
  }

  it('gives an app a letter from its submenu, shows it at once, and reads the list again', async () => {
    m.sendToSetLetter.mockResolvedValue({ revision: 2, seq: 2, apps: [] })
    await open()
    choose(2, 0)
    expect(controller.menu.isOpen).toBe(true)
    // The capture owns the keys now, so the menu takes none.
    expect(press('1')).toBe(false)
    controller.letters.handleKeyDown(key('v'), items()[2].value)
    expect(m.sendToSetLetter).toHaveBeenCalledExactlyOnceWith(app('Viewer'), 'V')
    expect(items()[2].shortcut).toBe('V')
    m.openWithMenuRemembered.mockResolvedValue(list(remembered('Editor', 'E'), remembered('Viewer', 'V')))
    await settle()
    await settle()
    // macOS still offers it, and it's one row.
    expect(labels()).toEqual(['Editor', 'Viewer', 'Other…'])
  })

  it('removes a remembered app and stays up', async () => {
    m.sendToRemove.mockResolvedValue({ revision: 2, seq: 2, apps: [] })
    await open()
    m.openWithMenuRemembered.mockResolvedValue(list(remembered('Editor', 'E')))
    choose(1, 1)
    await settle()
    await settle()
    expect(m.sendToRemove).toHaveBeenCalledExactlyOnceWith(app('Old'))
    expect(labels()).toEqual(['Editor', 'Viewer', 'Other…'])
    expect(controller.menu.isOpen).toBe(true)
  })

  it('shows the later of two answers, whichever lands last', async () => {
    await open()
    let first: (apps: SendToList) => void = () => {}
    m.openWithMenuRemembered.mockReturnValueOnce(new Promise((resolve) => (first = resolve)))
    m.openWithMenuRemembered.mockResolvedValueOnce(list(remembered('Newest')))
    const older = controller.reload()
    await controller.reload()
    first(list(remembered('Stale')))
    await older
    expect(labels()).toEqual(['Newest', 'Viewer', 'Other…'])
  })
})

describe('the key that opened it', () => {
  it('closes it', async () => {
    await open()
    press('F19')
    expect(controller.menu.isOpen).toBe(false)
    await open()
    await controller.toggle()
    expect(controller.menu.isOpen).toBe(false)
  })

  /** What the dispatch core does with the File menu's half of a press. */
  const fromTheFileMenu = async () => {
    if (shouldDropCrossSourceDuplicate('file.openWith', 'menu')) return
    void controller.toggle()
    await settle()
  }

  it('doesn’t open it again when the File menu brings the closing press too', async () => {
    await open()
    press('F19')
    await fromTheFileMenu()
    expect(controller.menu.isOpen).toBe(false)
  })

  it('doesn’t close it again when the File menu’s half of the opening press came first', async () => {
    await fromTheFileMenu()
    expect(press('F19')).toBe(true)
    expect(controller.menu.isOpen).toBe(true)
  })
})
