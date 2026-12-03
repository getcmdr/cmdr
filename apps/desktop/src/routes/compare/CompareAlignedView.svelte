<script lang="ts">
    /**
     * The aligned layout (VS Code's side-by-side diff): ONE scroller over aligned rows, each row
     * facing its partner across the middle, with the shorter side of each block padded with quiet
     * filler rows (`compare-aligned.ts`). Same cells, tints, numbers, folds, and keys as the
     * connected layout, so switching feels like the same tool; the middle strip carries the block's
     * tint across instead of a ribbon, since the rows already face each other.
     */
    import { onMount } from 'svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type {
        CompareAxis,
        CompareChangeTarget,
        CompareLayout,
        CompareOpenResult,
    } from '#lib/tauri-commands/index.js'
    import CompareFileHeaders from './CompareFileHeaders.svelte'
    import CompareHbar from './CompareHbar.svelte'
    import CompareLineCell from './CompareLineCell.svelte'
    import CompareScrollbar from './CompareScrollbar.svelte'
    import CompareScroller from './CompareScroller.svelte'
    import { alignedRowAt, sideWindowFor } from './compare-aligned'
    import type { CompareData, RowWindow } from './compare-data.svelte'
    import { useLineMeasures } from './compare-line-measures.svelte'
    import { canMap, mapRow } from './compare-sync'
    import { bucketRows, currentRowMark, rangeInView } from './compare-navigation'
    import {
        changeLead,
        type CompareHbarApi,
        type CompareScrollerApi,
        type ScrollPosition,
        type SidewaysGesture,
    } from './compare-view-api'

    interface Props {
        result: CompareOpenResult
        layout: CompareLayout
        data: CompareData
        /** The left row to open at (fractional): where the other layout was reading. */
        startRow: number
        onExpandFold: (foldId: number) => void
        /** The person scrolled (not a jump); the pane asks `changeInView` whether the current change still shows. */
        onUserScroll: () => void
        /** The current change's number (the block the last jump landed on), marked across both sides. */
        currentChange: number | null
        /** A scrollbar tick was pressed: the change in `rows` of `axis` becomes the current one. */
        onTick: (axis: CompareAxis, rows: { from: number; to: number }) => void
    }

    const { result, layout, data, startRow, onExpandFold, onUserScroll, currentChange, onTick }: Props = $props()

    let scroller = $state<CompareScrollerApi>()
    let leftHbar = $state<CompareHbarApi>()
    let rightHbar = $state<CompareHbarApi>()
    let body = $state<HTMLDivElement>()
    let top = $state(0)
    let viewportRows = $state(1)
    const scrollLeft = $state({ left: 0, right: 0 })

    const total = $derived(layout.alignedRows)
    const segments = $derived(data.segments.segments)
    const alignedWindow = $derived({ from: Math.floor(top), to: Math.ceil(top + viewportRows) })
    const sideWindows = $derived.by((): { left: RowWindow; right: RowWindow } | null => {
        const { from, to } = alignedWindow
        if (!canMap(segments, 'aligned', from, total) || !canMap(segments, 'aligned', Math.max(from, to - 1), total)) {
            return null
        }
        return {
            left: sideWindowFor({ segments, side: 'left', alignedFrom: from, alignedTo: to }),
            right: sideWindowFor({ segments, side: 'right', alignedFrom: from, alignedTo: to }),
        }
    })
    /** The current change's whole block (its pair and gap segments merged), while it's cached. */
    const currentBlock = $derived(
        currentChange === null ? undefined : data.segments.blocks.find((b) => b.change === currentChange),
    )
    const currentSpan = $derived(
        currentBlock
            ? {
                  top: currentBlock.aligned.start / Math.max(1, total),
                  height: (currentBlock.aligned.end - currentBlock.aligned.start) / Math.max(1, total),
              }
            : null,
    )
    const measures = useLineMeasures({
        getLayout: () => layout,
        getWindow: (side) => sideWindows?.[side] ?? { from: 0, to: 0 },
        getLine: (side, row) => data.lines(side).getRow(row),
    })

    $effect(() => {
        data.segments.want('aligned', Math.floor(top - viewportRows), Math.ceil(top + 2 * viewportRows), total)
        if (sideWindows) data.setWindows(sideWindows)
    })

    onMount(() => {
        if (startRow > 0) showReadingRow(startRow)
    })

    function handleScroll(position: ScrollPosition): void {
        top = position.top
        if (position.user) onUserScroll()
    }

    function seek(fraction: number): void {
        scroller?.setTop(fraction * total)
        onUserScroll()
    }

    function scrollSideways(gesture: SidewaysGesture): void {
        const bounds = body?.getBoundingClientRect()
        const onLeft = bounds ? gesture.clientX < bounds.left + bounds.width / 2 : true
        ;(onLeft ? leftHbar : rightHbar)?.scrollBy(gesture.delta)
    }

    export function navAxis(): 'aligned' {
        return 'aligned'
    }

    export function topRow(): number {
        return Math.floor(top)
    }

    export function scrollToChange(target: CompareChangeTarget): void {
        scroller?.setTop(Math.max(0, target.alignedRow - changeLead(viewportRows)))
    }

    export function readingRow(): number {
        if (canMap(segments, 'aligned', top, total)) return mapRow({ segments, from: 'aligned', to: 'left', row: top })
        return total > 0 ? (top / total) * layout.leftRows : 0
    }

    export function showReadingRow(row: number): void {
        void data.segments.ensure('left', Math.floor(row), Math.floor(row) + 1, layout.leftRows).then(() => {
            scroller?.setTop(mapRow({ segments: data.segments.segments, from: 'left', to: 'aligned', row }))
        })
    }

    export function focus(): void {
        scroller?.focus()
    }

    /** Whether change `change`'s block shows (not cached counts as not). */
    export function changeInView(change: number): boolean {
        const block = data.segments.blocks.find((b) => b.change === change)
        return block !== undefined && rangeInView(block.aligned, top, viewportRows)
    }

    function pickTick(tick: { index: number; count: number }): void {
        onTick('aligned', bucketRows(tick.index, tick.count, total))
    }
