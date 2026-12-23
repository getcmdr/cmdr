<script lang="ts">
    /**
     * One virtualised vertical scroller of fixed-height rows: each side of the connected layout
     * has one, the aligned layout one for both. Its position is `top`, a FRACTIONAL row, which is
     * what the connected layout maps across to keep the other side in step.
     *
     * Virtualised on the viewer's raw-view recipe: a spacer gives the scroll range, a sticky
     * viewport-sized layer holds only the rows on screen (plus a margin) on a `translateY` for the
     * sub-row remainder. Past `MAX_RAW_SCROLL_HEIGHT` one scroll pixel spans many rows, so the
     * view runs `scaled`: `top` is a whole row and the wheel and keys step rows themselves
     * (`../viewer/raw-byte-view.ts` helpers, given this view's row height).
     *
     * Its native vertical scrollbar is hidden: the layout draws `CompareScrollbar` beside it, the
     * change markers and thumb in one. `setTop` is a programmatic move; its scroll event (the echo)
     * is ignored, so `onScroll` says `user: true` only for the person's own scrolling, which is what
     * keeps the two sides of the connected layout from chasing each other.
     */
    import { onMount, untrack, type Snippet } from 'svelte'
    import { dependOn } from '#lib/utils/reactivity.js'
    import { observeResizeDeferred } from '#lib/utils/resize-observer-deferred.js'
    import {
        clampRawTopRow,
        firstRawRow,
        isRawScrollScaled,
        MAX_RAW_SCROLL_HEIGHT,
        rawKeyTopRow,
        scrollTopForRawRow,
        wheelRowStep,
    } from '../viewer/raw-byte-view'
    import { focusQuietly } from '../viewer/quiet-focus'
    import { COMPARE_HBAR_HEIGHT, COMPARE_KEY_SIDEWAYS_PX, COMPARE_RENDER_MARGIN, compareRowHeight } from './compare-text'
    import type { ScrollPosition, SidewaysGesture } from './compare-view-api'

    interface Props {
        totalRows: number
        ariaLabel: string
        /** Draws row `index`; its root carries the row height (`.compare-row`). */
        row: Snippet<[number]>
        /** Decorations over the rows (insertion lines); a row's y is `(row - top) * rowHeight`. */
        overlay?: Snippet<[{ top: number; rowHeight: number }]>
        /** The horizontal scrollbar strip, `COMPARE_HBAR_HEIGHT` tall, under the rows. */
        hbars?: Snippet
        /** Every position change: `user` for the person's own scrolling, `false` for `setTop`. */
        onScroll: (position: ScrollPosition) => void
        /** How many rows fit (fractional), whenever that changes. */
        onViewport: (viewportRows: number) => void
        /**
         * A sideways wheel or trackpad gesture (the layout scrolls the column under the pointer), or ←
         * / → (`clientX: null`: every text column this scroller shows).
         */
        onSideways?: (gesture: SidewaysGesture) => void
    }

    const { totalRows, ariaLabel, row, overlay, hbars, onScroll, onViewport, onSideways }: Props = $props()

    let container: HTMLDivElement
    let viewportHeight = $state(600)
    let scrollTop = $state(0)
    /** The first visible whole row: the position itself when scaled, `floor(top)` otherwise. */
    let topRow = $state(0)
    /** The `scrollTop` this view last wrote, so its own echo event isn't taken for the person's scroll. */
    let ownScrollTop: number | null = null
    let wheelCarry = 0

    const rowHeight = $derived(compareRowHeight())
    const contentHeight = $derived(Math.max(1, viewportHeight - COMPARE_HBAR_HEIGHT))
    const scaled = $derived(isRawScrollScaled(totalRows, rowHeight))
    const viewportRowsExact = $derived(contentHeight / rowHeight)
    const viewportRows = $derived(Math.max(1, Math.floor(viewportRowsExact)))
    const spacerHeight = $derived(Math.min(totalRows * rowHeight, MAX_RAW_SCROLL_HEIGHT) + COMPARE_HBAR_HEIGHT)
    const top = $derived(scaled ? topRow : scrollTop / rowHeight)
    const offsetPx = $derived(scaled ? 0 : Math.max(0, scrollTop - topRow * rowHeight))
    const renderFrom = $derived(Math.max(0, topRow - COMPARE_RENDER_MARGIN))
    const renderTo = $derived(
        Math.min(totalRows, topRow + Math.ceil((contentHeight + offsetPx) / rowHeight) + COMPARE_RENDER_MARGIN),
    )
    const renderedIndices = $derived(Array.from({ length: Math.max(0, renderTo - renderFrom) }, (_, i) => renderFrom + i))
    const rowsOffsetPx = $derived(offsetPx + (topRow - renderFrom) * rowHeight)

    $effect(() => {
        onViewport(viewportRowsExact)
    })

    // A shorter layout or a taller window can leave the position past the end: pull it back.
    $effect(() => {
        if (!scaled) return
        const clamped = clampRawTopRow(topRow, viewportRows, totalRows)
        if (clamped !== topRow) {
            topRow = clamped
            writeScrollTop(scrollTopForRawRow(topRow, contentHeight, totalRows, rowHeight))
            onScroll({ top: topRow, user: false })
        }
    })

    // Unscaled, a shorter spacer makes the browser clamp `scrollTop` itself, and its scroll event
    // would read as the person's. Take the clamp as this view's own move: report it `user: false`
    // and mark it, so its echo is ignored (in the connected layout a clamp must not take the lead).
    $effect(() => {
        if (scaled) return
        dependOn(spacerHeight, viewportHeight)
        untrack(() => {
            const actual = container.scrollTop
            if (Math.abs(actual - scrollTop) < 1) return
            writeScrollTop(actual)
            topRow = Math.floor(scrollTop / rowHeight)
            onScroll({ top, user: false })
        })
    })

    // Deferred: the height re-windows the rows, and doing that mid-round made WebKit log
    // "ResizeObserver loop completed with undelivered notifications".
    onMount(() => {
        viewportHeight = container.clientHeight
        return observeResizeDeferred(container, () => {
            viewportHeight = container.clientHeight
        })
    })

    function writeScrollTop(target: number): void {
        container.scrollTop = target
        ownScrollTop = container.scrollTop
        scrollTop = container.scrollTop
    }

    /** Moves to row `next` (fractional), clamped; reports it as not the person's. Returns where it landed. */
    export function setTop(next: number): number {
        if (scaled) {
            topRow = clampRawTopRow(Math.round(next), viewportRows, totalRows)
            writeScrollTop(scrollTopForRawRow(topRow, contentHeight, totalRows, rowHeight))
        } else {
            writeScrollTop(Math.max(0, next) * rowHeight)
            topRow = Math.floor(scrollTop / rowHeight)
        }
        onScroll({ top, user: false })
        return top
    }

    export function focus(): void {
        focusQuietly(container)
    }

    function handleScroll(): void {
        scrollTop = container.scrollTop
        if (ownScrollTop !== null && Math.abs(scrollTop - ownScrollTop) < 1) {
            ownScrollTop = null
            return
        }
        ownScrollTop = null
        topRow = scaled
            ? firstRawRow(scrollTop, contentHeight, totalRows, rowHeight)
            : Math.floor(scrollTop / rowHeight)
        onScroll({ top, user: true })
    }

    /** A scaled step: the wheel or a key moved whole rows. */
    function stepTo(nextRow: number): void {
        topRow = nextRow
        writeScrollTop(scrollTopForRawRow(topRow, contentHeight, totalRows, rowHeight))
        onScroll({ top: topRow, user: true })
    }

    function handleWheel(e: WheelEvent): void {
        const sideways = e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)
        if (sideways) {
            e.preventDefault()
            onSideways?.({ clientX: e.clientX, delta: e.shiftKey && e.deltaX === 0 ? e.deltaY : e.deltaX })
            return
        }
        if (e.deltaY === 0) return
        e.preventDefault()
        if (!scaled) {
            // Moved here rather than left to the engine: WKWebView can latch a wheel onto a clipping box
            // inside the scroller and drop it. Not marked as this view's write, so its scroll event is
            // the person's (`handleScroll`), as a native wheel scroll would be.
            container.scrollTop += wheelPixels(e)
            return
        }
        const step = wheelRowStep({ deltaY: e.deltaY, deltaMode: e.deltaMode, viewportRows, carry: wheelCarry, rowHeight })
        wheelCarry = step.carry
        if (step.rows !== 0) stepTo(clampRawTopRow(topRow + step.rows, viewportRows, totalRows))
    }

    /** A vertical wheel's distance in pixels, whatever unit it came in. */
    function wheelPixels(e: WheelEvent): number {
        if (e.deltaMode === WheelEvent.DOM_DELTA_LINE) return e.deltaY * rowHeight
        if (e.deltaMode === WheelEvent.DOM_DELTA_PAGE) return e.deltaY * contentHeight
        return e.deltaY
    }

    /** ← and → scroll the text sideways: the horizontal scrollbars are mouse-only, so these are their keyboard path. */
    const SIDEWAYS_KEYS: Partial<Record<string, number>> = { ArrowLeft: -1, ArrowRight: 1 }

    function handleKeyDown(e: KeyboardEvent): void {
        if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return
        const sideways = SIDEWAYS_KEYS[e.key]
        if (sideways !== undefined) {
            e.preventDefault()
            onSideways?.({ clientX: null, delta: sideways * COMPARE_KEY_SIDEWAYS_PX })
            return
        }
        if (!scaled) return
        const next = rawKeyTopRow({ key: e.key, topRow, viewportRows, totalRows })
        if (next === null) return
        e.preventDefault()
        stepTo(next)
    }
