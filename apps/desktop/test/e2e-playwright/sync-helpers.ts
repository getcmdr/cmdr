/**
 * Shared steps for the Synchronize folders (⌥⇧F5) specs: `sync-mirror.spec.ts`, `sync-row-keys.spec.ts`,
 * `sync-settings.spec.ts`, and `sync-smb.spec.ts` (Linux Docker lane only). The dialog is `src/lib/sync/` (its `CLAUDE.md` names the
 * keys and the rules); the run is the write engine's, journaled as one ordinary operation per kind of work
 * (`crates/cmdr-operations/DETAILS.md` § "Synchronize"), so History undoes a run part by part.
 *
 * **Fixtures live beside the shared tree**, under `<fixtureRoot>/sync-e2e/<slug>/{left,right}`, never in
 * `left/` or `right/`: the post-test leak guard watches those two, and a sync deletes. Each spec builds its
 * own pair in `beforeEach` and removes it in `afterEach` (`removeSyncFixture`).
 *
 * **The dialog remembers its knobs and presets across opens and specs** (`sync-last.json`,
 * `sync-presets.json` in the shard's data dir), so every spec starts from `resetSyncMemory`: Compare only,
 * the default options, every row shown, no presets.
 *
 * **Deletes land in the developer's real Trash**, which a test can't read on macOS (TCC refuses `~/.Trash`
 * to a process without Full Disk Access, the terminal running the suite included). So a spec proves "to the
 * Trash" by the run's journaled `trash` part, which is what History reverses, and hands that part's id to
 * `cleanUpSyncSpec`, whose undo puts the files back before the fixture goes: nothing stays in the Trash.
 */

import { waitBudget } from './wait-budget.js'
import fs from 'fs'
import path from 'path'
import { expect } from './fixtures.js'
import { ensureMcpClient, mcpNavToPath } from '../e2e-shared/mcp-client.js'
import { defaultKey } from './helpers/registry-keys.js'
import {
  clickButtonByText,
  dismissAllToasts,
  drainOperations,
  ensureAppReady,
  escapeOverlayUntilGone,
  getFixtureRoot,
  pointerClick,
  pressKey,
  waitForTransferUiToSettle,
} from './helpers.js'
import type { PageLike } from './helpers/core.js'
import type { OperationItemView, OperationRow, SyncLastSettings } from '../../src/lib/ipc/bindings.js'

/** The dialog's overlay. */
export const SYNC_DIALOG = '[data-dialog-id="synchronize-folders"]'
const GRID = `${SYNC_DIALOG} [role="treegrid"]`
const LOG_DIALOG = '[data-dialog-id="operation-log"]'
const CONFIRM_DIALOG = '[data-dialog-id="rollback-confirmation"]'

/** Every equal pair gets this mtime on both sides, so date+size calls it equal. */
const EQUAL_MTIME = new Date('2024-01-02T03:04:05Z')

// ── Fixtures on disk ─────────────────────────────────────────────────────────

/** A left/right folder pair a spec syncs, beside the shared tree. */
export interface SyncFixture {
  root: string
  left: string
  right: string
}

/** A flat folder's files, name to content. */
export type FlatTree = Record<string, string>

/**
 * Builds `<fixtureRoot>/sync-e2e/<slug>/{left,right}` from two flat trees. A name on both sides with the same
 * content gets the same mtime on both, so it compares equal; everything else keeps the time it was written.
 */
export function makeSyncFixture(slug: string, left: FlatTree, right: FlatTree): SyncFixture {
  const root = path.join(getFixtureRoot(), 'sync-e2e', slug)
  fs.rmSync(root, { recursive: true, force: true })
  const fixture = { root, left: path.join(root, 'left'), right: path.join(root, 'right') }
  writeFlatTree(fixture.left, left)
  writeFlatTree(fixture.right, right)
  for (const [name, content] of Object.entries(left)) {
    if (right[name] !== content) continue
    fs.utimesSync(path.join(fixture.left, name), EQUAL_MTIME, EQUAL_MTIME)
    fs.utimesSync(path.join(fixture.right, name), EQUAL_MTIME, EQUAL_MTIME)
  }
  return fixture
}

