<script lang="ts" module>
    import type { IconName } from './icons/icon-map'

    /**
     * Option for the `ToggleGroup` primitive.
     *
     * `icon` renders a Lucide glyph before the label (for example `sun` on the theme-mode toggle). It
     *   inherits the cell's `currentColor`, so it stays legible in both the resting and accent-filled
     *   active states.
     * `badge` renders a small uppercase pill before the label (for example `AI` on the search mode chip).
     *   On the active cell it drops its tint and takes the cell's `--color-accent-fg`.
     * `hint` renders inline mono text after the label (for example `⌥A` to surface a keyboard hint):
     *   tertiary on a resting cell, `--color-accent-fg` on the accent-filled active one.
     * `warning` marks the cell with a `triangle-alert` sign after the label, on its own warning pill
     *   (so it keeps its color and contrast on the accent-filled active cell too). The text is the
     *   sign's accessible name; say the same in `tooltip` for sighted people. For example the
     *   Synchronize folders dialog's Mode control, when the person's changes break the mode's promise.
     * `disabled` blocks activation. Combined with `tooltip`, this is the "visible-disabled with tooltip"
     *   pattern used for "Coming soon" affordances: the option stays interactive enough that the tooltip
     *   still fires on hover / focus.
     * `keyShortcuts` is the key that picks the option, in `aria-keyshortcuts` syntax (`Alt+F`). It's
     *   how a screen reader learns the key `hint` shows, since the hint stays out of the name.
     * `ariaLabel` overrides the computed accessible name. ❌ Not for a keyboard shortcut (that's
     *   `keyShortcuts`): it must contain the cell's visible text, `hint` included, or it fails WCAG
     *   2.5.3 (label in name), which axe enforces. Use it only to ADD words, like a disabled cell's
     *   "coming soon".
     */
    export interface ToggleGroupOption {
        value: string
        label: string
        icon?: IconName
        badge?: string
        hint?: string
        warning?: string
        disabled?: boolean
        tooltip?: string
        keyShortcuts?: string
        ariaLabel?: string
    }
</script>

