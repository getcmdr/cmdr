// "Open with"'s remembered "Send to" apps (macOS; `hasCapability('openWithRules')` gates the
// Settings card, as both are macOS's own Open with). The list rules, the file, and the Mac's
// answers are the backend's (`crates/cmdr-file-tools/src/send_to/`); only the context menu and the
// pane's own "Open with" menu (⌃O) add apps. These are pass-throughs: every answer and every
// `send-to-changed` carries the whole list with its revision, so a window keeps the newest
// whichever arrives first.

import {
  commands,
  events,
  type OpenWithMenuApps,
  type OpenWithMenuRows,
  type OpenWithOutcome,
  type RuleApp,
  type SendToList,
  type SendToRefusal,
} from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import type { UnlistenFn } from '@tauri-apps/api/event'
import { listenEvent, unwrapIpc } from './ipc-types'

export type {
  OpenWithMenuApps,
  OpenWithMenuRows,
  OpenWithOutcome,
  SendToList,
  SendToRefusal,
  SendToView,
} from '#lib/ipc/bindings.js'

/** A change the backend refused, still carrying the typed reason. Nothing was written. */
export class SendToRefused extends TypedFailure<SendToRefusal> {
  constructor(failure: SendToRefusal) {
    super(failure, `send to refused: ${failure.kind}`)
    this.name = 'SendToRefused'
  }
}

const throwRefused = (refusal: SendToRefusal): never => {
  throw new SendToRefused(refusal)
}

/**
 * Every remembered app, most recently used first, with where each is now, and the list's
 * revision. Rejects when the backend can't answer, so a caller can tell that from an empty list.
 */
export async function sendToList(): Promise<SendToList> {
  return await commands.sendToList()
}

/**
 * Forgets `app`, matched by identity (bundle id, else path), so a second click or a list a menu
 * pick reordered can't take another app. Answers the list after.
 * @throws SendToRefused (`notListed`: it's already gone), carrying the typed reason (`.failure`).
 */
export const sendToRemove: (app: RuleApp) => Promise<SendToList> = unwrapIpc(() => commands.sendToRemove, throwRefused)

/**
 * Gives `app` the key `letter` (A–Z) in the "Open with" menu, or clears it with `null`. An app not
 * remembered yet joins at the end; a letter another app has moves. Answers the list after.
 * @throws SendToRefused (`notALetter`), carrying the typed reason (`.failure`).
 */
export const sendToSetLetter = unwrapIpc(() => commands.sendToSetLetter, throwRefused)

/** Whether the "Open with" menu has something to offer: `false` when a row is a folder no other app can be handed. */
export async function openWithMenuOffered(rows: OpenWithMenuRows): Promise<boolean> {
  return await commands.openWithMenuOffered(rows)
}

/** The remembered apps for the "Open with" menu: `sendToList`, waiting less for a stalled disk. */
export async function openWithMenuRemembered(): Promise<SendToList> {
  return await commands.openWithMenuRemembered()
}

/** The apps macOS offers for `rows`, its default first, a remembered one among them too. */
export async function openWithMenuApps(rows: OpenWithMenuRows): Promise<OpenWithMenuApps> {
  return await commands.openWithMenuApps(rows)
}

/** Opens `rows` with `app`, looked up again first, and says how it went. */
export async function openWithMenuPick(app: RuleApp, rows: OpenWithMenuRows): Promise<OpenWithOutcome> {
  return await commands.openWithMenuPick(app, rows)
}

/** Opens `rows` with an app the person picks in macOS's panel ("Other…"). */
export async function openWithMenuPickOther(rows: OpenWithMenuRows): Promise<OpenWithOutcome> {
  return await commands.openWithMenuPickOther(rows)
}

/** The whole new list, with its revision, after any change: a menu pick, or a removal from any window. */
export async function onSendToChanged(handler: (list: SendToList) => void): Promise<UnlistenFn> {
  return listenEvent(() => events.sendToChanged)((payload) => {
    handler(payload.list)
  })
}
