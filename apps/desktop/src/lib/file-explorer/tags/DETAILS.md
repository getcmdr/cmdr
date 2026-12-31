# Tag editor and tag filter: details

## Editor keys (the field has focus the whole time)

- ↑ ↓ move the highlighted row (a combobox driving the listbox by `aria-activedescendant`).
- Space (field empty) cycles the row: one item flips on and off; across a selection a mixed tag goes all → none → as it
  was, an all-or-none tag flips. ⌫ (field empty) sets it to none.
- Return: with text, picks the match (`exactRow`, else the highlighted one) onto every item and clears the field; empty,
  applies and closes. ⌘Return creates the typed name; Tab reaches the color swatches (← → choose, Return creates).
- ⌘R opens the rename dialog for the highlighted tag, only with nothing staged (it would drop the staged changes). It
  matches by the key typed (`formatKeyCombo`), like every app shortcut, never by `e.code`: a synthetic E2E press has
  none, and on another layout the physical R key types something else.
- Esc and a click outside close with nothing written (the `Popover` primitive's).

The rows' `aria-checked` is `true`, `mixed`, or `false`, so VoiceOver reads "Project Alpha, mixed". The listbox is
single-select on purpose: `aria-selected` marks the highlighted row only, which a multi-select listbox would read as
"picked".

## Rows

A read that timed out or threw shows no rows: a "still reading" note with Try again, and Return applies nothing.
Suggestions over an unread selection would offer its own tags as absent.

The selection's tags first, in the order it shows them, then the suggestions (`get_tag_suggestions`). A system color the
list already has under one language's name isn't suggested again under another's. Unreadable items are left out of the
all-have rule, as the write leaves them out.

## Rename dialog

Its scopes start at the pane's folder. Opened from search results, that's the folder of the first item: one folder
holding every result can be the whole disk.

The count re-runs on every scope or name change, the previous one cancelled; Return and the default button work only
once a count answered, and the button repeats the count. A count refused (`TagRenameCountRefusal`) says why in the count
line: the scope can't be searched here, Spotlight took too long (its search was stopped), Spotlight couldn't run, or the
disk stopped answering; never "Counting…" forever. The merge warning shows when the new name is a known tag or the count
found it in scope, and names the color the count answered (`mergeColor`: Finder's registry, then what the files carry,
`crates/cmdr-file-tools/DETAILS.md` § "Named tags: the tag editor"); before the count lands, `mergeColorFor` guesses
from the suggestions.

## Decisions for review

- The widest scope is "Everywhere on this disk": Spotlight on the pane's volume. Other local disks would each need their
  own operation (one operation writes through one volume), so they're left out and the dialog says so.
- The MCP `tag_in_pane` tool's `rename` starts the operation without a person's confirmation, like its other actions;
  it's undoable through the history.

## Filter by tag…

The popover over a pane's badge corner, with the editor's field and rows. What filtering does, and why the picks live in
the typed pattern: `../pane/DETAILS.md` § "Filtering by Finder tags".

- **Rows**: Finder's seven colors in Finder's order (`isSystemColorTag`), then the rest from A to Z, each with how many
  items here carry it, whatever the filter hides. A picked tag whose last file lost it stays, with 0, so it can be
  unpicked.
- **Keys**: ↑ ↓ move and wrap; Space with an empty field picks; Return with text picks the match and empties the field,
  with none it closes; Tab reaches "Clear tags", which keeps the name. Esc and a click outside close and keep the picks.
  With no field (tags unread, or none here) the popover itself holds focus, and hands it to the field once that shows.
  With no tags here, the tag editor's key (⌃T) closes it and opens the editor, as its text says: commands wait while a
  popover is up, so it claims the key on the keyboard and the menu road (`#lib/commands/menu-claims.ts`).
- **A pick counts at once**: the rows show what the pattern asks for while the answer is on its way (`isSettled`), so a
  quick second pick adds to the first.
- **Focus goes back to the file list** on close, from the slot (`../pane/dialogs/tag-filter-slot.svelte.ts`): the anchor
  is the badge corner, which takes no focus.
- **It closes with its folder**: `TagFilterHost` closes it once `isOpenOn` says the pane is on another listing (a
  navigation, a tab switch). A refresh and a re-sort keep it.
