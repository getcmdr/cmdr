Strict review of `holiday/261-carry-on-engine` (issue #261, first slice; rebase onto `main` first, it sits on what landed as batch 42). The report in its last commit lists where a wrong delete could hide: read those six places first, line by line, 1 and 2 above all.
- ❗ The rule to break: a move never deletes an original whose bytes aren't proven at the destination, also with failures, cancels, a drop, two workers, and a merge at the same moment. And a job with failures never reads as complete, in the event, the history, or an undo.
- With the switch off, nothing changes: compare event payloads, order of calls, and history rows.
- Settled by the lead, build it here: the safety oracle learns the list for good (a listed file: source byte for byte there, its place at the destination unchanged), and the seeds and fuzz programs run with the switch off and on. Commit that by itself: `holiday/881-crash-points` changes the same oracle now.
- Then use it: a long run with the switch on, and scripted failures for the local engines too, since no local program failed in the builder's hunt.
- Not here: bad sectors, unreadable folders, texts, dialog.
- The app crate must compile (type-check is enough). Report at most 40 lines.
