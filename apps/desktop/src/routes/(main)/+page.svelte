<script lang="ts">
    import { onMount, onDestroy, tick } from 'svelte'
    import DualPaneExplorer from '#lib/file-explorer/pane/DualPaneExplorer.svelte'
    import FunctionKeyBar from '#lib/file-explorer/pane/chrome/FunctionKeyBar.svelte'
    import OnboardingWizard from '#lib/onboarding/OnboardingWizard.svelte'
    import { refreshFdaStatus } from '#lib/onboarding/fda-status.svelte.js'
    import {
        closeFromMainWindowKey,
        shouldCloseFromMainWindowKey,
    } from '#lib/file-explorer/quick-look/quick-look-state.svelte.js'
    import AlertDialog from '#lib/ui/AlertDialog.svelte'
    import ExpirationModal from '#lib/licensing/ExpirationModal.svelte'
    import CommercialReminderModal from '#lib/licensing/CommercialReminderModal.svelte'
    import AboutWindow from '#lib/licensing/AboutWindow.svelte'
    import LicenseKeyDialog from '#lib/licensing/LicenseKeyDialog.svelte'
    import CommandPalette from '#lib/command-palette/CommandPalette.svelte'
    import type { GoToText, PaneRows } from '#lib/ipc/bindings.js'
    import SearchDialog from '#lib/search/SearchDialog.svelte'
    import { applySearchPrefill, clearSearchState, resetSearchAfterCrash } from '#lib/search/search-state.svelte.js'
    import SelectionDialog from '#lib/selection-dialog/SelectionDialog.svelte'
    import MultiRenameDialog from '#lib/multi-rename/MultiRenameDialog.svelte'
    import SyncDialog from '#lib/sync/SyncDialog.svelte'
    import { closeSyncDialog, openSyncDialog, syncDialogState } from '#lib/sync/sync-trigger.svelte.js'
    import type { MultiRenameRun } from '#lib/multi-rename/last-run.svelte.js'
    import { closeMultiRename as endMultiRenameSession, openMultiRename as openMultiRenameSession } from '#lib/tauri-commands/index.js'
    import { openForPress } from '#lib/multi-rename/open-settled.js'
    import type { WaitingPress } from '#lib/file-explorer/pane/file-operations/pending-press-keys.js'
    import type { MultiRenameOpened, MultiRenameStarted } from '#lib/tauri-commands/index.js'
    import GoToPathDialog from '#lib/go-to-path/GoToPathDialog.svelte'
    import WhatsNewDialog from '#lib/whats-new/WhatsNewDialog.svelte'
    import AcknowledgementsDialog from '#lib/licensing/AcknowledgementsDialog.svelte'
    import {
        acknowledgementsState,
        closeAcknowledgements,
    } from '#lib/licensing/acknowledgements-trigger.svelte.js'
    import { watchOverlaysForUpdateQuestion } from '#lib/updates/update-question.svelte.js'
    import { closeWhatsNew, whatsNewState } from '#lib/whats-new/whats-new-trigger.svelte.js'
    import OperationLogDialog from '#lib/operation-log/OperationLogDialog.svelte'
    import { closeOperationLog, operationLogState } from '#lib/operation-log/operation-log-trigger.svelte.js'
    import SuggestedOpsDialog from '#lib/suggested-ops/SuggestedOpsDialog.svelte'
    import { closeSuggestedOps, suggestedOpsState } from '#lib/suggested-ops/suggested-ops-trigger.svelte.js'
    import AskCmdrRail from '#lib/ask-cmdr/AskCmdrRail.svelte'
    import BulkRenameReviewDialog from '#lib/ask-cmdr/BulkRenameReviewDialog.svelte'
    import { askCmdrState, closeRail } from '#lib/ask-cmdr/ask-cmdr-trigger.svelte.js'
    import { cancelRenameReview } from '#lib/ask-cmdr/ask-cmdr-rename-review.svelte.js'
    import DialogBoundary from '#lib/ui/boundary/DialogBoundary.svelte'
    import { cancelConflictPrompt } from '#lib/file-operations/operation-conflict.svelte.js'
    import { cancelSourcesGonePrompt } from '#lib/file-operations/sources-gone.svelte.js'
    import { cancelLockedSourcesPrompt } from '#lib/file-operations/locked-sources.svelte.js'
    import { dismissUndatedOriginals } from '#lib/file-operations/undated-originals.svelte.js'
    import { cancelUnopenableArchivePrompt } from '#lib/file-operations/unopenable-archive.svelte.js'
    import { canSearchVolume } from '#lib/search/can-search.js'
    import { goToPath } from '#lib/go-to-path/go-to-path.js'
    import {
        getFocusedPaneAddress,
        getFocusedPaneVolumeId,
        getFocusedPaneSearchScope,
        getFocusedPaneSearchTargetVolume,
    } from '#lib/file-explorer/pane/focused-pane-reads.js'
    import type { FileEntry } from '#lib/file-explorer/types.js'
    import { remoteEditState } from '#lib/remote-edit/remote-edit-state.svelte.js'
    import StatusCorner from '#lib/status-corner/StatusCorner.svelte'
    import OperationConflictDialog from '#lib/file-operations/OperationConflictDialog.svelte'
    import ToolAskHost from '#lib/tool-ask/ToolAskHost.svelte'
    import { abandonToolAsk } from '#lib/tool-ask/tool-ask.svelte.js'
    import OpenManyPrompt from '#lib/file-explorer/pane/opening/OpenManyPrompt.svelte'
    import { answerOpenMany } from '#lib/file-explorer/pane/opening/open-many-prompt.svelte.js'
    import SourcesGonePrompt from '#lib/file-operations/SourcesGonePrompt.svelte'
    import LockedSourcesPrompt from '#lib/file-operations/LockedSourcesPrompt.svelte'
    import UndatedOriginalsPrompt from '#lib/file-operations/UndatedOriginalsPrompt.svelte'
    import UnopenableArchivePrompt from '#lib/file-operations/UnopenableArchivePrompt.svelte'
    import StaleDriveDialog from '#lib/indexing/StaleDriveDialog.svelte'
    import { initPathLimits } from '#lib/utils/filename-validation.js'
    import { initShortcutDispatch, destroyShortcutDispatch } from '#lib/shortcuts/shortcut-dispatch.js'
    import { registerKnownDialogs } from '#lib/tauri-commands/index.js'
    import type {
        CommandDispatcher,
        CommandDispatchers,
        DialogsOnScreen,
        DispatchSource,
    } from './command-dispatch-context'
    import { navCommandForMouseButton } from './mouse-nav'
    import { shouldDropCrossSourceDuplicate } from './dispatch-dedup'
    import { resolveGlobalKeyAction, unclaimedDispatchWarning } from './global-keydown'
    import { exitFullScreenOnEscape, installEscapeStopClaims } from './escape-key'
    import { hasCapability, pageDrawsMenuBar, platformConventions } from '#lib/platform/index.js'
    import MainMenuBar from './MainMenuBar.svelte'
    import MainMenuButton from '#lib/ui/MainMenuButton.svelte'
    import { drawsBar, menuLayout, showsMainMenuButton } from '#lib/ui/command-menu/menu-layout.js'
    import { createMainMenus, pickMainMenuRow } from './main-menus.svelte'
    import { getMessage, tString } from '#lib/intl/messages.svelte.js'
    import { showMainOnMount } from './show-main-on-mount'
    import {
        type StartupGatesContext,
        completeOnboardingWizard,
        maybeOfferNudges,
        maybeRunWhatsNew,
        maybeShowOldMacosNotice,
        openOnboardingFromMenuOrPalette,
        resolveOnboardingMount,
    } from './startup-gates'
    import {
        type WindowServicesContext,
        startEarlyWindowServices,
        startWindowServices,
    } from './window-services'
    import { createMountScope } from '#lib/utils/mount-scope.js'
    import { SOFT_DIALOG_REGISTRY } from '#lib/ui/dialog-registry.js'
    import { isAnySoftDialogOpen, isAnySoftDialogOpenBesides } from '#lib/ui/open-dialogs.svelte.js'
    import { setOnboardingShowing } from '#lib/updates/updater.svelte.js'
    import { setWizardShowingForSettingsLink } from '#lib/settings/settings-link.js'
    import { setWizardShowingForDownloadNotice } from '#lib/onboarding/local-download-notice.js'
    import { initSystemStrings } from '#lib/system-strings.svelte.js'
    import {
        getShowFunctionKeyBar,
        getShowHiddenFiles,
        getShowMenuBar,
    } from '#lib/settings/reactive-settings.svelte.js'
    import { addToast } from '#lib/ui/toast/index.js'
    import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
    import {
        revealPathInBestPane,
        revealSearchResultInPane,
    } from '#lib/file-explorer/navigation/navigate-and-select.js'
    import type { PathTarget } from '#lib/ask-cmdr/ask-cmdr-tool-line.js'
    import {
        handleCommandExecute as dispatchCommand,
        type CommandDispatchContext,
    } from './command-dispatch'
    import { getAppLogger } from '#lib/logging/logger.js'
    import {
        initAppMode,
        getAppMode,
        isDevBuild,
        isE2eRun,
        decorateMainWindowTitle,
        type AppMode,
    } from '#lib/app-mode.js'
    import { createLicensingDialogs } from '#lib/licensing/licensing-dialogs.svelte.js'
    import type { ExplorerAPI } from './explorer-api'
    import type { SelectionAttachmentsRead } from '#lib/file-explorer/selection/selection-attachments-read.js'

    /**
     * Onboarding wizard visibility. The wizard owns the first-launch path: FDA, AI consent,
     * and the optional-settings step. Menu / palette re-entry opens the same wizard.
     * `CMDR_FORCE_ONBOARDING=1` overrides every gate and opens the wizard regardless of
     * persisted state.
     */
    let showOnboarding = $state(false)
    let showApp = $state(false)
    /**
     * The macOS version to name in the best-effort notice ('10.15', '11'), or
     * `null` when there's nothing to say. Set once per machine by
     * `maybeShowOldMacosNotice`; the button clears it and the setting keeps it
     * cleared on every later launch.
     */
    let oldMacosNoticeVersion = $state<string | null>(null)
    const licensing = createLicensingDialogs()
    let showCommandPalette = $state(false)
    let showSearchDialog = $state(false)
    let showGoToPathDialog = $state(false)
    /**
     * Selection dialog state. `'add'` opens "Select files…", `'remove'` opens
     * "Deselect files…", `null` closes. The entries + cursor snapshot is captured
     * once when we flip from `null` to a non-null value.
     *
     * `$state.raw`: the snapshot is the focused pane's WHOLE listing, replaced wholesale and
     * never mutated. A deep `$state` proxy wraps every entry the matcher touches, which made a
     * match pass over 100,000 entries ~30x slower (425 ms vs 14 ms, measured in Vitest), on
     * every auto-applied keystroke.
     */
    let showSelectionDialog = $state<'add' | 'remove' | null>(null)
    let multiRenameSession = $state.raw<MultiRenameOpened | null>(null)
    let openingMultiRename = false
    const multiRenameLog = getAppLogger('multiRename')
    let selectionDialogSnapshot = $state.raw<{
        entries: FileEntry[]
        cursorIndex: number
        isSnapshotPane: boolean
    } | null>(null)
    let explorerRef: ExplorerAPI | undefined = $state()
    /** Ask Cmdr's "Ask about selection" reads the focused pane; with no explorer, nothing attaches. */
    function readSelectionAttachments(): Promise<SelectionAttachmentsRead> {
        return explorerRef?.readSelectionAttachments() ?? Promise.resolve({ kind: 'refs', refs: [], leftOut: 0 })
    }
    /** An Ask Cmdr tool line's path link, or an AI suggestion's row, shows its folder or file in the best pane. */
    async function revealInPanes(target: PathTarget): Promise<void> {
        if (explorerRef) await revealPathInBestPane(explorerRef, target)
    }
    const windowTitle = $derived(licensing.isPersonalUse ? getMessage('licensing.windowTitle.personalUse') : 'Cmdr')
    let appMode = $state<AppMode>(getAppMode())
    const showFunctionKeyBar = $derived(getShowFunctionKeyBar())

    /**
     * Where the menus live (`#lib/ui/command-menu/menu-layout.ts`): macOS's system bar, the bar,
     * the bar hidden until Alt (Windows), or the main-menu button at the end of the tab row.
     */
    const menuChrome = $derived(menuLayout(platformConventions(), getShowMenuBar()))
    /** The bar's rows off macOS, which the bar and the main-menu button both draw. */
    const mainMenus = pageDrawsMenuBar() ? createMainMenus() : null

    /** The status corner's FDA badge opens onboarding at its Full Disk Access step. */
    function openOnboardingFromCorner(): void {
        void openOnboardingFromMenuOrPalette(startupGatesCtx, 'menu')
    }

    /**
     * Every teardown `onMount` starts, disposed by `onDestroy`. `onMount` is async, so the page
     * can unmount while it's parked on an await (a route change mid-startup); anything it starts
     * after that checks `isDisposed()` first or registers into this scope, which stops it on the
     * spot. Without it, a remount stacked a second set of window listeners and every menu
     * command ran twice.
     */
    const mountScope = createMountScope()

    /** Adds a document listener for the page's lifetime, its removal handed to `mountScope`. */
    function listenOnDocument<K extends keyof DocumentEventMap>(
        type: K,
        handler: (event: DocumentEventMap[K]) => void,
        capture = false,
    ): void {
        document.addEventListener(type, handler, capture)
        mountScope.add(() => {
            document.removeEventListener(type, handler, capture)
        })
    }

    /** Opens the debug window (dev mode only) */
    async function openDebugWindow() {
        try {
            const { openDebugWindow: open } = await import('#lib/debug/debug-window.js')
            await open()
        } catch (error) {
            // eslint-disable-next-line no-console -- Debug window is dev-only
            console.error('Failed to open debug window:', error)
        }
    }

    /**
     * Explorer-owned overlays that should suppress centralized dispatch: a
     * confirmation dialog, an active inline rename, OR a header menu (the volume
     * switcher or the favorites menu, which hosts the inline favorite-rename input;
     * both are a focusable list, so while one is open pane/global shortcuts must not
     * fire — text-editing keys reach the textbox instead — Fix E).
     */
    function isExplorerOverlayOpen(): boolean {
        if (remoteEditState.listOpen) return true
        if (!explorerRef) return false
        return explorerRef.isConfirmationDialogOpen() || explorerRef.isRenaming() || explorerRef.isHeaderMenuOpen()
    }

    /**
     * Whether the page-drawn bar goes inert: under every dialog, overlay, and the palette, but NOT
     * over the inline rename, where a native bar stays live too. Its Edit rows then reach the name
     * field (the bar leaves focus in it, `MenuBarController.fieldHolder`), and the dialog gate
     * still refuses every file command while the rename is up. Regression anchor (review of
     * #1271): an inert bar sent the click to the header, which the rename read as a click away.
     */
    function menuBarInert(): boolean {
        if (showCommandPalette || isAnySoftDialogOpenBesides('rename')) return true
        if (!explorerRef) return false
        return explorerRef.isConfirmationDialogOpen() || explorerRef.isHeaderMenuOpen()
    }

    /**
     * What's on screen that a command could land behind, read by the dispatch core's dialog
     * gate (`dialog-command-gate.ts`) and the keydown resolver, so a bare-key Tier 1 binding
     * (Tab, Space, F5, Insert) and a native-menu accelerator (⌘W, ⌘K) both stay inert
     * behind a dialog.
     *
     * The INVENTORY is `#lib/ui/open-dialogs.svelte`, exhaustive by construction because
     * every soft dialog registers from its own mount/destroy pair. ❌ Never go back to
     * naming dialogs here: the hand-written list this replaced missed most of the ~35
     * dialogs the main window renders, and each miss let Tab reach `pane.switch` behind
     * the dialog, whose `preventDefault` then froze focus where it stood.
     *
     * The other arms are the things that are NOT soft dialogs and so register nowhere: the
     * explorer's own overlays (inline rename, the volume chooser, a confirmation), and the
     * command palette, which is its own overlay rather than a `ModalDialog`
     * (`#lib/dialog-gallery/gallery-registry.ts` § `UNREGISTERED_OVERLAY_ENTRIES` is the
     * standing list of those two). The palette is reported apart because it never stands in
     * the way of its own rows.
     *
     * No same-tick guard is needed here, unlike `#lib/file-explorer/pane/dialogs/dialog-state.svelte.ts`:
     * every dispatch starts in an event handler (keydown, a menu event, a click), so a
     * `show* = true` set in an earlier turn has long since mounted and registered.
     */
    function dialogsOnScreen(): DialogsOnScreen {
        return { dialogOpen: isAnySoftDialogOpen() || isExplorerOverlayOpen(), paletteOpen: showCommandPalette }
    }

    /**
     * Global keyboard handler for app-level shortcuts. The decision is
     * `global-keydown.ts`'s (pure, unit-tested); this only runs the side effects.
     */
    function handleGlobalKeyDown(e: KeyboardEvent): void {
        const action = resolveGlobalKeyAction(e, dialogsOnScreen())
        switch (action.kind) {
            case 'dispatch': {
                // An alarm, not a guard: the dispatch below still runs. A key that got
                // here with its default already prevented is one a local handler acted
                // on without claiming, so the command is about to run twice — silently,
                // because both ends land in the same place. Dev and E2E runs only; the
                // check costs one boolean read on the road every keypress takes.
                if (isDevBuild() || isE2eRun()) {
                    const warning = unclaimedDispatchWarning(e, action.commandId)
                    if (warning) dispatchLog.warn(warning)
                }
                e.preventDefault()
                e.stopPropagation()
                void dispatchers.keyboard(action.commandId)
                break
            }
            case 'heldRepeat':
                e.preventDefault()
                e.stopPropagation()
                // Noted as the keyboard's half, so the menu's twin of this same repeat is dropped too.
                shouldDropCrossSourceDuplicate(action.commandId, 'keyboard')
                break
            case 'openDebugWindow':
                e.preventDefault()
                void openDebugWindow()
                break
            case 'suppress':
                e.preventDefault()
                break
            case 'unusedEscape':
                e.preventDefault()
                void exitFullScreenOnEscape()
                break
            case 'ignore':
                break
        }
    }

    function handleQuickLookCloseKey(e: KeyboardEvent): void {
        if (!shouldCloseFromMainWindowKey(e, dialogsOnScreen())) return
        closeFromMainWindowKey()
        e.preventDefault()
        e.stopPropagation()
    }

    /**
     * Suppresses WKWebView's built-in page back / forward on a mouse's X1/X2 side
     * buttons. We drive pane history from `mouseup` instead (`handleGlobalMouseUp`);
     * without this, the webview would also walk the SPA's own history. Suppressing on
     * `mousedown` is what cancels the default nav, so it can't move alongside the
     * `mouseup` dispatch.
     */
    function handleGlobalMouseDown(e: MouseEvent): void {
        if (navCommandForMouseButton(e.button)) {
            e.preventDefault()
        }
    }

    /**
     * Global handler for a mouse's dedicated back / forward side buttons (issue #31):
     * dispatch `nav.back` / `nav.forward` through the same command bus as the `⌘[` /
     * `⌘]` shortcuts, down the mouse's own road: the cross-source dedup leaves it alone (a
     * mouse button has no native-menu twin to double-fire), and the dispatch core's dialog
     * gate keeps the buttons inert while a dialog or overlay is up.
     */
    function handleGlobalMouseUp(e: MouseEvent): void {
        const commandId = navCommandForMouseButton(e.button)
        if (!commandId) return
        e.preventDefault()
        e.stopPropagation()
        void dispatchers.mouse(commandId)
    }

    /**
     * Flips the wizard's visibility. The updater, the local-AI download notice, and settings
     * links each read their own mirror of the flag (to hold back while onboarding is up),
     * so all of them always move together; every wizard open and close goes through here.
     */
    function setOnboardingVisible(visible: boolean): void {
        showOnboarding = visible
        setOnboardingShowing(visible)
        setWizardShowingForDownloadNotice(visible)
        setWizardShowingForSettingsLink(visible)
    }

    /**
     * Context for the extracted `startup-gates.ts` decisions (what the user sees on
     * launch): setters for the `$state` they flip, live getters for the flags they
     * read. See that module for the onboarding truth table.
     */
    const startupGatesCtx: StartupGatesContext = {
        setOnboardingVisible,
        isOnboardingVisible: () => showOnboarding,
        showApp: () => {
            showApp = true
        },
        isOtherStartupModalOpen: () => licensing.startupModalOpen,
        showOldMacosNotice: (versionLabel: string) => {
            oldMacosNoticeVersion = versionLabel
        },
    }

    onMount(async () => {
        // Hide loading screen
        const loadingScreen = document.getElementById('loading-screen')
        if (loadingScreen) {
            loadingScreen.style.display = 'none'
        }

        // The page-drawn menus follow the backend's bar for the window's life.
        if (mainMenus) mountScope.add(mainMenus.start())

        // Resolve dev/E2E/prod mode before anything opens child windows so the
        // Settings and Viewer titles can be decorated at creation time.
        appMode = await initAppMode()

        // Fetch platform-specific path limits (non-blocking, macOS defaults until resolved)
        void initPathLimits()

        // Answer the Full Disk Access question for the status corner's badge and for the extra
        // paragraph error messages add when a refusal is the kind FDA explains. Quiet probe,
        // so it never raises a TCC popup of its own.
        void refreshFdaStatus()

        // Register known dialog types with backend (for MCP "available dialogs" resource,
        // and for the gate that refuses an MCP file operation while a dialog is up)
        void registerKnownDialogs(SOFT_DIALOG_REGISTRY)

        // The window's fire-and-forget subscriptions, up before the awaits below can
        // delay them (`window-services.ts` § Two start phases). Not once the page is gone:
        // they're window-wide singletons, so a late start would land on the next mount's.
        if (mountScope.isDisposed()) return
        startEarlyWindowServices(mountScope)

        // Its dialog lives in the layout, which can't see the palette or the panes' overlays.
        mountScope.add(watchOverlaysForUpdateQuestion(() => showCommandPalette || isExplorerOverlayOpen()))

        // Before the first read, so no change slips between the two.
        mountScope.add(await licensing.followLicense())
        await licensing.load()

        // Hydrate localized macOS pane labels so the FDA onboarding modal
        // shows them in the same language the user sees in System Settings.
        await initSystemStrings()

        await resolveOnboardingMount(startupGatesCtx)

        // The page may have unmounted during the awaits above. Everything below is the
        // window's to start, so a gone page starts none of it (`mountScope`).
        if (mountScope.isDisposed()) return

        // The best-effort notice for a Mac below the supported floor. Fire-and-forget:
        // it costs an IPC round trip, it's a once-per-machine cosmetic heads-up, and
        // nothing below it depends on the answer.
        void maybeShowOldMacosNotice(startupGatesCtx)

        // Automatic "What's new" post-update check. Runs after onboarding resolves so it can
        // see whether the wizard is up; if it is (or another startup modal), the check waits
        // and re-attempts on `handleWizardComplete`.
        void maybeRunWhatsNew(startupGatesCtx)

        // The two once-ever offers: "Show in Finder", then the Dock. Fire-and-forget: they cost
        // two IPC round trips only on a Mac that hasn't been asked yet, and nothing below waits
        // on them. Re-attempted on `handleWizardComplete` if the wizard was up.
        void maybeOfferNudges(startupGatesCtx)

        // Show the window once the webview has actually painted (avoids a blank-window race); fire-and-forget.
        void showMainOnMount()

        // Initialize centralized shortcut dispatch and global keyboard/context menu
        // handlers. These must be registered BEFORE `startWindowServices()` because
        // that call may throw in non-Tauri environments (e.g. Playwright smoke tests).
        initShortcutDispatch()
        mountScope.add(destroyShortcutDispatch)

        listenOnDocument('keydown', handleGlobalKeyDown)
        mountScope.add(installEscapeStopClaims())
        listenOnDocument('keydown', handleQuickLookCloseKey, true)
        listenOnDocument('mousedown', handleGlobalMouseDown)
        listenOnDocument('mouseup', handleGlobalMouseUp)

        // The listeners and stores that need the explorer handle and the command bus.
        await startWindowServices(mountScope, windowServicesCtx)
        if (mountScope.isDisposed()) return

        // Wait for Svelte to flush any pending DOM updates so DualPaneExplorer
        // (which renders when `showApp=true`) is in the DOM before we look for
        // it. Without this, the query below would miss the element on first
        // mount, and on remounts (e.g. navigating back from /settings) we'd
        // race the new render.
        await tick()

        // Mark the explorer as ready for E2E tests. This is a deterministic
        // signal that replaces the previous static 100 ms cushion in
        // `ensureAppReady`. By the time we set this, both the document-level
        // `keydown` listener and all MCP / dialog listeners are wired up, so
        // F-keys dispatched immediately after will reach their handlers.
        // The element is absent when showApp=false (FDA prompt path), but
        // E2E fixtures always grant FDA, so it will be there in tests.
        const explorer = document.querySelector('.dual-pane-explorer')
        if (explorer instanceof HTMLElement) {
            explorer.dataset.appReady = 'true'
        }
    })

    onDestroy(() => {
        mountScope.dispose()
    })

    /**
     * Wizard finished. Reached when the user clicks "Finish" on the last step (per-step
     * persistence is wired inside each `Step*.svelte`). `completeOnboardingWizard()` persists
     * `isOnboarded: true` (so the deferred update toast can fire and we stop re-opening the
     * wizard on next launch) and spends the upgrade nudge, since this person saw every option.
     */
    function handleWizardComplete() {
        setOnboardingVisible(false)
        // The wizard is where someone goes to grant FDA, so re-probe on the way out: the badge
        // must disappear the moment it's earned, without waiting for a relaunch.
        void refreshFdaStatus()
        void completeOnboardingWizard()
        // Re-attempt the "What's new" check now that onboarding is closed: a popup that
        // `wait`ed on the wizard can show on this pass (matches the update-toast re-attempt).
        void maybeRunWhatsNew(startupGatesCtx)
        // Same for the two offers, so someone finishing onboarding on the day one of them
        // comes due isn't quietly skipped. `completeOnboardingWizard` sets the flag
        // synchronously, so this pass sees it.
        void maybeOfferNudges(startupGatesCtx)
    }

    function closeOldMacosNotice() {
        oldMacosNoticeVersion = null
    }

    function handleCommandPaletteClose() {
        showCommandPalette = false
    }

    function handleSearchDialogClose() {
        showSearchDialog = false
    }

    /** The search dialog threw: close it AND forget its session, or the next ⌘F renders the same state and throws again. */
    function handleSearchDialogCrash() {
        resetSearchAfterCrash()
        showSearchDialog = false
    }

    function handleGoToPathDialogClose() {
        showGoToPathDialog = false
        explorerRef?.refocus()
    }

    /** Resolve + jump for the Go-to-path dialog, in the focused pane. */
    function handleGoToPath(input: string, readAs: GoToText) {
        return goToPath(explorerRef, input, readAs)
    }

    /** What the focused pane shows, for the Go-to-path dialog to match a name against. */
    function getFocusedPaneRows(): PaneRows | null {
        const listingId = explorerRef?.getPaneListingId(explorerRef.getFocusedPane())
        return listingId ? { listingId, volumeId: getFocusedPaneVolumeId(), includeHidden: getShowHiddenFiles() } : null
    }

    /**
     * "Search files for…" in the Go-to-path dialog: a fresh file search for `text` over the whole
     * drive. ❗ With the drive's root as its scope: an empty one means the current folder.
     */
    function handleGoToPathSearchFiles(text: string) {
        showGoToPathDialog = false
        const scope = getFocusedPaneSearchScope().volumeRoot
        clearSearchState()
        applySearchPrefill({ query: text, mode: 'filename', scope, autoRun: true })
        showSearchDialog = true
    }

    /**
     * Opens or closes the Selection dialog. On open, snapshot the focused pane's
     * entries + cursor so the dialog has a stable list to match against per the
     * plan's G15 contract.
     */
    async function setSelectionDialog(mode: 'add' | 'remove' | null): Promise<void> {
        if (mode === null) {
            showSelectionDialog = null
            selectionDialogSnapshot = null
            return
        }
        if (showSelectionDialog === mode) return // Already open.
        if (!explorerRef) return
        const snap = await explorerRef.getFocusedPaneEntries()
        selectionDialogSnapshot = snap
        showSelectionDialog = mode
    }

    /**
     * Opens the Multi-Rename Tool on the focused pane (⌃M): the backend resolves the
     * selection, or the file under the cursor, into its files once, here. A read-only
     * pane (an archive, the `.git` portal, a share list) refuses with F2's alert before any session
     * opens. `resolveMultiRenameTarget` answers `null` when there's nothing to open,
     * and says why; rows the listing moved past wait to settle, as F5 waits.
     */
    async function openMultiRename(waiting: WaitingPress): Promise<boolean> {
        if (multiRenameSession || openingMultiRename || !explorerRef) return false
        if (explorerRef.refuseMultiRename()) return false
        const explorer = explorerRef
        openingMultiRename = true
        try {
            const opened = await openForPress(
                waiting,
                () => explorer.resolveMultiRenameTarget(),
                (target) =>
                    openMultiRenameSession(
                        target.listingId,
                        getShowHiddenFiles(),
                        target.selectedIndices,
                        target.expectedSequence,
                    ),
                (session) => void endMultiRenameSession(session.sessionId),
            )
            if (!opened) return false
            if (opened.ok) {
                multiRenameSession = opened.value
                retireNextStepToast('multi-rename-refused')
                return true
            }
            multiRenameLog.warn("couldn't open Multi-Rename: {reason}", { reason: opened.error.type })
            if (opened.error.type === 'selectionChanged') {
                addToast(tString('multiRename.selectionChanged'), {
                    level: 'warn',
                    ...nextStepToast('multi-rename-refused'),
                })
            }
            return false
        } finally {
            openingMultiRename = false
        }
    }

    function closeMultiRename(): void {
        if (multiRenameSession) void endMultiRenameSession(multiRenameSession.sessionId)
        multiRenameSession = null
        void Promise.resolve().then(() => {
            explorerRef?.refocus()
        })
    }

    function handleMultiRenameUndoStarted(run: MultiRenameRun): void {
        addToast(tString('multiRename.undoStarted', { count: run.renaming }), { level: 'info' })
        closeMultiRename()
    }

    function handleMultiRenameApplied(started: MultiRenameStarted): void {
        addToast(tString('multiRename.started', { count: started.renaming }), { level: 'info' })
        // A batch that ran as a move (a rename that copies, on S3) can't swap names.
        if (started.swapsLeftOut > 0) {
            addToast(tString('multiRename.swapsSkipped', { count: started.swapsLeftOut }), {
                level: 'warn',
                ...nextStepToast('multi-rename-swaps-skipped'),
            })
        }
        closeMultiRename()
    }

    function handleSelectionDialogClose() {
        showSelectionDialog = null
        selectionDialogSnapshot = null
        // Return focus to the pane so subsequent keystrokes land there.
        void Promise.resolve().then(() => {
            explorerRef?.refocus()
        })
    }

    function handleSelectionCommit(indices: number[], mode: 'add' | 'remove') {
        explorerRef?.applyIndicesToFocusedPane(indices, mode)
    }

    function handleSearchNavigate(path: string) {
        showSearchDialog = false
        // Reveal the result's file in the focused pane: the shared edge helper
        // resolves the parent dir's volume (the index isn't scoped to the pane's
        // volume), navigates there, then moves the cursor onto the file.
        const explorer = explorerRef
        if (!explorer) return
        void revealSearchResultInPane(explorer, explorer.getFocusedPane(), path)
    }

    /**
     * "Open in pane" handler from SearchDialog. The dialog has already stored
     * the snapshot and pinned the "last attempt" ref; we route the focused pane to
     * the search-results virtual volume. `openSearchSnapshotInPane` flows through
     * `navigate({ to: { snapshot } })` so new-tab-on-pinned, focus, and history
     * push all apply uniformly — and `pushHistoryEntry` increments the snapshot
     * refcount.
     */
    function handleOpenSearchInPane(snapshotId: string, options: { inPlace: boolean }) {
        const pane = explorerRef?.getFocusedPane() ?? 'left'
        explorerRef?.openSearchSnapshotInPane(snapshotId, pane, options)
        // R3 U8: pull keyboard focus back to the pane so the user can
        // immediately navigate / select / press F4 etc. without an extra
        // click. The dialog closes itself, but the OS's focus-restore lands
        // on the previously-focused element (often the dialog overlay
        // wrapper), not the pane. Calling `refocus()` puts the cursor where
        // the user expects it: on the pane that just got the snapshot.
        void Promise.resolve().then(() => {
            explorerRef?.refocus()
        })
    }

    /**
     * Command dispatch context: wires reactive state to the extracted dispatch function. Every
     * field but `source`, which each road's dispatcher adds (`dispatchers` below).
     */
    const commandDispatchCtx: Omit<CommandDispatchContext, 'source'> = {
        getExplorer: () => explorerRef,
        getDialogsOnScreen: dialogsOnScreen,
        dialogs: {
            showCommandPalette: (show: boolean) => {
                showCommandPalette = show
            },
            showSearchDialog: (show: boolean) => {
                if (show && showSearchDialog) return // Already open
                showSearchDialog = show
            },
            showGoToPathDialog: (show: boolean) => {
                // Idempotency guard: ⌘G's menu accelerator + JS keydown both
                // fire on macOS (see the plan's "Menu double-dispatch"). With
                // this guard, a double-fire opens the dialog exactly once.
                if (show && showGoToPathDialog) return // Already open
                showGoToPathDialog = show
            },
            showAboutWindow: licensing.setAbout,
            showLicenseKeyDialog: licensing.setLicenseKey,
            showSelectionDialog: (mode: 'add' | 'remove' | null) => {
                void setSelectionDialog(mode)
            },
            showMultiRename: (press: { byPerson: boolean }) => {
                void explorerRef?.runWaitingPress(press, openMultiRename)
            },
            showSynchronizeFolders: openSyncDialog,
            openOnboarding: () => openOnboardingFromMenuOrPalette(startupGatesCtx, 'menu'),
        },
    }

    const dispatchLog = getAppLogger('user-action')

    /**
     * The strict dispatcher for one road: a handler's rejection reaches the caller. Only the
     * MCP adapter keeps it. A few handlers reject on purpose so the adapter can report the
     * real outcome (`pane.refresh` does when a re-read outlives its wait).
     */
    function strictDispatcherFor(source: DispatchSource): CommandDispatcher {
        return async (commandId, ...args) => {
            await dispatchCommand(commandId, { ...commandDispatchCtx, source }, ...args)
        }
    }

    /**
     * A user gesture's dispatcher (key, palette row, F-key, menu item), which absorbs the
     * rejection. On a user gesture there's nobody to hand it to: the handler has already
     * said its piece in a toast, so the alternative is an unhandled rejection.
     */
    function gestureDispatcherFor(source: DispatchSource): CommandDispatcher {
        const dispatch = strictDispatcherFor(source)
        return async (commandId, ...args) => {
            try {
                await dispatch(commandId, ...args)
            } catch (e) {
                dispatchLog.debug('Command {commandId} rejected on a user gesture: {reason}', {
                    commandId,
                    reason: e,
                })
            }
        }
    }

    /**
     * One dispatcher per road a command comes in by, and each caller gets only its own, so
     * the dispatch core always knows where a command came from: the cross-source dedup and
     * the dialog gate both read it. The `Record` type makes a new road a compile error
     * until it's wired here.
     */
    const dispatchers: CommandDispatchers = {
        keyboard: gestureDispatcherFor('keyboard'),
        menu: gestureDispatcherFor('menu'),
        barClick: gestureDispatcherFor('barClick'),
        barKeyInTextField: gestureDispatcherFor('barKeyInTextField'),
        contextMenu: gestureDispatcherFor('contextMenu'),
        dock: gestureDispatcherFor('dock'),
        otherWindow: gestureDispatcherFor('otherWindow'),
        mouse: gestureDispatcherFor('mouse'),
        palette: gestureDispatcherFor('palette'),
        explorer: gestureDispatcherFor('explorer'),
        mcp: strictDispatcherFor('mcp'),
    }

    /**
     * Context for the extracted `window-services.ts` lifecycle: live getters for
     * reads, setter callbacks for writes, and the dispatch + whats-new callbacks
     * that stay component-owned (they touch reactive `$state`).
     */
    const windowServicesCtx: WindowServicesContext = {
        getExplorer: () => explorerRef,
        // One dispatcher per road; MCP's is the one that propagates a rejection (why: the interface).
        dispatchers,
        getDialogsOnScreen: dialogsOnScreen,
        dialogs: {
            setAboutWindow: licensing.setAbout,
        },
        maybeRunWhatsNew: (force: boolean) => maybeRunWhatsNew(startupGatesCtx, force),
    }
