/**
 * What a pane does when the user opens an entry: Enter, a double-click, or a
 * choice from the Enter-behavior popup. (Browse inside, ⌘↓, and Open in app
 * (⇧⏎) are the two explicit overrides: `browseInside` / `openInDefaultApp`. View in
 * app, ⌥F3, is `viewInApp`.)
 * One decision chain, in order:
 *
 * 1. `redirectToPath` (a backend-marked virtual entry: git worktree / submodule
 *    working dirs) browses to the target instead of the entry's own path;
 * 2. the archive / bundle Enter policy (`browse` / `open` / `ask`), skipped once
 *    the PANE itself is inside an archive;
 * 3. a directory or archive file browses in place;
 * 4. a file inside an archive goes to the viewer (its inner path doesn't exist
 *    on disk, so the OS open would be a silent no-op), unless its app can get a working copy
 *    whose saves go back into the zip (`workingCopyVolumeOf`): that one goes on to step 7;
 * 5. a later part of a multi-volume RAR (`movie.part2.rar`, `backup.r00`) whose
 *    first part this folder holds opens as that first part would, through step 2;
 * 6. an `.exe` is probed once for a self-extracting RAR (`probeSfxArchive`: at most 1 MiB, remembered
 *    by the backend); a hit browses it like any RAR, a miss goes on to step 7 as it always did;
 * 7. anything else goes to its default app, with a short "Opening…" toast, or a
 *    toast saying why it didn't (`default-app-open.ts`: a row with no file another
 *    app can open, or macOS saying no).
 *
 * On a search-results pane every arm that would browse or launch instead LEAVES
 * the snapshot volume first: `resolveLocationOrToast` resolves the row's real
 * volume, and the parent's `navigate()` switches to it. Skipping that leaves the
 * pane on `search-results://` with a real path, which renders as "Search results
 * no longer available".
 */

import type { FileEntry } from '../../types'
import type { Location } from '#lib/tauri-commands/index.js'
import { getSetting } from '#lib/settings/index.js'
import { basenameOf, type CanonicalPath } from '#lib/path/canonical.js'
import {
  isArchiveContinuationName,
  isUserAddedArchiveName,
  mayHoldSfxArchive,
  pathCrossesArchiveBoundary,
  pathInsideArchive,
} from '../volume/archive-paths'
import { workingCopyVolumeOf } from '../volume/row-capabilities'
import { rememberArchiveWritability } from '../volume/confirmed-writable-archives.svelte'
import { rememberSfxArchive } from '../volume/confirmed-sfx-archives.svelte'
import { resolveEnterPolicy, enterBehaviorFromSettings, type EnterBehaviorByFormat } from './archive-enter-policy'
import { openFileViewer } from '#lib/file-viewer/open-viewer.js'
import { resolveLocationOrToast } from '../../navigation/navigate-and-select'
import type { LoadDirectoryArgs } from '../types'
import { openWithDefaultAppOrExplain } from './default-app-open'
import { announceOpeningUnnamed, OPENING_TOAST_ID } from './opening-toast'
import { viewInAppOrOpen } from './view-in-app'
import { dismissToast } from '#lib/ui/toast/index.js'
import type { ArchiveWritability, SfxProbeAnswer } from '#lib/ipc/bindings.js'

/**
 * What opening an entry does: the decision chain above, with no side effects. `launch` and `choose`
 * can run something outside Cmdr, so they're what `open_under_cursor` asks a person about.
 */
export type ActivationKind = 'browse' | 'viewer' | 'launch' | 'choose'

