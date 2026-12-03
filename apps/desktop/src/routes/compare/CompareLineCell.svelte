<script lang="ts">
    /**
     * One side's cell of a display row: its text and, toward the middle of the window, its line
     * number. The left cell lays out mirrored (`row-reverse`) so both number columns meet at the
     * divider and both texts start at their outer edges.
     *
     * Everything shown is a FACT the backend states on the line (`kind`, `lineNumber`, `inline`,
     * `continues`, `eol`, `fold`); nothing is inferred from a row index. A block's rows take its
     * hue's tint (`--color-diff-<kind>-bg`), and the changed characters of a modified line its
     * stronger shade. The meaning never rides on color alone: a screen reader hears the row's kind
     * as a word, and the `−` / `+` / `~` mark shows when the OS asks to differentiate without color
     * (the `differentiate-without-color` class `#lib/display-accessibility` puts on `<html>`).
     *
     * `filler` is the aligned layout's padding: the other side has a row here and this one doesn't.
     *
     * `current` marks a row of the current change (the block the last jump landed on): an accent bar
     * along the cell's edge at the divider, the block's top and bottom edges in its border hue at full
     * strength, and `aria-current` for a screen reader. The bar's shape carries it, not color alone.
     */
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { CompareLine, CompareSegmentKind, CompareSide, LineEnding } from '#lib/tauri-commands/index.js'
    import { segmentLine } from '../viewer/line-segments'
    import { differsOnlyByEol } from './compare-text'
    import type { CurrentRowMark } from './compare-navigation'

    interface Props {
        side: CompareSide
        /** `undefined` while the row hasn't arrived: an empty cell keeps the height honest. */
        line: CompareLine | undefined
        /** Set for an aligned-layout filler: the block this padding belongs to. */
        filler?: CompareSegmentKind | null
        /** The number column's width, in digits. */
        digits: number
        /** Expands fold `foldId`. Only the left cell's fold is a control; the right one mirrors it for the pointer. */
        onExpandFold: (foldId: number) => void
        /** Set on a row of the current change: whether it's the block's first and last row on this axis. */
        current?: CurrentRowMark | null
    }

    const { side, line, filler = null, digits, onExpandFold, current = null }: Props = $props()

    const kind = $derived(filler ?? line?.kind ?? 'equal')

    function markOf(of: CompareSegmentKind): string {
        if (of === 'modified') return '~'
        if (of === 'inserted') return '+'
        return of === 'deleted' ? '−' : ''
    }

    function wordOf(of: CompareSegmentKind): string {
        if (of === 'modified') return tString('compare.text.row.changed')
        if (of === 'inserted') return tString('compare.text.row.added')
        return of === 'deleted' ? tString('compare.text.row.removed') : ''
    }

    function eolLabel(eol: LineEnding | null): string {
        if (eol === 'crLf') return tString('compare.text.row.eol.crLf')
        if (eol === 'lf') return tString('compare.text.row.eol.lf')
        return eol === 'none' ? tString('compare.text.row.eol.none') : ''
    }

    function segmentsOf(of: CompareLine) {
        return segmentLine(
            of.text,
            of.inline.map((range) => ({ column: range.start, length: range.len, active: false })),
            null,
        )
    }
</script>

