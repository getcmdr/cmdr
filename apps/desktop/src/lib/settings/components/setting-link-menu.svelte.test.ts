/**
 * "Copy link to this setting": the one menu every settings row shares. Which row it names, how the
 * mouse and the keyboard reach it (a disabled or managed row included), what it leaves alone, and
 * what it says after the copy.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createRawSnippet, flushSync, mount, tick, unmount } from 'svelte'
import { withPlatform } from '#lib/platform/test-platform.js'
import { installContextMenuOwnership } from '#lib/context-menu-ownership.js'

const mocks = vi.hoisted(() => ({
  copy: vi.fn<(text: string) => Promise<void>>(() => Promise.resolve()),
  addToast: vi.fn(),
  locked: new Set<string>(),
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  copyToClipboard: mocks.copy,
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: mocks.addToast }))
vi.mock('#lib/managed-policy/managed-policy.svelte.js', () => ({
  isSettingLocked: (id: string) => mocks.locked.has(id),
  isSettingManaged: (id: string) => mocks.locked.has(id),
}))
vi.mock('#lib/settings/settings-store.js', () => ({
  getSetting: vi.fn(() => undefined),
  setSetting: vi.fn(),
  resetSetting: vi.fn(),
  isModified: vi.fn(() => false),
  onSpecificSettingChange: vi.fn(() => () => {}),
  onSettingChange: vi.fn(() => () => {}),
}))

import Fixture from '../../../../test/fixtures/setting-link-menu-fixture.svelte'
import SettingRow from './SettingRow.svelte'
import AdvancedSection from '../sections/AdvancedSection.svelte'
import SettingLinkMenu from './SettingLinkMenu.svelte'
import { settingAnchorId } from '../settings-window'

const DRIVE_LINK = 'https://getcmdr.com/go/settings/indexing/drive-indexing/indexing.askForEachDrive'

let target: HTMLElement
let components: ReturnType<typeof mount>[] = []
let uninstall: () => void

beforeEach(() => {
  target = document.createElement('div')
  document.body.appendChild(target)
  // The window's real right-click owner: what a text field keeps is its call.
  uninstall = installContextMenuOwnership()
})

afterEach(() => {
  for (const component of components) void unmount(component)
  components = []
  uninstall()
  document.body.replaceChildren()
  mocks.locked.clear()
  mocks.copy.mockReset()
  mocks.copy.mockResolvedValue(undefined)
  mocks.addToast.mockReset()
})

async function render(props: { disabled?: boolean; disabledNote?: string } = {}): Promise<void> {
  components.push(mount(Fixture, { target, props }))
  await tick()
}

function find(selector: string): HTMLElement {
  const el = document.querySelector<HTMLElement>(selector)
  if (!el) throw new Error(`no ${selector}`)
  return el
}

const row = (id: string) => find(`[data-setting-id="${id}"]`)

async function settle(): Promise<void> {
  flushSync()
  await new Promise((resolve) => setTimeout(resolve, 0))
  await tick()
}

async function rightClick(el: Element): Promise<MouseEvent> {
  const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 50 })
  el.dispatchEvent(event)
  await settle()
  return event
}

/** The context-menu key on macOS, ⌃⏎, unless `init` says another. */
async function pressMenuKey(el: HTMLElement, init: KeyboardEventInit = {}): Promise<KeyboardEvent> {
  el.focus()
  const event = new KeyboardEvent('keydown', {
    key: 'Enter',
    code: 'Enter',
    ctrlKey: true,
    bubbles: true,
    cancelable: true,
    ...init,
  })
  el.dispatchEvent(event)
  await settle()
  return event
}

const menuRows = () => [...document.querySelectorAll<HTMLElement>('[data-menu-row]')]

async function pickCopy(): Promise<void> {
  menuRows()[0].click()
  await settle()
}

describe('the menu', () => {
  it('opens on a right-click with the one item, named after the setting', async () => {
    await render()
    await rightClick(find('.setting-label'))
    expect(menuRows().map((el) => el.textContent.trim())).toEqual(['Copy link to this setting'])
    expect(find('[data-menu]').getAttribute('aria-label')).toBe('Ask for each drive')
  })

  it("copies the web link for the row's own setting and says so", async () => {
    await render()
    await rightClick(row('indexing.askForEachDrive'))
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(DRIVE_LINK)
    expect(mocks.addToast).toHaveBeenCalledExactlyOnceWith(
      'Copied the link to this setting.',
      expect.objectContaining({ level: 'success' }),
    )
    expect(document.querySelector('[data-menu]')).toBeNull()
  })

  it("never claims a copy the clipboard didn't take", async () => {
    mocks.copy.mockRejectedValue(new Error('refused'))
    await render()
    await rightClick(row('indexing.askForEachDrive'))
    await pickCopy()
    expect(mocks.addToast).toHaveBeenCalledExactlyOnceWith(
      'The clipboard didn’t take the link. Try again?',
      expect.objectContaining({ level: 'warn' }),
    )
  })

  it('leaves a text field its own edit menu', async () => {
    await render()
    const event = await rightClick(find('[data-test="field"]'))
    expect(event.defaultPrevented).toBe(false)
    expect(menuRows()).toEqual([])
  })

  it('stays shut outside a setting row', async () => {
    await render()
    await rightClick(find('[data-test="outside"]'))
    expect(menuRows()).toEqual([])
  })

  it('opens on a disabled row', async () => {
    await render({ disabled: true })
    await rightClick(find('.setting-label'))
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(DRIVE_LINK)
  })

  it('opens on a row the organization manages', async () => {
    mocks.locked.add('indexing.askForEachDrive')
    await render()
    await rightClick(find('.setting-label'))
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(DRIVE_LINK)
  })
})

