# Files left behind (frontend)

What the app shows when a copy, move, or extract goes on past files it can't take (#261): the summary the progress
dialog turns into, the stop dialog's numbers, Retry, and the words every other surface shares. Backend:
`crates/cmdr-operations/DETAILS.md` § "Carrying on past a file that fails".

## Module map

- `partly-done-wording.ts` (every title, sentence, and reason), `left-files.ts` + `LeftFilesTree.svelte` (the list, by
  reason, then folder), `PartlyDoneSummary.svelte` + `PartlyDoneActions.svelte` + `partly-done-view.svelte.ts` (the
  progress dialog's summary), `StoppedTally.svelte` + `stopped-operation.ts` (the stop dialog's numbers),
  `stayed-retry.svelte.ts` + `started-retries.ts` (Retry, and showing what it started), `kept-operation.ts` (a queue row
  turned back into an ending).
- Users elsewhere: `../queue/settled-row.ts` + `../queue/QueueRowLeftBehind.svelte`,
  `../../status-corner/PartlyDoneToastContent.svelte`, `../../operation-log/LeftBehindInLog.svelte`.

## Must-knows

- **One wording module for all surfaces.** ❌ No count or reason worded in a component.
- **❌ Never red for "partly done"**: amber (`--color-warning-text`). Red is for a job that stopped.
- **Queue rows have numbers, ❌ never the names**: `operations-changed` carries every kept row. Whoever shows the list
  calls `getKeptOperation`.
- **A reason's count is the backend's**, ❌ never the listed items added up: the list stops at 500.
- **The summary stays up whatever "Keep the progress window open" says**, and so does the end of a Retry.
- **Every Retry goes through the kept row** (`retryFailedOperation`), "Copy the rest" included. ❌ Never a fresh start
  from the dialog's own props: that one doesn't know what the first run moved, and could replace the only copy.
- **A press shows "Starting…" and a second one does nothing** (`createStayedRetry`): finding the sources again takes
  time on a slow server.
- **Focus lands on Close, so a stray Return only closes.** R waits `DECISION_KEYS_ARM_MS`.
- **No Undo after a Retry**: the job is two entries in the operation log then.

Why it's shaped this way, and what's left out: `DETAILS.md`. Read it before non-trivial work here.
