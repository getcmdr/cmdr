/**
 * The escape's catch-all (Linux only): a name that isn't valid UTF-8 never reaches a person
 * as a raw plane-16 escape.
 *
 * The backend spells a native name it can't hold as Unicode text losslessly, one plane-16
 * private-use code point per rejected byte or unit (`crates/cmdr-fs/DETAILS.md` § "App paths",
 * `src/lib/path/DETAILS.md` § "The escape"). That spelling is an ADDRESS; every surface a person
 * reads shows U+FFFD in its place (`shownName`, `displayPath`, `t()`). A sink that forgot one
 * renders a box or nothing, and this spec fails on it: it lists a folder holding `caf\xe9.txt`,
 * walks the surfaces that show a row's name (both list views, the status bar, the rename
 * editor, the delete dialog, the operation log, search), and asserts the DOM's text, its
 * attributes (but `data-*`, which hold addresses on purpose), and every field's value hold no
 * code point from either escape alphabet, while the name reads `caf\u{FFFD}.txt` (Full draws it in
 * two cells, `caf\u{FFFD}` and `txt`). A copy acts on the row's address: the file lands under
 * its own raw bytes, and the operation log names it as U+FFFD (#1236). An extension-only rename
 * keeps the byte (`caf\xe9.md`).
 *
 * macOS can't hold such a name (APFS refuses it), and Windows' twin (an unpaired surrogate) has
 * no fixture here yet.
 */

import fs from 'fs'
import path from 'path'
import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import {
  dismissOverlay,
  dispatchMenuCommand,
  ensureAppReady,
  expectAndDismissToast,
  getFixtureRoot,
  pressKey,
  waitForTransferUiToSettle,
} from './helpers.js'
import { defaultKey } from './helpers/registry-keys.js'
import { ensureMcpClient, mcpCall, mcpMoveCursorToRow, mcpNavToPath, mcpRowRevision } from '../e2e-shared/mcp-client.js'
import {
  closeSearchDialog,
  openSearchDialog,
  resetSearchDialog,
  SEARCH_INPUT,
  SEARCH_OVERLAY,
  setSearchInputValue,
} from './search-helpers.js'
import { ensureLocalIndexAnswers } from './search-walk-ground.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

const DIR = 'escape-catch-all'
/** Where the copy test lands its copy: a second folder under the spec's own, ❌ never `left/` or `right/`. */
const COPY_DIR = 'copied'
/** The file's folder, beside `COPY_DIR`, so its listing holds the one file. */
const SOURCE_DIR = 'source'
/** `caf\xe9.txt`: 0xE9 alone is no UTF-8. As bytes, so Node never spells it lossily on the way to the disk. */
const NAME_BYTES = Buffer.concat([Buffer.from('caf'), Buffer.from([0xe9]), Buffer.from('.txt')])
const SHOWN = 'caf\u{FFFD}.txt'
/**
 * `caf\xe9.md`: the file after its extension-only rename, the byte kept. `NAME_BYTES` with its
 * `txt` swapped, so no string literal spells the Markdown extension: the agent-docs guard
 * (`TestNoFrontendSourceLoadsAgentDocs`) reads a `Buffer.from` of one as a Markdown load.
 */
const RENAMED_BYTES = Buffer.concat([NAME_BYTES.subarray(0, NAME_BYTES.length - 'txt'.length), Buffer.from('md')])
const CONTENT = 'not UTF-8 by name\n'
const DELETE_DIALOG = '[data-dialog-id="delete-confirmation"]'
const RUN_BUTTON = `${SEARCH_OVERLAY} .query-bar button.btn`

function fixtureDir(): string {
  return path.join(getFixtureRoot(), DIR)
}

function sourceDir(): string {
  return path.join(fixtureDir(), SOURCE_DIR)
}

function copyDir(): string {
  return path.join(fixtureDir(), COPY_DIR)
}

/** The file's native path, as bytes. */
function filePathBytes(): Buffer {
  return Buffer.concat([Buffer.from(sourceDir() + '/'), NAME_BYTES])
}

/** The renamed file's native path, as bytes. */
function renamedPathBytes(): Buffer {
  return Buffer.concat([Buffer.from(sourceDir() + '/'), RENAMED_BYTES])
}

/** Where the copy lands, as bytes: the source's own raw name. */
function copiedPathBytes(): Buffer {
  return Buffer.concat([Buffer.from(copyDir() + '/'), NAME_BYTES])
}

/**
 * Every place the page holds an escape a person could see: text nodes, attributes but `data-*`,
 * field values, and the document title. `[]` when there's none.
 */
