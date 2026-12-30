/**
 * Frontend handler for the "Go to path" command (⌘G) and the pure helpers the
 * dialog shares with it.
 *
 * The backend (`resolve_go_to_path`) owns all path reasoning and returns a
 * tagged `GoToPathResolution`. This handler is a thin presenter: it switches on
 * the typed `kind` discriminator (never on a message string) and calls the
 * shared navigation primitives. On any successful jump it records the RESOLVED
 * target into recents, never the raw typed input.
 */

import type { GoToPathResolution, GoToText, RecentPathEntry } from '#lib/ipc/bindings.js'
import { resolveGoToPath, trackEvent } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import {
  navigateToDirInPane,
  navigateToFileInPane,
  resolveLocationOrToast,
} from '#lib/file-explorer/navigation/navigate-and-select.js'
import { getFocusedPaneAddress } from '#lib/file-explorer/pane/focused-pane-reads.js'
import type { ExplorerAPI } from '../../routes/(main)/explorer-api'

import GoToPathAncestorToastContent from './GoToPathAncestorToastContent.svelte'
import { GO_TO_PATH_ANCESTOR_TOAST_ID } from './go-to-path-ids'
import { addRecentPath } from './recent-paths-state.svelte'
import { actOnSchemeInput, readSchemeInput, type GoToPathOutcome, type SchemeIntent } from './scheme-intercept'

export type { GoToPathOutcome }

export { GO_TO_PATH_ANCESTOR_TOAST_ID }

const log = getAppLogger('go-to-path')

/**
 * Resolve `input` against the focused pane and jump there. `readAs`: text somebody typed or pasted
 * (`path`), or the exact app path of a row in the dialog's list (`listed`).
 *
 * Contract (per `kind`):
 * - `directory` → navigate the focused pane into the dir.
 * - `file` → navigate to the parent dir and select the file (don't open it).
 * - `nearestAncestor` → navigate to the nearest existing ancestor, then fire an
 *   INFO toast whose back-shortcut is snapshotted at toast-creation.
 * - `invalid` → no-op (empty/unresolvable input; the dialog gates this anyway).
 * - a `<scheme>://` input → `scheme-intercept.ts` owns it, BEFORE the backend is
 *   asked: a saved server or a device navigates, any other server address opens
 *   the sign-in sheet and answers `handed_off`.
 *
 * Once the pane accepts the navigation, the resolved target is recorded into
 * recents. A refused navigation records nothing: the path didn't work, so the
 * recents list mustn't offer it again. The helper is a no-op when `explorer` is `undefined`
 * (HMR or pre-mount).
 *
 * Returns the resolution so callers (the dialog) can react (close on success,
 * stay open on `invalid`).
 */
export async function goToPath(
  explorer: ExplorerAPI | undefined,
  input: string,
  readAs: GoToText = 'path',
): Promise<GoToPathOutcome | undefined> {
  if (!explorer) {
    log.debug('goToPath: no explorer; skipping (HMR or pre-mount)')
    return undefined
  }
  const { outcome, result } = await jump(explorer, input, readAs)
  // Once per jump, from its single exit: the dialog's only route to a navigation.
  void trackEvent('go_to_folder_used', { outcome: result })
  return outcome
}

/**
 * How a jump ended, for `go_to_folder_used`. `navigated` / `selected_file` /
 * `nearest_ancestor` are the pane accepting it; `not_found` is the resolver's
 * `invalid`; `refused` is a target with no volume or a pane that declined;
 * `unresolved` is the resolver's own typed refusal; `handed_off` is a server
 * address the sign-in sheet takes over.
 */
type GoToFolderResult =
  | 'navigated'
  | 'selected_file'
  | 'nearest_ancestor'
  | 'not_found'
  | 'refused'
  | 'unresolved'
  | 'handed_off'

interface Jumped {
  outcome: GoToPathOutcome | undefined
  result: GoToFolderResult
}

