import type { CommandId } from '#lib/commands/index.js'
import { eventMatchesCommand } from '#lib/shortcuts/index.js'

export type ViewerDisplayMode = 'text' | 'binary' | 'hex' | 'media'

/** A view picked over the file's own: what stays when the window goes on to another file. */
export type PickedMode = Exclude<ViewerDisplayMode, 'media'>

/**
 * `mode` as a pick to keep, or `null` when it's what the file shows by itself. Text is a pick only
 * over a file with a rendered view: on a text file it's the way back from Hex.
 */
export function pickOverNatural(mode: ViewerDisplayMode, mediaAvailable: boolean): PickedMode | null {
  if (mode === 'media' || (mode === 'text' && !mediaAvailable)) return null
  return mode
}

/** Each mode's command. Defaults are Total Commander Lister's 0–3; the registry lets the user rebind them. */
const MODE_COMMANDS: readonly { mode: ViewerDisplayMode; command: CommandId }[] = [
  { mode: 'media', command: 'viewer.viewAsMedia' },
  { mode: 'text', command: 'viewer.viewAsText' },
  { mode: 'binary', command: 'viewer.viewAsBinary' },
  { mode: 'hex', command: 'viewer.viewAsHex' },
]

/**
 * The mode a keypress asks for, or `null`. Media only when the file has a rendered view. The
 * whole-combo match leaves a modified digit to the focused control or the OS.
 */
export function modeForKey(event: KeyboardEvent, mediaAvailable: boolean): ViewerDisplayMode | null {
  if (event.isComposing) return null
  const match = MODE_COMMANDS.find(({ command }) => eventMatchesCommand(event, command))
  if (!match || (match.mode === 'media' && !mediaAvailable)) return null
  return match.mode
}
