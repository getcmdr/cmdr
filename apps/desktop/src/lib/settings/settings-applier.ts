/**
 * Settings applier - applies settings changes to the UI and Rust backend in real-time.
 * Updates CSS variables, DOM properties, and syncs backend configurations when settings change.
 */

import {
  getSetting,
  onSettingChange,
  initializeSettings,
  type UiDensity,
  type ThemeMode,
  type FileSizeFormat,
} from '#lib/settings/index.js'
import { getAppLogger, setVerboseLogging } from '#lib/logging/logger.js'
import {
  setUiLanguage,
  updateFileWatcherDebounce,
  updateServiceResolveTimeout,
  setIndexingEnabled,
  setImageIndexEnabled,
  setOperationLogEnabled,
  setImageImportanceThreshold,
  setImageParallelism,
  mediaIndexSetScope,
  mediaIndexSetSemanticSearchEnabled,
  setMtpEnabled,
  setStandardFunctionKeys,
  setDiskSpaceThreshold,
  setDiskSpaceSizeFormat,
  setIndexPauseFreeSpacePercent,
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
  setRequireSmbEncryption,
  setShowVirtualGitPortal,
  setNetworkEnabled,
  syncMenuShowHidden,
  syncMenuShowMenuBar,
  applyRecentSearchesMaxCount,
  applyRecentSelectionsMaxCount,
} from '#lib/tauri-commands/index.js'
import { setLocale } from '#lib/intl/messages.svelte.js'
import { loadSystemLocales, pickUiLocale, watchSystemLocales } from '#lib/intl/os-locales.js'
import { trackLanguageResolved } from '#lib/intl/language-analytics.js'
import { refreshSystemStrings } from '#lib/system-strings.svelte.js'
import { pushConfigToBackend } from './ai-config'
import { pushArchiveExtensionsToBackend } from './archive-extensions-sync'
import { noteSlotSettingChanged } from '#lib/ask-cmdr/ask-cmdr-trigger.svelte.js'
import { pushLowDiskSpaceConfigToBackend } from '#lib/low-disk-space/notifications-mode.js'
import { cancelScheduledAdbConfigPush, pushAdbConfigToBackend, scheduleAdbConfigPush } from '#lib/adb/adb-settings.js'
import { applyAutoCheckEnabled } from '#lib/updates/updater.svelte.js'
import { hasCapability, platformConventions } from '#lib/platform/index.js'
import { onThemePainted, themeForcedAppearance } from '#lib/theme/theme.js'
import { menuBarShown, type MenuBarChoice } from '#lib/ui/command-menu/menu-layout.js'

const log = getAppLogger('settings-applier')

let initialized = false
let unsubscribe: (() => void) | undefined
let unlistenOsLocale: (() => void) | undefined
let unlistenThemePainted: (() => void) | undefined

/**
 * Density currently has no CSS-side effect: `--spacing-icon-size` is owned
 * by `app.css` as `calc(16px * var(--font-scale))`, and row height /
 * density-spacing flow through `getRowHeight()` / `getDensitySpacing()`
 * getters in `reactive-settings.svelte.ts` (used for inline styles on
 * virtualized rows). The applier still re-runs `applyDensity()` on
 * `appearance.uiDensity` change so JS getters re-evaluate via the reactive
 * `uiDensity` state in `reactive-settings.svelte.ts`.
 */
function applyDensity(density: UiDensity): void {
  log.debug('Applied density: {density}', { density })
}

/**
 * Applies the chosen UI language by driving the i18n locale-switch seam.
 * `pickUiLocale` resolves the `'system'` sentinel against the OS preference
 * list; any other value is a BCP-47 tag. `setLocale()` writes the single locale
 * source AND bumps the message rune, so every open `t()`/`<Trans>` re-renders
 * and the number/date formatters (which read the same source) reformat: fully
 * live, no restart.
 *
 * The webview isn't the whole app, though: the native menu bar, the window
 * title, and the already-running alert are drawn by the OS from Rust's own
 * catalog lookup, so the setting is pushed there too. `setUiLanguage` sends the
 * RAW setting (`'system'` included) rather than the resolved tag, because
 * `'system'` has to keep meaning "follow the OS" on the Rust side as well; it
 * rebuilds the menu bar only when its answer actually moves.
 *
 * The webview switch lands once the language's catalog chunk has loaded (a few
 * ms; the window keeps its current language until then). `languageApplied`
 * holds that switch, so startup can wait for it before mounting the panes.
 */