<script lang="ts">
    /**
     * Generic segmented-control primitive used by Settings (`SettingToggleGroup`) and the search /
     * selection mode chips. One visual contract, two ARIA shapes selected via the `semantics` prop:
     *
     * - `semantics: 'tabs'` renders `<div role="tablist">` + `<button role="tab" aria-selected>`.
     *   Use this when the active option drives a UI mode (the user hears "tab 2 of 4, Filename, selected").
     *   Arrow keys cycle through options skipping disabled ones; the active option is `tabindex=0` and
     *   the rest are `tabindex=-1` so Tab from a sibling input lands on the active option directly.
     *
     * - `semantics: 'toggles'` wraps Ark UI's `ToggleGroup.Root` + `ToggleGroup.Item`, single-select.
     *   Use this when the active option picks a stored value (the user hears "toggle button, kB,
     *   pressed"). Ark handles the keyboard contract for this shape.
     *
     * Both shapes share visual CSS so they render identically. Badge and hint slots work the same
     * way in both modes.
     */
    import { ToggleGroup as ArkToggleGroup } from '@ark-ui/svelte/toggle-group'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import Icon from './Icon.svelte'

    interface Props {
        semantics: 'tabs' | 'toggles'
        value: string
        options: ToggleGroupOption[]
        onChange: (value: string) => void
        ariaLabel: string
        /** Id of an element that explains the group, for example why it's disabled. */
        ariaDescribedBy?: string
        disabled?: boolean
        /**
         * Stretches the group to its container's full width, with every cell an equal
         * share of it. Off by default: a segmented control normally sizes to its labels
         * and sits inline next to other controls. Turn it on when the group is a
         * standalone row that should line up with the fields under it.
         */
        fullWidth?: boolean
        /**
         * Fills its container's width, sharing the extra space across the cells on top of each
         * one's natural width, so a long label keeps its longer cell. Unlike `fullWidth`, cells
         * aren't equal and the height doesn't change. For a group lined up with sibling groups of
         * other widths (Settings sizes each card's groups to its widest one). In a container that
         * hugs its content, it renders at its natural width.
         */
        stretch?: boolean
    }

    const {
        semantics,
        value,
        options,
        onChange,
        ariaLabel,
        ariaDescribedBy,
        disabled = false,
        fullWidth = false,
        stretch = false,
    }: Props = $props()

    const arkRootClass = $derived(
        ['tg-root', fullWidth ? 'is-full-width' : '', stretch ? 'is-stretch' : ''].filter(Boolean).join(' '),
    )

    // Index of the option that should carry `tabindex=0` in tabs mode: the active one if it's
    // interactive, otherwise the first interactive option. Mirrors today's `SearchModeChips` logic
    // so an all-disabled-but-active row still has one tab-stop.
    const focusableIndex = $derived.by(() => {
        const activeIdx = options.findIndex((o) => o.value === value && !o.disabled)
        if (activeIdx >= 0) return activeIdx
        return options.findIndex((o) => !o.disabled)
    })

    let rootEl: HTMLElement | null = $state(null)

    /**
     * Moves focus into the group, on the active cell (or the first enabled one), for a caller that
     * sends a key here, like the range editor's ↓. Returns whether a cell took focus: a disabled
     * group has none to take it.
     */
    export function focus(): boolean {
        if (disabled || focusableIndex < 0) return false
        const cell = rootEl?.querySelectorAll<HTMLElement>('.tg-item')[focusableIndex]
        cell?.focus()
        return cell !== undefined && document.activeElement === cell
    }

    function activate(option: ToggleGroupOption): void {
        if (disabled || option.disabled) return
        if (option.value === value) return
        onChange(option.value)
    }

    function handleToggleValueChange(details: { value: string[] }): void {
        if (disabled) return
        if (details.value.length === 0) return // Single-select: don't allow deselecting all.
        const next = details.value[0]
        if (next === value) return
        onChange(next)
    }

    // Ark's `ToggleGroup.Root` is controlled off this array. Memoize it so the reference only
    // changes when `value` actually changes, rather than handing zag a fresh `[value]` literal on
    // every parent re-render (which happens, for example, when the query dialog re-renders after a
    // query runs). A stable reference avoids any chance of zag re-processing the controlled value
    // and momentarily blipping the item `aria-checked` state. Single-select toggles surface their
    // selected state via `aria-checked`, so keeping it steady matters for AT users.
    const toggleValue = $derived([value])

    // === Tabs-specific keyboard motion ===
    // Ported verbatim from `SearchModeChips.svelte`. The bespoke `<button role="tab">` shape doesn't
    // get keyboard handling for free, so we mirror the existing algorithm: ArrowLeft / ArrowRight
    // cycle wrap-around, skipping disabled options; Enter / Space activate. We keep an array of button
    // refs (`tabButtons[]`) so we can `.focus()` the right one without querying the DOM.
    const tabButtons: HTMLButtonElement[] = $state([])

    function moveFocus(from: number, direction: 1 | -1): void {
        const count = options.length
        if (count === 0) return
        let i = from
        for (let step = 0; step < count; step++) {
            i = (i + direction + count) % count
            if (!options[i].disabled) {
                tabButtons[i]?.focus()
                return
            }
        }
    }

    function handleTabKeyDown(e: KeyboardEvent, index: number, option: ToggleGroupOption): void {
        if (e.key === 'ArrowRight') {
            e.preventDefault()
            moveFocus(index, 1)
            return
        }
        if (e.key === 'ArrowLeft') {
            e.preventDefault()
            moveFocus(index, -1)
            return
        }
        if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault()
            activate(option)
        }
    }
</script>