export function resolveActivation(
  entry: FileEntry,
  context: { panePath: string; volumeId: string; isSearchResultsView: boolean; behavior: EnterBehaviorByFormat },
): ActivationKind {
  if (entry.redirectToPath) return 'browse'
  // Gate on the PANE's path, not the entry's, and with the WIDE check: a pane sitting AT
  // `/a/foo.zip` is already showing the archive's contents, so the policy has had its say and the
  // entries below are inner items. Gating on the entry instead would skip the very archive we want
  // the popup for.
  if (!pathCrossesArchiveBoundary(context.panePath)) {
    const action = resolveEnterPolicy(entry, context.behavior)
    if (action) {
      // From search results, opening any real entry must switch to its real volume first (no popup
      // on the snapshot pane).
      if (context.isSearchResultsView) return 'browse'
      if (action === 'ask') return 'choose'
      if (action === 'open') return 'launch'
      // `browse` falls through: a document package set to Browse is still a plain file here.
    }
  }
  // An archive file (`.zip`) browses like a folder, same-volume in place. `isDirectory` stays false
  // on an archive, so it's an explicit second arm.
  if (entry.isDirectory || entry.isArchive) return 'browse'
  // The NARROW check: only a path with a real inner part is unopenable. The inner path doesn't exist
  // on disk, so the OS open would be a silent no-op: the viewer (bounded temp-extract, same as F3)
  // shows the ones no app's saves could go back into.
  if (pathInsideArchive(entry.path) && workingCopyVolumeOf(context.volumeId, entry.path) === null) return 'viewer'
  return 'launch'
}

/** What `open_under_cursor`'s plan reads (`crates/cmdr-tools/src/ask_plans.rs`). */
export interface CursorItemDescription {
  activation: ActivationKind
  path: string
  name: string
  isDirectory: boolean
}

/**
 * What a tool's open must still be true of when it happens: the path a person agreed to, or, when
 * nobody was asked, that it launches nothing (and, for an agent working under a grant, that it's the one
 * entry the grant was checked for: `onlyPath`). Checked here because this is the last moment the
 * cursor can't move.
 */
export type ToolOpenGate = { expectedPath: string } | { mayLaunch: false; onlyPath?: string }

export type ToolOpenAnswer = 'opened' | 'changedWhileAsking'

export interface EntryActivationDeps {
  getCurrentPath: () => string
  setCurrentPath: (path: string) => void
  /** `currentPath` with `~` expanded, for the folder-we-came-from lookup. */
  getCanonicalPath: () => CanonicalPath | null
  /** The pane's DRIVE volume id (an archive pane keeps its parent drive's id). */
  getVolumeId: () => string
  getListingId: () => string
  getIsSearchResultsView: () => boolean
  loadDirectory: (args: LoadDirectoryArgs) => Promise<void> | void
  /** Show the Browse | Open | Configure popup for an entry set to Ask. */
  openEnterMenu: (entry: FileEntry) => void
  /** Bubble a resolved location so the parent's `navigate()` switches volumes. */
  onGoToLocation: (location: Location) => void
  /**
   * The row of the multi-volume RAR set's first part, when the pane's listing holds it
   * (`getArchiveSetFirstPart`: the backend owns the naming rule and the lookup).
   */
  findArchiveSetFirstPart: (name: string) => Promise<FileEntry | null>
  /**
   * Whether the `.exe` at `path` holds a self-extracting RAR (`probeSfxArchive`). Called with the
   * pane's drive volume id; a failure reads as "no", so the file launches as ever.
   */
  probeSfxArchive: (args: { path: string; probeId: string }) => Promise<SfxProbeAnswer>
  /** Stops the probe `probeId` names (Esc). */
  cancelSfxProbe: (probeId: string) => void
  /**
   * How writes go into the archive at `path` (`archiveWritability`), which also says whether it IS
   * one: what Enter asks before it browses a file whose extension the person added, since only the
   * backend's read of its bytes can say. Called with the pane's drive volume id.
   */
  archiveWritability: (args: { path: string }) => Promise<ArchiveWritability>
  /**
   * Whether the link at `path` points at a folder, FOLLOWING it (`linkTargetIsDir`; `statPathsKinds`
   * would report the link itself). The look a listing leaves open for a link it didn't follow, so
   * Enter can still step into a link to a folder. A person chose to open it, so a macOS prompt for
   * a protected target is expected here; the backend bounds it for dead mounts.
   */
  linkTargetIsDir: (path: string) => Promise<boolean>
}

