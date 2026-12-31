/**
 * E2E for Change attributes: the command's key opens the dialog over the pane's selection, the
 * keyboard changes one bit, Return confirms, the operation lands exactly that bit on every item
 * (each keeps its own value of the rest), and the completion toast's Undo puts each item back.
 * The `initiate_change_attributes` tool opens the same dialog prefilled, and nothing changes until a
 * person presses Change.
 *
 * A keyboard-only run (arrows, an octal, Return) and the dialog's "nothing can change" state live
 * here too; the folder-tree runs are `change-attributes-tree.spec.ts`.
 *
 * Fixture traps (`change-attributes-helpers.ts`): only `file-a.txt` and `file-b.txt`, never
 * `bulk/`, and every mode goes back in a `finally` after `drainOperations()`.
 */

import { waitBudget } from './wait-budget.js'
import fs from 'fs'
import os from 'os'
import path from 'path'
import { test, expect } from './fixtures.js'
import { restoreFixtureTree } from '../e2e-shared/fixture-manifest.js'
import { recreateFixtures } from '../e2e-shared/fixtures.js'
import { ensureMcpClient, expectAwaitingPerson, mcpCall } from '../e2e-shared/mcp-client.js'
import { defaultKey } from './helpers/registry-keys.js'
import { focusMainWindow, pressRealKey } from './helpers/x11-keys.js'
import {
  clickButtonByText,
  drainOperations,
  ensureAppReady,
  expectAndDismissToast,
  getFixtureRoot,
  moveCursorToFile,
  pointerClick,
  pressKey,
  waitForTransferUiToSettle,
  type PageLike,
} from './helpers.js'

import { boxState, DIALOG, modeOf, OCTAL_FIELD, openWithShortcut } from './change-attributes-helpers.js'

/** Waits until focus sits on the box or field named `name` (an `aria-label`) or with that `id`. */
async function expectFocusOn(page: PageLike, name: string): Promise<void> {
  await expect
    .poll(
      () =>
        page.evaluate<string>(`document.activeElement?.getAttribute('aria-label') || document.activeElement?.id || ''`),
      { timeout: waitBudget(3000) },
    )
    .toBe(name)
}

test.beforeEach(() => {
  recreateFixtures(getFixtureRoot())
})

test.afterEach(() => {
  restoreFixtureTree(getFixtureRoot())
})

