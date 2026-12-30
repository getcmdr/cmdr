// Settings commands and AI-related commands

import { Channel, invoke } from '@tauri-apps/api/core'
import type {
  ConfigureAiOutcome,
  DeleteVisitsError,
  McpServerOutcome,
  RevealLogError,
  RevealSecurityLogError,
  ShownSizes,
  SuggestionStreamEvent,
} from '#lib/ipc/bindings.js'
import { commands, events, type AutomatedRun } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { throwAiSecretError } from '#lib/settings/sections/ai-secret-error.js'

// ============================================================================
// Settings commands
// ============================================================================

/** Returns the persisted restricted-window settings (the settings synced to the pared-down MCP/E2E window). */
export const getRestrictedWindowSettings = forwardIpc(() => commands.getRestrictedWindowSettings)

/**
 * The persisted custom shortcuts (command id → shortcuts), for a window with no store access
 * (the viewer). Read-only; live rebinds arrive through `shortcuts:changed`.
 */
export const getRestrictedWindowShortcuts = forwardIpc(() => commands.getRestrictedWindowShortcuts)

/**
 * Pushes the FE settings-registry default map to the backend, so error-report
 * manifests don't duplicate defaults between TypeScript and Rust.
 */
export const recordSettingsDefaults = forwardIpc(() => commands.recordSettingsDefaults)

/** Subscribes to live settings changes pushed from another window (currently just `showHiddenFiles`). */
export const onSettingsChanged = listenEvent(() => events.settingsChanged)

/**
 * Forwards a restricted window's (the viewer's) setting change to the main
 * window, whose `restricted-settings-bridge` persists it. Passthrough: the
 * caller checks the typed `Result` before logging.
 */
export const persistRestrictedWindowSetting = forwardIpc(() => commands.persistRestrictedWindowSetting)

/**
 * Checks if a port is available for binding.
 * @param port - The port number to check
 * @returns True if the port is available
 */
export const checkPortAvailable = forwardIpc(() => commands.checkPortAvailable)

/**
 * Finds an available port starting from the given port.
 * Scans up to 100 ports from the start port.
 * @param startPort - The port to start scanning from
 * @returns Available port number, or null if none found
 */
export const findAvailablePort = forwardIpc(() => commands.findAvailablePort)

/**
 * Updates the file watcher debounce duration in the Rust backend.
 * This affects newly created watchers; existing watchers keep their original duration.
 * @param debounceMs - Debounce duration in milliseconds
 */
export const updateFileWatcherDebounce = forwardIpc(() => commands.updateFileWatcherDebounce)

/**
 * Updates the Bonjour service resolve timeout in the Rust backend.
 * This affects future service resolutions; ongoing resolutions keep their original timeout.
 * @param timeoutMs - Timeout duration in milliseconds
 */
export const updateServiceResolveTimeout = forwardIpc(() => commands.updateServiceResolveTimeout)

/**
 * Enables or disables automatic upgrade of SMB mounts to direct smb2 connections.
 * Pushed live from the settings UI whenever `network.directSmbConnection` changes.
 * @param enabled - True to enable direct SMB connections
 */
export const setDirectSmbConnection = forwardIpc(() => commands.setDirectSmbConnection)

/**
 * Keeps SMB shares Cmdr connects to inside Cmdr only (no system mount made).
 * Pushed live from the settings UI whenever `network.smbInAppOnly` changes.
 * @param enabled - True to connect SMB shares in-app-only
 */
export const setSmbInAppOnly = forwardIpc(() => commands.setSmbInAppOnly)

/**
 * Shows or hides other apps' macOS safe-save scratch (`*.sb-*`) on every drive.
 * Pushed live from the settings UI whenever `advanced.showSafeSaveFiles` changes.
 * @param show - True to show safe-save files
 */
export const setShowSafeSaveFiles = forwardIpc(() => commands.setShowSafeSaveFilesCmd)

/**
 * Shows or hides the temporary files Cmdr writes while copying.
 * Pushed live from the settings UI whenever `advanced.showStagingTempFiles` changes.
 * Only covers scratch files a running operation owns; leftovers from an
 * interrupted transfer stay visible either way.
 * @param show - True to show Cmdr's temporary files
 */
export const setShowStagingTempFiles = forwardIpc(() => commands.setShowStagingTempFilesCmd)

/**
 * Updates the SMB concurrency limit used by the batch copy engine.
 * Clamped to `1..=32` in the Rust side. Pushed live from the settings UI
 * whenever `network.smbConcurrency` changes.
 * @param value - Desired concurrency (will be clamped)
 */
