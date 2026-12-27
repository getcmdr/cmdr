/**
 * Handing a file to the text editor the user chose, and saying anything the launch
 * brings back other than a plain success, the one-time hint included.
 *
 * The pane guard (`file-explorer/pane/opening/editor-open.ts`) has already decided the row
 * is a real file on this Mac, so this module never touches a pane. Rust decides
 * which app launches (a Cmdr rule's Edit app, else the chosen one) and whether it's
 * still there; this side owns the stored choice and every word shown.
 */

import { asOpenInEditorError, listTextEditors, openInEditor } from '#lib/tauri-commands/index.js'
import type { EditorOpenReport, OpenInEditorError } from '#lib/ipc/bindings.js'
import { addToast, dismissToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { basenameOf, type CanonicalPath } from '#lib/path/canonical.js'
import { getAppLogger } from '#lib/logging/logger.js'
import RuleAppMissingToastContent from '#lib/open-rules/RuleAppMissingToastContent.svelte'
import { decideEditorHint } from './editor-hint'
import { SYSTEM_DEFAULT_EDITOR_CHOICE } from './text-editor-choice'
import {
  getTextEditorChoice,
  getTextEditorHintSeen,
  markTextEditorHintSeen,
  setTextEditorChoice,
} from './text-editor-setting'
import TextEditorToastContent from './TextEditorToastContent.svelte'

const log = getAppLogger('fileExplorer')

/**
 * One id for everything this feature says, so a second word replaces the first
 * rather than stacking: they're all about the same press and the same setting.
 *
 * ❗ An id, ❌ never `toastGroup` + `maxInGroup: 1`: a group full of PERSISTENT
 * toasts drops the INCOMING one instead of evicting anything
 * (`open-terminal/DETAILS.md` § The toasts). The pane guard's "not on this Mac"
 * refusal keeps its own transient toast.
 */
const TOAST_ID = 'text-editor'

/** Wider than the 360 default, so a sentence carrying a long app name doesn't run to five lines. */
const TOAST_WIDTH_PX = 400

/**
 * Says one thing, retiring whatever this feature said before.
 *
 * The dismiss is what makes the replacement total: `addToast`'s same-id path swaps
 * the content, dismissal, and props, but keeps the first toast's `widthPx`, so a
 * plain error toast raised over the 400 px hint would stay 400 px wide.
 */
function replaceToast(content: Parameters<typeof addToast>[0], options: Parameters<typeof addToast>[1]): void {
  dismissToast(TOAST_ID)
  addToast(content, { ...options, id: TOAST_ID })
}

/**
 * Opens `path` in the Edit app a Cmdr rule names for its type, else in the chosen text
 * editor (`ignoreRules` goes straight there). Resolves `true` when an app was asked to
 * open the file (a fallback to the system default included), `false` when the launch
 * never started. After `false` the user can still open the file from a missing rule app's
 * toast; `onOpenedLater` runs once an app was asked to, for a caller that waits on the file.
 *
 * Never throws: every outcome the user should hear about becomes a toast, and the
 * callers are fire-and-forget key and command handlers.
 */
export async function openFileInEditor(
  path: string,
  { ignoreRules = false, onOpenedLater }: { ignoreRules?: boolean; onOpenedLater?: () => void } = {},
): Promise<boolean> {
  // Read synchronously, before any await, so the launch starts in the same tick
  // as the key press that asked for it.
  const appChoice = getTextEditorChoice()
  const hintSeen = getTextEditorHintSeen()
  // Other editors only matter while the hint could still show, so Rust lists them
  // only then; every other press stays a plain launch.
  const askAboutOtherEditors = !hintSeen && appChoice === SYSTEM_DEFAULT_EDITOR_CHOICE

  let report: EditorOpenReport | null = null
  try {
    report = await openInEditor(path, appChoice, askAboutOtherEditors, ignoreRules)
    retireNextStepToast(TOAST_ID)
  } catch (error) {
    const refusal = asOpenInEditorError(error)
    if (refusal?.type === 'ruleAppMissing') await reportMissingRuleApp(path, appChoice, refusal, onOpenedLater)
    else {
      // An editor that's slow to start asks for nothing.
      const lasting = refusal?.type === 'timedOut' ? {} : nextStepToast(TOAST_ID)
      replaceToast(refusalText(refusal, path), { level: 'error', ...lasting })
    }
  }

  if (report?.outcome === 'chosen_app_missing_opened_default_instead') {
    reportMissingApp(report.openedInName)
  }

  const hint = decideEditorHint({ hintSeen, storedChoice: appChoice, report })
  if (hint.markSeen) markTextEditorHintSeen()
  if (hint.showHint) showHint(report?.openedInName ?? null)

  return report !== null
}

/** The words for a launch that never started, a missing rule app aside. */
function refusalText(refusal: Exclude<OpenInEditorError, MissingRuleApp> | null, path: string): string {
  switch (refusal?.type) {
    case 'timedOut':
      return tString('fileExplorer.edit.timedOut')
    // Windows: a path with no plain spelling (too long, a trailing dot, `CON`): Enter's words.
    case 'noPlainPath':
      // An app path: `/`-separated, a drive or share root kept whole (`basenameOf`).
      return tString('fileExplorer.open.noPlainPath', { fileName: basenameOf(path as CanonicalPath) })
    default:
      return tString('fileExplorer.edit.launchRefused')
  }
}

/** The refusal when a rule's Edit app is gone. */
type MissingRuleApp = Extract<OpenInEditorError, { type: 'ruleAppMissing' }>

/**
 * The rule's Edit app is gone, so nothing opened: say so, and offer the app in "Edit files
 * in", which is where the file would go without the rule. ❌ Never resets that setting, whose
 * app is fine.
 */
async function reportMissingRuleApp(
  path: string,
  appChoice: string,
  missing: MissingRuleApp,
  onOpenedLater?: () => void,
): Promise<void> {
  const otherAppName = await chosenEditorName(appChoice)
  replaceToast(RuleAppMissingToastContent, {
    level: 'warn',
    dismissal: 'persistent',
    widthPx: TOAST_WIDTH_PX,
    props: {
      message: tString('fileExplorer.open.ruleAppMissing.editMessage', {
        fileName: basenameOf(path as CanonicalPath),
        extension: missing.extension,
        appName: missing.appName,
      }),
      otherAppName,
      onOpenOtherwise: () =>
        void openFileInEditor(path, { ignoreRules: true }).then((opened) => {
          if (opened) onOpenedLater?.()
        }),
    },
  })
}

/** What the app in "Edit files in" is called: the system default's name once the chosen one is gone, as F4 falls back. */
async function chosenEditorName(appChoice: string): Promise<string | null> {
  try {
    const { data } = await listTextEditors(appChoice)
    const { chosenId, apps, defaultAppName } = data
    return apps.find((app) => app.id === chosenId)?.displayName ?? defaultAppName
  } catch (err) {
    log.warn('Naming the app in “Edit files in” did not work: {err}', { err })
    return null
  }
}

/**
 * Puts the setting back to the system default, so the next press opens the same
 * app without saying this again, and names the app the file DID open in.
 *
 * Worded from the report, never from the setting: once a bundle is gone there's
 * nothing left to read its name from, and the setting has just been reset anyway.
 */
function reportMissingApp(openedInName: string | null): void {
  setTextEditorChoice(SYSTEM_DEFAULT_EDITOR_CHOICE)
  const message =
    openedInName === null
      ? tString('fileExplorer.edit.appMissingUnnamed')
      : tString('fileExplorer.edit.appMissing', { app: openedInName })
  replaceToast(TextEditorToastContent, {
    level: 'info',
    dismissal: 'persistent',
    props: { message },
    widthPx: TOAST_WIDTH_PX,
  })
}

/**
 * The one-time hint: which app the file opened in, and where to pick another.
 *
 * Persistent, with its own Dismiss: it's the only place this setting is ever
 * advertised, and it shows exactly once, so a transient toast would be a coin flip
 * on whether anyone read it.
 */
function showHint(openedInName: string | null): void {
  const message =
    openedInName === null
      ? tString('fileExplorer.edit.hintUnnamed')
      : tString('fileExplorer.edit.hint', { app: openedInName })
  replaceToast(TextEditorToastContent, {
    level: 'info',
    dismissal: 'persistent',
    once: true,
    props: { message, showDismiss: true },
    widthPx: TOAST_WIDTH_PX,
  })
}
