Review the dead-code sweep of `crates/cmdr-index` (issue #2599), branch `holiday/2599-index-sweep`, report in its last commit. Behavior must be the same: read each removal and each merge of two versions into one for a difference between the two (order, locks, waiting, log lines, error text). The pass coordinator that two schedulers share now, and the hash stored in every network index, deserve most of your time.

Then finish its "Needs David" list, which the lead decided. One commit each:
- 1: leave `rename_path` as it is. 5: leave `with_weights`. 8: leave the database setup.
- 2 and 4: remove `purge_volume` and both `shutdown_all`, after checking once more that nothing calls them on any platform and that quitting loses nothing that was accepted.
- 3: remove `PropagateDeltaById` with its tests only if each case they cover has a test on the path the app uses. Name the pairs in your report. Otherwise leave it.
- 6: remove `IncompletePreviousScan` and its message in every language. Edit `bindings.ts` by hand and say so.
- 7: remove the three unread fields if nothing in the docs or an open issue still plans that migration.
If one turns out to change something a person can notice, leave it and say why. Report at most 25 lines.
