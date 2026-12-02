// Settings commands and AI-related commands

import { Channel, invoke } from '@tauri-apps/api/core'
import type { AiApiKeyError, RevealSecurityLogError } from '#lib/ipc/bindings.js'
import { commands, events, type AutomatedRun } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { throwAiSecretError } from '#lib/settings/sections/ai-secret-error.js'

// ============================================================================
// Settings commands
// ============================================================================

export const getRestrictedWindowSettings = forwardIpc(() => commands.getRestrictedWindowSettings)

export const getRestrictedWindowShortcuts = forwardIpc(() => commands.getRestrictedWindowShortcuts)

export const recordSettingsDefaults = forwardIpc(() => commands.recordSettingsDefaults)

export const onSettingsChanged = listenEvent(() => events.settingsChanged)

/** Passthrough: the caller checks the typed `Result` before logging. */
export const persistRestrictedWindowSetting = forwardIpc(() => commands.persistRestrictedWindowSetting)

export const checkPortAvailable = forwardIpc(() => commands.checkPortAvailable)

export const findAvailablePort = forwardIpc(() => commands.findAvailablePort)

export const updateFileWatcherDebounce = forwardIpc(() => commands.updateFileWatcherDebounce)

export const updateServiceResolveTimeout = forwardIpc(() => commands.updateServiceResolveTimeout)

export const setDirectSmbConnection = forwardIpc(() => commands.setDirectSmbConnection)

export const setShowSafeSaveFiles = forwardIpc(() => commands.setShowSafeSaveFilesCmd)

export const setShowStagingTempFiles = forwardIpc(() => commands.setShowStagingTempFilesCmd)

export const setSmbConcurrency = forwardIpc(() => commands.setSmbConcurrencyCmd)

export const setNetworkTimeout = forwardIpc(() => commands.setNetworkTimeout)

export const setShareCacheDuration = forwardIpc(() => commands.setShareCacheDuration)

export const setLogLlmCalls = forwardIpc(() => commands.setLogLlmCalls)

export const setMaxLogStorageMb = unwrapVoidIpc(() => commands.setMaxLogStorageMb)

export const setErrorReportsEnabled = forwardIpc(() => commands.setErrorReportsEnabled)

export const setSecurityLogEnabled = forwardIpc(() => commands.setSecurityLogEnabled)

export const setRequireSmbEncryption = forwardIpc(() => commands.setRequireSmbEncryption)

/** Shows the security event log in Finder (its folder while there's no file yet). `null` when it worked. */
export async function revealSecurityLog(): Promise<RevealSecurityLogError | null> {
  const res = await commands.revealSecurityLog()
  return res.status === 'ok' ? null : res.error
}

export const setShowVirtualGitPortal = forwardIpc(() => commands.setShowVirtualGitPortal)

// ============================================================================
// MCP server commands
// ============================================================================

/**
 * Result of an MCP server lifecycle transition. Mirrors the Rust `McpServerOutcome` enum
 * (`apps/desktop/src-tauri/src/mcp/server.rs`); the wire shape is pinned by the
 * `mcp_server_outcome_json_shape` Rust test. Discriminated on `kind` so callers branch on a
 * typed tag, never a message string (AGENTS.md § "No string-matching state classification").
 * Hand-maintained because `set_mcp_*` are generic over `R: Runtime` and excluded from the
 * specta bindings (see `lib/ipc/CLAUDE.md` § Excluded commands).
 */
export type McpServerOutcome =
  | { kind: 'running'; port: number }
  | { kind: 'stopped' }
  | { kind: 'portInUse'; requested: number }

/**
 * Starts or stops the MCP server. Pass the current port so it binds correctly on enable.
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

export const getMcpRunning = forwardIpc(() => commands.getMcpRunning)

export const getMcpPort = forwardIpc(() => commands.getMcpPort)

// ============================================================================
// Indexing commands
// ============================================================================

export const setIndexingEnabled = unwrapVoidIpc(() => commands.setIndexingEnabled)

export const setImageIndexEnabled = forwardIpc(() => commands.setImageIndexEnabled)

export const setOperationLogEnabled = forwardIpc(() => commands.setOperationLogEnabled)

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

/** Fetches index stats for a batch of directory paths (null if no index data yet). */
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

/** Runtime status of the AI subsystem. */
export interface AiRuntimeStatus {
  serverRunning: boolean
  serverStarting: boolean
  pid: number | null
  port: number | null
  modelInstalled: boolean
  modelName: string
  modelSizeBytes: number
  downloadInProgress: boolean
  localAiSupported: boolean
  kvBytesPerToken: number
  baseOverheadBytes: number
}

export const getAiStatus = forwardIpc(() => commands.getAiStatus)

export const getAiModelInfo = forwardIpc(() => commands.getAiModelInfo)

/** Starts downloading the AI model and inference runtime. */
export async function startAiDownload(): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('start_ai_download')
}

export const cancelAiDownload = forwardIpc(() => commands.cancelAiDownload)

export const uninstallAi = forwardIpc(() => commands.uninstallAi)

export const getAiRuntimeStatus = forwardIpc(() => commands.getAiRuntimeStatus)

/** Outcome of a `configureAi` push. */
export interface ConfigureAiOutcome {
  /**
   * Set when the provider's key exists but the OS secret store wouldn't hand it
   * over. Typed, so the toast branches on the variant rather than on the store's
   * own English (`describeSecretError`).
   */
  secretStoreError: AiApiKeyError | null
}

/**
 * Pushes AI config to the backend. Triggers server start if provider is local + model installed.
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
): Promise<ConfigureAiOutcome> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  return invoke('configure_ai', {
    provider,
    contextSize,
    cloudProviderId,
    cloudBaseUrl,
    cloudModel,
    cloudRequiresApiKey,
  })
}

export const stopAiServer = forwardIpc(() => commands.stopAiServer)

/** Starts the local llama-server with the given context size. */
export async function startAiServer(ctxSize: number): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('start_ai_server', { ctxSize })
}

export type { AiConnectionCheckResult } from '#lib/ipc/bindings.js'

/** Flush any pending API-key save before calling; backend reads the stored key itself. */
export const checkAiConnection = forwardIpc(() => commands.checkAiConnection)

export type { AiModelLimits } from '#lib/ipc/bindings.js'

export const getAiModelLimits = forwardIpc(() => commands.getAiModelLimits)

export const onAiModelCapabilitiesChanged = listenVoidEvent(() => events.aiModelCapabilitiesChanged)

export const cloudAiHostVerdicts = forwardIpc(() => commands.cloudAiHostVerdicts)

// ============================================================================
// AI API key storage (OS secret store, not settings.json)
// ============================================================================

export const saveAiApiKey = unwrapVoidIpc(() => commands.saveAiApiKey, throwAiSecretError)

/** What a window may know about a stored key: that there is one, and an opaque fingerprint. */
export interface AiApiKeyStatus {
  isSet: boolean
  /** Changes when the key changes; empty when none is stored. Not derivable back to the key. */
  fingerprint: string
}

/** ❌ There is deliberately no way to read the key back (see `docs/security.md` § "AI API keys"). */
export const getAiApiKeyStatus = unwrapIpc(() => commands.getAiApiKeyStatus, throwAiSecretError)

export const deleteAiApiKey = unwrapVoidIpc(() => commands.deleteAiApiKey, throwAiSecretError)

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

/** Wire-format event for streaming folder suggestions. Mirrors the Rust enum. */
export type SuggestionStreamEvent =
  | { type: 'suggestion'; name: string }
  | { type: 'done' }
  | { type: 'cancelled' }
  | { type: 'failed' }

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
