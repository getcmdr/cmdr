/**
 * Behavior tests for the "Theme" row's control.
 *
 * The row tells the truth about the themes folder: its options come from `list_themes` (asked on
 * mount, after a `theme.active` write lands, after a theme answer, and on window focus), picking one
 * writes exactly its `theme.active` value, "Open themes folder" shows the folder without touching the
 * setting, and "Create starter theme" opens the new file and then switches to it. Folder problems
 * become one warning toast.
 *
 * The menu is driven the way `TerminalAppSelect.svelte.test.ts` drives it: click the trigger, then
 * click the row by its `data-value`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import ThemeSelect from './ThemeSelect.svelte'
import type { ThemeList, ThemeListEntry } from '#lib/ipc/bindings.js'
import { OPEN_THEMES_FOLDER_VALUE } from './theme-options'

const settingsMap: Record<string, unknown> = {}
const setSetting = vi.hoisted(() => vi.fn())
const settingListeners = vi.hoisted(() => new Set<(value: string) => void>())

vi.mock('#lib/settings/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getSetting: (id: string) => settingsMap[id],
  setSetting: (id: string, value: unknown) => {
    setSetting(id, value)
  },
  onSpecificSettingChange: (_id: string, listener: (value: string) => void) => {
    settingListeners.add(listener)
    return () => settingListeners.delete(listener)
  },
}))

const ipc = vi.hoisted(() => ({
  listThemes: vi.fn(),
  createStarterTheme: vi.fn(),
  openThemesFolder: vi.fn(),
  requestRevealPath: vi.fn(),
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  ...ipc,
}))

const adoptedListeners = vi.hoisted(() => new Set<() => void>())
vi.mock('#lib/theme/theme.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  onThemeAdopted: (listener: () => void) => {
    adoptedListeners.add(listener)
    return () => adoptedListeners.delete(listener)
  },
}))

const addToast = vi.hoisted(() => vi.fn())
vi.mock('#lib/ui/toast/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  addToast,
}))

const openFileInEditor = vi.hoisted(() => vi.fn())
vi.mock('#lib/text-editor/open-file-in-editor.js', () => ({ openFileInEditor }))

function entry(over: Partial<ThemeListEntry> & Pick<ThemeListEntry, 'value' | 'source'>): ThemeListEntry {
  return { name: null, fileName: null, builtIn: null, showFileName: false, status: 'clean', ...over }
}

const HOUSE = entry({ value: 'cmdr', source: 'house' })
const RETRO = entry({ value: 'retro-blue', source: 'builtIn', name: 'Retro blue', builtIn: 'retro-blue' })
const GRAY = entry({ value: 'classic-gray', source: 'builtIn', name: 'Classic gray', builtIn: 'classic-gray' })

function list(...files: ThemeListEntry[]): ThemeList {
  return { entries: [HOUSE, RETRO, GRAY, ...files], problems: [] }
}

let mounted: { target: HTMLElement; instance: ReturnType<typeof mount> } | undefined

/** The mounted row, for tests that need it after `mountRow`. */
function current(): { target: HTMLElement; instance: ReturnType<typeof mount> } {
  if (!mounted) throw new Error("mountRow() hasn't run")
  return mounted
}

async function mountRow(props: { disabled?: boolean; onList?: (l: ThemeList) => void } = {}): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = {
    target,
    instance: mount(ThemeSelect, { target, props: { ariaLabel: 'Theme', ariaDescribedBy: 'theme-note', ...props } }),
  }
  await settle()
  return target
}

/** Lets the IPC answers land in `$state` and the DOM catch up. */
async function settle(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await Promise.resolve()
    await tick()
  }
}

function trigger(target: HTMLElement): HTMLButtonElement {
  const el = target.querySelector<HTMLButtonElement>('.select-trigger')
  if (!el) throw new Error('no trigger')
  return el
}

function starterButton(target: HTMLElement): HTMLButtonElement {
  const el = Array.from(target.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
    b.textContent.includes('Create starter theme'),
  )
  if (!el) throw new Error('no starter button')
  return el
}

/** Every menu row, as `[value, label]`. The menu portals to `document.body`. */
function rows(): [string, string][] {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-part="item"]')).map((el) => [
    el.getAttribute('data-value') ?? '',
    el.textContent.trim(),
  ])
}

async function openMenu(target: HTMLElement): Promise<void> {
  trigger(target).click()
  await tick()
}

async function pick(target: HTMLElement, value: string): Promise<void> {
  await openMenu(target)
  Array.from(document.querySelectorAll<HTMLElement>('[data-part="item"]'))
    .find((el) => el.getAttribute('data-value') === value)
    ?.click()
  await settle()
}