test.describe('Change attributes', () => {
  test('turns Group write off on two files with different modes, keeps their difference, and undoes from the toast', async ({
    tauriPage,
  }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    const left = path.join(getFixtureRoot(), 'left')
    const fileA = path.join(left, 'file-a.txt')
    const fileB = path.join(left, 'file-b.txt')
    const originals = [modeOf(fileA), modeOf(fileB)]
    try {
      // Both have Group write; they differ in Others read, which nobody touches.
      fs.chmodSync(fileA, 0o664)
      fs.chmodSync(fileB, 0o660)

      expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
      await mcpCall('select', { pane: 'left', names: ['file-a.txt', 'file-b.txt'] })
      await pressKey(tauriPage, defaultKey('file.changeAttributes'))

      // The first box (Owner: Read) takes focus once the read lands; the grid is one Tab stop
      // with arrows inside it. Down to Group, right to Write. The injected keys carry no browser
      // default action, so Space can't toggle a native checkbox here: a pointer click on the
      // focused box does (the dialog's Space path is pinned by its component test).
      await tauriPage.waitForSelector(`${DIALOG} [role="grid"]`, waitBudget(10000))
      await expect
        .poll(
          () =>
            tauriPage.evaluate<string | null>(
              `document.activeElement?.closest('[role="grid"]') ? document.activeElement.getAttribute('aria-label') : null`,
            ),
          { timeout: waitBudget(5000) },
        )
        .toBe('Owner: Read')
      await pressKey(tauriPage, 'ArrowDown')
      await pressKey(tauriPage, 'ArrowRight')
      await expect
        .poll(() => tauriPage.evaluate<string>(`document.activeElement?.getAttribute('aria-label') ?? ''`), {
          timeout: waitBudget(3000),
        })
        .toBe('Group: Write')
      expect(await pointerClick(tauriPage, 'document.activeElement')).toBe('clicked')
      // Change turns on once a control is touched; Return presses it.
      await tauriPage.waitForSelector(`${DIALOG} button[data-dialog-default]:not([disabled])`, waitBudget(3000))
      await pressKey(tauriPage, 'Enter')

      // Each file lost exactly Group write and kept its own Others read.
      await expect.poll(() => [modeOf(fileA), modeOf(fileB)], { timeout: waitBudget(10000) }).toEqual([0o644, 0o640])
      await waitForTransferUiToSettle(tauriPage)

      // The completion toast says what changed and carries Undo, which puts both back exactly.
      await expect
        .poll(
          () =>
            tauriPage.evaluate<boolean>(
              `[...document.querySelectorAll('.toast')].some((t) => t.textContent.includes('Changed the attributes of 2 items.'))`,
            ),
          { timeout: waitBudget(5000) },
        )
        .toBe(true)
      await clickButtonByText(tauriPage, '.toast-actions button', 'Undo', waitBudget(10000))
      await expect.poll(() => [modeOf(fileA), modeOf(fileB)], { timeout: waitBudget(10000) }).toEqual([0o664, 0o660])
      await expectAndDismissToast(tauriPage, 'Put back the attributes of 2 items.', { timeout: waitBudget(10000) })
    } finally {
      await drainOperations(tauriPage)
      fs.chmodSync(fileA, originals[0])
      fs.chmodSync(fileB, originals[1])
    }
  })

  test('the initiate_change_attributes tool opens the dialog prefilled, and only a person’s Change runs it', async ({
    tauriPage,
  }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    const left = path.join(getFixtureRoot(), 'left')
    const fileA = path.join(left, 'file-a.txt')
    const fileB = path.join(left, 'file-b.txt')
    const originals = [modeOf(fileA), modeOf(fileB)]
    try {
      fs.chmodSync(fileA, 0o664)
      fs.chmodSync(fileB, 0o660)

      expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
      await mcpCall('select', { pane: 'left', names: ['file-a.txt', 'file-b.txt'] })
      const result = await mcpCall('initiate_change_attributes', { pane: 'left', symbolic: 'g-w' })
      expect(expectAwaitingPerson(result)).toBe('change-attributes')

      // Prefilled: Group write shows off, Change is ready, and nothing has changed yet.
      await tauriPage.waitForSelector(`${DIALOG} button[data-dialog-default]:not([disabled])`, waitBudget(10000))
      expect(
        await tauriPage.evaluate<string | null>(
          `document.querySelector('${DIALOG} [aria-label="Group: Write"]')?.closest('.checkbox-root')?.querySelector('.checkbox-control')?.getAttribute('data-state') ?? null`,
        ),
      ).toBe('unchecked')
      expect([modeOf(fileA), modeOf(fileB)]).toEqual([0o664, 0o660])

      expect(await pointerClick(tauriPage, `document.querySelector('${DIALOG} button[data-dialog-default]')`)).toBe(
        'clicked',
      )
      await expect.poll(() => [modeOf(fileA), modeOf(fileB)], { timeout: waitBudget(10000) }).toEqual([0o644, 0o640])
      await waitForTransferUiToSettle(tauriPage)
      await expectAndDismissToast(tauriPage, 'Changed the attributes of 2 items.', { timeout: waitBudget(5000) })
    } finally {
      await drainOperations(tauriPage)
      fs.chmodSync(fileA, originals[0])
      fs.chmodSync(fileB, originals[1])
    }
  })
  test('keyboard only: the shortcut opens it, arrows move in the grid, an octal sets the mode, and Return changes it', async ({
    tauriPage,
  }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    const fileA = path.join(getFixtureRoot(), 'left', 'file-a.txt')
    const original = modeOf(fileA)
    try {
      fs.chmodSync(fileA, 0o644)
      expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
      await openWithShortcut(tauriPage)
      await pressKey(tauriPage, 'ArrowDown')
      await pressKey(tauriPage, 'ArrowRight')
      await expectFocusOn(tauriPage, 'Group: Write')
      await pressKey(tauriPage, 'ArrowRight')
      await pressKey(tauriPage, 'ArrowRight')
      await expectFocusOn(tauriPage, 'Group: Execute')
      // A real Tab moves from the grid (one Tab stop) to the octal field, but no injected key has a
      // browser default here (suite DETAILS § "Keyboard: no press in this suite is a real one"),
      // so focus moves as Tab would and the digits arrive as typing does. The Linux test below
      // drives that same path with real keys.
      await tauriPage.evaluate(`document.querySelector('${OCTAL_FIELD}').focus()`)
      await expectFocusOn(tauriPage, OCTAL_FIELD.slice(1))
      await tauriPage.evaluate(`(function () {
        var input = document.querySelector('${OCTAL_FIELD}');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, '600');
        input.dispatchEvent(new Event('input', { bubbles: true }));
      })()`)
      await expect.poll(() => boxState(tauriPage, 'Others: Read'), { timeout: waitBudget(3000) }).toBe('unchecked')
      await pressKey(tauriPage, 'Enter')

      await expect.poll(() => modeOf(fileA), { timeout: waitBudget(10000) }).toBe(0o600)
      await waitForTransferUiToSettle(tauriPage)
      await expectAndDismissToast(tauriPage, 'Changed the attributes of “file-a.txt”.', { timeout: waitBudget(5000) })
    } finally {
      await drainOperations(tauriPage)
      fs.chmodSync(fileA, original)
    }
  })

  test('real keys on Linux: Space toggles a box, Tab reaches the octal field, typed digits win, and Return changes it', async ({
    tauriPage,
  }) => {
    test.skip(os.platform() !== 'linux', 'Only the Linux lane has real keys (xdotool); macOS injects them')
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    const fileA = path.join(getFixtureRoot(), 'left', 'file-a.txt')
    const original = modeOf(fileA)
    try {
      fs.chmodSync(fileA, 0o644)
      expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
      focusMainWindow()
      pressRealKey(defaultKey('file.changeAttributes').toLowerCase())
      await tauriPage.waitForSelector(`${DIALOG} [role="grid"]`, waitBudget(10000))
      await expectFocusOn(tauriPage, 'Owner: Read')
      pressRealKey('Down')
      pressRealKey('Right')
      await expectFocusOn(tauriPage, 'Group: Write')
      pressRealKey('space')
      await expect.poll(() => boxState(tauriPage, 'Group: Write'), { timeout: waitBudget(3000) }).toBe('checked')
      await expect
        .poll(() => tauriPage.evaluate<string>(`document.querySelector('${OCTAL_FIELD}')?.value ?? ''`), {
          timeout: waitBudget(3000),
        })
        .toBe('664')
      pressRealKey('Tab')
      await expectFocusOn(tauriPage, OCTAL_FIELD.slice(1))
      pressRealKey('ctrl+a')
      for (const digit of '640') pressRealKey(digit)
      await expect.poll(() => boxState(tauriPage, 'Group: Write'), { timeout: waitBudget(3000) }).toBe('unchecked')
      pressRealKey('Return')

      await expect.poll(() => modeOf(fileA), { timeout: waitBudget(10000) }).toBe(0o640)
      await waitForTransferUiToSettle(tauriPage)
      await expectAndDismissToast(tauriPage, 'Changed the attributes of “file-a.txt”.', { timeout: waitBudget(5000) })
    } finally {
      await drainOperations(tauriPage)
      fs.chmodSync(fileA, original)
    }
  })

  test('a selection of only links says nothing can change and offers only Close', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    const left = path.join(getFixtureRoot(), 'left')
    const fileA = path.join(left, 'file-a.txt')
    const link = path.join(left, 'attrs-only-link')
    const targetMode = modeOf(fileA)
    fs.symlinkSync(fileA, link)
    const linkMode = modeOf(link)

    expect(await moveCursorToFile(tauriPage, 'attrs-only-link')).toBe(true)
    await pressKey(tauriPage, defaultKey('file.changeAttributes'))
    await expect
      .poll(() => tauriPage.evaluate<string>(`document.querySelector('${DIALOG} .blocked')?.textContent ?? ''`), {
        timeout: waitBudget(10000),
      })
      .toContain('These are all links, and Cmdr never changes a link or what it points to.')
    // No grid and no Change: the footer's one button is Close, and it's the default.
    expect(await tauriPage.isVisible(`${DIALOG} [role="grid"]`)).toBe(false)
    expect(
      await tauriPage.evaluate<string[]>(
        `[...document.querySelectorAll('${DIALOG} .modal-footer button')].map((b) => b.textContent.trim())`,
      ),
    ).toEqual(['Close'])
    await pressKey(tauriPage, 'Enter')
    await expect.poll(() => tauriPage.isVisible(DIALOG), { timeout: waitBudget(5000) }).toBe(false)
    expect([modeOf(link), modeOf(fileA)]).toEqual([linkMode, targetMode])
  })
})