export const setSmbConcurrency = forwardIpc(() => commands.setSmbConcurrencyCmd)

/**
 * Updates how many files Cmdr deletes at once on a server that takes several.
 * Clamped to `1..=64` in the Rust side. Pushed live from the settings UI
 * whenever `network.deleteConcurrency` changes; a running delete goes by it from its next file on.
 * @param value - Desired number (will be clamped)
 */
export const setDeleteConcurrency = forwardIpc(() => commands.setDeleteConcurrencyCmd)

/**
 * Sets the timeout an SMB share listing gets when its caller names none (the pane's own
 * listing of a server's shares). Pushed live whenever `network.timeout` changes.
 * @param timeoutMs - The timeout in milliseconds
 */
export const setNetworkTimeout = forwardIpc(() => commands.setNetworkTimeout)

/**
 * Sets how long an SMB share listing stays cached when its caller names no TTL. Pushed live
 * whenever `network.shareCacheDuration` changes.
 * @param durationMs - The cache duration in milliseconds
 */
export const setShareCacheDuration = forwardIpc(() => commands.setShareCacheDuration)

/**
 * Turns LLM call logging on or off. When on, every AI request and response is written to
 * `{app data dir}/llm-logs/` for debugging (local only, never transmitted). Pushed live from
 * the settings UI whenever `advanced.logLlmCalls` changes; runtime-toggleable, no restart.
 * @param enabled - True to log LLM calls
 */
export const setLogLlmCalls = forwardIpc(() => commands.setLogLlmCalls)

/**
 * Sets the Quick Look size limit: the biggest file Quick Look copies out (from an archive, a phone, or a server) to preview.
 * Pushed live whenever `advanced.quickLookSizeLimitMb` changes.
 * @param mb - The limit in decimal megabytes
 */
export async function setQuickLookSizeLimitMb(mb: number): Promise<void> {
  await commands.setQuickLookSizeLimitMb(Math.round(mb))
}

/**
 * Updates the in-RAM log-storage cap and eagerly prunes excess archived log files.
 *
 * `tauri-plugin-log` has no runtime reconfigure API, so the rotation strategy the plugin
 * was built with survives until app restart. Lowering the cap still takes immediate visual
 * effect through the eager prune; `0 ↔ non-zero` transitions and raising the cap beyond
 * the previously baked-in value require a restart (the settings UI toasts a notice).
 *
 * @param value - Cap in MB. `0` disables log storage entirely.
 */
export const setMaxLogStorageMb = unwrapVoidIpc(() => commands.setMaxLogStorageMb)

/**
 * Enables or disables the Flow B error-report auto-dispatcher.
 *
 * Pushed live from the settings UI whenever `updates.errorReports` changes. Default off
 * (opt-in by design: Flow B sends a small log snippet on user-visible errors without
 * per-event consent). Flipping this off doesn't tear down an in-flight debounce window;
 * the next user-visible error after disable simply doesn't enqueue.
 *
 * @param value - True to enable auto-send.
 */
export const setErrorReportsEnabled = forwardIpc(() => commands.setErrorReportsEnabled)

/**
 * Turns the security event log on or off. Pushed live whenever `securityLog.enabled` changes;
 * the backend writes the "turned off" line itself and ignores this while the organization
 * requires the log.
 */
export const setSecurityLogEnabled = forwardIpc(() => commands.setSecurityLogEnabled)

/**
 * The person's "Always require SMB encryption" switch. Pushed live whenever
 * `network.requireSmbEncryption` changes; the backend ORs it with the organization's policy and
 * applies it to every SMB session built from then on.
 */
export const setRequireSmbEncryption = forwardIpc(() => commands.setRequireSmbEncryption)

/**
 * Whether Cmdr counts which folders the person opens. Pushed live whenever `folderVisits.enabled`
 * changes; the organization's policy can hold it off. Once an "off" resolves, nothing is written any
 * more, also not a folder opened a moment before.
 */
export const setFolderVisitsEnabled = forwardIpc(() => commands.setFolderVisitsEnabled)

/**
 * Deletes everything kept about which folders the person opened, on every drive. `null` when it's
 * all gone. ❗ Only for the person's own confirmed click.
 */
export async function deleteAllFolderVisits(): Promise<DeleteVisitsError | null> {
  const res = await commands.deleteAllFolderVisits()
  return res.status === 'ok' ? null : res.error
}

