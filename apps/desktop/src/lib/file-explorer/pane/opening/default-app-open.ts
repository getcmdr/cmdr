/**
 * Enter, double-click, and the context menu's Open on a file: hand it to its default
 * app, or say plainly why that didn't happen. View in app (`view-in-app.ts`) shares the
 * refusals.
 *
 * Two gates, then the launch:
 *
 * 1. `rowHasFileOnThisMac`, instant and frontend-only: a row on a phone, a server, or
 *    in the `.git` portal or a backup snapshot has no path another app can open.
 * 2. The backend's own check, inside `openFile`: a direct SMB share whose macOS mount
 *    went away still lists `/Volumes/…` rows, and only its volume knows they lead
 *    nowhere (`crates/cmdr-file-tools/src/default_app.rs`).
 *
 * Either refusal gets a toast pointing at the viewer, which reads the file over Cmdr's
 * own connection. The launch itself now answers too: when macOS's opener says no, the
 * toast says so, where the open used to vanish into a silent catch.
 * ❌ Downloading to a temp file and opening that isn't built.
 *
 * Cmdr's own open-with rules (`#lib/open-rules/`) apply inside the backend's open. When
 * a rule names an app that's gone, nothing opens and the toast offers the OS's default
 * app (an open that skips the rules), by name where the OS has one, or the rules in Settings.
 */

import { asOpenPathError, defaultAppName, openFile, openFileIgnoringRules } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import RuleAppMissingToastContent from '#lib/open-rules/RuleAppMissingToastContent.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
import { announceOpening, OPENING_TOAST_ID, type OpenableEntry } from './opening-toast'
import { rowHasFileOnThisMac } from '../volume/row-capabilities'

const log = getAppLogger('fileExplorer')

/** Long enough to read a two-sentence notice that says what to do next. */
const NOTICE_TIMEOUT_MS = 8000

/**
 * What an open did: asked macOS to open the file, refused the row without launching,
 * or launched and heard macOS say no (or nothing in time).
 */
export type DefaultAppOpenOutcome = 'opened' | 'refusedNotOnThisMac' | 'notOpened'

/**
 * The key that runs View right now, for a toast to name, or `undefined` once no key
 * runs it (the toast then names the View command). ❗ Read live, ❌ never a literal
 * "F3" or a fall back to it: it's rebindable in Settings > Shortcuts, and removable.
 */
export function viewShortcut(): string | undefined {
  return shortcutAsText('file.view', 'toast')
}

/** How to open: through Cmdr's open-with rules (the default), or straight to the OS's default app. */
export interface DefaultAppOpenOptions {
  /** Skips the rules: the missing-app toast's "Open in {app}". */
  ignoreRules?: boolean
}

/**
 * Opens `entry` in its default app, or tells the user why it can't. `volumeId` is the
 * volume the ROW lives on: a pane's own, or the search-results snapshot's (which the
 * backend has no volume for, so its rows go straight to the opener).
 *
 * Never throws: every outcome the user should hear about becomes a toast, and the
 * callers are fire-and-forget key and menu handlers.
 */
export async function openWithDefaultAppOrExplain(
  volumeId: string,
  entry: OpenableEntry,
  options: DefaultAppOpenOptions = {},
): Promise<DefaultAppOpenOutcome> {
  if (!rowHasFileOnThisMac(volumeId, entry.path)) {
    log.info('Not opening {path}: no file another app can open on volume {volumeId}', { path: entry.path, volumeId })
    explainNotOnThisMac()
    return 'refusedNotOnThisMac'
  }
  const ignoreRules = options.ignoreRules === true
  // Side by side with the launch, never in front of it: the toast is the feedback a
  // slow share otherwise lacks. Skipping the rules, it names the OS's pick, not the rule's app.
  const announcing = announceOpening(entry, { ignoreRules })
  try {
    if (ignoreRules) await openFileIgnoringRules(entry.path, volumeId)
    else await openFile(entry.path, volumeId)
    return 'opened'
  } catch (error) {
    // Let the "Opening…" toast land first, so the reason replaces it and never the
    // other way round: its app-name lookup can answer after a fast refusal.
    await announcing
    return await explainRefusal(entry, error, {
      message: 'fileExplorer.open.ruleAppMissing.message',
      // The OS's own pick: "default app" alone read like ⇧⏎'s "Open in app", which follows the rules.
      otherAppName: () => defaultAppName(entry.path, { ignoreRules: true }),
      openOtherwise: () => void openWithDefaultAppOrExplain(volumeId, entry, { ignoreRules: true }),
    })
  }
}

