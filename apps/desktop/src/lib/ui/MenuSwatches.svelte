<script lang="ts">
    /**
     * A house `Menu` submenu's color grid: consecutive rows that carry a `swatch`, laid out as the
     * arrows walk them (`menu-navigation.ts`). Each cell is a full menu row to the keyboard, the
     * pointer, and assistive tech; only its look differs. `Menu.svelte` owns everything else.
     */
    import ColorSwatch from './ColorSwatch.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { SWATCH_COLUMNS } from './menu-navigation'
    import { rowA11y, showsCheckmark } from './menu-row'
    import type { MenuItem } from './menu-types'

    interface Props {
        items: MenuItem[]
        /** The row the submenu's cursor is on, in the grid or outside it. */
        highlightedValue: string | null
        /** The DOM id `aria-activedescendant` names a cell by. */
        rowId: (value: string) => string
        onhover: (value: string) => void
        onpick: (value: string) => void
    }

    const { items, highlightedValue, rowId, onhover, onpick }: Props = $props()
</script>

<div class="menu-swatches" role="presentation" style:grid-template-columns="repeat({SWATCH_COLUMNS}, max-content)">
    {#each items as item (item.value)}
        {@const a11y = rowA11y(item)}
        {@const highlighted = highlightedValue === item.value}
        <!-- Keys live on the menu's document listener, so a cell takes none of its own. -->
        <!-- svelte-ignore a11y_mouse_events_have_key_events, a11y_click_events_have_key_events -->
        <div
            id={rowId(item.value)}
            class="menu-swatch"
            class:is-highlighted={highlighted}
            class:is-disabled={item.disabled}
            role={a11y.role}
            tabindex="-1"
            aria-label={item.label}
            aria-checked={a11y.checked}
            aria-disabled={item.disabled ? 'true' : undefined}
            data-menu-row={item.value}
            data-highlighted={highlighted ? '' : undefined}
            data-checked={showsCheckmark(item) ? '' : undefined}
            data-disabled={item.disabled ? '' : undefined}
            use:tooltip={item.tooltip ?? item.label}
            onmousedown={(event: MouseEvent) => {
                // Focus stays on the menu's surface, as for a text row.
                event.preventDefault()
            }}
            onmouseover={() => {
                onhover(item.value)
            }}
            onclick={() => {
                onpick(item.value)
            }}
        >
            <ColorSwatch color={item.swatch ?? null} selected={showsCheckmark(item)} />
        </div>
    {/each}
</div>

<style>
    /* Starts where the heading and the rows' own content do. */
    .menu-swatches {
        display: grid;
        margin: 0 var(--spacing-sm);
        padding-bottom: var(--spacing-xs);
    }

    .menu-swatch {
        display: flex;
        padding: var(--spacing-xs);
        border-radius: var(--radius-md);
        cursor: default;
    }

    .menu-swatch.is-disabled {
        opacity: 0.5;
    }

    /* The cursor, a row's own wash. The pointer moves it, so there's no `:hover` of its own. */
    .menu-swatch.is-highlighted {
        background-color: var(--color-accent-subtle);
    }
</style>
