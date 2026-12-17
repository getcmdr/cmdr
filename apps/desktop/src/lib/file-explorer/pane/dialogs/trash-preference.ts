/**
 * The "Use the trash" setting (`fileOperations.useTrash`): with it off, Delete never
 * moves anything to the trash, so every delete confirmation opens as a permanent one.
 *
 * Applied once, in `dialog-state.svelte.ts`'s `showDeleteConfirmation`, the one door every
 * delete entry point (F8, the F-key bar, the palette, the menus, the About card, the MCP
 * `delete` tool) opens its confirmation through, and BEFORE the "Skip confirmation" check:
 * a permanent delete always asks, so turning the trash off can never make one start unasked.
 *
 * `trashTurnedOff` is set only where the volume HAS a trash: elsewhere the dialog's own
 * no-trash, archive, or online-only banner already says why the delete is permanent, and
 * the dialog's own trash-off line (`TrashTurnedOffNote.svelte`) would only repeat it.
 */

import type { DeleteDialogPropsData } from './dialog-props'

/** The props the delete confirmation opens with, given whether Delete may use the trash. */
export function applyTrashPreference(props: DeleteDialogPropsData, usesTrash: boolean): DeleteDialogPropsData {
  if (usesTrash) return props
  return props.supportsTrash ? { ...props, isPermanent: true, trashTurnedOff: true } : { ...props, isPermanent: true }
}
