<script lang="ts">
    /**
     * The connected layout's middle strip: one SVG of ribbons (`compare-ribbons.ts`) from each
     * change block's rows on the left to its rows on the right, redrawn as either side scrolls.
     * Decoration: the rows' tints, the side's insertion lines, and the screen-reader words carry
     * the same facts, so it's `aria-hidden`.
     */
    import type { Ribbon } from './compare-ribbons'

    interface Props {
        ribbons: readonly Ribbon[]
        width: number
        height: number
    }

    const { ribbons, width, height }: Props = $props()
</script>

<svg
    class="compare-connector"
    aria-hidden="true"
    {width}
    {height}
    viewBox="0 0 {width} {height}"
    data-compare-connector
>
    {#each ribbons as ribbon (ribbon.change)}
        <path class="fill" data-kind={ribbon.kind} d={ribbon.fill} />
        <path class="edges" data-kind={ribbon.kind} data-current={ribbon.current ? '' : undefined} d={ribbon.edges} />
    {/each}
</svg>

<style>
    .compare-connector {
        display: block;
        overflow: hidden;
    }

    .fill {
        stroke: none;
    }

    .edges {
        fill: none;
        stroke-width: 1;
    }

    .fill[data-kind='modified'] {
        fill: var(--color-diff-modified-bg);
    }

    .fill[data-kind='inserted'] {
        fill: var(--color-diff-inserted-bg);
    }

    .fill[data-kind='deleted'] {
        fill: var(--color-diff-deleted-bg);
    }

    .edges[data-kind='modified'] {
        stroke: var(--color-diff-modified-border);
    }

    .edges[data-kind='inserted'] {
        stroke: var(--color-diff-inserted-border);
    }

    .edges[data-kind='deleted'] {
        stroke: var(--color-diff-deleted-border);
    }

    /* The current change's ribbon: edged in the accent, a touch heavier. */
    .edges[data-current] {
        stroke: var(--color-accent);
        stroke-width: 1.5;
    }
</style>
