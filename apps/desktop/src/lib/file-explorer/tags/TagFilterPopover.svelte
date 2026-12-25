<script lang="ts">
    /**
     * "Filter by tag…": the Finder tags on the folder's files, at the pane's bottom right. A pick
     * filters the pane right away, since nothing is written; Esc or a click outside closes it and
     * keeps the picks, and the next Esc, in the pane, clears them.
     *
     * The picks are the pane's quick filter pattern (`../pane/type-to-jump/pane-tag-filter.svelte.ts`),
     * ❌ never state here. Keys while the field has focus: ↑ ↓ move and wrap, Space picks (with the
     * field empty), Return picks the match and empties the field, or closes with none, Esc closes
     * (the `Popover` primitive's). The rules live in `tag-filter-model.ts`. With no tag in the folder
     * there's no field, and the tag editor's key, which the text names, opens it in the popover's place.
     */
    import { tick, untrack, type Snippet } from 'svelte'
    import Popover from '#lib/ui/Popover.svelte'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { claimMenuCommand } from '#lib/commands/menu-claims.js'
    import { claimKey } from '#lib/shortcuts/claim-key.js'
    import { eventMatchesCommand } from '#lib/shortcuts/index.js'
    import { commandHasShortcut } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import type { PaneTagFilter } from '../pane/type-to-jump/pane-tag-filter.svelte'
    import { filterRows } from './tag-editor-model'
    import type { TagFilterRow } from './tag-filter-model'
    import TagOptionRow from './TagOptionRow.svelte'

    interface Props {
        /** The pane's badge corner. */
        anchor: HTMLElement
        filter: Pick<PaneTagFilter, 'rows' | 'toggle' | 'clearPicks'>
        /** The folder's name, for the header. */
        folderName: string
        onClose: () => void
        /** The tag editor's key, pressed where no file has a tag: it takes the popover's place. */
        onEditTags: () => void
    }

    const { anchor, filter, folderName, onClose, onEditTags }: Props = $props()

    const listboxId = `tag-filter-list-${Math.random().toString(36).slice(2)}`
    /** Between the badge and the popover, like the gap between the two badges. */
    const GAP = 4

    let query = $state('')
    let highlightedAt = $state(0)
    let inputElement: HTMLInputElement | undefined = $state()

    const rows = $derived(filter.rows ?? [])
    const visible = $derived(filterRows(rows, query))
    const highlighted = $derived(Math.min(highlightedAt, visible.length - 1))
    const highlightedRow = $derived<TagFilterRow | undefined>(visible[highlighted])
    const pickCount = $derived(rows.filter((row) => row.isPicked).length)

    // The field comes with the rows, after the popover took focus itself: hand it over then.
    $effect(() => {
        const field = inputElement
        untrack(() => field?.focus())
    })

    const hasNoTags = $derived(filter.rows?.length === 0)

    // Every command waits while a popover is up, so the key the text names is claimed on both roads
    // it can come by, the menu's and the keyboard's (`menu-claims.ts`).
    $effect(() => {
        if (!hasNoTags) return
        const release = claimMenuCommand('tags.edit', () => {
            onEditTags()
            return true
        })
        document.addEventListener('keydown', onEditTagsKey, true)
        return () => {
            release()
            document.removeEventListener('keydown', onEditTagsKey, true)
        }
    })

    function onEditTagsKey(e: KeyboardEvent): void {
        if (!eventMatchesCommand(e, 'tags.edit')) return
        claimKey(e)
        onEditTags()
    }

    function optionId(index: number): string {
        return `${listboxId}-${String(index)}`
    }

    async function move(by: number): Promise<void> {
        if (visible.length === 0) return
        highlightedAt = (highlighted + by + visible.length) % visible.length
        await tick()
        document.getElementById(optionId(highlighted))?.scrollIntoView({ block: 'nearest' })
    }

    function pickMatch(): void {
        const row = highlightedRow
        if (!row) return
        filter.toggle(row)
        query = ''
        highlightedAt = Math.max(
            rows.findIndex((r) => r.key === row.key),
            0,
        )
    }

    function actionFor(key: string): (() => void) | undefined {
        switch (key) {
            case 'ArrowDown':
                return () => void move(1)
            case 'ArrowUp':
                return () => void move(-1)
            case ' ':
                return query === '' ? () => { if (highlightedRow) filter.toggle(highlightedRow) } : undefined
            case 'Enter':
                return query.trim() === '' ? onClose : pickMatch
            default:
                return undefined
        }
    }

    function onKeydown(e: KeyboardEvent): void {
        if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return
        const action = actionFor(e.key)
        if (!action) return
        claimKey(e)
        action()
    }