{#if filler !== null}
    <div
        class="cell filler"
        data-kind={filler}
        data-side={side}
        aria-hidden="true"
        aria-current={current ? 'true' : undefined}
        data-current={current ? '' : undefined}
        data-current-first={current?.first ? '' : undefined}
        data-current-last={current?.last ? '' : undefined}
    ></div>
{:else if line?.fold}
    {@const fold = line.fold}
    <div class="cell fold" data-side={side}>
        <span class="number" style:width="{digits}ch" aria-hidden="true"></span>
        {#if side === 'left'}
            <button
                type="button"
                class="fold-label"
                use:tooltip={tString('compare.text.row.foldTooltip')}
                onclick={() => {
                    onExpandFold(fold.foldId)
                }}>{tString('compare.text.row.fold', { count: fold.hiddenLines })}</button
            >
        {:else}
            <!-- The left fold is the control (keyboard and screen reader); this twin answers the pointer only. -->
            <span
                class="fold-label"
                aria-hidden="true"
                onclick={() => {
                    onExpandFold(fold.foldId)
                }}>{tString('compare.text.row.fold', { count: fold.hiddenLines })}</span
            >
        {/if}
    </div>
{:else}
    <div
        class="cell"
        data-kind={kind}
        data-side={side}
        aria-current={current ? 'true' : undefined}
        data-current={current ? '' : undefined}
        data-current-first={current?.first ? '' : undefined}
        data-current-last={current?.last ? '' : undefined}
    >
        <span class="number" style:width="{digits}ch" aria-hidden="true">{line?.lineNumber ?? ''}</span>
        <span class="mark" aria-hidden="true">{markOf(kind)}</span>
        {#if line}
            <span class="text"
                ><span class="text-inner"
                    >{#if wordOf(kind)}<span class="sr-only">{wordOf(kind)}</span>{/if}{#each segmentsOf(line) as seg, segIdx (segIdx)}{#if seg.highlight}<span
                                class="inline">{seg.text}</span
                            >{:else}{seg.text}{/if}{/each}{#if differsOnlyByEol(line)}<span class="sr-only"
                            >{tString('compare.text.row.eolPrefix')}</span
                        ><span class="eol-tag">{eolLabel(line.eol)}</span>{/if}{#if line.continues}<span
                            class="row-continues"
                            aria-hidden="true"
                            use:tooltip={tString('viewer.row.continuesTooltip')}
                        ></span
                        ><span class="sr-only">{tString('viewer.row.continuesLabel')}</span>{/if}</span
                ></span
            >
        {/if}
    </div>
{/if}

<style>
    .cell {
        display: flex;
        flex: 1;
        min-width: 0;
        height: 100%;
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
    }

    /* Mirrored: the number column sits at the divider, the text starts at the window's edge. */
    .cell[data-side='left'] {
        flex-direction: row-reverse;
    }

    .cell[data-kind='modified'] {
        --color-compare-current-edge: var(--color-diff-modified-border);

        background: var(--color-diff-modified-bg);
        color: var(--color-text-primary);
    }

    .cell[data-kind='inserted'] {
        --color-compare-current-edge: var(--color-diff-inserted-border);

        background: var(--color-diff-inserted-bg);
        color: var(--color-text-primary);
    }

    .cell[data-kind='deleted'] {
        --color-compare-current-edge: var(--color-diff-deleted-border);

        background: var(--color-diff-deleted-bg);
        color: var(--color-text-primary);
    }

    .number {
        flex-shrink: 0;
        box-sizing: content-box;
        padding: 0 var(--spacing-sm);
        color: var(--color-text-tertiary);
        text-align: right;
        user-select: none;
        -webkit-user-select: none;
    }

    .cell[data-side='left'] .number {
        text-align: right;
    }

    .cell[data-side='right'] .number {
        text-align: left;
    }

    .cell[data-kind='modified'] .number {
        background: var(--color-diff-modified-bg);
        color: var(--color-text-secondary);
    }

    .cell[data-kind='inserted'] .number {
        background: var(--color-diff-inserted-bg);
        color: var(--color-text-secondary);
    }

    .cell[data-kind='deleted'] .number {
        background: var(--color-diff-deleted-bg);
        color: var(--color-text-secondary);
    }

    /* The shape cue, only when the OS asks to differentiate without color. */
    .mark {
        display: none;
        flex-shrink: 0;
        width: 2ch;
        color: var(--color-text-secondary);
        text-align: center;
        user-select: none;
        -webkit-user-select: none;
    }

    :global(html.differentiate-without-color) .mark {
        display: inline-block;
    }

    .text {
        flex: 1;
        min-width: 0;
        /* Clips only (the column scrolls through a transform): no scroll container for a wheel to latch onto. */
        overflow: clip;
        padding: 0 var(--spacing-sm);
        user-select: text;
        -webkit-user-select: text;
    }

    .text-inner {
        display: inline-block;
        /* Pairs with `COMPARE_TAB_SIZE` in `compare-text.ts`, which sizes the horizontal scrollbars in columns. */
        tab-size: 4;
        white-space: pre;
    }

    .cell[data-side='left'] .text-inner {
        /* stylelint-disable-next-line csstools/value-no-unknown-custom-properties -- set per render by the layout around the scroller */
        transform: translateX(calc(-1px * var(--spacing-compare-scroll-left-left)));
    }

    .cell[data-side='right'] .text-inner {
        /* stylelint-disable-next-line csstools/value-no-unknown-custom-properties -- set per render by the layout around the scroller */
        transform: translateX(calc(-1px * var(--spacing-compare-scroll-left-right)));
    }

    .inline {
        border-radius: var(--radius-xs);
        background: var(--color-diff-modified-inline-bg);
        color: var(--color-text-primary);
    }

    /* Increase contrast: the inline spans gain an outline, so they don't hang on a tint step alone. */
    :global(html.increase-contrast) .inline {
        outline: 1px solid var(--color-diff-modified-border);
        outline-offset: -1px;
    }

    /* Aligned-layout padding: the block's hue, faint, with a quiet hatch so it never reads as a line. */
    .filler[data-kind='modified'] {
        --color-compare-filler-tint: var(--color-diff-modified-bg);
        --color-compare-filler-line: var(--color-diff-modified-border);
    }

    .filler[data-kind='inserted'] {
        --color-compare-filler-tint: var(--color-diff-inserted-bg);
        --color-compare-filler-line: var(--color-diff-inserted-border);
    }

    .filler[data-kind='deleted'] {
        --color-compare-filler-tint: var(--color-diff-deleted-bg);
        --color-compare-filler-line: var(--color-diff-deleted-border);
    }

    .cell.filler {
        background-color: color-mix(in srgb, var(--color-compare-filler-tint) 30%, var(--color-bg-primary));
        background-image: repeating-linear-gradient(
            -45deg,
            color-mix(in srgb, var(--color-compare-filler-line) 45%, transparent) 0 1px,
            transparent 1px 6px
        );
    }

    .cell.fold {
        align-items: center;
        background: var(--color-bg-secondary);
        color: var(--color-text-secondary);
    }

    /* Centered in its side, so the two halves of a fold read as one band across the window. */
    .fold-label {
        flex: 1;
        min-width: 0;
        padding: 0 var(--spacing-sm);
        text-align: center;
        border: none;
        background: none;
        color: var(--color-text-secondary);
        font: inherit;
        font-family: var(--font-system), sans-serif;
        font-size: var(--font-size-xs);
        cursor: default;
    }

    .fold-label:hover {
        color: var(--color-text-primary);
        text-decoration: underline;
    }

    /* The current change: the block's edges at full strength (`--color-compare-current-edge`, set
       with each kind's tint above), and an accent bar at the divider. */
    .cell[data-current] {
        position: relative;
    }

    .cell[data-current]::after {
        position: absolute;
        inset: 0;
        content: '';
        pointer-events: none;
    }

    .cell[data-current][data-side='left']::after {
        border-right: 3px solid var(--color-accent);
    }

    .cell[data-current][data-side='right']::after {
        border-left: 3px solid var(--color-accent);
    }

    .cell[data-current-first]::after {
        border-top: 1px solid var(--color-compare-current-edge);
    }

    .cell[data-current-last]::after {
        border-bottom: 1px solid var(--color-compare-current-edge);
    }

    .eol-tag {
        margin-left: var(--spacing-xs);
        padding: 0 var(--spacing-xs);
        border-radius: var(--radius-xs);
        background: var(--color-bg-tertiary);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        user-select: none;
        -webkit-user-select: none;
    }

    /* The viewer's continuation convention (`routes/viewer/ViewerRow.svelte`): this break is Cmdr's, not the file's. */
    .row-continues {
        display: inline-block;
        margin-left: var(--spacing-xs);
        padding: 0 var(--spacing-xs);
        border-radius: var(--radius-xs);
        background: var(--color-bg-tertiary);
        color: var(--color-text-primary);
        user-select: none;
        -webkit-user-select: none;
    }

    .row-continues::after {
        content: '⏎';
    }
</style>
