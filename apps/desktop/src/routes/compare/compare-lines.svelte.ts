/**
 * One side's line store: that side's display rows fetched in fixed blocks, cached by the row
 * index they start at, and thrown away whenever the layout changes. Each side has its own.
 *
 * Takes getters, never raw `$state` (a `$state` passed by value loses reactivity); the view's
 * `$effect` calls `runWindowEffect()` so the effect owns the dependencies and this owns the walk.
 *
 * ❗ A SHORT ANSWER IS NORMAL. `compare_get_lines` may return fewer rows than asked, so a block is
 * filled by walking on from `chunk.firstRow + chunk.rows.length`, and the cache index comes from
 * what the chunk SAYS, ❌ never from the block we asked for. An EMPTY answer ends the walk: that
 * is the end of the rows, and asking again would spin.
 *
 * An answer lands only while its fetch still owns the block: one for a block evicted (or reset)
 * while in flight is dropped, so no row is cached that nothing will ever evict.
 */
import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { compareGetLines, type CompareLine, type CompareSide } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('compare')

/** Rows per fetch, and the granularity the cache evicts at. */
export const ROW_BLOCK = 100

/** Blocks kept beyond the window's own; farther ones are evicted. */
const KEEP_BLOCKS = 12

export interface CompareLinesDeps {
  side: CompareSide
  getSessionId: () => string
  /** Display rows this side has in the current layout. */
  getTotalRows: () => number
  /** First row to have loaded (the render window plus its prefetch margin). */
  getWantedFrom: () => number
  /** One past the last row to have loaded. */
  getWantedTo: () => number
}

export function createCompareLines(deps: CompareLinesDeps) {
  /** Row index -> row. A `SvelteMap`, so reading a row subscribes the reader to just that row. */
  const rows = new SvelteMap<number, CompareLine>()
  /** Blocks with a request in flight or done, by block index, so a block is asked for once. */
  const settled = new SvelteSet<number>()
  /**
   * Each block's current fetch, by block index. An answer writes rows only while its fetch is
   * still the block's own: eviction (or a later refetch) takes the block away from it.
   */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- bookkeeping only; nothing renders from it
  const owners = new Map<number, number>()
  let fetchCount = 0
  let generation = 0
  let failed = $state(false)

  function blockOf(row: number): number {
    return Math.floor(row / ROW_BLOCK)
  }

  /** Fills block `block` (walking past short answers) while fetch `token` still owns it. */
  async function fetchBlock(block: number, gen: number, token: number): Promise<void> {
    const end = Math.min((block + 1) * ROW_BLOCK, deps.getTotalRows())
    let next = block * ROW_BLOCK
    const stale = () => gen !== generation || owners.get(block) !== token
    try {
      while (next < end) {
        const chunk = await compareGetLines(deps.getSessionId(), deps.side, next, end - next)
        if (stale()) return
        if (chunk.rows.length === 0) break
        chunk.rows.forEach((row, i) => rows.set(chunk.firstRow + i, row))
        next = chunk.firstRow + chunk.rows.length
      }
    } catch (error) {
      if (stale()) return
      log.warn('Fetching compare lines failed: {error}', { error })
      settled.delete(block)
      owners.delete(block)
      failed = true
    }
  }

  /**
   * Marks block `block` loading and fills it, unless the layout changed since `gen` was read:
   * a block enters `settled` only under the CURRENT generation, so a stale caller can never
   * leave one there with nothing coming to fill it (which would make `fetchWanted` skip it).
   */
  function startBlock(block: number, gen: number): Promise<void> {
    if (gen !== generation) return Promise.resolve()
    settled.add(block)
    const token = ++fetchCount
    owners.set(block, token)
    return fetchBlock(block, gen, token)
  }

  /** Requests every block the wanted range touches that isn't loaded or loading. */
  function fetchWanted(): void {
    const total = deps.getTotalRows()
    const from = Math.max(0, deps.getWantedFrom())
    const to = Math.min(total, deps.getWantedTo())
    if (to <= from || failed) return
    const gen = generation
    for (let block = blockOf(from); block <= blockOf(to - 1); block++) {
      if (settled.has(block)) continue
      void startBlock(block, gen)
    }
  }

  /** Drops blocks far from the wanted range, so a long scroll doesn't keep every row it passed. */
  function evictFar(): void {
    const lo = blockOf(Math.max(0, deps.getWantedFrom())) - KEEP_BLOCKS
    const hi = blockOf(Math.max(0, deps.getWantedTo())) + KEEP_BLOCKS
    for (const block of [...settled]) {
      if (block >= lo && block <= hi) continue
      settled.delete(block)
      owners.delete(block)
      for (let row = block * ROW_BLOCK; row < (block + 1) * ROW_BLOCK; row++) rows.delete(row)
    }
  }

  return {
    /** The row at `index`, or `undefined` while it hasn't arrived (a placeholder shows). */
    getRow(index: number): CompareLine | undefined {
      return rows.get(index)
    },
    /** Whether a fetch gave up; `retry()` clears it. */
    get failed(): boolean {
      return failed
    },
    /** The view's effect body: fetch what the window needs, drop what it left behind. */
    runWindowEffect(): void {
      // Read first, so the caller's effect re-runs when the session changes.
      void deps.getSessionId()
      evictFar()
      fetchWanted()
    },
    /**
     * Forgets every row: the layout changed (a toggle, a fold), so each index may now mean a
     * different row. In-flight answers for the old layout are discarded by the generation.
     */
    reset(): void {
      generation++
      rows.clear()
      settled.clear()
      owners.clear()
      failed = false
      fetchWanted()
    },
    retry(): void {
      failed = false
      fetchWanted()
    },
    /**
     * Resolves once rows `[from, from + count)` are cached (or the fetch gave up), for the
     * caller that must read them: the change announcement. A re-layout mid-walk ends it: the
     * rows asked for belong to the old layout.
     */
    async ensure(from: number, count: number): Promise<void> {
      const gen = generation
      const total = deps.getTotalRows()
      const to = Math.min(total, from + count)
      for (let block = blockOf(from); block <= blockOf(Math.max(from, to - 1)); block++) {
        if (gen !== generation) return
        if (settled.has(block) && rows.has(block * ROW_BLOCK)) continue
        await startBlock(block, gen)
      }
    },
  }
}
