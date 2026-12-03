<script lang="ts">
    /**
     * The filename and encoding over each side's text, on the same columns as the rows below
     * (scrollbar, text and numbers, middle strip, numbers and text, scrollbar), so each name starts
     * exactly where its text does. Each side's name is announced with which side it is.
     */
    import { tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import type { CompareFileInfo } from '#lib/tauri-commands/index.js'
    import { encodingLabel } from './compare-text'

    interface Props {
        left: CompareFileInfo
        right: CompareFileInfo
        /** The right number column's width in digits: the right name starts past it. */
        rightDigits: number
    }

    const { left, right, rightDigits }: Props = $props()
</script>

{#snippet header(side: string, info: CompareFileInfo)}
    <span class="sr-only">{side}</span>
    <span class="file-name" use:tooltip={{ text: info.fileName, overflowOnly: true }}>{info.fileName}</span>
    {#if info.encoding !== null}<span class="encoding">{encodingLabel(info.encoding)}</span>{/if}
{/snippet}

<div class="file-headers">
    <div class="bar-gap"></div>
    <div class="file-header">{@render header(tString('compare.text.side.left'), left)}</div>
    <div class="strip-gap"></div>
    <div class="file-header">
        <span class="inset" style:width="{rightDigits}ch" aria-hidden="true"></span><span
            class="mark-gap"
            aria-hidden="true"
        ></span>{@render header(tString('compare.text.side.right'), right)}
    </div>
    <div class="bar-gap"></div>
</div>

<style>
    .file-headers {
        display: flex;
        flex-shrink: 0;
        border-bottom: 1px solid var(--color-border-subtle);
        background: var(--color-bg-primary);
        font-size: var(--font-size-sm);
    }

    .bar-gap {
        flex-shrink: 0;
        width: calc(10px * var(--font-scale));
    }

    .strip-gap {
        flex-shrink: 0;
        width: var(--spacing-2xl);
    }

    .file-header {
        display: flex;
        flex: 1;
        align-items: baseline;
        min-width: 0;
        padding: var(--spacing-xs) 0;
    }

    .file-header > :global(.file-name) {
        padding-left: var(--spacing-sm);
    }

    /* The right number column, in the cells' own font and size so `ch` measures the same digits. */
    .inset {
        flex-shrink: 0;
        box-sizing: content-box;
        padding: 0 var(--spacing-sm);
        font-family: var(--font-mono), monospace;
    }

    .mark-gap {
        display: none;
    }

    :global(html.differentiate-without-color) .mark-gap {
        display: inline-block;
        flex-shrink: 0;
        width: 2ch;
        font-family: var(--font-mono), monospace;
    }

    .file-name {
        overflow: hidden;
        font-weight: 600;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .encoding {
        flex-shrink: 0;
        margin-left: var(--spacing-xs);
        padding-right: var(--spacing-sm);
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
    }
</style>
