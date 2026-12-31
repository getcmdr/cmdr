# Files left behind: details

Must-knows and the map: `CLAUDE.md`. The design is David's, in getcmdr/cmdr#261 (the comment of 2026-12-22).

## The states

- **While it runs**: a line under the bars says how many files stayed so far (`filesLeftBehind` on `write-progress`),
  and the files bar leaves them out. The bytes bar still counts them as passed.
- **It went through**: the summary. Its numbers are the backend's tally, the row's own. The title is the count ("Copied
  696 of 700 files", amber triangle), then size, time, and speed, what was skipped, what stayed and where the rest is,
  the list, and a link that closes the dialog and opens the operation log on the job. No bars.
- **A Retry of it**: the same dialog on the new operation. Its summary speaks of the whole job (`RetryOf`): what still
  didn't go, or that all of it is there now.
- **It had to stop**: `TransferErrorDialog` with a line per outcome (`tallyLines`), whose numbers add up to the job.
  "Already there" is what the job this one took the rest of had brought, apart from what someone skipped. "Not sure" (a
  server was lost mid-file, or while it renamed a whole folder, which has words of its own) and "in both places" (a move
  that copied without removing) have lines of their own. The latter says what "Move the rest" does to them (it compares
  each pair and removes the original if they're the same), but only where that button is there and the backend compares:
  `finishesBothPlaces` in `../transfer/transfer-error-display-meta.ts` mirrors its `landed_whole`. Else it says which
  side to trust. Retry reads "Copy the rest" or "Move the rest", but stays "Retry" for an extract, which starts over in
  a new folder. A job that stopped before it did anything has no numbers and keeps the plain Retry.
- **In the background**: the notice, and the queue row, whose Show opens the summary. After "Copy the rest" the notice
  also says how many were already there, since its title counts only what this run copied.

## Retry

- Offered when the backend's list says one can help (`retryMayHelp`). The button waits until the queue has the job's row
  (it lands a moment after the ending) and hides if the row says `canRetry: false`.
- A started Retry closes the dialog and reopens it on the new operation through the queue's own Show
  (`showStartedRetry`). What to show is kept in this window until then: a Retry of one small file is over before its row
  arrives, and the operation's session replays the ending.
- **Decision/Why not adopt it in place**: the dialog is a view of one operation for its whole life, and its teardown
  releases the first one's tree and foreground slot. Reopening is one event round trip.
- The started Retry takes the names of the two folders along (`AdoptedOperationData.names`): a server's or phone's top
  folder is `/` by path. A job opened from the queue has them from its row (`folderNames`).
- "Copy the rest" after a stop starts the whole job again and leaves alone what the first run brought over, unless it
  changed since: then it follows the job's own policy, and with "Ask" it asks. It never replaces what a move landed.
  `crates/cmdr-operations/DETAILS.md` § "The rest of a stopped job".
- The stop dialog of a job that had got anywhere offers the rest or nothing: while the queue window is starting it, or
  where the row can't start again, there's no Retry. ❌ Not the plain one, which starts the whole from this window.
- **After a missing right it's the rest or nothing** (`isMissingRight`, `hasRest`): a file has to be left, in both
  places included, and the queue's row has to be here and say `canRetry`, since only the backend knows an agent's job or
  a drive that came back as another. The advice ends in "Once you have access, “Move the rest” goes on from here."
  (`besideTheRest`), in the dialog and on the row, ❌ never in "delete the original yourself" beside that button.
- **After a Cancel the button is in the alert that says so** (`../transfer/TransferCanceledAlert.svelte`):
  `../transfer/DETAILS.md` § "The rest of a canceled job".
- A folder that went midway gets words of its own (`folderGoneMidway`): the plain ones say the originals are untouched,
  which a move's numbers contradict. Its dialog offers the rest too, since closing it drops the row.
- A press whose dialog was closed before the start answered runs on in the background: ❌ it closes and opens nothing,
  since another dialog may be up by then.

## The list

- The backend sends the first 500 items and a count per reason over all of them, so a reason can say "2,400 files" and
  end in "and 1,900 more files".
- The labels leave out the folder every file is in. A folder with one file is that file's row. An only file says its
  folder ("february/IMG_1.raw"), a server's or phone's top folder by its name. Past `OPEN_ROWS` rows the folders start
  shut, and so does a long flat reason beside others.
- The operation log's hints name no Retry (`reasonLogHint`): it has none.
- An ARIA tree with one tab stop and `aria-activedescendant`. Return and letters pass through to the dialog.
- ❌ No sizes: the backend's list has none.

## Whose turn it is to speak

The dialog, the notice, and the corner must not say one thing twice. While the dialog is up, the foreground slot keeps
the notice quiet. A summary closed before the job's row lands would leave both slots empty, so the summary notes itself
as read (`noteSummaryRead`).

## Not here

- What a folder sync or an extract chose to leave out isn't listed by name, only counted.
- A partly done extract of a whole archive with an entry nobody can place has no Retry.
