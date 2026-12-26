# What the last look at a server's originals costs

"Move into the archive" on a server without a trash deletes the originals for good. Since #2526 each one is asked about
again right before it goes (`crates/cmdr-operations/src/delete/DETAILS.md` § "Originals a compress packed"). This is
what that does to the time the delete takes.

## Numbers

The delete alone, after its compress: one folder of 2,000 files of 12 bytes. Each row is three rounds of three runs,
before and after taking turns, release build, Docker fixtures on loopback.

| Server               | Before, median per round | After, median per round | Runs, before     | Runs, after      |
| -------------------- | ------------------------ | ----------------------- | ---------------- | ---------------- |
| WebDAV (Apache)      | 3.21 s, 2.86 s, 3.10 s   | 1.60 s, 1.65 s, 1.90 s  | 2.64 s to 3.30 s | 1.54 s to 2.09 s |
| SMB (Samba)          | 0.68 s, 0.82 s, 0.69 s   | 0.52 s, 0.57 s, 0.50 s  | 0.55 s to 1.17 s | 0.49 s to 0.75 s |
| SFTP (stock OpenSSH) | 1.04 s, 1.03 s, 1.03 s   | 1.06 s, 1.06 s, 1.21 s  | 1.02 s to 1.04 s | 1.04 s to 1.36 s |

- **WebDAV**: a 4-core Linux VM, 2026-12-25, the fix's first version (`083297112a`), which asked a whole group and then
  deleted it.
- **SMB and SFTP**: a 16-core Mac that other builds kept busy (load 6 to 47), 2026-12-26. "Before" is `6eb65d3e31`,
  "after" is `1a2b4b57c1`, where each file goes right after its own answer: the same requests, with no wait for the
  group's slowest answer. So don't hold these two rows against the first.

**It's faster on WebDAV and SMB, though it asks more**: one stat more per file, but the files of a group go side by
side, where they went one after another before. The WebDAV fixture runs at a width of 4. A server at a width of 1 only
gets the extra round trip per file.

On SFTP the delete takes about as long as before, or a few percent longer.

**What loopback hides**: a round trip here is far under a millisecond, so these numbers say nothing about a slow link.

**An object store isn't in the table**: it has one listing request more per 1,000 files (`crates/cmdr-s3/DETAILS.md`,
`list_files_again`).

## Measure again

```bash
apps/desktop/test/smb-servers/start.sh minimal
apps/desktop/test/sftp-servers/start.sh minimal
apps/desktop/test/webdav-servers/start.sh
SMB_CONSUMER_GUEST_PORT=11480 cargo test --release -p cmdr-operations --test backend_suites packed_delete_bench \
  -- --ignored --nocapture --test-threads=1
```

The port is Cmdr's own SMB fixture's; without it the bench asks smb2's. The time before is the same command on the fix's
parent commit, which has the bench and the old delete.
