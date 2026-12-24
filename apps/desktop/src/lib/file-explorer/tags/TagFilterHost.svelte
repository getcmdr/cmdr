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
    }

    const { opening, onClose }: Props = $props()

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
        />
    {/key}
{/if}
