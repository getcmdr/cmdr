/**
 * The Windows smoke (task 54 of `docs/specs/windows-port-plan.md`): the app comes up, lists a
 * folder, enters and leaves it, copies, renames, deletes to the Recycle Bin, opens its in-page
 * menu bar, and quits from it. One run of each core flow, end to end, on a hosted
 * `windows-latest` runner (`scripts/e2e-windows.sh`, the `e2e-windows-lane.yml` lane).
 *
 * It runs only under its own `smoke` shard kind (`playwright.config.ts`), never in the macOS or
 * Linux lanes: the full suite covers every flow here more deeply there, and the last test QUITS
 * the app, which would take every later spec in a shard down with it. It still runs on any OS
 * with `CMDR_E2E_SHARD_KIND=smoke`, which is how to try it from a Mac; the Recycle Bin read is
 * the one Windows-only step.
 *
 * Kept small on purpose: each test is a flow a person meets in their first minute, so a red here
 * says "Windows is broken for everyone", and the full suite stays the place for edge cases.
 */

import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { waitBudget } from './wait-budget.js'
import { captureTest, test, expect } from './fixtures.js'
import { pingAppSocket } from './app-death.js'
import { restoreFixtureTree } from '../e2e-shared/fixture-manifest.js'
import { recreateFixtures } from '../e2e-shared/fixtures.js'
import {
  dismissAllToasts,
  drainOperations,
  ensureAppReady,
  expectAndDismissToast,
  expectedLeftPaneEntries,
  fileExistsInFocusedPane,
  fileExistsInPane,
  getFixtureRoot,
  moveCursorToFile,
  setRenameInput,
  waitForTransferUiToSettle,
  TRANSFER_DIALOG,
  type PageLike,
} from './helpers.js'
import { defaultKey } from './helpers/registry-keys.js'

const DELETE_DIALOG = '[data-dialog-id="delete-confirmation"]'
const BAR_TITLES = '[role="menubar"] > [role="menuitem"]'
const BAR_MENU = '[role="menu"][data-command-menu="bar"]'
/** The bar's Quit row (Exit on Windows): `crates/cmdr-menu/src/ids.rs`. */
const QUIT_ROW = `${BAR_MENU} [data-menu-id="quit"]`

/** Waits for the focused pane to be the one at `index` (0 left, 1 right). */
async function expectFocusedPane(page: PageLike, index: number): Promise<void> {
  await expect
    .poll(
      async () =>
        page.evaluate<boolean>(
          `!!document.querySelectorAll('.file-pane')[${String(index)}]?.classList.contains('is-focused')`,
        ),
      { timeout: waitBudget(3000) },
    )
    .toBeTruthy()
}

/** How many of the bar's menus are open right now. */
function openBarMenus(page: PageLike): Promise<number> {
  return page.evaluate<number>(`document.querySelectorAll(${JSON.stringify(BAR_MENU)}).length`)
}

/**
 * Opens the bar's menu that holds `menuId` with a pointer press on each title in turn, the way
 * a click opens it (`MenuBar.svelte` opens on `pointerdown`). Returns the title's index.
 */
async function openBarMenuHolding(page: PageLike, menuId: string): Promise<number> {
  await page.waitForSelector(BAR_TITLES, waitBudget(5000))
  const count = await page.evaluate<number>(`document.querySelectorAll(${JSON.stringify(BAR_TITLES)}).length`)
  for (let index = 0; index < count; index++) {
    await pressBarTitle(page, index)
    await expect.poll(() => openBarMenus(page), { timeout: waitBudget(3000) }).toBeGreaterThan(0)
    const holds = await page.evaluate<boolean>(
      `!!document.querySelector(${JSON.stringify(`${BAR_MENU} [data-menu-id="${menuId}"]`)})`,
    )
    if (holds) return index
    await pressBarTitle(page, index)
    await expect.poll(() => openBarMenus(page), { timeout: waitBudget(3000) }).toBe(0)
  }
  throw new Error(`no bar menu holds \`${menuId}\``)
}