/** Shows the security event log in Finder (its folder while there's no file yet). `null` when it worked. */
export async function revealSecurityLog(): Promise<RevealSecurityLogError | null> {
  const res = await commands.revealSecurityLog()
  return res.status === 'ok' ? null : res.error
}

/**
 * Shows this session's `cmdr.log` in the file manager (its folder while there's no file). The
 * backend's own log folder, which Tauri's `appLogDir()` isn't in dev or in a Store install.
 * `null` when it worked.
 */
export async function revealLogFile(): Promise<RevealLogError | null> {
  const res = await commands.revealLogFile()
  return res.status === 'ok' ? null : res.error
}

/**
 * Enables or disables the virtual `.git` portal. When off, navigating into `.git` shows the raw
 * on-disk contents instead of the branches/tags/commits virtual folders.
 *
 * Pushed live from the settings UI whenever `fileExplorer.git.showVirtualGitPortal` changes.
 *
 * @param enabled - True to keep the portal active, false to fall back to raw `.git` listings.
 */
export const setShowVirtualGitPortal = forwardIpc(() => commands.setShowVirtualGitPortal)

/**
 * The person's edits to which names Cmdr browses as archives (Settings › Opening files), as the
 * backend takes them. Extensions are lowercase with no leading dot.
 */
export type { ArchiveExtensionOverrides } from '#lib/ipc/bindings.js'

/**
 * Tells the backend which extensions the person added to or removed from the archive lists, so
 * its listings flag them (`isArchive`) and its boundary checks agree with the frontend's. Pushed
 * at startup and whenever one of the `behavior.archiveExtensions.*` settings changes.
 */
export const setArchiveExtensions = forwardIpc(() => commands.setArchiveExtensions)

// ============================================================================
// MCP server commands
// ============================================================================

/** Result of an MCP server lifecycle transition. */
export type { McpServerOutcome } from '#lib/ipc/bindings.js'

/**
 * Starts or stops the HTTP door (debug and E2E builds; the agent socket is `setAgentsEnabled`'s). Pass the current port so it binds correctly on enable.
 * On enable, a busy port yields `{ kind: 'portInUse' }` and leaves the server as it was.
 */
export async function setMcpEnabled(enabled: boolean, port: number): Promise<McpServerOutcome> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic command (<R: Runtime>), excluded from specta bindings
  return invoke<McpServerOutcome>('set_mcp_enabled', { enabled, port })
}

/**
 * Restarts the running MCP server on a new port (zero-downtime). No-op (`{ kind: 'stopped' }`)
 * if the server isn't running; a busy port yields `{ kind: 'portInUse' }` and keeps the
 * server on its current port.
 */
export async function setMcpPort(port: number): Promise<McpServerOutcome> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic command (<R: Runtime>), excluded from specta bindings
  return invoke<McpServerOutcome>('set_mcp_port', { port })
}

/**
 * Starts or stops the agent socket (`agents.enabled`), in every build, and resolves to whether it
 * listens afterward. The HTTP door is untouched.
 */
export async function setAgentsEnabled(enabled: boolean): Promise<boolean> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic command (<R: Runtime>), excluded from specta bindings
  return invoke<boolean>('set_agents_enabled', { enabled })
}

/** Returns whether the HTTP door is currently running (debug and E2E builds). */
export const getMcpRunning = forwardIpc(() => commands.getMcpRunning)

/** Returns whether the agent socket listens right now, so `cmdr mcp` can reach this Cmdr. */
export const getAgentSocketListening = forwardIpc(() => commands.getAgentSocketListening)

/** Returns the port the MCP server is actually listening on, or null if not running. */
export const getMcpPort = forwardIpc(() => commands.getMcpPort)

// ============================================================================
// Indexing commands
// ============================================================================

/**
 * Toggles drive indexing on or off.
 * When enabled: starts scanning (resumes from existing DB if available).
 * When disabled: stops all scans and watchers; DB stays on disk.
 */
export const setIndexingEnabled = unwrapVoidIpc(() => commands.setIndexingEnabled)

/**
 * Live-applies the master "Index image contents" toggle (`mediaIndex.enabled`) to the
 * backend `media_index` enrichment scheduler. Enabling clears any prior memory-watchdog
 * stop so enrichment resumes on the next scan completion; disabling makes the scheduler
 * no-op. No restart needed.
 */
export const setImageIndexEnabled = forwardIpc(() => commands.setImageIndexEnabled)

/**
 * Live-applies the operation log's recording switch (`operationLog.enabled`). Off stops the
 * backend journaling NEW operations, so they can't be undone; one already running keeps the
 * decision it started with. No restart needed.
 */
