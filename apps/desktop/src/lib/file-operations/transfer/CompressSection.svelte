<script lang="ts">
    /**
     * The Compress mode's own controls. Always shown: the size estimate (it models
     * deflate, so for a 7z it reads as an upper limit: LZMA2 nearly always packs
     * smaller), and an "Options" disclosure with a one-line summary of what is chosen.
     * Folded out: format (zip / 7z), level, and "Protect with a password".
     * `TransferDialog` owns the state (`CompressOptions`), the path box a format
     * change rewrites, every confirm gate, and "Move into the archive", which sits in
     * the "To" card (`CompressMoveToggle.svelte`); this only lays them out.
     *
     * Collapsed by default, so the dialog stays short. ❗ While the password section
     * holds a confirm (`blocksConfirm`: ticked, but empty or mismatched), the options
     * stay open and the toggle can't fold them: a disabled Compress button never has a
     * hidden reason.
     */
    import { onMount } from 'svelte'
    import ToggleGroup from '#lib/ui/ToggleGroup.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { t, tString } from '#lib/intl/messages.svelte.js'
    import { getSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import CompressEstimateLine from './CompressEstimateLine.svelte'
    import CompressLevelControl from './CompressLevelControl.svelte'
    import CompressEncryptionControl from './CompressEncryptionControl.svelte'
    import { COMPRESS_FORMAT_OPTIONS, LOCKED_COMPRESS_FORMAT_OPTIONS } from './compress-format'
    import type { CompressOptions } from './compress-options.svelte'
    import type { CompressedSizeEstimate } from '#lib/tauri-commands/index.js'

    interface Props {
        compress: CompressOptions
        /** A confirm is on its way: the format and the password are settled. */
        locked: boolean
        estimate: CompressedSizeEstimate | null
        isScanning: boolean
        sourceIsLocal: boolean
        onFormatChange: (format: string) => void
        /** Enter in a password field presses the dialog's confirm. */
        onSubmit: () => void
    }

    const { compress, locked, estimate, isScanning, sourceIsLocal, onFormatChange, onSubmit }: Props = $props()

    const LEVEL_ID = 'behavior.archiveCompressionLevel'
    const OPTIONS_ID = 'compress-options'

    let level = $state(getSetting(LEVEL_ID))
    onMount(() =>
        onSpecificSettingChange(LEVEL_ID, (newValue) => {
            level = newValue
        }),
    )

    /** Held open while the password section stops a confirm. */
    const heldOpen = $derived(compress.blocksConfirm)
    const open = $derived(compress.expanded || heldOpen)
    const summary = $derived(
        t('fileOperations.transferDialog.compressOptions.summary', {
            format: compress.format,
            level,
            protected: compress.protect ? 'yes' : 'no',
        }),
    )
    const heldOpenReason = $derived(tString('fileOperations.transferDialog.compressOptions.heldOpen'))
</script>

<CompressEstimateLine {estimate} {isScanning} {sourceIsLocal} upperBound={compress.format === '7z'} />
<div class="options-row">
    <span class="options-toggle" use:tooltip={heldOpen ? heldOpenReason : undefined}>
        <!-- A section header that folds, worded and sized like the dialog's "From" and "To"
             labels: it's a disclosure, not a link, so no underline and no link colour. -->
        <button
            type="button"
            class="disclosure type-section-label"
            onclick={() => (compress.expanded = !compress.expanded)}
            disabled={heldOpen}
            aria-expanded={open}
            aria-controls={OPTIONS_ID}
        >
            <span class="chevron" class:open aria-hidden="true"><Icon name="chevron-right" size={12} /></span>
            {tString('fileOperations.transferDialog.compressOptions.toggle')}
        </button>
    </span>
    {#if !open}
        <span class="options-summary type-caption">{summary}</span>
    {/if}
</div>
{#if open}
    <!-- No slide: the dialog already grows downward around it, and a fold toggled
         mid-slide would cancel its animation. The chevron carries the motion. -->
    <div id={OPTIONS_ID} class="options">
        <div class="format-row">
            <span class="type-field-label" aria-hidden="true"
                >{tString('fileOperations.transferDialog.compressFormatLabel')}</span
            >
            <ToggleGroup
                semantics="toggles"
                value={compress.format}
                options={locked ? LOCKED_COMPRESS_FORMAT_OPTIONS : COMPRESS_FORMAT_OPTIONS}
                onChange={onFormatChange}
                ariaLabel={tString('fileOperations.transferDialog.compressFormatLabel')}
            />
        </div>
        <CompressLevelControl />
        <CompressEncryptionControl
            bind:enabled={compress.protect}
            bind:password={compress.password}
            bind:confirm={compress.confirm}
            bind:encryptFilenames={compress.encryptFilenames}
            bind:revealed={compress.revealed}
            format={compress.format}
            disabled={locked}
            {onSubmit}
        />
    </div>
{/if}

<style>
    .options-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        min-width: 0;
    }

    .options-toggle {
        display: inline-flex;
        flex: none;
    }

    /* The dialog's section-label look (`SectionCard`'s `.section-card-label`). */
    .disclosure {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        padding: 0;
        border: none;
        background: none;
    }

    .disclosure:hover:not(:disabled) {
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

    /* What is chosen, quietly, so a folded section hides nothing that matters. */
    .options-summary {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .options {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-lg);
    }

    /* A compact segmented control at its natural width, labelled on its left: the
       column it sits in would otherwise stretch the group's frame across the row. */
    .format-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
    }

    /* Body size, like the level's title below it, so the two read as one set. */
</style>
