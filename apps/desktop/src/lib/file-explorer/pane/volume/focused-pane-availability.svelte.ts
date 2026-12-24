/**
 * The commands that mean nothing where the FOCUSED PANE is (its volume or the place inside it), and
 * the menu-bar sync that greys them: "Open terminal here" on a phone, "Change attributes" on a drive
 * that keeps no permissions or inside an archive.
 *
 * ONE rule per command (`RULES`), read by every surface that offers the command per pane: the menu
 * bar (`startFocusedPaneMenuGate`, which pushes the whole unavailable set to Rust's enabled fold)
 * and the command palette (a `paletteCondition` answered through `commandAvailableHere`). A new
 * place-gated command is one entry here, plus its `paletteCondition` if the palette should hide it.
 *
 * ⚠️ This is CHROME, never the guard: a disabled menu item's accelerator still fires, and the
 * keyboard reaches the command anyway. Each command's handler and backend keep their own refusal
 * (Open terminal here's hint toast, the Change attributes dialog's "nothing can change here").
 *
 * Main window only: it's the only window with panes, and a second writer would let one window
 * clobber the other's verdict.
 */

import { setCommandsUnavailableHere } from '#lib/tauri-commands/index.js'
import type { CommandId } from '#lib/commands/index.js'
import { canOpenTerminalIn } from '#lib/open-terminal/terminal-target.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getFocusedPanePath, getFocusedPaneVolumeId } from '../focused-pane-reads'
import { rowCanHoldTags } from './row-capabilities'
import { capabilitiesFor, capabilitiesForPane } from './volume-capabilities'
import { focusedPaneAutoColumnWidths, focusedPaneVisibleColumns } from '../full-columns-menu-sync.svelte'

const log = getAppLogger('fileExplorer')

/** Where the focused pane is. */
interface FocusedPlace {
  volumeId: string
  path: string
}

/** Whether each place-gated command means something at a place. Order is the push's order. */
const RULES: { readonly [Id in CommandId]?: (place: FocusedPlace) => boolean } = {
  // The VOLUME's kind, never `capabilitiesForPane`: an archive pane's kind-from-path would hide the
  // drive the archive lives on, and that drive is what decides whether the containing folder is
  // reachable (`#lib/open-terminal/terminal-target.ts`).
  'file.openTerminalHere': ({ volumeId }) => canOpenTerminalIn(capabilitiesFor(volumeId).kind),
  // The PANE's capabilities: inside an archive, a `.git` snapshot, or a backup, every row is one a
  // route serves, which the operation refuses (`row-capabilities.ts` `rowCanChangeAttributes`).
  'file.changeAttributes': ({ volumeId, path }) => capabilitiesForPane(volumeId, path).canChangeAttributes,
  // The tags are the rows', but the filter is the listing's, and search results are none.
  'pane.filterByTag': ({ volumeId, path }) =>
    capabilitiesForPane(volumeId, path).hasBackendListing && rowCanHoldTags(volumeId, path),
  // Not the place but the view: Full view of a file pane, where the widths are the user's to set.
  'view.toggleAutoColumnWidths': () => focusedPaneAutoColumnWidths() !== null,
  'view.toggleColumnTags': () => focusedPaneVisibleColumns() !== null,
  'view.toggleColumnSize': () => focusedPaneVisibleColumns() !== null,
  'view.toggleColumnDate': () => focusedPaneVisibleColumns() !== null,
  'view.toggleColumnAttributes': () => focusedPaneVisibleColumns() !== null,
}

const GATED = Object.keys(RULES) as CommandId[]

function focusedPlace(): FocusedPlace {
  return { volumeId: getFocusedPaneVolumeId(), path: getFocusedPanePath() }
}

/** Whether `commandId` means something where the focused pane is. `true` for a command no place decides. Reactive. */
export function commandAvailableHere(commandId: CommandId): boolean {
  const rule = RULES[commandId]
  return rule === undefined || rule(focusedPlace())
}

/** The place-gated commands that mean nothing where the focused pane is. Reactive. */
export function commandsUnavailableHere(): CommandId[] {
  const place = focusedPlace()
  return GATED.filter((commandId) => RULES[commandId]?.(place) === false)
}

let stopSync: (() => void) | null = null

/**
 * Starts pushing the focused pane's unavailable commands to the menu bar, and returns the stop
 * function. Idempotent: a second call keeps the first scope rather than stacking another (HMR
 * re-runs main-window startup).
 */
export function startFocusedPaneMenuGate(): () => void {
  if (stopSync) return stopSync

  // A standalone reactive scope: this belongs to the window, not to a component.
  const dispose = $effect.root(() => {
    let lastSent: string | null = null
    $effect(() => {
      const unavailable = commandsUnavailableHere()
      const key = unavailable.join('\n')
      if (key === lastSent) return
      lastSent = key
      void setCommandsUnavailableHere(unavailable).catch((err: unknown) => {
        // Nothing to recover: the items stay as they were, and every real refusal is elsewhere.
        // Worth a line, because a silent failure here looks like a bug in the menu.
        log.warn("Couldn't update which menu items the focused pane offers: {error}", { error: err })
      })
    })
  })

  stopSync = () => {
    dispose()
    stopSync = null
  }
  return stopSync
}