export const setOperationLogEnabled = forwardIpc(() => commands.setOperationLogEnabled)

/**
 * Opens the backend FDA gate: clears the pending flag, starts the MTP watcher, and starts
 * the drive indexer.
 *
 * At launch the backend defers all of that whenever the OS reports Full Disk Access as not
 * granted and the user hasn't answered Deny. Otherwise, recursively scanning from `/` triggers
 * macOS native permission popups (iCloud, Photos, etc.) that stack on top of the in-app FDA
 * modal.
 *
 * Two callers: step 1's Deny button, so indexing starts within the same session, and
 * `routes/(main)/startup-gates.ts` on a launch that reaches the explorer without showing the
 * FDA question at all. The "Allow" path needs neither: the user restarts the app, and the
 * launch-time gate passes via the OS check.
 *
 * Idempotent: a no-op when indexing is already running or initializing.
 */
export const startIndexingAfterFdaDecision = unwrapVoidIpc(() => commands.startIndexingAfterFdaDecision)

/** Index directory stats returned by the batch lookup. */
export interface DirStats {
  path: string
  recursiveSize: number
  recursivePhysicalSize: number
  recursiveFileCount: number
  recursiveDirCount: number
  /** `true` if the subtree contains any symlinks (whose content is omitted from the recursive size). */
  recursiveHasSymlinks: boolean
  /** What the folder's Size cell shows under each "Size display" setting, decided by the backend. */
  shownSize: ShownSizes
  /**
   * `true` while the indexer still has unprocessed writes affecting this
   * directory or a descendant (a big delete/copy in flight), so its recursive
   * size is mid-update. Drives the per-row "size updating" hourglass. Optional
   * so test fixtures and pre-field callers stay valid; the backend always sets
   * it, and consumers treat absent as `false`.
   */
  recursiveSizePending?: boolean
  /**
   * `true` when `recursiveSize` is an exact total, `false` when it's a lower
   * bound (some subtree was never listed). Derived backend-side from the
   * subtree's coverage; the UI renders an exact size when `true`, a `≥` lower
   * bound (or `—` when size is 0) when `false`. Optional so test fixtures and
   * pre-field callers stay valid; absent is treated as `true` (exact).
   */
  recursiveSizeComplete?: boolean
  /**
   * `true` when the exact `recursiveSize` is accurate-but-stale (computed at an
   * older volume epoch than the current one). Only meaningful when
   * `recursiveSizeComplete` is `true`; drives the muted "stale" treatment.
   * Optional; absent is treated as `false` (fresh).
   */
  recursiveSizeStale?: boolean
}

/**
 * Fetches index stats for a batch of directory paths.
 * Returns one entry per input path (null if the path has no index data yet).
 */
export async function getDirStatsBatch(paths: string[]): Promise<(DirStats | null)[]> {
  const res = await commands.getDirStatsBatch(paths)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

// ============================================================================
// System memory
// ============================================================================

/** System RAM breakdown in bytes. Categories are non-overlapping and sum to `totalBytes`. */
export interface SystemMemoryInfo {
  totalBytes: number
  /** Wired + compressor-occupied memory (kernel, drivers; can't be freed). */
  wiredBytes: number
  /** App memory: active + inactive - purgeable (process memory the user can free by quitting apps). */
  appBytes: number
  /** Free: free + purgeable + speculative (available for new allocations). */
  freeBytes: number
}

/** Returns system RAM breakdown for the RAM gauge. */
export const getSystemMemoryInfo = forwardIpc(() => commands.getSystemMemoryInfo)

// ============================================================================
// AI commands
// ============================================================================

export type AiStatus = 'unavailable' | 'offer' | 'downloading' | 'installing' | 'available'

// The model-download progress payload is now generated by `tauri-specta`
// (the `ai-download-progress` typed event). Keep the `AiDownloadProgress`
// name as a re-export alias so existing consumers' imports stay stable.
export type { DownloadProgress as AiDownloadProgress } from '#lib/ipc/bindings.js'

/** Information about the current AI model. */
export interface AiModelInfo {
  id: string
  displayName: string
  sizeBytes: number
  /** Bytes per token for KV cache (used for memory estimation) */
  kvBytesPerToken: number
  /** Base memory overhead in bytes (model weights + compute buffers) */
  baseOverheadBytes: number
}

/** Runtime status of the AI subsystem, as the backend generates it (`ai/manager.rs`). */
export type { AiRuntimeStatus } from '#lib/ipc/bindings.js'

/** Returns the current AI subsystem status. */
export const getAiStatus = forwardIpc(() => commands.getAiStatus)

/** Returns information about the current AI model. */
export const getAiModelInfo = forwardIpc(() => commands.getAiModelInfo)

/** Starts downloading the AI model and inference runtime. */
export async function startAiDownload(): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('start_ai_download')
}

