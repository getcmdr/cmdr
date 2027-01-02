// Re-export all modules: the one import path for backend communication, stable across any
// reshuffle of the sub-files below it.

// File listing (on-demand virtual scrolling API, sync status, font metrics)
export {
  listDirectoryStart,
  cancelListing,
  resortListing,
  setListingWants,
  getListingTags,
  setListingNameFilter,
  getFileRange,
  findFileIndex,
  findPathIndex,
  compareDirectories,
  countFolderSizes,
  cancelFolderSizeCount,
  findFileIndices,
  findFirstFuzzyMatch,
  getFileAt,
  getFileBeside,
  getArchiveSetFirstPart,
  probeSfxArchive,
  archiveWritability,
  cancelSfxProbe,
  getSelectionSnapshot,
  getSelectionEntries,
  getDeleteSelection,
  listDirectoryEnd,
  keepListingsAlive,
  setListingIncludeHidden,
  refreshListing,
  getListingStats,
  refreshListingIndexSizes,
  startDragPaths,
  prepareSelfDragOverlay,
  clearSelfDragOverlay,
  setSelfDragResolvedOperation,
  getPathLimits,
  getNameRules,
  findStreamLeftBehind,
  pathExists,
  pathExistsChecked,
  destinationExists,
  freeArchivePath,
  statPathsKinds,
  linkTargetIsDir,
  isPlainFolder,
  storedSpellings,
  editedDestination,
  createDirectory,
  createFile,
  getSyncStatus,
  storeFontMetrics,
  extendFontMetrics,
  hasFontMetrics,
  pruneFontMetrics,
  onListingOpening,
  onListingStalled,
  onListingProgress,
  onListingReadComplete,
  onListingComplete,
  onListingError,
  onListingCancelled,
  onListingRespelled,
  getBriefColumnTextWidths,
} from './file-listing'
// Streaming-listing event payload types, from the typed-events bindings via `file-listing.ts`.
export type { CompareDirectoriesMode, CompareDirectoriesResult } from './file-listing'
export { getHomeFolder } from './home-folder'
// Native path text (drops, pickers) crossed to app text: the one door (#1311).
export { onAppPathDragDrop, pickOneAsAppPath, chooseSaveTarget, takeEmptyPickReason } from './native-paths'
export type { AppPathDragDropEvent } from './native-paths'
export type {
  ListingOpeningEvent,
  ListingStalledEvent,
  ListingProgressEvent,
  ListingReadCompleteEvent,
  ListingCompleteEvent,
  ListingRespelledEvent,
  ListingErrorEvent,
  ListingCancelledEvent,
  ParentRowSwitch,
  TopFolderParent,
  DeleteSelection,
} from './file-listing'
// A listing read that found its listing gone, for the pane that shows it to re-list.
export { onListingGone, ListingLookupFailure, asListingLookupError } from './listing-gone'

export { getDebugLogPath } from './logging'

// File viewer (session management, search, seeking)
export {
  viewerOpen,
  viewerOpenAsText,
  viewerGetLines,
  viewerGetBytes,
  viewerRenderMarkdown,
  viewerAllowRemoteImages,
  viewerFollowMarkdownLink,
  asViewerError,
  viewerSearchStart,
  viewerSearchPoll,
  viewerSearchCancel,
  viewerByteSearchStart,
  viewerByteSearchPoll,
  viewerGetStatus,
  viewerClose,
  viewerSetWordWrap,
  viewerSetSearchInputFocused,
  viewerSetHistoryState,
  viewerRegisterStepOrigin,
  viewerCanStep,
  viewerStep,
  viewerSetStepState,
  showViewerContextMenu,
  viewerReadRange,
  viewerCancelRead,
  viewerWriteRangeToFile,
  viewerSetEncoding,
  viewerSetTailMode,
  viewerForwardEditActionToPage,
  viewerReload,
  viewerGetEncodingOptions,
  onViewerPullProgress,
  onViewerCloudDownload,
  onViewerMediaLoad,
} from './file-viewer'
export type {
  ViewerPullProgress,
  ViewerCanStep,
  ViewerCloudDownload,
  ViewerStepDirection,
  ViewerStepError,
  ChunkEnd,
  LineChunk,
  TotalRows,
  ViewerRow,
  BackendCapabilities,
  ViewerOpenResult,
  ViewerContentKind,
  MediaDimensions,
  ViewerSessionStatus,
  ViewerSearchMatch,
  ViewerSearchMode,
  ViewerSearchStatus,
  SearchPollResult,
  ByteQuery,
  ByteQueryProblem,
  ByteSearchPoll,
  ByteSearchStart,
  RangeEnd,
  RowText,
  SavedAs,
  ViewerError,
} from './file-viewer'

// Compare window (Compare by content)
export {
  asCompareError,
  compareClose,
  compareFindChange,
  compareGetBytePair,
  compareGetLines,
  compareGetSegments,
  compareOpen,
  compareRowOfLine,
  compareSetView,
  DEFAULT_COMPARE_VIEW,
  onCompareOpenProgress,
} from './file-compare'
export type {
  ByteVerdict,
  CompareAxis,
  CompareBytePair,
  CompareChangeTarget,
  CompareError,
  CompareFileInfo,
  CompareFold,
  CompareInput,
  CompareKind,
  CompareLayout,
  CompareLine,
  CompareLinesChunk,
  CompareMode,
  CompareOpenResult,
  CompareProgress,
  CompareRowOfLine,
  CompareSegment,
  CompareSegmentKind,
  CompareSegmentsChunk,
  CompareSide,
  CompareView,
  InlineRange,
  LineEnding,
  RowRange,
} from './file-compare'