</script>

{#snippet tagsKeyChip(_children: Snippet)}<ShortcutChip commandId="tags.edit" clickable={false} size="sm" />{/snippet}

<Popover
    {anchor}
    open={true}
    {onClose}
    surface="solid"
    align="end"
    prefer="above"
    gap={GAP}
    ariaLabel={tString('fileExplorer.tagFilter.title')}
>
    <div class="tag-filter type-small" data-testid="tag-filter">
        <div class="header">
            <span class="title">{tString('fileExplorer.tagFilter.title')}</span>
            <span class="subtitle"
                >{pickCount > 1
                    ? tString('fileExplorer.tagFilter.anyOf', { count: pickCount, countText: formatInteger(pickCount) })
                    : folderName}</span
            >
        </div>
        {#if filter.rows === null}
            <p class="note" role="status">{tString('fileExplorer.tagFilter.reading')}</p>
        {:else if hasNoTags}
            <p class="note">
                {#if commandHasShortcut('tags.edit')}
                    <Trans key="fileExplorer.tagFilter.none" snippets={{ key: tagsKeyChip }} />
                {:else}
                    {tString('fileExplorer.tagFilter.noneNoKey')}
                {/if}
            </p>
        {:else}
            <div class="field">
                <TextInput
                    bind:value={query}
                    bind:inputElement
                    size="compact"
                    placeholder={tString('fileExplorer.tagFilter.find')}
                    ariaLabel={tString('fileExplorer.tagFilter.find')}
                    role="combobox"
                    aria-expanded="true"
                    aria-controls={listboxId}
                    aria-activedescendant={highlightedRow ? optionId(highlighted) : undefined}
                    aria-autocomplete="list"
                    autocomplete="off"
                    spellcheck="false"
                    onkeydown={onKeydown}
                    oninput={() => {
                        highlightedAt = 0
                    }}
                />
            </div>
            <div class="rows" role="listbox" id={listboxId} aria-label={tString('fileExplorer.tagFilter.listLabel')}>
                {#each visible as row, index (row.key)}
                    <TagOptionRow
                        id={optionId(index)}
                        name={row.name}
                        color={row.color}
                        checked={row.isPicked ? 'all' : 'none'}
                        highlighted={index === highlighted}
                        note={formatInteger(row.count)}
                        hasTooltip
                        onToggle={() => {
                            highlightedAt = index
                            filter.toggle(row)
                            inputElement?.focus()
                        }}
                        onPoint={() => {
                            highlightedAt = index
                        }}
                    />
                {/each}
            </div>
            {#if visible.length === 0}
                <p class="note" role="status">{tString('fileExplorer.tagFilter.noMatch')}</p>
            {/if}
            <div class="footer type-small-note">
                <span
                    >{query.trim() === ''
                        ? tString('fileExplorer.tagFilter.hintPick')
                        : tString('fileExplorer.tagFilter.hintFind')}</span
                >
                {#if pickCount > 0}
                    <button
                        type="button"
                        class="clear"
                        onclick={() => {
                            filter.clearPicks()
                            inputElement?.focus()
                        }}>{tString('fileExplorer.tagFilter.clear')}</button
                    >
                {/if}
            </div>
        {/if}
    </div>
</Popover>

<style>
    .tag-filter {
        display: flex;
        flex-direction: column;
        width: 320px;
    }

    .header {
        display: flex;
        justify-content: space-between;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md) var(--spacing-xs);
    }

    .title {
        flex: none;
        font-weight: var(--font-weight-semibold);
        color: var(--color-text-primary);
    }

    .subtitle {
        overflow: hidden;
        color: var(--color-text-secondary);
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .field {
        padding: 0 var(--spacing-sm) var(--spacing-xs);
    }

    .rows {
        max-height: 172px;
        overflow-y: auto;
    }

    .footer {
        display: flex;
        justify-content: space-between;
        gap: var(--spacing-md);
        padding: var(--spacing-xs) var(--spacing-md);
        border-top: 1px solid var(--color-border);
    }

    .clear {
        padding: 0;
        border: none;
        background: none;
        color: var(--color-accent-text);
        font: inherit;
        text-decoration: underline;
        cursor: default;
    }

    .note {
        margin: 0;
        padding: var(--spacing-sm) var(--spacing-md);
        color: var(--color-text-secondary);
    }
</style>
