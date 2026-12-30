<script lang="ts">
    import type { ColumnWidthsState } from '../views/full-list-column-widths'
    import type { ColumnOrder, ToggleableColumn, VisibleColumns } from '../views/full-list-column-model'
    import { onDestroy, onMount, tick, untrack } from 'svelte'
    import { dependOn } from '#lib/utils/reactivity.js'
    import type {
        FileEntry,
        NetworkHost,
        SelectPayload,
        SortColumn,
        SortOrder,
        ResortResult,
        VisibleRangePayload,
    } from '../types'
    import type { Initiator } from '#lib/tauri-commands/index.js'
    import {
        getArchiveSetFirstPart,
        probeSfxArchive,
        cancelSfxProbe,
        linkTargetIsDir,
        archiveWritability,
        getHomeFolder,
        refreshListingIndexSizes,
        type ListingIndexSizesChanged,
        type Location,
        onListingProgress,
        type TopFolderParent,
        updateMenuContext,
        updateServicesSelection,
    } from '#lib/tauri-commands/index.js'
    import { createTypeToJumpController } from './type-to-jump/type-to-jump-controller.svelte'
    import PaneBadges from './type-to-jump/PaneBadges.svelte'
    import { createPaneTagFilter } from './type-to-jump/pane-tag-filter.svelte'
    import type { TagFilterOpening } from './dialogs/tag-filter-slot.svelte'
    import { takeTypedPattern as takeTypedPatternFrom } from './type-to-jump/typed-pattern'
    import { createQuickFilterController } from './type-to-jump/quick-filter-controller.svelte'
    import { createListingUpdateQueue } from './listing/listing-update-queue'
    import { maybeShowQuickFilterIntro } from './type-to-jump/quick-filter-intro'
    import { createQuickFilterSession } from './type-to-jump/quick-filter-session.svelte'
    import { createQuickFilterTyping } from './type-to-jump/quick-filter-typing'
    import { maybeShowQuickFilterTypingHint } from './type-to-jump/quick-filter-typing-hint'
    import type { ViewMode } from '#lib/app-status-store.js'
    import type { CommandId } from '#lib/commands/index.js'

    import FullList from '../views/FullList.svelte'
    import BriefList from '../views/BriefList.svelte'
    import SelectionInfo from '../selection/SelectionInfo.svelte'
    import LoadingIcon from '#lib/ui/LoadingIcon.svelte'
    import { createGitBrowserSync } from '../git/git-browser-sync.svelte'
    import { createListingLoader } from './listing/listing-loader'
    import type { PaneStall } from './listing/listing-loader-types'
    import { paneWantsTags } from './tags-wanted'
    import { lastName } from '#lib/path/grammar.js'
    import { hasCapability } from '#lib/platform/index.js'
    import { setListingWants } from '#lib/tauri-commands/index.js'
    import { createListingPresentation, LISTING_LOADING_DELAY_MS } from './listing/listing-presentation.svelte'
    import { createSortHold } from './sorting/sort-hold.svelte'
    import { createSmbViewState } from './connect/smb-view-state.svelte'
    import { createVolumeSpace } from './volume/volume-space.svelte'
    import SmbLinkConsentDialog from '../network/SmbLinkConsentDialog.svelte'
    import ErrorPane from './alt-views/ErrorPane.svelte'
    import ListingStalledView from './alt-views/ListingStalledView.svelte'
    import type { ServerToAdd } from '../network/nfs-mount-refusal'
    import type { ListingError, ListingPhase, PaneSelection } from '#lib/ipc/bindings.js'
    import { renderListingError } from '#lib/error-messages/listing-error.js'
    import VolumeUnreachableBanner from './alt-views/VolumeUnreachableBanner.svelte'
    import SearchResultsView from './search-results/SearchResultsView.svelte'
    import type {
        CancelLoadingPayload,
        HistoryCursorTarget,
        PaneViewKind,
        SearchResultsViewAPI,
        SwapState,
        VolumeChangePayload,
    } from './types'
    import { paneFooterVisibility } from './chrome/pane-footer'
    import { listWordsFor, trailingRowFor } from './servers/list-kind-words'
    import NetworkOffNote from './servers/NetworkOffNote.svelte'
    import PaneNote from './chrome/PaneNote.svelte'
    import { unlistedFilesText } from './listing/unlisted-files-text'
    import { createTrailingRowPane } from './servers/trailing-row-pane'
    import { getMutationTick, getSnapshot, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
    import RemoteConnectView from './alt-views/RemoteConnectView.svelte'
    import { createPlaceConnect, type PlaceConnectDeps } from './connect/place-connect.svelte'
    import { createLiveRetry } from './connect/live-retry.svelte'
    import { createPaneVolumeState } from '../navigation/pane-volume-state.svelte'
    import { answersNow } from '../navigation/connection-state'
    import { placeRootOf } from '#lib/servers/open-sign-in.js'
    import { serverAddressOf } from '#lib/servers/server-path-utils.js'
    import { createDeviceConnect } from './connect/device-connect.svelte'
    import AdbHint from '#lib/adb/AdbHint.svelte'
    import { createSelectionState } from '../selection/selection-state.svelte'
    import { createPaneMcpSync, paneListingOf } from './mcp/pane-mcp-sync.svelte'
    import { initListingDiffSync } from './listing/listing-diff-sync.svelte'
    import { createPaneRowState } from './listing/pane-row-state'
    import { createOperationHold, type OperationHold } from './file-operations/operation-hold.svelte'
    import { toBackendSelection, toFrontendSelection } from '../selection/backend-selection'
    import { createRenameState } from '../rename/rename-state.svelte'
    import { type ListingDirectorySortMode } from '#lib/settings/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { createRenameFlow, type RenameAsMoveRequest } from '../rename/rename-flow.svelte'
    import ExtensionChangeDialog from '../rename/ExtensionChangeDialog.svelte'
    import RenameConflictDialog from '../rename/RenameConflictDialog.svelte'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { createDebounce, createThrottle } from '#lib/utils/timing.js'
    import { servicesSelectionForPane } from '../selection/services-selection'

    const log = getAppLogger('fileExplorer')
    import { volumeScheme } from '#lib/volume-scheme.js'
    import { getPaneTintBg, getPaneTintName } from './volume/volume-tint.svelte'
    import { createCursorNavKeys } from './input/cursor-nav-keys'
    import { typingFilters } from './type-to-jump/type-to-jump-keys'
    import { createSearchPaneKeys } from './input/search-pane-keys'
    import { computeHasParent, effectiveVolumeRootFor, isRoutedKind } from './listing/has-parent'
    import { applyBesideOverlayRows } from './listing/overlay-rows'
    import { firstSelectedIndex } from '../selection/first-selected-index'
    import { sameKindIndices, sameKindTargetFor } from '../selection/select-same-kind'
    import { cursorRowAnchor } from './input/context-menu-anchor'
    import { publishSameKindTarget } from '../selection/same-kind-target.svelte'
    import { capabilitiesForPane, paneFolderIsPolledForDeletion, paneRowsAreOsVisible } from './volume/volume-capabilities'
    import { createEnterMenu } from './opening/enter-menu.svelte'
    import Menu from '#lib/ui/Menu.svelte'
    import OpenWithMenu from './opening/OpenWithMenu.svelte'
    import { readOpenWithRows } from './opening/open-with-rows'
    import { type CanonicalPath, parentOf, toCanonical } from '#lib/path/canonical.js'
    import { getVolumes as getStoreVolumes } from '#lib/stores/volume-store.svelte.js'
    import type { UnreachableState } from '../tabs/tab-types'
    import { folderTabLocation, type FolderTabRequest } from '../tabs/open-folder-in-tab'
    import {
        getSpaceCalculatesFolderSize,
        getTypeToJumpMode,
        getTypeToJumpResetDelay,
        getQuickFilterTypingWindow,
        getShowTags,
    } from '#lib/settings/reactive-settings.svelte.js'
    import { createRowOverlays } from './listing/row-overlays.svelte'
    import { createSelectionInfoFeed } from '../selection/selection-info-feed.svelte'
    import type { CursorReadOptions } from './listing/pressed-rows'
    import { createPaneKeyRouter } from './input/pane-key-router'
    import {
        createEntryActivation,
        type CursorItemDescription,
        type ToolOpenAnswer,
        type ToolOpenGate,
    } from './opening/entry-activation'
    import { openDiskImageInApp } from './opening/open-disk-image-in-app'
    import { createSelectionOpen } from './opening/selection-open'
    import { readSelectedEntries } from './opening/selected-entries'
    import { readViewerSelection as readViewerSelectionOf, type ViewerSelection } from './opening/viewer-selection'
    import { createPanePointer } from './input/pane-pointer'
    import { contextMenuSelectionSizeBytes } from '../selection/context-menu-target'
    import { createBreadcrumbHandlers } from './chrome/breadcrumb-bar'
    import LocationBar from './chrome/LocationBar.svelte'
    import DiskUsageBar from './chrome/DiskUsageBar.svelte'
    import { createDeletedDirPoll } from './listing/deleted-dir-poll'
    import { fetchEntriesSnapshot, fetchSelectedNames } from '../selection/entries-snapshot'
    import { resolveInitialPathAction, shouldReloadAfterReachable } from './listing/path-sync'
    import { createHiddenFilesResync } from './listing/hidden-files-resync'
    import { countFolderOnSpace as countFolderOnSpaceAt } from './listing/folder-size-count'
    import { createTopFolderParentPane } from './navigate/top-folder-parent-pane.svelte'
    import { createShareListPane } from './servers/share-list-pane.svelte'
    import type { ShareToMount } from './servers/share-list-arrival.svelte'
    import { createServersListPane } from './servers/servers-list-pane.svelte'
    import { queueLanding, takeLanding } from './navigate/restored-landing.svelte'
    import { createMtpDisconnectWatch } from './listing/mtp-disconnect-watch.svelte'
    import { createSnapshotSelectionSync } from './search-results/snapshot-selection-sync.svelte'
    import { createHistoryCursorSync } from './navigate/history-cursor-sync.svelte'
    import type { CursorReading } from '../navigation/history-cursor'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import { createPaneLocationAnnouncer, paneArrivalMessage, paneLocationLabel } from './pane-location-announcer.svelte'
    import type { TabId } from '../tabs/tab-types'
    import { createPaneStatusAnnouncer } from './pane-status-announcer.svelte'

    interface Props {
        initialPath: string
        paneId?: 'left' | 'right'
        /** The tab this pane shows. The host remounts the pane for another one. */
        tabId?: TabId
        volumeId?: string
        volumePath?: string
        volumeName?: string
        isFocused?: boolean
        showHiddenFiles?: boolean
        viewMode?: ViewMode
        /** The tab's Full-view column widths (`views/full-list-column-widths.ts`). */
        columnWidths?: ColumnWidthsState
        /** Makes `next` the tab's column widths (and saves the tab). */
        onColumnWidthsChange?: (next: ColumnWidthsState) => void
        /** The tab's toggled-on Full-view columns (`views/full-list-column-model.ts`). */
        visibleColumns?: VisibleColumns
        /** Makes `next` the tab's visible columns (and saves the tab). */
        onVisibleColumnsChange?: (next: VisibleColumns) => void
        /** The tab's Full-view column order (`views/full-list-column-model.ts`). */
        columnOrder?: ColumnOrder
        /** Makes `next` the tab's column order (and saves the tab). */
        onColumnOrderChange?: (next: ColumnOrder) => void
        sortBy?: SortColumn
        sortOrder?: SortOrder
        /** The pane's folder keeps that sort, whatever the tab sorts by (`sorting/folder-sort-pins.svelte.ts`). */
        sortPinned?: boolean
        /** The sort a folder opens in here, for a listing that starts before the pane is there. */
        getSortAt?: (folder: Location) => PaneSort
        /** The rows landed in another order than `sortBy` / `sortOrder` now say. */
        onSortOutdated?: () => void
        directorySortMode?: ListingDirectorySortMode
        onPathChange?: (path: string) => void
        /**
         * The listing landed on the volume's own spelling of the pane's path (a
         * typed, restored, or kernel-mount-carried path an SMB share stores
         * another way). The parent re-spells the tab and its history in place.
         */
        onStoredSpelling?: (spelling: { from: string; to: string }) => void
        /** Where the cursor sits, for the current history entry to remember (`history-cursor-sync.svelte.ts`). */
        onCursorReading?: (reading: CursorReading) => void
        onVolumeChange?: (change: VolumeChangePayload) => void
        /**
         * Go to an already-resolved `Location` (volume id + path). Used when a row
         * on the search-results pane opens a real entry: the pane resolves the
         * entry's volume, then bubbles it here so `navigate()` switches volumes and
         * lands on the right one. Distinct from `onVolumeChange` (deliberate volume
         * (re)select): `onGoToLocation` is the go-to-a-location intent and carries
         * no `volumePath` (the switch arm resolves it via `getVolumePathById`).
         */
        onGoToLocation?: (location: Location) => void
        /** Open a folder row in a new tab of this pane (its right-click menu, a middle click; #160). */
        onOpenInNewTab?: (request: FolderTabRequest) => void
        onSortChange?: (column: SortColumn) => void
        /** Opens the header's Sort by popup over this pane: at `anchor`, or at the pointer when `null`. */
        onSortMenu?: OpenSortMenu
        onRequestFocus?: () => void
        /** Tab in this pane's open volume switcher hands the switcher to the other pane. */
        onSwitchVolumeChooserPane?: () => void
        /** The Filter badge was clicked: open or close "Filter by tag…" on this pane. */
        onToggleTagFilter?: () => void
        /** Escape during a load: the parent puts the pane back on what it last showed */
        onCancelLoading?: (cancelled: CancelLoadingPayload) => void
        /** Called when MTP connection fails fatally (device disconnected, timeout) - parent should fall back to previous volume */
        onMtpFatalError?: (error: string) => void
        /**
         * A locked container needs its password even to browse it: bubble the
         * browse-time prompt request to the parent (which owns the dialog state).
         * `retry` re-lists the same directory after the password is in.
         */
        onNeedsPassword?: (info: BrowseUnlockRequest) => void
        /** Volume resolution timed out for this tab: show banner instead of file list */
        unreachable?: UnreachableState | null
        /** Called when user clicks "Retry" on the unreachable banner */
        onRetryUnreachable?: () => void
        /** Called when user clicks "Open home folder" on the unreachable banner or the error screen */
        onOpenHome?: () => void
        /**
         * "Connect through Servers" on an NFS server-refusal screen: this pane to the Servers
         * list, and the add sheet on the server the mount table named (`null`: none).
         */
        onConnectThroughServers?: (server: ServerToAdd | null) => void
        /**
         * Whether this pane's active tab can walk back in history. Drives the error
         * screen's "Go back" button, which stays hidden when `nav.back` would no-op
         * (a first-paint error: history isn't persisted across sessions).
         */
        canGoBack?: boolean
        /** Finds where a server picked without naming a folder opens (`navigate/opening-path.ts`). */
        openingPath?: PlaceConnectDeps['openingPath']
        /** Called when user clicks "Go back" on the error screen */
        onGoBack?: () => void
        /**
         * Bubbles a high-level command id out of the pane. Used by the Selection
         * dialog's `+` / `-` shortcuts so the parent route can dispatch via the
         * unified command-dispatch path without FilePane importing it. Receives
         * a `CommandId` (`'selection.selectFiles'` / `'selection.deselectFiles'`).
         */
        onCommand?: (commandId: CommandId) => void
        /** Reveals a snapshot result through the coordinator's navigation transaction. */
        onRevealSearchResult?: (path: string) => void
        /** Opens the Move dialog for a rename that copies too much to start unasked. */
        onConfirmRenameAsMove?: (request: RenameAsMoveRequest) => void
        /** Asks the home-folder guard before a folder's rename editor opens (`home-folder-guard.ts`). */
        passesHomeFolderGuard?: (target: { path: string; volumeId: string; initiator: Initiator }) => Promise<boolean>
    }

    const {
        initialPath,
        paneId = 'left',
        tabId,
        volumeId = 'root',
        volumePath = '/',
        volumeName,
        isFocused = false,
        showHiddenFiles = false,
        viewMode = 'full',
        columnWidths,
        onColumnWidthsChange,
        visibleColumns,
        columnOrder,
        onColumnOrderChange,
        onVisibleColumnsChange,
        sortBy = 'name',
        sortOrder = 'ascending',
        sortPinned = false,
        getSortAt,
        onSortOutdated,
        directorySortMode = 'likeFiles',
        onPathChange,
        onStoredSpelling,
        onCursorReading,
        onVolumeChange,
        onGoToLocation,
        onOpenInNewTab,
        onSortChange,
        onSortMenu,
        onRequestFocus,
        onSwitchVolumeChooserPane,
        onToggleTagFilter,
        onCancelLoading,
        onMtpFatalError,
        onNeedsPassword,
        unreachable = null,
        onRetryUnreachable,
        onOpenHome,
        onConnectThroughServers,
        canGoBack = false,
        openingPath,
        onGoBack,
        onCommand,
        onRevealSearchResult,
        onConfirmRenameAsMove,
        passesHomeFolderGuard,
    }: Props = $props()

    let currentPath = $state(untrack(() => initialPath))
    /** Where a drag from this pane's list starts (`../drag/drag-drop.ts`). */
    const sourceTab = $derived(tabId === undefined ? undefined : { paneId, tabId })

    /**
     * Takes `to`, the volume's own spelling of the directory this pane shows, as
     * the pane's path. `currentPath` first, in the same tick as the parent's
     * re-spell, so the `initialPath` effect sees the two agree and doesn't reload.
     */
    function adoptStoredPath(to: string): void {
        const from = currentPath
        if (from === to) return
        currentPath = to
        onStoredSpelling?.({ from, to })
    }

    // New architecture: store listingId and totalCount, not files. These lifecycle
    // slots are written primarily by the listing loader (`listing-loader.ts`,
    // via injected setters) but read by many non-loader concerns, so they stay here.
    let listingId = $state('')
    /** The volume `listingId` was listed on: `listing-presentation.svelte.ts` paints no rows from another. */
    let listingVolumeId = $state('')
    let totalCount = $state(0)
    // Hidden items an empty pane hides, for its empty state; zero whenever it shows rows or hidden files.
    let hiddenCount = $state(0)
    // Files the pane's archive holds and can't show, for the line above the list; zero outside an archive.
    let unlistedCount = $state(0)
    // The column the listing's rows are in (the requested one, or Modified for a date the volume doesn't record).
    // Written only with the rows it describes; never persisted. `getEffectiveSortBy` answers a snapshot pane's own.
    let effectiveSortBy = $state<SortColumn | null>(null)
    let loading = $state(true)
    let error = $state<string | null>(null)
    /** The typed error the listing ended in, off the wire. */
    let listingError = $state<ListingError | null>(null)
    /** Its words, rendered where they're shown, ❌ never kept: an error screen follows a language switch. */
    const friendlyError = $derived(listingError && renderListingError(listingError))
    /** The volume `listingError` came from: `live-retry.svelte.ts` retries only that volume's. */
    let listingErrorVolumeId = $state<string | null>(null)
    /** The sign-in the error screen's button is asking about, while its dialog is up. */
    let linkConsentPair = $state<{ server: string; target: string } | null>(null)

    let cursorIndex = $state(0)

    // Selection state (extracted to selection-state.svelte.ts)
    const selection = createSelectionState({
        onChanged: () => {
            debouncedSyncMcp.call()
            // The exact signal: it fires once per real selection mutation, which a
            // `$effect` on `selectedIndices.size` would miss when a gesture swaps
            // WHICH rows are selected without changing how many.
            debouncedServicesSelection.call()
        },
        // A kind's trailing action row is no entry: the cursor reaches it, no gesture selects it.
        getSelectableEnd: () => trailing.selectableEnd(),
    })

    // Operation snapshot: tracks which files were selected when an operation started,
    // so the diff handler can adjust selection as files disappear.
    const operationHold = createOperationHold({ invalidateWork: () => { rowState.invalidateWork() } })
    const rowState = createPaneRowState({ getListingId: () => listingId, getLoading: () => loading,
        getOperationActive: () => operationHold.names !== null || renameFlow.pendingCursorName !== null,
        getIncludeHidden: () => includeHidden, onReconfigure: () => { renameFlow.pendingCursorName = null },
        getHasParent: () => hasParent, getResultRows: () => searchSnapshot?.entries })
    // The outside conditions `rowState.isReady` reads live here as `$state`, so a change to any
    // of them may settle the rows: tell row-state, which answers whoever waits (`whenReady`).
    $effect(() => {
        dependOn(loading, listingId, operationHold.names, renameFlow.pendingCursorName, includeHidden)
        rowState.recheck()
    })

    // Read the reset delay live so moving the Settings slider affects the next keystroke.
    const jump = createTypeToJumpController({
        getResetMs: () => getTypeToJumpResetDelay(),
        getListingId: () => listingId,
        getLoading: () => loading,
        getHasBackendListing: () => caps.hasBackendListing,
        getIncludeHidden: () => includeHidden,
        getHasParent: () => hasParent,
        setCursorIndex: (index: number) => void setCursorIndex(index),
        onSyncMcp: () => { debouncedSyncMcp.call(); },
    })

    // Backend filtering shares the pane's revision gate with sort and visibility.
    const runListingUpdate = createListingUpdateQueue()
    const quickFilter = createQuickFilterController({
        rowState,
        runListingUpdate,
        getListingId: () => listingId,
        getLoading: () => loading,
        getHasBackendListing: () => caps.hasBackendListing,
        getIncludeHidden: () => includeHidden,
        getHasParent: () => hasParent,
        getCursorFilename: () => selectionInfo.entry?.name,
        getSelectedIndices: () => selection.getSelectedIndices(),
        tags: { canFilterByTag: () => tagFilter.canFilterByTag(), ready: (onCancel) => tagFilter.ready(onCancel) },
        apply: ({ totalCount: count, hiddenCount: hidden, cursorIndex: cursor, selectedIndices }) => {
            // Diffs numbered up to the switch speak the old rows; the refetch below holds them.
            totalCount = count
            hiddenCount = hidden
            selection.setSelectedIndices(selectedIndices)
            cacheGeneration++
            void setCursorIndex(cursor)
            void selectionInfo.fetchStats()
            debouncedSyncMcp.call()
        },
    })

    // Whether the person is still typing, so Space types a space or selects (`quick-filter-typing.ts`).
    const filterTyping = createQuickFilterTyping({ getWindowMs: getQuickFilterTypingWindow })
    const quickFilterSession = createQuickFilterSession({
        filter: quickFilter,
        jump,
        announce: (message) => { announcer?.announce(message) },
        onPlainFilterStarted: maybeShowQuickFilterIntro,
        typing: filterTyping,
    })
    const tagFilter = createPaneTagFilter({
        getListingId: () => listingId,
        getVolumeId: () => volumeId,
        getCurrentPath: () => currentPath,
        getIncludeHidden: () => includeHidden,
        getRowsVersion: () => [cacheGeneration, softRefreshTick, totalCount],
        subscribeProgress: (listener) => onListingProgress(listener),
        filter: quickFilter,
        getSessionKind: () => quickFilterSession.kind,
    })

    const rename = createRenameState(() => { renameFlow.cancelRename() })

    // The streaming loader reads pane lifecycle state through deferred accessors.
    // Whether this pane wants its listing's Finder tags read: the Tags column, Name's dots, or a tags sort. The backend sweeps only while this is true, and the open carries it.
    const wantsTagsFor = (column: SortColumn) =>
        paneWantsTags({
            colorTags: hasCapability('colorTags'),
            viewMode,
            tagsColumnShown: visibleColumns?.has('tags') ?? false,
            showTagsSetting: getShowTags(),
            sortBy: column,
            filtersByTag: tagFilter.wantsTags,
        })
    const wantsTags = $derived(wantsTagsFor(sortBy))
    // Later changes, once the listing exists (a listing that's still loading carries the open's).
    $effect(() => {
        const wants = wantsTags
        if (listingId && !loading) {
            const id = listingId
            untrack(() => {
                void setListingWants(id, { tags: wants }).catch(() => {})
            })
        }
    })

    const loader = createListingLoader({
        paneId,
        getVolumeId: () => volumeId,
        getVolumePath: () => volumePath,
        // Read at walk-up time, long after `currentVolumeInfo` (declared below) exists.
        getConnectionState: () => currentVolumeInfo?.connectionState,
        getCurrentPath: () => currentPath,
        setCurrentPath: (path) => {
            currentPath = path
        },
        getCanonicalPath: () => canonicalPath,
        getIncludeHidden: () => includeHidden,
        getSortFor: (path) => getSortAt?.({ volumeId, path }) ?? { sortBy, sortOrder },
        onSortOutdated: () => onSortOutdated?.(),
        getDirectorySortMode: () => directorySortMode,
        getCaps: () => caps,
        getHasParent: () => hasParent,
        getIsMtpView: () => isMtpView,
        getViewMode: () => viewMode,
        getWantsTags: wantsTagsFor,
        getBriefListRef: () => briefListRef,
        getFullListRef: () => fullListRef,
        getListingId: () => listingId,
        setListingId: (id) => {
            rowState.reset()
            operationHold.drop()
            listingId = id
            // Set as a listing starts or is adopted, both after the pane's volume moved.
            listingVolumeId = id ? volumeId : ''
        },
        getLoading: () => loading,
        setLoading: (value) => {
            loading = value
            if (!value) rowState.initialize()
        },
        getTotalCount: () => totalCount,
        setTotalCount: (count) => {
            totalCount = count
        },
        getHiddenCount: () => hiddenCount,
        setHiddenCount: (count) => {
            hiddenCount = count
        },
        getUnlistedCount: () => unlistedCount,
        setUnlistedCount: (count) => {
            unlistedCount = count
        },
        getEffectiveSortBy: () => effectiveSortBy,
        setEffectiveSortBy: (column) => {
            effectiveSortBy = column
        },
        getLastSequence: rowState.getSequence,
        setLastSequence: (sequence) => {
            rowState.setSequence(sequence)
        },
        setError: (value) => {
            error = value
        },
        setListingError: (value) => {
            listingError = value
            // A late error of a superseded load never lands here (the loader drops it), so this is the load's volume.
            listingErrorVolumeId = value ? volumeId : null
        },
        setOpeningFolder: (value) => {
            openingFolder = value
        },
        setStalled: (value) => {
            stalled = value
        },
        setLoadingCount: (count) => {
            loadingCount = count
        },
        setLoadingPhase: (phase) => {
            loadingPhase = phase
        },
        setFinalizingCount: (count) => {
            finalizingCount = count
        },
        setVolumeRootFromEvent: (root) => {
            volumeRootFromEvent = root
        },
        noteListingTop: (top) => {
            topParent.note(top)
        },
        getCursorIndex: () => cursorIndex,
        getCursorName: () => selectionInfo.entry?.name,
        setCursorIndexRaw: (index) => {
            cursorIndex = index
        },
        takeHistoryCursor: (path) => historyCursor.takeForLoad(path),
        clearEntryUnderCursor: () => {
            selectionInfo.clearEntry()
        },
        clearSyncStatusMap: () => {
            overlays.clearSyncStatusMap()
        },
        clearIndexStatusMap: () => {
            overlays.clearIndexStatusMap()
        },
        clearFolderCoverageMap: () => {
            overlays.clearFolderCoverageMap()
        },
        clearSyncRetryTimer: () => {
            overlays.clearSyncRetryTimer()
        },
        bumpCacheGeneration: () => {
            cacheGeneration++
        },
        selection,
        renameCancel: () => { rename.cancel(); },
        renameForgetChainReports: () => { renameFlow.forgetChainReports(); },
        jumpClear: () => { jump.clear(); },
        syncMcp: () => {
            debouncedSyncMcp.call()
        },
        fetchEntryUnderCursor: () => void selectionInfo.fetchEntry(),
        fetchListingStats: () => void selectionInfo.fetchStats(),
        onPathChange: (path) => {
            onPathChange?.(path)
            shareList.landed(path)
        },
        adoptStoredPath,
        onVolumeChange: (change) => onVolumeChange?.(change),
        onMtpFatalError: (message) => onMtpFatalError?.(message),
        onCancelLoading: (cancelled) => onCancelLoading?.(cancelled),
        onNeedsPassword: (info) => onNeedsPassword?.(info),
    })

    // Keep the last settled rows through a sub-100 ms navigation. The list
    // props switch to the new listing only once it lands, and both list caches
    // replace their visible window atomically at that point.
    const listingPresentation = createListingPresentation({
        getListingId: () => listingId,
        getTotalCount: () => effectiveTotalCount,
        getHiddenCount: () => hiddenCount,
        getUnlistedCount: () => unlistedCount,
        getLoading: () => loading,
        // A `..` out of a server's top folder (a share, a place, a bucket, a share list) is no drop target.
        getParentRow: () => ({
            hasParent,
            parentPath: hasParent && canonicalPath && !topParent.leadsOutHere ? parentOf(canonicalPath) : '',
        }),
        getEffectiveSortBy: () => effectiveSortBy,
        getVolumeId: () => volumeId,
        getListingVolumeId: () => listingVolumeId,
    })
    /** A load past the grace period: the list's rows give way to `LoadingIcon`, its header stays. */
    const showLoadingView = $derived(loading && listingPresentation.showLoading)
    /**
     * A re-sort waiting for the backend to read every row's tags ("Reading tags…", `sorting/sort-hold.svelte.ts`).
     * The settled rows stay under the same cover a load uses; Escape cancels it.
     */
    const sortHold = createSortHold({ subscribe: (listener) => onListingProgress(listener) })
    /** That wait, or the quick filter's for a typed tag (`type-to-jump/pane-tag-filter.svelte.ts`), whichever is on screen. */
    const shownHold = $derived(sortHold.visible ? sortHold : tagFilter.hold.visible ? tagFilter.hold : null)
    const showCover = $derived(showLoadingView || shownHold !== null)
    // The hold's cover is MCP state too (`listing: readingTags`): the `sort` tool acks on it.
    let mcpSawHoldCover = false
    $effect(() => {
        const visible = shownHold !== null
        if (visible === mcpSawHoldCover) return
        mcpSawHoldCover = visible
        debouncedSyncMcp.call()
    })

    // Volume root path from listing-complete event (accurate for MTP and all volume types)
    let volumeRootFromEvent = $state<string | undefined>(undefined)


    import type { OpenSortMenu } from '../views/sort-menu-request'
    import type { PaneSort } from './sorting/folder-sort-pins.svelte'
    import type { ErrorPaneAPI, RemoteConnectViewAPI, ListViewAPI, LocationBarAPI } from './types'
    import type { PaneErrorState, StartRenameOptions } from './types'
    import type { BrowseUnlockRequest, CreatePress } from './dialogs/dialog-props'
    import type { DragAutoScrollFrameResult, DragAutoScrollPointer } from '../drag/drag-auto-scroll'

    // Component refs for keyboard navigation
    let fullListRef: ListViewAPI | undefined = $state()
    let briefListRef: ListViewAPI | undefined = $state()
    // The share list's two in-pane sign-in states, never both on screen: a refused listing's, a refused mount's.
    let errorPaneRef: ErrorPaneAPI | undefined = $state()
    let shareMountViewRef: RemoteConnectViewAPI | undefined = $state()
    let locationBar: LocationBarAPI | undefined = $state()
    let searchResultsViewRef: SearchResultsViewAPI | undefined = $state()
    // The pane's root element, so the Enter-behavior popup can anchor at the cursor row.
    let paneEl: HTMLElement | undefined = $state()
    let openWithMenu: { toggle: () => Promise<void>; getIsOpen: () => boolean } | undefined = $state()
    let announcer: { announce: (message: string) => void } | undefined = $state()
    let badges: { getElement: () => HTMLElement | undefined } | undefined = $state()

    // The Browse | Open | Configure popup shown when an archive/bundle set to Ask is
    // opened. Rendered near the pane root; opened from `handleNavigate`.
    const enterMenu = createEnterMenu({
        getPaneElement: () => paneEl ?? null,
        browse: (entry) => void activation.browseIntoEntry(entry),
        open: (entry) => void activation.openEntryExternally(entry),
        restoreFocus: () => onRequestFocus?.(),
    })
    onDestroy(() => {
        enterMenu.dispose()
    })

    /**
     * This pane's volume capabilities: what this pane is allowed to do. Resolved from `volumeId` AND `currentPath`
     * (kind-from-path): a path inside a supported archive resolves the read-only
     * `archive` kind even though `volumeId` is the writable parent drive; the two
     * virtual ids short-circuit in `volumeKindOf` before the store lookup, and
     * other real ids read `fsType`/`category` from the volume store. The
     * view-selection discriminant, the named view deriveds below, and the
     * per-feature gates all read off this.
     */
    const caps = $derived(capabilitiesForPane(volumeId, currentPath))

    /**
     * Check if we're viewing a search-results snapshot (the other virtual volume,
     * `search-results://<id>`): no backend listing, no file watcher, no git lookups.
     * The pane renders `SearchResultsView`, which pulls the snapshot from the in-memory
     * store. Sourced from the kind, not a `volumeId === 'search-results'` string compare.
     */
    const isSearchResultsView = $derived(caps.kind === 'search-results')

    /**
     * The phone-storage caveat for the disk-space readout, only on MTP volumes
     * (keyed on `caps.kind`, not a volume-id string). Over USB a phone
     * exposes only its shared storage, so the browsable folders add up to far
     * less than the space reported as used; this explains the gap on hover.
     */
    const mtpSpaceHint = $derived(caps.kind === 'mtp' ? tString('fileExplorer.navigation.spaceMtpHint') : undefined)

    /**
     * Snapshot id encoded in `currentPath` for the search-results pane (`search-results://<id>`),
     * or `null` for any other pane / unparseable path. Drives the breadcrumb label, the
     * row-count for keyboard cursor clamping, and the view's snapshot lookup.
     */
    const searchSnapshotId = $derived(isSearchResultsView ? snapshotIdFromPanePath(currentPath) : null)

    /**
     * Live snapshot lookup. Re-derives on path/id change AND on the store's mutation
     * tick, so the row count, the cursor entry, and `createSnapshotSelectionSync`
     * below all follow a purge or a still-running walk's appends. Without the tick
     * read the `Map` mutation is invisible to Svelte (snapshots aren't `$state`, by
     * design — see the store's header).
     */
    const searchSnapshot = $derived(searchSnapshotId ? (void getMutationTick(), getSnapshot(searchSnapshotId)) : undefined)

    /** Number of result rows in the active snapshot, or 0 when not on a search-results pane. */
    const searchResultsCount = $derived(searchSnapshot?.entries.length ?? 0)

    // User's home directory path (e.g. "/Users/test_user_3"), fetched once on mount
    let userHomePath = $state('')

    // Canonical form of `currentPath` (`~` expanded). Null until `userHomePath`
    // resolves on mount, or when `currentPath` is not absolute / ~-rooted
    // (e.g. transient values during volume switches).
    const canonicalPath = $derived.by((): CanonicalPath | null => {
        if (!userHomePath) return null
        try {
            return toCanonical(currentPath, userHomePath)
        } catch {
            return null
        }
    })

    // The three per-row badge feeds (cloud sync, image-index file badge, folder
    // coverage): their maps, fetchers, live setting gates, idle poll, and the
    // enrichment-driven refresh live in a `*.svelte.ts` factory. The List
    // components call the fetchers and render the maps; the listing loader clears
    // them on a listing swap.
    const overlays = createRowOverlays({
        getVolumeId: () => volumeId,
        getListingId: () => listingId,
        getIsLocalPane: () => caps.kind === 'local',
    })

    // The deleted-directory fallback poll: two confirmed misses before walking up,
    // only on a folder the Mac mounts (`deleted-dir-poll.ts`).
    const deletedDirPoll = createDeletedDirPoll({
        getListingId: () => listingId,
        getLoading: () => loading,
        getFolderIsPolled: () => paneFolderIsPolledForDeletion(volumeId, currentPath),
        getCurrentPath: () => currentPath,
        getVolumePath: () => volumePath,
        getVolumeId: () => volumeId,
        getConnectionState: () => currentVolumeInfo?.connectionState,
        navigateToFallback: loader.navigateToFallback,
    })

    // ── Git browser ─────────────────────────────────────────────────────
    // The breadcrumb repo chip + file-list git-status column: their toggles,
    // the reactive RepoInfo lookup, and the subscribe/unsubscribe lifecycle live
    // in a `*.svelte.ts` factory. The factory owns the path-change `$effect`; the
    // component reads `gitBrowser.gitRepoInfo` / `.showRepoChip` /
    // `.showGitStatusColumn` and calls `cleanup()` on destroy.
    const gitBrowser = createGitBrowserSync({
        getCurrentPath: () => currentPath,
        getVolumeId: () => volumeId,
        getHasBackendListing: () => caps.hasBackendListing,
        getCanonicalPath: () => canonicalPath,
        goToLocation: (location) => onGoToLocation?.(location),
    })

    // Check if we're viewing an MTP device
    const isMtpView = $derived(volumeScheme(volumeId) === 'mtp')

    /**
     * The KIND-structural alt-view selector for the `{#if}` chain below. It picks
     * which non-list view a pane renders purely as a function of `caps.kind`. This
     * is NOT a new component: it's a derived discriminant the existing chain
     * branches on.
     *
     * Only the KIND-driven branches live here. The runtime-state branches
     * (`unreachable`, SMB reconnecting / gave-up, the inline SMB upgrade login,
     * `loading` / `friendlyError` / `error`) stay per-feature and gate IN FRONT of
     * this in the chain, with byte-identical precedence: a runtime
     * state always wins over the kind view, exactly as the string-compare chain did.
     */
    // And its last action row, if any ("Add server…"): `trailing-row-pane.ts` answers every question about it.
    const trailingRow = $derived(trailingRowFor(caps.kind))
    const trailing = createTrailingRowPane({ getRow: () => trailingRow, getEntryRows: () => effectiveTotalCount,
        getCursorIndex: () => cursorIndex, runCommand: (commandId) => onCommand?.(commandId) })
    const paneViewKind = $derived<PaneViewKind>(
        isSearchResultsView ? 'search-results' : 'normal',
    )

    /** Which pieces of the status footer this pane renders (`pane-footer.ts`). */
    const footer = $derived(
        paneFooterVisibility({ kind: paneViewKind, volumeKind: caps.kind,
            hasError: Boolean(friendlyError || error || unreachable) }),
    )

    // Look up the live volume info (used for the share name in the reconnecting
    // view and to decide whether subscribing to the SMB reconnect manager is
    // even relevant for this pane).
    const currentVolumeInfo = $derived(getStoreVolumes().find((v) => v.id === volumeId) ?? null)
    // What a connect view under this pane is dialing, as `host:port` (a server place only).
    const remoteAddress = $derived(serverAddressOf(currentVolumeInfo?.path ?? volumePath))
    /**
     * True on a mounted disk image (.dmg): a transient, effectively-full mount. Its free space
     * is meaningless, so we skip the space query and hide the bottom disk-usage bar.
     */
    const isDiskImageVolume = $derived(currentVolumeInfo?.isDiskImage === true)
    // SMB reconnect + direct-upgrade view state: the alt-view decision deriveds
    // (reconnecting / gave-up / needs-auth), the reconnect-manager subscription
    // effect, and the cancel / disconnect / connect-directly handlers live in a
    // `*.svelte.ts` factory. The pane keeps the shared `currentVolumeInfo` derived
    // (disk-image + eject read it too) and passes it in.
    const smbView = createSmbViewState({
        getVolumeId: () => volumeId,
        getCurrentPath: () => currentPath,
        getVolumePath: () => volumePath,
        getCurrentVolumeInfo: () => currentVolumeInfo,
        loadDirectory: (path: string) => void loader.loadDirectory({ path }),
        navigateToFallback: loader.navigateToFallback,
        enter: (change) => { breadcrumb.handleVolumeChange(change) },
    })

    // A pane standing on a SAVED place dials it, showing the connecting view with a
    // cancel, and reloads once it is live. The gate is the CONNECTION STATE, checked
    // in front of the kind chain below: a `saved` row is a real volume id with no
    // session behind it, so every listing on it would refuse until something dials.
    const placeConnect = createPlaceConnect({
        getVolumeId: () => volumeId,
        getCurrentVolumeInfo: () => currentVolumeInfo,
        getVolumePath: () => volumePath,
        getCurrentPath: () => currentPath,
        getEnteredPath: () => initialPath,
        enter: (change) => { breadcrumb.handleVolumeChange(change) },
        landingOf: placeRootOf,
        addServer: (address) => onConnectThroughServers?.({ address }),
        openingPath: () => openingPath?.() ?? null,
        goBack: () => onGoBack?.(),
        canGoBack: () => canGoBack,
    })
    // A listing that failed lists again the moment its volume is live, by any route (`live-retry.svelte.ts`).
    createLiveRetry({
        getVolumeInfo: () => currentVolumeInfo,
        getListingErrorVolumeId: () => (listingError !== null ? listingErrorVolumeId : null),
        retry: () => void navigateToPath(currentPath),
    })

    // A pane standing on a PHONE dials it the same way, gated on the device's
    // readiness rather than a connection state: a phone waiting for its "Allow USB
    // debugging?" tap has no session to be in any state about. ❗ It is the one dialer
    // and HOLDS the listing while it works (`holdsListing`): an undialed phone has
    // no volume, so a listing there could only come back refused.
    const deviceConnect = createDeviceConnect({
        getVolumeId: () => volumeId,
        getCurrentVolumeInfo: () => currentVolumeInfo,
        onConnected: () => { void loader.loadDirectory({ path: currentPath }) },
    })

    // The volume the pane is on: ONE answer for the header, the checkmark, the index
    // prompt, the tint, and the disk space below (`navigation/pane-volume-state.svelte.ts`).
    const paneVolume = createPaneVolumeState({
        getVolumes: getStoreVolumes,
        getVolumeId: () => volumeId,
        getCurrentPath: () => currentPath,
    })

    // The tint of the volume the path bar NAMES, ❌ not of `volumeId`, which stays the boot disk while the
    // pane stands in a cloud folder on it. `volumeId` stands in only while the path bar can't name one.
    const tintVolume = $derived(paneVolume.volume ?? currentVolumeInfo)
    const tintVolumeId = $derived(tintVolume?.id ?? volumeId)
    const paneTintBg = $derived(getPaneTintBg(tintVolumeId, tintVolume?.fsType, tintVolume?.category))
    /** For `data-pane-tint`, which `app.css`'s selection-text fallback keys off. Always tracks `paneTintBg`. */
    const paneTintName = $derived(getPaneTintName(tintVolumeId, tintVolume?.fsType, tintVolume?.category))

    // Live per-pane disk space, keyed by the disk under the pane's folder and following
    // it by any route (`volume-space.svelte.ts`).
    const diskSpace = createVolumeSpace({
        paneId,
        getSpaceVolume: () => {
            const volume = paneVolume.volume
            if (!volume) return null
            const isLive = answersNow(volume)
            const folder = currentPath
            return { id: volume.id, path: volume.path, folder, isDiskImage: volume.isDiskImage === true, isLive }
        },
    })

    // A server's share list: Enter mounts, a door's arrival lands, a sign-in refusal asks (`share-list-pane.svelte.ts`).
    const shareList = createShareListPane({
        getPaneId: () => paneId, getVolumeId: () => volumeId, getCurrentPath: () => currentPath,
        getRowState: () => rowState, getFriendlyError: () => friendlyError,
        getListingFailed: () => Boolean(friendlyError || error),
        moveCursorTo: (index) => { moveCursorTo(index) }, relist: () => void navigateToPath(currentPath),
        focusSignIn: () => void (shareMountViewRef ?? errorPaneRef)?.focusSignIn(), onVolumeChange: (change) => onVolumeChange?.(change),
        syncMcp: () => { debouncedSyncMcp.call() },
    })

    // The Servers list: the mDNS hold while it's on screen, and a just-added server's row selected once listed.
    const serversList = createServersListPane({ getIsServersList: () => caps.kind === 'network',
        getTotalCount: () => totalCount, getListingId: () => listingId, getEntriesSnapshot,
        setCursorIndex: (index) => void setCursorIndex(index) })
    export function selectServerRowWhenListed(rowId: string): void {
        serversList.selectRowWhenListed(rowId)
    }

    // `..` out of a server's top folder: a share list's to the Servers list, a share's to its share
    // list, a place's to the Servers list, a bucket's to its account (`top-folder-parent-pane.svelte.ts`).
    const topParent = createTopFolderParentPane({
        getVolume: () => currentVolumeInfo,
        getCurrentPath: () => currentPath,
        getVolumeName: (id) => getStoreVolumes().find((candidate) => candidate.id === id)?.name ?? null,
        openServer: (host, arrival) => { shareList.openServer(host, arrival) },
        goTo: (parent) => { goToTopFolderParent(parent) },
    })
    // The list's words where the pane's kind has its own (a share list's "Description", "8 shares"),
    // and `..` named after where it leads out of a server's top folder ("Back to Servers").
    const listWords = $derived(listWordsFor(caps.kind, topParent.rowName))

    /**
     * Opens where `..` leads out of a server's top folder, the cursor on the row it came from:
     * in place on this volume (a share list's Servers list), else on another (a place's Servers
     * list, a bucket's account), whose first listing takes the landing (`restored-landing.svelte.ts`).
     */
    function goToTopFolderParent(parent: TopFolderParent): void {
        const selectPath = parent.selectPath ?? undefined
        if (parent.volumeId === volumeId) {
            currentPath = parent.path
            void loader.loadDirectory({ path: parent.path, selectPath })
            return
        }
        if (selectPath) queueLanding(paneId, { path: parent.path, selectPath })
        const volume = getStoreVolumes().find((candidate) => candidate.id === parent.volumeId)
        onVolumeChange?.({ volumeId: parent.volumeId, volumePath: volume?.path ?? parent.path, targetPath: parent.path, exact: true })
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function toggleVolumeChooser() {
        locationBar?.toggleVolumeChooser()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function openVolumeChooser() {
        locationBar?.openVolumeChooser()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function toggleFavoritesMenu() {
        locationBar?.toggleFavoritesMenu()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function isHeaderMenuOpen(): boolean {
        // The "Open with" menu too: its letter capture is typed into, like a favorite's rename.
        return (locationBar?.isHeaderMenuOpen() ?? false) || (openWithMenu?.getIsOpen() ?? false)
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function closeHeaderMenu() {
        locationBar?.closeHeaderMenu()
    }

    export function getListingId(): string {
        return listingId
    }

    /** "Automatic column widths": `true` back to auto, `false` manual from the widths on screen. Full view only. */
    export function setAutoColumnWidths(auto: boolean): void {
        if (viewMode !== 'full') return
        fullListRef?.setAutoColumnWidths?.(auto)
    }

    /** Shows or hides a Full-view column in the tab. Full view only. */
    export function setColumnVisible(column: ToggleableColumn, on: boolean): void {
        if (viewMode !== 'full') return
        fullListRef?.setColumnVisible?.(column, on)
    }

    export function getSortHold() {
        return sortHold
    }

    export function isFilterHeld(): boolean {
        return tagFilter.hold.active
    }

    export function isLoading(): boolean {
        // An `.exe` probe counts: Esc (routed by `isLoading`) is how a person stops it.
        return loading || activation.isProbing()
    }

    /** Whether a picked server is connecting with its opening folder still to come (`place-connect.svelte.ts`). */
    export function isOpeningPlace(): boolean {
        return placeConnect.holdsListing && placeConnect.state?.kind === 'connecting'
    }

    export function isStalled(): boolean {
        return stalled !== null
    }

    /**
     * Returns a promise that resolves when the current load (if any) settles.
     * Used by `moveCursor` to avoid acting on a not-yet-cached `listingId`.
     * Delegates to the listing loader (which owns the `pendingLoad` machinery).
     */
    export function whenLoadSettles(): Promise<void> {
        return loader.whenLoadSettles()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function getFilenameUnderCursor(): string | undefined {
        return selectionInfo.entry?.name
    }

    /**
     * Absolute path of the entry under the cursor (or `undefined` when the listing is empty
     * or hasn't resolved the entry yet). Reads the feed's reactive entry, so
     * Quick Look's cursor-follow $effect in `DualPaneExplorer.svelte` stays subscribed
     * across cursor moves, listing swaps, and pane switches.
     */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function getPathUnderCursor(): string | undefined {
        return selectionInfo.entry?.path
    }

    /**
     * The full `FileEntry` under the cursor (or `null`), as displayed. Mirroring into the other
     * pane asks it whether a row is on screen at all, and acts on `refreshCursorEntry()`.
     * `..` is reported as-is (as a synthetic parent entry); callers should
     * filter on `name === '..'` if needed.
     */
    // noinspection JSUnusedGlobalSymbols -- used by DualPaneExplorer.copyPathBetweenPanes
    export function getCursorEntry(): FileEntry | null {
        return selectionInfo.entry
    }

    /**
     * Re-reads the entry under the cursor and returns it, so a caller acting on the
     * cursor row can be sure it isn't acting on the previous one.
     *
     * `getCursorEntry()` above is fed by an `$effect` that fires ONE `get_file_at`
     * round trip per cursor move, so for a moment after a move it still holds the
     * row the cursor just left. A read that only DISPLAYS the entry can live with
     * that; a command that acts on it can't (arrow-down then ⌥⌘T is an ordinary
     * keyboard sequence, and the gap widens on a slow mount). The re-read is checked
     * against the revision the pane applied, so a watcher insert can't hand it the
     * neighbor either (`selectionInfo.readCursorEntry`).
     */
    // noinspection JSUnusedGlobalSymbols -- used by DualPaneExplorer.getCursorRowForTerminal
    export async function refreshCursorEntry(options?: CursorReadOptions): Promise<FileEntry | null> {
        // A snapshot pane mirrors its row synchronously, so its entry is never behind.
        if (isSearchResultsView) return selectionInfo.entry
        // A trailing action row ("Add server…") is no entry: asking would wait for a row that never comes.
        if (trailing.isUnderCursor()) return null
        return selectionInfo.readCursorEntry(options)
    }

    /** Also scrolls to make the cursor visible and syncs state to MCP. */
    export async function setCursorIndex(index: number): Promise<void> {
        if (isSearchResultsView) {
            cursorIndex = index
            searchResultsViewRef?.setCursorIndex(index)
            await tick()
            return
        }
        cursorIndex = index
        // The cursor-entry refetch is handled by the feed's $effect tracking cursorIndex
        // Scroll to make cursor visible
        const listRef = viewMode === 'brief' ? briefListRef : fullListRef
        listRef?.scrollToIndex(index)
        // Wait for scroll effects to complete before syncing to MCP
        await tick()
        debouncedSyncMcp.call()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function getCursorIndex(): number {
        return cursorIndex
    }

    /**
     * Total cursor-addressable rows (includes the `..` row; snapshot panes use the
     * snapshot's count). Used by MCP `move_cursor` to range-check an index before
     * setting it, since `setCursorIndex` stores the value unclamped.
     */
    export function getEffectiveTotalCount(): number {
        return effectiveTotalCount
    }
    export function getCursorRowCount(): number {
        return trailing.cursorRows()
    }
    export function trailingRowIndexNamed(name: string): number | null {
        return trailing.indexNamed(name)
    }

    export function autoScrollDuringDrag(
        position: DragAutoScrollPointer,
        elapsedMs: number,
    ): DragAutoScrollFrameResult {
        if (paneViewKind !== 'normal') return { active: false, scrolled: false }
        const listRef = viewMode === 'brief' ? briefListRef : fullListRef
        return listRef?.autoScrollDuringDrag?.(position, elapsedMs) ?? { active: false, scrolled: false }
    }

    /**
     * Awaitable, immediate MCP state push (skips the 300 ms debounce). MCP
     * round-trips that mutate pane state (by-name selection) call this before
     * replying, so the backend's `PaneStateStore` is fresh when the tool returns
     * OK — otherwise a follow-up tool call (select → copy) reads stale state.
     * `false`: the rows never held still, so a tool mustn't trust the mirror's row numbers.
     */
    export function syncStateToMcpNow(): Promise<boolean> {
        return mcpSync.flushPaneStateToMcp()
    }

    /** Rename and create share a cursor target that overrides the next diff's structural shift. */
    export function setPendingCursorName(name: string | null): void {
        renameFlow.pendingCursorName = name
    }

    export function restoreHistoryCursor(target: HistoryCursorTarget): void {
        historyCursor.restore(target)
    }

    /** Match once per keystroke against the current cache, never on streaming progress. */
    export function handleJumpKeystroke(char: string): void {
        jump.handleJumpKeystroke(char)
    }

    /** An active buffer captures printable keys until its reset timeout. */
    export function isJumpActive(): boolean {
        return jump.isJumpActive()
    }

    /** Clears the type-to-jump buffer + indicator + timers. Safe to call repeatedly. */
    export function clearJumpState(): void {
        jump.clearJumpState()
    }
    export function backspaceJump(): void {
        jump.backspace()
    }

    /** What the person typed, filter pattern or jump buffer, for quick find (`typed-pattern.ts`). */
    export function takeTypedPattern(): string {
        return takeTypedPatternFrom(quickFilter, jump)
    }

    // Whether the Backspace being held edited a pattern (`routeTypingKey`); per pane, not reactive.
    let backspaceHoldClaimed = false
    export function isBackspaceHoldClaimed(): boolean {
        return backspaceHoldClaimed
    }
    export function setBackspaceHoldClaimed(claimed: boolean): void {
        backspaceHoldClaimed = claimed
    }

    // Quick filter delegates (`FilePaneAPI`), driven by `routeTypingKey` and `pane.quickFilter`.
    export function isQuickFilterMode(): boolean {
        return quickFilterSession.kind !== null || typingFilters(getTypeToJumpMode())
    }
    export function isQuickFilterActive(): boolean {
        return quickFilterSession.kind !== null || quickFilter.isActive()
    }
    export function appendQuickFilter(char: string): void {
        quickFilterSession.append(char)
    }
    export function backspaceQuickFilter(): void {
        quickFilterSession.backspace()
    }
    export function clearQuickFilter(): void {
        quickFilterSession.clear()
    }
    export function isFilterTypingLive(): boolean {
        return filterTyping.isLive()
    }
    export function isFilterQuoteOpen(): boolean {
        return quickFilterSession.kind !== 'jump' && quickFilter.isQuoteOpen()
    }
    export function endFilterTyping(): void {
        filterTyping.end()
    }
    export function noteFilterKeyRanCommand(char: string): void {
        maybeShowQuickFilterTypingHint(char, getQuickFilterTypingWindow())
    }
    export function endJump(): void {
        if (quickFilterSession.kind === 'jump') quickFilterSession.clear()
        else jump.clearJumpState()
    }
    export function getTagFilterOpening(): TagFilterOpening | null {
        const anchor = badges?.getElement()
        if (!anchor || !tagFilter.canFilterByTag()) return null
        const folderName = (hasParent ? lastName(currentPath) : volumeName) || currentPath
        return { anchor, listingId, folderName, filter: tagFilter }
    }
    export function cycleQuickFilter(): void {
        if (!rename.active) quickFilterSession.cycle()
    }

    // A pattern belongs to its listing; a new one starts unfiltered on the backend. A share
    // list is a listing too, so a new server's shares get a new id and a fresh filter. Search
    // results aren't a listing: the pane moves onto them with `listingId` unchanged, so the
    // snapshot id counts too, or the old folder's badge stays up and Backspace edits it there.
    $effect(() => {
        dependOn(listingId, searchSnapshotId)
        untrack(() => {
            quickFilter.reset()
            quickFilterSession.end()
        })
    })

    // Changing the setting ends a session, and leaving Filter mode takes its pattern along: in
    // Jump mode nothing could clear it.
    $effect(() => {
        const mode = getTypeToJumpMode()
        untrack(() => {
            quickFilterSession.end()
            if (mode !== 'filter') quickFilter.clear()
        })
    })

    export function getSelectedIndices(): number[] {
        return selection.getSelectedIndices()
    }

    /** Whether ".." is shown (needed for index adjustment in copy/move). */
    export function hasParentEntry(): boolean {
        return hasParent
    }

    /** The last `directory-diff` sequence this pane applied: which state of its listing its rows show. */
    export function getLastSequence(): number {
        return rowState.getSequence()
    }
    export function getViewGeneration(): number { return rowState.getGeneration() }
    export function isRowStateReady(): boolean { return rowState.isReady() }
    export function whenRowStateReady(timeoutMs: number): Promise<boolean> { return rowState.whenReady(timeoutMs) }
    export function getRowState() { return rowState }
    export function applyRowResult(result: ResortResult): () => void {
        const previousEntryRows = effectiveTotalCount
        totalCount = result.totalCount
        hiddenCount = result.hiddenCount
        effectiveSortBy = result.effectiveSortBy
        if (result.newSelection !== null) selection.setMirrorSelection(toFrontendSelection(result.newSelection, hasParent))
        cursorIndex = result.newCursorIndex === null ? trailing.cursorAcrossRebuild({ cursorIndex, previousEntryRows }) : result.newCursorIndex + (hasParent ? 1 : 0)
        return () => { void setCursorIndex(cursorIndex); refreshView() }
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function getMirrorSelection(): PaneSelection {
        return selection.getMirrorSelection()
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function isAllSelected(): boolean {
        return selection.isAllSelected(hasParent, effectiveTotalCount)
    }

    export function setSelectedIndices(indices: number[]): void {
        rowState.invalidateWork()
        selection.setSelectedIndices(indices)
    }

    export function clearSelection(): void {
        selection.clearSelection()
    }

    // Both leave out the rows an overlay adds beside real files, like `..` (`overlay-rows.ts`).
    const besideOverlayRows = (apply: (skip: Set<number>) => void, deadline?: number) =>
        applyBesideOverlayRows(
            rowState,
            { listingId, includeHidden, panePath: currentPath, paneKind: caps.kind, hasParent },
            apply,
            deadline,
        )

    /** `deadline`: a tool's, after which nothing is selected any more. */
    export function selectAll(deadline?: number): Promise<boolean> {
        return besideOverlayRows((skip) => { selection.selectAll(hasParent, effectiveTotalCount, skip) }, deadline)
    }

    export function invertSelection(): Promise<boolean> {
        return besideOverlayRows((skip) => { selection.invertSelection(hasParent, effectiveTotalCount, skip) })
    }

    /**
     * Adds every row of the same kind as the one under the cursor (Total Commander's
     * `Alt+Num +`). The kind rule and the matcher are pure, in `select-same-kind.ts`.
     *
     * Three choices the three lines below encode, each argued in `DETAILS.md` §
     * Select all of the same kind: ❗ `selection.applyIndices`, ❌ never this
     * component's `applyIndices` (it yanks the cursor); ❗ the WHOLE-listing
     * snapshot, ❌ never the rendered window's cache (off-screen matches vanish);
     * and the cursor row RE-READ, since the feed's copy runs a debounce behind.
     * A snapshot pane has no listing to re-read and mirrors its rows synchronously.
     */
    export async function selectSameKind(): Promise<void> {
        const cursorEntry = await refreshCursorEntry({ announce: 'selection' })
        const target = sameKindTargetFor(cursorEntry)
        if (!target) return
        const entries = await getEntriesSnapshot()
        const idxs = sameKindIndices(target, entries)
        if (idxs.length === 0) return
        selection.applyIndices(idxs, 'add', hasParent)
    }

    /**
     * Opens the native context menu on the cursor row from the keyboard (`⌃⏎`),
     * Finder-style.
     *
     * It goes through the POINTER's `handleContextMenu`, so "cursor inside the
     * selection acts on the selection, outside it acts on this row" is decided in one
     * place for both input devices. The anchor is the only thing the keyboard adds.
     *
     * The cursor row is RE-READ for the reason `selectSameKind` re-reads it: the feed's
     * copy runs a debounce behind, and arrow-down then ⌃⏎ is an ordinary sequence.
     * Measuring the anchor AFTER that round trip is deliberate too: the row may have
     * scrolled during it, and the menu should land where the row is now.
     */
    /** The cursor row's element, else the list surface, else the pane: what the tag editor hangs off. */
    export function getCursorRowElement(): HTMLElement | null {
        if (!paneEl) return null
        return (
            paneEl.querySelector<HTMLElement>('.file-entry.is-under-cursor') ??
            paneEl.querySelector<HTMLElement>('[data-file-list-surface]') ??
            paneEl
        )
    }

    export async function openContextMenuAtCursor(): Promise<void> {
        const cursorEntry = await refreshCursorEntry()
        if (!cursorEntry) return
        await handleContextMenu(cursorEntry, cursorRowAnchor(paneEl ?? null))
    }

    export function toggleSelectionAtCursor(): void {
        countFolderOnSpace(selection.toggleAt(cursorIndex, hasParent))
    }

    /** Space on a folder also calculates its size, like Total Commander (`folder-size-count.ts`). */
    function countFolderOnSpace(selected: boolean): void {
        void countFolderOnSpaceAt({
            listingId,
            // One attempt, quiet: the first reads the row Space just toggled, and a retry
            // would follow a cursor the user may have moved on since.
            readCursorRow: () => refreshCursorEntry({ deadline: Date.now(), announce: false }),
            includeHidden,
            selected,
            enabled: getSpaceCalculatesFolderSize(),
        })
    }

    /**
     * Toggle selection at cursor, then move cursor down by one row. Mirrors
     * the Total Commander Insert-key behavior. `toggleAt` no-ops on `..` (the
     * parent entry isn't selectable); the cursor still advances. At the last
     * row the selection toggles but the cursor stays put (no wrap-around).
     */
    export function toggleSelectionAndMoveDownAtCursor(): void {
        selection.toggleAt(cursorIndex, hasParent)
        if (cursorIndex < trailing.cursorRows() - 1) {
            const listRef = viewMode === 'brief' ? briefListRef : fullListRef
            cursorNav.applyNavigation({ newIndex: cursorIndex + 1, listRef, shiftKey: false })
        }
    }

    export function selectRange(startIndex: number, endIndex: number): void {
        selection.selectRange(startIndex, endIndex, hasParent)
    }

    /**
     * Bulk-apply indices to the selection (add or remove). Used by the Selection
     * dialog at commit time. Skips `..` per `hasParent`. Range anchor/end state
     * is untouched so the user's prior keyboard/mouse anchor survives.
     *
     * On a SELECT (`mode === 'add'`), the cursor jumps to the first newly-selected
     * file and scrolls into view, so the user lands looking at their selection
     * instead of wherever the cursor happened to sit. We derive the target through
     * the SAME `hasParent` skip `selection.applyIndices` uses (`firstSelectedIndex`),
     * so the cursor can never land on the synthetic `..` row. On a DESELECT
     * (`mode === 'remove'`) we leave the cursor put: there's nothing freshly
     * selected to reveal, and yanking the cursor onto a just-deselected row is odd.
     */
    export function applyIndices(idxs: number[], mode: 'add' | 'remove'): void {
        selection.applyIndices(idxs, mode, hasParent)
        if (mode === 'add') {
            const target = firstSelectedIndex(idxs, hasParent)
            if (target !== null) void setCursorIndex(target)
        }
    }

    /**
     * Returns a snapshot of the pane's entries for the Selection dialog. The
     * dialog needs the full list at open-time to run its matcher; this method
     * fetches all entries via `getFileRange` for normal panes, or reads them
     * directly from the search-results snapshot.
     *
     * Indices in the returned array match the pane's selection-state indices,
     * so the `..` parent row (when present) is INCLUDED at index 0 as a synthetic
     * entry. Selection's matcher will skip index 0 via the existing `hasParent`
     * rule in `selection-state::applyIndices`.
     */
    // noinspection JSUnusedGlobalSymbols -- consumed by DualPaneExplorer.getFocusedPaneEntries
    export function getEntriesSnapshot(): Promise<FileEntry[]> {
        return fetchEntriesSnapshot({
            listingId,
            totalCount,
            hasParent,
            showHiddenFiles,
            canonicalPath,
            isSearchResultsView,
            searchSnapshot,
        })
    }

    /** Cursor index inside the entries-snapshot returned by `getEntriesSnapshot()`. */
    // noinspection JSUnusedGlobalSymbols -- consumed by DualPaneExplorer.getFocusedPaneEntries
    export function getEntriesCursorIndex(): number {
        return cursorIndex
    }

    /** Snapshots the current selection as filenames for diff-driven adjustment during operations. */
    export async function snapshotSelectionForOperation(): Promise<void> {
        operationHold.begin()
        const token = rowState.capture()
        const endWork = rowState.beginAsyncWork()
        try {
            const names = await fetchSelectedNames({ listingId, includeHidden, hasParent, expectedSequence: token.sequence,
                isAllSelected: selection.isAllSelected(hasParent, effectiveTotalCount), selectedIndices: selection.getSelectedIndices() })
            if (rowState.matches(token)) operationHold.fill(names)
        } finally { endWork() }
    }

    /** The operation ended: drops its hold on the selection and answers what it was (`operation-hold.svelte.ts`). */
    export function clearOperationSnapshot(): OperationHold {
        return operationHold.end()
    }

    /** A tool selects here: the selection stops being a running operation's to restore or clear. */
    export function releaseSelectionFromOperation(): void {
        operationHold.release()
    }

    // ==== Rename flow (logic in rename-flow.svelte.ts) ====

    const renameFlow = createRenameFlow({
        rename,
        paneId,
        getListingId: () => listingId,
        getTotalCount: () => totalCount,
        getIncludeHidden: () => includeHidden,
        getCurrentPath: () => currentPath,
        getShowHiddenFiles: () => showHiddenFiles,
        getVolumeId: () => volumeId,
        getEntryUnderCursor,
        onRequestFocus: () => onRequestFocus?.(),
        getCursorIndex: () => cursorIndex,
        getEffectiveTotalCount: () => effectiveTotalCount,
        getHasParent: () => hasParent,
        getEntryAt: (index: number) => activeListRef()?.getEntryAt(index),
        indexOfEntry: (path: string) => activeListRef()?.indexOfEntry(path),
        moveCursorTo,
        onConfirmRenameAsMove: (request: RenameAsMoveRequest) => onConfirmRenameAsMove?.(request),
        passesHomeFolderGuard: (target: { path: string; initiator: Initiator }) =>
            passesHomeFolderGuard?.({ ...target, volumeId }) ?? Promise.resolve(true),
    })

    // Destructure handlers: factory methods don't use `this`, safe to destructure
    /* eslint-disable @typescript-eslint/unbound-method -- factory return, no `this` */
    const {
        handleRenameInput,
        handleRenameSubmit,
        handleRenameCancel,
        handleRenameClickAway,
        handleRenameStep,
        handleRenameShakeEnd,
        handleExtensionKeepOld,
        handleExtensionUseNew,
        handleConflictResolve,
    } = renameFlow
    /* eslint-enable @typescript-eslint/unbound-method */

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function isRenaming(): boolean {
        return rename.active
    }

    export function startRename(options?: StartRenameOptions): void {
        // Type-to-jump must not linger over the inline rename editor.
        jump.clear()
        renameFlow.startRename(options)
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function cancelRename(): void {
        renameFlow.cancelRename()
    }

    /** The MCP `dialog_confirm`: commits the open editor, under `name` when given. */
    export function commitRenameFromTool(name?: string): Promise<CreatePress> {
        return renameFlow.commitFromTool(name)
    }

    // Cache generation counter — bumped on **cold context changes** (sort,
    // hidden-files toggle, explicit refresh, listing swap). The List components
    // treat this as a hard refresh: invalidate cold-context metadata, force a
    // refetch, and atomically replace the rendered window when it lands.
    let cacheGeneration = $state(0)

    // Soft-refresh tick — bumped on every `directory-diff` event (bulk delete,
    // copy, rename). The List components refetch the visible range in the
    // background and atomically replace, keeping existing entries on screen
    // until the new ones land without invalidating cold-context metadata.
    let softRefreshTick = $state(0)

    // Throttle the brief-mode column-width refetch during diff bursts. Without
    // this, a 10 k-file delete fires one `get_brief_column_text_widths` IPC per
    // coalesced event (~20/sec), each forcing a layout reflow. ~200 ms trailing
    // means at most ~5 width recomputes/sec, with the final widths always
    // landing after the burst ends.
    let columnWidthRefetchTimer: ReturnType<typeof setTimeout> | null = null
    function scheduleColumnWidthRefetch(): void {
        if (viewMode !== 'brief') return
        if (columnWidthRefetchTimer !== null) return
        columnWidthRefetchTimer = setTimeout(() => {
            columnWidthRefetchTimer = null
            briefListRef?.refetchColumnWidths?.()
        }, 200)
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function refreshView(): void {
        cacheGeneration++
    }

    export async function refreshVolumeSpace(): Promise<void> {
        await diskSpace.refresh()
    }

    /** Re-fetches index sizes (recursive_size, etc.) without a full list rebuild. */
    export function refreshIndexSizes(): void {
        const listRef = viewMode === 'brief' ? briefListRef : fullListRef
        listRef?.refreshIndexSizes()
        // Re-enrich backend cache entries so the stats fetch sees fresh recursive_size values
        if (listingId) {
            void refreshListingIndexSizes(listingId).then(() => selectionInfo.fetchStats())
        }
        // Refresh the cursor entry too so SelectionInfo's Brief size readout (and
        // its "size updating" hourglass) tracks the storm live, not just on cursor moves.
        void selectionInfo.fetchEntry()
        // Mirror the refreshed sizes (and the `recursiveSizePending` hourglass flag)
        // into the MCP pane state so agents see `[size-pending]` update live during
        // an index storm, not just on cursor/nav changes. Debounced (300ms), so a
        // burst of index size updates coalesces into one sync.
        debouncedSyncMcp.call()
    }

    /**
     * Applies a pushed `listing-index-sizes-changed` for this pane's listing. The backend
     * sends one only when a row's shown values moved, carries the fresh readings, and has
     * already written them into its listing cache, so the rows update with no IPC and only
     * the status-bar totals are re-read. A `full` change (a scan finished) re-reads it all.
     */
    export function applyIndexSizes(change: ListingIndexSizesChanged): void {
        if (change.full) {
            refreshIndexSizes()
            return
        }
        const listRef = viewMode === 'brief' ? briefListRef : fullListRef
        listRef?.applyIndexSizes(change)
        // In place, so the cursor entry keeps its identity and the effects keyed on it stay put.
        selectionInfo.applyFolderSizes(change.folders)
        void selectionInfo.fetchStats()
        indexSizesSyncMcp.call()
    }

    export function getEffectiveSortBy(): SortColumn | null {
        return isSearchResultsView ? (searchSnapshot?.sort?.effectiveSortBy ?? null) : effectiveSortBy
    }

    export function getSwapState(): SwapState {
        return loader.getSwapState()
    }

    export function adoptListing(state: SwapState): void {
        loader.adoptListing(state)
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function isMtp(): boolean {
        return isMtpView
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function getVolumeId(): string {
        return volumeId
    }

    export function getCurrentPath(): string {
        return currentPath
    }

    // noinspection JSUnusedGlobalSymbols -- used by DualPaneExplorer's pane mirror and SMB hand-off
    export function openShareList(host: NetworkHost, arrival?: ShareToMount): void {
        shareList.openServer(host, arrival)
    }

    /**
     * Navigates up and selects the folder we came from. Returns false if already at root.
     *
     * A server's top folder goes up to where the server was opened (`top-folder-parent-pane.svelte.ts`):
     * a share to its share list, a share list or a place to the Servers list, a bucket to its account.
     * Also from the error screen, whose failed listing still said. The Servers list is the volume's
     * root (nothing above it, so `false`).
     */
    export function navigateToParent(): Promise<boolean> {
        if (topParent.leave()) return Promise.resolve(true)
        return loader.navigateToParent()
    }

    // Opening folder state (before read_dir starts - slow for network folders)
    let openingFolder = $state(false)
    // What the folder waits on once its volume stopped answering mid-read, else `null`;
    // the load stays in flight (`listing-loader.ts`)
    let stalled = $state<PaneStall | null>(null)
    // Loading progress state for streaming
    let loadingCount = $state<number | undefined>(undefined)
    // What the listing does before its first entry (a backup's index load), else `null`
    let loadingPhase = $state<ListingPhase | null>(null)
    // Finalizing state (read_dir done, now sorting/caching)
    let finalizingCount = $state<number | undefined>(undefined)

    // Derive includeHidden from showHiddenFiles prop
    const includeHidden = $derived(showHiddenFiles)

    // MCP state-sync factory: mirrors this pane into the `PaneState` store. Deps
    // pass reactive reads via getters so the factory lives in a plain `.svelte.ts`.
    const mcpSync = createPaneMcpSync({
        paneId,
        rowState,
        // The network skip folds into the kind's `syncsToMcp` capability, read off
        // the pane's derived `caps` rather than a `volumeId ===` derived.
        getSyncsToMcp: () => caps.syncsToMcp,
        getListingId: () => listingId,
        getTotalCount: () => totalCount,
        // Rows on screen (`..` included; the snapshot's own count on a search pane),
        // against the backend listing count above.
        getRowCount: () => effectiveTotalCount,
        getTrailingEntry: trailing.mcpEntry,
        // A search-results pane's rows live in the frontend snapshot, not a listing.
        getSnapshotEntries: () => searchSnapshot?.entries ?? null,
        // And so does their ORDER. The tab's own `sortBy` / `sortOrder` belong to
        // the folder this pane came from, so reporting them would describe an
        // order the rows aren't in.
        getSnapshotSort: () => searchSnapshot?.sort ?? null,
        getEffectiveSortBy,
        getHasParent: () => hasParent,
        getParentLeadsTo: () => topParent.leadsTo,
        getVisibleRangeStart: () => visibleRangeStart,
        getVisibleRangeEnd: () => visibleRangeEnd,
        getCanonicalPath: () => canonicalPath,
        getCurrentPath: () => currentPath,
        getVolumeId: () => volumeId,
        getVolumeName: () => volumeName,
        getCursorIndex: () => cursorIndex,
        getViewMode: () => viewMode,
        getSelection: () => selection.getMirrorSelection(),
        getSortBy: () => sortBy,
        getSortOrder: () => sortOrder,
        getSortPinned: () => sortPinned,
        getShowHiddenFiles: () => showHiddenFiles,
        getTypeToJump: () => ({
            buffer: jump.buffer,
            indicatorVisible: jump.indicatorVisible,
            indicatorStale: jump.indicatorStale,
        }),
        getLastJumpMatchedName: () => jump.lastMatchedName,
        getQuickFilterPattern: () => quickFilter.pattern,
        getListing: () =>
            paneListingOf({
                hasError: Boolean(friendlyError || error),
                loading,
                stalled: stalled !== null,
                readingTags: shownHold !== null,
            }),
        getMountError: () => shareList.mount.mountErrorInfo,
    })
    const syncPaneStateToMcp = mcpSync.syncPaneStateToMcp

    // Debounced/throttled IPC wrappers to avoid flooding the backend during rapid navigation.
    // The virtual scroll (cursorIndex → scrollToIndex → DOM) is fully synchronous and unaffected.
    const debouncedMenuContext = createDebounce(() => {
        const entry = selectionInfo.entry
        if (entry && entry.name !== '..') {
            void updateMenuContext(entry.path, entry.name)
        }
    }, 100)
    const debouncedSyncMcp = createDebounce(() => void syncPaneStateToMcp(), 300)
    // A pin that keeps the order as it is moves no rows, so nothing else would tell agents.
    $effect(() => {
        dependOn(sortPinned)
        debouncedSyncMcp.call()
    })
    // Index size updates reach the MCP mirror at most every 5 s: under background writes a pane on
    // `~` takes one every couple of seconds, and each push re-reads the visible range and ships it,
    // which was most of what an update cost the webview. Agents see sizes at most 5 s late.
    const indexSizesSyncMcp = createThrottle(() => { debouncedSyncMcp.call(); }, 5000)

    /**
     * Tells the backend what `Cmdr > Services` acts on. AppKit asks for it
     * synchronously the moment the user opens the submenu, so it has to already be
     * there; see `apps/desktop/src-tauri/src/services_menu/CLAUDE.md`.
     *
     * The payload is BUILT here, on the timer, not in the trigger, and in the mirror's
     * shorter shape: ⌘A over a 500k-row folder, plus any rows taken out since, is a
     * range and its exceptions, never the whole index array (#1969).
     */
    const debouncedServicesSelection = createDebounce(() => {
        const cursorEntry = selectionInfo.entry
        void updateServicesSelection(
            servicesSelectionForPane({
                rowsAreOsVisible: paneRowsAreOsVisible(caps.kind),
                // `..` points at the PARENT folder, which is not what the user has
                // under the cursor in any sense a service should act on.
                cursorPath: cursorEntry && cursorEntry.name !== '..' ? cursorEntry.path : null,
                selection: selection.getMirrorSelection(),
                rows: isSearchResultsView
                    ? { kind: 'snapshot', pathAt: (index) => searchSnapshot?.entries[index]?.path }
                    : { kind: 'listing', listingId, includeHidden, hasParent, sequence: rowState.getSequence() },
            }),
        )
    }, 100)

    /** Handle visible range change from list components */
    function handleVisibleRangeChange({ start, end }: VisibleRangePayload) {
        visibleRangeStart = start
        visibleRangeEnd = end
        debouncedSyncMcp.call()
    }

    // Check if current directory has a parent (not at filesystem root AND not at volume root).
    // Which root that is, routed panes included: `has-parent.ts::effectiveVolumeRootFor`.
    const effectiveVolumeRoot = $derived(effectiveVolumeRootFor(caps.kind, volumePath, volumeRootFromEvent))
    // Search-results panes have NO `..` row: the snapshot is a flat result set, not a directory.
    // Without this gate, the path comparison was true (search-results://sr-N never matches a real
    // volume root), causing `hasParent` to be `true`, which made `selectAll` skip index 0 (P6).
    // R3 T1: the derivation lives in `has-parent.ts` so the regression test
    // (`has-parent.test.ts`) can pin the integration with `selection.selectAll`
    // without spinning up the whole `FilePane` component.
    const hasParent = $derived(
        computeHasParent({
            // The snapshot no-`..` rule comes from the kind capability, not a
            // `volumeId === 'search-results'` string compare, read off the
            // pane's derived `caps`.
            hasParentRow: caps.hasParentRow,
            currentPath,
            effectiveVolumeRoot,
            // Rust's "top of the volume", ❌ never a path compare (server roots' spellings drift);
            // a routed pane's container top has a `..` back out, so its compare stands.
            atVolumeTop: isRoutedKind(caps.kind) ? undefined : topParent.atVolumeTop,
            topFolderLeadsOut: topParent.leadsOutHere,
        }),
    )

    // "Left pane, Documents": the lists' name, and what the pane's live region says when it
    // takes focus or settles on another folder (VoiceOver never speaks a list's own name).
    const locationLabel = $derived(paneLocationLabel({ side: paneId, currentPath, isVolumeRoot: !hasParent,
        volumeName, isSearchResults: isSearchResultsView }))
    const listingEntryCount = $derived(isSearchResultsView ? searchResultsCount : totalCount)
    const showsEmptyFolder = $derived(paneViewKind === 'normal' && !loading && !friendlyError && !error
        && listingEntryCount === 0 && !quickFilter.isActive())
    // The line above the list inside an archive that holds files no pane can show.
    const unlistedNote = $derived(paneViewKind === 'normal' && listingPresentation.unlistedCount > 0
        ? unlistedFilesText(listingPresentation.unlistedCount) : null)
    const locationAnnouncer = createPaneLocationAnnouncer({ label: () => locationLabel, isFocused: () => isFocused,
        message: () => paneArrivalMessage(locationLabel, showsEmptyFolder ? (isSearchResultsView ? 0 : hiddenCount) : null, unlistedNote),
        isSettled: () => !loading || paneViewKind !== 'normal', announce: (message) => { announcer?.announce(message) } })
    // Changes in place (selection and filter counts, a folder going empty, a slow load).
    createPaneStatusAnnouncer({ announce: (message) => { announcer?.announce(message) }, read: () => ({ isFocused,
        location: currentPath, loading: loading && paneViewKind === 'normal', hasError: !!(friendlyError || error),
        entryCount: listingEntryCount, hiddenCount: isSearchResultsView ? 0 : hiddenCount, selectedCount: selection.selectedIndices.size,
        filterPattern: quickFilter.isActive() ? quickFilter.pattern : null,
        isFilteringByTag: tagFilter.isFilteringByTag, filterHint: tagFilter.spokenHint }) })

    // Effective total count includes ".." entry if not at root.
    // For search-results panes, the snapshot owns the count (the backend
    // `totalCount` state stays at 0 because no listing IPC ran), which is what
    // lets Cmd+A / range-select span the snapshot's entries.
    const effectiveTotalCount = $derived.by(() => {
        if (isSearchResultsView) return searchResultsCount
        return hasParent ? totalCount + 1 : totalCount
    })

    // Track the visible range for MCP state sync
    // This is updated by the list components when they scroll
    let visibleRangeStart = $state(0)
    let visibleRangeEnd = $state(100)

    // The pending-load promise machinery, the streaming load pipeline, and the
    // drop-foreign token model live in the listing loader (`listing-loader.ts`).
    // FilePane keeps thin exported delegates for the FilePaneAPI surface.

    // Handle cancellation during loading (called from DualPaneExplorer on ESC)
    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function handleCancelLoading() {
        if (sortHold.cancel() || tagFilter.hold.cancel()) return
        if (activation.cancelProbe()) return
        loader.handleCancelLoading()
    }

    // Navigate to a specific path with optional item selection (used when cancelling navigation).
    // Returns a Promise that resolves when the directory listing completes, or rejects on error.
    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function navigateToPath(path: string, selectName?: string): Promise<void> {
        shareList.noteListingStarted(path)
        return loader.navigateToPath({ path, selectName })
    }

    // Mouse handling: row select (plain / Shift / Cmd), the context menu's
    // selection-vs-entry rule, the focus click, and the background double-click
    // that goes up a folder. All in `pane-pointer.ts`.
    const pointer = createPanePointer({
        getCursorIndex: () => cursorIndex,
        // A row click moves the cursor, which ends the filter's typing burst like an arrow does.
        setCursorIndex: (index) => {
            cursorIndex = index
            filterTyping.end()
        },
        getHasParent: () => hasParent,
        getListingId: () => listingId,
        getIncludeHidden: () => includeHidden,
        getVolumeId: () => volumeId,
        getPaneSide: () => paneId,
        getSelectedIndices: () => Array.from(selection.selectedIndices),
        getRowSequence: rowState.getSequence,
        getSelectedFilesTotalSize: () => contextMenuSelectionSizeBytes(selectionInfo.stats),
        onRequestFocus: () => onRequestFocus?.(),
        fetchCursorEntry: () => void selectionInfo.fetchEntry(),
        extendSelectionFromMouse: ({ index, cursorIndex: cursor, hasParent: parent }) =>
            { selection.handleShiftMouseNavigation(index, cursor, parent); },
        toggleSelectionAt: (index, parent) => { selection.toggleAt(index, parent); },
        clearRangeState: () => { selection.clearRangeState(); },
        clearJump: () => { jump.clear(); },
        navigateToParent: () => void navigateToParent(),
    })
    const handleSelect = pointer.handleSelect
    // A `..` out of an SMB share's top folder is no folder to favorite, so it has no menu; a
    // share list's rows and the Servers list's get their own menu (the `RowMenuHostAPI` beside the path), ❌ never the file menu.
    const handleContextMenu: typeof pointer.handleContextMenu = (entry, anchor) => {
        if (caps.kind === 'share-list' || caps.kind === 'network') { locationBar?.openRowMenu(entry, anchor); return Promise.resolve() }
        return entry.name === '..' && topParent.leadsOutHere ? Promise.resolve() : pointer.handleContextMenu(entry, anchor)
    }

    // Opening an entry (Enter, double-click, or a popup choice; ⌘↓ and ⇧⏎ are `browseInside` / `openInDefaultApp`): the redirect
    // arm, the archive/bundle Enter policy, the browse-in-place arm, the viewer
    // interim for files inside an archive, and the search-results "leave the
    // snapshot volume first" rule all live in `entry-activation.ts`.
    const activation = createEntryActivation({
        getCurrentPath: () => currentPath,
        setCurrentPath: (path) => {
            currentPath = path
        },
        getCanonicalPath: () => canonicalPath,
        getVolumeId: () => volumeId,
        getListingId: () => listingId,
        getIsSearchResultsView: () => isSearchResultsView,
        loadDirectory: (args) => loader.loadDirectory(args),
        // The popup exists only for the `ask` policy, so the highlight starts there.
        openEnterMenu: (entry) => {
            enterMenu.openFor(entry, 'ask')
        },
        onGoToLocation: (location) => onGoToLocation?.(location),
        findArchiveSetFirstPart: (name) => getArchiveSetFirstPart(listingId, name, includeHidden),
        probeSfxArchive: ({ path, probeId }) => probeSfxArchive(volumeId, path, probeId),
        cancelSfxProbe: (probeId) => { void cancelSfxProbe(probeId) },
        linkTargetIsDir: (path) => linkTargetIsDir(volumeId, path),
        archiveWritability: ({ path }) => archiveWritability(volumeId, path),
    })
    // `..` out of a server's top folder goes where Go to parent does there; a share on a
    // server's share list mounts.
    const handleNavigate = (entry: FileEntry): Promise<void> =>
        (entry.name === '..' && topParent.leave()) || shareList.openShare(entry)
            ? Promise.resolve() : activation.handleNavigate(entry)
    /** The rows a selection-wide open reads, live (`selected-entries.ts`). */
    const selectionSource = { getListingId, getSelectedIndices, getCursorIndex, hasParentEntry, getLastSequence,
        getIncludeHidden: () => includeHidden,
        getSearchResults: () => (isSearchResultsView ? (searchResultsViewRef?.getEntries() ?? []) : null) }
    /** The selected files F3 steps through, with the cursor on one of several. */
    export function readViewerSelection(): Promise<ViewerSelection> {
        return readViewerSelectionOf(selectionSource)
    }
    // Enter, or ⌘↓ on a plain file, with several files selected, when the person had it open them all
    // (`selection-open.ts`). The keys only: a double-click, the menu's Open, and the tools act on one row.
    const selectionOpen = createSelectionOpen({
        getSelectedCount: () => selection.selectedIndices.size,
        readSelectedEntries: (want) => readSelectedEntries(selectionSource, want),
        getVolumeId: () => volumeId,
        activationOf: activation.activationOf,
        goesToAnApp: activation.goesToAnApp,
        openCursorEntry: (entry) => void handleNavigate(entry),
    })
    // Browse inside (⌘↓): the same two pane-level doors first, then `entry-activation.ts`.
    const browseInsideEntry = (entry: FileEntry, openPlainFile?: (entry: FileEntry) => Promise<void>): Promise<void> =>
        (entry.name === '..' && topParent.leave()) || shareList.openShare(entry)
            ? Promise.resolve() : activation.browseInside(entry, openPlainFile)
    const browseInsideByKey = (entry: FileEntry) => void browseInsideEntry(entry, selectionOpen.open)

    // The breadcrumb's three interactions (ancestor click, right-click menu with
    // its eject item, volume switch).
    const breadcrumb = createBreadcrumbHandlers({
        getCurrentVolumeInfo: () => currentVolumeInfo,
        navigateToPath: (path) => navigateToPath(path),
        setCurrentPath: (path) => {
            currentPath = path
        },
        onVolumeChange: (change) => {
            placeConnect.picked(change.volumeId)
            onVolumeChange?.(change)
        },
        onRequestFocus: () => onRequestFocus?.(),
        holdsListing: () => placeConnect.holdsListing,
        loadDirectory: (path) => void loader.loadDirectory({ path }),
    })

    // Cursor movement for the Brief/Full list views (arrows, Page/Home/End,
    // Shift-extend). The per-view step math lives in `../navigation/keyboard-shortcuts`
    // and the list components; this factory is the glue turning a keystroke into a
    // cursor move + scroll + selection fill. `applyNavigation` stays reachable for
    // `toggleSelectionAndMoveDownAtCursor`.
    const cursorNav = createCursorNavKeys({
        getCursorIndex: () => cursorIndex,
        applyCursor: (index: number) => {
            cursorIndex = index
        },
        extendSelection: (move) => selection.handleShiftKeyboardNavigation(move),
        getHasParent: () => hasParent,
        getEffectiveTotalCount: () => trailing.cursorRows(),
        getBriefListRef: () => briefListRef,
        getFullListRef: () => fullListRef,
    })

    /** The list view on screen, for row reads and scrolling. */
    function activeListRef(): ListViewAPI | undefined {
        return viewMode === 'brief' ? briefListRef : fullListRef
    }

    /** Gets the file entry under the cursor from the current list view */
    function getEntryUnderCursor(): FileEntry | undefined {
        return activeListRef()?.getEntryAt(cursorIndex)
    }

    /** Lands the cursor on a row and scrolls it into view. */
    function moveCursorTo(index: number): void {
        cursorNav.applyNavigation({ newIndex: index, listRef: activeListRef() })
    }

    /**
     *  Opens the entry under the cursor exactly like pressing Enter: navigates into a
     *  directory or hands a file to the OS default app. Returns a promise that resolves
     *  once the action completes (or rejects on failure), so callers (the MCP
     *  `open_under_cursor` round-trip) can ack on real completion rather than guessing.
     */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer/MCP
    export async function openCursorItem(): Promise<void> {
        if (isSearchResultsView) {
            searchResultsViewRef?.openCursorItem()
            return
        }
        if (trailing.activateUnderCursor()) return
        const entry = getEntryUnderCursor()
        if (!entry) {
            throw new Error('No entry under cursor')
        }
        await handleNavigate(entry)
    }

    function entryForTool(): FileEntry | undefined {
        return isSearchResultsView ? searchResultsViewRef?.getCursorEntry() : getEntryUnderCursor()
    }

    /** Browse inside the cursor's entry (the palette's Browse inside; the keys go through `keyRouter`). */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function browseInsideCursorItem(): Promise<void> {
        if (!isSearchResultsView && trailing.activateUnderCursor()) return
        const entry = entryForTool()
        if (entry) await browseInsideEntry(entry)
    }

    /** Open the cursor's entry in its default app (the palette's Open in app). */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function openCursorItemInDefaultApp(): Promise<void> {
        if (!isSearchResultsView && trailing.isUnderCursor()) return
        const entry = entryForTool()
        if (entry) await activation.openInDefaultApp(entry)
    }

    /** Open the "Open with" menu for the selection, else the cursor's entry (⌃O), or close it. */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function toggleOpenWithMenu(): Promise<void> {
        await openWithMenu?.toggle()
    }

    /** View the cursor's entry in the app a Cmdr rule names for it (⌥F3), else open it in its app. */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function viewCursorItemInApp(): Promise<void> {
        if (!isSearchResultsView && trailing.isUnderCursor()) return
        const entry = entryForTool()
        if (entry) await activation.viewInApp(entry)
    }

    /**
     * Open a folder row in a new tab of this pane: in front for the right-click menu (the cursor
     * row, `nav.openInNewTab`), behind for a middle click. Anything that isn't a folder a tab can
     * show does nothing (`folderTabLocation`).
     */
    async function openFolderInNewTab(entry: FileEntry, background: boolean): Promise<void> {
        const location = await folderTabLocation(entry, { volumeId, isSearchResults: isSearchResultsView })
        if (!location) return
        onOpenInNewTab?.({ location, background, cursorFilename: background ? null : entry.name })
    }

    /** The cursor's folder in a new tab, switched to (the palette and the right-click menu). */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function openCursorFolderInNewTab(): Promise<void> {
        if (!isSearchResultsView && trailing.isUnderCursor()) return
        const entry = entryForTool()
        if (entry) await openFolderInNewTab(entry, false)
    }

    /** Where the cursor folder's tab in the other pane would land (`nav.openInNewTabInOtherPane`). */
    // noinspection JSUnusedGlobalSymbols -- Used dynamically by DualPaneExplorer
    export async function getCursorFolderTabLocation(): Promise<Location | null> {
        const entry = await refreshCursorEntry()
        // A `..` leading out of its volume is no folder a tab can show.
        if (!entry || (entry.name === '..' && topParent.leadsOutHere)) return null
        return folderTabLocation(entry, { volumeId, isSearchResults: isSearchResultsView })
    }

    /** What opening the cursor's entry would do. */
    export function describeCursorItem(): CursorItemDescription | null {
        const entry = entryForTool()
        return entry ? activation.describe(entry) : null
    }

    /** `openCursorItem` for a tool, checked against what a person agreed to. */
    export async function openCursorItemForTool(gate: ToolOpenGate): Promise<ToolOpenAnswer> {
        if (trailing.isUnderCursor()) {
            // An action, not a file: a gate a person agreed to names a path it never had.
            if ('expectedPath' in gate) return 'changedWhileAsking'
            trailing.run()
            return 'opened'
        }
        const entry = entryForTool()
        if (!entry) throw new Error('No entry under cursor')
        if (shareList.openShare(entry)) return 'opened'
        return activation.openForTool(entry, gate)
    }

    // Search-results pane keyboard: the pure `computeSearchPaneKeyAction` dispatch
    // stays in `search-results-keys.ts`; the side-effect wiring (view/edit-file,
    // toggle, move + shift-extend) lives in `search-pane-keys.ts`. The snapshot
    // pane has no `..` row, so selection runs with `hasParent = false`.
    const searchPaneKeys = createSearchPaneKeys({
        getCursorIndex: () => cursorIndex,
        setCursorIndex: (index: number) => void setCursorIndex(index),
        getSearchResultsCount: () => searchResultsCount,
        getVisibleItemsCount: () => fullListRef?.getVisibleItemsCount?.() ?? 20,
        getSnapshotEntryAt: (index: number) => searchSnapshot?.entries[index],
        getSnapshotVolumeId: () => searchSnapshot?.volumeId,
        extendSelection: (move) => selection.handleShiftKeyboardNavigation({ ...move, hasParent: false }),
        toggleSelectionAt: (index: number) => selection.toggleAt(index, false),
        openCursorItem: () => {
            const entry = entryForTool()
            if (entry) void selectionOpen.open(entry)
        },
        browseInsideCursorItem: () => {
            const entry = entryForTool()
            if (entry) browseInsideByKey(entry)
        },
        revealCursorItem: () => {
            const path = searchSnapshot?.entries[cursorIndex]?.path
            if (path) onRevealSearchResult?.(path)
        },
    })

    // Keydown routing for a focused pane: the rename / search-results
    // bails, the open + parent keys, the Selection dialog's `+` / `-`, the six
    // selection commands, and the Brief/Full split. All of it in
    // `pane-key-router.ts`; the pane keeps the refs and state it reads.
    const keyRouter = createPaneKeyRouter({
        getRenameActive: () => rename.active,
        handleShareMountKeyDown: (e) => shareList.mount.handleKeyDown(e),
        handleErrorScreenKeyDown: (e) => errorPaneRef?.handleKeyDown(e) ?? false,
        getIsSearchResultsView: () => isSearchResultsView,
        getViewMode: () => viewMode,
        getHasParent: () => hasParent,
        getEntryUnderCursor,
        activateTrailingRow: trailing.activateUnderCursor,
        handleSearchResultsKeyDown: (e) => { searchPaneKeys.handleSearchResultsKeyDown(e); },
        handleBriefModeKeys: (e) => { cursorNav.handleBriefModeKeys(e); },
        handleFullModeKeys: (e) => { cursorNav.handleFullModeKeys(e); },
        openEntry: (entry) => void selectionOpen.open(entry),
        browseInside: browseInsideByKey,
        openInDefaultApp: (entry) => void activation.openInDefaultApp(entry),
        navigateToParent: () => void navigateToParent(),
        onCommand: (commandId) => onCommand?.(commandId),
        toggleSelectionAtCursor: () => { countFolderOnSpace(selection.toggleAt(cursorIndex, hasParent)); },
        toggleSelectionAndMoveDown: toggleSelectionAndMoveDownAtCursor,
        selectAll: () => void selectAll(),
        deselectAll: () => { selection.deselectAll(); },
        invertSelection: () => void invertSelection(),
        selectSameKind: () => { void selectSameKind(); },
        clearRangeState: () => { selection.clearRangeState(); },
    })

    // Exported so DualPaneExplorer can forward keyboard events
    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function handleKeyDown(e: KeyboardEvent) {
        keyRouter.handleKeyDown(e)
    }

    // noinspection JSUnusedGlobalSymbols -- Used dynamically
    export function handleKeyUp(e: KeyboardEvent) {
        keyRouter.handleKeyUp(e)
    }

    /** Focuses the location bar's first control (the volume button); false before it mounts. */
    export function focusControls(): boolean {
        return locationBar?.focusControls() ?? false
    }

    /** Focuses whichever file list this pane shows; false when it shows none. */
    export function focusList(): boolean {
        return (
            (briefListRef?.focusList() ?? false) ||
            (fullListRef?.focusList() ?? false) ||
            (searchResultsViewRef?.focusList() ?? false)
        )
    }

    /** Says `message` through the pane's polite live region (`#lib/ui/LiveAnnouncer.svelte`). */
    export function announce(message: string): void {
        announcer?.announce(message)
    }

    /** Debug only: inject a typed error into this pane to preview the error state. */
    export function injectError(injected: ListingError) {
        error = null
        listingError = injected
        loading = false
    }

    /**
     * Reactive: the full-pane error this pane shows (`PaneErrorState`), `unreachable` first
     * as the markup checks it first. Quick Look closes on any (`getPathUnderCursor()` means
     * nothing there), and ⌘R retries a `listing-failed` one (`pane-commands.ts::refreshPane`).
     */
    export function getErrorState(): PaneErrorState | null {
        if (unreachable !== null) return 'unreachable'
        return friendlyError !== null ? 'listing-failed' : null
    }

    // A listing landed or includeHidden changed: cancel rename, re-sync count + cursor (`hidden-files-resync.ts`).
    const hiddenFilesResync = createHiddenFilesResync(() => listingId)
    $effect(() => {
        if (listingId && !loading) {
            // Cancel rename on hidden files toggle (spec: sort change / toggle hidden = cancel)
            untrack(() => {
                rename.cancel()
            })
            void hiddenFilesResync.resync({
                listingId,
                includeHidden,
                rowState,
                getSortState: () => ({ cursorFilename: selectionInfo.entry?.name, hasParent,
                    backendSelection: toBackendSelection(selection.getMirrorSelection(), hasParent) }),
                applyResult: applyRowResult,
            })
        }
    })

    // A tab that timed out at startup shows the unreachable banner; a successful
    // Retry clears it, and nothing else would load the listing. The decision
    // (including the "path changed, so the effect below owns it" case) is pure,
    // in `path-sync.ts`.
    let prevUnreachable = $state(unreachable)

    $effect(() => {
        if (shouldReloadAfterReachable({
            prevUnreachable,
            unreachable,
            initialPath,
            currentPath: untrack(() => currentPath),
        })) {
            log.info('Tab became reachable (retry succeeded), loading directory: {loadPath}', { loadPath: initialPath })
            void loader.loadDirectory({ path: initialPath })
            void refreshVolumeSpace()
        }
        prevUnreachable = unreachable
    })

    // Reactive path loading on persistence restore and prop changes. The truth
    // table is pure, in `path-sync.ts`.
    let heldForPlace = false
    $effect(() => {
        const holdsPlace = placeConnect.holdsListing
        // Entering a place loads it already; this is for a hold that ended any other way.
        const released = heldForPlace && !holdsPlace && untrack(() => !loading && listingId === '')
        // The rows of the folder the pane left are no rows of this server: nothing may act on them.
        if (holdsPlace && !heldForPlace) {
            untrack(() => {
                loader.leaveListing()
                selectionInfo.clear()
            })
        }
        heldForPlace = holdsPlace
        const action = resolveInitialPathAction({
            initialPath, // Track this
            currentPath: untrack(() => currentPath), // Don't track: user navigation changes this
            isSearchResultsView,
            isHeld: deviceConnect.holdsListing || holdsPlace,
            released,
        })

        switch (action.kind) {
            case 'load':
                log.debug('[FilePane] initialPath effect: triggering loadDirectory, paneId={paneId}, newPath={newPath}', {
                    paneId,
                    newPath: action.path,
                })
                currentPath = action.path
                // `..` out of a server's top folder onto this volume lands on the row it came from.
                void loader.loadDirectory({ path: action.path, selectPath: takeLanding(paneId, action.path) })
                break
            case 'sync-path':
                currentPath = action.path
                if (isSearchResultsView) untrack(() => { loader.leaveListing() })
                break
            case 'none':
                break
        }
    })

    // Update global menu context when cursor position or focus changes (debounced: only matters for right-click)
    $effect(() => {
        if (!isFocused) return
        const entry = selectionInfo.entry
        if (entry && entry.name !== '..') {
            debouncedMenuContext.call()
        }
    })

    // Everything the Services payload reads EXCEPT the selection itself, which
    // arrives on `createSelectionState`'s exact `onChanged`. Gated on focus like
    // the menu context above: one pane owns the answer at a time, and taking focus
    // is itself a trigger, so the newly-focused pane overwrites the other's push.
    $effect(() => {
        if (!isFocused) return
        // `softRefreshTick` moves on every applied diff, and with it the revision the
        // pushed rows belong to: a stale one would refuse every service until the
        // selection changed.
        dependOn(selectionInfo.entry, caps.kind, listingId, includeHidden, hasParent, searchSnapshot, softRefreshTick)
        debouncedServicesSelection.call()
    })

    // What "Select all of the same kind" would do right now, for the command
    // palette's row label. Focus-gated like the two effects above: one pane owns
    // the answer, and the blurred pane bails instead of clobbering it. The
    // COMMAND never reads this — it re-reads the cursor row when it runs.
    $effect(() => {
        if (!isFocused) return
        publishSameKindTarget(sameKindTargetFor(selectionInfo.entry))
    })

    // The pane's cursor-entry + listing-stats feed: the two fetchers, their
    // debounce/throttle wrappers, the cursor-move and selection-change effects,
    // and the search-results snapshot mirror live in a `*.svelte.ts` factory.
    // Created here so its effects keep their place in the pane's effect order.
    const selectionInfo = createSelectionInfoFeed({
        getListingId: () => listingId,
        getLoading: () => loading,
        getTotalCount: () => totalCount,
        getCursorIndex: () => cursorIndex,
        getRowRevision: () => cacheGeneration,
        getHasParent: () => hasParent,
        getCanonicalPath: () => canonicalPath,
        getIncludeHidden: () => includeHidden,
        getIsSearchResultsView: () => isSearchResultsView,
        getSearchSnapshot: () => searchSnapshot,
        getSelectedIndices: () => Array.from(selection.selectedIndices),
        getSelectionSize: () => selection.selectedIndices.size,
        getMirrorSelection: () => selection.getMirrorSelection(),
        syncMcp: () => {
            debouncedSyncMcp.call()
        },
        onCursorRow: (index: number, rowPath: string) => {
            historyCursor.reportRow(index, rowPath)
        },
        getLastSequence,
    })

    // Scroll the entry under the cursor into view when view mode changes
    $effect(() => {
        dependOn(viewMode)
        void tick().then(() => {
            const listRef = viewMode === 'brief' ? briefListRef : fullListRef
            listRef?.scrollToIndex(cursorIndex)
        })
    })

    // File-watcher sync: directory-diff reconciliation (cursor + selection),
    // write-source-items-done gradual deselection, and directory-deleted fallback.
    // Registered once during init; deps pass reactive reads via getters and the
    // few mutations back via setters/callbacks (see `listing-diff-sync.svelte.ts`).
    initListingDiffSync({
        rowState,
        selection,
        rename,
        renameFlow,
        getListingId: () => listingId,
        getIncludeHidden: () => includeHidden,
        getHasParent: () => hasParent,
        getCursorIndex: () => cursorIndex,
        setCursorIndex,
        applyCursorIndex: (index: number) => {
            cursorIndex = index
        },
        getVolumePath: () => volumePath,
        getVolumeId: () => volumeId,
        getOperationSelectedNames: () => operationHold.names,
        setTotalCount: (count: number) => {
            totalCount = count
        },
        setHiddenCount: (count: number) => {
            hiddenCount = count
        },
        setUnlistedCount: (count: number) => {
            unlistedCount = count
        },
        setEffectiveSortBy: (column) => {
            effectiveSortBy = column
        },
        bumpSoftRefreshTick: () => {
            softRefreshTick++
        },
        syncMcp: () => { debouncedSyncMcp.call() },
        scheduleColumnWidthRefetch,
        fetchEntryUnderCursor: () => void selectionInfo.fetchEntry(),
        fetchListingStats: () => void selectionInfo.fetchStats(),
        onRequestFocus: () => { renameFlow.restoreFocusAfterEditor(); },
        navigateToFallback: loader.navigateToFallback,
        adoptStoredPath,
        bumpCacheGeneration: () => {
            cacheGeneration++
        },
    })

    // A snapshot pane's rows can vanish under a live selection (a delete from this
    // pane, from another window, or a move purging its sources), and no listing diff
    // covers it. Remaps cursor + selection by path; inert on every other pane.
    createSnapshotSelectionSync({
        getSnapshotEntries: () => searchSnapshot?.entries,
        getCursorIndex: () => cursorIndex,
        getSelectedIndices: () => selection.getSelectedIndices(),
        setSelectedIndices: (indices: number[]) => {
            selection.setSelectedIndices(indices)
        },
        applyCursorIndex: (index: number) => {
            cursorIndex = index
        },
    })

    // After the snapshot remap above, so a Back onto a snapshot lands its restore last.
    const historyCursor = createHistoryCursorSync({
        getCursorIndex: () => cursorIndex,
        getShownLocation: () => {
            const settled = isSearchResultsView ? searchSnapshot !== undefined : listingId !== '' && !loading
            return settled ? { volumeId, path: currentPath } : null
        },
        getSnapshotRows: () => searchSnapshot?.entries,
        getCurrentPath: () => currentPath,
        setCursorIndex: (index: number) => void setCursorIndex(index),
        onReading: onCursorReading,
    })

    // The pane's MTP device being unplugged: the listener re-registers itself on
    // every volume switch, so it can't fire on a stale device id.
    // (`mtp-disconnect-watch.svelte.ts`.)
    createMtpDisconnectWatch({
        getVolumeId: () => volumeId,
        onFatal: (message) => onMtpFatalError?.(message),
    })

    // NOTE: MTP file watching now uses the unified directory-diff event system
    // (same as local volumes). The existing directory-diff listener above handles
    // both local and MTP changes, providing smooth incremental updates.

    onMount(() => {
        // Fetch user home dir for breadcrumb display (~ substitution)
        void getHomeFolder()
            .then((home) => {
                userHomePath = home
            })
            .catch((error: unknown) => {
                log.warn('Could not resolve the home folder: {error}', { error })
            })

        // Live disk-space updates from the backend poller (typed event).
        diskSpace.startListening()

        // Skip directory loading for the search-results snapshot.
        log.debug(
            '[FilePane] onMount: paneId={paneId}, volumeId={volumeId}, currentPath={currentPath}',
            { paneId, volumeId, currentPath },
        )
        if (unreachable) {
            log.debug('[FilePane] onMount: SKIPPING loadDirectory for unreachable tab, paneId={paneId}', { paneId })
            loading = false
        } else if (deviceConnect.holdsListing || placeConnect.holdsListing) {
            // A phone (a restored tab), or a picked server: the dial owns the pane until it answers.
            log.debug('[FilePane] onMount: SKIPPING loadDirectory while a connect holds the pane, paneId={paneId}', { paneId })
            loading = false
        } else if (!isSearchResultsView) {
            log.debug('[FilePane] onMount: triggering loadDirectory for paneId={paneId}', { paneId })
            // A restored share-list tab comes back as the Servers list, on that server's row.
            void loader.loadDirectory({ path: currentPath, selectPath: takeLanding(paneId, currentPath) })
        } else {
            log.debug('[FilePane] onMount: SKIPPING loadDirectory for paneId={paneId}', { paneId })
            // Clear the initial `loading = true` for the search-results pane: it doesn't go through
            // the loadDirectory pipeline that would otherwise flip it false. Without this clear,
            // the LoadingIcon stays up forever and the virtual view never renders.
            loading = false
        }

        // Start the idle sync-status poll and the image-index enrichment listeners.
        overlays.start()

        // Detect a directory deleted behind our back and walk up to the nearest
        // surviving parent (`deleted-dir-poll.ts`).
        deletedDirPoll.start()
    })

    onDestroy(() => {
        // Stop the background Finder-tag sweep, cancel the active listing, drop its
        // per-path icons, and unlisten the six streaming listeners. All loader-owned.
        loader.cleanup()
        deletedDirPoll.stop()
        // Drop the badge feeds' poll, retry timer, enrichment listeners, and pending refresh.
        overlays.cleanup()
        selectionInfo.cleanup()
        debouncedMenuContext.cancel()
        rename.dispose()
        debouncedServicesSelection.cancel()
        debouncedSyncMcp.cancel()
        indexSizesSyncMcp.cancel()
        // Stop type-to-jump timers so they can't fire after the FilePane is gone
        // (otherwise orphan setTimeouts mutate $state slots on the dead instance).
        jump.dispose()
        tagFilter.dispose()
        // Drop the disk-space live listener + this pane's space watch.
        diskSpace.cleanup()
        // Drop the git subscriptions (setting listeners + repo watcher) on unmount.
        gitBrowser.cleanup()
        // The teardown above ended this pane's listing; a resync mid-flight must stop quietly.
        hiddenFilesResync.dispose()
        rowState.dispose()
    })
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
    bind:this={paneEl}
    class="file-pane"
    class:is-focused={isFocused}
    onclick={pointer.handlePaneClick}
    onpointerdown={pointer.handlePanePointerDown}
    onmousedown={pointer.handlePaneMouseDown}
    ondblclick={pointer.handlePaneBackgroundDblClick}
    onkeydown={() => {}}
    role="region"
    aria-label={tString('fileExplorer.pane.filePaneAriaLabel', { side: paneId })}
    style={paneTintBg ? `--color-pane-bg: ${paneTintBg}` : undefined}
    data-pane-tint={paneTintName ?? undefined}
    data-listing-id={listingId || undefined}
>
    <LiveAnnouncer bind:this={announcer} data-pane-announcer />
    <LocationBar
        bind:this={locationBar}
        {paneId}
        {volumeId}
        {volumePath}
        {currentPath}
        {userHomePath}
        containingVolumeId={paneVolume.containingVolumeId}
        kind={caps.kind}
        searchLabel={searchSnapshot?.label}
        repoChipInfo={gitBrowser.showRepoChip ? gitBrowser.gitRepoInfo : null}
        onVolumeChange={breadcrumb.handleVolumeChange}
        onSwitchPane={() => onSwitchVolumeChooserPane?.()}
        onContextMenu={breadcrumb.handleContextMenu}
        onSegmentClick={breadcrumb.handleSegmentClick}
        onListed={() => void navigateToPath(currentPath)}
        onOpenRow={(entry: FileEntry) => void handleNavigate(entry)}
    />
    <!-- A phone reached over MTP: one quiet line offering the fuller way in.
         Self-gating (its own settings and volume-list reads), so the pane
         renders it unconditionally and it decides. -->
    <AdbHint {volumeId} />
    <!-- The Servers list with networking off: why no nearby server shows, and the way to
         turn it on. Self-gating on the kind and the setting, like `AdbHint`. -->
    <NetworkOffNote kind={caps.kind} />
    {#if unlistedNote !== null}
        <PaneNote>{unlistedNote}</PaneNote>
    {/if}
    <div class="content">
        {#snippet listLoadingView()}
            {@const hold = showLoadingView ? null : shownHold}
            <LoadingIcon
                openingFolder={!hold && openingFolder}
                loadedCount={hold ? undefined : loadingCount}
                phase={hold ? hold.phase : loadingPhase}
                reason={hold === tagFilter.hold ? 'filter' : 'sort'}
                finalizingCount={hold ? undefined : finalizingCount}
                showCancelHint={true}
                mountedAfterMs={hold ? LISTING_LOADING_DELAY_MS : listingPresentation.loadingShownAfterMs}
            />
        {/snippet}
        <PaneBadges
            bind:this={badges}
            {jump}
            filter={quickFilter}
            session={quickFilterSession}
            {tagFilter}
            onTogglePopover={() => onToggleTagFilter?.()}
        />
        {#if unreachable}
            <VolumeUnreachableBanner
                originalPath={unreachable.originalPath}
                retrying={unreachable.retrying}
                onRetry={() => onRetryUnreachable?.()}
                onOpenHome={() => onOpenHome?.()}
            />
        {:else if placeConnect.state}
            <RemoteConnectView name={currentVolumeInfo?.name ?? volumeId} address={remoteAddress} state={placeConnect.state} />
        {:else if deviceConnect.state}
            <RemoteConnectView name={currentVolumeInfo?.name ?? volumeId} state={deviceConnect.state} />
        {:else if smbView.remoteConnectState}
            <RemoteConnectView
                name={currentVolumeInfo?.name ?? volumePath}
                address={remoteAddress}
                state={smbView.remoteConnectState}
            />
        {:else if smbView.showGaveUp}
            <VolumeUnreachableBanner
                originalPath={currentVolumeInfo?.name ?? volumePath}
                retrying={false}
                onRetry={smbView.handleRetryNow}
                gaveUp={true}
                onDisconnect={smbView.handleSmbReconnectDisconnect}
            />
        {:else if shareList.mount.view}
            <!-- A share's mount: keyed on the wait, so a retry's wait starts with the view's own quiet reveal again. -->
            {#key shareList.mount.view.state.kind === 'connecting'}
                <RemoteConnectView bind:this={shareMountViewRef} name={shareList.mount.view.name} server={shareList.mount.view.server} address={shareList.mount.view.address} state={shareList.mount.view.state} />
            {/key}
        {:else if paneViewKind === 'search-results'}
            <SearchResultsView
                bind:this={searchResultsViewRef}
                paneSide={paneId}
                path={currentPath}
                {cursorIndex}
                {isFocused}
                listLabel={locationLabel}
                onCursorRowLanded={locationAnnouncer.cursorRowLanded}
                selectedIndices={selection.selectedIndices}
                onNavigate={(entry: FileEntry) => { void handleNavigate(entry) }}
                onMiddleClick={(entry: FileEntry) => void openFolderInNewTab(entry, true)}
                onSelect={({ index, shiftKey, toggle }: SelectPayload) => {
                    // Reuse the regular pane's click semantics so shift-range
                    // and cmd-toggle behave identically. The snapshot pane has
                    // no `..` row, so `hasParent` is always false; `handleSelect`
                    // honours it via the bound `hasParent` state.
                    handleSelect({ index, shiftKey: shiftKey ?? false, toggle: toggle ?? false })
                }}
                onVisibleRangeChange={handleVisibleRangeChange}
                {onSortMenu}
                {sourceTab}
            />
        {:else if loading && stalled !== null}
            <ListingStalledView
                folderPath={currentPath}
                stalledOn={stalled.stalledOn}
                cloudDownload={stalled.cloudDownload}
                onRetry={() => navigateToPath(currentPath)}
                onGoBack={() => { loader.handleCancelLoading() }}
            />
        {:else if friendlyError && !showLoadingView}
            <ErrorPane
                bind:this={errorPaneRef}
                friendly={friendlyError}
                folderPath={currentPath}
                folderLabel={shareList.label}
                onRetry={() => navigateToPath(currentPath)}
                {canGoBack}
                onGoBack={() => onGoBack?.()}
                canGoUp={hasParent}
                onGoUp={() => void navigateToParent()}
                onGoHome={() => onOpenHome?.()}
                onOpenInApp={() => void openDiskImageInApp(volumeId, currentPath)}
                onReviewLinkConsent={() => {
                    linkConsentPair = friendlyError.linkConsent ?? null
                }}
                {onConnectThroughServers}
                {isFocused}
            />
            {#if linkConsentPair}
                <SmbLinkConsentDialog
                    server={linkConsentPair.server}
                    target={linkConsentPair.target}
                    onAllowed={() => {
                        linkConsentPair = null
                        void navigateToPath(currentPath)
                    }}
                    onCancel={() => {
                        linkConsentPair = null
                    }}
                />
            {/if}
        {:else if error && !showLoadingView}
            <div class="error-message">{error}</div>
        {:else if viewMode === 'brief'}
            <!-- ❗ The list stays mounted through a load, so its column header never blinks
                 out; only its rows give way to the loading view. -->
            <BriefList
                bind:this={briefListRef}
                {wantsTags}
                loadingOverlay={showCover ? listLoadingView : undefined}
                listingId={listingPresentation.listingId}
                getRowSequence={rowState.getSequence}
                {volumeId}
                totalCount={listingPresentation.totalCount}
                hiddenCount={listingPresentation.hiddenCount}
                isFiltered={quickFilter.isNarrowing}
                {listWords}
                {trailingRow}
                onActivateTrailingRow={trailing.run}
                {includeHidden}
                {cacheGeneration}
                {softRefreshTick}
                {cursorIndex}
                {isFocused}
                listLabel={locationLabel}
                onCursorRowLanded={locationAnnouncer.cursorRowLanded}
                syncStatusMap={overlays.syncStatusMap}
                indexStatusMap={overlays.indexStatusMap}
                folderCoverageMap={overlays.folderCoverageMap}
                selectedIndices={selection.selectedIndices}
                hasParent={listingPresentation.parentRow.hasParent}
                {sortBy}
                {sortOrder}
                {sortPinned}
                effectiveSortBy={listingPresentation.effectiveSortBy}
                renameState={rename.active ? rename : null}
                parentPath={listingPresentation.parentRow.parentPath}
                {currentPath}
                onSelect={handleSelect}
                onNavigate={handleNavigate}
                onContextMenu={handleContextMenu}
                onMiddleClick={(entry: FileEntry) => void openFolderInNewTab(entry, true)}
                onSyncStatusRequest={overlays.fetchSyncStatusForPaths}
                onIndexStatusRequest={overlays.fetchIndexStatusForPaths}
                onFolderCoverageRequest={overlays.fetchFolderCoverageForPaths}
                onSortChange={onSortChange
                    ? (column: SortColumn) => {
                          onSortChange(column)
                      }
                    : undefined}
                {onSortMenu}
                onVisibleRangeChange={handleVisibleRangeChange}
                onRenameInput={handleRenameInput}
                onRenameSubmit={handleRenameSubmit}
                onRenameCancel={handleRenameCancel}
                onRenameClickAway={handleRenameClickAway}
                onRenameStep={handleRenameStep}
                onRenameShakeEnd={handleRenameShakeEnd}
                onStartRename={startRename}
                onDragInitiate={clearJumpState}
                {sourceTab}
            />
            {#if loading || shownHold}
                <!-- Retained rows and the header are visual continuity only; loading still blocks every action. -->
                <div class="loading-shield" aria-hidden="true"></div>
            {/if}
        {:else}
            <FullList
                bind:this={fullListRef}
                {wantsTags}
                columnWidthsState={columnWidths}
                onColumnWidthsStateChange={onColumnWidthsChange}
                {visibleColumns}
                {onVisibleColumnsChange}
                {columnOrder}
                {onColumnOrderChange}
                loadingOverlay={showCover ? listLoadingView : undefined}
                listingId={listingPresentation.listingId}
                getRowSequence={rowState.getSequence}
                {volumeId}
                totalCount={listingPresentation.totalCount}
                hiddenCount={listingPresentation.hiddenCount}
                isFiltered={quickFilter.isNarrowing}
                {listWords}
                {trailingRow}
                onActivateTrailingRow={trailing.run}
                {includeHidden}
                {cacheGeneration}
                {softRefreshTick}
                {cursorIndex}
                {isFocused}
                listLabel={locationLabel}
                onCursorRowLanded={locationAnnouncer.cursorRowLanded}
                syncStatusMap={overlays.syncStatusMap}
                indexStatusMap={overlays.indexStatusMap}
                folderCoverageMap={overlays.folderCoverageMap}
                selectedIndices={selection.selectedIndices}
                hasParent={listingPresentation.parentRow.hasParent}
                {sortBy}
                {sortOrder}
                {sortPinned}
                effectiveSortBy={listingPresentation.effectiveSortBy}
                gitRepoRoot={gitBrowser.gitRepoInfo?.repoRoot ?? null}
                showGitColumn={gitBrowser.showGitStatusColumn}
                renameState={rename.active ? rename : null}
                parentPath={listingPresentation.parentRow.parentPath}
                {currentPath}
                onSelect={handleSelect}
                onNavigate={handleNavigate}
                onContextMenu={handleContextMenu}
                onMiddleClick={(entry: FileEntry) => void openFolderInNewTab(entry, true)}
                onSyncStatusRequest={overlays.fetchSyncStatusForPaths}
                onIndexStatusRequest={overlays.fetchIndexStatusForPaths}
                onFolderCoverageRequest={overlays.fetchFolderCoverageForPaths}
                onRenameInput={handleRenameInput}
                onRenameSubmit={handleRenameSubmit}
                onRenameCancel={handleRenameCancel}
                onRenameClickAway={handleRenameClickAway}
                onRenameStep={handleRenameStep}
                onRenameShakeEnd={handleRenameShakeEnd}
                onStartRename={startRename}
                onSortChange={onSortChange
                    ? (column: SortColumn) => {
                          onSortChange(column)
                      }
                    : undefined}
                {onSortMenu}
                onVisibleRangeChange={handleVisibleRangeChange}
                onDragInitiate={clearJumpState}
                {sourceTab}
            />
            {#if loading || shownHold}
                <div class="loading-shield" aria-hidden="true"></div>
            {/if}
        {/if}
    </div>
    <!-- The status footer: which panes get it, and which of those talk about disk
         space, is `pane-footer.ts`. A search-results pane counts its hits here but
         has no free space to report. -->
    {#if footer.selectionInfo}
        <DiskUsageBar showsSpace={footer.volumeSpace && !isDiskImageVolume} volumeSpace={diskSpace.volumeSpace} {mtpSpaceHint} />
        <SelectionInfo
            viewMode={isSearchResultsView ? 'full' : viewMode}
            volumeId={searchSnapshot?.volumeId ?? volumeId}
            entry={selectionInfo.entry}
            effectiveSortBy={isSearchResultsView ? (searchSnapshot?.sort?.effectiveSortBy ?? null) : listingPresentation.effectiveSortBy}
            stats={selectionInfo.stats}
            selectedCount={selection.selectedIndices.size}
            volumeSpace={diskSpace.volumeSpace}
            showVolumeSpace={footer.volumeSpace}
            totalMatches={searchSnapshot?.totalCount}
            showInFolderHint={isSearchResultsView}
            {mtpSpaceHint}
            countRows={listWords?.countRows}
            countsEmptyList={listWords?.countsEmptyList}
        />
    {/if}
</div>

<!-- Enter-behavior popup (archive/bundle set to Ask). The house `Menu` portals itself and
     renders nothing while closed, so this needs no `{#if}`; it owns keys (a document-capture
     listener), positioning, and pointer selection. -->
<Menu menu={enterMenu.menu} ariaLabel={tString('fileExplorer.archiveEnterMenu.ariaLabel')} />

<OpenWithMenu
    bind:this={openWithMenu}
    getPaneElement={() => paneEl ?? null}
    readRows={() =>
        readOpenWithRows({
            ...selectionSource,
            getCursorResult: () => searchResultsViewRef?.getCursorEntry(),
            isOnOtherRow: trailing.isUnderCursor,
        })}
    restoreFocus={() => onRequestFocus?.()}
/>

{#if renameFlow.extensionDialogState}
    <ExtensionChangeDialog
        oldExtension={renameFlow.extensionDialogState.oldExtension}
        newExtension={renameFlow.extensionDialogState.newExtension}
        isDirectory={renameFlow.extensionDialogState.isDirectory}
        startedBy={rename.target?.startedBy}
        onKeepOld={handleExtensionKeepOld}
        onUseNew={handleExtensionUseNew}
    />
{/if}

{#if renameFlow.conflictDialogState?.validity.conflict}
    <RenameConflictDialog
        renamedFile={{
            name: rename.target?.originalName ?? '',
            size: selectionInfo.entry?.size ?? 0,
            modifiedAt: selectionInfo.entry?.modifiedAt,
            isDirectory: rename.target?.isDirectory ?? false,
        }}
        existingFile={{
            name: renameFlow.conflictDialogState.validity.conflict.name,
            size: renameFlow.conflictDialogState.validity.conflict.size,
            modifiedAt: renameFlow.conflictDialogState.validity.conflict.modified ?? undefined,
            isDirectory: renameFlow.conflictDialogState.validity.conflict.isDirectory,
        }}
        supportsTrash={renameFlow.conflictDialogState.supportsTrash}
        startedBy={rename.target?.startedBy}
        onResolve={handleConflictResolve}
    />
{/if}

<style>
    .file-pane {
        flex: 1;
        display: flex;
        flex-direction: column;
        overflow: hidden;
        /* Pane bg propagation hook. The inline style on `.file-pane`
           overrides this with the tinted color when the user picks a
           tint for the volume's kind; otherwise it falls back to the
           untinted base, `--color-pane-base-bg` (the same token the tint
           mixes into). `.content` reads it so the bg actually paints
           where downstream views can see it (the file-pane itself sits
           behind .content, so an inline `background-color` here was
           invisible). Striped rows use a translucent overlay, so the
           tint shows through them too. */
        --color-pane-bg: var(--color-pane-base-bg);
    }

    .content {
        flex: 1;
        overflow: hidden;
        display: flex;
        flex-direction: column;
        /* Anchor for the badges (`PaneBadges`, absolutely positioned, bottom-right). */
        position: relative;
        /* The pane's single bg layer. `.content` is the only ancestor
           mounted continuously across every dynamic state (loading, error,
           MTP, file list, etc.), so painting it once here guarantees a
           stable backdrop with no transition frame where the parent's
           color leaks through. Downstream views (FullList / BriefList /
           ErrorPane / …) keep their interior elements transparent so this
           stays the single base layer. Highlights (selection, cursor) sit
           on top intentionally. `--color-pane-bg` tracks the user's per-volume
           tint (set inline on `.file-pane`); without a tint it resolves
           to `--color-pane-base-bg`. Text on that canvas defaults to the
           pane's own ink, `--color-pane-fg` (file names; cells with their
           own color keep it). */
        background-color: var(--color-pane-bg);
        color: var(--color-pane-fg);
    }

    .error-message {
        display: flex;
        align-items: center;
        justify-content: center;
        height: 100%;
        color: var(--color-error);
        text-align: center;
        padding: var(--spacing-lg);
    }

    .loading-shield {
        position: absolute;
        inset: 0;
    }
</style>
