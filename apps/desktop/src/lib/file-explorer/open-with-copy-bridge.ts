/**
 * "Open with" copy notice bridge.
 *
 * A file inside an archive (or a repo's `.git` snapshot, or a restic backup) has no file of its own, so
 * "Open with" copies it out before launching the app. Two backend events become toasts:
 *
 * - `open-with-copy-refused`: the copy couldn't be made (too big, a damaged archive), so
 *   no app opened; without the warning the click would do nothing at all. A LOCKED
 *   container's refusal raises the password prompt instead (the explorer's browse-mode
 *   unlock flow), whose unlock retries the launch Rust parked for it (`retryOpenWith`); a
 *   wrong password comes back as a fresh refusal with `wrongAttempt`, which re-raises the
 *   prompt in its "That didn't work" state. The app and the files stay parked in Rust, so
 *   the retry names nothing but the refusal's `retryId`. An agent answering the prompt
 *   over MCP's `unlock` retries too, as browse mode does: the person picked the app, and
 *   the launch writes only a temp copy.
 * - `open-with-copy-launched`: the app got a read-only copy. Nothing else tells the
 *   person that what they save there won't go back into the original.
 *
 * A third event rides along, `open-with-not-on-this-mac`: the row's volume hands out
 * paths no other app can open (a phone, a server, a direct SMB share whose macOS mount
 * went away), so no app launched. Rust checks it in `launch_with`, because only the
 * volume knows when a share's mount is gone. It names no app for Windows' "Choose another
 * app", which hadn't picked one, so that toast is Enter's own app-free one.
 *
 * And a fourth, Windows only, `open-with-no-plain-path`: the row's path has no plain
 * spelling another app reads as this same file, so nothing launched; its toast is Enter's
 * own for the same refusal.
 *
 * The click lands on the native context menu, which Rust handles end to end
 * (`menu/open_with/mod.rs::launch_with`), so the frontend never sees the launch: the
 * events are its only way to hear about it. Keyed per file, so clicking again replaces
 * the notice instead of stacking a copy. Mounted from `routes/(main)/window-services.ts`
 * beside the other event bridges.
 */

import { type UnlistenFn } from '@tauri-apps/api/event'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatByteSize } from '#lib/units/index.js'
import { formatInteger } from '#lib/intl/number-format.js'
import {
  onOpenWithCopyLaunched,
  onOpenWithCopyRefused,
  onOpenWithNoPlainPath,
  onOpenWithNotOnThisMac,
  onNativePickerRefused,
  retryOpenWith,
} from '#lib/tauri-commands/index.js'
import { showPickerRefusedToast } from '#lib/updates/picker-refused.js'
import type {
  OpenWithCopyLaunched,
  OpenWithCopyRefusal,
  OpenWithCopyRefused,
  OpenWithCopySource,
  OpenWithNoPlainPath,
  OpenWithNotOnThisMac,
  OpenWithUnlock,
} from '#lib/ipc/bindings.js'
import { viewShortcut } from './pane/opening/default-app-open'
import { openingCopySettled } from './pane/opening/opening-toast'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { ExplorerAPI } from '../../routes/(main)/explorer-api'

const log = getAppLogger('fileExplorer')

/** Every refusal but a locked container's, which asks for the password instead of a toast. */
type WordedRefusal = Exclude<OpenWithCopyRefusal, { kind: 'needsPassword' }>

/** A refusal the toast words. */
type WordedNotice = Omit<OpenWithCopyRefused, 'reason'> & { reason: WordedRefusal }

/** Long enough to read a two-sentence notice that says what to do next. */
const NOTICE_TIMEOUT_MS = 10_000

/** Mounts all four listeners. Returns their unsubscribe. `getExplorer` reaches the password
 *  prompt, read when a refusal lands rather than at mount. */
export async function startOpenWithCopyBridge(getExplorer: () => ExplorerAPI | undefined): Promise<UnlistenFn> {
  const unlistenRefused = await onOpenWithCopyRefused((payload) => {
    handleRefused(payload, getExplorer)
  })
  const unlistenLaunched = await onOpenWithCopyLaunched(raiseLaunchedNotice)
  const unlistenNotOnThisMac = await onOpenWithNotOnThisMac(raiseNotOnThisMacNotice)
  const unlistenNoPlainPath = await onOpenWithNoPlainPath(raiseNoPlainPathNotice)
  // "Other…"'s picker never appeared: a restart onto the installed update fixes it.
  const unlistenPickerRefused = await onNativePickerRefused(showPickerRefusedToast)
  log.debug('Open-with copy notice bridge mounted')
  return () => {
    unlistenRefused()
    unlistenLaunched()
    unlistenNotOnThisMac()
    unlistenNoPlainPath()
    unlistenPickerRefused()
  }
}

function raiseNoPlainPathNotice({ fileName }: OpenWithNoPlainPath): void {
  log.info('Open with didn’t launch: {fileName} has no plain path another app reads', { fileName })
  addToast(tString('fileExplorer.open.noPlainPath', { fileName }), {
    level: 'warn',
    ...nextStepToast('open-with-no-plain-path'),
  })
}

function raiseNotOnThisMacNotice({ appName }: OpenWithNotOnThisMac): void {
  log.info('Open with {appName} didn’t launch: the file has no path another app can open', { appName })
  const viewKey = viewShortcut()
  const message = notOnThisMacText(appName, viewKey)
  addToast(message, {
    level: 'info',
    timeoutMs: NOTICE_TIMEOUT_MS,
    id: 'open-with-not-on-this-mac',
  })
}

