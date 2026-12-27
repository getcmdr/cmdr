<!--
    Title-bar overlay toolbar for the viewer. Matches the main window's overlay
    style (see `tauri.macos.conf.json` § titleBarStyle and `open-viewer.ts` mirror).
    Reserves 72 px on the left for the macOS traffic lights (only under an overlay title bar) and lets the empty
    space remain draggable via `data-tauri-drag-region`. The pickers opt out of
    the drag region with their own click handlers so the user can interact with
    them. Indexing progress sits next to the pickers instead of stealing space
    in the status bar.

    Presentational only: every IPC call and page-state mutation lives in
    `+page.svelte`. This component renders state and reports interactions back
    through callback props.
-->

<script lang="ts">
    import type { Snippet } from 'svelte'
    import { withoutEscapes } from '#lib/path/escape.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import EncodingPicker from './EncodingPicker.svelte'
    import ViewModePicker from './ViewModePicker.svelte'
    import type { EncodingChoice, FileEncoding, ViewerContentKind } from '#lib/ipc/bindings.js'
    import type { ViewerDisplayMode } from './viewer-view-mode'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import { toAriaKeyShortcut } from '#lib/shortcuts/key-capture.js'
    import type { CommandId } from '#lib/commands/index.js'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'

    interface Props {
        /** Filename shown in the flexible middle of the bar. */
        fileName: string
        /** Full path of the open file. The title ellipsizes, so hovering it spells this out. */
        filePath: string
        /** Detected content kind. Media kinds disable the text-only controls (encoding, tail). */
        kind: ViewerContentKind
        mode: ViewerDisplayMode
        /**
         * The file's natural media kind, remembered across a switch to text. Lets the
         * view-mode picker offer the reverse "View as image / PDF" switch while a media
         * file is read as text. Null for a genuine text file.
         */
        lastMediaKind: ViewerContentKind | null
        /** Currently active encoding. */
        currentEncoding: FileEncoding
        /** Encoding auto-detection picked at open time. Gets a "(Detected)" suffix. */
        detectedEncoding: FileEncoding
        /** Backend-authoritative dropdown options. */
        encodingChoices: EncodingChoice[]
        /** Whether the file is currently (re)indexing; disables the encoding picker and shows the indicator. */
        isIndexing: boolean
        /** Whether tail mode is on. */
        tailMode: boolean
        /** Called when the user picks "View as text" on a media file. */
        onModeChange: (mode: ViewerDisplayMode) => void
        /** Called when the user picks a different encoding. */
        onEncodingChange: (encoding: FileEncoding) => void
        /** Called when the user toggles tail mode. */
        onToggleTail: () => void
        /** Whether this view has a find bar (text, Binary, Hex); media has none, so the button is disabled there. */
        canSearch: boolean
        /** Whether the find bar is open: the button shows pressed (`aria-pressed`, the active look). */
        searchOpen: boolean
        /** Toggles the find bar: opens and focuses it as ⌘F does, or closes it as Escape does. */
        onToggleSearch: () => void
        /** Drawn at the toolbar's trailing end: the viewer's main-menu button where its menu bar is hidden. */
        trailing?: Snippet
    }

    const {
        fileName,
        filePath,
        kind,
        mode,
        lastMediaKind,
        currentEncoding,
        detectedEncoding,
        encodingChoices,
        isIndexing,
        tailMode,
        onModeChange,
        onEncodingChange,
        onToggleTail,
        canSearch,
        searchOpen,
        onToggleSearch,
        trailing,
    }: Props = $props()

    const isText = $derived(mode === 'text')

    /** A command's live key in ARIA's spelling, for `aria-keyshortcuts`; none while it's unbound. */
    function ariaKeys(commandId: CommandId): string | undefined {
        const key = shortcutAsText(commandId, 'ariaLabel')
        return key ? toAriaKeyShortcut(key) : undefined
    }
</script>

