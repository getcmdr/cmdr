/**
 * What a Servers row's F8, Edit, right-click, and row-menu picks do, an SMB server's included.
 *
 * ❗ **A one-place server and an SMB server take different paths at every branch**, and that
 * is the whole reason this module exists as a unit. A one-place server is a PLACE the servers
 * family speaks for (`forgetSavedServer`, `row-menu.ts`); an SMB server is a manual-server
 * entry plus its share history, whose "disconnect" unmounts shares rather than dropping a
 * session. Mixing them is how a Forget removes the wrong thing. Every action takes the row by
 * its OWN id (`server-row-of-entry.ts`).
 */

import {
  disconnectNetworkHost,
  forgetSavedSmbHost,
  forgetSavedSmbHostPassword,
  listSavedServers,
  savedServerOfShareList,
  forgetServer,
  forgetServerSecret,
  smbHostHasMounts,
} from '#lib/tauri-commands/index.js'
import { forgetShareListsOfMachine, getCredentialStatus, setCredentialStatus } from './network-store.svelte'
import {
  forgetSavedServer,
  forgetServerQuestion,
  runServerRowAction,
  setServerAutoReconnect,
} from '../navigation/server-row-actions'
import {
  runRowFix,
  runVolumeRowAction,
  smbHostRowMenu,
  volumeRowMenu,
  type RowToggleKind,
  type ServerRowMenu,
  type ServerRowMenuEntry,
} from '../navigation/row-menu'
import { runServerAccountAction, serverAccountFacts } from './share-list-sign-in'
import { EjectFailure } from '../navigation/eject-error'
import { wordEjectRefusal } from '../navigation/eject-error-messages'
import { raiseEjectRefusal } from '#lib/file-explorer/navigation/eject-refusal-toast.js'
import { isVolumeBusy } from '#lib/stores/volume-busy-store.svelte.js'
import { confirmDialog, confirmWithCheckbox } from '#lib/utils/confirm-dialog.js'
import { openEditServerSheet } from '#lib/servers/open-sign-in.js'
import { addToast } from '#lib/ui/toast/index.js'
import { retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { ServerRow } from './server-row-of-entry'
import { shareListServerLabel } from './share-list-label'
import type { NetworkHost, VolumeInfo } from '../types'
import type { ServerDisconnect, VolumeContextActionKind } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('servers')

/** What the actions read from the component, live. */
export interface ServerRowActionDeps {
  /** The rows on screen, for resolving a menu answer back to one. */
  getRows: () => ServerRow[]
  /** The volume list, which is where a live place's `VolumeInfo` lives. */
  getVolumes: () => VolumeInfo[]
  /** Re-read the saved list after a write the volume list won't announce. */
  refreshSaved: () => Promise<void>
  /** Do what Enter on the row does: a server's place, share list, or root. */
  openRow: (row: ServerRow) => void
}

/** What a row's menu learned when it opened, beyond what the row and the stores say live. */
export interface RowMenuOpenFacts {
  /** A share from the row's SMB host is mounted (asked once per open: `smbHostHasMounts`). */
  hasMounts: boolean
}

export interface ServerRowActions {
  /** F8, and the row menu's "Forget server". */
  forget: (row: ServerRow) => Promise<void>
  /** A row's menu, or `null` for a row with none. Read live, so it follows the stores. */
  rowMenu: (row: ServerRow, opened: RowMenuOpenFacts) => ServerRowMenu | null
  /** A pick from a row's menu. */
  runRowEntry: (row: ServerRow, entry: ServerRowMenuEntry) => Promise<void>
  /** The row with this id as the list holds it NOW, or `null` once it left. */
  rowById: (id: string) => ServerRow | null
}

/** Edit's "nothing to edit here" hints share one toast `id`, so a key pressed again replaces it rather than stacking copies. */
const EDIT_HINT = { level: 'info', id: 'servers-edit-hint' } as const

/**
 * "Edit server…" on the Servers row the cursor is on: what Edit and Rename (`file.edit`, `file.rename`, F4 and
 * F2 / ⇧F6 by default) and `servers.edit` do in the Servers list, since a server's name and settings are what it has
 * to rename or edit.
 *
 * A one-place server goes through the row menu's own Edit, which re-reads the saved list; an SMB host opens on the
 * entry its row carries, as its row menu's Edit does. ❗ A row with nothing saved to edit (a host only mDNS
 * knows) says why, ❌ never does nothing: a key that silently did nothing reads as a broken key.
 */
export async function editServerRow(row: ServerRow): Promise<void> {
  if (!row.saved) {
    addToast(tString('servers.hub.editNearbyHint', { name: row.name }), EDIT_HINT)
    return
  }
  retireNextStepToast(EDIT_HINT.id)
  // A one-place server, which edits on its own through its volume id.
  if (row.volumeId) {
    await runServerRowAction({ action: 'edit', volumeId: row.volumeId, volumeName: row.name })
    return
  }
  // An SMB host, or an S3 account: no place, so the sheet edits the server itself (its name, for S3 its secret too).
  await openEditServerSheet(row.saved)
}

/**
 * "Edit server…" for what the Servers volume shows (`file.edit`, `file.rename`, `servers.edit` there): the Servers
 * row under the cursor, else the saved server whose Servers row opens the share list at `shareListPath` (Rust's
 * `saved_server_of_share_list`, the Servers list's own match). ❗ Every case answers: "Add server…" under the
 * cursor asks for a server, ❌ never nothing.
 */
export async function editServerInView(view: { row: ServerRow | null; shareListPath: string | null }): Promise<void> {
  if (view.row) {
    await editServerRow(view.row)
    return
  }
  const path = view.shareListPath
  if (!path) {
    addToast(tString('servers.hub.editPickHint'), EDIT_HINT)
    return
  }
  const name = shareListServerLabel(path) ?? path
  const saved = await savedServerOfShareList(path)
    .then(async (id) => (id === null ? null : ((await listSavedServers()).find((server) => server.id === id) ?? null)))
    .catch((e: unknown) => {
      log.warn('Reading the saved server to edit {name} broke down: {error}', { name, error: e })
      return null
    })
  if (saved) await openEditServerSheet(saved)
  else addToast(tString('servers.hub.editNearbyHint', { name }), EDIT_HINT)
}

export function createServerRowActions(deps: ServerRowActionDeps): ServerRowActions {
  /**
   * F8. A saved server goes (after a confirmation); a host only mDNS knows about
   * has nothing to forget, and says so.
   */
  async function forget(row: ServerRow): Promise<void> {
    if (!row.saved) {
      addToast(tString('fileExplorer.network.browser.cannotRemoveDiscovered'), { level: 'warn' })
      return
    }
    if (row.volumeId) {
      // A one-place server: the servers family owns the confirmation and the toast,
      // so the Servers list and the switcher's menu ask the same question.
      await forgetSavedServer(row.volumeId, row.name)
      return
    }
    if (row.protocol === 's3') {
      await forgetS3Account(row)
      return
    }
    await removeSavedSmbHost(row)
  }

  /**
   * Forgets an S3 account: every place saved under it, and (the box, checked by
   * default) the secret access key they share. ❗ The secret FIRST, through one of
   * the places: once they're gone, nothing names the account's entry any more.
   */
  async function forgetS3Account(row: ServerRow): Promise<void> {
    const places = row.saved?.places ?? []
    if (places.length === 0) return
    const { confirmed, checked } = await confirmWithCheckbox(
      forgetServerQuestion(
        tString('servers.hub.forgetAccountConfirm', { name: row.name, count: places.length }),
        tString('servers.hub.forgetSecretKeyToo'),
      ),
    )
    if (!confirmed) return
    if (checked) {
      try {
        await forgetServerSecret(places[0].volumeId)
      } catch (e) {
        log.warn('Forgetting the secret of the S3 account {id} broke down: {error}', { id: row.id, error: e })
        addToast(tString('fileExplorer.navigation.forgetSecretRefusedToast', { name: row.name }), { level: 'error' })
      }
    }
    for (const place of places) {
      try {
        await forgetServer(place.volumeId)
      } catch (e) {
        log.warn('Forgetting the S3 place {id} broke down: {error}', { id: place.volumeId, error: e })
        addToast(tString('fileExplorer.navigation.forgetServerRefusedToast', { name: place.name }), { level: 'error' })
      }
    }
  }

  /**
   * Forgets a saved SMB host: its manual entry, its sign-in history, and the
   * shares saved under it, and (the box, checked by default) its stored password.
   *
   * ❗ Nothing is unmounted behind the person's back. But Cmdr lists every server a
   * mounted share comes from (`manual_servers::remember_mounted_servers`), so a host
   * with a share still mounted would come right back: for one, the question offers to
   * unmount its shares first, and a share that won't go keeps the host saved.
   */
  async function removeSavedSmbHost(row: ServerRow): Promise<void> {
    const host = row.host
    // The kernel's mount table, matched by where the host dials: no password read.
    const mounted = host ? await smbHostHasMounts(host).catch(() => false) : false
    const question = mounted
      ? {
          ...forgetServerQuestion(
            tString('fileExplorer.network.browser.removeMountedHostConfirm', { hostName: row.name }),
          ),
          confirmLabel: tString('fileExplorer.network.browser.disconnectAndForgetButton'),
        }
      : forgetServerQuestion(tString('fileExplorer.network.browser.removeHostConfirm', { hostName: row.name }))
    // ❗ The password box only where one may be stored, known without a Keychain read.
    const { confirmed, checked } = mayHaveStoredPassword(row)
      ? await confirmWithCheckbox(question)
      : { confirmed: await confirmDialog(question.message, question.title, question.confirmLabel), checked: false }
    if (!confirmed) return
    if (mounted && host && !(await unmountAllOf(host, row.name))) return
    // ❗ The password FIRST: the backend finds its names on the rows the Forget removes.
    if (checked) await forgetHostPassword(row)
    try {
      const forgotten = await forgetSavedSmbHost(row.id)
      if (!forgotten) throw new Error('nothing saved under that host')
      // Who its share lists signed in as goes with it, the frontend's copy of what the
      // backend's Forget just dropped.
      if (host) forgetShareListsOfMachine(host)
      addToast(tString('fileExplorer.network.browser.hostRemoved', { hostName: row.name }), { level: 'success' })
      await deps.refreshSaved()
    } catch {
      addToast(tString('fileExplorer.network.browser.hostRemoveFailed', { hostName: row.name }), { level: 'error' })
    }
  }

  /**
   * Unmounts every share of `host`, for a Forget that would otherwise see it come right
   * back. Answers whether none is left; one that stayed says so, and why where the backend
   * can tell.
   *
   * ❗ "Close what's using them" only where a share stayed for no reason Cmdr knows: each reason
   * brings its own way out, and an administrator's share isn't in use at all.
   */
  async function unmountAllOf(host: NetworkHost, label: string): Promise<boolean> {
    let everyReasonSaid = false
    try {
      const { kept } = await disconnectNetworkHost(host)
      if (!(await smbHostHasMounts(host))) return true
      sayWhatStayed(host.id, kept)
      // An `unexpected` one says that Cmdr couldn't tell.
      everyReasonSaid = kept.length > 0 && kept.every(({ error }) => error.type !== 'unexpected')
    } catch (e) {
      log.warn('Unmounting the shares of {host} before forgetting it broke down: {error}', {
        host: host.name,
        error: e,
      })
    }
    const hostKept = everyReasonSaid
      ? tString('fileExplorer.network.browser.hostKept', { hostName: label })
      : tString('fileExplorer.network.browser.hostStillMounted', { hostName: label })
    addToast(hostKept, { level: 'error' })
    return false
  }

  /**
   * Whether a password may be stored for this SMB host: it's used with an account (the
   * host's own, or a saved share's), or this session already read one (the in-memory
   * credential status). ❌ Never a Keychain read to find out.
   */
  function mayHaveStoredPassword(row: ServerRow): boolean {
    const accounts = [row.saved?.username, ...(row.saved?.places ?? []).map((place) => place.username)]
    if (accounts.some((account) => account)) return true
    return row.host !== null && getCredentialStatus(row.host.name) === 'has_creds'
  }

  /** The host's stored password, all its names. A store that refuses still lets the host go, and says so. */
  async function forgetHostPassword(row: ServerRow): Promise<void> {
    try {
      await forgetSavedSmbHostPassword(row.id)
      if (row.host) setCredentialStatus(row.host.name, 'no_creds')
    } catch (e) {
      log.warn('Forgetting the saved password of {id} broke down: {error}', { id: row.id, error: e })
      addToast(tString('fileExplorer.navigation.forgetSecretRefusedToast', { name: row.name }), { level: 'error' })
    }
  }

  /**
   * A row's right-click (and ⌃⏎) menu, from `row-menu.ts`: a one-place row's is the
   * same list the switcher row's submenu shows, an SMB host's is the host builder
   * (`smbHostRowMenu`), so no two surfaces can drift. Read live, so a transfer starting
   * under the open menu greys its Disconnect, and a listing that lands under it moves
   * its account items.
   */
  function rowMenu(row: ServerRow, opened: RowMenuOpenFacts): ServerRowMenu | null {
    const host = row.host
    if (host) {
      return smbHostRowMenu({ ...serverAccountFacts(host), isSaved: row.saved !== null, hasMounts: opened.hasMounts })
    }
    if (!row.volumeId) return null
    const volume = volumeForRow(row)
    return volumeRowMenu(volume, {
      busy: isVolumeBusy(volume.id),
      ejecting: false,
      isSaved: row.saved !== null,
      directConnection: undefined,
      autoReconnect: placeAutoReconnect(row) ?? undefined,
      shareParentRow: undefined,
      // The Servers list shows no picker letters; the switcher row is where one is set.
      canSetShortcut: false,
      // A color is picked in the volume switcher, and a drive's status is told there.
      color: undefined,
      status: null,
    })
  }

  /**
   * The row's place's own "Reconnect automatically" switch: a one-place server's only
   * place. ❗ Per PLACE, ❌ never the server's.
   */
  function placeAutoReconnect(row: ServerRow): boolean | null {
    const place = row.saved?.places.find((p) => p.volumeId === row.volumeId) ?? null
    return place?.autoReconnect ?? row.saved?.autoReconnect ?? null
  }

  /**
   * A pick from a row's menu. Open takes the row's own Enter path, so it moves THIS
   * pane; an SMB host's actions run here, keyed by the row (it has no volume); an
   * account action runs where every door's does, and one that listed opens the
   * server's share list, the way activating the row does; everything else runs where
   * the switcher's runs.
   */
  async function runRowEntry(row: ServerRow, entry: ServerRowMenuEntry): Promise<void> {
    if (entry.type === 'toggle') {
      await flipToggle[entry.toggle](row)
      return
    }
    if (entry.type === 'fix') {
      await runRowFix({ volume: volumeForRow(row), fix: entry.fix })
      return
    }
    // A share-list row's verbs, and the switcher's colors and index actions: no Servers row offers them.
    if (entry.type === 'share' || entry.type === 'color' || entry.type === 'index') return
    const host = row.host
    if (entry.type === 'account') {
      if (!host) return
      const { listed } = await runServerAccountAction(entry.account, { host, label: row.name })
      if (listed) deps.openRow(row)
      return
    }
    if (entry.action === 'open') {
      deps.openRow(row)
      return
    }
    if (host) {
      await runHostAction(row, host, entry.action)
      return
    }
    await runVolumeRowAction({ volume: volumeForRow(row), action: entry.action })
  }

  /** What flipping each row switch does. A `Record`, so a new `RowToggleKind` won't compile until it's handled. */
  const flipToggle: Record<RowToggleKind, (row: ServerRow) => Promise<void>> = {
    // An SMB share's switch: never on a one-place (SFTP or WebDAV) row.
    'direct-connection': () => Promise.resolve(),
    // An SMB share's: a share list's rows carry it, never a Servers row.
    'share-parent-row': () => Promise.resolve(),
    // The row shows the saved entry's switch; the `volumes-changed` the command emits is what
    // re-reads the saved list, so the next open shows the new state.
    'auto-reconnect': async (row) => {
      if (row.volumeId && row.saved) await setServerAutoReconnect(row.volumeId, !placeAutoReconnect(row))
    },
  }

  /**
   * The row's `VolumeInfo`, for the menu builder.
   *
   * The volume list is the source when it has the row; a saved server that is
   * neither pinned nor connected has no row there, and the stand-in carries the
   * fields the menu actually reads.
   */
  function volumeForRow(row: ServerRow): VolumeInfo {
    const known = deps.getVolumes().find((volume) => volume.id === row.volumeId)
    if (known) return known
    return {
      id: row.volumeId ?? row.id,
      name: row.name,
      path: row.saved?.places.find((place) => place.volumeId === row.volumeId)?.appRoot ?? row.path,
      category: 'network',
      isEjectable: false,
      fsType: row.protocol,
      connectionState: null,
      pinned: row.pinned,
    }
  }

  /**
   * An SMB host row's own actions. ❗ They act on THIS row, the one the menu was raised
   * on (`ServersListRowMenu` holds it by its exact id), ❌ never one found by its host, a
   * name, or an address: two rows can stand on one discovered host, and a lookup by host
   * once saved an "Edit server…" on the second row into the first.
   */
  async function runHostAction(row: ServerRow, host: NetworkHost, action: VolumeContextActionKind): Promise<void> {
    switch (action) {
      case 'forget-server':
        await forget(row)
        return
      case 'edit':
        if (row.saved) await openEditServerSheet(row.saved)
        return
      case 'disconnect':
        await disconnectSmbHost(host, row.name)
        return
      default:
        // The host menu offers nothing else (`smbHostRowMenu`).
        return
    }
  }

  function rowById(id: string): ServerRow | null {
    return deps.getRows().find((row) => row.id === id) ?? null
  }

  return { forget, rowMenu, runRowEntry, rowById }
}

/**
 * Forgets the saved share whose place is `volumeId`, after asking: its row and its pin. ❗ A
 * mounted share stays mounted and no password is touched, which the question says. A share-list
 * row's menu runs it; the row's dot leaves with the
 * `volumes-changed` the command emits.
 */
export async function forgetSavedShare(volumeId: string, name: string): Promise<void> {
  const confirmed = await confirmDialog(
    tString('servers.hub.forgetShareConfirm', { name }),
    tString('servers.hub.forgetShareConfirmTitle'),
    tString('fileExplorer.navigation.forgetConfirmButton'),
  )
  if (!confirmed) return
  try {
    await forgetServer(volumeId)
  } catch {
    addToast(tString('fileExplorer.navigation.forgetServerRefusedToast', { name }), { level: 'error' })
  }
}

/** One toast per share a server's Disconnect left mounted, in the words that share's own Unmount would use. */
function sayWhatStayed(host: string, kept: ServerDisconnect['kept']): void {
  for (const { name, error } of kept) {
    const refusal = new EjectFailure(error)
    raiseEjectRefusal(
      `${host}/${name}`,
      tString('fileExplorer.pane.detachShareFailedToast', { volumeName: name, message: wordEjectRefusal(refusal) }),
      refusal,
    )
  }
}

/**
 * An SMB server's Disconnect, from its Servers row or the palette: it UNMOUNTS the server's
 * shares, ❌ not a session the way a place's does. Zero unmounted is a normal answer, not a
 * fault. The backend never refuses (it answers what it unmounted), so anything thrown is the
 * IPC transport: logged, and worded as a sentence, ❌ never `String(e)`.
 *
 * ❗ A share that stayed mounted says so and why, in the words its own Unmount would use, and
 * then nothing calls the server disconnected.
 */
export async function disconnectSmbHost(host: NetworkHost, label: string): Promise<void> {
  try {
    const { unmounted, kept } = await disconnectNetworkHost(host)
    sayWhatStayed(host.id, kept)
    if (kept.length > 0) return
    if (unmounted.length > 0) {
      addToast(tString('fileExplorer.network.browser.disconnected', { hostName: label }), { level: 'success' })
    } else {
      addToast(tString('fileExplorer.network.browser.noMountedShares', { hostName: label }))
    }
  } catch (e) {
    log.warn('Disconnecting the SMB server {host} broke down: {error}', { host: host.name, error: e })
    addToast(tString('fileExplorer.navigation.disconnectRefusedToast', { name: label }), { level: 'error' })
  }
}
