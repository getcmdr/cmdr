# Zip mutation (write side)

`ArchiveMutator::apply(archive_path, changeset, hooks)` — the zip-only write side, by temp+rename. `Volume`- and
manager-free like the [read core](../read/CLAUDE.md): the write-ops `ArchiveEditOperation` driver wraps it with the real
event sink, pause gate, and cancel intent. `mutator.rs` writes; `changeset.rs`: the request and its errors; `pick.rs`
finds the entries an edit names; `plan.rs` decides which original entries it keeps, and under what name; `tail.rs` is
the lean append; `local_sidecar.rs` reads a source's xattrs.

## Must-knows

- **Edits go through `mutator.rs` + the write-ops `ArchiveEditOperation` driver, NOT `ArchiveVolume`'s mutation
  methods**, which stay `NotSupported`.
- **Only zip is WRITABLE** (`.docx`/`.epub`/`.jar` too), gated by the host's `ensure_archive_writable` (non-zip → typed
  `ReadOnlyDevice`). **A document stays one**: a root `mimetype` stays entry 0, STORED, bare, and `Changeset::document`
  writes no sidecar. DETAILS § "Documents".
- **Temp+rename is the ONLY strategy; never `ZipWriter::new_append`** (a cancel corrupts the archive). The original
  stays intact until the final atomic rename.
- **An edit that only ADDS takes the lean append (`tail.rs`)**: the temp starts as the original cut at its central
  directory (an APFS clone), then the new entries, the old records verbatim, and a fresh end record. ❌ Never append
  past the old end (`ditto` silently drops what's behind it). A delete, rename, overwrite, or a layout `ZipEnd::read`
  doesn't trust takes the full rewrite. `on_landed` reports which one landed. DETAILS § "Adding without rewriting".
- **An edit picks by what the LIST shows: `pick.rs` looks each item up in the reader's tree and ties it to its entry by
  its place in the directory**, ❌ never by comparing stored names: `dir\a.txt` lists as `dir/a.txt`, and one zip can
  hold both. A pick the tree lacks refuses the WHOLE edit (`EntryNotFound`), ❌ never a quiet success. DETAILS § "Which
  entry an edit picks".
- **An unrenamed entry goes through `raw_copy_file`, which keeps its name bytes and UTF-8 flag.** ❌ Never write one
  under `name()`: that garbles every Shift-JIS or GBK name.
- **A rewrite keeps the comment, any bytes before the zip data (an SFX stub), and a symlink's target as the file it
  replaces** (`apply` resolves a linked archive first). An archive with a duplicate entry name is refused: the `zip`
  crate folds the twins into one. DETAILS § "The rewrite keeps the archive's own shape". So is an edit that would write
  an entry under a FILE entry, which every reader hides (`EntryUnderFile`). A deleted or replaced FILE takes that entry
  alone, ❌ never what it hid beneath it or at its own path. ❌ No edit touches a file the pane counts as not listed
  (`ArchiveIndex::leaves_out`), a folder's delete or rename included.
- **A kept ZipCrypto or WinZip AES entry raw-copies byte-identical and still decrypts**: `zip` 9.5.1+ keeps its
  encrypted and data-descriptor flags (bit 3 picks ZipCrypto's check byte). A scheme it can't carry (Strong Encryption,
  masked headers, bit 3 with an unparseable DOS time) refuses the edit (`carries_its_encryption`). DETAILS § "Encrypted
  entries".
- **`Changeset::compression_level` applies to ADDED entries only, clamped 1..=9 in `add_entry_options`**: keep the
  clamp, since the `zip` crate fails the whole edit on a level out of range. ❌ No raw level on `FileOptions` elsewhere.
  `None` = level 6.
- **A new entry's options go through `with_entry_mtime`** (`entry_times.rs`: local DOS time + the exact UTC second in
  the `UT` extra field), the host's fresh-ZIP producer included. ❌ Never bare `SimpleFileOptions::default()`: it dates
  the entry 1980-01-01.
- **An item's `__MACOSX` sidecar moves with it**: a delete or rename takes it, and an add replaces any at its name (two
  entries at one name fail the edit). Compress writes one only for xattrs worth keeping. DETAILS § "Entries' xattrs".

Depth, rationale, and the data-safety test list: `DETAILS.md`. Read it before any non-trivial work here.
