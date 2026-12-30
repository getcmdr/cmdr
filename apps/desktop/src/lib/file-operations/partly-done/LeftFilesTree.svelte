<script lang="ts">
    /**
     * The files a copy or move left behind, by reason, then folder: an ARIA tree with one tab stop.
     * Every reason shows its whole count and what to do about it. With many files the folders start
     * shut and the list scrolls, so thousands of files take no more room than a dozen.
     */
    import Icon from '#lib/ui/Icon.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { withoutEscapes } from '#lib/path/escape.js'
    import { namedPlaces, placeOf } from '#lib/go-to-path/place-names.js'
    import { pathRelativeTo, shownPath } from '#lib/path/grammar.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { groupLeftFiles, startsShut, visibleRows, type LeftFiles, type LeftRow } from './left-files'
    import { reasonHint, reasonLabel, reasonLogHint } from './partly-done-wording'
    import { untrack } from 'svelte'
    import { SvelteSet } from 'svelte/reactivity'

    interface Props {
        left: LeftFiles
        /** In the operation log, whose hints can't send anybody to a Retry. */
        inLog?: boolean
    }

    const { left, inLog = false }: Props = $props()

    const domId = $props.id()
    /** A server's or phone's name, for its top folder. */
    function topName(folder: string): string | null {
        const place = placeOf(folder, namedPlaces([folder]))
        return place !== null && pathRelativeTo(folder, place.root) === '' ? place.name : null
    }
    const groups = $derived(groupLeftFiles(left, topName))
    /** What's shut now: by hand over how it started. */
    const shut = new SvelteSet<string>(untrack(() => startsShut(groupLeftFiles(left))))
    const rows = $derived(visibleRows(groups, shut))
    let cursor = $state(0)
    const at = $derived(Math.min(cursor, Math.max(0, rows.length - 1)))
    let treeEl: HTMLDivElement | undefined = $state()

    const rowId = (index: number): string => `${domId}-${String(index)}`
    const fileCount = (count: number): string =>
        tString('queue.row.fileCount', { countText: formatInteger(count), count })

    function labelOf(row: LeftRow): string {
        const { node } = row
        if (node.kind === 'reason') return reasonLabel(node.reason)
        if (node.kind === 'more') {
            return tString('fileOperations.partlyDone.moreFiles', { countText: formatInteger(node.files), count: node.files })
        }
        return withoutEscapes(shownPath(node.label))
    }

    function countOf(row: LeftRow): string | null {
        const { node } = row
        if (node.kind === 'more' || node.kind === 'file' || node.files === null) return null
        return fileCount(node.files)
    }

    function toggle(index: number, open?: boolean): void {
        const row = rows[index]
        if (row.open === null || row.open === open) return
        if (row.open) shut.add(row.node.id)
        else shut.delete(row.node.id)
    }

    function moveTo(index: number): void {
        cursor = Math.max(0, Math.min(rows.length - 1, index))
        treeEl?.querySelector(`#${CSS.escape(rowId(cursor))}`)?.scrollIntoView({ block: 'nearest' })
    }

    function goIn(row: LeftRow): void {
        if (row.open === true) moveTo(at + 1)
        else toggle(at, true)
    }

    function goOut(row: LeftRow): void {
        if (row.open === true) toggle(at, false)
        else if (row.parent !== null) moveTo(row.parent)
    }

    /** The tree's own keys; the rest is the dialog's. */
    const KEYS: Partial<Record<string, (row: LeftRow) => void>> = {
        ArrowDown: () => { moveTo(at + 1); },
        ArrowUp: () => { moveTo(at - 1); },
        Home: () => { moveTo(0); },
        End: () => { moveTo(rows.length - 1); },
        ArrowRight: goIn,
        ArrowLeft: goOut,
        ' ': () => { toggle(at); },
    }

    function handles(event: KeyboardEvent): boolean {
        if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || rows.length === 0) return false
        const act = KEYS[event.key]
        act?.(rows[at])
        return act !== undefined
    }

    function handleKeydown(event: KeyboardEvent): void {
        if (!handles(event)) return
        event.preventDefault()
        event.stopPropagation()
    }

    function handleClick(event: MouseEvent): void {
        const rowEl = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-index]') : null
        if (rowEl === null) return
        const index = Number(rowEl.dataset.index)
        cursor = index
        const isReason = rows[index].node.kind === 'reason'
        if (isReason || (event.target as Element).closest('[data-chevron]') !== null) toggle(index)
    }
</script>