/**
 * How long an `.exe` probe runs before Enter shows the "Opening…" toast, the feedback every slow
 * open gets. A local probe answers well inside it, so a fast one flashes nothing.
 */
export const PROBE_STALL_TOAST_MS = 300

/**
 * How long Enter waits to hear whether a file with an added extension is an archive before it
 * browses it anyway. A listing says after eight seconds that it's still waiting, and can be left;
 * this question can't, so a server that stopped answering would hold Enter with nothing on screen.
 * As long as a drive gets for the same question on the backend (`ROUTING_DISK_DEADLINE`).
 */
export const ADDED_ARCHIVE_ANSWER_MS = 2_000

export interface EntryActivation {
  /** Open an entry: the full decision chain above. */
  handleNavigate: (entry: FileEntry) => Promise<void>
  /** Step into a folder / archive / bundle. Also the popup's Browse choice. */
  browseIntoEntry: (entry: FileEntry) => Promise<void>
  /** Hand an entry to its default app, or say why not. Also the popup's Open choice and the context menu's Open. */
  openEntryExternally: (entry: FileEntry) => Promise<void>
  /**
   * Browse inside (⌘↓ / ⌃PgDown): step into anything browsable (a folder, an archive, a document
   * package, a bundle, a redirect), whatever its Enter setting says; anything else opens as Enter
   * would, so the key still opens a plain file for someone used to Finder's ⌘↓. `openPlainFile`
   * stands in for that Enter: the key passes the pane's, which knows of a selection.
   */
  browseInside: (entry: FileEntry, openPlainFile?: (entry: FileEntry) => Promise<void>) => Promise<void>
  /** Open in app (⇧⏎): launch the entry whatever its Enter setting says. Not the `..` row. */
  openInDefaultApp: (entry: FileEntry) => Promise<void>
  /** View in app (⌥F3): the View app a Cmdr rule names, else Open in app. Not the `..` row. */
  viewInApp: (entry: FileEntry) => Promise<void>
  /** Whether an `.exe` probe is running, so Esc has something to stop (the pane reads it as loading). */
  isProbing: () => boolean
  /** Esc: stops the running `.exe` probe, so nothing launches. `false` when none runs. */
  cancelProbe: () => boolean
  /** What Enter does on an entry, as far as its listing says. */
  activationOf: (entry: FileEntry) => ActivationKind
  /**
   * Whether Enter hands the entry to an app, the looks only a press may take included: a link the
   * listing left unfollowed may lead to a folder, and a later RAR part opens its set. For Enter on
   * a selection (`selection-open.ts`). An `.exe` counts as launching without its probe, since a
   * selection never starts one.
   */
  goesToAnApp: (entry: FileEntry) => Promise<boolean>
  /** What opening an entry would do, for a tool's question. */
  describe: (entry: FileEntry) => CursorItemDescription
  /** Open an entry for a tool, unless the gate says it isn't what was agreed to. */
  openForTool: (entry: FileEntry, gate: ToolOpenGate) => Promise<ToolOpenAnswer>
}

