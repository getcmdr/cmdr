// File actions: open, reveal, preview, and context menu commands

import { invoke } from '@tauri-apps/api/core'
import { openUrl } from '@tauri-apps/plugin-opener'
import {
  commands,
  type ShareLinkExpiry,
  type VolumeError,
  type GetInfoError,
  type OpenInEditorError,
  type OpenPathError,
  type OpenTerminalError,
  type RevealError,
} from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import type { SameKindTarget } from '#lib/file-explorer/pane/select-same-kind.js'
import { forwardIpc, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { popContextMenu } from './in-page-menus'
import { withoutPicks } from '#lib/utils/display-path.js'

export type {
  DriveItemLinks,
  EditorOpenOutcome,
  EditorOpenReport,
  GetInfoError,
  OpenInEditorError,
  OpenPathError,
  OpenTerminalError,
  OpenTerminalOutcome,
  RevealError,
  TerminalApp,
  TerminalAppList,
  TextEditorApp,
  TextEditorList,
} from '#lib/ipc/bindings.js'

/** A default-app open that didn't happen, still carrying the backend's typed reason. */
export class OpenPathFailure extends TypedFailure<OpenPathError> {
  constructor(failure: OpenPathError) {
    super(failure, `open refused: ${failure.type}`)
    this.name = 'OpenPathFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asOpenPathError(error: unknown): OpenPathError | null {
  return error instanceof OpenPathFailure ? error.failure : null
}

/** Routes through Rust `openPath` so `playwright-e2e` records opens instead of launching apps. */
export const openFile = unwrapVoidIpc(
  () => commands.openPath,
  (err) => {
    throw new OpenPathFailure(err)
  },
)

/**
 * Opens a URL in the system's default browser.
 * @param url - URL to open (like "https://getcmdr.com/renew")
 */
export async function openExternalUrl(url: string): Promise<void> {
  await openUrl(url)
}

/**
 * What the PANE contributes to a file context menu, as opposed to the file that was
 * right-clicked. One object rather than three trailing booleans and a string: they
 * all come from one pane read, and positional flags of the same type are exactly
 * what silently binds to the wrong slot. Every field defaults to the most
 * restrictive answer, so a surface that can't answer says nothing.
 */
export interface PaneContextMenuFacts {
  /**
   * Hides Rename and New folder. `true` for a right-click inside a virtual pane
   * that isn't a real directory (the search-results snapshot pane; see
   * `apps/desktop/src/lib/search/capabilities.ts`).
   */
  restrictDestinationActions?: boolean
  /** Whether this menu is over a search result that can be opened in its containing folder. */
  canShowInFolder?: boolean
  /**
   * The pane's listing id, so a Finder-tag color click can refresh that listing's
   * cache after writing. Omit for a virtual pane with no normal listing; the tag
   * still writes to disk.
   */
  listingId?: string
  /**
   * Whether "Open terminal here" is clickable. It acts on the PANE's folder, not
   * the right-clicked file, so a pane on a phone (or a surface with no folder of
   * its own, like the Search dialog) leaves it out and the item shows greyed.
   */
  canOpenTerminalHere?: boolean
  /**
   * Whether "Share…" appears at all (macOS). It hands the selection to the system
   * share sheet, which takes file URLs, so only a pane whose ROWS are ordinary OS
   * paths offers it. Not the same question as `canOpenTerminalHere`: the
   * search-results snapshot has no folder of its own yet lists real files.
   */
  canShare?: boolean
  /**
   * Whether the seven Finder tag colors appear (macOS). A tag is an xattr written through
   * the row's path, so only rows that are real OS paths can hold one; on a phone, an SFTP or
   * WebDAV server, or inside an archive the click would store nothing. Omitting it hides them.
   */
  canTag?: boolean
  /**
   * Whether "Add to favorites" appears on a folder row. A favorite has to point somewhere
   * that's still there next launch and openable from a cold start, so an archive's insides,
   * a `.git`-portal folder, a phone, and a protocol-only server all say no. Omitting it
   * hides the item: Rust's `add_favorite` would refuse anyway, and it refuses silently.
   */
  canFavorite?: boolean
  /**
   * Whether "Copy share link" appears: the row is a FILE on a volume that can mint a
   * link (`canShareLinks`, S3 today). Omitting it hides the item.
   */
  canShareLink?: boolean
}

/**
 * The TEXT the header line at the top of the menu shows about the right-clicked ROW(S),
 * as opposed to what the pane they sit in contributes ({@link PaneContextMenuFacts}).
 *
 * Every field is rendered on this side because every one of them needs locale-aware
 * number formatting, which `crate::intl` deliberately doesn't have. Build them with
 * `#lib/file-explorer/selection/context-menu-target`, never by hand.
 */
export interface ContextMenuTarget {
  /**
   * How many rows the menu acts on, worded for the active language (`3 items`).
   *
   * The backend re-derives the NUMBER from `paths` and uses that to pick the header's
   * shape; this is only the wording for the several-rows shape, which needs the locale's
   * grouping separator and plural form. Omit it below two rows.
   */
  countText?: string
  /**
   * The size the header shows, formatted HERE and passed as text.
   *
   * Omit it when there's no honest size: a folder, a row whose size isn't known yet, a
   * selection with a folder in it (its recursive size may not be settled). ❌ Never a
   * fabricated zero.
   */
  sizeText?: string
}

/**
 * Where a context menu opens, in VIEWPORT CSS pixels — straight out of
 * `getBoundingClientRect()`, no `devicePixelRatio` arithmetic.
 *
 * Only the keyboard path fills one in. A right-click passes nothing and macOS pops the
 * menu at the pointer, which is why every mouse path is untouched by it.
 *
 * The viewport and the native window share an origin here (the webview fills the whole
 * window, title bar included), so no offset is applied. Measurement and the caveat that
 * would change it: `#lib/file-explorer/pane/DETAILS.md` § Keyboard context menu.
 */
export interface MenuAnchor {
  x: number
  y: number
}

/** Every pane fact the backend expects, with an omitted one read as "no". */
function paneFactsForIpc(pane: PaneContextMenuFacts): Required<PaneContextMenuFacts> {
  return {
    restrictDestinationActions: pane.restrictDestinationActions ?? false,
    canShowInFolder: pane.canShowInFolder ?? false,
    listingId: pane.listingId ?? '',
    canOpenTerminalHere: pane.canOpenTerminalHere ?? false,
    canShare: pane.canShare ?? false,
    canTag: pane.canTag ?? false,
    canFavorite: pane.canFavorite ?? false,
    canShareLink: pane.canShareLink ?? false,
  }
}

/**
 * Shows a file's context menu, native or in-page by the platform (`popContextMenu`).
 * @param path - Absolute path to the right-clicked file (the "primary" file).
 * @param filename - Name of the right-clicked file.
 * @param isDirectory - Whether the entry is a directory.
 * @param paths - All paths the menu's actions should affect. For a right-click on a non-selected
 *                file, pass `[path]`. For a right-click on a file that's part of a multi-selection,
 *                pass the full selection so "Open with" launches all files at once.
 * @param pane - What the surface the click landed in contributes. See {@link PaneContextMenuFacts}.
 * @param target - What the right-clicked rows contribute. See {@link ContextMenuTarget}.
 * @param shortcuts - Every combo bound right now, from `boundShortcuts()` in
 *                    `#lib/shortcuts`. It's what each item's accelerator LABEL is drawn from, so
 *                    the menu tells the truth after a rebind. ❌ Never hand-build it, and ❌ never
 *                    pass display spellings: `boundShortcuts` explains both.
 * @param anchor - Where to open it ({@link MenuAnchor}). Omit for a right-click, so the menu
 *                 opens at the pointer.
 * @param sameKind - What the `Selection >` submenu's "Select all of the same kind" row would
 *                   select from this row, from `sameKindTargetFor(entry)`. ❗ Compute it as you
 *                   call: ❌ never read the menu bar's debounced value, which is a frame behind.
 */
export async function showFileContextMenu(
  path: string,
  filename: string,
  isDirectory: boolean,
  paths: string[],
  pane: PaneContextMenuFacts = {},
  target: ContextMenuTarget = {},
  shortcuts: Record<string, string> = {},
  anchor: MenuAnchor | null = null,
  sameKind: SameKindTarget | null = null,
): Promise<void> {
  const args = {
    path,
    filename,
    isDirectory,
    paths,
    pane: paneFactsForIpc(pane),
    target: {
      countText: target.countText ?? null,
      sizeText: target.sizeText ?? null,
    },
    shortcuts,
    anchor,
    sameKind,
  }
  await popContextMenu({ menu: 'file', ...args }, async () => {
    // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
    await invoke('show_file_context_menu', args)
  })
}

export const googleDriveLinks = unwrapIpc(() => commands.googleDriveLinks)

/**
 * Mints a share link to the file at `path` and puts it on the clipboard, in Rust.
 * ❗ The link never comes back here: its signature is a credential, and keeping
 * it out of IPC keeps it out of every frontend log. The outcome is all there is.
 */
export async function copyShareLink(
  volumeId: string,
  path: string,
  expiresIn: ShareLinkExpiry,
): Promise<{ ok: true } | { ok: false; error: VolumeError }> {
  const res = await commands.copyShareLink(volumeId, path, expiresIn)
  return res.status === 'ok' ? { ok: true } : { ok: false, error: res.error }
}

/** **iCloud Drive only** — routes through macOS ubiquity APIs, rejecting third-party providers. */
export const cloudMakeAvailableOffline = unwrapVoidIpc(() => commands.cloudMakeAvailableOffline)

export const cloudRemoveDownload = unwrapVoidIpc(() => commands.cloudRemoveDownload)

/**
 * Shows the breadcrumb path bar's context menu, native or in-page by the platform (`popContextMenu`).
 *
 * Pass `ejectVolumeId` + `ejectVolumeName` when the breadcrumb represents an
 * ejectable volume — the menu will include an "Eject ({name})" item that emits
 * a `volume-context-action` event on click (subscribe via `onVolumeContextAction`).
 * Pass both or neither; one without the other is treated as no eject target.
 *
 * @param shortcuts - The same live map {@link showFileContextMenu} takes; its "Copy path" item
 *                    reads its accelerator label out of it.
 * @param ejectVolumeId - Volume to eject when the user clicks the eject item.
 * @param ejectVolumeName - Display name for the "Eject ({name})" label.
 * @param offerEjectAll - Adds "Eject all", for a volume whose physical disk has others mounted.
 */
export async function showBreadcrumbContextMenu(
  shortcuts: Record<string, string>,
  ejectVolumeId?: string,
  ejectVolumeName?: string,
  offerEjectAll = false,
): Promise<void> {
  const args = {
    shortcuts,
    ejectVolumeId: ejectVolumeId ?? null,
    ejectVolumeName: ejectVolumeName ?? null,
    offerEjectAll,
  }
  await popContextMenu({ menu: 'breadcrumb', ...args }, async () => {
    // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
    await invoke('show_breadcrumb_context_menu', args)
  })
}

/**
 * Shows the minimal `..` parent-row context menu (just "Add to favorites").
 * The full file context menu doesn't fit `..`, so this is its own one-item menu.
 * @param parentPath - The directory the `..` row points at; favorited on click.
 * @param anchor - Where to open it ({@link MenuAnchor}). Omit for a right-click, so macOS
 *                 uses the pointer. `..` is a cursor row like any other, so `⌃⏎` on it
 *                 has to land on the row rather than wherever the mouse was left.
 */
export async function showParentRowContextMenu(parentPath: string, anchor: MenuAnchor | null = null): Promise<void> {
  await popContextMenu({ menu: 'parentRow', parentPath, anchor }, async () => {
    // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic over <R: Runtime>, not in typed bindings
    await invoke('show_parent_row_context_menu', { parentPath, anchor })
  })
}

/**
 * Show a file in the system file manager: selected in Finder on macOS and in File Explorer on
 * Windows, its parent folder in the default file manager on Linux.
 * @param path - Absolute path to the file.
 * @returns `null` once the file manager was asked, else the typed reason it wasn't or said no,
 *   for `showInFileManagerOrExplain` to word.
 */
export async function showInFinder(path: string): Promise<RevealError | null> {
  const res = await commands.revealInFileManager(path)
  return res.status === 'error' ? res.error : null
}

/**
 * Copy text to clipboard. A path in it lands as a person pastes it: a same-named
 * twin's pick taken out (`withoutPicks`). An S3 path keeps its access key id, ❌ never
 * `displayPath`: a pasted path has to find its account again in Go to path.
 * @param text - Text to copy.
 */
export async function copyToClipboard(text: string): Promise<void> {
  // eslint-disable-next-line cmdr/no-raw-tauri-invoke -- generic <R: Runtime> command, excluded from specta bindings (see the `ipc.rs` manifest)
  await invoke('copy_to_clipboard', { text: withoutPicks(text) })
}

export const quickLookOpen = unwrapIpc(() => commands.quickLookOpen)

export const quickLookSetPath = unwrapVoidIpc(() => commands.quickLookSetPath)

export const quickLookClose = unwrapVoidIpc(() => commands.quickLookClose)

/** A Get Info ask that never reached Finder, still carrying the backend's typed reason. */
export class GetInfoFailure extends TypedFailure<GetInfoError> {
  constructor(failure: GetInfoError) {
    super(failure, `get info refused: ${failure.type}`)
    this.name = 'GetInfoFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asGetInfoError(error: unknown): GetInfoError | null {
  return error instanceof GetInfoFailure ? error.failure : null
}

/** Opens Finder's Get Info window (macOS only). Throws {@link GetInfoFailure} on refusal. */
export const getInfo = unwrapVoidIpc(
  () => commands.getInfo,
  (err) => {
    throw new GetInfoFailure(err)
  },
)

/** An editor launch that never started, still carrying the backend's typed reason. */
export class OpenInEditorFailure extends TypedFailure<OpenInEditorError> {
  constructor(failure: OpenInEditorError) {
    super(failure, `open in editor refused: ${failure.type}`)
    this.name = 'OpenInEditorFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asOpenInEditorError(error: unknown): OpenInEditorError | null {
  return error instanceof OpenInEditorFailure ? error.failure : null
}

/** Linux runs `xdg-open` and ignores the last two arguments. */
export const openInEditor = unwrapIpc(
  () => commands.openInEditor,
  (err) => {
    throw new OpenInEditorFailure(err)
  },
)

export const listTextEditors = forwardIpc(() => commands.listTextEditors)

export const listTerminalApps = forwardIpc(() => commands.listTerminalApps)

/**
 * The name of the app `path` opens in by default, looked up by extension alone.
 * `null` when unclaimed, off macOS, or when it overran.
 */
export async function defaultAppName(path: string): Promise<string | null> {
  try {
    return await commands.defaultAppName(path)
  } catch {
    return null
  }
}

/** A launch that never started, still carrying the backend's typed reason. */
export class OpenTerminalFailure extends TypedFailure<OpenTerminalError> {
  constructor(failure: OpenTerminalError) {
    super(failure, `open terminal here refused: ${failure.type}`)
    this.name = 'OpenTerminalFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asOpenTerminalError(error: unknown): OpenTerminalError | null {
  return error instanceof OpenTerminalFailure ? error.failure : null
}

export const openTerminalHere = unwrapIpc(
  () => commands.openTerminalHere,
  (err) => {
    throw new OpenTerminalFailure(err)
  },
)

export const terminalAppDisplayName = forwardIpc(() => commands.terminalAppDisplayName)
