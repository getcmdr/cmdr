<script lang="ts">
    import type { Snippet } from 'svelte'
    import Icon from './Icon.svelte'
    import type { IconName } from './icons/icon-map'

    /**
     * A child window's whole-list empty state (the operation queue's, the AI activity window's): a
     * muted glyph over a panel title and a body line, centered in the room the list would fill.
     * It takes `flex: 1`, so its parent is the window's column flexbox.
     *
     * `icon` and `title` are optional: a "couldn't read it" state is one body line plus an action.
     * `children` renders under the body (a Retry button). `role="status"` is for a state that
     * appears in answer to something (a refused read), so a screen reader hears it; a plain "nothing
     * here yet" stays silent.
     *
     * This is the windowed sibling of the file pane's `EmptyFolderState`, which stays a quiet single
     * line inside a pane (`docs/design-system.md` § Empty states).
     */
    interface Props {
        icon?: IconName
        title?: string
        body: string
        role?: 'status'
        /** The body line's measure in px; a wider window affords a longer line. */
        bodyMaxWidth?: number
        children?: Snippet
    }

    const { icon, title, body, role, bodyMaxWidth = 320, children }: Props = $props()
</script>

<div class="window-empty-state" {role}>
    {#if icon}
        <span class="empty-icon" aria-hidden="true"><Icon name={icon} size={28} /></span>
    {/if}
    {#if title}
        <p class="empty-title type-panel-title">{title}</p>
    {/if}
    <p class="empty-body" style:max-width="{bodyMaxWidth}px">{body}</p>
    {@render children?.()}
</div>

<style>
    .window-empty-state {
        flex: 1;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-xs);
        padding: var(--spacing-xl);
        text-align: center;
    }

    .empty-icon {
        color: var(--color-text-tertiary);
        margin-bottom: var(--spacing-xs);
    }

    .empty-title {
        margin: 0;
    }

    .empty-body {
        color: var(--color-text-secondary);
        margin: 0;
    }
</style>
