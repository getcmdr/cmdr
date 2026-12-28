<script lang="ts">
    /**
     * The pane's location bar: the volume button, the path's clickable segments (fitted to the
     * bar's width), a share list's account chip or the Servers list's row menu, the drive status
     * button, and the repo chip.
     *
     * ❗ The status button sits at the right end, so its words grow leftward out of the path's own
     * room: the volume's name, the start of the path, and the repo chip never move for them.
     *
     * It owns its DOM and the path's display pipeline (display path → segments → click targets →
     * width fit) and writes no pane state: every action goes out through a callback, and FilePane
     * reaches the menus and the focus entry through the `LocationBarAPI` exports.
     */
    import type { FileEntry } from '../../types'
    import { onDestroy } from 'svelte'
    import type { BarMenuChange, VolumeChangePayload, VolumeBreadcrumbAPI, RowMenuHostAPI } from '../types'
    import type { VolumeKind } from '../volume/volume-capabilities'
    import type { RepoInfo } from '../../git/git-store.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getVolumes } from '#lib/stores/volume-store.svelte.js'
    import { shownSeparator } from '#lib/path/grammar.js'
    import VolumeBreadcrumb from '../../navigation/VolumeBreadcrumb.svelte'
    import BreadcrumbPath from '../../navigation/BreadcrumbPath.svelte'
    import DriveStatusButton from '../../navigation/DriveStatusButton.svelte'
    import { createDriveStatuses } from '../../navigation/drive-statuses.svelte'
    import { paneVolumeOf } from '../../navigation/pane-volume'
    import type { PaneOnVolume } from '../../navigation/connection-fixes'
    import { splitPathSegments } from '../../navigation/path-segments'
    import { enrichBreadcrumbSegments } from '../../navigation/breadcrumb-navigation'
    import RepoChip from '../../git/RepoChip.svelte'
    import ShareListAccountChip from '../../network/ShareListAccountChip.svelte'
    import ServersListRowMenu from '../../network/ServersListRowMenu.svelte'
    import { explorerState } from '../explorer-state.svelte'
    import { breadcrumbDisplayPath } from './breadcrumb-bar'
    import { focusPaneChrome } from './pane-chrome'

    interface Props {
        paneId: 'left' | 'right'
        volumeId: string
        /** The pane volume's mount point, or `/` for the root volume. */
        volumePath: string
        currentPath: string
        /** The user's home dir, or `''` before it resolves on mount. */
        userHomePath: string
        /** The volume the pane is on (`navigation/pane-volume-state.svelte.ts`). */
        containingVolumeId: string | null
        kind: VolumeKind
        /** The snapshot's friendly label, on a search-results pane. */
        searchLabel: string | undefined
        /** The repo the pane stands in, when the repo chip shows. */
        repoChipInfo: RepoInfo | null
        onVolumeChange: (change: VolumeChangePayload) => void
        onSwitchPane: () => void
        onContextMenu: (event: MouseEvent) => void
        onSegmentClick: (target: string) => void
        /** A share list's account chip signed in or out, so the list lists again. */
        onListed: () => void
        /** A share list's or the Servers list's row menu opened a row. */
        onOpenRow: (entry: FileEntry) => void
    }

    const {
        paneId,
        volumeId,
        volumePath,
        currentPath,
        userHomePath,
        containingVolumeId,
        kind,
        searchLabel,
        repoChipInfo,
        onVolumeChange,
        onSwitchPane,
        onContextMenu,
        onSegmentClick,
        onListed,
        onOpenRow,
    }: Props = $props()

    let headerEl: HTMLElement | undefined = $state()
    let volumeBreadcrumbRef: VolumeBreadcrumbAPI | undefined = $state()
    let rowMenuHostRef: RowMenuHostAPI | undefined = $state()

    const isSearchResultsView = $derived(kind === 'search-results')

    // The path shown after the volume name (`~`-folded, volume-relative, MTP
    // form, or the snapshot label). Pure derivation in `breadcrumb-bar.ts`.
    const breadcrumbDisplayPathValue = $derived(
        breadcrumbDisplayPath({
            currentPath,
            volumeId,
            volumePath,
            userHomePath,
            isSearchResultsView,
            searchLabel,
        }),
    )

    // Segmented form of the breadcrumb path so we can color anything inside
    // a `.git/...` portal with the git-portal token. Pure derivation; the
    // helper is unit-tested in `path-segments.test.ts`.
    //
    // For search-results panes the displayPath is the snapshot label
    // (e.g. `*.pdf` or `/some/regex/`), not a real filesystem path. We render
    // it as a single segment so a regex label containing `/` doesn't get
    // broken up into path-style segments with separator glyphs.
    const breadcrumbSegments = $derived(
        isSearchResultsView
            ? [{ text: breadcrumbDisplayPathValue, gitPortal: false }]
            : splitPathSegments(breadcrumbDisplayPathValue),
    )

    // Each segment enriched with a navigation `target` (null when not clickable)
    // and a friendly `displayPath` for the tooltip. Clicking a clickable segment
    // navigates to that ancestor via the normal pane nav (history + errors).
    // Pure logic lives in `breadcrumb-navigation.ts` (unit-tested).
    const clickableBreadcrumbSegments = $derived(
        enrichBreadcrumbSegments(breadcrumbSegments, {
            volumeId,
            volumePath,
            currentPath,
            userHomePath,
            isSearchResults: isSearchResultsView,
        }),
    )

    // What sits between the names: `\` for a Windows local path, `/` everywhere else.
    const breadcrumbSeparator = $derived(shownSeparator(currentPath))

    const noteAccountMenu = (change: Omit<BarMenuChange, 'menu'>): void => {
        volumeBreadcrumbRef?.noteBarMenu({ menu: 'account', ...change })
    }
    const noteStatusMenu = (change: Omit<BarMenuChange, 'menu'>): void => {
        volumeBreadcrumbRef?.noteBarMenu({ menu: 'status', ...change })
    }

    /** The volume the pane is on, or none on the Servers list, a share list, and search results. */
    const volume = $derived(
        volumeId === 'network' || isSearchResultsView
            ? undefined
            : paneVolumeOf(getVolumes(), volumeId, currentPath, containingVolumeId),
    )
    const statuses = createDriveStatuses({ getVolumes, getActiveVolume: () => volume })
    onDestroy(() => {
        statuses.destroy()
    })

    /** This pane, for a fix that has to put it somewhere. */
    const pane: PaneOnVolume = {
        getVolumeId: () => volumeId,
        getVolumePath: () => volumePath,
        getCurrentPath: () => currentPath,
        enter: (change) => {
            onVolumeChange(change)
        },
    }

    /**
     * At or under this content width the status button drops its words, and the path keeps the room.
     * Measured, ❌ not an `@container` query: that needs Safari 16 and Cmdr's floor is Safari 15.
     */
    const NARROW_BAR_PX = 360
    let barWidth = $state(0)
    // 0 is "not measured yet", not "narrower than everything".
    const narrow = $derived(barWidth > 0 && barWidth <= NARROW_BAR_PX)

    export function toggleVolumeChooser(): void {
        volumeBreadcrumbRef?.toggleVolumeChooser()
    }

    export function openVolumeChooser(): void {
        volumeBreadcrumbRef?.openVolumeChooser()
    }

    export function toggleFavoritesMenu(): void {
        volumeBreadcrumbRef?.toggleFavoritesMenu()
    }

    export function isHeaderMenuOpen(): boolean {
        return volumeBreadcrumbRef?.isHeaderMenuOpen() ?? false
    }

    export function closeHeaderMenu(): void {
        volumeBreadcrumbRef?.closeHeaderMenu()
    }

    /** Opens a share list's or the Servers list's row menu; a no-op on any other kind. */
    export function openRowMenu(entry: FileEntry, anchor: { x: number; y: number } | null | undefined): void {
        void rowMenuHostRef?.openRowMenu(entry, anchor)
    }

    /** Focuses the bar's first control (the volume button); false before it mounts. */
    export function focusControls(): boolean {
        return headerEl ? focusPaneChrome(headerEl) : false
    }