</script>

{#snippet alignedRow(index: number)}
    {@const at = alignedRowAt(segments, index)}
    {@const current = currentBlock ? currentRowMark(currentBlock.aligned, index) : null}
    <div class="compare-row" data-row={index}>
        {#if at === null}
            <CompareLineCell side="left" line={undefined} digits={measures.digits.left} {onExpandFold} />
            <div class="strip-cell"></div>
            <CompareLineCell side="right" line={undefined} digits={measures.digits.right} {onExpandFold} />
        {:else}
            <CompareLineCell
                side="left"
                line={at.left === null ? undefined : data.left.getRow(at.left)}
                filler={at.left === null ? at.kind : null}
                digits={measures.digits.left}
                {onExpandFold}
                {current}
            />
            <div class="strip-cell" data-kind={at.kind}></div>
            <CompareLineCell
                side="right"
                line={at.right === null ? undefined : data.right.getRow(at.right)}
                filler={at.right === null ? at.kind : null}
                digits={measures.digits.right}
                {onExpandFold}
                {current}
            />
        {/if}
    </div>
{/snippet}

{#snippet hbars()}
    <CompareHbar
        bind:this={leftHbar}
        side="left"
        widest={measures.widest.left}
        digits={measures.digits.left}
        onScrollLeft={(px: number) => (scrollLeft.left = px)}
    />
    <div class="strip-gap"></div>
    <CompareHbar
        bind:this={rightHbar}
        side="right"
        widest={measures.widest.right}
        digits={measures.digits.right}
        onScrollLeft={(px: number) => (scrollLeft.right = px)}
    />
{/snippet}

<div
    class="compare-aligned"
    style:--spacing-compare-scroll-left-left={scrollLeft.left}
    style:--spacing-compare-scroll-left-right={scrollLeft.right}
>
    <CompareFileHeaders left={result.left} right={result.right} rightDigits={measures.digits.right} />
    <div class="body" bind:this={body}>
        <!-- Both scrollbars drive the one scroller, so both carry the aligned rows' ruler: each tick sits at its block. -->
        <CompareScrollbar
            ruler={layout.rulerAligned}
            thumbTop={top / Math.max(1, total)}
            thumbSize={viewportRows / Math.max(1, total)}
            onSeek={seek}
            current={currentSpan}
            onTick={pickTick}
        />
        <CompareScroller
            bind:this={scroller}
            totalRows={total}
            ariaLabel={tString('compare.text.view.ariaLabel', {
                leftName: result.left.fileName,
                rightName: result.right.fileName,
            })}
            row={alignedRow}
            {hbars}
            onScroll={handleScroll}
            onViewport={(rows: number) => (viewportRows = rows)}
            onSideways={scrollSideways}
        />
        <CompareScrollbar
            ruler={layout.rulerAligned}
            thumbTop={top / Math.max(1, total)}
            thumbSize={viewportRows / Math.max(1, total)}
            onSeek={seek}
            current={currentSpan}
            onTick={pickTick}
        />
    </div>
</div>

<style>
    .compare-aligned {
        display: flex;
        flex: 1;
        flex-direction: column;
        min-height: 0;

        --spacing-compare-scroll-left-left: 0;
        --spacing-compare-scroll-left-right: 0;
    }

    .body {
        display: flex;
        flex: 1;
        min-height: 0;
    }

    .compare-row {
        display: flex;
        /* Stays in sync with `compareRowHeight()` in `compare-text.ts` via the `--font-scale` root variable. */
        height: calc(18px * var(--font-scale));
        line-height: calc(18px * var(--font-scale));
    }

    .strip-cell,
    .strip-gap {
        flex-shrink: 0;
        width: var(--spacing-2xl);
        background: var(--color-bg-primary);
    }

    .strip-cell[data-kind='modified'] {
        background: var(--color-diff-modified-bg);
    }

    .strip-cell[data-kind='inserted'] {
        background: var(--color-diff-inserted-bg);
    }

    .strip-cell[data-kind='deleted'] {
        background: var(--color-diff-deleted-bg);
    }

    .strip-cell[data-kind='fold'] {
        background: var(--color-bg-secondary);
    }
</style>
