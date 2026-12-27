/**
 * A pane standing on a saved place, and the dial that brings it to life.
 *
 * ❗ **Opening a place that isn't live brings it to life IN THE PANE, with a
 * cancel** (`#lib/servers/DETAILS.md` § "The four rules", rule 2). MTP already
 * works this way; this is the same shape for a server, so activating a greyed
 * `saved` row in the switcher costs one keystroke and shows what it is doing.
 *
 * A `*.svelte.ts` factory rather than lines in `FilePane.svelte`, which is
 * `file-length`-flagged: the pane keeps a two-line branch and this owns the
 * `$effect`, the attempt id, and the words.
 */

import { untrack } from 'svelte'
import { connectPlace, cancelPlaceConnect, type ConnectFlowResult } from '#lib/servers/connect-flow.js'
import { openSignInForPlace } from '#lib/servers/open-sign-in.js'
import { wordDirectConnectionOff, wordPaneRefusal } from '#lib/servers/connect-refusals.js'
import { isAtOrUnder, parseServerPath } from '#lib/servers/server-path-utils.js'
import { volumeScheme } from '#lib/volume-scheme.js'
import { resolveValidPath } from '../../navigation/path-resolution'
import { allowDirectConnection } from '../../network/allow-direct-connection'
import { getAppLogger } from '#lib/logging/logger.js'
import type { RemoteConnectState } from './remote-connect-state'
import type { VolumeInfo } from '../../types'
import type { VolumeChangePayload } from '../types'
import { isLiveSession } from '../../navigation/connection-state'
import { placeMoveCount } from '../navigate/place-moves.svelte'
import { listedOsVolumeHolding } from '../volume/volume-holding'

const log = getAppLogger('servers')

export interface PlaceConnectDeps {
  /** The pane's volume id. */
  getVolumeId: () => string
  /** The pane's live `VolumeInfo` (or null). Owned by the component. */
  getCurrentVolumeInfo: () => VolumeInfo | null
  /** The root the pane holds for its volume (the `volumePath` it was entered with). */
  getVolumePath: () => string
  /** The folder the pane stands in. */
  getCurrentPath: () => string
  /**
   * The folder the pane was last sent to, committed TOGETHER with `getVolumeId()`. ❗ The
   * follow below reads this, ❌ never `getCurrentPath()`: that one catches up an effect
   * after a volume switch, so for one run it still names the previous volume's folder.
   */
  getEnteredPath: () => string
  /**
   * Enters the volume: the route a switcher pick takes, so the pane's root, its
   * path, its listing, and its disk space all move together. Used once the place
   * is live, and whenever a live share's mount path isn't the root the pane holds.
   */
  enter: (change: VolumeChangePayload) => void
  /**
   * Where a place sits once live, off the saved list. Asked only for an SMB
   * share, whose next mount can land on another path (`/Volumes/testshare-1`) than
   * the one its saved row remembered; a server place's root never moves on a
   * connect.
   */
  landingOf?: (volumeId: string) => Promise<string | null>
  /**
   * What finds the folder an SFTP server picked without naming one opens at, or `null` when
   * somebody named the folder the pane stands in (`../navigate/opening-path.ts`). Called
   * once the server is live: only then is its home folder known.
   */
  openingPath?: () => (() => Promise<string>) | null
  /**
   * Takes the pane to the Servers list with the add sheet over it, filled in from `path` where
   * a place's path names its server: the way on for a place whose server was removed.
   */
  addServer?: (path: string | null) => void
  /** Back to where the pane was before the place, for the view a cancel leaves. */
  goBack?: () => void
  /** Whether there is a back to go to; without one the view offers none. */
  canGoBack?: () => boolean
}

export interface PlaceConnect {
  /** What the pane renders instead of a listing, or `null` for a normal pane. */
  readonly state: RemoteConnectState | null
  /**
   * The person picked `volumeId` (the switcher, a Servers row). ❗ A pick of the place the
   * pane already stands on, not connected, dials it like Try again: it is the
   * pane's own volume, so nothing else moves, and it used to do nothing at all.
   */
  picked: (volumeId: string) => void
  /**
   * Whether the pane must list nothing yet: it stands on a picked SFTP server's root only
   * until the connect says where the server opens. ❗ A `$derived` off the volume and the tab's
   * mark, ❌ never off `state`: the pane's own load can run before this factory's effect.
   */
  readonly holdsListing: boolean
}

