import type { UnlistenFn } from '@tauri-apps/api/event'
import type { ShownSizes, TagCoverage, TagRef } from '#lib/ipc/bindings.js'

// Shared IPC types and wrapper helpers for backend communication.
//
// ❌ There is deliberately no generic "IPC error" type here any more. Every
// command family ships its OWN typed error enum, which the frontend renders from
// through the message catalog (`#lib/ipc/typed-failure.ts` carries one across a
// throw). A shared `{ message, timedOut }` shape is how a typed refusal used to
// become an untranslated English sentence in front of a person.

type IpcResult<T, E> = { status: 'ok'; data: T } | { status: 'error'; error: E }

/**
 * Wraps a lazy getter for a `Result<T, E>` command, unwrapping `'ok'` to `T` and throwing on `'error'`.
 * Lazy lookup preserves Vitest partial `commands` mocks and `vi.spyOn(commands, …)` mutations.
 */
export function unwrapIpc<A extends unknown[], T, E>(
  getFn: () => (...args: A) => Promise<IpcResult<T, E>>,
  onError?: (error: E) => never,
): (...args: A) => Promise<T> {
  return async (...args) => {
    const res = await getFn()(...args)
    if (res.status === 'ok') return res.data
    if (onError) onError(res.error)
    throwIpcError(res.error)
  }
}

/**
 * Wraps a lazy getter for a `Result<null, E>` command as `Promise<void>` (`undefined` on `'ok'`),
 * matching existing void wrappers rather than exposing specta's `null`.
 */
export function unwrapVoidIpc<A extends unknown[], E>(
  getFn: () => (...args: A) => Promise<IpcResult<null, E>>,
  onError?: (error: E) => never,
): (...args: A) => Promise<void> {
  return async (...args) => {
    const res = await getFn()(...args)
    if (res.status === 'ok') return
    if (onError) onError(res.error)
    throwIpcError(res.error)
  }
}

/**
 * Forwards an infallible command via a lazy getter so partial `commands` mocks and spies stay intact.
 * Always returns a Promise even if a test mocks the underlying Tauri `invoke` with `vi.fn()`.
 */
export function forwardIpc<A extends unknown[], R>(
  getFn: () => (...args: A) => Promise<R>,
): (...args: A) => Promise<R> {
  return async (...args) => {
    const res = await getFn()(...args)
    return res
  }
}

/**
 * Wraps a typed `tauri-specta` event (`events.*`) so callers receive `event.payload` directly.
 */
export function listenEvent<P>(
  getEv: () => { listen: (cb: (event: { payload: P }) => void) => Promise<UnlistenFn> },
): (handler: (payload: P) => void) => Promise<UnlistenFn> {
  return async (handler) => {
    const unlisten = await getEv().listen((event) => {
      handler(event.payload)
    })
    return unlisten
  }
}

/**
 * Wraps a payloadless `tauri-specta` event (`events.*` with `null` payload).
 */
export function listenVoidEvent(
  getEv: () => { listen: (cb: () => void) => Promise<UnlistenFn> },
): (handler: () => void) => Promise<UnlistenFn> {
  return async (handler) => {
    const unlisten = await getEv().listen(() => {
      handler()
    })
    return unlisten
  }
}

/**
 * Wraps a backend result with a flag indicating whether the operation timed out.
 * Used by commands returning collections or Option so the frontend can distinguish
 * "genuinely empty/none" from "timed out before completing."
 */
export interface TimedOut<T> {
  data: T
  timedOut: boolean
}

/**
 * Throws a wire error value as an actual `Error`, satisfying
 * `@typescript-eslint/only-throw-error`, with the original properties copied
 * onto it so a catch site can still read them.
 *
 * `Error.message` is a best-effort DIAGNOSTIC for logs and generic consumers.
 * ❌ Nothing a user reads comes from it: a command family whose refusal reaches
 * a human throws a `TypedFailure` subclass instead and words it from the catalog
 * (`#lib/ipc/typed-failure.ts`).
 *
 * A tagged wire error (`{ type: 'timedOut', … }`, the shape every typed command
 * family ships) becomes `Error("timedOut")` rather than a blob of JSON, so a log
 * line names the REASON. Plain strings become `new Error(string)`; anything else
 * falls back to JSON.
 *
 * Use this in typed-bindings error paths:
 *   if (res.status === 'error') throwIpcError(res.error)
 */
export function throwIpcError(error: unknown): never {
  if (error instanceof Error) throw error
  if (typeof error === 'string') throw new Error(error)
  if (typeof error === 'object' && error !== null) {
    const fields = error as Record<string, unknown>
    for (const key of ['message', 'type', 'kind'] as const) {
      if (typeof fields[key] === 'string') throw Object.assign(new Error(fields[key]), error)
    }
  }
  throw new Error(JSON.stringify(error))
}

// ============================================================================
// Search types
// ============================================================================

export type PatternType = 'glob' | 'regex'

export interface SearchResult {
  entries: SearchResultEntry[]
  totalCount: number
  /** Scope paths that couldn't be searched because their volume has no index (an unindexed NAS share, an ejected drive). Empty on a fully-covered search. */
  uncoveredScopes?: string[]
  /** Scope paths that routed to an indexed volume but weren't found in its index (a typo, a since-deleted folder). Empty when every scope path resolved. */
  unresolvedScopes?: string[]
  /** The one volume this search covered, as the backend's routing resolved it. Lets a caller act on a coverage gap against the right drive instead of re-deriving it from the path. */
  targetVolumeId?: string
  /** Whether the drive's Finder tags could answer a query with tags in it. */
  tagCoverage?: TagCoverage
}

export interface SearchResultEntry {
  name: string
  path: string
  parentPath: string
  isDirectory: boolean
  size: number | null
  modifiedAt: number | null
  iconId: string
  /** What the hit's Size cell shows under each "Size display" setting, decided by the backend. */
  shownSize: ShownSizes
  /** Its Finder tags, in the order they were added. Absent when it has none. */
  tags?: TagRef[]
}

export interface PrepareResult {
  ready: boolean
  entryCount: number
  /**
   * Whether a background load is in flight, so a `search-index-ready` naming this volume is
   * coming. `false` alongside `ready: false` is the terminal "there is no index to load here":
   * the dialog stops waiting and runs the search, which answers with its coverage gap named.
   */
  loading: boolean
}

export interface ParsedScope {
  includePaths: string[]
  excludePatterns: string[]
}