function escapesOnScreen(page: TauriPage): Promise<string[]> {
  return page.evaluate<string[]>(`(function () {
    var escape = /[\\u{10E800}-\\u{10EFFF}\\u{10FE80}-\\u{10FEFF}]/u;
    var hits = [];
    if (escape.test(document.title)) hits.push('title: ' + document.title);
    var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    for (var node = walker.currentNode; node; node = walker.nextNode()) {
      if (node.nodeType === Node.TEXT_NODE) {
        if (escape.test(node.nodeValue || '')) hits.push('text: ' + node.nodeValue);
        continue;
      }
      for (var i = 0; i < node.attributes.length; i++) {
        var attr = node.attributes[i];
        if (attr.name.indexOf('data-') !== 0 && escape.test(attr.value)) hits.push(node.tagName + '[' + attr.name + ']: ' + attr.value);
      }
      if (typeof node.value === 'string' && escape.test(node.value)) hits.push(node.tagName + '.value: ' + node.value);
    }
    return hits;
  })()`)
}

/** Whether the page's text shows the name the way a person reads it. */
function showsName(page: TauriPage, scope = 'body'): Promise<boolean> {
  return page.evaluate<boolean>(
    `(document.querySelector(${JSON.stringify(scope)})?.textContent || '').includes(${JSON.stringify(SHOWN)})`,
  )
}

/**
 * What the left pane's row for the file draws, cell by cell: Full splits the name into its Name
 * cell (`caf\u{FFFD}`) and its Ext cell (`txt`), Brief draws it whole in one. `null` until the row
 * is rendered. The row is found by its address prefix, which both spellings share.
 */
function rowCells(page: TauriPage): Promise<{ name: string; ext: string | null } | null> {
  return page.evaluate<{ name: string; ext: string | null } | null>(`(function () {
    var row = document.querySelectorAll('.file-pane')[0]?.querySelector('[data-filename^="caf"]');
    if (!row) return null;
    var name = row.querySelector('.col-name-text') || row.querySelector('.name');
    var ext = row.querySelector('.col-ext');
    return { name: name ? name.textContent : '', ext: ext ? ext.textContent : null };
  })()`)
}

/** The left pane's status bar text, whitespace collapsed. */
function leftStatusBar(page: TauriPage): Promise<string> {
  return page.evaluate<string>(
    `(document.querySelectorAll('.file-pane')[0]?.querySelector('.selection-info')?.textContent || '').replace(/\\s+/g, ' ')`,
  )
}

/** The left pane's list kind, so the test can put it back. */
function leftViewMode(page: TauriPage): Promise<'full' | 'brief'> {
  return page.evaluate<'full' | 'brief'>(
    `document.querySelectorAll('.file-pane')[0]?.querySelector('.brief-list-container') ? 'brief' : 'full'`,
  )
}

/** The left pane's cursor row's name address (`data-filename`), `''` when none. */
function cursorRowName(page: TauriPage): Promise<string> {
  return page.evaluate<string>(
    `document.querySelectorAll('.file-pane')[0]?.querySelector('.is-under-cursor[data-filename]')?.getAttribute('data-filename') ?? ''`,
  )
}

/** Opens the fixture folder in the left pane and puts the cursor on its one file. */
async function openFixtureFolder(page: TauriPage): Promise<void> {
  await mcpNavToPath('left', sourceDir())
  await expect.poll(() => rowCells(page), { timeout: waitBudget(10_000) }).not.toBeNull()
  // Row 0 is `..`; the folder holds one file.
  await mcpMoveCursorToRow('left', 1)
  await expect.poll(() => cursorRowName(page), { timeout: waitBudget(5000) }).toMatch(/^caf/)
}

async function expectNoEscapeShown(page: TauriPage, where: string): Promise<void> {
  expect(await escapesOnScreen(page), `an escape reached a person in ${where}`).toEqual([])
}

