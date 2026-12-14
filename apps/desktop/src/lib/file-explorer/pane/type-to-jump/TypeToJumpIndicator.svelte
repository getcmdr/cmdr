<script lang="ts">
    import { tString } from '#lib/intl/messages.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import { commandHasShortcut } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import type { Snippet } from 'svelte'

    /**
     * Tooltip-like overlay that surfaces the user's in-flight type-to-jump buffer
     * in the bottom-right of the pane. Pure presentational: all state lives in
     * `type-to-jump-state.svelte.ts` and is fed in via props.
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
     * While there's a pattern, a hint names quick find's key (`search.quickFind`), which carries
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
        /** Clears the pattern; shows the × when set. */
        onClear?: () => void
    }

    const { buffer, visible, stale, kind = 'jump', caret = false, onClear }: Props = $props()

    const showQuickFindHint = $derived(buffer !== '' && commandHasShortcut('search.quickFind'))
</script>

{#snippet quickFindKeyChip(children: Snippet)}<ShortcutChip
        commandId="search.quickFind"
        clickable={false}
        size="sm"
    />{@render children()}{/snippet}

{#if visible}
    <div class="type-to-jump-indicator type-small" class:is-stale={stale}>
        <span>
            {kind === 'filter'
                ? tString('fileExplorer.quickFilter.prefix')
                : tString('fileExplorer.typeToJump.prefix')}<span class="buffer">{buffer}</span>{#if caret}<span
                    class="caret"
                    aria-hidden="true"
                ></span>{/if}
        </span>
        {#if showQuickFindHint}
            <span class="hint"
                ><Trans key="fileExplorer.typeToJump.quickFindHint" snippets={{ key: quickFindKeyChip }} /></span
            >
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
        position: absolute;
        right: var(--spacing-sm);
        bottom: var(--spacing-sm);
        z-index: var(--z-overlay);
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

    .buffer {
        font-family: var(--font-mono);
        color: var(--color-accent-text);
        transition: color var(--transition-base);
    }

    .hint {
        color: var(--color-text-tertiary);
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