/** Writes `tree` into `dir` (made if missing). */
export function writeFlatTree(dir: string, tree: FlatTree): void {
  fs.mkdirSync(dir, { recursive: true })
  for (const [name, content] of Object.entries(tree)) fs.writeFileSync(path.join(dir, name), content)
}

/** On both sides of {@link PAIR_LEFT} / {@link PAIR_RIGHT}, the same. Four keep two deletes under the 50% limit. */
const PAIR_SHARED: FlatTree = {
  'alpha.txt': 'test content alpha\n',
  'kilo.txt': 'test content kilo\n',
  'lima.txt': 'test content lima\n',
  'mike.txt': 'test content mike\n',
}
/** The usual left folder: the shared files, plus two only it has. */
export const PAIR_LEFT: FlatTree = {
  ...PAIR_SHARED,
  'bravo.txt': 'test content bravo\n',
  'foxtrot.txt': 'test content foxtrot\n',
}
/** The usual right folder: the shared files, plus two only it has. */
export const PAIR_RIGHT: FlatTree = {
  ...PAIR_SHARED,
  'delta.txt': 'test content delta\n',
  'echo.txt': 'test content echo\n',
}
/** Every row the usual pair compares to. */
export const PAIR_ROWS: readonly string[] = [...new Set([...Object.keys(PAIR_LEFT), ...Object.keys(PAIR_RIGHT)])]
/** The usual pair's rows as a plan leaves them before any pick: equal and one-sided rows quiet. */
export const PAIR_QUIET: Readonly<Record<string, string>> = Object.fromEntries(PAIR_ROWS.map((n) => [n, 'quiet']))

/** Removes a fixture pair; best-effort, for an `afterEach`. */
export function removeSyncFixture(fixture: SyncFixture | null): void {
  if (fixture !== null) fs.rmSync(fixture.root, { recursive: true, force: true })
}

/** A flat folder's files as they are on disk now, name to content (folders left out). */
export function readFlatTree(dir: string): FlatTree {
  const tree: FlatTree = {}
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isFile()) tree[entry.name] = fs.readFileSync(path.join(dir, entry.name), 'utf8')
  }
  return tree
}

// ── What the dialog remembers ────────────────────────────────────────────────

/** What a person's first ⌥⇧F5 opens with: Compare only, the default options, every row shown. */
const FRESH_SETTINGS: SyncLastSettings = {
  mode: 'compareOnly',
  options: {
    by: 'dateAndSize',
    toleranceSecs: 2,
    ignoreHourShift: false,
    timeOffsetSecs: 0,
    subfolders: true,
    includeHidden: false,
    filter: { include: [], exclude: [] },
  },
  filters: { leftToRight: true, equal: true, differs: true, rightToLeft: true, duplicates: true, singles: true },
}

/**
 * Puts the dialog's memory back to a first open: the last settings to {@link FRESH_SETTINGS} and no presets.
 * A spec calls it in `beforeEach` and `afterEach`, so it neither inherits nor leaves a mode.
 */
export async function resetSyncMemory(page: PageLike): Promise<void> {
  await page.evaluate(`(async function() {
    var invoke = window.__TAURI_INTERNALS__.invoke;
    await invoke('save_sync_last_settings', { settings: ${JSON.stringify(FRESH_SETTINGS)} });
    var presets = await invoke('get_sync_presets');
    for (var i = 0; i < presets.length; i++) await invoke('delete_sync_preset', { id: presets[i].id });
  })()`)
}

/** The settings the backend holds for the next open, or `null`. */
export function lastSyncSettings(page: PageLike): Promise<SyncLastSettings | null> {
  return page.evaluate<SyncLastSettings | null>(`window.__TAURI_INTERNALS__.invoke('get_sync_last_settings')`)
}

