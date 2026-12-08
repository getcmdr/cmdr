import { test, expect, type Locator, type Page } from '@playwright/test'
import { collectPageErrors, skipWithoutDemo, visitorOf } from './demo-support.js'

// The full demo suite: the `demo`, `demo-mac`, and `demo-linux` Playwright projects (a Windows, a Mac,
// and a Linux visitor; `visitorOf` says which keys and words each gets), run against a demo built from the same sources
// (the release pipeline's `demo` job, the nightly CI run), never the website lane's released image.
// Where each suite runs: `demo-support.ts`. Boot, indexing, and the first listing: `demo-smoke.spec.ts`.
skipWithoutDemo()

// Every command the app called got an answer or a decided refusal: a gap nobody decided on lands in
// `__cmdrDemo.unanswered` (`apps/desktop/src/lib/demo/unanswered.ts`), and fails the test that hit it.
test.afterEach(async ({ page }) => {
  const gaps = await page
    .evaluate(() => {
      const demo = (window as unknown as { __cmdrDemo?: { unanswered: Map<string, number> } }).__cmdrDemo
      return demo ? [...demo.unanswered.keys()] : []
    })
    .catch(() => [])
  expect(gaps, 'commands the demo has no answer for').toEqual([])
})

test.describe('Browser demo', () => {
  // ⌘F runs the real search core in the WASM module (crates/cmdr-demo, `search.rs`) over the
  // volume the panes list. Enter (Go to file) lands the pane's cursor on the found file.
  test('finds a file with ⌘F and Enter lands the cursor on it', async ({ page }) => {
    const errors = collectPageErrors(page)
    await page.goto('/demo/')
    const pane = page.locator('.file-pane').first()
    await expect(pane.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
    const dialog = page.getByRole('dialog')
    // Focus takes a moment to land on a pane after boot.
    const { mod } = await visitorOf(page)
    await expect(async () => {
      if (!(await dialog.isVisible())) await page.keyboard.press(`${mod}+f`)
      await expect(dialog).toBeVisible({ timeout: 1_000 })
    }).toPass({ timeout: 10_000 })

    await page.keyboard.type('annual report')
    await expect(dialog.getByText('Annual report.pdf')).toBeVisible()
    await expect(dialog.getByText('1 of 1 result').first()).toBeVisible()
    await page.keyboard.press('Enter')

    await expect(dialog).toHaveCount(0)
    await expect(pane.locator('.file-entry[data-filename="Annual report.pdf"]')).toHaveClass(/is-under-cursor/)
    expect(errors.map((error) => error.message)).toEqual([])
  })

  // The browser keeps the new query's own key (Ctrl+N / ⌘N opens a window), so the demo gives the
  // search dialog another one through the shortcut store's host defaults, and the dialog's own hint
  // names it (`apps/desktop/src/lib/demo/browser-shortcuts.ts`).
  test('starts a new search query on the demo’s stand-in key, which its hint names', async ({ page }) => {
    await page.goto('/demo/')
    const pane = page.locator('.file-pane').first()
    await expect(pane.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
    const dialog = page.getByRole('dialog')
    const { mod, newQuery } = await visitorOf(page)
    await expect(async () => {
      if (!(await dialog.isVisible())) await page.keyboard.press(`${mod}+f`)
      await expect(dialog).toBeVisible({ timeout: 1_000 })
    }).toPass({ timeout: 10_000 })
    const emptyState = dialog.locator('.empty-state')
    await expect(emptyState.locator('kbd.shortcut-chip').first()).toHaveText(newQuery.shown)

    await page.keyboard.type('annual report')
    await expect(dialog.getByText('Annual report.pdf')).toBeVisible()
    await page.keyboard.press(newQuery.press)

    await expect(dialog.getByText('Annual report.pdf')).toHaveCount(0)
    await expect(emptyState).toBeVisible()
    await expect(page.locator(':focus')).toHaveValue('')
  })

  // Go to folder (⌘G, Ctrl+G) runs the desktop's own resolution in the WASM module (`go_to.rs` over
  // `cmdr_fs::go_to_path`): a typed folder navigates, a missing one lands on its nearest folder with
  // the app's toast, and the jump lands in the dialog's recents.
  test('goes to a typed folder, and to the nearest one for a path that isn’t there', async ({ page }) => {
    const errors = collectPageErrors(page)
    await page.goto('/demo/')
    const pane = page.locator('.file-pane').first()
    await expect(pane.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
    const { mod } = await visitorOf(page)
    const dialog = page.getByRole('dialog')
    const openGoTo = async () => {
      await expect(async () => {
        if (!(await dialog.isVisible())) await page.keyboard.press(`${mod}+g`)
        await expect(dialog).toBeVisible({ timeout: 1_000 })
      }).toPass({ timeout: 10_000 })
    }

    await openGoTo()
    await page.keyboard.type('~/Downloads')
    await page.keyboard.press('Enter')
    await expect(dialog).toHaveCount(0)
    await expect(pane.locator('.file-entry[data-filename="Cmdr.dmg"]')).toBeVisible()

    await openGoTo()
    // The first jump is a recent now.
    await expect(dialog.getByText('/Users/you/Downloads')).toBeVisible()
    await page.keyboard.type('~/Documents/not-here/deeper')
    await page.keyboard.press('Enter')
    await expect(dialog).toHaveCount(0)
    await expect(page.locator('.toast').getByText(/doesn’t exist, so we took you to/)).toBeVisible()
    await expect(pane.locator('.file-entry[data-filename="Annual report.pdf"]')).toBeVisible()
    expect(errors.map((error) => error.message)).toEqual([])
  })

  // "Calculate folder sizes": every folder's size is already the engine's exact fold, so the count
  // ends at once with nothing to walk, as a Mac with a full index does, and nothing goes unanswered.
  test('calculates folder sizes quietly, as over a fully indexed disk', async ({ page }) => {
    const errors = collectPageErrors(page)
    await page.goto('/demo/')
    const pane = page.locator('.file-pane').first()
    await expect(pane.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
    await pane.click()
    await page.keyboard.press('Alt+Shift+Enter')
    // The afterEach fails on any command left unanswered; give the count its round trip first.
    await expect
      .poll(() =>
        page.evaluate(() => {
          const demo = (window as unknown as { __cmdrDemo?: { unanswered: Map<string, number> } }).__cmdrDemo
          return demo ? demo.unanswered.size : -1
        }),
      )
      .toBe(0)
    expect(errors.map((error) => error.message)).toEqual([])
  })

  /**
   * The window's OS buttons: a Mac's traffic lights over the window, or Windows' and Linux's title
   * bar above the menu bar (whose top is `barTop`), as their OS draws a decorated window
   * (`lib/demo/title-bar.ts`).
   */
  async function expectWindowButtons(page: Page, os: string, barTop: number | undefined) {
    const titleBar = page.locator('.cmdr-demo-titlebar-main')
    if (os === 'macos') {
      await expect(page.locator('.cmdr-demo-lights-main')).toBeVisible()
      await expect(titleBar).toHaveCount(0)
      return
    }
    await expect(page.locator('.cmdr-demo-lights')).toHaveCount(0)
    await expect(titleBar).toHaveAttribute('data-look', os)
    await expect(titleBar).toContainText('Cmdr')
    await expect(titleBar.getByRole('button')).toHaveCount(3)
    const titleBox = await titleBar.boundingBox()
    expect(titleBox?.y).toBe(0)
    expect(titleBox?.height).toBe(os === 'windows' ? 32 : 37)
    if (titleBox) expect(barTop).toBe(titleBox.height)
  }

  // Each visitor gets their own OS's bar and look (task 63 step 11 of `docs/specs/windows-port-plan.md`):
  // the macOS bar for a Mac visitor, Windows 11's in-window bar for a Windows one, and the window under
  // whichever bar is there, so the status corner never sits under it (`lib/demo/DETAILS.md` § Platform).
  for (const colorScheme of ['light', 'dark'] as const) {
    test.describe(`in ${colorScheme} mode`, () => {
      test.use({ colorScheme })

      test('draws the visitor’s own menu bar and menus, with the status corner under the bar', async ({ page }) => {
        const errors = collectPageErrors(page)
        await page.goto('/demo/')
        await expect(page.locator('.file-pane').first().locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
        const visitor = await visitorOf(page)
        const isMac = visitor.os === 'macos'
        await expect(page.locator('html')).toHaveAttribute('data-look', visitor.os)
        const bar = page.getByRole('menubar')
        const titles = bar.getByRole('menuitem')
        // A Mac's bar starts with the app menu; Windows' and Linux's start with File, which ends with Quit.
        await expect(titles.first()).toHaveText(isMac ? 'Cmdr' : 'File')
        const barBox = await bar.boundingBox()
        expect(barBox?.height).toBe(visitor.menuBarHeight)
        await expectWindowButtons(page, visitor.os, barBox?.y)
        await expect(page.locator('.file-pane').first().locator('.volume-name')).toContainText(visitor.mainVolume)
        const corner = await page.locator('.status-corner').boundingBox()
        if (corner && barBox) expect(corner.y).toBeGreaterThanOrEqual(barBox.y + barBox.height)

        await titles.nth(isMac ? 1 : 0).click()
        const menu = page.getByRole('menu')
        await expect(menu).toBeVisible()
        // macOS 27's 12 px menu corners; WinUI's `OverlayCornerRadius`, 8 px; the neutral Linux look's 12 px.
        const menuRadius = visitor.os === 'windows' ? '8px' : '12px'
        expect(await menu.evaluate((el) => getComputedStyle(el).borderTopLeftRadius)).toBe(menuRadius)
        // A page can't quit its tab, so every visitor's Quit (Exit) is greyed, as macOS's own is.
        if (!isMac) await expect(menu.getByRole('menuitem').last()).toHaveText(/Exit|Quit/)
        if (!isMac) await expect(menu.getByRole('menuitem').last()).toHaveAttribute('aria-disabled', 'true')
        await page.keyboard.press('Escape')

        // Windows' bar answers a lone Alt, as Notepad's does; the Mac's answers ⌃F2.
        await page.locator('.file-pane').first().click()
        await page.keyboard.press(isMac ? 'Control+F2' : 'Alt')
        await expect(titles.first()).toBeFocused()
        expect(errors.map((error) => error.message)).toEqual([])
      })
    })
  }

  // A Windows contrast theme (task 64 of `docs/specs/windows-port-plan.md`): Chromium paints every
  // non-system background as `Canvas` and drops every box-shadow, which took the cursor row, the
  // marked-file bar, the active tab's band, and a segmented control's chosen cell with them. Each
  // now draws in the theme's own colors (`apps/desktop/src/DETAILS.md` § Contrast themes). The
  // desktop's E2E runs in WebKit, which has no contrast themes, so this is where they're checked.
  for (const colorScheme of ['light', 'dark'] as const) {
    test(`keeps the cursor, the marks, the active tab, and a chosen cell visible in a ${colorScheme} contrast theme`, async ({
      page,
    }) => {
      const errors = collectPageErrors(page)
      await page.emulateMedia({ forcedColors: 'active', colorScheme })
      await page.goto('/demo/')
      const left = page.locator('.file-pane').first()
      const right = page.locator('.file-pane').nth(1)
      await expect(left.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
      expect(await page.evaluate(() => matchMedia('(forced-colors: active)').matches)).toBe(true)
      await left.click()
      await expect(left.locator('.is-focused')).toHaveCount(1)
      await page.keyboard.press('ArrowDown')
      await page.keyboard.press('Insert')

      const canvas = await page.evaluate(() => {
        const probe = document.createElement('div')
        probe.style.backgroundColor = 'Canvas'
        document.body.append(probe)
        const color = getComputedStyle(probe).backgroundColor
        probe.remove()
        return color
      })

      // The focused pane's cursor: a solid outline; the other pane's: a dashed one.
      const focusedCursor = left.locator('.file-entry.is-under-cursor')
      await expect(focusedCursor).toHaveCSS('outline-style', 'solid')
      await expect(focusedCursor).toHaveCSS('outline-width', '2px')
      await expect(right.locator('.file-entry.is-under-cursor')).toHaveCSS('outline-style', 'dashed')

      // The marked-file bar paints in the text color, not the forced `Canvas`.
      const marked = left.locator('.file-entry.is-selected').first()
      await expect(marked).toBeVisible()
      const barColor = await marked.evaluate((row) => getComputedStyle(row, '::before').backgroundColor)
      expect(barColor).not.toBe(canvas)

      // The focused pane's active tab keeps its band, as a top border.
      const tabBand = await page
        .locator('.tab-bar.pane-focused .tab.active')
        .evaluate((tab) => getComputedStyle(tab, '::after').borderTopWidth)
      expect(tabBand).toBe('2px')

      // F5's Copy / Move / Compress: the chosen cell fills with the theme's selection color.
      await page.keyboard.press('F5')
      const chosen = page.getByRole('dialog').locator('.tg-item.is-active, .tg-item[data-state="on"]').first()
      await expect(chosen).toBeVisible()
      expect(await chosen.evaluate((cell) => getComputedStyle(cell).backgroundColor)).not.toBe(canvas)
      await page.keyboard.press('Escape')
      expect(errors.map((error) => error.message)).toEqual([])
    })
  }

  // Every visitor gets the demo's own right-click menus, a Windows one included: the desktop's
  // Windows row draws them in-page through a command the demo doesn't answer, so the demo pins the
  // macOS row until task 63 step 11 (`lib/demo/platform.ts`; regression anchor: review of #1264).
  test("opens a file's right-click menu, and Escape closes it", async ({ page }) => {
    const errors = collectPageErrors(page)
    await page.goto('/demo/')
    const file = page.locator('.file-pane').first().locator('.file-entry').nth(1)
    await expect(file).toBeVisible({ timeout: 30_000 })
    await file.click({ button: 'right' })
    const menu = page.locator('[data-command-menu="context"]')
    await expect(menu).toBeVisible()
    await expect(menu.getByRole('menuitem').first()).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(menu).toHaveCount(0)
    expect(errors.map((error) => error.message)).toEqual([])
  })

  // File operations run through the real write engine in the WASM module (crates/cmdr-demo,
  // `operations_host/`), on the in-memory volume both panes list, so each lands in the other pane.
  test.describe('file operations', () => {
    const left = (page: Page) => page.locator('.file-pane').nth(0)
    const right = (page: Page) => page.locator('.file-pane').nth(1)
    const row = (pane: ReturnType<typeof left>, name: string) =>
      pane.locator('.file-entry').filter({ hasText: new RegExp(`^\\s*${name}\\b`) })

    /** Waits for the transfer dialog, then confirms it with Enter, as a keyboard user does. */
    async function confirmTransfer(page: Page, verb: 'Copy' | 'Move') {
      await expect(page.getByText(new RegExp(`^${verb} \\d+ files?$`))).toBeVisible()
      await page.keyboard.press('Enter')
    }

    /**
     * Presses `key` until `opened` shows. Right after a dialog closes, focus takes a moment to land
     * back on a pane, and a key pressed before that goes nowhere, as in the app.
     */
    async function pressUntil(page: Page, key: string, opened: Locator) {
      await expect(async () => {
        if (!(await opened.isVisible())) await page.keyboard.press(key)
        await expect(opened).toBeVisible({ timeout: 1_000 })
      }).toPass({ timeout: 10_000 })
    }

    async function openDemo(page: Page, search = '') {
      // A secondary window is an iframe of its route (`/demo/queue`). nginx answers any path under
      // `/demo/` with the app page (the SPA fallback, `nginx.conf`); the static server here
      // doesn't, so this does what nginx does.
      await page.route(/\/demo\/(queue|settings|shortcuts)\/?$/, (route) =>
        route.fulfill({ path: new URL('../dist/demo/index.html', import.meta.url).pathname }),
      )
      await page.goto(`/demo/${search}`)
      await expect(left(page).locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
    }

    test('new folder, copy, a conflict answered Skip, rename, move, and delete', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)

      // F7 in the home folder.
      await page.keyboard.press('F7')
      await page.keyboard.type('Work')
      await page.keyboard.press('Enter')
      await expect(row(left(page), 'Work')).toBeVisible()

      // F5 the last file into Downloads (the right pane).
      await page.keyboard.press('End')
      await page.keyboard.press('F5')
      await confirmTransfer(page, 'Copy')
      await expect(row(right(page), 'notes')).toBeVisible()

      // Again: the dialog sees the clash; Ask later, then Skip at the prompt.
      await pressUntil(page, 'F5', page.getByText('1 file already exists'))
      await confirmTransfer(page, 'Copy')
      await expect(page.getByText('File already exists')).toBeVisible()
      await page
        .getByRole('button', { name: /^Skip\b/ })
        .first()
        .click()
      await expect(page.getByText('File already exists')).toBeHidden()

      // Shift+F6 renames in place.
      await page.keyboard.press('Shift+F6')
      await page.keyboard.type('journal')
      await page.keyboard.press('Enter')
      await expect(row(left(page), 'journal')).toBeVisible()

      // F6 moves it to Downloads.
      await page.keyboard.press('F6')
      await confirmTransfer(page, 'Move')
      await expect(row(right(page), 'journal')).toBeVisible()
      await expect(row(left(page), 'journal')).toHaveCount(0)

      // F8 on Work: no Trash on this volume, so the app's permanent-delete confirm.
      // Folders sort first, so with `journal` gone the last row is `Work`.
      await page.keyboard.press('End')
      await pressUntil(page, 'F8', page.getByText((await visitorOf(page)).noTrashWarning))
      await page.keyboard.press('Enter')
      await expect(row(left(page), 'Work')).toHaveCount(0)

      expect(errors.map((error) => error.message)).toEqual([])
    })

    // "Tell me about this" runs `cmdr-about` in the WASM module (`crates/cmdr-demo/src/about.rs`) over
    // the demo's volume, streamed over a Tauri `Channel` (`lib/demo/channels.ts`): the card fills, never sits loading.
    test('Tell me about this fills the card from the file’s own bytes', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      await row(left(page), 'notes').click({ button: 'right' })
      await page.getByRole('menuitem', { name: 'Tell me about this' }).click()

      const dialog = page.getByRole('dialog')
      await expect(dialog.getByText('notes.md').first()).toBeVisible()
      // The Kind row sniffed the bytes; the note says a page sees only part of the card.
      await expect(dialog.getByText('Text, checked against its contents')).toBeVisible()
      await expect(dialog.getByText(/Cmdr can see only some of this/)).toBeVisible()
      await page.keyboard.press('Escape')
      await expect(dialog).toHaveCount(0)
      expect(errors.map((error) => error.message)).toEqual([])
    })

    // Copy path writes the browser's clipboard, and Add to favorites lands in the demo's in-memory
    // favorites (`lib/demo/DETAILS.md` § Dialogs, the clipboard, and favorites): neither is a dead end.
    test('copies a path to the clipboard and adds a folder to the favorites', async ({ page, context }) => {
      const errors = collectPageErrors(page)
      await context.grantPermissions(['clipboard-read', 'clipboard-write'])
      await openDemo(page)
      await row(left(page), 'notes').click({ button: 'right' })
      await page.getByRole('menuitem', { name: 'Copy path' }).click()
      await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('/Users/you/notes.md')

      await row(left(page), 'Projects').click({ button: 'right' })
      await page.getByRole('menuitem', { name: 'Add to favorites' }).click()
      const favorites = () =>
        page.evaluate(async () => {
          const internals = (
            window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string) => Promise<unknown> } }
          ).__TAURI_INTERNALS__
          const answer = (await internals.invoke('list_volumes')) as { data: { name: string; category: string }[] }
          return answer.data.filter((volume) => volume.category === 'favorite').map((volume) => volume.name)
        })
      await expect.poll(favorites).toContain('Projects')
      expect(errors.map((error) => error.message)).toEqual([])
    })

    test('the operation queue pauses a running copy', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      // `dataset.csv` (120 MB) copies at the demo device's pace, so it's still running.
      await page.keyboard.press('Tab')
      await page.keyboard.press('ArrowDown')
      await page.keyboard.press('ArrowDown')
      await page.keyboard.press('F5')
      await confirmTransfer(page, 'Copy')
      await page.getByRole('button', { name: /^Background\b/ }).click()
      // Regression: at the demo's 125% zoom, the "Still running in the background" toast covered the chip and took its
      // click. The toast stack starts below the status corner's real box (`status-corner/toast-clearance.ts`).
      const chip = page.getByRole('button', { name: /Open the operation queue/ })
      const toast = page.locator('[data-toast-frame]').filter({ hasText: 'Still running in the background' })
      await expect(toast).toBeVisible()
      // Polled: the stack moves down a frame after the chip shows, when the corner's resize lands.
      await expect
        .poll(async () => {
          const [chipBox, toastBox] = await Promise.all([chip.boundingBox(), toast.boundingBox()])
          return chipBox && toastBox ? toastBox.y - (chipBox.y + chipBox.height) : -1
        })
        .toBeGreaterThanOrEqual(0)
      // The status corner's progress opens the queue, as in the app.
      await chip.click()
      const queue = page.frameLocator('.cmdr-demo-window iframe')
      await expect(queue.getByText('Running', { exact: true })).toBeVisible({ timeout: 10_000 })
      await queue
        .getByRole('button', { name: /^Pause\b/ })
        .first()
        .click()
      await expect(queue.getByText('Paused', { exact: true })).toBeVisible()
      await queue
        .getByRole('button', { name: /^Resume\b/ })
        .first()
        .click()
      await expect(queue.getByText('Running', { exact: true })).toBeVisible()
      expect(errors.map((error) => error.message)).toEqual([])
    })

    /**
     * The rolled-back operation's state in the Operation log's list. The picked operation's detail
     * header badges the same state, by design (`apps/desktop/src/lib/operation-log/DETAILS.md`), so
     * an unscoped "Rolled back" matches twice.
     */
    const rolledBackInList = (page: Page) =>
      page.getByRole('grid', { name: 'Operations' }).getByText('Rolled back', { exact: true })

    test('the operation log rolls a copy back', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      await page.keyboard.press('End')
      await page.keyboard.press('F5')
      await confirmTransfer(page, 'Copy')
      await expect(row(right(page), 'notes')).toBeVisible()
      await pressUntil(page, (await visitorOf(page)).operationLogKey, page.getByText('Operation log', { exact: true }))
      await page.getByRole('button', { name: 'Roll back', exact: true }).click()
      const confirm = page.locator('[role=dialog], [role=alertdialog]').filter({ hasText: 'Roll this operation back?' })
      await confirm.getByRole('button', { name: 'Roll back', exact: true }).click()
      await expect(rolledBackInList(page)).toBeVisible()
      await expect(row(right(page), 'notes')).toHaveCount(0)
      expect(errors.map((error) => error.message)).toEqual([])
    })

    // ⌃M runs the real Multi-Rename engine in the WASM module (crates/cmdr-demo, `multi_rename.rs`) over
    // the panes and the write engine, so a rename lands in the pane and the operation log rolls it back.
    const multiRename = (page: Page) => page.getByRole('dialog').filter({ hasText: 'Multi-rename' })

    /** Opens the folder `name` in the left pane, then waits for its first row. */
    async function enterFolder(page: Page, name: string, firstRow: string) {
      await row(left(page), name).dblclick()
      await expect(row(left(page), firstRow)).toBeVisible()
    }

    /** Types `mask` over the sheet's name mask. */
    async function typeMask(page: Page, mask: string) {
      const field = multiRename(page).getByRole('textbox', { name: 'Name mask' })
      await field.fill(mask)
    }

    /** The demo's commands nobody answered, by name (`apps/desktop/src/lib/demo/unanswered.ts`). */
    async function unanswered(page: Page): Promise<string[]> {
      return page.evaluate(() => [
        ...(window as unknown as { __cmdrDemo: { unanswered: Map<string, number> } }).__cmdrDemo.unanswered.keys(),
      ])
    }

    test('Multi-Rename renames a selection, and the operation log rolls it back', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      await enterFolder(page, 'Documents', 'Annual report')
      // Select `Annual report.pdf` and `Budget 2026.xlsx` (Insert toggles a row and moves down).
      await row(left(page), 'Annual report').click()
      await page.keyboard.press('Insert')
      await page.keyboard.press('Insert')
      await pressUntil(page, 'Control+m', multiRename(page))
      await typeMask(page, '[N]_[C:2]')
      await expect(multiRename(page).getByText('Annual report_01.pdf')).toBeVisible()
      await expect(multiRename(page).getByText('Budget 2026_02.xlsx')).toBeVisible()
      await multiRename(page)
        .getByRole('button', { name: /^Rename 2 files/ })
        .click()
      await expect(row(left(page), 'Annual report_01')).toBeVisible()
      await expect(row(left(page), 'Budget 2026_02')).toBeVisible()

      await pressUntil(page, (await visitorOf(page)).operationLogKey, page.getByText('Operation log', { exact: true }))
      await page.getByRole('button', { name: 'Roll back', exact: true }).first().click()
      const confirm = page.locator('[role=dialog], [role=alertdialog]').filter({ hasText: 'Roll this operation back?' })
      await confirm.getByRole('button', { name: 'Roll back', exact: true }).click()
      await expect(rolledBackInList(page)).toBeVisible()
      await expect(row(left(page), 'Annual report_01')).toHaveCount(0)
      await expect(row(left(page), 'Annual report')).toBeVisible()
      expect((await unanswered(page)).filter((name) => name.includes('multi_rename'))).toEqual([])
      expect(errors.map((error) => error.message)).toEqual([])
    })

    test('Multi-Rename says a photo’s fields can’t be read, and Results needs the desktop app', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      await enterFolder(page, 'Desktop', 'todo')
      await row(left(page), 'Screenshot').click()
      await pressUntil(page, 'Control+m', multiRename(page))
      await typeMask(page, '[=exif.taken]')
      await expect(multiRename(page).getByLabel('Can’t read tags')).toBeVisible()

      const results = multiRename(page).getByRole('button', { name: /^Results…/ })
      await expect(results).toHaveAttribute('aria-disabled', 'true')
      await results.focus()
      await expect(page.getByText('Results needs the Cmdr desktop app')).toBeVisible()
      expect((await unanswered(page)).filter((name) => name.includes('multi_rename'))).toEqual([])
      expect(errors.map((error) => error.message)).toEqual([])
    })

    /**
     * Drops files from the computer onto `target`, as a browser hands a Finder drag to the page: a
     * `DataTransfer` of `File`s on `dragenter`, `dragover`, and `drop` (apps/desktop/src/lib/demo/os-drop.ts).
     */
    async function dropFromComputer(
      page: Page,
      target: Locator,
      files: { name: string; text?: string; bytes?: number }[],
    ) {
      const box = await target.boundingBox()
      if (!box) throw new Error('the drop target has no box')
      await page.evaluate(
        ({ files, x, y }) => {
          const dataTransfer = new DataTransfer()
          for (const f of files) dataTransfer.items.add(new File([f.text ?? new Uint8Array(f.bytes ?? 0)], f.name))
          const init = { clientX: x, clientY: y, bubbles: true, cancelable: true, dataTransfer }
          const element = document.elementFromPoint(x, y) ?? document.body
          for (const type of ['dragenter', 'dragover', 'drop']) element.dispatchEvent(new DragEvent(type, init))
        },
        // Upper left: a toast from an earlier transfer sits over the lower right, and a drop on it
        // lands nowhere, as on desktop.
        { files, x: box.x + box.width / 4, y: box.y + box.height / 3 },
      )
    }

    test('files dropped in from the computer land through the transfer dialog, conflicts included', async ({
      page,
    }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      const name = 'from my computer.txt'
      await dropFromComputer(page, right(page), [{ name, text: 'hello from outside' }])
      await confirmTransfer(page, 'Move')
      await expect(row(right(page), 'from my computer')).toBeVisible()

      // The same name again: the dialog sees the clash, as for any transfer.
      // The progress dialog closes a moment after the row lands; a drop onto it lands nowhere.
      await expect(page.getByRole('dialog')).toHaveCount(0)
      await dropFromComputer(page, right(page), [{ name, text: 'again' }])
      await expect(page.getByText('1 file already exists')).toBeVisible()
      expect(errors.map((error) => error.message)).toEqual([])
    })

    test('a drop past the visit’s 10 MB says what stayed out', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      await dropFromComputer(page, right(page), [{ name: 'huge.bin', bytes: 11_000_000 }])
      // The toast itself: the screen reader announcer repeats its words a moment later, off screen.
      await expect(
        page
          .locator('[data-toast-frame]')
          .filter({ hasText: /holds up to 10 MB of your files per visit, so it left out 1 item/ }),
      ).toBeVisible()
      await expect(row(right(page), 'huge')).toHaveCount(0)
      expect(errors.map((error) => error.message)).toEqual([])
    })

    test('a dismissed drop gives its room back: the full 10 MB comes in again', async ({ page }) => {
      const errors = collectPageErrors(page)
      await openDemo(page)
      const whole = [{ name: 'whole.bin', bytes: 10_000_000 }]
      await dropFromComputer(page, right(page), whole)
      await expect(page.getByText(/^Move 1 file$/)).toBeVisible()
      await page.keyboard.press('Escape')
      await expect(page.getByRole('dialog')).toHaveCount(0)

      await dropFromComputer(page, right(page), whole)
      await expect(page.getByText(/^Move 1 file$/)).toBeVisible()
      await expect(page.locator('[data-toast-frame]').filter({ hasText: /holds up to 10 MB/ })).toHaveCount(0)
      await page.keyboard.press('Enter')
      await expect(row(right(page), 'whole')).toBeVisible()
      expect(errors.map((error) => error.message)).toEqual([])
    })

    test('a copy onto a full disk stays in the queue, and Retry lands it once there is room', async ({ page }) => {
      const errors = collectPageErrors(page)
      // `?free=100` leaves 100 bytes on the disk, too little for `notes.md` (its 372 real bytes).
      await openDemo(page, '?free=100')
      await page.keyboard.press('End')
      await page.keyboard.press('F5')
      await page.getByRole('button', { name: /^Background\b/ }).click()
      await expect(page.getByText('Couldn’t finish copying').first()).toBeVisible({ timeout: 10_000 })
      await expect(row(right(page), 'notes')).toHaveCount(0)

      // Make room: F8 on `Cmdr.dmg` (38 MB) in Downloads, the first file there.
      await page.keyboard.press('Tab')
      await page.keyboard.press('ArrowDown')
      await pressUntil(page, 'F8', page.getByText((await visitorOf(page)).noTrashWarning))
      await page.keyboard.press('Enter')
      await expect(row(right(page), 'Cmdr')).toHaveCount(0)

      // The queue kept the failed copy; its Retry lands it now.
      await page.getByRole('button', { name: 'Show in operation queue' }).first().click()
      const queue = page.frameLocator('.cmdr-demo-window iframe')
      await expect(queue.getByText('Couldn’t finish', { exact: true })).toBeVisible({ timeout: 10_000 })
      await expect(queue.getByText('The destination ran out of space before everything was written.')).toBeVisible()
      await queue.getByRole('button', { name: /^Retry\b/ }).click()
      await expect(row(right(page), 'notes')).toBeVisible()
      await expect(queue.getByText('Couldn’t finish', { exact: true })).toHaveCount(0)
      expect(errors.map((error) => error.message)).toEqual([])
    })
  })
})

