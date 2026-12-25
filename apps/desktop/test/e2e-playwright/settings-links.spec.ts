/**
 * Links from outside Cmdr that open Settings at one setting (`cmdr://settings/…/<settingId>`), and
 * "Copy link to this setting", which makes the web twin of one (#2420).
 *
 * Each test hands the raw link text to the door every OS uses (`settings_link::open_settings_link`,
 * through the E2E-only `e2e_open_settings_link` command), so the parser, the main window's
 * listener, the registry lookup, the Settings window, the scroll, and the flash all run for real.
 * What isn't covered here is the OS carrying a link to that door.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { closeScopedWindow, openSettingsWindowViaProd } from './helpers.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

/** The last row of the long "Navigation & file ops" page, so landing on it takes a scroll. */
const FAR_ROW = 'operationLog.maxSize'
/** A row the Advanced page generates from the registry, far enough down to need a scroll too. */
const ADVANCED_ROW = 'fileOperations.maxConflictsToShow'

const SEARCH_INPUT = '.search-container input.text-field-control'

/** Not awaited in the page: the reply mustn't wait on a window the link opens. */
async function openLink(main: TauriPage, link: string): Promise<void> {
  await main.evaluate(`window.__TAURI_INTERNALS__.invoke('e2e_open_settings_link', ${JSON.stringify({ raw: link })})`)
}

function waitForSettingsWindow(main: TauriPage): Promise<TauriPage> {
  return main.waitForWindow((w) => w.label === 'settings', { timeout: waitBudget(10000) })
}

/**
 * The ids of every element that has flashed in this window since the first call, which arms the
 * watch. A flash lasts about a second, so polling for the class itself could look between two
 * flashes; the observer remembers. It lives on `document`, so a call made before the page replaced
 * the window's first document arms the new one on the next poll.
 */
function flashedIds(settings: TauriPage): Promise<string[]> {
  return settings.evaluate<string[]>(`(function () {
    if (!window.__cmdrFlashedIds) {
      var seen = (window.__cmdrFlashedIds = []);
      var look = function () {
        document.querySelectorAll('.settings-flash').forEach(function (el) {
          var id = el.id || el.dataset.sectionId || el.className;
          if (seen.indexOf(id) === -1) seen.push(id);
        });
      };
      new MutationObserver(look).observe(document, {
        subtree: true, childList: true, attributes: true, attributeFilter: ['class'],
      });
      look();
    }
    return window.__cmdrFlashedIds;
  })()`)
}

/** Waits for `settingId`'s row to flash, alone, and for the page to come to rest with it in view. */
async function expectLandedOn(settings: TauriPage, settingId: string): Promise<void> {
  const rowId = `setting-${settingId}`
  await expect.poll(() => flashedIds(settings), { timeout: waitBudget(5000), intervals: [50] }).toEqual([rowId])

  let lastTop: number | null = null
  await expect
    .poll(
      async () => {
        const row = await settings.evaluate<{ top: number; inView: boolean; scrolled: boolean } | null>(`(function () {
          var row = document.getElementById(${JSON.stringify(rowId)});
          var scroller = document.querySelector('.settings-content-wrapper');
          if (!row || !scroller) return null;
          var r = row.getBoundingClientRect();
          var s = scroller.getBoundingClientRect();
          return {
            top: r.top,
            inView: r.height > 0 && r.top >= s.top && r.bottom <= s.bottom,
            scrolled: scroller.scrollTop > 0,
          };
        })()`)
        // The scroll is smooth, so only two equal reads in a row are a resting place.
        const resting = row !== null && row.top === lastTop
        lastTop = row?.top ?? null
        return { resting, inView: row?.inView, scrolled: row?.scrolled }
      },
      { timeout: waitBudget(5000) },
    )
    .toEqual({ resting: true, inView: true, scrolled: true })
}

test.describe('Links to a setting', () => {
  test.afterEach(async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    if ((await main.listWindows()).some((w) => w.label === 'settings')) {
      await closeScopedWindow(main, main, 'settings')
    }
  })

  // The stale decoration on the first one is on purpose: only the last segment counts.
  for (const [what, settingId, link] of [
    ['a setting far down its page', FAR_ROW, `cmdr://settings/an-old-page-name/${FAR_ROW}`],
    ['an Advanced setting', ADVANCED_ROW, `cmdr://settings/advanced/${ADVANCED_ROW}`],
  ] as const) {
    test(`a link to ${what} opens Settings with its row in view, and flashes it`, async ({ tauriPage }) => {
      const main = tauriPage as TauriPage
      await openLink(main, link)
      await expectLandedOn(await waitForSettingsWindow(main), settingId)
    })
  }

  test('a link leaves the page and the search an open Settings window was on', async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    const settings = await openSettingsWindowViaProd(main)
    await settings.waitForSelector(SEARCH_INPUT, waitBudget(5000))
    await settings.fill(SEARCH_INPUT, 'MCP')
    await settings.waitForSelector('[data-section-id="ai-mcp-server"]', waitBudget(3000))
    expect(await settings.count(`[id="setting-${FAR_ROW}"]`)).toBe(0)
    expect(await flashedIds(settings)).toEqual([])

    await openLink(main, `cmdr://settings/behavior/navigation-file-ops/${FAR_ROW}`)

    await expectLandedOn(settings, FAR_ROW)
    expect(await settings.inputValue(SEARCH_INPUT)).toBe('')
  })

  test("a link to a setting this build doesn't know opens Settings on a page with rows", async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    await openLink(main, 'cmdr://settings/behavior/no.suchSetting')
    const settings = await waitForSettingsWindow(main)
    await expect
      .poll(() => settings.count('.settings-content-wrapper [data-setting-id]'), { timeout: waitBudget(5000) })
      .toBeGreaterThan(0)
  })

  test('"Copy link to this setting" puts the web link on the clipboard', async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    const readClipboard = () => main.evaluate<string | null>(`window.__TAURI_INTERNALS__.invoke('read_clipboard_text')`)
    // So a link an earlier run left there can't pass for this one.
    await main.evaluate(`window.__TAURI_INTERNALS__.invoke('copy_to_clipboard', { text: 'nothing copied yet' })`)
    expect(await readClipboard()).toBe('nothing copied yet')

    await openLink(main, `cmdr://settings/${FAR_ROW}`)
    const settings = await waitForSettingsWindow(main)
    await expectLandedOn(settings, FAR_ROW)
    await settings.evaluate(`(function () {
      var label = document.querySelector('[id="setting-${FAR_ROW}"] [data-setting-label]');
      var r = label.getBoundingClientRect();
      label.dispatchEvent(new PointerEvent('contextmenu', {
        bubbles: true, cancelable: true, composed: true, button: 2, buttons: 2,
        clientX: r.left + 5, clientY: r.top + r.height / 2,
      }));
    })()`)
    const copyRow = '[data-menu] [data-menu-row="copy-link"]'
    await settings.waitForSelector(copyRow, waitBudget(3000))
    await settings.click(copyRow)

    await expect
      .poll(readClipboard, { timeout: waitBudget(3000) })
      .toBe(`https://getcmdr.com/go/settings/behavior/navigation-file-ops/${FAR_ROW}`)
  })
})
