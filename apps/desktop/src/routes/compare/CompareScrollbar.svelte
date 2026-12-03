<script lang="ts">
    /**
     * A view's vertical scrollbar, with the change markers on its track: one thin tick per ruler
     * bucket that holds a change (`layout.rulerLeft` / `rulerRight` / `rulerAligned`, at most 512), in the block's
     * hue, and the thumb over them. Drag the thumb to scroll; press the track to jump there (a
     * marker, or anywhere), and keep dragging from it.
     *
     * The current change (the block the last jump landed on) gets an accent marker over its ticks.
     * A press on a tick also makes that tick's change the current one (`onTick`).
     *
     * A pointer aid only, so `aria-hidden`: the keyboard scrolls the focused view, and the next /
     * previous change commands reach every change and announce where they land.
     */
    import type { CompareSegmentKind } from '#lib/tauri-commands/index.js'
    import { rulerTicks, tickAt } from './compare-text'

    interface Props {
        ruler: readonly (CompareSegmentKind | null)[]
        /** The thumb's top and height as fractions of the track (what's on screen of the whole). */
        thumbTop: number
        thumbSize: number
        /** Asks to move the thumb's top to `fraction` of the track. */
        onSeek: (fraction: number) => void
        /** The current change's span on the track (fractions), or `null` with none. */
        current?: { top: number; height: number } | null
        /** A press landed on tick `index` of `count` ruler buckets. */
        onTick?: (tick: { index: number; count: number }) => void
    }

    const { ruler, thumbTop, thumbSize, onSeek, current = null, onTick }: Props = $props()

    /** How far past a thin tick's edges a press still counts as on it, in px. */
    const TICK_SLACK_PX = 3

    let track: HTMLDivElement
    /** The drag in progress: where the pointer and the thumb started. */
    let drag: { pointerY: number; thumbTop: number } | null = null

    const ticks = $derived(rulerTicks(ruler))

    function fractionAt(clientY: number): number {
        const bounds = track.getBoundingClientRect()
        return bounds.height === 0 ? 0 : (clientY - bounds.top) / bounds.height
    }

    function handlePointerDown(e: PointerEvent): void {
        if (e.button !== 0) return
        e.preventDefault()
        let startTop = thumbTop
        const at = fractionAt(e.clientY)
        if (at < thumbTop || at > thumbTop + thumbSize) {
            // On the track: center the thumb on the press, then drag from there.
            startTop = Math.max(0, at - thumbSize / 2)
            onSeek(startTop)
        }
        drag = { pointerY: e.clientY, thumbTop: startTop }
        track.setPointerCapture(e.pointerId)
        const height = track.getBoundingClientRect().height
        const tick = height > 0 ? tickAt(ticks, at, TICK_SLACK_PX / height) : undefined
        if (tick) onTick?.({ index: tick.index, count: ruler.length })
    }

    function handlePointerMove(e: PointerEvent): void {
        if (!drag) return
        const bounds = track.getBoundingClientRect()
        if (bounds.height === 0) return
        onSeek(drag.thumbTop + (e.clientY - drag.pointerY) / bounds.height)
    }

    function endDrag(e: PointerEvent): void {
        if (!drag) return
        drag = null
        if (track.hasPointerCapture(e.pointerId)) track.releasePointerCapture(e.pointerId)
    }
</script>

<div
    class="compare-scrollbar"
    aria-hidden="true"
    data-compare-scrollbar
    bind:this={track}
    onpointerdown={handlePointerDown}
    onpointermove={handlePointerMove}
    onpointerup={endDrag}
    onpointercancel={endDrag}
>
    {#each ticks as tick (tick.index)}
        <div class="tick" data-kind={tick.kind} style:top="{tick.top * 100}%" style:height="{tick.height * 100}%"></div>
    {/each}
    {#if current}
        <div
            class="tick-current"
            style:top="{current.top * 100}%"
            style:height="{Math.max(0, Math.min(1, current.height)) * 100}%"
        ></div>
    {/if}
    <div class="thumb" style:top="{thumbTop * 100}%" style:height="{Math.max(0, Math.min(1, thumbSize)) * 100}%"></div>
</div>

<style>
    .compare-scrollbar {
        position: relative;
        flex-shrink: 0;
        width: calc(10px * var(--font-scale));
        background: var(--color-bg-primary);
        touch-action: none;
    }

    .tick {
        position: absolute;
        right: 2px;
        left: 2px;
        /* A change is at least a couple of pixels tall however many buckets share the track. */
        min-height: 2px;
        border-radius: 1px;
    }

    .tick[data-kind='modified'] {
        background: var(--color-diff-modified-border);
    }

    .tick[data-kind='inserted'] {
        background: var(--color-diff-inserted-border);
    }

    .tick[data-kind='deleted'] {
        background: var(--color-diff-deleted-border);
    }

    /* The current change: an accent marker the full width of the track, over its ticks. */
    .tick-current {
        position: absolute;
        right: 0;
        left: 0;
        min-height: 4px;
        border-radius: 1px;
        background: var(--color-accent);
    }

    .thumb {
        position: absolute;
        right: 1px;
        left: 1px;
        min-height: 16px;
        border-radius: var(--radius-full);
        background: color-mix(in srgb, var(--color-text-primary), transparent 80%);
    }

    .compare-scrollbar:hover .thumb {
        background: color-mix(in srgb, var(--color-text-primary), transparent 70%);
    }
</style>