// File actions (open, reveal, preview, context menu)
export {
  openFile,
  openFileIgnoringRules,
  viewInApp,
  openSelection,
  openExternalUrl,
  showFileContextMenu,
  showBreadcrumbContextMenu,
  showParentRowContextMenu,
  showInFinder,
  copyToClipboard,
  quickLookOpen,
  quickLookSetPath,
  quickLookClose,
  getInfo,
  GetInfoFailure,
  asGetInfoError,
  openInEditor,
  OpenInEditorFailure,
  asOpenInEditorError,
  OpenPathFailure,
  asOpenPathError,
  listTextEditors,
  listTerminalApps,
  openTerminalHere,
  terminalAppDisplayName,
  defaultAppName,
  retryOpenWith,
  OpenTerminalFailure,
  asOpenTerminalError,
  cloudMakeAvailableOffline,
  cloudRemoveDownload,
  googleDriveLinks,
  copyShareLink,
} from './file-actions'
export type {
  DriveItemLinks,
  EditorOpenOutcome,
  EditorOpenReport,
  GetInfoError,
  MenuAnchor,
  OpenInEditorError,
  OpenPathError,
  OpenSelectionReport,
  ClosedFile,
  StayedClosed,
  OpenTerminalError,
  OpenTerminalOutcome,
  PaneContextMenuFacts,
  RetryOpenWithError,
  RevealError,
  TerminalApp,
  TerminalAppList,
  TextEditorApp,
  TextEditorList,
} from './file-actions'

// Favorites (user-editable switcher favorites)
export {
  addFavorite,
  removeFavorite,
  renameFavorite,
  reorderFavorites,
  setFavoriteShortcut,
  setVolumeShortcut,
  stripFavoritePrefix,
  favoriteLocationId,
} from './favorites'

// Icons (fetching and cache management)
export {
  getIcons,
  getCustomFolderIconIds,
  refreshDirectoryIcons,
  clearExtensionIconCache,
  clearDirectoryIconCache,
} from './icons'
export type { CustomFolderIconId } from './icons'

// App state (MCP pane state, dialog tracking, menu context, window lifecycle)
export {
  updateLeftPaneState,
  updateRightPaneState,
  updateFocusedPane,
  updatePaneTabs,
  notifyDialogOpened,
  notifyDialogClosed,
  registerKnownDialogs,
  setFileOperationsBlocked,
  setCommandsRefusedOverDialog,
  updateMenuContext,
  updateServicesSelection,
  activateWindowMenu,
  syncMenuShowHidden,
  syncMenuShowMenuBar,
  updateAutoColumnWidthsMenu,
  updateVisibleColumnsMenu,
  updateViewModeMenu,
  updateSortMenu,
  showMainWindow,
  setMainWindowVisible,
  orderWindowToBack,
  updatePinTabMenu,
  updateSelectSameKindMenu,
  updateUndoTrashMenu,
  setReopenClosedTabEnabled,
  setCommandsUnavailableHere,
  getChildWindowRect,
  setChildWindowRect,
  closeChildWindow,
  raiseChildWindow,
  showChildWindow,
  updateMenuAccelerator,
  setUiLanguage,
} from './app-state'
export type { PaneFileEntry, PaneState, RequestedSort, SelectedRows, ServicesSelection } from './app-state'

// Shared IPC types (timeout-aware wrappers)
export type { TimedOut } from './ipc-types'

// Storage (volumes, space, permissions)
export {
  DEFAULT_VOLUME_ID,
  listVolumes,
  refreshVolumes,
  getDefaultVolumeId,
  resolvePathVolume,
  liveVolumePath,
  resolveLocation,
  getVolumeSpace,
  ejectAllOnDisk,
  ejectVolume,
  getBusyVolumeIds,
  getEjectingVolumeIds,
  onVolumesChanged,
  onVolumeUnmounted,
  onVolumeRootChanged,
  onServerPlaceMoved,
  onServerForgotten,
  onVolumesBusyChanged,
  onVolumesEjectingChanged,
  onVolumeConnectionChanged,
  onVolumeReconnectRequested,
  onVolumeContextAction,
  watchVolumeSpace,
  unwatchVolumeSpace,
  onVolumeSpaceChanged,
  onLowDiskSpace,
  setDiskSpaceThreshold,
  setDiskSpaceSizeFormat,
  setLowDiskSpaceConfig,
  setIndexPauseFreeSpacePercent,
  checkFullDiskAccess,
  checkFullDiskAccessQuiet,
  getRestrictedPaths,
  getMacosMajorVersion,
  openPrivacySettings,
  openSystemSettingsUrl,
  openLocalNetworkSettings,
  openAutomationSettings,
  openAppearanceSettings,
} from './storage'
export type { Location, PathVolumeResolution, ResolveLocationResult, SpaceInfo, VolumeContextAction } from './storage'

// Networking (SMB, keychain, mounting)
export {
  listNetworkHosts,
  getNetworkDiscoveryState,
  resolveNetworkHost,
  getKnownShareByName,
  updateKnownShare,
  getUsernameHint,
  allowSmbLinkTarget,
  forgetSmbLinkTarget,
  listSmbLinkConsents,
  saveSmbCredentials,
  deleteSmbCredentials,
  isUsingCredentialFileFallback,
  listSharesWithCredentials,
  mountNetworkShare,
  upgradeToSmbVolume,
  upgradeToSmbVolumeWithCredentials,
  systemHasSavedSmbPassword,
  upgradeToSmbVolumeUsingSavedPassword,
  systemSavedSmbAccount,
  listSharesWithSystemSavedPassword,
  getSmbDirectConnectionEnabled,
  setSmbDirectConnectionEnabled,
  allowSmbDirectConnection,
  type DirectConnectionSwitch,
  getSmbShareParent,
  shareParentFromWire,
  setSmbShareParentRow,
  type ShareParent,
  reconnectVolume,
  reconnectVolumeWithCredentials,
  rememberVolumeSignIn,
  getVolumeSignInState,
  disconnectSmbVolume,
  type SignInShape,
  type UpgradeResult,
  connectToServer,
  setSmbAccountPreference,
  smbHostHasMounts,
  onNetworkHostFound,
  onNetworkHostLost,
  onNetworkHostResolved,
  onNetworkDiscoveryStateChanged,
  onSmbFellBackToOsMount,
  onSmbOsMountNoticeWithdrawn,
  disconnectNetworkHost,
  noteNetworkAction,
  setServersViewShown,
  setNetworkEnabled,
} from './networking'