<!-- One segment's contents, the same in both semantics. -->
{#snippet segment(option: ToggleGroupOption)}
        {#if option.icon}
            <Icon name={option.icon} size={14} aria-hidden="true" />
        {/if}
        {#if option.badge}
            <span class="tg-badge">{option.badge}</span>
        {/if}
        <span class="tg-label">{option.label}</span>
        {#if option.hint}
            <span class="tg-hint" aria-hidden="true">{option.hint}</span>
        {/if}
        {#if option.warning}
            <span class="tg-warning"><Icon name="triangle-alert" size={12} aria-label={option.warning} /></span>
        {/if}
{/snippet}

{#if semantics === 'tabs'}
    <div bind:this={rootEl} class="tg-root" class:is-full-width={fullWidth} class:is-stretch={stretch} role="tablist"
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
    >
        {#each options as option, index (option.value)}
            <button
                bind:this={tabButtons[index]}
                type="button"
                class="tg-item"
                class:is-active={option.value === value}
                class:is-disabled={option.disabled}
                role="tab"
                aria-selected={option.value === value}
                aria-label={option.ariaLabel}
                aria-keyshortcuts={option.keyShortcuts}
                tabindex={index === focusableIndex ? 0 : -1}
                disabled={disabled || option.disabled}
                onclick={() => {
                    activate(option)
                }}
                onkeydown={(e: KeyboardEvent) => {
                    handleTabKeyDown(e, index, option)
                }}
                use:tooltip={option.tooltip ?? ''}
            >
                {@render segment(option)}
            </button>
        {/each}
    </div>
{:else}
    <ArkToggleGroup.Root
        bind:ref={rootEl}
        class={arkRootClass}
        value={toggleValue}
        onValueChange={handleToggleValueChange}
        {disabled}
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
    >
        {#each options as option (option.value)}
            <ArkToggleGroup.Item
                value={option.value}
                class="tg-item"
                disabled={disabled || option.disabled}
                aria-label={option.ariaLabel}
                aria-keyshortcuts={option.keyShortcuts}
            >
                <span class="tg-item-inner" use:tooltip={option.tooltip ?? ''}>
                    {@render segment(option)}
                </span>
            </ArkToggleGroup.Item>
        {/each}
    </ArkToggleGroup.Root>
{/if}

<style>
    /*
     * Shared visual chrome for both semantics. Tokens migrated from
     * `lib/settings/components/SettingToggleGroup.svelte`'s globals so both Settings and the
     * future Query mode chips render identically.
     */
    /* All selectors are `:global(...)` because the `toggles` branch renders `.tg-root` via
       Ark UI's `ToggleGroup.Root`, and Svelte 5 doesn't propagate this component's scoping
       hash through a `class` prop forwarded into a third-party component. Without `:global`,
       `.tg-root.svelte-<hash> .tg-item` whiffed against the Ark-rendered DOM and every
       Settings toggle row rendered as unstyled run-on text. No other component uses these
       class names, so unscoping is safe. */
    /* Fully-rounded ends: the first and last cells round their own outer corners to the
       pill. ❌ No `overflow: hidden` on the root instead: it clips a focused cell's ring at
       the rounded ends and its glow at the segment edges. */
    :global(.tg-root) {
        display: inline-flex;
        align-items: center;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-full);
    }

    :global(.tg-root .tg-item:first-child) {
        border-start-start-radius: var(--radius-full);
        border-end-start-radius: var(--radius-full);
    }

    :global(.tg-root .tg-item:last-child) {
        border-right: none;
        border-start-end-radius: var(--radius-full);
        border-end-end-radius: var(--radius-full);
    }

    /* `fullWidth`: stretch to the container and split it evenly. `flex: 1 1 0` (not
       `1 1 auto`) so every cell gets the SAME width regardless of label length, which
       is what makes the row read as one control rather than three buttons. */
    :global(.tg-root.is-full-width) {
        display: flex;
        width: 100%;
    }

    /* `stretch`: fill the container, each cell growing by an equal share of the extra space on
       top of its label's width (`flex: 1 1 auto`), so the labels stay centered in their cells. */
    :global(.tg-root.is-stretch) {
        display: flex;
        width: 100%;
    }

    :global(.tg-root.is-stretch .tg-item) {
        flex: 1 1 auto;
        justify-content: center;
    }

    /* Squeezed below its labels' width (a container capping it, like a Settings card too narrow
       for the text size), a stretch group shrinks its cells and truncates their labels rather
       than overflowing the container. At natural width or wider, none of this kicks in. */
    :global(.tg-root.is-stretch),
    :global(.tg-root.is-stretch .tg-item),
    :global(.tg-root.is-stretch .tg-item-inner),
    :global(.tg-root.is-stretch .tg-label) {
        min-width: 0;
    }

    :global(.tg-root.is-stretch .tg-item-inner),
    :global(.tg-root.is-stretch .tg-label) {
        overflow: hidden;
        text-overflow: ellipsis;
    }

    /* A full-width group is a standalone row rather than an inline control, so it
       gets room to breathe: `em`-based so the cell height tracks the label's font
       size instead of drifting when that changes. */
    :global(.tg-root.is-full-width .tg-item) {
        flex: 1 1 0;
        justify-content: center;
        padding-block: 0.5em;
    }

    /* Tabs and Ark toggles both render their items via `.tg-item`. Ark prints
       `data-scope="toggle-group"][data-part="item"]` on the same node, so the same selector covers
       both shapes for the cell styling that follows. */
    :global(.tg-root .tg-item) {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        padding: var(--spacing-xs) var(--spacing-md);
        border: none;
        border-right: 1px solid var(--color-border);
        background: var(--color-bg-primary);
        color: var(--color-text-primary); /* allowed-typography: button: UA styles do not inherit the surface text */
        font-size: var(--font-size-sm); /* allowed-typography: button: UA styles do not inherit the surface text */
        font-weight: var(--font-weight-medium); /* allowed-typography: button: UA styles do not inherit the surface text */
        line-height: var(--font-line-height-flat);
        white-space: nowrap;
        transition:
            background var(--transition-base),
            border-color var(--transition-base),
            color var(--transition-base);
    }

    :global(.tg-root .tg-item:not(:disabled):hover) {
        background: var(--color-bg-tertiary);
    }

    /* Active state: tabs branch uses an `.is-active` class; toggles branch uses Ark's
       `data-state="on"` attribute. Spell both out so we don't drift. */
    :global(.tg-root .tg-item.is-active),
    :global(.tg-root .tg-item[data-state='on']) {
        background: var(--color-accent);
        color: var(--color-accent-fg);
    }

    :global(.tg-root .tg-item.is-active:hover),
    :global(.tg-root .tg-item[data-state='on']:hover) {
        background: var(--color-accent-hover);
    }

    :global(.tg-root .tg-item:disabled),
    :global(.tg-root .tg-item.is-disabled),
    :global(.tg-root .tg-item[data-disabled]) {
        opacity: 0.5;
    }

    :global(.tg-root .tg-item:focus-visible) {
        outline-offset: -2px;
        box-shadow: var(--shadow-focus);
        z-index: 1;
    }

    /* On the active cell the accent ring would vanish into the accent fill, so it's drawn
       in the cell's own foreground (black or white per accent, `lib/accent-color.ts`), set in
       from the edge so the fill frames it on every side. Gated in
       `scripts/check-a11y-contrast/non_text_states.go`. */
    :global(.tg-root .tg-item.is-active:focus-visible),
    :global(.tg-root .tg-item[data-state='on']:focus-visible) {
        outline-color: var(--color-accent-fg); /* allowed-focus-ring: recolors the shared ring on the accent fill */
        outline-offset: -4px;
    }

    /* Inner wrapper for Ark items: the tooltip action needs a real element to attach to and Ark's
       item is the host button. We wrap the contents in a span so badge / label / hint can sit
       inside it the same way the tabs branch lays them out. */
    :global(.tg-root .tg-item-inner) {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    :global(.tg-root .tg-badge) {
        font-size: var(--font-size-xs); /* allowed-typography: monospace badge: no named style */
        font-family: var(--font-mono);
        font-weight: var(--font-weight-semibold); /* allowed-typography: monospace badge: no named style */
        letter-spacing: 0.04em;
        padding: var(--spacing-xxs) var(--spacing-xs);
        background: var(--color-accent-subtle);
        color: var(--color-text-primary); /* allowed-typography: monospace badge: no named style */
        border-radius: var(--radius-xs);
        line-height: var(--font-line-height-flat);
    }

    /* The warning sign sits on its own warning pill, so it keeps its color and contrast on the
       accent-filled active cell, where a bare warning glyph would vanish into the fill. */
    :global(.tg-root .tg-warning) {
        display: inline-flex;
        align-items: center;
        padding: var(--spacing-xxs);
        border-radius: var(--radius-full);
        background: var(--color-warning-bg-solid);
        color: var(--color-warning-text);
    }

    :global(.tg-root .tg-label) {
        line-height: var(--font-line-height-flat);
    }

    /* Mono tertiary hint (for example `⌥A`), rendered in every cell including the active one.
       No `opacity` dimming: `--color-text-tertiary` already reads quieter than the primary
       label, and at `opacity: 0.7` the composited gray dropped to ~3:1 against the cell bg
       (below WCAG AA). The contrast checker models this pair
       (`scripts/check-a11y-contrast/query_dialog_states.go`); mirror any opacity change there. */
    :global(.tg-root .tg-hint) {
        margin-left: var(--spacing-xxs);
        font-family: var(--font-mono);
        color: var(--color-text-tertiary);
        line-height: var(--font-line-height-flat);
    }

    /* On the accent-filled active cell the tertiary gray all but vanishes (down to ~1:1 on some
       runtime accents), so the hint takes the cell's own foreground. `--color-accent-fg` is
       rewritten to black-or-white per accent by `lib/accent-color.ts`, so it tracks whatever
       system accent the user picked. Pinned in
       `scripts/check-a11y-contrast/query_dialog_states.go`. */
    :global(.tg-root .tg-item.is-active .tg-hint),
    :global(.tg-root .tg-item[data-state='on'] .tg-hint) {
        color: var(--color-accent-fg);
    }

    /* Same for the badge, which additionally loses its pill on the active cell: its
       `--color-accent-subtle` fill is a 15%-alpha accent, so over an accent cell it composites
       straight back to the cell color. Restating the cell color here (instead of leaving the
       tint to composite implicitly) keeps the badge matching the cell through hover as well,
       and lets the contrast checker's same-element walker see the pair that really renders. */
    :global(.tg-root .tg-item.is-active .tg-badge),
    :global(.tg-root .tg-item[data-state='on'] .tg-badge) {
        background: var(--color-accent);
        color: var(--color-accent-fg);
    }

    :global(.tg-root .tg-item.is-active:hover .tg-badge),
    :global(.tg-root .tg-item[data-state='on']:hover .tg-badge) {
        background: var(--color-accent-hover);
    }

    /* Windows contrast themes paint the accent fill as `Canvas`, which left the active cell
       looking like the rest. It takes the theme's selection pair instead (WinUI's
       `ToggleButton` checked: `Highlight` under `HighlightText`), opting its subtree out of
       forcing so no text backplate punches `Canvas` boxes into the fill. The `@supports`
       guard is the Safari 15.4 floor's (`scripts/vite-webkit-css-floor.ts`). */
    @supports (forced-color-adjust: none) {
        @media (forced-colors: active) {
            :global(.tg-root .tg-item.is-active),
            :global(.tg-root .tg-item[data-state='on']),
            :global(.tg-root .tg-item.is-active:hover),
            :global(.tg-root .tg-item[data-state='on']:hover) {
                forced-color-adjust: none;
                background: Highlight;
                color: HighlightText;
            }

            :global(.tg-root .tg-item.is-active .tg-hint),
            :global(.tg-root .tg-item[data-state='on'] .tg-hint),
            :global(.tg-root .tg-item.is-active .tg-badge),
            :global(.tg-root .tg-item[data-state='on'] .tg-badge),
            :global(.tg-root .tg-item.is-active:hover .tg-badge),
            :global(.tg-root .tg-item[data-state='on']:hover .tg-badge) {
                background: Highlight;
                color: HighlightText;
            }

            :global(.tg-root .tg-item.is-active:focus-visible),
            :global(.tg-root .tg-item[data-state='on']:focus-visible) {
                outline-color: HighlightText; /* allowed-focus-ring: the ring on the contrast theme's selection fill */
            }
        }
    }
</style>
