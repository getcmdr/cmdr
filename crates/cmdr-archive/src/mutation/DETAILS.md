# Zip mutation — details

Pull-tier docs for the zip write side. Must-know invariants live in `CLAUDE.md`. Read this before any non-trivial work
here: editing, planning, reorganizing, or advising.

The write side is `Volume`-free and manager-free like the [read core](../read/DETAILS.md). Full driver wiring (event
sink, pause gate, cancel intent via the `MutationHooks` seam, and the remote pull→edit→upload→swap flow):
`crates/cmdr-operations/src/archive_edit/DETAILS.md`.

## Temp+rename safe-overwrite (`mutator.rs`)

`ArchiveMutator::apply(archive_path, changeset, hooks)` applies a batched `Changeset` (`add` / `mkdir` / `delete` /
`rename`; a mkfile is an add of empty bytes) by building the FULL new archive into a same-directory sibling temp
(`foo.zip.cmdr-tmp-<uuid>`), then atomically renaming it over the original.

- **Temp+rename, not append-in-place.** `zip`'s `ZipWriter::new_append` overwrites the old central directory, so a
  cancel mid-edit corrupts the archive (verified: truncating before the new EOCD yields "Could not find EOCD"; the
  original does NOT survive). Building fresh into a temp and renaming is Cmdr's mandated safe-overwrite and the only
  shape where cancel is genuinely free (abandon the temp, no rollback ledger). The original is byte-for-byte untouched
  until the final rename; a cancel or crash at any earlier point leaves it fully readable.
