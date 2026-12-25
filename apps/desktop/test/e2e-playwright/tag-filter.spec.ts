/**
 * E2E for filtering a pane by Finder tags (#2130), on the real disk (macOS: Finder tags are a macOS fact, so the
 * whole file skips elsewhere):
 * - "Filter by tag…" narrows the pane as a tag is picked, Esc closes the popover and keeps the pick, and the next Esc
 *   brings every file back;
 * - typing `tag:red` does the same, from a folder whose tags nobody had asked for.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import {
  dismissAllToasts,
  dismissOverlay,
  dispatchMenuCommand,
  ensureAppReady,
  ensureExplorerFocused,
  moveCursorToFile,
} from './helpers.js'
import { ensureMcpClient, mcpCall, mcpNavToPath } from '../e2e-shared/mcp-client.js'
import {
  ensureColumnsFixture,
  openFixtureInLeftPane,
  removeColumnsFixture,
  visibleFileNames,
} from './column-helpers.js'

type Page = Parameters<typeof ensureAppReady>[0]

// oxlint-disable-next-line typescript/unbound-method -- conditional skip
const describeMac = process.platform === 'darwin' ? test.describe : test.describe.skip

const POPOVER = '[data-testid="tag-filter"]'
const FIELD = `${POPOVER} [role="combobox"]`
/** The folder's files (`column-helpers.ts`), and the one tagged Red. */
const EVERY_FILE = 6
const RED_FILE = 'm-red.txt'

async function popoverIsOpen(tauriPage: Page): Promise<boolean> {
  return tauriPage.evaluate<boolean>(`!!document.querySelector('${POPOVER}')`)
}

async function expectOnlyRed(tauriPage: Page): Promise<void> {
  await expect.poll(async () => visibleFileNames(tauriPage), { timeout: waitBudget(8000) }).toEqual([RED_FILE])
}

async function expectEveryFile(tauriPage: Page): Promise<void> {
  await expect
    .poll(async () => (await visibleFileNames(tauriPage)).length, { timeout: waitBudget(8000) })
    .toBe(EVERY_FILE)
}

/** The Filter badge's text, or `''` with none up. */
async function badgeText(tauriPage: Page): Promise<string> {
  return tauriPage.evaluate<string>(
    `document.querySelector('.file-pane.is-focused .type-to-jump-indicator')?.textContent?.trim() ?? ''`,
  )
}

describeMac('Filter by tag', () => {
  test.beforeEach(async ({ tauriPage }) => {
    const fixtureDir = ensureColumnsFixture()
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    await openFixtureInLeftPane(tauriPage, fixtureDir, 'full', mcpNavToPath)
    expect(await moveCursorToFile(tauriPage, RED_FILE)).toBeTruthy()
  })

  test.afterEach(async ({ tauriPage }) => {
    if (await popoverIsOpen(tauriPage).catch(() => false)) await dismissOverlay(tauriPage).catch(() => {})
    // Leaving the folder drops its filter.
    await mcpCall('nav_to_parent', { pane: 'left' }).catch(() => {})
    await ensureExplorerFocused(tauriPage).catch(() => {})
    removeColumnsFixture()
  })

  test('picks in the popover, keeps the pick on Esc, and clears it on the next', async ({ tauriPage }) => {
    await dispatchMenuCommand(tauriPage, 'pane.filterByTag')
    await expect
      .poll(async () => tauriPage.evaluate<boolean>(`!!document.querySelector('${FIELD}')`), {
        message: "the popover opens and its field shows once the folder's tags are read",
        timeout: waitBudget(8000),
      })
      .toBeTruthy()

    await tauriPage.fill(FIELD, 'red')
    await tauriPage.keyboard.press('Enter')
    await expectOnlyRed(tauriPage)
    expect(await popoverIsOpen(tauriPage)).toBe(true)

    await tauriPage.keyboard.press('Escape')
    await expect.poll(async () => popoverIsOpen(tauriPage), { timeout: waitBudget(8000) }).toBe(false)
    await expectOnlyRed(tauriPage)
    expect(await badgeText(tauriPage)).toContain('tag:red')

    await tauriPage.keyboard.press('Escape')
    await expectEveryFile(tauriPage)
    expect(await badgeText(tauriPage)).toBe('')
  })

  test('typing tag:red filters the pane, and Esc brings every file back', async ({ tauriPage }) => {
    for (const key of 'tag:red') await tauriPage.keyboard.press(key)
    await expectOnlyRed(tauriPage)
    expect(await badgeText(tauriPage)).toContain('tag:red')

    await tauriPage.keyboard.press('Escape')
    await expectEveryFile(tauriPage)
    // The first typed filter of a profile shows a one-time hint that stays until closed.
    await dismissAllToasts(tauriPage)
  })
})
