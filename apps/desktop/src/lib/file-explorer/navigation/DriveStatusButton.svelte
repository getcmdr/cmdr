<script lang="ts">
    /**
     * The drive status button at the right end of the location bar: a gray glyph while the drive is
     * fine, words when something is going on, and a pill when the drive waits for the person. Its
     * menu says everything about the drive and what to do about it.
     *
     * Which state speaks, and every word here, is `drive-status.ts`'s; the menu's actions are the
     * row menu's own (`row-menu.ts::driveStatusSections`). When the words come and go is
     * `status-dwell.svelte.ts`'s. ❌ Nothing here decides any of that.
     *
     * Pane chrome: a plain button in the bar's `data-pane-chrome` group, ❌ no roving `tabindex`
     * (`../pane/chrome/pane-chrome.ts`). Its menu is a member of the header's ONE `openMenu`
     * (`VolumeBreadcrumb.svelte::noteBarMenu`), reported through `onOpenChange`.
     */
    import { onDestroy } from 'svelte'
    import Menu from '#lib/ui/Menu.svelte'
    import { createMenu } from '#lib/ui/menu-controller.svelte.js'
    import { isVolumeBusy, isVolumeEjecting } from '#lib/stores/volume-busy-store.svelte.js'
    import { captureFocusOrigin, restoreFocus, type FocusOrigin } from '#lib/ui/focus-restore.js'
    import type { MenuRowContext } from '#lib/ui/menu-types.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import DriveStatusGlyph from './DriveStatusGlyph.svelte'
    import DriveStatusFactLine from './DriveStatusFactLine.svelte'
    import { driveStatusEntry, driveStatusOpensOn, driveStatusSections, volumeRowMenu, type DriveStatusRow, type RowMenu } from './row-menu'
    import type { DriveStatus, DriveStatusAction } from './drive-status'
    import { registerDriveStatus, type DriveStatusOffer } from './focused-drive-status.svelte'
    import type { PaneOnVolume } from './connection-fixes'
    import { createStatusDwell } from './status-dwell.svelte'
    import type { DriveStatuses } from './drive-statuses.svelte'
    import type { VolumeInfo } from '../types'

    interface Props {
        /** The volume the pane is on. */
        volume: VolumeInfo
        statuses: DriveStatuses
        /** The bar is too narrow for words, so the glyph says it alone. */
        compact: boolean
        /** The pane the bar belongs to, for a fix that has to put it somewhere. */
        pane: PaneOnVolume
        /** Whether that pane has the keyboard, so the palette's drive commands mean this one. */
        isFocused: () => boolean
        /** So the header keeps one menu open at a time. */
        onOpenChange: (change: { open: boolean; close: () => void }) => void
    }

    /** Wide enough for a note to wrap into readable lines, and fixed, so a ticking count never moves it. */
    const MENU_WIDTH_PX = 324

    const { volume, statuses, compact, pane, isFocused, onOpenChange }: Props = $props()

    const dwell = createStatusDwell(() => {
        const status = statuses.statusOf(volume)
        return status && { volumeId: volume.id, status }
    })
    const shown = $derived(dwell.shown)
    const words = $derived(compact ? null : (shown?.words ?? null))

    /** The volume's own row menu, the one its switcher row shows; the status menu picks its rows out of it. */
    function rowMenuFor(status: DriveStatus): RowMenu {
        return volumeRowMenu(volume, {
            busy: isVolumeBusy(volume.id),
            ejecting: isVolumeEjecting(volume.id),
            status,
            // Nothing a drive's status offers depends on these.
            isSaved: false,
            directConnection: undefined,
            autoReconnect: undefined,
            shareParentRow: undefined,
            canSetShortcut: false,
            color: undefined,
        })
    }

    let button: HTMLButtonElement | undefined = $state()
    let focusBeforeOpen: FocusOrigin | null = null
    let closedByEscape = false

    // Read live, so a scan's steps move and a fixed connection drops its fix under the open menu.
    const menu = createMenu<DriveStatusRow>({
        getSections: () => {
            const status = statuses.statusOf(volume, { withProgress: menu.isOpen })
            return status ? driveStatusSections(volume, status, rowMenuFor(status)) : []
        },
        onSelect: (item) => {
            if (item.data?.kind === 'row-entry') void statuses.runEntry(item.data, pane)
        },
        onKey: (event) => {
            closedByEscape = event.key === 'Escape'
            return false
        },
        onOpenChange: (open) => {
            onOpenChange({ open, close: menu.close })
        },
        restoreFocus: () => {
            // Escape steps back to the button, where the next one goes on to the file list. Any other
            // way out leaves focus where it was: a click on the button never took it from the list.
            if (closedByEscape && button) button.focus()
            else restoreFocus(focusBeforeOpen)
            focusBeforeOpen = null
        },
    })

    export function open(): void {
        const status = statuses.statusOf(volume)
        if (!button || !status || menu.isOpen) return
        focusBeforeOpen = captureFocusOrigin()
        closedByEscape = false
        menu.openUnder(button)
        // On the fix, else on the line that speaks. ❗ Never left on whatever comes first: that can
        // be another fact's "Turn off".
        menu.highlight(driveStatusOpensOn(volume, status, rowMenuFor(status)))
    }

    function toggle(): void {
        if (menu.isOpen) menu.close()
        else open()
    }

    /** The palette's way to one of the menu's actions: the same row, found and run the same way. */
    function offerOf(action: DriveStatusAction): DriveStatusOffer | null {
        const status = statuses.statusOf(volume)
        const entry = status && driveStatusEntry(rowMenuFor(status), action)
        if (!entry || !('label' in entry) || ('disabled' in entry && entry.disabled)) return null
        return { label: entry.label, run: () => void statuses.runEntry({ kind: 'row-entry', volume, entry }, pane) }
    }

    const unregister = registerDriveStatus({
        isFocused: () => isFocused(),
        hasStatus: () => statuses.statusOf(volume) !== null,
        openMenu: open,
        offerOf,
    })

    onDestroy(() => {
        unregister()
        menu.destroy()
    })
