<script lang="ts">
    /**
     * "Move into the archive", Compress mode only. It sits in the "To" card under the
     * junk-files row, in the same small type and tight rhythm, because like that row it
     * decides what happens to the files rather than how the archive is built. The caption
     * says where the originals go, and takes room only while the box is ticked.
     *
     * ❗ The row is `align-items: flex-start`: a labelled `Checkbox` cancels its click band
     * with a negative margin, so a STRETCHED one runs `--spacing-xs` past its column and
     * the dialog body scrolls sideways.
     */
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { CompressOptions } from './compress-options.svelte'

    interface Props {
        compress: CompressOptions
        /** A confirm is on its way: the choice is settled. */
        locked: boolean
        /** Where the originals go: the trash, or a delete Cmdr asks about. */
        originalsGoToTrash: boolean
    }

    const { compress, locked, originalsGoToTrash }: Props = $props()

    const caption = $derived(
        tString(
            originalsGoToTrash
                ? 'fileOperations.transferDialog.compressMove.captionTrash'
                : 'fileOperations.transferDialog.compressMove.captionDelete',
        ),
    )
</script>

<div class="compress-move type-small">
    <Checkbox bind:checked={compress.moveSources} disabled={locked}
        >{tString('fileOperations.transferDialog.compressMove.toggle')}</Checkbox
    >
    {#if compress.moveSources}
        <p class="compress-move-caption type-caption">{caption}</p>
    {/if}
</div>

<style>
    .compress-move {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        row-gap: var(--spacing-xs);
    }

    /* Under the label, past the box, so it reads as this choice's own note. */
    .compress-move-caption {
        margin: 0;
        margin-left: calc(var(--spacing-checkbox-size) + var(--spacing-sm));
    }
</style>