- **Adding without rewriting: the lean append (`tail.rs`, #258).** An edit that only adds (files, folders, their
  sidecars) keeps every original byte up to the old central directory and writes just the tail, so adding 1 MB to a 2 GB
  zip writes about 1 MB, not 2 GB. The design and its measurements (34x faster locally, the reader matrix) are
  `docs/notes/m-append-spike.md` ("clone + tail-rewrite"). How it runs:
  - The temp (the same sibling a full rewrite uses) starts as a copy-on-write clone of the original
    (`cmdr_fs::clone_file`, APFS `clonefile`), cut at the old central directory's start. Where the filesystem can't
    clone (not APFS, Linux, Windows) it's a byte copy of just those bytes, which on Linux `copy_file_range` may reflink.
    The clone is skipped for an archive with user flags or an ACL: the clone would wear them, and a locked or
    `deny delete` temp could be neither written nor removed. The byte copy then makes a plain temp, and the swap refuses
    a locked archive as before.
  - The new entries go after it through the same `write_new_entries` the full rewrite uses (streamed, dated, sidecars,
    cancel and pause between chunks). The writer's own directory names only them; `tail::finish` reads it back, then
    writes the old directory's records VERBATIM (streamed from the original), the new records, and one end record for
    all, with ZIP64 records when the original had them or a count or offset no longer fits (`write_end`). Then it cuts
    the file there. Old entries keep their offsets, since their bytes didn't move.
  - The result is an ordinary zip: entries contiguous, one directory, no dead bytes. ❌ Not append-past-EOF:
    `ditto -x -k` forward-scans local headers and stops at the old directory, silently dropping everything behind it,
    and a delete by directory rewrite would leave deleted bytes recoverable (verified on macOS 15 with `ditto`, `unzip`,
    Archive Utility, 7-Zip, `jar`, `zip` 8.6, and rc-zip 5.4.1, `docs/notes/m-append-spike.md`, 2026-07-09).
  - The swap is the full rewrite's: metadata carry, `sync_file_data`, atomic rename. A cancel or failure at any point
    leaves the original byte-identical and the temp removed, exactly as before.
  - **Which edits take it** (`tail::only_adds`): something added, no delete, rename, or replaced file, every original
    entry kept under its own name (so no stale sidecar at an add's name), and no new name the archive already holds
    (that one takes the full rewrite, which refuses it as it always did). The planner's refusals (duplicate names,
    entries under a file, uncarriable encryption) run first either way.
  - **Which layouts take it** (`ZipEnd::read`; anything else takes the full rewrite, which normalizes it, so the next
    add is lean): the LAST end record whose comment runs exactly to the file's end (trailing bytes would be cut), a
    single disk, a ZIP64 end record without extensible data, a directory that starts with a central header and ends
    exactly where the end records begin (which also refuses a self-extractor whose offsets don't count its stub, since
    new records would count it), and the `zip` crate agreeing on the directory's start and entry count. An end record
    hidden in the comment fails these checks, so it can't redirect the cut.
  - **Progress counts only what's written**: the new entries and their bytes. The kept entries cost nothing.
  - **`MutationHooks::on_landed`** reports, once per `apply`, `Some(TailRewrite)` for a lean append (the kept length,
    and where the old directory moved) or `None` for a full rewrite. A remote edit uses it to have the server copy the
    original and upload only the tail (`crates/cmdr-operations/src/archive_edit/DETAILS.md` § "Remote edit: the lean
    commit").
  - Unverified on a real desktop: Quick Look and Spotlight on a lean-appended zip (the spike's headless session couldn't
    run either; both read the central directory, like Archive Utility, which passed). Check by hand before relying on
    it.
- **Entry names: write unchanged names as stored.** A zip from a Japanese, Chinese, or Russian Windows tool stores
  Shift-JIS, GBK, or CP866 names without the UTF-8 flag. rc-zip (the reader) detects Shift-JIS; the `zip` crate reads
  every such name as CP437. An entry the edit doesn't rename goes through `raw_copy_file`, which writes its `name_raw()`
  under its own UTF-8 flag; a renamed one gets its new name as flagged UTF-8 via `raw_copy_file_rename`. Upstream
  9.0.1's `raw_copy_file` re-encoded the CP437 reading as flagged UTF-8, garbling every non-ASCII name on any edit
  (#514); upstream fixed it in 9.1.0 (`zip-rs/zip2` #1124). Pinned by `mutator_raw_names_test.rs`. Which entry an edit
  means is a question of its own: § "Which entry an edit picks".
- **Known limit: a kept entry's COMMENT re-encodes as UTF-8.** The `zip` reader keeps no raw comment bytes, so a raw
  copy writes the decoded text, and a non-ASCII CP437 comment under a clear UTF-8 flag reads back garbled. Entry
  comments are rare. `zip` 9.6.0 exposes the stored bytes (`ZipFile::comment_raw`, `zip-rs/zip2` #1289), the way to
  close this (verified on `zip` 9.5.1, `raw_copy_options` copies `file.comment()`, 2026-11-17).
- **Retained entries copy verbatim** via `raw_copy_file` / `raw_copy_file_rename` (no decompress/recompress), extra
  fields included. ❗ That's why `zip` carries its `unreserved` feature: without it, the writer refuses any entry with
  an extra-field ID it reserves but doesn't model, and `ditto` (Finder's Compress) writes one, Info-ZIP's `0x5855`, so
  every rename or delete inside a Finder-made zip would fail (verified on `zip` 9.0.1, `write.rs` `start_entry`,
  2026-10-12; pinned by `mutator_apple_double_test.rs`, which edits a `ditto` fixture). Only added files stream-compress
  (chunked, never whole-buffered — the add chunk is also the pause/cancel granularity mid-file). An added file carries
  its SOURCE's modification time into the entry (`add_entry_options`); a new folder and an in-memory file carry the
  write time.
- **Every new entry's time is written twice, by `with_entry_mtime`** (the one place, which the host's fresh-ZIP producer
  calls too, so the two writers can't drift apart again):
  - The header's MS-DOS date and time, decomposed in LOCAL time. The field carries no zone and every tool (`unzip -l`,
    Finder, Explorer) shows it as wall-clock time, so a UTC decompose reads hours off: a file modified at 09:44 in UTC+2
    listed as 07:44. 2-second granularity, 1980–2107; outside that it stays at the format's zero.
  - The Info-ZIP extended-timestamp extra field (`UT`, `0x5455`), the exact UTC second, in the local header and the
    central directory. Tools prefer it over the DOS field, and so does `rc-zip`, our reader, which is what keeps an
    mtime stable across write-then-reparse in any zone. Written when the time fits the field's signed 32 bits
    (1970–2038).
  - A time past year 9999 (an SMB FILETIME reaches 30,828) writes neither field: jiff can't place it, and both fields
    stop far earlier anyway.
  - ❗ `SimpleFileOptions::default()` dates an entry 1980-01-01: `zip`'s "now" default needs its `time` feature, which
    this workspace doesn't enable (verified on `zip` 8.6.0, `DateTime::default_for_write`, 2026-09-30). ❌ Never hand
    `start_file` / `add_directory` bare default options.
  - The read side takes a DOS-only entry as the writer's wall clock in the reader's zone (`../read/DETAILS.md` § "Entry
    times"). Entries an older Cmdr wrote (UTC DOS, no `UT`) therefore list off by the reader's offset, an accepted
    shift.
- **The archive, its temp, and every local source open through `cmdr_fs::disk`**, ❌ never `std::fs` (`clippy.toml`
  refuses it): the caller holds plain native paths, and Windows opens a plain `notes.` as its neighbor `notes`
  (`crates/cmdr-fs/DETAILS.md` § "Names Win32 rewrites"). A move into a zip deletes its originals once the edit lands,
  so packing the neighbor loses the file for good, and a zip in a folder `new.` would edit the one in `new`. Pinned by
  `crates/cmdr-operations/src/archive_edit/windows_literal_name_tests.rs`.
- **Compression level applies to ADDED entries only.** `add_entry_options` sets the deflate level from
  `Changeset::compression_level` on each newly added entry; retained entries are raw-copied and keep their original
  compression untouched. `None` (the default) means the `zip` crate default, level 6 — so an unset level is byte-stable
  with pre-setting behavior. The level is set once per edit, sourced from the user's `behavior.archiveCompressionLevel`
  setting and threaded in via the operation config (see `crates/cmdr-operations/src/archive_edit/DETAILS.md`). The level
  is **clamped to 1..=9** inside `add_entry_options`: `zip`'s `get_compressor` returns
  `UnsupportedArchive("Unsupported compression level")` for an out-of-range Deflated level at the FIRST entry write (it
  does NOT clamp), which would fail the whole edit — so a bad config value or an MCP `set_setting` with a wild number is
  clamped, never propagated. Pinned by `add_entry_options_applies_and_clamps_the_compression_level` (unit) and the
  `compress_tests.rs` level cases (level 9 beats level 1; default None equals explicit 6; out-of-range clamps instead of
  failing).
- **Metadata preservation (the archive FILE, not the entries).** A rewrite yields a fresh inode, so the original
  `.zip`'s metadata goes through the shared helper (`crates/cmdr-fs/DETAILS.md` § "`metadata`: what a copy keeps, and
  when it goes on"): the temp's flush first (`cmdr_fs::durable::sync_file_data`), then xattrs, mode, and birth + mtime
  in one call on its fd, then the ACL and user flags on the archive after the swap. **The mtime is the EDIT time, not
  the original's** (birth stays the original's): the contents changed, so "Date Modified" must say so, the way a
  folder's does when you add to it, and a size + mtime backup check (rsync's default) mustn't skip a changed zip whose
  size happens to match. It's still set explicitly in that one call, so a share's close can't restamp it. Flush first
  and through that helper: on a Finder-mounted SMB share, std's `sync_all` (`F_FULLFSYNC`) answers `ENOTSUP`, which
  failed every edit there, and dates set before the flush lose the mtime to the server's close (verified against the
  Docker Samba guest share via `mount_smbfs`, macOS 27.0, 2026-10-12; no automated cell, since no lane mounts a share
  for this crate). xattrs include Finder tags, quarantine, and `com.apple.FinderInfo` VERBATIM (a faithful copy that
  keeps the custom-icon flag, so the `tags.rs` FinderInfo gotcha doesn't apply). On Windows the archive's other streams
  go along too, its download mark among them (`cmdr_fs::extra_streams::carry_other_streams`). Best-effort: metadata loss
  never fails a data-safe edit. `copyfile(COPYFILE_STAT)` never set birth on a non-clone copy, so this is what keeps it
  (`mutator_test.rs::archive_file_metadata`, which also pins the edit-time mtime).
- **Entries' xattrs ride AppleDouble sidecars, the shape Finder's Compress writes** (`__MACOSX/<parent>/._<name>`, codec
  in `../apple_double.rs`). An added local file's sidecar is read off the fd the add already holds
  (`local_file_sidecar`), a sourced mkdir's off its local folder (`Changeset::mkdir_sources`, `local_folder_sidecar`),
  and either is written right after its item, dated like it. ONLY when the source carries an xattr worth keeping
  (David's call, so an ordinary zip stays clean for Windows users): provenance, quarantine, the last-used date
  (`com.apple.lastuseddate#PS`, on most opened files), and an all-zero FinderInfo aren't, and cost one name-only
  `flistxattr`. A blank resource fork and Windows' mark of the web aren't either. A written sidecar carries the
  quarantine and the last-used date too. What a DELETE of the original asks is narrower (`would_be_missed`,
  `crates/cmdr-operations/src/delete/DETAILS.md` § "Originals a compress packed"). macOS only. The host's fresh-ZIP
  producer calls the same two functions. Never into a document (§ Documents). Each sidecar written is handed to
  `MutationHooks::on_sidecar`, so a move that then deletes its originals knows what the zip got of each.
- **A resource fork is read through `cmdr_fs::metadata`'s strict readers**, ❌ never the `xattr` crate: that hands back
  the first 4 KiB of a longer fork as if it were all of it, so every zip lost the rest (found 2026-12-23, macOS 27.2).
- **Every delete and rename takes the item's sidecars along** (`pick.rs`): its own and, for a folder, every one under
  `__MACOSX/<folder>/`, however each is spelled. So F8, F2, and a move OUT of a zip leave no orphan. Every add and
  sourced mkdir also drops any sidecar already at its name: the new item writes its own or has none, and two entries at
  one name make the `zip` writer fail the whole edit. Sidecars never count toward `entries_changed`.
- **A Locked or `deny delete` archive can't be edited.** The swap replaces the original, which means removing it, and
  `uchg` refuses that (`EPERM`) as does the ACL (`EACCES`). Both guard the very file the edit would remove, so the edit
  refuses and the original stays byte-identical. The temp never wears the ACL, so its cleanup can remove it.
- **Encrypted entries: a kept one raw-copies and still decrypts with its password (#592).** An edit never needs an
  encrypted entry's plaintext: a kept entry, renamed or not, is a raw copy, and an overwrite deletes it. So the copy
  only has to keep what a reader decrypts with, and `zip` 9.5.1 makes it (Cmdr's fix, upstreamed as `zip-rs/zip2`
  #1288):
  - ZipCrypto: the 12-byte encryption header sits in the stored bytes. The copy keeps bit 0 (encrypted) and bit 3 (data
    descriptor), and writes a descriptor after the bytes when bit 3 is set. Bit 3 is load-bearing: it picks the
    password's check byte, the DOS time's high byte under it (Info-ZIP's `zip -e` shape) and the CRC's without. Before
    9.5.1, upstream dropped both bits, so the entry read back as ciphertext-as-plaintext, and keeping bit 0 alone would
    fail every Info-ZIP zip's password check. The CRC and DOS time ride the options as before.
  - WinZip AES (AE-1/AE-2): the salt, verifier, and MAC sit in the stored bytes, and `ZipFile::options()` already
    carries the mode and vendor version, from which the writer writes the `0x9901` extra field and method 99. The
    crate's `raw_copy_options` skips the stored field, so it isn't written twice (pinned by `aes_extra_field_count` in
    `mutator_encrypted_test.rs`).
  - A bit-3 ZipCrypto entry's check byte is its DOS time's, so a raw copy that changed the time (`raw_copy_file_touch`)
    would break the password; Cmdr never touches.
  - Neither scheme binds the entry's name, so a rename is safe too.
  - Still refused (`EncryptedEntryRetained`, before any temp exists; `plan.rs` `carries_its_encryption`): PKWARE Strong
    Encryption (bit 6) and masked headers (bit 13), whose state the `zip` crate doesn't model, and a bit-3 ZipCrypto
    entry whose DOS time the crate couldn't parse (it keeps none to write back, so the check byte would break). Deleting
    such an entry works. The host maps the refusal to `WriteOperationError::ArchiveEncryptedEntry`.
- **The rewrite keeps the archive's own shape, not just its entries** (#542, pinned by `mutator_archive_shape_test.rs`):
  - The archive comment, set raw from `src.comment()`. A fresh `ZipWriter` writes none.
  - Every byte ahead of the first local header (a self-extractor stub, or whatever a tool prepended): `plan.rs`'s
    `leading_bytes_len` measures it, `copy_prefix` writes it to the temp first, and the writer starts at its end. The
    writer records offsets from the start of the FILE, so the result has absolute offsets, the shape `zip -A` gives a
    self-extractor, which `unzip`, rc-zip, and the `zip` crate all read.
  - A symlinked archive: `apply` canonicalizes the path first, so the temp is minted beside the real file and the rename
    replaces it. Renaming over the link swapped the link for a regular file holding the edit, and left the real archive
    unedited.
- **Decision: refuse an archive with a duplicate entry name (`DuplicateEntryName`).** The `zip` crate keys entries by
  raw name in an `IndexMap` and folds a duplicate into one slot (the later one's data), and the rewrite copies through
  it, so the earlier copy would silently vanish. `plan.rs`'s `refuse_a_folded_duplicate` refuses, before any temp
  exists, when the `zip` crate's `has_duplicate_names()` says its central-directory record count exceeds its entry
  count. Gotcha: comparing against rc-zip's record count instead missed every fold in a zip rc-zip can't parse (the
  planner then has no names), so the count must come from the `zip` crate itself. rc-zip's names only say WHICH name;
  without them the refusal carries `name: None` and the FE words it without one. Preserving both would need the `zip`
  crate's reader AND writer to stop keying by name, a structural patch (upstream `zip-rs/zip2` #841 asks for the reader
  half), so refusal is the answer until upstream moves. The host maps it to
  `WriteOperationError::ArchiveDuplicateEntryName`.
- **Decision: refuse an edit after which something would be in the zip and nowhere to be seen**
  (`plan.rs::refuse_what_wouldnt_show`, before any temp exists). It walks what the edit leaves, in the order it's
  written, the way the reader's tree fills up: of a file and a folder at one path the first wins, the last of two files.
  Then everything the edit writes has to show, everything that showed and stays has to show still, and a new file may
  not land on one that's out of sight. What was out of sight may stay there, so a zip that holds such an entry stays
  editable.
  - `EntryUnderFile`: `notes/a.txt` beside a file `notes` is in no list. The host's copy-into planner asks about that
    clash first, so this is the backstop. The host maps it to `WriteOperationError::ArchiveEntryUnderFile`.
  - `DuplicateEntryName`: two files at one path, the later one new. A macOS file `a\b.txt` copied in beside `a/b.txt`
    would take that one out of the list.
  - ❗ The order decides, ❌ never the names alone. Of `a/x` and then a file `a`, the list shows the folder, so new
    items in it are fine; a rule that asked only whether the zip has a file `a` refused each of them, and told the
    person that `a` is a file.
  - An entry is a folder by its trailing slash or its recorded mode (Unix `S_IFDIR` or the DOS directory bit), as the
    reader decides, so a slashless folder entry never reads as a file.
- **Decision: refuse to write a name the reader refuses** (`EntryNameRefused`,
  `plan.rs::refuse_a_name_nobody_would_see`): one that climbs out once `\` counts as a separator (a macOS
  `..\notes.txt`), or is over 256 folders deep. It would be in the zip and in no list, and a move would have removed its
  original. The host maps it to `WriteOperationError::ArchiveEntryNameRefused`, a compress's refusal for the same names.
  Pinned with the rule above by `mutator_out_of_sight_test.rs`.
- **Leftover policy — no startup reaper.** A leftover `foo.zip.cmdr-tmp-*` is always an ABANDONED build (the original is
  intact), so it's harmless. `apply` reaps siblings of the target at the START of the next edit of that archive (before
  building its own fresh-uuid temp), which is sufficient; a cancel/error removes its own temp immediately via an RAII
  guard. It matches by `cmdr_fs::staging::temp_sibling_prefix`, the mint's own prefix, so a temp whose name was
  shortened to fit is matched too. This LOCAL reap has no age gate, and ❗ spares a temp somebody still writes
  (`is_staging_temp_in_flight`): edits of one zip take turns (`ZipTurns` in `cmdr-operations`), but a copy or a compress
  that replaces the zip can run beside one, and its temp has the same shape. A REMOTE archive edit leaves its leftover
  on the SHARE (a crash after upload, before swap), not on the local scratch copy this `apply` reaps; that leftover is
  reaped by an age-gated mirror of this reap on the REMOTE parent at the next edit of the same archive — see
  `crates/cmdr-operations/src/archive_edit/remote.rs` (`reap_remote_temps`) and
  `crates/cmdr-operations/src/archive_edit/DETAILS.md` § "Remote edit" for why the remote side needs the age gate.
- **Deletes/renames reshape the retained set.** A delete drops a file or a whole subtree (component-wise match, so `foo`
  never catches `foobar`); a rename rewrites a subtree's prefix. `plan.rs` asks `Picks::fate` per original entry in one
  pass; deletes win over renames.
- **`Changeset::deletes_spare_hidden` (a move out) takes only what the reader's TREE shows.** An entry the tree hides
  (quarantined for `..` or depth, a file under a file, a file at a folder's path, the earlier of two files at one path)
  never extracted, so it stays. Without the flag (F8, a folder an Overwrite replaces) a FOLDER delete takes hidden
  entries too, by their cleaned names, less what the next rule keeps.
- **Decision: no edit ever deletes, replaces, or renames a file the pane counts as not listed**
  (`ArchiveIndex::leaves_out`, `pick.rs`'s `Seen::left_out`): one whose name the reader refuses (`..`, no name, 257
  folders deep), one beneath a file or at a folder's path, and a real file in `__MACOSX`. **Why**: the pane has said
  that such files exist, and not where they are, so someone who deletes `dir` can't know that one goes with it, and it
  may be the only copy (#2240). It keeps its stored name, its bytes, and its sidecar.
  - What the deleted or renamed folder blocked shows afterwards, so `dir` can still be there after an F8 of `dir`, with
    the file nobody could see in it. That's the point: now they can.
  - A FILE replacing such a folder would hide it again, or meet it at its own name, so that edit is refused
    (`EntryUnderFile`, `DuplicateEntryName`). A refused name has no place in the tree, so it's never a clash.
  - It holds for what goes along with a FOLDER. A file somebody picked by its own path goes even where the list hides
    it, which takes a copy-into whose folder replaces the file above it: the planner showed that view and asked.
  - An older version of a file under another spelling (`dir//a.txt`) isn't counted, and goes with its folder.
  - Pinned by `every_edit_keeps_the_entries_whose_names_the_reader_refuses` and
    `an_edit_of_a_folder_leaves_every_file_the_pane_didnt_show`, and on random zips by `mutator_random_zips_test.rs`.
- **Decision: a delete or Overwrite of a FILE takes that entry alone, ❌ never what's stored beneath it.** A file holds
  nothing, so an entry named under one is one every reader hides (a hand-made or damaged zip), and a raw-subtree delete
  would remove it without anyone having seen it. `Picks::find` asks the reader's tree whether each `deletes` target is a
  file or a folder (an unreadable tree stops the edit, `OpenOriginal`). After an F8 or a move out, what the file hid
  shows as a folder of that name. A folder replacing the file shows those entries (they merge like any folder's
  contents; the planner plans against that view, `ArchiveIndex::zip_without_files`), and a file replacing it keeps them
  exactly as hidden as they were: `refuse_what_wouldnt_show` lets kept entries beneath a replaced name through, since
  the edit makes nothing newly unseen. The replaced file's own sidecar goes; the sidecars of what it hid stay with their
  entries. Pinned by `mutator_archive_shape_test.rs` (`a_folder_replacing_a_file_keeps_the_entries_hidden_under_it`,
  `deleting_a_file_keeps_the_entries_hidden_under_it`, and their siblings), end to end by `cmdr-operations`'
  `copy_into_clash_tests.rs` (#591).

## Which entry an edit picks

A person picks a row of the list, and the list isn't the zip's stored names. The reader cuts at `\` as well as `/` (some
Windows tools store `dir\a.txt`; older .NET versions did), drops `.` and empty parts, decodes legacy code pages, and
shows one row where two entries land on one path. Matching stored names therefore missed: a delete in a `\` zip finished
as if all went well and changed nothing, an Overwrite left the old file behind the new one, and with `dir/a.txt` and
`dir\a.txt` in one zip a delete took the one nobody saw (#2379).

- **The lookup is the reader's own tree** (`pick.rs`, over `read::zip_listing`: one parse, the tree plus every entry
  with the path it shows at). A picked FILE is one entry, by its place in the central directory (`ZipHandle::ordinal`).
  A picked FOLDER is every entry shown at or under it, plus, unless `deletes_spare_hidden`, the hidden ones whose
  cleaned name (`read::cleaned_entry_name`) is, less the files the pane counts as not listed. Where the tree puts an
  entry is the index's business alone, so a change there (a numbered row for a clash, say) needs none here.
- **The `zip` crate's entries pair with the reader's by local header offset** (`ByHeaderOffset`), the one thing both
  agree on even behind an SFX stub; the ordinal alone shifts when `zip` folds a duplicate name. Entries sharing an
  offset (a hostile zip can point two central records at one local header) pair in directory order: by offset alone both
  took the later name, so deleting one took its twin and deleting the other took nothing.
- **Decision: a pick that isn't there refuses the whole edit (`EntryNotFound`), even when the others are.** The zip
  isn't what the person was looking at, so nothing about the rest is certain either, and one untouched zip is easier to
  understand than a half-done edit. The host maps it to `WriteOperationError::ArchiveEntryNotFound` and has the panes
  read the zip again. `Picks::check_all_met` holds the writer to it too: a pick with no entry on the `zip` crate's side
  fails the edit.
- **A file hidden at the picked one's path stays, and shows once that one is gone.** Nobody saw it, so nobody picked it.
  It keeps its own sidecar: the picked one takes only the sidecar the tree paired it with (`zip_sidecar_of`).
- **An Overwrite's new file goes into the replaced one's place in the entry order** (`Replacement::before`), so it shows
  exactly as that one did. ❌ Not behind the kept entries: of a file and a folder at one path the first wins, so behind
  an entry stored beneath its name (`notes/hidden.txt`) the new `notes` showed nowhere, while a move into the zip had
  already removed the original. The archive-root `mimetype` still goes first.
- **It takes the plain `/` name, unless a hidden file has it.** No two entries can share a stored name here, so the new
  file then takes the replaced one's name (`plan.rs::name_replacements`), and the hidden one is as hidden as it was. A
  FOLDER replacing such a file is refused (`DuplicateEntryName`), since the hidden file would outrank it, and so are the
  archive-root `mimetype` and a folder whose own entry that file hid. The hidden file's sidecar does go in an Overwrite:
  the tree reads the last sidecar at a path, so it would dress the new file in the hidden one's xattrs.
- **An edit that would let a hidden file hide a folder's items is refused** (`EntryUnderFile`,
  `plan.rs::refuse_what_wouldnt_show`). Of `dir/a.txt`, a file `dir`, and `dir/b.txt`, the list shows the folder with
  both. With `dir/a.txt` gone the file comes first, and `dir/b.txt`, which nobody picked, would vanish from every list.
- **A rename clears the sidecars left behind at its new name**, as an add does: nothing is listed there, so they lost
  their item, and the renamed one would wear them, or fail the edit when it brings its own.
- **A rename changes the parts that differ and nothing else** (`read::renamed_entry_name`): `dir\a.txt` becomes
  `new\a.txt`. So two spellings of one path stay two names under a renamed folder, and a `\` zip stays one.
- **A path under a replaced file is looked up with that file gone**, since the copy-into planner plans against that view
  (`ArchiveIndex::zip_without_files`). ❌ Not under a deleted one: nobody saw what's beneath it.
- **Cost** (100,000 stored entries, 4-core Linux VM, tmpfs, release build, medians, 2026-12-23): deleting a file 1.4 s
  (1.5 to 1.8 s by names), moving one out 1.4 s (2.3 to 2.6 s), deleting 2,000 files 1.5 s (4.4 s; the old match
  compared every entry with every pick). Renaming or overwriting one file takes 1.4 to 1.5 s, about 0.2 s more than
  before: those two never read the tree until they had to. An edit that only adds still reads no tree.

Pinned by `mutator_backslash_test.rs` (every pair of spellings in both orders, each result read by `unzip -t` and
Python's `zipfile`), by `mutator_random_zips_test.rs` (random edits of random zips against a model of what a reader
shows and of what the edit has to make of the zip, entry for entry; a refusal has to have a reason in the model too).
`CMDR_RANDOM_ZIPS=20000 cargo test -p cmdr-archive --lib random_edit` tries that many zips per test instead of 100,
worth a run after any change to `pick.rs` or `plan.rs`. End to end by `cmdr-operations`' `backslash_zip_tests.rs`.

## Another app saves the zip during an edit

A sync app or a colleague can save the zip while an edit runs. Theirs stays, byte for byte, the build goes, and the edit
ends with `ChangedMeanwhile` (#2437).

- **One handle** (`original.rs`, `HeldZip`): the edit reads all of the zip through one handle, the `zip` crate, rc-zip,
  the stub ahead of the entries, the kept bytes, the old directory, and the metadata alike. So a file put at the name
  can't get mixed in, and the open handle keeps its node's number from being reused. ❗ The readers share ONE position:
  each seeks before it reads, and none stops half way through while another runs. Not positioned-io's
  `RandomAccessFile`, whose random-access hint on Linux would slow the big sequential copies.
- **A host that plans first opens first**: `OriginalZip::open`, then the plan, then `apply_to`. A plan can wait hours
  for the person's answer about a clash, which is about an entry of the zip as it was. On macOS and Linux the zip stays
  open all that time; on Windows only how it looked is kept (`OriginalZip::pinned`), and `apply_to` looks before its
  first read, since an open file there can refuse the other app's save.
- **The look** (`ensure_unchanged`): the node's number, the size, and the date of what a new open at the path finds,
  compared with the handle's at the start. ❗ The one that counts is the last thing before the rename. The lean append
  looks once more before its first new byte: `clonefile` goes by path, so it may have cloned the other app's file.
- **"Can't tell" is a change** (`Verdict`): nothing at the name, a link there, an open that fails, a date that can't be
  read, or a number no longer given. No number to begin with leaves it to size and date.
- **A number that changes by itself decides nothing** (`ZipLook::keep_a_steady_number`): the zip is opened twice to
  begin with, and a disk that numbers it anew each time leaves it to size and date. No such disk is known; without this
  one would refuse every edit.
- **A date given back coarser is the same date** (`is_one_date`), since an app that syncs a folder may put the date its
  server keeps on a file it uploaded, maybe right after Cmdr's own last edit. Ticks: 100 ns, 1 µs, 1 ms, one second, and
  FAT's two. Two whole seconds are never one, so a disk that keeps only those still tells a save a second later.
- **A failed build looks too**: a zip saved in place reads as damaged or cut short half way through, and the truth is
  that it changed. ❗ Only a proven change speaks over the build's own failure: with a drive pulled out, the disk can't
  tell, and the drive is the reason.
- **An edit that needs no rewrite** and still lets originals go asks by itself (`OriginalZip::ensure_unchanged`).

**The lean append never writes into the zip itself**: it builds in the temp like the full rewrite, so the one look
before the rename covers both, and no save can leave a zip half Cmdr's.

What it can't see:

- **A save between the look and the rename** is lost. No filesystem renames "only if it's still that file", so nothing
  but closing the zip goes between the two calls (`HeldZip::into_unchanged_path`). That close can't go: `std`'s rename
  onto an open file works through Windows' POSIX renames, which NTFS has and FAT, exFAT, and network drives don't (from
  Microsoft's docs and `std`'s source, not tried on such a drive), so an open handle would refuse Cmdr's own swap there.
- **An app that keeps writing into the zip it opened before the swap** writes on into the replaced file.
- **A save in place that keeps the size and lands on the same date**: a tool that puts the old date back (or a coarser
  one), or a second save within one tick of the disk's clock (two seconds on FAT). Its bytes may be half read by then,
  so this is the one way left to a damaged entry. The change time isn't asked, since a tag or a permission set meanwhile
  moves it too, and those are kept.
- **On Windows, a save by an app that still holds the zip open** may show its new date only once it closes it. The size
  shows at once.

On Windows an app that opened the zip without sharing makes the look or the swap fail, which leaves its zip there too.
The other way round, Cmdr's handle shares everything, and still stands in the way of an app that wants the zip to itself
or renames onto it: that app's save is refused while Cmdr builds and lands the new zip, ❌ not while a plan waits for an
answer.

Pinned by `mutator_changed_meanwhile_test.rs`: both edit shapes, a save at every step the hooks name, shorter, longer,
and the same size, renamed over the zip and written in place.

## A file edited in the person's own app

`Changeset::edited` says that the added files are files of this zip coming back with new content, so only the content is
new. A replaced one goes into its place as in any Overwrite, and beyond that:

- **Its `__MACOSX` sidecar stays** (`pick.rs`), where an Overwrite drops it with the file it described. The local copy's
  own xattrs stay out: they're an editor's, and the download mark.
- **A stored entry stays stored.** Some readers want it (an app package's resources). Every other method becomes
  Deflate, the one the crate always has.
- **`Changeset::modes`** gives an added file its permission bits, which the host reads off the entry it replaces.
- **`MutationHooks::check_built`** shows the host the finished zip before the swap, so it can read the saved entry's
  checksum and date from it, and turn down a zip that doesn't show it.

`ArchiveIndex::zip_crc32` is what the host tells two versions of an entry apart by. It answers `None` for an encrypted
one: WinZip AE-2 stores no checksum.

Pinned by `mutator_edited_file_test.rs`.

## Documents

A document container or app package (`ArchiveFormat::Ooxml`: `.docx`, `.epub`, `.jar`, …) is a zip, and editable like
one ([#1736](https://github.com/getcmdr/cmdr/issues/1736); why, and what an edit costs a signed package:
`../../DETAILS.md` § "Document containers are zips you can edit"). Two rules keep an edited one a document:

- **The archive-root `mimetype` is entry 0, STORED, with no extra field, and holds its exact bytes.** OCF requires it of
  an EPUB and ODF of an OpenDocument file; a strict reader sniffs the first 58 bytes of the file. A KEPT one needs no
  code: the full rewrite raw-copies kept entries in their original order (name bytes, method, and extra field as
  stored), and the lean append writes only behind the old entries. A WRITTEN one (an Overwrite, a re-add after a delete)
  goes through `write_leading_mimetype`, ahead of every kept entry: stored, dated by the DOS field alone (❌ never
  `with_entry_mtime`, whose `UT` field is an extra field), no sidecar. `tail::only_adds` sends any such add to the full
  rewrite, since an append can't put anything first. The rule follows the entry name, not the format: an `.odt` the
  person added as an extension registers as `Zip` and needs it just the same, and a plain zip doesn't care where its
  `mimetype` sits.
- **No `__MACOSX` sidecar goes in.** `Changeset::document` (the host sets it from the archive's name,
  `archive_edit::routing::is_document_container`) turns off both sidecar writes in `write_new_entries`. A sidecar folder
  is a stray part to Word, an EPUB reader, or the JVM. Deletes and renames still take an item's sidecar along, so one a
  Finder-made document already holds goes with its item.

## Testing

`mutator_tail_test.rs` pins the lean append through `apply`: the original's bytes kept and its directory copied
verbatim, successive adds leaving one directory, every non-add and every untrusted layout taking the full rewrite,
cancel and a failed source leaving the original, the comment, data-descriptor and ZIP64-extra entries, crossing 65,535
entries into ZIP64 end records, a read-only archive, and an Info-ZIP archive. `tail_test.rs` pins `ZipEnd::read` and
`write_end`: each field at its classic limit, a pseudo-random sweep past 4 GB through sparse files, and the layouts it
refuses. `mutator_test.rs` is the red-first TDD anchor for every data-safety property: round-trips
(add/delete/rename/mkdir/mkfile verified via our reader AND external `unzip -t`),
cancel-midway-leaves-the-original-intact-with-no-temp, a leftover temp reaped on the next edit, the merge invariant (a
delete keeps siblings' raw compressed bytes byte-identical), metadata (mode/mtime/xattr) survival,
pause-parks-mid-add-then-completes-on-resume. `mutator_encrypted_test.rs` pins encrypted entries for ZipCrypto (both
check-byte shapes, plus a real `zip -e` archive where the tool exists), AES-128, and AES-256: every stored fact
byte-identical, decrypting through the `zip` crate and `unzip -P`, and the refusals. `mutator_raw_names_test.rs` pins
the entry-name rules: a Shift-JIS name and an unflagged UTF-8 one keep their bytes and flags through an edit, and a
delete or rename finds a Shift-JIS entry by its shown name. `mutator_archive_shape_test.rs` pins the archive-level
shape: the comment, a self-extractor prefix, a symlinked archive, the duplicate-name refusal, two names sharing one
local header each deleting alone, and the entry-under-a-file refusal. `mutator_document_test.rs` pins § Documents'
`mimetype` rule through every edit shape (lean add, mkdir, delete, rename, overwrite of a chapter and of `mimetype`
itself, a re-add), reading the raw local and central headers; `mutator_apple_double_test.rs` the no-sidecar rule
(macOS).
`crates/cmdr-operations/src/archive_edit/routing_tests.rs::ensure_zip_writable_allows_zip_and_refuses_read_only_formats`
pins the non-zip-refuses-typed matrix, and `ensure_zip_writable_admits_every_document_container` the documents.
