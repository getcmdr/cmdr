/**
 * "Only some files" in the copy dialog (#707): the field's filter reaches the scan, the counts, the
 * files that land, and the toast. The rules themselves (links, clashes, servers) are the backend's
 * tests, and the dialog's states are `TransferDialog.only-some-files.test.ts`.
 */

import fs from 'fs'
import path from 'path'
import { test, expect } from './fixtures.js'
import { clickTransferStart, selectItemsByName, waitForDialogsToClose } from './conflict-helpers.js'
import { restoreFixtureTree } from '../e2e-shared/fixture-manifest.js'
import { recreateFixtures } from '../e2e-shared/fixtures.js'
import {
  clickButtonByText,
  dispatchMenuCommand,
  ensureAppReady,
  expectAndDismissToast,
  expectDialogCounters,
  getFixtureRoot,
  TRANSFER_DIALOG,
} from './helpers.js'
import { waitBudget } from './wait-budget.js'

const PICKED = ['photo.jpg', 'words.txt', 'trip']

test.beforeEach(() => {
  recreateFixtures(getFixtureRoot())
  const left = path.join(getFixtureRoot(), 'left')
  fs.mkdirSync(path.join(left, 'trip', 'empty'), { recursive: true })
  for (const file of ['photo.jpg', 'words.txt', 'trip/beach.JPG', 'trip/notes.txt']) {
    fs.writeFileSync(path.join(left, file), 'x'.repeat(1000))
  }
})

test.afterEach(() => {
  restoreFixtureTree(getFixtureRoot())
})

test('A copy with "*.jpg" lands the pictures and every folder, and says what it left out', async ({ tauriPage }) => {
  const right = path.join(getFixtureRoot(), 'right')
  await ensureAppReady(tauriPage, { leftPane: PICKED })
  await selectItemsByName(tauriPage, PICKED)
  await dispatchMenuCommand(tauriPage, 'file.copy')
  await tauriPage.waitForSelector(TRANSFER_DIALOG, 5000)
  await expectDialogCounters(tauriPage, { bytes: '4.00 kB', files: 4, dirs: 2 })

  await clickButtonByText(tauriPage, `${TRANSFER_DIALOG} button`, 'Only some files…')
  await tauriPage.fill(`${TRANSFER_DIALOG} #copy-filter-field`, '*.jpg')
  // Only the walk that took the filter says this, so the counts below are its own.
  await expect
    .poll(async () => tauriPage.textContent(TRANSFER_DIALOG), { timeout: waitBudget(3000) })
    .toContain('2 files left out')
  await expectDialogCounters(tauriPage, { bytes: '2.00 kB', files: 2, dirs: 2 })

  await clickTransferStart(tauriPage)
  await waitForDialogsToClose(tauriPage)
  await expectAndDismissToast(tauriPage, 'Your filter left out 2 files.')

  expect(fs.existsSync(path.join(right, 'photo.jpg'))).toBe(true)
  expect(fs.existsSync(path.join(right, 'trip', 'beach.JPG'))).toBe(true)
  expect(fs.existsSync(path.join(right, 'trip', 'empty'))).toBe(true)
  expect(fs.existsSync(path.join(right, 'words.txt'))).toBe(false)
  expect(fs.existsSync(path.join(right, 'trip', 'notes.txt'))).toBe(false)
})
