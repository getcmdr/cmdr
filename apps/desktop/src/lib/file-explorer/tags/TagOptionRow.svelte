<script lang="ts">
    /**
     * One tag in a popover's list: its checkbox, its color dot (a ring for a colorless tag), its
     * name, and a note at the end. The tag editor (⌃T) and "Filter by tag…" both list these.
     *
     * An `option` of the caller's `listbox`, whose combobox field holds focus and the keys; the row
     * itself takes only the mouse.
     */
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tagColorVar } from '../selection/tag-dots-utils'
    import type { TagState } from './tag-editor-model'

    interface Props {
        /** What the field's `aria-activedescendant` names. */
        id: string
        name: string
        /** Finder's color index, `0` for none. */
        color: number
        /** `some` draws a dash: a tag on part of a selection. */
        checked: TagState
        highlighted: boolean
        /** Text at the row's end: a count, or what a staged change does. */
        note: string
        /** Struck through: the tag is on its way off. */
        isRemoving?: boolean
        /** A name cut short shows whole in a tooltip. */
        hasTooltip?: boolean
        onToggle: () => void
        /** The mouse moved over the row. */
        onPoint: () => void
    }

    const { id, name, color, checked, highlighted, note, isRemoving = false, hasTooltip = false, onToggle, onPoint }: Props = $props()

    const ariaChecked = $derived(checked === 'some' ? 'mixed' : checked === 'all' ? 'true' : 'false')
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_interactive_supports_focus -->
<!-- The keys live on the combobox field driving this list; a click is the mouse's way. -->
<div
    {id}
    class="row"
    class:highlighted
    class:removing={isRemoving}
    role="option"
    aria-selected={highlighted}
    aria-checked={ariaChecked}
    onclick={onToggle}
    onmousemove={onPoint}
>
    <span class="box" data-state={checked} aria-hidden="true"></span>
    <span class="dot" class:colorless={color === 0} style:background={tagColorVar(color)} aria-hidden="true"></span>
    <span class="name" use:tooltip={hasTooltip ? { text: name, overflowOnly: true } : undefined}>{name}</span>
    <span class="note type-small-note">{note}</span>
</div>

<style>
    .row {
        display: grid;
        grid-template-columns: 16px 10px minmax(0, 1fr) auto;
        gap: var(--spacing-sm);
        align-items: center;
        padding: var(--spacing-xxs) var(--spacing-md);
        cursor: default;
    }

    .row.highlighted {
        background: var(--color-accent-subtle);
    }

    .row.removing .name {
        color: var(--color-text-secondary);
        text-decoration: line-through;
    }

    .name {
        overflow: hidden;
        color: var(--color-text-primary);
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .box {
        width: 14px;
        height: 14px;
        border: 1.5px solid var(--color-border-strong);
        border-radius: var(--radius-sm);
    }

    .box[data-state='all'],
    .box[data-state='some'] {
        border-color: var(--color-accent-fill);
        background: var(--color-accent-fill);
    }

    .box[data-state='all']::after,
    .box[data-state='some']::after {
        display: grid;
        place-items: center;
        height: 100%;
        color: var(--color-accent-fill-fg);
    }

    .box[data-state='all']::after {
        content: '✓';
    }

    .box[data-state='some']::after {
        content: '–';
    }

    .dot {
        width: 10px;
        height: 10px;
        border-radius: 50%;
    }

    .dot.colorless {
        box-shadow: inset 0 0 0 1.5px var(--color-text-tertiary);
    }
</style>