</script>

{#if shown}
    <button
        type="button"
        class="drive-status borderless-control"
        class:is-news={shown.status.tone === 'news'}
        class:is-outdated={shown.status.tone === 'outdated'}
        class:is-waits={shown.status.tone === 'waits'}
        class:is-stopped={shown.status.tone === 'stopped'}
        class:is-open={menu.isOpen}
        bind:this={button}
        aria-haspopup="menu"
        aria-expanded={menu.isOpen}
        aria-label={shown.status.spokenName}
        data-drive-status={shown.status.state}
        use:tooltip={menu.isOpen ? '' : shown.status.tooltip}
        onclick={toggle}
    >
        <span class="glyph">
            <DriveStatusGlyph glyph={shown.status.glyph} size={14} />
        </span>
        {#if words}<span class="words">{words}</span>{/if}
    </button>
    <Menu
        {menu}
        ariaLabel={tString('fileExplorer.driveStatus.menuName', { name: volume.name })}
        minWidth={MENU_WIDTH_PX}
        maxWidth={MENU_WIDTH_PX}
    >
        {#snippet label(ctx: MenuRowContext<DriveStatusRow>)}
            {#if ctx.item.data?.kind === 'fact'}
                <DriveStatusFactLine fact={ctx.item.data.fact} volumeId={volume.id} driveName={volume.name} />
            {:else}
                <span class="action-label">{ctx.item.label}</span>
            {/if}
        {/snippet}
    </Menu>
{/if}

<style>
    .drive-status {
        font: inherit;
        margin: 0 0 0 var(--spacing-xs);
        border: none;
        cursor: default;
        padding: var(--spacing-xxs) var(--spacing-sm);
        border-radius: var(--radius-sm);
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        flex-shrink: 0;
        white-space: nowrap;
        color: var(--color-text-tertiary);
        transition:
            background-color var(--transition-fast),
            color var(--transition-fast);
    }

    .glyph {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 14px;
        height: 14px;
        flex-shrink: 0;
    }

    .words {
        max-width: 160px;
        overflow: hidden;
        text-overflow: ellipsis;
    }

    /* Gray news: it passes on its own, or can wait. */
    .is-news,
    .is-outdated {
        color: var(--color-text-secondary);
    }

    /* The clock is amber from the first day; the words beside it are news. The brand amber, ❌ not
       the text one: that's a brick red in light mode, and a glyph needs 3:1, not 4.5:1. */
    .is-outdated .glyph {
        color: var(--color-warning);
    }

    :global(html.increase-contrast) .is-outdated .glyph {
        color: var(--color-warning-text);
    }

    .drive-status:hover,
    .drive-status.is-open {
        color: var(--color-text-primary);
        background-color: var(--color-bg-tertiary);
    }

    /* A pill when the drive waits for the person (amber) or has stopped (red), in the repo chip's
       shape. The outline is an inset shadow, since a border would push the bar's height. */
    .is-waits,
    .is-waits:hover,
    .is-waits.is-open {
        border-radius: var(--radius-full);
        background-color: var(--color-warning-bg);
        box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--color-warning) 30%, transparent);
        color: var(--color-warning-text);
    }

    .is-stopped,
    .is-stopped:hover,
    .is-stopped.is-open {
        border-radius: var(--radius-full);
        background-color: var(--color-error-bg);
        box-shadow: inset 0 0 0 1px var(--color-error-border);
        color: var(--color-error-text);
    }

    .action-label {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
</style>
