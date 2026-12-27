/**
 * E2E for Full view's resizable columns (#804), against the real app:
 * - dragging a header border resizes the column on its left and turns the tab manual,
 * - in manual mode Name is a fixed track: narrowing it in a wide pane moves every later border
 *   left and leaves the spare room empty after the last column (the row still spans the pane),
 * - double-clicking a border fits that column to the rows on screen (the tab stays manual),
 * - the "Toggle automatic column widths" command returns the tab to auto,
 * - tracks wider than the pane scroll horizontally, the header following the rows,
 * - the keys that widen a column scroll along with its border,
 * - a new tab inherits the active tab's column widths (read back through `cmdr://state`).
 *
 * The drag is synthetic pointer events: this harness has no real mouse, and the resize
 * session listens on `window` for the move and the release, so a dispatched sequence
 * drives the same code a hand does. The feel (cursor, highlight, throttling) is for a
 * human to QA. Persistence across a restart is pinned by the unit suites
 * (`tab-operations.column-widths.test.ts`, `persistence-subscriber.svelte.test.ts`);
 * this harness has no relaunch step.
 */

import fs from 'fs'
import path from 'path'
import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { ensureAppReady, ensureExplorerFocused, executeViaCommandPalette, getFixtureRoot } from './helpers.js'
import { ensureMcpClient, mcpCall, mcpNavToPath, mcpReadResource } from '../e2e-shared/mcp-client.js'

type Page = Parameters<typeof ensureAppReady>[0]

const FIXTURE_SUBDIR = 'column-widths-fixtures'
const PANE = '.file-pane.is-focused .full-list-container'
const HEADER = `${PANE} .header-row`
const SCROLLER = `${PANE} .full-list`

/** A dozen files, one with a long name so Name has something to fit. */
function ensureFixture(): string {
  const dir = path.join(getFixtureRoot(), FIXTURE_SUBDIR)
  if (fs.existsSync(dir) && fs.readdirSync(dir).length >= 12) return dir
  fs.rmSync(dir, { recursive: true, force: true })
  fs.mkdirSync(dir, { recursive: true })
  for (let i = 0; i < 11; i++) {
    fs.writeFileSync(path.join(dir, `file-${String(i).padStart(2, '0')}.txt`), 'x'.repeat(i * 100))
  }
  fs.writeFileSync(path.join(dir, 'a-rather-long-file-name-for-the-name-column.txt'), 'x')
  return dir
}

interface ColumnsState {
  manual: boolean
  widths: Record<string, number>
  scrollWidth: number
  clientWidth: number
  headerTransform: string
}

async function readColumns(tauriPage: Page): Promise<ColumnsState> {
  return tauriPage.evaluate<ColumnsState>(`(function () {
        var widths = {};
        var handles = document.querySelectorAll(${JSON.stringify(`${HEADER} .column-resize-handle`)});
        for (var i = 0; i < handles.length; i++) {
            widths[handles[i].getAttribute('data-column')] = Number(handles[i].getAttribute('aria-valuenow'));
        }
        var scroller = document.querySelector(${JSON.stringify(SCROLLER)});
        var header = document.querySelector(${JSON.stringify(HEADER)});
        return {
            manual: !!scroller && scroller.classList.contains('has-manual-widths'),
            widths: widths,
            scrollWidth: scroller ? scroller.scrollWidth : 0,
            clientWidth: scroller ? scroller.clientWidth : 0,
            headerTransform: header ? header.style.transform : '',
        };
    })()`)
}

/** Drags `column`'s border handle by `dx` px: press, two moves, release. */
async function dragBorder(tauriPage: Page, column: string, dx: number): Promise<void> {
  await tauriPage.evaluate(`(function () {
        var handle = document.querySelector(${JSON.stringify(`${HEADER} .column-resize-handle[data-column="${column}"]`)});
        if (!handle) throw new Error('no resize handle for ${column}');
        var r = handle.getBoundingClientRect();
        var x = r.left + r.width / 2;
        var y = r.top + r.height / 2;
        var base = { bubbles: true, cancelable: true, pointerId: 1, isPrimary: true, button: 0, clientY: y };
        handle.dispatchEvent(new PointerEvent('pointerdown', Object.assign({}, base, { clientX: x, buttons: 1 })));
        window.dispatchEvent(new PointerEvent('pointermove', Object.assign({}, base, { clientX: x + ${String(dx / 2)}, buttons: 1 })));
        window.dispatchEvent(new PointerEvent('pointermove', Object.assign({}, base, { clientX: x + ${String(dx)}, buttons: 1 })));
        window.dispatchEvent(new PointerEvent('pointerup', Object.assign({}, base, { clientX: x + ${String(dx)}, buttons: 0 })));
    })()`)
}