function applyLanguage(value: string): void {
  languageApplied = setLocale(pickUiLocale(value))
  void setUiLanguage(value)
  log.debug('Applied language: {value}', { value })
}

/** The latest language switch, settled once its catalog is loaded and it's on screen. */
let languageApplied: Promise<void> = Promise.resolve()

/**
 * Applies Rust backend settings that need to be synced on startup.
 */
async function applyBackendSettings(): Promise<void> {
  // File watcher debounce
  const debounceMs = getSetting('advanced.fileWatcherDebounce')
  await updateFileWatcherDebounce(debounceMs)

  // Service resolve timeout
  const resolveTimeoutMs = getSetting('advanced.serviceResolveTimeout')
  await updateServiceResolveTimeout(resolveTimeoutMs)

  // Error-report auto-dispatcher (Flow B). The backend reads the same value at startup
  // from settings.json, but pushing it here makes the dev/hot-reload path consistent
  // and survives the (rare) case where the file's been edited out-of-band.
  await setErrorReportsEnabled(getSetting('updates.errorReports'))

  // Security event log switch: read at startup too; a same-value push is no change backend-side.
  await setSecurityLogEnabled(getSetting('securityLog.enabled'))

  // Counting opened folders: Rust reads it at launch itself (`host_wiring/visits.rs`).
  await pushFolderVisitsToBackend()

  // "Always require SMB encryption": read at startup too, before any SMB session is built.
  await setRequireSmbEncryption(getSetting('network.requireSmbEncryption'))

  // "Keep SMB shares inside Cmdr only": read at startup too, before any connect.
  await setSmbInAppOnly(getSetting('network.smbInAppOnly'))

  // Virtual `.git` portal toggle. Same rationale as above: backend reads at startup,
  // but a re-push keeps dev/hot-reload aligned with whatever the user persisted.
  await setShowVirtualGitPortal(getSetting('fileExplorer.git.showVirtualGitPortal'))

  // The person's archive extension lists. Same rationale: the loader seeds them, re-pushed here.
  await pushArchiveExtensionsToBackend()

  // Disk-space poller's rounding base. Same rationale: read at startup, re-pushed here.
  await setDiskSpaceSizeFormat(getSetting('appearance.fileSizeFormat'))

  log.debug('Applied backend settings: debounce={debounce}ms, resolveTimeout={timeout}ms', {
    debounce: debounceMs,
    timeout: resolveTimeoutMs,
  })
}

/** The last push of `folderVisits.enabled`, settled once the backend applied it. */
let folderVisitsPushed: Promise<unknown> = Promise.resolve()

/**
 * Pushes `folderVisits.enabled`, one push at a time and each reading the setting fresh. The backend
 * answers an "off" only once a save under way is over, so an "on" sent beside it could overtake it and
 * leave counting on.
 */
function pushFolderVisitsToBackend(): Promise<unknown> {
  folderVisitsPushed = folderVisitsPushed
    .then(() => setFolderVisitsEnabled(getSetting('folderVisits.enabled')))
    .catch((error: unknown) => {
      log.warn('Couldn’t switch counting opened folders: {error}', { error })
    })
  return folderVisitsPushed
}

/** The app appearance last sent to Tauri, so a repaint that changes nothing sends nothing. */
let appliedAppearance: ThemeMode | undefined

/**
 * The ONE place the app's light / dark appearance is decided, from the `theme.mode` setting and
 * the custom theme: a painting theme's forcing `appearance` wins (`themeForcedAppearance` already
 * yields to a managed policy pinning `theme.mode`, and to no theme painting), else `theme.mode`.
 * Switching away from a forcing theme so lands back on `theme.mode`'s choice. Applied through
 * Tauri's per-app theme API, loaded dynamically so non-Tauri contexts (tests, SSR) don't pay for it.
 *
 * `'system'` is signaled by passing `null`, which tells Tauri to follow the OS appearance.
 */
async function applyAppearance(setting: ThemeMode = getSetting('theme.mode')): Promise<void> {
  const mode: ThemeMode = themeForcedAppearance() ?? setting
  if (mode === appliedAppearance) return
  appliedAppearance = mode
  try {
    const { setTheme } = await import('@tauri-apps/api/app')
    await setTheme(mode === 'system' ? null : mode)
    log.debug('Applied appearance: {mode}', { mode })
  } catch (error) {
    appliedAppearance = undefined
    log.error('Failed to apply appearance: {error}', { error })
  }
}

