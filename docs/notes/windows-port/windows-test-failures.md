# Windows test failures, by cause

Every failure of one whole-workspace run on the Windows builder, sorted into causes: which ones the app path effort's
per-crate conversions (#1225, `docs/specs/app-path-plan.md` milestones 5–10) take with them, which ones are a test's own
Windows problem, and which are product bugs. It picks up where `app-path-baseline.md` stopped: that list left 407
failures "cause unread" (their output names no cause), and this note reads them.

A dated record: the app path effort has since shipped and its plan is wiped, so its milestones named below are
provenance only. The design and what it fixed: `crates/cmdr-fs/DETAILS.md` § "App paths".

- **The run**: `main` at `8db5b83ac4`, 2026-11-19, in `D:\src\cmdr-triage` with `CARGO_TARGET_DIR=D:\targets\triage`,
  `cargo nextest run --workspace --exclude cmdr-fsevent-stream --no-fail-fast`: 13,978 tests, 13,037 passed, 875 failed,
  66 timed out, 669 skipped (612 s of tests after a cold build). Against `app-path-baseline.md`: 3 turned green, 10
  newly red (two crash-reporter cells that time out; the rest sit in the clusters below).
- **The record**: `windows-test-failures.tsv` beside this note, one line per failure (crate, test, cluster, whether the
  cluster was read from its output or inherited, first panic line), from `scripts/windows-test-baseline` (`tsv`), plus a
  hand-kept sixth column, `rerun`: the latest builder run that re-ran the cell, as `green@<commit>` or
  `red@<commit>: <cause>`, empty where none has. The raw log and JUnit report stay on the builder
  (`D:\logs\triage\run2.log`, `main-junit.xml`).
- **What CI covers now, and what stays here**: since 2026-11-21 the Windows lane's `tests` job runs the whole
  workspace's suites on every Rust-touching land against its own known-failures list,
  `scripts/windows-test-baseline/ci-known-failures.tsv` (`docs/tooling/ci.md` § Windows lane). That list is the hosted
  runner's and this `.tsv` is the builder's: they differ on purpose (two cores time out where four don't, Windows 10
  22H2 against Server 2025). The builder keeps what a hosted runner can't do: a real second drive, folder mounts, the
  desktop session, and every `builder` entry on the CI list.
- **How the causes were read**: the tool's classifier reads each failure's output (its rules now cover every cluster
  below); a failure whose output names nothing takes its nearest classified sibling's cluster and is marked `unread`.
  For the unread ones, one or two per module were read by hand against the test's source (§ "Read by hand").
- **Running it so nothing hides**:
  `cargo nextest run --workspace --exclude cmdr-fsevent-stream --no-fail-fast --profile windows-baseline`
  (`.config/nextest.toml`), from a shell that holds the symlink privilege (Developer Mode, or elevated). A link cell
  without it skips itself (`cmdr_fs::testing::skip_without_symlinks`), which nextest counts as a pass; that profile
  keeps each pass's output in the JUnit report, so the tool's `render` and `diff` list every self-skipped cell by name.
  A full run lists none. Safety cells live there, like `unique_name::tests::a_dangling_symlink_counts_as_taken` (a write
  must never follow a dangling link), so a non-empty list means the run didn't cover them.
- **Gotcha, the builder ran out of memory**: the first build died with `os error 1455` ("the paging file is too small")
  mmapping an rlib while linking test binaries; `CARGO_BUILD_JOBS=2` got through (8 GB of RAM, 2 cores).

## Totals

941 failures (the 66 timeouts plus six more tests whose text says they timed out), by cluster, read + inherited:

- **Going with the app path conversions (#1225, milestones 5–10): 794.** S 344 (113 inherited), N 293 (139), P 63 (37),
  H 22 (8), and the 72 timeouts. ❗ Not the trait flip: milestone 4 bridges every body through `legacy_unchecked` /
  `as_std_legacy` and keeps today's handling by design, so it turns none of these green. Each crate's cells go green in
  the milestone that converts that crate (§ "By milestone").
- **Fixed on this branch: 64.** symlink 34, append-truncate 25, zip-creator 3, windows-names 1, home-env 1. 41 of them
  pass now; the 22 `cmdr-restic` link-fixture cells and one ledger cell move on to S and task 35.
- **Owned elsewhere: 83.** task 35 33 (6 inherited), #1226 24 (4), Windows-only expectations 13, task 34 6, Linux errno
  4, product gaps 3.

On the builder, this branch (`253f57d74f`) ran the 169 cells those fixes touch: 136 pass, and the 33 left are S, N, task
35, and timeouts (the 22 `cmdr-restic` link-fixture cells now reach their S cause,
`NotFound("/Volumes/…\\Browse snapshots")`). 24 of the 25 append-truncate cells pass; the 25th,
`a_crash_after_any_step_of_the_swap_loses_no_archive`, now fails further on.
`cargo check -p cmdr-index --features playwright-e2e --lib` builds.

## The clusters

Each: count, two examples, the cause, and whether it's a test or a product problem.

### Going with the app path conversions (#1225, milestones 5–10)

The four clusters are causes, but they turn green by CRATE, since each milestone converts its crates' bodies off the
bridge. The flip (milestone 4) changes signatures only.

- **S, `std::path` arithmetic on an app path (344)**:
  `cmdr about::history::tests::a_copy_off_another_volume_names_where_it_came_from`,
  `cmdr-s3 volume::batch_retry_test::a_throttled_batch_delete_goes_again_and_lands`. `Path::join` and friends put a `\`
  into a `/`-separated app path (`/srv/data\photos`, `sftp://h:22\srv`), or `std::path` re-roots a POSIX path
  (`NotFound("\\sdcard")`). Both product and test code; each crate's conversion replaces the arithmetic, so the asserts
  follow.
- **N, a native tempdir where an app path belongs (293)**:
  `cmdr file_system::watcher_incremental_test::a_batch_publishes_removes_then_adds_then_modifies`,
  `cmdr-index indexing::reconcile::reconciler::tests::subtree::reconcile_subtree_deep_nested_dirs`. A fixture hands
  `C:\Users\Admin\AppData\Local\Temp\…` to code that wants `C:/…`; the app path fence refuses it, or a `/root`-rooted
  test engine never owns it (`Source volume 'Test root' does not support export` in the golden copy trace). Test
  fixtures; each crate's conversion gives them an app-path tempdir.
- **P, a POSIX fixture path read in the host's flavor (63)**:
  `cmdr agent::suggested_ops::tests::the_drive_index_resolves_a_selector_over_a_real_index`
  (`NotOnVolume { path: "/Users/someone/Downloads" }`),
  `cmdr favorites::target::tests::a_local_folder_is_stat_and_reads_yes_or_no`. A literal `/Users/…` or `/Volumes/…` is
  no local path on Windows, so the code under test answers "not here". Test fixtures. Whether each cell becomes
  flavor-aware or Unix-only is that crate's milestone's call.
- **H, a native home path where an app path belongs (22)**: `cmdr go_to_path::tests::tilde_expands_to_home`
  (`C:/Users/Admin` against `C:\\Users\\Admin`), `cmdr tools::actions::tests::test_user_path_param_expands_tilde`
  (`C:\\Users\\Admin/Downloads`). The expectation builds from `dirs::home_dir()` while the code answers an app path; in
  the tools case the code itself glues a native home to `/Downloads`, which milestone 10d fixes in product code.
- **Timed out (72)**: 48 are `cmdr-index`'s `indexing::lifecycle::cover::cold_drive_tests`, which wait on an event a
  native-path walk never sends, plus `cmdr-restic` hub lifecycle (5), `cmdr-s3` pause cells (5), and the app's two crash
  reporter cells (new tonight, 8 s each, output empty). Credited to the app path conversion by assumption, as in
  `app-path-baseline.md`: unverified, since 48 of them (the cold-drive cells) printed nothing. The crash reporter pair
  belongs to #1232's Windows-only crash handling instead. Re-read all 72 after milestones 10b and 10d.

### By milestone

The 794, by the milestone that converts their crate (`docs/specs/app-path-plan.md` § Milestones), counts from the TSV:

- **5, `cmdr-fs`**: none in this run; its 24 cells were `#[ignore]`d for #1225 and run since milestone 5 (2026-11-19).
- **6, network backends**: 123 (`cmdr-s3` 47 with its 5 pause timeouts, `cmdr-nfs` 46, `cmdr-webdav` 23, `cmdr-sftp` 7).
  Seen on the builder (2026-11-19, `--profile windows-baseline`, the four crates only, 0 self-skipped): milestone 5
  already took 71 of these on `main` (`RemoteRoot` splits on `/` alone), so `main` at `450e3ab9f2` failed 56 (NFS 4, S3
  42 with the 5 pause timeouts, WebDAV 10, SFTP 0), and milestone 6's conversion (`31f8887eca`) leaves 5: none
  path-shaped. Still red and not this milestone's: `cmdr-nfs`'s three `errors_test` cells and
  `mutation_test::delete_removes_a_file_an_empty_folder_and_a_link_but_never_recurses` (an NFS status mapped to Win32's
  145 where Linux's `ENOTEMPTY` 41 is expected; the baseline saw it fail earlier, on a path), and `cmdr-s3`'s
  `nanoseconds_survive_and_trailing_zeros_drop` (100 ns `SystemTime`). `apply_metadata_dates_and_modes_a_folder` passes.
- **7 and 8, seen on the builder** (2026-11-21, `main` at `97befe7c07` with both merged, in `D:\src\cmdr-m6` with
  `CARGO_TARGET_DIR=D:\targets\m6`, elevated through `run-on-desktop.sh`, `--profile windows-baseline` over the nine
  crates, 0 self-skipped): 2,095 tests, 2,089 passed, 5 failed, 1 timed out, 199 skipped (the Docker cells). Per crate,
  this note's run against now: `cmdr-adb` 52 → 3 (170 tests), `cmdr-smb` 13 → 0 (243), `cmdr-mtp` 2 → 0 (205),
  `cmdr-restic` 67 → 1 (150; the 22 link-fixture cells and the hub timeouts pass), `cmdr-viewer` 13 → 1 (402),
  `cmdr-archive` 11 → 0 (229; the two zip-creator cells too, fixed with this note), `cmdr-operation-log` 3 → 0 (175),
  `cmdr-listing` 3 → 1 (385), `cmdr-git` 0 → 0 (136, the un-ignored cell passes). No cell newly red: all six were in the
  TSV. The six, by cause:
  - `cmdr-viewer wire_characterization_test::a_markdown_session_renders_and_resolves_links_in_these_shapes` (P in the
    TSV, really N): the test opened its tempdir file by native text (`C:\…`), which `from_wire` refuses, so the document
    had no app path and its `pic.png` read `blocked`. Fixed in the test (`26e751e85c`, the helpers send the app
    spelling); `cmdr-viewer` 402 of 402 on the builder after.
  - `cmdr-adb volume::conformance_test::create_directory_all_refuses_a_file_in_the_way` and
    `create_directory_all_goes_through_a_link_to_a_folder` (S): not ADB's code. The shared assertions
    (`cmdr-fs/src/volume/conformance/directory_creation.rs`) build `file.join("inside")` with `std::path`, so they ask
    for `adb://…/sdcard/notes.txt\inside`, one legal sibling name on a phone, and ADB rightly creates it. Milestone 11's
    (the conformance suite's `std::path` fixtures, `app-path-plan.md` milestone 8's "What still bridges").
  - `cmdr-restic read_stream::tests::the_chunks_come_out_in_order` (S in the TSV, now a timeout): no path cause left. It
    reads its 6 MiB backup whole in a debug build; alone it passes (both `read_stream` cells serially in 9.2 s), and
    under nextest's parallel load on the 2-core box it runs past the 8 s cap (its sibling took 6.0 and 7.3 s). The
    builder's speed, not Windows.
  - `cmdr-listing stall_test::a_read_that_never_answers_reports_the_listing_stalled_within_the_deadline` (P): expected,
    its fixture reads `/` as a local disk.
  - `cmdr-adb errors::errors_test::an_unlisted_device_errno_arrives_as_its_linux_class`: expected, § "A Linux errno read
    through the host's codes".
- **7, device backends**: 66 (`cmdr-adb` 51, `cmdr-smb` 13, `cmdr-mtp` 2), converted 2026-11-21 (PR #1302). 64 green on
  the builder; the two left are the conformance suite's (above).
- **8, virtual volumes and leaf crates**: 72 (`cmdr-restic` 45 with its 5 hub timeouts, `cmdr-viewer` 13, `cmdr-archive`
  9, `cmdr-operation-log` 3, `cmdr-listing` 2), converted 2026-11-21 (PR #1303). All green on the builder but the
  `read_stream` timeout and the `stall_test` cell (above), with the viewer's last cell after its test fix;
  `cmdr-viewer`'s `the_browser_url_conversions_answer_what_url_does` is gone with the wasm text twin it tested.
- **9, `cmdr-local`**: none of its own; it's the native crossing 10a–10d wait on. Done (2026-11-19, in `D:\src\cmdr-m9`,
  `cargo nextest run -p cmdr-local`): 30 of 30 before on `main` (`a4449b5cb7`), 40 of 40 after on the branch
  (`d0490c0c11`), 8 skipped both times (the `#[ignore]`d task-35 conformance cells). The 10 new cells are the NTFS names
  (`local_names_test.rs`'s `win32_tests`: `dup`/`dup.`, device names and a trailing space, `a:b` with no stream,
  unpaired surrogates, native entry points), the relative bridge input, and the anchoring table. Its `&Path` entry
  points now take a native `C:\…` path (`list_directory_core`, `get_single_entry`, `rename_local_exclusive`), which is
  what the N cells through `list_directory_core` and the F cells (the finalize handing `rename_local_exclusive` a native
  path) failed on, so part of 10a's clusters turned green before their crate converts: `cmdr-operations` on the branch
  ran 1,763 tests, 190 failed, against this note's 299 (115 of those now pass). The six failures not in the TSV are
  `main`'s own (all six fail on `a4449b5cb7` too, run alone): the three `refused_class_tests::*_native_join_refuses`
  cells and the two `link_landing_tests` overwrite cells (both added after this note's run), and
  `source_binding::tests::a_source_replaced_by_a_different_file_of_the_same_size_is_dropped` (node identity, task 35).
  What each needs (by reading, in the PR #1287 review, 2026-11-19; not rerun on the builder):
  - The three `refused_class_tests::*_native_join_refuses` cells (serial copy, concurrent copy, cross-volume move): they
    preset Windows' native join on an in-memory POSIX tree, and the volume engines still join with `std::path`, so they
    wait on 10a's typed join (`app-path-plan.md` milestone 10a).
  - `link_landing_tests::an_overwrite_with_a_link_lands_the_link_and_leaves_no_temp`: can't pass on Windows until task
    35 makes links real. The engine's Windows `symlink` (`crates/cmdr-operations/src/local_disk/platform/windows.rs`) is
    a stub that always answers `Unsupported`, so no link lands, and the cell gates only on whether the OS can make links
    (`skip_without_symlinks`). The destination is safe meanwhile: `overwrite::stage_and_land_link` makes the link under
    a temp first, so a refusal never touches the file that was there.
  - The second `link_landing_tests` overwrite cell: its failure text wasn't captured; rerun
    `cargo nextest run -p cmdr-operations link_landing_tests` on the builder before guessing.
  - The `source_binding` cell, and the product bug the same missing identity causes: #1291 (Windows `file_id` is `None`,
    so `may_be_same_file` is true for every existing destination and an Overwrite copy is silently skipped). The app's
    suites didn't run on the builder this round. Fixed (2026-11-21, PR #1304,
    `cargo nextest run -p cmdr-fs -p cmdr-operations` in `D:\src\cmdr-m6` at the branch against its merge base
    `77d59d3126`): the path reader (`cmdr_fs::file_identity::FileId::at`) gives Windows a real id, so the failures went
    from 200 to 172. 31 cells turned green (the `source_binding` cell, and every Overwrite cell the silent skip had
    failed: `approved_op_parity_tests`, `cross_type_policy_tests`, `folder_over_file_rollback_tests`, the
    `safety_matrix_tests` overwrites, and more). Three cells that the skip had let pass now meet the next guard, task
    35's mount arm (`MountedVolumeInside` on an ordinary temp folder, § "Owned elsewhere"):
    `link_landing_tests::an_overwrite_of_a_folder_with_a_refused_link_puts_the_folder_back`,
    `cross_type_policy_tests::a_move_under_overwrite_all_never_deletes_a_file_a_folder_landed_on`, and
    `move_op::tests::a_same_fs_merge_that_skipped_a_child_reports_the_source_still_there`.
  - Rerun once PR #1304 landed on `main` beside milestones 7 and 8 (2026-11-21, `75bea9d35c`, same pair and command,
    elevated): 2,729 tests, 168 failed (`cmdr-fs` 10, `cmdr-operations` 158), against the PR's 172. No cell newly red.
    Of this note's 299 `cmdr-operations` cells, 148 pass and 151 stay red (the TSV's `rerun` column); the seven red
    cells the TSV lacks are all named above: the three `refused_class_tests::*_native_join_refuses` (10a), the
    `link_landing_tests` link overwrite (`LinksNotSupported`, task 35), and the PR's three task-35 mount-arm cells.
  - `cmdr-fs`'s 10 (red at the PR's head `c282d13d96` too, so not the PR's; written after this note's run, so not in the
    TSV): POSIX expectations on a Windows host. A relative bridge value joins with `\` (`app_path::bridge_test`'s two,
    `rel/dir\x` for `rel/dir/x`; `patching_test::a_parent_with_no_canonical_twin_still_patches_its_child` the same way,
    0 patches for 2), `go_to_path::tests`' five resolve `/home` as `\home` through `std::path`,
    `remote_paths_test::a_path_anchored_by_the_app_still_lands_where_the_pane_says` anchors nothing, and
    `root_anchored_path_test::typed::drive_and_unc_roots_anchor_by_their_own_rules` refuses `//testnas.local/Share` as
    not canonical. Not milestone 7's or 8's: #1314, which sorts them. Two point at product code doing `std::path`
    arithmetic on app paths (`go_to_path::resolve_with`, the legacy `root_anchored`, which on Windows break a remote
    pane's Go to path and relative anchoring, by reading). The UNC cell's fixture spells the share root without its `/`,
    and the bridge and patching cells expect POSIX's `Path::join`.
- **Task 35's mount table and by-path device** (2026-11-21, the warm pair `D:\src\cmdr-m6` + `D:\targets\m6`, elevated,
  `--profile windows-baseline`): `main` at `ea4e561e0a` (milestone 10a's three passes in) ran
  `-p cmdr-fs -p cmdr-operations`: 2,735 tests, 149 red (`cmdr-fs` 10, `cmdr-operations` 139), against the 168 above; no
  cell newly red apart from two born red in `815b6a16b7`, both the stale-temp reap's hostile-name cells
  (`transfer::volume::cleanup::tests::` and
  `archive_edit::remote::remote_tests::the_temp_reap_never_deletes_a_listed_name_that_isnt_one_plain_name`): the reap
  joins a listed name with `std::path` (`cleanup.rs` and `archive_edit/remote.rs`, `dir.join(&entry.name)`), so on
  Windows it asks for `/album\orphan…` (S, 10a's). The branch (`45d5fcee5c`,
  `-p cmdr-fs -p cmdr-local -p cmdr-operations`): 2,786 tests, 112 red (`cmdr-fs` 10, `cmdr-operations` 102,
  `cmdr-local` 0, its four new mount cells green), none newly red, and no `MountedVolumeInside` anywhere in the log. 37
  turned green: every `MountedVolumeInside` cell (the folder deletes, the same-drive and cross-drive moves, the
  Overwrite cells, the three PR #1304 had moved onto the mount arm), plus the same-drive move cells that now rename
  (`is_same_filesystem` reads the device by path). The TSV's task-35 rows still red, each with its cause in `rerun`: the
  ledger's four (node identity from `Metadata`), four golden traces and one folder-delete journal row (path spelling,
  N), and one trash cell (Recycle Bin, task 36).
- **Task 36's delete** (2026-11-21, the warm pair, elevated, `--profile windows-baseline`, branch on `main`
  `98e2c50409`, at `700ac5bdb0`'s code but for its path-crossing touch-ups):
  `-p cmdr-fs -p cmdr-local -p cmdr-operations`, 2,805 tests, 110 red, 14 skipped (against 112 on the mount-table branch
  above). The trash cell turned green (`test_move_to_trash_sync_nonexistent`), and the 12 new Windows cells
  (`delete/trash/platform/windows/windows_tests.rs`, `local_disk/platform/windows_tests.rs`: the Recycle Bin, the no-bin
  veto through `\\localhost\C$`, `InUse`, read-only as Locked on delete and Overwrite, `FileInUse` on Overwrite) pass
  with none self-skipped. Of the TSV's 299 rows for these crates, 204 pass. 15 red cells aren't in the TSV, none in
  delete, trash, or Overwrite: `cmdr-fs`'s `go_to_path::tests` 5, `app_path::bridge_test` 2, and three `volume::` path
  cells (#1225, S), `cmdr-operations`'s three `refused_class_tests` "native join refuses" cells (S),
  `the_temp_reap_never_deletes_a_listed_name_that_isnt_one_plain_name` (born red, above), and
  `an_overwrite_with_a_link_lands_the_link_and_leaves_no_temp` (`LinksNotSupported`, the engine's Windows `symlink`
  stub, task 35).
- **Task 35's listing watch** (#1330, 2026-11-21, the warm pair, not elevated, plain `cargo nextest run`, branch on
  `main` `ff908871f7`): the app's 23 `file_system::watcher` cells all pass, among them the five the TSV had red
  (`a_batch_publishes_removes_then_adds_then_modifies`, `a_child_renamed_away_leaves_the_listing`,
  `a_modify_keeps_the_finder_tags_the_cache_holds`, and the two `a_dotfile_write_*` cells). Their reads had already
  turned green on `main`; what stayed red was the hand-built change paths, native `C:\…` where the cache's rows key on
  `C:/…`, which the cells now spell as the real `notify` stream does (`listing_spelling_of`). `cmdr-local` 53 of 53 with
  its four new Windows cells, `cmdr-index`'s 11 notify cells pass on the patched `notify`, and `cmdr-fs` 1,042 of 1,047:
  the five red are #1225's (`app_path::bridge_test` 2, `volume::patching`, `volume::remote_paths`,
  `volume::root_anchored_path_test`), none the watch's.
- **10a, `cmdr-operations`**: 229.
- **10b, `cmdr-index`**: 133, the 48 cold-drive timeouts among them. Seen on the builder (2026-11-21, the warm pair
  `D:\src\cmdr-m6` + `D:\targets\m6`, elevated through `run-on-desktop.sh`, `--profile windows-baseline`,
  `cargo nextest run -p cmdr-index`, 1,932 tests, 20 skipped): `main` at `a24de3dd99` (10b's first step merged) was red
  on 192 (128 failed, 64 timed out; the TSV's 160 plus 33 newer cells, the rest of the cover and network walks); 10b's
  second step (`cf872d40f0`, PR #1318) leaves 31 red, every one in the TSV, and no cell newly red. Of the TSV's 160, 125
  pass, three moved to Linux-only (with a Windows twin that passes), and 32 stay red (31 plus one timeout that passes
  alone, the builder's speed). What turned them: the local pipeline's native → text edge (`native_text`, `D:/x` where
  `to_string_lossy` gave `D:\x`), drive- and UNC-aware path rebuilding (`path_prefix::rooted`, `reconstruct_path`,
  `join_volume_relative`, the cover bootstrap), a root's PLAIN native form (verbatim `\\?\UNC\…` matched no host mount
  answer, so a share was walked as a local drive), and fixtures rooted at their app spelling
  (`crates/cmdr-index/src/indexing/paths/DETAILS.md` § "App paths at the edges"). The 31, by cause (the TSV's `rerun`
  column says which):
  - **#1226, a file another handle holds open (19)**: `importance::store::legacy_split` 17,
    `handle::tests::building_splits_an_older_builds_importance_store`, and
    `integration_tests::read_pool_over_a_recreated_database_never_serves_the_old_one` (`os error 32`, or 5 on a copy).
  - **Renaming a folder with handles open (5)**: `cold_drive_tests::moves::*` rename the drive's mount point folder
    mid-index, which Windows refuses (`Access is denied`); the test models a macOS volume rename. Not a path.
  - **No `nlink` or file index from `std` on Windows (4)**: `reconciler::tests::hardlinks` 3 and
    `directory_read::the_reconcile_read_matches_a_per_entry_stat` ("the hardlink pair reports nlink 2", `None`):
    hardlink dedup has nothing to key on. Fixed by #1466 (`NodeStat::lstat` reads the id and link count through the
    `lstat`'s own handle); all four pass.
  - **P on the root volume (3)**: `integration_tests::enrich_entries_fallback_individual_paths` and
    `enrichment_under_contention` (rows `/docs` under the root, read back at `/docs`), and
    `queries::tests::a_registered_folder_that_is_not_a_mount_point_stays_on_root` (`/Users/statustest/…`): on Windows
    the root volume is `C:/`, so a POSIX path routes nowhere. Task 34's root volume decides whether these become
    `C:/`-shaped or Unix-only.
- **10e, `cmdr-listing-wasm`**: 7.
- **10c and 10d, the app**: 164 (10c the file system and listings half, 10d the rest; the 2 crash reporter timeouts go
  to #1232 instead).
  - **10c, first step seen on the builder** (2026-11-21, PR #1322 at `ff3c3e0eab` and its base `main` at `9d40bcc77a`,
    in `D:\src\cmdr-m6` with `CARGO_TARGET_DIR=D:\targets\m6`, through `run-on-desktop.sh`,
    `--profile windows-baseline`, `cargo nextest run -p cmdr` filtered to the 11 directories, 1,236 tests): `main` 43
    failed and 1 timed out, the branch 42 and 1; the one it turns green is
    `listing_host::tests::foreign_path_test::a_listing_read_while_the_backend_is_replaced_lands_on_the_stored_spelling`,
    and none is newly red. Of this note's 70 cells in these directories, 27 pass now (26 already on `main`) and 43 stay
    red (the TSV's `rerun` column): S 28 (`about::` 13, the archive routing and `commands::` routed-write cells 11 over
    `resolve`'s `&Path` seam, `favorites::` 2, `go_to_path::` 1, `listing_host::` 1), H 9 (`go_to_path::`, the
    `resolve_typed` commit's), N 5 (`file_system::watcher*` native tempdirs), and 1 `about::` timeout. The step was the
    mechanical half, so these wait on the routing seam, the behavior-change commits, and the watcher fixtures.
- **Misfiled**: `cmdr-index retry::a_machine_that_stops_short_asks_for_another_go` inherited P, but its fixture is a
  native tempdir with a timing precondition, so it's N or unknown (still 10b).

### Fixed on this branch

- **symlink, a link test without the right to make links (34)**:
  `cmdr-restic volume::tests::a_snapshot_tree_lists_files_folders_links_and_odd_names`,
  `cmdr-operations unique_name::tests::a_dangling_symlink_counts_as_taken`. `ERROR_PRIVILEGE_NOT_HELD` (1314): Windows
  creates a link only with Developer Mode or elevation. Test problem. The cells now skip themselves through
  `cmdr_fs::testing::skip_without_symlinks()`, which prints a skip marker the baseline tool counts (§ the run, above);
  `cmdr-restic`'s shared backup fixture makes its link only when it can, so 19 of its 22 cells now run on Windows (they
  still meet S).
- **append-truncate, a truncate on an append-only handle (25)**:
  `cmdr-operations in_flight_temps::tests::a_landed_temp_is_retired_from_the_log`,
  `cmdr-operations transfer::staged_write::tests::ledger::a_claimed_name_landing_is_on_disk_as_a_landing_before_it_clears_the_way`.
  The test helper's `set_len(0)` failed loudly; the PRODUCT claim did the same thing silently (below).
- **zip-creator, a zip mode written under the host's DOS creator (3)**:
  `cmdr-archive volume::volume_test::a_unix_mode_in_the_external_attributes_reaches_the_entry` (0o666 for 0o755),
  `cmdr-operations archive_edit::fresh_zip::tests::producer_preserves_names_empty_entries_metadata_and_level` (0o40775
  for 0o40750). A product bug and a test fixture with the same cause (below).
- **windows-names (1)**: `cmdr-operations scan_preview_tests::a_transfer_scan_counts_the_names_windows_cant_use` makes
  `a?b.txt` and `12:00 notes`, which Windows refuses (`ERROR_INVALID_NAME`). Now Unix-only.
- **home-env (1)**: `cmdr search::index_source::tests::canonicalize_scope_path_expands_the_home_tilde` read `HOME`,
  which Windows doesn't set. It now reads `host_home_dir()`, the home the expansion reads.

### Owned elsewhere

- **task 35, mounted-inside and node identity (33)**:
  `cmdr-operations delete::already_gone_tests::a_local_delete_carries_on_past_a_file_that_vanished_after_the_scan`,
  `cmdr-operations golden_trace_tests::golden_local_delete`. Every local delete or same-volume move under a temp folder
  refuses with `MountedVolumeInside { mount_point: "C:\\Users\\…\\Temp\\…" }`: the mount-inside guard reads an ordinary
  folder as a mount point. A product bug (a user's delete would refuse the same way), task 35's. Not app paths, so
  milestone 9 leaves it: the guard asks `cmdr_local::mounts::is_mount_point`, whose Windows arm answers "can't say" (no
  mount table yet), and "can't say" is a boundary by design.
- **#1226, a file another handle holds open (24)**:
  `cmdr-index importance::store::legacy_split::tests::a_background_split_is_waited_for`,
  `cmdr search::execute::tests::source_equivalence::memory_holds_the_same_arena_the_index_loads` (`os error 32`).
  Product.
- **Windows-only expectations (13)**: `cmdr data_wipe::plan::tests::a_library_target_must_carry_the_identifier`,
  `cmdr crash_reporter::next_launch_tests::crash_file_stamps_keep_their_bytes_and_read_back`. #1232.
- **task 34, root-volume lookups (6)**: `cmdr location::resolve::tests::a_home_relative_path_resolves_to_root`,
  `cmdr commands::volumes::tests::resolve_location_sftp_path_returns_the_saved_server_without_dialing`.
- **A Linux errno read through the host's codes (4)**:
  `cmdr-adb errors::errors_test::an_unlisted_device_errno_arrives_as_its_linux_class`,
  `cmdr-nfs errors::errors_test::a_lost_connection_is_a_transport_fault_and_a_refusal_is_not`.
- **Product gaps with a Windows plan task (3)**:
  `cmdr instance_lock::tests::acquiring_stamps_our_pid_and_names_the_holder`,
  `cmdr logging::rotating_file::tests::a_writer_rotated_away_by_another_reopens_the_live_file_instead_of_renaming_it`.

## Read by hand

The inherited (`unread`) clusters, checked one or two per module against the source. Where the inheritance was wrong,
the right cluster is named; the TSV keeps the tool's inherited answer.

- **`cmdr-operations` (100 inherited N)**: `create::tests::*`, `rename::tests::*`, `transfer::move_op::*`,
  `reversal::tests::*`, `settle_event_tests::*`, `approved_op_parity_tests::*` register a `/` test root and pass native
  tempdir paths (N, confirmed in `create_file_success` and the golden copy trace). `transfer::copy_strategy::tests::*`
  and `transfer::transaction_integration_test::*` assert `is_ok()` with no detail; they reach `stage_and_land_file`, so
  likely the finalize cluster F (`cmdr-local`'s rename handed a native path), inferred, not proven.
- **`cmdr-operations archive_edit::remote` (25)**: `PathBuf::from("/device/bundle.zip")` on an `InMemoryVolume`, so S.
  Was misread as append-truncate before the classifier stopped inheriting a test-local cause.
- **`cmdr-operations transfer::volume::swap_outage_tests` (8)**: "a whole temp lands without the file streaming again"
  over remote fakes with POSIX paths: S.
- **`cmdr-index indexing::reconcile` and `indexing::lifecycle` (unread N and P)**: native tempdirs into an index that
  stores app paths (N), and `/Users/statustest/…` fixtures (P).
  `a_registered_folder_that_is_not_a_mount_point_stays_on_root`, `enrich_entries_fallback_individual_paths`,
  `enrichment_under_contention`, and `mixed_storm_reaches_consistent_fixed_point` inherited #1226 but are P (POSIX
  fixture roots), not an open file.
- **`cmdr about::*` (18)**: the card is built over a native tempdir path, which the session refuses, so the held job
  never starts (`the slow job starts: Disconnected`): N.
- **`cmdr priority::roots`, `favorites::target`, `agent::line`**: POSIX literals (P).
- **`cmdr-archive boundary*` (8)**: `zip.join("inner/a.txt")` makes `…\real.zip\inner/a.txt`, which the boundary
  detector slices by `/`: S (inherited H).
- **`cmdr-viewer` markdown cells (13)**: `Path::new("/Users/a/proj/docs/README.md")` resolves to `Blocked`: P.
- **`cmdr-s3`, `cmdr-webdav`, `cmdr-smb`, `cmdr-sftp`, `cmdr-nfs`, `cmdr-adb`, `cmdr-mtp`**: `volume.root().join(key)`
  and POSIX remote roots: S. `cmdr-adb`'s `errno 30` (`EROFS`) cells are the fake device refusing `\sdcard\…`.
- **`cmdr-listing stall_test::a_read_that_never_answers_reports_the_listing_stalled_within_the_deadline`**: attributes
  the stall to `Unknown` because its fixture reads `/`, which isn't a local disk on Windows: P. Its comment ("a local
  disk on every machine the tests run on") is the Unix assumption.

## Product bugs found

1. **The in-flight ledger never emptied on Windows** (fixed here). `init_and_sweep` truncated with `set_len(0)` on its
   append handle and dropped the error; Windows grants an append-only handle `FILE_APPEND_DATA` without
   `FILE_WRITE_DATA`, so the truncate is "Access is denied". Every launch replayed every record the log ever held, and
   the log only grew. Now `log_writer::open_emptied` (`crates/cmdr-operations/DETAILS.md` § the ledger file).
2. **A zip Cmdr made on Windows lost its entries' Unix modes** (fixed here). `fresh_zip` wrote `unix_permissions` under
   the `zip` crate's default creator, the host's (DOS on Windows), and a reader takes a DOS entry's attributes for the
   read-only flag alone. An entry carrying a mode now declares a Unix creator.
3. **A local delete under a temp folder refuses as "a mounted volume inside"** (task 35, not fixed): 33 cells.
4. **`cmdr://state` lists only `root` and MTP on Linux** (#1263, fixed later): Linux now reads the same shared listing
   as the other platforms (`apps/desktop/src-tauri/src/tools/resources/DETAILS.md` § Gotchas).
5. **`platform_backends()` had no arm on Windows with `playwright-e2e`** (fixed here): a compile error in that build.
6. **A link copied over an existing file deleted the file before making the link** (fixed here, older than this run).
   Where the link was refused (always on Windows today, Linux's exFAT and FAT, an immutable folder, a share with no link
   operation), the person's file was gone and nothing replaced it. The link is now made under a temp name and renamed
   over the file, and a refusal is the typed `LinksNotSupported` where the errno can only mean that
   (`crates/cmdr-operations/DETAILS.md` § "Key patterns and gotchas (shared)").
7. **Opening a folder to sync it failed on Windows** (fixed, #942 round 3). `File::open` of a folder is
   `Access is denied` there; three sites did it: the importance store's split of an older build's file (so every split
   failed and the old store stayed, the 18 `legacy_split` cells), the zip mutator's parent sync, and the settings
   writer's. All go through `cmdr_fs::durable::open_dir_to_sync` now.
8. **Every local About card read as off the disk on Windows** (fixed, round 3). `about::place` walked the verbatim
   native path (`\\?\C:\…`), which shares no prefix with the mount table's plain `C:/`, so no local card planned git,
   owner, image, or download rows. It walks the plain form now.
9. **The volume list shipped `capabilities: None` for every row on Windows** (fixed, round 3): the Windows arm of
   `enrich_from_volume_registry` was a no-op, so the pane guessed from the kind.
10. **A refused second instance named "an unknown process" on Windows** (fixed, round 3): `LockFileEx` is mandatory, so
    the pid inside the lock file was unreadable; it lives in `.instance.pid` beside it now.
11. **`~` expanded through `HOME`, which Windows doesn't set** (fixed, round 3): the agent tools' `expand_tilde`, the
    importance resource's home fold, and a memory file's link (native `\` text, never linkable) now read app paths.
12. **Windows' own names for FAT and ReFS weren't local disks** (fixed, round 3): `mount_is_local_disk` knew `msdos` and
    `vfat` but not `FAT32`, `FAT`, or `ReFS`, so such a drive got the network walker.
