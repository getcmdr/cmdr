<script lang="ts">
    /**
     * One text column's horizontal scrollbar, under that column's text only, clear of its number
     * column: the numbers stay put while the text scrolls. Its offset goes up through `onScrollLeft`,
     * and the layout hands it to the cells as a CSS variable they translate by. Its width follows
     * the widest line seen (`widest`, in columns), which only grows, so the thumb doesn't jitter.
     */
    import type { CompareSide } from '#lib/tauri-commands/index.js'

    interface Props {
        side: CompareSide
        /** The widest line seen in this column, in columns (tabs expanded, wide characters two). */
        widest: number
        /** The number column's width in digits, which the strip keeps clear of. */
        digits: number
        onScrollLeft: (px: number) => void
    }

    const { side, widest, digits, onScrollLeft }: Props = $props()

    let strip: HTMLDivElement

    /** Scrolls sideways by `delta` px (a sideways wheel over this column). */
    export function scrollBy(delta: number): void {
        strip.scrollLeft += delta
    }
</script>

<div class="hbar" data-side={side} style:--spacing-compare-hbar-inset="{digits}ch">
    <div
        class="strip"
        aria-hidden="true"
        bind:this={strip}
        onscroll={() => {
            onScrollLeft(strip.scrollLeft)
        }}
    >
        <div style:width="calc({widest}ch + 4ch)" style:height="1px"></div>
    </div>
</div>

<style>
    .hbar {
        display: flex;
        flex: 1;
        min-width: 0;
        background: var(--color-bg-primary);
    }

    /* Clear of the number column (its digits plus the cell's padding on both sides). */
    .hbar[data-side='left'] .strip {
        /* stylelint-disable-next-line csstools/value-no-unknown-custom-properties -- set per render on `.hbar` above */
        margin-right: calc(var(--spacing-compare-hbar-inset) + 2 * var(--spacing-sm));
    }

    .hbar[data-side='right'] .strip {
        /* stylelint-disable-next-line csstools/value-no-unknown-custom-properties -- set per render on `.hbar` above */
        margin-left: calc(var(--spacing-compare-hbar-inset) + 2 * var(--spacing-sm));
    }

    .strip {
        flex: 1;
        min-width: 0;
        overflow-x: auto;
        overflow-y: hidden;
    }

    /* Always painted and slim, like the file lists' (`app-file-list.css` § Scrollbars). */
    .strip::-webkit-scrollbar {
        height: 8px;
    }

    .strip::-webkit-scrollbar-thumb {
        border: 2px solid transparent;
        border-radius: var(--radius-full);
        background-color: var(--color-border);
        background-clip: padding-box;
    }
</style>
