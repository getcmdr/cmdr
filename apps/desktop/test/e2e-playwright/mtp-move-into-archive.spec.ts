/**
 * "Move into the archive" where there's no trash: a phone's folder goes into a zip on this
 * computer, and the permanent delete Cmdr asks about takes only what is still as it was packed.
 *
 * A phone because its volume really has no trash. The "Use the trash" setting is a person's
 * alone to turn off (a native question asks), so no spec turns it off to get here.
 * The trash side is `compress-basic.spec.ts`; which changes count is the Rust
 * `packed_sweep_tests.rs`.
 *
 * The last test packs the other way, ONTO the phone: the suggested name is a free one there too.
 *
 * Requires the app to be built with `--features playwright-e2e,virtual-mtp`.
 */

import fs from 'fs'
import path from 'path'
import { test, expect } from './fixtures.js'
import { waitBudget } from './wait-budget.js'
import { MTP_FIXTURE_ROOT } from '../e2e-shared/mtp-fixtures.js'
import { mcpAwaitItem, mcpOpenMtpStorageRoot } from '../e2e-shared/mcp-client.js'
import {
  clickButtonByText,
  dismissAllToasts,
  dispatchMenuCommand,
  ensureAppReady,
  expectAndDismissToast,
  focusPane,
  getFixtureRoot,
  moveCursorToFile,
  pointerClick,
  TRANSFER_DIALOG,
  waitForTransferUiToSettle,
} from './helpers.js'
import { INTERNAL_STORAGE, installMtpSpecSetup, type PageLike } from './mtp-helpers.js'

const DELETE_DIALOG = '[data-dialog-id="delete-confirmation"]'
const DOCUMENTS = path.join(MTP_FIXTURE_ROOT, 'internal', 'Documents')

installMtpSpecSetup()

/** Compresses the phone's `Documents` with "Move into the archive" ticked, up to the question
 *  about the originals. Answers the zip it made. */
async function packDocumentsAndGetAsked(tauriPage: PageLike): Promise<string> {
  await ensureAppReady(tauriPage)
  await mcpOpenMtpStorageRoot('left', INTERNAL_STORAGE)
  await mcpAwaitItem('left', 'Documents')
  expect(await moveCursorToFile(tauriPage, 'Documents')).toBe(true)
  await dispatchMenuCommand(tauriPage, 'file.compress')
  await tauriPage.waitForSelector(`${TRANSFER_DIALOG} .compress-move`, waitBudget(5000))
  expect(
    await pointerClick(tauriPage, `document.querySelector('${TRANSFER_DIALOG} .compress-move input[type="checkbox"]')`),
  ).toBe('clicked')
  await tauriPage.click(`${TRANSFER_DIALOG} .btn-primary`)
  await tauriPage.waitForSelector(DELETE_DIALOG, waitBudget(20000))
  const right = path.join(getFixtureRoot(), 'right')
  const zips = fs.readdirSync(right).filter((name) => name.endsWith('.zip'))
  expect(zips).toEqual(['Documents.zip'])
  return path.join(right, 'Documents.zip')
}

/** Tells the virtual phone its files changed under it (its watcher is paused in these specs). */
async function syncPhone(tauriPage: PageLike): Promise<void> {
  await tauriPage.evaluate(`window.__TAURI_INTERNALS__.invoke('rescan_virtual_mtp')`)
}

test.describe('Move into the archive from a phone', () => {
  test('the confirmed delete keeps what changed since it was packed, and says so', async ({ tauriPage }) => {
    const report = path.join(DOCUMENTS, 'report.txt')
    const notes = path.join(DOCUMENTS, 'notes.txt')
    const added = path.join(DOCUMENTS, 'added.txt')
    // A file saved seconds ago couldn't show a second save (whole-second dates), so age both.
    const anHourAgo = new Date(Date.now() - 3_600_000)
    for (const file of [report, notes]) fs.utimesSync(file, anHourAgo, anHourAgo)
    await syncPhone(tauriPage)

    await packDocumentsAndGetAsked(tauriPage)
    // The archive is done, and Cmdr asks. Meanwhile an app on the phone saves over one file
    // (at the same length) and adds another.
    const saved = fs.readFileSync(report, 'utf8').toUpperCase()
    fs.writeFileSync(report, saved)
    fs.writeFileSync(added, 'new')
    await syncPhone(tauriPage)
    await clickButtonByText(tauriPage, `${DELETE_DIALOG} button`, 'Delete', waitBudget(10000))

    await expect.poll(() => fs.existsSync(notes), { timeout: waitBudget(20000) }).toBe(false)
    await expectAndDismissToast(
      tauriPage,
      '1 item appeared in “Documents” during the move and stays there. 1 item changed during the move and stays where it is, in “Documents”.',
    )
    expect(fs.readFileSync(report, 'utf8')).toBe(saved)
    expect(fs.readFileSync(added, 'utf8')).toBe('new')

    await waitForTransferUiToSettle(tauriPage)
    await dismissAllToasts(tauriPage)
  })

  test('a yes keeps every original when the archive went while Cmdr asked', async ({ tauriPage }) => {
    const report = path.join(DOCUMENTS, 'report.txt')
    const anHourAgo = new Date(Date.now() - 3_600_000)
    fs.utimesSync(report, anHourAgo, anHourAgo)
    await syncPhone(tauriPage)
    const before = fs.readdirSync(DOCUMENTS).sort()

    const archive = await packDocumentsAndGetAsked(tauriPage)
    fs.rmSync(archive)
    await clickButtonByText(tauriPage, `${DELETE_DIALOG} button`, 'Delete', waitBudget(10000))

    await expectAndDismissToast(
      tauriPage,
      'The originals stayed where they were: Cmdr couldn’t confirm the archive is safely on the disk.',
    )
    expect(fs.readdirSync(DOCUMENTS).sort()).toEqual(before)

    await waitForTransferUiToSettle(tauriPage)
    await dismissAllToasts(tauriPage)
  })

  test('a compress onto the phone suggests a name nothing has there', async ({ tauriPage }) => {
    const taken = path.join(MTP_FIXTURE_ROOT, 'internal', 'file-a.txt.zip')
    fs.writeFileSync(taken, 'the only copy')
    await syncPhone(tauriPage)
    await ensureAppReady(tauriPage)
    await mcpOpenMtpStorageRoot('right', INTERNAL_STORAGE)
    await mcpAwaitItem('right', 'Documents')
    await focusPane(tauriPage, 0)
    expect(await moveCursorToFile(tauriPage, 'file-a.txt')).toBe(true)

    await dispatchMenuCommand(tauriPage, 'file.compress')
    await tauriPage.waitForSelector(TRANSFER_DIALOG, waitBudget(5000))
    await expect
      .poll(
        () =>
          tauriPage.evaluate<string>(
            `(document.querySelector('${TRANSFER_DIALOG} input.text-field-control')?.value || '')`,
          ),
        { timeout: waitBudget(5000) },
      )
      .toBe('/file-a.txt (1).zip')
    await tauriPage.click(`${TRANSFER_DIALOG} .btn-primary`)

    await expectAndDismissToast(tauriPage, 'Compressed')
    const made = path.join(MTP_FIXTURE_ROOT, 'internal', 'file-a.txt (1).zip')
    expect(fs.readFileSync(made).subarray(0, 2).toString('latin1')).toBe('PK')
    expect(fs.readFileSync(taken, 'utf8')).toBe('the only copy')

    await waitForTransferUiToSettle(tauriPage)
    await dismissAllToasts(tauriPage)
  })
})
