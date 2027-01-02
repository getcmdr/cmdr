/**
 * The demo's answers for every command that isn't a listing: what a fresh, licensed-for-personal-use
 * Cmdr on a Mac with no extras would say. Listing commands live in `listing.ts`, the volume list in
 * `volumes.ts`.
 */
import { asset } from '$app/paths'
import { refuse, refuseWith, type AnswerTable, type Payload, type VoidCommand } from './answer-types.js'
import type { ConfigureAiOutcome } from '#lib/tauri-commands/settings.js'
import { customShortcuts, restrictedWindowSettings } from './plugins.js'
import { sayDesktopOnly } from './browser-dialogs.js'
import { DEMO_HOME } from './demo-tree.js'

/** The bundled generic icon for an icon id: a folder for folder-ish ids (as `FileIcon.svelte` reads them), else a document. */
function genericIcon(iconId: string): string {
  const folder =
    iconId === 'dir' || iconId === 'symlink-dir' || iconId.startsWith('special:') || iconId.startsWith('path:')
  return asset(folder ? 'icons/default-folder.png' : 'icons/default-file.png')
}

const off = () => false
const on = () => true
const none = () => null
const nothing = () => undefined
const empty = () => []

/**
 * Commands outside the generated bindings (generic `<R: Runtime>` ones the wrappers in
 * `#lib/tauri-commands/` call through raw `invoke`), keyed by their snake_case wire name. Typed
 * against the wrapper's return type by hand, since no binding pins them.
 */
export const rawAnswers: Partial<Record<string, (payload: Payload) => unknown>> = {
  configure_ai: (): ConfigureAiOutcome => ({ secretStoreError: null }),
  // Copy path and its kin: text, which a page may write to the clipboard during the click.
  copy_to_clipboard: async (p): Promise<null> => {
    try {
      await navigator.clipboard.writeText(String(p.text))
    } catch (refusal) {
      // The browser said no (no focus, a frame without `clipboard-write`): a string, as Tauri rejects.
      refuseWith(`the browser refused the clipboard: ${String(refusal)}`)
    }
    return null
  },
  // Window syncs that return nothing (the wrappers in `app-state.ts` and `app.html`'s boot guard). The
  // menu-state pushes (`update_menu_context` too) aren't here: the menu bar's engine stores them
  // (`menu-engine.ts`), and an answer here would shadow it.
  show_main_window: nothing,
  set_ui_language: nothing,
  order_window_to_back: nothing,
}

/**
 * Fire-and-forget notices a demo session sends: settings pushed to the backend, menu and pane-state
 * syncs, telemetry, and logs. Nothing to do with them, so they're acknowledged without a log line.
 * `VoidCommand` proves each returns nothing; a command that starts returning a value drops out of
 * the type and needs a real answer.
 */
export const silentCommands = [
  'registerKnownDialogs',
  'setMainWindowVisible',
  'notifyDialogOpened',
  'notifyDialogClosed',
  'setServersViewShown',
  'batchFeLogs',
  'recordSettingsDefaults',
  'updateFileWatcherDebounce',
  'trackEvent',
  'recordCommandUse',
  'updateServiceResolveTimeout',
  'setErrorReportsEnabled',
  'setSecurityLogEnabled',
  'setFolderVisitsEnabled',
  'setShowVirtualGitPortal',
  // The archive extension lists' push: the demo keeps the built-in lists.
  'setArchiveExtensions',
  'setDiskSpaceSizeFormat',
  'updateFocusedPane',
  'unwatchVolumeSpace',
  'drainPendingReveals',
  'drainPendingSettingsLink',
  // Background mode: a page is never sent away, so there's no window to rebuild or close.
  'backgroundMainReady',
  'backgroundCloseSheetShown',
  'backgroundCloseSheetAnswered',
  'updateServicesSelection',
  'updatePaneTabs',
  'updateLeftPaneState',
  'updateRightPaneState',
  'recordBreadcrumb',
  'setChildWindowRect',
  // The swizzle's self-drag state: a page has no OS drag image to swap or badge to draw.
  'prepareSelfDragOverlay',
  'clearSelfDragOverlay',
  'setSelfDragResolvedOp',
  // Theme support and window materials feed the native fills, which a page doesn't have.
  'setThemeSupport',
  'setWindowMaterial',
] as const satisfies readonly VoidCommand[]