/** Cancels an in-progress AI download. */
export const cancelAiDownload = forwardIpc(() => commands.cancelAiDownload)

/** Uninstalls the AI model and binary, resets state. */
export const uninstallAi = forwardIpc(() => commands.uninstallAi)

/** Returns the full runtime status of the AI subsystem. */
export const getAiRuntimeStatus = forwardIpc(() => commands.getAiRuntimeStatus)

/** Outcome of a `configureAi` push. */
export type { ConfigureAiOutcome } from '#lib/ipc/bindings.js'

/**
 * Pushes AI config to the backend. Starts the local server when the provider is local, the model is
 * installed, and `unloadWhenIdle` is off; with it on, the model loads on the first AI request.
 *
 * Takes the cloud provider's ID, NOT its API key: the backend reads the key from the OS secret
 * store itself, so the key never passes through this window. See `docs/security.md` § "AI API keys".
 */
export async function configureAi(
  provider: string,
  contextSize: number,
  cloudProviderId: string,
  cloudBaseUrl: string,
  cloudModel: string,
  cloudRequiresApiKey: boolean,
  unloadWhenIdle: boolean,
): Promise<ConfigureAiOutcome> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  return invoke('configure_ai', {
    provider,
    contextSize,
    cloudProviderId,
    cloudBaseUrl,
    cloudModel,
    cloudRequiresApiKey,
    unloadWhenIdle,
  })
}

/** Stops the local llama-server without uninstalling. */
export const stopAiServer = forwardIpc(() => commands.stopAiServer)

/** Starts the local llama-server with the given context size. */
export async function startAiServer(ctxSize: number): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('start_ai_server', { ctxSize })
}

export type { AiConnectionCheckResult } from '#lib/ipc/bindings.js'

/**
 * Checks connectivity to a cloud provider's endpoint. A problem comes back typed
 * (`AiConnectionProblem`), never as a sentence, so the UI words it in translated copy.
 *
 * Takes the provider's ID, NOT its API key: the backend reads the stored key itself. A key the
 * user has typed but not yet saved isn't visible to this check, so flush the pending save first.
 */
export const checkAiConnection = forwardIpc(() => commands.checkAiConnection)

export type { AiModelLimits } from '#lib/ipc/bindings.js'

/**
 * A model's context window and longest reply, for Settings › AI: the provider's own figures
 * when its model list reported them, else Cmdr's built-in guess for the window (`source`
 * says which), else nothing. Reads a cache, never waits on the network; a missing catalog
 * starts a background fetch, and `onAiModelCapabilitiesChanged` says when to ask again.
 */
export const getAiModelLimits = forwardIpc(() => commands.getAiModelLimits)

/** A provider's model list arrived with new windows: re-read `getAiModelLimits`. No payload. */
export const onAiModelCapabilitiesChanged = listenVoidEvent(() => events.aiModelCapabilitiesChanged)

/**
 * For each base URL, the organization's refusal of cloud AI sending there, or `null` when it may:
 * the provider picker renders a refused preset disabled, and a typed endpoint is judged once
 * entered. Local and instant (no request); a URL, never a key, crosses IPC.
 */
export const cloudAiHostVerdicts = forwardIpc(() => commands.cloudAiHostVerdicts)

// ============================================================================
// AI API key storage (OS secret store, not settings.json)
// ============================================================================

/** Stores the API key for a cloud provider in the OS secret store (macOS Keychain etc.). */
export const saveAiApiKey = unwrapVoidIpc(() => commands.saveAiApiKey, throwAiSecretError)

/** What a window may know about a stored key: that there is one, and an opaque fingerprint. */
export interface AiApiKeyStatus {
  isSet: boolean
  /** Changes when the key changes; empty when none is stored. Not derivable back to the key. */
  fingerprint: string
}

/**
 * Returns whether a key is stored for the provider, plus an opaque fingerprint.
 *
 * ❌ There is deliberately no way to read the key back. If you need it, you need it in the Rust
 * backend, which reads the secret store directly. See `docs/security.md` § "AI API keys".
 */
export const getAiApiKeyStatus = unwrapIpc(() => commands.getAiApiKeyStatus, throwAiSecretError)