/** What the missing-app toast says and offers for one of a rule's roles. */
export interface MissingRuleAppWording {
  message: 'fileExplorer.open.ruleAppMissing.message' | 'fileExplorer.open.ruleAppMissing.viewMessage'
  /** The app `openOtherwise` lands in, for the button to name. One extension lookup, fast even on a slow share. */
  otherAppName: () => Promise<string | null>
  /** Opens the file the way it would have gone without the missing app. */
  openOtherwise: () => void
}

/** Says why an open that threw didn't happen, on the "Opening…" toast's id, so the reason replaces it. */
export async function explainRefusal(
  entry: OpenableEntry,
  error: unknown,
  missingRuleApp: MissingRuleAppWording,
): Promise<DefaultAppOpenOutcome> {
  const failure = asOpenPathError(error)
  log.info('{fileName} didn’t open: {reason}', { fileName: entry.name, reason: failure?.type ?? error })
  if (failure?.type === 'notOnThisMac') {
    explainNotOnThisMac()
    return 'refusedNotOnThisMac'
  }
  // A rule names an app that's gone. Nothing launched, on purpose: a silent fallback
  // would open the file somewhere the person told Cmdr not to.
  if (failure?.type === 'ruleAppMissing') {
    await explainRuleAppMissing(entry, failure, missingRuleApp)
    return 'notOpened'
  }
  // The opener stopped answering, which on a wedged mount is no answer at all. The app
  // may still open the file, so saying it didn't could be wrong; the log has it.
  if (failure?.type === 'timedOut') return 'notOpened'
  // Windows: the person cancelled a UAC prompt or dismissed the "open with" picker. They know.
  if (failure?.type === 'cancelled') return 'notOpened'
  // Windows: a path with no plain spelling (too long, a trailing dot, `CON`), so nothing launched.
  const key = failure?.type === 'noPlainPath' ? 'fileExplorer.open.noPlainPath' : 'fileExplorer.open.didNotOpen'
  addToast(tString(key, { fileName: entry.name }), {
    level: 'warn',
    ...(failure?.type === 'noPlainPath'
      ? nextStepToast(OPENING_TOAST_ID)
      : { id: OPENING_TOAST_ID, timeoutMs: NOTICE_TIMEOUT_MS }),
  })
  return 'notOpened'
}

async function explainRuleAppMissing(
  entry: OpenableEntry,
  missing: { extension: string; appName: string },
  { message, otherAppName, openOtherwise }: MissingRuleAppWording,
): Promise<void> {
  const name = await otherAppName()
  addToast(RuleAppMissingToastContent, {
    id: OPENING_TOAST_ID,
    level: 'warn',
    dismissal: 'persistent',
    props: {
      message: tString(message, {
        fileName: entry.name,
        extension: missing.extension,
        appName: missing.appName,
      }),
      otherAppName: name,
      onOpenOtherwise: openOtherwise,
    },
  })
}

function explainNotOnThisMac(): void {
  const viewKey = viewShortcut()
  const message =
    viewKey === undefined
      ? tString('fileExplorer.open.notOnThisMacWithoutKey')
      : tString('fileExplorer.open.notOnThisMac', { viewKey })
  addToast(message, { id: OPENING_TOAST_ID, level: 'info', timeoutMs: NOTICE_TIMEOUT_MS })
}
