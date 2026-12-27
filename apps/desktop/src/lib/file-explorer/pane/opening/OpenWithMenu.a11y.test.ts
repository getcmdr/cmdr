/**
 * Tier 3 a11y test for `OpenWithMenu.svelte`: the menu with its apps listed, a letter and a gone app
 * among them, and one row's letter being set. The rows' logic is `open-with-menu.svelte.test.ts`'s.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'

const m = vi.hoisted(() => ({ openWithMenuApps: vi.fn(), openWithMenuRemembered: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  ...m,
  onSendToChanged: vi.fn(() => Promise.resolve(() => {})),
}))

import type { OpenWithMenuApps, SendToList, SendToView } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import OpenWithMenu from './OpenWithMenu.svelte'

const view = (name: string, letter: string | null, gone: boolean): SendToView => ({
  app: { bundleId: `com.example.${name}`, path: `/Applications/${name}.app`, displayName: name },
  status: gone ? { kind: 'notFound' } : { kind: 'found', path: `/Applications/${name}.app` },
  icon: null,
  letter,
})
const REMEMBERED: SendToList = {
  revision: 1,
  seq: 1,
  apps: [view('Editor', 'E', false), view('Old', null, true)],
}
const APPS: OpenWithMenuApps = {
  suggested: [{ app: view('Viewer', null, false).app, icon: null, isDefault: false }],
  holdAFolder: false,
}

let menu: { toggle: () => Promise<void> } & Record<string, unknown>

beforeEach(async () => {
  m.openWithMenuApps.mockResolvedValue(APPS)
  m.openWithMenuRemembered.mockResolvedValue(REMEMBERED)
  const pane = document.createElement('div')
  document.body.appendChild(pane)
  menu = mount(OpenWithMenu, {
    target: document.body,
    props: {
      getPaneElement: () => pane,
      readRows: () =>
        Promise.resolve({ paths: ['/dir/a', '/dir/b'], listingId: 'listing-1', fileCount: 2, folderCount: 0 }),
      restoreFocus: () => {},
    },
  })
  await menu.toggle()
  flushSync()
  await tick()
})

afterEach(async () => {
  await unmount(menu)
  document.body.replaceChildren()
})

const press = (key: string) => {
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
  flushSync()
}

describe('OpenWithMenu a11y', () => {
  it('has no violations with its apps listed, and names the gone one', async () => {
    const rows = [...document.querySelectorAll('[data-menu-row]')].map((row) => row.textContent.trim())
    expect(rows).toHaveLength(4)
    expect(rows[1]).toContain('Old (not installed)')
    await expectNoA11yViolations(document.body)
  })

  it('has no violations while a letter is being set', async () => {
    press('ArrowRight')
    await tick()
    press('Enter')
    await tick()
    expect(document.querySelector('input')).not.toBeNull()
    await expectNoA11yViolations(document.body)
  })
})
