<script lang="ts">
    /**
     * "Only some files…" in the copy dialog: a disclosure with one field, folded away by default.
     * `TransferDialog` owns the state (`copy-filter.svelte.ts`) and every confirm gate; this only
     * lays it out.
     *
     * Folding keeps the filter, so the folded row shows the patterns: files are left out, and nothing
     * may hide that. For the same reason the "nothing matches" line sits outside the fold: a disabled
     * Copy button never has a hidden reason.
     */
    import { tick } from 'svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { CopyFilter } from './copy-filter.svelte'

    interface Props {
        filter: CopyFilter
        /** A confirm is on its way: the filter is settled. */
        locked: boolean
        nothingMatches: boolean
        /** The dialog's own field keys: Enter presses its confirm. */
        onkeydown: (event: KeyboardEvent) => void
    }

    const { filter, locked, nothingMatches, onkeydown }: Props = $props()

    const FIELD_ID = 'copy-filter-field'
    const PATTERNS_ID = 'copy-filter-patterns'
    const HINT_ID = 'copy-filter-hint'
    const NO_MATCH_ID = 'copy-filter-no-match'
    const EXAMPLE = '*.jpg, *.png, !*.tmp'

    let input: HTMLInputElement | undefined = $state()
    const foldedPatterns = $derived(!filter.expanded && filter.latest !== null ? filter.text.trim() : '')

    async function toggle() {
        filter.toggle()
        if (!filter.expanded) return
        await tick()
        input?.focus()
    }
</script>

<div class="copy-filter">
    <div class="filter-row">
        <button
            type="button"
            class="disclosure type-section-label"
            onclick={() => void toggle()}
            aria-expanded={filter.expanded}
            aria-controls={filter.expanded ? FIELD_ID : undefined}
            aria-describedby={foldedPatterns === '' ? undefined : PATTERNS_ID}
        >
            <span class="chevron" class:open={filter.expanded} aria-hidden="true"
                ><Icon name="chevron-right" size={12} /></span
            >
            {tString('fileOperations.transferDialog.onlySomeFiles.toggle')}
        </button>
        {#if foldedPatterns !== ''}
            <span
                id={PATTERNS_ID}
                class="folded-patterns type-caption"
                use:tooltip={{ text: foldedPatterns, overflowOnly: true }}>{foldedPatterns}</span
            >
        {/if}
    </div>
    {#if filter.expanded}
        <TextInput
            id={FIELD_ID}
            bind:inputElement={input}
            bind:value={filter.text}
            mono
            invalid={nothingMatches}
            readonly={locked}
            placeholder={EXAMPLE /* eslint-disable-line cmdr/no-raw-user-facing-string -- patterns, the same in every language */}
            ariaLabel={tString('fileOperations.transferDialog.onlySomeFiles.fieldLabel')}
            aria-describedby={nothingMatches ? `${NO_MATCH_ID} ${HINT_ID}` : HINT_ID}
            spellcheck={false}
            autocomplete="off"
            autocorrect="off"
            autocapitalize="off"
            {onkeydown}
        />
    {/if}
    {#if nothingMatches}
        <p id={NO_MATCH_ID} class="no-match type-small" role="alert">
            {tString('fileOperations.transferDialog.onlySomeFiles.nothingMatches')}
        </p>
    {/if}
    {#if filter.expanded}
        <p id={HINT_ID} class="hint type-caption">
            {tString('fileOperations.transferDialog.onlySomeFiles.hint')}
        </p>
    {/if}
</div>

<style>
    .copy-filter {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
        min-width: 0;
    }

    .filter-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        min-width: 0;
    }

    /* The Compress mode's "Options" look (`CompressSection.svelte`): a disclosure, not a link. */
    .disclosure {
        display: inline-flex;
        flex: none;
        align-items: center;
        gap: var(--spacing-xs);
        padding: 0;
        border: none;
        background: none;
    }

    .disclosure:hover {
        color: var(--color-text-primary);
    }

    .chevron {
        display: inline-flex;
        transition: transform var(--transition-fast);
    }

    .chevron.open {
        transform: rotate(90deg);
    }

    @media (prefers-reduced-motion: reduce) {
        .chevron {
            transition: none;
        }
    }

    .folded-patterns {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .no-match {
        margin: 0;
        color: var(--color-error);
    }

    .hint {
        margin: 0;
    }
</style>