// Git browser commands and events
export {
  getGitRepoInfo,
  subscribeGitState,
  unsubscribeGitState,
  fillGitCommitCounts,
  countAllGitCommits,
  getGitStatusForPaths,
  onGitStateChanged,
} from './git'

// Write operations (copy, move, delete)
export {
  listen,
  startScanPreview,
  cancelScanPreview,
  onScanPreviewProgress,
  onScanPreviewComplete,
  onScanPreviewError,
  onScanPreviewCancelled,
  deleteFiles,
  trashFiles,
  trashRoutingForPaths,
  checkHiddenLinks,
  checkHomeFolderGuard,
  localMoveIsRename,
  cancelWriteOperation,
  resolveWriteConflict,
  retryConflictCompare,
  onWriteProgress,
  onWriteComplete,
  onWriteError,
  onWriteCancelled,
  onWriteSettled,
  onWriteConflict,
  onWriteConflictResolved,
  onWriteConflictCompareProgress,
  onWriteConflictCompared,
  onWriteSourceItemsDone,
  onLeftoversKept,
  onRenamedItemsBackQueued,
  takeRenamedItemsBack,
  onCutRestLeft,
  onPasteChecksPhone,
  onInterruptedJobsFound,
  takeInterruptedJobs,
} from './write-operations'
export type { Event, UnlistenFn } from './write-operations'

// Operation manager (queue window): list + pause/resume/cancel + reordering the
// line + dismissing a retained failure + the thin `operations-changed` membership/status event.
export {
  latestOperationProgress,
  listOperations,
  cancelOperation,
  cancelOperations,
  pauseOperation,
  resumeOperation,
  pauseAll,
  resumeAll,
  dismissFailedOperation,
  dismissAllFailedOperations,
  moveQueuedOperation,
  placeQueuedOperation,
  startQueuedOperationNow,
  retryFailedOperation,
  getKeptOperation,
  onOperationsChanged,
  onQueueSelectAll,
  onQueueRowContextAction,
  showQueueRowContextMenu,
  onWriteSourcesGone,
  continueWithoutGoneSources,
  onWriteLockedSources,
  answerLockedSources,
  onWriteUnopenableArchive,
  answerUnopenableArchive,
  answerUndatedOriginals,
} from './operations'
export type {
  LockedSourcesAnswer,
  LockedSourcesAnswerOutcome,
  OperationSnapshot,
  OperationsChanged,
  QueueMoveDirection,
  QueueMoveOutcome,
  QueueRowMenuAction,
  QueueRowMenuEntry,
  StartNowOutcome,
  RetryOutcome,
  SourcesGoneAnswerOutcome,
  UndatedOriginalsAnswer,
  UndatedOriginalsOutcome,
  UnopenableArchiveAnswer,
  UnopenableArchiveAnswerOutcome,
  WriteLockedSourcesEvent,
  WriteSourcesGoneEvent,
  WriteUnopenableArchiveEvent,
} from './operations'
// The live transfer tree's one window per call (progress dialog + queue).
export { getTransferTreeView, releaseTransferTree } from './operations'
export type {
  ProgressAxis,
  TransferTreeAncestor,
  TransferTreeAnswer,
  TransferTreeRow,
  TransferTreeView,
  TransferTreeViewError,
  TransferTreeViewRequest,
  TreeRowKind,
  TreeRowState,
  TreeWindow,
} from './operations'

// The quit gate: the backend holding an exit while operations run, and the
// dialog's three answers.
export {
  quitConfirm,
  quitCancel,
  quitAfterUploading,
  quitApp,
  relaunchApp,
  onQuitRequested,
  onQuitWaitsForUploads,
  onQuitCalledOff,
} from './quit'
export {
  onBackgroundCloseAsked,
  backgroundCloseSheetShown,
  backgroundCloseSheetAnswered,
  backgroundMainReady,
  getOpenAtLogin,
  setOpenAtLogin,
} from './background'
export type { LoginItemState } from './background'
export type { QuitAnswer, QuitRequested, UnsentEdit } from './quit'

// Network types
export type { ManualConnectResult } from './networking'

export type { StreamingListingStartResult } from '../file-explorer/types'

/** Which side of a named row `getFileBeside` reads. */
export type { RowBeside } from '#lib/ipc/bindings.js'

/** Which dialog a scan preview walks for (`startScanPreview`). */
export type { ScanPreviewPurpose } from '#lib/ipc/bindings.js'

/** Whether a transfer leaves OS junk files out (#314). */
export type { OsJunkFiles } from '#lib/ipc/bindings.js'

// Write + scan-preview event payload types, from typed events via `write-operations.ts`.
export type {
  TransferActivity,
  TransferWaitReason,
  WriteCancelledEvent,
  WriteCompleteEvent,
  WriteConflictEvent,
  WriteConflictResolvedEvent,
  WriteErrorEvent,
  WriteOperationConfig,
  WriteOperationError,
  WriteOperationStartResult,
  WriteProgressEvent,
  WriteSettledEvent,
  WriteSourceItemsDoneEvent,
  ProgressAtStop,
  ConflictId,
  ConflictResolutionOutcome,
  Initiator,
  ScanPreviewStartResult,
  ScanPreviewStart,
  ScanPreviewRefusal,
  ScanPreviewProgressEvent,
  ScanPreviewCompleteEvent,
  ScanPreviewErrorEvent,
  ScanPreviewCancelledEvent,
  CompressedSizeEstimate,
} from './write-operations'

// Analytics (feature events through the single backend path)
export { trackEvent, recordCommandUse, itemCountBucket } from './analytics'
// Launch-day ledger (on-device only; the gate for usage-gated hints)
export { getLaunchDayCount } from './usage'
// macOS Dock (whether Cmdr may be offered a tile, and putting it there)
export { getDockPinState, addCmdrToDock } from './dock'
// Standard F-keys while Cmdr is active (macOS)
export { getFunctionKeyMode, setStandardFunctionKeys } from './function-keys'
// Beta-tester signup (subscribes the contact email; sends NO install id)
export { betaSignup } from './beta-signup'
export type { BetaSignupResult } from './beta-signup'
export { sendFeedback, writeFeedbackLogsPreviewFile } from './feedback'
export type { SendFeedbackResult } from './feedback'

