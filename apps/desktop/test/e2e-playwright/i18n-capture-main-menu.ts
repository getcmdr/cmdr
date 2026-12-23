/**
 * The main window's menus, for the i18n screenshot-capture driver, on the systems whose page draws
 * them (Windows and Linux: `#lib/platform`'s `pageDrawsMenuBar`). On macOS the OS owns the bar and
 * nothing here finds a control, so the step stages nothing there.
 *
 * One surface per menu, open. GNOME puts them all behind one main-menu button; every other desktop
 * shows a bar of titles. Both are walked through the menu ids the rows carry, ❌ never a label.
 *
 * The rows' text comes from the backend (`menu_t`), so the key sink never hears of it. The surface
 * names its keys itself: the `menu.*` messages that read exactly like a row on screen. The OCR check
 * then holds the picture to it like any other (`scripts/supplement-coupling.ts`).
 */

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { waitBudget } from './wait-budget.js'
import { expect } from './fixtures.js'
import { ensureAppReady } from './helpers.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'
import { SUPPLEMENT_PLATFORMS } from '../../scripts/capture-platforms.js'
import { pickPlatformBranch } from '../../src/lib/intl/platform-select.js'
import { type SurfaceEntry, captureSurface } from './i18n-capture-helpers.js'

const BUTTON = '.main-menu-button'
const TITLES = '[role="menubar"] > [role="menuitem"]'
const MENU = '.command-menu-surface'

/** The `menu.*` messages as a system reads them: text → its keys. */
function menuKeysByText(): Map<string, string[]> {
  const here = dirname(fileURLToPath(import.meta.url))
  const path = join(here, '..', '..', 'src', 'lib', 'intl', 'messages', 'en', 'menu.json')
  const readers = SUPPLEMENT_PLATFORMS.filter(({ id }) => id === process.platform).map(({ reader }) => reader)
  const byText = new Map<string, string[]>()
  for (const [key, value] of Object.entries(JSON.parse(readFileSync(path, 'utf8')) as Record<string, unknown>)) {
    if (key.startsWith('@') || typeof value !== 'string') continue
    for (const reader of readers) {
      const text = pickPlatformBranch(value, reader)
      byText.set(text, [...(byText.get(text) ?? []), key])
    }
  }
  return byText
}

/** Presses `selector`'s first match with the left button, the way the menus listen for it. */
async function press(main: TauriPage, selector: string): Promise<void> {
  await main.evaluate(`(function(){
    var el = document.querySelector(${JSON.stringify(selector)});
    if (!el) throw new Error('nothing matches ' + ${JSON.stringify(selector)});
    el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0 }));
  })()`)
}

const openMenus = (main: TauriPage): Promise<number> =>
  main.evaluate<number>(`document.querySelectorAll(${JSON.stringify(MENU)}).length`)

/** Closes whatever menu is up by pressing its opener again, and waits for it to go. */
async function closeMenus(main: TauriPage, opener: string): Promise<void> {
  if ((await openMenus(main)) > 0) await press(main, opener)
  await expect.poll(() => openMenus(main), { timeout: waitBudget(3000) }).toBe(0)
}

/** One menu's surface: how to open it, and the control that closes it again. */
interface MenuStop {
  id: string
  opener: string
  open: () => Promise<void>
}

/** The main-menu button's menus: the button's own, then each submenu opened beside it. */
async function buttonStops(main: TauriPage): Promise<MenuStop[]> {
  await press(main, BUTTON)
  await main.waitForSelector(MENU, 3000)
  const ids = await main.evaluate<string[]>(
    `Array.from(document.querySelectorAll('${MENU} [aria-haspopup="menu"]')).map(function(row){ return row.dataset.menuId; })`,
  )
  await closeMenus(main, BUTTON)
  return ids.map((id) => ({
    id,
    opener: BUTTON,
    open: async () => {
      await press(main, BUTTON)
      await main.waitForSelector(MENU, 3000)
      await main.evaluate(`document.querySelector('${MENU} [data-menu-id="${id}"]').click()`)
      await expect.poll(() => openMenus(main), { timeout: waitBudget(3000) }).toBe(2)
    },
  }))
}

/** The bar's menus, one per title. */
async function barStops(main: TauriPage): Promise<MenuStop[]> {
  const count = await main.evaluate<number>(`document.querySelectorAll(${JSON.stringify(TITLES)}).length`)
  return Array.from({ length: count }, (_, index) => {
    const opener = `${TITLES}:nth-child(${String(index + 1)})`
    return {
      id: String(index + 1),
      opener,
      open: async () => {
        await press(main, opener)
        await main.waitForSelector(MENU, 3000)
      },
    }
  })
}

/** The labels of every row on screen, as drawn, without a parenthesized access letter. */
const rowLabels = (main: TauriPage): Promise<string[]> =>
  main.evaluate<string[]>(`Array.from(document.querySelectorAll('${MENU} .command-menu-label')).map(function(label){
    var copy = label.cloneNode(true);
    copy.querySelectorAll('[aria-hidden]').forEach(function(suffix){ suffix.remove(); });
    return copy.textContent.trim();
  })`)

/** Captures every menu of the main window (`main-menu-<id>`), where the page draws them. */
export async function captureMainMenus(
  main: TauriPage,
  report: Record<string, SurfaceEntry>,
  failed: string[],
): Promise<void> {
  await ensureAppReady(main)
  const stops = (await main.isVisible(BUTTON)) ? await buttonStops(main) : await barStops(main)
  const keysByText = menuKeysByText()
  for (const { id, opener, open } of stops) {
    const label = `main-menu-${id.replaceAll('_', '-')}`
    let shown: string[] = []
    try {
      await captureSurface(label, report, failed, async () => {
        await open()
        shown = await rowLabels(main)
        return { page: main, readySelector: MENU }
      })
      if (label in report) report[label].keys = shown.flatMap((text) => keysByText.get(text) ?? []).sort()
    } finally {
      await closeMenus(main, opener)
    }
  }
}