export function createPlaceConnect(deps: PlaceConnectDeps): PlaceConnect {
  let state = $state<RemoteConnectState | null>(null)
  /** The attempt a Cancel aims at. Plain, not `$state`: nothing renders it. */
  let attemptId: string | null = null
  /**
   * The landing this factory has already dialed, so a refresh doesn't loop: the
   * volume, and how many times it moved (a move that keeps the id is a new landing).
   */
  let dialed: string | null = null
  /** The dial whose answer the pane is waiting for. A newer dial makes an older one's answer stale. */
  let currentDial: object | null = null
  /** The server whose opening folder is being found, from the dial's start until the pane enters it. */
  let finding = $state<string | null>(null)
  const holdsListing = $derived(
    awaitsOpeningPath() && (deps.getCurrentVolumeInfo()?.connectionState === 'saved' || finding === deps.getVolumeId()),
  )
  /** The mount path last followed, so a volume-list refresh before the pane's root catches up doesn't enter twice. */
  let followed: string | null = null

  $effect(() => {
    const info = deps.getCurrentVolumeInfo()
    const volumeId = deps.getVolumeId()
    const landing = `${volumeId}#${String(placeMoveCount(volumeId))}`
    if (info) followMount(info, volumeId)
    if (info?.connectionState !== 'saved') {
      if (isLiveSession(info?.connectionState) && opensAsPicked(volumeId)) return
      // Live, gone, or a local volume: the pane shows its own listing again.
      finding = null
      state = null
      attemptId = null
      dialed = null
      return
    }
    if (dialed === landing) return
    dialed = landing
    void dial(volumeId, info)
  })

  /**
   * ❗ A live share is followed to wherever its mount IS. Its next mount can land
   * on another `/Volumes` path than the one the pane was entered at, and a pane
   * whose root and volume disagree lists one server under another's path, where
   * a write would reach the wrong one (QA round 4, R3-A). The live row's path is
   * `statfs`'s, so it is the one to trust.
   */
  function followMount(info: VolumeInfo, volumeId: string) {
    if (volumeScheme(volumeId) !== 'smb' || !isLiveSession(info.connectionState)) return
    const root = deps.getVolumePath()
    const entered = deps.getEnteredPath()
    // ❗ Also when the root matches but the folder is outside the mount: a mount that
    // finished after a Cancel left the pane at the stale saved path, listing "Not
    // connected yet" over a share that was live elsewhere (final QA).
    const outside = !isAtOrUnder(entered, info.path)
    if ((info.path !== root || outside) && followed !== `${volumeId}:${info.path}:${entered}`) {
      followed = `${volumeId}:${info.path}:${entered}`
      log.info('The share {volumeId} is mounted at {path}, not {root} (pane sent to {entered}); following it', {
        volumeId,
        path: info.path,
        root,
        entered,
      })
      deps.enter({
        volumeId,
        volumePath: info.path,
        // A folder below another root of this same share (a Windows share's UNC root, a second macOS
        // mount) is the same folder on the row's root, whatever root the pane held.
        targetPath: listedOsVolumeHolding(entered, [info])?.path ?? rebaseOnRoot(entered, root, info.path),
      })
    }
  }

  /** Whether the pane stands on a picked server whose opening folder is still to be found. */
  function awaitsOpeningPath(): boolean {
    return (deps.openingPath?.() ?? null) !== null
  }

  /** Whether a server whose row just went live is entered as a pick, and so not where the pane stands. */
  function opensAsPicked(volumeId: string): boolean {
    // The row went live before the dial's own answer, which says where the pane goes.
    if (untrack(() => finding) === volumeId) return true
    // Something else connected it (Ask Cmdr, the other pane) under this pane's "not connected".
    const stopped = untrack(() => state?.kind)
    if (stopped !== 'refused' && stopped !== 'not_connected') return false
    if (!untrack(awaitsOpeningPath)) return false
    void openPicked(volumeId)
    return true
  }

  /** Enters a server that is live by another route than this pane's dial, where a pick of it opens. */
  async function openPicked(volumeId: string) {
    const thisOpening = {}
    currentDial = thisOpening
    finding = volumeId
    state = { kind: 'connecting', cancel: () => deps.goBack?.() }
    await enterLive(volumeId, thisOpening)
  }

  /** Enters the place that just went live: the folder it was picked or entered for, or what's left of it. */
  async function enterLive(volumeId: string, thisDial: object) {
    // The row flips to `direct` on the next `volumes-changed`; reloading now
    // is what makes the pane feel like it opened rather than waited.
    const landing = await landingOf(volumeId)
    const root = deps.getVolumePath()
    const volumePath = landing ?? root
    const asked = rebaseOnRoot(deps.getCurrentPath(), root, volumePath)
    const openingPath = asked === volumePath ? (deps.openingPath?.() ?? null) : null
    const targetPath = openingPath
      ? await openingPath().catch((e: unknown) => {
          log.warn('Finding the opening folder of {volumeId} broke down: {error}', { volumeId, error: e })
          return volumePath
        })
      : await folderThatExists(volumeId, asked, volumePath)
    // Finding the folder asks the server, and the pane may have left meanwhile.
    if (currentDial !== thisDial || deps.getVolumeId() !== volumeId) return
    // ❗ Decided here, so a root somebody asked for isn't corrected to the home folder.
    const exact = targetPath === volumePath && volumeScheme(volumeId) === 'sftp'
    deps.enter({ volumeId, volumePath, targetPath, ...(exact ? { exact } : {}) })
    // After the enter, which ends the pick: the pane lists where it was sent, never the root first.
    finding = null
    state = null
  }

  /** What a cancelled dial leaves: the place when it came up anyway, else a way to connect again. */
  async function settleCancelled(volumeId: string, thisDial: object, info: VolumeInfo) {
    // ❗ A kernel mount can finish after the Cancel: then the place is live, the
    // `$effect` has already followed it, and there's nothing "not connected" to say.
    // A picked server still has its folder to find.
    if (isLiveSession(deps.getCurrentVolumeInfo()?.connectionState)) {
      if (finding === volumeId) await enterLive(volumeId, thisDial)
      else state = null
      return
    }
    // ❗ Says nothing about WHY (the user pressed the button), but stays on the
    // place: its name, a way to connect again, and the way back.
    finding = null
    state = {
      kind: 'not_connected',
      connect: () => {
        void dial(volumeId, deps.getCurrentVolumeInfo() ?? info)
      },
      goBack: deps.goBack && deps.canGoBack?.() !== false ? deps.goBack : null,
    }
  }

  async function dial(volumeId: string, info: VolumeInfo) {
    const thisDial = {}
    currentDial = thisDial
    finding = untrack(awaitsOpeningPath) ? volumeId : null
    state = {
      kind: 'connecting',
      cancel: () => {
        if (attemptId) void cancelPlaceConnect(attemptId)
      },
    }
    const result = await connectPlace({
      volumeId,
      connectionState: info.connectionState,
      onAttemptStarted: (id) => {
        attemptId = id
      },
      // The sheet, for the moment the backend says a person is what's missing.
      // It owns the rounds from there and stays open across them.
      openSignIn: openSignInForPlace,
    })
    // ❗ The pane left this place while the dial was out, or dialed it again (a server
    // move followed it to the new address, or moved it under the same id, and the
    // backend answers the old dial `cancelled`): the answer is about a landing the
    // pane no longer shows, so it neither words a view nor enters.
    if (currentDial !== thisDial || deps.getVolumeId() !== volumeId) return
    attemptId = null
    switch (result.kind) {
      case 'connected':
      case 'already_live':
        await enterLive(volumeId, thisDial)
        return
      case 'connected_elsewhere': {
        const { volumeId: other, root } = result.place
        state = null
        deps.enter({ volumeId: other, volumePath: root, targetPath: root })
        return
      }
      case 'reconnecting':
        // The backoff loop owns it; its own view takes over once the row moves
        // to `disconnected`. Keep the spinner until it does.
        return
      case 'cancelled':
        await settleCancelled(volumeId, thisDial, info)
        return
      case 'refused':
        finding = null
        state = refusedState(volumeId, info, result)
        return
    }
  }

  /**
   * Where a place that just went live sits: ❗ where it is LIVE first, since a mount
   * that finished after a Cancel never updated the saved row, whose remembered path
   * then read "Not connected yet" on Try again. Only an SMB share moves; `null` keeps
   * the pane's root.
   */
  async function landingOf(volumeId: string): Promise<string | null> {
    if (volumeScheme(volumeId) !== 'smb') return null
    const live = deps.getCurrentVolumeInfo()
    if (live && isLiveSession(live.connectionState)) return live.path
    return (await deps.landingOf?.(volumeId)) ?? null
  }

  /**
   * The deepest folder of `target` that exists inside a place that just went live,
   * else its root. ❗ A restored tab (`initialization.ts`) or a favorite keeps the
   * folder it points at inside an unconnected share or server, and that folder may be
   * gone by the time the session is up. The walk asks the place itself (`volumeId`),
   * which is live by now, and stops at its root.
   */
  async function folderThatExists(volumeId: string, target: string, volumePath: string): Promise<string> {
    if (target === volumePath || !walksOnConnect(volumeId)) return target
    const found = await resolveValidPath(target, { volumeRoot: volumePath, volumeId })
    return found && isAtOrUnder(found, volumePath) ? found : volumePath
  }

  function refusedState(
    volumeId: string,
    info: VolumeInfo,
    { refusal, region, directOff }: Extract<ConnectFlowResult, { kind: 'refused' }>,
  ): RemoteConnectState {
    const parsed = parseServerPath(info.path)
    // An SMB share's path is its mount point, which names no server by design.
    if (!parsed && volumeScheme(volumeId) !== 'smb') {
      log.warn('A place refused a dial but its path names no server: {path}', { path: info.path })
    }
    // ❗ A fresh reading of the volume's STANDING, ❌ never the one captured when the refusal
    // landed. `connectPlace` picks its arm by that standing, and getting it wrong is silent: if a
    // concurrent connect from the Servers list or the switcher registered the volume in between, a
    // stale `saved` would send this down the dial arm and register a SECOND volume under a second id.
    const dialAgain = () => void dial(volumeId, deps.getCurrentVolumeInfo() ?? info)
    if (directOff) {
      return {
        kind: 'refused',
        refusal: wordDirectConnectionOff(directOff),
        switchOnDirect: () => void allowDirectConnection(directOff).then(dialAgain),
      }
    }
    const { addServer } = deps
    const wayOn =
      refusal !== 'server_not_saved'
        ? { retry: dialAgain }
        : addServer && {
            addServer: () => {
              addServer(parsed ? info.path : null)
            },
          }
    return {
      kind: 'refused',
      ...wayOn,
      refusal: wordPaneRefusal(refusal, {
        host: parsed?.host ?? info.name,
        // An NFS place has no account in its path: AUTH_SYS carries a uid, a setting.
        username: (parsed?.protocol === 'nfs' ? undefined : parsed?.username) ?? info.name,
        name: info.name,
        protocol: parsed?.protocol,
        region,
      }),
    }
  }

  function picked(volumeId: string): void {
    if (volumeId !== deps.getVolumeId()) return
    if (state?.kind !== 'not_connected' && state?.kind !== 'refused') return
    const info = deps.getCurrentVolumeInfo()
    if (info) void dial(volumeId, info)
  }

  return {
    get state() {
      return state
    },
    picked,
    get holdsListing() {
      return holdsListing
    },
  }
}

/**
 * Whether a place this factory dials is one whose folders it checks once live: a share
 * or a server. A phone dials through `device-connect.svelte.ts` instead, and the rest
 * never reach a `saved` row.
 */
function walksOnConnect(volumeId: string): boolean {
  const scheme = volumeScheme(volumeId)
  switch (scheme) {
    case 'smb':
    case 'sftp':
    case 'webdav':
    case 's3':
    case 'nfs':
      return true
    case 'root':
    case 'local':
    case 'path':
    case 'mtp':
    case 'adb':
    case 'cloud':
    case 'favorite':
    case 'unknown':
      return false
  }
}

/**
 * `path` moved from under `oldRoot` to under `newRoot`, keeping the folder inside:
 * `/Volumes/testshare/docs` is `/Volumes/testshare-1/docs` once the share mounts there. A
 * path outside `oldRoot` lands at `newRoot`.
 */
export function rebaseOnRoot(path: string, oldRoot: string, newRoot: string): string {
  if (path === oldRoot) return newRoot
  const base = oldRoot.endsWith('/') ? oldRoot : `${oldRoot}/`
  if (!path.startsWith(base)) return newRoot
  return `${newRoot.endsWith('/') ? newRoot : `${newRoot}/`}${path.slice(base.length)}`
}