// What's new popup
export { getSecurityAdvisories, getWhatsNew, whatsNewDevOverride } from './whats-new'
export type { SecurityAdvisory, WhatsNewRelease, WhatsNewSection } from './whats-new'

export { getRecentOperationLogEntries, getOperationLogDetail, rollbackOperation, undoOperations } from './operation-log'
export type {
  OperationRow,
  OperationItemView,
  OperationLogDetail,
  OperationUndoOutcome,
  RollbackDispatch,
  SkipBreakdown,
  SkipReason,
  UndoReport,
} from './operation-log'

// Ask Cmdr chat rail
export {
  sendAskCmdrMessage,
  onAskCmdrTurn,
  cancelAskCmdr,
  keepGoingAskCmdr,
  applyBulkRename,
  BulkRenameFailure,
  preflightBulkRename,
  cancelBulkRenameCheck,
  cancelBulkRenameProposal,
  onBulkRenameCheckProgress,
  reviseBulkRenameRow,
  recordAskCmdrSlotChange,
  getAskCmdrConversation,
  askCmdrToolResult,
  listAskCmdrConversations,
  searchAskCmdrConversations,
  renameAskCmdrConversation,
  archiveAskCmdrConversation,
  resolveAskCmdrAttachments,
  askCmdrLegacyOptIn,
  askCmdrConversationCost,
  askCmdrCostSummary,
  askCmdrModelWindow,
  askCmdrSlotStatus,
  askCmdrMemoryFolder,
  askCmdrForgetMemory,
  agentWakeStatus,
  onAgentWakeStatus,
  onAgentWakeStaged,
} from './ask-cmdr'
export { getActivityPage, onActivityChanged } from './activity'
export { onSecurityNoticeRaised, takeLaunchSecurityNotices } from './security-notices'
export {
  onStateRecoveryQueued,
  onUnsavedListsChanged,
  retryUnsavedList,
  takeStateRecoveries,
  getUnsavedLists,
} from './state-recovery'
export { onRefusedProxyQueued, takeRefusedProxy } from './refused-proxy'
export type {
  BulkRenameCheckProgress,
  BulkRenameError,
  RenameStartError,
  WakeReadinessView,
  AskCmdrStreamEvent,
  AskCmdrTurn,
  AskCmdrSendOutcome,
  AskCmdrToolResult,
  AskCmdrErrorKind,
  AskCmdrUsage,
  StopReason,
  ConversationRow,
  ConversationDetailView,
  ConversationSearchHit,
  MessageView,
  MessageBlock,
  AttachmentRef,
  AttachmentKindView,
  LegacyAskCmdrOptIn,
  ConversationCost,
  CostSummary,
  ModelWindowView,
  NextCallPricing,
  ProviderReadiness,
  SlotStatus,
  RenameEvidence,
  RenameEvidenceCoverage,
  RenameEvidenceSource,
  RenameProposalRow,
  WakeDigestFolderView,
  WakeDigestRollupView,
  WakePlace,
  SnippetPart,
  ProposalDecision,
} from './ask-cmdr'

// Editing servers' files in other apps
export {
  acceptRemoteEditPlace,
  compareRemoteEdit,
  confirmPutBack,
  listRemoteEdits,
  onRemoteEditListRequested,
  onRemoteEditNotice,
  onRemoteEditOpenEnded,
  onRemoteEditsChanged,
  preparePutBack,
  resolveRemoteEditConflict,
  saveRemoteEditAsCopy,
  setRemoteEditAutoUpload,
  showRemoteEditOrphan,
  stopRemoteEdit,
  trashRemoteEditOrphan,
  uploadRemoteEditNow,
} from './remote-edit'

// Suggested ops (the review dialog's reads, and the rejection it records)
export {
  approveSuggestedGroup,
  approveSuggestedServer,
  listSuggestedOps,
  liveSuggestedOpFacts,
  onSuggestionsChanged,
  pageSuggestedOps,
  rejectSuggestedGroup,
} from './suggested-ops'
export type {
  ApprovalResultView,
  DestinationState,
  LiveFileState,
  OpSelection,
  RejectResultView,
  NewNameState,
  RunsAs,
  ServerApprovalResultView,
  SuggestionChange,
  SuggestionsChanged,
  SuggestedGroupView,
  SuggestedOpLiveFact,
  SuggestedOpLiveFactsAnswer,
  SuggestedOpPage,
  SuggestedOpsLiveFactsError,
  SuggestedOpView,
  SuggestedSweepView,
} from './suggested-ops'

// Crash reporter
export { checkPendingCrashReport, dismissCrashReport, sendCrashReport } from './crash-reporter'
export type { CrashReport } from './crash-reporter'

// Managed policy (MDM): what the organization locks, for the UI
export { getManagedPolicy, onManagedPolicyChanged } from './managed-policy'

// Error reporter (Flow A: user-initiated; Flow B: auto-send event)
export {
  prepareErrorReportPreview,
  sendErrorReport,
  saveErrorReportToDisk,
  onErrorReportAutoSent,
} from './error-reporter'
export type { PreviewPayload, BundleManifest, ActiveSettingsSnapshot } from './error-reporter'

// AI lifecycle events
export {
  onAiDownloadProgress,
  onAiStarting,
  onAiServerReady,
  onAiServerDown,
  onAiVerifying,
  onAiInstalling,
  onAiInstallComplete,
  onAiExtracting,
  cloudAiConsentStatus,
  acceptCloudAiConsent,
  revokeCloudAiConsent,
  cloudAiConsentRevokePendingChanged,
  onCloudAiConsentChanged,
} from './ai'
export type { CloudAiConsentStatus } from './ai'

// Appearance / system-environment (accent color, display accessibility, Liquid Glass tint, text-size, localized strings)
export {
  getAccentColor,
  getDisplayAccessibility,
  getShouldReduceTransparency,
  getGlassTintAmount,
  onGlassTintChanged,
  getSystemTextSizeMultiplier,
  getLocalizedSystemStrings,
  getOsLocales,
  onAccentColorChanged,
  onDisplayAccessibilityChanged,
  onSystemTextSizeChanged,
  onOsLocalesChanged,
} from './appearance'

