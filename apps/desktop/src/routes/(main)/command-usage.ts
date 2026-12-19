/**
 * How each command was triggered, for the `command_used` usage counts
 * (`apps/desktop/src-tauri/src/analytics/command_tally.rs`). The dispatch core reports every command
 * that ran, past its gates, with the road it came in by.
 */
import { recordCommandUse } from '#lib/tauri-commands/analytics.js'
import type { CommandId } from '#lib/commands/index.js'
import type { CommandCaller, CommandTrigger } from '#lib/ipc/bindings.js'
import type { DispatchSource } from './command-dispatch-context'

/**
 * The analytics word for a dispatch road. A page-drawn bar's click or key is the menu bar's, as a
 * native bar's click is; every other road is its own. `menu_bar` on macOS is usually the shortcut
 * too: the bar's accelerator fires before the webview's keydown, and the menu event can't say
 * whether a key or a click sent it.
 */
export function commandTrigger(source: DispatchSource): CommandTrigger {
  switch (source) {
    case 'keyboard':
      return 'keyboard'
    case 'menu':
    case 'barClick':
    case 'barKeyInTextField':
      return 'menu_bar'
    case 'contextMenu':
      return 'context_menu'
    case 'palette':
      return 'palette'
    case 'dock':
      return 'dock'
    case 'otherWindow':
      return 'other_window'
    case 'mouse':
      return 'mouse'
    case 'explorer':
      return 'explorer'
    case 'mcp':
      return 'mcp'
  }
}

/**
 * Who asked, for an MCP dispatch whose tool said so: an outside client (`ai_client`) or Ask Cmdr
 * (`agent`). The tool events that start an operation carry `initiator` in their args
 * (`mcp-listeners.ts`'s `parseStartedBy`, already failing closed to `aiClient`); the rest say
 * nothing, so `null`. Never read off any other road: a person's own pick has no caller.
 */
export function commandCaller(source: DispatchSource, dispatchArgs: unknown): CommandCaller | null {
  if (source !== 'mcp' || typeof dispatchArgs !== 'object' || dispatchArgs === null) return null
  if (!('initiator' in dispatchArgs)) return null
  return dispatchArgs.initiator === 'agent' ? 'agent' : 'ai_client'
}

/** Counts one run of `commandId` from `source`. */
export function recordCommandTrigger(commandId: CommandId, source: DispatchSource, dispatchArgs: unknown): void {
  recordCommandUse(commandId, commandTrigger(source), commandCaller(source, dispatchArgs))
}
