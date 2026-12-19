/**
 * The context the dispatch core threads into every command handler: a getter for
 * the live `ExplorerAPI`, the dialog-visibility callbacks the app wires up, and the
 * road the dispatch came in by.
 *
 * Lives in its own leaf so both the dispatch core (`command-dispatch.ts`) and the
 * family handler modules (`command-handlers/`) can import it without a cycle: the
 * core imports the handlers, the handlers import this, this imports neither.
 */
import type { CommandDispatchArgs, CommandId } from '#lib/commands/index.js'
import type { ExplorerAPI } from './explorer-api'
import type { SyncDialogRequest } from '#lib/sync/sync-trigger.svelte.js'

/**
 * Every road a command comes in by. Each gets its own dispatcher, bound once in `+page.svelte`
 * (`dispatchers`), so no caller can dispatch without saying which road it is. The gates read it,
 * and the usage tally reports it as the command's trigger (`command-usage.ts`).
 *
 * - `keyboard`: the document keydown resolver (`global-keydown.ts`).
 * - `menu`: the menu bar's `execute-command` (`road: menuBar`: a native click or its accelerator,
 *   which the menu event can't tell apart, or a key that picked a page-drawn bar's row), plus the
 *   menu's own `view-mode-changed` and `menu-sort` events.
 * - `barClick`: an `execute-command` from a row the person clicked on a bar the page draws or its
 *   main-menu button (off macOS; `road: barClick`). Never a key: the open menu's own keys arrive as
 *   `menu`, and a chord a bar row shows as `keyboard` in this window and as `menu` from another.
 * - `barKeyInTextField`: an `execute-command` from a row a KEY picked on a bar the page draws (or
 *   its main-menu button) that took the keyboard from a text field (`road: barKeyInTextField`).
 *   The text-field gate refuses a `FILE_MOVING_COMMAND_IDS` command from it whatever has focus
 *   when it lands, since the pick was aimed at the field (#1464). It is NOT `menu` for the checks
 *   that compare to `'menu'`: an open dialog's menu claim (`runMenuClaim`), the keyboard+menu
 *   double-fire dedup (a page bar never double-fires), and onboarding's "used the menu" tally.
 * - `contextMenu`: an `execute-command` from a right-click menu's command row (`road: contextMenu`;
 *   every such row has its own id, `cmdr_menu::ids::CONTEXT_ROW_PREFIX`). A single gesture: no
 *   dedup, no menu claims, and the text-field gate lets it by like the palette.
 * - `dock`: an `execute-command` from the Dock menu or Windows' jump list (`road: dock`). A click
 *   with Cmdr in the background, so the gates treat it like `contextMenu`.
 * - `otherWindow`: an `execute-command` another Cmdr window sent (`road: otherWindow`, the settings
 *   window's License section). A click there, so the same as `dock` for the gates.
 * - `mouse`: the mouse's back and forward side buttons.
 * - `palette`: a command palette row.
 * - `explorer`: the explorer's own controls (the F-key bar, a pane's selection keys).
 * - `mcp`: the MCP adapter, and an `execute-command` from an MCP tool (`road: mcp`, the `dialog`
 *   tool's opens). The dialog gate lets it by: the tool answers for itself.
 */
export const DISPATCH_SOURCES = [
  'keyboard',
  'menu',
  'barClick',
  'barKeyInTextField',
  'contextMenu',
  'dock',
  'otherWindow',
  'mouse',
  'palette',
  'explorer',
  'mcp',
] as const
export type DispatchSource = (typeof DISPATCH_SOURCES)[number]

/** What's up in the main window that a command could land behind. */
export interface DialogsOnScreen {
  /** A soft dialog, or an explorer overlay (inline rename, the volume chooser, a confirmation). */
  dialogOpen: boolean
  /** The command palette, which is its own overlay. */
  paletteOpen: boolean
}

/** Dispatches one command down one road; arg-carrying ids take their typed payload. */
export type CommandDispatcher = <K extends CommandId>(commandId: K, ...args: CommandDispatchArgs<K>) => Promise<void>

/** One dispatcher per road. A new road is a compile error until `+page.svelte` wires it. */
export type CommandDispatchers = Readonly<Record<DispatchSource, CommandDispatcher>>

/** Callbacks for toggling dialog visibility from command dispatch */
export interface CommandDispatchDialogs {
  showCommandPalette: (show: boolean) => void
  showSearchDialog: (show: boolean) => void
  /**
   * Opens or closes the "Go to path" dialog. The open path is guarded against
   * the menu double-dispatch (a ⌘G accelerator can fire both the menu event and
   * the JS keydown); the callback no-ops when already open.
   */
  showGoToPathDialog: (show: boolean) => void
  showAboutWindow: (show: boolean) => void
  showLicenseKeyDialog: (show: boolean) => void
  /**
   * Opens or closes the Selection dialog. `'add'` opens "Select files…",
   * `'remove'` opens "Deselect files…", `null` closes.
   */
  showSelectionDialog: (mode: 'add' | 'remove' | null) => void
  /** Opens the Multi-Rename Tool on the focused pane's selection (or the file under the cursor). */
  showMultiRename: () => void
  /** Opens Synchronize folders on two folders: the panes' own, or a tool's prefill. */
  showSynchronizeFolders: (request: SyncDialogRequest) => void
  /**
   * Opens the onboarding wizard for re-entry from the `Cmdr > Onboarding…`
   * menu item or the `cmdr.openOnboarding` command palette command. No-op when
   * the wizard is already open.
   *
   * Resolves once the wizard is actually up: it loads settings and probes for
   * Full Disk Access first, so a caller that acts on the open wizard (the dialog
   * gallery's per-step preview) has to be able to wait for it.
   */
  openOnboarding: () => Promise<void>
}

export interface CommandDispatchContext {
  getExplorer: () => ExplorerAPI | undefined
  dialogs: CommandDispatchDialogs
  /** The road this dispatch came in by, read by the cross-source dedup and the dialog gate. */
  source: DispatchSource
  /** Live read of what's on screen, for the dialog gate (`dialog-command-gate.ts`). */
  getDialogsOnScreen: () => DialogsOnScreen
}