<!-- The keys are the tree's own (`handleKeydown`), so a click needs no second handler. -->
<div
    bind:this={treeEl}
    class="left-files type-small"
    role="tree"
    tabindex="0"
    aria-label={tString('fileOperations.partlyDone.treeLabel')}
    aria-activedescendant={rows.length > 0 ? rowId(at) : undefined}
    onkeydown={handleKeydown}
    onclick={handleClick}
>
    {#each rows as row, index (row.node.id)}
        {@const { node } = row}
        {@const count = countOf(row)}
        <div
            id={rowId(index)}
            class="left-row"
            class:is-reason={node.kind === 'reason'}
            class:is-under-cursor={index === at}
            role="treeitem"
            aria-level={row.depth + 1}
            aria-expanded={row.open ?? undefined}
            aria-selected={false}
            aria-describedby={node.kind === 'reason' && row.open !== false ? `${rowId(index)}-hint` : undefined}
            data-index={index}
            style:padding-inline-start="calc(var(--spacing-xs) + {row.depth} * var(--spacing-lg))"
        >
            <span class="chevron" class:open={row.open} aria-hidden="true" data-chevron={row.open === null ? undefined : ''}>
                {#if row.open !== null}<Icon name="chevron-right" size={12} />{/if}
            </span>
            {#if node.kind !== 'reason' && node.kind !== 'more'}
                <span class="kind-icon" aria-hidden="true">
                    <Icon name={node.kind === 'file' ? 'file' : row.open ? 'folder-open' : 'folder'} size={14} />
                </span>
            {/if}
            {#if node.kind === 'reason' || node.kind === 'more'}
                <span class="label">{labelOf(row)}</span>
            {:else}
                <span
                    class="label"
                    use:useShortenMiddle={{ text: labelOf(row), preferBreakAt: '/', tooltip: withoutEscapes(shownPath(node.path)) }}
                ></span>
            {/if}
            {#if count !== null}<span class="count">{count}</span>{/if}
        </div>
        {#if node.kind === 'reason' && row.open !== false}
            <p class="hint" id="{rowId(index)}-hint">{inLog ? reasonLogHint(node.reason) : reasonHint(node.reason)}</p>
        {/if}
    {/each}
</div>

<style>
    /* About a dozen rows; past that it scrolls. */
    .left-files {
        box-sizing: border-box;
        flex: 0 1 auto;
        max-height: 300px;
        min-height: 0;
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: var(--spacing-xxs);
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
        background: var(--color-bg-primary);
    }

    .left-files:focus-visible {
        outline: none; /* allowed-focus-ring: the cursor row is the focus indicator */
    }

    .left-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        min-height: calc(var(--font-size-sm) * var(--font-line-height-normal) + 2 * var(--spacing-xs));
        padding-inline-end: var(--spacing-sm);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        user-select: none;
    }

    .is-reason {
        color: var(--color-text-primary);
    }

    .is-reason .label {
        font-weight: var(--font-weight-semibold);
    }

    /* The file list's cursor, as in the live tree (`transfer-tree/TransferTreeRow.svelte`). */
    .is-under-cursor {
        background: var(--color-cursor-inactive);
        box-shadow: inset 0 0 0 1px var(--color-cursor-outline);
        color: var(--color-text-primary);
    }

    .left-files:focus .is-under-cursor {
        background: var(--color-cursor-active);
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- a theme's cursor text, unset in the house look (`src/app-file-list.css`) */
        color: var(--color-cursor-fg, var(--color-text-primary));
    }

    .chevron,
    .kind-icon {
        display: inline-flex;
        flex: 0 0 auto;
        align-items: center;
        justify-content: center;
        color: var(--color-text-tertiary);
    }

    .chevron {
        width: 12px;
    }

    @media (prefers-reduced-motion: no-preference) {
        .chevron :global(svg) {
            transition: transform 0.12s ease-out;
        }
    }

    .chevron.open :global(svg) {
        transform: rotate(90deg);
    }

    .label {
        flex: 1 1 auto;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .count {
        flex: 0 0 auto;
        color: var(--color-text-tertiary);
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
    }

    .is-under-cursor :is(.chevron, .kind-icon, .count) {
        color: var(--color-text-primary);
    }

    .left-files:focus .is-under-cursor :is(.chevron, .kind-icon, .count) {
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- as above */
        color: var(--color-cursor-fg, var(--color-text-primary));
    }

    .hint {
        margin: 0;
        padding-block-end: var(--spacing-xs);
        padding-inline: 0 var(--spacing-sm);
        margin-inline-start: calc(12px + 2 * var(--spacing-xs));
        color: var(--color-text-secondary);
    }
</style>