export function createEntryActivation(deps: EntryActivationDeps): EntryActivation {
  /**
   * Step into a folder / archive / bundle: commit the path and load its listing.
   * When going up (`..`), remember the folder we came from so it lands selected.
   */
  async function browseIntoEntry(entry: FileEntry): Promise<void> {
    const isGoingUp = entry.name === '..'
    const canonical = deps.getCanonicalPath()
    // The `..` row carries the PARENT of the current path, which `FilePane` can
    // only work out once the pane's path canonicalizes. Until it does the row
    // falls back to the empty path, and the empty path is how the backend spells
    // "this volume's root" — so navigating it would silently leap the whole way
    // up instead of one level. Going nowhere is the honest answer, and it matches
    // what Backspace does in the same state (`listing-loader.ts`).
    if (isGoingUp && !entry.path) return
    const currentFolderName = isGoingUp && canonical ? basenameOf(canonical) : undefined
    deps.setCurrentPath(entry.path)
    // Note: onPathChange is called in the listing-complete handler after a successful load.
    await deps.loadDirectory({ path: entry.path, selectName: currentFolderName })
  }

  /**
   * Hand an entry to its default app via LaunchServices: a `.zip` opens in the OS
   * archive tool, a `.app`/`.bundle` launches, any other file opens normally. A row
   * no other app can open, or a launch macOS refuses, gets a toast saying so.
   */
  async function openEntryExternally(entry: FileEntry): Promise<void> {
    await openWithDefaultAppOrExplain(deps.getVolumeId(), entry)
  }

  /**
   * Leave the search-results pane for a real entry: resolve `realPath` to a
   * `Location` (volume id + path), then bubble it via `onGoToLocation` so
   * `navigate()` switches to the real volume before loading the path. An
   * unresolvable path (its drive is gone) shows the shared friendly toast rather
   * than navigating to the wrong volume.
   */
  async function goToRealEntry(realPath: string): Promise<void> {
    const location = await resolveLocationOrToast(realPath)
    if (!location) return
    deps.onGoToLocation(location)
  }

  function activationOf(entry: FileEntry): ActivationKind {
    return resolveActivation(entry, {
      panePath: deps.getCurrentPath(),
      volumeId: deps.getVolumeId(),
      isSearchResultsView: deps.getIsSearchResultsView(),
      behavior: enterBehaviorFromSettings(getSetting),
    })
  }

  /**
   * The first part of the RAR set `entry` is a later part of, when the pane's folder holds it. Not
   * on a search-results pane: its rows come from many folders, so a name match there could be
   * another folder's set. A lookup that throws (the listing went away) reads as "not there".
   */
  async function archiveSetFirstPartOf(entry: FileEntry): Promise<FileEntry | null> {
    if (deps.getIsSearchResultsView() || entry.isDirectory || !isArchiveContinuationName(entry.name)) return null
    try {
      return await deps.findArchiveSetFirstPart(entry.name)
    } catch {
      return null
    }
  }

  let probeCounter = 0
  /** The probe Enter is waiting on, and whether Esc stopped it. */
  let probe: { id: string; cancelled: boolean } | null = null

  function isProbing(): boolean {
    return probe !== null
  }

  function cancelProbe(): boolean {
    if (!probe) return false
    probe.cancelled = true
    deps.cancelSfxProbe(probe.id)
    return true
  }

  /**
   * What an `.exe` Enter turns into: `browsed` when the backend confirms a self-extracting RAR,
   * `cancelled` when Esc stopped the look (nothing launches), else `program`, which the caller
   * launches as it always did. The row's `isArchive` stays false for every `.exe`, so this is where
   * one `.exe` costs a read: bounded (1 MiB, once, a 2 s deadline on the backend), with the usual
   * "Opening…" toast once it stalls. Anything but a clear answer (a failed probe, a search-results
   * pane, a folder) is `program`.
   */
  async function browseIfSfxArchive(entry: FileEntry): Promise<'browsed' | 'cancelled' | 'program'> {
    if (entry.isDirectory || deps.getIsSearchResultsView() || !mayHoldSfxArchive(entry.name)) return 'program'
    // Inside a zip it's a file to copy out, and no probe reads through one.
    if (pathInsideArchive(entry.path)) return 'program'
    const running = { id: `sfx-probe-${String(++probeCounter)}`, cancelled: false }
    probe = running
    const stalled = setTimeout(() => {
      announceOpeningUnnamed(entry)
    }, PROBE_STALL_TOAST_MS)
    let answer: SfxProbeAnswer
    try {
      answer = await deps.probeSfxArchive({ path: entry.path, probeId: running.id })
    } catch {
      answer = 'program'
    } finally {
      clearTimeout(stalled)
      if (probe === running) probe = null
    }
    // Esc wins even when the backend answered at the same moment: the person said not to open it.
    if (running.cancelled || answer === 'cancelled') {
      dismissToast(OPENING_TOAST_ID)
      return 'cancelled'
    }
    if (answer !== 'archive') return 'program'
    dismissToast(OPENING_TOAST_ID)
    rememberSfxArchive(entry.path)
    await browseIntoEntry(entry)
    return 'browsed'
  }

  /** Whether `entry` is a link whose target is a folder, which the listing didn't say. */
  async function linkPointsAtFolder(entry: FileEntry): Promise<boolean> {
    if (!entry.isSymlink || entry.isDirectory || pathInsideArchive(entry.path)) return false
    try {
      return await deps.linkTargetIsDir(entry.path)
    } catch {
      return false
    }
  }

  async function goesToAnApp(entry: FileEntry): Promise<boolean> {
    if (activationOf(entry) !== 'launch' || (await linkPointsAtFolder(entry))) return false
    return (await archiveSetFirstPartOf(entry)) === null
  }

  async function handleNavigate(entry: FileEntry): Promise<void> {
    switch (activationOf(entry)) {
      case 'choose':
        deps.openEnterMenu(entry)
        return
      case 'launch': {
        // A link the listing left unfollowed (a target it wasn't allowed to touch while the Full Disk
        // Access question was open) may point at a folder: look now, since a person asked, and step
        // in like any link to a folder. Anything else goes on to launch, as it always did.
        if (await linkPointsAtFolder(entry)) {
          await browse(entry)
          return
        }
        // A dimmed later part opens its set from the first part, under the first part's own Enter
        // policy. The first part is no continuation, so this recurses at most once.
        const firstPart = await archiveSetFirstPartOf(entry)
        if (firstPart) {
          await handleNavigate(firstPart)
          return
        }
        if ((await browseIfSfxArchive(entry)) !== 'program') return
        await openEntryExternally(entry)
        return
      }
      case 'viewer':
        // Pass the pane's DRIVE volume id (an archive pane keeps its parent
        // drive's id) so a remote-hosted zip previews through that volume.
        // Search results come from many folders, so there's none to step through there.
        void openFileViewer(
          entry.path,
          deps.getVolumeId(),
          deps.getIsSearchResultsView() ? {} : { stepOrigin: { listingId: deps.getListingId(), name: entry.name } },
        )
        return
      case 'browse':
        await browse(entry)
    }
  }

  /** The browse arm: leave a search-results pane, follow a redirect, or step in place. */
  async function browse(entry: FileEntry): Promise<void> {
    if (deps.getIsSearchResultsView()) {
      await goToRealEntry(entry.redirectToPath ?? entry.path)
    } else if (entry.redirectToPath) {
      deps.setCurrentPath(entry.redirectToPath)
      await deps.loadDirectory({ path: entry.redirectToPath })
    } else {
      const askedFrom = deps.getCurrentPath()
      const answer = await addedArchiveAnswer(entry)
      // The person moved on while the answer was on its way: nothing pulls the pane back.
      if (deps.getCurrentPath() !== askedFrom) return
      // Its bytes are no archive (or couldn't be read: a cloud-only file, a read that failed),
      // so it's the plain file its name hid: it opens like one, ❌ never a broken listing.
      if (answer === 'notAnArchive') await openEntryExternally(entry)
      else await browseIntoEntry(entry)
    }
  }

  /**
   * For a FILE whose extension the person added (Settings › Opening files), the backend's word on
   * whether its bytes are an archive, remembered for the pane's write gate; `null` for every other
   * entry (a folder named like one asks nothing) and when the ask fails, which browses as before.
   * `undecided` after {@link ADDED_ARCHIVE_ANSWER_MS}: the listing asks the same question under its
   * own watch. The question goes on, and its answer is remembered whenever it comes.
   */
  async function addedArchiveAnswer(entry: FileEntry): Promise<ArchiveWritability | null> {
    if (entry.isDirectory || entry.isArchive !== true || !isUserAddedArchiveName(entry.name)) return null
    const volumeId = deps.getVolumeId()
    const asked = deps.archiveWritability({ path: entry.path }).then((answer) => {
      rememberArchiveWritability(volumeId, entry.path, answer)
      return answer
    })
    let timer: ReturnType<typeof setTimeout> | undefined
    const outOfTime = new Promise<ArchiveWritability>((resolve) => {
      timer = setTimeout(() => {
        resolve('undecided')
      }, ADDED_ARCHIVE_ANSWER_MS)
    })
    try {
      return await Promise.race([asked, outOfTime])
    } catch {
      return null
    } finally {
      clearTimeout(timer)
    }
  }

  async function browseInside(entry: FileEntry, openPlainFile = handleNavigate): Promise<void> {
    if (canBrowseInside(entry)) {
      await browse(entry)
      return
    }
    // A later RAR part steps into its set's first part, like Enter opens the set from there.
    const firstPart = await archiveSetFirstPartOf(entry)
    if (firstPart) {
      await browseInside(firstPart, openPlainFile)
      return
    }
    await openPlainFile(entry)
  }

  async function openInDefaultApp(entry: FileEntry): Promise<void> {
    if (entry.name === '..') return
    await openEntryExternally(entry)
  }

  async function viewInApp(entry: FileEntry): Promise<void> {
    if (entry.name === '..') return
    // A search result is in no listing: the pane keeps the id of the folder it showed before.
    const listingId = deps.getIsSearchResultsView() ? null : deps.getListingId()
    await viewInAppOrOpen({ volumeId: deps.getVolumeId(), listingId }, entry)
  }

  function describe(entry: FileEntry): CursorItemDescription {
    return { activation: activationOf(entry), path: entry.path, name: entry.name, isDirectory: entry.isDirectory }
  }

  /** `handleNavigate` for a tool, checked against the gate at the moment it opens. */
  async function openForTool(entry: FileEntry, gate: ToolOpenGate): Promise<ToolOpenAnswer> {
    if ('onlyPath' in gate && entry.path !== gate.onlyPath) return 'changedWhileAsking'
    const activation = activationOf(entry)
    const launches = activation === 'launch' || activation === 'choose'
    // An unfollowed link to a folder browses, as it does for Enter, so a tool's open can't drift from it.
    if (activation === 'launch' && (await linkPointsAtFolder(entry))) {
      if ('expectedPath' in gate && entry.path !== gate.expectedPath) return 'changedWhileAsking'
      await browse(entry)
      return 'opened'
    }
    if ('expectedPath' in gate) {
      if (entry.path !== gate.expectedPath) return 'changedWhileAsking'
      if (launches) {
        // The person already said to open it. The Browse | Open popup would ask again, a stray
        // Enter away from its first row.
        await openEntryExternally(entry)
        return 'opened'
      }
    } else if (launches) {
      return 'changedWhileAsking'
    }
    await handleNavigate(entry)
    return 'opened'
  }

  return {
    handleNavigate,
    browseIntoEntry,
    openEntryExternally,
    browseInside,
    openInDefaultApp,
    viewInApp,
    isProbing,
    cancelProbe,
    activationOf,
    goesToAnApp,
    describe,
    openForTool,
  }
}

/**
 * Whether Browse inside steps into `entry` rather than opening it: a folder (bundles included), an
 * archive or document package the backend flags, or a redirect entry. The same facts the browse arm
 * of `resolveActivation` reads, minus the Enter setting.
 */
export function canBrowseInside(entry: FileEntry): boolean {
  return Boolean(entry.redirectToPath) || entry.isDirectory || entry.isArchive === true
}
