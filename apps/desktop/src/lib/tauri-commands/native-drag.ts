// Native drag event listeners (`src-tauri/src/drop_in/CLAUDE.md`).

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events, type DragPayloadKind } from '#lib/ipc/bindings.js'
import { listenEvent, listenVoidEvent } from './ipc-types'

export const onDragImageSize = listenEvent(() => events.dragImageSize)

export const onDragModifiers = listenEvent(() => events.dragModifiers)

export const onDragOutSessionStarted = listenEvent(() => events.dragOutSessionStarted)

export const onDragOutSessionComplete = listenEvent(() => events.dragOutSessionComplete)

export const onDragOutEnded = listenVoidEvent(() => events.dragOutEnded)

/** What an incoming drag carries, read on drag enter (before wry's own enter event). */
export function onDragPayloadKind(handler: (kind: DragPayloadKind) => void): Promise<UnlistenFn> {
  return events.dragPayloadKind.listen((event) => {
    handler(event.payload.kind)
  })
}

export const onPromiseDropStarted = listenEvent(() => events.promiseDropStarted)

export const onPromiseDropReady = listenEvent(() => events.promiseDropReady)

export const onPromiseDropFailed = listenEvent(() => events.promiseDropFailed)

/** Lets an unclaimed drop folder go (dialog cancelled, no target, refused). Never throws. */
export async function releasePromiseDrop(dropId: string): Promise<void> {
  try {
    await commands.releasePromiseDrop(dropId)
  } catch {
    // The startup sweep takes whatever this misses.
  }
}