/** Each handle's centre x, by column, plus the first row's width. */
async function readGeometry(tauriPage: Page): Promise<{ handleX: Record<string, number>; rowWidth: number }> {
  return tauriPage.evaluate(`(function () {
        var handleX = {};
        var handles = document.querySelectorAll(${JSON.stringify(`${HEADER} .column-resize-handle`)});
        for (var i = 0; i < handles.length; i++) {
            var r = handles[i].getBoundingClientRect();
            handleX[handles[i].getAttribute('data-column')] = r.left + r.width / 2;
        }
        var row = document.querySelector(${JSON.stringify(`${PANE} .file-entry`)});
        return { handleX: handleX, rowWidth: row ? row.getBoundingClientRect().width : 0 };
    })()`)
}

async function doubleClickBorder(tauriPage: Page, column: string): Promise<void> {
  await tauriPage.evaluate(`(function () {
        var handle = document.querySelector(${JSON.stringify(`${HEADER} .column-resize-handle[data-column="${column}"]`)});
        if (!handle) throw new Error('no resize handle for ${column}');
        handle.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true }));
    })()`)
}

async function sortedBy(tauriPage: Page): Promise<string> {
  return tauriPage.evaluate<string>(`(function () {
        var active = document.querySelector(${JSON.stringify(`${HEADER} .sortable-header.is-active`)});
        return active ? (active.getAttribute('aria-label') || '') : '';
    })()`)
}

/** Back to one auto tab per pane, so no later spec inherits manual widths. */
async function restoreAutoSingleTab(tauriPage: Page): Promise<void> {
  for (const pane of ['left', 'right'] as const) {
    await mcpCall('tab', { pane, action: 'close_others' }).catch(() => {})
  }
  if ((await readColumns(tauriPage).catch(() => null))?.manual === true) {
    await executeViaCommandPalette(tauriPage, 'Toggle automatic column widths')
    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(false)
  }
}

