<script lang="ts">
    /**
     * Where "Filter by tag…" renders: the popover on the pane it opened on, gone once that pane is on
     * another listing (a navigation, a tab switch). The slot is `dialogs/tag-filter-slot.svelte.ts`'s.
     */
    import type { TagFilterOpening } from '../pane/dialogs/tag-filter-slot.svelte'
    import TagFilterPopover from './TagFilterPopover.svelte'

    interface Props {
        opening: TagFilterOpening | null
        onClose: () => void
        /** The tag editor's key in a popover with no tags to list. */
        onEditTags: () => void
    }

    const { opening, onClose, onEditTags }: Props = $props()

    $effect(() => {
        if (opening && !opening.filter.isOpenOn(opening.listingId)) onClose()
    })
</script>

{#if opening}
    {#key opening}
        <TagFilterPopover
            anchor={opening.anchor}
            filter={opening.filter}
            folderName={opening.folderName}
            {onClose}
            {onEditTags}
        />
    {/key}
{/if}
