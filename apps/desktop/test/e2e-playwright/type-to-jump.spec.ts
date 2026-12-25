/**
 * E2E tests for the type-to-jump in-directory navigation feature.
 *
 * Covers the golden paths from the plan (§ Testing > Integration):
 * - Typing letters lands the cursor on the best fuzzy match.
 * - The indicator chip surfaces the live buffer ("Jump: fil").
 * - ESC clears the buffer + indicator.
 * - Cmd/Ctrl-modified shortcuts skip the buffer (Cmd+T opens a new tab).
 * - Switching pane clears the buffer on the previous pane.
 *
 * Timing-sensitive scenarios (stale-state transition at 1 s, indicator hide
 * at 5 s) are intentionally left out. They'd require real-time waits that
 * are flaky under parallel-shard load. The unit tests
 * (`type-to-jump-state.svelte.test.ts`) cover those transitions deterministically
 * with fake timers.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { recreateFixtures } from '../e2e-shared/fixtures.js'
import {
  CTRL_OR_META,
  dismissAllToasts,
  dispatchMenuCommand,
  ensureAppReady,
  getFixtureRoot,
  pollUntil,
} from './helpers.js'
import { ensureMcpClient, mcpCall } from '../e2e-shared/mcp-client.js'
import type { TauriPage, BrowserPageAdapter } from '@srsholmes/tauri-playwright'

type PageLike = TauriPage | BrowserPageAdapter

const INDICATOR = '.type-to-jump-indicator'

// Earlier suites (file-operations.spec.ts) mutate `left/` (create, rename, move,
// delete). Without this, type-to-jump's `ensureAppReady` fails because the
// expected `file-a.txt` / `sub-dir` entries are gone.
test.beforeEach(() => {
  recreateFixtures(getFixtureRoot())
})

/**
 * What the quick find tests search for: the `left/bulk` folder, which `recreateFixtures` leaves alone.
 *
 * ❌ Not the files it deletes and writes again. Search answers from a copy of the index that's kept for up to 30 s, and a
 * copy made while those files were gone lacks them for that long, a retry included.
 */
const QUICK_FIND_TEXT = 'bulk'
const QUICK_FIND_ROW = '.file-pane.is-focused .file-entry[data-filename$="/left/bulk"]'

/**
 * Waits out a quick find that carries on after its first results landed, then closes the toast saying how it went.
 *
 * The `beforeEach` has just made folders the index hasn't listed yet. The search reads those from the disk, and its toast
 * stays up meanwhile: rightly, but the leak guard fails a test over it.
 */
async function settleQuickFind(tauriPage: PageLike): Promise<void> {
  await expect
    .poll(
      async () =>
        tauriPage.evaluate<string>(`[...document.querySelectorAll('.toast')].map((t) => t.textContent).join(' ')`),
      {
        timeout: waitBudget(10000),
      },
    )
    .not.toContain('Still searching')
  await dismissAllToasts(tauriPage)
}

/**
 * Types a sequence of characters into the focused pane. Dispatches DOM
 * `KeyboardEvent`s on `document.activeElement` (matching the production
 * keyboard handler's listening site). Each char goes through the same code
 * path the user's keypresses do, with no shortcuts.
 */
async function typeChars(tauriPage: PageLike, chars: string): Promise<void> {
  for (const char of chars) {
    const k = JSON.stringify(char)
    await tauriPage.evaluate(`(function(){
      var el = document.activeElement || document.body;
      var o = { key: ${k}, bubbles: true, cancelable: true };
      el.dispatchEvent(new KeyboardEvent('keydown', o));
      el.dispatchEvent(new KeyboardEvent('keypress', o));
      el.dispatchEvent(new KeyboardEvent('keyup', o));
    })()`)
  }
}

/** Reads the data-filename of the focused pane's cursor entry. */
async function cursorName(tauriPage: PageLike): Promise<string> {
  return tauriPage.evaluate<string>(`(function(){
    var pane = document.querySelector('.file-pane.is-focused');
    if (!pane) return '';
    var entry = pane.querySelector('.file-entry.is-under-cursor');
    if (!entry) return '';
    return entry.getAttribute('data-filename') || '';
  })()`)
}

/** Reads the indicator text content (returns empty string if not in DOM). */
async function indicatorText(tauriPage: PageLike): Promise<string> {
  return tauriPage.evaluate<string>(`(function(){
    var el = document.querySelector(${JSON.stringify(INDICATOR)});
    return el ? (el.textContent || '').trim() : '';
  })()`)
}

/**
 * Typing filters by default (the quick filter); these tests are about Jump, so
 * they pick it through the same MCP `set_setting` path the Settings toggle takes.
 * The quick filter's own behavior is pinned by its unit and controller tests.
 */
async function useJumpMode(tauriPage: PageLike): Promise<void> {
  await ensureMcpClient(tauriPage)
  await mcpCall('set_setting', { id: 'fileExplorer.typeToJump.mode', value: 'jump' })
}

