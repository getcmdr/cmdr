/**
 * What changed between two lists of files being edited, as the few things worth saying. The backend
 * sends whole lists; this finds a first save, an ended session, a finished answer. Pure: the store
 * keeps the wishes, `edit-toasts.ts` says the news.
 */

import type { RemoteEdit } from '#lib/ipc/bindings.js'

/**
 * Something the person asked for whose end shows only in a later list. ❗ A session that leaves the
 * list with no `stop` wish isn't “stopped”: Cmdr ends one by itself too, and that's not news.
 */
export type EditWish =
  | { type: 'stop'; trashed: boolean; offersPutBack: boolean }
  | { type: 'saveCopy' | 'saveNew'; fileName: string }
  | { type: 'useServers' }
  | { type: 'putBack' }

/** A wish on its way: whether its file has moved since, so the state it started from can't pass for its end. */
export interface PendingWish {
  wish: EditWish
  moved: boolean
  /** When the server got the newest save, as the wish was made. */
  savedAt: number | null
}

export type EditNews =
  | { type: 'firstSave'; edit: RemoteEdit }
  | { type: 'stopped'; edit: RemoteEdit; trashed: boolean; offersPutBack: boolean }
  | { type: 'savedAsNew'; edit: RemoteEdit; wish: Extract<EditWish, { type: 'saveCopy' | 'saveNew' }> }
  | { type: 'usingServers'; edit: RemoteEdit }
  | { type: 'putBackDone'; edit: RemoteEdit }
  /** Saves the last run left: every one that's still so, whenever a new one shows up. */
  | { type: 'kept'; edits: RemoteEdit[] }
  /** Needs the person, or waits for the server: what a screen reader hears. */
  | { type: 'problem'; edit: RemoteEdit }

export interface NewsInput {
  /** `null` for the first list of a window. */
  before: readonly RemoteEdit[] | null
  after: readonly RemoteEdit[]
  wishes: ReadonlyMap<string, PendingWish>
}

export interface NewsOutput {
  news: EditNews[]
  /** The wishes still on their way. */
  wishes: Map<string, PendingWish>
}

export function savedAtOf({ status }: RemoteEdit): number | null {
  return status.type === 'saved' ? status.at : null
}

export function isKept({ status }: RemoteEdit): boolean {
  return status.type === 'unsent' && status.reason === 'keptFromLastRun'
}

function isProblem(edit: RemoteEdit): boolean {
  return edit.status.type === 'waiting' || needsAnswer(edit)
}

/** Waits for the person's own word: nothing about this file goes on by itself. */
export function needsAnswer({ status }: RemoteEdit): boolean {
  if (status.type === 'unsent') return status.reason === 'emptied'
  return status.type === 'conflict' || status.type === 'refused' || status.type === 'unrecognized'
}

/** A file that wasn't listed is now, because of a save (F4 lists one from the start, unchanged). */
function isFirstSave(was: RemoteEdit | undefined, edit: RemoteEdit): boolean {
  if (!edit.listed || was?.listed === true || isKept(edit)) return false
  return edit.status.type !== 'opening' && edit.status.type !== 'clean'
}

/** Whether a wish has come true, or won't by itself, or is still on its way. */
function settle(pending: PendingWish, was: RemoteEdit | undefined, now: RemoteEdit): 'done' | 'off' | 'pending' {
  const turned = was !== undefined && was.status.type !== now.status.type
  if (turned && (now.status.type === 'conflict' || now.status.type === 'refused')) return 'off'
  // A stop ends with the file leaving the list, which isn't asked here.
  if (pending.wish.type === 'stop') return 'pending'
  const savedAt = savedAtOf(now)
  if (savedAt !== null && savedAt !== pending.savedAt) return 'done'
  if (!pending.moved) return 'pending'
  if (now.status.type === 'clean' || now.status.type === 'saved') return 'done'
  return 'pending'
}

function newsOfWish({ wish }: PendingWish, edit: RemoteEdit): EditNews | null {
  switch (wish.type) {
    case 'saveCopy':
    case 'saveNew':
      return { type: 'savedAsNew', edit, wish }
    case 'useServers':
      return { type: 'usingServers', edit }
    case 'putBack':
      return { type: 'putBackDone', edit }
    case 'stop':
      return null
  }
}

const byId = (edits: readonly RemoteEdit[]): Map<string, RemoteEdit> =>
  new Map(edits.map((edit) => [edit.sessionId, edit]))

/** What became of one wish: the news it ended in, or itself while it's on its way. */
function followWish(
  pending: PendingWish,
  was: RemoteEdit | undefined,
  now: RemoteEdit | undefined,
): { news?: EditNews | null; still?: PendingWish } {
  if (now === undefined) {
    if (pending.wish.type !== 'stop' || was === undefined) return {}
    const { trashed, offersPutBack } = pending.wish
    return { news: { type: 'stopped', edit: was, trashed, offersPutBack } }
  }
  const moved = pending.moved || (was !== undefined && was.status.type !== now.status.type)
  const still = { ...pending, moved }
  switch (settle(still, was, now)) {
    case 'pending':
      return { still }
    case 'done':
      return { news: newsOfWish(pending, now) }
    case 'off':
      return {}
  }
}

function newsOfFile(was: RemoteEdit | undefined, edit: RemoteEdit): EditNews[] {
  const news: EditNews[] = []
  if (isFirstSave(was, edit)) news.push({ type: 'firstSave', edit })
  if (isProblem(edit) && was?.status.type !== edit.status.type) news.push({ type: 'problem', edit })
  return news
}

export function editNews({ before, after, wishes }: NewsInput): NewsOutput {
  const news: EditNews[] = []
  const left = new Map<string, PendingWish>()
  const earlier = byId(before ?? [])
  const later = byId(after)

  for (const [sessionId, pending] of wishes) {
    const became = followWish(pending, earlier.get(sessionId), later.get(sessionId))
    if (became.still !== undefined) left.set(sessionId, became.still)
    if (became.news) news.push(became.news)
  }

  // The first list is where things stand, not what just happened.
  if (before !== null) news.push(...after.flatMap((edit) => newsOfFile(earlier.get(edit.sessionId), edit)))

  const kept = after.filter(isKept)
  const wasKept = ({ sessionId }: RemoteEdit): boolean => {
    const was = earlier.get(sessionId)
    return was !== undefined && isKept(was)
  }
  if (!kept.every(wasKept)) news.push({ type: 'kept', edits: kept })
  return { news, wishes: left }
}
