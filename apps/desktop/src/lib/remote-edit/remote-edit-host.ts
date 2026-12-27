/**
 * Feeds the files being edited into this window: one read, then every change. Started once from
 * `routes/(main)/window-services.ts`, ❌ never from a component's mount.
 */

import {
  listRemoteEdits,
  onRemoteEditListRequested,
  onRemoteEditNotice,
  onRemoteEditOpenEnded,
  onRemoteEditsChanged,
} from '#lib/tauri-commands/index.js'
import type { RemoteEditOpenEnded, RemoteEdits } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { sendMacosNotification } from '#lib/notifications/send-macos-notification.js'
import { isAnySoftDialogOpen } from '#lib/ui/open-dialogs.svelte.js'
import type { ExplorerAPI } from '../../routes/(main)/explorer-api'
import { announceEdit } from './announcer'
import { editNews, isKept } from './edit-news'
import { chipSpeaksOf, editStateWords, notificationWords } from './edit-words'
import {
  keptAreGone,
  openingIsOver,
  openingManyIsOver,
  sayNews,
  sayOpenEnded,
  sayOpening,
  sayOpeningMany,
  syncOrphanToast,
} from './edit-toasts'
import { sayNothingEdited } from './plain-toasts'
import { setRemoteEditExplorer } from './remote-edit-actions'
import {
  adoptEdits,
  editAt,
  editById,
  editMemory,
  listedEdits,
  openRemoteEditList,
  remoteEditState,
  resetRemoteEdits,
  serverNameOf,
} from './remote-edit-state.svelte'

const log = getAppLogger('remote-edit')

/** How long a download runs before it shows a toast: most config files are there sooner. */
export const OPENING_TOAST_AFTER_MS = 300

/** More downloads than this share one toast. */
export const MOST_OPENING_TOASTS = 3

/** Downloads waiting to be worth a toast, or showing one. */
const openings = new Map<string, ReturnType<typeof setTimeout>>()
/** The ones showing a toast of their own, and whether they share one instead, until all are over. */
const openingToasts = new Set<string>()
let openingsShareToast = false
/** Files whose app got their copy once, so a second F4 doesn't explain itself again. */
const opened = new Set<string>()
let hadList = false

function openingTookLong(sessionId: string): void {
  const edit = editById(sessionId)
  if (edit?.status.type !== 'opening' || openingsShareToast) return
  if (openingToasts.size < MOST_OPENING_TOASTS) {
    openingToasts.add(sessionId)
    sayOpening(edit)
    return
  }
  openingsShareToast = true
  for (const shown of openingToasts) openingIsOver(shown)
  openingToasts.clear()
  sayOpeningMany()
}

/** The downloads start, or are over. */
function followOpenings({ sessions }: RemoteEdits): void {
  const running = new Set(sessions.filter((edit) => edit.status.type === 'opening').map((edit) => edit.sessionId))
  for (const sessionId of running) {
    if (openings.has(sessionId)) continue
    openings.set(
      sessionId,
      setTimeout(() => {
        openingTookLong(sessionId)
      }, OPENING_TOAST_AFTER_MS),
    )
  }
  for (const [sessionId, timer] of openings) {
    if (running.has(sessionId)) continue
    clearTimeout(timer)
    openings.delete(sessionId)
    openingToasts.delete(sessionId)
    openingIsOver(sessionId)
  }
  if (openings.size === 0 && openingsShareToast) {
    openingsShareToast = false
    openingManyIsOver()
  }
}

/** Takes in a whole list and says what it means. */
export function takeEdits(next: RemoteEdits): void {
  const before = hadList ? remoteEditState.sessions : null
  const { news, wishes } = editNews({ before, after: next.sessions, wishes: editMemory.wishes })
  const hadKept = (before ?? []).some(isKept)
  const orphansMoved = orphanIds(remoteEditState.orphans) !== orphanIds(next.orphans)
  hadList = true
  editMemory.wishes = wishes
  adoptEdits(next.sessions, next.orphans)
  followOpenings(next)
  for (const item of news) {
    sayNews(item)
    if (item.type === 'problem') {
      const { text } = editStateWords(item.edit, { serverName: serverNameOf(item.edit), nowMs: Date.now() })
      announceEdit(item.edit.fileName, text)
    }
  }
  if (hadKept && !next.sessions.some(isKept)) keptAreGone()
  if (orphansMoved) syncOrphanToast(next.orphans)
}

function orphanIds(orphans: RemoteEdits['orphans']): string {
  return orphans.map((orphan) => orphan.orphanId).join('\n')
}

function takeOpenEnded(ended: RemoteEditOpenEnded): void {
  const file = `${ended.volumeId}\n${ended.path}`
  // A stopped file starts over, so it's only “already edited” while its session is there.
  const alreadyEdited = opened.has(file) && editAt(ended.volumeId, ended.path) !== undefined
  if (ended.outcome.type === 'openedInEditor') opened.add(file)
  sayOpenEnded(ended, { alreadyEdited })
}

/** “Show files being edited”, whatever there is to show. */
export function showRemoteEditList(): void {
  if (listedEdits().length > 0) openRemoteEditList(chipSpeaksOf(listedEdits()))
  // Leftovers have no row: their toast is where they're dealt with.
  else if (remoteEditState.orphans.length > 0) syncOrphanToast(remoteEditState.orphans)
  else sayNothingEdited()
}

let stops: (() => void)[] = []
let running = false

/** Listens first and reads second, so no change falls between the two. */
export async function startRemoteEdits(getExplorer: () => ExplorerAPI | undefined): Promise<void> {
  if (running) return
  running = true
  setRemoteEditExplorer(getExplorer)
  /** A change that beat the read's answer is the newer of the two. */
  const first = { overtaken: false }
  const starts = await Promise.all([
    onRemoteEditsChanged((edits) => {
      first.overtaken = true
      takeEdits(edits)
    }),
    onRemoteEditOpenEnded(takeOpenEnded),
    onRemoteEditNotice((news) => {
      const { fileName, notice } = news
      const words = notificationWords(news)
      // A conflict and a refusal are announced off the list; this one leaves no mark there.
      if (notice.type === 'switchedToManual') announceEdit(fileName, words.body)
      void sendMacosNotification(words)
    }),
    onRemoteEditListRequested(({ sessionId }) => {
      // Over a dialog, the list would take its focus. The corner item still says it all.
      if (editById(sessionId)?.listed === true && !isAnySoftDialogOpen()) openRemoteEditList(sessionId)
    }),
  ])
  if (!isRunning()) {
    for (const stop of starts) stop()
    return
  }
  stops = starts
  try {
    const edits = await listRemoteEdits()
    if (!first.overtaken && isRunning()) takeEdits(edits)
  } catch (error) {
    log.warn('Could not read the files being edited: {error}', { error })
  }
}

/** A function, so the checks after an `await` read it afresh. */
function isRunning(): boolean {
  return running
}

export function stopRemoteEdits(): void {
  running = false
  for (const stop of stops) stop()
  stops = []
  for (const timer of openings.values()) clearTimeout(timer)
  openings.clear()
  openingToasts.clear()
  openingsShareToast = false
  opened.clear()
  hadList = false
  setRemoteEditExplorer(() => undefined)
  resetRemoteEdits()
}
