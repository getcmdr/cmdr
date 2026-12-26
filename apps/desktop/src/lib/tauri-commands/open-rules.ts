// Cmdr's own rules for which apps open, view, and edit a file type (macOS;
// `hasCapability('openWithRules')` gates every surface). The list rules, the file, and the Mac's
// answers are the backend's (`crates/cmdr-file-tools/src/open_rules/`); these are pass-throughs.
// Every change answers the list after, and `open-rules-changed` tells every window.

import {
  commands,
  events,
  type OpenRuleAppChoice,
  type OpenRuleRefusal,
  type OpenRuleView,
  type RuleApp,
} from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import type { UnlistenFn } from '@tauri-apps/api/event'
import { listenEvent, unwrapIpc } from './ipc-types'

export type {
  OpenRule,
  OpenRuleAppChoice,
  OpenRuleRefusal,
  OpenRuleView,
  RuleApp,
  RuleRole,
} from '#lib/ipc/bindings.js'

/** A rule change the backend refused, still carrying the typed reason. Nothing was written. */
export class OpenRuleRefused extends TypedFailure<OpenRuleRefusal> {
  constructor(failure: OpenRuleRefusal) {
    super(failure, `open rule refused: ${failure.kind}`)
    this.name = 'OpenRuleRefused'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asOpenRuleRefusal(error: unknown): OpenRuleRefusal | null {
  return error instanceof OpenRuleRefused ? error.failure : null
}

const throwRefused = (refusal: OpenRuleRefusal): never => {
  throw new OpenRuleRefused(refusal)
}

/** Every rule, in list order, with where each app is now. `[]` where rules aren't offered. */
export async function openRulesList(): Promise<OpenRuleView[]> {
  try {
    return await commands.openRulesList()
  } catch {
    return []
  }
}

/**
 * Saves `rule` at the end (`index` `null`) or over rule `index`. Answers the list after.
 * @throws OpenRuleRefused; `asOpenRuleRefusal` gets the reason back.
 */
export const openRulesSave = unwrapIpc(() => commands.openRulesSave, throwRefused)

/**
 * Removes rule `index`. Answers the list after.
 * @throws OpenRuleRefused; `asOpenRuleRefusal` gets the reason back.
 */
export const openRulesRemove = unwrapIpc(() => commands.openRulesRemove, throwRefused)

/**
 * The apps that open every one of `extensions` (dots and case are forgiven), by name, for the
 * rule editor's chooser. `[]` when none do, or where rules aren't offered.
 */
export async function openRulesAppsForExtensions(extensions: string[]): Promise<OpenRuleAppChoice[]> {
  try {
    return await commands.openRulesAppsForExtensions(extensions)
  } catch {
    return []
  }
}

/** The "Choose an app" open panel; `null` for a cancel, or where rules aren't offered. */
export async function openRulesPickApp(): Promise<RuleApp | null> {
  try {
    return await commands.openRulesPickApp()
  } catch {
    return null
  }
}

/** The whole new list after any rule change, from any window or the menu. */
export async function onOpenRulesChanged(handler: (rules: OpenRuleView[]) => void): Promise<UnlistenFn> {
  return listenEvent(() => events.openRulesChanged)((payload) => {
    handler(payload.rules)
  })
}

/** The context menu's "Cmdr rule for .ext files" (or "Stop") just changed a rule: say so. */
export const onOpenRuleSetByMenu = listenEvent(() => events.openRuleSetByMenu)