test.describe('The escape catch-all: a non-UTF-8 name shows as U+FFFD everywhere', () => {
  test.describe.configure({ timeout: waitBudget(90_000) })
  test.skip(process.platform !== 'linux', 'Only Linux disks hold a name that is not UTF-8')

  test.beforeAll(() => {
    fs.mkdirSync(sourceDir(), { recursive: true })
    fs.mkdirSync(copyDir(), { recursive: true })
    fs.writeFileSync(filePathBytes(), CONTENT)
  })

  test.afterAll(() => {
    // By bytes: `rmSync` reads the folder back as strings, which spell the name lossily and miss it.
    fs.rmSync(filePathBytes(), { force: true })
    fs.rmSync(renamedPathBytes(), { force: true })
    fs.rmSync(copiedPathBytes(), { force: true })
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
  })

  test('the list, the status bar, the operation log, and search', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await ensureAppReady(page)
    await ensureMcpClient(page)
    const startMode = await leftViewMode(page)

    try {
      await openFixtureFolder(page)

      // Both list views, with the cursor on the row. Full draws the name in two cells; Brief
      // draws it whole, and its status bar names the file under the cursor too.
      const drawn = {
        full: { name: 'caf\u{FFFD}', ext: 'txt' },
        brief: { name: SHOWN, ext: null },
      } as const
      for (const mode of ['full', 'brief'] as const) {
        await mcpCall('set_view_mode', { pane: 'left', mode })
        await expect.poll(() => leftViewMode(page), { timeout: waitBudget(5000) }).toBe(mode)
        // Row 0 is `..`; the folder holds one file.
        await mcpMoveCursorToRow('left', 1)
        await expect.poll(() => cursorRowName(page), { timeout: waitBudget(5000) }).toMatch(/^caf/)
        await expect.poll(() => rowCells(page), { timeout: waitBudget(5000) }).toEqual(drawn[mode])
        if (mode === 'brief') {
          await expect.poll(() => leftStatusBar(page), { timeout: waitBudget(5000) }).toContain(SHOWN)
        }
        await expectNoEscapeShown(page, `the ${mode} list`)
      }

      await dispatchMenuCommand(page, 'log.operationLog')
      await page.waitForSelector('#operation-log-body', waitBudget(5000))
      await expectNoEscapeShown(page, 'the operation log')
      await dismissOverlay(page)

      // Search the folder the pane stands in (an empty scope is the pane's folder). First a
      // drive index that answers: on a fresh app the dialog otherwise sits on "Loading drive
      // index…" past any wait (seen on the Linux Docker E2E, 2026-12-09).
      await ensureLocalIndexAnswers()
      await openSearchDialog(page)
      await resetSearchDialog(page)
      await setSearchInputValue(page, 'caf*')
      await expect
        .poll(() => page.evaluate<string>(`document.querySelector(${JSON.stringify(SEARCH_INPUT)})?.value ?? ''`), {
          timeout: waitBudget(3000),
        })
        .toBe('caf*')
      // The Run button, ❌ not Enter: Enter's owner swaps once results exist
      // (`search-open-in-pane.spec.ts`, `typeAndRunSearch`).
      await page.click(RUN_BUTTON)
      // Every result row's text, so a miss prints what the dialog did show.
      await expect
        .poll(
          () =>
            page.evaluate<string>(`Array.from(document.querySelectorAll(${JSON.stringify(`${SEARCH_OVERLAY} .result-row`)}))
              .map(function (row) { return row.textContent || '' }).join(' | ')
              || (document.querySelector(${JSON.stringify(SEARCH_OVERLAY)})?.textContent || '').replace(/\\s+/g, ' ')`),
          { timeout: waitBudget(30_000) },
        )
        .toContain(SHOWN)
      await expectNoEscapeShown(page, 'search results')
      await closeSearchDialog(page)
    } finally {
      if ((await page.count(SEARCH_OVERLAY)) > 0) await closeSearchDialog(page)
      await mcpCall('set_view_mode', { pane: 'left', mode: startMode })
    }
  })

  // It acts on the row: before escapes went live the row's address was its lossy spelling, which
  // named no file (#1236), so the rename pre-flight refused "not found" and no editor opened.
  test('rename and delete show the name as U+FFFD', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await ensureAppReady(page)
    await ensureMcpClient(page)
    await openFixtureFolder(page)

    // The rename editor's prefill is the shown name; Escape leaves the file alone.
    await pressKey(page, defaultKey('file.rename'))
    await page.waitForSelector('.rename-input', waitBudget(5000))
    expect(await page.evaluate<string>(`document.querySelector('.rename-input')?.value ?? ''`)).toBe(SHOWN)
    await expectNoEscapeShown(page, 'the rename editor')
    await page.press('.rename-input', 'Escape')
    await expect.poll(() => page.isVisible('.rename-input'), { timeout: waitBudget(3000) }).toBe(false)

    // The delete dialog names the file; dismissing it deletes nothing.
    await pressKey(page, defaultKey('file.delete'))
    await page.waitForSelector(DELETE_DIALOG, waitBudget(5000))
    await expect.poll(() => showsName(page, DELETE_DIALOG), { timeout: waitBudget(3000) }).toBe(true)
    await expectNoEscapeShown(page, 'the delete dialog')
    await dismissOverlay(page)
    expect(fs.existsSync(filePathBytes())).toBe(true)
  })

  // A copy acts on the row's address: the file lands under its own raw bytes (❌ never
  // `caf\u{FFFD}.txt`, a different name), and the operation log names it as a person reads it.
  test('a copy lands the raw name, and the operation log shows it as U+FFFD', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await ensureAppReady(page)
    await ensureMcpClient(page)
    await openFixtureFolder(page)
    await mcpNavToPath('right', copyDir())

    // By position, as the cursor was put there: row 0 is `..`, row 1 the one file.
    await mcpCall('select', { pane: 'left', start: 1, count: 1, rowRevision: await mcpRowRevision('left') })
    await mcpCall('initiate_copy', { pane: 'left' })
    await mcpCall('dialog_confirm', { type: 'transfer-confirmation' })
    // The folder holds the raw name and nothing else: no U+FFFD look-alike beside it. Polled as
    // hex, so a miss prints the bytes that did land.
    const landed = (): string[] => fs.readdirSync(copyDir(), { encoding: 'buffer' }).map((name) => name.toString('hex'))
    await expect.poll(landed, { timeout: waitBudget(20_000) }).toEqual([NAME_BYTES.toString('hex')])
    await waitForTransferUiToSettle(page)
    await expectAndDismissToast(page, 'Copied')
    expect(fs.readFileSync(copiedPathBytes(), 'utf8')).toBe(CONTENT)

    const { operations } = JSON.parse(await mcpCall('operations_list', { limit: 1 })) as {
      operations: { operationId: string }[]
    }
    const opId = operations[0].operationId
    await dispatchMenuCommand(page, 'log.operationLog')
    await expect
      .poll(
        () =>
          page.evaluate<boolean>(
            `document.querySelector('#operation-log-body .op-list, #operation-log-body .notice') !== null`,
          ),
        { timeout: waitBudget(5000) },
      )
      .toBe(true)
    try {
      // Show the copy: its row by its `data-op-id` hook, ❌ never by position.
      const id = JSON.stringify(opId)
      await expect
        .poll(
          () =>
            page.evaluate<boolean>(`(function() {
              var item = document.querySelector('#operation-log-body .op-list [data-op-id="' + ${id} + '"]');
              var row = item && item.closest('.column-list-row');
              if (!row) return false;
              if (!document.getElementById('op-head-' + ${id})) row.click();
              return document.getElementById('op-head-' + ${id}) !== null;
            })()`),
          { timeout: waitBudget(5000) },
        )
        .toBe(true)
      await expect.poll(() => showsName(page, '#operation-log-body'), { timeout: waitBudget(5000) }).toBe(true)
      await expectNoEscapeShown(page, 'the operation log')
    } finally {
      await dismissOverlay(page)
    }
  })

  // Renaming only the extension keeps the name's byte: the editor shows `caf\u{FFFD}.txt`, the
  // person edits it to `caf\u{FFFD}.md`, and the backend reads that over the name's own spelling
  // (`RenameTarget::edited`), so the disk holds `caf\xe9.md`, ❌ never `caf\u{FFFD}.md`. Last:
  // it renames the fixture the tests above read.
  test('an extension-only rename keeps the raw byte on disk', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await ensureAppReady(page)
    await ensureMcpClient(page)
    await openFixtureFolder(page)

    await pressKey(page, defaultKey('file.rename'))
    await page.waitForSelector('.rename-input', waitBudget(5000))
    const edited = 'caf\u{FFFD}.md'
    await page.evaluate(`(function () {
      var input = document.querySelector('.rename-input');
      if (!input) return;
      input.focus();
      var desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
      desc.set.call(input, ${JSON.stringify(edited)});
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`)
    await expect
      .poll(() => page.evaluate<string>(`document.querySelector('.rename-input')?.value ?? ''`), {
        timeout: waitBudget(3000),
      })
      .toBe(edited)
    await page.press('.rename-input', 'Enter')
    await expect.poll(() => page.isVisible('.rename-input'), { timeout: waitBudget(5000) }).toBe(false)

    // The folder holds the renamed raw bytes and nothing else. Polled as hex, so a miss prints
    // the bytes that did land.
    const names = (): string[] =>
      fs.readdirSync(sourceDir(), { encoding: 'buffer' }).map((name) => name.toString('hex'))
    await expect.poll(names, { timeout: waitBudget(10_000) }).toEqual([RENAMED_BYTES.toString('hex')])
    expect(fs.readFileSync(renamedPathBytes(), 'utf8')).toBe(CONTENT)
    await expectNoEscapeShown(page, 'the renamed row')
  })
})
