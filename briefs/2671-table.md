# Build: the table of transfers between every pair of drive types, first piece (#2671)

- **Base**: `holiday/batch-dec31d` (`42e3e7fdc3`). **Push to** `holiday/2671-table`.
- **Read first**: the issue with its comments, `docs/testing.md` and what it links, `crates/cmdr-operations/tests/backend_suites/` (`main.rs`, the `network_*_test_support.rs`), `apps/desktop/src-tauri/src/operations_host/backend_suites/` (`mtp_cells/`, `adb_transfer_test.rs`, `suite_host.rs`), `.github/workflows/rust-fixtures-lane.yml`, `.config/nextest.toml`.

This piece is the table itself with **plain runs only**. Pause, cancel, and rollback come next, on top of it, so leave them a clear place.

1. **One table**, 8 × 8 drive types (local, SMB, SFTP, WebDAV, S3, NFS, MTP, ADB) × copy, move, and compress, through the engine with the REAL drive code: the Docker servers, the virtual phone for MTP, the ADB stand-in that exists. Plus trash and delete per type. Decide where it can live so that all eight types reach it (the phones are in the app crate today), and say why.
2. **A drive type is one entry**: how to get a drive, and what it can't do, each with a reason. A cell that can't run is listed with that reason. A test fails when a type of the app has no entry.
3. **The same small tree in every cell**: a nested folder, an empty folder, an empty file, a file of a few MB, a name with an accent and a space. Afterwards both sides are read back: contents, names, the source gone or whole, no leftover of ours anywhere.
4. **A time limit per cell**, and the message names the pair and the operation.
5. **Two sizes**: the full table for the nightly job and before a release, and the slice for every landing (plain copy and move, each type within itself and to and from the local disk). Hook them up; for this card you may edit `.github/workflows/` and the check runner. Give the numbers: what the slice adds to a landing in minutes. Under two is fine, otherwise make it cheaper.
6. **Planted breaks**, tried by hand and written down, never committed: a copy within the phone that waits for itself (#2661's fix taken out), and a move that deletes its source too early. The right cells must go red.

A cell that finds a real bug: don't fix it here unless it's a few lines. Mark the cell with its reason, and describe the bug in the report (a way to lose a file only as "see the lead": the branch is public).

Is there Docker where you run? Then run the servers' cells there. If not, run local, MTP, and ADB, start the workflow that has the servers with `gh workflow run` if it can be started by hand, and say plainly what never ran. Don't delete any older test yet.