/** The not-on-this-computer words, naming the app when one was picked (Windows' "Choose another app" hadn't). */
function notOnThisMacText(appName: string | null, viewKey: string | undefined): string {
  if (appName === null) {
    return viewKey === undefined
      ? tString('fileExplorer.open.notOnThisMacWithoutKey')
      : tString('fileExplorer.open.notOnThisMac', { viewKey })
  }
  return viewKey === undefined
    ? tString('fileExplorer.openWith.notOnThisMacWithoutKey', { appName })
    : tString('fileExplorer.openWith.notOnThisMac', { appName, viewKey })
}

function raiseLaunchedNotice({ fileName, appName, copyCount }: OpenWithCopyLaunched): void {
  log.info('Open with {appName} launched on {copyCount} read-only copies', { appName, copyCount })
  openingCopySettled()
  retireNextStepToast(refusedToastId(fileName))
  addToast(
    tString('fileExplorer.openWith.readOnlyCopy', {
      fileName,
      appName,
      count: copyCount,
      countText: formatInteger(copyCount),
    }),
    { level: 'info', timeoutMs: NOTICE_TIMEOUT_MS, id: `open-with-copy-launched-${fileName}` },
  )
}

/** A locked container asks for its password; every other refusal is a toast. */
function handleRefused(payload: OpenWithCopyRefused, getExplorer: () => ExplorerAPI | undefined): void {
  const { reason, unlock } = payload
  openingCopySettled()
  if (reason.kind !== 'needsPassword') {
    raiseNotice({ ...payload, reason })
    return
  }
  const explorer = getExplorer()
  if (unlock === null || explorer === undefined) {
    // No row spelling to name the container by, or no explorer to ask in: nothing the
    // person can act on, so the log is the only place it can go.
    log.warn('Open with {appName}: the password prompt for {fileName} can’t be raised ({why})', {
      appName: payload.appName,
      fileName: payload.fileName,
      why: unlock === null ? 'no retry' : 'no explorer',
    })
    return
  }
  log.info('Open with {appName} is waiting on a password ({state}): {path}', {
    appName: payload.appName,
    state: reason.wrongAttempt ? 'rejected' : 'first prompt',
    path: unlock.path,
  })
  explorer.promptUnlock({
    volumeId: unlock.parentVolumeId,
    path: unlock.path,
    container: reason.container,
    wrongAttempt: reason.wrongAttempt,
    retry: () => {
      void retryLaunch(unlock)
    },
  })
}

/** Re-runs the parked launch once the password is in. Its outcome comes back as an event. */
async function retryLaunch({ retryId, path }: OpenWithUnlock): Promise<void> {
  try {
    const refusal = await retryOpenWith(retryId)
    if (refusal !== null) log.warn('Open with retry didn’t start ({reason}): {path}', { reason: refusal.type, path })
  } catch (err) {
    log.warn('Open with retry didn’t reach the backend: {error}', { error: err })
  }
}

const refusedToastId = (fileName: string) => `open-with-copy-refused-${fileName}`

/** Which refusals' words ({@link noticeText}) name something to do. */
const NAMES_NEXT_STEP: Record<WordedNotice['reason']['kind'], boolean> = {
  notEnoughSpace: true,
  archiveTooLarge: true,
  unreadable: true,
  archiveUnreadable: false,
  tooLarge: false,
}

function raiseNotice(payload: WordedNotice): void {
  log.info('Open with {appName} didn’t launch: couldn’t copy {fileName} out ({reason})', {
    appName: payload.appName,
    fileName: payload.fileName,
    reason: payload.reason.kind,
  })
  addToast(noticeText(payload), {
    level: 'warn',
    ...(NAMES_NEXT_STEP[payload.reason.kind]
      ? nextStepToast(refusedToastId(payload.fileName))
      : { id: refusedToastId(payload.fileName), timeoutMs: NOTICE_TIMEOUT_MS }),
  })
}

function noticeText({ fileName, appName, reason, source }: WordedNotice): string {
  switch (reason.kind) {
    case 'tooLarge':
      // The archive reasons below only ever come from an archive; this one can come
      // from a repo's history or a backup snapshot too, neither "inside the archive".
      return tString(tooLargeKey(source), { fileName, appName, limit: formatByteSize(reason.cap) })
    case 'notEnoughSpace':
      return tString('fileExplorer.openWith.copyRefused.notEnoughSpace', {
        fileName,
        appName,
        size: formatByteSize(reason.needed),
      })
    case 'archiveUnreadable':
      return tString('fileExplorer.openWith.copyRefused.archiveUnreadable', { fileName, appName })
    case 'archiveTooLarge':
      return tString('fileExplorer.openWith.copyRefused.archiveTooLarge', { fileName, appName })
    case 'unreadable':
      return tString('fileExplorer.openWith.copyRefused.unreadable', { fileName, appName })
    default: {
      const unhandled: never = reason
      return unhandled
    }
  }
}

/** Where a too-big file sits, in the words its toast uses. */
function tooLargeKey(source: OpenWithCopySource): MessageKey {
  switch (source) {
    case 'archive':
      return 'fileExplorer.openWith.copyRefused.tooLarge'
    case 'repoHistory':
      return 'fileExplorer.openWith.copyRefused.tooLargeInRepoHistory'
    case 'backup':
      return 'fileExplorer.openWith.copyRefused.tooLargeInBackup'
    default: {
      const unhandled: never = source
      return unhandled
    }
  }
}
