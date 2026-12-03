<script lang="ts">
    /**
     * The connected layout (IntelliJ's side-by-side diff): each side is its own continuous list of
     * its file's rows with its own scroller, and ribbons in the middle strip tie each change block
     * on the left to its rows on the right. No filler rows: where a side lacks a block, a 1 px line
     * in the block's hue marks the insertion point.
     *
     * The side the person scrolls leads and the other follows (`compare-sync.ts`): the leader's
     * top row maps through the change block (or unchanged segment) holding it onto the follower.
     * Everything here reads whole blocks (`data.segments.blocks`): a modified block's pair and gap
     * segments are the aligned layout's business, and here a block is one ribbon. A move this view makes itself
     * reports `user: false` (`CompareScroller`), so the follower's echo never takes the lead back.
     */
    import { onMount, untrack } from 'svelte'
    import { dependOn } from '#lib/utils/reactivity.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type {
        CompareAxis,
        CompareChangeTarget,
        CompareLayout,
        CompareOpenResult,
        CompareSide,
    } from '#lib/tauri-commands/index.js'
    import CompareConnector from './CompareConnector.svelte'
    import CompareFileHeaders from './CompareFileHeaders.svelte'
    import CompareHbar from './CompareHbar.svelte'
    import CompareLineCell from './CompareLineCell.svelte'
    import CompareScrollbar from './CompareScrollbar.svelte'
    import CompareScroller from './CompareScroller.svelte'
    import type { CompareData } from './compare-data.svelte'
    import { isRibbonKind, ribbonGeometry } from './compare-ribbons'
    import { canMap, followerTop, segmentIndexAt, type ScrollExtent } from './compare-sync'
    import { COMPARE_HBAR_HEIGHT, compareRowHeight } from './compare-text'
    import {
        changeLead,
        type CompareHbarApi,
        type CompareScrollerApi,
        type ScrollPosition,
        type SidewaysGesture,
    } from './compare-view-api'
    import { useLineMeasures } from './compare-line-measures.svelte'
    import { bucketRows, currentRowMark, rangeInView } from './compare-navigation'

    interface Props {
        result: CompareOpenResult
        layout: CompareLayout
        data: CompareData
        /** The left row to open at (fractional): where the other layout was reading. */
        startRow: number
        onExpandFold: (foldId: number) => void
        /** The person scrolled (not a jump); the pane asks `changeInView` whether the current change still shows. */
        onUserScroll: () => void
        /** The current change's number (the block the last jump landed on), marked on both sides. */
        currentChange: number | null
        /** A scrollbar tick was pressed: the change in `rows` of `axis` becomes the current one. */
        onTick: (axis: CompareAxis, rows: { from: number; to: number }) => void
    }

    const { result, layout, data, startRow, onExpandFold, onUserScroll, currentChange, onTick }: Props = $props()

    let leftScroller = $state<CompareScrollerApi>()
    let rightScroller = $state<CompareScrollerApi>()
    let leftHbar = $state<CompareHbarApi>()
    let rightHbar = $state<CompareHbarApi>()
    const top = $state({ left: 0, right: 0 })
    const viewportRows = $state({ left: 1, right: 1 })
    const scrollLeft = $state({ left: 0, right: 0 })
    let stripWidth = $state(32)
    let stripHeight = $state(0)
    /** The side the person scrolled last; the other follows it. */
    let leader: CompareSide = 'left'
    /** Rounds of fetching one follow may wait for (each up to a block of `SEGMENT_BLOCK` rows per end). */
    const FOLLOW_FETCH_ROUNDS = 8
    /** Numbers the follows waiting on segments, so only the latest one acts when they arrive. */
    let followWait = 0

    const rowHeight = $derived(compareRowHeight())
    const segments = $derived(data.segments.blocks)
    const totals = $derived({ left: layout.leftRows, right: layout.rightRows })
    const measures = useLineMeasures({
        getLayout: () => layout,
        getWindow: (side) => ({ from: Math.floor(top[side]), to: Math.ceil(top[side] + viewportRows[side]) }),
        getLine: (side, row) => data.lines(side).getRow(row),
    })
    const ribbons = $derived(
        ribbonGeometry({
            segments,
            leftTop: top.left,
            rightTop: top.right,
            rowHeight,
            width: stripWidth,
            height: Math.max(0, stripHeight - COMPARE_HBAR_HEIGHT),
            currentChange,
        }),
    )
    /** The current change's whole block, while it's cached. */
    const currentBlock = $derived(currentChange === null ? undefined : segments.find((b) => b.change === currentChange))
    /** The current block's span on each side's scrollbar track. */
    const currentSpan = (side: CompareSide) => {
        if (!currentBlock) return null
        const range = currentBlock[side]
        const total = Math.max(1, totals[side])
        return { top: range.start / total, height: (range.end - range.start) / total }
    }
    const currentMark = (side: CompareSide, row: number) => (currentBlock ? currentRowMark(currentBlock[side], row) : null)

    const other = (side: CompareSide): CompareSide => (side === 'left' ? 'right' : 'left')
    const extent = (side: CompareSide): ScrollExtent => ({ totalRows: totals[side], viewportRows: viewportRows[side] })
    const scroller = (side: CompareSide) => (side === 'left' ? leftScroller : rightScroller)

    // What each side draws, for the line stores, and the segments around it, for the ribbons and the follow.
    $effect(() => {
        data.setWindows({
            left: { from: Math.floor(top.left), to: Math.ceil(top.left + viewportRows.left) },
            right: { from: Math.floor(top.right), to: Math.ceil(top.right + viewportRows.right) },
        })
        for (const side of ['left', 'right'] as const) {
            const vp = viewportRows[side]
            data.segments.want(side, Math.floor(top[side] - vp), Math.ceil(top[side] + 2 * vp), totals[side])
        }
    })

    // New segments (after a re-layout, or a jump far away) or a resize: put the follower where the leader says.
    $effect(() => {
        dependOn(segments, viewportRows.left, viewportRows.right)
        untrack(() => {
            follow(false)
        })
    })

    onMount(() => {
        if (startRow > 0) showReadingRow(startRow)
    })

    /**
     * Moves the follower to where the leader's position maps. With `retry`, it first waits for the
     * segments it lacks: the anchor's own, or the rest of a block only partly cached (a few rounds,
     * so a block bigger than the cached window still maps whole). Without, a partial block maps
     * over its cached part until the rest arrives (new segments re-run the follow).
     */
    function follow(retry: boolean, rounds = FOLLOW_FETCH_ROUNDS): void {
        const from = leader
        const to = other(from)
        const anchor = top[from]
        const exact = canMap(segments, from, anchor, totals[from])
        const missing = missingRows(from, anchor, exact)
        if (missing && retry && rounds > 0) {
            const wait = ++followWait
            void data.segments.ensure(from, missing.from, missing.to, totals[from]).then(() => {
                if (wait === followWait && leader === from) follow(true, rounds - 1)
            })
            return
        }
        if (!exact) return
        followWait++
        const next = followerTop({ segments, from, to, leaderTop: top[from], leader: extent(from), follower: extent(to) })
        if (Math.abs(next - top[to]) > 0.01) scroller(to)?.setTop(next)
    }

    /** Rows of `axis` a follow from `anchor` still needs: the anchor's, or both ends of a partly cached block. */
    function missingRows(axis: CompareSide, anchor: number, exact: boolean): { from: number; to: number } | null {
        if (!exact) return { from: Math.floor(anchor), to: Math.floor(anchor) + 1 }
        const block = segments[segmentIndexAt(segments, axis, anchor)] as (typeof segments)[number] | undefined
        if (!block?.partial) return null
        return { from: Math.max(0, block[axis].start - 1), to: block[axis].end + 1 }
    }

    function handleScroll(side: CompareSide, position: ScrollPosition): void {
        top[side] = position.top
        if (!position.user) return
        leader = side
        follow(true)
        onUserScroll()
    }

    function seek(side: CompareSide, fraction: number): void {
        scroller(side)?.setTop(fraction * totals[side])
        leader = side
        follow(true)
        onUserScroll()
    }

    /** The insertion points on `side` in view: the 1 px lines where the other side has a block. */
    function insertionsOn(side: CompareSide, from: number) {
        const to = from + viewportRows[side] + 1
        return segments.filter(
            (segment) =>
                isRibbonKind(segment.kind) &&
                segment[side].start === segment[side].end &&
                segment[side].start >= from - 1 &&
                segment[side].start <= to,
        )
    }

    export function navAxis(): 'left' {
        return 'left'
    }

    export function topRow(): number {
        return Math.floor(top.left)
    }

    export function scrollToChange(target: CompareChangeTarget): void {
        leader = 'left'
        leftScroller?.setTop(Math.max(0, target.leftRow - changeLead(viewportRows.left)))
        follow(true)
    }

    export function readingRow(): number {
        return top.left
    }

    export function showReadingRow(row: number): void {
        leader = 'left'
        leftScroller?.setTop(row)
        follow(true)
    }

    export function focus(): void {
        leftScroller?.focus()
    }

    /** Whether change `change`'s block shows on either side (not cached counts as not). */
    export function changeInView(change: number): boolean {
        const block = segments.find((b) => b.change === change)
        if (!block) return false
        return (['left', 'right'] as const).some((side) => rangeInView(block[side], top[side], viewportRows[side]))
    }