/** A mouse press on the bar's `index`th title. */
async function pressBarTitle(page: PageLike, index: number): Promise<void> {
  await page.evaluate(`(function(){
      var title = document.querySelectorAll(${JSON.stringify(BAR_TITLES)})[${String(index)}];
      var r = title.getBoundingClientRect();
      title.dispatchEvent(new PointerEvent('pointerdown', {
        bubbles: true, cancelable: true, composed: true, button: 0, pointerId: 1, pointerType: 'mouse',
        isPrimary: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2,
      }));
  })()`)
}

/** The names in the Recycle Bin, as Explorer lists them (the shell's namespace 10). */
function recycleBinNames(): string[] {
  const out = execFileSync(
    'powershell.exe',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      '(New-Object -ComObject Shell.Application).NameSpace(10).Items() | ForEach-Object { $_.Name }',
    ],
    { encoding: 'utf8' },
  )
  return out
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== '')
}

// The flows, in a describe so their hooks stay off the quit test below: it ends the app, and a
// hook that asks a dead app to drain its operations would fail it.
test.describe('Windows smoke', () => {
  test.beforeEach(() => {
    recreateFixtures(getFixtureRoot())
  })

  // One hook, drain first: a restore under a live operation deletes its source from under it.
  test.afterEach(async ({ tauriPage }) => {
    await drainOperations(tauriPage)
    restoreFixtureTree(getFixtureRoot())
  })

  test('launches and lists the fixture folder in both panes', async ({ tauriPage }) => {
    const fixtureRoot = getFixtureRoot()
    // Every top-level entry of `left/`, read off the backend listing, not only the default three.
    await ensureAppReady(tauriPage, { leftPane: expectedLeftPaneEntries(fixtureRoot) })
    await expect.poll(() => fileExistsInPane(tauriPage, 'file-a.txt', 0), { timeout: waitBudget(3000) }).toBeTruthy()
    // The right pane opened `right/`, which is empty: no row but `..`.
    await expect.poll(() => fileExistsInPane(tauriPage, 'file-a.txt', 1), { timeout: waitBudget(3000) }).toBeFalsy()
  })

  test('enters a folder with Enter and goes back up with its parent key', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    expect(await moveCursorToFile(tauriPage, 'sub-dir')).toBe(true)
    await tauriPage.keyboard.press(defaultKey('nav.open'))
    await expect
      .poll(() => fileExistsInFocusedPane(tauriPage, 'nested-file.txt'), { timeout: waitBudget(5000) })
      .toBeTruthy()

    await tauriPage.keyboard.press(defaultKey('nav.parent'))
    await expect
      .poll(() => fileExistsInFocusedPane(tauriPage, 'file-a.txt'), { timeout: waitBudget(5000) })
      .toBeTruthy()
    await expect
      .poll(() => fileExistsInFocusedPane(tauriPage, 'nested-file.txt'), { timeout: waitBudget(3000) })
      .toBeFalsy()
  })

  test('copies a file to the other pane', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    const fixtureRoot = getFixtureRoot()
    expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)

    await tauriPage.keyboard.press(defaultKey('file.copy'))
    await tauriPage.waitForSelector(`${TRANSFER_DIALOG} .btn-primary`, waitBudget(5000))
    await tauriPage.click(`${TRANSFER_DIALOG} .btn-primary`)

    await expect
      .poll(() => fs.existsSync(path.join(fixtureRoot, 'right', 'file-a.txt')), { timeout: waitBudget(10000) })
      .toBeTruthy()
    expect(fs.existsSync(path.join(fixtureRoot, 'left', 'file-a.txt'))).toBe(true)
    expect(fs.readFileSync(path.join(fixtureRoot, 'right', 'file-a.txt'), 'utf8')).toBe(
      fs.readFileSync(path.join(fixtureRoot, 'left', 'file-a.txt'), 'utf8'),
    )
    await expect.poll(() => fileExistsInPane(tauriPage, 'file-a.txt', 1), { timeout: waitBudget(5000) }).toBeTruthy()
    await expectAndDismissToast(tauriPage, 'Copied 1 file.', { timeout: waitBudget(10000) })
  })

  test('renames a file in place', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    const fixtureRoot = getFixtureRoot()
    expect(await moveCursorToFile(tauriPage, 'file-b.txt')).toBe(true)

    await tauriPage.keyboard.press(defaultKey('file.rename'))
    await tauriPage.waitForSelector('.rename-input', waitBudget(3000))
    await setRenameInput(tauriPage, 'renamed-on-windows.txt')
    await tauriPage.press('.rename-input', 'Enter')

    await expect
      .poll(async () => !(await tauriPage.isVisible('.rename-input')), { timeout: waitBudget(5000) })
      .toBeTruthy()
    await expect
      .poll(() => fs.existsSync(path.join(fixtureRoot, 'left', 'renamed-on-windows.txt')), {
        timeout: waitBudget(5000),
      })
      .toBeTruthy()
    expect(fs.existsSync(path.join(fixtureRoot, 'left', 'file-b.txt'))).toBe(false)
    await expect
      .poll(() => fileExistsInFocusedPane(tauriPage, 'renamed-on-windows.txt'), { timeout: waitBudget(5000) })
      .toBeTruthy()
  })

  test('deletes a file to the Recycle Bin', async ({ tauriPage }) => {
    // Its own name, so the Recycle Bin read below can't match a file an earlier run threw away.
    const name = `smoke-delete-${String(Date.now())}.txt`
    const fixtureRoot = getFixtureRoot()
    fs.writeFileSync(path.join(fixtureRoot, 'left', name), 'to the bin')
    await ensureAppReady(tauriPage, { leftPane: [name, 'file-a.txt'] })
    expect(await moveCursorToFile(tauriPage, name)).toBe(true)

    await tauriPage.keyboard.press(defaultKey('file.delete'))
    // The trash variant: its confirm button is primary, where a permanent delete's is danger.
    await tauriPage.waitForSelector(`${DELETE_DIALOG} .btn-primary`, waitBudget(5000))
    await tauriPage.click(`${DELETE_DIALOG} .btn-primary`)

    await expect
      .poll(() => fs.existsSync(path.join(fixtureRoot, 'left', name)), { timeout: waitBudget(10000) })
      .toBeFalsy()
    await waitForTransferUiToSettle(tauriPage)
    await expect.poll(() => fileExistsInFocusedPane(tauriPage, name), { timeout: waitBudget(5000) }).toBeFalsy()
    await dismissAllToasts(tauriPage)

    if (process.platform === 'win32') {
      // Explorer may hide the extension, so match on the stem.
      const stem = name.replace(/\.txt$/, '')
      expect(recycleBinNames().some((entry) => entry.startsWith(stem))).toBe(true)
    }
  })

  test('the in-page menu bar opens a menu and closes it again', async ({ tauriPage }) => {
    test.skip(process.platform === 'darwin', 'macOS draws the system menu bar, not the page')
    await ensureAppReady(tauriPage)
    const index = await openBarMenuHolding(tauriPage, 'quit')
    expect(await tauriPage.isVisible(QUIT_ROW)).toBe(true)
    await pressBarTitle(tauriPage, index)
    await expect.poll(() => openBarMenus(tauriPage), { timeout: waitBudget(3000) }).toBe(0)
  })
})

// LAST, and on the bare `captureTest`: it ends the app on purpose, which the auto fixtures'
// dead-app breaker and leak guard would report as a failure. The launcher then checks the
// process exited, and with code 0 (`scripts/e2e-windows.sh`).
captureTest('quits cleanly from the menu bar', async ({ tauriPage }) => {
  captureTest.skip(process.platform === 'darwin', 'macOS draws the system menu bar, not the page')
  await ensureAppReady(tauriPage)
  await openBarMenuHolding(tauriPage, 'quit')
  await tauriPage.evaluate(`document.querySelector(${JSON.stringify(QUIT_ROW)}).click()`)
  // Gone means the plugin stops answering: the process is on its way out.
  await expect.poll(() => pingAppSocket(waitBudget(1000)), { timeout: waitBudget(15000) }).not.toBeNull()
})
