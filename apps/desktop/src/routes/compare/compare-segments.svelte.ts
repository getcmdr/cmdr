/**
 * The window's segment store: the segments around what each view shows, fetched in fixed blocks of
 * an axis's rows and merged into ONE list in file order. A segment is the same whichever axis
 * fetched it, so the list is keyed by where it starts on both sides (no two segments share that:
 * every segment has a row on at least one side). Thrown away whenever the layout changes.
 *
 * A modified block may come as several segments sharing its number (pair and gap segments, for the
 * aligned layout); `blocks` is the same list with each block merged into one, for everything that
 * treats a block as one (ribbons, the connected sync, change lines).
 *
 * ❗ A SHORT ANSWER IS NORMAL, as for lines: `compare_get_segments` may stop early (its segment
 * cap), so a block walks on from the furthest row its answer reached on that axis, and an EMPTY
 * answer (or one that reaches no further) ends the walk.
 */
import { compareGetSegments, type CompareAxis, type CompareSegment } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { mergeChangeBlocks, type BlockSegment } from './compare-sync'

const log = getAppLogger('compare')

/** Rows of an axis per fetch. */
export const SEGMENT_BLOCK = 1000

/** Past this many cached segments the store starts over from what the views show now. */
const MAX_SEGMENTS = 20_000

const segmentKey = (segment: CompareSegment): string => `${String(segment.left.start)}:${String(segment.right.start)}`

const byFileOrder = (a: CompareSegment, b: CompareSegment): number =>
  a.left.start - b.left.start || a.right.start - b.right.start

export function createCompareSegments(deps: { getSessionId: () => string; getAlignedRows: () => number }) {
  // Plain on purpose: bookkeeping the views never read; `sorted` below is the reactive view of it.
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- see above
  const byKey = new Map<string, CompareSegment>()
  /** Blocks asked for (or answered), as `<axis>:<block>`, so each is asked once. */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- read inside the views' effects, so a reactive set would re-run them on every fetch it starts
  const settled = new Set<string>()
  let sorted = $state.raw<CompareSegment[]>([])
  let blocks = $state.raw<BlockSegment[]>([])
  let generation = 0
  let failed = $state(false)

  function blockKey(axis: CompareAxis, block: number): string {
    return `${axis}:${String(block)}`
  }

  function absorb(segments: readonly CompareSegment[]): void {
    for (const segment of segments) byKey.set(segmentKey(segment), segment)
    sorted = [...byKey.values()].sort(byFileOrder)
    blocks = mergeChangeBlocks(sorted, deps.getAlignedRows())
  }

  async function fetchBlock(axis: CompareAxis, block: number, total: number, gen: number): Promise<void> {
    const end = Math.min((block + 1) * SEGMENT_BLOCK, total)
    let next = block * SEGMENT_BLOCK
    try {
      while (next < end) {
        const chunk = await compareGetSegments(deps.getSessionId(), axis, next, end)
        if (gen !== generation) return
        if (chunk.segments.length === 0) break
        absorb(chunk.segments)
        const reach = Math.max(...chunk.segments.map((segment) => segment[axis].end))
        if (reach <= next) break
        next = reach
      }
    } catch (error) {
      if (gen !== generation) return
      log.warn('Fetching compare segments failed: {error}', { error })
      settled.delete(blockKey(axis, block))
      failed = true
    }
  }

  /** Marks a block asked for and fetches it, unless the layout changed since `gen` (see `compare-lines`). */
  function startBlock(axis: CompareAxis, block: number, total: number, gen: number): Promise<void> {
    if (gen !== generation) return Promise.resolve()
    settled.add(blockKey(axis, block))
    return fetchBlock(axis, block, total, gen)
  }

  function blocksOf(from: number, to: number, total: number): number[] {
    const lo = Math.max(0, Math.min(from, total - 1))
    const hi = Math.max(lo, Math.min(to, total) - 1)
    const blocks = []
    for (let block = Math.floor(lo / SEGMENT_BLOCK); block <= Math.floor(hi / SEGMENT_BLOCK); block++)
      blocks.push(block)
    return blocks
  }

  return {
    /** Every cached segment, in file order. Reactive. */
    get segments(): readonly CompareSegment[] {
      return sorted
    },
    /** The cached segments with each change block merged into one (`mergeChangeBlocks`). Reactive. */
    get blocks(): readonly BlockSegment[] {
      return blocks
    },
    get failed(): boolean {
      return failed
    },
    /** Fetches the blocks of `axis` rows `[from, to)` not yet asked for (`total`: that axis's row count). */
    want(axis: CompareAxis, from: number, to: number, total: number): void {
      if (failed || total <= 0) return
      if (byKey.size > MAX_SEGMENTS) {
        generation++
        byKey.clear()
        settled.clear()
        sorted = []
        blocks = []
      }
      const gen = generation
      for (const block of blocksOf(from, to, total)) {
        if (!settled.has(blockKey(axis, block))) void startBlock(axis, block, total, gen)
      }
    },
    /** Resolves once the blocks covering `[from, to)` on `axis` are fetched (or gave up, or a re-layout ended the wait). */
    async ensure(axis: CompareAxis, from: number, to: number, total: number): Promise<void> {
      const gen = generation
      for (const block of blocksOf(from, to, total)) {
        if (gen !== generation) return
        if (settled.has(blockKey(axis, block))) continue
        await startBlock(axis, block, total, gen)
      }
    },
    /** The cached change block numbered `change` (all its segments merged), if any. */
    changeSegment(change: number): BlockSegment | undefined {
      return blocks.find((segment) => segment.change === change)
    },
    /** Forgets every segment: the layout changed. In-flight answers for the old one are dropped. */
    reset(): void {
      generation++
      byKey.clear()
      settled.clear()
      sorted = []
      blocks = []
      failed = false
    },
    retry(): void {
      failed = false
      settled.clear()
    },
  }
}