</script>

{#snippet leftRow(index: number)}
    <div class="compare-row" data-row={index}>
        <CompareLineCell
            side="left"
            line={data.left.getRow(index)}
            digits={measures.digits.left}
            {onExpandFold}
            current={currentMark('left', index)}
        />
    </div>
{/snippet}

{#snippet rightRow(index: number)}
    <div class="compare-row" data-row={index}>
        <CompareLineCell
            side="right"
            line={data.right.getRow(index)}
            digits={measures.digits.right}
            {onExpandFold}
            current={currentMark('right', index)}
        />
    </div>
{/snippet}

{#snippet insertionLines(side: CompareSide, at: { top: number; rowHeight: number })}
    {#each insertionsOn(side, at.top) as segment (segment.change)}
        <div
            class="insertion"
            data-kind={segment.kind}
            data-side={side}
            data-current={segment.change === currentChange ? '' : undefined}
            style:top="{(segment[side].start - at.top) * at.rowHeight}px"
        ></div>
    {/each}
{/snippet}

{#snippet leftOverlay(at: { top: number; rowHeight: number })}
    {@render insertionLines('left', at)}
{/snippet}

{#snippet rightOverlay(at: { top: number; rowHeight: number })}
    {@render insertionLines('right', at)}
{/snippet}

{#snippet leftHbars()}
    <CompareHbar
        bind:this={leftHbar}
        side="left"
        widest={measures.widest.left}
        digits={measures.digits.left}
        onScrollLeft={(px: number) => (scrollLeft.left = px)}
    />
{/snippet}

{#snippet rightHbars()}
    <CompareHbar
        bind:this={rightHbar}
        side="right"
        widest={measures.widest.right}
        digits={measures.digits.right}
        onScrollLeft={(px: number) => (scrollLeft.right = px)}
    />
{/snippet}

<div
    class="compare-connected"
    style:--spacing-compare-scroll-left-left={scrollLeft.left}
    style:--spacing-compare-scroll-left-right={scrollLeft.right}
>
    <CompareFileHeaders left={result.left} right={result.right} rightDigits={measures.digits.right} />
    <div class="body">
        <CompareScrollbar
            ruler={layout.rulerLeft}
            thumbTop={top.left / Math.max(1, totals.left)}
            thumbSize={viewportRows.left / Math.max(1, totals.left)}
            onSeek={(fraction: number) => {
                seek('left', fraction)
            }}
            current={currentSpan('left')}
            onTick={(tick: { index: number; count: number }) => {
                onTick('left', bucketRows(tick.index, tick.count, totals.left))
            }}
        />
        <CompareScroller
            bind:this={leftScroller}
            totalRows={totals.left}
            ariaLabel={tString('compare.text.view.sideAriaLabel', { side: 'left', fileName: result.left.fileName })}
            row={leftRow}
            overlay={leftOverlay}
            hbars={leftHbars}
            onScroll={(position: ScrollPosition) => {
                handleScroll('left', position)
            }}
            onViewport={(rows: number) => (viewportRows.left = rows)}
            onSideways={(gesture: SidewaysGesture) => {
                leftHbar?.scrollBy(gesture.delta)
            }}
        />
        <div class="strip" bind:clientWidth={stripWidth} bind:clientHeight={stripHeight}>
            <CompareConnector {ribbons} width={stripWidth} height={Math.max(0, stripHeight - COMPARE_HBAR_HEIGHT)} />
        </div>
        <CompareScroller
            bind:this={rightScroller}
            totalRows={totals.right}
            ariaLabel={tString('compare.text.view.sideAriaLabel', { side: 'right', fileName: result.right.fileName })}
            row={rightRow}
            overlay={rightOverlay}
            hbars={rightHbars}
            onScroll={(position: ScrollPosition) => {
                handleScroll('right', position)
            }}
            onViewport={(rows: number) => (viewportRows.right = rows)}
            onSideways={(gesture: SidewaysGesture) => {
                rightHbar?.scrollBy(gesture.delta)
            }}
        />
        <CompareScrollbar
            ruler={layout.rulerRight}
            thumbTop={top.right / Math.max(1, totals.right)}
            thumbSize={viewportRows.right / Math.max(1, totals.right)}
            onSeek={(fraction: number) => {
                seek('right', fraction)
            }}
            current={currentSpan('right')}
            onTick={(tick: { index: number; count: number }) => {
                onTick('right', bucketRows(tick.index, tick.count, totals.right))
            }}
        />
    </div>
</div>

<style>
    .compare-connected {
        display: flex;
        flex: 1;
        flex-direction: column;
        min-height: 0;
        /* No scroll yet: the cells translate by these, and each column's scrollbar writes its own. */
        --spacing-compare-scroll-left-left: 0;
        --spacing-compare-scroll-left-right: 0;
    }

    .body {
        display: flex;
        flex: 1;
        min-height: 0;
    }

    .strip {
        flex-shrink: 0;
        width: var(--spacing-2xl);
        overflow: hidden;
        background: var(--color-bg-primary);
    }

    .compare-row {
        display: flex;
        /* Stays in sync with `compareRowHeight()` in `compare-text.ts` via the `--font-scale` root variable. */
        height: calc(18px * var(--font-scale));
        line-height: calc(18px * var(--font-scale));
    }

    /* Where the other side has a block and this one has none: one line in the block's hue. */
    .insertion {
        position: absolute;
        right: 0;
        left: 0;
        height: 1px;
    }

    .insertion[data-kind='inserted'] {
        background: var(--color-diff-inserted-border);
    }

    .insertion[data-kind='deleted'] {
        background: var(--color-diff-deleted-border);
    }

    .insertion[data-kind='modified'] {
        background: var(--color-diff-modified-border);
    }

    /* The current change, empty on this side: a short accent tick at the divider end of its line. */
    .insertion[data-current]::before {
        position: absolute;
        top: -3px;
        width: 3px;
        height: 7px;
        content: '';
        background: var(--color-accent);
    }

    .insertion[data-current][data-side='left']::before {
        right: 0;
    }

    .insertion[data-current][data-side='right']::before {
        left: 0;
    }
</style>
