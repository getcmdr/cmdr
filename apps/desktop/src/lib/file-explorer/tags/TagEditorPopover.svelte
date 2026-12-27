<script lang="ts">
    /**
     * The tag editor (⌃T, or "Tags…" under the right-click menu's color circles): a popover at
     * the cursor row listing the selection's tags as tri-state rows (Finder's all-have rule),
     * then every other known tag. Typing filters; Return picks an existing match, ⌘Return (or
     * the explicit row) creates one. Changes stay staged until Return on an empty field, which
     * applies them as one write per file and ONE undoable operation (`edit_tags`).
     *
     * The rules live in `tag-editor-model.ts`; this file is the keyboard, the rows, and the IPC.
     * Keys while the field has focus: ↑ ↓ move, Space toggles (with the field empty), ⌫ removes
     * (with the field empty), Return picks or applies, ⌘Return creates, ⌘R renames, Esc cancels
     * (the `Popover` primitive's).
     */
    import { onMount, tick } from 'svelte'
    import Popover from '#lib/ui/Popover.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { claimKey } from '#lib/shortcuts/claim-key.js'
    import { formatChord, formatKeyCombo } from '#lib/shortcuts/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { editTags, getTagSuggestions, getTagsOnSelection } from '#lib/tauri-commands/index.js'
    import { tagColorVar } from '../selection/tag-dots-utils'
    import type { TagEditReply } from '#lib/ipc/bindings.js'
    import {
        buildRows,
        canCreate,
        cycled,
        editsOf,
        exactRow,
        filterRows,
        itemsReached,
        pendingCounts,
        withNewTag,
        type TagRow,
    } from './tag-editor-model'
    import { tagColorNameKey } from './tag-rename-model'
    import TagOptionRow from './TagOptionRow.svelte'

    const log = getAppLogger('fileExplorer')

    interface Props {
        /** The cursor row (or the list surface when it isn't rendered): where the popover hangs. */
        anchor: HTMLElement
        /** The listing the paths are rows of, so the apply patches the pane right away. */
        listingId: string
        /** What the popover edits: the selection, else the cursor row. */
        paths: string[]
        /** The one item's name when `paths` holds one, for the header. */
        itemName: string | null
        /** Closes the popover, nothing written (Esc, a click outside, or after an apply). */
        onClose: () => void
        /** An apply landed: the reply for the toast and its Undo. */
        onApplied: (reply: TagEditReply) => void
        /** ⌘R on a row: open the rename dialog for that tag. */
        onRename: (tag: { name: string; color: number }) => void
    }

    const { anchor, listingId, paths, itemName, onClose, onApplied, onRename }: Props = $props()

    const listboxId = `tag-editor-list-${Math.random().toString(36).slice(2)}`
    /** The popover's own fixed key for creating a tag (Finder tags are macOS only, so its glyphs). */
    const CREATE_KEY = '⌘↩'
    /** ⌘R, matched by the key it types like every app shortcut (`formatKeyCombo`), never by its position. */
    const RENAME_CHORD = formatChord({ metaKey: true }, 'R')
    const CREATE_CHORD = formatChord({ metaKey: true }, 'Enter')
    /** The eight colors a new tag can take: none, then Finder's order. */
    const NEW_TAG_COLORS = [0, 6, 7, 5, 2, 4, 3, 1] as const

    let rows = $state<TagRow[]>([])
    let itemCount = $state(0)
    let unreadable = $state(0)
    let gone = $state(0)
    let loaded = $state(false)
    /** The selection's read gave up or threw: no rows, nothing to apply, until a retry reads it all. */
    let incomplete = $state(false)
    let query = $state('')
    let highlighted = $state(0)
    let newTagColor = $state(0)
    let applying = $state(false)
    let inputElement: HTMLInputElement | undefined = $state()

    const readable = $derived(Math.max(itemCount - unreadable - gone, 0))
    const visible = $derived(filterRows(rows, query))
    const offersCreate = $derived(canCreate(rows, query))
    const pending = $derived(pendingCounts(rows))
    const hasPending = $derived(pending.adds + pending.removes > 0)
    const highlightedRow = $derived<TagRow | undefined>(visible[highlighted])

    onMount(() => {
        void load()
    })

    async function load(): Promise<void> {
        loaded = false
        incomplete = false
        try {
            const [summary, suggestions] = await Promise.all([getTagsOnSelection(listingId, paths), getTagSuggestions()])
            // A read that gave up answers an empty summary: listing the suggestions as absent would
            // offer the selection's own tags as missing, so the editor waits for a full read.
            incomplete = summary.timedOut
            itemCount = summary.data.itemCount
            unreadable = summary.data.unreadable
            gone = summary.data.gone
            rows = incomplete ? [] : buildRows(summary.data, suggestions)
        } catch (error) {
            log.warn('Tag editor: reading the selection threw: {error}', { error })
            incomplete = true
            rows = []
        }
        loaded = true
    }

    async function retry(): Promise<void> {
        await load()
        inputElement?.focus()
    }

    function setStaged(row: TagRow, staged: TagRow['staged']): void {
        rows = rows.map((r) => (r.key === row.key ? { ...r, staged } : r))
    }

    function move(by: number): void {
        if (visible.length === 0) return
        highlighted = (highlighted + by + visible.length) % visible.length
        void scrollHighlightedIntoView()
    }

    async function scrollHighlightedIntoView(): Promise<void> {
        await tick()
        document.getElementById(optionId(highlighted))?.scrollIntoView({ block: 'nearest' })
    }

    function optionId(index: number): string {
        return `${listboxId}-${String(index)}`
    }

    /** Return with text: the match, on every item; never a new tag. */
    function pick(): void {
        const row = exactRow(rows, query) ?? highlightedRow
        if (!row) return
        setStaged(row, 'all')
        query = ''
        highlighted = Math.max(
            filterRows(rows, '').findIndex((r) => r.key === row.key),
            0,
        )
    }

    function create(): void {
        if (incomplete || !canCreate(rows, query)) return
        rows = withNewTag(rows, query, newTagColor)
        query = ''
        newTagColor = 0
        highlighted = 0
        inputElement?.focus()
    }

    async function apply(): Promise<void> {
        if (applying) return
        if (!hasPending) {
            onClose()
            return
        }
        applying = true
        const edits = editsOf(rows)
        let result: Awaited<ReturnType<typeof editTags>>
        try {
            result = await editTags(listingId, paths, edits)
        } catch (error) {
            // The staged changes stay, so Return can try again.
            log.warn('Tag editor: the apply threw: {error}', { error })
            return
        } finally {
            applying = false
        }
        if (result.status === 'error') {
            // The model only stages writable names, so this is a bug, not a person's typo.
            log.warn('Tag editor: the apply was refused: {refusal}', { refusal: result.error })
            return
        }
        onApplied(result.data.data)
        onClose()
    }

    /** The field's bare keys: arrows move, Space and Backspace stage the highlighted row while the field is empty, Return applies or picks. */
    function plainKeyAction(key: string): (() => void) | undefined {
        const emptyQuery = query === ''
        const actions: Record<string, (() => void) | undefined> = {
            ArrowDown: () => {
                move(1)
            },
            ArrowUp: () => {
                move(-1)
            },
            ' ': emptyQuery ? cycleHighlighted : undefined,
            Backspace: emptyQuery ? removeHighlighted : undefined,
            Enter: confirmEntry,
        }
        return Object.hasOwn(actions, key) ? actions[key] : undefined
    }

    function cycleHighlighted(): void {
        if (highlightedRow) setStaged(highlightedRow, cycled(highlightedRow))
    }

    function removeHighlighted(): void {
        if (highlightedRow) setStaged(highlightedRow, 'none')
    }

    function confirmEntry(): void {
        if (incomplete) return
        if (query.trim() === '') void apply()
        else pick()
    }

    function renameHighlighted(): void {
        if (highlightedRow && !highlightedRow.isNew && !hasPending) onRename(highlightedRow)
    }

    /** The action a press triggers, by its WHOLE combo (⌘↩ creates, ⌘R renames, bare keys drive the list). */
    function keyAction(e: KeyboardEvent): (() => void) | undefined {
        if (!e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) return plainKeyAction(e.key)
        const combo = formatKeyCombo(e)
        if (combo === CREATE_CHORD) return create
        return combo === RENAME_CHORD ? renameHighlighted : undefined
    }

    function onKeydown(e: KeyboardEvent): void {
        const action = keyAction(e)
        if (!action) return
        claimKey(e)
        action()
    }

    function onColorKeydown(e: KeyboardEvent, index: number): void {
        const plain = !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey
        if (!plain) return
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
            claimKey(e)
            const next = (index + (e.key === 'ArrowRight' ? 1 : -1) + NEW_TAG_COLORS.length) % NEW_TAG_COLORS.length
            newTagColor = NEW_TAG_COLORS[next]
            document.getElementById(`${listboxId}-color-${String(next)}`)?.focus()
        } else if (e.key === 'Enter') {
            claimKey(e)
            create()
        }
    }

    function stateText(row: TagRow): string {
        if (row.staged !== row.initial) {
            const reached = formatInteger(itemsReached(row, readable))
            if (row.staged === 'all') return tString('fileExplorer.tagEditor.addTo', { count: itemsReached(row, readable), countText: reached })
            if (row.staged === 'none') return tString('fileExplorer.tagEditor.removeFrom', { count: itemsReached(row, readable), countText: reached })
        }
        if (readable <= 1 || row.count === 0) return ''
        if (row.count >= readable) return tString('fileExplorer.tagEditor.onAll', { count: readable, countText: formatInteger(readable) })
        return tString('fileExplorer.tagEditor.onSome', { countText: formatInteger(row.count), totalText: formatInteger(readable) })
    }

    function colorName(color: number): string {
        return tString(tagColorNameKey(color))
    }

    const subtitle = $derived(
        itemName ?? tString('fileExplorer.tagEditor.selectedCount', { count: paths.length, countText: formatInteger(paths.length) }),
    )
