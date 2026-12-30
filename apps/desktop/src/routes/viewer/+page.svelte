<script lang="ts" module>
    // Must match INDEXING_TIMEOUT_SECS in crates/cmdr-viewer/src/session/open.rs
    const INDEXING_TIMEOUT_SECS = 5
</script>

<script lang="ts">
    import { onMount, onDestroy, tick } from 'svelte'
    import {
        viewerOpen,
        viewerOpenAsText,
        viewerGetLines,
        viewerClose,
        viewerSetWordWrap,
        viewerSetSearchInputFocused,
        onViewerPullProgress,
        onViewerCloudDownload,
        onViewerMediaLoad,
        onViewerWordWrapToggled,
        onViewerEditAction,
        onViewerContextMenuAction,
        onViewerHistoryAction,
        onViewerStepAction,
        showViewerContextMenu,
        activateWindowMenu,
        type RowText,
    } from '#lib/tauri-commands/index.js'
    import { showSelfWindow } from '#lib/child-window-show.js'
    import { goto } from '$app/navigation'
    import { eventMatchesCommand } from '#lib/shortcuts/index.js'
    import { createViewerNavigation } from './viewer-navigation.svelte'
    import { createViewerPull, followMediaLoad } from './viewer-pull.svelte'
    import PullProgressPanel from './PullProgressPanel.svelte'
    import { getCurrentWindow } from '@tauri-apps/api/window'
    import { listen, type UnlistenFn } from '@tauri-apps/api/event'
    import { getSetting, setSetting } from '#lib/settings/index.js'
    import { initWindowSettings, initWindowLanguageSync } from '#lib/settings/window-settings.js'
    import { initAccentColor, cleanupAccentColor } from '#lib/accent-color.js'
    import { initGlassMaterial, cleanupGlassMaterial } from '#lib/glass-material.js'
    import { initDisplayAccessibility, cleanupDisplayAccessibility } from '#lib/display-accessibility.js'
    import { initTextSize, cleanupTextSize } from '#lib/text-size.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { pluralize } from '#lib/utils/pluralize.js'
    import { closeSelfWindow } from '#lib/child-window-close.js'
    import { createViewerSearch } from './viewer-search.svelte'
    import { createViewerByteSearch } from './viewer-byte-search.svelte'
    import { handleRawSearchKey } from './viewer-raw-search-keys'
    import { createViewerScroll } from './viewer-scroll.svelte'
    import { createTextWidthTracker } from './viewer-text-width.svelte'
    import { createIndexingPoll } from './viewer-indexing-poll'
    import { handleMediaLoadFailure, handleOpenFailure, type OpenFailure } from './viewer-open-failure'
    import { initSystemStrings } from '#lib/system-strings.svelte.js'
    import { createViewerUnlock } from './viewer-unlock.svelte'
    import { createViewerKeyboard, isSearchInputFocused } from './viewer-keyboard'
    import { editSurfaceFor, runViewerContextMenuAction, runViewerEditAction } from './viewer-menu-actions'
    import ViewerMenuBar from './ViewerMenuBar.svelte'
    import { pageDrawsMenuBar, platformConventions } from '#lib/platform/index.js'
    import MainMenuButton from '#lib/ui/MainMenuButton.svelte'
    import { menuLayout, showsMainMenuButton } from '#lib/ui/command-menu/menu-layout.js'
    import type { BarMenuView, BarPickVia } from '#lib/ipc/bindings.js'
    import { pickMenuBarItem } from '#lib/tauri-commands/index.js'
    import { createViewerTail } from './viewer-tail.svelte'
    import { logSessionOpFailure, sessionOpFailureKey, type SessionOp } from './viewer-session-op-failure'
    import type { ViewerError } from '#lib/tauri-commands/index.js'
    import { addToast } from '#lib/ui/toast/toast-store.svelte.js'
    import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
    import {
        createViewerSelection,
        describeSelectionForAt,
        estimateSelectionBytes,
        getRowSegmentBounds,
        rowMetrics,
        selectionBytesFromFileSize,
        toRangeEnds,
    } from './selection.svelte'
    import { createViewerCopy, createViewerCopyOrchestrator } from './viewer-copy.svelte'
    import { createViewerPointerDrag } from './viewer-pointer-drag.svelte'
    import { createViewerTextCursor } from './viewer-text-cursor.svelte'
    import ViewerTextCursor from './ViewerTextCursor.svelte'
    import { getShowMenuBar, getViewerShowTextCursor } from '#lib/settings/reactive-settings.svelte.js'
    import ViewerToolbar from './ViewerToolbar.svelte'
    import ViewerStatusBar from './ViewerStatusBar.svelte'
    import ViewerSearchBar from './ViewerSearchBar.svelte'
    import ViewerRow from './ViewerRow.svelte'
    import RawByteView from './RawByteView.svelte'
    import type { ByteRange, RawByteViewAPI, RawViewMode } from './raw-byte-view'
    import { modeForKey, pickOverNatural, type PickedMode, type ViewerDisplayMode } from './viewer-view-mode'
    import { createViewerStepping, stepForKey, type StepOutcome } from './viewer-stepping.svelte'
    import { openStepped, type SteppedOpen } from './viewer-step-open'
    import { focusQuietly, focusWhenFree } from './quiet-focus'
    import { initializeShortcuts } from '#lib/shortcuts/index.js'
    import { availableMediaKind } from './media-view'
    import ViewerCopyDialogs from './ViewerCopyDialogs.svelte'
    import UnlockDialog from '#lib/file-operations/transfer/UnlockDialog.svelte'
    import DialogBoundary from '#lib/ui/boundary/DialogBoundary.svelte'
    import MediaStage from './MediaStage.svelte'
    import MediaMarkdownView from './MediaMarkdownView.svelte'
    import ViewerBinaryWarning from './ViewerBinaryWarning.svelte'
    import type { EncodingChoice, FileEncoding, OpenReason } from '#lib/ipc/bindings.js'
    import { viewerSetEncoding, viewerGetBytes, viewerSetTailMode, viewerGetEncodingOptions } from '#lib/tauri-commands/index.js'
    import { categorizeForViewerWarning } from '#lib/file-viewer/binary-warning.js'
    import { isMediaKind } from './media-view'
    import { createViewerMedia } from './viewer-media.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { shownName } from '#lib/path/escape.js'
    import { lastName } from '#lib/path/grammar.js'

    const log = getAppLogger('viewer')

    /** Where the viewer's menus live off macOS: its bar, the bar hidden until Alt, or the main-menu button. */
    const menuChrome = $derived(menuLayout(platformConventions(), getShowMenuBar()))
    /** The viewer bar's rows, bound out of `ViewerMenuBar` for the main-menu button. */
    let viewerMenus = $state<BarMenuView[]>([])

    function pickViewerMenuRow(menuId: string, via: BarPickVia, textField: HTMLElement | null): void {
        pickMenuBarItem(menuId, via, textField).catch((error: unknown) => {
            log.warn("Couldn't run a menu bar pick: {error}", { error })
        })
    }

    /** The name as a person reads it (`shownName`); the file's address is `filePath`. */
    let fileName = $state('')
    /**
     * Counted ROWS, or `null` while only an estimate exists (ByteSeek before its index
     * lands). The viewer's scroll coordinate.
     */
    let totalRows = $state<number | null>(null)
    /** Rows, always available: exact on `fullLoad` / `lineIndex`, sampled on `byteSeek`. */
    let estimatedRows = $state(1)
    /**
     * Physical LINES, when a backend knows them. The status bar's count and nothing
     * else. ❌ Never a scroll, selection, or gutter coordinate: a long line is several
     * rows, so these two numbers part company on exactly the files this work exists for.
     */
    let totalLines = $state<number | null>(null)
    let totalBytes = $state(0)
    let error = $state('')
    let errorCanRetry = $state(false)
    let filePath = $state('')
    // The volume the file lives on (`'root'` for the local drive), from the `volume`
    // URL param. Threaded to `viewerOpen` so a file inside a `.zip` on a remote
    // parent (direct SMB / MTP) is previewed by pulling the entry through that volume.
    let volumeId = $state('root')
    // How the backend shows the rows, from the `log` URL param: Help > View debug log asks
    // for the log view, which hides the log markers the file keeps for error reports.
    let rows = $state<RowText>('raw')
    let loading = $state(true)
    let sessionId = $state('')
    let backendType = $state<'fullLoad' | 'byteSeek' | 'lineIndex'>('fullLoad')
    let isIndexing = $state(false)
    /**
     * Encoding picker state. `currentEncoding` follows the user's selection (set
     * synchronously when they pick), `detectedEncoding` is the auto-detection
     * result at open time, and `encodingChoices` is the backend-authoritative
     * dropdown list. We refetch the choices once on open; they don't change after.
     */
    let currentEncoding = $state<FileEncoding>('utf8')
    let detectedEncoding = $state<FileEncoding>('utf8')
    let encodingChoices = $state<EncodingChoice[]>([])

    /**
     * Media (Image / PDF) concern: the `kind` / `mediaToken` / `mediaDimensions`
     * session state, the `isMedia` / `mediaSrc` deriveds, and the "View as text"
     * override. `text` flows through the line / virtual-scroll pipeline; `image` /
     * `pdf` render inline via the `cmdr-media://` scheme and leave the text fields
     * empty. Every text-only data path and control below guards on `media.isMedia`.
     */
    const media = createViewerMedia({
        reopenAsText: () => reopenAsText(),
        reopenNatural: () => reopenNatural(),
    })
    let viewMode = $state<ViewerDisplayMode>('text')
    let rawByteOffset = $state(0)
    let rawViewRef = $state<RawByteViewAPI>()
    const isTextView = $derived(viewMode === 'text')
    const isRawView = $derived(viewMode === 'binary' || viewMode === 'hex')

    /**
     * Tail mode: when on, the open viewport auto-follows newly appended bytes.
     * When off, the watcher's `viewer:file-changed` event surfaces a persistent
     * reload toast. The setting persists per file path (SHA-256 truncated) so
     * a log the user tailed yesterday opens tailed today.
     */
    let tailMode = $state(false)

    // Derive current mode: if we started with byteSeek but now have a line count, we upgraded to lineIndex
    const currentMode = $derived(backendType === 'byteSeek' && totalLines !== null ? 'lineIndex' : backendType)

    const indexingPoll = createIndexingPoll({
        getSessionId: () => sessionId,
        // The poll is how the viewer learns the index landed without waiting for a
        // scroll, so it carries the row count too: ByteSeek's sampled estimate is
        // replaced by LineIndex's real one the moment it exists.
        onStatus: ({ backendType: bt, isIndexing: ind, totalRows: tr, totalLines: tl }) => {
            backendType = bt
            isIndexing = ind
            if (tr.kind === 'exact') totalRows = tr.rows
            estimatedRows = tr.rows
            if (tl !== null) totalLines = tl
        },
    })

    /**
     * The backend's view of the file moved (a tail extend, or a reload from the toast). Refetch
     * the visible window so the new bytes show immediately, and restart the indexing poll so
     * the status bar's `totalLines` / `totalBytes` follow (the backend advanced them, but the
     * FE state is updated by the poll). The poll self-terminates once it sees
     * `is_indexing: false` again, so this is cheap.
     */
    function refetchAfterBackendChange(): void {
        scroll.clearCache()
        scroll.fetchVisibleNow()
        indexingPoll.start()
    }

    const viewerTail = createViewerTail({
        getSessionId: () => sessionId,
        getTailMode: () => tailMode,
        onAppendDetected: refetchAfterBackendChange,
        onReloaded: refetchAfterBackendChange,
    })

    /** Says a session op didn't take, logged at the level its kind earns. One toast id per op, so repeats replace. */
    function reportSessionOpFailure(op: SessionOp, error: ViewerError | null): void {
        logSessionOpFailure(log, op, error)
        const key = sessionOpFailureKey(op, error)
        const id = `viewer-session-op-${op}`
        // A reload that couldn't read the file asks for a look at it; the others only for another go.
        addToast(tString(key), {
            level: 'warn',
            ...(key === 'viewer.reloadToast.couldNotReload' ? nextStepToast(id) : { id }),
        })
    }

    /**
     * Set the tail-mode flag and push the new value down to the backend. Tail
     * mode is per-session only: it starts off on every viewer open unless the
     * opener asked for `tail=1`, and isn't persisted across sessions. Calling
     * without a sessionId (during startup) is a no-op. The backend stores the
     * flag and returns (its catch-up check runs in the background), so a
     * refusal here means the flag didn't change: the switch goes back and says so.
     */
    async function setTailMode(next: boolean): Promise<void> {
        if (!sessionId) return
        const askedOf = sessionId
        tailMode = next
        const op: SessionOp = next ? 'tailOn' : 'tailOff'
        try {
            const res = await viewerSetTailMode(askedOf, next)
            // The window may have gone on to another file since, which starts untailed.
            if (sessionId !== askedOf) return
            if (res.status === 'error') {
                tailMode = !next
                reportSessionOpFailure(op, res.error)
            }
        } catch (e) {
            if (sessionId !== askedOf) return
            log.error('viewer_set_tail_mode threw: {error}', { error: e })
            tailMode = !next
            reportSessionOpFailure(op, null)
        }
    }

    let unsubscribeLanguage: (() => void) | undefined
    // The "fetching this file" bar for an open that pulls first (phone, server, zip).
    const pull = createViewerPull()
    let unlistenPull: UnlistenFn | undefined
    let unlistenCloudDownload: UnlistenFn | undefined
    /** A picture or PDF on a volume, on its way to the webview after the open returned. */
    const mediaLoad = createViewerPull()
    let unlistenMediaLoad: UnlistenFn | undefined

    // `.scroll-spacer`, the box the text cursor is positioned against. Not on the scroll
    // composable: nothing else needs it, and the cursor is the only thing measured
    // against the spacer rather than the scroll container.
    let spacerRef = $state<HTMLDivElement>()
    let imageViewRef = $state<{ handleKey: (e: KeyboardEvent) => boolean }>()
    let markdownViewRef = $state<{
        selectAll: () => void
        scrollToElement: (elementId: string | null) => void
        getScrollTop: () => number
    }>()

    /**
     * Links between documents and Back / Forward through them (`viewer-navigation.svelte.ts`),
     * started on mount with the window's own file. It opens the target; the page swaps to it.
     */
    const navigation = createViewerNavigation<OpenResult>({
        getSessionId: () => sessionId,
        isBusy: isOpeningFile,
        getMarkdownScrollTop: () =>
            viewMode === 'media' && media.kind === 'markdown' && markdownViewRef ? markdownViewRef.getScrollTop() : null,
        scrollToElement: (elementId) => markdownViewRef?.scrollToElement(elementId),
        open: (path) => requestOpen(path, false),
        swapTo: ({ path, result }) => {
            pickedMode = null
            return swapToFile({ path, result, view: null })
        },
        log,
    })

    /**
     * The view the user picked over the file's own (Hex, or a picture as text), kept from file
     * to file while stepping (`viewer-stepping.svelte.ts`). `null` shows each file its natural way.
     */
    let pickedMode: PickedMode | null = null

    /** Next file and Previous file: N / P, and the bar's Go menu. */
    const stepping = createViewerStepping<SteppedOpen>({
        windowLabel: () => getCurrentWindow().label,
        isBusy: (): boolean =>
            loading ||
            navigation.navigating ||
            pull.cloud !== null ||
            // Leaving the file would stop a copy or a save halfway.
            copy.busy ||
            copyFlow.isConfirmOpen ||
            copyFlow.isRefuseOpen ||
            viewerUnlock.prompt !== null,
        open: (path) =>
            openStepped(path, {
                picked: pickedMode,
                request: requestOpen,
                opens: () => latestOpen,
                close: (id) => void viewerClose(id).catch(() => {}),
            }),
        show: showStepped,
        discard: ({ result }) => {
            viewerClose(result.sessionId).catch(() => {})
        },
        log,
    })
    let unlistenStepAction: UnlistenFn | undefined

    // Window lifecycle state. `canClose` prevents closing before WebKit has settled the
    // mount; it flips right after mount, NOT when the open resolves, because a pull off
    // a phone can run for minutes and Escape / Cancel must end it. `windowReady` marks
    // the open resolved (the E2E readiness attribute).
    let windowReady = $state(false)
    let canClose = false
    let closeRequested = $state(false)
    let closing = false

    // Binary-file warning banner. Read the persisted suppress setting once at
    // mount; we don't reactively follow live setting changes during a single
    // viewer session (the banner is per-instance UI). `bannerDismissed` is the
    // local "Close" action; the "Never show again" action flips the setting
    // AND sets this flag for the current instance.
    let warningSuppressed = $state(false)
    let bannerDismissed = $state(false)
    const warning = $derived(categorizeForViewerWarning(fileName))
    // The extension classifier flags images and PDFs, but a file with a native
    // viewer never needs the warning, even after switching to decoded text.
    const showWarningBanner = $derived(
        isTextView &&
        availableMediaKind(media.kind, media.lastMediaKind) === null &&
        warning.shouldWarn &&
        !bannerDismissed &&
        !warningSuppressed &&
        !loading,
    )

    function dismissBanner(): void {
        bannerDismissed = true
    }

    function suppressBannerForever(): void {
        setSetting('fileViewer.suppressBinaryWarning', true)
        bannerDismissed = true
    }

    /**
     * Switch encoding for the current session. The backend may swap the active
     * backend (instant for same-byte-layout encoding pairs, ByteSeek + background
     * LineIndex rebuild otherwise); we follow up by restarting the indexing poll
     * so the toolbar surfaces the rebuild progress like the initial open does.
     * Clears the line cache so stale decoded strings don't linger.
     */
    async function handleEncodingChange(encoding: FileEncoding): Promise<void> {
        if (!sessionId || encoding === currentEncoding) return
        const askedOf = sessionId
        const prev = currentEncoding
        currentEncoding = encoding
        try {
            const res = await viewerSetEncoding(askedOf, encoding)
            // The window may have gone on to another file since, with an encoding of its own.
            if (sessionId !== askedOf) return
            if (res.status === 'error') {
                currentEncoding = prev
                reportSessionOpFailure('encoding', res.error)
                return
            }
            scroll.clearCache()
            await tick()
            // Force-fetch the current visible range under the new encoding so the
            // user doesn't have to scroll to see the re-decoded content.
            scroll.fetchVisibleNow()
            // Start polling if a background rebuild is now running. The poll
            // self-terminates when the backend reports `is_indexing: false`.
            indexingPoll.start()
        } catch (e) {
            if (sessionId !== askedOf) return
            log.error('set_encoding threw: {error}', { error: e })
            currentEncoding = prev
            reportSessionOpFailure('encoding', null)
        }
    }

    // Event listener cleanup functions
    let unlistenMcpClose: UnlistenFn | undefined
    let unlistenMcpFocus: UnlistenFn | undefined
    let unlistenWordWrap: UnlistenFn | undefined
    let unlistenEditAction: UnlistenFn | undefined
    let unlistenContextMenuAction: UnlistenFn | undefined
    let unlistenHistoryAction: UnlistenFn | undefined
    let unlistenWindowFocus: UnlistenFn | undefined

    const textWidthTracker = createTextWidthTracker({
        getContentRef: () => scroll.contentRef,
        getVisibleRowsKey: () => scroll.visibleRows,
    })

    const scroll = createViewerScroll({
        getSessionId: () => sessionId,
        getTotalRows: () => totalRows,
        setTotalRows: (v: number) => {
            totalRows = v
        },
        getEstimatedRows: () => estimatedRows,
        getBackendType: () => backendType,
        onReadStopped: (reason) => {
            error = tString(reason === 'timedOut' ? 'viewer.error.timeout' : 'viewer.error.directConnectionOff')
            errorCanRetry = true
        },
        getAllRowTexts: () => {
            if (backendType !== 'fullLoad') return null
            const total = totalRows
            if (total === null || total === 0) return null
            if (!scroll.rowCache.has(0) || !scroll.rowCache.has(total - 1)) return null
            const texts: string[] = new Array<string>(total)
            for (let i = 0; i < total; i++) {
                texts[i] = scroll.rowCache.get(i)?.text ?? ''
            }
            return texts
        },
        getTextWidth: () => textWidthTracker.textWidth,
    })

    const search = createViewerSearch({
        getSessionId: () => sessionId,
        getTotalBytes: () => totalBytes,
        getTotalRows: () => totalRows,
        getEstimatedTotalRows: () => scroll.estimatedTotalRows(),
        getScrollLineHeight: () => scroll.scrollLineHeight,
        getRowTop: (n: number) => scroll.getRowTop(n),
        getViewportHeight: () => scroll.viewportHeight,
        getContentRef: () => scroll.contentRef,
        isWordWrap: () => scroll.wordWrap,
        focusView: () => {
            if (scroll.contentRef) focusQuietly(scroll.contentRef)
        },
        rememberCaseSensitive: (next) => {
            setSetting('viewer.searchCaseSensitive', next)
        },
    })

    /** The Hex and Binary views' search over the original bytes, sharing the text bar's case choice. */
    const byteSearch = createViewerByteSearch({
        getSessionId: () => sessionId,
        getTotalBytes: () => totalBytes,
        getEncoding: () => currentEncoding,
        encodingLabel: (encoding) => encodingChoices.find((choice) => choice.encoding === encoding)?.label ?? encoding,
        getCaseSensitive: () => search.caseSensitive,
        toggleCaseSensitive: search.toggleCaseSensitive,
        revealOffset: (offset) => rawViewRef?.revealOffset(offset),
        focusView: () => rawViewRef?.focus(),
    })

    const selection = createViewerSelection()

    /**
     * Screen-reader-friendly announcement of the current selection. Empty string when
     * there's nothing selected (the live region stays silent). It names the PHYSICAL
     * line range the gutter draws, plus a UTF-16 character count for orientation, so a
     * listener and a sighted user are told the same thing about the same selection.
     */
    const selectionAnnouncement = $derived(
        describeSelectionForAt(selection.selection, (row) => {
            const cached = scroll.rowCache.get(row)
            return cached === undefined ? null : { utf16Length: cached.text.length, lineNumber: cached.lineNumber }
        }),
    )

    /**
     * The UTF-8 byte length of the current selection. Returns `null` when it can't be
     * known (a row the walk needs isn't cached), which routes the copy flow to its
     * "unknown size" branch and a confirm before reading.
     */
    function estimateCurrentSelectionBytes(): number | null {
        const sel = selection.selection
        if (sel === null) return 0
        // From-the-top shortcut: ⌘A on a multi-MB file selects rows the user never
        // scrolled through, so the row cache can't service the per-row walk. The file's
        // own size answers it exactly, minus whatever the selection leaves behind in the
        // last row. ❗ The subtraction is the point: the same number picks the confirm
        // tier and the refusal, so it has to be what will actually be copied (I3).
        const fromStart = selectionBytesFromFileSize(sel, {
            totalRows,
            totalBytes,
            lastRowText: totalRows === null ? null : (scroll.rowCache.get(totalRows - 1)?.text ?? null),
        })
        if (fromStart !== null) return fromStart
        return estimateSelectionBytes(sel, (n) => {
            const row = scroll.rowCache.get(n)
            if (row === undefined) return null
            return rowMetrics({
                text: row.text,
                continues: row.continues,
                isLastRow: totalRows !== null && n >= totalRows - 1,
            })
        })
    }

    const copy = createViewerCopy({
        getSessionId: () => sessionId,
        getSelectionBytes: estimateCurrentSelectionBytes,
        getRangeEnds: () => toRangeEnds(selection.selection),
    })

    const copyFlow = createViewerCopyOrchestrator({
        copy,
        getFileName: () => fileName,
    })

    // A file in a locked archive: prompt here, hand the password over, retry the open.
    const viewerUnlock = createViewerUnlock({
        getPath: () => filePath,
        getVolumeId: () => volumeId,
        retryOpen: () => retryOpen(),
    })

    /** Shows what a failed open says, and raises the unlock prompt when a password would open it. */
    function applyOpenFailure(failure: OpenFailure) {
        error = failure.message
        errorCanRetry = failure.canRetry
        if (failure.unlock) viewerUnlock.raise(failure.unlock)
    }

    // The optional text cursor. `getLayoutKey` names everything that can move a rendered
    // row while the focus stays where it is; the measurement itself lives in the composable.
    const textCursor = createViewerTextCursor({
        isEnabled: () => getViewerShowTextCursor(),
        getFocus: () => selection.selection?.focus ?? null,
        getContentRef: () => scroll.contentRef,
        getSpacerRef: () => spacerRef,
        getLayoutKey: () => [scroll.scrollTop, scroll.rowsOffset, scroll.visibleRows, scroll.wordWrap],
    })

    // Each pointer setter also ends the keyboard's vertical run: a click or drag picks a
    // new column, so the next Shift+Up/Down aims from there rather than from wherever an
    // earlier run was heading. `keyboard` is defined below and read lazily here.
    const pointerDrag = createViewerPointerDrag({
        getContentRef: () => scroll.contentRef,
        getScrollScale: () => scroll.scrollScale,
        getRowText: (row) => scroll.rowCache.get(row)?.text,
        hasSelection: () => selection.selection !== null,
        setAnchor: (point) => {
            keyboard.resetDesiredColumn()
            selection.setAnchor(point)
        },
        setFocus: (point) => {
            keyboard.resetDesiredColumn()
            selection.setFocus(point)
        },
        setRange: (range) => {
            keyboard.resetDesiredColumn()
            selection.setRange(range)
        },
        takeFocus: () => scroll.containerRef?.focus({ preventScroll: true }),
        showContextMenu: () => {
            showViewerContextMenu(selection.selection !== null).catch((e: unknown) => {
                log.warn("Couldn't open the viewer's context menu: {error}", { error: e })
            })
        },
    })

    // Every effect below drives the text / virtual-scroll pipeline. In media mode the
    // text fields are empty and `.file-content` isn't rendered, so they all no-op:
    // gate on `isMedia` up front so nothing touches the (empty) line machinery.

    // Fetch lines when visible range changes (debounced)
    $effect(() => {
        if (!isTextView) return
        scroll.runFetchEffect()
    })

    // Track horizontal content width so .scroll-spacer can create a scrollbar
    $effect(() => {
        if (!isTextView) return
        return scroll.runContentWidthEffect()
    })

    // Measure average wrapped line height for virtual scroll approximation
    $effect(() => {
        if (!isTextView) return
        return scroll.runWrappedLineHeightEffect()
    })

    // Compensate scroll position when scrollLineHeight changes
    $effect(() => {
        if (!isTextView) return
        scroll.runScrollCompensationEffect()
    })

    // Height map: trigger preparation when word wrap + fullLoad lines + textWidth are available
    $effect(() => {
        if (!isTextView) return
        scroll.runHeightMapInitEffect()
    })

    // Height map: reflow when textWidth changes
    $effect(() => {
        if (!isTextView) return
        scroll.runHeightMapReflowEffect()
    })

    // Track available text width for height map calculations via ResizeObserver + visible lines change
    $effect(() => {
        if (!isTextView) return
        return textWidthTracker.runResizeEffect()
    })

    // Re-measure text width when lines first appear (ResizeObserver won't fire if container size didn't change)
    $effect(() => {
        if (!isTextView) return
        textWidthTracker.runVisibleRowsEffect()
    })

    // Debounce search input
    $effect(() => {
        if (!isTextView) return
        search.runDebounceEffect()
    })

    $effect(() => {
        if (!isRawView) return
        byteSearch.runDebounceEffect()
    })

    // Re-place the optional text cursor after anything that moves the focus or its row
    $effect(() => {
        if (!isTextView) return
        textCursor.runMeasureEffect()
    })

    // Tail follow: a viewport parked at the end stays there as the file grows
    $effect(() => {
        if (!isTextView) return
        scroll.runTailFollowEffect(tailMode)
    })

    function closeWindow() {
        if (closing) return
        if (!canClose) {
            log.debug('closeWindow: window not ready, queueing close')
            closeRequested = true
            return
        }
        closing = true

        const start = performance.now()
        log.debug('closeWindow: starting')

        if (sessionId) {
            viewerClose(sessionId).catch(() => {})
        }

        void closeSelfWindow().then(() => {
            log.debug('closeWindow: close requested after {elapsed}ms', {
                elapsed: Math.round(performance.now() - start),
            })
        })
    }

    function toggleWordWrap(fromMenu = false) {
        scroll.wordWrap = !scroll.wordWrap
        scroll.contentWidth = 0
        if (!fromMenu) {
            viewerSetWordWrap(getCurrentWindow().label, scroll.wordWrap).catch(() => {})
        }
        setSetting('viewer.wordWrap', scroll.wordWrap)
    }

    const keyboard = createViewerKeyboard({
        getTotalRows: () => totalRows,
        getTotalBytes: () => totalBytes,
        // What the template DRAWS, not what the cache holds: a rendered row the cache
        // missed shows as empty, and the motion model has to agree with the screen or a
        // chord aiming at that row is dead forever. See `scroll.renderedRowText`.
        getRowText: (row) => scroll.renderedRowText(row),
        getLastRenderedRow: () => scroll.visibleRows.at(-1)?.rowNumber ?? null,
        selection,
        scroll,
        search: {
            get searchVisible() {
                return search.searchVisible
            },
            get searchStatus() {
                return search.searchStatus
            },
            get searchInputRef() {
                return search.searchInputRef
            },
            openSearch: search.openSearch,
            closeSearch: search.closeSearch,
            stopSearch: search.stopSearch,
            findNext: search.findNext,
            findPrev: search.findPrev,
            toggleUseRegex: search.toggleUseRegex,
            toggleCaseSensitive: search.toggleCaseSensitive,
        },
        copy: {
            get busy() {
                return copy.busy
            },
            cancelInFlight: copy.cancelInFlight,
        },
        isCopyConfirmOpen: () => copyFlow.isConfirmOpen,
        isCopyRefuseOpen: () => copyFlow.isRefuseOpen,
        cancelCopyConfirm: copyFlow.cancelConfirm,
        dismissCopyRefuse: copyFlow.dismissRefuse,
        logEscape: () => {
            log.debug('ESC pressed, searchVisible={searchVisible}, windowReady={windowReady}', {
                searchVisible: search.searchVisible,
                windowReady,
            })
        },
        runCopy: () => {
            void copyFlow.handleCopy()
        },
        toggleTailMode: () => {
            void setTailMode(!tailMode)
        },
        toggleWordWrap,
        closeWindow,
    })

    /**
     * What the viewer's Edit menu acts on. The same two functions ⌘A / ⌘C reach, so the
     * menu path and the keyboard path can't drift apart.
     */
    const viewerEditActionDeps = {
        search: {
            get searchVisible() {
                return search.searchVisible
            },
            get searchInputRef() {
                return search.searchInputRef
            },
        },
        selectAllContent: keyboard.handleSelectAllShortcut,
        copyContent: () => {
            void copyFlow.handleCopy()
        },
        writeClipboardText: (text: string) => {
            navigator.clipboard.writeText(text).catch((e: unknown) => {
                log.warn('Copying the search query to the clipboard failed: {error}', { error: e })
            })
        },
        selectAllDocument: () => {
            markdownViewRef?.selectAll()
        },
        readDomSelection: () => window.getSelection()?.toString() ?? '',
        copyDomText: (text: string) => {
            void copyFlow.copyText(text)
        },
        reportNothingToCopy: (surface: string) => {
            copyFlow.reportNothingToCopy(surface, 'browserSelection')
        },
    }

    /**
     * Tells the viewer's menu bar whether the search box holds focus, which is what decides
     * whether its Edit > Cut / Paste look live: that box is the only editable field in this
     * window. Chrome only — ⌘X / ⌘V reach the box whatever the items look like.
     */
    function pushSearchInputFocused(focused: boolean) {
        searchInputFocused = focused
        viewerSetSearchInputFocused(getCurrentWindow().label, focused).catch(() => {})
    }

    /** Whether the search box holds focus, for the bar this page draws (its Edit > Cut / Paste). */
    let searchInputFocused = $state(false)

    /**
     * The search bar closing has to push too: removing a focused input from the DOM fires no
     * `blur`, so without this the two items would stay live over a viewer with no search box at
     * all. Also covers the initial render, where nothing is focused yet.
     */
    $effect(() => {
        if (!search.searchVisible && !byteSearch.searchVisible) pushSearchInputFocused(false)
    })

    /**
     * The toolbar's search button: opens this view's find bar as ⌘F does, or closes an open one as
     * Escape does (matches cleared). Each search's `closeSearch` hands focus back to its view.
     */
    function toggleFindBar() {
        if (byteSearch.searchVisible) {
            byteSearch.closeSearch()
        } else if (search.searchVisible) {
            search.closeSearch()
        } else if (isRawView) {
            byteSearch.openSearch()
        } else {
            search.openSearch()
        }
    }

    /** The page is opening a file: its own, or the one a step landed on. */
    function isOpeningFile(): boolean {
        return loading || stepping.stepping
    }

    async function switchViewMode(next: ViewerDisplayMode): Promise<void> {
        if (isOpeningFile() || !sessionId || next === viewMode) return
        if (next === 'media' && availableMediaKind(media.kind, media.lastMediaKind) === null) return
        pickedMode = pickOverNatural(next, availableMediaKind(media.kind, media.lastMediaKind) !== null)
        if (next !== 'text') search.closeSearch()
        // Hex and Binary share one byte search: its matches are offsets, whatever the row width.
        if (next !== 'binary' && next !== 'hex') byteSearch.closeSearch()
        if (next === 'text' && media.kind !== 'text') {
            await media.viewAsText()
        } else if (next === 'media' && media.kind === 'text') {
            await media.viewAsMedia()
        } else {
            viewMode = next
            if (next === 'text') {
                await tick()
                if (scroll.contentRef) focusQuietly(scroll.contentRef)
            }
        }
    }

    /** ⌘[ / ⌘]: Back and Forward through followed links. `true` when the key was one of them. */
    function handleHistoryKey(e: KeyboardEvent): boolean {
        const direction = eventMatchesCommand(e, 'viewer.goBack')
            ? 'back'
            : eventMatchesCommand(e, 'viewer.goForward')
              ? 'forward'
              : null
        if (!direction) return false
        e.preventDefault()
        void navigation.step(direction)
        return true
    }

    /** N / P: the folder's next and previous file, in every view. `true` when the key was one of them. */
    function handleStepKey(e: KeyboardEvent): boolean {
        const direction = stepForKey(e)
        if (!direction) return false
        e.preventDefault()
        // A held key repeats: one press is one file.
        if (!e.repeat) void stepping.step(direction)
        return true
    }

    /**
     * Window-level keydown router. In text mode it delegates to the full viewer
     * keyboard (search, selection, copy, navigation). In media mode the text
     * shortcuts don't apply (there are no lines to search / select / copy), so only
     * Escape closes the window, and Hex and Binary answer their byte search's keys; an image gets first claim on its fit / zoom keys
     * (`MediaImageView.handleKey`) whatever has focus, and the PDF embed owns its own keys.
     */
    function handleWindowKeyDown(e: KeyboardEvent) {
        if (!isTextView && media.kind === 'image' && imageViewRef?.handleKey(e)) return
        if (handleHistoryKey(e)) return
        const target = e.target
        const editing = target instanceof HTMLElement && target.closest('input, textarea, [contenteditable="true"], [role="combobox"], [role="listbox"]')
        if (!editing && handleStepKey(e)) return
        const mode = modeForKey(e, availableMediaKind(media.kind, media.lastMediaKind) !== null)
        if (mode && !editing && !loading && sessionId) {
            e.preventDefault()
            void switchViewMode(mode)
            return
        }
        if (isTextView) keyboard.handleKeyDown(e)
        else handleNonTextKey(e)
    }

    /** Hex, Binary, and media: the byte search's keys where a raw view shows, then Escape closes the window. */
    function handleNonTextKey(e: KeyboardEvent) {
        if (isRawView && handleRawSearchKey(e, byteSearch)) {
            e.preventDefault()
            return
        }
        if (e.key === 'Escape') {
            e.preventDefault()
            closeWindow()
        }
    }

    async function setupMcpListeners(myFilePath: string) {
        unlistenMcpClose = await listen<{ path?: string }>('mcp-viewer-close', (event) => {
            const requestedPath = event.payload.path
            if (!requestedPath || requestedPath === myFilePath) {
                log.debug('MCP close request received for path={path}', { path: requestedPath ?? 'any' })
                closeWindow()
            }
        })

        unlistenMcpFocus = await listen<{ path?: string }>('mcp-viewer-focus', (event) => {
            const requestedPath = event.payload.path
            if (requestedPath === myFilePath) {
                log.debug('MCP focus request received for path={path}', { path: requestedPath })
                void getCurrentWindow().setFocus()
            }
        })
    }

    /**
     * Opens (or re-opens) the viewer session for `path`. `asText: true` forces a full
     * text session even for a media file (the "View as text" override); the default
     * lets the backend classify and return a media or text session.
     */
    async function openViewerSession(path: string, { asText = false }: { asText?: boolean } = {}) {
        await applyOpenResult(path, await requestOpen(path, asText))
    }

    type OpenResult = Awaited<ReturnType<typeof viewerOpen>>

    /** Counts the opens, so one a newer open overtook leaves the pull bar to it. */
    let latestOpen = 0

    /** The open itself, with the pull bar around it. Touches no page state. */
    async function requestOpen(path: string, asText: boolean, reason: OpenReason = 'asked'): Promise<OpenResult> {
        const t0 = performance.now()
        const turn = ++latestOpen
        // Pass the window label so the backend can free this session when the
        // window is closed via the titlebar X (which never fires `viewerClose`).
        pull.start()
        try {
            return asText
                ? await viewerOpenAsText(path, volumeId, getCurrentWindow().label, reason)
                : await viewerOpen(path, volumeId, getCurrentWindow().label, rows, reason)
        } finally {
            if (turn === latestOpen) pull.finish()
            log.debug('viewer_open IPC took {ms}ms', { ms: Math.round(performance.now() - t0) })
        }
    }

    /**
     * Swaps the page to a fresh session and (re)attaches the per-session listeners. `view` shows
     * the file raw from the start; left out, it shows its natural way.
     */
    async function applyOpenResult(path: string, result: OpenResult, view: RawViewMode | null = null) {
        sessionId = result.sessionId
        fileName = shownName(result.fileName)
        totalBytes = result.totalBytes
        // `initialLines.totalRows` is the row total and says whether it's counted or
        // sampled; `result.totalLines` is the PHYSICAL line count, for the status bar.
        totalRows = result.initialLines.totalRows.kind === 'exact' ? result.initialLines.totalRows.rows : null
        estimatedRows = result.initialLines.totalRows.rows
        totalLines = result.totalLines
        backendType = result.backendType
        isIndexing = result.isIndexing
        currentEncoding = result.encoding
        detectedEncoding = result.encoding
        media.setFromOpenResult(result)
        if (result.mediaFromVolume) mediaLoad.start()
        else mediaLoad.finish()

        const openedAsMedia = isMediaKind(result.kind)
        viewMode = view ?? (openedAsMedia ? 'media' : 'text')

        // Encoding options are text-only; a media session has no decoded bytes to pick
        // an encoding for. Fetch the dropdown options once for text; they don't change.
        if (!openedAsMedia) {
            void viewerGetEncodingOptions(result.sessionId)
                .then((res) => {
                    if (res.status === 'ok' && sessionId === result.sessionId) {
                        encodingChoices = res.data.all
                        detectedEncoding = res.data.detected
                        currentEncoding = res.data.current
                    }
                })
                .catch(() => {})
        }

        log.debug(
            'Opened file: {fileName}, {totalBytes} {bytesNoun}, totalRows={totalRows}, totalLines={totalLines}, backend={backendType}, isIndexing={isIndexing}',
            {
                fileName: result.fileName,
                totalBytes: result.totalBytes,
                bytesNoun: pluralize(result.totalBytes, 'byte'),
                totalRows: result.initialLines.totalRows.rows,
                totalLines: result.totalLines,
                backendType: result.backendType,
                isIndexing: result.isIndexing,
            },
        )

        // The line / index / tail pipeline is text-only. A media session has no lines
        // to index, cache, or tail-follow, so skip all of it; the image / PDF renders
        // from `mediaToken` instead.
        if (!openedAsMedia) {
            // Before anything is awaited, so going on from another file never draws a blank one.
            scroll.clearCache()
            scroll.cacheRows(result.initialLines.firstRowNumber, result.initialLines.rows)

            if (result.isIndexing) {
                indexingPoll.start()
            }

            // Subscribe to the watcher event stream. Tail mode itself starts off on
            // every open; the user re-enables it per session.
            await viewerTail.init()

            log.debug('Initial cache: {count} {rowsNoun} loaded', {
                count: result.initialLines.rows.length,
                rowsNoun: pluralize(result.initialLines.rows.length, 'row'),
            })

            // For FullLoad files, fetch ALL rows so the height map can prepare them.
            // The initial chunk only contains ~200 rows, but FullLoad files are <1MB so
            // fetching the rest in one IPC call is trivial.
            const fullLoadRows = result.initialLines.totalRows
            if (
                result.backendType === 'fullLoad' &&
                fullLoadRows.kind === 'exact' &&
                result.initialLines.rows.length < fullLoadRows.rows
            ) {
                const remaining = fullLoadRows.rows - result.initialLines.rows.length
                const startRow = result.initialLines.firstRowNumber + result.initialLines.rows.length
                const tFetch = performance.now()
                viewerGetLines(result.sessionId, 'row', startRow, remaining)
                    .then((chunk) => {
                        // The window may have gone on to another file since.
                        if (sessionId !== result.sessionId) return
                        log.debug('FullLoad fetch remaining {count} {rowsNoun} took {ms}ms', {
                            count: chunk.rows.length,
                            rowsNoun: pluralize(chunk.rows.length, 'row'),
                            ms: Math.round(performance.now() - tFetch),
                        })
                        scroll.cacheRows(chunk.firstRowNumber, chunk.rows)
                    })
                    .catch(() => {}) // Non-critical: height map just won't activate
            }
        }

        await setupMcpListeners(path)

        const windowLabel = getCurrentWindow().label
        if (scroll.wordWrap) viewerSetWordWrap(windowLabel, true).catch(() => {})

        unlistenWordWrap = await onViewerWordWrapToggled(() => {
            toggleWordWrap(true)
        })

        // Edit > Copy / Select all from the viewer's own menu bar. Custom items rather than
        // native ones, because the native selectors would act on the status bar; see
        // `viewer-menu-actions.ts`. An image or PDF has no text to select or copy; a formatted
        // Markdown document uses the browser's own selection, like Binary and Hex.
        unlistenEditAction = await onViewerEditAction(({ action }) => {
            runViewerEditAction(action, editSurfaceFor(viewMode, media.kind), viewerEditActionDeps)
        })

        // Copy / Select all from the native right-click menu over the text, always the file's.
        unlistenContextMenuAction = await onViewerContextMenuAction(({ action }) => {
            if (!isTextView) return
            runViewerContextMenuAction(action, viewerEditActionDeps)
        })

        // Go > Back / Forward from the viewer's menu bar: the same steps ⌘[ / ⌘] take.
        unlistenHistoryAction = await onViewerHistoryAction(({ direction }) => {
            void navigation.step(direction)
        })

        // On macOS the app-level menu bar is shared across windows, so each window swaps in its
        // own menu when it gains focus. A freshly-opened viewer window is already focused, so
        // `onFocusChanged` won't fire for this initial focus — activate the viewer menu explicitly
        // here, then sync the shared word-wrap checkbox to this viewer's own state.
        void activateWindowMenu('viewer')
        viewerSetWordWrap(windowLabel, scroll.wordWrap).catch(() => {})
        pushSearchInputFocused(isSearchInputFocused(viewerEditActionDeps.search))
        navigation.pushHistoryState()

        // The listener covers subsequent focus regains (clicking back to this viewer), re-syncing
        // the shared checkbox since multiple viewers can have different word-wrap states — and the
        // same for the search box's claim on Edit > Cut / Paste, which is what settles a switch
        // between two viewers whose blur and focus pushes cross in flight.
        unlistenWindowFocus = await getCurrentWindow().onFocusChanged(({ payload: focused }: { payload: boolean }) => {
            if (focused) {
                void activateWindowMenu('viewer')
                viewerSetWordWrap(windowLabel, scroll.wordWrap).catch(() => {})
                pushSearchInputFocused(isSearchInputFocused(viewerEditActionDeps.search))
                navigation.pushHistoryState({ force: true })
                void stepping.refresh({ force: true })
            }
        })

        error = ''
        errorCanRetry = false
    }

    async function retryOpen() {
        // A step on its way opens another file, which this open would abandon.
        if (!filePath || isOpeningFile()) return
        // A picture that stopped arriving has a session (and token) for the fresh one to replace.
        if (sessionId) {
            await reopenNatural()
            return
        }
        loading = true
        error = ''
        errorCanRetry = false
        // A step that didn't open left the last file's listeners up, for the Go menu.
        cleanupListeners()
        try {
            await openViewerSession(filePath)
        } catch (e) {
            const failure = handleOpenFailure(log, 'Retry', e)
            applyOpenFailure(failure)
        } finally {
            loading = false
            await tick()
            focusWhenFree(scroll.containerRef)
        }
    }

    function cleanupListeners() {
        unlistenMcpClose?.()
        unlistenMcpFocus?.()
        unlistenWordWrap?.()
        unlistenEditAction?.()
        unlistenContextMenuAction?.()
        unlistenHistoryAction?.()
        unlistenWindowFocus?.()
    }

    /**
     * Page-side half of the two-way view switch (the media composable owns the
     * triggers and the media-state reset). Re-opens the same file and swaps to the
     * fresh session, closing the old one: we tear down the per-session listeners
     * first (they get re-attached by `openViewerSession`) and close the old session
     * explicitly (the new session has a different id, so window teardown alone
     * wouldn't free the old one).
     *
     * `asText: true` forces a text session ("View as text"); the default lets the
     * backend re-classify the file back to its natural media kind ("View as image /
     * PDF"). Both paths feed the result back through `media.setFromOpenResult` inside
     * `openViewerSession`, so the new kind / token / dimensions flow through.
     */
    async function reopenSession({ asText }: { asText: boolean }, logLabel: string) {
        if (!filePath) return
        const oldSessionId = sessionId
        loading = true
        error = ''
        errorCanRetry = false
        // A view switch reopens the same document at its top, never at a link's old target.
        navigation.clearLanding()
        cleanupListeners()
        viewerTail.destroy()
        indexingPoll.stop()
        try {
            await openViewerSession(filePath, { asText })
            if (oldSessionId && oldSessionId !== sessionId) {
                viewerClose(oldSessionId).catch(() => {})
            }
        } catch (e) {
            const failure = handleOpenFailure(log, logLabel, e)
            applyOpenFailure(failure)
        } finally {
            loading = false
            await tick()
            focusWhenFree(scroll.containerRef)
        }
    }

    /** "View as text" override: re-open the media file as a full text session. */
    function reopenAsText() {
        return reopenSession({ asText: true }, 'View as text')
    }

    /** "View as image / PDF" reverse switch: re-open the file so it re-renders as media. */
    function reopenNatural() {
        return reopenSession({ asText: false }, 'View as media')
    }

    /**
     * Lets go of the file on screen, before the window shows another one: everything per-file
     * goes with it (search, selection, tail mode, the encoding pick, the binary banner, the byte
     * offset, the remembered media kind).
     * ❗ A new per-file field resets here too, or it leaks into the next file.
     */
    function leaveFile(nextPath: string): void {
        viewerTail.destroy()
        indexingPoll.stop()
        search.closeSearch()
        byteSearch.closeSearch()
        selection.clear()
        scroll.forgetFile()
        mediaLoad.finish()
        tailMode = false
        bannerDismissed = false
        rawByteOffset = 0
        encodingChoices = []
        media.forgetFile()
        error = ''
        errorCanRetry = false
        filePath = nextPath
    }

    /** The window's URL names the file it shows, so a reload reopens that one. */
    async function nameFileInUrl(path: string): Promise<void> {
        const url = new URL(window.location.href)
        url.searchParams.set('path', path)
        url.searchParams.delete('tail')
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- same-route query update built from the current URL; resolve() takes a route id, not a URL object
        await goto(url, { state: {}, shallow: true, replace: true })
    }

    /**
     * Shows another file in this window the way the window opened its first one, once
     * `navigation` or `stepping` has it open.
     */
    async function swapToFile({
        path,
        result,
        view,
    }: {
        path: string
        result: OpenResult
        view: RawViewMode | null
    }): Promise<void> {
        const oldSessionId = sessionId
        cleanupListeners()
        leaveFile(path)
        try {
            await applyOpenResult(path, result, view)
        } catch (e) {
            const failure = handleOpenFailure(log, 'Show another file', e)
            applyOpenFailure(failure)
        }
        if (oldSessionId && oldSessionId !== sessionId) viewerClose(oldSessionId).catch(() => {})
        await nameFileInUrl(path)
        await tick()
        if (viewMode === 'text') focusWhenFree(scroll.contentRef)
    }

    /**
     * Shows the file a step landed on, or why it can't be shown: the window is on it either way,
     * and the next step goes on from there. The followed links belonged to the file before, so
     * Back and Forward start over.
     */
    async function showStepped({ path, outcome }: { path: string; outcome: StepOutcome<SteppedOpen> }): Promise<void> {
        navigation.clearLanding()
        navigation.start(path)
        if (outcome.kind === 'opened') {
            const { result, view, naturalKind } = outcome.opened
            await swapToFile({ path, result, view })
            if (naturalKind) media.rememberKind(naturalKind)
            return
        }
        const oldSessionId = sessionId
        leaveFile(path)
        sessionId = ''
        viewMode = 'text'
        fileName = shownName(lastName(path))
        totalBytes = 0
        totalRows = null
        estimatedRows = 1
        totalLines = null
        isIndexing = false
        navigation.pushHistoryState()
        // The other listeners stay: this window still steps, and its menus still answer.
        unlistenMcpClose?.()
        unlistenMcpFocus?.()
        await setupMcpListeners(path)
        const failure = handleOpenFailure(log, 'Step', outcome.error)
        applyOpenFailure(failure)
        if (oldSessionId) viewerClose(oldSessionId).catch(() => {})
        await nameFileInUrl(path)
        await tick()
        focusWhenFree(scroll.containerRef)
    }

    onMount(async () => {
        document.getElementById('loading-screen')?.style.setProperty('display', 'none')
        // Before the file loads, so a menu opened meanwhile has somewhere to give focus back to.
        focusWhenFree(scroll.containerRef)
        // `setTimeout(0)`, never rAF (see the readiness note below).
        setTimeout(() => {
            canClose = true
            if (closeRequested) closeWindow()
        }, 0)

        // Seeds the store AND the reactive layer that `<Size>` and friends read.
        // `window-settings.ts` knows the viewer has no store capability (see
        // `src-tauri/capabilities/CLAUDE.md` § viewer), so it takes the restricted
        // path: the backend snapshot plus cross-window change events. Non-throwing;
        // falls back to registry defaults.
        // First, since the accent reads `appearance.appColor` once and no change event follows.
        await initWindowSettings()
        await initAccentColor()
        await initGlassMaterial()
        await initDisplayAccessibility()
        // This webview has its own i18n runtime, so it needs its own language and
        // formatting sync: without it the viewer sits on the webview's tag and
        // formats sizes and dates differently from the main pane.
        // Until the file loads, the opener's bare filename stays the title.
        unsubscribeLanguage = initWindowLanguageSync({
            title: () => (fileName ? tString('viewer.window.titleSuffix', { fileName }) : null),
        })
        // The macOS pane names a privacy refusal quotes (`viewer-open-failure.ts`), as the Mac
        // shows them. Not awaited: it never blocks the open, and English names hold until it lands.
        void initSystemStrings()
        scroll.wordWrap = getSetting('viewer.wordWrap')
        warningSuppressed = getSetting('fileViewer.suppressBinaryWarning')
        search.restoreCaseSensitive(getSetting('viewer.searchCaseSensitive'))
        // The viewer's single keys are remappable (`Viewer window` in the shortcuts registry),
        // and with no store access the rebindings arrive the restricted way too: a backend
        // snapshot plus `shortcuts:changed`. Non-throwing; the defaults hold until it lands.
        await initializeShortcuts({ restrictedWindow: true })

        // Apply compounded text size after settings are loaded so the user's
        // persisted slider value is honored on first paint.
        await initTextSize()

        // The opener creates this window hidden; it looks right now, so show it
        // (`#lib/child-window-show`). The file itself may take minutes (a phone pull), so the
        // show doesn't wait for it.
        await tick()
        showSelfWindow()

        const params = new URLSearchParams(window.location.search)
        const pathParam = params.get('path')

        if (!pathParam) {
            error = tString('viewer.error.noPath')
            errorCanRetry = false
            loading = false
            return
        }

        filePath = pathParam
        navigation.start(pathParam)
        // Missing / empty `volume` param means the local drive (older links, MCP).
        volumeId = params.get('volume') || 'root'
        rows = params.get('log') === '1' ? 'logDisplay' : 'raw'
        unlistenPull = await onViewerPullProgress(getCurrentWindow(), (progress) => {
            pull.report(progress)
        })
        unlistenCloudDownload = await onViewerCloudDownload(getCurrentWindow(), (news) => {
            pull.cloudDownload(news.download)
        })

        unlistenMediaLoad = await onViewerMediaLoad(getCurrentWindow(), (load) => {
            if (followMediaLoad(mediaLoad, media.mediaToken, load) && viewMode === 'media') {
                const failure = handleMediaLoadFailure(log, load.failure)
                error = failure.message
                errorCanRetry = failure.canRetry
            }
        })

        // Go > Previous file / Next file from the viewer's menu bar. The window's own, unlike the
        // listeners each file brings: it outlives a file that won't open.
        unlistenStepAction = await onViewerStepAction(({ direction }) => {
            void stepping.step(direction)
        })
        void stepping.refresh()

        // `tail=1`: the opener wants a live view (Help > View debug log), so the
        // viewer starts tailed and parked at the end of the file.
        const openTailed = params.get('tail') === '1'
        try {
            await openViewerSession(pathParam)
            if (openTailed && viewMode === 'text') await setTailMode(true)
        } catch (e) {
            const failure = handleOpenFailure(log, 'Open', e)
            applyOpenFailure(failure)
        } finally {
            loading = false
            await tick()
            focusWhenFree(scroll.containerRef)
            if (tailMode) scroll.pinToEnd()

            // `setTimeout(0)`, NOT `requestAnimationFrame`: macOS WKWebView
            // throttles (or fully starves) rAF in windows that opened without
            // focus, and E2E opens viewer windows with `focus: false`
            // (`open-viewer.ts`). An rAF here left `data-window-ready` stuck
            // on "loading" whenever another window had focus, timing out every
            // viewer E2E spec while a human used the machine. Third sighting
            // of this trap (settings close, viewer close, now readiness) —
            // see docs/testing.md § "rAF in unfocused windows".
            setTimeout(() => {
                windowReady = true
                log.debug('Window ready')
            }, 0)
        }
    })

    onDestroy(() => {
        unsubscribeLanguage?.()
        cleanupAccentColor()
        cleanupGlassMaterial()
        cleanupDisplayAccessibility()
        cleanupTextSize()
        cleanupListeners()
        search.destroy()
        byteSearch.destroy()
        scroll.destroy()
        indexingPoll.stop()
        viewerTail.destroy()
        unlistenStepAction?.()
        unlistenPull?.()
        unlistenCloudDownload?.()
        pull.destroy()
        unlistenMediaLoad?.()
        mediaLoad.destroy()
    })
