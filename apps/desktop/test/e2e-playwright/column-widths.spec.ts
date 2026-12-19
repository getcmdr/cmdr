/**
 * E2E for Full view's resizable columns (#804), against the real app:
 * - dragging a header border resizes the column on its left and turns the tab manual,
 * - double-clicking a border fits that column to the rows on screen (the tab stays manual),
 * - the "Toggle auto column widths" command returns the tab to auto,
 * - tracks wider than the pane scroll horizontally, the header following the rows,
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
    await executeViaCommandPalette(tauriPage, 'Toggle auto column widths')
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

    await executeViaCommandPalette(tauriPage, 'Toggle auto column widths')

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