/** The demo's theme: the house look, always (no themes folder, no Rust to read one). */
const houseTheme = () => ({
  selection: 'cmdr',
  payload: null,
  problems: [],
  accentOverridden: false,
  appearanceOverridden: false,
})

export const appAnswers = {
  // Run mode and platform
  getAutomatedRun: () => 'none',
  isE2eMode: off,
  isForceOnboarding: off,
  getOsLocales: () => ({ ui: navigator.language, format: navigator.language }),
  getOsMajorVersion: () => 26,
  getSystemTextSizeMultiplier: () => 1,
  getAccentColor: () => ({ hex: '#007aff', fill: null }),
  getGlassTintAmount: none,
  getDisplayAccessibility: () => ({
    reduceTransparency: false,
    increaseContrast: false,
    differentiateWithoutColor: false,
    invertColors: false,
    showBorders: false,
    underlineAccessKeys: false,
  }),
  getLocalizedSystemStrings: () => ({
    systemSettings: 'System Settings',
    privacyAndSecurity: 'Privacy & Security',
    fullDiskAccess: 'Full Disk Access',
    filesAndFolders: 'Files and Folders',
    localNetwork: 'Local Network',
    appearance: 'Appearance',
    automation: 'Automation',
  }),
  getHomeFolder: () => DEMO_HOME,
  // The demo is POSIX: a native path is its own app text, as on macOS.
  appPathsFromNative: (payload) => (payload.paths as string[]).map((path) => ({ kind: 'app' as const, path })),
  // No macOS panel in a page to refuse: an empty pick is always the person's cancel.
  takeEmptyPickReason: () => 'cancelled',
  // The demo has one disk per volume: its own key, read at its root.
  watchVolumeSpace: (payload) => ({ key: payload.volumeId as string, root: payload.volumeRoot as string }),
  getPathLimits: () => ({ name: { max: 255, unit: 'utf16Units' }, path: { max: 1023, unit: 'bytes' } }),
  // The demo's one volume is in memory, which takes what POSIX takes.
  getNameRules: () => ({
    format: 'posix',
    windowsCharacters: 'allow',
    reservedNames: 'allow',
    nameLimit: { max: 255, unit: 'bytes' },
    pathLimit: null,
  }),
  // The demo's one volume is one in-memory filesystem: a move within it renames in place,
  // so the Move dialog skips the scan preview, as the desktop does on one disk.
  localMoveIsRename: on,
  getIsolatedStorePath: none,
  whatsNewDevOverride: none,
  // The viewer window's native-menu plumbing: a panel has no native menu to sync.
  viewerSetWordWrap: none,
  viewerSetSearchInputFocused: none,
  viewerSetHistoryState: none,
  viewerSetStepState: nothing,
  // Next file and Previous file: the demo's viewer panels don't step, so its Go menu greys them.
  viewerRegisterStepOrigin: nothing,
  viewerCanStep: () => ({ previous: false, next: false }),
  viewerStep: () => refuse('viewerStep', { kind: 'notStepping' }),
  // The viewer's shortcut read: the same store the main window's shortcuts live in.
  getRestrictedWindowShortcuts: customShortcuts,
  // The viewer's and queue's settings read: the same store, so they start on the seeded zoom and color too.
  getRestrictedWindowSettings: restrictedWindowSettings,

  // Permissions, license, and startup notices
  checkFullDiskAccess: on,
  checkFullDiskAccessQuiet: on,
  getLicenseStatus: () => ({ type: 'personal', showCommercialReminder: false }),
  needsLicenseValidation: off,
  getManagedLicenseState: none,
  // A page bundles no notices file, so the Acknowledgements link opens the one on GitHub.
  getThirdPartyNoticesPath: none,
  getUpdateTerms: none,
  getManagedPolicy: () => ({
    managed: false,
    usageStatsDisabled: false,
    reportsDisabled: false,
    securityLogRequired: false,
    smbEncryptionRequired: false,
    folderVisitsDisabled: false,
    agentAccessDisabled: false,
    // No updater in a browser: nothing to check for.
    updates: { kind: 'disabled' },
    ai: { mode: 'allowed', allowedCloudHosts: null },
    lockedSettings: [],
  }),
  getActiveTheme: houseTheme,
  reloadTheme: houseTheme,
  listThemes: () => ({
    entries: [
      {
        value: 'cmdr',
        source: 'house',
        name: null,
        fileName: null,
        builtIn: null,
        showFileName: false,
        status: 'clean',
      },
    ],
    problems: [],
  }),
  // The demo paints the house font only (`system`), and its engine keeps widths in memory: nothing to prune.
  pruneFontMetrics: () => 0,
  // The demo's ledger lives as long as the page, so no crash leaves it an item to bring back.
  takeRenamedItemsBack: empty,
  takeInterruptedJobs: () => [],
  takeStateRecoveries: empty,
  // The browser connects by its own proxy settings.
  takeRefusedProxy: none,
  takeLaunchSecurityNotices: empty,
  // Nothing in the demo writes a list to disk, so nothing is ever left unsaved.
  getUnsavedLists: empty,
  retryUnsavedList: () => ({ kind: 'nothing_pending' }),
  checkPendingCrashReport: none,
  getRestrictedPaths: empty,

  // Nudges and integrations with the rest of macOS: none apply in a browser
  getLaunchDayCount: () => 1,
  getRevealHandlerState: () => ({ state: { kind: 'notRegistered' }, blockedBy: null, installedByHomebrew: false }),
  getDockPinState: () => ({ kind: 'alreadyPinned' }),
  // A page can't be a login item, so "Open Cmdr at login" shows greyed with its reason.
  getOpenAtLogin: () => 'unavailable',
  // A page can't switch the visitor's keyboard; `unknown` keeps the F-keys offer quiet.
  getFunctionKeyMode: () => 'unknown',
  getFinderExtensionStatus: none,
  getCliCommandStatus: none,
  getWhatsNew: empty,
  updateCheckDueIn: () => Number.MAX_SAFE_INTEGER,
  askCmdrLegacyOptIn: () => 'notRecorded',

  // The pane's surroundings
  // macOS draws the live icons, and the demo can't ask it: every icon is the app's own bundled
  // generic folder or document (`static/icons/default-*.png`), under the demo's base path.
  getIcons: (p) => ({
    data: Object.fromEntries((p.iconIds as string[]).map((id) => [id, genericIcon(id)])),
    timedOut: false,
  }),
  getGitRepoInfo: () => ({ data: null, timedOut: false }),
  // A browser has no apps to open a file in: the app's own refusal for a platform without an opener.
  defaultAppName: none,
  openPath: () => refuse('openPath', { type: 'unsupported' }),
  // A page has no native alert with a checkbox: the app's own answer where none exists (Linux),
  // so it asks the plain question through `plugin:dialog|message` (`question-dialog.ts`) and
  // leaves the option unchecked.
  confirmWithCheckbox: () => ({ kind: 'unsupported' }),
  // A page can't quit its tab. The bar greys Quit (`menu.rs`); the palette's Quit (Windows and
  // Linux, where no app menu owns it) says so instead of doing nothing.
  quitApp: () => {
    sayDesktopOnly('ui.demoDesktopOnly.quit')
  },
  // Settings' "Open log file": a page has no file manager to show a log in.
  revealLogFile: () => sayDesktopOnly('ui.demoDesktopOnly.revealFolder'),
  // No visit history to feed: the demo has no frecency store.
  recordVisit: nothing,
  deleteAllFolderVisits: none,
  // A demo panel opens centered every time (`windows.ts`): no remembered rect.
  getChildWindowRect: none,
  // No Finder tags, packages, or custom folder icons on the demo volume. Folder stats
  // (`get_dir_stats*`) come from the engine's fold over the volume.
  enrichTags: () => ({ data: null, timedOut: false }),
  // Nothing reads tags on the demo volume, so no pane wants anything swept.
  setListingWants: none,
  enrichPackages: () => ({ data: null, timedOut: false }),
  getCustomFolderIconIds: () => ({ data: [], timedOut: false }),
  // Only an S3 transfer has a storage bill to estimate, and the demo has no S3.
  estimateOperationCost: () => [],
  // The delete dialog asks on every volume; with no S3, no bucket keeps versions.
  getS3BucketVersioning: () => null,
  // The in-memory volume's files hold nothing but their contents, so a copy loses none of them.
  findStreamLeftBehind: none,
  getVolumeIndexStatusById: (p) => ({
    volumeId: p.volumeId as string,
    enabled: false,
    freshness: null,
    failure: null,
    scanCompletedAt: null,
    scanDurationMs: null,
    coalescedSignalsSinceSweep: 0,
    unreadableLocations: 0,
    unreadableRetried: false,
    unreadableSettled: false,
    nextSweepDueAt: null,
    liveWatch: false,
    holdsIndexStorage: false,
  }),

  // Search (⌘F) is the WASM engine's (`crates/cmdr-demo/src/search.rs`); no cloud AI, so
  // the AI mode stays off as on a Mac with AI off.
  cloudAiConsentStatus: () => ({
    accepted: false,
    currentVersion: 4,
    acceptedVersion: null,
    acceptedAt: null,
    managed: null,
    changed: null,
  }),

  // Background subsystems the demo doesn't run
  startIndexingAfterFdaDecision: none,
  listNetworkHosts: empty,
  getNetworkDiscoveryState: () => 'idle',
  suggestedOpsList: empty,
  agentWakeStatus: () => ({ phase: { phase: 'idle' }, readiness: 'askCmdrOff', providerRefusing: false }),
  // The AI features need the app's local model or a provider key; a page has neither.
  getAiStatus: () => 'unavailable',
  getAiRuntimeStatus: () => ({
    serverState: 'notInstalled',
    unloadsInSecs: null,
    serverRunning: false,
    serverStarting: false,
    pid: null,
    port: null,
    modelInstalled: false,
    modelName: '',
    modelSizeBytes: 0,
    downloadSizeBytes: 0,
    downloadInProgress: false,
    localAiSupported: false,
    kvBytesPerToken: 0,
    baseOverheadBytes: 0,
  }),
  getBusyVolumeIds: empty,
  getEjectingVolumeIds: empty,
  getIndexStatus: () => ({
    initialized: false,
    scanning: false,
    coveredInPhases: false,
    walkedRoots: [],
    coveragePhase: null,
    entriesScanned: 0,
    dirsFound: 0,
    bytesScanned: 0,
    indexStatus: null,
    dbFileSize: null,
    volumeUsedBytes: null,
    scanRunKind: null,
    priorTotalEntries: null,
    priorScanDurationMs: null,
    leftAfterFindFilesMs: null,
    leftAfterSaveMs: null,
    leftAfterComputeMs: null,
    leftAfterCatchUpMs: null,
  }),
  mediaIndexVolumeState: () => ({
    enabled: false,
    indexing: false,
    enrichedCount: 0,
    qualifyingCount: null,
    networkOptIn: false,
    alwaysIndexed: false,
    paused: false,
    waitingForImportance: false,
    coveredQualifyingCount: null,
    keptCount: null,
    onlineOnlyCount: null,
  }),
  // The demo draws its own bar (`menu-bar.svelte.ts`), the page's one, so the app's in-page bars
  // get no rows: they draw nothing, and their windows fire no bar keys.
  getMenuBar: () => ({ revision: 1, menus: [] }),
  getViewerMenuBar: () => [],
} satisfies AnswerTable