</script>

<svelte:window onkeydown={handleWindowKeyDown} onblur={pointerDrag.handleWindowBlur} />

<main
    class="viewer-container"
    bind:this={scroll.containerRef}
    tabindex={-1}
    data-window-ready={windowReady ? (error ? 'error' : 'loaded') : 'loading'}
    oncopy={(e: ClipboardEvent) => {
        // Media mode has no custom text selection; let the browser's native copy
        // (e.g. copying the image) run unintercepted.
        if (!isTextView) return
        // Intercept any copy gesture (menu Edit > Copy, ⌘C from anywhere inside the
        // viewer) so the custom selection model wins over the browser's native one.
        const target = e.target as HTMLElement | null
        if (target && (target.closest('.search-bar') || target.closest('.status-bar'))) {
            // Search input and status bar use the native selection; let it through.
            return
        }
        e.preventDefault()
        void copyFlow.handleCopy()
    }}
>
    {#if pageDrawsMenuBar()}
        <ViewerMenuBar
            inputs={{
                wordWrap: scroll.wordWrap,
                canGoBack: navigation.canGoBack,
                canGoForward: navigation.canGoForward,
                canGoToPreviousFile: stepping.canStep.previous,
                canGoToNextFile: stepping.canStep.next,
                searchFocused: searchInputFocused,
                showMenuBar: getShowMenuBar(),
            }}
            layout={menuChrome}
            bind:menus={viewerMenus}
        />
    {/if}
    {#snippet viewerMainMenuButton()}
        {#if viewerMenus.length > 0}
            <MainMenuButton
                menus={viewerMenus}
                onPick={pickViewerMenuRow}
                label={tString('ui.mainMenu.label')}
                opensOnF10={menuChrome === 'mainMenu'}
            />
        {/if}
    {/snippet}
    <h1 class="sr-only">{tString('viewer.srHeading')}</h1>
    <ViewerToolbar
        {fileName}
        {filePath}
        kind={media.kind}
        mode={viewMode}
        lastMediaKind={media.lastMediaKind}
        {currentEncoding}
        {detectedEncoding}
        {encodingChoices}
        {isIndexing}
        {tailMode}
        onModeChange={(mode: ViewerDisplayMode) => { void switchViewMode(mode) }}
        onEncodingChange={(enc: FileEncoding) => void handleEncodingChange(enc)}
        onToggleTail={() => {
            void setTailMode(!tailMode)
        }}
        canSearch={isTextView || isRawView}
        searchOpen={search.searchVisible || byteSearch.searchVisible}
        onToggleSearch={toggleFindBar}
        trailing={pageDrawsMenuBar() && showsMainMenuButton(menuChrome) ? viewerMainMenuButton : undefined}
    />
    <!--
        ARIA live region: announces selection state to assistive tech. Updates whenever
        the selection changes via any gesture (⌘A, drag, shift-click, double / triple-
        click, programmatic). Uses `polite` so it doesn't interrupt other speech;
        VoiceOver reads the new value after the user lands on a result.
    -->
    <div class="sr-only" aria-live="polite" aria-atomic="true">{selectionAnnouncement}</div>
    {#if showWarningBanner}
        <ViewerBinaryWarning
            category={warning.category ?? 'binary'}
            ext={warning.ext}
            onDismiss={dismissBanner}
            onSuppress={suppressBannerForever}
        />
    {/if}
    {#if search.searchVisible}
        <ViewerSearchBar {search} onFocusChange={pushSearchInputFocused} />
    {:else if byteSearch.searchVisible}
        <ViewerSearchBar search={byteSearch} onFocusChange={pushSearchInputFocused} />
    {/if}

    {#if (loading || navigation.navigating || stepping.openingPath !== null) && pull.visible}
        <PullProgressPanel
            fileName={shownName(lastName(stepping.openingPath ?? filePath))}
            bytesDone={pull.bytesDone}
            bytesTotal={pull.bytesTotal}
            fraction={pull.fraction}
            stalled={pull.stalled}
            cloud={pull.cloud}
            onCancel={closeWindow}
        />
    {:else if loading}
        <div class="status-message type-caption">{tString('viewer.loading')}</div>
    {:else if error && errorCanRetry}
        <div class="status-message timeout-error type-caption" role="alert">
            <p class="timeout-error-message">{error}</p>
            <div class="timeout-error-actions">
                <button class="viewer-action-btn" onclick={() => void retryOpen()}>{tString('viewer.error.retry')}</button>
                <button class="viewer-action-btn viewer-action-secondary" onclick={closeWindow}
                    >{tString('viewer.error.cancel')}</button
                >
            </div>
        </div>
    {:else if error}
        <div class="status-message error type-caption">{error}</div>
    {:else if viewMode === 'binary' || viewMode === 'hex'}
        {#key `${viewMode} ${sessionId}`}
            <RawByteView
                bind:this={rawViewRef}
                readBytes={({ offset, count }: ByteRange) => viewerGetBytes(sessionId, offset, count)}
                {totalBytes}
                fileName={fileName}
                mode={viewMode}
                initialOffset={rawByteOffset}
                onOffsetChange={(offset: number) => { rawByteOffset = offset }}
                matches={byteSearch.matches}
            />
        {/key}
    {:else if media.kind === 'image' || media.kind === 'pdf'}
        <!-- Its own view per file: the zoom and the load state belong to the one before. -->
        {#key media.mediaSrc}
            <MediaStage
                bind:this={imageViewRef}
                kind={media.kind}
                src={media.mediaSrc}
                {fileName}
                load={mediaLoad}
                onCancel={closeWindow}
            />
        {/key}
    {:else if media.kind === 'markdown' && sessionId}
        <MediaMarkdownView
            bind:this={markdownViewRef}
            {sessionId}
            {fileName}
            landing={navigation.landing}
            onFollowLink={(href: string) => {
                if (!stepping.stepping) void navigation.followLink(href)
            }}
        />
    {:else}
        <div
            class="file-content"
            class:word-wrap={scroll.wordWrap}
            role="document"
            tabindex="0"
            aria-label={tString('viewer.content.ariaLabel', { fileName })}
            bind:this={scroll.contentRef}
            onscroll={scroll.handleScroll}
            onpointerdown={pointerDrag.handlePointerDown}
            onpointermove={pointerDrag.handlePointerMove}
            onpointerup={pointerDrag.handlePointerUp}
            onpointercancel={pointerDrag.handlePointerCancel}
            oncontextmenu={pointerDrag.handleContextMenu}
        >
            <div
                class="scroll-spacer"
                bind:this={spacerRef}
                style="height: {scroll.spacerHeight}px; min-width: {scroll.wordWrap
                    ? 0
                    : scroll.contentWidth}px"
            >
                <div
                    class="lines-container"
                    bind:this={scroll.linesContainerRef}
                    style="transform: translateY({scroll.rowsOffset}px)"
                >
                    <!-- One `ViewerRow` per ROW: the gutter prints a number only where
                         a physical line starts, and a row Cmdr broke out of a long line
                         carries the continuation marker instead. -->
                    {#each scroll.visibleRows as { rowNumber, text, continues, lineNumber } (rowNumber)}
                        <ViewerRow
                            {rowNumber}
                            {lineNumber}
                            {continues}
                            gutterWidth={scroll.gutterWidth}
                            wordWrap={scroll.wordWrap}
                            segments={search.getHighlightedSegments(
                                rowNumber,
                                text,
                                getRowSegmentBounds(selection.selection, rowNumber, text.length),
                            )}
                        />
                    {/each}
                </div>
                <!-- A SIBLING of `.lines-container`, never a child: that container's
                     height is divided by its child count to derive the average wrapped
                     line height. -->
                <ViewerTextCursor box={textCursor.box} blinkKey={textCursor.blinkKey} />
            </div>
        </div>
    {/if}

    <ViewerStatusBar
        {fileName}
        kind={media.kind}
        mode={viewMode}
        mediaDimensions={media.mediaDimensions}
        {totalLines}
        {totalBytes}
        {currentMode}
        {isIndexing}
        wordWrap={scroll.wordWrap}
        indexingTimeoutSecs={INDEXING_TIMEOUT_SECS}
        canStep={stepping.canStep}
    />
</main>

<!-- Above the dialogs' own `{#if}`s, so a copy dialog that breaks closes and the viewer stays. -->
<DialogBoundary
    name="viewerCopy"
    onClose={() => {
        copyFlow.cancelConfirm()
        copyFlow.dismissRefuse()
    }}
>
    <ViewerCopyDialogs
        confirmBytes={copyFlow.confirmBytes}
        refuseBytes={copyFlow.refuseBytes}
        onCancelConfirm={copyFlow.cancelConfirm}
        onProceedConfirm={copyFlow.proceedConfirm}
        onDismissRefuse={copyFlow.dismissRefuse}
        onSaveAs={() => {
            void copyFlow.handleSaveAs()
        }}
    />
</DialogBoundary>

<!-- The unlock prompt for a file in a locked archive. A prompt that breaks closes; the inline message and Retry stay. -->
<DialogBoundary name="viewerUnlock" onClose={viewerUnlock.cancel}>
    {#if viewerUnlock.prompt}
        <UnlockDialog
            container={viewerUnlock.prompt.container}
            name={viewerUnlock.prompt.name}
            wrongAttempt={viewerUnlock.prompt.wrongAttempt}
            checking={viewerUnlock.prompt.checking}
            unreachable={viewerUnlock.prompt.unreachable}
            rejections={viewerUnlock.prompt.rejections}
            onSubmit={(answer: { password: string; remember: boolean }) => {
                void viewerUnlock.submit(answer)
            }}
            onCancel={viewerUnlock.cancel}
        />
    {/if}
</DialogBoundary>

<style>
    .viewer-container {
        display: flex;
        flex-direction: column;
        height: 100vh;
        font-family: var(--font-system) sans-serif;
        background: var(--color-bg-primary);
        outline: none; /* allowed-focus-ring: the container only receives programmatic focus for key routing; the focused view draws its own ring */
    }

    .file-content {
        flex: 1;
        overflow: auto;
        overflow-anchor: none; /* Virtual scroll manages scroll position programmatically */
        font-family: var(--font-mono);
        font-size: var(--font-size-sm); /* allowed-typography: measured contract with viewer-line-heights.svelte.ts, monospace file content */
        /* Not a leading token: this number is a MEASURED contract. The wrapped-line
           measurer in `viewer-line-heights.svelte.ts` renders its probe with the same
           literal, and `.line`'s 18px height is 12px × this. Change one, change all three. */
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- measured contract, see above */
        line-height: 1.5;
        /* The viewer owns its own selection model (see selection.svelte.ts). We
         * suppress the browser's native selection because it can't render a
         * selection that survives DOM recycling under virtual scroll. The custom
         * `.selected` class below paints the visible portion. */
        user-select: none;
        -webkit-user-select: none;
        cursor: text;
        outline: none;
    }

    /* The view focuses itself after a mode switch or a link follow, quietly (`quiet-focus.ts`). */
    .file-content:focus-visible:not([data-quiet-focus]) {
        /* allowed-focus-ring: inset ring; the scroll container fills the window, so the shared outside offset would be clipped, and quiet focus must suppress it */
        outline: 2px solid var(--color-accent-ring);
        outline-offset: -2px;
    }

    .scroll-spacer {
        position: relative;
    }

    .lines-container {
        position: absolute;
        left: 0;
        width: max-content;
        min-width: 100%;
    }

    /* Everything inside a row — `.line`, its gutter, its text, the selection and
       search spans, and the continuation marker — lives in `ViewerRow.svelte`, which
       takes `wordWrap` as a prop and applies the wrapped variants itself. */

    .word-wrap {
        overflow-x: hidden;
    }

    .word-wrap .lines-container {
        width: auto;
        right: 0;
    }

    .status-message {
        display: flex;
        align-items: center;
        justify-content: center;
        flex: 1;
    }

    .status-message.error {
        color: var(--color-error);
    }

    .status-message.timeout-error {
        flex-direction: column;
        gap: var(--spacing-md);
    }

    .timeout-error-message {
        margin: 0;
        color: var(--color-warning);
        font-size: var(--font-size-md); /* allowed-typography: viewer window: no surface default */
        line-height: var(--font-line-height-normal);
        text-align: center;
    }

    .timeout-error-actions {
        display: flex;
        gap: var(--spacing-sm);
    }

    .viewer-action-btn {
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- Button height target: matches mini button */
        padding: 3px 12px;
        font-size: var(--font-size-sm); /* allowed-typography: control internals, matches the mini Button */
        font-weight: var(--font-weight-medium); /* allowed-typography: control internals, matches the mini Button */
        line-height: var(--font-line-height-flat);
        border-radius: var(--radius-sm);
        background: var(--color-warning-bg-solid);
        color: var(--color-warning-text);
        border: none;
        transition: all var(--transition-base);
    }

    .viewer-action-btn:hover {
        filter: brightness(1.1);
    }

    .viewer-action-secondary {
        background: transparent;
        color: var(--color-text-secondary);
        border: 1px solid var(--color-border);
    }

    .viewer-action-secondary:hover {
        background: var(--color-bg-tertiary);
        color: var(--color-text-primary);
        filter: none;
    }
</style>
