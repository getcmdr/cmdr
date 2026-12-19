# AI activity window (`lib/activity/`)

The read-only window listing what Ask Cmdr and outside AI clients decided, read, and wrote, newest first (#198).
Backend: `src-tauri/src/agent/activity/CLAUDE.md` (the merged page and `activity-changed`). Route:
`routes/activity/+page.svelte`. Depth: `DETAILS.md`.

## Module map

- `activity-window.ts`: the singleton opener (a sibling of the queue window's), run from the main window.
- `activity-feed.svelte.ts`: one feed per window: pages, filter chips, and the refetch on `activity-changed`.
- `activity-labels.ts`: every word a row says, from typed fields. `ActivityRow.svelte`: one row.
- `activity-test-fixtures.ts`: one entry of each kind, for tests.

## Must-knows

- ❌ **No file content, ever.** An entry carries paths, the tool, and where the text went; a row shows only that.
- ❌ **Never word a row from a string the backend rendered.** Exhaustive switches over the typed enums
  (`activity-labels.ts`), so a new variant is a compile error until it's worded. A read's title reuses the rail's own
  tool line (`TOOL_LABEL_KEYS`), so a read reads the same here as in the chat.
- **A store that won't open is NAMED** above the list (`gapNotice`), never a silently shorter history. A read refused
  outright keeps the last good rows under a retry.
- **Subscribe, don't poll**: the feed subscribes BEFORE its first read, debounces a burst into one re-read, and re-reads
  as many entries as it shows (capped at the backend's 200) so new rows never shove off loaded older ones.
- **Opened from four places, all in the main window**: the rail header, the wake indicator's thinking state, View > AI
  activity, and the `activity.show` command. The rail and the corner import the opener lazily, so their test suites
  don't load the Tauri window API.
- **Restricted settings access** (no `store:default`): times use `formatDateTime`, which falls back to the default date
  format here. Grant nothing more without a reason in `capabilities/activity.json`.
