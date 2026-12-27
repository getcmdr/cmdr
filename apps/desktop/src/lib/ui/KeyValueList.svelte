<script lang="ts">
    import { untrack } from 'svelte'
    import Button from './Button.svelte'
    import Icon from './Icon.svelte'
    import TextInput from './TextInput.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import type { KeyValueRow } from './key-value-list-types'

    /**
     * An editable list of name + value pairs: HTTP headers, environment variables, tags. Each row is
     * two `TextInput`s and a remove button; an add button sits under the list.
     *
     * Controlled and presentational: the caller owns the rows and their validation, gets each edit
     * back through `onchange` as the whole new list, and puts a row's problem on its `error`. With
     * `secretValues`, values are password fields with a per-row reveal toggle, for credentials.
     *
     * All copy comes in as props, already translated, so the primitive owns no strings.
     */
    interface Props {
        rows: KeyValueRow[]
        onchange: (rows: KeyValueRow[]) => void
        /** Mints the id of a row the add button creates. */
        newRowId: () => string
        /** Accessible names for the two fields, and the add button's label. */
        nameLabel: string
        valueLabel: string
        addLabel: string
        /** The remove button's accessible name, for the row named `name` (may be empty). */
        removeLabel: (name: string) => string
        /** The reveal toggle's accessible names, needed with `secretValues`. */
        showValueLabel?: string
        hideValueLabel?: string
        namePlaceholder?: string
        valuePlaceholder?: string
        /** Values are credentials: masked, with a reveal toggle per row. */
        secretValues?: boolean
        /** Prefixes the DOM ids this renders, so two lists on a page can't collide. */
        idPrefix: string
    }

    const {
        rows,
        onchange,
        newRowId,
        nameLabel,
        valueLabel,
        addLabel,
        removeLabel,
        showValueLabel = '',
        hideValueLabel = '',
        namePlaceholder = '',
        valuePlaceholder = '',
        secretValues = false,
        idPrefix,
    }: Props = $props()

    /** Ids of the rows whose value is shown in plain text right now. Only meaningful with `secretValues`. */
    let revealed = $state<string[]>([])
    /** The name field to focus after an add, set until the new row renders. */
    let focusRowId = $state<string | null>(null)
    const nameInputs: Record<string, HTMLInputElement | undefined> = $state({})

    function update(id: string, patch: Partial<Pick<KeyValueRow, 'name' | 'value'>>): void {
        onchange(rows.map((row) => (row.id === id ? { ...row, ...patch } : row)))
    }

    function remove(id: string): void {
        onchange(rows.filter((row) => row.id !== id))
    }

    function add(): void {
        const id = newRowId()
        focusRowId = id
        onchange([...rows, { id, name: '', value: '' }])
    }

    $effect(() => {
        if (focusRowId === null) return
        const input = nameInputs[focusRowId]
        if (!input) return
        untrack(() => {
            input.focus()
        })
        focusRowId = null
    })

    function errorId(row: KeyValueRow): string {
        return `${idPrefix}-${row.id}-error`
    }
</script>

<div class="key-value-list">
    {#if rows.length > 0}
        <ul class="rows">
            {#each rows as row (row.id)}
                {@const isRevealed = revealed.includes(row.id)}
                {@const describedBy = row.error ? errorId(row) : undefined}
                {@const removeName = removeLabel(row.name)}
                <li class="row">
                    <div class="fields">
                        <TextInput
                            bind:inputElement={nameInputs[row.id]}
                            value={row.name}
                            oninput={(event: Event) => {
                                update(row.id, { name: (event.currentTarget as HTMLInputElement).value })
                            }}
                            ariaLabel={nameLabel}
                            placeholder={namePlaceholder}
                            invalid={row.error !== undefined}
                            aria-describedby={describedBy}
                            mono
                            autocomplete="off"
                            spellcheck={false}
                            containerStyle="flex: 2 1 0; min-width: 0"
                        />
                        <TextInput
                            type={secretValues && !isRevealed ? 'password' : 'text'}
                            value={row.value}
                            oninput={(event: Event) => {
                                update(row.id, { value: (event.currentTarget as HTMLInputElement).value })
                            }}
                            ariaLabel={valueLabel}
                            placeholder={row.valuePlaceholder ?? valuePlaceholder}
                            invalid={row.error !== undefined}
                            aria-describedby={describedBy}
                            mono
                            autocomplete="off"
                            spellcheck={false}
                            containerStyle="flex: 3 1 0; min-width: 0"
                        >
                            {#snippet trailing()}
                                {#if secretValues}
                                    {@const toggleLabel = isRevealed ? hideValueLabel : showValueLabel}
                                    <button
                                        class="row-button hit-target"
                                        type="button"
                                        onclick={() => {
                                            revealed = isRevealed
                                                ? revealed.filter((id) => id !== row.id)
                                                : [...revealed, row.id]
                                        }}
                                        aria-label={toggleLabel}
                                        use:tooltip={toggleLabel}
                                    >
                                        <Icon name={isRevealed ? 'eye-off' : 'eye'} size={14} aria-hidden="true" />
                                    </button>
                                {/if}
                            {/snippet}
                        </TextInput>
                        <button
                            class="row-button hit-target"
                            type="button"
                            onclick={() => {
                                remove(row.id)
                            }}
                            aria-label={removeName}
                            use:tooltip={removeName}
                        >
                            <Icon name="x" size={14} aria-hidden="true" />
                        </button>
                    </div>
                    {#if row.error}
                        <p class="row-error type-caption" id={errorId(row)}>{row.error}</p>
                    {/if}
                </li>
            {/each}
        </ul>
    {/if}
    <div class="add">
        <Button size="mini" onclick={add}>
            <Icon name="plus" size={12} aria-hidden="true" />
            {addLabel}
        </Button>
    </div>
</div>

<style>
    .key-value-list {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }

    .rows {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }

    .fields {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .row-button {
        display: flex;
        flex: none;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        border: none;
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-tertiary);
    }

    .row-button:hover {
        color: var(--color-text-primary);
        background: var(--color-bg-tertiary);
    }

    .row-error {
        margin: 0;
        color: var(--color-error-text);
    }

    .add {
        display: flex;
    }
</style>
