/**
 * The open Synchronize folders dialog's own keys (`Main window/Synchronize folders`). Pure data;
 * the dialog's keydown asks `eventMatchesCommand` for each (`lib/sync/sync-keys.ts`). Registered
 * so Settings and the Help window list them. The scope's chain skips `Main window` (as the Search
 * dialog's does): the dialog owns the keyboard while it's up, so ⌘R, ⌘U, and ⌘1–⌘6 mean
 * "refresh", "swap sides", and the show filters there, shadowing the panes' keys on purpose.
 * See `../command-registry.ts` for how the scope arrays are concatenated.
 */
import type { CommandSource } from '../types'
import { cmdOrCtrl, sameOnAll } from '../platform-shortcuts'
import { BLOCKED_BY_DIALOGS } from '../while-dialog-open'

/** Every entry here is the same kind of key: fixed, out of the palette, answered by the dialog. */
function dialogKey(entry: Pick<CommandSource, 'id' | 'nameKey' | 'shortcuts'>): CommandSource {
  return {
    ...entry,
    scope: 'Main window/Synchronize folders',
    showInPalette: false,
    whileDialogOpen: BLOCKED_BY_DIALOGS,
    fixedKey: true,
  }
}

export const synchronizeFoldersCommands: CommandSource[] = [
  // The grid's per-row keys. ⌘→ / ⌘← echo the panes' "copy path to the other side" keys.
  dialogKey({
    id: 'synchronizeFolders.copyToRight',
    nameKey: 'commands.synchronizeFoldersCopyToRight.label',
    shortcuts: cmdOrCtrl('⌘→'),
  }),
  dialogKey({
    id: 'synchronizeFolders.copyToLeft',
    nameKey: 'commands.synchronizeFoldersCopyToLeft.label',
    shortcuts: cmdOrCtrl('⌘←'),
  }),
  dialogKey({
    // F8 as in the panes; ⌘⌫ is the Mac's delete, Delete everyone else's.
    id: 'synchronizeFolders.delete',
    nameKey: 'commands.synchronizeFoldersDelete.label',
    shortcuts: { macos: ['F8', '⌘Backspace'], windows: ['F8', 'Delete'], linux: ['F8', 'Delete'] },
  }),
  dialogKey({
    id: 'synchronizeFolders.skip',
    nameKey: 'commands.synchronizeFoldersSkip.label',
    shortcuts: sameOnAll('Space'),
  }),
  dialogKey({
    id: 'synchronizeFolders.resetAction',
    nameKey: 'commands.synchronizeFoldersResetAction.label',
    shortcuts: sameOnAll('Backspace'),
  }),
  dialogKey({
    // A bare letter, as the queue window's P and C: the grid has no text to type into.
    id: 'synchronizeFolders.reverse',
    nameKey: 'commands.synchronizeFoldersReverse.label',
    shortcuts: sameOnAll('R'),
  }),
  dialogKey({
    // What a click on a row's arrow does: the next action the row can take. C for "change";
    // Space stays Skip.
    id: 'synchronizeFolders.cycleAction',
    nameKey: 'commands.synchronizeFoldersCycleAction.label',
    shortcuts: sameOnAll('C'),
  }),
  dialogKey({
    // F3 views, as in the panes; ⇧ picks the other side.
    id: 'synchronizeFolders.viewLeft',
    nameKey: 'commands.synchronizeFoldersViewLeft.label',
    shortcuts: sameOnAll('F3'),
  }),
  dialogKey({
    id: 'synchronizeFolders.viewRight',
    nameKey: 'commands.synchronizeFoldersViewRight.label',
    shortcuts: sameOnAll('⇧F3'),
  }),
  dialogKey({
    // ⇧F3 is "view the right file" here, so the panes' Compare by content key can't follow; = reads
    // as "compare the two", and the grid has no text to type it into.
    id: 'synchronizeFolders.compareByContent',
    nameKey: 'commands.synchronizeFoldersCompareByContent.label',
    shortcuts: sameOnAll('='),
  }),
  dialogKey({
    id: 'synchronizeFolders.extendUp',
    nameKey: 'commands.synchronizeFoldersExtendUp.label',
    shortcuts: sameOnAll('⇧↑'),
  }),
  dialogKey({
    id: 'synchronizeFolders.extendDown',
    nameKey: 'commands.synchronizeFoldersExtendDown.label',
    shortcuts: sameOnAll('⇧↓'),
  }),
  dialogKey({
    id: 'synchronizeFolders.selectAll',
    nameKey: 'commands.synchronizeFoldersSelectAll.label',
    shortcuts: cmdOrCtrl('⌘A'),
  }),
  // The show filters, in the buttons' order: → = ≠ ←, then both sides and one side.
  dialogKey({
    id: 'synchronizeFolders.showLeftToRight',
    nameKey: 'commands.synchronizeFoldersShowLeftToRight.label',
    shortcuts: cmdOrCtrl('⌘1'),
  }),
  dialogKey({
    id: 'synchronizeFolders.showEqual',
    nameKey: 'commands.synchronizeFoldersShowEqual.label',
    shortcuts: cmdOrCtrl('⌘2'),
  }),
  dialogKey({
    id: 'synchronizeFolders.showDiffers',
    nameKey: 'commands.synchronizeFoldersShowDiffers.label',
    shortcuts: cmdOrCtrl('⌘3'),
  }),
  dialogKey({
    id: 'synchronizeFolders.showRightToLeft',
    nameKey: 'commands.synchronizeFoldersShowRightToLeft.label',
    shortcuts: cmdOrCtrl('⌘4'),
  }),
  dialogKey({
    id: 'synchronizeFolders.showDuplicates',
    nameKey: 'commands.synchronizeFoldersShowDuplicates.label',
    shortcuts: cmdOrCtrl('⌘5'),
  }),
  dialogKey({
    id: 'synchronizeFolders.showSingles',
    nameKey: 'commands.synchronizeFoldersShowSingles.label',
    shortcuts: cmdOrCtrl('⌘6'),
  }),
  // ⌘R refreshes a pane; here both folders. ⌘U swaps the panes; here the two sides.
  dialogKey({
    id: 'synchronizeFolders.refresh',
    nameKey: 'commands.synchronizeFoldersRefresh.label',
    shortcuts: cmdOrCtrl('⌘R'),
  }),
  dialogKey({
    id: 'synchronizeFolders.swapSides',
    nameKey: 'commands.synchronizeFoldersSwapSides.label',
    shortcuts: cmdOrCtrl('⌘U'),
  }),
  // The options. ⌘B for "compare By", free everywhere in the dialog's chain (no app key, no
  // menu bar key). ⌘⇧. is the panes' Show hidden files, the same toggle here. ⌘⇧F for
  // subfolders ("folders"), beside it. ⌘F is Search and ⌘⇧F the main window's quick find
  // (`search.quickFind`), but neither reaches this dialog's chain.
  dialogKey({
    id: 'synchronizeFolders.cycleCompareBy',
    nameKey: 'commands.synchronizeFoldersCycleCompareBy.label',
    shortcuts: cmdOrCtrl('⌘B'),
  }),
  dialogKey({
    id: 'synchronizeFolders.toggleSubfolders',
    nameKey: 'commands.synchronizeFoldersToggleSubfolders.label',
    shortcuts: cmdOrCtrl('⌘⇧F'),
  }),
  dialogKey({
    id: 'synchronizeFolders.toggleHiddenFiles',
    nameKey: 'commands.synchronizeFoldersToggleHiddenFiles.label',
    shortcuts: cmdOrCtrl('⌘⇧.'),
  }),
  // Presets, as the Multi-rename sheet's presets: F2 lists them, ⌘S saves.
  dialogKey({
    id: 'synchronizeFolders.openPresets',
    nameKey: 'commands.synchronizeFoldersOpenPresets.label',
    shortcuts: sameOnAll('F2'),
  }),
  dialogKey({
    id: 'synchronizeFolders.savePreset',
    nameKey: 'commands.synchronizeFoldersSavePreset.label',
    shortcuts: cmdOrCtrl('⌘S'),
  }),
  // The two steps' primary buttons: Synchronize… opens the review, and Return there starts.
  dialogKey({
    id: 'synchronizeFolders.review',
    nameKey: 'commands.synchronizeFoldersReview.label',
    shortcuts: cmdOrCtrl('⌘Enter'),
  }),
  dialogKey({
    id: 'synchronizeFolders.start',
    nameKey: 'commands.synchronizeFoldersStart.label',
    shortcuts: sameOnAll('Enter'),
  }),
]
