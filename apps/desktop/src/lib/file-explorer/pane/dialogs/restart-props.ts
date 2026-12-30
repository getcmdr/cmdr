/** What a stopped operation is started again with: its birth context, minus what only the first run may claim. */

import type { TransferProgressPropsData } from './dialog-props'

/**
 * The birth context a Retry dispatches: the same sources, destination, and
 * conflict policy, as a NEW operation.
 *
 * Three fields can't carry over. `previewId`: the backend refuses a second claim
 * on one preview. `preKnownConflicts`: the failed run may have landed files, so
 * the old pre-flight's list is stale, and the backend finds conflicts itself
 * without one. (`pastesCut` goes for the clipboard's sake: the click is no paste.) `mcpRequestId` and `initiator`: the click is the user's, and an
 * MCP round-trip that already got its answer mustn't get a second one. What an
 * agent started stays marked `firstStartedByAgent`, though: a Retry isn't the
 * person's word for deleting undated originals.
 *
 * `null` for a password-protected compress: the password is never kept for a
 * second run, and a retry without it would quietly write an UNPROTECTED zip. So
 * the error dialog offers no Retry; the person starts it again and types it again.
 */
export function retryPropsFrom(props: TransferProgressPropsData): TransferProgressPropsData | null {
  if (holdsCompressPassword(props)) return null
  return {
    ...props,
    previewId: null,
    preKnownConflicts: undefined,
    warnedOfLostStreams: undefined,
    mcpRequestId: undefined,
    pastesCut: undefined,
    initiator: 'user',
    firstStartedByAgent: props.initiator !== 'user' || props.firstStartedByAgent === true,
  }
}

/** A trash of `paths` (the items a cloud drive refused) allowed to ask Finder, from the props of
 *  the trash that was refused: same pane and folder, none of its per-item sizes or counts. */
export function askFinderPropsFrom(props: TransferProgressPropsData, paths: string[]): TransferProgressPropsData {
  return {
    ...props,
    operationType: 'trash',
    sourcePaths: paths,
    previewId: null,
    itemSizes: undefined,
    fileCount: undefined,
    folderCount: undefined,
    mcpRequestId: undefined,
    initiator: 'user',
    askFinderToTrash: true,
  }
}

/** Whether `props` is a compress that carries a zip password (which no re-dispatch may take along). */
export function holdsCompressPassword(props: TransferProgressPropsData): boolean {
  return props.operationType === 'compress' && props.compressPassword !== undefined
}