</script>

<!-- Pane chrome: ←/→ walk its controls, Escape goes back to the list (`pane-chrome.ts`). The
     toolbar itself takes no focus; its controls do. -->
<!-- svelte-ignore a11y_interactive_supports_focus -->
<div
    class="header type-small"
    bind:this={headerEl}
    bind:clientWidth={barWidth}
    oncontextmenu={onContextMenu}
    role="toolbar"
    aria-label={tString('fileExplorer.pane.locationBarAriaLabel')}
    data-pane-chrome
>
    <VolumeBreadcrumb
        bind:this={volumeBreadcrumbRef}
        {paneId}
        {volumeId}
        {currentPath}
        {containingVolumeId}
        {statuses}
        {onVolumeChange}
        {onSwitchPane}
    />
    <!-- Fitted to the bar's width: a segment that doesn't fit shows its start and end around a
         middle `…` (`breadcrumb-fit.ts`), so no segment drops off the end. -->
    <BreadcrumbPath segments={clickableBreadcrumbSegments} separator={breadcrumbSeparator} {onSegmentClick} />
    {#if kind === 'share-list'}
        <ShareListAccountChip bind:this={rowMenuHostRef} path={currentPath} {onListed} onOpenChange={noteAccountMenu} onOpenShare={onOpenRow} />
    {:else if kind === 'network'}
        <ServersListRowMenu bind:this={rowMenuHostRef} onOpenChange={noteAccountMenu} {onOpenRow} />
    {/if}
    {#if volume}
        <DriveStatusButton
            {volume}
            {statuses}
            compact={narrow}
            {pane}
            isFocused={() => explorerState.getFocusedPane() === paneId}
            onOpenChange={noteStatusMenu}
        />
    {/if}
    {#if repoChipInfo}
        <RepoChip info={repoChipInfo} />
    {/if}
</div>

<style>
    .header {
        /* Generous above, tighter below: the strip reads as its own band without
           drifting away from the column header it sits on. Horizontal stays
           `--spacing-sm`, matching the list gutter. */
        padding: var(--spacing-sm) var(--spacing-sm) var(--spacing-xs);
        background-color: var(--color-bg-secondary);
        white-space: nowrap;
        display: flex;
        align-items: center;
    }
</style>
