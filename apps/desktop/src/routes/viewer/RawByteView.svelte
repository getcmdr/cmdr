<script lang="ts">
    import { onMount } from 'svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import {
        bytesPerRawRow,
        clampRawTopRow,
        firstRawRow,
        isRawScrollScaled,
        MAX_RAW_SCROLL_HEIGHT,
        RAW_ROW_HEIGHT,
        rawChunkRows,
        rawKeyTopRow,
        rawRowCount,
        scrollTopForRawRow,
        wheelRowStep,
        type ByteRange,
        type RawChunk,
        type RawViewMode,
    } from './raw-byte-view'
    import { focusQuietly } from './quiet-focus'

    interface Props {
        /** Reads up to 64 KiB of the file's bytes (`count` from `offset`). */
        readBytes: (range: ByteRange) => Promise<number[]>
        /**
         * The other file's reader, when comparing: bytes that differ from it are marked (with
         * more than color). Left out, rows render as plain text with no per-byte cost.
         */
        peerBytes?: (range: ByteRange) => Promise<number[]>
        fileName: string
        totalBytes: number
        mode: RawViewMode
        initialOffset: number
        onOffsetChange: (offset: number) => void
    }

    const { readBytes, peerBytes, fileName, totalBytes, mode, initialOffset, onOffsetChange }: Props = $props()
    let container: HTMLDivElement
    let viewportHeight = $state(600)
    let scrollTop = $state(0)
    /** The first visible row: the view's one position, which the scrollbar follows when scaled. */
    let topRow = $state(0)
    /**
     * The last chunk that arrived. It stays on screen at its own position until the next one
     * lands, so a scroll shows the rows it already has instead of blanking for a round trip.
     */
    let fetched = $state<RawChunk | null>(null)
    let readError = $state(false)
    /** The `scrollTop` this view last wrote, so its own echo event doesn't move `topRow`. */
    let ownScrollTop: number | null = null
    let wheelCarry = 0

    const bytesPerRow = $derived(bytesPerRawRow(mode))
    const totalRows = $derived(rawRowCount(totalBytes, mode))
    const scaled = $derived(isRawScrollScaled(totalRows))
    const viewportRows = $derived(Math.max(1, Math.floor(viewportHeight / RAW_ROW_HEIGHT)))
    const startRow = $derived(Math.max(0, topRow - 16))
    const count = $derived(Math.min(totalRows - startRow, Math.ceil(viewportHeight / RAW_ROW_HEIGHT) + 32))
    const spacerHeight = $derived(Math.min(totalRows * RAW_ROW_HEIGHT, MAX_RAW_SCROLL_HEIGHT))
    // Scaled, the rows ride on the real `scrollTop` with `topRow` pinned to the viewport's top
    // edge; rows above it may sit at a negative offset, clipped by the scroller.
    const rowsTop = $derived.by(() => {
        if (!fetched) return 0
        return scaled
            ? scrollTop + (fetched.startRow - topRow) * RAW_ROW_HEIGHT
            : fetched.startRow * RAW_ROW_HEIGHT
    })
    const rows = $derived(fetched ? rawChunkRows({ chunk: fetched, mode, totalBytes }) : [])

    $effect(() => {
        const offset = startRow * bytesPerRow
        const byteCount = count * bytesPerRow
        let cancelled = false
        readError = false
        if (byteCount > 0) {
            void Promise.all([readBytes({ offset, count: byteCount }), peerBytes ? peerBytes({ offset, count: byteCount }) : undefined])
                .then(([bytes, peer]) => {
                    if (!cancelled) fetched = { startRow, bytes, peer }
                })
                .catch(() => {
                    if (!cancelled) readError = true
                })
        }
        return () => { cancelled = true }
    })

    onMount(() => {
        const resize = new ResizeObserver(() => { viewportHeight = container.clientHeight })
        resize.observe(container)
        viewportHeight = container.clientHeight
        topRow = clampRawTopRow(Math.floor(initialOffset / bytesPerRow), viewportRows, totalRows)
        syncScrollbar()
        focusQuietly(container)
        return () => { resize.disconnect(); }
    })

    /**
     * Puts the row holding `offset` at the top and moves the scrollbar to match. A programmatic
     * jump: it doesn't call `onOffsetChange`, so two views relaying each other can't echo.
     */
    export function scrollToOffset(offset: number): void {
        topRow = clampRawTopRow(Math.floor(offset / bytesPerRow), viewportRows, totalRows)
        syncScrollbar()
    }

    function setTopRow(row: number): void {
        topRow = row
        onOffsetChange(row * bytesPerRow)
    }

    /** Moves the (scaled) thumb to `topRow`, remembering the write so its echo is ignored. */
    function syncScrollbar(): void {
        const target = scrollTopForRawRow(topRow, viewportHeight, totalRows)
        container.scrollTop = target
        ownScrollTop = target
        scrollTop = container.scrollTop
    }

    function handleScroll(): void {
        scrollTop = container.scrollTop
        if (ownScrollTop !== null && Math.abs(scrollTop - ownScrollTop) < 1) {
            ownScrollTop = null
            return
        }
        ownScrollTop = null
        setTopRow(firstRawRow(scrollTop, viewportHeight, totalRows))
    }

    // Scaled, one scrollbar pixel spans many rows, so the wheel and keys step whole rows
    // themselves. Unscaled, the browser's own scrolling is already row-precise and smooth.
    function handleWheel(e: WheelEvent): void {
        if (!scaled || e.deltaY === 0) return
        e.preventDefault()
        const step = wheelRowStep({ deltaY: e.deltaY, deltaMode: e.deltaMode, viewportRows, carry: wheelCarry })
        wheelCarry = step.carry
        if (step.rows === 0) return
        setTopRow(clampRawTopRow(topRow + step.rows, viewportRows, totalRows))
        syncScrollbar()
    }

    function handleKeyDown(e: KeyboardEvent): void {
        if (!scaled || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return
        const next = rawKeyTopRow({ key: e.key, topRow, viewportRows, totalRows })
        if (next === null) return
        e.preventDefault()
        setTopRow(next)
        syncScrollbar()
    }
</script>

<!-- A focusable scroll region that pages with the keyboard: `role="document"` is right, and its keydown is the point. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
    class="raw-byte-view"
    role="document"
    tabindex="0"
    aria-label={tString('viewer.content.ariaLabel', { fileName })}
    bind:this={container}
    onscroll={handleScroll}
    onwheel={handleWheel}
    onkeydown={handleKeyDown}
>
    <div class="raw-spacer" style="height: {spacerHeight}px">
        <div class="raw-rows" style="top: {rowsTop}px">
            {#each rows as row (row.offset)}
                <div class="raw-row">
                    <span class="raw-offset">{row.offset}</span>
                    {#if row.cells}
                        {#if mode === 'hex'}
                            <span class="raw-hex"
                                >{#each row.cells as cell, i (i)}{i > 0 ? ' ' : ''}<span
                                        class="raw-cell"
                                        class:differs={cell.differs}>{cell.hex}</span
                                    >{/each}{' '.repeat(Math.max(0, 16 - row.cells.length) * 3)}</span
                            >
                        {/if}
                        <span class="raw-characters"
                            >{#each row.cells as cell, i (i)}<span class="raw-cell" class:differs={cell.differs}
                                    >{cell.character}</span
                                >{/each}</span
                        >
                    {:else}
                        {#if mode === 'hex'}<span class="raw-hex">{row.hex}</span>{/if}
                        <span class="raw-characters">{row.characters}</span>
                    {/if}
                </div>
            {/each}
        </div>
    </div>
    {#if readError}<div class="raw-error" role="alert">{tString('viewer.error.readFailed')}</div>{/if}
</div>

<style>
    .raw-byte-view {
        flex: 1;
        min-height: 0;
        overflow: auto;
        background: var(--color-bg-primary);
        font-family: var(--font-mono), monospace;
        font-size: var(--font-size-sm); /* allowed-typography: monospace byte dump, measured like .file-content */
        user-select: text;
        -webkit-user-select: text;
        outline: none;
    }

    .raw-byte-view:focus-visible:not([data-quiet-focus]) {
        /* allowed-focus-ring: inset ring; the view fills the window, so the outside offset would be clipped, and quiet focus must suppress it */
        outline: 2px solid var(--color-accent);
        outline-offset: -2px;
    }

    .raw-spacer {
        position: relative;
    }

    .raw-rows {
        position: absolute;
        left: 0;
        width: max-content;
        min-width: 100%;
    }

    .raw-row {
        display: flex;
        gap: var(--spacing-md);
        height: 20px;
        line-height: 20px;
        white-space: pre;
    }

    .raw-offset {
        position: sticky;
        left: 0;
        padding: 0 var(--spacing-sm);
        color: var(--color-text-tertiary);
        background: var(--color-bg-primary);
    }

    .raw-hex,
    .raw-characters {
        white-space: pre;
    }

    /* A differing byte gets the diff's modified tint AND an underline, so it never rests on color alone. */
    .raw-cell.differs {
        background: var(--color-diff-modified-inline-bg);
        color: var(--color-text-primary);
        text-decoration: underline;
        text-decoration-thickness: 2px;
        text-underline-offset: 2px;
    }

    .raw-error {
        position: sticky;
        top: 0;
        padding: var(--spacing-sm);
        color: var(--color-text-primary);
        background: var(--color-bg-secondary);
    }
</style>