test.describe('Full view resizable columns', () => {
  test.beforeAll(() => {
    ensureFixture()
  })

  test.beforeEach(async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    await mcpNavToPath('left', path.join(getFixtureRoot(), FIXTURE_SUBDIR))
    await expect
      .poll(
        async () =>
          tauriPage.evaluate<boolean>(
            `!!document.querySelector('.file-pane.is-focused [data-filename="file-00.txt"]')`,
          ),
        { timeout: waitBudget(5000) },
      )
      .toBeTruthy()
    await executeViaCommandPalette(tauriPage, 'Full view')
    await expect
      .poll(async () => Object.keys((await readColumns(tauriPage)).widths).length, { timeout: waitBudget(5000) })
      .toBeGreaterThanOrEqual(3)
    await restoreAutoSingleTab(tauriPage)
  })

  test.afterEach(async ({ tauriPage }) => {
    await restoreAutoSingleTab(tauriPage)
    await ensureExplorerFocused(tauriPage).catch(() => {})
  })

  test('dragging a border resizes the column on its left and turns the tab manual, without sorting', async ({
    tauriPage,
  }) => {
    const before = await readColumns(tauriPage)
    expect(before.manual).toBe(false)
    const sortBefore = await sortedBy(tauriPage)

    await dragBorder(tauriPage, 'size', 60)

    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(true)
    const after = await readColumns(tauriPage)
    expect(Math.abs(after.widths.size - (before.widths.size + 60))).toBeLessThanOrEqual(1)
    // Nothing else moved: the seed is the widths that were on screen.
    expect(Math.abs(after.widths.ext - before.widths.ext)).toBeLessThanOrEqual(1)
    expect(await sortedBy(tauriPage)).toBe(sortBefore)
  })

  test('a manual Name is a fixed track: narrowing it in a wide pane moves the later borders and leaves room on the right', async ({
    tauriPage,
  }) => {
    // Unticking Auto seeds manual from the layout on screen: no border moves.
    const geoAuto = await readGeometry(tauriPage)
    await executeViaCommandPalette(tauriPage, 'Toggle automatic column widths')
    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(true)
    const before = await readColumns(tauriPage)
    const geoBefore = await readGeometry(tauriPage)
    for (const column of Object.keys(geoAuto.handleX)) {
      expect(Math.abs(geoBefore.handleX[column] - geoAuto.handleX[column])).toBeLessThanOrEqual(1)
    }
    expect(Math.abs(geoBefore.rowWidth - geoAuto.rowWidth)).toBeLessThanOrEqual(1)

    await dragBorder(tauriPage, 'name', -80)

    await expect
      .poll(async () => (await readColumns(tauriPage)).widths.name, { timeout: waitBudget(5000) })
      .toBeLessThanOrEqual(before.widths.name - 79)
    // Every later border moved left by the same 80 px (wait out the 300 ms track transition).
    await expect
      .poll(async () => Math.round(geoBefore.handleX.date - (await readGeometry(tauriPage)).handleX.date), {
        timeout: waitBudget(5000),
      })
      .toBe(80)
    const after = await readGeometry(tauriPage)
    for (const column of Object.keys(geoBefore.handleX).filter((c) => c !== 'name')) {
      expect(Math.abs(geoBefore.handleX[column] - after.handleX[column] - 80)).toBeLessThanOrEqual(1)
    }
    // The row still spans the pane as wide as before (hover, cursor, and selection tints fill it), and nothing scrolls.
    expect(Math.abs(after.rowWidth - geoBefore.rowWidth)).toBeLessThanOrEqual(1)
    const s = await readColumns(tauriPage)
    expect(s.scrollWidth).toBeLessThanOrEqual(s.clientWidth)
  })

  test('double-clicking a border fits the column to the rows on screen and keeps the tab manual', async ({
    tauriPage,
  }) => {
    const auto = await readColumns(tauriPage)
    await dragBorder(tauriPage, 'size', 150)
    await expect
      .poll(async () => (await readColumns(tauriPage)).widths.size, { timeout: waitBudget(5000) })
      .toBeGreaterThan(auto.widths.size + 100)

    await doubleClickBorder(tauriPage, 'size')

    // The fit is auto's own measurement of the same rows.
    await expect
      .poll(async () => Math.abs((await readColumns(tauriPage)).widths.size - auto.widths.size), {
        timeout: waitBudget(5000),
      })
      .toBeLessThanOrEqual(1)
    expect((await readColumns(tauriPage)).manual).toBe(true)
  })

  test('the toggle command returns the tab to auto widths', async ({ tauriPage }) => {
    const auto = await readColumns(tauriPage)
    await dragBorder(tauriPage, 'size', 80)
    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(true)

    await executeViaCommandPalette(tauriPage, 'Toggle automatic column widths')

    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(false)
    expect(Math.abs((await readColumns(tauriPage)).widths.size - auto.widths.size)).toBeLessThanOrEqual(1)
  })

  test('tracks wider than the pane scroll horizontally, and the header follows the rows', async ({ tauriPage }) => {
    await dragBorder(tauriPage, 'name', 2000)
    await expect
      .poll(
        async () => {
          const s = await readColumns(tauriPage)
          return s.scrollWidth > s.clientWidth + 100
        },
        { timeout: waitBudget(5000) },
      )
      .toBeTruthy()

    await tauriPage.evaluate(`(function () {
            var scroller = document.querySelector(${JSON.stringify(SCROLLER)});
            scroller.scrollLeft = 100;
            scroller.dispatchEvent(new Event('scroll'));
        })()`)

    await expect
      .poll(async () => (await readColumns(tauriPage)).headerTransform, { timeout: waitBudget(5000) })
      .toBe('translateX(-100px)')
  })

  test('widening a column with the keys scrolls along, so its border stays in the pane', async ({ tauriPage }) => {
    // The divider key's default: ⌃⌥→ on macOS, Alt+Shift+→ elsewhere.
    const held = process.platform === 'darwin' ? 'ctrlKey: true, altKey: true' : 'altKey: true, shiftKey: true'
    await tauriPage.evaluate(`(function () {
        var button = document.querySelector(${JSON.stringify(`${HEADER} button[data-column="name"]`)});
        for (var i = 0; i < 80; i++) {
            button.dispatchEvent(new KeyboardEvent('keydown', {
                key: 'ArrowRight', code: 'ArrowRight', ${held}, bubbles: true, cancelable: true
            }));
        }
    })()`)
    await expect
      .poll(async () => (await readColumns(tauriPage)).headerTransform, { timeout: waitBudget(5000) })
      .toMatch(/^translateX\(-\d/)

    const past = await tauriPage.evaluate<number>(`(function () {
        var border = document.querySelector(${JSON.stringify(`${HEADER} .column-resize-handle[data-column="name"]`)});
        var pane = document.querySelector(${JSON.stringify(SCROLLER)});
        return border.getBoundingClientRect().right - pane.getBoundingClientRect().right;
    })()`)
    expect(past).toBeLessThanOrEqual(0)
  })

  test('a new tab inherits the active tab`s column widths', async ({ tauriPage }) => {
    await dragBorder(tauriPage, 'size', 60)
    await expect.poll(async () => (await readColumns(tauriPage)).manual, { timeout: waitBudget(5000) }).toBe(true)

    await mcpCall('tab', { pane: 'left', action: 'new' })

    // Both of the left pane's tabs now say `[manual columns]` (the right pane stays auto).
    await expect
      .poll(async () => ((await mcpReadResource('cmdr://state')).match(/\[manual columns\]/g) ?? []).length, {
        timeout: waitBudget(5000),
      })
      .toBe(2)
  })
})
