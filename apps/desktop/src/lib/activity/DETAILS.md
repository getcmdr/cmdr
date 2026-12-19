# AI activity window: details

Must-knows in `CLAUDE.md`. Decided on #198 (2026-12-19): one surface over the existing stores plus a small table for the
gaps, in its own window like the transfer queue, reachable from the rail, the corner indicator, and a menu item.

## The window

- **Opener** (`activity-window.ts`): the queue's shared opener (`#lib/utility-panel-window`) with its own label, route,
  and sizes: singleton by label `activity`, raised with `raiseChildWindow`, created hidden with `scheduleShowFallback`,
  glass with the queue's `UnderWindowBackground` material, overlay title bar. Wider than tall (880 × 600 at scale 1): a
  row carries a title, who, tags, the time, and full paths or a reason under it.
- **Capability** (`capabilities/activity.json`): the queue's chrome and `core:event:default`, nothing else. Its read is
  a typed app command, which the capability ACL doesn't gate.
- **Settings**: `'/activity': 'restricted'` in `WINDOW_SETTINGS_ACCESS`, so the backend's snapshot seeds language, text
  size, and accent color. The date format isn't in that snapshot, so times use the default format.
- **Frame**: `--color-bg-queue-window`, the queue's utility-window glass (and its Mica override off macOS).
- **E2E**: the label is in `capabilities-e2e/playwright.json` so a future spec can reach the window.

## The feed

`createActivityFeed()` holds the entries, the `next` cursor, `unavailable`, and the two filter sets.

- **First read**: subscribe to `activity-changed`, then read from the newest at `ACTIVITY_PAGE` (50).
- **Older**: `loadOlder()` reads from `next` and appends. A store that drops out mid-scroll joins `unavailable`; one
  that comes back leaves it only on the next fresh read, since the rows above may still lack its entries.
- **A change**: debounced 150 ms, then a fresh read from the newest at `max(50, shown)`, capped at 200
  (`page::MAX_PAGE`). Past 200 loaded rows a change trims the list back to 200, which is the honest cost of not
  re-reading every page.
- **A filter change**: clears and reads one page. Chips toggle kinds (`ActivityKindFilter`) and sources
  (`ActivitySourceFilter`); empty sets mean everything, and the backend shows person and unattributed entries only then.
- **Late answers**: every fresh read bumps a generation; an answer from an older generation is dropped, and so is an
  older-page answer that a fresh read overtook.

## The row

`activityRowView(entry)` is the whole wording decision:

- `fileRead`: the rail's done-line for the tool (`Looked inside files`), its paths, and where the text went
  (`TextReach`).
- `memoryWrite`: the rail's done-line, the note's file name.
- `quietWake`: a fixed title, the model's reason quoted as a note, the folders it looked at.
- `proposal`: `Suggested: <display name>`, a status tag (pending reads as waiting, the one warning-tinted tag), the
  rationale.
- `fileChange`: the Operation log dialog's own summary (`operationSummary`: "Moved 1,200 items", "Copied 30 items, then
  canceled (1,200 planned)"), from the same journal facts the backend forwards (`archiveSubkind`, `itemsDone`), so one
  operation never reads two ways. Tags add only what that leaves out: still running, and an undo.
- `security`: one title per event, with the launch switch, the rejection reason, or the protected-content kind as a
  note.

Each kind's glyph wears its own hue (`--color-activity-*`, `app.css` § AI activity kinds): read blue, note purple, quiet
check teal, suggestion green, file change amber, access rose. Text-strength AA in both modes, and never the only signal:
the glyph shape and the title say the same. Like the Finder tag colors, they aren't themeable; a custom theme keeps the
house hues.

Paths show the first three, then an "and N more" link that opens every recorded path (the backend keeps 50); the count
always comes from the true total. Paths and notes wrap whole, never ellipsize.

## Why the corner's way in is on the thinking state

The wake indicator renders only when there's something to say (`lib/ask-cmdr/DETAILS.md` § The wake indicator), so the
activity glyph rides its `thinking` state, where a wake's reads and decision are about to land. A persistent corner
entry would be the always-present AI control that section rules out.
