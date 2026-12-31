/**
 * File-action handlers: the viewer / rename / copy / move / new-folder/file /
 * delete dialog openers, the dialog-less Duplicate, the MCP `dialog.confirm`, and the
 * get-entry-under-cursor-then-act arms (edit / show in Finder / copy filename /
 * get info / tell me about this / the cloud offline pair). The repeated "read the entry under the
 * cursor, act on it if present" shape is the `withEntryUnderCursor` helper, so the
 * cursor read happens once per arm. The copy-path and copy-filename arms sit
 * outside it: they act on the whole SELECTION first (`copySelectionOr`), and
 * copy-path accepts the `..` row (as the pane's own directory).
 */
import {
  copyToClipboard,
  quickLookOpen,
  quickLookClose,
  cloudMakeAvailableOffline,
  cloudRemoveDownload,
  googleDriveLinks,
  openExternalUrl,
} from '#lib/tauri-commands/index.js'
import {
  beginQuickLookOpen,
  forgetQuickLookRequest,
  quickLookState,
  settleQuickLookOutcome,
} from '#lib/file-explorer/quick-look/quick-look-state.svelte.js'
import { showInFileManagerOrExplain } from '#lib/file-explorer/file-manager-reveal.js'
import { addToast } from '#lib/ui/toast/index.js'
import { retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import CopiedPathToastContent from '#lib/file-explorer/CopiedPathToastContent.svelte'
import { getFocusedPanePath, getFocusedPaneVolumeId } from '#lib/file-explorer/pane/focused-pane-reads.js'
import { capabilitiesFor, capabilitiesForPane } from '#lib/file-explorer/pane/volume/volume-capabilities.js'
import type { QuickLookOutcome } from '#lib/ipc/bindings.js'
import { openInEditorOrExplain } from '#lib/file-explorer/pane/opening/editor-open.js'
import { openGetInfoOrExplain } from '#lib/file-explorer/pane/opening/get-info-open.js'
import { openAboutThisFor } from './about-this-opener'
import { resolveTerminalFolder } from '#lib/open-terminal/terminal-target.js'
import { getShowVirtualGitPortal } from '#lib/settings/reactive-settings.svelte.js'
import { openTerminalHereForFolder } from '#lib/open-terminal/open-terminal-here.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { resolveSyncRequest } from '#lib/sync/sync-request.js'
import { answeringDialogOpen } from '#lib/file-explorer/pane/file-operations/operation-start-gate.js'
import { copiedPath, displayPath } from '#lib/utils/display-path.js'
import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { extractFilename } from '#lib/file-explorer/operations/selection-adjustment.js'
import { trackEvent } from '#lib/tauri-commands/index.js'
import { editServerInView } from '#lib/file-explorer/network/servers-list-actions.js'
import { forgetResticPassword } from '#lib/file-explorer/restic/forget-password.js'
import type { CommandArgs } from '#lib/commands/index.js'
import { detached } from './detached'
import { forgetServerInView, openAddServer } from './servers-handlers'
import { confirmDialogForMcp } from '../mcp-dialog-confirm'
import type { CommandHandlerContext, CommandHandlerRecord } from './types'

/**
 * What an arg-less `file.*` dispatch means: a person's F-key, menu, or palette press.
 * Only an ABSENT payload maps here, in these handlers and nowhere below them. A
 * payload always names its own `initiator`, so one that somehow doesn't stays
 * unnamed and fails closed at `confirmation-skip.ts`.
 */
const PRESSED_BY_A_PERSON = { initiator: 'user' } as const

/** `quick_look_used`'s `outcome` for what an open came to. */
function quickLookOutcomeForAnalytics(outcome: QuickLookOutcome): 'opened' | 'tooLarge' | 'notPreviewable' {
  switch (outcome.kind) {
    case 'shown':
      return 'opened'
    case 'tooLarge':
      return 'tooLarge'
    case 'notPreviewable':
    case 'superseded':
      return 'notPreviewable'
  }
}

/** The file entry the focused pane's cursor sits on (path + filename). */
type EntryUnderCursor = { path: string; filename: string; iconId: string; isDirectory: boolean }

/**
 * Reads the entry under the focused pane's cursor ONCE and, when present, runs
 * `fn` with it. The cloud and `file.*`-under-cursor arms all share this shape;
 * the helper keeps the single-read discipline inside the module (no arm re-reads
 * `getFileAndPathUnderCursor()`). Returns `fn`'s result so awaiting arms can
 * propagate completion (and rejections) to the dispatch promise.
 */
async function withEntryUnderCursor(
  { explorerRef }: CommandHandlerContext,
  fn: (entry: EntryUnderCursor) => void | Promise<void>,
): Promise<void> {
  const entryUnderCursor = await explorerRef?.getFileAndPathUnderCursor()
  if (entryUnderCursor) {
    await fn(entryUnderCursor)
  }
}

/**
 * Max width of the copied-path toast. Wider than the 360 default so a typical
 * home-directory path fits on one or two lines; capped by the toast container's
 * own 440. The toast still shrinks to its content, so a short path doesn't get a
 * wide box.
 */
const COPIED_PATH_TOAST_WIDTH_PX = 432

/**
 * Puts `path` on the clipboard as the OS spells it (`copiedPath`: `C:\Users\test_user_1` on
 * Windows) and confirms it with a transient info toast that
 * shows what landed there.
 *
 * The toast joins a one-slot group rather than reusing a fixed toast id: dedup by
 * id replaces content and level in place but NOT props, so a second copy would
 * re-show the first path. Group eviction retires the old toast and pushes a fresh
 * one, which also restarts the auto-dismiss timer.
 */
async function copyPathAndAnnounce(path: string): Promise<void> {
  await copyToClipboard(copiedPath(path))
  addToast(CopiedPathToastContent, {
    level: 'info',
    props: { path: displayPath(path) },
    widthPx: COPIED_PATH_TOAST_WIDTH_PX,
    toastGroup: 'copied-path',
    maxInGroup: 1,
  })
}

/**
 * Line separator between copied paths or names. `\n` on every platform: Finder's
 * "Copy as Pathname" writes it, and every macOS text field takes it.
 */
const CLIPBOARD_LINE_SEPARATOR = '\n'

/**
 * Puts several paths on the clipboard, one per line, and confirms with a count.
 * Same one-slot toast group as the single-path toast, so a quick second copy of
 * either kind replaces the first instead of stacking.
 */
async function copyPathsAndAnnounce(paths: string[]): Promise<void> {
  await copyToClipboard(paths.map(copiedPath).join(CLIPBOARD_LINE_SEPARATOR))
  addToast(
    tString('fileExplorer.clipboard.copiedPaths', { countText: formatNumber(paths.length), count: paths.length }),
    {
      level: 'info',
      toastGroup: 'copied-path',
      maxInGroup: 1,
    },
  )
}

/** A row path's last segment. A trailing `/` (an S3 "folder" key) doesn't count as one. */
function nameOfPath(path: string): string {
  return extractFilename(path.replace(/\/+$/, ''))
}

/**
 * Runs `onSelection` with every selected row's path when the focused pane has a
 * selection, else `onCursor` (today's single-item behavior). A selection the
 * listing moved out from under copies NOTHING and says so: copying the old
 * indices' new occupants would put the wrong files on the clipboard.
 */
async function copySelectionOr(
  { explorerRef }: CommandHandlerContext,
  onSelection: (paths: string[]) => Promise<void>,
  onCursor: () => void | Promise<void>,
): Promise<void> {
  const read = await explorerRef?.readSelectedPathsForCopy()
  if (read?.kind === 'paths') return onSelection(read.paths)
  if (read?.kind === 'changed') {
    addToast(tString('fileExplorer.clipboard.selectionChanged'), { level: 'warn' })
    return
  }
  return onCursor()
}

/** What the Servers volume shows: the Servers row under the cursor, or the host whose share list is up. */
async function serverInView(explorer: NonNullable<CommandHandlerContext['explorerRef']>) {
  const row = await explorer.getFocusedPaneServerRow()
  const path = getFocusedPanePath()
  return { row, shareListPath: capabilitiesForPane(getFocusedPaneVolumeId(), path).kind === 'share-list' ? path : null }
}

/** Whether the focused pane is the Servers list (`network` at `smb://`), by its kind. */
function onServersList(): boolean {
  return capabilitiesForPane(getFocusedPaneVolumeId(), getFocusedPanePath()).kind === 'network'
}

/**
 * `withEntryUnderCursor` for the verbs that act on a FILE (Get info, Tell me about this, Show
 * in Finder): on the Servers list, whose rows are servers, the row says so instead, ❌ never
 * handing a server's place path (`sftp://…`) to a file verb, which could dial it.
 */
async function withFileUnderCursor(
  hctx: CommandHandlerContext,
  fn: (entry: EntryUnderCursor) => void | Promise<void>,
): Promise<void> {
  await withEntryUnderCursor(hctx, async (entry) => {
    if (onServersList()) {
      addToast(tString('fileExplorer.network.servers.notAFile', { name: entry.filename }), {
        level: 'info',
        id: 'servers-not-a-file',
      })
      return
    }
    retireNextStepToast('servers-not-a-file')
    await fn(entry)
  })
}

export const fileHandlers = {
  'file.view': ({ explorerRef }) => {
    detached(explorerRef?.openViewerForCursor())
  },

  'file.openWith': ({ explorerRef }) => {
    detached(explorerRef?.toggleOpenWithMenu())
  },

  'file.viewInApp': ({ explorerRef }) => {
    detached(explorerRef?.viewItemUnderCursorInApp())
  },

  'file.compareByContent': ({ explorerRef }) => {
    detached(explorerRef?.compareByContent())
  },

  'file.multiRename': ({ ctx }) => {
    ctx.dialogs.showMultiRename({ byPerson: ctx.source !== 'mcp' })
  },

  'file.changeAttributes': ({ explorerRef, dispatchArgs }) => {
    // Arg-less from ⌃A, the menus, and the palette; the `initiate_change_attributes` tool names the pane,
    // its prefill, and a round trip to answer once the dialog is up.
    const args = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.changeAttributes']
    detached(explorerRef?.openChangeAttributesDialog(args))
  },

  'file.synchronizeFolders': ({ explorerRef, ctx, dispatchArgs }) => {
    // Arg-less from ⌘S, the menu, and the palette (both panes' folders); the `propose_sync`
    // tool passes its prefill and a round trip to answer once the dialog is up.
    const ask = dispatchArgs as CommandArgs['file.synchronizeFolders'] | undefined
    return answeringDialogOpen(ask?.mcpRequestId, () => {
      if (!explorerRef) return false
      const answer = resolveSyncRequest(
        ask,
        (side) => explorerRef.getPaneLocation(side),
        ({ volumeId, path }) => capabilitiesForPane(volumeId, path).kind,
      )
      if (!answer.ok) {
        if (ask?.mcpRequestId === undefined) {
          addToast(tString('sync.noFolderInPane', { side: answer.side }), { level: 'info' })
        }
        return false
      }
      ctx.dialogs.showSynchronizeFolders(answer.request)
      return true
    })
  },

  'file.rename': ({ explorerRef, dispatchArgs }) => {
    const args = dispatchArgs as CommandArgs['file.rename'] | undefined
    // On the Servers volume, Rename is "Edit server…": the name is what a server has to
    // rename. ❗ Opened, ❌ never awaited: the sheet stays up as long as the user types.
    // ❗ Except MCP `initiate_rename` on a share list, which names a ROW to rename: Edit server
    // would open a sheet the agent never asked for, so the rename refuses it, typed.
    const mcpRenameOnShareList =
      args?.mcpRequestId !== undefined &&
      capabilitiesForPane(getFocusedPaneVolumeId(), getFocusedPanePath()).kind === 'share-list'
    if (explorerRef && getFocusedPaneVolumeId() === 'network' && !mcpRenameOnShareList) {
      detached(serverInView(explorerRef).then(editServerInView))
      return
    }
    // Arg-less from F2 / the palette (seed the current name); the MCP `initiate_rename`
    // tool passes `{ initialName, expectedName }` to seed a proposed name and pin
    // activation to the target row.
    explorerRef?.startRename(args)
  },

  'file.edit': (hctx) => {
    // On the Servers volume, Edit is "Edit server…", the same as Rename there.
    if (hctx.explorerRef && getFocusedPaneVolumeId() === 'network') {
      detached(serverInView(hctx.explorerRef).then(editServerInView))
      return
    }
    return withEntryUnderCursor(hctx, async (entry) => {
      // F4 hands the file to the text editor the user chose (`#lib/text-editor`), or
      // refuses a row with no real file behind it, with a toast (`pane/opening/editor-open.ts`). Nothing
      // downstream of the editor can count an open, so it's counted here, only when
      // an editor was asked. No props: the file's name and extension are exactly
      // what must never cross.
      const outcome = await openInEditorOrExplain(getFocusedPaneVolumeId(), entry.path)
      if (outcome === 'opened') detached(trackEvent('editor_opened', {}))
    })
  },

  'file.copy': ({ explorerRef, dispatchArgs }) => {
    // Arg-less from the F-bar / palette / keyboard (open the dialog with no
    // preset); the MCP `initiate_copy` tool passes `{ pane, onConflict, mcpRequestId, initiator }`
    // to aim it, preset the conflict policy, hear the dialog opened, and tag provenance.
    const copyArgs = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.copy']
    detached(explorerRef?.openCopyDialog(copyArgs))
  },

  'file.duplicate': ({ explorerRef }) => {
    // Arg-less by design: Duplicate has no destination to choose and no conflict
    // policy to pre-answer, so there's nothing an MCP payload could say.
    detached(explorerRef?.duplicateInPlace())
  },

  'file.move': ({ explorerRef, dispatchArgs }) => {
    const moveArgs = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.move']
    detached(explorerRef?.openMoveDialog(moveArgs))
  },

  'file.compress': ({ explorerRef, dispatchArgs }) => {
    const compressArgs = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.compress']
    detached(explorerRef?.openCompressDialog(compressArgs))
  },

  'file.extract': ({ explorerRef }) => {
    detached(explorerRef?.openExtractDialog())
  },

  'file.newFolder': ({ explorerRef, dispatchArgs }) => {
    // Arg-less from F7 / the palette; the MCP `create_folder_in_pane` tool with no name passes `{ pane }`
    // to target a specific pane, plus `{ initiator }` to tag provenance. (With a name it
    // creates directly, never reaching here.)
    const args = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.newFolder']
    // On the Servers list, F7 is "Add server": the new item a list of servers takes. An
    // agent's `create_folder_in_pane` there keeps the folder road and its refusal (it names a folder).
    if (onServersList() && args.mcpRequestId === undefined) {
      detached(openAddServer(explorerRef))
      return
    }
    detached(explorerRef?.openNewFolderDialog(args))
  },

  'file.newFile': ({ explorerRef, dispatchArgs }) => {
    const args = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.newFile']
    detached(explorerRef?.openNewFileDialog(args))
  },

  'file.delete': ({ explorerRef, dispatchArgs }) => {
    // The MCP `initiate_delete` tool may pass `permanent` (from its `mode`); F8 omits it
    // (trash-default). The dialog still clamps to permanent on no-trash volumes.
    const deleteArgs = (dispatchArgs ?? PRESSED_BY_A_PERSON) as CommandArgs['file.delete']
    // On the Servers list, F8 is "Forget": the server under the cursor, after asking. An
    // agent's `initiate_delete` there keeps the delete road and its refusal.
    if (onServersList() && deleteArgs.mcpRequestId === undefined) {
      detached(forgetServerInView(explorerRef))
      return
    }
    detached(
      explorerRef?.openDeleteDialog({
        pane: deleteArgs.pane,
        permanent: deleteArgs.permanent ?? false,
        mcpRequestId: deleteArgs.mcpRequestId,
        initiator: deleteArgs.initiator,
        guard: deleteArgs.guard,
      }),
    )
  },

  'file.deletePermanently': ({ explorerRef }) => {
    // On the Servers list, ⇧F8 is F8's Forget: forgetting a server is already for good.
    if (onServersList()) {
      detached(forgetServerInView(explorerRef))
      return
    }
    detached(explorerRef?.openDeleteDialog({ permanent: true, initiator: 'user' }))
  },

  'dialog.confirm': ({ explorerRef, dispatchArgs }) => {
    // The MCP `dialog_confirm` tool: programmatically confirm what's open.
    const { type, onConflict, startInBackground, name, mcpRequestId } = dispatchArgs as CommandArgs['dialog.confirm']
    detached(
      confirmDialogForMcp({
        explorer: explorerRef,
        type,
        onConflict,
        startInBackground,
        name,
        requestId: mcpRequestId,
      }),
    )
  },

  'file.showInFinder': (hctx) =>
    withFileUnderCursor(hctx, async (entry) => {
      await showInFileManagerOrExplain(entry.path)
    }),

  'file.openTerminalHere': async ({ explorerRef }) => {
    // Not `withEntryUnderCursor`: this acts on a FOLDER, and every cursor state
    // resolves to one (a folder row gives itself; a file, `..`, or an empty pane
    // gives the pane's own). `resolveTerminalFolder` owns those rules.
    const volumeId = getFocusedPaneVolumeId()
    const folder = resolveTerminalFolder({
      panePath: getFocusedPanePath(),
      // The VOLUME's kind, never `capabilitiesForPane`: an archive pane's
      // kind-from-path would hide the drive the archive actually lives on.
      volumeKind: capabilitiesFor(volumeId).kind,
      cursorEntry: (await explorerRef?.getCursorRowForTerminal()) ?? null,
      virtualGitPortalOn: getShowVirtualGitPortal(),
    })
    await openTerminalHereForFolder({ folder, volumeId })
  },

  'file.copyPath': (hctx) =>
    copySelectionOr(
      hctx,
      (paths) => (paths.length === 1 ? copyPathAndAnnounce(paths[0]) : copyPathsAndAnnounce(paths)),
      async () => {
        // Not `withEntryUnderCursor`: on the `..` row this copies the pane's OWN
        // directory, where every other under-cursor arm treats `..` as "no entry".
        const path = await hctx.explorerRef?.getPathToCopyUnderCursor()
        if (path) {
          await copyPathAndAnnounce(path)
        }
      },
    ),

  'file.copyCurrentDirectoryPath': async () => {
    const currentPath = getFocusedPanePath()
    if (currentPath) {
      await copyPathAndAnnounce(currentPath)
    }
  },

  'file.copyFilename': (hctx) =>
    copySelectionOr(
      hctx,
      (paths) => copyToClipboard(paths.map(nameOfPath).join(CLIPBOARD_LINE_SEPARATOR)),
      () => withEntryUnderCursor(hctx, (entry) => copyToClipboard(entry.filename)),
    ),

  'file.quickLook': async ({ explorerRef }) => {
    // Shift+Space toggles. Every close path (✕, Esc, Space, our `quickLookClose`
    // call below) converges on a `quick-look-closed` event that flips `isOpen`
    // back to false in the state singleton, so the next press opens. One press
    // can fire this twice (AppKit's menu accelerator plus the webview keydown);
    // the dispatch core's cross-source dedup drops the second before it gets
    // here (`dispatch-dedup.ts`).
    if (quickLookState.isOpen) {
      quickLookState.isOpen = false
      forgetQuickLookRequest()
      await quickLookClose()
      detached(trackEvent('quick_look_used', { outcome: 'closed' }))
      return
    }
    const entryUnderCursor = await explorerRef?.getFileAndPathUnderCursor()
    if (!entryUnderCursor) {
      detached(trackEvent('quick_look_used', { outcome: 'noTarget' }))
      return
    }
    // A file INSIDE an archive, or on a phone or server, goes to the backend like any
    // other: it copies the file out to a temp under the Quick Look size limit, and
    // answers `tooLarge` past it (`apps/desktop/src-tauri/src/quick_look/platform/macos/preview_target.rs`).
    //
    // A Servers row is a server, ❌ never a file to preview: its path (`smb://<server>`, a
    // place's `sftp://…`) would reach macOS as one. Said, like Get info's.
    if (onServersList()) {
      addToast(tString('fileExplorer.network.servers.notAFile', { name: entryUnderCursor.filename }), {
        level: 'info',
        id: 'servers-not-a-file',
      })
      return
    }
    const volumeId = getFocusedPaneVolumeId()
    // Optimistically open before the IPC, so a second ⇧Space right after reads the right
    // state, and a cursor move during a slow copy-out carries the open to the new row
    // (`quick-look-follow.svelte.ts`), which answers this one `superseded`.
    beginQuickLookOpen(entryUnderCursor.path)
    const outcome = await quickLookOpen(entryUnderCursor.path, volumeId)
    // A refusal opened nothing and no close event follows, so this drops the optimistic flip.
    settleQuickLookOutcome(outcome, entryUnderCursor.path)
    // Every outcome is counted, so a low `opened` number can be told apart from people
    // reaching for it where it can't work (`analytics/DETAILS.md` § Reading a zero).
    detached(trackEvent('quick_look_used', { outcome: quickLookOutcomeForAnalytics(outcome) }))
  },

  'file.contextMenu': async ({ explorerRef }) => {
    // ❌ Not `withEntryUnderCursor`: that helper treats `..` as "no entry", and `..`
    // has a context menu of its own. The pane re-reads its own cursor row anyway,
    // since it needs the pane's DOM for the anchor.
    await explorerRef?.openContextMenuAtCursor()
  },

  'file.getInfo': (hctx) =>
    withFileUnderCursor(hctx, (entry) => openGetInfoOrExplain(getFocusedPaneVolumeId(), entry.path)),

  // The card is about the cursor entry, as Get info is, whatever the selection holds.
  'file.tellMeAbout': (hctx) =>
    withFileUnderCursor(hctx, (entry) => {
      // A page bar's pick is the menu bar's to the analytics vocabulary, as a native bar's click is.
      const { source } = hctx.ctx
      const trigger = source === 'barClick' || source === 'barKeyInTextField' ? 'menu' : source
      openAboutThisFor(hctx.explorerRef, entry, trigger)
    }),

  'cloud.makeOffline': (hctx) =>
    withEntryUnderCursor(hctx, async (entry) => {
      try {
        await cloudMakeAvailableOffline(entry.path)
      } catch (e) {
        addToast(tString('commands.handler.cloudDownloadFailed', { detail: String(e) }), { level: 'error' })
      }
    }),

  'cloud.removeDownload': (hctx) =>
    withEntryUnderCursor(hctx, async (entry) => {
      try {
        await cloudRemoveDownload(entry.path)
      } catch (e) {
        addToast(tString('commands.handler.cloudRemoveDownloadFailed', { detail: String(e) }), { level: 'error' })
      }
    }),

  // The three Drive arms re-resolve the links from the path rather than carrying
  // them over from the context menu, so the command palette reaches them on equal
  // footing. The menu only ever offers them when a link resolves, so the "no link"
  // toast is the palette's case.
  'cloud.openInGoogleDrive': (hctx) =>
    withEntryUnderCursor(hctx, async (entry) => {
      try {
        const links = await googleDriveLinks(entry.path)
        if (!links) {
          addToast(tString('commands.handler.googleDriveLinkMissing'), { level: 'warn' })
          return
        }
        await openExternalUrl(links.viewUrl)
      } catch (e) {
        addToast(tString('commands.handler.googleDriveOpenFailed', { detail: String(e) }), { level: 'error' })
      }
    }),

  'cloud.copyGoogleDriveLink': (hctx) =>
    withEntryUnderCursor(hctx, async (entry) => {
      try {
        const links = await googleDriveLinks(entry.path)
        if (!links) {
          addToast(tString('commands.handler.googleDriveLinkMissing'), { level: 'warn' })
          return
        }
        await copyToClipboard(links.viewUrl)
        addToast(tString('commands.handler.googleDriveLinkCopied'), { level: 'success' })
      } catch (e) {
        addToast(tString('commands.handler.googleDriveCopyFailed', { detail: String(e) }), { level: 'error' })
      }
    }),

  // A folder resolves a view link but no Gemini one, so the same "nothing to act
  // on" toast covers both misses from the palette.
  'cloud.askGemini': (hctx) =>
    withEntryUnderCursor(hctx, async (entry) => {
      try {
        const links = await googleDriveLinks(entry.path)
        if (!links?.geminiUrl) {
          addToast(tString('commands.handler.googleDriveLinkMissing'), { level: 'warn' })
          return
        }
        await openExternalUrl(links.geminiUrl)
      } catch (e) {
        addToast(tString('commands.handler.googleDriveOpenFailed', { detail: String(e) }), { level: 'error' })
      }
    }),

  'restic.forgetPassword': ({ explorerRef }) => {
    if (!explorerRef) return
    detached(forgetResticPassword(explorerRef))
  },
} satisfies Partial<CommandHandlerRecord>