/** The first pane's first folder row (not `..`), once the listing has landed. */
async function firstFolderRow(page: Page) {
  await page.goto('/demo/')
  const pane = page.locator('.file-pane').first()
  await expect(pane.locator('.file-entry').nth(1)).toBeVisible({ timeout: 30_000 })
  const name = await pane
    .locator('.file-entry[data-drop-target-path]:not([data-filename=".."])')
    .first()
    .getAttribute('data-filename')
  if (!name) throw new Error('the demo home folder has no folder to open')
  return { pane, name, row: pane.locator(`.file-entry[data-filename="${name}"]`) }
}

test.describe('Browser demo on a touch screen', () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 1280, height: 800 } })

  test('opens a folder on a double tap', async ({ page }) => {
    const { pane, name, row } = await firstFolderRow(page)
    const box = await row.boundingBox()
    if (!box) throw new Error('the folder row has no box')
    await page.touchscreen.tap(box.x + 20, box.y + box.height / 2)
    await page.touchscreen.tap(box.x + 20, box.y + box.height / 2)
    await expect(pane.locator(`.file-entry[data-filename="${name}"]`)).toHaveCount(0)
  })

  // Chrome's DevTools device mode (and other touch browsers) turn a double tap into two plain
  // clicks with no `dblclick` (Leaflet hit the same: github.com/Leaflet/Leaflet/issues/6777).
  // This replays that event stream, since no Playwright input produces it.
  test('opens a folder on a double tap that brings no dblclick', async ({ page }) => {
    const { pane, name, row } = await firstFolderRow(page)
    for (let tap = 0; tap < 2; tap++) {
      await row.dispatchEvent('pointerdown', { pointerType: 'touch', isPrimary: true, button: 0 })
      await row.dispatchEvent('pointerup', { pointerType: 'touch', isPrimary: true, button: 0 })
      await row.dispatchEvent('mousedown', { button: 0, detail: 1 })
      await row.dispatchEvent('mouseup', { button: 0, detail: 1 })
      await row.dispatchEvent('click', { button: 0, detail: 1 })
    }
    await expect(pane.locator(`.file-entry[data-filename="${name}"]`)).toHaveCount(0)
  })

  test('moves the cursor on a single tap', async ({ page }) => {
    const { row } = await firstFolderRow(page)
    const box = await row.boundingBox()
    if (!box) throw new Error('the folder row has no box')
    await page.touchscreen.tap(box.x + 20, box.y + box.height / 2)
    await expect(row).toHaveClass(/is-under-cursor/)
  })
})