/** The saved presets' names, in order. */
export function syncPresetNames(page: PageLike): Promise<string[]> {
  return page.evaluate<string[]>(`(async function() {
    var presets = await window.__TAURI_INTERNALS__.invoke('get_sync_presets');
    return presets.map(function(p) { return p.name; });
  })()`)
}

// ── Opening and driving the dialog ───────────────────────────────────────────

/**
 * Points the panes at `fixture`'s two folders and presses ⌥⇧F5 (Alt+Shift+F5 off macOS), then waits until the
 * list holds a row for every name in `expectRows` and the list has the keyboard.
 */
export async function openSyncDialog(
  page: PageLike,
  sides: { left: string; right: string },
  expectRows: readonly string[],
): Promise<void> {
  await ensureMcpClient(page)
  await mcpNavToPath('left', sides.left)
  await mcpNavToPath('right', sides.right)
  // The key goes to whatever holds focus; it has to be the explorer, not a leftover overlay.
  await expect
    .poll(() => page.evaluate<boolean>(`document.activeElement?.closest('.dual-pane-explorer') != null`), {
      timeout: waitBudget(5000),
    })
    .toBeTruthy()
  await reopenSyncDialog(page, expectRows)
}

/**
 * Presses ⌥⇧F5 on the folders the panes already show, and waits for its list. A list that never fills reads
 * back as the rows it had and the words in its place (a side it couldn't read, "Both folders match").
 */
export async function reopenSyncDialog(page: PageLike, expectRows: readonly string[]): Promise<void> {
  await pressKey(page, defaultKey('file.synchronizeFolders'))
  await page.waitForSelector(SYNC_DIALOG, waitBudget(5000))
  const want = [...new Set(expectRows)].sort()
  await expect
    .poll(
      async () => {
        const rows = (await syncRowNames(page)).filter((n) => want.includes(n)).sort()
        if (rows.join() === want.join()) return 'ready'
        const blank = await page.evaluate<string>(
          `(document.querySelector('${SYNC_DIALOG} .blank')?.textContent || '').trim()`,
        )
        return `rows: ${rows.join(', ')}; in the list's place: ${blank}`
      },
      { timeout: waitBudget(10000) },
    )
    .toBe('ready')
  await focusSyncGrid(page)
}

/**
 * Gives the list the keyboard. The dialog does this itself on a frame after mounting, and an occluded window
 * runs no frames (`DETAILS.md` § Gotchas), so a spec makes sure. Row keys reach the list only from inside it.
 */
export async function focusSyncGrid(page: PageLike): Promise<void> {
  await expect
    .poll(
      () =>
        page.evaluate<boolean>(`(function() {
          var grid = document.querySelector('${GRID}');
          if (!grid) return false;
          if (!grid.contains(document.activeElement)) grid.focus();
          return grid.contains(document.activeElement);
        })()`),
      { timeout: waitBudget(5000) },
    )
    .toBeTruthy()
}

/** Each drawn row's name (the left side's, or the right's where the left has none), in list order. */
export function syncRowNames(page: PageLike): Promise<string[]> {
  return page.evaluate<string[]>(`(function() {
    var rows = document.querySelectorAll('${GRID} .column-list-row.is-data');
    var names = [];
    for (var i = 0; i < rows.length; i++) {
      var label = rows[i].querySelector('.label');
      if (label) names.push((label.textContent || '').trim());
    }
    return names;
  })()`)
}

/** A row's action as its glyph draws it: `toRight`, `toLeft`, `delete:left`, `delete:right`, `quiet`, or `attention`. */
export function syncRowAction(page: PageLike, name: string): Promise<string> {
  return page.evaluate<string>(`(function() {
    var rows = document.querySelectorAll('${GRID} .column-list-row.is-data');
    for (var i = 0; i < rows.length; i++) {
      var labels = [...rows[i].querySelectorAll('.label')].map(function(l) { return (l.textContent || '').trim(); });
      if (labels.indexOf(${JSON.stringify(name)}) === -1) continue;
      var action = rows[i].querySelector('.action');
      if (!action) return '';
      var tone = action.getAttribute('data-tone');
      return tone === 'delete' ? 'delete:' + action.getAttribute('data-lean') : tone;
    }
    return '';
  })()`)
}

