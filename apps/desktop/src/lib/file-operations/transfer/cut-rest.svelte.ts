/**
 * Which move last left the rest of a pasted cut on the clipboard, so its dialog can say that pasting
 * again moves it. The backend says so once the clipboard really holds the rest, which is after the
 * move's own ending (`apps/desktop/src-tauri/src/clipboard/DETAILS.md` § "What a stopped move leaves").
 *
 * ⚠️ **Main window only**, like the dialogs that read it: `routes/(main)/window-services.ts`.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import { onCutRestLeft } from '#lib/tauri-commands/index.js'

let leftBy = $state<string | null>(null)

export function startCutRestListener(): Promise<UnlistenFn> {
  return onCutRestLeft(({ operationId }) => {
    leftBy = operationId
  })
}

/** Whether the clipboard holds what the move `operationId` left of its cut. Reactive. */
export function leftRestOfCut(operationId: string | null): boolean {
  return operationId !== null && leftBy === operationId
}