/**
 * Applies all settings that affect the UI.
 */
function applyAllSettings(): void {
  // UI language. Run first (and at startup) so the persisted choice survives a
  // restart: a saved real locale is applied before the rest of the UI renders;
  // `'system'` reverts the override to the OS locale.
  applyLanguage(getSetting('appearance.language'))

  // UI Density
  const density = getSetting('appearance.uiDensity')
  applyDensity(density)

  // Appearance (light / dark / system). Must run at startup or windows that open
  // before the user touches Settings will flash the wrong appearance.
  void applyAppearance()

  // View > Show menu bar's check, where a page draws the bar: the backend starts it checked.
  if (hasCapability('hideableMenuBar')) {
    void syncMenuShowMenuBar(menuBarShown(getSetting('appearance.menuBar'), platformConventions()))
  }

  // Backend settings (async, fire-and-forget for startup)
  void applyBackendSettings()

  log.debug('Applied all settings')
}

/**
 * Lookup table of straightforward "push-to-backend" setting wirings. Each entry
 * is a fire-and-forget call mapping the setting value through to the Rust
 * side. Settings with branching logic live in `handleSettingChange` directly
 * so the table stays simple.
 */
const passthroughBackendHandlers: Partial<Record<string, (value: unknown) => void>> = {
  'developer.verboseLogging': (v) => void setVerboseLogging(v as boolean),
  // The file log follows the cap live, storage off and on included (`logging/live_storage.rs`).
  'advanced.maxLogStorageMb': (v) => void setMaxLogStorageMb(v as number),
  'advanced.fileWatcherDebounce': (v) => void updateFileWatcherDebounce(v as number),
  'advanced.serviceResolveTimeout': (v) => void updateServiceResolveTimeout(v as number),
  'indexing.enabled': (v) => void setIndexingEnabled(v as boolean),
  'mediaIndex.enabled': (v) => void setImageIndexEnabled(v as boolean),
  'operationLog.enabled': (v) => void setOperationLogEnabled(v as boolean),
  'mediaIndex.importanceThreshold': (v) => void setImageImportanceThreshold(v as number),
  'mediaIndex.parallelism': (v) => void setImageParallelism(v as number),
  'mediaIndex.scope': (v) => void mediaIndexSetScope(v as string),
  'mediaIndex.semanticSearch.enabled': (v) => void mediaIndexSetSemanticSearchEnabled(v as boolean),
  'fileOperations.mtpEnabled': (v) => void setMtpEnabled(v as boolean),
  // Standard F-keys while Cmdr is active: flips or restores at once (`src-tauri/src/fkey_mode/`).
  // No startup push needed: Rust reads the stored value at launch, before the window exists.
  'keyboard.standardFunctionKeys': (v) => void setStandardFunctionKeys(v as boolean),
  // ADB pair: the helper re-reads both fresh. The switch applies immediately;
  // path edits wait for a 500 ms pause so typing does not repeatedly restart the tracker.
  'fileOperations.adbEnabled': () => void pushAdbConfigToBackend(),
  'fileOperations.adbBinaryPath': scheduleAdbConfigPush,
  'advanced.diskSpaceChangeThreshold': (v) => void setDiskSpaceThreshold(v as number),
  // The disk-space poller rounds its emit gate in the base the readout draws in.
  'appearance.fileSizeFormat': (v) => void setDiskSpaceSizeFormat(v as FileSizeFormat),
  // Low-disk-space pair: either change re-pushes the full config. The helper
  // re-reads both settings fresh at call time (same shape as the AI triplet
  // below), so the mode and threshold always travel together.
  'behavior.fileSystemWatching.lowDiskSpaceNotifications': () => void pushLowDiskSpaceConfigToBackend(),
  'behavior.fileSystemWatching.lowDiskSpaceThresholdPercent': () => void pushLowDiskSpaceConfigToBackend(),
  // The drive index's own pause threshold, independent of the warning above.
  'advanced.indexPauseFreeSpacePercent': (v) => void setIndexPauseFreeSpacePercent(v as number),
  // The biggest archive entry Quick Look copies out to preview (`apps/desktop/src-tauri/src/quick_look/platform/macos/size_limit.rs`).
  'advanced.quickLookSizeLimitMb': (v) => void setQuickLookSizeLimitMb(v as number),
  // The native View menu's "Show hidden files" CheckMenuItem mirrors this setting
  // no matter who changed it: the shortcut, the command palette, the Settings
  // window (cross-window event), or the menu item itself. `sync_menu_show_hidden`
  // is idempotent and emits nothing back, so the menu-click round trip ends here.
  // No startup push: Rust builds that item checked from the same persisted key.
  'listing.showHiddenFiles': (v) => void syncMenuShowHidden(v as boolean),
  // View > Show menu bar's check follows this setting, whoever changed it (the row's own pick runs
  // `view.toggleMenuBar`, which writes the setting). Pushed at startup too (`applyAllSettings`):
  // the backend starts checked, and GNOME's default is off.
  'appearance.menuBar': (v) => void syncMenuShowMenuBar(menuBarShown(v as MenuBarChoice, platformConventions())),
  'network.directSmbConnection': (v) => void setDirectSmbConnection(v as boolean),
  'network.smbInAppOnly': (v) => void setSmbInAppOnly(v as boolean),
  'advanced.showSafeSaveFiles': (v) => void setShowSafeSaveFiles(v as boolean),
  'advanced.showStagingTempFiles': (v) => void setShowStagingTempFiles(v as boolean),
  'advanced.logLlmCalls': (v) => void setLogLlmCalls(v as boolean),
  'network.smbConcurrency': (v) => void setSmbConcurrency(v as number),
  'network.deleteConcurrency': (v) => void setDeleteConcurrency(v as number),
  // The pane's share-list listing reads both from the backend (`crates/cmdr-network/src/smb_cache.rs`).
  'network.timeout': (v) => void setNetworkTimeout(v as number),
  'network.shareCacheDuration': (v) => void setShareCacheDuration(v as number),
  'network.requireSmbEncryption': (v) => void setRequireSmbEncryption(v as boolean),
  'updates.errorReports': (v) => void setErrorReportsEnabled(v as boolean),
  'folderVisits.enabled': () => void pushFolderVisitsToBackend(),
  'securityLog.enabled': (v) => void setSecurityLogEnabled(v as boolean),
  'fileExplorer.git.showVirtualGitPortal': (v) => void setShowVirtualGitPortal(v as boolean),
  // Either archive row's list: the helper re-reads all three, since the fold spans rows
  // (moving `.cbz` between rows is a `-` in one and a `+` in the other). The bundle row is
  // frontend-only, so it pushes nothing.
  'behavior.archiveExtensions.zip': () => void pushArchiveExtensionsToBackend(),
  'behavior.archiveExtensions.ooxml': () => void pushArchiveExtensionsToBackend(),
  'network.enabled': (v) => void setNetworkEnabled(v as boolean),
  'search.recentSearches.maxCount': (v) => void applyRecentSearchesMaxCount(v as number),
  'selection.recentSelections.maxCount': (v) => void applyRecentSelectionsMaxCount(v as number),
  // AI provider triplet: any change re-pushes the full config to Rust. The helper re-reads
  // every relevant setting fresh at call time, so we never pass the changed value through —
  // whichever provider/key/model is current at the actual IPC moment wins (handles the race
  // where the user toggles things mid-flight). Three entries instead of one because each
  // setting fires independently; one shared handler keeps them in lockstep.
  // Each also nudges the Ask Cmdr rail: if the change moved the active thread's slot —
  // the effective model, or the chat memory each message carries — the backend records a
  // timeline event per facet that moved (debounced + deduped in the trigger store /
  // backend, so the pair of calls stays cheap).
  'ai.provider': () => {
    void pushConfigToBackend()
    noteSlotSettingChanged()
  },
  'ai.localUnloadWhenIdle': () => {
    void pushConfigToBackend()
  },
  'ai.cloudProvider': () => {
    void pushConfigToBackend()
    noteSlotSettingChanged()
  },
  'ai.cloudProviderConfigs': () => {
    void pushConfigToBackend()
    noteSlotSettingChanged()
  },
  // The two Ask Cmdr slot settings the backend reads fresh from disk per send, so there is
  // no config push and nothing to apply — only the slot-change timeline nudge, which is
  // what tells an open thread why its next reply sees a different model or less of the chat.
  'askCmdr.interactiveModel': () => {
    noteSlotSettingChanged()
  },
  'askCmdr.chatMemorySize': () => {
    noteSlotSettingChanged()
  },
  // Read fresh per send too. An effort moves the reply's room, and so the budget the rail's
  // footer shows, but never the chat memory the timeline names (`budget::chat_memory_figure`).
  'ai.reasoningEfforts': () => {
    noteSlotSettingChanged()
  },
  // No rows for `askCmdr.enabled`, `askCmdr.proactive`, or `askCmdr.wakeDelay`: the backend
  // reads them fresh from `settings.json`, so it follows them itself the moment they reach the
  // shared store, from any window (`settings::store_watch`). A push from here ran before the
  // changing window's debounced save and re-read the old file (#1194).
  // `updates.autoCheck` flips the background poll loop on or off live. `applyAutoCheckEnabled`
  // also fires an immediate check on `true` so the user gets a fresh state right after
  // re-enabling. Without this entry the wizard's step 3 toggle would only take effect after
  // an app restart, breaking the live-apply contract.
  'updates.autoCheck': (v) => {
    applyAutoCheckEnabled(v as boolean)
  },
}