/** Every drawn row's action, keyed by name. */
export async function syncRowActions(page: PageLike, names: readonly string[]): Promise<Record<string, string>> {
  const out: Record<string, string> = {}
  for (const name of names) out[name] = await syncRowAction(page, name)
  return out
}

/** The name on the cursor row, or `''`. */
function cursorRowName(page: PageLike): Promise<string> {
  return page.evaluate<string>(`(function() {
    var row = document.querySelector('${GRID} .column-list-row.is-under-cursor');
    var label = row && row.querySelector('.label');
    return label ? (label.textContent || '').trim() : '';
  })()`)
}

/** Moves the list's cursor to the row named `name` with the arrow keys, from the top. */
export async function moveSyncCursorTo(page: PageLike, name: string): Promise<void> {
  await focusSyncGrid(page)
  await pressKey(page, 'Home')
  await expect
    .poll(
      async () => {
        if ((await cursorRowName(page)) === name) return true
        await pressKey(page, 'ArrowDown')
        return (await cursorRowName(page)) === name
      },
      { timeout: waitBudget(5000) },
    )
    .toBeTruthy()
}

/** Presses a Synchronize folders command's default key (a row key goes to the list). */
export async function pressSyncKey(page: PageLike, commandId: string): Promise<void> {
  await pressKey(page, defaultKey(commandId))
}

/** The Mode control's segment whose label starts with `label`, as a JS expression. */
function modeSegmentExpr(label: string): string {
  return `[...document.querySelectorAll('${SYNC_DIALOG} .tg-item')].find(function(el) {
    return (el.textContent || '').trim().indexOf(${JSON.stringify(label)}) === 0;
  })`
}

/** Picks a mode by its segment's label ("Compare only", "Both ways", "Update →", "Mirror →"), with a pointer. */
export async function pickSyncMode(page: PageLike, label: string): Promise<void> {
  expect(await pointerClick(page, modeSegmentExpr(label))).toBe('clicked')
  await expect.poll(() => activeSyncMode(page), { timeout: waitBudget(5000) }).toBe(label)
  // The click took the keyboard to the segment; the row keys want it back on the list.
  await focusSyncGrid(page)
}

/** The active mode segment's label. */
export function activeSyncMode(page: PageLike): Promise<string> {
  return page.evaluate<string>(
    `(document.querySelector('${SYNC_DIALOG} .tg-item[data-state="on"]')?.textContent || '').trim()`,
  )
}

/** The warning sign a mode's segment wears while the person's changes break its promise: its words, or `''`. */
export function modeWarning(page: PageLike, label: string): Promise<string> {
  return page.evaluate<string>(`(function() {
    var seg = ${modeSegmentExpr(label)};
    var sign = seg && seg.querySelector('.tg-warning [aria-label]');
    return sign ? sign.getAttribute('aria-label') : '';
  })()`)
}

/** Whether the checkbox labeled `label` (Subfolders, Hidden files) is ticked. */
export function syncCheckboxChecked(page: PageLike, label: string): Promise<boolean> {
  return page.evaluate<boolean>(`(function() {
    var roots = document.querySelectorAll('${SYNC_DIALOG} .checkbox-root');
    for (var i = 0; i < roots.length; i++) {
      if ((roots[i].textContent || '').trim() === ${JSON.stringify(label)}) return roots[i].getAttribute('data-state') === 'checked';
    }
    throw new Error('no checkbox labeled ' + ${JSON.stringify(label)});
  })()`)
}

