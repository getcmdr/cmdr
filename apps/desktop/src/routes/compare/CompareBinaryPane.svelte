<script lang="ts">
    import { compareGetBytes, type CompareOpenResult, type CompareSide } from '#lib/tauri-commands/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { formatByteSize } from '#lib/units'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import Button from '#lib/ui/Button.svelte'
    import ToggleGroup from '#lib/ui/ToggleGroup.svelte'
    import RawByteView from '../viewer/RawByteView.svelte'
    import { bytesPerRawRow, type ByteRange, type RawByteViewAPI, type RawViewMode } from '../viewer/raw-byte-view'

    interface Props {
        result: CompareOpenResult
    }

    const { result }: Props = $props()

    const verdict = $derived(result.bytes)
    const firstDifference = $derived(verdict?.firstDifference ?? null)
    const identical = $derived(
        verdict !== null && verdict.leftSize === verdict.rightSize && verdict.firstDifference === null,
    )
    const sizesDiffer = $derived(verdict !== null && verdict.leftSize !== verdict.rightSize)

    // Both views open on the first difference, so the reason for the verdict is already on screen.
    // svelte-ignore state_referenced_locally
    let offset = $state(result.bytes?.firstDifference ?? 0)
    let mode = $state<RawViewMode>('hex')
    let leftView = $state<RawByteViewAPI>()
    let rightView = $state<RawByteViewAPI>()

    function reader(side: CompareSide): (range: ByteRange) => Promise<number[]> {
        return ({ offset: from, count }) => compareGetBytes(result.sessionId, side, from, count)
    }
    const readLeft = reader('left')
    const readRight = reader('right')

    /** Relays one view's scroll to the other; a programmatic jump doesn't echo back. */
    function followFrom(source: 'left' | 'right', next: number): void {
        offset = next
        ;(source === 'left' ? rightView : leftView)?.scrollToOffset(next)
    }

    function jumpToFirstDifference(): void {
        if (firstDifference === null) return
        offset = firstDifference
        leftView?.scrollToOffset(firstDifference)
        rightView?.scrollToOffset(firstDifference)
    }

    const modeOptions = $derived([
        { value: 'hex', label: tString('compare.binary.mode.hex') },
        { value: 'binary', label: tString('compare.binary.mode.binary') },
    ])

    // `offset` keeps its byte position across a mode switch, since rows hold a different byte count.
    const alignedOffset = $derived(Math.floor(offset / bytesPerRawRow(mode)) * bytesPerRawRow(mode))
</script>

<div class="compare-binary">
    <div class="toolbar" data-tauri-drag-region>
        {#if firstDifference !== null}
            <Button variant="secondary" size="mini" onclick={jumpToFirstDifference}>
                {tString('compare.binary.jumpToFirst')}
            </Button>
        {/if}
        <ToggleGroup
            semantics="toggles"
            value={mode}
            options={modeOptions}
            ariaLabel={tString('compare.binary.mode.ariaLabel')}
            onChange={(next) => {
                mode = next as RawViewMode
            }}
        />
    </div>
    <div class="verdict" role="status">
        {#if identical}
            <span class="verdict-line">{tString('compare.binary.verdict.identical')}</span>
        {:else if verdict}
            {#if sizesDiffer}
                <span class="verdict-line">
                    {tString('compare.binary.verdict.sizesDiffer', {
                        leftSize: formatByteSize(verdict.leftSize),
                        rightSize: formatByteSize(verdict.rightSize),
                    })}
                </span>
            {/if}
            {#if firstDifference !== null}
                <span class="verdict-line">
                    {tString('compare.binary.verdict.firstDifference', {
                        offsetText: formatInteger(firstDifference),
                    })}
                </span>
            {/if}
        {/if}
    </div>


    {#snippet sideName(fileName: string, size: number)}
        <h2
            class="side-name"
            use:tooltip={fileName}
            aria-label={tString('compare.binary.side.ariaLabel', { fileName, size: formatByteSize(size) })}
        >
            {fileName}
        </h2>
    {/snippet}

    <div class="sides">
        <section class="side">
            {@render sideName(result.left.fileName, verdict?.leftSize ?? result.left.totalBytes)}
            {#key mode}
                <RawByteView
                    bind:this={leftView}
                    readBytes={readLeft}
                    peerBytes={readRight}
                    fileName={result.left.fileName}
                    totalBytes={result.left.totalBytes}
                    {mode}
                    initialOffset={alignedOffset}
                    onOffsetChange={(next: number) => {
                        followFrom('left', next)
                    }}
                />
            {/key}
        </section>
        <section class="side">
            {@render sideName(result.right.fileName, verdict?.rightSize ?? result.right.totalBytes)}
            {#key mode}
                <RawByteView
                    bind:this={rightView}
                    readBytes={readRight}
                    peerBytes={readLeft}
                    fileName={result.right.fileName}
                    totalBytes={result.right.totalBytes}
                    {mode}
                    initialOffset={alignedOffset}
                    onOffsetChange={(next: number) => {
                        followFrom('right', next)
                    }}
                />
            {/key}
        </section>
    </div>
</div>

<style>
    .compare-binary {
        display: flex;
        flex-direction: column;
        height: 100%;
        min-height: 0;
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
    }

    .verdict {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-xs) var(--spacing-lg);
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border-subtle);
        font-size: var(--font-size-sm);
    }

    .verdict-line {
        font-variant-numeric: tabular-nums;
    }

    .toolbar {
        display: flex;
        flex-shrink: 0;
        align-items: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xs) var(--spacing-md);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border-strong);
        /* The window's title bar: `+layout.svelte` sets the height under an overlay title bar. */
        min-height: var(--titlebar-height);
    }

    /* The window buttons sit on this bar under an overlay title bar (`open-compare.ts` places them like the
       viewer's), so a 72 px gutter keeps them clear. A pseudo-element, since stylelint forbids raw px in
       `padding`. Elsewhere the OS draws them outside the webview (`app.css` § Window chrome). */
    :global(:root[data-overlay-title-bar]) .toolbar::before {
        content: '';
        display: block;
        width: 72px;
        flex-shrink: 0;
    }

    .sides {
        display: flex;
        flex: 1;
        min-height: 0;
    }

    .side {
        display: flex;
        flex: 1;
        flex-direction: column;
        min-width: 0;
        min-height: 0;
    }

    .side + .side {
        border-left: 1px solid var(--color-border-subtle);
    }

    .side-name {
        margin: 0;
        padding: var(--spacing-xs) var(--spacing-md);
        font-size: var(--font-size-sm);
        font-weight: 600;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        border-bottom: 1px solid var(--color-border-subtle);
    }
</style>
