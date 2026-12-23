<script lang="ts">
    /**
     * One quiet line between the breadcrumb and the list, saying something true of what the pane
     * shows: networking is off (`../servers/NetworkOffNote.svelte`), or an archive holds files the
     * list leaves out. At a secondary label's weight, like `AdbHint`, so it never reads as an alarm.
     *
     * ❌ No ×: it's state, not an offer, and it goes away once it's no longer true. ❌ No
     * ellipsis either: a narrow pane wraps it, since the end of the line can be the point.
     */
    import type { Snippet } from 'svelte'
    import Icon from '#lib/ui/Icon.svelte'

    interface Props {
        children: Snippet
    }

    const { children }: Props = $props()
</script>

<div class="pane-note type-small-note" data-pane-note>
    <span class="note-icon"><Icon name="info" size={13} aria-hidden="true" /></span>
    <span>{@render children()}</span>
</div>

<style>
    .pane-note {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        padding: var(--spacing-xs) var(--spacing-sm);
        background-color: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border);
    }

    .note-icon {
        display: inline-flex;
        flex-shrink: 0;
        align-items: center;
        color: var(--color-text-tertiary);
    }
</style>
