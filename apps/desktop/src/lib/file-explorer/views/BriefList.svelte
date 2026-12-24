<script lang="ts">
    import { untrack, type Snippet } from 'svelte'
    import { dependOn } from '#lib/utils/reactivity.js'
    import { useScrollBoxSize, type ScrollBoxSize } from '#lib/utils/scroll-box-size-action.js'
    import type { FileEntry, SelectPayload, SortColumn, SortOrder, SyncStatus, VisibleRangePayload } from '../types'
    import type { FileIndexState, FolderCoverage, MenuAnchor } from '#lib/tauri-commands/index.js'
    import { calculateVirtualWindowVariable, getScrollToPositionVariable } from './virtual-scroll'
    import { handleNavigationShortcut } from '../navigation/keyboard-shortcuts'
    import { blocksClickToRename, rowSelectPayload } from './row-click'
    import { rightButtonDrags, startSelectionDragTracking, type DragFileInfo } from '../drag/drag-drop'
    import { collectFileInfos, planRowMouseDown } from './full-list-mouse'
    import { lowestIndex } from '../selection/first-selected-index'
    import type { SelectionReader } from '../selection/index-selection.svelte'
    import type { PressedPane } from '../pane/listing/pressed-rows'
    import {
        computeDragAutoScrollStep,
        type DragAutoScrollFrameResult,
        type DragAutoScrollPointer,
    } from '../drag/drag-auto-scroll'
    import { startClickToRename, cancelClickToRename } from '../rename/rename-activation'
    import SortableHeader from '../selection/SortableHeader.svelte'
    import EmptyFolderState from './EmptyFolderState.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import FileIcon from '../selection/FileIcon.svelte'
    import { openableBadgeFor } from '../pane/opening/openable-badge'
    import TagDots from '../selection/TagDots.svelte'
    import InlineRenameEditor from '../rename/InlineRenameEditor.svelte'
    import RenameOverlay from '../rename/RenameOverlay.svelte'
    import { renameEditorRow } from '../rename/rename-mount'
    import {
        getImageIndexBadge,
        getFolderCoverageBadge,
        createParentEntry,
        createRowKeys,
        getEntryAt as getEntryAtUtil,
        indexOfEntry as indexOfEntryUtil,
        fetchVisibleRange as fetchVisibleRangeUtil,
        calculateFetchRange,
        isRangeCached,
        shouldResetCache,
        refetchIconsForEntries,
        updateIndexSizesInPlace,
        applyFolderSizes,
        rowBadgeFor,
        type DirStats,
    } from './file-list-utils'
    import { fileRowAttributes, fileRowName, renderedCursorRow } from './file-row-a11y'
    import { tagsCellParts, tagsCellVisibleText } from './tags-cell'
    import { createListFocus } from './list-focus.svelte'
    import { markRunEdges } from './mark-run'
    import type { ListingIndexSizesChanged } from '#lib/tauri-commands/index.js'
    import {
        createBriefColumnWidths,
        clampColumnWidths,
        provisionalColumnWidth,
    } from './brief-column-widths.svelte'
    import { getDirStatsBatch } from '#lib/tauri-commands/index.js'
    import {
        buildDirSizeTooltip,
        isDirSizeUpdating,
        isHiddenRowDimmed,
        wordResticSnapshot,
        rowDescription,
    } from './full-list-utils'
    import {
        getRowHeight,
        getSizeMismatchWarning,
        getStripedRows,
        getBriefColumnWidthMode,
        getBriefColumnWidthMaxPx,
        getShowTags,
    } from '#lib/settings/reactive-settings.svelte.js'
    import { getEffectiveScale, onDebouncedScaleChange } from '#lib/text-size.svelte.js'
    import { onPaneFontChanged } from '#lib/font-metrics/pane-font.js'
    import { getSetting } from '#lib/settings/settings-store.js'
    import { formatNumber } from '../selection/selection-info-utils'
    import { isVolumeAggregating, getWalkedGround } from '#lib/indexing/index-state.svelte.js'
    import { isPathAffectedByWalk } from '#lib/indexing/walked-ground.js'
    import { noteRenderedFolderSizes } from '#lib/indexing/first-size-timing.js'
    import { isRestricted } from '#lib/stores/restricted-paths-store.svelte.js'
    import { restrictedFolderTooltip } from '#lib/system-strings.svelte.js'
    import StatusGlyph from '#lib/ui/StatusGlyph.svelte'

    const RESTRICTED_FOLDER_TOOLTIP = $derived(restrictedFolderTooltip())
    /* Short, because a screen reader reads it on every restricted row; the instruction above
       is the hover tooltip on the same glyph. */
    const RESTRICTED_FOLDER_LABEL = $derived(tString('fileExplorer.restrictedFolder.label'))
    /* Same split for an S3 object in cold storage (`inColdStorage`): a short name per row,
       the explanation on hover. */
    const ARCHIVED_FILE_LABEL = $derived(tString('fileExplorer.archivedFile.label'))
    const ARCHIVED_FILE_TOOLTIP = $derived(tString('fileExplorer.archivedFile.tooltip'))
    import { iconCacheCleared } from '#lib/icon-cache.js'
    import { escapeHtml, tooltip } from '#lib/tooltip/tooltip.js'
    import { shownName } from '#lib/path/escape.js'
    import type { RenameState, RenameSessionId } from '../rename/rename-state.svelte'
    import type { RenameStepDirection } from '../rename/rename-step'
    import { formatByteSizeTiered } from '#lib/units/index.js'
    import type { ListWords } from './list-words'
    import { cursorRowCount, trailingRowIndex, trailingRowWithin, widenTrailingColumn, type TrailingRow } from './trailing-row'
    import TrailingActionRow from './TrailingActionRow.svelte'
    import { createRowActivation } from './row-activation'
    import { sortFallbackNote } from '../pane/sorting/sort-fallback'

    interface Props {
        listingId: string
        /** The pane's applied listing revision, which `selectedIndices` belong to.
         *  A selection drag resolves its paths against it, read on the press. Every
         *  pane on a backend listing passes it; a `staticEntries` mount has no
         *  listing, drags its rows by path, and leaves it out. */
        getRowSequence?: () => number
        /** Volume id of the host pane. Recorded into the self-drag identity at
         *  drag start so an in-app drop builds its transfer from the source
         *  volume + the paths the volume knows, never the lossy pasteboard
         *  round-trip. `'root'` for a local pane. */
        volumeId: string
        totalCount: number
        /** Hidden items the pane hides while it shows no rows: the empty state's hint (`EmptyFolderState`). */
        hiddenCount?: number
        /** The quick filter is on, so an empty list says nothing matches it (`EmptyFolderState`). */
        isFiltered?: boolean
        /** The pane kind's own words for the `..` row, the empty state, and (Full) the Ext header. */
        listWords?: ListWords
        includeHidden: boolean
        cacheGeneration?: number
        /**
         * Bumped on every `directory-diff` event. Triggers a soft refresh
         * (refetch visible range in the background, keep existing entries
         * visible until new ones land). Use this instead of `cacheGeneration`
         * for diff-driven refreshes: a diff doesn't invalidate cold-context
         * metadata such as Brief column widths.
         */
        softRefreshTick?: number
        cursorIndex: number
        isFocused?: boolean
        syncStatusMap?: Record<string, SyncStatus>
        indexStatusMap?: Record<string, FileIndexState>
        /** Per-folder image-index coverage, keyed by folder path (folder-icon overlay). */
        folderCoverageMap?: Record<string, FolderCoverage>
        selectedIndices?: SelectionReader
        hasParent: boolean
        parentPath: string
        /** Path of the directory currently being listed (used to show its total on the ".." row). */
        currentPath: string
        sortBy: SortColumn
        sortOrder: SortOrder
        /**
         * The column the backend ordered the rows by, paired with `listingId`: `sortBy`, or
         * Modified for a date the location doesn't record. Brief rows show no date, so it only
         * puts the fallback glyph on the requested date's header button.
         */
        effectiveSortBy: SortColumn | null
        /** Rename state for inline editing */
        renameState?: RenameState | null
        onSelect: (args: SelectPayload) => void
        onNavigate: (entry: FileEntry) => void
        onContextMenu?: (entry: FileEntry) => void
        /** A middle click on a row (opens a folder in a background tab). */
        onMiddleClick?: (entry: FileEntry) => void
        onSyncStatusRequest?: (paths: string[]) => void
        onIndexStatusRequest?: (paths: string[]) => void
        onFolderCoverageRequest?: (folderPaths: string[]) => void
        onSortChange?: (column: SortColumn) => void
        /** Opens the header's Sort by popup (the three dates) at the pointer, on a right-click. */
        onSortMenu?: (anchor: MenuAnchor | null) => Promise<void>
        onVisibleRangeChange?: (args: VisibleRangePayload) => void
        /** Called when rename input value changes */
        onRenameInput?: (value: string) => void
        /** Called when rename is submitted (Enter) */
        onRenameSubmit?: () => void
        /** Called when rename is cancelled */
        onRenameCancel?: (sessionId: RenameSessionId) => void
        /** Called when the user clicks outside the rename editor (which saves) */
        onRenameClickAway?: () => void
        /** Called on a bare arrow in the editor: chain the rename to the row above or below */
        onRenameStep?: (direction: RenameStepDirection, sessionId: RenameSessionId) => void
        /** Called when shake animation ends */
        onRenameShakeEnd?: () => void
        /** Called when click-to-rename timer fires (user held click on cursor entry) */
        onStartRename?: () => void
        /** Called when a drag actually initiates (threshold crossed) from this view. */
        onDragInitiate?: () => void
        /**
         * The host pane's loading view. When set, it covers the row area while the
         * column header stays on screen, so a slow load never blinks the header out.
         */
        loadingOverlay?: Snippet
        /** The listbox's accessible name: which pane and folder ("Left pane, Documents"). */
        listLabel?: string
        /** The cursor row just landed as the active descendant after focus or a navigation. */
        onCursorRowLanded?: () => void
        /** The kind's last action row, drawn after every entry (`trailing-row.ts`). */
        trailingRow?: TrailingRow
        /** Runs the trailing row (a double-click or double tap on it). */
        onActivateTrailingRow?: () => void
        /**
         * The pane wants its rows' Finder tags (`pane/tags-wanted.ts`, derived once by the pane): visible
         * rows then read theirs first. Absent (search results, no backend listing) reads none.
         */
        wantsTags?: boolean
    }

    const {
        listingId,
        getRowSequence,
        volumeId,
        totalCount,
        hiddenCount = 0,
        isFiltered = false,
        listWords,
        includeHidden,
        cacheGeneration = 0,
        softRefreshTick = 0,
        cursorIndex,
        isFocused = true,
        syncStatusMap = {},
        indexStatusMap = {},
        folderCoverageMap = {},
        selectedIndices = new Set<number>(),
        hasParent,
        parentPath,
        currentPath,
        sortBy,
        sortOrder,
        effectiveSortBy,
        renameState = null,
        onSelect,
        onNavigate,
        onContextMenu,
        onMiddleClick,
        onSyncStatusRequest,
        onIndexStatusRequest,
        onFolderCoverageRequest,
        onSortChange,
        onSortMenu,
        onVisibleRangeChange,
        onRenameInput,
        onRenameSubmit,
        onRenameCancel,
        onRenameClickAway,
        onRenameStep,
        onRenameShakeEnd,
        onStartRename,
        onDragInitiate,
        loadingOverlay,
        listLabel,
        onCursorRowLanded,
        trailingRow,
        onActivateTrailingRow,
        wantsTags = false,
    }: Props = $props()

    /** Every row the list draws: the entries (`..` included, `totalCount`) and the trailing row. */
    const rowCount = $derived(cursorRowCount(totalCount, trailingRow))
    const trailingIndex = $derived(trailingRowIndex(totalCount, trailingRow))

    // Unique per mounted list, so the two panes never render the same row id.
    const listId = $props.id()

    /** Why the rows follow Modified, on the requested date's header button only. */
    const sortFallback = $derived(sortFallbackNote(sortBy, effectiveSortBy))
    function fallbackNoteFor(column: SortColumn): string | undefined {
        return column === sortBy ? sortFallback : undefined
    }

    // ==== Cached entries (prefetch buffer) ====
    let cachedEntries = $state<FileEntry[]>([])
    let cachedRange = $state({ start: 0, end: 0 })
    let isFetching = $state(false)
    let fetchEpoch = 0
    // The epoch `cachedEntries` was fetched in. After a cold context change the old
    // rows stay painted until the forced fetch lands, but they no longer match the
    // indices, so lookups must not hand them out as the entry under the cursor.
    let cachedEntriesEpoch = 0
    // The listing and `..` row `cachedEntries` were fetched under. Rows retained from
    // another listing paint under their own `..`: the new one can be one of the old
    // rows (`/a` → `/a/b/c` makes it `/a/b`), a duplicate key in the keyed `#each`.
    let cachedEntriesListingId = ''
    let cachedEntriesParentRow = { hasParent: false, parentPath: '' }
    let forceFetchAfterCurrent = false

    /** The cached rows that are safe to act on: none while retained rows await replacement. */
    function actionableEntries(): FileEntry[] {
        return cachedEntriesEpoch === fetchEpoch ? cachedEntries : []
    }
    // Recursive stats for the CURRENT directory (shown on the ".." row so that space isn't wasted).
    let parentDirStats = $state<DirStats | null>(null)

    // What this pane's drive is having walked right now, plus its aggregation.
    // Both are per-volume, so another drive's work never lights up these rows.
    const walkedGround = $derived(getWalkedGround(volumeId))
    const aggregating = $derived(isVolumeAggregating(volumeId))

    /**
     * Whether THIS row's folder size is in flux. The one answer the size cell and
     * the column measurer both read, so the glyph that gets drawn and the width
     * reserved for it can't disagree.
     *
     * The walk test is bidirectional (`isPathAffectedByWalk`): the roll-up
     * repairs the ancestor chain, so a walk below a row moves that row's size too.
     */
    const isSizeUpdating = $derived((file: FileEntry) =>
        isDirSizeUpdating(
            aggregating || isPathAffectedByWalk(walkedGround, file.path),
            file.recursiveSizePending ?? false,
        ),
    )

    // ==== Layout constants ====
    // Row height is reactive based on UI density setting
    const rowHeight = $derived(getRowHeight())
    // Buffer columns is reactive based on settings
    const bufferColumns = $derived(getSetting('advanced.virtualizationBufferColumns'))
    // Gutter on `.brief-list`. Keep in sync with its `padding` (--spacing-xs).
    const GUTTER_PX = 4

    // ==== Container state ====
    let scrollContainer: HTMLDivElement | undefined = $state()
    /** The `role="listbox"` wrapper inside the scroller; the rename field sits beside it. */
    let listboxElement: HTMLDivElement | undefined = $state()
    /** The renamed row's empty name slot, which `RenameOverlay` lays the field over. */
    let renameSlot = $state<HTMLElement | null>(null)

    function holdRenameSlot(node: HTMLElement) {
        renameSlot = node
        return {
            destroy() {
                if (renameSlot === node) renameSlot = null
            },
        }
    }
    let containerHeight = $state(0)
    let containerWidth = $state(0)
    let scrollLeft = $state(0)

    /**
     * Size actually available to columns. `useScrollBoxSize`'s `clientWidth` / `clientHeight` report the
     * scroll surface's content box PLUS its own padding, and `.brief-list` carries the
     * pane's gutter on all four sides — so the raw numbers overstate the usable area by
     * two gutters per axis, and the rightmost column and the bottom row of each column
     * end up clipped. Everything that reasons about how much FITS (the per-column cap,
     * the virtual window, scroll-into-view, items-per-column) reads these, never the raw
     * `containerWidth` / `containerHeight`.
     */
    const usableWidth = $derived(Math.max(0, containerWidth - 2 * GUTTER_PX))
    const usableHeight = $derived(Math.max(0, containerHeight - 2 * GUTTER_PX))

    // ==== Column layout calculations ====
    // Number of items that fit in one column
    const itemsPerColumn = $derived(Math.max(1, Math.floor(usableHeight / rowHeight)))

    /**
     * Snap the column-width CSS transition for one paint when the first measurement
     * lands or the listing is reset. Matches the same trick used in `shouldResetCache`.
     */
    let skipTransition = $state(false)

    /** Suppresses the width transition for one paint (two rAF ticks). */
    function snapWidthTransition() {
        skipTransition = true
        requestAnimationFrame(() => {
            requestAnimationFrame(() => {
                skipTransition = false
            })
        })
    }

    // Total number of columns needed (FE-derived; backend uses the same formula).
    const totalColumns = $derived(Math.ceil(rowCount / itemsPerColumn))

    /**
     * Cap applied to each column AFTER chrome is added.
     *
     * - 'paneWidth' mode (default): columns can grow to fill the pane.
     * - 'limited' mode: columns also can't exceed the user-chosen pixel cap.
     *
     * `usableWidth` is always the outer ceiling: a column wider than the pane has no value.
     */
    const capPx = $derived.by(() => {
        const userCap = getBriefColumnWidthMode() === 'limited' ? getBriefColumnWidthMaxPx() : Number.POSITIVE_INFINITY
        if (usableWidth <= 0) return Math.min(userCap, 1000)
        return Math.min(usableWidth, userCap)
    })

    /**
     * The backend text widths plus the fetch / retry / staleness policy. Contract,
     * gotchas, and why readiness is an explicit state: `brief-column-widths.svelte.ts`.
     */
    const widthsStore = createBriefColumnWidths({
        listingId: () => listingId,
        itemsPerColumn: () => itemsPerColumn,
        hasParent: () => hasParent,
        includeHidden: () => includeHidden,
        onFirstWidths: snapWidthTransition,
    })

    /** Width of any column past the measured set: in flight, or given up on. */
    const provisionalWidth = $derived(provisionalColumnWidth(capPx))
    /**
     * Rendered per-column widths: chrome added at the live text scale (the icon grows with
     * it), clamped to the live pane. Derived rather than stored, so a pane resize is pure
     * frontend math and never an IPC round-trip. The trailing row's column reads its label
     * in full: measured widths only know the entries' names.
     */
    const columnWidths = $derived(widenTrailingColumn({
        widths: clampColumnWidths(widthsStore.rawWidths, capPx, getEffectiveScale()),
        trailingIndex, itemsPerColumn, minWidth: provisionalWidth,
    }))

    /**
     * Running cumulative width totals: `prefixSums[i] = sum(widths[0..i))`.
     * Length is `totalColumns + 1`. Columns beyond `columnWidths.length` use the
     * provisional width, so the scrollbar and virtual window stay roughly accurate
     * while measurement is pending (or never arrives).
     */
    const prefixSums = $derived.by(() => {
        const sums = new Array<number>(totalColumns + 1)
        sums[0] = 0
        for (let i = 0; i < totalColumns; i++) {
            const w = columnWidths[i] ?? provisionalWidth
            sums[i + 1] = sums[i] + w
        }
        return sums
    })

    // ==== Virtual scrolling (horizontal) ====
    const virtualWindow = $derived(
        calculateVirtualWindowVariable(prefixSums, bufferColumns, usableWidth, scrollLeft, totalColumns),
    )

    // Get entry at global index (handling ".." entry)
    export function getEntryAt(globalIndex: number): FileEntry | undefined {
        return getEntryAtUtil(
            globalIndex,
            hasParent,
            parentPath,
            actionableEntries(),
            cachedRange,
            parentDirStats ?? undefined,
        )
    }

    /** The UI index of a loaded row, or `undefined` when it isn't in the window. */
    export function indexOfEntry(path: string): number | undefined {
        return indexOfEntryUtil(path, hasParent, actionableEntries(), cachedRange, cursorIndex)
    }

    /** Updates index size fields on cached directory entries AND on the ".." row. */
    export function refreshIndexSizes(): void {
        if (cachedEntries.length === 0 && !hasParent) return
        void updateIndexSizesInPlace(cachedEntries, hasParent ? currentPath : undefined).then((stats) => {
            parentDirStats = stats
            noteRenderedFolderSizes(cachedEntries, volumeId)
        })
    }

    /** Applies a pushed index-size change to the cached rows and the ".." row (no IPC). */
    export function applyIndexSizes(change: ListingIndexSizesChanged): void {
        if (change.full) {
            refreshIndexSizes()
            return
        }
        applyFolderSizes(cachedEntries, change.folders)
        if (change.currentDirChanged && hasParent) parentDirStats = change.currentDir
        noteRenderedFolderSizes(cachedEntries, volumeId)
    }

    // Fetch entries for the visible range.
    // `force=true` skips the "already cached" short-circuit; used when the
    // backing listing changed (file watcher diff) and the cached entries are
    // stale even though the range indices may still match.
    async function fetchVisibleRange(force = false) {
        if (!listingId) return
        if (isFetching) {
            if (force) forceFetchAfterCurrent = true
            return
        }
        const capturedEpoch = fetchEpoch
        const capturedListingId = listingId
        const capturedParentRow = { hasParent, parentPath }

        // Calculate which backend indices we need (convert column range to item range)
        const startCol = virtualWindow.startIndex
        const endCol = virtualWindow.endIndex
        const startItem = startCol * itemsPerColumn
        const endItem = Math.min(endCol * itemsPerColumn, totalCount)

        // Check if range is already cached BEFORE setting isFetching
        // This prevents blocking subsequent fetches when data is already available
        const { fetchStart, fetchEnd } = calculateFetchRange({ startItem, endItem, hasParent, totalCount })
        if (!force && isRangeCached(fetchStart, fetchEnd, cachedRange)) {
            return // Already cached
        }

        isFetching = true
        try {
            const result = await fetchVisibleRangeUtil({
                listingId,
                startItem,
                endItem,
                hasParent,
                totalCount,
                includeHidden,
                cachedRange,
                onSyncStatusRequest,
                onIndexStatusRequest,
                onFolderCoverageRequest,
                wantsTags,
                force,
            })
            if (result && capturedEpoch === fetchEpoch && capturedListingId === listingId) {
                cachedEntries = result.entries
                cachedRange = result.range
                cachedEntriesEpoch = capturedEpoch
                cachedEntriesListingId = capturedListingId
                cachedEntriesParentRow = capturedParentRow
                noteRenderedFolderSizes(cachedEntries, volumeId)
            }
        } catch {
            // Never leave rows from another listing under the current breadcrumb.
            if (force && capturedEpoch === fetchEpoch && capturedListingId === listingId) {
                cachedEntries = []
                cachedRange = { start: 0, end: 0 }
                cachedEntriesEpoch = capturedEpoch
            }
        } finally {
            isFetching = false
            if (forceFetchAfterCurrent) {
                forceFetchAfterCurrent = false
                void fetchVisibleRange(true)
            }
        }
    }

    // Get visible columns with files
    // Note: We read cachedEntries/cachedRange here to establish reactive dependency
    const visibleColumns = $derived.by(() => {
        // MUST read reactive state to establish dependency tracking
        // Create local copies so the derived re-runs when these change
        const entries = [...cachedEntries] // Spread to read all elements
        const rangeStart = cachedRange.start
        const rangeEnd = cachedRange.end
        const live = { hasParent, parentPath }
        const retained = entries.length > 0 && cachedEntriesListingId !== listingId
        const parentRow = retained ? cachedEntriesParentRow : live

        const columns: {
            columnIndex: number
            files: { key: string; file: FileEntry; globalIndex: number }[]
            /** The trailing row's index when this column draws it, else `null`. */
            trailingAt: number | null
        }[] = []
        for (let col = virtualWindow.startIndex; col < virtualWindow.endIndex; col++) {
            const startFileIndex = col * itemsPerColumn
            const endFileIndex = Math.min(startFileIndex + itemsPerColumn, totalCount)
            const columnFiles: { key: string; file: FileEntry; globalIndex: number }[] = []
            const keyOf = createRowKeys()
            for (let i = startFileIndex; i < endFileIndex; i++) {
                // Inline getEntryAt logic to use local variables
                let entry: FileEntry | undefined
                if (parentRow.hasParent && i === 0) {
                    entry = createParentEntry(parentRow.parentPath, parentDirStats ?? undefined)
                } else {
                    const backendIndex = parentRow.hasParent ? i - 1 : i
                    if (backendIndex >= rangeStart && backendIndex < rangeEnd) {
                        entry = entries[backendIndex - rangeStart]
                    }
                }
                if (entry) {
                    columnFiles.push({ key: keyOf(entry.path), file: entry, globalIndex: i })
                }
            }
            const trailingAt = trailingRowWithin(trailingIndex, startFileIndex, startFileIndex + itemsPerColumn)
            if (columnFiles.length > 0 || trailingAt !== null) {
                columns.push({ columnIndex: col, files: columnFiles, trailingAt })
            }
        }
        return columns
    })

    /** The row whose name the rename field is editing. */
    const renamingRow = $derived(
        renameState?.active === true
            ? renameEditorRow(
                  renameState.target,
                  visibleColumns.flatMap((column) => column.files),
                  cursorIndex,
              )
            : undefined,
    )

    // What `aria-activedescendant` may name: the cursor row, only while it's rendered.
    const cursorRow = $derived(
        renderedCursorRow(
            listId,
            cursorIndex,
            visibleColumns.flatMap((column) => column.files),
            { index: visibleColumns.find((column) => column.trailingAt !== null)?.trailingAt ?? null },
        ),
    )
    const listFocus = createListFocus({
        getCursorRow: () => cursorRow,
        getListbox: () => listboxElement,
        isFocusedPane: () => isFocused,
        onLanded: () => onCursorRowLanded?.(),
    })

    /** Focuses this list (the focused pane's keyboard home); false when it isn't mounted. */
    export function focusList(): boolean {
        return listFocus.focus()
    }

    // ==== Per-column widths (backend-driven) ====
    //
    // The store owns the raw text widths and the fetch policy; `columnWidths` above
    // derives what actually renders. Prefix sums of `columnWidths` drive both the
    // virtual-scroll math and `scrollToIndex`.
    let prevItemsPerColumn = 0

    /** Imperative refetch, exposed to `FilePane` for the post-diff path. */
    export function refetchColumnWidths(): void {
        widthsStore.request()
    }

    /** Re-fetch on `itemsPerColumn` change (height resize reshuffles which files land in which column). */
    $effect(() => {
        if (itemsPerColumn !== prevItemsPerColumn) {
            prevItemsPerColumn = itemsPerColumn
            widthsStore.request()
        }
    })

    // ❌ No `capPx` effect. The backend measures TEXT, which the pane width can't change,
    // so a resize re-clamps the widths already in hand instead of asking again. Adding one
    // back reintroduces per-resize IPC churn, and with it a chance to fail per resize.

    /** Re-fetch when the text scale settles or the pane font changes (the font ID changed either way). */
    $effect(() => {
        return onDebouncedScaleChange(() => {
            widthsStore.request()
        })
    })
    $effect(() => {
        return onPaneFontChanged(() => {
            widthsStore.request()
        })
    })

    /** Cancel any in-flight or scheduled widths work when the component unmounts. */
    $effect(() => {
        return () => {
            widthsStore.destroy()
        }
    })

    function getColumnWidth(colIndex: number): number {
        return columnWidths[colIndex] ?? provisionalWidth
    }

    // Fetch on scroll
    function handleScroll() {
        cancelClickToRename()
        if (!scrollContainer) return
        scrollLeft = scrollContainer.scrollLeft
        void fetchVisibleRange()
    }

    // Click-to-rename: if clicking the entry already under the cursor (no modifiers),
    // start a timer that activates rename after 800ms. Drag tracking still runs in
    // `handleMouseDown` so the cursor item remains draggable; crossing the drag
    // threshold cancels the rename timer.
    function maybeStartClickToRename(event: MouseEvent, index: number) {
        if (index === cursorIndex && !blocksClickToRename(event) && !renameState?.active && onStartRename) {
            startClickToRename(event, onStartRename)
        } else {
            // Clicking a different entry cancels any pending click-to-rename timer
            cancelClickToRename()
        }
    }

    // A selection drag reads the pane LIVE when it starts (`readPressedRows`): the
    // selection and the revision it belongs to, never row numbers captured on the press.
    const pressedPane: PressedPane = {
        getListingId: () => listingId,
        getSelectedIndices: () => [...selectedIndices],
        getCursorIndex: () => cursorIndex,
        hasParentEntry: () => hasParent,
        getLastSequence: () => getRowSequence?.() ?? 0,
    }

    /**
     * A right press where the right button drags (Windows): it only arms a drag, of the selection
     * when there is one, else of the pressed row, which gets the cursor once the drag starts. A
     * right-click without a drag stays the context menu's.
     */
    function handleRightPress(event: MouseEvent, index: number) {
        if (index === trailingIndex) return
        // Full's planner decides the payload; a right press never selects or renames there.
        const plan = planRowMouseDown({
            event,
            index,
            cursorIndex,
            selectedIndices,
            getEntryAt,
            pressedPane,
            volumeId,
            currentPath,
            includeHidden,
            usingStaticEntries: false,
            isRenaming: false,
            canStartRename: false,
            rightButtonDrags: true,
        })
        if (plan.kind !== 'drag') return
        startSelectionDragTracking(event, plan.context, {
            onDragStart: () => {
                onSelect(rowSelectPayload(event, index))
            },
            onDragInitiate,
        })
    }

    // Handle file mousedown - selects and initiates drag tracking
    function handleMouseDown(event: MouseEvent, index: number) {
        if (event.button === 2 && rightButtonDrags()) {
            handleRightPress(event, index)
            return
        }
        if (event.button !== 0) return
        // The trailing row only takes the cursor: no modifier selects it, and it never drags.
        if (index === trailingIndex) {
            onSelect({ index })
            return
        }

        const entry = getEntryAt(index)
        if (!entry) return

        // ".." entry: just move cursor, no drag tracking
        if (entry.name === '..') {
            onSelect(rowSelectPayload(event, index))
            return
        }

        maybeStartClickToRename(event, index)

        const hasSelection = selectedIndices.size > 0

        if (!hasSelection) {
            // No selection: defer selection until drag threshold is crossed
            const fileInfo: DragFileInfo = { name: entry.name, isDirectory: entry.isDirectory, iconId: entry.iconId }
            startSelectionDragTracking(
                event,
                {
                    type: 'single',
                    path: entry.path,
                    iconId: entry.iconId,
                    index,
                    sourceVolumeId: volumeId,
                    sourcePath: currentPath,
                    fileInfo,
                },
                {
                    onDragStart: () => {
                        onSelect(rowSelectPayload(event, index))
                    },
                    onDragCancel: () => {
                        // Just do a normal select on cancel (mouseup without drag)
                        onSelect(rowSelectPayload(event, index))
                    },
                    onDragInitiate,
                },
            )
        } else {
            // Has selection: move cursor immediately (Shift+click ranges, Cmd+click toggles)
            onSelect(rowSelectPayload(event, index))

            // Always drag the selection (regardless of which file clicked)
            // Find the first selected file's icon for the drag preview
            // A loop, ❌ never `Math.min(...selectedIndices)`: 200k selected overflows the stack.
            const firstSelectedIndex = lowestIndex(selectedIndices)
            const firstSelectedEntry = firstSelectedIndex === null ? undefined : getEntryAt(firstSelectedIndex)
            const iconId = firstSelectedEntry?.iconId ?? entry.iconId

            // Collect file info for the drag image (only from cached/visible entries)
            const fileInfos = collectFileInfos(selectedIndices, getEntryAt)

            startSelectionDragTracking(
                event,
                {
                    type: 'selection',
                    pane: pressedPane,
                    includeHidden,
                    sourceVolumeId: volumeId,
                    sourcePath: currentPath,
                    iconId,
                    fileInfos,
                },
                { onDragInitiate },
            )
        }
    }

    // A double-click (mouse) or double tap (touch, pen) opens the row (`row-activation.ts`).
    const rowActivation = createRowActivation({
        getListingId: () => listingId,
        hold: handleMouseDown,
        activate: (index) => {
            cancelClickToRename()
            if (index === trailingIndex) {
                onActivateTrailingRow?.()
                return
            }
            const entry = getEntryAt(index)
            if (entry) onNavigate(entry)
        },
    })

    // Scroll to a specific index
    export function scrollToIndex(index: number) {
        if (!scrollContainer) return
        const columnIndex = Math.floor(index / itemsPerColumn)
        if (columnIndex < 0 || columnIndex >= totalColumns) return
        const position = getScrollToPositionVariable(
            prefixSums,
            columnIndex,
            scrollLeft,
            usableWidth,
            virtualWindow.ratio,
        )
        if (position !== undefined) {
            scrollContainer.scrollLeft = position
            // Also update state directly to trigger reactive chain immediately
            // (scroll events may be batched or delayed by the browser)
            scrollLeft = position
            // Fetch entries for the new visible range
            void fetchVisibleRange()
        }
    }

    export function autoScrollDuringDrag(
        position: DragAutoScrollPointer,
        elapsedMs: number,
    ): DragAutoScrollFrameResult {
        if (!scrollContainer) return { active: false, scrolled: false }
        const step = computeDragAutoScrollStep({
            axis: 'horizontal',
            pointer: position,
            rect: scrollContainer.getBoundingClientRect(),
            scrollOffset: scrollContainer.scrollLeft,
            maxScrollOffset: Math.max(0, scrollContainer.scrollWidth - scrollContainer.clientWidth),
            elapsedMs,
        })
        if (step.scrolled) {
            scrollContainer.scrollLeft = step.nextScrollOffset
            scrollLeft = step.nextScrollOffset
            void fetchVisibleRange()
        }
        return { active: step.active, scrolled: step.scrolled }
    }

    /**
     * Count of columns at least partially visible in the current scroll window.
     * Used as the PageUp/PageDown step size, content-dependent (a "page" of skinny
     * columns moves more files than a "page" of wide ones), which matches user intent.
     */
    function countVisibleColumns(): number {
        if (totalColumns === 0) return 1
        // Among the columns: `scrollLeft` itself under the width cap, scaled past it.
        const left = virtualWindow.virtualOffset
        const right = left + usableWidth
        let count = 0
        for (let c = 0; c < totalColumns; c++) {
            if (prefixSums[c] < right && prefixSums[c + 1] > left) {
                count++
            }
        }
        return Math.max(1, count)
    }

    // Handle keyboard navigation.
    // `overflow` = the requested step was clamped by a list boundary; used by
    // Shift+nav to decide whether to include the landing item in the range fill.
    export function handleKeyNavigation(
        key: string,
        event?: KeyboardEvent,
    ): { newIndex: number; overflow: boolean } | undefined {
        // Try navigation shortcuts first (Home/End/PageUp/PageDown)
        if (event) {
            const visibleColumns = countVisibleColumns()
            const result = handleNavigationShortcut(event, {
                currentIndex: cursorIndex,
                totalCount: rowCount,
                itemsPerColumn,
                visibleColumns,
            })
            if (result) {
                return { newIndex: result.newIndex, overflow: result.overflow }
            }
        }

        // Handle arrow keys
        if (key === 'ArrowUp') {
            const newIndex = Math.max(0, cursorIndex - 1)
            return { newIndex, overflow: newIndex === cursorIndex }
        }
        if (key === 'ArrowDown') {
            const newIndex = Math.min(rowCount - 1, cursorIndex + 1)
            return { newIndex, overflow: newIndex === cursorIndex }
        }
        if (key === 'ArrowLeft') {
            const raw = cursorIndex - itemsPerColumn
            return { newIndex: raw >= 0 ? raw : 0, overflow: raw < 0 }
        }
        if (key === 'ArrowRight') {
            const raw = cursorIndex + itemsPerColumn
            return { newIndex: raw < rowCount ? raw : rowCount - 1, overflow: raw >= rowCount }
        }
        return undefined
    }

    // Track previous values to detect actual changes
    let prevCacheProps = { listingId: '', includeHidden: false, cacheGeneration: 0 }
    let prevSoftTick = 0
    let prevTotalCount = 0

    // Hard refresh on cold context changes (nav, sort, hidden toggle, explicit
    // refresh): invalidate widths, refetch, then atomically replace the old rows.
    // Soft refresh on totalCount or softRefreshTick changes (caused by
    // `directory-diff` events during bulk ops, or renames that don't change
    // count): refetch in the background and atomically replace, keeping
    // existing entries and widths visible until the new ones land — no
    // empty/first-column flicker.
    $effect(() => {
        const currentProps = { listingId, includeHidden, cacheGeneration }
        const currentTotal = totalCount
        const currentTick = softRefreshTick
        if (!listingId || containerHeight <= 0) return

        if (shouldResetCache(currentProps, prevCacheProps)) {
            fetchEpoch++
            prevCacheProps = currentProps
            prevTotalCount = currentTotal
            prevSoftTick = currentTick
            // Drop the measured widths so the new listing starts fresh. `reset` also
            // discards every response still in flight for the previous listing.
            widthsStore.reset()
            snapWidthTransition()
            widthsStore.request()
            void fetchVisibleRange(true)
            return
        }

        if (currentTotal !== prevTotalCount || currentTick !== prevSoftTick) {
            prevTotalCount = currentTotal
            prevSoftTick = currentTick
            // `force=true` bypasses the cached-range short-circuit so stale
            // entries within an unchanged range get replaced. Column widths
            // are refreshed by FilePane's throttled `refetchColumnWidths`
            // call, not here, so a 10 k-file delete doesn't fire one width
            // IPC per coalesced event.
            void fetchVisibleRange(true)
            return
        }

        void fetchVisibleRange()
    })

    /**
     * Single "keep cursor in view" effect. Replaces the older height-only effect and
     * the implicit reliance on FilePane calling `scrollToIndex` on cursor moves.
     * width resize (drag pane resizer, window narrow) now also retriggers naturally.
     * Reads `columnWidths` to depend on the widths arriving (and on a re-clamp).
     *
     * `scrollToIndex` is wrapped in `untrack` because its body reads `scrollLeft` (and
     * other reactive state) which would otherwise turn user-initiated scrollbar drags
     * into a 60 Hz tug-of-war: the drag would move `scrollLeft`, refire this effect,
     * which would snap back to the cursor, repeat. Only the explicit `void X`
     * dependencies above should trigger this effect.
     */
    $effect(() => {
        dependOn(cursorIndex, containerWidth, containerHeight, columnWidths)
        if (containerHeight > 0 && containerWidth > 0) {
            untrack(() => {
                scrollToIndex(cursorIndex)
            })
        }
    })

    // Re-fetch icons when the icon cache is cleared (settings or theme change)
    $effect(() => {
        dependOn($iconCacheCleared) // Track the store value
        // Re-fetch icons for all cached entries
        if (cachedEntries.length > 0) {
            refetchIconsForEntries(cachedEntries)
        }
    })

    // Fetch the current folder's recursive stats so the ".." row can show the total.
    // Re-runs when the directory changes; cleared when we're at a volume root.
    $effect(() => {
        if (!hasParent || !currentPath) {
            parentDirStats = null
            return
        }
        dependOn(cacheGeneration)
        void getDirStatsBatch([currentPath])
            .then((results) => {
                parentDirStats = results[0] ?? null
            })
            .catch(() => {
                // Silently ignore -- indexing may not be initialized yet.
            })
    })

    // Size mismatch warning setting
    const showSizeMismatchWarning = $derived(getSizeMismatchWarning())

    // Striped rows setting
    const stripedRows = $derived(getStripedRows())

    // Colored Finder-tag dots after the name (default on). Gates render + enrich.
    const showTags = $derived(getShowTags())

    /**
     * Build tooltip for a directory entry showing recursive size info, under a
     * restic snapshot row's host, tags, and paths, or a server's share row's
     * description (Brief has no Ext cell to show them in, so the hover is where
     * they live).
     */
    function buildDirTooltip(file: FileEntry): string | { html: string } | undefined {
        const sizeTip = buildDirSizeOnlyTooltip(file)
        const snapshotTip =
            file.resticMeta != null ? wordResticSnapshot(file.resticMeta) : (rowDescription(file) ?? '')
        if (snapshotTip === '') return sizeTip
        if (!sizeTip) return snapshotTip
        const sizeHtml = typeof sizeTip === 'object' ? sizeTip.html : escapeHtml(sizeTip)
        return { html: `${escapeHtml(snapshotTip).replaceAll('\n', '<br>')}<br><br>${sizeHtml}` }
    }

    function buildDirSizeOnlyTooltip(file: FileEntry): string | { html: string } | undefined {
        if (!file.isDirectory) return undefined
        const base = buildDirSizeTooltip(
            file.recursiveSize,
            file.recursivePhysicalSize,
            file.recursiveFileCount ?? 0,
            file.recursiveDirCount ?? 0,
            isSizeUpdating(file),
            formatByteSizeTiered,
            formatNumber,
            file.recursiveSizeComplete,
            file.recursiveSizeStale,
        )
        if (!base) return undefined

        // Prepend mismatch warning when applicable
        if (showSizeMismatchWarning && file.shownSize?.onDiskDiffers === true) {
            const baseHtml = typeof base === 'object' ? base.html : base
            return { html: 'Content and on-disk sizes differ significantly.<br><br>' + baseHtml }
        }

        return base
    }

    /** Build tooltip for the filename span: shows name when overflowing; for dirs, combines name with dir-size info. */
    function buildNameTooltip(file: FileEntry): { text?: string; html?: string; overflowOnly: true } {
        const name = shownName(file.name)
        if (!file.isDirectory) {
            return { text: name, overflowOnly: true }
        }
        const dirTip = buildDirTooltip(file)
        if (!dirTip) {
            return { text: name, overflowOnly: true }
        }
        const dirHtml = typeof dirTip === 'object' ? dirTip.html : escapeHtml(dirTip)
        return { html: `${escapeHtml(name)}<br><br>${dirHtml}`, overflowOnly: true }
    }

    // Report visible range to parent for MCP state sync
    $effect(() => {
        // Calculate visible item range from column range
        const startCol = virtualWindow.startIndex
        const endCol = virtualWindow.endIndex
        const startItem = startCol * itemsPerColumn
        const endItem = Math.min(endCol * itemsPerColumn, rowCount)
        onVisibleRangeChange?.({ start: startItem, end: endItem })
    })
