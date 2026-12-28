/**
 * The focused pane's drive: its status menu, and the menu's actions for people who reach for the
 * keyboard.
 *
 * ❗ Every action runs through the drive status menu's own row (`focused-drive-status.svelte.ts`), so
 * a command and a menu item can't differ in what they do or when they're on offer. The palette hides
 * a command its drive doesn't offer; a rebound key pressed there does nothing.
 */
import {
  focusedDriveIndexingOffer,
  focusedDriveOffer,
  openFocusedDriveStatus,
} from '#lib/file-explorer/navigation/focused-drive-status.svelte.js'
import type { CommandHandlerRecord } from './types'

export const driveHandlers = {
  'drive.showStatus': ({ explorerRef }) => {
    // One header menu is open across the whole window.
    explorerRef?.closeHeaderMenus()
    openFocusedDriveStatus()
  },

  'drive.rescan': () => {
    focusedDriveOffer('rescan')?.run()
  },

  'drive.toggleIndexing': () => {
    focusedDriveIndexingOffer()?.run()
  },

  'drive.connectDirectly': () => {
    focusedDriveOffer('connect-directly')?.run()
  },
} satisfies Partial<CommandHandlerRecord>