// Custom themes: the applied theme, and the reports that gate native fills
export {
  getActiveTheme,
  setThemeSupport,
  setWindowMaterial,
  onCmdrThemeChanged,
  listThemes,
  reloadTheme,
  createStarterTheme,
  openThemesFolder,
} from './themes'

// Native-menu events
export {
  onViewModeChanged,
  onMenuSort,
  onShowSearchResultInFolder,
  onMediaIndexFolderExclusion,
  onMediaIndexFolderChoice,
  onMenuBarRebuilt,
  onOpenWithCopyRefused,
  onOpenWithNoPlainPath,
  onOpenWithNotOnThisMac,
  onOpenWithCopyLaunched,
  onNativePickerRefused,
} from './menu-events'

// Directory-watcher events
export { onDirectoryDiff, onDirectoryDeleted } from './directory-watcher'

// Native drag events
export {
  onDragImageSize,
  onDragModifiers,
  onDragOutSessionStarted,
  onDragOutSessionComplete,
  onDragOutEnded,
  onDragPayloadKind,
  onPromiseDropStarted,
  onPromiseDropReady,
  onPromiseDropFailed,
  releasePromiseDrop,
} from './native-drag'
export type { DragPayloadKind, DropSource, PromiseDropFailure } from '#lib/ipc/bindings.js'

// Quick Look events
export { onQuickLookKey, onQuickLookClosed } from './quick-look'

// Downloads commands and events
export {
  downloadsWatcherStatus,
  goToLatestDownload,
  setGlobalGoToLatestShortcut,
  recheckDownloadsWatcherGate,
  onDownloadDetected,
  onGlobalShortcutFired,
} from './downloads'

// Native system notifications
export { getNotificationPermission, showNotification } from './notifications'

// "Reveal in Cmdr" (macOS)
export {
  drainPendingReveals,
  getFinderExtensionStatus,
  getRevealHandlerState,
  onRevealDelivered,
  onRevealNotShown,
  onRevealTabsDropped,
  setFinderExtensionEnabled,
  setRevealHandlerEnabled,
} from './reveal'

// The `cmdr` terminal command (macOS)
export { getCliCommandStatus, installCliCommand, uninstallCliCommand } from './cli-command'

// Restricted-paths event
export { onRestrictedPathsChanged } from './restricted-paths'

// `cmdr://settings/…` links
export { drainPendingSettingsLink, onOpenSettingsLink } from './settings-link'

// Window-management events (MCP dialog lifecycle, execute-command relay, settings
// self-close, viewer word-wrap, restricted-settings forward)
export {
  onExecuteCommand,
  emitExecuteCommand,
  onOpenSettings,
  requestOpenSettings,
  onOpenFileViewer,
  onFocusFileViewer,
  onFocusAbout,
  onFocusConfirmation,
  onCloseFileViewer,
  onCloseAllFileViewers,
  onCloseAbout,
  onCloseConfirmation,
  onMcpSettingsClose,
  onViewerWordWrapToggled,
  onViewerEditAction,
  onViewerHistoryAction,
  onViewerStepAction,
  onViewerStepped,
  onViewerContextMenuAction,
  onPersistRestrictedSetting,
  requestRevealPath,
  onRevealPath,
  onOpenFavorite,
  requestForegroundOperation,
  onForegroundOperationRequested,
  onMouseNav,
  onToolAskRequested,
  onToolAskDismissed,
  answerToolAsk,
} from './dialog-events'

// Licensing
export {
  getLicenseStatus,
  verifyLicense,
  commitLicense,
  getLicenseInfo,
  getManagedLicenseState,
  getThirdPartyNoticesPath,
  onManagedLicenseChanged,
  getUpdateTerms,
  chooseUpdates,
  markUpdateQuestionShown,
  onUpdateTermsChanged,
  markExpirationModalShown,
  markCommercialReminderDismissed,
  resetLicense,
  needsLicenseValidation,
  hasLicenseBeenValidated,
  validateLicenseWithServer,
  parseActivationError,
} from './licensing'
export type {
  LicenseType,
  ManagedLicenseState,
  UpdateChoice,
  UpdateTerms,
  LicenseStatus,
  LicenseInfo,
  VerifyResult,
  LicenseActivationErrorCode,
  LicenseActivationError,
} from './licensing'

// MTP (Android device support)
export {
  setMtpEnabled,
  connectMtpDevice,
  getPtpcameradWorkaroundCommand,
  onMtpExclusiveAccessError,
  onMtpPermissionError,
  onMtpDeviceConnected,
  onMtpDeviceDisconnected,
  copyBetweenVolumes,
  moveBetweenVolumes,
  renameByMove,
  compressFiles,
  extractArchive,
  examineArchive,
  scanVolumeForConflicts,
  cancelConflictCheck,
  destinationWriteAccess,
  destinationRootEcho,
} from './mtp'
// Android devices over ADB (device list, connect, cancel, settings)
export {
  setAdbSettings,
  connectAdbDevice,
  cancelAdbConnect,
  newAdbAttemptId,
  getAdbInstallStatus,
  recheckAdbInstall,
  AdbConnectFailure,
  asAdbConnectError,
} from './adb'
export type { AdbConnectOutcomeError, AdbInstallStatus } from './adb'

// "Delete all Cmdr data" (Settings › Updates & privacy)
export { getDataWipeSummary, deleteAllAppData, quitAfterDataWipe, DataWipeFailure, asDataWipeError } from './data-wipe'
export type { DataWipeError, DataWipeSummary, WipeLeftover, WipeReport } from './data-wipe'
export {
  exportSettingsFile,
  readSettingsFile,
  reviewSettingsImport,
  applySettingsImport,
  SettingsFileFailure,
  asSettingsFileError,
} from './settings-file'
export type {
  CheckedFileValue,
  FileSetting,
  FileShortcut,
  FileValueVerdict,
  SetYourself,
  SettingsExportReport,
  SettingsFileError,
  SettingsFileToCheck,
  SettingsImportSummary,
  SettingsSkippedItem,
  SettingsSkipReason,
} from './settings-file'

