import { commands, type ClipboardFilesError, type PastedClipboardFile } from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { forwardIpc, unwrapIpc } from './ipc-types'
import { awaitClipboardPaste, type MutationWaitOptions } from './mutation-reply'

export type { ClipboardFilesError, PastedClipboardFile } from '#lib/ipc/bindings.js'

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

export interface ClipboardReadResult {
  paths: string[]
  isCut: boolean
  /** Per-path top-level kind, index-aligned with `paths`: `true` = directory,
   *  `false` = file, `null` = unknown (stat failed). Lets the paste completion
   *  toast split files vs. folders without walking trees. */
  isDirectory: (boolean | null)[]
}

function throwClipboardFilesError(error: ClipboardFilesError): never {
  throw new ClipboardFilesFailure(error)
}

/** Resolve selection via `getSelectionSnapshot` first — never pass row numbers. */
export const copyPathsToClipboard = unwrapIpc(() => commands.copyPathsToClipboard, throwClipboardFilesError)

export const cutPathsToClipboard = unwrapIpc(() => commands.cutPathsToClipboard, throwClipboardFilesError)

export const readClipboardFiles = unwrapIpc(() => commands.readClipboardFiles, throwClipboardFilesError)

export const readClipboardText = unwrapIpc(() => commands.readClipboardText)

export const clearClipboardCutState = forwardIpc(() => commands.clearClipboardCutState)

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
