<script lang="ts">
    import { tString } from '#lib/intl/messages.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import { commandHasShortcut } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tagColorVar } from '../../selection/tag-dots-utils'
    import { filterHintText, type BadgeHint, type BadgeSpan, type FilterBadge } from './filter-badge-model'
    import type { Snippet } from 'svelte'

    /**
     * Tooltip-like overlay that surfaces the user's in-flight type-to-jump buffer. Pure
     * presentational: all state lives in `type-to-jump-state.svelte.ts` and is fed in via
     * props, and the pane's corner column (`PaneBadges.svelte`) places it.
     *
     * The stale state (italic + reduced opacity) signals that the buffer reset
     * fired but the indicator hasn't hidden yet. The next keystroke will start a
     * fresh buffer.
     *
     * `kind="filter"` shows the quick filter's pattern instead ("Filter: …"),
     * which stays up for as long as the filter narrows the list. Set `onClear` for a ×
     * that clears it by mouse. The × takes no focus: the keyboard's way out is Esc, and
     * a click must leave focus on the pane it filters.
     *
     * A filter passes `badge` (`filter-badge-model.ts`): what to draw of the pattern, which can
     * name Finder tags, and the one hint after it. `onTogglePopover` makes the text a button that
     * opens "Filter by tag…"; like the ×, it takes no focus.
     *
     * While there's only a name, a hint names quick find's key (`search.quickFind`), which carries
     * the pattern into a search of this folder and every folder under it. It hides when the
     * command has no key, since a chip renders nothing then.
     *
     * `caret` marks a badge ⌃S opened, where typing edits the pattern. It's drawn, ❌ not a
     * text field: DOM focus stays on the list (`CLAUDE.md` § Must-knows), so arrows keep
     * moving the cursor while the pattern stays editable at its end. It holds still on
     * purpose: a blink would keep the compositor awake for as long as the badge is up.
     *
     * ❌ Not a live region: it mounts together with its text, and a region inserted with its
     * message may say nothing. A jump speaks through the cursor row it lands on; the filter's
     * match count goes through the pane's one live region (`pane-status-announcer.svelte.ts`).
     */

    interface Props {
        buffer: string
        visible: boolean
        stale: boolean
        kind?: 'jump' | 'filter'
        /** Draws a caret after the pattern. */
        caret?: boolean
        /** The filter's text and hint; the buffer shows as it is without one. */
        badge?: FilterBadge
        /** No quick find hint: a tag is filtering, and a search can't take it along. */
        hidesQuickFind?: boolean
        /** Opens or closes "Filter by tag…"; the badge is a button when set. */
        onTogglePopover?: () => void
        isPopoverOpen?: boolean
        /** Clears the pattern; shows the × when set. */
        onClear?: () => void
    }

    const { buffer, visible, stale, kind = 'jump', caret = false, badge, hidesQuickFind = false, onTogglePopover, isPopoverOpen = false, onClear }: Props = $props()

    const spans = $derived<BadgeSpan[]>(badge?.spans ?? [{ text: buffer, isQuiet: false }])
    const hint = $derived<BadgeHint | null>(badge ? badge.hint : buffer === '' || hidesQuickFind ? null : { kind: 'quickFind' })
</script>