<header class="viewer-toolbar" data-tauri-drag-region>
    <span class="viewer-toolbar-title type-caption" data-tauri-drag-region use:tooltip={{ text: withoutEscapes(filePath), overflowOnly: true }}
        >{fileName}</span
    >
    <div class="viewer-toolbar-pickers">
        <!-- The toolbar stays consistent across modes: the same controls in the same
             places. Encoding and tail are text-only, so in media mode they render
             DISABLED rather than disappearing (no chrome reshuffle when switching
             between rendered media and raw text). The encoding picker shows its
             "Encoding" placeholder there, since a media session has no decoded bytes. -->
        <ViewModePicker {kind} {mode} {lastMediaKind} {onModeChange} />
        <EncodingPicker
            value={isText ? currentEncoding : ''}
            detected={detectedEncoding}
            options={encodingChoices}
            disabled={!isText || isIndexing}
            onChange={onEncodingChange}
        />
        <!-- Search, then Tail in the corner. Each wears its label AND its live key, the way a
             keyed `Button` / `Chip` does: the chip sits in an `aria-hidden` slot (read into the
             name it'd garble it: "Search ⌘F"), the key rides `aria-keyshortcuts`, and the visible
             word is the whole name, so neither sets an `aria-label` (WCAG 2.5.3). -->
        <!-- eslint-disable-next-line cmdr/key-hint-via-button-prop -- a toolbar toggle with `aria-pressed`, which `Button` doesn't carry; the chip sits in the same aria-hidden slot `Button`'s keyHint draws -->
        <button
            type="button"
            class="viewer-toolbar-toggle"
            class:active={searchOpen}
            aria-pressed={searchOpen}
            aria-keyshortcuts={ariaKeys('viewer.search')}
            disabled={!canSearch}
            onclick={onToggleSearch}
            use:tooltip={{ text: tString('viewer.toolbar.search.label'), shortcut: shortcutAsText('viewer.search', 'tooltip') }}
        >
            <span>{tString('viewer.toolbar.search.label')}</span><span class="viewer-toolbar-key" aria-hidden="true"
                ><ShortcutChip commandId="viewer.search" clickable={false} size="sm" /></span
            >
        </button>
        <!-- eslint-disable-next-line cmdr/prefer-ui-primitive, cmdr/key-hint-via-button-prop -- Bespoke toolbar toggle: reads as a labelled toolbar button next to its siblings, where the Switch primitive's track-and-thumb would look out of place; aria-checked carries the on/off semantics. Its key chip sits in the same aria-hidden slot `Button`'s keyHint draws. -->
        <button
            type="button"
            class="viewer-toolbar-toggle"
            class:active={tailMode}
            role="switch"
            aria-checked={tailMode}
            aria-keyshortcuts={ariaKeys('viewer.toggleTail')}
            disabled={!isText}
            onclick={onToggleTail}
            use:tooltip={{ text: tString('viewer.toolbar.tail.tooltip'), shortcut: shortcutAsText('viewer.toggleTail', 'tooltip') }}
        >
            <span>{tString('viewer.toolbar.tail.label')}</span><span class="viewer-toolbar-key" aria-hidden="true"
                ><ShortcutChip commandId="viewer.toggleTail" clickable={false} size="sm" /></span
            >
        </button>
        {#if isIndexing}
            <span class="viewer-toolbar-indexing type-small-note" role="status" aria-live="polite">{tString('viewer.toolbar.reindexing')}</span>
        {/if}
    </div>
    {#if trailing}{@render trailing()}{/if}
</header>

<style>
    .viewer-toolbar {
        /* The 72 px wide left gutter reserves space for the macOS traffic
           lights, which sit at trafficLightPosition { x: 9, y: 17 } per
           open-viewer.ts. Stylelint forbids raw px in `padding` shorthand,
           so the gutter goes on a pseudo-element instead. */
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) var(--spacing-sm);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border-strong);
        flex-shrink: 0;
        /* Source of the value lives in `viewer/+layout.svelte`, which sets
           `--titlebar-height` for this window so modal backdrops start exactly
           below this bar (keeping the OS window-drag region live). On macOS
           only; elsewhere the bar takes its content's height. */
        min-height: var(--titlebar-height);
    }

    /* Only where the window buttons sit on this bar (the overlay title bar, `app.css` §
       Window chrome); elsewhere the OS draws them outside the webview. */
    :global(:root[data-overlay-title-bar]) .viewer-toolbar::before {
        content: '';
        display: block;
        width: 72px;
        flex-shrink: 0;
    }

    .viewer-toolbar-title {
        flex: 1;
        min-width: 0;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        user-select: none;
    }

    .viewer-toolbar-pickers {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        flex-shrink: 0;
    }

    .viewer-toolbar-indexing {
        font-style: italic;
    }

    /* Search and Tail toggles: same chrome as the search-bar toggles, sized for the toolbar. The
       label, then the key chip, centred on the cross axis like `Button`'s keyHint slot. */
    .viewer-toolbar-toggle {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        white-space: nowrap;
        background: var(--color-bg-tertiary);
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-sm);
        color: var(--color-text-primary); /* allowed-typography: a button doesn't inherit text colour */
        font-size: var(--font-size-sm); /* allowed-typography: compact toolbar button internals */
        font-weight: var(--font-weight-medium); /* allowed-typography: compact toolbar button internals */
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- compact toolbar button */
        padding: 2px 10px;
        line-height: var(--font-line-height-normal);
        transition: all var(--transition-base);
    }

    .viewer-toolbar-toggle:hover:not(:disabled) {
        background: var(--color-bg-secondary);
    }

    .viewer-toolbar-toggle:disabled {
        opacity: 0.5;
        cursor: not-allowed;
    }

    .viewer-toolbar-key {
        display: inline-flex;
        align-items: center;
    }

    /* An unbound command draws no chip, and its empty slot mustn't add a gap. */
    .viewer-toolbar-key:empty {
        display: none;
    }

    .viewer-toolbar-toggle.active {
        background: var(--color-accent-subtle);
        border-color: var(--color-accent);
        color: var(--color-accent-text);
    }
</style>