async function jump(explorer: ExplorerAPI, input: string, readAs: GoToText): Promise<Jumped> {
  // ❗ Before the local resolver, always. A `sftp://` or `smb://` input joins onto
  // the pane's directory there and answers `invalid`; here it navigates to the
  // saved place, or opens the sheet on the address.
  const intent = await readSchemeInput(input)
  if (intent) {
    // A row's place keeps the space its name may end in, which reading typed text drops.
    const exact = intent.kind === 'place' && readAs === 'listed' ? { ...intent, path: input } : intent
    return goToSchemeInput(explorer, exact)
  }

  const baseDir = getFocusedPaneAddress()
  const result = await resolveGoToPath(input, baseDir, readAs)
  if (result.status === 'error') {
    // The backend's refusal is typed, so the log names the REASON; there is no
    // sentence here for a copy edit to change under it.
    log.info("goToPath: couldn't resolve {input}: {reason}", { input, reason: result.error.type })
    return { outcome: undefined, result: 'unresolved' }
  }

  const resolution = result.data
  const pane = explorer.getFocusedPane()

  // Exhaustive switch on the typed enum. Never branch on a message string —
  // the `kind` discriminator is the contract. Each jump resolves its target dir
  // to a `Location` (volume id + path) on the FE at jump time — `resolve_go_to_path`
  // stays pure (two consumers, incl. a per-keystroke preview), so the volume
  // `statfs` happens here, once, only when the user actually jumps.
  switch (resolution.kind) {
    case 'directory': {
      const location = await resolveLocationOrToast(resolution.path)
      if (!location) return { outcome: resolution, result: 'refused' }
      if (!(await navigateToDirInPane(explorer, pane, location))) return { outcome: resolution, result: 'refused' }
      await recordRecent(resolution.path)
      return { outcome: resolution, result: 'navigated' }
    }
    case 'file': {
      const location = await resolveLocationOrToast(resolution.parentDir)
      if (!location) return { outcome: resolution, result: 'refused' }
      if (!(await navigateToFileInPane(explorer, pane, location, resolution.fileName))) {
        return { outcome: resolution, result: 'refused' }
      }
      await recordRecent(resolution.path, true)
      return { outcome: resolution, result: 'selected_file' }
    }
    case 'nearestAncestor': {
      const location = await resolveLocationOrToast(resolution.ancestorDir)
      if (!location) return { outcome: resolution, result: 'refused' }
      if (!(await navigateToDirInPane(explorer, pane, location))) return { outcome: resolution, result: 'refused' }
      addToast(GoToPathAncestorToastContent, {
        id: GO_TO_PATH_ANCESTOR_TOAST_ID,
        level: 'info',
        toastGroup: 'go-to-path',
        props: {
          requested: resolution.requested,
          landed: resolution.ancestorDir,
        },
      })
      await recordRecent(resolution.ancestorDir)
      return { outcome: resolution, result: 'nearest_ancestor' }
    }
    case 'invalid':
      log.debug('goToPath: invalid input {input}: {reason}', { input, reason: resolution.reason })
      return { outcome: resolution, result: 'not_found' }
  }
}

/** Acts on a `<scheme>://` input, and jumps to the place it named when there is one. */
async function goToSchemeInput(explorer: ExplorerAPI, intent: SchemeIntent): Promise<Jumped> {
  const outcome = await actOnSchemeInput(intent, {
    // ❗ The SAME destination ⌘K's hand-off uses: the saved host's share list,
    // mounting the share the address named. An SMB connect is a share MOUNT, so
    // there is no volume to navigate to until that mount lands.
    onSmbHandOff: (handOff) => {
      explorer.openSmbHandOffInFocusedPane(handOff)
    },
    // An SFTP, WebDAV, or S3 address connects a place, and the jump lands on it.
    onConnected: ({ volumeId, root }) => {
      explorer.navigate({
        pane: explorer.getFocusedPane(),
        to: { selectVolume: { volumeId, path: root } },
        source: 'user',
      })
    },
  })
  if (outcome.kind === 'handed_off') return { outcome, result: 'handed_off' }
  if (outcome.kind !== 'directory') return { outcome, result: 'not_found' }
  const location = await resolveLocationOrToast(outcome.path)
  if (!location) return { outcome, result: 'refused' }
  if (!(await navigateToDirInPane(explorer, explorer.getFocusedPane(), location))) return { outcome, result: 'refused' }
  await recordRecent(outcome.path)
  return { outcome, result: 'navigated' }
}

/**
 * Records a resolved target into recents. Routes through the `$state` mirror so
 * the dialog's in-memory list stays in sync (the mirror writes the backend and
 * re-reads the authoritative order). Best-effort.
 */
async function recordRecent(path: string, isFile = false): Promise<void> {
  const entry: RecentPathEntry = {
    id: crypto.randomUUID(),
    timestamp: Date.now(),
    path,
    isFile,
  }
  await addRecentPath(entry)
}

/**
 * Whether to prefill the dialog's textbox from the clipboard: only when the
 * clipboard string resolves to something that actually exists on disk (an
 * existing directory or file). A nearest-ancestor or invalid resolution means
 * the clipboard isn't a real path, so the box opens empty.
 */
export function shouldPrefillClipboard(resolution: GoToPathResolution): boolean {
  return resolution.kind === 'directory' || resolution.kind === 'file'
}