</script>

<Popover {anchor} open={true} {onClose} surface="solid" ariaLabel={tString('fileExplorer.tagEditor.ariaLabel', { subtitle })}>
    <div class="tag-editor type-small" data-testid="tag-editor">
        <div class="header">
            <span class="title">{tString('fileExplorer.tagEditor.title')}</span>
            <span class="subtitle">{subtitle}</span>
        </div>
        <div class="field">
            <TextInput
                bind:value={query}
                bind:inputElement
                size="compact"
                placeholder={tString('fileExplorer.tagEditor.placeholder')}
                ariaLabel={tString('fileExplorer.tagEditor.fieldLabel')}
                role="combobox"
                aria-expanded="true"
                aria-controls={listboxId}
                aria-activedescendant={highlightedRow ? optionId(highlighted) : undefined}
                aria-autocomplete="list"
                autocomplete="off"
                spellcheck="false"
                onkeydown={onKeydown}
                oninput={() => {
                    highlighted = 0
                }}
            />
        </div>
        {#if !loaded}
            <p class="note">{tString('fileExplorer.tagEditor.reading')}</p>
        {:else if incomplete}
            <div class="incomplete" role="status">
                <p class="note">{tString('fileExplorer.tagEditor.stillReading')}</p>
                <Button variant="secondary" onclick={() => void retry()}>{tString('fileExplorer.tagEditor.retry')}</Button>
            </div>
        {:else}
            <!-- The keys live on the field above (a combobox driving this list by aria-activedescendant). -->
            <div class="rows" role="listbox" id={listboxId} aria-label={tString('fileExplorer.tagEditor.listLabel')}>
                {#each visible as row, index (row.key)}
                    <TagOptionRow
                        id={optionId(index)}
                        name={row.name}
                        color={row.color}
                        checked={row.staged}
                        highlighted={index === highlighted}
                        note={stateText(row)}
                        isRemoving={row.staged === 'none' && row.initial !== 'none'}
                        onToggle={() => {
                            highlighted = index
                            setStaged(row, cycled(row))
                            inputElement?.focus()
                        }}
                        onPoint={() => {
                            highlighted = index
                        }}
                    />
                {/each}
                {#if visible.length === 0 && !offersCreate}
                    <p class="note">{tString('fileExplorer.tagEditor.noTags')}</p>
                {/if}
            </div>
            {#if offersCreate}
                <div class="create">
                    <button type="button" class="create-row" onclick={create}>
                        <span class="plus" aria-hidden="true">+</span>
                        <span class="name">{tString('fileExplorer.tagEditor.create', { name: query.trim() })}</span>
                        <span class="count type-small-note">{CREATE_KEY}</span>
                    </button>
                    <div class="colors" role="group" aria-label={tString('fileExplorer.tagEditor.newTagColor')}>
                        {#each NEW_TAG_COLORS as color, index (color)}
                            <button
                                type="button"
                                id={`${listboxId}-color-${String(index)}`}
                                class="swatch"
                                class:colorless={color === 0}
                                class:chosen={color === newTagColor}
                                style:background={tagColorVar(color)}

                                aria-pressed={color === newTagColor}
                                aria-label={colorName(color)}
                                tabindex={color === newTagColor ? 0 : -1}
                                onclick={() => {
                                    newTagColor = color
                                }}
                                onkeydown={(e) => {
                                    onColorKeydown(e, index)
                                }}
                            ></button>
                        {/each}
                    </div>
                </div>
            {/if}
            <div class="footer type-small-note" aria-live="polite">
                {#if hasPending}
                    <span class="pending"
                        >{tString('fileExplorer.tagEditor.pending', {
                            adds: pending.adds,
                            removes: pending.removes,
                            addsText: formatInteger(pending.adds),
                            removesText: formatInteger(pending.removes),
                        })}</span
                    >
                {/if}
                <span>{query.trim() === '' ? tString('fileExplorer.tagEditor.hintApply') : tString('fileExplorer.tagEditor.hintPick', { createKey: CREATE_KEY })}</span>
                {#if unreadable > 0}
                    <span class="warn"
                        >{tString('fileExplorer.tagEditor.unreadable', {
                            count: unreadable,
                            countText: formatInteger(unreadable),
                        })}</span
                    >
                {/if}
                {#if gone > 0}
                    <span class="warn"
                        >{tString('fileExplorer.tags.gone', { count: gone, countText: formatInteger(gone) })}</span
                    >
                {/if}
            </div>
        {/if}
    </div>
</Popover>

<style>
    .tag-editor {
        display: flex;
        flex-direction: column;
        width: 320px;
        max-height: 420px;
    }

    .header {
        display: flex;
        justify-content: space-between;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md) var(--spacing-xs);
    }

    .title {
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
        flex: 1;
        min-height: 0;
        overflow-y: auto;
    }

    .name {
        overflow: hidden;
        color: var(--color-text-primary);
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .swatch.colorless {
        box-shadow: inset 0 0 0 1.5px var(--color-text-tertiary);
    }

    .create {
        border-top: 1px solid var(--color-border);
    }

    .create-row {
        display: grid;
        grid-template-columns: 16px minmax(0, 1fr) auto;
        gap: var(--spacing-sm);
        align-items: center;
        width: 100%;
        padding: var(--spacing-xxs) var(--spacing-md);
        border: 0;
        background: none;
        font: inherit;
        text-align: left;
        cursor: default;
    }

    .create-row:hover,
    .create-row:focus-visible {
        background: var(--color-accent-subtle);
    }

    .plus {
        color: var(--color-accent-text);
        font-weight: var(--font-weight-semibold);
        text-align: center;
    }

    .colors {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-sm);
        padding: var(--spacing-xxs) var(--spacing-md) var(--spacing-sm) var(--spacing-2xl);
    }

    .swatch {
        width: 14px;
        height: 14px;
        padding: 0;
        border: 0;
        border-radius: 50%;
    }

    .swatch.chosen {
        outline: 2px solid var(--color-accent);
        outline-offset: 2px;
    }

    .footer {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-xxs) var(--spacing-md);
        padding: var(--spacing-xs) var(--spacing-md);
        border-top: 1px solid var(--color-border);
    }

    .pending {
        color: var(--color-text-primary);
        font-weight: var(--font-weight-semibold);
    }

    .warn {
        color: var(--color-warning-text);
    }

    .incomplete {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: var(--spacing-xs);
        padding: 0 var(--spacing-md) var(--spacing-sm);
    }

    .incomplete .note {
        padding: var(--spacing-sm) 0 0;
    }

    .note {
        margin: 0;
        padding: var(--spacing-sm) var(--spacing-md);
        color: var(--color-text-secondary);
    }
</style>
