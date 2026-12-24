<script lang="ts">
    /**
     * The pane's bottom right corner: the Jump badge above the Filter badge. Both can be up at once,
     * since a tag goes on filtering while a jump runs. The column also anchors "Filter by tag…",
     * which hangs off it with no badge up too.
     */
    import TypeToJumpIndicator from './TypeToJumpIndicator.svelte'
    import type { QuickFilterController } from './quick-filter-controller.svelte'
    import type { QuickFilterSession } from './quick-filter-session.svelte'
    import type { PaneTagFilter } from './pane-tag-filter.svelte'
    import type { TypeToJumpController } from './type-to-jump-controller.svelte'

    interface Props {
        jump: Pick<TypeToJumpController, 'buffer' | 'indicatorVisible' | 'indicatorStale'>
        filter: Pick<QuickFilterController, 'pattern' | 'isActive'>
        session: Pick<QuickFilterSession, 'kind' | 'clear' | 'clearFilter'>
        tagFilter: PaneTagFilter
        /** Opens or closes the popover on this pane. */
        onTogglePopover: () => void
    }

    const { jump, filter, session, tagFilter, onTogglePopover }: Props = $props()

    let corner: HTMLElement | undefined = $state()

    const showsFilter = $derived(
        tagFilter.isPopoverOpen ? !tagFilter.hasNoTagsHere : filter.isActive() || session.kind === 'filter',
    )

    /** What the popover hangs off. */
    export function getElement(): HTMLElement | undefined {
        return corner
    }
</script>

<div class="corner" bind:this={corner}>
    <TypeToJumpIndicator
        buffer={jump.buffer}
        visible={jump.indicatorVisible}
        stale={jump.indicatorStale}
        caret={session.kind === 'jump'}
        hidesQuickFind={tagFilter.wantsTags}
        onClear={session.kind === 'jump' ? session.clear : undefined}
    />
    <TypeToJumpIndicator
        buffer={filter.pattern}
        visible={showsFilter}
        stale={false}
        kind="filter"
        badge={tagFilter.badge}
        caret={session.kind === 'filter'}
        onTogglePopover={tagFilter.canFilterByTag() ? onTogglePopover : undefined}
        isPopoverOpen={tagFilter.isPopoverOpen}
        onClear={() => {
            session.clearFilter()
            if (tagFilter.isPopoverOpen) onTogglePopover()
        }}
    />
</div>

<style>
    .corner {
        position: absolute;
        right: var(--spacing-sm);
        bottom: var(--spacing-sm);
        z-index: var(--z-overlay);
        display: flex;
        flex-direction: column;
        align-items: flex-end;
        gap: var(--spacing-xs);
        max-width: calc(100% - 2 * var(--spacing-sm));
        /* Clicks go through to the list; a badge takes back the ones it wants. */
        pointer-events: none;
    }
</style>