beforeEach(() => {
  settingsMap['theme.active'] = 'cmdr'
  setSetting.mockReset()
  settingListeners.clear()
  adoptedListeners.clear()
  addToast.mockReset()
  openFileInEditor.mockReset().mockResolvedValue(undefined)
  for (const fn of Object.values(ipc)) fn.mockReset()
  ipc.listThemes.mockResolvedValue(list())
  ipc.requestRevealPath.mockResolvedValue(undefined)
})

afterEach(() => {
  if (mounted) {
    void unmount(mounted.instance)
    mounted.target.remove()
    mounted = undefined
  }
  document.body.innerHTML = ''
})

describe('ThemeSelect options', () => {
  it('lists the house look, the built-ins in the user language, the files, then "Open themes folder"', async () => {
    ipc.listThemes.mockResolvedValue(
      list(entry({ value: 'file:solar.toml', source: 'file', name: 'Solar', fileName: 'solar.toml' })),
    )
    const target = await mountRow()
    await openMenu(target)

    expect(rows()).toEqual([
      ['cmdr', 'Cmdr'],
      ['retro-blue', 'Retro blue'],
      ['classic-gray', 'Classic gray'],
      ['file:solar.toml', 'Solar'],
      [OPEN_THEMES_FOLDER_VALUE, 'Open themes folder'],
    ])
  })

  it('tells two files with the same name apart by their file names', async () => {
    ipc.listThemes.mockResolvedValue(
      list(
        entry({ value: 'file:a.toml', source: 'file', name: 'Dusk', fileName: 'a.toml', showFileName: true }),
        entry({ value: 'file:b.toml', source: 'file', name: 'Dusk', fileName: 'b.toml', showFileName: true }),
      ),
    )
    const target = await mountRow()
    await openMenu(target)

    expect(rows()).toContainEqual(['file:a.toml', 'Dusk (a.toml)'])
    expect(rows()).toContainEqual(['file:b.toml', 'Dusk (b.toml)'])
  })

  it('keeps showing a selected file the folder no longer holds', async () => {
    settingsMap['theme.active'] = 'file:gone.toml'
    const target = await mountRow()

    expect(trigger(target).textContent).toContain('gone.toml')
  })

  it('stays off with "Checking…" until the list arrives, and hands the list to the status line', async () => {
    let answer: (l: ThemeList) => void = () => {}
    ipc.listThemes.mockReturnValue(new Promise<ThemeList>((resolve) => (answer = resolve)))
    const onList = vi.fn()
    const target = await mountRow({ onList })

    expect(trigger(target).disabled).toBe(true)
    expect(trigger(target).textContent).toContain('Checking…')

    const answered = list()
    answer(answered)
    await settle()
    expect(trigger(target).disabled).toBe(false)
    expect(trigger(target).textContent).toContain('Cmdr')
    expect(onList).toHaveBeenCalledWith(answered)
  })

  it('stays usable as "Checking…" when the folder cannot be listed', async () => {
    ipc.listThemes.mockRejectedValue(new Error('ipc down'))
    const target = await mountRow()

    expect(trigger(target).disabled).toBe(true)
    expect(starterButton(target).disabled).toBe(false)
  })
})

describe('ThemeSelect refreshing', () => {
  it('asks again on window focus, after a theme answer, and after a theme.active write', async () => {
    await mountRow()
    expect(ipc.listThemes).toHaveBeenCalledTimes(1)

    window.dispatchEvent(new Event('focus'))
    await settle()
    expect(ipc.listThemes).toHaveBeenCalledTimes(2)

    for (const listener of adoptedListeners) listener()
    await settle()
    expect(ipc.listThemes).toHaveBeenCalledTimes(3)

    ipc.listThemes.mockResolvedValue(
      list(entry({ value: 'file:new.toml', source: 'file', name: 'New one', fileName: 'new.toml' })),
    )
    for (const listener of settingListeners) listener('file:new.toml')
    await settle()
    expect(ipc.listThemes).toHaveBeenCalledTimes(4)
    expect(trigger(current().target).textContent).toContain('New one')
  })

  it('drops an older answer that lands after a newer one', async () => {
    const answers: ((l: ThemeList) => void)[] = []
    ipc.listThemes.mockImplementation(() => new Promise<ThemeList>((resolve) => answers.push(resolve)))
    const onList = vi.fn()
    const target = await mountRow({ onList })
    window.dispatchEvent(new Event('focus'))
    await settle()

    const newer = list(entry({ value: 'file:x.toml', source: 'file', name: 'Newer', fileName: 'x.toml' }))
    answers[1](newer)
    await settle()
    answers[0](list())
    await settle()

    expect(onList).toHaveBeenCalledTimes(1)
    expect(onList).toHaveBeenCalledWith(newer)
    await openMenu(target)
    expect(rows()).toContainEqual(['file:x.toml', 'Newer'])
  })

  it('stops listening once unmounted', async () => {
    await mountRow()
    void unmount(current().instance)
    current().target.remove()
    mounted = undefined

    expect(settingListeners.size).toBe(0)
    expect(adoptedListeners.size).toBe(0)
    window.dispatchEvent(new Event('focus'))
    await settle()
    expect(ipc.listThemes).toHaveBeenCalledTimes(1)
  })
})