// Unlock commands (encrypted archives, restic repos)
export {
  setArchivePassword,
  unlockContainer,
  cancelContainerUnlock,
  forgetContainerPassword,
  forgetSavedContainerPassword,
  UnlockFailure,
  type PasswordForgotten,
  type UnlockError,
  type UnlockOutcome,
  notifyArchivePasswordPrompt,
  notifyArchivePasswordDismissed,
  type ArchivePasswordPrompt,
} from './unlock'
export type {
  MtpDeviceInfo,
  MtpStorageInfo,
  ConnectedMtpDeviceInfo,
  MtpConnectionError,
  MtpExclusiveAccessErrorEvent,
  MtpPermissionErrorEvent,
  MtpDeviceConnectedEvent,
  MtpDeviceDisconnectedEvent,
  VolumeConflictInfo,
  VolumeCopyConfig,
  ConflictCheckRequest,
} from './mtp'

// Rename
export {
  checkRenamePermission,
  checkRenameValidity,
  getTrashDir,
  isInTrashFolder,
  moveToTrash,
  openTrashView,
  renameFile,
} from './rename'
export type { RenameConflictFileInfo, RenameValidityResult } from './rename'
export type { MutationWaitOptions } from './mutation-reply'

// Settings and AI
export {
  checkPortAvailable,
  findAvailablePort,
  setMcpEnabled,
  setMcpPort,
  getMcpRunning,
  getMcpPort,
  getAgentSocketListening,
  setAgentsEnabled,
  updateFileWatcherDebounce,
  updateServiceResolveTimeout,
  setDirectSmbConnection,
  setSmbInAppOnly,
  setShowSafeSaveFiles,
  setShowStagingTempFiles,
  setLogLlmCalls,
  setQuickLookSizeLimitMb,
  setSmbConcurrency,
  setDeleteConcurrency,
  setNetworkTimeout,
  setShareCacheDuration,
  setMaxLogStorageMb,
  setErrorReportsEnabled,
  setSecurityLogEnabled,
  setFolderVisitsEnabled,
  deleteAllFolderVisits,
  setRequireSmbEncryption,
  revealSecurityLog,
  revealLogFile,
  setShowVirtualGitPortal,
  setArchiveExtensions,
  setIndexingEnabled,
  setImageIndexEnabled,
  setOperationLogEnabled,
  startIndexingAfterFdaDecision,
  getDirStatsBatch,
  getE2eStartPath,
  isE2eMode,
  getAutomatedRun,
  isForceOnboarding,
  getAiStatus,
  getAiModelInfo,
  startAiDownload,
  cancelAiDownload,
  uninstallAi,
  streamFolderSuggestions,
  getAiRuntimeStatus,
  configureAi,
  stopAiServer,
  startAiServer,
  checkAiConnection,
  getAiModelLimits,
  onAiModelCapabilitiesChanged,
  cloudAiHostVerdicts,
  saveAiApiKey,
  getAiApiKeyStatus,
  deleteAiApiKey,
  saveAiCustomHeaders,
  getAiCustomHeadersStatus,
  getSystemMemoryInfo,
  getRestrictedWindowSettings,
  getRestrictedWindowShortcuts,
  recordSettingsDefaults,
  onSettingsChanged,
  persistRestrictedWindowSetting,
} from './settings'
export type {
  AiStatus,
  AiDownloadProgress,
  AiModelInfo,
  AiRuntimeStatus,
  AiConnectionCheckResult,
  AiModelLimits,
  AiApiKeyStatus,
  ConfigureAiOutcome,
  DirStats,
  SystemMemoryInfo,
  SuggestionStreamEvent,
  FolderSuggestionsStream,
  McpServerOutcome,
  ArchiveExtensionOverrides,
} from './settings'

// "Tell me about this": the card's stream and cancel
export { startAbout } from './about'
export type { AboutRequestHandle } from './about'

// Tab context menu
export { showTabContextMenu, onTabContextAction } from './tab'

// A file list header's Sort by popup
export { showHeaderSortMenu, onDateSortMenuPick, onFolderSortMenuPick, onFullColumnsPick } from './header-sort-menu'

// The menus a page draws: the in-window bar, the viewer's bar, Windows' in-page right-click menus
export {
  followMenuBar,
  getViewerMenuBar,
  openContextMenuInPage,
  pickContextMenuItem,
  pickMenuBarItem,
  registerContextMenuDrawer,
} from './in-page-menus'

// Function key bar context menu
export { showFunctionKeyBarContextMenu, onFunctionKeyBarHideRequested } from './function-key-bar'

// Clipboard file operations (copy/cut/paste files via system clipboard)
export {
  copyPathsToClipboard,
  cutPathsToClipboard,
  copyRemotePathsToClipboard,
  cutRemotePathsToClipboard,
  readClipboardFiles,
  readClipboardText,
  readClipboardTextToGoTo,
  pasteClipboardAsFile,
  asClipboardFilesError,
} from './clipboard-files'
export type { ClipboardFilesError, ClipboardReadResult, MoveDoubt, PastedClipboardFile } from './clipboard-files'

// Search (whole-drive file search)
export {
  prepareSearchIndex,
  searchFiles,
  sortSearchResults,
  searchFilesStreaming,
  cancelSearch,
  isSearchRunLive,
  onSearchProgress,
  onSearchComplete,
  onSearchCancelled,
  onSearchError,
  releaseSearchIndex,
  translateSearchQuery,
  parseSearchScope,
  getSystemDirExcludes,
  onSearchIndexReady,
  getRecentSearches,
  addRecentSearch,
  removeRecentSearch,
  clearRecentSearches,
  applyRecentSearchesMaxCount,
} from './search'
export type { PatternType, SearchResult, SearchResultEntry, PrepareResult, ParsedScope } from './ipc-types'
export type {
  SearchQuery,
  TranslateResult,
  TranslatedQuery,
  TranslateDisplay,
  HistoryEntry,
  HistoryFilters,
  HistoryMode,
  LiveSearchStart,
  SearchProgressEvent,
  SearchCompleteEvent,
  SearchCancelledEvent,
  SearchErrorEvent,
  SearchRunCoverage,
  WalkEnding,
} from '#lib/ipc/bindings.js'
export {
  translateSelectionQuery,
  getRecentSelections,
  addRecentSelection,
  removeRecentSelection,
  clearRecentSelections,
  applyRecentSelectionsMaxCount,
} from './selection'
export type { SelectionHistoryEntry, SelectionTranslateResult } from '#lib/ipc/bindings.js'