{#snippet quickFindKeyChip(children: Snippet)}<ShortcutChip
        commandId="search.quickFind"
        clickable={false}
        size="sm"
    />{@render children()}{/snippet}

{#snippet typedTag(children: Snippet)}<span class="buffer">{@render children()}</span>{/snippet}

{#snippet hintText(shown: BadgeHint)}
    {#if shown.kind === 'quickFind'}
        <!-- Nothing without the command's key: the sentence is about the key. -->
        {#if commandHasShortcut('search.quickFind')}
            <span class="hint"><Trans key="fileExplorer.typeToJump.quickFindHint" snippets={{ key: quickFindKeyChip }} /></span>
        {/if}
    {:else if shown.kind === 'noNames'}
        <span class="hint"><Trans key="fileExplorer.tagFilter.hint.noNames" snippets={{ tag: typedTag }} /></span>
    {:else if shown.kind === 'candidates'}
        <span class="hint candidates">
            {#each shown.tags as tag (tag.name)}
                <span class="candidate"
                    ><span
                        class="dot"
                        class:colorless={tag.color === 0}
                        style:background={tagColorVar(tag.color)}
                        aria-hidden="true"
                    ></span>{tag.name}</span
                >
            {/each}
        </span>
    {:else}
        <span class="hint">{filterHintText(shown)}</span>
    {/if}
{/snippet}

{#snippet content()}
    <span class="text"
        >{kind === 'filter' ? tString('fileExplorer.quickFilter.prefix') : tString('fileExplorer.typeToJump.prefix')}<span
            class="buffer"
            >{#each spans as span, index (index)}<span class:quiet={span.isQuiet}>{span.text}</span>{/each}</span
        >{#if caret}<span class="caret" aria-hidden="true"></span>{/if}</span
    >
    {#if hint}{@render hintText(hint)}{/if}
{/snippet}

{#if visible}
    <div class="type-to-jump-indicator type-small" class:is-stale={stale} class:is-button={onTogglePopover !== undefined}>
        {#if onTogglePopover}
            <button
                type="button"
                class="toggle"
                tabindex="-1"
                aria-haspopup="dialog"
                aria-expanded={isPopoverOpen}
                use:tooltip={{ text: buffer }}
                onmousedown={(e: MouseEvent) => {
                    e.preventDefault()
                }}
                onclick={onTogglePopover}
            >
                {@render content()}
            </button>
        {:else}
            {@render content()}
        {/if}
        {#if onClear}
            <button
                type="button"
                class="clear"
                tabindex="-1"
                aria-label={tString(kind === 'filter' ? 'fileExplorer.quickFilter.clear' : 'fileExplorer.typeToJump.clear')}
                onmousedown={(e: MouseEvent) => {
                    e.preventDefault()
                }}
                onclick={onClear}
            >
                <Icon name="circle-x" size={12} />
            </button>
        {/if}
    </div>
{/if}

<style>
    .type-to-jump-indicator {
        max-width: 100%;
        pointer-events: none;
        padding: var(--spacing-xxs) var(--spacing-sm);
        background-color: var(--color-bg-secondary);
        border: 1px solid var(--color-border-strong);
        border-radius: var(--radius-sm);
        box-shadow: var(--shadow-md);
        color: var(--color-text-primary);
        font-family: var(--font-system);
        white-space: nowrap;
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        transition:
            color var(--transition-base),
            font-style var(--transition-base);
    }

    /* Stale: the buffer reset fired but the indicator hasn't hidden yet. Quiet
       text (the shared `--color-text-quiet` token) + italic on the whole
       overlay; the `.buffer` span's own accent color is overridden the same
       way, since it doesn't inherit through its explicit `color:` below. */
    .type-to-jump-indicator.is-stale {
        font-style: italic;
        color: var(--color-text-quiet);
    }

    .text {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: pre;
    }

    .buffer {
        font-family: var(--font-mono);
        color: var(--color-accent-text);
        transition: color var(--transition-base);
    }

    /* A tag no file here has (yet), so it filters nothing. */
    .quiet {
        color: var(--color-text-quiet);
    }

    /* In a narrow pane the hint gives way first, all of it: the typed text is what the badge is for. */
    .hint {
        flex: 0 9999 auto;
        min-width: 0;
        overflow: hidden;
        color: var(--color-text-tertiary);
        text-overflow: ellipsis;
    }

    .candidates {
        display: flex;
        gap: var(--spacing-sm);
    }

    .candidate {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .dot {
        width: 10px;
        height: 10px;
        border-radius: 50%;
    }

    .dot.colorless {
        box-shadow: inset 0 0 0 1.5px var(--color-text-tertiary);
    }

    /* The text is one button, laid out as if it weren't there. */
    .toggle {
        pointer-events: auto;
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        min-width: 0;
        padding: 0;
        border: none;
        background: none;
        color: inherit;
        font: inherit;
        cursor: default;
    }

    .is-button {
        pointer-events: auto;
    }

    .is-button:hover {
        background-color: var(--color-bg-tertiary);
    }

    .caret {
        display: inline-block;
        width: 1px;
        height: 1em;
        margin-left: 1px;
        background-color: var(--color-accent-text);
        vertical-align: text-bottom;
    }

    /* The overlay lets clicks through to the list; only the × takes them. */
    .clear {
        flex: none;
        pointer-events: auto;
        display: flex;
        padding: 0;
        border: none;
        background: none;
        color: var(--color-text-quiet);
        cursor: default;
    }

    .clear:hover {
        color: var(--color-text-primary);
    }

    .type-to-jump-indicator.is-stale .buffer {
        color: var(--color-text-quiet);
    }

    @media (prefers-reduced-motion: reduce) {
        .type-to-jump-indicator,
        .buffer {
            transition: none;
        }
    }
</style>
