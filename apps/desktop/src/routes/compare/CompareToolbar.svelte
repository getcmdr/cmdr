<script lang="ts">
    /**
     * The compare window's toolbar, which is also its title bar: the previous and next change
     * buttons, how many differences there are (and which one a jump landed on), and at the far
     * right a gear opening the view options, a house `Menu` of toggles.
     *
     * Presentational only: the pane owns the view state and every IPC call, and this reports what
     * the person did through callbacks. The change buttons' tooltips name their live keys.
     */
    import { onDestroy } from 'svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import Menu from '#lib/ui/Menu.svelte'
    import { createMenu } from '#lib/ui/menu-controller.svelte.js'
    import type { MenuSection } from '#lib/ui/menu-types'
    import type { CompareView } from '#lib/tauri-commands/index.js'

    /** The three diff switches; `expandedFolds` is the folds' own business. */
    export type CompareViewOption = 'ignoreWhitespace' | 'ignoreLineEndings' | 'showAll'

    type MenuChoice = CompareViewOption | 'alignChanges'

    interface Props {
        view: CompareView
        /** Whether the aligned layout is on ("Align changes"). */
        aligned: boolean
        /** Change blocks in the layout on screen. */
        changes: number
        /** The 1-based change the last jump landed on, while the person hasn't scrolled away from it. */
        currentChange: number | null
        onToggle: (option: CompareViewOption, on: boolean) => void
        onAlignChange: (on: boolean) => void
        onPrevChange: () => void
        onNextChange: () => void
    }

    const { view, aligned, changes, currentChange, onToggle, onAlignChange, onPrevChange, onNextChange }: Props =
        $props()

    let gearButton = $state<HTMLButtonElement>()

    const prevShortcut = $derived(shortcutAsText('compare.prevChange', 'tooltip'))
    const nextShortcut = $derived(shortcutAsText('compare.nextChange', 'tooltip'))

    const toggle = (value: MenuChoice, label: string, checked: boolean) => ({
        value,
        label,
        check: { kind: 'toggle' as const, checked },
        data: value,
    })

    const sections = $derived<MenuSection<MenuChoice>[]>([
        {
            id: 'diff',
            items: [
                toggle('ignoreWhitespace', tString('compare.text.toolbar.ignoreWhitespace'), view.ignoreWhitespace),
                toggle('ignoreLineEndings', tString('compare.text.toolbar.ignoreLineEndings'), view.ignoreLineEndings),
                toggle('showAll', tString('compare.text.toolbar.showAll'), view.showAll),
            ],
        },
        {
            id: 'layout',
            items: [toggle('alignChanges', tString('compare.text.toolbar.alignChanges'), aligned)],
        },
    ])

    const menu = createMenu<MenuChoice>({
        getSections: () => sections,
        onSelect: (item) => {
            const choice = item.data
            if (choice === undefined) return
            if (choice === 'alignChanges') onAlignChange(!aligned)
            else onToggle(choice, !view[choice])
        },
        restoreFocus: () => {
            gearButton?.focus()
        },
    })

    onDestroy(() => {
        menu.destroy()
    })
</script>

<div class="compare-toolbar" role="toolbar" data-tauri-drag-region aria-label={tString('compare.text.toolbar.ariaLabel')}>
    <button
        type="button"
        class="icon-button"
        disabled={changes === 0}
        aria-label={tString('compare.text.toolbar.prevChange')}
        use:tooltip={{ text: tString('compare.text.toolbar.prevChange'), shortcut: prevShortcut }}
        onclick={onPrevChange}
    >
        <Icon name="arrow-up" size={15} aria-hidden="true" />
    </button>
    <button
        type="button"
        class="icon-button"
        disabled={changes === 0}
        aria-label={tString('compare.text.toolbar.nextChange')}
        use:tooltip={{ text: tString('compare.text.toolbar.nextChange'), shortcut: nextShortcut }}
        onclick={onNextChange}
    >
        <Icon name="arrow-down" size={15} aria-hidden="true" />
    </button>
    <span class="count" data-compare-count>{tString('compare.text.toolbar.differences', { count: changes })}</span>
    {#if currentChange !== null && changes > 0}
        <span class="position" data-compare-position
            >{tString('compare.text.toolbar.position', { index: currentChange, total: changes })}</span
        >
    {/if}
    <span class="spacer" data-tauri-drag-region></span>
    <button
        type="button"
        class="icon-button"
        bind:this={gearButton}
        aria-label={tString('compare.text.toolbar.viewOptions')}
        aria-haspopup="menu"
        aria-expanded={menu.isOpen}
        use:tooltip={menu.isOpen ? '' : tString('compare.text.toolbar.viewOptions')}
        onclick={() => {
            if (gearButton) menu.toggleUnder(gearButton)
        }}
    >
        <Icon name="settings" size={15} aria-hidden="true" />
    </button>
</div>

<Menu {menu} ariaLabel={tString('compare.text.toolbar.viewOptions')} />

<style>
    .compare-toolbar {
        display: flex;
        flex-shrink: 0;
        align-items: center;
        gap: var(--spacing-xs);
        padding: 0 var(--spacing-sm);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border);
        color: var(--color-text-secondary);
        font-size: var(--font-size-sm);
        /* The window's title bar: `+layout.svelte` sets the height under an overlay title bar. */
        min-height: var(--titlebar-height);
    }

    /* The window buttons sit on this bar under an overlay title bar (`open-compare.ts` places them like the
       viewer's), so a 72 px gutter keeps them clear. A pseudo-element, since stylelint forbids raw px in
       `padding`. Elsewhere the OS draws them outside the webview (`app.css` § Window chrome). */
    :global(:root[data-overlay-title-bar]) .compare-toolbar::before {
        content: '';
        display: block;
        width: 72px;
        flex-shrink: 0;
    }

    .icon-button {
        display: flex;
        align-items: center;
        justify-content: center;
        width: calc(24px * var(--font-scale));
        height: calc(24px * var(--font-scale));
        padding: 0;
        border: none;
        border-radius: var(--radius-sm);
        background: none;
        color: var(--color-text-secondary);
        cursor: default;
    }

    .icon-button:hover:not(:disabled) {
        background: var(--color-tint-hover);
        color: var(--color-text-primary);
    }

    .icon-button[aria-expanded='true'] {
        background: var(--color-tint-hover);
        color: var(--color-text-primary);
    }

    .icon-button:disabled {
        opacity: 0.4;
    }

    .count {
        margin-left: var(--spacing-xs);
        color: var(--color-text-secondary);
        font-variant-numeric: tabular-nums;
    }

    .position {
        padding-left: var(--spacing-sm);
        border-left: 1px solid var(--color-border);
        color: var(--color-text-secondary);
        font-variant-numeric: tabular-nums;
    }

    .spacer {
        flex: 1;
        align-self: stretch;
    }
</style>