// Drive-indexing commands
export {
  getIndexStatus,
  getVolumeIndexStatusById,
  enableDriveIndex,
  disableDriveIndex,
  forgetDriveIndex,
  rescanDriveIndex,
  clearDriveIndex,
  getIndexDiskUsage,
  recordVisit,
} from './indexing'

// Media index (image-ML): OCR search, per-volume state, thumbnail tokens
export {
  mediaIndexSearchOcr,
  mediaIndexVolumeState,
  mediaIndexFileStatus,
  mediaIndexFolderCoverage,
  mediaIndexThumbnailToken,
  mediaIndexDropThumbnailTokens,
  mediaIndexSetNetworkVolumeEnabled,
  mediaIndexSetAlwaysIndexVolume,
  mediaIndexSetAlwaysIndexFolder,
  mediaIndexSetScope,
  mediaIndexSetExcludedFolder,
  setImageImportanceThreshold,
  setImageParallelism,
  getMediaIndexMaxParallelism,
  mediaIndexCoveredCount,
  mediaIndexReclaimPreview,
  mediaIndexPruneBelowThreshold,
  mediaIndexFindSimilar,
  mediaIndexSearchSemantic,
  mediaIndexSetSemanticSearchEnabled,
  mediaIndexClipModelStatus,
  mediaIndexDownloadClipModel,
  mediaIndexDeleteClipModel,
  onMediaEnrichProgress,
  onMediaEnrichTerminal,
} from './media-index'
export type {
  ClipModelStatus,
  CoveredCount,
  FileIndexState,
  FileIndexStatus,
  FolderCoverage,
  MediaEnrichProgressEvent,
  MediaEnrichTerminalEvent,
  MediaEnrichTerminalReason,
  MediaIndexVolumeState,
  OcrHit,
  ReclaimPreview,
  ReclaimResult,
  SemanticHit,
  SimilarImage,
} from './media-index'

// Drive-indexing event listeners
export {
  onIndexScanStarted,
  onIndexScanProgress,
  onIndexScanComplete,
  onIndexScanAborted,
  onIndexCoverageBranchStarted,
  onIndexCoverageBranchEnded,
  onIndexCoveragePhaseStarted,
  onIndexPhaseChanged,
  onIndexAggregationProgress,
  onIndexAggregationComplete,
  onIndexRescanNotification,
  onIndexNeedsFreshScan,
  onIndexReplayProgress,
  onIndexReplayComplete,
  onListingIndexSizesChanged,
  onIndexMemoryWarning,
} from './indexing'
export type {
  IndexScanStartedEvent,
  IndexScanProgressEvent,
  IndexScanCompleteEvent,
  AggregationProgressEvent,
  IndexRescanNotificationEvent,
  IndexNeedsFreshScanEvent,
  IndexReplayProgressEvent,
  IndexReplayCompleteEvent,
  ListingIndexSizesChanged,
  FolderSizes,
  IndexMemoryWarningEvent,
} from '#lib/ipc/bindings.js'

// "Go to path" (⌘G): resolving typed input, and the persisted recents list
export {
  resolveGoToPath,
  findFoldersByName,
  completeTypedPath,
  stopPathCompletion,
  forgetFolderVisits,
  getRecentPaths,
  addRecentPath,
  removeRecentPath,
} from './go-to-path'

// macOS Finder color tags, and packages macOS reports
export {
  toggleTags,
  enrichTags,
  enrichPackages,
  onTagsMayHaveChanged,
  onTagsSkipped,
  readTags,
  getTagsOnSelection,
  editTags,
  getTagSuggestions,
  getSystemTagColorNames,
  countTagRename,
  cancelTagRenameCount,
  startTagRename,
} from './tags'

// macOS custom updater (check / download / install)
export {
  checkForUpdate,
  downloadUpdate,
  installUpdate,
  recordUpdateCheck,
  updateBundlePath,
  updateCheckDueIn,
  updateWriteBlocker,
} from './updates'
export type { BundleWriteBlocker, UpdateCheckOutcome, UpdateCheckTrigger } from './updates'

// Dev/benchmark IPC
export { benchmarkLog } from './debug'

// SFTP servers: host-key trust, secrets, and the saved-server list. Connecting
// goes through the protocol-agnostic servers family below.
export {
  approveSftpHostKey,
  forgetSftpHostKey,
  listTrustedSftpHostKeys,
  saveSftpCredentials,
  getKnownSftpServers,
  getSftpUnattendedReconnect,
  signInToSftpVolume,
  listSshConfigHosts,
} from './sftp'
export type {
  HostKeyPrompt,
  KnownSftpServer,
  SftpHostKeyApprovalResult,
  SftpHostKeyIdentity,
  SftpSignInReply,
  SftpUnattendedReconnect,
  SignInWith,
  SavedSftpServer,
} from './sftp'

// Servers: one command family over SFTP, WebDAV, and SMB hosts
export {
  listSavedServers,
  savedServerOfShareList,
  shareListHost,
  newServerAttemptId,
  SavedPlaceFailure,
  asSavedPlaceRefusal,
  connectSavedPlace,
  savedNfsPlaceForMount,
  connectServer,
  cancelServerConnect,
  disconnectPlace,
  setPlacePinned,
  placeLanding,
  setPlaceAutoReconnect,
  forgetServer,
  hasServerSecret,
  forgetServerSecret,
  updateSavedServer,
  savedServerId,
  updateSavedSmbHost,
  ejectAndUpdateSavedSmbHost,
  updateSavedS3Account,
  saveS3AccountRoot,
  forgetSavedSmbHost,
  forgetSavedSmbHostPassword,
} from './servers'
export type {
  EjectAndSaveOutcome,
  SavedPlace,
  SavedPlaceRefusal,
  SavedServer,
  SecretOffer,
  ServerConnectOutcome,
  ServerProtocol,
  ServerTarget,
} from './servers'