</script>

<div class="brief-list-container" class:is-focused={isFocused}>
    <!-- Header row with sort options -->
    <!-- Pane chrome: ←/→ walk the sort buttons, ↑ goes to the location bar (`pane/chrome/pane-chrome.ts`).
         A right-click anywhere on it opens the date Sort by popup at the pointer, as in Full view. -->
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div
        class="header-row"
        role="toolbar"
        aria-label={tString('fileExplorer.list.sortColumnsAriaLabel')}
        data-pane-chrome
        oncontextmenu={(e: MouseEvent) => {
            e.preventDefault()
            void onSortMenu?.(null)
        }}
    >
        <!-- Dead space standing in for the rows' icon cell, the same trick `FullList`'s
             header uses, so "Name" starts exactly above the filenames rather than
             above their icons. -->
        <span class="header-icon" aria-hidden="true"></span>
        <SortableHeader
            column="name"
            {isFocused}
            label={tString('fileExplorer.columns.name')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="extension"
            {isFocused}
            label={tString('fileExplorer.columns.ext')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="size"
            {isFocused}
            label={tString('fileExplorer.columns.size')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="modified"
            {isFocused}
            label={tString('fileExplorer.columns.modified')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="created"
            {isFocused}
            label={tString('fileExplorer.columns.created')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            fallbackNote={fallbackNoteFor('created')}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="added"
            {isFocused}
            label={tString('fileExplorer.columns.added')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            fallbackNote={fallbackNoteFor('added')}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="tags"
            {isFocused}
            label={tString('fileExplorer.columns.tags')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
        <SortableHeader
            column="attributes"
            {isFocused}
            label={tString('fileExplorer.columns.attributes')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={(col: SortColumn) => onSortChange?.(col)}
        />
    </div>

    <!-- The row area: the scroller plus, during a slow load, the pane's loading view
         laid over it, so the header above never leaves. -->
    <div class="row-area">
    <!-- Scrollable file list -->
    <div
        class="brief-list"
        class:is-covered={loadingOverlay !== undefined}
        class:is-scaled={virtualWindow.ratio !== 1}
        data-file-list-surface
        bind:this={scrollContainer}
        use:useScrollBoxSize={{
            onResize: (box: ScrollBoxSize) => {
                containerHeight = box.clientHeight
                containerWidth = box.clientWidth
            },
        }}
        onscroll={handleScroll}
        tabindex="-1"
    >
        <!-- `role="listbox"` lives on this wrapper, not the scroller, so the rename field can sit
             beside it in the scroll content (a listbox owns only options). Same shape as `FullList`. -->
        <div
            class="listbox-region"
            bind:this={listboxElement}
            role="listbox"
            aria-multiselectable="true"
            aria-label={listLabel ?? tString('fileExplorer.list.fileListAriaLabel')}
            aria-activedescendant={loadingOverlay ? undefined : listFocus.activeDescendant()}
            aria-busy={loadingOverlay ? 'true' : undefined}
            tabindex="-1"
            onfocus={listFocus.handleFocus}
            onblur={listFocus.handleBlur}
        >
        <!-- Spacer div provides accurate scrollbar for full list width -->
        <div class="virtual-spacer" style="width: {virtualWindow.totalSize}px; height: 100%;">
            <!-- Visible window positioned with translateX -->
            <div class="virtual-window" style="transform: translateX({virtualWindow.offset}px);">
                {#each visibleColumns as column (column.columnIndex)}
                    <div
                        class="column"
                        class:no-transition={skipTransition}
                        style="width: {getColumnWidth(column.columnIndex)}px;"
                    >
                        {#each column.files as { key, file, globalIndex } (key)}
                            {@const imageIndexBadge = file.isDirectory
                                ? getFolderCoverageBadge(folderCoverageMap[file.path], tString)
                                : getImageIndexBadge(indexStatusMap[file.path])}
                            {@const fileIsRestricted = isRestricted(file.path)}
                            {@const rowIsHiddenDimmed = isHiddenRowDimmed(file, {
                                isRestricted: fileIsRestricted,
                                isSelected: selectedIndices.has(globalIndex),
                                isUnderCursor: globalIndex === cursorIndex,
                            })}
                            {@const markRun = markRunEdges(globalIndex, selectedIndices, itemsPerColumn)}
                            <div
                                {...fileRowAttributes({
                                    listId,
                                    globalIndex,
                                    totalCount: rowCount,
                                    isMarked: selectedIndices.has(globalIndex),
                                    name: fileRowName({
                                        entry: file,
                                        syncStatus: syncStatusMap[file.path],
                                        isRestricted: fileIsRestricted,
                                        // The Name cell's dots say nothing in words, so the name does.
                                        details: showTags ? { tags: tagsCellVisibleText(tagsCellParts(file.tags)) } : undefined,
                                        parentRowName: listWords?.parentRowName,
                                    }),
                                })}
                                class="file-entry"
                                class:is-under-cursor={globalIndex === cursorIndex}
                                class:is-selected={selectedIndices.has(globalIndex)}
                                class:is-mark-run-start={markRun.isRunStart}
                                class:is-mark-run-end={markRun.isRunEnd}
                                class:is-striped={stripedRows && globalIndex % 2 === 1}
                                class:is-restricted={fileIsRestricted}
                                data-filename={file.name}
                                data-drop-target-path={file.isDirectory ? file.path : undefined}
                                use:tooltip={buildDirTooltip(file)}
                                style="height: {rowHeight}px;"
                                onpointerdown={(e: PointerEvent) => {
                                    rowActivation.onPointerDown(e, globalIndex)
                                }}
                                onmousedown={(e: MouseEvent) => {
                                    if (e.button === 1) {
                                        e.preventDefault()
                                        onMiddleClick?.(file)
                                        return
                                    }
                                    handleMouseDown(e, globalIndex)
                                }}
                                onclick={() => {
                                    rowActivation.onClick(globalIndex)
                                }}
                                ondblclick={() => {
                                    rowActivation.onDoubleClick(globalIndex)
                                }}
                                oncontextmenu={(e: MouseEvent) => {
                                    e.preventDefault()
                                    onSelect({ index: globalIndex })
                                    onContextMenu?.(file)
                                }}
                                role="option"
                            >
                                <FileIcon
                                    {file}
                                    statusBadge={rowBadgeFor(file)}
                                    openableBadge={openableBadgeFor(file, currentPath)}
                                    syncStatus={syncStatusMap[file.path]}
                                    {imageIndexBadge}
                                    dimmed={rowIsHiddenDimmed}
                                />
                                {#if globalIndex === renamingRow}
                                    <!-- The field itself is laid over this slot from beside the listbox. -->
                                    <span class="rename-slot" use:holdRenameSlot></span>
                                {:else}
                                    <span
                                        class="name"
                                        class:is-hidden={rowIsHiddenDimmed}
                                        use:tooltip={buildNameTooltip(file)}
                                        >{shownName(file.name)}{#if fileIsRestricted}<StatusGlyph
                                                name="info"
                                                label={RESTRICTED_FOLDER_LABEL}
                                                tooltip={RESTRICTED_FOLDER_TOOLTIP}
                                            />{/if}{#if file.inColdStorage}<StatusGlyph
                                                name="archive"
                                                label={ARCHIVED_FILE_LABEL}
                                                tooltip={ARCHIVED_FILE_TOOLTIP}
                                            />{/if}</span>
                                    {#if showTags}<TagDots tags={file.tags} />{/if}
                                {/if}
                            </div>
                        {/each}
                        {#if trailingRow && column.trailingAt !== null}
                            {@const trailingAt = column.trailingAt}
                            <TrailingActionRow
                                row={trailingRow}
                                {listId}
                                index={trailingAt}
                                {rowCount}
                                isUnderCursor={trailingAt === cursorIndex}
                                isStriped={stripedRows && trailingAt % 2 === 1}
                                {rowHeight}
                                onPress={() => { onSelect({ index: trailingAt }) }}
                                onPointerDown={(e: PointerEvent) => { rowActivation.onPointerDown(e, trailingAt) }}
                                onClick={() => { rowActivation.onClick(trailingAt) }}
                                onDoubleClick={() => { rowActivation.onDoubleClick(trailingAt) }}
                            />
                        {/if}
                    </div>
                {/each}
            </div>
        </div>
        </div>
        {#if renameState?.active && renameSlot && scrollContainer}
            {#key renameSlot}
                <RenameOverlay anchor={renameSlot} scroller={scrollContainer}>
                    <InlineRenameEditor
                        value={renameState.currentName}
                        nameKind={renameState.target?.nameKind ?? 'file'}
                        severity={renameState.validation.severity}
                        shaking={renameState.shaking}
                        ariaLabel={tString('fileExplorer.rename.fieldAriaLabel', {
                            name: renameState.target?.originalName ?? '',
                        })}
                        ariaInvalid={renameState.validation.severity === 'error'}
                        validationMessage={renameState.validation.message}
                        focusTrigger={renameState.focusTrigger}
                        sessionId={renameState.sessionId}
                        startedBy={renameState.target?.startedBy}
                        onInput={(v: string) => onRenameInput?.(v)}
                        onSubmit={() => onRenameSubmit?.()}
                        onCancel={(sessionId: RenameSessionId) => onRenameCancel?.(sessionId)}
                        onClickAway={() => onRenameClickAway?.()}
                        onStep={(direction: RenameStepDirection, sessionId: RenameSessionId) =>
                            onRenameStep?.(direction, sessionId)}
                        onShakeEnd={() => onRenameShakeEnd?.()}
                    />
                </RenameOverlay>
            {/key}
        {/if}
    </div>
    {#if loadingOverlay}
        <div class="loading-overlay">{@render loadingOverlay()}</div>
    {:else if (hasParent ? totalCount - 1 : totalCount) === 0}
        <!-- Beside the listbox, never in it: see `EmptyFolderState`. -->
        <EmptyFolderState {hiddenCount} emptyText={listWords?.emptyText} {isFiltered} />
    {/if}
    </div>
</div>

<style>
    .brief-list-container {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-height: 0;
        width: 100%;
        position: relative;
    }

    /* Laid out to mirror a row: the same left inset (the scroll surface's gutter PLUS
       `.file-entry`'s own padding), an icon-width spacer, and the same `--spacing-sm`
       gap. That puts "Name" directly above the filenames; the headings after it
       spread across the row (see the `:global(.sortable-header)` rule below), each
       left-aligned in its share. The background still runs edge to edge. */
    .header-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        /* Height grows with the bottom padding so the labels keep their position and
           the gap lands between them and the columns below (see `FullList`). */
        height: calc(22px * var(--font-scale) + var(--spacing-xs));
        background: var(--color-pane-header-bg);
        flex-shrink: 0;
        padding: 0 var(--spacing-md) var(--spacing-xs);
    }

    .header-icon {
        flex-shrink: 0;
        width: var(--spacing-icon-size);
    }

    /* Each heading takes an equal share of the row (`flex: 1`) but sits at the LEFT of
       its share, so "Name" lands above the filenames and the rest read as column
       headings rather than floating captions. Overrides `SortableHeader`'s own
       centring-agnostic defaults from outside, hence `:global`. */
    /*noinspection CssUnusedSymbol*/
    .header-row :global(.sortable-header) {
        flex: 1;
        min-width: 0;
        justify-content: flex-start;
        text-align: left;
    }

    /* Gutter on all four sides, keeping the cursor and selection fills off the pane
       edges. Safe on the scroll surface here (unlike `FullList`, which keeps it one
       level deeper so the padding stays out of its row-area height).
       `clientWidth`/`clientHeight` INCLUDE this padding, so the column math subtracts
       it — see `usableWidth` / `usableHeight`. */
    .row-area {
        position: relative;
        display: flex;
        flex-direction: column;
        flex: 1;
        min-height: 0;
    }

    .loading-overlay {
        position: absolute;
        inset: 0;
    }

    /* The previous folder's rows stay laid out (scroll and measurements hold) but
       unpainted and out of the a11y tree while the loading view stands in for them.
       ❗ The listbox itself stays visible: it holds the pane's focus, and WebKit drops a
       hidden element's focus to `<body>`, which left arrows and Escape (cancel the load)
       going nowhere. It paints nothing of its own, and says `aria-busy` meanwhile. */
    .brief-list.is-covered {
        visibility: hidden;
    }

    .is-covered .listbox-region {
        visibility: visible;
    }

    .is-covered .listbox-region > :global(*) {
        visibility: hidden;
    }

    .brief-list {
        /* The containing block for `RenameOverlay`, so the field scrolls with its row. */
        position: relative;
        padding: var(--spacing-xs);
        overflow-x: auto;
        overflow-y: hidden;
        font-family: var(--font-pane), sans-serif;
        font-size: var(--font-size-pane); /* allowed-typography: main window: OS-dense list, size is measured by the pane width code */
        font-weight: var(--font-weight-pane); /* allowed-typography: a theme's pane weight, measured by the pane width code */
        line-height: var(--font-line-height-flat);
        flex: 1;
        outline: none; /* allowed-focus-ring: the pane cursor is the indicator; DOM focus is on the list, never on a row */
    }

    .listbox-region {
        height: 100%;
        outline: none; /* allowed-focus-ring: the pane cursor is the indicator; DOM focus is on the list, never on a row */
    }

    .virtual-spacer {
        position: relative;
        display: flex;
    }

    /* Past the browser width cap the scroll is scaled (`virtual-scroll.ts`): same as
       `FullList`, no scroll anchoring, and the spacer clips the buffer columns translated past
       its end so they can't grow the scroll range. */
    .brief-list.is-scaled {
        overflow-anchor: none;
    }

    /* Both keep the translated buffer columns from growing the scroll range. `clip` (no scroll
       container) needs Safari 16, so Safari 15 (Catalina) gets `hidden`; a plain fallback
       declaration doesn't survive minifying, hence the @supports. */
    .brief-list.is-scaled .virtual-spacer {
        overflow-x: hidden;
    }

    @supports (overflow-x: clip) {
        .brief-list.is-scaled .virtual-spacer {
            overflow-x: clip;
        }
    }

    /* Takes the box the name and tags had, plus the row's right padding, so the rename field laid
       over it reaches the cursor row's edge instead of stopping 8px short. */
    .rename-slot {
        flex: 1;
        align-self: stretch;
        min-width: 0;
        margin-right: calc(-1 * var(--spacing-sm));
    }

    .virtual-window {
        display: flex;
        will-change: transform;
        height: 100%;
    }

    .column {
        flex-shrink: 0;
        display: flex;
        flex-direction: column;
        transition: width 300ms ease;
    }

    .column.no-transition {
        transition: none;
    }

    @media (prefers-reduced-motion: reduce) {
        .column {
            transition: none;
        }
    }

    .file-entry {
        display: flex;
        /* height is set via inline style for reactivity */
        padding: var(--spacing-xxs) var(--spacing-sm);
        gap: var(--spacing-sm);
        align-items: center;
        /* Rows are transparent; pane bg lives on `.file-pane > .content`.
           See FullList.svelte / FilePane.svelte for the rationale. */
        white-space: nowrap;
        /* ❌ No `overflow: hidden` here: with the cursor's `border-radius`, it clipped the
           marked-file bar (`app-file-list.css`) to the rounded corners. The name clips
           itself, and the icon and tag dots fit `MIN_COLUMN_WIDTH`, as in `FullList`. */
    }

    /* TCC-restricted rows: italic + the quiet text token to match the
       sidebar treatment. Color, not `opacity`, so the a11y-contrast walker
       can verify it (opacity composited to an unmeasured, sub-floor gray in
       dark mode). The (i) icon next to the name carries the tooltip pointing
       at System Settings. */
    .file-entry.is-restricted .name {
        font-style: italic;
        color: var(--color-pane-text-quiet);
    }

    /* Under an active cursor (pane focused), a restricted row keeps its
       italic marker but returns to full-strength text: see `FullList.svelte`'s
       twin rule for the full rationale (the accent-tinted cursor-active
       overlay can drop the quiet token below the enforced contrast floor
       under some accent/tint combinations). Placed before the "selection
       color is preserved even under cursor" rule below so a row that's both
       selected and restricted still resolves to the selection color there. */
    .brief-list-container.is-focused .file-entry.is-under-cursor.is-restricted .name {
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- a theme's cursor text, unset in the house look (`src/app-file-list.css`) */
        color: var(--color-cursor-fg, var(--color-pane-fg));
    }

    /* The stripe / selection / cursor fills and the selected-row hairline are
       identical in `FullList`, so they live in `src/app-file-list.css`. The
       restricted marker's own chrome is `#lib/ui/StatusGlyph.svelte`'s. */

    /* Hidden-entry name dim: see `FullList.svelte`'s twin rule for the full
       rationale (the same quiet token restricted rows use above; color only,
       never `opacity`; `.is-hidden` already excludes selected/cursor/restricted
       rows via the `rowIsHiddenDimmed` const above). */
    .name.is-hidden {
        color: var(--color-pane-text-quiet);
    }

    .name {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        /* Let the name shrink (and ellipsize) so the trailing tag-dot cluster
           stays visible when the column is width-capped. */
        min-width: 0;
        /* Descender room inside the clip, at the same margin box (row height and
           position unchanged): see `FullList.svelte`'s `.col-name` twin rule. */
        padding-block: 0.2em;
        margin-block: -0.2em;
        /* Soften the selection color flip. */
        transition: color 50ms ease;
    }

    @media (prefers-reduced-motion: reduce) {
        .name {
            transition: none;
        }
    }

    .file-entry.is-selected .name {
        color: var(--color-selection-fg);
    }

    /* Selection color is preserved even under cursor */
    .brief-list-container.is-focused .file-entry.is-under-cursor.is-selected .name {
        color: var(--color-selection-fg);
    }

</style>
