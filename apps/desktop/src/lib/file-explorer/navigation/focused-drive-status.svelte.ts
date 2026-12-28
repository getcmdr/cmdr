/**
 * What the command palette can ask about the focused pane's drive: whether it has a status to show,
 * which of its actions are on offer right now, and what each is called.
 *
 * Each pane's `DriveStatusButton` registers itself here while it's up, and answers from the same row
 * menu its own menu shows, so a palette row and a menu row can't offer different things or run
 * different code. ❌ Nothing here decides anything. It imports nothing of the explorer on purpose:
 * the command registry reads it.
 */

import type { DriveStatusAction } from './drive-status'

/** One thing the drive offers right now. */
export interface DriveStatusOffer {
  /** Its row's words in the drive's own menus. */
  label: string
  run: () => void
}

/** A pane's status button, as the palette sees it. */
export interface PaneDriveStatus {
  isFocused: () => boolean
  /** Whether there's a button to open: `false` while the drive has nothing known about it. */
  hasStatus: () => boolean
  openMenu: () => void
  /** The action as the drive's menu offers it, or `null` when it doesn't, or greys it. */
  offerOf: (action: DriveStatusAction) => DriveStatusOffer | null
}

let buttons = $state.raw<readonly PaneDriveStatus[]>([])

/** Registers a pane's button, until the returned function is called. */
export function registerDriveStatus(button: PaneDriveStatus): () => void {
  buttons = [...buttons, button]
  return () => {
    buttons = buttons.filter((other) => other !== button)
  }
}

function focusedButton(): PaneDriveStatus | undefined {
  return buttons.find((button) => button.isFocused())
}

/** Whether "Show drive status" has a menu to open. Reactive. */
export function focusedDriveHasStatus(): boolean {
  return focusedButton()?.hasStatus() ?? false
}

/** Opens the focused pane's drive status menu; a no-op where there's none. */
export function openFocusedDriveStatus(): void {
  focusedButton()?.openMenu()
}

/** What the focused pane's drive offers for the first of these actions it has, or `null`. Reactive. */
export function focusedDriveOffer(...actions: readonly DriveStatusAction[]): DriveStatusOffer | null {
  const button = focusedButton()
  if (!button) return null
  for (const action of actions) {
    const offer = button.offerOf(action)
    if (offer) return offer
  }
  return null
}

/** Indexing's on/off switch, whichever way it can go right now: a running scan is stopped. */
export function focusedDriveIndexingOffer(): DriveStatusOffer | null {
  return focusedDriveOffer('enable', 'disable', 'stop')
}
