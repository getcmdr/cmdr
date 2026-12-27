/**
 * A menu's letters, minus the DOM: which letter each row shows, and the "Set shortcut key…"
 * capture that changes it. The volume switcher and the favorites menu share the location
 * picker's letters; the "Open with" menu (`../pane/opening/open-with-menu.svelte.ts`) has its apps' own.
 *
 * The picker's are ONE letter space (`src-tauri/src/favorites/letters.rs`): a row is keyed by its picker id
 * (`fav-<id>` for a favorite, the volume id otherwise, `network` for Servers), the published map
 * comes from `volume-store` (`getRowShortcuts`), and assigning a taken letter moves it. ❗ One
 * controller per surface, shared by every row on it: the switcher hands its own to its favorites
 * section, so a letter moving between a favorite and a drive shows at once on both rows.
 *
 * Local-first, like the favorites reorder: a save shows its letter at once (taking it off the old
 * owner too) until `volumes-changed` publishes the same, and a refused save drops the override.
 */

import { tick } from 'svelte'
import { setFavoriteShortcut, setVolumeShortcut, stripFavoritePrefix } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { tString } from '#lib/intl/messages.svelte.js'

export interface RowLettersDeps {
  /** The published letters by row id (`volume-store`'s `getRowShortcuts`). */
  getLetters: () => Record<string, string>
  /** The capture `<input>` of the row being edited, focused when the edit starts. */
  getInputRef: () => HTMLInputElement | undefined
  /** Keeps the letter, or clears it with `null`. A rejection puts the old letter back and says so. */
  save: (change: { rowId: string; letter: string | null }) => Promise<void>
}

export interface RowLetters {
  /** The letter `rowId` holds, a pending save applied. What its capture box shows. */
  letterOf: (rowId: string) => string | undefined
  /** The letter for the row's menu `shortcut` slot: `letterOf`, but none while its capture is open. */
  menuShortcutOf: (rowId: string) => string | undefined
  /** The row whose capture is open, if any. */
  get editingRowId(): string | null
  /** True while a capture owns every keystroke, so the menu handles none. */
  isEditing: () => boolean
  startEdit: (rowId: string) => void
  cancelEdit: () => void
  /** The capture's keys: a letter assigns, Delete/Backspace clears, Escape cancels. */
  handleKeyDown: (event: KeyboardEvent, rowId: string) => void
}

/**
 * Saves a location picker row's letter: a favorite's through the favorites store by its bare id,
 * any other row's through the volumes'. What the volume switcher and the favorites menu pass.
 */
export function saveLocationLetter({ rowId, letter }: { rowId: string; letter: string | null }): Promise<void> {
  return rowId.startsWith('fav-')
    ? setFavoriteShortcut(stripFavoritePrefix(rowId), letter)
    : setVolumeShortcut(rowId, letter)
}

export function createRowLetters(deps: RowLettersDeps): RowLetters {
  let editingRowId = $state<string | null>(null)
  let pending = $state<{ rowId: string; letter: string | null } | null>(null)

  // Drop the override once the store publishes what it says.
  $effect(() => {
    if (!pending) return
    if ((deps.getLetters()[pending.rowId] ?? null) === pending.letter) pending = null
  })

  function letterOf(rowId: string): string | undefined {
    if (pending?.rowId === rowId) return pending.letter ?? undefined
    const published = deps.getLetters()[rowId] as string | undefined
    // The pending letter's old owner loses it at once: one owner per letter.
    if (pending?.letter && published === pending.letter) return undefined
    return published
  }

  function menuShortcutOf(rowId: string): string | undefined {
    return editingRowId === rowId ? undefined : letterOf(rowId)
  }

  function startEdit(rowId: string): void {
    editingRowId = rowId
    void tick().then(() => deps.getInputRef()?.focus())
  }

  function cancelEdit(): void {
    editingRowId = null
  }

  function handleKeyDown(event: KeyboardEvent, rowId: string): void {
    // The capture owns its keystrokes: none may reach the menu or the pane behind it.
    event.stopPropagation()
    if (event.metaKey || event.ctrlKey || event.altKey) return
    event.preventDefault()
    if (event.key === 'Escape') {
      cancelEdit()
      return
    }
    const letter = /^[a-z]$/i.test(event.key)
      ? event.key.toUpperCase()
      : event.key === 'Backspace' || event.key === 'Delete'
        ? null
        : undefined
    if (letter === undefined) return
    cancelEdit()
    pending = { rowId, letter }
    void deps.save({ rowId, letter }).catch(() => {
      pending = null
      addToast(tString('fileExplorer.navigation.favoriteShortcutSaveFailed'), { level: 'error' })
    })
  }

  return {
    letterOf,
    menuShortcutOf,
    get editingRowId() {
      return editingRowId
    },
    isEditing: () => editingRowId !== null,
    startEdit,
    cancelEdit,
    handleKeyDown,
  }
}