describe('from the keyboard', () => {
  beforeEach(() => withPlatform('macos'))

  it.each([
    ['Shift+F10', { key: 'F10', code: 'F10', shiftKey: true, ctrlKey: false }],
    ['the Menu key', { key: 'ContextMenu', code: 'ContextMenu', ctrlKey: false }],
  ])('opens on %s on Windows', async (_name, init) => {
    withPlatform('windows')
    await render()
    await pressMenuKey(find('[data-test="control"]'), init)
    expect(menuRows()).toHaveLength(1)
  })

  it("opens from the row's focused control, and gives focus back after the copy", async () => {
    await render()
    const control = find('[data-test="control"]')
    const event = await pressMenuKey(control)
    expect(event.defaultPrevented).toBe(true)
    expect(menuRows()).toHaveLength(1)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await settle()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(DRIVE_LINK)
    expect(document.activeElement).toBe(control)
  })

  it('opens from a text field, whose right-click keeps the edit menu', async () => {
    await render()
    await pressMenuKey(find('[data-test="field"]'))
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(
      'https://getcmdr.com/go/settings/updates-privacy/analytics.email',
    )
  })

  it('leaves Enter and other combos to the control', async () => {
    await render()
    const control = find('[data-test="control"]')
    for (const init of [{ ctrlKey: false }, { shiftKey: true }, { altKey: true }]) {
      expect((await pressMenuKey(control, init)).defaultPrevented).toBe(false)
    }
    expect(menuRows()).toEqual([])
  })

  it('does nothing outside a setting row', async () => {
    await render()
    expect((await pressMenuKey(find('[data-test="outside"]'))).defaultPrevented).toBe(false)
    expect(menuRows()).toEqual([])
  })
})

describe('Tab stops', () => {
  beforeEach(() => withPlatform('macos'))

  it('adds none to a row whose control takes focus', async () => {
    await render()
    expect(row('indexing.askForEachDrive').hasAttribute('tabindex')).toBe(false)
    expect(row('indexing.askForEachDrive').hasAttribute('role')).toBe(false)
  })

  it.each([
    ['its note', 'Turn on drive indexing first.', 'Turn on drive indexing first.'],
    ['its badge, with no note', undefined, 'Off with drive indexing'],
  ])('makes a disabled row one, named by its label and described by %s', async (_name, disabledNote, spoken) => {
    await render({ disabled: true, disabledNote })
    const disabled = row('indexing.askForEachDrive')
    expect(disabled.tabIndex).toBe(0)
    expect(disabled.getAttribute('role')).toBe('group')
    expect(document.getElementById(disabled.getAttribute('aria-labelledby') ?? '')?.textContent).toBe(
      'Ask for each drive',
    )
    expect(document.getElementById(disabled.getAttribute('aria-describedby') ?? '')?.textContent).toContain(spoken)
    await pressMenuKey(disabled)
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(DRIVE_LINK)
  })

  it('leaves a disabled row alone where no link menu hosts it (onboarding)', async () => {
    const children = createRawSnippet(() => ({ render: () => '<span></span>' }))
    components.push(
      mount(SettingRow, {
        target,
        props: { id: 'analytics.enabled', label: 'Usage stats', description: '', disabled: true, children },
      }),
    )
    await tick()
    expect(row('analytics.enabled').hasAttribute('tabindex')).toBe(false)
  })
})

describe('the auto-rendered Advanced rows', () => {
  it('carry the menu and the deep-link anchor too', async () => {
    const Advanced = createRawSnippet(() => ({
      render: () => '<div></div>',
      setup: (host) => {
        const section = mount(AdvancedSection, { target: host, props: { searchQuery: '' } })
        return () => void unmount(section)
      },
    }))
    components.push(mount(SettingLinkMenu, { target, props: { children: Advanced } }))
    await tick()
    const rows = [...document.querySelectorAll<HTMLElement>('.advanced-setting-row')]
    expect(rows.length).toBeGreaterThan(10)
    for (const el of rows) expect(el.id).toBe(settingAnchorId(el.dataset.settingId as 'advanced.dragThreshold'))

    await rightClick(row('advanced.dragThreshold'))
    await pickCopy()
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(
      'https://getcmdr.com/go/settings/advanced/advanced.dragThreshold',
    )
  })
})
