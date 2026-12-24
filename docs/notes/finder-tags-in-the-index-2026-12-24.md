# Finder tags in the drive index: what reading them costs a scan (2026-12-24)

Search by Finder tag (#2162) wants every file's tags in the drive index. The bar: a full scan stays within about 5% of
today's time and finds every tag. **No way of reading them during the scan meets it.**

Measured on macOS 27.0.1, M1, ten cores, APFS, warm cache, with the real scanner and its SQLite writer on a release
build (`crates/cmdr-index/src/indexing/scanner/tag_read_bench.rs`). The machine was shared and busy (load 14 to 32), so
single rounds swing a lot: read the medians and bests together, and don't quote a digit after the comma.

## The ways

- **The value outright**, one `getxattr` per file. Finds every tag. Synthetic tree: 446 → 7,637 ms at best. A source
  tree: 677 → 5,807 ms. A `getxattr` that finds nothing is slow (11 to 24 µs a file), and more threads don't help.
- **Only files the bulk listing says have attributes.** The listing can carry `ATTR_CMNEXT_EXT_FLAGS`, and its
  `EF_NO_XATTRS` bit was never wrong in about 100,000 sampled entries. ❌ But macOS puts `com.apple.provenance` on
  nearly every file an app writes, so for a person's files the bit rules out almost nothing (0 of 40,000 test files, 25
  of 20,000 in a `~/Library`). It helps for system files and some app bundles.
- **Names first**: that bit, then `listxattr`, then `getxattr` only where the tags attribute is named. Finds every tag.
  The cheapest one, and what the branch holds. Below.
- **One Spotlight question, reads where it can't answer.** The question itself takes 70 ms. ❌ It can't be trusted to
  find every tag, and it doesn't say where it's blind: it missed files in a hidden folder, a `.noindex` folder, and an
  app bundle, a hidden file, and once a fresh tag in an ordinary folder for at least 15 seconds. Reading only the places
  a name gives away wouldn't save much either: 64% of the entries in this account's home are in such places, 99% of
  `/Applications`.

## Names first against no tag read

Nine interleaved rounds each, best and median of the whole scan:

- 160,000 entries with real folder shapes, 1% of files tagged: 1,272 → 1,460 ms, 1,407 → 1,605 ms (**+14%**)
- 204,000 synthetic entries, 1% tagged: 756 → 868 ms, 930 → 1,164 ms (**+25%**)
- `/Applications`, 233,000 entries: 1,693 → 2,052 ms, 2,213 → 2,372 ms (**+7%**)
- `~/Library`, 513,000 entries: 4,804 → 8,823 ms, 5,888 → 9,471 ms (**+61%**)

Naming files relative to their open folder (`pthread_fchdir_np`) instead of by full path made no dependable difference:
a bit faster on four threads, slower on eight.

## What's left to decide

The cost is the read itself, so it can only move. Reading the tags in a pass of its own after the scan leaves the scan
at today's time, and the tags arrive later: roughly 1 to 8 µs a file from the rows above, so 6 to 50 seconds for six
million files (an estimate, not measured). A search in that window has to say the tags aren't all read yet, and a quit
in the middle has to be picked up at the next start.
