/**
 * Reactive per-repo git state store.
 *
 * Each `FilePane` calls `subscribeToRepo(repoRoot)` once, gets an entry that
 * updates reactively as `git-state-changed` events arrive, and calls
 * `unsubscribe(repoRoot)` on unmount or path-off-repo.
 */
import { type UnlistenFn } from '@tauri-apps/api/event'
import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import type { RepoInfo } from '#lib/ipc/bindings.js'
import { getGitRepoInfo, onGitStateChanged, subscribeGitState, unsubscribeGitState } from '#lib/tauri-commands/index.js'

// Re-export the generated `RepoInfo` so existing importers (`RepoChip`, `FilePane`,
// tests) keep their `from './git-store.svelte'` import path.
export type { RepoInfo }

interface RepoEntry {
  refcount: number
  info: RepoInfo
}

/**
 * In-flight backend subscribes, keyed by `repoRoot`. A new subscribe registers
 * its promise here synchronously (before any `await`) so concurrent callers for
 * the same repo coalesce onto one `commands.subscribeGitState` round-trip
 * instead of each issuing their own — which would leave the backend refcount
 * one ahead of the FE map and leak the `.git` watcher for the session.
 */
// eslint-disable-next-line svelte/prefer-svelte-reactivity -- not reactive state; transient coalescing bookkeeping consumed only inside `subscribeToRepo`, never rendered.
const inflight = new Map<string, Promise<RepoInfo>>()

// ❗ A `SvelteMap`: `$state` doesn't make a plain `Map` reactive, so readers would never hear an update.
const repos = new SvelteMap<string, RepoEntry>()
let unlisten: UnlistenFn | null = null
/** Counts `git-state-changed` events, so a lookup can tell that a newer answer overtook it. */
let eventsHeard = 0

/** Replaces a subscribed repo's info, which is what readers hear. */
function setInfo(repoRoot: string, info: RepoInfo): void {
  const entry = repos.get(repoRoot)
  if (entry) repos.set(repoRoot, { ...entry, info })
}

async function ensureListener(): Promise<void> {
  if (unlisten) return
  unlisten = await onGitStateChanged((payload) => {
    eventsHeard += 1
    setInfo(payload.repoRoot, payload.info)
  })
}

/**
 * Subscribes to live updates for the repo at `repoRoot`. Returns the current
 * `RepoInfo` synchronously so the chip never sees a flash of empty state.
 */
export async function subscribeToRepo(repoRoot: string): Promise<RepoInfo> {
  // Already-subscribed repo: bump the refcount synchronously and we're done.
  const existing = repos.get(repoRoot)
  if (existing) {
    existing.refcount += 1
    return existing.info
  }

  // A concurrent caller already started subscribing this repo: join its
  // in-flight backend round-trip. We bump the refcount NOW (before awaiting),
  // because the racer who started it will write `{ refcount: 1 }` when it
  // resolves; our increment lands on top once that entry exists.
  const pending = inflight.get(repoRoot)
  if (pending) {
    const info = await pending
    const entry = repos.get(repoRoot)
    if (entry) entry.refcount += 1
    return info
  }

  // First subscriber for this repo. Register the in-flight promise
  // synchronously, before any `await`, so concurrent callers coalesce onto it.
  const subscribe = (async (): Promise<RepoInfo> => {
    await ensureListener()
    const info = await subscribeGitState(repoRoot)
    repos.set(repoRoot, { refcount: 1, info })
    return info
  })()
  inflight.set(repoRoot, subscribe)
  try {
    return await subscribe
  } finally {
    inflight.delete(repoRoot)
  }
}

/**
 * Drops one subscriber for the repo. The watcher tears down on the last
 * unsubscribe.
 */
export async function unsubscribeFromRepo(repoRoot: string): Promise<void> {
  // Untracked: a pane drops its subscription from inside its `$effect`, which mustn't re-run on the repo.
  const entry = untrack(() => repos.get(repoRoot))
  if (!entry) return
  entry.refcount -= 1
  if (entry.refcount <= 0) {
    repos.delete(repoRoot)
    await unsubscribeGitState(repoRoot)
  }
}

/**
 * Reads a subscribed repo's current `RepoInfo`, reactively: `null` when nobody subscribes to it.
 * `git-browser-sync.svelte.ts` reads it for the pane's chip.
 */
export function getRepoInfo(repoRoot: string): RepoInfo | null {
  return repos.get(repoRoot)?.info ?? null
}

/**
 * One-shot, no-subscription lookup. Returns `null` if the path isn't inside
 * a git repo or the lookup timed out.
 *
 * The answer also refreshes a subscribed repo's entry: the watcher covers the git dir only, so an
 * edited file turns up here first. Unless an event came in meanwhile, which is the newer answer.
 */
export async function lookupRepoInfo(path: string): Promise<RepoInfo | null> {
  const heardBefore = eventsHeard
  const { data } = await getGitRepoInfo(path)
  if (data && eventsHeard === heardBefore) setInfo(data.repoRoot, data)
  return data
}