/** Removes the stored API key for a cloud provider. Idempotent. */
export const deleteAiApiKey = unwrapVoidIpc(() => commands.deleteAiApiKey, throwAiSecretError)

/**
 * Replaces a provider's custom HTTP headers (an enterprise gateway's) in the OS secret store. A row
 * with `value: null` keeps the value already stored under its name. The backend validates every row:
 * a refusal comes back typed per row, and then nothing is saved.
 */
export const saveAiCustomHeaders = unwrapIpc(() => commands.saveAiCustomHeaders, throwAiSecretError)

/**
 * The stored custom headers' names plus per-value fingerprints.
 *
 * ❌ There is deliberately no way to read a value back, like the API key's (`docs/security.md`
 * § "AI API keys").
 */
export const getAiCustomHeadersStatus = unwrapIpc(() => commands.getAiCustomHeadersStatus, throwAiSecretError)

// ============================================================================
// E2E test support
// ============================================================================

/**
 * Returns the CMDR_E2E_START_PATH env var when the automation feature is enabled.
 * Returns null when the feature is disabled or the env var is not set.
 */
export async function getE2eStartPath(): Promise<string | null> {
  try {
    return await commands.getE2eStartPath()
  } catch {
    return null
  }
}

/**
 * Returns true when the running binary is under an E2E harness
 * (`CMDR_E2E_MODE=1`). Returns false when not, or when the backend isn't
 * reachable (non-Tauri context, like a Vitest run).
 */
export async function isE2eMode(): Promise<boolean> {
  try {
    return await commands.isE2eMode()
  } catch {
    return false
  }
}

/**
 * Returns which automated run launched the binary: `'e2e'` (`CMDR_E2E_MODE=1`), `'capture'`
 * (`CMDR_I18N_CAPTURE=1` on top of it), or `'none'`. Answers `'none'` when the backend isn't
 * reachable (non-Tauri context, like a Vitest run).
 */
export async function getAutomatedRun(): Promise<AutomatedRun> {
  try {
    return await commands.getAutomatedRun()
  } catch {
    return 'none'
  }
}

/**
 * Returns true when `CMDR_FORCE_ONBOARDING` is set in the running binary's environment.
 * The frontend uses this to bypass the `isOnboarded` gate and surface the onboarding wizard
 * regardless of persisted state. Returns false when not set, or when the backend isn't
 * reachable (non-Tauri context, like a Vitest run).
 */
export async function isForceOnboarding(): Promise<boolean> {
  try {
    return await commands.isForceOnboarding()
  } catch {
    return false
  }
}

/** Wire-format event for streaming folder suggestions. */
export type { SuggestionStreamEvent } from '#lib/ipc/bindings.js'

/** Handle returned by `streamFolderSuggestions`. */
export interface FolderSuggestionsStream {
  /** Resolves when the backend command returns (after Done/Cancelled/Failed has been delivered). */
  promise: Promise<void>
  /** Cancels the in-flight stream. Idempotent; safe to call after natural completion. */
  cancel: () => Promise<void>
}

/**
 * Streams folder name suggestions, calling `onEvent` for each event from the backend.
 *
 * The backend always resolves the IPC promise to `void`; all signaling (suggestions,
 * completion, cancellation, failure) goes through the channel. Cancel via the returned
 * handle, not by ignoring the promise: Tauri 2's `Channel::send` is fire-and-forget,
 * so the backend cannot detect frontend abandonment without the explicit cancel command.
 */
export function streamFolderSuggestions(
  listingId: string,
  currentPath: string,
  includeHidden: boolean,
  onEvent: (event: SuggestionStreamEvent) => void,
): FolderSuggestionsStream {
  const requestId = crypto.randomUUID()
  const channel = new Channel<SuggestionStreamEvent>()
  channel.onmessage = onEvent
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- streaming Channel<T> not specta-friendly yet; tracked for follow-up
  const promise = invoke('stream_folder_suggestions', {
    requestId,
    listingId,
    currentPath,
    includeHidden,
    onEvent: channel,
  }).then(
    () => undefined,
    () => undefined, // Tauri command is contracted to return Ok(()), but webview teardown can reject; swallow.
  )
  const cancel = async (): Promise<void> => {
    try {
      // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- streaming Channel<T> not specta-friendly yet; tracked for follow-up
      await invoke('cancel_folder_suggestions', { requestId })
    } catch {
      // Idempotent: entry may already be gone.
    }
  }
  return { promise, cancel }
}
