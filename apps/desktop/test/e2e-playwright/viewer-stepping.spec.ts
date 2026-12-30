/**
 * E2E for stepping through a folder in the viewer: F3 on a file, N and P to the files beside it,
 * and the pane's cursor going along. Which file is next is `cmdr-listing`'s (`file_steps_test.rs`)
 * and the viewer's own rules are `viewer-stepping.svelte.test.ts`'s; this drives the whole way
 * across the two windows.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { closeScopedWindow, ensureAppReady, moveCursorToFile, pressKey } from './helpers.js'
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

/** F3 in the pane, and the viewer window it opens, loaded. */
async function pressF3(main: TauriPage): Promise<{ viewer: TauriPage; label: string }> {
  const before = new Set((await main.listWindows()).map((w) => w.label))
  await main.keyboard.press(defaultKey('file.view'))
  const viewer = await main.waitForWindow((w) => w.label.startsWith('viewer-') && !before.has(w.label), {
    timeout: waitBudget(10000),
  })
  const label = viewer.targetWindow
  if (!label) throw new Error('Scoped viewer page has no targetWindow label')
  await viewer.waitForSelector('.viewer-container[data-window-ready="loaded"]', 8000)
  return { viewer, label }
}

/** The files selected in the focused pane, in its order. */
function selectedFiles(main: TauriPage): Promise<string[]> {
  return main.evaluate<string[]>(`Array.from(
    document.querySelectorAll('.file-pane.is-focused .file-entry.is-selected'),
    function (row) { return row.getAttribute('data-filename'); }
  )`)
}

test('N and P go through the folder’s files, and the pane’s cursor goes along', async ({ tauriPage }) => {
  await ensureAppReady(tauriPage)
  const main = tauriPage as TauriPage
  expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
  const { viewer, label } = await pressF3(main)

  try {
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

test('with the cursor on one of several selected files, N and P go through those alone', async ({ tauriPage }) => {
  await ensureAppReady(tauriPage)
  const main = tauriPage as TauriPage
  const selection = ['file-a.txt', 'report.docx']
  for (const name of selection) {
    expect(await moveCursorToFile(tauriPage, name)).toBe(true)
    await pressKey(tauriPage, 'Space')
  }
  await expect.poll(() => selectedFiles(main), { timeout: waitBudget(3000) }).toEqual(selection)

  // Selecting moved the cursor on, so put it back on one of them.
  expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)
  const { viewer, label } = await pressF3(main)

  try {
    await expect.poll(() => viewer.textContent('.status-bar'), { timeout: waitBudget(5000) }).toContain('file-a.txt')

    // file-b.txt sits between them, and isn't selected.
    await viewer.keyboard.press(defaultKey('viewer.nextFile'))
    await expectBothOn(main, viewer, 'report.docx')
    await viewer.keyboard.press(defaultKey('viewer.previousFile'))
    await expectBothOn(main, viewer, 'file-a.txt')
  } finally {
    await closeScopedWindow(main, viewer, label)
  }

  // The cursor went along; the selection stayed as it was.
  expect(await selectedFiles(main)).toEqual(selection)

  // From a file that isn't selected, it's that file and the whole folder.
  expect(await moveCursorToFile(tauriPage, 'file-b.txt')).toBe(true)
  const whole = await pressF3(main)
  try {
    await expectBothOn(main, whole.viewer, 'file-b.txt')
    await whole.viewer.keyboard.press(defaultKey('viewer.previousFile'))
    await expectBothOn(main, whole.viewer, 'file-a.txt')
    await whole.viewer.keyboard.press(defaultKey('viewer.nextFile'))
    await expectBothOn(main, whole.viewer, 'file-b.txt')
  } finally {
    await closeScopedWindow(main, whole.viewer, whole.label)
  }
})