// WebDAV servers: certificate pins, secrets, and the saved-server list.
// Connecting goes through the protocol-agnostic servers family above.
export {
  approveWebdavCertificate,
  forgetWebdavCertificate,
  listTrustedWebdavCertificates,
  saveWebdavCredentials,
  getKnownWebdavServers,
  getWebdavUnattendedReconnect,
} from './webdav'
export type {
  CertificatePrompt,
  KnownWebdavServer,
  SavedWebdavServer,
  TrustedCertificate,
  WebdavUnattendedReconnect,
} from './webdav'

// S3 accounts: the account's secret, the unattended-reconnect query, and the
// list-price cost estimate for a planned operation. Everything else goes through the protocol-agnostic servers family above.
export {
  saveS3Credentials,
  getS3UnattendedReconnect,
  knownS3PlaceOf,
  estimateOperationCost,
  getS3BucketVersioning,
} from './s3'
export type {
  ClashPlan,
  CostEstimate,
  CostEstimateRequest,
  KnownClash,
  S3BucketVersioning,
  S3ProviderChoice,
  S3UnattendedReconnect,
  SavedS3Place,
} from './s3'

// NFS servers: what the add form asks before a place exists. Everything else goes
// through the protocol-agnostic servers family above.
export { listNfsExports, guessNfsIdentity, knownNfsPlaceOf } from './nfs'
export type { GuessedNfsIdentity, NfsExportList, NfsIdentitySourceWire, SavedNfsPlace } from './nfs'

export { confirmWithCheckbox } from './confirm-dialog'

export {
  openMultiRename,
  previewMultiRename,
  getMultiRenamePreviewRows,
  moveMultiRenameRow,
  getMultiRenameRangeSamples,
  getMultiRenameMediaProgress,
  getMultiRenameMediaOverview,
  getMultiRenameFieldSamples,
  prioritizeMultiRenameMedia,
  onMultiRenameMediaProgress,
  renderMultiRenameExamples,
  applyMultiRename,
  closeMultiRename,
  writeMultiRenameNames,
  readMultiRenameNames,
  clearMultiRenameNames,
  getMultiRenameHistory,
  getMultiRenamePresets,
  saveMultiRenamePreset,
  deleteMultiRenamePreset,
  renameMultiRenamePreset,
  moveMultiRenamePreset,
  updateMultiRenamePreset,
  getMultiRenameLastSettings,
  saveMultiRenameLastSettings,
} from './multi-rename'
export type {
  FieldGap,
  FieldHistoryEntry,
  FieldSample,
  FieldSamples,
  FieldUsage,
  HistoryField,
  MediaField,
  MediaFieldOverview,
  MediaOverview,
  MediaProgress,
  MultiRenameError,
  MultiRenameMediaProgress,
  MultiRenameLastSettings,
  MultiRenameOpened,
  MultiRenamePreset,
  MultiRenamePreview,
  MultiRenameResult,
  MultiRenameSpec,
  MultiRenameStarted,
  PreviewCounts,
  PresetMove,
  RowMove,
  PresetSeed,
  PreviewFilter,
  PreviewRow,
  RangeSample,
  RenameExample,
} from './multi-rename'
export {
  syncOpen,
  syncWaitReady,
  syncCancel,
  syncClose,
  syncGetRows,
  syncSetExpanded,
  syncSetFilters,
  syncSetAction,
  syncResetAction,
  syncSetOptions,
  syncCompareContents,
  syncSummary,
  syncStart,
  onSyncWalkProgress,
  onSyncContentProgress,
  getSyncPresets,
  saveSyncPreset,
  deleteSyncPreset,
  renameSyncPreset,
  moveSyncPreset,
  getSyncLastSettings,
  saveSyncLastSettings,
} from './sync'
export type {
  ActionRefusal,
  CompareBy,
  CompareOptions,
  GuardOutcome,
  GuardRefusal,
  NameFilter,
  NodeKind,
  PlanAction,
  SummaryGroup,
  SyncActionChanged,
  SyncContentProgress,
  SyncCounts,
  SyncDeleteRoutes,
  SyncDeleteVia,
  SyncEntry,
  SyncError,
  SyncLastSettings,
  SyncLocation,
  SyncMode,
  SyncOpened,
  SyncPreset,
  SyncReady,
  SyncResult,
  SyncReview,
  SyncRoute,
  SyncRow,
  SyncRowRange,
  SyncRowsPage,
  SyncShowFilters,
  SyncSide,
  SyncStartedAnswer,
  SyncSummary,
  SyncViewChanged,
  SyncWalkProgress,
  SyncWarning,
  UndecidedReason,
  Verdict,
} from './sync'

// Cmdr's own rules for which apps open, view, and edit a file type (macOS)
export {
  OpenRuleRefused,
  asOpenRuleRefusal,
  openRulesList,
  openRulesSave,
  openRulesRemove,
  openRulesAppsForExtensions,
  openRulesPickApp,
  onOpenRulesChanged,
  onOpenRuleSetByMenu,
} from './open-rules'
export type { OpenRule, OpenRuleAppChoice, OpenRuleRefusal, OpenRuleView, RuleApp, RuleRole } from './open-rules'

// "Open with"'s remembered "Send to" apps (macOS)
export {
  SendToRefused,
  sendToList,
  sendToRemove,
  sendToSetLetter,
  openWithMenuOffered,
  openWithMenuRemembered,
  openWithMenuApps,
  openWithMenuPick,
  openWithMenuPickOther,
  onSendToChanged,
} from './send-to'
export type { SendToList, SendToRefusal, SendToView } from './send-to'

// Change attributes: the dialog's read of the selection, and the operation's start
export { getAttributesSummary, cancelAttributesSummary, changeAttributes } from './attributes'
export type { AttributesReadFailure, AttributesSummaryAnswer } from './attributes'