/** The refusal tooltip on screen (the transient warning one), or `''`. */
export function refusalTooltip(page: PageLike): Promise<string> {
  return page.evaluate<string>(
    `(document.querySelector('.cmdr-tooltip.cmdr-tooltip-warning.visible')?.textContent || '').trim()`,
  )
}

/** Closes the dialog with its Cancel button and waits until it's gone. */
export async function cancelSyncDialog(page: PageLike): Promise<void> {
  await clickButtonByText(page, `${SYNC_DIALOG} .modal-footer button, ${SYNC_DIALOG} button`, 'Cancel')
  await expect.poll(() => page.count(SYNC_DIALOG), { timeout: waitBudget(5000) }).toBe(0)
}

/** Takes down whatever the spec left of the dialog (its overlay, a stacked menu or popover); for an `afterEach`. */
export async function closeSyncDialogIfOpen(page: PageLike): Promise<void> {
  if ((await page.count(SYNC_DIALOG)) > 0) await escapeOverlayUntilGone(page, SYNC_DIALOG)
}

/**
 * A sync spec's whole `afterEach`, every step run whatever an earlier one did: the dialog and any run go, the
 * run's `trash` parts are undone (so the Trash gives back what the test sent there), the toasts go, the panes
 * go back to the shared tree before the folders under them are removed, and the dialog's memory is reset.
 */
export async function cleanUpSyncSpec(
  page: PageLike,
  fixture: SyncFixture | null,
  trashParts: readonly string[],
): Promise<void> {
  const failures: unknown[] = []
  const steps: (() => unknown)[] = [
    () => closeSyncDialogIfOpen(page),
    () => drainOperations(page),
    () =>
      trashParts.length === 0
        ? undefined
        : page.evaluate(
            `window.__TAURI_INTERNALS__.invoke('undo_operations', { operationIds: ${JSON.stringify(trashParts)} })`,
          ),
    () => waitForTransferUiToSettle(page),
    () => dismissAllToasts(page),
    () => ensureAppReady(page),
    () => {
      removeSyncFixture(fixture)
    },
    () => resetSyncMemory(page),
  ]
  for (const step of steps) {
    try {
      await step()
    } catch (error) {
      failures.push(error)
    }
  }
  if (failures.length > 0) throw new AggregateError(failures, 'the sync spec cleanup had failing steps')
}

// ── The review and the run ───────────────────────────────────────────────────

/** One group on the review step: its title, its note, and its counts line. */
export interface ReviewGroup {
  title: string
  note: string
  counts: string
}

/** Presses ⌘↩ (Ctrl+Enter off macOS) and waits for the review step. */
export async function goToSyncReview(page: PageLike): Promise<void> {
  await pressSyncKey(page, 'synchronizeFolders.review')
  await page.waitForSelector(`${SYNC_DIALOG} .review`, waitBudget(5000))
  // The list that held the keyboard is gone; the dialog keeps it (regression anchor: it once fell to <body>,
  // where Enter and Escape reached nothing).
  await expect
    .poll(() => page.evaluate<boolean>(`document.activeElement?.closest('${SYNC_DIALOG}') != null`), {
      timeout: waitBudget(5000),
    })
    .toBeTruthy()
}

/** The review's groups, top to bottom. */
export function syncReviewGroups(page: PageLike): Promise<ReviewGroup[]> {
  return page.evaluate<ReviewGroup[]>(`(function() {
    var text = function(el) { return el ? (el.textContent || '').replace(/\\s+/g, ' ').trim() : ''; };
    return [...document.querySelectorAll('${SYNC_DIALOG} .review .group')].map(function(g) {
      return { title: text(g.querySelector('.group-title')), note: text(g.querySelector('.group-note')), counts: text(g.querySelector('.group-counts')) };
    });
  })()`)
}

/** The review's warning lines. */
export function syncReviewWarnings(page: PageLike): Promise<string[]> {
  return page.evaluate<string[]>(
    `[...document.querySelectorAll('${SYNC_DIALOG} .review .warning')].map(function(w) { return (w.textContent || '').trim(); })`,
  )
}

