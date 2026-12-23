/**
 * Search dialog: recent searches persistence.
 *
 * Per plan §3.5, only "Open in pane" adds to the history (auto-applies and
 * Enter-runs don't). The dialog's `openInPane` handler calls `addRecentSearch`
 * as a fire-and-forget IPC, then closes the dialog. The query field's
 * recent-items dropdown reads an in-memory cache loaded once per session
 * (`loadRecentSearches` is idempotent), so the fresh entry shows up next
 * session — or, in the same session, only after a forced refetch via the
 * `getRecentSearches` IPC.
 *
 * This test exercises the persistence half (the contract that "Open in pane
 * adds to the backend"): after clicking the button, we force-refetch via
 * `getRecentSearches` IPC and confirm the seeded query lands in the returned
 * list. The render-side half (the chip lights up automatically) is the
 * cross-session behavior pinned by `recent-searches-state.svelte.ts`'s own
 * Vitest contracts; doing it again here would re-test the cache rather than
 * the persistence.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { ensureAppReady, getFixtureRoot, pollUntil } from './helpers.js'
import { waitForFinishedResults } from './search-helpers.js'
import { ensureLocalIndexAnswers } from './search-walk-ground.js'
import { ensureMcpClient, mcpCall } from '../e2e-shared/mcp-client.js'

// The footer action button is labelled "Show all in main window" and is always in the DOM,
// disabled until results land. `:not([disabled])` matters — without it, the selector
// matches the disabled state and the test clicks a no-op.
// The footer's primary button: it carries no `aria-label` (its visible label is the name).
const OPEN_IN_PANE_BUTTON = '.search-overlay .query-dialog__actions .btn-primary:not([disabled])'

test.describe('Search dialog: recent searches', () => {
  test('Open-in-pane persists the query to the backend recent-search store', async ({ tauriPage }) => {
    // 45 s of HEADROOM, not a wait anybody expects to spend: an index-served run lands
    // results in well under a second, so the body finishes in ~1.3 s and the cap is
    // never approached. It covers only the rare branch where `ensureLocalIndexAnswers`
    // has to REBUILD an index a previous spec left empty, which waits on a full rescan
    // (30 s) plus a probe (20 s) and cannot fit in a tight budget. ❗ A 15 s cap turned
    // that branch into a guaranteed red instead of a slow pass.
    test.setTimeout(waitBudget(45000))
    // Defensive `.search-overlay` cleanup. The global afterEach safety net in
    // fixtures.ts auto-cleans leaked overlays after each test, BUT this spec's
    // beforeEach drives the search dialog into a specific prefill state via
    // MCP (`open_search_dialog` with `autoRun: true`); reopening from a
    // stale-but-just-auto-cleaned state can race the prefill listener and
    // leave the dialog without results. Re-dismiss here for determinism.
    await tauriPage.evaluate(`(function(){
        var overlay = document.querySelector('.search-overlay');
        if (overlay) overlay.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    })()`)
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)

    // ❗ Prove the index can answer for this scope BEFORE opening the dialog. The
    // live-walk specs earlier in this shard (`search-live`, `search-walk-handoff`)
    // empty the local index and put it back from an `afterAll`; a restore that didn't
    // complete leaves the auto-run below with nothing to read, and if another spec's
    // walk still claims the ground the run parks with no deadline at all. An
    // index-served run can't park, and it lands results in ~0.3 s.
    await ensureLocalIndexAnswers()

    // Open the dialog via the MCP `open_search_dialog` tool, prefilling a
    // Filename-mode query and asking for autoRun. This bypasses the dialog's
    // preserved-state pitfall (where prior tests leave the query / mode dirty)
    // and the AI-mode default that would otherwise need a live provider to land
    // results.
    //
    // ❗ The SCOPE is prefilled for the same reason, and it is the load-bearing one:
    // search state survives the dialog's close, so an earlier spec's scope would
    // decide what this run searches. It's `left/`, the ground the probe above proved,
    // rather than the fixture root, where other specs keep making folders the index
    // hasn't listed yet.
    const seededQuery = 'file'
    await mcpCall('open_search_dialog', {
      query: seededQuery,
      mode: 'filename',
      scope: `${getFixtureRoot()}/left`,
      autoRun: true,
    })

    await waitForFinishedResults(tauriPage)

    await tauriPage.click(OPEN_IN_PANE_BUTTON)

    // Poll the backend's `get_recent_searches` IPC directly. The `addRecentSearch`
    // call inside `openInPane` is fire-and-forget; we poll for the entry to
    // land in persistent storage. Bypasses the dialog's in-memory cache
    // (idempotent per session) so the assertion doesn't depend on the
    // cross-session render path.
    const found = await pollUntil(
      tauriPage,
      async () => {
        const queries = await tauriPage.evaluate<string[]>(`(async function(){
            var invoke = window.__TAURI_INTERNALS__.invoke;
            var entries = await invoke('get_recent_searches', { limit: null });
            return entries.map(function(e) { return e.query; });
        })()`)
        return queries.includes(seededQuery)
      },
      waitBudget(3000),
    )
    expect(found).toBe(true)
  })
})
