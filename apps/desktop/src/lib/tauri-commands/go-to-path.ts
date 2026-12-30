// "Go to path" (⌘G) commands: resolving typed input against a pane's base dir,
// and the persisted recent-paths list the dialog renders.

import {
  commands,
  type CompletionAsk,
  type FoundPlaces,
  type GoToPathResolution,
  type GoToText,
  type PaneRows,
  type PathCompletion,
  type PlaceName,
} from '#lib/ipc/bindings.js'
import { fromUserInput } from '#lib/path/grammar.js'
import { forwardIpc } from './ipc-types'

/**
 * Resolves a typed input against the focused pane's `baseDir`. Serves the live
 * as-you-type warning, the actual jump, and the clipboard-prefill check.
 * Passthrough apart from the wire form: on Windows a typed or pasted `C:\Users`
 * goes over as `C:/Users` (`fromUserInput`); elsewhere the text is untouched. The
 * caller switches on the typed `kind` discriminator. `readAs`: a path somebody
 * typed, a folder's name still being typed (which wakes no other drive), or a
 * listed row's exact app path, which goes over as it is.
 */
export function resolveGoToPath(input: string, baseDir: string, readAs: GoToText) {
  return commands.resolveGoToPath(readAs === 'listed' ? input : fromUserInput(input), baseDir, readAs)
}

/**
 * The places a typed folder name offers, best first (`cmdr_fs::go_to_name` has the order).
 * `namedHere` is `resolveGoToPath`'s answer for the same text, or `null` while it isn't in;
 * `pane` is the pane whose folders on screen count too; `places` names the servers and phones; `wait` asks for the visited folders
 * however long they take to read.
 */
export function findFoldersByName(asked: {
  input: string
  baseDir: string
  namedHere: GoToPathResolution | null
  pane: PaneRows | null
  places: PlaceName[]
  wait: boolean
}): Promise<FoundPlaces> {
  const { input, baseDir, namedHere, pane, places, wait } = asked
  return commands.findFoldersByName(fromUserInput(input), baseDir, namedHere, pane, places, wait)
}

/**
 * What Tab completes the box's text to (`fill`), or which of the listed folders a later letter
 * leaves (`narrow`). The text goes over as typed: the answer is the box's next text, so on Windows
 * it keeps the separators the person uses. `question` names it for {@link stopPathCompletion}.
 */
export async function completeTypedPath(asked: {
  input: string
  baseDir: string
  ask: CompletionAsk
  question: string
}): Promise<PathCompletion> {
  const { input, baseDir, ask, question } = asked
  const answer = await commands.completeTypedPath(input, baseDir, ask, question)
  return answer.status === 'ok' ? answer.data : { kind: 'noAnswer' }
}

/** Ends the read behind a question of {@link completeTypedPath}'s, and forgets the folders it listed. */
export const stopPathCompletion = forwardIpc(() => commands.stopPathCompletion)

/** Forgets how often a folder was opened. `false` when that didn't work, so it can be tried again. */
export const forgetFolderVisits = forwardIpc(() => commands.forgetFolderVisits)

/** Reads the persisted recent-path entries (newest first). */
export const getRecentPaths = forwardIpc(() => commands.getRecentPaths)

/**
 * Adds a recent-path entry. Dedupes by resolved path, moves the match to the
 * top, and trims to the fixed cap. Passthrough: the caller checks the typed
 * `Result` before refreshing its mirror.
 */
export const addRecentPath = forwardIpc(() => commands.addRecentPath)

/** Removes a recent-path entry by id. No-op when the id isn't present. */
export const removeRecentPath = forwardIpc(() => commands.removeRecentPath)
