/** What one row of the dialog gallery says about its dialog. The rows: `gallery-registry.ts`. */

import type { SoftDialogId } from '#lib/ui/dialog-registry.js'

/** The window a dialog actually lives in when the app opens it for real. */
export type GalleryHostWindow = 'main' | 'settings' | 'viewer'

/** One reviewable variant of a dialog. */
export interface DialogGalleryState {
  /** Stable id, unique within the entry. Rides the trigger event to the main window. */
  id: string
  /** Button label in the Debug list. */
  label: string
  /** Optional caveat shown under the button (a side effect, or what the state can't show). */
  note?: string
}

interface DialogGalleryEntryBase {
  /** The registered soft dialog this row previews. */
  dialogId: SoftDialogId
  /** Row label in the Debug list. */
  label: string
  /**
   * Where the dialog lives in the shipping app. The gallery renders every row over
   * the MAIN window, so a `settings` / `viewer` row is showing you the dialog on a
   * backdrop it never has in production. The row says so; that's the deal.
   */
  hostWindow: GalleryHostWindow
  /** Reviewable variants. Empty for a `not-triggerable` row. */
  states: DialogGalleryState[]
  /** Optional caveat that applies to every state of this dialog. */
  note?: string
  /**
   * How the preview opens, when the harness rendering the component with
   * fixture props (the default) isn't how this dialog works:
   *
   * - `store-seeded`: the gallery patches the real module `$state` store and the
   *   APP's own mount site renders the dialog, because it takes no content props
   *   and would render EMPTY from the harness. The patch is undone when the
   *   dialog closes, so a preview never leaves the app half-seeded.
   * - `app-command`: the gallery dispatches the app's own command, because the
   *   open flag isn't in any store (`onboarding` lives in a local `$state` in
   *   `routes/(main)/+page.svelte`).
   * - `event-seeded`: the gallery arranges the dialog's preconditions and emits
   *   the real backend event it self-mounts off (`drive-index-stale`).
   * - `real-operation`: the gallery starts a real operation in a throwaway
   *   fixture tree, and that operation drives the dialog: it raises the
   *   `operation-conflict` prompt, and `transfer-progress` (which the harness
   *   renders with real start props) shows its own copy. What happens really
   *   happens, inside the fixture tree.
   *
   * The Debug panel discloses this per row, and the harness's mount sweep skips
   * these rows: none of them can open from a fixture alone.
   */
  openedBy?: 'store-seeded' | 'app-command' | 'event-seeded' | 'real-operation'
  /**
   * The dialog does real work on mount (scans, conflict lookups, path
   * resolution), so it runs against a real throwaway directory. The Debug panel
   * creates that directory through a dev-only IPC, ferries its landmarks in the
   * trigger, and the main window navigates the focused pane there. The panel
   * discloses all of that once per row, so the notes don't have to repeat it.
   */
  usesFixtureDir?: boolean
}

export type DialogGalleryEntry = DialogGalleryEntryBase &
  (
    | { status: 'ready'; reason?: never }
    /** `reason` is required, and it's what the Debug row shows instead of buttons. */
    | { status: 'not-triggerable'; reason: string }
  )

/** A modal-looking overlay that is deliberately NOT in `SOFT_DIALOG_REGISTRY`. */
export interface UnregisteredOverlayEntry {
  /** Free-form id: this is not a `SoftDialogId`, and the coverage check ignores it. */
  overlayId: string
  label: string
  hostWindow: GalleryHostWindow
  /** Why it isn't registered, and how to evoke it by hand. */
  reason: string
}