/**
 * Handles setting changes and applies them to the UI or backend.
 *
 * MCP server (`developer.mcpEnabled`, `developer.mcpPort`) is handled by
 * `McpServerSection.svelte` in the settings window directly, not here, to
 * avoid double-firing across windows. Date/time and file-size formats are
 * read on-demand so they don't need a hook.
 */
function handleSettingChange(id: string, value: unknown): void {
  log.debug('Setting changed: {id} = {value}', { id, value })

  if (id === 'appearance.language') {
    applyLanguage(value as string)
    return
  }
  if (id === 'appearance.uiDensity') {
    applyDensity(value as UiDensity)
    return
  }
  if (id === 'theme.mode') {
    void applyAppearance(value as ThemeMode)
    return
  }
  const handler = passthroughBackendHandlers[id]
  if (handler) handler(value)
}

/**
 * Initialize the settings applier.
 * Call this once on app startup in the main window.
 */
export async function initSettingsApplier(): Promise<void> {
  if (initialized) {
    log.debug('Settings applier already initialized')
    return
  }

  log.debug('Initializing settings applier')

  try {
    // Ask the OS which language to speak and which conventions to format in
    // BEFORE awaiting the settings store, so the two IPC round-trips overlap
    // instead of stacking. Startup pays the slower of the two, not their sum:
    // ❌ no serialized round-trip and no paint gate (see
    // `routes/(main)/show-main-on-mount.ts` for why we don't gate).
    const systemLocales = loadSystemLocales()

    // Ensure settings store is initialized
    await initializeSettings()
    await systemLocales

    // Apply current settings
    applyAllSettings()
    // The panes mount when this resolves (`settingsReady`), so wait for the language
    // switch to land: a few ms, and only when its catalog isn't loaded yet.
    await languageApplied

    // Report the language this launch came up in, once. After the apply, so it
    // describes what the user is actually looking at rather than what the webview
    // guessed while the OS answers were in flight.
    trackLanguageResolved()

    // Subscribe to future changes
    unsubscribe = onSettingChange(({ id, value }) => {
      handleSettingChange(id, value)
    })
    // A theme that forces an appearance, or stops forcing one, re-decides it.
    unlistenThemePainted = onThemePainted(() => {
      void applyAppearance()
    })

    // Follow the OS while we run: `'system'` means the language the user reads
    // NOW, and the formatters follow the region they set NOW, so re-applying the
    // setting against the fresh OS answers re-localizes the window in place. Not
    // awaited: nothing downstream waits on the subscription, and a language
    // change is minutes away, not milliseconds.
    void watchSystemLocales(() => {
      applyLanguage(getSetting('appearance.language'))
      // The macOS pane names we quote follow the SYSTEM language, so they move
      // here too, and independently of the setting above. Hooked onto this
      // subscriber rather than a second one: `watchSystemLocales` adopts the new
      // answers before calling back, so a later subscriber would see no change.
      void refreshSystemStrings()
    }).then((unlisten) => {
      unlistenOsLocale = unlisten
    })

    initialized = true

    log.debug('Settings applier initialized successfully')
  } catch (error) {
    log.error('Failed to initialize settings applier: {error}', { error })
  }
}

/**
 * Cleanup the settings applier.
 */
export function cleanupSettingsApplier(): void {
  if (unsubscribe) {
    unsubscribe()
    unsubscribe = undefined
  }
  if (unlistenOsLocale) {
    unlistenOsLocale()
    unlistenOsLocale = undefined
  }
  unlistenThemePainted?.()
  unlistenThemePainted = undefined
  appliedAppearance = undefined
  cancelScheduledAdbConfigPush()
  initialized = false
  log.debug('Settings applier cleaned up')
}
