/**
 * E2E for stepping through a folder in the viewer: F3 on a file, N and P to the files beside it,
 * and the pane's cursor going along. Which file is next is `cmdr-listing`'s (`file_steps_test.rs`)
 * and the viewer's own rules are `viewer-stepping.svelte.test.ts`'s; this drives the whole way
 * across the two windows.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { closeScopedWindow, ensureAppReady, moveCursorToFile } from './helpers.js'
import { defaultKey } from './helpers/registry-keys.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

/** The file under the focused pane's cursor. */
function cursorFile(main: TauriPage): Promise<string | null> {
  return main.evaluate<string | null>(`(function () {
    var row = document.querySelector('.file-pane.is-focused .file-entry.is-under-cursor');
    return row ? row.getAttribute('data-filename') : null;
  })()`)
}

/** Waits until the viewer shows `name` and the pane's cursor is on it. */
async function expectBothOn(main: TauriPage, viewer: TauriPage, name: string): Promise<void> {
  await expect.poll(() => viewer.textContent('.status-bar'), { timeout: waitBudget(5000) }).toContain(name)
  await expect.poll(() => cursorFile(main), { timeout: waitBudget(5000) }).toBe(name)
}

test('N and P go through the folder’s files, and the pane’s cursor goes along', async ({ tauriPage }) => {
  await ensureAppReady(tauriPage)
  const main = tauriPage as TauriPage
  expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)

  const before = new Set((await main.listWindows()).map((w) => w.label))
  await tauriPage.keyboard.press(defaultKey('file.view'))
  const viewer = await main.waitForWindow((w) => w.label.startsWith('viewer-') && !before.has(w.label), {
    timeout: waitBudget(10000),
  })
  const label = viewer.targetWindow
  if (!label) throw new Error('Scoped viewer page has no targetWindow label')

  try {
    await viewer.waitForSelector('.viewer-container[data-window-ready="loaded"]', 8000)
    await expectBothOn(main, viewer, 'file-a.txt')

    await viewer.keyboard.press(defaultKey('viewer.nextFile'))
    await expectBothOn(main, viewer, 'file-b.txt')
    await viewer.keyboard.press(defaultKey('viewer.nextFile'))
    await expectBothOn(main, viewer, 'report.docx')
    await viewer.keyboard.press(defaultKey('viewer.previousFile'))
    await expectBothOn(main, viewer, 'file-b.txt')
  } finally {
    await closeScopedWindow(main, viewer, label)
  }

  // Closing the viewer leaves the cursor on the file it showed last.
  expect(await cursorFile(main)).toBe('file-b.txt')
})