describe('ThemeSelect picking', () => {
  it('writes the picked theme to theme.active', async () => {
    const target = await mountRow()
    await pick(target, 'retro-blue')

    expect(setSetting).toHaveBeenCalledWith('theme.active', 'retro-blue')
    expect(trigger(target).textContent).toContain('Retro blue')
  })

  it('shows the themes folder in a pane on "Open themes folder", leaving the setting alone', async () => {
    ipc.openThemesFolder.mockResolvedValue({ status: 'ok', data: '/test/app-data/themes' })
    const target = await mountRow()
    await pick(target, OPEN_THEMES_FOLDER_VALUE)

    expect(ipc.requestRevealPath).toHaveBeenCalledWith('/test/app-data/themes')
    expect(setSetting).not.toHaveBeenCalled()
    expect(trigger(target).textContent).toContain('Cmdr')
  })

  it.each([
    ['unwritable', 'Cmdr couldn’t create the themes folder.', { timeoutMs: 15_000 }],
    ['timedOut', 'The disk took too long to answer.', {}],
  ] as const)('says why the folder could not open when it is %s', async (type, message, lasting) => {
    ipc.openThemesFolder.mockResolvedValue({ status: 'error', error: { type } })
    const target = await mountRow()
    await pick(target, OPEN_THEMES_FOLDER_VALUE)

    expect(ipc.requestRevealPath).not.toHaveBeenCalled()
    expect(addToast).toHaveBeenCalledWith(
      expect.stringContaining(message),
      expect.objectContaining({ id: 'theme-folder', level: 'warn', ...lasting }),
    )
  })
})

describe('ThemeSelect starter theme', () => {
  it('writes a starter, opens it for editing, then switches to it', async () => {
    ipc.createStarterTheme.mockResolvedValue({
      status: 'ok',
      data: { path: '/test/app-data/themes/starter.toml', selection: 'file:starter.toml' },
    })
    const target = await mountRow()
    starterButton(target).click()
    await settle()

    expect(openFileInEditor).toHaveBeenCalledWith('/test/app-data/themes/starter.toml')
    expect(setSetting).toHaveBeenCalledWith('theme.active', 'file:starter.toml')
    expect(openFileInEditor.mock.invocationCallOrder[0]).toBeLessThan(setSetting.mock.invocationCallOrder[0])
    expect(starterButton(target).disabled).toBe(false)
  })

  it('ignores a second click while the first starter is being made', async () => {
    let finish: () => void = () => {}
    ipc.createStarterTheme.mockReturnValue(
      new Promise((resolve) => {
        finish = () => {
          resolve({ status: 'ok', data: { path: '/test/s.toml', selection: 'file:s.toml' } })
        }
      }),
    )
    const target = await mountRow()
    starterButton(target).click()
    await settle()
    expect(starterButton(target).disabled).toBe(true)
    starterButton(target).click()
    finish()
    await settle()

    expect(ipc.createStarterTheme).toHaveBeenCalledTimes(1)
  })

  it('warns and changes nothing when the folder is unwritable', async () => {
    ipc.createStarterTheme.mockResolvedValue({ status: 'error', error: { type: 'unwritable' } })
    const target = await mountRow()
    starterButton(target).click()
    await settle()

    expect(addToast).toHaveBeenCalledWith(
      expect.stringContaining('themes folder'),
      expect.objectContaining({ level: 'warn' }),
    )
    expect(openFileInEditor).not.toHaveBeenCalled()
    expect(setSetting).not.toHaveBeenCalled()
    expect(starterButton(target).disabled).toBe(false)
  })
})

describe('ThemeSelect where themes cannot apply', () => {
  it('turns off both the dropdown and the starter, pointing at the note', async () => {
    const target = await mountRow({ disabled: true })

    expect(trigger(target).disabled).toBe(true)
    expect(trigger(target).getAttribute('aria-describedby')).toBe('theme-note')
    expect(trigger(target).getAttribute('aria-label')).toBe('Theme')
    expect(starterButton(target).disabled).toBe(true)
  })
})