</script>

<!-- A focusable scroll region that pages with the keyboard: `role="document"` is right, and its keydown is the point. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
    class="compare-scroller"
    role="document"
    tabindex="0"
    aria-label={ariaLabel}
    data-compare-scroller
    bind:this={container}
    onscroll={handleScroll}
    onwheel={handleWheel}
    onkeydown={handleKeyDown}
>
    <div class="spacer" style:height="{spacerHeight}px">
        <div class="layer" style:height="{viewportHeight}px">
            <div class="rows-clip" style:height="{contentHeight}px">
                <div class="rows" style:transform="translateY(-{rowsOffsetPx}px)">
                    {#each renderedIndices as index (index)}
                        {@render row(index)}
                    {/each}
                </div>
                {#if overlay}
                    <div class="overlay">{@render overlay({ top, rowHeight })}</div>
                {/if}
            </div>
            {#if hbars}
                <div class="hbars" style:height="{COMPARE_HBAR_HEIGHT}px">{@render hbars()}</div>
            {/if}
        </div>
    </div>
</div>

<style>
    .compare-scroller {
        flex: 1;
        min-width: 0;
        min-height: 0;
        overflow-x: hidden;
        overflow-y: auto;
        /* `CompareScrollbar` is this view's scrollbar: the native one would sit beside it, twice over. */
        scrollbar-width: none;
        font-family: var(--font-mono), monospace;
        /* allowed-typography: the diff's text size, which the row height (`compareRowHeight`) is measured against */
        font-size: var(--font-size-sm);
        outline: none;
    }

    .compare-scroller::-webkit-scrollbar {
        display: none;
    }

    .compare-scroller:focus-visible:not([data-quiet-focus]) {
        /* allowed-focus-ring: an inset ring on a full-bleed scroll region, as the viewer's raw view draws; the shared ring would be clipped by the window edges */
        outline: 2px solid var(--color-accent-ring);
        outline-offset: -2px;
    }

    .spacer {
        position: relative;
    }

    /* `clip`, not `hidden`: these only clip, and a `hidden` box with overflow is a scroll container a
       wheel can latch onto (WKWebView) instead of the scroller. */
    .layer {
        position: sticky;
        top: 0;
        display: flex;
        flex-direction: column;
        overflow: clip;
    }

    .rows-clip {
        position: relative;
        flex-shrink: 0;
        overflow: clip;
    }

    .rows {
        will-change: transform;
    }

    .overlay {
        position: absolute;
        inset: 0;
        pointer-events: none;
    }

    .hbars {
        display: flex;
        flex-shrink: 0;
    }
</style>