/** Presses the review step's Back and gives the list the keyboard. */
export async function backToSyncList(page: PageLike): Promise<void> {
  await clickButtonByText(page, `${SYNC_DIALOG} button`, 'Back')
  await focusSyncGrid(page)
}

/** The switch in the review's red box ("Delete 12 items anyway"): its label and state, or `null` without one. */
export function deleteAnywaySwitch(page: PageLike): Promise<{ label: string; on: boolean } | null> {
  return page.evaluate<{ label: string; on: boolean } | null>(`(function() {
    var input = document.querySelector('${SYNC_DIALOG} .review .refused [role="switch"]');
    if (!input) return null;
    return { label: (input.closest('.switch-root').textContent || '').trim(), on: input.checked };
  })()`)
}

/** Presses the review's "Delete … anyway" switch with a pointer. */
export async function pressDeleteAnyway(page: PageLike): Promise<void> {
  // The hidden input is what a press reaches: Ark's track is decoration (`ui/Switch.svelte`).
  const input = `document.querySelector('${SYNC_DIALOG} .review .refused [role="switch"]')`
  expect(await pointerClick(page, input)).toBe('clicked')
}

/** Whether the review's Start button takes a press. */
export function syncStartEnabled(page: PageLike): Promise<boolean> {
  return page.evaluate<boolean>(`(function() {
    var start = [...document.querySelectorAll('${SYNC_DIALOG} button')].find(function(b) {
      return (b.textContent || '').trim() === 'Start';
    });
    return !!start && !start.disabled;
  })()`)
}

/**
 * Presses Enter on the review step, which starts the run and closes the dialog, then waits until the run is
 * over on both sides of the IPC boundary (the progress dialog takes over from the dialog).
 */
export async function startSyncRun(page: PageLike): Promise<void> {
  // Pressed where the keyboard is: the review step has no list, so the dialog hands focus to its scrim.
  await pressSyncKey(page, 'synchronizeFolders.start')
  await expect.poll(() => page.count(SYNC_DIALOG), { timeout: waitBudget(5000) }).toBe(0)
  await waitForTransferUiToSettle(page, { backendTimeout: waitBudget(20000) })
}

// ── History ──────────────────────────────────────────────────────────────────

/** One History row, as the journal answers it. */
type LogRow = Pick<OperationRow, 'opId' | 'kind' | 'executionStatus' | 'rollbackState' | 'itemCount'>

/** The newest operations in the journal (the read the History dialog does). */
export function recentOperations(page: PageLike, limit = 30): Promise<LogRow[]> {
  return page.evaluate<LogRow[]>(
    `window.__TAURI_INTERNALS__.invoke('get_recent_operation_log_entries', { limit: ${String(limit)}, offset: 0 })`,
  )
}

/** The ids the journal holds now, to tell a run's parts from what was there before it. */
export async function journaledIds(page: PageLike): Promise<Set<string>> {
  return new Set((await recentOperations(page)).map((r) => r.opId))
}

/** The run's parts, by kind and item count (`copy:2`, `trash:1`), sorted: what it did, as History lists it. */
export function partsByKind(parts: readonly LogRow[]): string[] {
  return parts.map((p) => `${p.kind}:${String(p.itemCount)}`).sort()
}

/**
 * The run's journaled parts: the operations that weren't there in `before`, once each is done and
 * rollbackable. A run journals one ordinary operation per kind of work (a copy, a trash), never a row of its own.
 */
export async function runParts(page: PageLike, before: ReadonlySet<string>, count: number): Promise<LogRow[]> {
  let fresh: LogRow[] = []
  await expect
    .poll(
      async () => {
        fresh = (await recentOperations(page)).filter((r) => !before.has(r.opId))
        return (
          fresh.length === count &&
          fresh.every((r) => r.executionStatus === 'done' && r.rollbackState === 'rollbackable')
        )
      },
      { timeout: waitBudget(10000) },
    )
    .toBeTruthy()
  return fresh
}

