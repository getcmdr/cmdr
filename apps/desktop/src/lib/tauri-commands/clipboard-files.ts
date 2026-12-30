import { commands, type ClipboardFilesError, type PastedClipboardFile } from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { unwrapIpc } from './ipc-types'
import { awaitClipboardPaste, type MutationWaitOptions } from './mutation-reply'

export type { ClipboardFilesError, ClipboardReadResult, PastedClipboardFile } from '#lib/ipc/bindings.js'

/** Files that couldn't go on, or come off, the clipboard, still carrying the backend's typed reason. */
export class ClipboardFilesFailure extends TypedFailure<ClipboardFilesError> {
  constructor(failure: ClipboardFilesError) {
    super(failure, `clipboard files refused: ${failure.type}`)
    this.name = 'ClipboardFilesFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asClipboardFilesError(error: unknown): ClipboardFilesError | null {
  return error instanceof ClipboardFilesFailure ? error.failure : null
}

function throwClipboardFilesError(error: ClipboardFilesError): never {
  throw new ClipboardFilesFailure(error)
}

/**
 * Writes the given paths to the system clipboard as a copy. Paths by value: a
 * pane's selection is resolved through the revision-checked
 * `getSelectionSnapshot` first, never sent as row numbers.
 */
export const copyPathsToClipboard = unwrapIpc(() => commands.copyPathsToClipboard, throwClipboardFilesError)

/** Writes the given paths to the system clipboard and marks them as cut. */
export const cutPathsToClipboard = unwrapIpc(() => commands.cutPathsToClipboard, throwClipboardFilesError)

/**
 * Puts files on a server or a phone on the clipboard, by their volume and app paths. They paste
 * within Cmdr only; every other app gets their names.
 */
export const copyRemotePathsToClipboard = unwrapIpc(() => commands.copyRemotePathsToClipboard, throwClipboardFilesError)

/** `copyRemotePathsToClipboard` as a cut: the paste moves them. */
export const cutRemotePathsToClipboard = unwrapIpc(() => commands.cutRemotePathsToClipboard, throwClipboardFilesError)

/** The files on the clipboard, and whether they were cut (in Cmdr, or in Explorer on Windows). */
export const readClipboardFiles = unwrapIpc(() => commands.readClipboardFiles, throwClipboardFilesError)

export const readClipboardText = unwrapIpc(() => commands.readClipboardText)

/** The clipboard's text for the "Go to folder" box: `null` for the paths beside files copied or cut in Cmdr. */
export const readClipboardTextToGoTo = unwrapIpc(() => commands.readClipboardTextToGoTo, throwClipboardFilesError)

/**
 * Reads the highest-intent non-file clipboard flavor (image / PDF / text) and
 * writes it into `directory` as a new `pasted.<ext>` file, returning the created
 * file's name + kind once it landed, however slow the volume is
 * (`wait.onStillRunning` says when it's being slow, `./mutation-reply.ts`).
 * Resolves to `null` when nothing pasteable is on the clipboard — the caller
 * treats that as "no file created" (today's warn toast), not an error. A refusal
 * throws typed (`MutationFailure`).
 */
export async function pasteClipboardAsFile(
  volumeId: string | null,
  directory: string,
  wait?: MutationWaitOptions,
): Promise<PastedClipboardFile | null> {
  return awaitClipboardPaste(() => commands.pasteClipboardAsFile(volumeId, directory), wait)
}
