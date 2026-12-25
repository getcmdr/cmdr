# What the last look at a server's originals costs

"Move into the archive" on a server without a trash deletes the originals for good. Since #2526 each one is asked about
again right before it goes (`crates/cmdr-operations/src/delete/DETAILS.md` § "Originals a compress packed"). This is
what that does to the time the delete takes.

## Numbers

The delete alone, after its compress: one folder of 2,000 files of 12 bytes. Each row is three rounds of three runs,
before and after taking turns (4-core Linux VM, release build, Docker fixtures on loopback, 2026-12-25).

| Server               | Before, median per round | After, median per round | Runs, before     | Runs, after      |
| -------------------- | ------------------------ | ----------------------- | ---------------- | ---------------- |
| WebDAV (Apache)      | 3.21 s, 2.86 s, 3.10 s   | 1.60 s, 1.65 s, 1.90 s  | 2.64 s to 3.30 s | 1.54 s to 2.09 s |
| SMB (Samba)          | not measured             | not measured            |                  |                  |
| SFTP (stock OpenSSH) | not measured             | not measured            |                  |                  |

**It's faster, though it asks more**: one stat more per file, but the files of a group are asked, and then deleted, side
by side, where they went one after another before. The WebDAV fixture runs at a width of 4. A server at a width of 1
only gets the extra round trip per file.

SMB and SFTP are open: that VM couldn't build their fixture images (its network refuses Alpine's package servers).

**What loopback hides**: a round trip here is far under a millisecond, so these numbers say nothing about a slow link.

## Measure again

```bash
apps/desktop/test/smb-servers/start.sh minimal
apps/desktop/test/sftp-servers/start.sh minimal
apps/desktop/test/webdav-servers/start.sh
cargo test --release -p cmdr-operations --test backend_suites packed_delete_bench \
  -- --ignored --nocapture --test-threads=1
```

The time before is the same command on the fix's parent commit, which has the bench and the old delete.