test.describe('Type-to-jump', () => {
  // These tests cross 4-5 IPC roundtrips each (key dispatch + indicator poll +
  // cursor-name poll). On macOS local they run in 200-500 ms; on Linux Docker
  // under parallel load each roundtrip costs noticeably more, putting the
  // wall-clock right at the 8 s default. 15 s gives realistic headroom
  // without masking genuine hangs (a real bug would still blow past 15 s).
  test.describe.configure({ timeout: waitBudget(15_000) })

  // Later suites share this app: leave typing as the default found it.
  test.afterAll(async () => {
    await mcpCall('set_setting', { id: 'fileExplorer.typeToJump.mode', value: 'filter' })
  })

  test('typing letters jumps the cursor to the best fuzzy match', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await useJumpMode(tauriPage)

    // Type "file": the left pane has `file-a.txt`, `file-b.txt`, plus
    // directories `sub-dir/` and `bulk/`. The top-scoring fuzzy match for
    // "file" should be one of the `file-*.txt` entries.
    await typeChars(tauriPage, 'file')

    // The indicator must surface the live buffer.
    await expect
      .poll(
        async () => {
          const text = await indicatorText(tauriPage)
          return text.includes('Jump:') && text.includes('file')
        },
        { timeout: waitBudget(3000) },
      )
      .toBeTruthy()

    // The cursor must have landed on a file-* entry.
    await expect
      .poll(
        async () => {
          const name = await cursorName(tauriPage)
          return name.startsWith('file-')
        },
        { timeout: waitBudget(3000) },
      )
      .toBeTruthy()
  })

  test('ESC clears the buffer and hides the indicator', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await useJumpMode(tauriPage)
    await typeChars(tauriPage, 'fi')

    // Wait for the indicator to appear first.
    await tauriPage.waitForSelector(INDICATOR, 3000)

    // ESC should clear the buffer + indicator. The dispatcher routes ESC to
    // `clearJumpState()` before falling through to other handlers.
    await tauriPage.keyboard.press('Escape')
    await expect.poll(async () => !(await tauriPage.isVisible(INDICATOR)), { timeout: waitBudget(3000) }).toBeTruthy()
  })

  test('Cmd/Ctrl-modified keys do not feed the buffer', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await useJumpMode(tauriPage)

    // Dispatch a DOM keydown carrying the modifier flag so the explorer's
    // `isTypeToJumpChar` returns false on it. We use the DOM path (not
    // TauriKeyboard) to stay in lockstep with `typeChars` and avoid races
    // around native menu accelerators triggering the new-tab handler before
    // the test can read the indicator state.
    const modKey = CTRL_OR_META === 'Meta' ? 'metaKey' : 'ctrlKey'
    await tauriPage.evaluate(`(function(){
      var el = document.activeElement || document.body;
      var o = { key: 't', bubbles: true, cancelable: true, ${modKey}: true };
      el.dispatchEvent(new KeyboardEvent('keydown', o));
      el.dispatchEvent(new KeyboardEvent('keyup', o));
    })()`)

    // Give the dispatcher a tick. If the modifier skip worked, the indicator
    // must NOT be in the DOM. Quick poll catches the rare case where the
    // keystroke does fire the indicator before being cleared.
    await expect.poll(async () => !(await tauriPage.isVisible(INDICATOR)), { timeout: waitBudget(1000) }).toBeTruthy()
    expect(await tauriPage.isVisible(INDICATOR)).toBe(false)
  })

  test('quick find turns what was typed into a search-results pane', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await useJumpMode(tauriPage)
    await typeChars(tauriPage, QUICK_FIND_TEXT)
    await tauriPage.waitForSelector(INDICATOR, 3000)

    // The registry path, not the keyboard one: `dispatchMenuCommand` is unaffected by
    // DOM focus drift, and what this pins is the handler (buffer → prefilled run →
    // promotion), not the ⌘⇧F plumbing the shortcut tests already cover.
    await dispatchMenuCommand(tauriPage, 'search.quickFind')

    // The promotion lands the focused pane on the snapshot volume, whose rows carry the
    // match's full path as their name (a folder listing's never do) and which has no
    // `..` row. Both together say "these are results", not "this is a folder".
    const landed = await pollUntil(
      tauriPage,
      async () =>
        (await tauriPage.count('.file-pane.is-focused .file-entry[data-filename=".."]')) === 0 &&
        (await tauriPage.count(QUICK_FIND_ROW)) > 0,
      waitBudget(15000),
    )
    expect(landed).toBe(true)
    expect(await tauriPage.isVisible(INDICATOR)).toBe(false)
    await settleQuickFind(tauriPage)
  })

  test('quick find carries the quick filter pattern too, since Filter is the default typing mode', async ({
    tauriPage,
  }) => {
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    await mcpCall('set_setting', { id: 'fileExplorer.typeToJump.mode', value: 'filter' })
    await typeChars(tauriPage, QUICK_FIND_TEXT)
    await tauriPage.waitForSelector(INDICATOR, 3000)

    await dispatchMenuCommand(tauriPage, 'search.quickFind')

    const landed = await pollUntil(
      tauriPage,
      async () =>
        (await tauriPage.count('.file-pane.is-focused .file-entry[data-filename=".."]')) === 0 &&
        (await tauriPage.count(QUICK_FIND_ROW)) > 0,
      waitBudget(15000),
    )
    expect(landed).toBe(true)
    // The results pane isn't the folder the pattern filtered, so its badge must not follow.
    expect(await tauriPage.isVisible(INDICATOR)).toBe(false)
    // The first typed filter of a profile also shows a one-time hint that stays until closed.
    await settleQuickFind(tauriPage)
  })

  test('switching pane clears the previous pane indicator', async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await useJumpMode(tauriPage)
    await typeChars(tauriPage, 'f')
    await tauriPage.waitForSelector(INDICATOR, 3000)

    // Switch pane with Tab. The keydown intercept treats Tab as a reset key
    // and clears the active-pane buffer before the pane swap fires.
    await tauriPage.keyboard.press('Tab')

    // Once the swap has settled, no indicator should be visible anywhere.
    await expect
      .poll(
        async () => {
          const count = await tauriPage.evaluate<number>(
            `document.querySelectorAll(${JSON.stringify(INDICATOR)}).length`,
          )
          return count === 0
        },
        { timeout: waitBudget(3000) },
      )
      .toBeTruthy()
  })
})