/** Opens History (View > Operation history) and waits until it has read the journal. */
async function openHistory(page: PageLike): Promise<void> {
  await page.evaluate(`window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {
    event: 'execute-command', payload: { commandId: 'log.operationLog' }
  })`)
  await expect
    .poll(
      () =>
        page.evaluate<boolean>(
          `document.querySelector('#operation-log-body .op-list, #operation-log-body .notice') !== null`,
        ),
      { timeout: waitBudget(5000) },
    )
    .toBeTruthy()
}

/**
 * Rolls one operation back the way a person does: History, its row, the Roll back button, then the question's
 * Roll back. Returns once the journal says it's rolled back.
 */
export async function rollBackInHistory(page: PageLike, opId: string): Promise<void> {
  await openHistory(page)
  const id = JSON.stringify(opId)
  // Put the list's cursor on the row; the detail pane and the action bar follow it.
  await expect
    .poll(
      () =>
        page.evaluate<boolean>(`(function() {
          var item = document.querySelector('${LOG_DIALOG} .op-list [data-op-id="' + ${id} + '"]');
          var row = item && item.closest('.column-list-row');
          if (!row) return false;
          if (!document.getElementById('op-head-' + ${id})) row.click();
          return document.getElementById('op-head-' + ${id}) !== null;
        })()`),
      { timeout: waitBudget(5000) },
    )
    .toBeTruthy()
  // The press reads "Roll back selected (N)" once the operation's tree has answered.
  const controls = `${LOG_DIALOG} button[aria-describedby~="op-head-${opId}"]`
  let label = ''
  await expect
    .poll(
      async () => {
        label = await page.evaluate<string>(`(function() {
          var els = document.querySelectorAll(${JSON.stringify(controls)});
          for (var i = 0; i < els.length; i++) {
            var copy = els[i].cloneNode(true);
            copy.querySelectorAll('[aria-hidden="true"]').forEach(function(h) { h.remove(); });
            var text = (copy.textContent || '').trim();
            if (/^Roll back selected \\(\\d+\\)$/.test(text)) return text;
          }
          return '';
        })()`)
        return label !== ''
      },
      { timeout: waitBudget(5000) },
    )
    .toBeTruthy()
  await clickButtonByText(page, controls, label)
  await expect.poll(() => page.count(CONFIRM_DIALOG), { timeout: waitBudget(5000) }).toBe(1)
  await clickButtonByText(page, `${CONFIRM_DIALOG} button`, 'Roll back')
  await expect.poll(() => page.count(CONFIRM_DIALOG), { timeout: waitBudget(5000) }).toBe(0)
  let state = ''
  await expect
    .poll(
      async () => {
        state = (await recentOperations(page)).find((r) => r.opId === opId)?.rollbackState ?? ''
        return state === 'rolledBack' || state === 'partiallyRolledBack'
      },
      { timeout: waitBudget(20000) },
    )
    .toBeTruthy()
  await escapeOverlayUntilGone(page, LOG_DIALOG)
  // A partial one names each item it left and why, so a red run says what didn't come back.
  if (state !== 'rolledBack') throw new Error(`${opId} was ${state}: ${await skippedItems(page, opId)}`)
}

/** What a rollback left of `opId`, as `<path>: <outcome> (<reason>)` lines. */
async function skippedItems(page: PageLike, opId: string): Promise<string> {
  const detail = await page.evaluate<{ operation: OperationRow; items: OperationItemView[] }>(
    `window.__TAURI_INTERNALS__.invoke('get_operation_log_detail', { operationId: ${JSON.stringify(opId)}, itemLimit: 50, itemOffset: 0 })`,
  )
  const lines = detail.items.map(
    (i) => `${i.destPath ?? i.sourcePath}: ${JSON.stringify(i.outcome)} (${JSON.stringify(i.rollbackSkipReason)})`,
  )
  return `${detail.operation.kind}; ${lines.join('; ')}`
}