</script>

<div class="page-container">
    {#if hasCapability('overlayTitleBar')}
        <header
            class="title-bar"
            class:dev-mode={appMode === 'dev'}
            class:e2e-mode={appMode === 'e2e'}
            class:capture-mode={appMode === 'capture'}
            data-tauri-drag-region
        >
            <!-- Mark the text span as a drag region too. The header above
                 has `data-tauri-drag-region`, but Tauri's drag detection
                 looks for the attribute on the element under the cursor
                 (mousedown target) — without it on the span, mousedowns on
                 the title text don't initiate a window drag. -->
            <span class="title-text" data-tauri-drag-region>
                <!-- eslint-disable-next-line cmdr/no-raw-user-facing-string -- dev/E2E-only title-bar markers (incl. the worktree label), not shipped user copy; they only render under non-default app modes. -->
                {decorateMainWindowTitle(windowTitle, appMode)}
            </span>
        </header>
    {/if}

    {#if mainMenus && drawsBar(menuChrome)}
        <MainMenuBar menus={mainMenus.menus} inert={menuBarInert()} revealOnly={menuChrome === 'barOnAlt'} />
    {/if}

    <!-- The end of the right pane's tab row, where the main-menu button shows: the status corner,
         then the button (GNOME's main menu, or the stand-in for a bar the user hid). The corner
         joins the row's flow here, because floating over the window's corner it would cover the
         button (#1608). No rows, no button: the browser demo answers none. -->
    {#snippet tabRowEnd()}
        <StatusCorner placement="tabRow" onOpenOnboarding={openOnboardingFromCorner} />
        {#if mainMenus && mainMenus.menus.length > 0}
            <MainMenuButton
                menus={mainMenus.menus}
                onPick={pickMainMenuRow}
                label={tString('ui.mainMenu.label')}
                opensOnF10={menuChrome === 'mainMenu'}
                inert={menuBarInert()}
            />
        {/if}
    {/snippet}

    <main class="main-content">
        <!-- eslint-disable-next-line cmdr/no-raw-user-facing-string -- "Cmdr" is the brand name, never translated (style guide); a screen-reader-only app heading. -->
        <h1 class="sr-only">Cmdr</h1>
        <!-- Each dialog sits in its own `DialogBoundary`, ABOVE its `{#if}`: one that throws while
             rendering or closing closes alone, and the window stays. `onClose` takes it off screen;
             `cmdr/dialog-inside-boundary` keeps every dialog here wrapped. -->
        <DialogBoundary name="about" onClose={licensing.closeAbout}>
            {#if licensing.showAbout}
                <AboutWindow onClose={licensing.closeAbout} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="licenseKey" onClose={licensing.closeLicenseKey}>
            {#if licensing.showLicenseKey}
                <LicenseKeyDialog onClose={licensing.closeLicenseKey} onSuccess={licensing.licenseKeyAccepted} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="commandPalette" onClose={handleCommandPaletteClose}>
            {#if showCommandPalette}
                <CommandPalette onExecute={dispatchers.palette} onClose={handleCommandPaletteClose} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="search" onClose={handleSearchDialogCrash}>
            {#if showSearchDialog}
                <SearchDialog
                    onNavigate={handleSearchNavigate}
                    onClose={handleSearchDialogClose}
                    scopePresets={getFocusedPaneSearchScope()}
                    searchVolume={getFocusedPaneSearchTargetVolume()}
                    onShowAllInMainWindow={handleOpenSearchInPane}
                    onReopen={() => {
                        showSearchDialog = true
                    }}
                    onGrantFullDiskAccess={() => {
                        void openOnboardingFromMenuOrPalette(startupGatesCtx, 'palette')
                    }}
                />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="goToPath" onClose={handleGoToPathDialogClose}>
            {#if showGoToPathDialog}
                <GoToPathDialog
                    baseDir={getFocusedPaneAddress()}
                    getPaneRows={getFocusedPaneRows}
                    canSearchFiles={canSearchVolume(getFocusedPaneSearchTargetVolume().volumeId)}
                    onGo={handleGoToPath}
                    onCancel={handleGoToPathDialogClose}
                    onSearchFiles={handleGoToPathSearchFiles}
                />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="multiRename" onClose={closeMultiRename}>
            {#if multiRenameSession}
                <MultiRenameDialog
                    session={multiRenameSession}
                    onApplied={handleMultiRenameApplied}
                    onUndoStarted={handleMultiRenameUndoStarted}
                    onClose={closeMultiRename}
                />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="synchronizeFolders" onClose={closeSyncDialog}>
            {#if syncDialogState.request}<SyncDialog request={syncDialogState.request} host={explorerRef} />{/if}
        </DialogBoundary>

        <DialogBoundary name="selection" onClose={handleSelectionDialogClose}>
            {#if showSelectionDialog && selectionDialogSnapshot}
                <SelectionDialog
                    mode={showSelectionDialog}
                    entries={selectionDialogSnapshot.entries}
                    cursorIndex={selectionDialogSnapshot.cursorIndex}
                    isSnapshotPane={selectionDialogSnapshot.isSnapshotPane}
                    onCommit={handleSelectionCommit}
                    onClose={handleSelectionDialogClose}
                />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="expiration" onClose={licensing.closeExpired}>
            {#if licensing.showExpired}
                <ExpirationModal organizationName={licensing.expiredOrgName} expiredAt={licensing.expiredAt} onClose={licensing.closeExpired} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="commercialReminder" onClose={licensing.closeCommercialReminder}>
            {#if licensing.showCommercialReminder}
                <CommercialReminderModal onClose={licensing.closeCommercialReminder} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="whatsNew" onClose={closeWhatsNew}>
            {#if whatsNewState.open}
                <WhatsNewDialog />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="acknowledgements" onClose={closeAcknowledgements}>
            {#if acknowledgementsState.open}
                <AcknowledgementsDialog onClose={closeAcknowledgements} />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="operationLog" onClose={closeOperationLog}>
            {#if operationLogState.open}
                <OperationLogDialog />
            {/if}
        </DialogBoundary>

        <DialogBoundary name="suggestedOps" onClose={closeSuggestedOps}>
            {#if suggestedOpsState.open}
                <SuggestedOpsDialog revealPath={revealInPanes} />
            {/if}
        </DialogBoundary>

        <!-- Closing a broken wizard doesn't complete onboarding: it comes back on the next launch. -->
        <DialogBoundary
            name="onboarding"
            onClose={() => {
                setOnboardingVisible(false)
            }}
        >
            {#if showOnboarding}
                <OnboardingWizard onComplete={handleWizardComplete} />
            {/if}
        </DialogBoundary>

        <!-- `topmost`, and after the wizard in the markup: this lands over onboarding,
             which owns a full-screen overlay at `--z-modal`. The quit prompt is topmost
             too and renders later still (in `+layout.svelte`), so it keeps winning. -->
        <DialogBoundary name="oldMacos" onClose={closeOldMacosNotice}>
            {#if oldMacosNoticeVersion !== null}
                <AlertDialog
                    topmost
                    title={tString('main.oldMacos.title', { version: oldMacosNoticeVersion })}
                    message={tString('main.oldMacos.body')}
                    buttonText={tString('main.oldMacos.gotIt')}
                    onClose={closeOldMacosNotice}
                />
            {/if}
        </DialogBoundary>

        {#if showApp}
            <div class="explorer-rail-row">
                <DualPaneExplorer
                    bind:this={explorerRef}
                    onCommand={dispatchers.explorer}
                    tabRowEnd={showsMainMenuButton(menuChrome) ? tabRowEnd : undefined}
                />
                <!-- A broken rail closes with its own toast and reopens fine; the panes stay. -->
                <DialogBoundary
                    name="askCmdrRail"
                    onClose={closeRail}
                    closedMessage={tString('askCmdr.railBoundary.closedToast')}
                >
                    {#if askCmdrState.open}
                        <AskCmdrRail readSelection={readSelectionAttachments} revealPath={revealInPanes} />
                    {/if}
                </DialogBoundary>
            </div>
            <DialogBoundary name="bulkRenameReview" onClose={cancelRenameReview}>
                {#if askCmdrState.renameReview}
                    <BulkRenameReviewDialog />
                {/if}
            </DialogBoundary>
            {#if !showsMainMenuButton(menuChrome)}
                <StatusCorner onOpenOnboarding={openOnboardingFromCorner} />
            {/if}
            <!-- These four own their visibility. A remount starts the stale-drive one closed; the
                 other three hold a paused operation's question that nothing can answer once its
                 dialog breaks, so closing one cancels that operation (without rolling back). -->
            <DialogBoundary name="staleDrive">
                <StaleDriveDialog />
            </DialogBoundary>
            <DialogBoundary name="operationConflict" onClose={() => void cancelConflictPrompt(false)}>
                <OperationConflictDialog />
            </DialogBoundary>
            <DialogBoundary name="toolAsk" onClose={abandonToolAsk}>
                <ToolAskHost />
            </DialogBoundary>
            <DialogBoundary name="openManyFiles" onClose={() => { answerOpenMany(false) }}>
                <OpenManyPrompt />
            </DialogBoundary>
            <DialogBoundary name="sourcesGone" onClose={() => void cancelSourcesGonePrompt()}>
                <SourcesGonePrompt />
            </DialogBoundary>
            <DialogBoundary name="lockedSources" onClose={() => void cancelLockedSourcesPrompt()}>
                <LockedSourcesPrompt />
            </DialogBoundary>
            <DialogBoundary name="unopenableArchive" onClose={() => void cancelUnopenableArchivePrompt()}>
                <UnopenableArchivePrompt />
            </DialogBoundary>
            <DialogBoundary name="undatedOriginals" onClose={() => void dismissUndatedOriginals()}>
                <UndatedOriginalsPrompt />
            </DialogBoundary>
        {/if}

        {#if showApp}
            <FunctionKeyBar visible={showFunctionKeyBar} onCommand={dispatchers.explorer} />
        {/if}
    </main>
</div>

<style>
    .page-container {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-height: 0;
    }

    .title-bar {
        height: var(--titlebar-height);
        display: flex;
        align-items: center;
        justify-content: center;
        padding-top: var(--spacing-xxs);
        padding-right: var(--titlebar-status-corner-inset);
        background-color: var(--color-bg-secondary);
        flex-shrink: 0;
        position: relative;
    }

    /* As wide as the status corner on the other side, so the title sits in the window's middle. In a narrow window
       this gives way first, down to the window buttons, and only then the title. */
    .title-bar::before {
        content: '';
        flex: 0 1000 var(--titlebar-status-corner-inset);
        min-width: 78px;
    }

    /* Dev/E2E/capture mode title-bar tint at 25 % alpha — strong enough to read
       clearly as DEV / E2E / SCREENSHOT, light enough to leave the underlying
       title bar visible. */
    /*noinspection CssUnusedSymbol*/
    .title-bar.dev-mode::after {
        content: '';
        position: absolute;
        inset: 0;
        background-color: color-mix(in srgb, hotpink, transparent 75%);
        pointer-events: none;
    }

    /*noinspection CssUnusedSymbol*/
    .title-bar.e2e-mode::after {
        content: '';
        position: absolute;
        inset: 0;
        background-color: color-mix(in srgb, dodgerblue, transparent 75%);
        pointer-events: none;
    }

    /* Screenshot-capture runs: yellow, so a glance says "a capture is in flight,
       leave the machine alone" rather than "just another E2E run". `goldenrod`
       over plain `yellow`: at 25 % alpha a pure yellow washes out against the
       title bar and fights the white title text, while goldenrod stays clearly
       yellow AND keeps the text readable. */
    /*noinspection CssUnusedSymbol*/
    .title-bar.capture-mode::after {
        content: '';
        position: absolute;
        inset: 0;
        background-color: color-mix(in srgb, goldenrod, transparent 75%);
        pointer-events: none;
    }

    .title-text {
        flex: 0 1 auto;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        /* Capped at 1.5× base (12 → 18px) so the title text never outgrows the
         * fixed-height title bar. The compounded scale (system × user) can
         * push `--font-size-sm` higher than this; `min()` keeps the rendered
         * size within bounds while still scaling down at small text sizes. */
        font-size: min(var(--font-size-sm), 18px); /* allowed-typography: the title bar text is capped to the fixed bar height */
        color: var(--color-text-secondary); /* allowed-typography: pairs with the capped title size */
        font-weight: var(--font-weight-medium); /* allowed-typography: pairs with the capped title size */
    }

    .main-content {
        flex: 1;
        display: flex;
        flex-direction: column;
        overflow: hidden;
        min-height: 0;
    }

    /* Panes + the Ask Cmdr rail sit in a row; the panes take the remainder, the rail its
       fixed width. Opening the rail grows the whole window so the panes keep their size
       (see ask-cmdr/rail-window.ts); the panes only give up space when the window is capped
       at the screen width. Below ~900px the rail overlays the right pane (see AskCmdrRail). */
    .explorer-rail-row {
        display: flex;
        flex: 1;
        min-height: 0;
        min-width: 0;
        position: relative;
    }

    .explorer-rail-row > :global(.dual-pane-explorer) {
        flex: 1;
        width: auto;
        min-width: 0;
    }
</style>
