# `cmdr-fs` details

## Why the crate exists

`file_system/` sat on both sides of a cycle: the index subsystems referenced it (~70 `crate::file_system` refs), and
`file_system/*` referenced them back. A crate can't be carved out of one end of a cycle, so the shared vocabulary had to
become its own thing that both ends depend on and neither owns.

The boundary is enforceable rather than aspirational: nothing here can reach `tauri`, the index, or a real-storage
backend, because none of them are in the dependency graph. That's the property the whole extraction rests on, so treat
"just add a small dependency" as a design change, not a convenience.

## Module map

`CLAUDE.md` carries the must-knows; this is where each file sits. Why each one belongs here rather than in the app is
the next section.

- `volume/`: the `Volume` trait and its types; `connection.rs` (the REMOTE vocabulary: `ConnectionState`,
  `DeviceReadiness`, `BackendKind`, `SignInShape`, and `DeviceUnavailableReason`); `off_switch.rs` (`OffSwitch`, the
  app's weak hold on a session, for closing it when a person switches the connection off); `ids` + `canonical_root` +
  `mtp_ids` (the ID funnel and double-mount collapse); `published_locations` (the switcher list's dedupe both platforms
  share, where a favorite never claims a volume's path); `location.rs` (`LocationInfo`, one row of that list, and
  `LocationCategory`) and `favorite_target.rs` (`FavoriteTarget` and its parts, where a favorite row points: here
  because the row carries it; ❗ both files' doc comments reach `bindings.ts`); `smb_mount_source` (the
  `user:password@host:port` split both platforms' SMB mount-source parsers share, bracketed IPv6 included);
  `windows_volume_ids`, `windows_device_change`, and `windows_eject` (Windows' drive ids, what a `WM_DEVICECHANGE` says
  plus the drive table's diff, and which drives eject by which route, pure so every OS tests them); `capabilities.rs`;
  `share_link.rs` (`ShareLink`, a URL that's a credential and so prints nothing in `Debug`, and `ShareLinkExpiry`);
  `entry_kind.rs` (`File` / `Directory` / `Symlink`, the answer `Volume::entry_kind` gives, a link reported as the link,
  where `is_directory` may follow it); `content_compare.rs` (`compare_files`: two files on any two volumes, byte for
  byte, § "Comparing two files' contents"); `child_name.rs` (`ChildName`, a listed name proven to be one plain path
  component, the only way a source listing's name may join a destination path; a refusal is `VolumeError::InvalidName`.
  Why and who calls it: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Listed names are untrusted");
  `transport_fault.rs` (`VolumeError::transport_fault`: the ONE answer to "did the link fail, or did the other end say
  no?", an exhaustive match plus `OsErrorClass::is_transport`, which the write engine's retry, outage wait, and local
  error mapping all ask; `crates/cmdr-operations/src/transfer/DETAILS.md` § "Retrying one FILE"); `server_side.rs`
  (`RenameWork`, `SubtreeTally`, `ServerCopyProgress`: work a server does on its own, § "Server-side work"); `routed.rs`
  (`ResolvedVolume`, `RoutedKind`, `FolderRoutes`: what the app's `VolumeManager::resolve` answers, here so the listing
  engine reads it without the app); `password_locked.rs` (`PasswordLocked`, `UnlockOutcome`: the one unlock seam for
  every locked container, reached through `Volume::as_password_locked`, cancel-safe by contract); `locked_container.rs`
  (`LockedContainer`: which kind asked, a leaf both `error.rs` and `password_locked.rs` read, so neither depends on the
  other and `module-cycles` stays at zero); `retirement.rs` (how background work learns it stopped being the live
  volume); `connection_cell.rs` (a backend's connection state packed with its session generation, § "Three questions a
  remote volume gets asked"); `channel_stream.rs` (a network backend's read path, consumer half); `scan_boundary.rs` +
  `scan_stop.rs` + `scan_recorder.rs` (the one seam a copy scan touches per entry: counts, Cancel, Pause, and the
  transfer tree's recorder); `unreadable_folders.rs` (what a scan may go on without); `scan_listing_clock.rs` (an index
  walk's per-listing wedge timer, which a backend pauses while it parks the listing by its own choice); `scan_walk.rs`,
  `mkdir_all.rs`, `patching.rs`, and `secret_store.rs` (the bodies a stat-and-listing backend gets for free);
  `descent.rs` and `link_walk.rs` (whether a walk goes into a folder it listed, § "A walk never loops through a link it
  can't see"); `listing_progress.rs` (`report_while`: a long listing's running count sampled on a timer from the async
  side that owns `on_progress`, which can't ride into the blocking reader); `http_session.rs` (the HTTP backends' shared
  connection lifecycle, § "The HTTP backends' connection lifecycle"); `liveness.rs` (their silence watch, which tells a
  server gone silent from one that's only slow: `crates/cmdr-webdav/DETAILS.md` § "Silent or slow") and `tls.rs` (their
  connect probes' TLS-refusal test, by the typed `io::ErrorKind`); `app_paths.rs` (whether an app path sits under a
  volume root, segment-wise, and rebasing it onto a moved root); `listed_once.rs` (which rows of a listing no path
  reaches, § "Two Unicode forms of one name"); `remote_paths.rs` (a server tree's `<scheme>://user@host:port` app
  spelling, and the ONE translation); `path_grammar/` (the app-path grammar as TEXT, the frontend twin's: the `/`,
  `C:/`, and `//server/share/` roots and the string helpers, `..` resolved lexically as they always were; its module doc
  is canonical; `host_app_path`, the Windows walker's, index's, and trash's crossing, swaps separators over UTF-16
  units, so an unpaired surrogate survives, ❌ never `to_string_lossy`); the path pins beside it
  (`path_arithmetic_pin_test.rs` over the case table's `arithmetic` rows, `path_helper_pin_test.rs`,
  `path_order_pin_test.rs`, and `list_alloc_ceiling_test.rs`) hold the macOS and Linux answers the typed app path must
  keep, ❌ never edited to green a change; `friendly_error/` (typed, word-free classification); `usb_speed.rs` (❗ its
  doc comment reaches `bindings.ts`); `in_memory.rs` (the store; `in_memory/knobs.rs` bends its answers,
  `in_memory/volume_impl.rs` is its `impl Volume`; `src/volume/in_memory/keys.rs` the store's keys, § "App paths";
  `src/volume/in_memory/imports.rs` its door for outside bytes, the browser demo's dropped files, stored as real bytes
  beside the synthetic ones, no clobber, each door with an app-path `_at` twin, plus the `testing`-only
  `replace_file_from_outside`, another client changing a file in place; `src/volume/in_memory/held_image.rs`, `testing`
  only, everything the store holds at one moment, to build another from); `conformance.rs` (+
  `conformance/directory_creation.rs`, the three `create_directory_all` promises, and
  `conformance/modification_date.rs`, the two date ones, `src/volume/conformance/xattrs.rs`, the xattr one, and
  `src/volume/conformance/link_landing.rs`, what `can_hold_links` promises); and `host/` (what a backend needs from the
  app, as named traits; read `src/volume/host/CLAUDE.md` before writing a backend).
- `app_path/`: the typed app path. `mod.rs` (the types and their arithmetic), `parse.rs` (normalizing and validating
  text), `escape.rs` (the lossless escape), `native.rs` (the pure native conversions), `text.rs` (the text a path is
  stored and sent as, and its door back), `wire.rs` (`wire()`, the one door out as text, and the typed escape views),
  `lenient.rs` (typed arithmetic on a row spelling), `listed_folder.rs` (`ListedFolder`), `shape.rs` (root shapes and
  the compared components), `platform/` (the `OsStr` and `PathBuf` crossing per OS), `app_text.rs` (the readings of app
  text every layer shares, and `of_native`, an OS answer as app text; the app re-exports them, and the Tauri-free agent
  tools read through them), `mount_text.rs` (the crossing for a mount point the OS reports as text: `os_mount_path` and
  its way back, `mount_text_of`; host-only). § "App paths".
- `disk.rs`: `std::fs`'s calls for a native path the app holds, opening exactly the item it spells. § "Names Win32
  rewrites". ❗ On Windows a link to a folder (a folder symlink, a junction) is a folder to `DeleteFileW`, so `std`'s
  `remove_file` refuses it as access denied, and `disk`'s takes it through `RemoveDirectoryW`, as the link
  (`src/disk/platform/windows.rs`). ❌ Never `std`'s for something that may be a link: a rolled-back copy left its
  folder links behind, and an Overwrite left a broken one under its scratch name. Pinned by `disk_windows_test.rs`,
  `cmdr-operations`' `overwrite_folder_link_tests.rs`, and `rollback_tests.rs`.
- `extra_streams/`: whether an item holds Windows' alternate data streams, whether a volume can, and carrying the ones
  that hold no attribute. ❗ Before a delete only the `try_` ones, which report what they couldn't read; the others
  answer "none" then. What a transfer does with the answer: `crates/cmdr-operations/src/transfer/DETAILS.md` § "Extra
  data streams".
- `entry.rs` + `icons/`: `FileEntry` and the classifiers behind `get_icon_id`. `src/entry/shown_size.rs`:
  `ShownSizes::of`, the ONE copy of the "Size display" rule (logical / physical with a content fallback / smart, where a
  dataless file shows its content size), and `ShownSums`, whose subset-never-passes-the-whole property test pins #1357.
  `src/entry/wire.rs`: `FileEntry`'s hand-written `Serialize` over a borrowed mirror that adds `shownSize`, derived at
  serialization so none of the many writers of `size` / `physical_size` / `recursive_*` can leave it stale; `DirStats`
  (`cmdr-index`) and `SearchResultEntry` (`cmdr-search`) carry the same pattern. The mirrors destructure exhaustively,
  so a new field won't compile until the wire carries it. The struct's own `shown_size: ShownOnWire` field holds
  nothing; its `#[specta(type = ShownSizes)]` lets `bindings.ts` come from the struct's derive, field docs included (a
  `specta(type = Mirror)` on the container dropped every doc), and `ShownOnWire`'s `Deserialize` takes the field present
  or absent without a `#[serde(default)]`, which would make it optional in the bindings.
- `sqlite_util.rs`: the ONE process-wide page-cache slab, the connection factories every store opens through, the one
  way a database file is deleted, and freelist reclamation (`run_incremental_vacuum` drains to a cap;
  `run_incremental_vacuum_slice` also stops at a time budget, for a writer that must not hold its queue).
  `src/sqlite_util/thread_conn_cache.rs` is the per-thread read-connection cache and its retirement, re-exported from
  it.
- `metadata/`: what a copy puts on the item it wrote beyond the bytes, and clearing what makes Cmdr's own items refuse a
  rename or an unlink. § "`metadata`: what a copy keeps, and when it goes on". Also "Change attributes": the vocabulary
  (`attributes.rs`), the step order (`attribute_steps.rs`), and the host's read and write (`local_attributes.rs`). §
  "Changing attributes".
- `private_file/`: files only the current user can open, private from the call that creates them (`create_new`,
  `write_atomically`, and `is_private_to_current_user` for tests). The OS split is `src/private_file/platform/`. §
  "Private files".
- `held_folder/`: a folder held open, where it really is, and files opened in it with no link followed, for a caller
  that judged a place by its path. The OS split is `src/held_folder/platform/`: `openat` on Unix; on Windows, which pins
  the folder and those above it while the handle is open, the opened file's own path is checked, its name included,
  since a link can lead to another file of the same folder. A mapped drive keeps its letter in `real()`, where the
  handle names the share. ❗ A `subst` letter doesn't: it stands for a folder of this computer.
- `durable/`: making written files durable without a sync or a device barrier per file. `sync_to_drive` /
  `sync_dir_to_drive` hand an item to its drive (a plain `fsync` on macOS), `DeviceBarriers` runs a pass on an interval
  and at the close (`flush`) that syncs the files written since the last one (`note_written`, on a local volume on
  macOS; by name, with a whole-volume `fsync_volume_np` only as the fallback for a name it can't find) and owes each
  written device one `F_FULLFSYNC`, keeps a sync it couldn't confirm for the next `flush` to answer, and counts the time
  its barriers take (`time_spent`, which the write ETA leaves out of its learned costs; the file syncs stay in:
  `crates/cmdr-operations/DETAILS.md` § "ETA + throughput"). `owe_dir` notes a folder without running a pass, for an
  entry that still waits for its real name. `sync_file_data` is the full flush for a writer of one file (with the
  `fsync` fallback a Samba mount needs). The OS split is `src/durable/platform/` (one sync reaches the platter on Linux,
  Windows, and wasm, so the barrier is nothing there). The rule and its measurements:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § Durability. `small_file.rs` holds `durable_write_json`, how every
  small state file is replaced: temp, `fsync`, rename (retried while another program holds the file), folder `fsync`.
- `location.rs`: `Location`, a path with the volume it lives on: what the tools, the panes, and `main.db` all name a
  place by.
- `clone_file/`: `clone_writable`, a writable copy-on-write clone of one file (APFS `clonefile`), or `None` where the
  filesystem can't or the file carries flags or an ACL, for the zip writer's lean append. The OS split is
  `src/clone_file/platform/`.
- `deadline/`: the timeouts and budgets every blocking wait goes through (`Deadline`, `BlockingBudget`, the detaching
  `timeout_detached_*` / `race_detached` helpers, `TimedOut`, `DeadlineError`), shared by the app's IPC commands and the
  subsystems under them. Must-knows in `src/deadline/CLAUDE.md`.
- `dir_read/hidden_loops/`: which folder of an OS-mounted share is a link back up the walk's own path (`LoopGuard`,
  `leads_back_to`), and whether a path is a link its mount gives away (`gives_away_a_link`; the measurements:
  `crates/cmdr-smb/DETAILS.md` § "Which servers name a link"). Every rename, removal, and mode change of `disk.rs` asks
  that first (`refuse_acting_through`; the typed refusal inside its `io::Error` is `link_refusal.rs`): one `statfs` on a
  local disk, one small read on macOS' `smbfs`. § "Hidden loops on an OS mount".
- `dir_read/`: THE folder reader, walker, and remover (`read_dir`, `walk`, `walk_sizes`, `remove_dir_all`), shaped like
  `std`'s and `walkdir`'s but with `closedir`'s refusal a logged, typed non-event. `platform/` holds the libc stream
  (macOS, Linux), `std`'s (Windows, the browser), and Windows' bulk listing. § "Reading a folder whose drive can leave",
  § "A size walk lists in bulk".
- `staging.rs`: `StagingTemp`, the ONLY way to name a scratch file. `src/staging/names.rs` is the one name builder
  behind it (and behind `temp_sibling_name` / `_path` / `_prefix` for the backends that name their own upload temps).
  `StagingClaim` is its in-flight registration alone, by name: the volume engine names its temps and asides as app paths
  (`cmdr-operations`' `staged_paths.rs`) and holds no `std::path` value for them.
- Leaves: `apple_double.rs` (whether a listed `._name` is the AppleDouble sidecar the kernel serves as `name`'s xattrs
  on a volume with none of its own, so a copy walk leaves it out), `os_junk_files.rs` (`OsJunkFiles`: whether a transfer
  leaves OS junk FILES out, one merged set on every OS, the person's per-operation choice; every copy-scan walk asks it
  of each listed child through `ScanBoundary::leaving_out`; the sets: § "OS junk files"; what a transfer does with them:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § "OS junk files a transfer leaves out"), `archive_format.rs` (sole
  source of truth for archive detection, and the extension-only split of a path at its archive component) with
  `archive_extensions.rs` (the person's added and removed extensions it reads: § "Archive extensions the person edits")
  and `archive_stem.rs` (an archive's name without its suffix, always usable as a folder's: what an extract makes),
  `file_extension.rs` (what counts as a name's extension, product-wide: § "What counts as an extension"),
  `file_identity/` (which node, which device, how many links: § "File identity"), `os_error/` (`OsErrorClass`: what an
  OS error code means, per OS, so nothing above it compares an errno: § "OS error classes"), `restic_view.rs` (the
  `Browse snapshots` name and the lexical split of a path at it, here so the listing engine and the write guards ask it
  without linking `rustic_core`; `cmdr-restic` confirms), `benchmark.rs` (the env-gated `[TIMELINE]` stderr events,
  `docs/guides/benchmarking-file-loading.md`), `finder_automation.rs` (what macOS stored about Cmdr controlling Finder,
  read without prompting, for Get Info and the trash's Finder route; `Unknown` off macOS), `cloud_provider.rs` (which
  cloud provider owns a path on a Mac, what it can do, and which drives a home folder holds; built and tested on every
  OS, its module docs say why it's a type), `cloud_files.rs` (Windows' Cloud Files placeholder state, off an item's
  attributes and reparse tag, never by opening it; the rule is pure and pinned on every OS; and `is_online_only_at`, the
  one cross-OS "would reading this download it?" check, `SF_DATALESS` on macOS, metadata only; `read_on_device`, the
  read that never downloads, § "Reading only what's on this device"; `online_only_file_behind`, which file a read of an
  app path downloads first, its own or its archive's, with its size (split off the app path, so a Windows native path
  inside a zip finds its archive too, and crossed to native through the caller's own door, which it takes as an
  argument); and `CloudDownload`, the facts the viewer's and a pane's download waits both show, getcmdr/cmdr#1934),
  `validation.rs` (`NameRules`, which names a destination's filesystem takes and which it warns about, § "Name rules",
  with `validation/platform/` for how this host's drivers write a Windows-format disk; the name and path-length limits
  in each filesystem's unit; `ValidationError`, the typed refusal a rename's validity check carries over IPC, and
  `PortabilityWarning`, the typed warning; and `validate_plain_leaf`, the stricter check for a name somebody else chose
  for the user: no edge whitespace, control character, or invisible bidi, zero-width, or format character, so the name a
  review shows is the name that lands; a transfer's per-source names go through it), `firmlinks.rs` (`normalize_path`;
  the index and the app's watchers have to agree on it), `file_provider.rs` (the cloud-domain marker, and whose sync app
  holds a path), `filesystem_kind.rs`, `path_locations.rs` (how many PLACES a set of directories amounts to),
  `path_hash.rs` (the fixed 64-bit folder-path hash two resident maps key on instead of the path: search's importance
  weights and the media coverage score cache), `git_meta` (what a git portal row's Size cell states), `restic_meta` (a
  restic snapshot row's host, tags, and paths), `share_meta` (a share-list row's server-set description, and a SAVED
  share's place, status, account, and pin as `SavedShareMeta`), `server_meta` (a Servers row's facts: protocol, address,
  status, account, and the row's own id; also home to `ServerProtocol` and `ShareListAccount`, which the app
  re-exports), `share_list` (why a share list didn't list: `ShareListError`, which `cmdr-smb` fills and re-exports, and
  `ShareListRefusal`, the `VolumeError::ShareListRefused` payload), `finder_tags.rs` (the Finder tag codec, name rule,
  and edits, plus `read_tags` and `try_read_tags`, a local file's own tags, the second telling "none" from "couldn't
  ask": § "Finder tag names"), `name_filter.rs` (the house `*.jpg, !*.tmp` filter: Synchronize folders and a copy's
  "Only some files" ask it), `copy_filter.rs` (`CopyFilter`: that filter as a copy asks it, files only, a `._name`
  following `name`), `numbered_names.rs` (the ONE ` (N)` numbering, `w (1).zip`, for every name that would clash),
  `name_fold.rs` (the ONE "same name, spelled another way" key: NFC + lowercase, shared by share IDs, transfer conflict
  buckets, the SMB spelling resolve, and cursor placement; beside it `normalize_for_comparison`, the local filesystem's
  own key, which the drive index stores and the write engine matches sources under, per OS: NFD + lowercase on macOS,
  lowercase on Windows, the name itself on Linux), `log_rollup`, `log_private` + `log_detail` (`LogPrivate`, the wrapper
  a log site marks a user-derived value with, over the ONE marker table and lexer the app's span pass reads too;
  `LogDetail` for external OS/server/CLI text as one Debug-quoted, 1 KiB-capped field, and `LoggedText` for our own;
  `log_error`, the `LogError` a path-carrying error logs through, `error_detail`, the message field that keeps its cause
  typed for it, and `log_json`, a value's JSON with its fields marked; § "Marked log values"), `native_text` (the
  crates' named doors for a NATIVE path that arrives as text or an `OsString`: an env var, a tool's output, a hardcoded
  OS folder, a database's or log's own sibling; ❌ never app text, which crosses typed; the app keeps its own twin for
  launch text; `app-path-std-bridge`'s ban doesn't match them), `tcc_paths`, `ignore_poison`, `pluralize`, `typed_path`
  (`resolve_typed_with`: text a person or an agent typed, turned into an app path with each `..` answered by the volume
  through `TypedPathHost`; a relative input's leading `..`s go up by text; § "Typed `..`: the volume answers it"),
  `typed_destination` (`resolve_destination`: the transfer dialog's destination box as the place on its volume a write
  lands on, one rule for the desktop and the browser demo; same section), `go_to_path` (the "Go to path" dialog's
  classification over a `GoToHost`'s stat, shared by the desktop and the browser demo's engine), `go_to_name` (its other
  half, shared the same way: which places a typed folder NAME offers and in what order, pure over what a host hands in;
  `apps/desktop/src-tauri/src/go_to_path/DETAILS.md` § By name), `path_completion` (what Tab makes of a typed path
  there, pure and shared the same way; that file's § "Tab completes a path"), `volume::dot_dot`
  (`Volume::parent_for_dot_dot`'s lexical default and `parent_across_links`, the link-following body the local POSIX
  disk and SFTP override it with), `tilde` (`expand_tilde`, for a path a person typed on THIS machine; on Windows it
  answers an app path through the path grammar and takes `~\` too, `expand_tilde_with` tests each flavor everywhere),
  `twin_path` (a same-named twin's row path: `folder_of` past its pick, and `shown`, the one rule that takes a pick out
  of anything a person reads; `crates/cmdr-mtp/src/connection/DETAILS.md` § "Same-named siblings"), `byte_size`
  (`format_size`, the IEC byte count log lines and model-facing answers read), `thread_qos/` (macOS's
  `QOS_CLASS_UTILITY`, Windows' below-normal priority under EcoQoS, nothing on Linux; why each, and the rule that no
  thread a UI-facing thread waits on is lowered (Windows has no priority inheritance for user-mode locks), in its module
  docs; its `UserInitiated` variant serves only the reconcile's dev-only `CMDR_RECONCILE_QOS` A/B), `thread_cpu/`,
  `process_cpu/`, `process_memory`, `open_file_limit/` (the app's first startup step raises the soft `RLIMIT_NOFILE` to
  the lowest of the hard limit, macOS's `kern.maxfilesperproc`, and 10,240, ❌ never lowering it; a Dock-launched macOS
  app starts at 256; the why of the target and the macOS clamp in its module docs), `utility_pool.rs` (`UtilityPool`, a
  keep-alive pool of `Utility`-QoS threads, so background work that comes in streams, like index walks, reuses threads
  instead of creating one per job).
- `attr_buf.rs` (macOS): the packed record decoder every `getattrlist` / `getattrlistbulk` caller shares. § "`attr_buf`:
  the packed attribute layout".
- `mapped_file_faults/`: the recovery that turns a read of a mapped file whose disk went away into zeros, and the
  generation a reader checks to distrust what it read meanwhile. § "Mapped-file faults".
- `testing/`: behind the `testing` feature. `TestDir`, the two waits, and `unique_test_id` (a pid-and-counter key for a
  test-owned entry in a global map) in `mod.rs`; `alloc_count.rs` (a counting global allocator a test binary installs,
  for the allocation-ceiling cells); `platform/` (the OS half of the fixtures: `symlink`, `is_root`,
  `can_create_symlinks`, `skip_without_symlinks` (the skip that prints `SKIP_MARKER`), and Unix's `make_fifo`, so a test
  asks a capability rather than an OS and no test calls `std::os::unix::fs::symlink` or `geteuid` itself);
  `tcp_proxy.rs` (`TcpProxy`, a loopback proxy a network backend's test puts in front of a shared Docker fixture to take
  the server away without touching a container other runs lease: refused, silent for good, or silent for a set time and
  then on over the same connections, which plays a NAS that's busy rather than gone; its header has the usage); on
  macOS, `disk_images/` (the synthetic APFS/HFS+ image harness and its guarded runner, § "`testing::disk_images`") and
  `metadata_fixture.rs` (files and folders carrying birth, flags, an ACL, xattrs, and mode, for the copy-keeps-metadata
  cells; its `Drop` unlocks and strips ACLs so a Locked leftover can't fail the cleanup); on Windows,
  `platform/detachable_disk.rs` (`DetachableDisk`, a virtual disk a test can pull, § "Mapped-file faults").

## App paths

The path a pane, a `Volume` method, a `FileEntry`, and the wire hold is an APP path: a root, then names joined by `/`
(`/Users/x`, `C:/Users/x`, `//server/share/x`, `sftp://u@h:22/srv/x`). `std::path` applies the HOST's rules to such
text, so on Windows a `join` or `parent` adds `\` to a remote path, reads `a:b` as a drive, and reparses a drive path.
`app_path` is the type that does the arithmetic itself, the same on every OS, and crosses to the OS only at named
boundaries. This section is the design's home: the type, its arithmetic, the escape, the native boundary, comparison,
the decisions it rests on, and how it's kept that way (§ "Keeping it that way").

- **The types**: `AppPath` (borrowed, unsized, like `Path`) and `AppPathBuf`; `RelativeAppPath`, a validated tail;
  `AppName` / `AppNameBuf`, one plain name in APP spelling, the only thing `join` takes. ❌ No `From`, `AsRef`, or
  `Deref` to or from `std::path`, ever: "unrepresentable" would stop being true the day one landed. Construction is
  named and greppable: `parse(text, flavor)`, `from_wire` (the host's flavor), `from_external_text(text, flavor, namer)`
  (machine-handed text, literal) and `from_person_typed` (the address bar: Windows trailing dots and spaces go),
  `from_normalized` (zero-copy, this host's shapes; `from_normalized_as` for a test of the other), `from_native` (this
  host; `from_native_as`), and `app_path!` in tests. Arithmetic: `join`, `join_relative`, `parent`, `file_name`,
  `extension`, `file_stem`, `with_file_name`, `names`, `root`, `starts_with` / `strip_prefix` (exact, never across
  roots), `rebase`, and the volume-root matches below. ❗ On a row spelling (a non-canonical value a row door kept,
  below: `/a//b/`, `C:\x\y`) the arithmetic is right in release builds too, ❌ never a debug-only check (review 2's N6:
  `C:\x\y` sat under no `C:\x`): `app_path/lenient.rs` answers slices as `Path` would, and reads `join`, `strip_prefix`,
  and the volume-root matches through the canonical twin (`to_canonical`), so typed output is canonical; a value with
  none (a `..`, no root) joins with a typed refusal and sits under nothing. `strip_prefix` answers a `Cow`: borrowed for
  canonical values.
- **Canonical is per host** (`lenient::is_canonical_as`, Decision/Why): on macOS and Linux a `//`-led text is never
  canonical, so `//Users/x/Documents` (a `format!("{dir}/{name}")` with `dir == "/"`, kept by a row door) reads
  leniently as `/Users/x/Documents`, the file the OS opens: root `/`, under `/Users`. Read as UNC it sat under no
  `/Users`, and a `false` from `starts_with` is the unsafe answer for a "destination inside the source?" guard (#1309).
  On Windows the same text is a UNC share. A UNC value on a POSIX host (only `parse(_, Windows)` makes one, test-only
  there) reads as that POSIX path, as `Eq` already did; the explicitly flavored doors read the text's own shape on every
  host (`to_native_windows` crosses it as UNC, `to_native_posix` and `from_normalized_as(_, Posix)` refuse it
  `WrongFlavor`). A test of a Windows host's UNC arithmetic runs on every OS inside `app_path::reading_as(Windows, ..)`
  (`reading.rs`, `any(test, feature = "testing")`; production reads the constant host). Rejected: collapsing `//` at the
  row doors (they never normalize, `properties_test.rs` § `spelling_unix`, so the OS gets the bytes it always got), and
  a per-value flavor bit (`AppPath` is a bare `str`).
- **Two name worlds, one door each** (Decision/Why): `AppName::from_app_spelling(&str)` takes a BACKEND-spelled name (a
  `FileEntry.name`, its escapes live); `AppNameBuf::from_native_os(&OsStr)` (and `from_native_bytes` /
  `from_native_units`) takes a name a native API holds, escaping what isn't valid text and a literal escape code point
  as literal; `from_typed(text, namer)` takes typed text; `into_string` hands a listing its row name with no copy. The
  way back down for ONE name is `AppName::to_native` (an `OsString`, its host's escapes decoded; the pure
  `to_native_posix` / `to_native_windows` beside it): a listed row's name joined under a NATIVE folder (a Finder drop's
  destination, a local walk's cached level, a sidecar probe), ❌ never `OsStr::new(&entry.name)`, which stats a file
  literally named with a live escape. `AppName::from_listed_text(&str)` is the walks' and patches' door for a row's name
  held as text (`FileEntry.name`'s `wire()`, a `MutationEvent` name): `from_app_spelling`, plus a refusal of any NUL.
  `AppPath::from_listed_row(&str)` is the same door for a row's own PATH (`FileEntry.path`, which a walk descends into:
  an MTP twin's path isn't its folder joined with its name): canonical text is `from_normalized`'s value, borrowed; any
  other row (an archive's relative `dir/a.txt`, a Windows archive's native `C:\x\a.zip\dir`, a loose `//x`) keeps its
  spelling, unnormalized, and an empty or `..` row is refused, `\` separating only in a Windows host's native rows
  (`from_listed_row_as` takes the flavor); an absolute row outside the listed folder passes (#1444). `volume::ChildName`
  (over `&OsStr`) is the `std::path` world's name and has NO app-path join: reading its text as app spelling would turn
  a live escape into a literal one and land a copy of `caf\xE9.txt` under a different name. The wrong combination has no
  API.
- **A remote or device backend spells its names through ITS OWN alphabet** (#1310, Decision/Why): a backend's protocol
  names things in raw bytes (SFTP, NFS, ADB, WebDAV, S3: `Namer::Bytes`) or UTF-16 units (SMB, MTP: `Namer::Units`),
  whatever the host's own disks use. A listed name enters through that alphabet's door (`AppNameBuf::from_native_bytes`
  / `from_native_units`, or `from_native_text(text, namer)` for a protocol handing over Unicode text; a row through
  `FileEntry::from_native_text` / `native_or_skipped`, a path through `AppPathBuf::from_native_text`), which escapes a
  literal escape-range code point as literal, and every way back is the exact inverse (`AppName::to_native_bytes` /
  `to_native_units`, `native_text_in(namer)` on a name or a path): `RemoteRoot::to_app` / `to_remote`, MTP's `url_of` /
  `to_mtp_path` / `device_name`. SMB's boundary maps smb2's own `String` spelling (an unpaired surrogate as a NUL then
  U+10E800 + unit) through its units both ways (`cmdr-smb`'s `paths.rs`, `app_spelling_of` / `smb_spelling_of`). A patch
  names a row by its `wire()` text. So a name listed as `x\u{10FEFF}` reaches its server as listed, on every host. Why
  the backend's alphabet and not the host's: an SFTP name holding a literal U+10FEE9 would spell as unit escapes on
  Windows and byte escapes on Linux, two spellings of one server name. A backend answering in text refuses, ❌ never a
  lossy look-alike, a name with no text in its alphabet (`RemoteRoot::to_remote` is `None` for a raw byte), and says so
  as `InvalidName` (`to_remote_text`, `VolumeError::name_it_cant_spell`), ❌ never `NotFound`: a copy onto it would call
  its SOURCE missing. A remote root holding an escape-range code point (a configured bucket, key id, or server folder)
  is refused at connect. Pinned by `src/app_path/backend_alphabet_test.rs`, `remote_paths_test`'s
  `a_listed_escape_range_name_reaches_the_server_as_listed_through_every_door`, and a cell per backend.
- **A name crosses to another kind of volume through `respelled_for(namer)`** (#1244, Decision/Why): a name holding an
  escape-range code point as TEXT is one both alphabets can hold, but each escapes it its own way, so under its source's
  spelling the destination refused a name it could store. `AppName::respelled_for` (`respelled_text` for text,
  `RelativeAppPath::respelled_for` name by name) decodes it and escapes it again for the destination. A name that isn't
  text (a raw byte, an unpaired surrogate) keeps its foreign escapes, so the crossing still refuses it typed. It takes
  no source namer: canonical escapes are all of one alphabet, which IS the source's, so a caller can't pass the wrong
  one. Both steps are injective, so two names never become one. Rejected: respelling inside each backend's own path
  translation, which would give one server name two app spellings, and two rows. ❗ Comparing names from two volumes
  needs one alphabet too: `scan_walk::conflicts_against` and `cmdr-sync`'s `pair_names` respell both sides into bytes
  first. ❗ And a tail read off one volume's path crosses before it joins the other's: the journal rebases a landed file
  onto its original (`record_volume_transfer_source`), and the own-archive refusal looks for the archive's place inside
  itself (`own_archive.rs`). Pinned over generated names by `src/app_path/respell_test.rs`, and end to end for every
  pair of backend kinds by `crates/cmdr-operations/src/transfer/volume/cross_alphabet_names_tests.rs`.
- **A path written out as TEXT is `to_text`, read back with `from_text`** (#1524, Gotcha/Why): with escapes live
  (`ESCAPES_LIVE`) both are the value's own spelling and every name round-trips, any bytes included. The pair stays the
  named way text leaves and comes back (`as_str` / `into_string` are banned exits): while escapes were off, every door
  reading stored or wire text read an escape-range code point as LITERAL, so a name holding one written out by `as_str`
  read back as a path naming no file (the AI-suggestions preflight called such a file gone). The operation log still
  reads its pre-flip rows that way (`from_literal_store`, its escape mark). Pinned by `src/app_path/text_test.rs` in
  both modes (`text_in` / `from_text_in` take the mode). The serde pair is the same pair (Wire, below). `to_text` is
  infallible: every value has text.
- **`ESCAPES_LIVE` is one-way** (Decision/Why, David 2026-12-07): ❌ never ship a build with it `false` after one with
  it `true` without first giving every store below its own mark. What each store does with text from the other side:
  - **The operation log** stamps `escape_mark_last_literal_op_id` once, at its first live open, and reads rows at or
    below it through `from_literal_store` (`crates/cmdr-operation-log/DETAILS.md` § "The escape mark"). Why: an old row
    can hold a plane-16 code point as LITERAL text, and read live `[U+10FEC3, U+10FEA9]` names `é`, a real, different
    file, so a rollback could delete it (review 2's N7). An off build never stamps or clears the mark, so every op it
    wrote after the mark reads `Live`: a put-back (trash, move) whose target is free would restore under the decoded
    name. The fix if a round trip is ever needed: the mark becomes a list of op-id intervals, no row migration.
  - **The in-flight ledger** tags each line holding a volume path live (`crates/cmdr-operations/DETAILS.md` § "A line
    holding a volume path is tagged live"): its launch sweep deletes and renames unseen, so it needs a mark.
  - **Every other store needs none**, because none acts on a file unseen: tabs and closed tabs, favorites, recents, and
    go-to-path's history only NAVIGATE (a value from the other side opens nothing, its nearest ancestor, or the
    look-alike, and the pane shows what it opened); the drive index, media index, and importance are caches checked
    against the disk (one remove and one add per such name, then convergence; importance's visit history for those few
    paths starts over); the agent's proposal store is caught at approval (`TargetMissing`, the preflight); Ask Cmdr
    transcripts hold shown text, which never re-addresses. Values persisted before escapes went live keep their lossy
    bytes and point where they always pointed (no store migrations).
- **Canonical form**: no empty, `.`, or `..` name, no trailing `/` except the root's own; every root ends in `/` (`/`,
  `C:/`, `//server/share/`, `scheme://authority/`). The drive letter is uppercased; nothing else is folded, and the
  Unicode form is never touched (NFC and NFD `café` are two values). `parse` normalizes into it, `from_normalized` takes
  exactly its fixed points (a property test). A one-letter scheme is a drive (`C://x` is `C:/x`).
- **❗ `..` is refused, never resolved by text**: on POSIX the OS resolves `/a/link/../x` through the link, so a lexical
  answer can retarget a delete. Typed `..` is the volume's answer (the app's resolver). The text helpers in
  `volume/path_grammar` still resolve it lexically, the answer the frontend twin and their callers pin; new code speaks
  the type.
- **The `/` root on a Windows host** is a valid value (the in-memory volume and fixtures use it), fenced at both edges:
  `from_wire` parses with the host flavor, which refuses `/x`, and `to_native` refuses it (`WrongFlavor`), since Win32
  would read it as the CURRENT drive's root.
- **Names that aren't valid Unicode text** (Linux bytes, Windows unpaired surrogates) are spelled losslessly, one
  plane-16 private-use code point per rejected unit: byte escapes U+10FE80–U+10FEFF, unit escapes U+10E800–U+10EFFF.
  Every escape is a scalar value (a `String`, JSON, SQLite `TEXT`, and a JS string all carry it), and private use has no
  case mapping or decomposition, so folding can't merge one. Rejected: PEP 383's lone surrogates (not scalar values),
  WTF-8 (not UTF-8), and the BMP private-use area (Nerd Fonts and Apple's SFM live there).
- **❗ The escape hazard**: app TEXT turned into a `std::path` value (`Path::new(&*entry.path.wire())`,
  `PathBuf::from(&text)`) is the identity only while no name holds an escape; with one, the `Path` carries the escape's
  own UTF-8 bytes and `std::fs` opens a file literally named with it (`/d/caf\u{10FEE9}`: a "not found", or a write
  under a mangled name). For a valid-UTF-8 name that literally holds a plane-16 code point that's a wrong file, so
  nothing may hand app text to a `std::path` constructor: the OS takes an app path only through `to_native` and its
  siblings. How that's held: § "Keeping it that way" below.
- **An edit keeps what the person left** (Decision/Why, `src/app_path/edit.rs`): the rename editor and the transfer box
  show a name with every escape as U+FFFD, so the text they hand back isn't an address.
  `AppNameBuf::from_edit(original, edited, namer)` compares `edited` with `original.shown()` by code point: the longest
  common prefix and suffix (never overlapping) take the original's OWN code points, escapes included, and the middle
  reads through the literal door (through the alphabet the original's escapes use), then the result is canonicalized
  (two kept escapes the edit joined may spell text). `edited_address` does it name by name for the box's `/`-separated
  text, a leaf equal to a source's shown name taking the source's own; it answers text, since the box holds partial,
  relative, or `/`-ended text. With no escape in the original, the edit is the literal read of the text, byte-identical
  for plain text. Rejected: mapping in the frontend, which sent a string mixing real escapes with typed text the backend
  couldn't tell apart. Pinned by `src/app_path/edit_test.rs`.
- **One spelling per native name**, so `to_native` is injective over canonical text: a code point of either alphabet a
  name holds as valid text is escaped through its own units, escapes that decode to valid text aren't canonical (the
  bytes of `é` spell `é`), and a name mixing the alphabets is refused. Typed text never carries a live escape
  (`from_external_text`, `from_person_typed`, `AppNameBuf::from_typed`). Everything a person sees shows an escape as
  U+FFFD (`shown`, `shown_name`; the frontend's `shownName` and `displayPath`).
- **The native boundary**, typed both ways (❌ never an `Option` a caller turns into "not found"):
  - `to_native` is the POSIX bytes on macOS and Linux, the verbatim `\\?\` form on Windows. `NativeRefusal`: `NotLocal`
    (a scheme path), `WrongFlavor`, `ForbiddenCharacter` (❗ `:` in a Windows name writes an alternate data stream
    INSIDE another file; `*?"<>|`, control characters, NUL), `NoPortOnUnc`, `TooLong` (32,767 units), `ForeignEscape`,
    and `NotCanonical` for a row spelling (cross its canonical twin, `to_canonical()`, or `to_native_row`). Trailing
    dots and spaces and device names (`CON`, `a.`) are NOT refused: through `\\?\` they reach the exact file, the only
    way to delete one a Linux tool made.
  - `to_native_plain` (Windows: no `\\?\`, for the shell and child processes) refuses `NotPlainSafe` wherever the plain
    form would name a DIFFERENT file: a trailing dot or space (a plain `dup.` reads `dup`), a reserved device name with
    or without an extension (`nul.txt` writes nowhere), past 259 units. ❌ Never strip `\\?\` by hand instead.
  - `to_native_reported` (Windows: plain and literal, `C:\x\notes.`) is the spelling a listing under a plain folder, a
    watcher, and the mount table report: the one a native path is HELD, joined, and compared by. ❗ It opens through
    `cmdr_fs::disk`, ❌ never `std::fs` (§ "Names Win32 rewrites"). No length limit but Win32's own: `std` opens a plain
    path past `MAX_PATH`, and a start that refused one couldn't copy an item the pane lists.
  - `to_native_row` is `AppPathBuf::from_native_row`'s exact inverse: the OS path a row-door value was read from, its
    spelling kept (a trailing `/`, a POSIX fixture root on Windows), each escape decoded; it refuses only the other
    alphabet's escapes and a NUL. For a path the OS spelled and the app keys by (a registered mount root handed back to
    the mount table or a re-rooted mount), ❌ never app text a person or a server spelled (`to_native`).
  - `from_native` refuses `C:foo` and a bare `C:` (that drive's current directory), the device namespaces, and an empty,
    `.`, or `..` name in a verbatim path (NTFS refuses them); a plain Windows path's `..` resolves lexically, which is
    what Win32 does.
  - The conversions are pure (`to_native_posix`, `to_native_windows`, `from_native_posix`, `from_native_windows`), so
    Linux CI tests the Windows arm as data; only `platform/` touches `OsStr`.
- **`Eq`, `Hash`, `Ord` are component-wise, the HYBRID reading** (`shape::components`, Decision/Why): text the host's OS
  really opens reads with the host's `Path::components` rules, everything else with the app's own grammar. So POSIX
  components for every non-scheme text on macOS and Linux (a leading `//` is a plain root, as std reads it), and on
  Windows std's Windows components (both separators, drive, UNC, and verbatim prefixes ordered as std's `Prefix`) for
  drive, UNC, verbatim, device, `\`-led, and relative text, but the app's `/`-only reading for a POSIX-kind `/x`, which
  Win32 never opens as the app means it. A `BTreeSet` or `HashSet` keyed on app paths then sorts and dedups as one keyed
  on `PathBuf` did for every value the host's `std` meets, unnormalized row spellings included (property-tested against
  `PathBuf` on each host), while `/d/a\b` never equals `/d/a/b` on Windows (review 2's N4: the all-host reading hid
  exactly the "`\` joined into an in-memory path" bugs). Still one function of the text, so the three stay mutually
  consistent and total (`properties_test.rs` § `hybrid_comparison`, both hosts' rules on every OS). Two more deliberate
  differences: a scheme root is ONE component (else `sftp:///x` would equal `sftp://x/`), and an escaped name sorts at
  its escape code point, above every raw byte, where `PathBuf` sorted the raw byte (a raw `0x80` below `é` there, above
  it here). It holds for OS spellings of any bytes (`properties_test.rs` § `spelling_unix`: `Eq` and `Hash` match
  `PathBuf` on any bytes, `Ord` only while neither side holds an escape). ❗ A new `sort()` or `BTree*` over app paths
  orders escaped names by their code point and must pin that; a sort that must keep an old text order compares `wire()`.
  A UNC value on a POSIX host (only `parse(_, Windows)` makes one, test-only there) compares as the POSIX path with its
  text, the price of `//Users == /Users` for the row spellings the OS does open; its arithmetic reads it the same way (§
  "Canonical is per host" above). Rejected: bytewise, which reorders the in-memory sorted maps and splits `/a` from
  `/a/` while row spellings exist unnormalized; one flavor-free reading, which made `//Users` and `/Users` unequal on
  macOS and `C:\x` and `C:/x` unequal on Windows; and the host's rules for everything (N4).
- **Volume-root matches fold a UNC root**: `same_root`, `strip_volume_prefix`, and `is_on_volume` compare the UNC server
  with ASCII case (DNS, NetBIOS) and the share with Unicode simple case folding (the Kelvin sign is `k`; `İ` isn't `i`),
  the names below the root exactly, and a scheme root exactly. `Eq` and `starts_with` stay exact.
- **Trailing dots and spaces on Windows**: every path is literal (`dup` and `dup.` are two files) except text a person
  typed: a listed name, a verbatim or plain path the OS reports (`from_native`: a `read_dir` under a plain root joins
  `dup.` verbatim), machine-handed text (`from_external_text`: MCP, deep links, the CLI), and every stored value. Such a
  name has no plain form (`to_native_plain` refuses `NotPlainSafe`). Only `from_person_typed` (the address bar, the
  go-to dialogs) reads as Explorer does: each name's trailing dots and spaces go (`C:\x\dup.` is `C:/x/dup`), and a name
  of only dots and spaces is `BlankName`.
- **The `Volume` trait speaks app paths**: every path-carrying method takes `&AppPath` (`&[AppPathBuf]` for a batch) and
  returns `AppPathBuf` or `&AppPath`, except a link's target (`read_link_target`'s answer, `create_symlink`'s `target`),
  which stays the raw `Path` the link holds. The in-process types beside it follow (`BatchScanResult.per_path`,
  `ExtractedFile.source_path`, `ResolvedVolume.path`, `RootEcho`, `MadeDirectories.shallowest_created`), and
  `RemoteRoot::app_root` answers the root as a listed app path (`from_listed_row`, the text kept as built). A body that
  opens the OS crosses at `to_native` (or the row door's inverse, `to_native_row`, for a root the OS spelled).
- **The shared helpers are typed**: `RemoteRoot::{app, to_remote, to_app, to_app_row}`; `volume::anchor_at_root`;
  `scan_walk::{scan_tree, scan_one, scan_trees, scan_conflicts, fold_batch}`;
  `twin_path::{folder_of_app, own_pick_app, unpicked_app}`; `patching::patch_*_at` with `PatchSource::patch_app_path`.
  `mkdir_all` is typed only (`create_directory_all_at`, `MakesDirectories::remote_path_of(&AppPath)`): its four
  implementors, SFTP, WebDAV, S3, and NFS, speak app paths. A few `std::path` forms stay for callers holding a server's
  or a native path (`RemoteRoot::to_remote_path` / `to_app_path`, `root_anchored`,
  `twin_path::{folder_of, own_pick, unpicked}`). They run the same arithmetic inside, so they're right on Windows too:
  `RemoteRoot` and `normalize_remote_path` read a server path as POSIX bytes split on `/` alone (a `\` is a name
  character, `C:` a name), and `InMemoryVolume::canonicalize` walks its app path's names split on `/` (a name that isn't
  UTF-8 resolves by its escapes, which key its row, never lossily).
- **A listed name joins its folder through `app_path::ListedFolder`**, the one rule the scan walk, the listing patcher,
  and `unpicked_app` share: the folder's canonical twin is looked up ONCE (a walk level, not per entry), a folder with
  one joins by the app path's own join (`child_name` is that join backwards, for reading many paths of one folder), and
  a row-spelled folder with none (a relative `src/album` a volume anchors under its own root, read at a row door) joins
  by text with a `/`, as POSIX's `Path::join` did, ❌ never a refusal that drops a walk's children or a pane's patch. A
  name that isn't one plain name fails the walk as `InvalidName`, naming the name AND the folder that listed it. Joining
  such a name is what the walk must never do: `Path::join` of `""`, `.`, or `..` re-lists the folder or its parent
  forever, and `a/b` walks a different subtree. Failing beats skipping: a skip would let a delete or copy count a folder
  as whole that isn't. No real server lists such a name (S3, NFS, and ADB drop them at the listing; SFTP, WebDAV, git,
  and restic only from a hostile or broken source). Cost: about 100 ns per entry against `Path::join`'s 50 (release,
  200,000 names, 2026-11-19); the per-entry canonical check it replaced cost 530 ns, 2.4 µs under a top with a trailing
  `/`. The boundary's `ScanRecorder` and `ScanOutages` take the walk's app paths as they are. Lives in
  `src/app_path/listed_folder.rs`; pinned in `lenient_test.rs` (`a_listed_folder_*`).
- **`InMemoryVolume` keys its store by `AppPathBuf`** (`src/volume/in_memory/keys.rs`): `normalize` takes `&AppPath`
  (empty or `.` is `/`, a rooted or scheme path stays, a relative one goes under `/`; a drive path is rooted only on a
  Windows host, so on macOS and Linux `C:/x` keys as `/C:/x`, as `Path` read it), and parent, name, subtree, and rename
  re-keying are the app path's own arithmetic, so `/a\b.txt` is one name in `/` on every host and `foo\..` a name. A
  listing's `name` and `path` carry the key's `wire()` (`keys.rs::row_text`, escapes live, so a row names its own key);
  an error's path decodes an escaped name and spells it lossily (`keys.rs::lossy`). The per-entry test helpers
  (`set_modified_at`, `set_carried_metadata`, the `set_reported_*` and `set_*_failing` hooks) take a `FixturePath`, an
  app path as is or a `std::path` value, so a typed cell needs no `std::path` value to point at an entry; a `std::path`
  argument (and `plant_symlink`, the builders) crosses once through `in_memory.rs::app_of`; the scan recorder takes the
  typed keys as they are. Pinned by `in_memory_test.rs::a_backslash_is_part_of_a_name_on_every_host`.
- **`ChildName` refuses by the host's flavor** (`is_plain_name`): on Windows also `\` (a separator) and `:` (a stream,
  or a drive-relative path), since a native join would land the item in a subfolder or a stream. Reserved names and
  trailing dots and spaces pass: NTFS holds them, and only the plain form refuses them (`NotPlainSafe`). A walk that
  joins a listed name onto a remote destination takes `AppName` instead, which keeps `12:00 notes` from a Linux server
  one name on every host (`cmdr-operations`' `transfer/volume/DETAILS.md` § "Listed names are untrusted").
- **The typed twins of `Path`'s methods are a trait, `PathArithmetic`** (`parent`, `file_name`, `extension`,
  `file_stem`, `with_file_name`, `join`, `starts_with`, `strip_prefix`, `rebase`), ❌ never inherent: a call site that
  read a `Path` and now holds a typed value would otherwise answer `x.file_name().is_some()` the typed way, silently.
  Opt-in makes the switch a deliberate `use`, made under the file's pins. Pinned by
  `src/app_path/arithmetic_is_opt_in_test.rs` (the call resolves to a probe trait, so an inherent method or an imported
  trait fails the build).
- **The row doors are the only way to a non-canonical app path** (Decision/Why): `AppPath::from_listed_row` (a row's
  text a backend spelled) and `AppPathBuf::from_native_row` (an OS path, each name spelled losslessly through this
  host's alphabet) keep the text as spelled (a trailing `/`, a `//`, an archive's relative `dir/a.txt`, a Windows native
  `C:\x\y`) and refuse only an empty path and one holding a `..` name. They're the doors for a root the OS or a mint
  spelled and for a cell pinning a non-canonical spelling; `app_path!` and `from_normalized` refuse such text. The way
  back is `AppPath::to_native_row`, `from_native_row`'s exact inverse (the OS path a row-door value was read from,
  escapes decoded); `to_native` refuses a row spelling `NotCanonical`, so a body crosses its canonical twin
  (`to_canonical()`) instead. Why no unchecked door: a transition bridge (`legacy_unchecked` / `as_std_legacy`) once
  carried any `std::path` text both ways, and on Windows a POSIX volume's byte escape has no OS spelling, so a round
  trip through it re-escaped the escape as literal text and named a different file. The property cells compare the
  type's arithmetic with `Path`'s on ANY OS text through a test-only door, `AppPath::os_spelling_for_test` (in-crate,
  `cfg(test)`; `to_native_row` is its inverse): `properties_test.rs` § `spelling_unix` (an OS spelling never normalizes,
  and comes back byte for byte, ❌ never compared with `Path ==`, which ignores a trailing `/`), `spelling_windows`, and
  `spelling_arithmetic_unix`; `lenient_test.rs` pins the arithmetic on row spellings and the row doors themselves.
- **Cost**: `join` is one `String` sized exactly; `parent`, `file_name`, `names`, `starts_with`, `strip_prefix`, the
  comparisons, and the listed-row door over valid text allocate nothing (`tests/app_path_allocations.rs`, a counting
  allocator, `the_listed_row_door_borrows_valid_text`). A listed entry costs one allocation where the old
  `PathBuf::join` then `to_string_lossy().into_owned()` cost three.
- **Wire**: `Serialize` writes `to_text` and `Deserialize` reads `from_text` (#1524 follow-up), so a path crossing to
  the frontend and back meets the app's literal doors as the same value; `specta::Type` is a plain `string`
  (byte-identical for every path holding no plane-16 private-use code point, so `bindings.ts` doesn't change). With
  escapes live `to_text` is the value's own spelling, any name included (`serde_impls.rs`, pinned by
  `text_test.rs::the_wire_writes_and_reads_the_text_pair`). In-process formats only: persisted DTOs keep `String`.
  `AppNameBuf` is the same pair for one name (`AppName::to_text`, read back through `from_listed_text`).
- **`wire()` is the text a value crosses IPC, a store, and a log as** (`src/app_path/wire.rs`, the one named door out;
  the types have no `Display`): `to_text`, the value's own spelling with escapes live. For every value a listed row's
  text made (`from_listed_row`, `from_listed_text`) it's that text byte for byte (property-tested in
  `src/app_path/wire_test.rs`), so a carrier that held a `String` and now holds the typed value hands out the same
  bytes. The `PartialEq<str>` family compares that wire text exactly, as the `String` did (❌ never a path comparison:
  `Eq` between two app paths is component-wise), and `LogPrivate` takes the types directly (`log_private::LogText`),
  logging the wire text. ❗ A row's field leaves as `X.name.wire()` / `X.path.wire()`, ❌ never through the own
  spelling: `wire()` is what the field's old `String` held, byte for byte, and `Serialize`, `LogPrivate`, and the
  `PartialEq<str>` family read that same text.
- **The exits are banned by type** (Decision/Why): `as_str` and `into_string` (and `RelativeAppPath::as_str`, whose tail
  leaves through its own `wire()`) are the value's own spelling, which isn't the text a row, the wire, or a store holds
  for a name holding an escape-range code point (#1524), so `clippy.toml` bans them in every crate
  (`app-path-text-exit-ban` keeps each crate's copy whole), and `Display` is gone
  (`lenient_test.rs::no_app_path_type_displays`). Text leaves through `wire()` or `to_text()`. A backend asking an
  escape question reads the typed views (`holds_escape`, its own alphabet's `native_text_in` / `to_native_bytes` /
  `to_native_units`, and on a name `native_text` / `native_bytes`, what a `std::path` name's `to_str` / bytes read);
  this crate's own escape-aware code reads the spelling through the crate-private `spelling()`; the few reasoned
  `#[expect]`s: § "Keeping it that way". A relative tail steps up typed (`RelativeAppPath::parent`), ❌ never by
  splitting its text.
- **`PathArithmetic::file_name`, `file_stem`, and `extension` answer `Option<&AppName>`** (Decision/Why: a bare `&str`
  was the path's own spelling, an unbanned exit), the type a row's name is: a slice of the path, no allocation. A caller
  sends it with `wire()`, shows it with `shown()`, asks an escape question through the views above, and checks a known
  extension with `AppName::eq_ignore_ascii_case` (an escape is never ASCII, so the own spelling answers it). A `&str`
  keyed lookup takes `&*name.wire()`; a map built from these names keys by `&AppName`. Two splits depart from `Path`
  (Decision/Why: an `AppName` is never empty, `.`, or `..`, so the invariant beats `Path`'s quirk): `a.` has no
  extension (`Path`: an empty one), and `..x` / `...` are their own stem with no extension (`Path`: the stems `.` and
  `..`). A caller that must number or rescue a name exactly as the native namer does splits the lossy text itself
  (`cmdr-operations`' `unique_name::stem_and_extension`).
- **`FileEntry.path` is an `AppPathBuf` and `.name` an `AppNameBuf`** (Decision/Why: the last untyped carriers of app
  text, the gate's first half). A row's text enters through the listed doors (`FileEntry::from_listed_text`, which is
  `AppName::from_listed_text` plus `AppPath::from_listed_row`; tests take `FileEntry::test_row` / `test_at`), so a loose
  row (an archive's relative `dir/a.txt`, a remote root's trailing `/`) keeps its bytes, and the wire mirror
  (`src/entry/wire.rs`) writes `wire()`: `bindings.ts` and every wire byte stay as they were. `Deserialize` reads the
  path back through the same listed-row door, ❌ never `AppPathBuf`'s own (which normalizes). ❗ Consequences: a row
  can't carry a name that isn't one plain name (empty, `.`, `..`, a `/`, a NUL) or a path that climbs, so a hostile
  listed name is refused where its backend makes the row, ❌ not by a walk that meets it later; `==`, `Hash`, and `Ord`
  between two rows' paths are component-wise (bytewise for text, before), so a sort that must keep its old order
  compares `wire()`.
- **`FileEntry.label`: a row whose shown name isn't a file name** (Decision/Why, David 2026-12-08): a git commit
  (`<sha> <subject>`), a stash, a ref like `feature/foo`, a submodule named `libs/foo`, a device's, share's, or server's
  row. No `AppNameBuf` can hold such text, and a row must never pretend to be a file it isn't, so `FileEntry::labeled`
  keeps `name` the path's own last name (a root's: the label when it's one plain name, else a scheme root's authority,
  so `InMemoryVolume`'s `sftp://host` root row lists with the empty name it always had) and the shown text in `label`,
  which the wire mirror sends as `name`: `bindings.ts` and the frontend see no change. The name-decided flags (hidden,
  package, archive, icon) read the label, as they read the `String` name before. `listed_name()` is the text the
  frontend knows a row by: readers that show, sort, filter, or key rows by it read that, ❌ never `name.wire()`, or two
  branches `feature/foo` and `fix/foo` collide as `foo`. `Deserialize` leaves `label` unset (nothing reads a row back
  from the frontend). Pinned in `src/entry/label_test.rs`.
- **The shared case table**, `src/volume/path_grammar_cases.json`: the grammar rows run against both the text helpers
  and the type (both flavors, every OS); the `escapes` rows run in Rust and in the frontend
  (`apps/desktop/src/lib/path/escape.test.ts`).
- **Tests rooted in a scratch dir** take `testing::AppTestDir`: the dir plus its app path, 8.3 names expanded on Windows
  first (`GetLongPathNameW`), since a listing never shows a short name. The expansion is `app_path::expand_short_names`,
  which production's inbound crossings ask too (the Windows local volume's root). Every scratch dir already sits under
  `testing::scratch_root` (`TEMP` spelled long on Windows): `TestDir` creates there, and a load-time hook in
  `testing/platform/windows.rs` (`ctor`) points `tempfile`'s default folder there too, so a bare `tempfile::tempdir()`
  in any test binary linking `testing` reads long as well. Why: CI's `TEMP` is `C:\Users\RUNNER~1\…` while a Windows
  volume answers long, so a fixture path built from `TEMP` failed on the spelling alone. `std::env::temp_dir()` keeps
  the OS's spelling, so production code under test still meets a short `TEMP`.
- **A cell that needs the boot volume** takes `TestDir::on_system_drive` (`testing::system_drive_scratch_root`): the
  Windows lane keeps `TEMP` on the runner's `D:`, its own volume, so `scratch_root` isn't `root` there. On Windows it's
  `scratch_root` when that's on `%SystemDrive%`, else `%LOCALAPPDATA%\Temp`; elsewhere `scratch_root`. The choice is the
  pure `pick_system_drive_scratch`, tested on every OS (#1503).

### Typed `..`: the volume answers it

People type and paste `..` all the time (`../foo`, a build log's `/opt/app/lib/../share`), and agents do too. Refusing
it is wrong UX; resolving it by text alone is wrong across a POSIX symlink, where the OS resolves `/a/link/..` to the
link TARGET's parent. The rule: `..` means what the volume holding the path means, answered once at the input boundary,
before the text becomes an `AppPathBuf` (`typed_path::resolve_typed_with`, behind the app's `TypedPathHost`).

- **One resolver** for every typed or machine-handed input: go-to-path, the CLI's path arguments, deep links, and the
  MCP tools. It expands `~`, parses with `from_external_text`'s rules (`from_person_typed`'s for the address bar and the
  go-to dialogs) but keeps `.` and `..` as tokens, picks the volume, then walks the names left to right holding a
  normalized prefix.
- **A relative input's leading `..`s** step up from the pane's folder by text, as the pane's `..` row, Backspace, and a
  shell's `cd ..` do, clamped at the volume root.
- **Every other `..`** asks `Volume::parent_for_dot_dot` (`volume::dot_dot`). The default is the lexical parent. The
  POSIX local disk and SFTP override it: when the prefix's last name is a symlink (`lstat`, SFTP `LSTAT`), resolve that
  ONE link and take the target's parent (`parent_across_links`). A target is read as POSIX bytes on every host (split on
  `/`, its absolute head handed to `LinkReader::absolute_target` as bytes, each name below through
  `AppNameBuf::from_native_bytes`), so a target that isn't UTF-8 is followed to the folder its bytes name, ❌ never
  refused or spelled lossily, and an SFTP target spells through the server's alphabet even on a Windows host.
- **Windows keeps the lexical default on purpose**: Win32 resolves `..` lexically before the filesystem sees it
  (`GetFullPathNameW`), so lexical IS what Windows means, and the verbatim form `to_native` emits refuses `..` outright
  (`ERROR_INVALID_NAME` on a drive, `ERROR_BAD_PATHNAME` over UNC). (Verified on Windows 10 22H2, the builder, by hand,
  2026-11-18: through a junction and a directory symlink, `lk\j\..\marker` opened `lk\marker`, and `del lk\j\..\victim`
  removed `lk\victim` and left `real\victim`; Explorer and `cmd` read it the same way, so lexical is also the safe
  answer for a delete there.) SMB stays lexical too (the protocol has no `..`; a Windows client resolves it before
  sending). S3, MTP, ADB, archives, and the virtual volumes have no links, so lexical is exact.
- **Faithful by default**: only a `..` that crosses a symlink changes the text; everything else stays as typed. That's
  why go-to-path refuses `canonicalize` (it needs the whole path to exist and rewrites every link in the shown path); a
  prefix that doesn't exist is no link, so the nearest-ancestor case keeps working.
- **What a person sees vs an agent**: a `..` above a volume's root clamps there for a person (go-to-path, the CLI) and
  refuses typed for an agent (`OffRoot`). A volume that times out answering (a hung mount) refuses with the two-layer
  timeout's answer, ❌ never a lexical guess. The UX half: `apps/desktop/src-tauri/src/go_to_path/DETAILS.md`.
- **The transfer dialog's destination box** has a rule on top, `typed_destination::resolve_destination`, over the same
  `TypedPathHost`: the box is volume-relative, so the text before the first `..` anchors on the volume's root, the
  resolver walks the rest, and a place off the volume is refused. The desktop (`commands/wire_path.rs`) and the browser
  demo (`operations_host/commands/mod.rs`) both call it for every check and every start, so the dialog and the write
  can't disagree. Each host keeps the volume pick, the deadline, `~`, and the refusal's wording.
- **A host may spell the answer its own way** (`TypedPathHost::spelled_as_listed`, the typed place by default): the
  desktop writes a Windows 8.3 short name long there, before the destination rule checks the volume.
- Pinned by `typed_path_test.rs` and `typed_destination_test.rs` (every OS), `cmdr-local`'s `local_posix_link_test.rs`,
  and `cmdr-sftp`'s `dot_dot_test.rs`.

### Design decisions the type rests on

- **Our own type, ❌ not a crate.** Rejected: `camino::Utf8Path` (UTF-8, but std's Windows rules on Windows, the very
  bug) and `typed_path`'s Unix paths (POSIX rules everywhere, but `C:/x`, `//server/share`, and `sftp://h/x` read as
  relative, so `parent` and `starts_with` don't clamp at the root). Neither knows our roots or MTP pick segments.
- **An owned and borrowed pair over a `str`** (`AppPathBuf` / `&AppPath`). Rejected: a root plus `Vec<String>` (an
  allocation per name, no borrowed form, can't borrow a `FileEntry.path`), and one owned type (every `Volume` call would
  clone, and `parent` couldn't be a slice).
- **`Path`'s method semantics are NOT mimicked.** `Path::join` with an absolute argument replaces the base and keeps
  `..`; an app path that silently did otherwise would change macOS behavior in bodies nobody reread. So each crate
  converted its arithmetic deliberately, under its pins, with macOS and Linux byte-identical except where a commit
  flipped a pin on purpose with a before/after (the lossless non-UTF-8 name was the last). `PathArithmetic` is opt-in
  for the same reason.
- **Typed native refusals, ❌ never `Option`**: a `None` becomes "not found" upstream, hiding an ADS-shaped name or a
  wrong-flavor path.
- **Case is the volume's.** Rejected: a case-folding flag on the path (two equal-looking paths would hash apart by where
  they were made); folding takes the volume's `NameRules`.
- **A link's target stays raw** (`read_link_target`, `create_symlink`'s `target`): its text is whatever the link holds
  (relative, or native on Windows), ❌ never an app path to do arithmetic on.
- **A `Volume` method gets an absolute path**: callers that passed `""`, `.`, `/`, or a relative tail pass
  `volume.root()` or a `join_relative` from it; `root_anchored` is for wire input only.
- **The POSIX `/` root stays a valid value on Windows**, fenced at both edges (see above). Rejected: a `mem://` root and
  rewriting about 4,800 test literals, which buys nothing the two fences don't.
- **`Eq` and `Hash` stay component-wise while row spellings exist**: over canonical values alone bytewise would answer
  the same (the hybrid-comparison property test proves the equivalence), but a row door still makes `/a/` and `//x`,
  which bytewise would split from `/a` and `/x`. `Ord` stays component-wise for the sorted stores either way.
- **One file can have several app paths on Windows** (`D:/x`, `//localhost/D$/x`, a `subst` drive, a junction, an 8.3
  spelling), and `Eq` keeps them apart on purpose: equality is exact, and the root fold only picks a volume. ❌ Nothing
  decides "same file" or "inside" by app path; that's canonical native paths or `file_identity`. The rules for the write
  engine, and the identity walk that closes the loopback-share recursion (#1639):
  `crates/cmdr-operations/src/transfer/volume/DETAILS.md`.

### Keeping it that way

The escape hazard (§ "App paths") means no app text may become a `std::path` value. A text scan can't prove that: no
lexical rule sees app text arrive through a `let`, a closure, `.into()`, an `impl AsRef<Path>` parameter, or a `format!`
join (the type's second review found the first scan's 101 sites a fraction). So the sound gate is the type's, in two
halves, and the checks are tripwires and meters on top.

- **The type half: no conversion.** No app-path type implements `AsRef<Path>`, `AsRef<OsStr>`, `AsRef<str>`,
  `Borrow<str>`, `Deref<Target = str>`, `Into<PathBuf>`, `Into<OsString>`, or `Into<String>`, held at compile time
  (`lenient_test.rs::no_app_path_type_converts_to_std_path_or_its_text`), so `Path::new(&p)`, `PathBuf::from(p)`,
  `.into()`, and an `impl AsRef<Path>` parameter fed a typed value don't compile. That's sound for every carrier that's
  typed, which is why every carrier of app text is: `FileEntry.path` / `.name`, every IPC parameter (`from_wire` at the
  command edge), and every store read.
- **The exit half: the text exits are banned by type.** `as_str` / `into_string` on the four types and
  `RelativeAppPath::as_str` are in `clippy.toml`'s `disallowed-methods` (type-resolved, so a function pointer or a `let`
  hop can't hide one), every crate's `clippy.toml` copy kept whole by `app-path-text-exit-ban`, and `Display` is gone
  (`lenient_test.rs::no_app_path_type_displays`). A reasoned
  `#[expect(clippy::disallowed_methods, reason = "own-spelling round trip: …")]` sits only where text goes straight back
  to a door that reads the own spelling (the destination anchor, `cmdr-operations`' `routing/destination.rs`; the size
  count's volume-relative names, the app's `listing_index_sizes/count/measure.rs`): `wire()` there broke a literal
  escape-range code point's anchor. Text leaves through `wire()` / `to_text()`, which stay open: they're how a row, a
  store, IPC, and a log get text.
- **`app-path-std-bridge`, the permanent ban** (zero tolerance, no allowlist): app text handed to `Path::new`,
  `PathBuf::from`, `OsStr::new`, or `OsString::from` (a `FileEntry` field, `wire()` and `to_text()` included), a bare
  path- or name-shaped identifier handed to one, and, production and tests alike, OS text (`to_str()`,
  `to_string_lossy()`, `.display()`) handed on one line to an app-spelling door (`from_app_spelling`,
  `from_normalized`), the reverse trap that turns a literal escape code point live. It closes the gap `wire()` leaves
  open, as far as a line scan can see. Native text stays off it two ways, each per site, ❌ never a path-wide exemption:
  a native PATH arriving as text crosses a named door (`cmdr_fs::native_text`: `os_path`, `os_path_buf`, `env_path`, or
  the app's `src/native_text.rs`), and text that's native or no path at all takes `// allowed-native-text: <reason>` (an
  unused one fails). Its `stdJoin` budget, empty since every remaining site was typed or reasoned native, refuses the
  write engine's untyped `std::path` joins of a name onto a folder (on Windows `/share` joined with a name gives
  `/share\name`, one name to a POSIX volume); a native local join takes `// allowed-std-join: <reason>`.
- **`app-path-native-crossing`, the meter**: every call of a native door (`to_native`, `to_native_plain`,
  `to_native_row`, `native_if_any`, `from_native`, `from_native_row`) in production code outside this module counts per
  file, on a ratchet that only shrinks, so a new crossing is a reviewed decision.
- How each check matches, and its allowlist: `scripts/check/checks/DETAILS.md`.

### Invariants

- macOS and Linux listings, wire paths, store rows, and sort orders don't change by spelling; `bindings.ts` carries
  every app path as `string`.
- No `From` / `AsRef` / `Deref` exists between `Path` and an app-path type (compile-asserted in
  `app_path/lenient_test.rs`).
- `to_native` and `from_native` refuse typed, never with a bare `None`; `from_native` then `to_native` is the identity
  on every byte or unit, and no path is ever built from a lossy spelling.
- Every native name has exactly one app spelling (the canonical form), and `FileEntry.name == path.file_name()`.
- No surface a person or an agent reads shows a raw escape code point; typed text never carries a live one.
- A typed `..` is resolved by the volume that holds the path, never by text alone across a link; `from_wire` never
  resolves `..`.
- The row doors never normalize: `from_native_row(p)` then `to_native_row` has `p`'s exact bytes; nothing else makes a
  non-canonical app path.
- No app text reaches a `std::path` constructor (`app-path-std-bridge`), and the OS takes an app path only at a native
  door (`app-path-native-crossing`).
- A walk never drops a child silently; a skip is counted and reported on the op.
- Equality and hashing are exact (no case or Unicode folding); `Eq`, `Hash`, and `Ord` match `PathBuf`'s component
  reading on POSIX-shaped UTF-8 paths.
- `to_native` never yields a drive-relative or rooted-without-drive Windows path, nor a name holding `:`; no path
  reaches a Windows API without `\\?\` unless `to_native_plain` made it, and that form never names a different file.
- The operation log reconstructs every root shape it interned; `RemoteRoot` refuses a path off its root, by whole
  components after `..`, both ways.
- A listed entry costs at most the allocations `tests/app_path_allocations.rs` pins.

## Reading only what's on this device

`cloud_files::read_on_device` reads a file for something nobody asked to open (a picture tile, getcmdr/cmdr#2157), so it
must never make a cloud provider download it. The rule: ask where the bytes are, open, ask again, read.

- **"Couldn't tell" doesn't open.** `BytesPlace` has three answers where `is_online_only_at` has two, and that one says
  `false` for a file it can't read. ❌ So never gate an open on it. The caller hears `NotRead::OnlineOnly` or
  `NotRead::Unknown`, and only the first may wear a cloud badge.
- **The second ask closes the race** with a provider that frees the file in between. On Windows an open handle blocks
  the freeing (`ERROR_CLOUD_FILE_IN_USE`), so what's here once the file is open stays for the read. Renaming and
  deleting still work over that handle, which shares both. ❌ Don't lean on `FILE_FLAG_OPEN_NO_RECALL`: it covers the
  open, and reads through it have been reported to download anyway (public reports read 2026-12-23, not tried here).
- **On macOS nothing holds the file**, so `SystemFiles` turns downloads off for the thread while the file is open
  (`setiopolicy_np`, `IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES`, Apple's TN3150): a read of a stub answers `EDEADLK`,
  which comes back as `OnlineOnly`. The policy is the thread's, and pool threads run other work next, so its guard puts
  the old one back and isn't `Send`. Real stubs in iCloud Drive and Dropbox stayed `SF_DATALESS` through an image-index
  pass, a search grid (two freed after it opened), and a rename review (verified on macOS 27.2, by hand, 2026-12-24).
- **A link is asked about where it leads**, because the read follows it. Windows follows it one folder record at a time,
  so asking opens no placeholder.
- **A reader pickier about what it opens brings its own open** (`SystemFiles::opened_by`), and still gets the switch:
  the image index refuses links and pipes this way.
- **The files are a seam** (`DeviceFiles`): only a provider can make a stub, so a test hands in files that report one
  and fail when they're opened.

## The browser build

The engines build for `wasm32-unknown-unknown` (`crates/cmdr-demo`, the website's demo), so this crate does too. A
browser has no host filesystem, user database, threads, or C toolchain, and the gates are as few and coarse as that
allows:

- **Host-only deps** sit in `Cargo.toml`'s `cfg(not(target_family = "wasm"))` table (tokio's `rt-multi-thread`) and, for
  the Unix-only ones, its `cfg(unix)` table: `libc`, `uzers`, `xattr`, `exacl`, none of which builds for Windows (or has
  a Windows job here). `dirs` stays unconditional (it answers `None` there). The wasm table adds `uuid`'s `js`
  randomness and `rt`'s browser half (`web-time`, `wasm-bindgen`, `wasm-bindgen-futures`).
- **Code gates say which kind of host it needs**: `cfg(cmdr_host)` (set by `build.rs` through `cmdr-platform-cfg`) for
  anything a desktop OS has and a browser doesn't (`rt`'s tokio half, the fallback runtime), `cfg(unix)` for a POSIX
  call (owner names, xattrs, ACLs, mode, the umask probe). ❌ Not `not(target_family = "wasm")`: it read as "a Unix
  host" and would hand Windows the POSIX bodies. The crate root refuses any target outside both
  (`docs/guides/platform-seams.md` § Unknown targets).
- **One whole module is host-only** (`lib.rs`, `cmdr_host`): `mapped_file_faults`. Its generation counter is on every
  desktop OS; the `SIGBUS` half (`recover`, `mmap`) is a Unix-only extra of its `platform/` seam, and Windows installs
  its own handler (`platform/windows.rs`).
- **Platform seams with a Windows arm** (`docs/guides/platform-seams.md`): `metadata/platform/`, `durable/platform/`,
  `file_identity/platform/`, `dir_read/platform/`, `os_error/platform/`, `entry/platform/` (owner names),
  `cloud_files/platform/` (the placeholder reader), `file_provider/platform/` (the domain marker), `name_fold/platform/`
  (`normalize_for_comparison`), `private_file/platform/` (the owner-only DACL), `held_folder/platform/`, and
  `mapped_file_faults/platform/`. Which Windows arms are still honest stubs, and the task that owns each:
  `docs/specs/windows-port-plan.md` § "Windows build state".
- **`finder_tags` keeps its names there and loses its codec**: the name rule (`tag_key`) is what a listing filters by,
  so it builds everywhere; `decode`, `decode_strict`, and `encode` need `plist`, a host-only dep.
- **SQLite builds for the browser too**: `rusqlite` is an ordinary dependency, and on `wasm32-unknown-unknown` it links
  `sqlite-wasm-rs`, which compiles `sqlite3.c` with the pinned conda LLVM clang the wasm build script installs
  (`scripts/build-demo-wasm/toolchain.go`); Apple's clang can't target wasm32. `sqlite_util` is the same code there. A
  path opens on `sqlite-wasm-rs`'s memory VFS (files keyed by path, shared between connections, gone on reload), and
  `journal_mode=WAL` quietly stays `delete` (no shared memory). The slab still has to be installed before the first
  connection, as natively: a connection opened first makes `ensure_shared_page_cache` answer `TooLate` (verified on
  `sqlite-wasm-rs` 0.5.5, SQLite 3.53.0, a Node run of the real op-log store, 2026-11-04).
- **The browser SQLite needs a host**: from `sqlite-wasm-rs` 0.6, `sqlite3.c`'s clock, sleep, and entropy calls are
  `rust_sqlite_wasm_host_*` imports that only its `wasm-bindgen` feature defines, and rusqlite doesn't turn it on. So
  `cmdr-fs` names `sqlite-wasm-rs` for wasm with that feature (and `lib.rs` marks it used); drop it and the `.wasm`
  fails to link on those symbols (`sqlite-wasm-rs` 0.6.3 via rusqlite 0.42, `desktop-rust-demo-wasm`, 2026-11-17).
- **The rest answer as "the platform can't hold this"**, the way the Linux branches already do for macOS-only classes:
  ACL, mode, and xattr reads find nothing, writes report `ClassOutcome::NotApplicable`, the umask is the `022` fallback,
  owners resolve to their numeric id, `open_parent_folder` opens nothing, and `Acl` wraps `Infallible`, so no code path
  can hold one. Those stand-ins are `src/metadata/platform/wasm.rs`, one arm of the metadata seam.
- **`rt` is the executor and clock every engine names** (`src/rt/`, `pub`), shared by `cmdr-listing` and the write
  engine. Natively it's re-exports plus one-line forwards: `Runtime` is `tokio::runtime::Handle`, `rt::Instant` is
  `std::time::Instant`, `rt::time::Instant` is tokio's, and `rt::now()`, `rt::since()`,
  `rt::time::{now, sleep, sleep_until, timeout}` call the `std` / tokio function of the same name, so desktop runs the
  same code (`start_paused` test clocks included). In the browser (`src/rt/wasm.rs`) `Runtime::spawn` is
  `wasm_bindgen_futures::spawn_local` behind a `oneshot` `JoinHandle` (dropping it detaches, as tokio's does),
  `spawn_blocking` runs the closure inline, `Instant` is `web-time`'s, and `sleep` is a `Send` `setTimeout` future. Why
  a seam and not a runtime: `std::time::Instant::now` panics on that target, which takes tokio's whole time driver with
  it, and a page has no thread to run a runtime on (`crates/cmdr-demo/DETAILS.md` § "Decision").
- **`VolumeHost::runtime` hands out `rt::Runtime`**, so a backend and an engine spawn on the same executor on either
  target. The fallback is `cmdr-fs`'s multi-threaded runtime natively and the page's event loop in the browser
  (`volume/host/runtime.rs`).
- **Enforced per engine crate** (`cmdr-listing`, `cmdr-operations`, and `cmdr-archive`, which links into the demo
  through `cmdr-operations`): its `clippy.toml` `disallowed-methods` refuses every direct clock read, timer, and
  ambient-runtime lookup (`Instant::now` / `elapsed` on both clocks, `SystemTime::now`,
  `tokio::time::{sleep, sleep_until, timeout, interval}`, `Handle::current`), and `rt/` opts out with one `#[allow]`.
  Method bans, not `disallowed-types`: natively `rt::Instant` and `rt::Runtime` ARE the `std` and tokio types, so a type
  ban would fire on the seam itself. `desktop-rust-demo-wasm`'s smoke test backs it at runtime. This crate's own
  `clippy.toml` carries the clock half of that list (not the spawn bans: `deadline` and the fallback runtime spawn on
  the ambient runtime by design), because `InMemoryVolume`, the scan clocks, and `deadline` run in the browser too;
  `testing/` opts out with a reasoned module-level `#[allow]`, and `lib.rs` lifts the bans for its own tests.
- **What else `rt` carries for the write engine**: `rt::wall_now()` (`std`'s `SystemTime`, re-based from the page's
  clock in the browser; a `testing` build can stop it process-wide with `rt::freeze_wall_clock`, which the generated
  write sequences do so a replayed archive edit dates its new entries the same way), `rt::spawn_ambient` (`tokio::spawn`
  natively, the page's loop in the browser; only for `deadline`'s ambient design),
  `rt::task::{JoinSet, Id, AbortHandle, yield_now}` (tokio's natively; in the browser a set over `spawn_local` that,
  like tokio's, aborts what's left when dropped, whose `spawn_blocking_on` runs the closure inline and enters it as an
  already-finished task that joins in turn, and a macrotask yield so the page paints and fires timers, which tokio's
  microtask-shaped yield with no runtime would starve), and
  `rt::time::{timeout_at, interval_delayed, Interval, Elapsed}`. In the browser `JoinError::is_panic` is always `false`:
  `panic = "abort"` ends the module first. `smoke.mjs` runs `rtSelfTest` (`src/rt_self_test.rs`) against the real
  `.wasm`: join order, abort, inline blocking work in a set and in `deadline::blocking_typed_result_with_timeout_on`,
  drop-aborts, a yield that lets a timer fire, what 100 yields cost, `timeout_at`, the interval, the wall clock.
- **The browser's yield is a turn, ❌ never `setTimeout(0)`** (`rt/wasm.rs`'s `Turns`, picked once as React's scheduler
  picks it): one shared `MessageChannel` in a browser (each message a task of its own, interleaved with timer tasks),
  `setImmediate` where the host has it (Node: the smoke and the golden replay). Both are macrotasks (paint, input, and
  due timers run first), but browsers clamp a nested timer to 4 ms or more, and the copy engine yields once per 64 KiB
  chunk (`CheckpointStream`), plus the device's own breaths. Measured on the demo's 40 MB/s device, a 120 MB file: 7.2
  MB/s (16.7 s, about two clamped timers per chunk) on `setTimeout(0)`, 39.8 MB/s (3.0 s) on turns; the 1,200-file
  delete went from 365 to 200 ms, its longest gap between two timer ticks from 16 to 24 ms, under the smoke's 50 ms
  (headless Chromium 1248 via Playwright on the built module, M-series Mac, 2026-11-04).
- **Why not a `MessageChannel` in Node too**: Node drains a port's queue in one go, messages posted meanwhile included,
  so one shared channel starved every timer for the whole delete (3 s without a tick); a fresh channel per turn is a
  native handle each and held it up to 130 ms between ticks (Node 26.12, the smoke, 2026-11-04). So the Node smoke runs
  the `setImmediate` arm, and only a browser runs the channel arm. `rtSelfTest` fails when 100 yields cost 50 ms (a
  timer-backed yield cost 112 ms in Node).
- **`Path::is_absolute` is always `false` on that target** (it has no notion of a filesystem root). Code the browser
  build runs checks a leading `/` instead (`crates/cmdr-demo/src/tree.rs`); `InMemoryVolume::normalize` gets the right
  answer anyway, because joining a rooted path onto `/` replaces it.

Desktop behavior is unchanged: each native path keeps its old body, a few moved into a gated helper of their own
(`entry.rs`'s `user_name_of`, `metadata/platform/`'s `open_parent_folder`).

## OS error classes

`os_error::OsErrorClass` is what an OS error code MEANS, and every caller that decides on one (the listing error's
reason, `transport_fault`, the write engine's error mapping and fsync rule, the app's stale-mount promotion) matches the
class, ❌ never the number: errnos differ per OS (`ENOTEMPTY` is 66 on macOS and 39 on Linux) and Windows hands back
Win32 codes. The code itself still travels where it did (`VolumeError`'s `raw_os_error`, a write error's `errno`)
because it's the OS's own diagnostic, shown in the technical details and kept across IPC unchanged;
`VolumeError::os_class` reads it. Each OS's table sits behind `os_error/platform/`: the POSIX names both Unixes share,
macOS's BSD extras, the Win32 and Winsock codes, and none in the browser build. `InUseByAnotherApp` (a Windows sharing
or lock violation) has no Unix code, so no Unix errno produces it (`src/os_error/tests.rs` sweeps every errno to 4096;
`EBUSY` is `Busy`).

## Reading a folder whose drive can leave

`std`'s Unix `ReadDir` asserts on `closedir`'s answer when it drops, passing only `EINTR` (verified in Rust 1.100.0,
`std::sys::fs::unix`'s `impl Drop for DirStream`, 2026-12-03). macOS answers `ENXIO` when the drive under an open
listing leaves, so the drop panicked whichever thread was reading: a background thread in getcmdr/cmdr-reports#140.
`walkdir` and `std::fs::remove_dir_all` hold the same stream. Windows' `FindClose` answer is only `debug_assert`ed, so
it can't panic a release build.

- **`dir_read` is the one reader.** On macOS and Linux it's `opendir` / `readdir` / `closedir` over libc; on Windows and
  in the browser it wraps `std`'s (and a size walk on Windows lists in bulk, § "A size walk lists in bulk"). The types
  mirror `std`'s (`DirEntry::path`, `file_name`, `file_type`, `metadata`), with its own `FileType` (dir, file, link,
  other), because `std`'s can't be built from a `d_type`.
- **A refused close is a non-event.** The stream is released either way (POSIX leaves a failed `closedir`'s stream
  unusable, so there's nothing to retry). `Drop` logs one `warn` on `cmdr_fs::dir_read`; `ReadDir::close` answers the
  refusal as a `CloseError` (its errno and `OsErrorClass`). `EINTR` counts as closed, as `std` agrees. The drive's
  absence reports itself through the NEXT read's error, which callers already handle.
- **Every Cmdr crate refuses the `std` and `walkdir` doors** through `clippy.toml`'s `disallowed-methods`
  (`std::fs::read_dir`, `std::fs::remove_dir_all`, `walkdir::WalkDir::new`, and tokio's two wrappers), in the root file
  and every per-crate copy (clippy reads only the nearest one). App-internal reads of the data dir go through it too:
  one rule, no "is this folder on a drive that can leave?" judgment per site.
- **`walk` reads each folder whole and closes it before yielding its first child**, so a walk holds one open stream
  however deep it goes, and a refused close lands before the walk moves on. Pre-order, depth-first, the OS's order
  within a folder. The root is followed when it's a link, as `walkdir`'s default; a link below it never is. An
  unopenable folder is one `WalkError` at its own depth, and the walk goes on. **Each path comes out once**: a second
  row of one spelling (`listed_once.rs`) is an item no path reaches, kept in `Walk::unreached` instead of handed out.
- **`remove_empty_dir` is the one way to remove a folder nobody means to empty.** macOS's `rmdir` calls a folder empty
  that holds only `._` files, and deletes them, on APFS too, so a file that was skipped, kept, or arrived meanwhile went
  with its folder. On a Mac it lists first and refuses with the OS's own "not empty"; Linux and Windows refuse by
  themselves. A `._` file that lands between the look and the call still goes: nothing in macOS's API closes that gap. A
  folder nobody may list stays, since what's in it can't be told. The cost is one open, read, and close per folder:
  about 0.4 s over 20,000 empty folders on APFS (1.3 s → 1.7 s for the removals alone, medians of five alternating runs,
  a shared 16-core Mac, macOS 27.2, 2027-01-02). The `operations-removals` check refuses a bare call here, in
  `cmdr-local`, and in `cmdr-operations`.
- **`remove_dir_all` is `std`'s algorithm over the tolerant stream**: descriptor-relative (`openat` `O_NOFOLLOW`,
  `unlinkat`), so a folder swapped for a link mid-delete can't redirect it (CVE-2022-21658); a link at the root is
  removed, never followed; a child that vanished meanwhile is fine.
- **On Windows a folder `new.` opens as itself, ❌ never as `new`** (#2225): both listings, `WalkEntry`'s reads,
  `remove_dir_all`, and `file_identity`'s by-path readers go through `disk` (§ "Names Win32 rewrites"), and the drive
  index's stats with them (`lstat_listed`, `as_listed`). The paths a walk hands back stay plain, because the index and
  the mount checks compare them. A guard asks about the very item the write engine opens, since that one goes through
  `disk` too.
- **The test seam is the close itself** (`platform::Closer`): tests swap in one that really closes, then answers
  `ENXIO`, since no test can pull a drive (`src/dir_read/tests.rs`, `walk_tests.rs`).

## A size walk lists in bulk

`dir_read::walk_sizes` is `walk` for a consumer that totals sizes (`cmdr-local`'s `copy_scan`, the app's on-demand
folder size count): the same entries, whose `WalkEntry::sized` answers the size, the node id, and the link count where
the read has one. On macOS and Linux that's the file's own `lstat`. On Windows a read per file is an open per file,
which is most of such a walk's time, so the Windows arm lists each folder through one handle
(`GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)`, `dir_read/platform/windows.rs`), whose records carry every
entry's size, attributes, reparse tag, and 128-bit id (#1830). `dir_read/platform/bulk_records.rs` reads the records,
pure and bounds-checked, so its tests run on every OS.

- **It lists a folder whole or not at all.** Any trouble (a locked folder, a record that makes no sense, a reparse point
  with no tag, a call that succeeds and writes nothing) discards what it read, and the ordinary listing reads the folder
  from scratch and words the refusal. A filesystem that refuses the query (`NotOffered`) is asked once per walk, and its
  files are then read one by one, as `walk` reads them.
- **Hard links dedup by id alone.** No directory query carries a link count, so `SeenNodes` keeps every listed file's
  id, and `WalkEntry::is_first_sighting` opens a file only when its id came up before, to confirm it has several names:
  a server that hands one id to many files must not lose bytes. The folder's own volume serial completes each id
  (`DeviceId::of_open`), so listed ids compare with `NodeStat`'s, and a walk that crosses servers through DFS keeps
  their ids apart.
- **Decision**: every listed file's id stays in memory for the walk, ❌ not a link count asked by name
  (`GetFileInformationByName`). **Why**: that call is still one per file, the cost this removes, and Windows 10 doesn't
  have it, so the walk would need this path anyway. The memory is about 10–20 MB per 1,000,000 files with 64-bit ids
  (NTFS), 20–40 MB with wider ones (ReFS), by the hash table's size, freed when the walk ends (one selected item's walk,
  for a copy scan).
- **❗ A listed size is the folder's record of the file, not the file's own.** NTFS updates it when a handle that wrote
  the file closes, and only under the name it was opened by: a file another program holds open for writing lags, and so
  does a hard link whose file was last written through another name. Explorer and the pane's own rows read the same
  records (`crates/cmdr-local/DETAILS.md` § "The Windows sibling"). ❌ So never base a data-safety decision on a listed
  size; read the file. The copy scan holds to that: the one size it feeds a decision ("overwrite smaller") is a selected
  FILE's, the walk's root, which `sized` reads off the file; sizes below the root make progress totals and the space
  check, which a short copy meets again as a full disk.
- **Decision**: a folder's total keeps the recorded sizes, ❌ no second read of files that look busy. **Why**: nothing
  in a record says that a file is open, so an exact total means an open per file again; the records are what the
  folder's own rows, Explorer, and `dir` show, so the total equals the rows it stands for; and a transfer that finds
  more than the scan counted raises its totals and says so (`cmdr-operations`' `raised_totals.rs`).
- **Measuring it**: `examples/size_walk_bench.rs`; commands and targets in
  `docs/notes/windows-port/size-walk-bulk-listing-2026-12.md`.

## Names Win32 rewrites

Win32 rewrites a plain path before the filesystem sees it: a name's trailing periods and spaces go (`C:\x\notes.` opens
`C:\x\notes`), and `aux.txt` is a device. NTFS holds all of them (Macs, Linux, and WSL make them), and a listing reports
them as they are. So `std::fs` on such a path acts on the NEIGHBOR: a delete of `notes.` would take `notes`, and a copy
of a folder holding both read one file twice (#1842). Only a verbatim `\\?\` path says the name exactly.

- **One spelling held, one rule at the call.** A native path is held, joined, and compared in the plain literal spelling
  (`AppPath::to_native_reported`), and `src/disk.rs` (`std::fs`'s calls, same names) opens it: `openable` hands the path
  on as given, or verbatim when one of its names needs it. A path that needs it and has no verbatim form (a relative
  one) is refused, ❌ never opened as given.
- **Decision**: verbatim only for the names that need it, ❌ not for every local path. **Why**: what can't change can't
  break. An ordinary path, a long one, and a share's reach `std` byte for byte as before (pinned by
  `src/disk_windows_test.rs`), so no share, redirector, or path past `MAX_PATH` meets a new form. A verbatim path held
  throughout would also be a second spelling: std compares `\\?\C:\x` and `C:\x` as different paths, and every key the
  engine compares with a walk, a watcher, or the mount table (a reservation, a Locked plan, an announced write) would
  silently miss, as 25 Windows CI cells once did (`crates/cmdr-operations/DETAILS.md` § "Key patterns and gotchas").
- **Decision**: at the call, ❌ not in the held path (verbatim from the first odd name down). **Why**: a mixed tree
  would hold two spellings under one root, so each `strip_prefix`, `starts_with`, and `parent` in the engine could miss,
  and one forgotten join would still reach the neighbor. A forgotten CALL can't happen quietly: `clippy.toml` refuses
  `std::fs` and `Path`'s own calls, on every OS, in the two crates that open paths the engine holds, `cmdr-operations`
  and `cmdr-archive`. ❗ A third one that gets such a path needs the list too: the zip mutator had none, so a move of
  `notes.` into an existing zip packed `notes` and then deleted the only `notes.`.
- **`\\.\C:\x\notes.` and `//?/C:/x/notes.` aren't verbatim**: Win32 rewrites both (`GetFullPathNameW`), so `openable`
  refuses one holding a name like that. Only `\\?\` and `\??\`, backslashes and all, are taken as they are.
- **What `openable` costs**: one scan of the path's bytes, no allocation, nothing on macOS and Linux.
- **A raw `W` call** (`FindFirstFileExW`, `GetVolumePathNameW`) takes `openable`'s path, or `to_native`'s.
- Tested on every OS as data (`plain_form_names_another`, `src/app_path/reported_test.rs`), on Windows by `disk`'s own
  cells and `cmdr-operations`' `windows_literal_name_tests.rs`. ❗ Wine 9.0 keeps such names apart but
  `GetFinalPathNameByHandleW` drops the trailing period, so `canonicalize`'s cells fail there (2026-12-23).

## A walk never loops through a link it can't see

`volume::descent` answers, for every recursive walk, whether to go into a folder it just listed. A listing doesn't
always mark links: Samba lists a Unix symlink as the folder it points to, no reparse bit (`cmdr-smb`
`links_integration_test`), so `loop -> ..` on a share reads as an ordinary folder, and a walk descending it meets the
same folder one level deeper, forever. Measured on the Samba fixture (2026-11-27, `smb2` 0.43.1): "calculate size" on a
folder holding one such link overflowed the stack and aborted the app within 0.13 s (Samba resolves each component on
its own, so the kernel's 40-link limit never applies).

- **By node, first.** `Descent` is a walk's path down as node ids; `child(node)` refuses a folder already on it
  (`Refusal::LinkLoop`), so a loop stops on its first lap, and a link to a sibling (not a loop) still counts. A folder
  learns its own id from its listing (`named`, the SMB `.` row), so a link straight back to the walk's root is caught
  too. Free where the listing carries ids: a row's `FileEntry::node_id` (`ListedNode`), filled by SMB (index numbers,
  `ListedNode::InFolder`: no volume serial in a listing, so the listing folder's device, which a folder that isn't a
  link shares) and NFS (`fsid` + `fileid`, `ListedNode::Whole`). ❌ Never `FileEntry::inode`: that means hardlink dedup
  to delete, copy, and the index.
- **By depth, as the backstop.** `MAX_WALK_DEPTH` (128) levels below the root, only for a folder with no id: a folder
  whose node was checked goes in at any depth, ❌ never capped, since a real tree can run deeper than 128 levels
  (#1541). `child_seen_through` drops the cap for a walk that sees every link and bounds them itself (the copy walk's
  links-followed count). `too_deep(depth)` is the same line for a walk that holds only a path (the network index's
  `walk_descends`).
- **Generic over the id** (`Descent<N>`, `u64` by default): SMB's scan keys on index numbers, the copy walk on `FileId`
  (device plus node), from `Volume::reached_node`. `root_under` seeds a walk with its root's ancestors, so a link to a
  folder above the walk's root is a loop too.
- **A walk using it is iterative**, ❌ never recursive: a recursive async walk overflows its stack long before 128
  levels (a 2 MiB tokio worker between 48 and 63 levels for the transfer walk).
- **A walk that FOLLOWS links into folders asks `link_walk.rs`**, ❌ never `Descent` alone: `descend_into` adds what
  such a walk needs on top, the node check on every folder it descends (the row's `node_id` for a folder the listing
  didn't mark, else `Volume::reached_node`, one call; a marked link's row names the link itself), the depth backstop
  only where listings hide links (`BackendKind::listings_mark_links`), a confirming `entry_kind` before an unmarked
  folder is left out as a loop, and, for a source that names no nodes, where a marked link leads by path
  (`Volume::resolved_path`), with `MAX_LINKS_FOLLOWED_DOWN_ONE_PATH` (8) behind it. A repeated node the stat calls a
  plain folder (a loop the server presents as a directory, or untrustworthy ids) is walked on as a folder with no node,
  so the depth backstop bounds it, ❌ never on to the path limit; a real tree 128+ levels deep under a repeated id is
  far rarer. Pinned by `link_walk_test.rs`. Each walk decides what a `LoopsBack` costs it (the copy counts a skip;
  drag-out leaves the folder out).

Users: `cmdr-smb`'s `scan_recursive` (ids, depth where none), the network index's `walk_descends` (each row's `node_id`,
depth from the volume's root where a row names none), and through `link_walk.rs` the cross-volume copy walk
(`cmdr-operations` `transfer/volume/link_cycle.rs`, every folder it descends, `transfer/volume/DETAILS.md` § "A followed
link never leads back up its own path"), the compress plan's walk (`archive_edit/fresh_plan.rs`) and drag-out's folder
fulfillment (`apps/desktop/src-tauri/src/native_drag/fulfillment.rs`). A walk over OS paths asks
`dir_read::hidden_loops`, below: `dir_read::walk` and `walk_sizes` (Calculate size, the local volumes' copy scan, a copy
into a zip, the Downloads watcher), and `cmdr-operations`' `scan_walker.rs` (the local copy, move, and delete scans and
every local preview), `locked_sources.rs`, and `carried_protected.rs`. A walk that changes what it finds through a
`Volume` over a local path asks `crates/cmdr-operations/src/mounted_walk.rs`: the volume delete
(`delete/volume_loops.rs`), Change attributes, and Tag rename. Synchronize (`cmdr-sync`'s `walk.rs`) asks `entry_kind`
of every folder of such a volume.

### Hidden loops on an OS mount

A share the OS mounted hides its links the same way, and `std` gives nothing to see one by: `lstat` calls the link a
folder too. `hidden_loops::LoopGuard` is `Descent<FileId>` for those walks (#2224), with two answers of its own.

- **Only where links can hide.** A known local disk marks its links, so nothing is asked per folder there: one `statfs`
  per mount the walk meets, and on Unix one `fstat` on the folder stream it already holds, which is how it notices a
  share mounted inside. Windows asks once per walk (a mapped drive or a UNC path), since its walks never cross into
  another volume. `size_walk_bench` on ext4 (Linux 6.18, release, three alternating runs of nine): 36,000 small folders
  took 147 to 167 ms, against 154 to 162 ms before; 100 folders of 1,000 files 128 to 140 ms, against 139 to 146 ms.
  Within the noise (2026-12-23).
- **A repeated id is confirmed by one more lap**, ❌ never by `lstat`, which says "folder" for the link too. With
  `album/loop` said to be `album`, `album/loop/loop` has to reach the same id again, with the same date and entries.
  **Why**: ids repeat on real folders. A share spanning filesystems repeats them, and a btrfs or ZFS snapshot nested in
  its own volume has its parent's id AND dates, so leaving one out on the id would drop real files from a copy. The
  entries are for real folders nested under one name on such filesystems (`data/data/data`, each a btrfs subvolume whose
  root is 256): the lap is there and has the id too, and folders that hold only each other differ by date alone. An
  unconfirmed repeat is walked as a folder with no id, bounded by `MAX_WALK_DEPTH`, whose refusal is an error the caller
  sees.
- **Dates stand in where the mount makes ids up.** GVFS (how Linux desktops mount a share) answers a new `st_ino` per
  path, so an id never repeats there and the id check alone changes nothing (verified on gvfs 1.54.4 over Samba 4.19.5,
  `stat` and a walk, 2026-12-23: `loop -> ..` went 40 laps, until the server's `ELOOP` left it out of the listing, so
  the walk ended normally and a copy would have written every lap). Linux' own `cifs` mount makes ids up too once it
  meets a repeat (from the kernel source's `cifs_autodisable_serverino`, not tried). There a folder with the date of one
  above it is a loop only when 16 laps on (`laps_without_an_id`) there's still a folder with that date and the entries
  the first lap showed. (The folder itself may show more: Samba reads a relative link along the path as given, so one
  that dangles further down is left out there.) A way back of more than one folder gets 14 laps: a loop of two links
  spends two a lap, and macOS allows 32 on one path (Linux 40), so 16 laps never got there and the walk ran on (seen on
  macOS 27, 2026-12-23). A long name gets as many laps as fit in the OS's path limit, three at least. ❗ The price: a
  real tree that nests the same folder in itself 17 times over (15 for a longer way back), each level with one date and
  the same names in it, reads as a loop. It's counted as left out, never silent. The walk can't tell which mounts make
  ids up, so it pays this on every mount that may hide links, those that keep the server's ids too.
- **What a loop costs is the caller's to say.** Calculate size leaves it out. A copy or move counts a skipped item
  (`SkipCause::Link`) and a move keeps it, with the folder holding it, and so with one selected itself
  (`LoopGuard::enter` with nothing above it): what it leads to wasn't selected, and a move would take it off the share.
  ❗ A permanent delete refuses the whole selection before it removes anything: a link up leads out of the selection,
  and the link can't be removed through the mount, so its folder would stay.
- **`Volume` walks need their own ask** (`mounted_walk.rs`). A pane on a mounted share is a `LocalVolume`, whose
  `listings_mark_links` is `true`, so a walk that asks `entry_kind` only where listings hide links asks nothing there.
  It carries the parent's `Place`, one `lstat` per folder; `None` (a local disk, no local path) asks nothing. Deleting
  11,000 empty folders took 4.0 to 5.0 s with the check and 2.6 to 3.7 s without (debug build, APFS, busy M1, two runs
  each, 2026-12-23); a server adds up to one round trip per folder.
- **A link the mount shows stays a link.** NFS and `sshfs` are mounts that may hide links by `may_hide_links`, and show
  them. `leads_back_to` follows a link, so on its own it calls such a link a loop: a caller about to refuse something
  asks `is_hidden_link_back_up`, which wants the `lstat` to say "folder" first.
- **`remove_dir_all` refuses a tree holding one**, before it removes anything (`LinkLoop`): it clears folders an
  Overwrite set aside, and followed, the link would take what sits beside them. On a mount that may hide links it walks
  the tree once first; a local disk pays one `statfs`. The aside then stays under its scratch name, with its record.
- **A merge asks at a clash**: `validation::is_real_directory` and `copy/dest_chain.rs` on local paths,
  `hidden_links::as_met_at_a_clash` on a volume, which a same-volume move also asks of each folder selected itself
  (`transfer/volume/move_hints.rs`). A loop is a leaf there, as a visible link is.
- **A link to a folder that isn't above it can't be seen at all**, and a walk goes through it: right for a size or a
  copy. What removes things asks the server first (`crates/cmdr-operations/DETAILS.md` § "Links a share hides").
- **A `Volume` over a local path** answers through it too: `leads_back_to` in both local volumes' `entry_kind` (a proven
  loop is a link) and `reached_node`, so `link_walk`'s policy covers a copy from a mount to any other volume.
- **Tests play such a share** with `testing::hide_links_under`, on any OS: links under a folder list as what they point
  at, with ids kept, made up per path, or the same for every folder. `cmdr-local`'s listers and stats play along, so a
  `LocalVolume` over one hides its links in every read (`a_played_share_calls_a_link_a_folder_in_every_read`), and
  `dir_read::remove_dir_all` takes the target's contents, as the mount would. `shows_a_folder(path)` is "does the disk
  call this a folder", played too. `testing::mount_showing_links_under` plays the NFS kind.

## File identity

`file_identity` is the one place a local identity question is asked: `FileId::of(&metadata)` (device plus a node number
with 128 bits of room, since a ReFS file id doesn't fit in 64), `device_of` / `device_at`, `link_count`, `same_node` /
`same_device` / `same_device_at`, and the size totals' hardlink dedup (`first_sighting`, `SeenNodes`). No caller reads
`st_dev`, `st_ino`, or `st_nlink` itself. The per-OS readers sit behind `file_identity/platform/` (the seam shape in
`docs/guides/platform-seams.md`): both Unixes read the `stat` the metadata already holds; Windows and the browser answer
`None` from `Metadata`, because std's stable `Metadata` carries no Windows file id.

**Decision**: a second reader by PATH, `FileId::at(path, Follow)` and `same_node_at(a, b)`, beside the `Metadata` one.
**Why**: on Windows the id (volume serial plus file id) lives behind a handle, so only a reader that opens one can
answer; the Windows arm opens with `FILE_READ_ATTRIBUTES` only, every share mode, and `FILE_FLAG_BACKUP_SEMANTICS`, and
asks `GetFileInformationByHandleEx(FileIdInfo)`, falling back to `GetFileInformationByHandle`'s 64-bit index only when
the filesystem refuses that class (its module docs hold the details, the zero-id rule among them). With `Metadata`-only
ids, every Windows pair read `Unknown`, so an Overwrite onto an existing file skipped silently as "the same file"
(#1291). Data guards that hold a path ask the path reader: `cmdr-operations`' `lands_on_itself` / `file_sameness` and
`SourceFingerprint::capture_local` (which takes the id from its own `stat` where that carries one, so Unix reads id and
content in one call), and `leaf_validation`'s identity read. `FileId::read_at` keeps the failed read's `io::Error`, so a
guard that must tell "not there" (`NotFound`) from "there, but no id" answers in one read: the copy's per-file guard
runs on every file, and a re-stat to tell the two apart doubled its syscalls on a fresh copy. `NodeIdentity::of_at` (the
journal's landed node, About's probe) takes the id from the caller's `lstat` on Unix and through a handle on Windows
(#1445). The write engine's "destination inside a source?" guard walks the destination's ancestors by `FileId::read_at`
on Windows, since `canonicalize` leaves a loopback or mapped share apart from its drive path (#1639,
`crates/cmdr-operations/src/transfer/volume/DETAILS.md`). `NodeStat::lstat(path)` is the `lstat` with the id and link
count read alongside, through the one handle on Windows (metadata, `FileIdInfo`, and `GetFileInformationByHandle`'s
`nNumberOfLinks`), where `symlink_metadata` plus `FileId::at` would open two; an open that fails falls back to
`symlink_metadata` with no id or count, so its errors are exactly `symlink_metadata`'s. The drive index reads every
entry through it (#1466), and so does `cmdr-operations`' `scan_walker`, whose hardlink dedup (`first_sighting`) takes a
`NodeStat`. A `dir_read` walk follows its root when that's a link, so its consumers read `WalkEntry::sized` or
`WalkEntry::node_stat`, which follow exactly where `WalkEntry::metadata` does (`NodeStat::stat` for a followed root,
`NodeStat::lstat` below it), ❌ never `NodeStat::lstat(entry.path())`: that sized a selected link to a file as the
link's own length. The walks that only total sizes skip the handle per file: § "A size walk lists in bulk". A third
reader, `FileId::of_open(&file)`, asks an already open handle (Unix: its `fstat`), for a caller whose answer must
describe the file it holds open, never whatever took the name since: a resumed read's source version (`cmdr-local`'s
`streams/platform/`). The device has its own path reader, `device_at` / `same_device_at`; `cmdr-operations`'
`is_same_filesystem` asks it when `Metadata` can't say, which is what lets a same-drive move on Windows rename in place.
Unix pays one `stat` per read, the same as before. (Verified on Windows 10 22H2 build 19045, NTFS,
`cargo nextest run -p cmdr-fs file_identity`, 2026-11-21.)

`FileStamp` answers another question: is it still the file in the state a read saw? Size, mtime, and when the file's
record last changed: `st_ctime`, or on Windows `FILE_BASIC_INFO.ChangeTime`, read through a handle since std's
`Metadata` doesn't carry it. ❌ Not Windows' creation date: a file that takes a name over within 15 seconds gets the one
of the file before (NTFS tunneling), so a swapped-in archive read as the old one. It stands in only on FAT, which keeps
no change time. ❌ Not a node number, which some filesystems deal out anew on each open. The archive index cache keys on
it.

**Decision**: on Windows `device_at` names the volume by its mount manager GUID (`GetFinalPathNameByHandleW`,
`VOLUME_NAME_GUID`), or a file on a share by its server and share; ❌ never the volume serial a `FileId` carries.
**Why**: a share shows the serial of the server's disk under it, so `C:\…` and `\\localhost\C$\…` (or two shares on one
server disk) read as one device, and the move that then renames fails `ERROR_NOT_SAME_DEVICE` where a copy would have
landed; a cloned disk keeps its source's serial too. So a Windows `device_at` compares only with another `device_at`.
(Verified on Windows 10 22H2, `ssh mami`, PowerShell P/Invoke, 2026-11-21: both read serial `7C409CAE409C709E`,
`MoveFileExW` between them failed with 17, and `VOLUME_NAME_GUID` answered `ERROR_PATH_NOT_FOUND` on the share.)

**Decision**: a two-read comparison answers `Sameness` (`Same`, `Different`, `Unknown`), ❌ never a bare `bool`.
**Why**: the stubs this replaced answered "don't know" as "not the same file", which on a platform without ids switched
the copy-onto-itself guard off and let a move delete its only copy. A data guard never reads `Unknown` as "different": a
transfer treats it as a name clash and asks, then refuses the replace the person picks (`CantTellIfSameFile`), the rule
in the module docs; ❌ nor as "same", which duplicated a different file or left a move undone without a word. A walk
total over-counts instead (`first_sighting`, `SeenNodes`), and `same_filesystem` answers "different", so a move copies
and deletes rather than renaming across volumes.

**Decision**: `FileId::node_u64` for the stores that keep a 64-bit inode (the index, the operation log's `NodeIdentity`,
the viewer's pull record). **Why**: a wide id that doesn't fit reads as `None` (unknown), never as a truncated number
that could collide with another node's.

## Archive extensions the person edits (`archive_extensions`)

Settings › Opening files lets a person add archive extensions (`.ktmod`) and remove built-ins (`.cbr`)
(getcmdr/cmdr#1736). The built-in `SUFFIXES` table in `archive_format.rs` stays fixed (two parity tests parse its text:
the frontend's `archive-paths.test.ts` and `cmdr-about`'s `sniff.rs`); the edits arrive as an
`ArchiveExtensionOverrides { added_archives, added_documents, removed }` (the frontend's fold of its rows, or the app's
loader seed) and compile into one `ArchiveExtensions` table.

- **One global, read by thin wrappers; a pure core that takes the table.** `format_for_name`,
  `has_supported_archive_extension` (so `is_archive` per listing row), `archive_name_verdict`, `decompressed_name`, and
  the boundary splits read the process-wide table (`set_archive_extensions` swaps it; a read lock per name, no
  allocation while it's the built-in one). The core (`matching_suffix_in`, `ArchiveExtensions`' methods, the `*_in`
  splits) takes the table as a parameter. A route takes ONE snapshot (`archive_extensions()`, an `Arc`) so all its
  questions agree, and a test hands its own table to the code it tests (the app's
  `VolumeManager::with_archive_extensions`), ❌ never edits the global (`docs/testing.md` § "Calling a walk-everything
  global mutator from a test"). `archive_extensions_generation()` counts changes, for a listing read that must notice
  one landing under it. A host that never sets it (the browser demo, tools) keeps the built-in table.
- **The longest matching suffix decides**, built-in and added alike; when it's a removed built-in the name is a plain
  file, so removing `.tar.gz` doesn't turn `x.tar.gz` into a `.gz`. The frontend's `archive-paths.ts` (`nameVerdict`)
  decides the same way.
- **An added suffix has no format by name** (`NameVerdict::Added(kind)`; `format_for_name` is `None`): `cmdr-archive`'s
  confirm finds it in the bytes (`crates/cmdr-archive/DETAILS.md` § "Archive extensions the person added"). The KIND is
  the row it was added to: a zip with a Docs & packs name registers as `Ooxml` (`AddedKind::registered_format`), so it
  keeps a document's guards. `NameVerdict::admits(format)` is the one rule for whether a registered route still fits its
  name under a table.
- **Compress names its format by the built-in table** (`builtin_format_for_name`): what a fresh `x.zip` is doesn't
  depend on whether Cmdr browses `.zip` names.
- **What can't be added:** an `.exe` or anything ending in one (the sniffed self-extracting tier owns it), and an entry
  that can't be a suffix (empty, a slash, whitespace, an empty part). Matching is case-insensitive (Unicode lowercase
  for added suffixes, as the frontend compares).

## What counts as an extension (`file_extension`)

One rule, everywhere a name is split at its extension: sorting by extension (`cmdr-listing`), the Ext column and "select
same kind", the rename field's pre-selection, its F2 cycle and dot stops, both extension-change warnings (the rename
field's and Ask Cmdr's bulk-rename preflight), the New folder name suggestion, the viewer's raw-view banner, and the
drag image's truncation. The past pain that justifies it: with each site taking the last-dot segment (any length, files
and folders alike), `Smlouva v. 2 final` pre-selected `Smlouva v` and raised the extension warning on a file that has
none, and the column, the sort, and the warning could disagree about one name.

- **The rule takes a `NameKind` (`File`, `Folder`, `Package`), ❌ never a bare `is_directory`.** A plain folder has
  none: a dot in its name is part of the name (`release.v1.2`, `Project 1.5 backup`). A package's extension is whatever
  follows its last dot, any length (`Cmdr.app` has `app`, `Library.photoslibrary` has `photoslibrary`). An entry says
  which it is (`FileEntry::name_kind`, from `is_package`); `NameKind::by_name` reads the name through the list for a
  caller with no entry.
- **What's a package: the list first, then macOS.** `PACKAGE_EXTENSIONS` is the free, I/O-less fast path and the
  product's ONE list: `FileEntry::new` sets `is_package` from it, `get_icon_id` gives a hit its `pkg:` key, and the
  listing's Ext sort follows. A dotted folder the list doesn't know (`Logo.sketchbundle`, any folder with the
  `kHasBundle` bit) is asked of macOS once its row is visible (`crates/cmdr-file-tools/src/packages.rs`,
  `NSURLIsPackageKey`), and a yes lands through `FileEntry::set_package` (the `pkg:` icon too) as an ordinary row
  update. Only a volume on the local filesystem asks: SMB, MTP, S3, every other backend, and Linux keep the list's
  answer. Why visible rows only: an NSURL read per dotted folder on the bulk listing would cost a 100k-entry directory,
  the same reason custom folder icons and Finder tags wait for visibility.
- **Packages are macOS's.** `is_listed_package` holds only where `folder_names_make_packages()` does (the
  `file_extension/platform/` seam: macOS, and the browser demo, which shows the macOS app's listing); on Linux and
  Windows a folder named `X.app` is a plain folder, so it gets no `pkg:` icon, no extension, no extension-change ask,
  and no bundle Enter policy. `has_package_suffix` is the OS-free name match. The frontend mirror asks `appBundles` for
  the same fact (`apps/desktop/src/lib/utils/file-extension.ts`).
- **A file's extension is 1–10 ASCII letters and digits after the last dot.** Anything else after it (a space, an
  underscore, a hyphen, a non-ASCII letter, 11+ characters) makes it part of the name: `J. Novak - notes`,
  `db.sqlite3-journal`, and `photo.jpg_old` have none. The cost is the odd real extension that breaks the shape, which
  then reads as part of the name; the misfires it removes are far more common.
- **A compressed tar counts as one** (`COMPOUND_EXTENSIONS`: `tar.gz`, `tar.bz2`, `tar.xz`, `tar.zst`, `tar.lz4`,
  `tar.br`, `tar.z`), exactly the dotted `ArchiveFormat::label`s, lowercased (a test pins it), so the archive the app
  browses and the extension the rename field selects agree on where the name ends.
- **A leading dot isn't one, and needs a stem**: `.gitignore` has none, `.config.json` has `json`, `.tar.gz` has `gz`. A
  trailing dot (`file.`) has none.
- **The answer keeps the name's case and drops the dot.** Callers lowercase to compare.

**Decision: a Rust rule with a TypeScript mirror, pinned by one shared case file.** The frontend asks on every keystroke
in the rename field, about names that exist nowhere but that field, so an IPC hop per keystroke is out (the same reason
filename validation stays frontend-pure). `apps/desktop/src/lib/utils/file-extension.ts` mirrors the rule, and both
suites run `src/file_extension_cases.json` (each case names its kind; plus both lists), so the two languages can't
drift: a new case goes in the JSON and both sides answer it. The frontend reads packageness off the entry
(`nameKindOf`), and its copy of the package list serves only names no entry describes yet: a plain folder renamed to
`Plugins.bundle` becomes a package, which the rename warning asks about (`kindOfRenamedName`).

**Out of scope on purpose: OS type lookups.** Icon UTIs (`derive_icon_id`, `fileIconId`), "Open with" defaults, the
archive Enter policy, and the viewer's content sniffing keep `Path::extension` semantics: there, what macOS calls the
extension is the truth, and a bogus one only finds no match. For a listed name that's `os_extension`,
`Path::extension`'s answer for one name by text (pinned against it in `file_extension_test.rs`), so a row's name never
becomes a `Path`.

## OS junk files

`os_junk_files::OsJunkFiles::Skip` leaves out ONE merged set, the union of the three below, on every OS (#1416): a USB
stick or a NAS share carries what every system that touched it wrote, so Windows and Linux skip a Mac's `.DS_Store` too,
and a Mac skips `Thumbs.db`. `os_junk_files_test.rs` pins all three parts on every CI OS, and the transfer tests write
`SAMPLE_JUNK_NAMES`: `._photo.jpg` (the prefix match that can meet a real name, so it sits in every folder),
`Thumbs.db`, `.DS_Store`, and an `.nfs` name, so each CI OS checks it skips another's junk too. Only FILES match. The
one per-OS rule is the zip's `__MACOSX` sidecars (`leaves_out_apple_double_sidecars`, macOS only: `RUNNING_ON_MACOS`,
from `std::env::consts::OS`, no `cfg`).

The rule for a set: a regenerated cache or an OS dropping, ❌ never the person's data, a folder setting, or a folder.

- **macOS**: `.DS_Store` (byte-exact) and `._` + at least one byte (AppleDouble). Finder metadata and xattr carriers,
  meaningful only to a Mac. Skipping on a Mac also drops a zip's `__MACOSX` sidecars
  (`leaves_out_apple_double_sidecars`); skipping on Windows or Linux keeps them.
- **Windows**: `Thumbs.db`, `ehthumbs.db`, `ehthumbs_vista.db`, ASCII-case-insensitive (Windows file systems ignore
  case). Explorer's and Windows Media Center's thumbnail caches; Explorer recreates `Thumbs.db` on demand, and a Group
  Policy turns it off outright (verified against learn.microsoft.com "Policy CSP - ADMX_Thumbnails",
  `DisableThumbsDBOnNetworkFolders`, and GitHub's `github/gitignore` `Global/Windows.gitignore` "Windows thumbnail cache
  files", 2026-11-23).
- **Linux**: `.nfs` + exactly 24 lowercase hex digits, and `.fuse_hidden` + exactly 16. The kernel NFS client renames a
  file deleted while open to `.nfs<16-hex fileid><8-hex counter>` (`fs/nfs/unlink.c`, `SILLYNAME_PREFIX "%0*llx%0*x"`),
  libfuse to `.fuse_hidden%08x%08x` (`lib/fuse.c`); both vanish when the last handle closes. The exact shape keeps a
  person's `.nfsconfig` theirs (verified against torvalds/linux `master` and libfuse `master`, 2026-11-23; both are in
  `github/gitignore` `Global/Linux.gitignore`). A skipping move from an NFS export takes an `.nfs<24 hex>` file away
  with its folder (the husk sweep). That file is another Linux client's open-but-deleted file, so that client then sees
  a stale-file error (`ESTALE`), the same as when any other client deletes the folder.

Left out on purpose:

- **`desktop.ini`** (Windows): a folder's own settings, its custom icon (`IconResource`) and localized display name
  (`LocalizedResourceName`); dropping it loses a customization the person or Windows made (learn.microsoft.com "How to
  Customize Folders with Desktop.ini", 2026-11-23).
- **`.directory`** (KDE): Dolphin's per-folder view properties and a custom folder icon, the same kind of folder
  setting. Plasma 6's Dolphin keeps view properties in an xattr (`user.kde.fm.viewproperties#1`) instead, but custom
  icons still live in `.directory` (dev.to "Dolphin switches from .directory to extended attributes", 2025-10;
  discuss.kde.org, 2026-11-23).
- **`.Trash-<uid>`** (XDG trash on a removable volume), **`$RECYCLE.BIN`**, **`System Volume Information`**, and
  **`lost+found`**: all folders, which the matcher never skips; the trashes hold the person's deleted files, the other
  two belong to the file system.

## Name rules

`validation::NameRules` says which names a destination filesystem refuses, which it takes but won't keep portable, and
how long a name and a path may run there. `FilesystemKind::name_rules` is the one kind → rules map, keyed on the FORMAT
plus how THIS host's driver writes a Windows-format disk (`validation/platform/`): a Mac writing to an exFAT stick or a
share meets that destination's rules, and Windows writing over MTP meets none of its own.
`validate_filename(name, rules)` answers `Err(ValidationError)` (refused), `Ok(Some(PortabilityWarning))` (taken, warned
about), or `Ok(None)`; `cmdr-operations`' `name_rules.rs` resolves a folder to its rules and adds the path limit
(`crates/cmdr-operations/ DETAILS.md` § "Names the destination takes").

- **Every destination refuses**: an empty name or one that renders as nothing (`renders_blank`: whitespace, the
  invisible format characters, and the other blank-rendering ones, like U+200B, U+FEFF, the Hangul filler, the braille
  blank), `/`, NUL, `.` and `..` (`DotName`), and a name past `name_limit` in its unit.
- **Two tiers, typed** (`NameTier`): `Refuse` only where the destination itself refuses the name or would lose data
  taking it; `Warn` where it takes the name but Windows (and, for a stand-in on a stick, Linux) won't read it as typed.
  **Decision/Why** (David, 2026-11-18): a refusal that macOS itself doesn't make reads as Cmdr being in the way; a
  warning tells the truth without blocking. ❌ A warning never replaces a refusal that protects data.
- **`format`** (`NameFormat`): `Posix` (APFS, HFS+, ext4, Btrfs, XFS, ZFS, MTP, `Other`: no Windows classes),
  `SmbShare`, `Windows` (FAT32, exFAT, NTFS). It also picks a warning's words ("Windows" vs "Windows or Linux").
- **The Windows classes**, each with its own tier: `windows_characters` (`" * : < > ? \ |`, control characters
  0x01–0x1F, and a trailing space or period) and `reserved_names` (`CON`, `NUL`, `COM1`, `con.txt`, `CON .txt`,
  superscript digits too, matched ignoring ASCII case on the part before the first period, trailing spaces trimmed). A
  refusal anywhere in the name beats a warning; among warnings, the first class found is named.
- **Per host, for a Windows-format disk**: macOS warns about both classes (its drivers store private-use stand-ins,
  U+F020…U+F029, and a device name as itself); Linux refuses the characters (vfat and exfat answer `EINVAL`, and strip a
  trailing period onto a sibling) and warns about reserved names; Windows refuses both (Win32 refuses, strips, or opens
  a device).
- **A local disk on Windows is never weaker than Win32** (`NameRules::for_host_local_disk`, `platform::LOCAL_FLOOR`):
  whatever the kind lookup says (`Other` when `GetVolumeInformationW` can't tell, ReFS, a format this map doesn't know),
  both classes are refused, since a `\\?\` path skips Win32's name rules and `a:b` would write an NTFS stream, `con` and
  `dup.` a name Explorer can't open, and `x\y` into a subfolder. macOS and Linux have no floor (their path APIs refuse
  nothing a filesystem doesn't). `cmdr-operations`' local probe applies it, so every local answer is safe by
  construction. The Windows half is pinned by `cfg(windows)` tests the Windows builder runs.
- **A name an item already HAS is another question** (Windows, #1842): the floor is for a name a person or a plan gives.
  NTFS holds `notes.` and `aux.txt`, so the local copy and move engines land one that's already on this computer as it
  is (`cmdr-operations`' `name_rules.rs::DestinationNames::resolve_local`), ❌ not on FAT, exFAT, or a disk the probe
  can't name, and ❌ not under a name typed for it in the copy dialog, which is a new one.
- **An SMB share warns about both, on every host**: smb2 and smbfs carry the characters as stand-ins both ways
  (`crates/cmdr-smb/DETAILS.md`), and Samba stores a device name and lists it back mangled (`CON` → `CR23RR~9`). The SMB
  specs forbid no device name (MS-FSCC § 2.1.5.2, v20251121), so a bare `CON` warns too.
- **Lengths in each filesystem's unit** (`LengthLimit`, inclusive): APFS and the Windows formats count 255 UTF-16 units;
  HFS+ counts 255 UTF-16 units of the name DECOMPOSED (`Utf16UnitsDecomposed`, Apple's TN1150), since it stores NFD, so
  200 precomposed `é` (200 units) is 400 there; ext4, Btrfs, XFS, ZFS, a share (a NAS's disk under Samba), MTP, and
  `Other` count 255 bytes. The path limit is the PATH API's, not the format's: a local probe gets `HOST_PATH_LIMIT`
  (macOS 1,023 bytes, Linux 4,095, Windows 32,767 UTF-16 units through `\\?\`), an SMB backend SMB2's 32,767 units,
  every other backend none (it answers for itself). `MAX_NAME_BYTES` stays as the floor for a name with no destination
  yet (`validate_plain_leaf`), and `over_every_name_limit` (past both units) is the only name a transfer refuses up
  front.
- **`windows_portability(name)`** is the destination-blind class of a name, for a transfer scan's tally; the
  destination's rules decide what it means there. `PortabilityWarning::reaches_linux` says whether Linux misreads it
  too.
- **Linux spellings**: `ntfs3`, `ntfs-3g`, `fuse.ntfs-3g`, and `lowntfs-3g` are NTFS, `smb3` is a share. **Known gap**:
  ntfs-3g usually reports a bare `fuseblk`, which exfat-fuse reports too, so it stays `Other` (POSIX rules). Calling it
  NTFS would also claim stable inodes for exfat-fuse, whose inodes are derived (`has_stable_inodes`). Closing it means
  reading the partition's real format (udev's `ID_FS_TYPE`, or the superblock), not the mount table. Linux's `ntfs3`
  tier is the safe guess (refuse), untested.
- **One case file pins both languages**: `src/name_rules_cases.json` (its `rules` are wire-shaped `NameRules`, one per
  host and format), run by `validation_name_rules_test.rs` and the frontend's keystroke mirror
  (`apps/desktop/src/lib/utils/filename-validation.test.ts`). A new rule goes in the JSON first.

Evidence, per format, with the on-disk bytes and the SMB spec answer:
`docs/notes/windows-port/name-rules-on-a-mac-2026-11-18.md` (verified on macOS 27.0, hdiutil exFAT and FAT32 images and
a QNAP Samba share through smbfs and smb2, and on Linux kernel 7.2.12 loop-mounting the same images, 2026-11-18).

## Why each thing is here rather than in the app

❗ The membership of this crate is a `cargo check` closure, not a reading of `use` lines. An import census misses a call
through a local helper, a fully-qualified call inline in an expression, a `use` inside a function body, and
`#[cfg(test)]` items, so weigh any "just move this down" against the compiler, not a grep.

- **`Volume` + `types` + `ids`.** The trait is the crate's centrepiece: the index walks network volumes through
  `Volume::list_directory_for_scan`, so it needs the trait and every type the trait mentions.
- **`friendly_error/` + `volume/git_error.rs`'s `FriendlyGitError`.** `VolumeError::FriendlyGit` carries the git error,
  and `friendly_error` maps its kind onto an `ErrorCategory` (`volume_error::git_category`), so the type has to sit
  beside `VolumeError`. It's a leaf: its only non-`std` dependency is `serde`, so no git internals came along, and the
  boxed-trait fallback (keep the payload app-side behind a `cmdr-fs`-owned trait) wasn't needed.
- **`tcc_paths`.** `friendly_error/volume_error.rs` asks it whether a permission denial is really macOS TCC (it answers
  by probing the gate that covers the path, not by matching the path alone). Its app-side parent
  `restricted_paths/mod.rs` imports `tauri::AppHandle`, so only the child is here.
- **`physical_walk`.** The one resolver that walks a path to the place it physically is, one component at a time, asking
  a check about each place BEFORE `lstat` touches it. The agent tools' live-listing gate and the local reader's link
  following (`crates/cmdr-local/DETAILS.md` § "Following a link") share it, so a link to a link, through a folder link,
  or after a `..` is refused by the same walk everywhere. `..` pops the RESOLVED place, so a caller starts from a
  canonical path. A stop (`WalkStop`) carries the place it stopped at and the steps left, so a caller can answer for a
  place nobody looked at.
- **`FileEntry`.** 11 of the ~70 `crate::file_system` references from the index are this type; it isn't skippable. Its
  constructor brings three more predicates with it (below).
- **`InMemoryVolume`.** The one `Volume` impl that needs no host. It rides with the trait so a test in any crate can
  build a volume without the app. It also hosts the browser demo's one store, so it answers a host question a page can't
  ask the OS: `canonicalize` is its `realpath` over its own symlinks (`in_memory/links.rs`; the demo's ⌘F scopes resolve
  through it, `crates/cmdr-demo/DETAILS.md` § "Where the demo differs from the app").
- **`ignore_poison`, `pluralize`, `thread_qos`, `thread_cpu`, `process_memory`.** Host primitives with 8–49 references
  from the index trees, none of which can sensibly be injected. `thread_qos` in particular is the property that kept
  indexing in-process at all: a `tokio::runtime::Handle` does nothing for thread scheduling class. `thread_cpu` reads
  `CLOCK_THREAD_CPUTIME_ID` for the CALLING thread, so a thread can log its own cost cheaply; it's cumulative on
  purpose, so a window is the difference of two readings. Its consumers are the index writer's heartbeat
  (`../cmdr-index/src/indexing/writer/probe_stats.rs`) and the rescan walk's log line. Per OS in `thread_cpu/platform/`:
  macOS and Linux share the POSIX clock (`unix.rs`; on Linux it's the scheduler's exact nanosecond runtime), Windows
  reads `GetThreadTimes`, and the browser has no clock (`None`).
- **`process_cpu/`.** The whole-process sibling: every live thread's name and cumulative time (`proc_pidinfo` with
  `PROC_PIDLISTTHREADIDS` + `PROC_PIDTHREADID64INFO`, which `ps -M` can't give because it has no names), the process
  total from `getrusage` (exited threads included), and the task's wakeup and context-switch counters.
  `CpuCensus::between` diffs two snapshots and is pure; exited threads are the process delta minus the live threads'
  deltas. ❌ Don't read `proc_taskinfo.pti_total_user` as nanoseconds: it's Mach ticks (125/3 ns on Apple silicon). Its
  consumers are the `cpu_diagnostics` MCP tool (`crates/cmdr-tools/src/actions/cpu.rs`) and the transfer stall log's CPU
  line (`../cmdr-operations/src/transfer/transfer_probe_unseen.rs`). Per OS in `process_cpu/platform/`, with `getrusage`
  for the process total and the live tests shared by both Unixes:
  - **macOS**: `proc_pidinfo` per thread, Mach `TASK_POWER_INFO` for wakeups, `PROC_PIDTASKINFO` for the counters.
  - **Linux**: `/proc/self/task/<tid>/stat` for the name (`comm`, cut to 15 bytes; an unnamed thread carries the
    process's name) and the user/system tick counts, `schedstat` for the exact nanosecond runtime, `getrusage` for
    context switches and faults. No wakeups and no syscall counts (`None`, so the census says `null`, never 0).
  - **Windows**: a `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)` walk filtered to this process, then per thread
    `OpenThread` (`THREAD_QUERY_LIMITED_INFORMATION`), `GetThreadTimes`, and `GetThreadDescription` (what Rust's
    `Builder::name` sets); `GetProcessTimes` for the total. No wakeups and no task counters (`None`): Windows keeps
    context switches per thread in the kernel only. Thread IDs are 32-bit and reused at once, so a reused ID inside a
    window reads as the old thread running on; the census clamps it.
  - **Decision/Why: on Linux the thread total is `schedstat`, split by the tick ratio.** Without `VIRT_CPU_ACCOUNTING`
    the kernel only knows user against system from the timer tick; `stat` scales the ticks to the exact runtime
    (`cputime_adjust`) and then hands them out cut to whole ticks, 10 ms at `CLK_TCK` 100. Summed over ~50 threads that
    cut alone would push up to half a second a window into the exited share, which is the process delta minus the live
    threads'. So the total is exact and only the split is the kernel's estimate, and `CpuCensus::between` diffs a
    thread's TOTAL as the difference of its sums: a split that shifts between readings can't count twice
    (`census_tests.rs`). The fallback without `schedstat` (`SCHED_INFO` off) is the ticks.
  - Verified on macOS 27.0 by the live tests (a named busy thread lands on its name; a thread exiting inside the window
    lands in the exited share), 2026-10-20, and on Linux by the same tests in the `rust-tests-linux` Docker lane,
    2026-11-18.
- **`utility_pool`.** The pooled half of `thread_qos`: a thread that runs only `Utility` work for its whole life can be
  lowered without leaking the class onto anything else, which is what makes pooling background threads legal. It's here
  beside `thread_qos` for that reason; its consumers today are the index walker and the rescan drain in `cmdr-index`.
- **`path_hash`.** The folder-path hash both resident score maps key on: search's `ImportanceWeights` app-side and the
  media coverage score cache in `cmdr-index`. Neither side can own it without the other reaching across, and two copies
  of a hash that has to agree with a streamed variant (`PathHasher`) would drift.
- **`sqlite_util`.** A leaf over `std` + `rusqlite`, whose only two in-crate calls are `pluralize` and `ignore_poison`,
  both already here. It belongs here because the stores that share it sit on both sides of the boundary: the three index
  DBs live in `cmdr-index`, while the agent's and the operation log's stay app-side. Putting it in `cmdr-index` would
  make `cmdr-agent` and `operation_log/` depend on the index for connection plumbing, and there is only one
  `SQLITE_CONFIG_PAGECACHE` slab per process, so it genuinely has to be one instance both sides see.
- **`staging`.** The two file markers, the `.cmdr-staging-<op>` directory prefix, the `<name>.cmdr-deleting-<uuid>`
  folder a WebDAV delete moves aside, the `StagingTemp` mint, and the in-flight registry. Also `SYNC_SET_ASIDE_ROOT`
  (`.cmdr-sync`), which holds a person's own files and which ❌ no sweep or hiding rule may match. `is_staging_dir_name`
  and `is_deleting_aside_name` are STRICT parses (the marker plus exactly a hyphenated UUID) because a sweep or a tidy
  acts on their answer, where `is_staging_temp_name` is a substring test on a name whose answer only hides a row;
  `is_cmdr_scratch_name` is the union the listing gate asks. A mutating backend has to be able to stage a write, and the
  archive mutator already does; leaving the mint in the app would mean the first backend crate either reaches upward for
  it or grows a seam for something with no per-backend variation. The mint's only tie to write-op state is an
  `Option<Weak<()>>` liveness token the CALLER hands over, which names no app type. The pure name rules a listing asks
  (`could_be_hidden_from_listings`, the gate, and `hidden_with_settings`, which takes both settings as arguments) are
  here too, so the listing engine never reaches the app for them. The two visibility settings stay app-side (below).
- **`metadata`.** The ordering rules for a copy's metadata have one home, and the archive mutator (a crate) has to reach
  them as well as the app's copy engines, so they can't live under `transfer/`.
- **`benchmark`.** Pure `std` diagnostics behind an env var, called by the listing engine, the local reader, and the
  app's IPC commands alike, so the one timeline can't live on either side of the listing-crate boundary.
- **`mapped_file_faults`.** The crash reporter calls it (its signal handler, or its Windows setup), and `cmdr-git` reads
  its generation; a crate below both is the only place one counter can be written by the first and read by the second.
  The real-image cell that proves it sits here too, beside `disk_images`.
- **`wait_until` / `wait_until_async`.** Behind the `testing` feature. The rest of the app's `test_support.rs` can't
  follow: `COUNTING_ALLOCATOR` is a `#[global_allocator]`, and a second one in any binary linking this crate is a hard
  compile error.

## `metadata`: what a copy keeps, and when it goes on

**Where the OS lives**: every per-OS body (the mode, the `xattr` calls, the ACL, BSD user flags, birth dates, the
removal blockers, the umask probe, and the local disk's `LOCAL_DISK_CAPS`) is in `metadata/platform/` (both Unixes share
`unix.rs`; macOS adds the flags, ACL options, `setattrlist` dates, and blockers; Linux its POSIX ACL rule; the browser
its stand-ins; Windows has no bodies yet, so its build fails there, class by class). The class modules keep the ORDER
the classes go on in and what each outcome means, and name no OS. The seam depends only on leaves: the values both sides
speak (`Xattr`, `StagedItem`, `StagedTimes`) are `src/metadata/items.rs`, and the blockers' public doors sit in
`metadata/mod.rs` so `blockers.rs` holds just the types the arms answer in; a class module that called the seam and also
owned its vocabulary would import it in a circle (`desktop-rust-module-cycles`). Linux's answers are pinned in
`src/metadata/linux_characterization_tests.rs`, macOS's in `src/metadata/tests.rs`.

`src/metadata/`. Evidence for every rule here: `docs/notes/transfer-metadata-experiments-2026-10-11.md` (verified on
macOS 27.0, APFS, with a C helper replaying each syscall sequence, 2026-10-11).

- **Total by type.** `apply_staged` and `apply_landed` return a `MetadataReport` (per class: `Kept`, `Refused`,
  `NotApplicable`, `Absent`) and have no `Result`, so a refused metadata write can't fail a copy. Each class is its own
  step; ❌ never chain them with `?`, or one refusal silently skips the next. Each half reports the classes it puts on;
  the rest read `Absent`. `ENOTSUP`/`Unsupported` reads `NotApplicable`.
- **The staged half: xattrs, mode, then the dates in ONE call.**
  `apply_staged(StagedItem, &CarriedMetadata, StagedTimes)` goes on the temp before the landing rename, since none of it
  blocks a rename. xattrs first: a path xattr write on a `0444` item is `EACCES`. Dates last and together (std's
  `FileTimes` with `set_created`, which std issues as one `fsetattrlist`; `setattrlist` by path for a folder,
  `FSOPT_NOFOLLOW` for a link): a resource-fork write bumps mtime, and APFS/HFS+ drag birth down to an earlier mtime. A
  pair refused over its birth is retried once without it, so a destination that can't take birth never costs the mtime.
  `StagedItem::File` works on the fd (no path lookup, and an fd write on a `0444` file isn't refused); `Path` is for a
  folder, `Link` for a symlink's own.
- **The caller flushes BEFORE the staged half on a network mount.** On `smbfs`, writes still buffered when the dates go
  on reach the server at the handle's real close, and the server stamps that as the mtime (verified against the Docker
  Samba share, macOS 27.0, 2026-10-11). The chunked arm's own comment has the detail.
- **`CarriedMetadata` holds no mtime or atime**: a stream's `modified_at` is the one source of mtime, and the dates
  travel beside it in `StagedTimes`. `of_local_file_wanting` reads a source off the handle and `fstat` the copy already
  holds (one `flistxattr` for a file without xattrs), `of_local_dir` a folder's by path, `of_local_link` a link's own.
  It skips `com.apple.provenance` (the kernel ignores a write of it: verified on macOS 27.0 with `xattr -w`, 2026-10-11)
  and on Linux carries `user.*` only. Its `flags` go on after landing, through `LandedMetadata::with_flags`.
- **A copy onto local disk streams a large resource fork; it never holds it whole** (#410). `LocalCarried::read` (the
  chunked copy, the Linux copy, the archive rebuild) reads every xattr whole except a `com.apple.ResourceFork` past
  `FORK_STREAM_THRESHOLD` (16 MiB, the archive codec's sidecar cap), which it measures and leaves at the source;
  `apply_staged_local` streams it in the xattr step, 1 MiB at a time from the source's fd to the staged item, through
  the position `fgetxattr` / `fsetxattr` take for the fork alone (verified on macOS 26.5, APFS: a 40 MiB fork copied
  byte-identical in 1 MiB slices, 2026-12-15). A refused or unreadable slice removes what landed, since a fork cut short
  is worse than none, and answers `Refused`. A fork past 4 GiB (the position is 32 bits) is `Refused` with a `warn!`. ❌
  Never a cap that drops the fork: that trades a memory cost for lost data. A destination that needs every xattr's bytes
  in hand (a share, an archive) still reads the fork whole through `of_local_file_wanting`; streaming it there waits on
  a destination that can write in slices (SMB named streams).
  - **Gotcha/Why the fork is never read through the `xattr` crate**: the crate reads into a 4 KiB buffer and grows it
    only on `ERANGE`, but macOS answers a short buffer on the fork with its first bytes, so the crate hands back 4 KiB
    of any larger fork as all of it (verified on macOS 26.5, APFS, a 100,000-byte fork read back 4,096, 2026-12-15).
    Every local read measures the fork and reads it in slices (`platform/macos.rs`' `read_fork`), and the test fixture's
    `xattrs` reads it the same way (`resource_fork`). Pinned by `metadata/tests.rs` and
    `crates/cmdr-operations/src/transfer/metadata_fork_tests.rs`.
- **Rename-blockers go on the LANDED item.** `uchg`/`uappnd` on an item refuses `rename(2)` with `EPERM`, a
  `deny delete` ACL with `EACCES`. So `LandedMetadata` (a folder's mode, the ACL, then the user flags) is applied after
  the landing rename, flags last because `uchg` also refuses a later `chmod` and ACL write. `apply_landed` ADDS flags to
  what the item already wears (`lchflags`), so a Hidden the clone carried stays. Its mode is a FOLDER's only
  (`with_mode`): a file's goes on the temp, while a `0500` folder would refuse its own children and, staged, a move's
  rename to another parent (`EACCES`).
- **`clear_blockers` is the probe's second half.** It clears `uchg`/`uappnd` (flags first, for the same ACL reason) and
  strips the ACL, never through a symlink (`lstat`, `lchflags`, `AclOption::SYMLINK_ACL`), and hands back what it
  cleared so a landing can put it back. `SF_*` flags answer `Refused`: only root can clear them. `removal_lock` is the
  look before either: whether an item wears the user's lock (`uchg`/`uappnd`, or a deny entry for `delete` /
  `delete_child` that isn't `only_inherit`), the system's (`SF_*`), or neither. A move asks it of what it will take
  away, so it can ask the person before any byte moves (`crates/cmdr-operations/DETAILS.md` § "Moving Locked items"). On
  Windows the three answer for a FILE's read-only attribute (Locked; `add_flags` puts it back), and a folder's read-only
  bit, Explorer's customization marker, is never a lock.
- **`removal_lock_of` answers off an `lstat` the caller already holds**, so a pass over 200,000 sources stats each once
  (#1952): the flags come with the stat, and only an item whose flags don't decide pays the ACL read (`exacl::getfacl`,
  three syscalls on macOS). **`FolderAcls` drops that read too** (#1968): one `getattrlistbulk` pass over the folder
  asks each entry for `ATTR_CMN_EXTENDED_SECURITY` alone, and only an entry that wears an ACL is read with `exacl` (its
  deny entries decide). An entry the bulk read didn't see (an errored record, or name bytes that differ from the
  caller's) takes `removal_lock_of`'s own read, ❌ never a guess of Free: a missed lock meets `rename(2)`'s refusal
  mid-move instead of the question before it. `read` takes an entry cap (a caller passes a multiple of the items it asks
  about, so a few items in a huge folder never list all of it) and a stop check between batches; it's `None` off macOS,
  where no ACL makes a lock. A file with no ACL reads with no extended security, and one with any ACL (an inherit-only
  one included) with some (verified on macOS 27.2 APFS,
  `metadata/tests.rs::a_folder_read_in_bulk_sees_each_acl_and_agrees_with_the_one_by_one_answer`, 2026-12-13).
- **Windows' flags are two attributes** (`src/metadata/platform/windows_attributes.rs`, pure arithmetic every OS's tests
  pin): a FILE's read-only attribute is Locked and the hidden attribute is Hidden, on files and folders. `flags_of`
  reads them off the source's stat, so a copy carries them like Finder's (#1352), and `add_flags` adds them in one
  `SetFileAttributesW`, keeping what the item wears and leaving the filesystem's own bits (directory, reparse point,
  cloud placeholder) out of the write. Append-only and no-dump have no attribute and answer `NotApplicable`.
- **The `remove_*_clearing_blockers` helpers clear only after a refusal.** One removal, then on `PermissionDenied` one
  clear and one retry, then `open_parent_folder` and one more, so an ordinary item costs exactly its removal. Opening
  the folder covers a child of a copied folder that wears Locked, `deny delete_child`, or `0500`: it clears and adds
  owner write and search for the one removal, and `OpenedFolder::close` (or its `Drop`) puts all three back, so a folder
  the reversal doesn't remove keeps its own. The journal rollback, which removes through a volume, calls
  `open_parent_folder` itself. `remove_tree_clearing_blockers` walks the tree only after `remove_dir_all` failed, and is
  for a tree Cmdr owns whole (a cross-FS move's staging folder). Who calls them and why:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § "What a reversal does with that identity".
- **Linux**: a POSIX ACL carries no `deny` entries and blocks no rename; `chattr` flags need `CAP_LINUX_IMMUTABLE`. So
  flags answer `NotApplicable`, nothing ever needs clearing, and a source ACL counts only when it has more than the
  three mode entries every file has (`chmod` carries those).
- **Across volumes, the same vocabulary rides the trait.** `MetadataClasses` names what a destination wants;
  `VolumeReadStream::metadata(wanted)` answers a `CarriedMetadata` from what the source's open already learned;
  `Volume::apply_metadata(path, &CarriedMetadata, modified)` puts a set on a landed item by path (a folder after its
  contents, or a file's `after_landing` flags) and reports per class, defaulting to `NotApplicable`
  (`MetadataReport::none_applicable`; `holds_none` tells a caller to stop asking). `Volume::clear_blockers(path)` is
  `clear_blockers` through the trait (local disk's flags and ACL, SMB's Read-only), default `NothingToClear`; only a
  reversal calls it, on an item it verified as its own, never a volume's own `delete` (that's also F8's). A move the
  person told to unlock its Locked items calls `clear_blockers` itself, on the local path, never through either. The
  contract, per backend: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata".
- **`MetadataCaps` is each backend's claim** (`Volume::metadata_caps`, a predicate like the rest): what a file written
  there keeps, what its streams report, what `apply_metadata` keeps, and `staged_flags`: the user flags a file's write
  keeps on the staged temp itself (SMB's Hidden), because they refuse no rename.
  `CarriedMetadata::after_landing(staged)` is the rest: empty when the write kept every flag the file has, else the
  WHOLE set, so a destination that replaces its flags as one word keeps the staged ones too. `file_classes_at_risk_from`
  is the pair question the loss note asks, and `CarriedMetadata::worth_keeping` narrows it to what a person would miss
  (a birth before the last edit, a mode a fresh file wouldn't get, any flag, any xattr but the quarantine).
  `VolumeReadStream::metadata_outline` answers it cheaply (a local file's xattrs by name only). The note itself is the
  app's, in the contract section the previous bullet names. A per-share claim is fine (WebDAV's dates, SMB's xattrs on a
  share with named streams), as long as it's settled before the first copy asks.
- **A copy tells the source what it'll ask** (`MetadataAsk::for_copy` into `Volume::open_read_stream_for_copy`, default
  the hinted open): the values the destination keeps and an outline of the rest. ❗ For a backend whose open can learn a
  class in a frame it already sends (SMB lists a file's streams in its read's own frame) but whose stream can't fetch it
  later, since `metadata` is synchronous. A wrapper volume forwards it; `ChannelReadStream::with_metadata_outline` holds
  names a read learned without their values, which `metadata` never hands out.
- **A routed mode is folded, never copied** (`routed_mode`): a volume's mode is metadata out of an archive header, a
  repo object, or a device's `stat`, not authority enough to widen anything or set setuid. It folds against the umask
  default (`default_file_mode`, `default_folder_mode`), which a one-time throwaway folder probes: `umask(2)` can't be
  read without setting it, and setting it widens what other threads create meanwhile. Local to local keeps exact bits.
- **`lchflags` is declared here**, not taken from `libc`: the locked `libc` doesn't declare it yet. Drop the declaration
  once it does.
- **Test seam**: `helper_calls_on_this_thread()` (`testing` feature) counts calls into the syscall-making entry points
  (`apply_staged`, `apply_landed`, `clear_blockers`), so a test proves a plain file never reaches them.

## Scratch names fit in 143 bytes

`src/staging/names.rs`. The suffix adds 46 bytes, so a name already near the limit used to be refused for OUR suffix,
and the user was told to shorten a valid name (ERR-9JY7Q: a byte-capped epub name on a Synology share,
`STATUS_OBJECT_NAME_INVALID`; a long Greek name the same way). The original-name part now gives way, cut on a
grapheme-cluster boundary (`unicode-segmentation`), while the marker and UUID stay whole. Why 143
(`MAX_SCRATCH_NAME_BYTES`): it is eCryptfs's name limit, which a Synology ENCRYPTED share (among others) imposes because
the encrypted on-disk name spends the rest of the usual 255 (Synology's documented cap; not reproduced here,
2026-10-11). Capping at 255 would leave every name between 97 and 143 bytes fitting there as a final name but not as a
temp. The only cost is a shorter original-name part (97 bytes at most), which is only there for a person to recognize a
leftover by. Bytes are the only count needed: a UTF-16 unit never costs fewer UTF-8 bytes, so the SMB/NTFS/exFAT
255-unit limit follows. Recognition is unaffected because nothing parses the original name back out of a temp; the one
per-file matcher (an archive edit reaping its own builds) asks `temp_sibling_prefix` for the mint's fitted prefix.
Consequence: a final name past the destination's limit fails at the LANDING rename instead of the temp's create, so
landing errors must keep a refused name typed (`NameTooLong` / `InvalidName`), never a generic IO failure.

Replayable names (`testing` only): every scratch-name UUID comes from `staging::scratch_uuid()`.
`mint_scratch_uuids_in_order()` makes it count (one-way, process-wide), and `restart_scratch_uuids_in_order()` counts
from the first again, so a replay mints the same names its last run did: an archive's local working copy lists a folder
in APFS's name-hash order, so a different name packed a leftover temp in another order. Only between replays, with
nothing that minted a name still running: the in-flight registry trusts a name to be one operation's.

## Private files

`private_file` is the one way Cmdr creates a file only the current user can open. Its callers, and what each holds:
`docs/security.md` § "Files only the user can open".

- **Private at creation.** Linux passes mode `0600` to an `O_CREAT | O_EXCL` open (the umask can only remove bits).
  macOS hands mode `0600` AND an empty ACL flagged `ACL_FLAG_NO_INHERIT` to `openx_np` (a `filesec_t`), because mode
  bits don't override an ACE and a plain `open` copies the folder's inheritable entries onto the file: one
  `allow read,file_inherit` on the data dir would reach the MCP token. The flag makes XNU's `kauth_acl_inherit` skip
  inheritance for that create, so the file never holds a foreign entry; stripping them after an ordinary create would
  leave a window in which another account opens the file and keeps the descriptor (verified on macOS 27.0, a folder with
  `chmod +a "group:everyone allow read,file_inherit"`, `ls -le`, 2026-12-01; the macOS tests reproduce it). A POSIX
  default ACL on Linux does land on the file, but `0600` makes its mask `---`, so every named entry is inert
  (`platform/linux.rs` has the evidence), and the create takes the entries off right after: a caller that later gives
  the file a group-readable mode would raise the mask and wake them. `is_private_to_current_user` also demands an empty
  ACL on macOS; on Linux the mode's group bits ARE the mask, so the mode check covers it. Windows calls `CreateFileW`
  with `CREATE_NEW` and a `SECURITY_ATTRIBUTES` built from the SDDL `O:<me>D:P(A;;FA;;;<me>)`, where `<me>` is the
  process token's user SID (`TokenUser`). `std`'s `OpenOptions` can't carry a descriptor, so a
  create-then-`SetSecurityInfo` would leave a window with the folder's inherited ACL; this has none.
- **Only a NEW file.** On both OSes a create that opens an existing file keeps that file's access and ignores the one
  asked for (`CREATE_ALWAYS` / `O_TRUNC` on a leftover with a loose ACL or mode would reuse it), so `create_new` refuses
  anything at the name, and `write_atomically` writes a fresh `.cmdr-tmp-<uuid>` sibling (`staging::temp_sibling_path`)
  and renames it over the target. A same-volume rename keeps the file's own security descriptor, and the protected DACL
  keeps the destination folder's inheritable entries out. `FILE_FLAG_OPEN_REPARSE_POINT` / `O_EXCL` make a link at the
  name count as taken, so a planted link can't redirect the create.
- **Decision: the DACL holds the user alone, no `SYSTEM`, no `Administrators`.** Why: nothing Cmdr runs needs another
  entry (the app, `scripts/mcp-call.sh`, and the E2E harness all run as the user), so there's no reason to grant one. ❗
  This is NOT a barrier against an administrator: an elevated admin reads the file with `SeBackupPrivilege` and
  `FILE_FLAG_BACKUP_SEMANTICS` without changing it, and Windows audits that only when the privilege-use audit policy is
  on, which it isn't by default. An admin owns the machine; nothing in a user's files is safe from one. The real gain is
  against a loose or relocated folder (next bullet). Backup tools read through the same privilege, so backups keep
  working. Owner is set explicitly to the user SID too: an elevated admin's default owner can be `Administrators`.
- **Why not rely on the folder.** The default profile ACL on `%APPDATA%` / `%LOCALAPPDATA%` grants the user, `SYSTEM`,
  and `BUILTIN\Administrators` full control, inherited by every file, and no other standard user anything; so in
  practice only admins could read an inherited file, and they can read this one too (above). But `CMDR_DATA_DIR`, a
  redirected `AppData`, or a roaming-profile policy can put the folder anywhere, and then an inherited file is as open
  as that folder: that's what the explicit DACL closes. The Windows test grants `Everyone` on the folder and asserts the
  file still carries exactly one entry. (Default profile ACL from Windows 10/11 as commonly documented; to re-verify on
  the builder with `icacls`.)
- **Reading a descriptor back** (`is_private_to_current_user`, the Windows tests). The owner SID, the DACL, and its
  entries all point into the one block `GetNamedSecurityInfoW` allocates, so `SecurityDescriptor` owns that block and
  hands the DACL out only as a borrow (`Dacl<'_>`): no pointer into it outlives the free. Null pointers become `Option`
  through `as_ref()`, and an allow or deny entry is read only after its `AceSize` covers its SID (`IsValidSid` +
  `GetLengthSid`), so a short entry is refused rather than read past. That shape is also what CodeQL's
  `rust/access-invalid-pointer` accepts: it follows a `ptr::null_mut()` out-param into a raw `*` because it can't see
  the call write it (verified with CodeQL's Rust pack on the `codeql-action` v4.38.3, 2026-11-27).
- **Crashed writes.** A crash between the temp's create and its rename leaves `<name>.cmdr-tmp-<uuid>` holding the
  secret, private but never cleaned by anything else, so `write_atomically` first removes the regular files named like
  that file's temps (`staging::temp_sibling_prefix`). Every caller rewrites its file on the next start or save. The
  cost: two writers of the same file at once would remove each other's temp and one rename fails, which no caller does.
- **What it doesn't cover.** The folder: a principal with delete-child or write on the folder can still replace or
  delete the file (Administrators can on a profile folder). An administrator (above). And the path length: `CreateFileW`
  gets the path as given, without `std`'s `\\?\` long-path handling, which is fine for the data and cache dirs these
  files live in.

## `volume::ids`: why an ID is a digest and not a rendering

A volume ID is identity, not a label. It keys `index-{id}.db` and its `importance-`/`media-` siblings, `lastUsedPaths`,
tab `volumeId` fields, the `VolumeManager` registry, and therefore which disk an operation acts on. Two consequences run
in opposite directions, and both have bitten:

- Two volumes sharing one ID cross-wire their state, and route reads (and deletes) to the wrong disk.
- One volume getting two IDs over its lifetime orphans its index and saved paths, so a full rescan runs for a disk that
  was already indexed.

The retired scheme did both, because it built an ID by DELETING everything outside `[a-z0-9-]` and lowercasing the rest,
from the MOUNT PATH. Deleting characters is a many-to-one map (`/Volumes/My Disk` and `/Volumes/My_Disk` → one ID), and
a mount path isn't stable (macOS mounts a second same-named disk at `/Volumes/Backup 1`).

So the funnel here mints `{scheme}-{slug}-{digest}`:

- **`digest`** is 64 bits of BLAKE3 over the scheme followed by each canonical part, LENGTH-PREFIXED. The prefixing is
  what keeps the map injective across component boundaries: without it `("test", "nasshare")` and `("testnas", "share")`
  feed the hasher identical bytes. The scheme goes in first as domain separation. Cryptographic rather than a fast hash
  because volume names are user-controlled, so a _chosen_ collision (name a USB stick to steal another volume's index)
  has to cost ~2^64, not a few seconds.
- **`slug`** is lossy, capped, and purely so a data dir and a log line stay readable. ❌ Nothing may parse or key off
  it.
- **`scheme`** records which identity source the ID came from, best first: `vol-` (filesystem UUID), `smb-` (server,
  port, share), `mtp-` (device serial), `path-` (mount path, the fallback). `root` stays a bare literal, being unique by
  definition and special-cased across the app.

Case folding happens only where the protocol says two spellings ARE one thing (DNS hostnames, SMB share names, hex
UUIDs). That's canonicalization; everywhere else, folding would be exactly the information loss that caused the bug.

`smb_volume_id` NFC-folds its server and share before case-folding them, for the same reason and against the
one-volume-two-IDs direction above. macOS `statfs` spells an accented name decomposed while mDNS and the server's share
list spell it composed, so the two SMB upgrade paths would mint two IDs for one share and split its index and saved
paths down whichever path registered it first (ERR-ABXW4). `path_volume_id` deliberately does NOT fold: it hashes a
kernel-supplied mount path, and the kernel is self-consistent about how it spells one. The full list of places an SMB
name is folded lives in `crates/cmdr-network/DETAILS.md` § "One SMB name, two spellings".

The 64-bit digest also bounds the length, which is load-bearing: an ID is a filename component, and macOS and Linux both
stop at 255 bytes. It's the reason a fully-injective escaping scheme (percent-encode the path) was rejected: reversible
and elegant, but unbounded, and it renders a mount path with spaces unreadable anyway.

Every remote volume's APP-ROOT PREFIX (`sftp_app_root`, `webdav_app_root`, `adb_app_root`, and the splits back,
`server_of_path` and `adb_serial_of_path`) is minted from the same tuple as its id, in `remote_paths.rs` beside the
translation it feeds, and re-exported from `volume` like the ids. That is what makes a path and an id agree by
construction: a `sftp://test_user_1@nas:22/...` path resolves to exactly the id `sftp_volume_id` mints for that account,
so a saved row and the volume it becomes share one identity across a dial and a restored tab finds its way home. The
prefix, the translation between an app path and a server path, and why a bare server-absolute path is REFUSED rather
than anchored: `src/volume/remote_paths.rs`'s module doc, which is canonical for all of it.

### `VolumeId`: the funnel as a type

`VolumeId` (`src/volume/ids/volume_id.rs`) has a constructor only `ids` can reach, so an ID is minted by a funnel
function or adopted by name. Every ID the registry can hold has one, the ones that aren't derived from a disk included:
`root_volume_id`, `network_volume_id`, `favorite_volume_id`, `cloud_provider_volume_id`, `mtp_volume_id`,
`mtp_waiting_volume_id` (a connecting phone's row, before its storages are known), and `routed_volume_id` (an archive, a
`.git` portal, a restic view: good for one run, never persisted). An MTP _device_ id stays text: it names no volume,
only half of one.

The doors in, each greppable:

- **`VolumeId::from_wire`**: text that was serialized and is an ID already (an IPC argument, a store row, a setting).
- **`stored_volume_id`**: `#[serde(with = "…")]` on a stored struct's field, or on one an event payload reads back
  (`LocationInfo`). `VolumeId` has no `Deserialize`, which would be a second way in that no search for `from_wire`
  finds. A field that's also in `bindings.ts` needs `#[specta(type = String)]` beside it: specta refuses a serde codec
  that doesn't name its wire type. `stored_volume_id::option`, `::list`, and `::map` are for an `Option`, a `Vec`, and a
  `BTreeMap`'s keys; `option` goes with `#[serde(default)]` in a store, or an absent field stops reading as `None`, and
  without it in `bindings.ts`, where `default` turns `string | null` into an optional field. ❗ On an enum's struct
  variant it goes on the FIELD: on the variant it replaces the whole payload, and the wire shape changes.
- **`testing::test_volume_id`**: a test's own volume, so tests don't drown the two above.

A caller holding only text that wants to register a successor asks the registry for its own key
(`VolumeManager::registered`), ❌ never `from_wire`.

Every id is typed, in every crate and in the app: a host seam, a store's field, and a map's key all name `VolumeId`. The
`bare-operation-id` check fails on a new field, parameter, or `let` that calls text a volume id.

What stays text on purpose, and is adopted right where it's read:

- an IPC command's parameters, converted once on the command's first lines, and an agent tool's argument struct (its
  schema is part of what a model reads);
- a database row: `row.get::<_, String>(n)` then `from_wire`. An id binds to SQL by itself (`ToSql`), and ❌ has no
  `FromSql`, a way in no search finds;
- the scripted fakes in `volume/host/`, which only compile for tests;
- `cmdr_tools`' `AskFacts`: its drive was cleaned for a person to read, so it's no id any more.

What reads an id takes it typed or as text (`&(impl Borrow<str> + ?Sized)`): the registry's `get`, which can only find
what was registered, and `mtp_ids`' readers. ❌ Not the routing (`resolve`, `resolve_to_list`), a host seam, or anything
that stores or reports one.

Text that isn't an id stays text, however close it looks: an MTP device id, the prefix `volumes_with_open_listings`
matches on, the stall gate's key in `cmdr-listing` (an id, or an id plus an archive's root), a pass's slot key in
`cmdr-index` (an id, or an id plus the pass's kind), an id from an older scheme that `is_legacy_volume_id` reads off a
file name, `cmdr-drives`' departure key (an id, or a mount path nothing is registered at), the space poller's disk key
(an id, or `mount:` plus a root), an ADB serial, and the stand-in an error report writes for an id.

Reading is `as_str`, `Display`, `Serialize` (a plain string, `string` in `bindings.ts`), and `Borrow<str>`, so a map
keyed by ID answers a `&str`. ❌ No `Deref` or `AsRef<str>`: an ID would pass as any text, a path included, which is the
mix-up the type is for. `volume_id_test.rs` fails to compile if one of the shut doors opens.

`VolumeManager::register` still warns whenever one ID ends up covering two mount roots: a type can't tell a cloned disk
from its original.

## Three questions a remote volume gets asked, and three types that answer them

Conflating any two of these is the bug `src/volume/connection.rs` exists to prevent, and its module doc is canonical for
what each variant means. The split itself is worth stating here, because the types are small enough to look
interchangeable:

- **How live is the SESSION?** `ConnectionState`, via `Volume::connection_state()`. The drive's status, the pane's
  connect views, and the reconnect manager read it. `SwitchedOff` is its one-way end (SMB only): no reconnect, no wait.
  Every connecting backend answers; a local disk, an archive, and the git portal answer `None`. Its companion
  `Volume::connection_generation()` says WHICH session: a counter only a successful in-place rebuild bumps (`None` by
  default; SMB, SFTP, WebDAV, S3, and ADB answer it). A transfer reads "live on a newer generation than my call started
  on" as proof its error was the old session's (`crates/cmdr-operations/src/transfer/volume_outage.rs`).
  `connection_cell.rs`'s `ConnectionCell` is the shared half for the backends whose operations are their own liveness
  detector: the state and the generation in ONE atomic, so a call's loss flips only the session it started on (`lose`, a
  CAS) and only an install moves the generation (`install` for a backend holding a session object, `revive` for one
  whose reconnect is a probe). `connection_reporter.rs`'s `ConnectionReporter` wraps the cell with the volume's
  `Retirement` and its event sink, so those four backends report a transition once and a retired volume reports nothing,
  from one copy of the rule. SMB keeps its own `SessionCell`, which hands the generation out on a lease.
- **WHICH BACKEND serves it?** `BackendKind`, via `Volume::backend_kind()`. ❗ The one an "is this SMB?" test must ask.
  A `connection_state().is_some()` used that way hands an SFTP volume to the SMB indexer, which is exactly what happened
  when one field answered both questions. Backend-side only: the frontend classifies a pane off `fsType` and category,
  because an OS-mounted SMB share is served by `LocalPosixVolume` and this would answer `Local` for it.
- **Is the DEVICE there?** `DeviceReadiness`, set by the device providers alone and carried on `LocationInfo`, never on
  the `Volume`. A phone waiting for its "Allow USB debugging?" tap has no session, so putting it on the session field
  would enrol it in a backoff loop that dials nothing forever.

## Three boundary decisions, and why they hold

A naive reading of what `FileEntry` and `Volume` "need" pulls in 89 files and ~36,200 lines of the app, including
~15,600 lines of `indexing/`, which is the cycle coming straight back. Three decisions keep the closure at the ~25 files
and ~7,600 lines here, and each is worth defending against a tidy-up pass.

### 1. `Volume::notify_mutation` has a no-op default

A default that patched the local listing cache would need the listing engine (`cmdr-listing`, which depends on this
crate, so a cycle) and the app's local reader (`file_system::volume::backends::…`), and those two edges alone drag the
listing cache and local I/O into the graph. So the default is a documented no-op, and the local-FS behavior lives in
`cmdr_local::mutation::patch_listing_after_local_mutation`.

Why this over the alternatives:

- **A required method** (no default body) would touch ~45 `impl Volume for` sites, most of them test doubles, for no
  gain: every one would write `Box::pin(async {})`.
- **A `MutationObserver` trait** would need an injection point the signature doesn't have, so it would land as a
  `OnceLock` global inside this crate, exactly the shape this boundary exists to avoid.
- The no-op is also more correct. All four real backends (`LocalPosixVolume`, `SmbVolume`, `MtpVolume`, and the
  read-only `ArchiveVolume`, which never calls it) override the method; the only callers of a stat-the-real-filesystem
  default would be `InMemoryVolume` and the test doubles, for which it was never right.
- Keeping one helper app-side rather than a default plus `LocalPosixVolume`'s own copy leaves ~50 fewer lines and no
  duplicated cache-patching routine to rot apart.

**Guardrail this leaves behind**: a new mutable backend that forgets to override `notify_mutation` gets a silently stale
pane instead of a free correct one. That's why the trait doc says so and why the backends checklist repeats it.

### 2. `FileEntry::new`'s pure predicates live here

`FileEntry::new` sets `icon_id` through a local `get_icon_id` helper (which calls `icons::special_folders` and
`icons::per_path`), `is_archive` from a fully-qualified inline call into the archive vocabulary, and `is_hidden` from
`is_hidden_by_name` (the dot check), defined right beside it. None of these appear in any header `use` line, which is
exactly why the closure is derived by `cargo check` rather than by grepping imports: a call through a local helper, a
fully-qualified inline call, a `use` inside a function body, and `#[cfg(test)]` items are all invisible to a header
grep.

Every one is a pure name and path predicate with no I/O, a hard requirement since they run for every entry of a
100k-entry listing, so they live here rather than being stripped or injected (stripping the fields was never viable:
`FileEntry::new` has 83 call sites):

- `icons/special_folders.rs` is whole here; its only non-`std` dependency is `dirs`.
- `icons/packages.rs` holds the package half of the per-path classification. The custom-icon half stays app-side: it
  needs a `getxattr` syscall, which is why it never runs during a listing in the first place.
- `src/icons/own_icons.rs` keys a file that carries its own icon (Windows: `.exe`, `.lnk`, `.ico`, by
  `file_extension::has_own_icon`, whose list sits in `file_extension/platform/`) by its path, and names the type icon
  that stands in when the app may not read the place. The read itself and that decision stay app-side
  (`apps/desktop/src-tauri/src/icons/DETAILS.md` § Asking Windows for the pixels).
- `has_supported_archive_extension` and `format_for_name` read one suffix table (§ "Archive extensions the person
  edits"), so the whole name → format vocabulary is here (`ArchiveFormat`, `TarCodec`, `format_for_name`,
  `format_for_path`, `is_sequential`). The decoders that unwrap a tar's outer compression stay with the archive reading
  core. The split line is "naming vs machinery", and it keeps `format_for_name` the single source of truth rather than
  forking a second suffix table.
- `is_hidden_by_name` needs no file of its own (a one-line dot check), but it's the same shape: local POSIX later ORs in
  two I/O-cheap macOS mechanisms (`UF_HIDDEN`, root `/.hidden`) app-side, in `reading.rs`, where the `stat` and the
  volume-root context already are. See `FileEntry::is_hidden`'s doc for the full split.
- **`FileEntry.listed_flags: Option<ListedFlags>`** (`crates/cmdr-fs/src/metadata/listed.rs`) is what a row's own
  listing says about its attribute flags: `User(UserFlags)` (BSD `st_flags`, local macOS) or `Dos(DosAttributes)` (SMB),
  each a raw `u8` on the wire (`{"user": n}` / `{"dos": n}`, bit layouts on the types), omitted when `None`.
  **Decision/Why**: the enum names the scheme so the frontend tells "DOS letters" from the row itself, and a share's
  "none" (`Dos(NONE)`) stays distinct from a backend that lists no flags (`None`; a local row wearing none is also
  `None`). Filled from the stat or directory record the listing already read (no extra I/O); a watcher re-stat reads
  fresh ones, so unlike `tags` there is no carry-forward. `UserFlags::from_st_flags` is the one place raw `st_flags`
  bits are read for a listing; `SF_*` and `UF_COMPRESSED` never enter. `is_hidden` is unchanged and doesn't read this.
  The field fits `FileEntry`'s padding (`crates/cmdr-fs/src/entry/listed_flags_test.rs` pins `size_of`).

  One consequence is worth following: the enum carries a variant whose whole reason for existing lives in the consumer
  crates. `ArchiveFormat::Ooxml` is a zip in every respect the reader and the write guard care about, and separate so an
  edit writes no sidecar into a document and Compress never creates one. The rationale is in
  `crates/cmdr-archive/DETAILS.md` § "Document containers are zips you can edit"; don't restate it here, and read it
  before touching the variant or the suffix table.

### 3. `filesystem_kind` is split: classification here, detection app-side

`detect_filesystem_for_path` reaches `crate::volumes::get_mount_point` (macOS) or `crate::file_system::linux_mounts`
(Linux). Classification is platform-free and detection is thin platform wiring, so only the classification is here.
Callers that want detection are app-side anyway. `mount_is_local_disk` is classification too: a pure allowlist over the
probe's source and type strings, shared by the index's walker choice, a watch's coverage, and the listing engine's stall
diagnosis.

### Which mounts keep a Trash

`filesystem_kind::mount_has_trash` is THE trash rule: a mount keeps a Trash exactly when `mount_is_local_disk` admits
it. Everything else derives from it: `MountClass::has_trash` (so `Volume::has_trash` on a `LocalPosixVolume`, whose
`MountClass` comes from the same allowlist at registration) and the volume list's `supports_trash`
(`crates/cmdr-volumes/src/discovery/platform/macos/fs_type.rs` and its Linux twin). The suggested-ops review reads
`Volume::has_trash` to say a trash group "can't run", and the delete dialog reads `supports_trash`, so the two can't
disagree about a drive.

- **FAT32 and exFAT keep one.** `cmdr-operations`' `move_to_trash_sync` (`trashItemAtURL`) moved a file into
  `/Volumes/<label>/.Trashes/501/` on both, returning that in-trash path, and the file left its folder (verified on
  macOS 27.0.1, hdiutil exFAT/FAT32 image through `testing::disk_images::DiskImage::attach_legacy_fat_fixture`, attached
  once and detached once, 2026-10-26). The list said `false` for both before, a wrong answer that hid the Trash from the
  delete dialog on every USB stick.
- **A network or FUSE mount doesn't.** The OS refuses each item with `NSFeatureUnsupportedError`
  (`TrashRefusalKind::NoTrashForVolume`) and deletes nothing.
- **An unrecognized or unread type promises nothing**, the allowlist's own conservative side, unless the source is a
  block device (`/dev/…`), which is a local disk whatever its type. So both readers pass the SAME two facts: the
  registry's `MountClass` probes source and type, and the volume list's `supports_trash_for_mount(source, fs_type)`
  takes the mount row's source wherever it has one. Only the boot volume and cloud folders pass `None`, since their type
  (APFS, HFS+, ext4) answers alone.
- **Linux follows the same rule unverified** for FAT, exFAT, and NTFS (the FreeDesktop trash via the `trash` crate). A
  refusal there trashes nothing (`TrashRefused`), never deletes.

## Gotcha: `cfg(test)`-conditioned BEHAVIOR stops meaning anything in a dependency

**Any `cfg(test)` that gates BEHAVIOR — not just a test module — silently changes meaning the moment its code moves into
a crate somebody else depends on.** `cfg(test)` is set only while compiling a crate's OWN test target. A consumer's
`#[test]`s compile this crate as a plain dependency, where it is NOT set, so the "test build" arm quietly stops being
taken and production behavior starts running inside everyone's test suite.

**Grep for `cfg(test)` and `cfg(not(test))` outside `mod tests` declarations before moving any code down here.** The
replacement is `any(test, feature = "testing")` (or `not(any(…))`), with consumers switching the feature on through a
**dev-dependency** so it stays off in shipped builds.

**Why this rates a gotcha rather than a footnote**: it is invisible at the call site, it compiles clean, and it fails as
a _timing_ symptom in unrelated tests. `thread_qos::set_current_thread_qos` was
`#[cfg(all(target_os = "macos", not(test)))]`; moving it here started applying the real `QOS_CLASS_UTILITY` to the app's
background threads during the app's own test run. Under nextest's one-process-per-core parallelism that starved a walker
test past its stall watchdog and `indexing::scanner::walker::tests::a_read_that_keeps_delivering_is_never_abandoned`
began failing — a genuine failure that reads exactly like flakiness. Nothing about the diff suggested thread scheduling.

**This applies to `cmdr-index` too, and harder.** `set_current_thread_qos` is called from seven sites across `scanner/`,
`writer/`, and `reconcile/` — all code that moves into that crate. When it does, the same question has to be asked of
every `cfg(test)` in the moving trees, and the QoS no-op has to keep working from a _third_ crate. It is the property
that kept indexing in-process at all.

It bit again on the way in, exactly as predicted: `sqlite_util`'s open counter and its test-only accessors
(`page_cache_kib`, `open_count_for`, `ThreadConnCache::len`) were bare `cfg(test)`, and five app-side test modules
import them. As a dependency they were configured out and the build broke loudly; had they merely gated behavior, the
counter would have gone quiet inside every consumer's suite instead. All of them are `any(test, feature = "testing")`
now.

The same shape bit once more, harmlessly: the `Volume::inject_error` E2E hook is `#[cfg(feature = "playwright-e2e")]`, a
feature that lived only on the app. This crate now declares its own, and the app's enables it via
`cmdr-fs/playwright-e2e`. A feature name that isn't declared in the crate you move code into doesn't error — it warns
about an "unexpected `cfg` condition value" and takes the false branch forever.

## `attr_buf`: the packed attribute layout

`src/attr_buf.rs`. `getattrlist(2)` and `getattrlistbulk(2)` write records whose offsets depend on what was ASKED for,
not on what came back, so a parser that hard-codes offsets for one attribute set breaks the moment the set widens. Two
hand-rolled tables of one packed ABI is how the `getattrlistbulk` listing prototype shipped a shifted-sizes bug. So one
`Request` (a typed set of `Attr`s) builds the `attrlist` AND drives the decode, and callers never see an offset.

Pure by design: `decode_record` (one record, from the front of a buffer that may be longer, which is the `getattrlist`
shape) and `records` (a bulk buffer's `count` records, stopping after the first `BadRecord`). No syscall, no
`FileEntry`, no fallback policy: the local lister and the index's walker each keep their own loop and decide what a
missing attribute means.

The layout rules, each one a bug a hand-rolled parser had:

- **Offsets come from the REQUESTED set, validity from the returned one.** Every call passes `FSOPT_PACK_INVAL_ATTRS`,
  which packs every requested attribute, an unsupported one as zeros with its returned bit clear. An invalid attribute
  reads `None`, ❌ never 0. Walking the returned set instead shifted every later field by 16 bytes on smbfs and exFAT,
  which don't support the added time.
- **`ATTR_CMN_ERROR` packs right after the returned set, ahead of the name**; everything else packs in bitmap order,
  group by group (common, dir, file), so `ATTR_FILE_ALLOCSIZE` precedes `ATTR_FILE_DATALENGTH`.
- **The dir group packs for a directory only, the file group for every other type**, symlinks included. Without a valid
  `OBJTYPE` nobody knows which group was packed, so neither is decoded (and a request with a group attribute always asks
  for the type).
- **An errored record decodes its name and error only**: what else it packs is unspecified.
- **`Attr::ExtendedSecurity` decodes its length only** (`extended_security_len`): the `kauth_filesec` bytes stay in the
  buffer, since its one caller (`metadata::FolderAcls`) only asks whether an entry wears an ACL.
- **Every read is a bounds-checked `from_ne_bytes`**: the kernel packs to 4 bytes, so no aligned cast, no panicking
  index. A record whose length is under the 24-byte header or past the buffer, whose name points outside it, or whose
  implied slots run past it is a `BadRecord`, and a bulk caller distrusts the rest of that buffer.

`kernel_records_decode_to_what_lstat_reports` ties the rules to the real ABI (a temp dir on APFS, every field against
`symlink_metadata`, plus one `getattrlist` by path); the hand-built cells cover the shapes a healthy APFS never
produces, and Miri runs them (`desktop-rust-miri`). `ATTR_CMN_ERROR` is declared here because `libc` doesn't carry it.

`words_as_bytes` is the module's one `unsafe`: callers hand the kernel a `u64` buffer so the allocation is 8-aligned,
and it views those words as the bytes the decoder reads. It lives here, ❌ never as a private copy in a caller, so
Miri's test of it covers every caller.

## Retiring cached read connections, and deleting a database (`sqlite_util`)

Both read paths keep their connections in a thread-local `ThreadConnCache`, so readers never wait on each other. A
database that goes away still has to reach those connections, for three reasons:

- **Windows refuses to delete a file any handle holds** (`ERROR_SHARING_VIOLATION`, os error 32), and to move a folder
  with an open file in it (#1226; seen on the Windows 10 22H2 builder, `cargo test -p cmdr-fs`, 2026-11-18).
- **An unlinked file keeps its blocks until the last handle closes** (POSIX). A forgotten share's database was deleted
  while blocking threads still cached connections to it, so the disk didn't come back until those threads died.
- **A stale connection still answers.** It reads the unlinked file, so a database recreated under the same path reads as
  the old one for as long as the slot survives. The index's `ReadPool` defends with a fresh generation per pool;
  importance reads carry no generation at all.

`retire_read_connections(db_path)` (and `retire_read_connections_under(dir)`, for a whole folder) closes them before it
returns. Each cached connection sits in its own `Slot`, an `Arc<Mutex<Option<Connection>>>` registered by path in a
process-wide weak list. The owning thread locks its slot for each read (uncontended); a retirement upgrades the matching
slots and takes each connection out under the same lock, so it waits for a read in flight and never closes one under it.
Whoever takes a connection out counts the close, so `live_read_connections` stays exact. The emptied entry stays in its
cache until that thread's next use, which a retirement epoch (one atomic load when nothing changed) tells to sweep.

- **Decision/Why: a lock per connection, not a request the owner honours later.** The lazy version (an epoch the owner
  compared on its next read) left a connection open for as long as its thread didn't read again, which on Windows made
  every delete fail. The per-slot lock is uncontended except during a retirement, so the hot path pays a few
  nanoseconds, and nothing serializes readers on different threads. ❌ Don't lock the whole cache instead.
- ❌ **Never retire or delete a database from inside a cache's `f`**: the retirement would wait on the slot its own
  thread holds.

A connection opened AFTER the retirement is kept, which is what lets a recreated database be cached normally: the
retirement only reaches the slots registered when it ran. A slot is registered empty and locked BEFORE its `open`, so a
retirement that runs mid-open sees it, waits, and closes what the open made. A hit runs `f` on the entry in place, so a
panic in `f` leaves the connection cached and counted.

`delete_database(db_path)` is the one way a database file is removed: retire, unlink the main file and its `-wal` and
`-shm`, retire again. The second retirement covers a reader that opened between the first one and the unlink, which
would otherwise be left holding the unlinked file. A refused unlink retires once more and tries again (Windows refuses
while a handle is open, and a reader may have opened in between). A missing file is fine, every file is attempted, and
the second attempt's first refusal is returned. ⚠️ It only reaches cached READ connections: the caller stops whatever
writes the database first. Every place that deletes or replaces a database goes through it (the index reset, the
importance and media stores, a forgotten drive's visits, the operation log's and `main.db`'s set-aside), and "Delete all
Cmdr data" closes the caches under each target with `retire_read_connections_under` before it moves the folder.
`cmdr-index` builds its per-volume removal on it (`crates/cmdr-index/DETAILS.md` § "A volume's files, and the one door
they leave by"), and the three stores' schema-mismatch wipes call it too.

## What the app kept, and why

- **Every real-storage backend** (`LocalPosixVolume`, `SmbVolume`, `MtpVolume`, `ArchiveVolume`) with their `smb2` /
  `mtp-rs` / `gix` / mount-detection dependencies. Only their shared trait moved.
- **`VolumeManager`** — the process-wide registry. The index reaches it through an injected provider, not by importing
  it.
- **`cmdr_local::mutation::patch_listing_after_local_mutation`** — see cut 1.
- **`detect_filesystem_for_path`** — see cut 3. The kind → network mapping over it lives in `cmdr-local` too
  (`cmdr_local::filesystem_kind::path_is_on_network_mount`), which is why `WatchCoverage::ThisMachineOnly` is a variant
  this crate can NAME but never decide: the vocabulary is portable, the mount probe isn't. A backend here answers
  `Volume::listing_watch_coverage` from what it knows; the app answers for OS-mounted shares. Capability model and the
  per-backend answers: `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md`.
- **Every answer to "is this path visible outside Cmdr?"** The trait NAMES the question (`Volume::paths_are_os_visible`,
  defaulting to `supports_local_fs_access`), because "can another app open a `file://` URL for this?" is portable
  vocabulary. Which backends split the two isn't: only the app knows an SMB share stays OS-mounted beside its own smb2
  session, so `SmbVolume` is where the override lives and `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` is
  where the per-backend answers are listed. `Volume::note_root_mount_gone` splits the same way: the trait names the fact
  ("the mount you're anchored to is gone"), and only the app's registry can establish it, since a mount is something you
  may never probe. Same shape as `listing_watch_coverage` above.
- **The listing cache that decides which spellings of a directory are one pane.** The trait names the answer
  (`Volume::listing_path`, identity by default; MTP folds its `mtp://` URL and inner paths together), and the app's
  listing cache keys every store and lookup on it. Why: `crates/cmdr-listing/DETAILS.md`.
- **When a foreign path gets resolved.** The trait names the question (`Volume::find_stored_spelling`: where is this
  path, spelled the way you store it? `Ok(None)` by default), and SMB answers it against real listings
  (`crates/cmdr-smb/DETAILS.md` § "Resolving a foreign path"). Which callers may ask is app policy: only a pane opening
  a directory and a backend swap's respell, never an operation's own calls, where a resolve could land a delete on a
  look-alike twin (`crates/cmdr-listing/DETAILS.md` § "A pane path the volume stores another way").
- **Which row a change is about when it spells the name in the other Unicode form.** The trait names what the volume
  knows (`Volume::unicode_forms`, § "Two Unicode forms of one name"), and the listing engine merges or re-reads on it
  (`crates/cmdr-listing/DETAILS.md` § "One name in two Unicode forms").
- **What spelling a NEW name takes, and whether a look-alike needs a listing to find.** The trait names both facts
  (`Volume::composes_new_names`, read through the provided `spell_new_name`;
  `Volume::matches_names_in_any_unicode_form`), `name_fold` holds the two comparisons (`composed`,
  `differ_only_in_form`) plus `collision_candidate_key`, a deliberately loose filter whose hits a caller confirms on the
  volume (the local conflict scan, `crates/cmdr-local/DETAILS.md` § "The conflict scan"), and the app decides which
  writes create a name and which address an existing entry (`crates/cmdr-operations/DETAILS.md` § "Look-alike names").
- **`icons/per_path.rs`'s custom-folder-icon half**, the NSWorkspace fetch, and the icon disk cache.
- **The scratch-visibility settings** (`advanced.showStagingTempFiles`, `advanced.showSafeSaveFiles`) and the listing
  read-path filter over them. "Is this ours, and does a live operation own it?" is vocabulary; "does the user see it?"
  is product policy, and the safe-save half is about other apps' files entirely.
- **The archive tar decoders**, and everything else in `cmdr-archive`.
- **The allocation-counting harness**, because a `#[global_allocator]` has to be per-binary. It now sits in
  `indexing/test_support.rs`, next to the memory guards that use it.

## Two Unicode forms of one name

`Volume::unicode_forms(dir)` says what two names are that `name_fold::differ_only_in_form` calls the same (`café`
composed and decomposed). ❗ A wrong `OneName` hides a real file and a wrong `TwoNames` shows one file twice, so a
volume claims either only for what was tried on it; `CantTell`, the default, costs a re-read and is never wrong.

- **APFS, case-sensitive or not: `OneName`.** The only macOS filesystem that refused the second of all 20 pairs tried.
- **macOS's SMB mount, HFS+, exFAT, and FAT: `FoundByEither`.** All four refuse `é` beside its other form, find either,
  and list names decomposed (HFS+, exFAT, FAT, and SMB alike). But they fold by old tables, so `differ_only_in_form`
  calls more pairs one name than they do. Made as two files:
  - on SMB and FAT: `ậ` as `a` + circumflex + dot below beside `a` + dot below + circumflex, `Ω` (U+03A9) beside the ohm
    sign, `K` beside the Kelvin sign, CJK compatibility ideographs, and Balinese, Kaithi, Grantha, and Kirat Rai vowels;
  - on HFS+: the ohm, Kelvin, and Ångström signs, `≠`, the ideographs, and those scripts;
  - on exFAT: the swapped marks, the Ångström sign, the ideographs, and those scripts.
- **A share or a stick can also hold `é` twice**, written by another machine. macOS lists both SMB files under ONE
  decomposed name and sends every lookup composed: `lstat` of either row answers for the composed file, its inode
  included, and only `readdir`'s own `d_ino` differs. A file the server holds decomposed alone is listed but answers
  `ENOENT` (Samba 4.23). So a path can reach another file than its row stands for, and every operation refuses one
  (`crates/cmdr-operations/DETAILS.md` § "Two files under one listed name"). The same goes for Hangul syllables and
  voiced kana. The ohm, Kelvin, and Ångström signs and the ideographs are listed as themselves, each reaching its own.
- **On a share, one file is known by the server's number for it** (`FileEntry::node_id`, filled for files on `smbfs`
  alone). ❌ Not `inode`: only a hard-linked file carries one, and `smbfs` reports one link for every file. ❌ Not on
  FAT, which numbers every empty file alike; there, on exFAT, and on HFS+ nothing proves it, so the folder is re-read.
- **NFS, WebDAV, AFP, and FUSE mounts, and every folder on Linux and Windows: `CantTell`.** The server or driver
  decides; on Linux an ext4 folder with the casefold flag folds forms too, and a drive letter can be a Mac's share.
- **Direct SMB, SFTP, WebDAV, NFS, MTP, and ADB: `CantTell`** (the default). Their servers match bytes as a rule, but
  one can sit on APFS.
- **S3: per provider.** R2 stores keys composed, so `OneName`; every other preset kept both keys in its live run, so
  `TwoNames`; an "Other" endpoint is `CantTell` (`crates/cmdr-s3/DETAILS.md` § "Verified providers").
- **In-memory: `TwoNames`**, which is how it stores names.

Verified on macOS 27.0 by creating one form with `O_EXCL` beside the other and listing the folder, on `hdiutil` images
and a Docker Samba share, 2026-12-23. An older macOS may know fewer scripts.

Not to be read for `Volume::matches_names_in_any_unicode_form`, the write guards' whole-volume answer, which says yes
for every folder of a Mac's `LocalPosixVolume`, mounted shares included. What that yes misses on a mounted share,
`crates/cmdr-operations/src/twin_names.rs` refuses.

`listed_once.rs` tells such items from a listing: `ListedOnce::repeats` (a second row of one non-ASCII spelling) and
`out_of_reach` (the folder lists a name whose lookup just said `NotFound`, and a second lookup still does). In tests
`testing::PlayedTwin` makes a folder really list an entry under a name that reaches another one, on every OS.

## The one place prose is produced here

The API contract says this crate emits no user-facing strings. Two things look like exceptions and aren't:

- **`pluralize`** formats "1 file" / "2 files". All 49 of its call sites build log lines. It lives here because it's a
  leaf with no dependencies, not because copy generation belongs in a filesystem crate. One of its outputs does reach a
  UI: `PhaseRecord.trigger` renders in the developer debug panel, which is diagnostics, not product copy. Anyone
  grepping `String` in this crate and concluding the bar was abandoned should read this paragraph first.
- **`git_meta`** (`src/git_meta.rs`) looks like the second, and isn't: `FileEntry::git_meta` is a typed `GitEntryMeta`
  that states a fact, and the host words the Size column from its own catalog. `restic_meta` (`src/restic_meta.rs`) is
  the same shape: a snapshot row's host, tags, and paths as data, worded by the host. `share_meta` (`src/share_meta.rs`)
  carries a share's description as the server set it (and a saved share's place facts), ❌ no words of Cmdr's own, and
  `server_meta` (`src/server_meta.rs`) a Servers row's status as an enum and its account as data.

## Marked log values (`log_private`, `log_detail`, `log_error`)

A log site that knows what a value is says so, so an error report hashes exactly that value instead of guessing where a
name ends. The marker format, the depth rule, and how the report pass reads it are the app's:
`apps/desktop/src-tauri/src/redact/DETAILS.md` § "Marked spans". This crate owns the producer side and the one table
both sides read (`LogKind`, `CLOSER`, `RESERVED`, and `markers`, the lexer).

- **`LogPrivate`, one type for every kind**: `LogPrivate::file_path(&p)`, `::dir_path`, `::path` (leaf kind unknown),
  `::file_name`, `::dir_name`, `::name`, `::volume` (also a share), `::host`, `::user`, or `::new(kind, v)`. Each takes
  anything `AsRef<OsStr>` and borrows it. `{}` writes opener + the value's `{:?}` body + closer; `{:?}` the same inside
  quotes, so a site keeps its key AND its format spec (`path={:?}` stays `{:?}`) and a reader with no span pass still
  sees a keyed field. Use the neutral kind when the site doesn't know; never guess.
- **A list of paths logs as `LogPrivate::path_list(&paths)`**: the count and the first `LOGGED_PATHS` (3), each a marked
  path, never every element (a 200,000-file move's start line was 16 MB and took 945 ms, #1977).
- **Wrap a whole value**: build the joined path and wrap that, never one side of `"{}/{}"`.
- **Decision: the body goes through `<str as Debug>` itself**, via a `fmt::Write` adapter that drops the outer quotes
  (`DebugBody`), never `str::escape_debug`, which leaves a grapheme-extend char raw after the first char: an NFD name
  would then tokenize apart from its `{:?}` spelling. No allocation for a UTF-8 value; a non-UTF-8 one prints lossily,
  as `Path::display` does. Escaping is per char, so `DebugEscaping` can quote a composed stream piece by piece (pinned
  by `the_body_of_a_concatenation_is_the_concatenation_of_the_bodies`).
- **Local text changes by the invisible markers plus the body escaping**: a `{}` site now shows a quote, a backslash, a
  control char, or an NFD accent escaped in the raw file (`Cafe\u{301}`). The terminal and Help > View debug log decode
  each span back. A value marked inside `LogDetail` is escaped once more there (`\\\"`).
- **❌ A marked string is never data.** No `From`/`to_string` helper, `#[must_use]`; `ToString` comes free with
  `Display` (and clippy's `disallowed-methods` can't target that blanket impl for one type), so the `log-private-values`
  check catches a `.to_string()` or `format!` of one outside a log macro, and fails on any unmarked value inside one
  (`scripts/check/checks/DETAILS.md` § "The log-private-values check").
- **`LogDetail`** quotes foreign text and replaces every reserved char in it with U+FFFD: an OS message echoing a
  hostile name would otherwise quote a raw closer into a depth-1 one, the depth its own spans sit at. Its 1 KiB cap
  stays.
- **`LogDetail(text).marking(&[LogPrivate…])`** marks each occurrence of the values the caller handed the OS or tool,
  then Debug-quotes the whole, so its spans land at depth 1. The longest value claims first (a file inside a marked dir
  stays one span); an occurrence glued to a letter or digit is part of another word and stays text; both sides are
  compared with reserved chars replaced, so a hostile name still finds its echo, and the span carries the RAW value, so
  it hashes like the same value's leaf wrapper. The cap cuts before a span it would split. A differently spelled echo
  (NFD, shell-quoted) stays text for the report's own redaction and echo scrub.
- **`LoggedText`** is the sibling for text Cmdr already logged (the Flow B note quotes a `log_error!` message): same
  quoting and cap, but it keeps every marker, since they're our sites' own. A stray from an unmarked site stays a stray,
  one depth down, which the report pass fails closed on. Its cap uses `markers` and the report pass's pairing rule (a
  closer at its opener's depth) to cut before a span it would split, at any depth.
- **`LogError(&e)` (`log_error.rs`)** logs an error whose fields hold paths. **Decision: no marking `Display`.** A
  converted type writes its text ONCE, in `ErrorLogText::write_log_text`, through an `ErrorText`: its own words with
  `write!`, each path or name with `out.value(LogPrivate::…)`, a nested converted error with `out.error(…)`. Its
  `Display` is `write_plain(self, f)` (values as themselves); `LogError` runs the same function marking. **Why**:
  `Display` and `Debug` reach IPC, technical-details panels, and stored messages (`to_string()`, `format!("{e:?}")`), so
  a marker there would leak into UI; one function behind both texts means they can't drift (stripped of its markers, the
  logged text IS `Display`, pinned by `the_logged_text_is_display_once_its_markers_are_gone`). In a log line the error's
  own words and any backend message it carries are foreign text: their reserved chars print as U+FFFD. An empty value
  writes no span. `{:?}` of a `LogError` quotes the marked text as one field, spans one depth down.
- **Converted**: `VolumeError` (each path variant marks its path by the kind it carries: `StaleDestinationHandle` and
  `IsADirectory` a dir, `ColdStorage`, `SourceChanged`, and `SourceChangedCopyStays` a file, the rest neutral;
  `ReadOnly` too, since some backends put a message there; the message variants stay text), `FriendlyGitError`,
  `cmdr-index`'s `VolumeScanError` (whose `ConsecutiveFailures` keeps the last error typed for this), `ScanError`,
  `WatcherError`, `NotWalkable`, and `SizeError` (a root outside the index or a refused watch rides as a typed path, ❌
  never a `format!`), `cmdr-operations`' `MutationError`, conflict `VolumeScanError`, and `FlushFailure`,
  `MtpConnectionError`, `cmdr-archive`'s `ArchiveError` and `MutationError`, `cmdr-operations`' `RenameStartError`, and
  the app's `ReconnectError` and `ViewerError`. A log site formats them through `LogError`; the type system refuses
  `LogError` of anything else, and `log-private-values` fails on one printed plainly (`{}` or a derived `{:?}`).
  `WriteOperationError` (~50 variants, all IPC) writes its text as its JSON (`ErrorText::json`: the plain JSON in
  `Display`, each field marked by its `log_detail` table in a log line), so a `MutationError` detail or a `VolumeError`
  message that wraps one holds it as `ErrorDetail::of(e)`. A site logging the error itself uses `error.log_detail()`, in
  a `detail=` field (capped, keyed the way the frontend's lines are). **Why**: its derived `Debug`, flattened with
  `format!("{e:?}")` into a detail or logged as `{:?}`, shipped most of a filename holding `, ` (cmdr-reports#103).
- **Finding the sites**: compile the workspace with a converted type's `Display` (and `Error`) removed; every error left
  is a site that formats it plainly. A log site switches to `LogError`; a site building IPC or technical-detail text
  stays plain on purpose.
- **`ErrorDetail` (`error_detail.rs`) is the message field that stays typed**: an error wrapping another one's text
  holds `ErrorDetail::of(cause)` where it held `cause.to_string()`, and a backend's own words about a path take
  `ErrorDetail::at_path` / `path_then` / `around` / `path`, which mark the path and keep the words as text (a path a
  backend handed back where its words might be, as `VolumeError::PermissionDenied` does, goes in as `path`: failing
  closed costs the words a token). Our own words about which step failed, then a typed cause, take `ErrorDetail::after`.
  Its `Display`, `Debug`, JSON, and specta type are that plain string (a stored one deserializes as text; equality
  compares the text), so IPC and bindings don't change; its `ErrorLogText` writes the cause's own, values marked. Text
  from the OS or a third-party crate goes in with `.into()` and stays foreign text. Every `VolumeError` and
  `WriteOperationError` message field carries one, as do `ViewerError::{Io, Archive}` and `ArchiveError::Io`.
- **`log_json` (`log_json.rs`) is a value's JSON for a log line, each field marked by kind**: the caller's table maps a
  key to `Mark(kind)`, `Detail` (an `ErrorDetail`, which serializes its marked log text while `log_json` runs, a
  thread-local mode nothing else sets), or `Words` (reserved chars replaced, so another party's text can't forge a
  span). The plain JSON (IPC, stores) never carries a marker. **Decision: a span's body passes through verbatim.** It is
  already the value's `{:?}` body, so JSON-escaping it again would put it a depth below its raw markers; `\"` and `\\`
  are JSON escapes too, so the text stays JSON, and stripped of its markers it IS the plain JSON (pinned by
  `the_logged_json_is_the_ipc_json_once_its_markers_are_gone`). `LoggedJson`'s `Debug` is `LoggedText`'s, so its spans
  sit at depth 1. `WriteOperationError::log_detail`'s table fails closed: an unnamed string key is marked as a path.
  `log_json` nests (a detail holding a `WriteOperationError` runs one mid-serialization), so its marking scope restores
  the mode it found, ❌ never `false`, or every detail after the nested one would serialize plain (pinned by
  `a_nested_log_json_leaves_the_outer_one_marking`).
- **A typed failure crosses an `io`-only seam inside the `io::Error`**: a byte source hands `io::Error::other(e)` (a
  `VolumeError`) or `io::Error::other(ErrorDetail::of(e))` (a crate that mustn't name `VolumeError`), and
  `VolumeError::io_detail` / `ErrorDetail::from_io` take it back out typed (`from_io_without_path` uses it). Its
  `Display` is the cause's, so nothing reading the text changes.
- **The known gap**: a third-party crate's own text (`smb2`, `mtp-rs`, `gix`, `rusqlite`, a `JoinError`) is flattened
  before we see it, prints plain, and gets only the report's regex fallback. Nothing here walks `source()`: no converted
  type has one.

## `ScanBoundary`: one seam, so a walk can't count without asking

`Volume::scan_for_copy_batch_with_boundary` promises counts that are **cumulative for the call** — callers shift by
their own baseline across several calls, so a per-path reset makes the scan dialog's counters jump backwards. Every
remote backend needs exactly that, and two hand-rolled copies would drift on precisely the part that matters. So the
boundary lives here and every backend counts through it.

⚠️ The counting exists at all because a recursive scan over a network backend reports nothing until it returns: the
transfer dialog sits on "0 files" for the length of the walk, and `crates/cmdr-operations/src/scan_watchdog.rs` — which
bounds a preview by INACTIVITY — can't tell a slow tree from a server that stopped answering.

**Reporting and stopping are one call, deliberately.** `boundary.file(path, size).await?` and
`boundary.dir(path).await?` count the entry AND answer the user's Cancel and Pause, so a backend author reaches the stop
by writing `?` on a call they were already making. The alternative — a separate stop parameter beside the callback — is
a thing a backend can be handed and quietly not use, and the only symptom of that is a Cancel button doing nothing on
one backend while the numbers stay perfectly correct. ❗ Ask BEFORE a round trip, never after: a boundary on the far
side of a listing is a boundary the user waits out, which over a sleeping NAS is seconds per directory.

**What the owner implements** is `ScanStopSignal` (`scan_stop.rs`), not anything in this crate: `crates/` carry no
`tauri` and can't name a write operation. The handle is `ScanStop`, `Arc`-held so a backend walking inside
`spawn_blocking` can carry one across the closure, cloned once per scan and never per entry. Cost is ~2 ns per entry
against the ~1–3 µs syscall or round trip the entry already costs.

**The copy hands the same signal to its destination** through `VolumeReadStream::stop_signal`, for an upload that
buffers ahead of the wire (S3's parts): the pause that parks the source stream can't reach bytes already read. The
engine's checkpoint stream answers it; every other wrapper forwards its inner stream's answer.

**A stopped scan returns `VolumeError::Cancelled`, ❌ never a partial `BatchScanResult`.** Callers read a scan's totals
as the size of the transfer they're about to run, so a truncated total that looks successful is a progress bar finishing
at 30% and a free-space check passing when it shouldn't.

**A read that fails asks the owner whether to run again** (`scan_outages.rs`). A backend sends each read of its walk (a
stat, a listing) through `boundary.through_outages(path, || read)`; a boundary built `waiting_out(&owner)` hands the
failure to the owner's `ScanReadJudge`, which may wait out a dropped session (a copy's pre-flight:
`crates/cmdr-operations/src/transfer/volume/scan_wait.rs`, with the operation's budget, Cancel, and Pause) and answer
`Again`. The patience is the owner's (only it has an operation); the retry is here, next to the walk, because only the
walk knows which round trip failed. ❗ Only a READ goes through it, and nothing is counted inside it: entries reach
`dir` / `file` after the read answers, so a read run again counts each entry once and the walk carries on at the
directory it was listing, ❌ never from the top. `scan_walk.rs` (everything on `ScanSource`) and SMB's own walk route
their reads through it; a backend with no session to lose (local, MTP, archive, in-memory) has nothing to wait for.
Pinned by `scan_walk_test.rs::a_read_the_owner_rides_out_runs_again_and_counts_each_entry_once`.

**A folder the account may not open fails the scan**, unless its owner built the boundary `going_on_past` an
`UnreadableFolders` (`unreadable_folders.rs`), which then names each one: none of what's in it is in the totals, and
only its owner knows what that means. A backend hands every listing that failed to
`boundary.or_unreadable(folder, listed)`. ❗ Only `PermissionDenied` is the folder's own; any other failure ends the
scan. In tests, `InMemoryVolume::set_unreadable_folder` and, over OS paths, `cmdr_fs::testing::UnreadableFolder` close a
folder (in either of Windows' two forms, plain or `\\?\`), since nothing is closed to the root account a container runs
tests as.

**Granularity is per backend, and uniformity would be a lie.** A backend that walks a real tree (local, SMB, MTP, and
everything on `scan_walk`) asks per entry; one whose per-path scan is a bounded walk over an already-loaded index
(in-memory, archive) asks per source path, which is the smallest unit of waiting it has. `volume::conformance`'s
`assert_batch_scan_stops_when_told` and `assert_batch_scan_asks_inside_the_walk` pin which is which.

**Loose files picked in one folder come off one listing of it** (`scan_walk::picked_rows`), where that's cheaper
(`listing_pays`: 16 or more, and at most 25 rows per picked item) and only where a backend's rows say what its stat does
(`ScanSource::rows_answer_for_a_stat`: SFTP, WebDAV, NFS). A link, a row without a size, one that leaves out what the
stat may say (SFTP: a date, or the kind), a name the listing doesn't hold, and a folder that won't list go to their own
stat. **Why not always**: 16 files of a 100,000-file folder are 16 round trips one by one, and about 1,000 as an SFTP
listing. How big the folder is comes from the pane that shows it (`ListingHost::shown_entry_count`), watched or not: ❗
a hint of cost, ❌ never what's in it. A folder no pane shows counts as 50,000. **Why not S3**: a file's own date is on
its HEAD alone, and a copy decides "older" by it.

**A read the walk may abandon races the stop.** Between boundaries, a stop waits out the read in flight: one round trip
on a share, but a listing in a restic snapshot can wait on the repo's whole index load, minutes on a big repo. A
`ScanSource` whose reads survive their future being dropped answers `abandons_reads_on_stop()`, and `scan_walk` races
each stat and listing against the stop (asked every 50 ms, since the stop has no wake-up). ❌ Off by default: dropping a
read mid-flight wedges a phone mid-transaction.

### The recorder: the selection's shape, entry by entry

A transfer shows its selection as a live tree (`crates/cmdr-operations/src/transfer_tree/`), and the copy scan is the
only walk that ever sees every entry of a remote selection. So **every entry carries its path**, and a caller that wants
the shape hangs a `ScanRecorder` on the boundary (`recording_to`); `dir` / `file` hand it each entry they count. Same
reasoning as the stop: the call a backend already makes per entry is the one it can't forget, and nobody pays when
nobody listens.

- **Paths are in the CALLER's form**: the path the batch was handed for a source, joined with each child's name. A
  backend walking in its own path space carries the caller's path down beside its own (SMB's share-relative
  `scan_recursive`, MTP's device-path `scan_entries`). A path the caller can't place under a source is dropped, so a
  backend that reports its own form shows up as a tree with holes, ❌ never a wrong tree.
- **`subtree(path, &scan)`** counts AND records a subtree whose children nobody walked (the trait's per-path default):
  the caller gets an opaque folder with known totals, and the transfer discovers its children live.
- **`counted(&scan)` + `recorder()`** are for a walk that can't await the boundary per entry: the local backend's
  blocking `dir_read::walk_sizes` (the recorder is `Arc`-held for that closure), and the in-memory and archive batches,
  which record from their index under a lock. They record each entry themselves and fold the totals in without a second,
  opaque record. ❌ Never `subtree` after recording the entries: the recorder would see the folder twice.
- `testing::scan_recording::ScanRecording` keeps what a scan reported, for the per-backend cells that pin it.

## Server-side work: `copy_on_server`, `copy_within`, and a rename that copies

`server_side.rs` holds the vocabulary for work a server does on its own.

**`Volume::copy_on_server(source, from, to, mode, progress)`** is the transfer engine's one server-side copy, asked
before every streamed file (`crates/cmdr-operations/src/transfer/volume/server_side_copy.rs::try_server_side_copy`).
Some protocols copy a file without the bytes travelling through Cmdr (SFTP's `copy-data@openssh.com`, S3's `CopyObject`
and `UploadPartCopy`, SMB's `FSCTL_SRV_COPYCHUNK` within one share). Contract points, all load-bearing:

- ❗ **The backend decides which sources it can copy from**, from `source`'s concrete type and identity
  (`as_any().downcast_ref`), ❌ never a path: two S3 places of one account are two instances that can copy between them,
  while a copy on a server the source path doesn't belong to copies the wrong file, silently. The default answers only
  for the very same instance (`std::ptr::addr_eq`), through `copy_within`.
- ❗ **`may_copy_on_server_from(source)` is the same test as a pure predicate**, asked before the engine stages anything
  (ERR-PTRGY: asking every pair cost a stage and a delete per file). `false` means `copy_on_server` would certainly say
  `NotSupported`; `true` only means "ask". Default: the same instance, on a backend that `supports_copy_within` (SFTP,
  WebDAV, ADB); S3 and SMB override both from one helper each (`same_account_peer`; `server_copy_peer`, a sibling share
  of one server and account). A backend that overrides `copy_on_server` overrides this too, or the engine never asks it;
  `conformance::assert_copy_within_matches_what_is_offered` catches the `copy_within` half of that.
- **`NotSupported` means "stream it"**, never a failure: a backend with no such operation, a server lacking the
  extension, or a source it doesn't recognize.
- **`to` is written under `mode`, as `write_from_stream` writes it.** A whole-publishing backend
  (`publishes_writes_whole`) publishes the copy whole too, so the caller writes its final name, `CreateNew` when it
  expected the name free; every other backend's destination holds a byte-incomplete file while the copy runs, so the
  caller stages it exactly like a streamed write. The default refuses `CreateNew`, because `copy_within` truncates.
- **Cancel and pause arrive through `ServerCopyProgress`**: `advanced` answers `Break` to stop (the backend removes its
  partial, then answers `Cancelled`), and `checkpoint` is where a backend that copies in pieces (S3's parts, SMB's
  copychunk slices) waits out a pause before starting each one.

**`Volume::copy_within(from, to, on_progress)`** is the older, same-volume-only form that SFTP, WebDAV, ADB, and SMB
implement; the default `copy_on_server` calls it, so they need nothing more than `supports_copy_within() == true`. SMB
overrides `copy_on_server` too, keeping the default's gate, only so a pause reaches its slice checkpoints
(`crates/cmdr-smb/DETAILS.md` § "Server-side copy (copychunk)").

**`Volume::write_at_offset(target, at, stream, on_progress)`** overwrites a file from byte `at` on, keeping the bytes
before it, so a caller can build a file on the server from a `copy_within` copy plus a new tail: a remote zip edit that
only added uploads just its tail this way (`crates/cmdr-operations/src/archive_edit/DETAILS.md` § "Remote edit: the lean
commit"). `supports_write_at_offset` says whether to try, before any copy is made. Only into a temp the caller just
made, and ❗ nothing past the last written byte is cut, so the write must reach the old end. Default `NotSupported`; SMB
implements it (`crates/cmdr-smb/src/volume/write_at.rs`), and `InMemoryVolume` with `with_write_at_offset`.

**`Volume::rename_as_listed(from, to, row)`** renames a file only while it's still what its listing's row says, with the
look the rename starts from. The default answers `NotAsListed` with no I/O; `cmdr-s3` overrides it, since a rename there
looks first anyway. **Why**: `cmdr-operations`' `carry.rs` moves a folder on an object store file by file, and asking
for each row again was a listing request per file.

**`Volume::rename_work(path)`** answers whether renaming one ENTRY is one call (`RenameWork::OneCall`, the default, with
no I/O) or a copy plus a delete (`CopyThenDelete`: an object store's folder or big file). Every `rename` caller asks it
first and sends a copying entry through the transfer engine; ❌ never inferred from a backend kind, because the answer
is per entry. Its two helpers: `tally_subtree(path, cap)`, a bounded count of what such a rename carries, keeping each
file's size and date for the rename's cost estimate (default `server_side::tally_by_listing`, one listing per folder),
and `delete_files(paths)`, the batch delete a move's source sweep calls per folder level (default: `delete` per path, a
gone path answering `Ok`).

## How many deletes go at once: `max_concurrent_deletes`

What a volume answers is the person's number (`BackendSettings::max_concurrent_deletes`) under the backend's own
ceiling.

- **Its own answer, ❌ never `max_concurrent_ops`**: that one is chosen for copies, which fill a connection, while a
  delete is a small request that waits for its answer.
- **❌ Never a reason to open more connections or to sign in again**: a backend where each request in flight holds a
  connection answers at most the number it opens anyway.
- **One by default**, so a new backend overlaps its deletes only once somebody knows it may.
- **Read as each delete goes out**, so a moved setting counts at once. A backend that batches (`delete_batch_size`) is
  never asked.

What each backend answers, and what a delete does with it: `crates/cmdr-operations/src/delete/DETAILS.md` § "A few files
on their way at once".

## `root_anchored`: the one rule for turning a caller's path into a backend's

Cmdr's UI speaks two path dialects — a pane sends the absolute path it displays, the transfer dialog's destination box
sends a volume-relative one — and a leading `/` doesn't tell them apart. `volume::root_anchored(root, path)` is the
single rule that folds both into the absolute, root-anchored form: root spellings (empty, `.`, `/`) are the root; a path
already under the root passes through, matched by whole COMPONENTS so a sibling mount (`/Volumes/testshare-1`) can't
pass as being under `/Volumes/testshare`; anything else hangs off the root, minus its leading `/`.

It lives here rather than in the app because the ambiguity is a property of the TRAIT's path contract, and because four
app-side sites plus `LocalPosixVolume::resolve` have to agree on the answer byte for byte (an O_EXCL reservation and the
write that later lands on it; a pending-write registration and the writer it's meant to match). It's idempotent, so a
caller anchors without knowing which dialect it holds, and it never asks `is_absolute`, so a scheme-shaped MTP root
works the same.

The tail hangs off a `/`-spelled root by text with a `/`, POSIX's `Path::join` spelling, on every host: Windows' join
put a `\` into a remote root (`sftp://…/srv\photos`), which `to_remote_path` refuses. A native root that holds a `\`
keeps `Path::join`. `ListedFolder`'s row-spelled-folder join follows the same rule.

Its typed twin, `volume::anchor_at_root(&AppPath, wire: &str)`, keeps the three rules and answers a canonical
`AppPathBuf`: a trailing `/` and `.` names go, "already under the root" is `is_on_volume` (a UNC server and share match
without case), `/` alone separates (so a remote name's `\` stays a name; a drive root refuses it, `Backslash`), and a
`..` is refused (`DotName`) where the `std::path` form passed it on to climb off the volume (pinned in
`path_helper_pin_test.rs` as today's answer). Text naming another volume's path (its own scheme, drive, or UNC root, or
a folder beside the root on the same server) is refused as `AnchorRefusal::OffVolume`, where the path form hung it off
the root as a chain of names (`…/srv/data/sftp:/…/srv/data-1/x`); a POSIX `/x` stays volume-relative under every root,
the transfer dialog's spelling. New callers take the typed twin.

**Anchoring is the CALLER's job, and that's deliberate.** A backend that guesses at the dialect addresses real files at
the wrong place: `SmbVolume::to_smb_path` answers `NotFound` for an out-of-mount absolute path instead, which is correct
and is exactly why the anchoring has to happen upstream. Consumers:
`commands/file_system/volume_copy.rs::resolve_dest_path` (every copy / move / compress / scan destination),
`path_exists`, and the transfer engine's local shortcuts.

**A typed path that repeats the root folder is anchored anyway, and the dialog warns (`volume::root_echo`).** On a place
rooted at a server folder (`sftp://test_user_1@nas:22/srv/data`), a user typing the server path they know
(`/srv/data/photos`) gets `/srv/data/srv/data/photos`. Decision: keep the anchoring and warn, ❌ never strip the prefix
on our own. Why: the doubled folder can be real (a place rooted at `/home/test_user_5` holding
`/home/test_user_5/home/test_user_5/folder`, which F5 prefills as `/home/test_user_5/folder`), so a silent strip would
send that copy somewhere else. `root_echo(root, typed)` answers both readings (`resolved`, server-side, and `stripped`,
volume-relative) for the transfer dialog's warning and its "Use shorter path" button. It only fires for a scheme-shaped
root with a folder below the server's `/`: a mounted root (`/Volumes/testshare`) is matched by `root_anchored`'s
pass-through arm, and a root at `/` reads the same both ways. Folders match by whole components. It takes the volume's
typed root and the box's text as typed (the app's and the browser demo's callers): the box's text is a person's,
volume-relative and unnormalized, so it never becomes an app path first; both readings are spelled by the app path's
POSIX arithmetic, and text holding a `..` has none.

## Extended attributes

`Volume::supports_xattrs`, `read_xattr_many`, `write_xattr`, and `remove_xattr` are byte-level and know nothing about
tags, so FinderInfo and copy-preserving can use them later. The default is unsupported. Decision/Why:

- **Answers per path.** A batch of 500 rows must not fail because one row vanished, and a store that overlaps its reads
  (smb2) answers as they finish.
- **`XattrReadMode` is the caller's statement about the paths.** `Verified`: a missing file is `NotFound`, for a read
  that decides a write. `AssumePathsExist`: a missing file is `Ok(None)`, for paths a listing just named, and a server
  spends less to say it.
- **Who answers**: `LocalPosixVolume` (`xattr`, so a kernel mount of a share goes through `smbfs`), `LocalWindowsVolume`
  (NTFS streams, § "Extended attributes on Windows"), `SmbVolume` (named streams, `crates/cmdr-smb/DETAILS.md` §
  "Extended attributes"), `InMemoryVolume` (the reference). Every other backend keeps the default, and an archive, the
  `.git` portal, and a restic view can't hold one by design.
- **`list_xattrs_many` answers a delete, so a path that can't say is an `Err`**, ❌ never an empty list. A volume that
  stores none answers "none" with no I/O; an archive, which can't store one, lists what its entries carry (its default
  would claim none). Its caller: `crates/cmdr-operations/src/packed_attributes.rs`. For a local path the same rule is
  `metadata::xattr_names_at` / `read_xattr_at` (`strict_xattrs.rs`), beside the lenient readers a copy uses.
- `conformance::assert_xattrs_keep_their_promises` holds the contract, under a plain name a server deletes as told; a
  Finder tag on a QNAP isn't one (`Volume::remove_xattr`).

## Extended attributes on Windows

NTFS has no xattrs a Mac would find, but a file and a folder can hold named streams beside their bytes, which is where a
Mac's SMB client and a NAS put them. So a tag Cmdr writes on a Windows drive is the same tag to a Mac over SMB.
`metadata/stream_names.rs` holds the names, `metadata/platform/windows_xattrs.rs` the reads and writes, and
`extra_streams/platform/stream_io.rs` one stream at a time.

- **The rule: a stream is an attribute when it's `AFP_AfpInfo` or `AFP_Resource`, or its name says `com.apple.…` or
  `user.…` and is spelled as a Mac spells that attribute.** Everything else is somebody else's: `Zone.Identifier`,
  SmartScreen's, `com.dropbox.…`, an app's own. Listing, reading, writing, and removing all go through
  `xattr_of_stream`, which takes a stream only if `stream_of_xattr` gives the same name back, so none can reach a stream
  another wouldn't show. The other streams ride with what carries them: `CopyFileExW`, or
  `extra_streams::carry_other_streams` where that call isn't used, and an extract writes the Mark of the Web.
  - **Decision/Why no other namespace**: a Mac app's `org.example.app` could be a Windows program's stream just as well,
    and nothing in it says which. A copy that brings one counts it as lost. `user.` is in because every attribute a
    Linux user sets starts so. ❗ A Windows program whose stream starts with `user.` or `com.apple.` would be taken for
    an attribute; none is known.
  - macOS's `com.apple.provenance` is none: no copy carries it.
- **Names**: the characters NTFS refuses move to U+F001–U+F029, `:` to U+F022, a space or a period only at the end.
  Samba (`source3/lib/string_replace.c`, `macos-builtin-mappings`, which `vfs_fruit` turns on) and macOS (xnu's
  `bsd/vfs/vfs_utfconv.c`, `ucs_to_sfm`, asked for by `smbfs`) hold the same table (read at samba `6c92551e` and xnu
  `f6217f89`, 2026-12-28), and `cmdr-smb`'s `copy_xattrs_test.rs` holds it to smb2's.
  - **Refused, so counted as lost**: a name with a `/` (macOS sends it as U+F022, so it comes back as a `:`), one that
    holds U+F001–U+F029 itself, and one past 255 UTF-16 units.
  - NTFS ignores case in a stream's name. An attribute whose name differs from a stream there in case alone is refused.
- **Finder Info is 32 of `AFP_AfpInfo`'s 60 bytes**, from byte 16; a write keeps the rest, and bytes that aren't one are
  neither handed out nor written over (Samba `source3/lib/afpinfo.c`). The resource fork is `AFP_Resource` as is. An
  empty one of either is how a cleared one looks, and reads as none, as in `smbfs`' `smbfs_smb.c`.
- **No write moves the Modified date.** NTFS dates the file for any stream written. Each writing handle is told to leave
  the dates alone (`SetFileTime`, all bits set) before its first byte. **Why not put the date back after**: a crash in
  between would leave the wrong one, and so would another program's save.
- **A write that fails puts the old value back**, or removes a stream it made; one over a value past 16 MiB (only a fork
  is) is refused untouched, since that couldn't be held to put back. **Why in place**: NTFS renames a stream only onto a
  name that's free or empty (Microsoft's `FILE_RENAME_INFORMATION`), so a value can't be swapped in one step. ❗ A power
  cut in the middle of a write can still cost the one attribute being written.
- **The item itself, ❌ never a link's target** (`FILE_FLAG_OPEN_REPARSE_POINT`), and an online-only file stays in the
  cloud. A read-only file refuses a write and a removal, as a Mac's locked file does. ❗ A read-only folder refuses a
  write too, NTFS's own rule, though the bit there is only Explorer's mark on a customized one.
- **A drive without streams** (FAT, exFAT, some shares) answers `Unsupported` for each call, and a copy's write answers
  `Refused`, ❌ not `NotApplicable`: `LOCAL_DISK_CAPS` says this OS's disks keep xattrs, so only a refusal makes the
  copy count the loss.

## Finder tag names

`finder_tags.rs` is the one tag codec (the binary-plist `_kMDItemUserTags` value) and the one answer to "is this the
same tag?", shared by the app's writers (`crates/cmdr-file-tools/src/tags_io.rs`) and the engine's rename
(`crates/cmdr-operations/src/tag_rename/`). The frontend mirrors the key in
`apps/desktop/src/lib/file-explorer/tags/tag-key.ts`.

- **The rule: case-insensitive and blind to Unicode form, everything else exact.** `tag_key` is `name_fold::fold_name`
  (NFC, lowercase, the full folds ß→ss, ſ→s, ς→σ). Spaces count: "Work " is another tag.
- **Evidence** (verified on macOS 27.2.1, a Swift probe over `NSURL` `tagNames` and `getxattr`, 2026-12-20):
  - A file stores whatever spellings it's given: setting `["Work", "work", "WORK"]` writes all three. So a file can't be
    trusted to dedupe, and every writer here does it.
  - macOS resolves a tag's color from its registry case-insensitively: `GREEN` and `gReEn` come back as color 2,
    `Green ` (trailing space) as color 0.
  - The comparison Foundation uses for that, `caseInsensitiveCompare`, treats NFC and NFD as equal and folds `ß` to `SS`
    (`STRASSE` = `straße`), but not Turkish dotless ı to I. `fold_name` agrees on all three.
  - Spotlight is case-sensitive unless asked: `kMDItemUserTags == 'work'` misses `Work`, `== 'work'c` finds it.
- **The one gap**: `fold_name` also drops the zero-width and direction code points HFS+ ignores in file names; a tag
  holding one would match its twin without it, where Foundation wouldn't. Nobody types those into a tag.
- **`TagEdit::Add` never makes a near-duplicate**: a file that already carries the name in any spelling keeps its own
  spelling and color.
- **`renamed`**: the renamed tag takes the place of the file's first old spelling, and every other spelling goes.
- **Decision: a merge takes the target's color** (`TagRename::merge_color`; the app picks it, Finder's registry first:
  `crates/cmdr-file-tools/DETAILS.md` § "Named tags: the tag editor"). Renaming into a tag that already exists says
  "these files belong to that tag", and that tag already shows one color on its other files and in Finder's sidebar.
  Keeping the old tag's color would give one name two colors, which Finder settles arbitrarily. A file that already
  carries the target keeps its own entry; the old one goes, so no file holds the name twice. A rename into a new name
  keeps each file's own color. A respell (same tag, new case) never merges.
- **`TagRename::new` is the only door**: a blank name, a line break (the `\n` before the color), or a color past 7 can't
  reach a writer.

## Changing attributes

"Change attributes" (TC's dialog: the mode, macOS's Locked and Hidden, the four DOS attributes) speaks the vocabulary in
`src/metadata/attributes.rs`: `AttributeModel` (what a path offers), `AttributeState` (what an item wears),
`AttributeChange` (per bit `Keep | On | Off`, plus smart execute), and `AttributeWriteError`. Four `Volume` methods
answer it: `supports_attribute_changes` (folded into `capabilities().can_change_attributes`), `attribute_model_at`,
`read_attributes`, and `write_attributes`. A backend whose model never varies by path (SMB, SFTP, NFS) answers
`uniform_attribute_model` instead of the first two, whose defaults read it, so the capability and the model can't
disagree. Decision/Why:

- **The model is per PATH, the capability per BACKEND.** The predicate greys the command; the model is async like
  `supported_dates`, because the local root spans filesystems (an exFAT stick keeps no modes, an smbfs mount is better
  reached directly). `cmdr-local`'s classifier takes the RAW fs type, ❌ never `FilesystemKind` (it folds tmpfs, nfs,
  and overlay into `Other`): `crates/cmdr-local/DETAILS.md` § "Changing attributes".
- **Each write lands an EXACT target**, computed per item by `AttributeChange::target` from that item's own state. A
  delta sent to the backend would make "what changed" unknowable for the undo; an exact target makes the journal's
  before/after the truth. Only touched bits move, so a 644 and a 600 file keep their difference under `g-r`. Smart
  execute sets an `x` bit on folders always and on files that already have one; the DOS read-only bit never changes on a
  folder (Explorer's customization marker); a link's target is its own state. An overlapping set and clear is
  unrepresentable: the fields are private and every builder keeps the two halves apart.
- **The answer is a re-read**, not the target: a kernel drops setgid on a group the owner isn't in. A caller compares
  the two to tell "not fully applied".
- **The step order is one pure function** (`src/metadata/attribute_steps.rs`) over a syscall seam, so the refusal cells
  run without root. `uchg` and `uappnd` refuse a `chmod` with `EPERM` even for the owner, so a mode write on an item
  wearing either unlocks first, chmods, then sets the target's flags (relocking). A refused step puts back what the
  earlier ones changed, newest first; a refused put-back that leaves the item changed reports `resulted: Some(state)` so
  the caller journals what's really there. `None` means untouched, judged by the item's re-read: a later put-back can
  repair an earlier refused one (the unlock's own put-back restores the flags a refused relock left off), and a `Some`
  equal to the start would journal a row that changed nothing. Properties over a fault-injecting fake (any refusal at
  any call): `attribute_steps_tests.rs::properties`; the target arithmetic's: `attributes_properties_test.rs`.
- **Never through a link.** A write at a link refuses as `AttributeRefusal::Link`. macOS writes with
  `fchmodat(…, AT_SYMLINK_NOFOLLOW)` and `lchflags`. Linux opens `O_PATH | O_NOFOLLOW` and chmods `/proc/self/fd/<n>`
  (what glibc 2.32+ does inside `fchmodat`; our floor is 2.31, where that call answers `ENOTSUP` for every path); its
  `fstat` is the identity and link check, so all three hit one inode. No `/proc` is `NotSupported`, ❌ never a
  `chmod(path)` fallback. `std::fs::set_permissions` follows links: ❌ never on a path that may be one.
- **The item written is the item read**: a target carries `identity` (a `FileId`), and a write whose identity differs
  from the item's refuses as `NotTheScannedItem`.
- **One set of guards before any step**: `AttributeState::refusal_before_writing(target, model)` on the item just read
  refuses, untouched, a link, another node, and a class the model doesn't cover (`NotSupported`). Every backend calls
  it: the local disk's `local_attributes.rs::write_through` against what its OS writes, the others against their model.
  The mode-only backends (SFTP, NFS) call it through `AttributeState::mode_to_land`, which also answers the masked mode
  to send, or `None` when the item already wears it.
- **A remote write's typed refusal still feeds the connection lifecycle**: `AttributeWriteError::volume_error` is the
  server's own answer inside it (`None` for a link or a swapped item, which the backend decided), what `noting` reads.
  `HttpBackend::noting_attribute_write` (NFS) wraps a typed write in `noting` with it; SFTP reads it in its own.
- **Flags are a read-modify-write of the four `UserFlags` bits** (`platform/macos.rs::set_user_flags`). `st_flags` also
  holds `UF_COMPRESSED` (clearing it leaves a decmpfs file reading as empty), `UF_TRACKED`, `UF_DATAVAULT`, and the
  `SF_*` bits. Pinned in `cmdr-local`'s `local_flags_test.rs` on a `ditto --noclone --hfsCompression` file (without
  `--noclone`, ditto clones on APFS and compresses nothing; verified on macOS 27.2, 2026-12-17).
- **The Windows word keeps what it doesn't name** (`platform/windows_attributes.rs::attributes_with_dos`): the four
  replaced, `TEMPORARY` / `OFFLINE` / `NOT_CONTENT_INDEXED` kept, `NORMAL` for an empty word, and the OneDrive pin bits
  (`PINNED`, `UNPINNED`) sent back as the item wears them, since `SetFileAttributesW` may honor them and a word without
  the pin could let OneDrive dehydrate the file. ❗ Unverified on a real OneDrive (CI has none): hand check in
  `docs/notes/windows-port/attributes-onedrive-pin-check.md`.
- **`system_locked` (`schg`, `sappnd`) and `has_acl` are read-only facts.** Only root clears the first; ACLs are noted,
  never edited. `EPERM` alone is ambiguous (not the owner, or a lock), so a caller classifies a refusal from the item's
  READ state, ❌ never the errno alone.
- **`owner` (`OwnerIds`) is a read-only fact too**: the user and group ids where the backend names them (POSIX disks,
  SFTP, NFS), for telling that a replaced file changed hands. ❌ Never a name, and never written.
- **A leading dot is not `UF_HIDDEN`**: clearing Hidden on `.foo` leaves it hidden by name. The state reports the flag.
- **What the journal keeps is `AttributeValues`** (mode, flags, DOS: the part a write lands, never kind, ACL, system
  lock, or identity), paired as `AttributesChange { before, after }`, `after` being the write's re-read. The undo
  compares a live `read_attributes(…).values()` to `after` and writes `live.with_values(before)`, so its target carries
  the item's identity: `crates/cmdr-operation-log/DETAILS.md` § "An attributes change restores the exact prior state".
- **`leads_to_another_drive(path)`** says a folder is where the volume crosses onto another drive or server it reaches
  through it (SMB's DFS link). A walk that must stay on one drive counts it and never enters; the local disk's mount
  points stay the mount table's. `InMemoryVolume::with_another_drive_at` stands one in.
- **A remote write whose reply never comes is reported untouched** (`resulted: None`), though the server may have
  applied it. A lost reply is a transport fault, which fails the engine's whole operation, so the person sees it. The
  item's row stays in doubt, and the undo looks at the item (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write
  is recorded before it happens").
- **`write_attributes` doesn't tell the listings; its caller does** (`notify_mutation` with `Modified`), whether the
  write landed or refused midway with `resulted: Some`. One rule for every backend, so no caller has to know which ones
  notify (SMB's arm writes through `set_basic_info_quietly` for that reason).
- **Who answers**: `LocalPosixVolume` and `LocalWindowsVolume` (`cmdr_fs::metadata::{read,write}_local_attributes` on
  the blocking pool), `SftpVolume` (the mode: `crates/cmdr-sftp/DETAILS.md` § "Changing attributes"), `NfsVolume` (the
  mode, guarded: `crates/cmdr-nfs/DETAILS.md` § "Changing attributes"), `SmbVolume` (the four DOS attributes:
  `crates/cmdr-smb/DETAILS.md` § "Changing attributes"), and `InMemoryVolume` (the reference: every class, with knobs
  below). `conformance::attributes` holds them: an exact round trip, untouched bits kept per item, a link refused with
  its target untouched, a missing path `NotFound`, and another node's target refused.

## A guarding answer has no default

A `Volume` method that a delete, a replace, or an overwrite rests on is REQUIRED. A default "no" reads like an answer,
and a backend that never thought about the question then lets the engine go on. The questions:

- How a folder goes: `delete_directory`.
- Whether a listing may be short: `listings_end_early`, `unlisted_files`, `unknown_length_files`.
- What's a link and where it leads: `tells_links_apart`, `undecided_folder`, `links_land_last`, `resolved_path`,
  `reached_node`.
- Which file it is: `node_identity`.
- Whether a write will last: `flush_writes`.
- Whether a folder was there before: `create_directory_errors_on_existing_dir`.
- What kind of drive this is: `backend_kind`, `supports_local_fs_access`.

The rules:

- **A real drive answers from its own code or protocol**, with the reason beside it. ❌ Never copy a neighbor's "no".
- **"Can't say" is a value of its own** (`RealPath::CantSay`, `Flushed::ItsWord`), ❌ never folded into "nothing there":
  the caller owes it the careful case.
- **A test double lists the ones it doesn't care about** in `plain_volume_answers!` (`testing/plain_answers.rs`), or
  forwards them when it wraps a volume, so a new guarding method stops it from building until somebody has read it.

## `InMemoryVolume` honors the contracts data safety leans on

The double is the oracle: these `Volume` contracts have to hold in it, not just on the happy path.

- **`delete` refuses a NON-EMPTY directory** (`ENOTEMPTY`). The same-volume rename-merge preserves a skipped child's
  source purely by letting its parent's cleanup delete FAIL. A permissive `delete` disarms that whole test class.
- **`rename` of a directory carries its whole subtree.** A same-volume move IS directory renames, so a `rename` that
  moved only the dir node made those tests pass over the exact data-loss shape they existed to catch.
- **`rename(force = false)` refuses an existing destination**, and **`create_file` refuses an existing path**. Both are
  no-clobber promises the real backends make, so a double that overwrote would let a clobbering caller look correct.
- **`presence` (so `exists`) answers "there" for the volume ROOT**, which has no stored entry. The deleted-folder poll
  (`apps/desktop/src/lib/file-explorer/pane/listing/deleted-dir-poll.ts`) asks it every 2 s, and a "no" walked the
  demo's pane off `/` and home after two misses. `get_metadata` and `is_directory` of the root still answer `NotFound`.

A `CreateOrReplace` write onto a taken name is refused too, which is stricter than the backends: a caller that should
have staged shows. `with_writes_in_place` makes it replace, as most backends do, for a harness that judges the bytes.

❌ Never relax a contract to make a test green.

❗ A change to the double or its fixture doors reaches every crate that tests against it, not only the ones you touched:
a fixture door that started refusing `..` and empty paths broke a `cmdr-index` cell that only CI caught. Run nextest
over the workspace but the app (`cargo nextest run --workspace --exclude cmdr --features cmdr-fs/testing`) and the WHOLE
app suite (`cargo nextest run -p cmdr --features virtual-mtp`): a filtered app run once missed a `roots_tests.rs` panic.

### The shared assertions in `volume::conformance`

The contracts above that are CROSS-BACKEND live as shared assertions rather than as per-backend tests, so a backend
can't quietly opt out of one. Each takes an already-seeded fixture, because seeding is the one part that can't be shared
(a local volume needs a temp dir, MTP a backing dir plus a rescan, SMB a share); what the assertion checks is identical
everywhere, which is the point.

Each takes its fixture as an `&AppPath`, so a caller names its files the way a pane does: through the volume's root and
the app path's own arithmetic, ❌ never relative text or a `..` (a typed path refuses one before it exists).

- `assert_delete_leaves_a_non_empty_dir_intact` — the refusal that data-safety logic leans on rather than re-checking.
  This is the one MTP broke for years: it claimed the contract by implementing the trait, and nothing looked.
- `assert_delete_of_a_link_to_a_folder_removes_the_link_alone` — `entry_kind` reports a link AS a link, and `delete`
  removes the link and never its target: the volume delete walker treats a link as a leaf on that promise (#505). ADB
  broke it (its `probe` follows a link, so a link to a folder met `rmdir`). Run by local, ADB, and SFTP; backends with
  no links (SMB, WebDAV, S3, MTP) have nothing to run it against.
- `assert_a_link_to_a_folder_moves_as_the_link` — the parent's listing reports a link AS a link, and `rename` moves the
  link, target untouched: a same-volume move renames a selected link as one item on that promise (#570). Run by local,
  ADB, and SFTP.
- `assert_rename_refuses_an_existing_destination` — `force` is the only thing between a move and the file it would
  replace, and each backend earns the refusal differently (`renamex_np(RENAME_EXCL)`, an SMB `stat` plus the server's
  `ReplaceIfExists == false`, an MTP `exists` probe, a map lookup). No shared mechanism to trust, only a shared promise.
  MTP's is the one that can't be atomic, and that's a property of the protocol rather than of the code:
  `crates/cmdr-mtp/DETAILS.md` § "The no-clobber rename is check-then-act".
- `assert_forced_rename_keeps_a_non_empty_dir` — `force` is the user replacing ONE entry, never a tree, and the verbs a
  backend reaches for don't refuse by themselves: WebDAV's `MOVE` with `Overwrite: T` deletes the destination tree
  first, and `mv -f` onto a folder moves the source INTO it. Run by local, in-memory, WebDAV, and ADB. SMB and SFTP
  refuse by construction (their forced paths clear only an EMPTY folder) but don't run it yet; MTP fails it (a forced
  rename onto a taken name leaves two same-named siblings, which the protocol allows).
- `assert_create_file_refuses_to_clobber` — the New File command renders the refusal as "that name is taken", so a
  clobbering backend silently empties a file and reports success.
- `assert_delete_files_removes_exactly_what_it_names` — a move's source sweep hands a whole folder level to
  `delete_files`, and a backend may delete by key with no folder check (S3's `DeleteObjects`), so a wrong answer per
  path, or a neighbour taken along, would misreport or over-delete a move's sources. Run by S3, local, and the in-memory
  double; the other backends take the trait's default (`delete` per path).
- `assert_unknown_write_is_refused_before_io` — a backend without unknown-length support returns `NotSupported` before
  polling the source or touching an existing destination, and never calls that write single-shot. This is the safety
  boundary that lets callers ask the capability question without racing it against destructive I/O.
- `assert_create_directory_all_reports_an_existing_dir_honestly` — `Created` promises the leaf was empty, and the
  transfer driver spends it by skipping the per-file destination conflict probe inside. Only the dangerous direction is
  pinned; answering `AlreadyExisted` for a leaf you did create is merely slower, which is what the trait means by "when
  in doubt, answer `AlreadyExisted`". MTP is the backend this matters most for: it answers
  `create_directory_errors_on_existing_dir() == false`, so the default walk learns "already there" from its probe rather
  than from a collision error.
- `assert_create_directory_all_refuses_a_file_in_the_way` — a FILE at the path, or at an ancestor of it, is refused with
  `VolumeError::NotADirectory` carrying the file's path, and stays untouched. A taken name reads the same whatever holds
  it on most protocols, so a walk that never asks answers `AlreadyExisted` for the file itself (and the transfer goes on
  to write into it) and the `NotFound` of the level below it for anything deeper, naming a folder the user asked Cmdr to
  create as the thing that's missing. Before this cell, every mutable backend did one or both. Run by local, SMB, MTP,
  SFTP, WebDAV (Apache and Nextcloud), ADB, and the in-memory double.
- `assert_create_directory_all_goes_through_a_link_to_a_folder` — the other side of that refusal: a link that LEADS to a
  folder is a folder to a `mkdir -p`, so the link's own path answers `AlreadyExisted` and a path below it is created
  inside the target. Run by the backends that have links (local, SFTP, ADB). Why this differs from the merge engines'
  "not a directory in its own right": `src/volume/mkdir_all.rs` § "A link to a folder is a folder".
- `assert_conflict_scan_reads_a_missing_destination_as_empty` — a destination that isn't there yet holds nothing, so
  `scan_for_conflicts` answers an empty list rather than the `NotFound` its listing hit. `scan_volume_copy` propagates
  what comes back, so the wrong answer isn't an odd conflict entry: it's the whole copy preview refusing to open, on the
  ordinary act of pasting into a folder the transfer would have created moments later. Three backends kept it by
  accident (a per-item `exists()` that finds nothing, `scan_walk::scan_conflicts`' match arm, a double that lists a
  missing directory as empty) and two forwarded their listing error, because every other conflict-scan test seeds the
  destination first.
- `assert_writability_matches_the_mutations_offered` and `assert_export_matches_the_bytes_offered` — the two capability
  DECLARATIONS that reach the user as UI state. Nothing but a test stops either drifting from the methods it speaks for.
- `assert_not_found_carries_the_path` — the payload the frontend renders as the missing file's name.
- `assert_apply_metadata_dates_a_folder` — a folder `Volume::apply_metadata` dated after a file landed in it lists that
  date. Run by local, SMB, SFTP, and the in-memory double; every other backend keeps the `NotApplicable` default.
- `assert_write_from_stream_keeps_metadata`, `assert_apply_metadata_keeps`, and
  `assert_read_stream_reports_the_listed_metadata` — the classes a listing can show (creation date, mode), each backend
  held to its own `metadata_caps()` (`src/volume/conformance/metadata.rs`): run by local, SMB, SFTP, and the in-memory
  double (also configured to a backend's caps). The flags and xattrs have no listing field, so a backend that stores
  them pins them itself.
- `assert_write_from_stream_keeps_the_source_date` and `assert_read_stream_reports_the_listed_date` — the two halves of
  "a copy keeps the source's date" (`src/volume/conformance/modification_date.rs`). Every copy suite checksums bytes,
  and a destination stamping its own date passes all of them. Run by local, S3, ADB, MTP (on the virtual device), SMB,
  SFTP, and the in-memory double green, WebDAV's both on Nextcloud (Apache stores no date, so it runs the read half),
  and the read half by archive. The contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the
  source's metadata".
- `assert_landed_time_agrees_with_get_metadata` — the landed modified time the operation log records for a copied file
  is the one `get_metadata` (the undo's recheck) answers: the write's own report (`StreamWritten::landed_at`,
  `LandedModified`) when it gives one, else the file's row in its folder's listing. S3's listing shows the upload time,
  so its write reports (#651). Run wherever the date cells run, Nextcloud included; the in-memory double runs it plain,
  S3-shaped (`with_listing_upload_time` plus `with_landed_times_reported`), and broken, to show it catches a listing
  that disagrees with nothing reported. The contract: `crates/cmdr-operation-log/DETAILS.md` § "What a volume leaf's
  snapshot carries".
- `assert_listing_dates_are_claimed` — no listed entry, nor its `get_metadata`, carries a creation or added date that
  `Volume::supported_dates` doesn't claim (§ "Which dates each volume lists"). Run by EVERY backend, read-only ones
  included (git, restic, archive); the in-memory double runs it honest, narrowed (`with_supported_dates`), and lying
  (`with_dates_claimed_as`), to show it catches a claim that drifted from the mapping.
- `assert_attributes_round_trip`, `assert_a_change_keeps_each_items_other_bits`,
  `assert_attributes_never_follow_a_link`, `assert_attributes_of_a_missing_path_are_not_found`, and
  `assert_a_write_refuses_a_different_item` (`src/volume/conformance/attributes.rs`): "Change attributes" lands exact
  targets, keeps each item's untouched bits, never reaches through a link, and never lands one node's target on another
  (§ "Changing attributes"). Run by local (macOS, Linux, Windows), the Docker-gated SFTP, NFS, and SMB backends, and the
  in-memory double; each bit flipped is chosen from the model the path offers.

`InMemoryVolume`, `LocalPosixVolume`, `AdbVolume`, `MtpVolume`, and the Docker-gated `SmbVolume`, `SftpVolume`, and
`WebdavVolume` run every one (InMemory's writability cell sits in `capabilities_test.rs`, next to the predicate it
speaks for). `MtpVolume`'s `delete` cell lives in `cmdr-mtp`'s `volume/delete_test.rs` for the scaffolding that contract
needs. `ArchiveVolume` is read-only: it runs the three that don't mutate and pins the rest of the ground with
`every_mutation_is_unsupported`, and it is deliberately outside the conflict-scan one, since nothing copies INTO an
archive through the volume. A backend that adds a mutation adds the matching call.

### Which dates each volume lists

`Volume::supported_dates(path)` answers which dates beyond Modified a listing of `path` fills; the listing engine sorts
by Created or Added only where the claim holds and falls back to Modified elsewhere. A claim may be wider than one
entry's data, never narrower. It's a trait predicate and NOT a `VolumeCapabilities` field: the engine is its only reader
(the frontend learns the effective sort from the listing), and an unread published field drifts. Async and per path
because the local answer is a `statfs` of the listed folder (the root volume lists folders on other filesystems), run on
`spawn_blocking` beside the listing, ❌ never on an async worker or under the listing cache's lock (a stalled smbfs
mount would hold it); every other backend ignores the path. Each answer was read off the backend's mapping code
(2026-10-23):

- **Local** (`LocalPosixVolume`, `cmdr-local/src/reading.rs` `supported_dates_of`): by construction from what the
  listers fill. Added iff the folder is bulk-eligible (APFS, HFS+: `bulk_eligible`, whose `read_dir` fallback and
  `get_single_entry` fill it too); Created iff the folder's own `stat` carries a birth time (macOS always,
  `st_birthtime`; Linux when `statx` returns `STATX_BTIME`). So an APFS folder claims both, an smbfs mount or an exFAT
  stick Created only. `FilesystemKind` is a test oracle here, ❌ not the decider. An entry's own `stat` can carry a date
  its folder doesn't claim (Linux: an ext4 mount point inside an NFS folder has a birth time), so the Linux listing
  passes every entry through `withhold_unclaimed_dates` against the folder's claim. A lone `get_single_entry` on Linux
  does the same against its PARENT's claim, so a re-stat still equals its listing entry; it stats the parent only when
  the entry has a birth time to lose, which puts it on a local filesystem whose parent `stat` is a cache hit (a mount
  point under a network folder is the one remote case). macOS needs neither: `st_birthtime` is always there, and the
  added date is only fetched where the folder is bulk-eligible.
- **SMB** (`cmdr-smb/src/volume/mapping.rs`): Created, from the server's `FILE_BASIC_INFORMATION` creation time on every
  row and `stat`.
- **MTP** (`cmdr-mtp/src/connection/directory_ops.rs` `entry_for_object`): Created, `ObjectInfo`'s capture date when the
  device reports one.
- **S3** (`cmdr-s3/src/volume/query.rs`): Created. A bucket row carries its creation date and an object's HEAD the birth
  time a copy stored in its metadata; a plain object listing carries none.
- **WebDAV** (`cmdr-webdav/src/volume/mapping.rs`, `propfind.rs`): Created, the PROPFIND `creationdate` when the server
  answers one (Nextcloud's 1970 "unknown" reads as none). Server-dependent, so rows may still be `None` under the claim.
- **SFTP** (v3 attributes), **NFS** (`fattr3`, `cmdr-nfs/src/volume/mapping.rs`), **ADB** (`STAT`/`LIST`), **archive**
  (zip, tar, and 7z members), and **restic** (snapshot nodes): Modified only, the default.
- **Git portal** (`cmdr-git`): Modified only, the default, and ❌ no row copies its mtime into either date. A copy would
  turn a Created or Added sort there into a Modified sort with no fallback hint. Nothing in a git object is "added to a
  folder", and a snapshot file has no birth date short of walking history for its first commit. A commit's author time
  is a real second date, left out because one category claiming Created would sort every other category's rows by a date
  they lack.
- **`InMemoryVolume`**: every date by default (the reference); `with_supported_dates` plays a volume without one and
  drops it from listings and stats, `with_dates_claimed_as` makes the claim lie.
- **The Servers list** (the app's `SmbServerVolume` at `smb://`): Modified only, and Modified is a LAST USE
  (`SupportedDates::modified_is_last_use`): a row without one was never used. The engine ranks such a row after every
  dated one in both orders and doesn't hold the rows in name order under "Folders always by name"
  (`crates/cmdr-listing/DETAILS.md` § "Requested and effective sort"). A share list carries no dates.

### Stream lengths and write progress

`StreamLength::{Known, Unknown}` is shared by `VolumeReadStream::total_size`, `Volume::write_is_single_shot`, and
`Volume::write_from_stream`. Real-file streams remain `Known`; generated streams and a decode whose length shows only at
its end (a single `.gz`) use `Unknown`, because zero means an empty stream, not an absent length. Keeping the
distinction at the writer boundary lets a backend decide before I/O whether its protocol can frame the body.
`supports_unknown_length_writes()` defaults to `false`, and every backend keeps that answer until its writer can consume
to EOF without a declared total. An unsupported `Unknown` is refused before opening or truncating the destination and
before polling the source. Unknown writes are never single-shot. Who answers `true`: local (POSIX and Windows), SMB,
SFTP, ADB, S3 (multipart of open length), NFS (offset `WRITE`s into a file `CREATE` already made), and
`InMemoryVolume::with_unknown_length_writes`. MTP (the object info carries the size) doesn't, so the copy engine
measures such a source first for it (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source of unknown
length"). WebDAV answers `true` until its uploads have shown that the server needs the length, then `false` until the
next connect (`crates/cmdr-webdav/DETAILS.md` § "An upload of unknown length"). A destination that finds that out from a
write it had taken answers `VolumeError::LengthRequired`, with nothing left behind; ❌ it's no transport fault (sending
the same stream again gets the same answer) and ❌ never the answer to a write of known length.

A stream of unknown length that reads stored bytes of known size answers `VolumeReadStream::stored_progress` (a `.gz`:
how far the decode is through the compressed file), which a copy bases its bar and ETA on, ❌ never a guessed decoded
length; a wrapper forwards it. `Volume::unknown_length_files` names such files for the copy's scan, which counts each as
nothing in `CopyScanResult::total_bytes` and must not hand a conflict or "overwrite smaller" that `0`.

`Volume::unlisted_files` counts what a volume holds and no listing of it shows: an archive's files with an unsafe name
or no place in the tree (`crates/cmdr-archive/src/read/DETAILS.md` § "Zip Slip guarantee"). It does no I/O, so a
listing, a scan, or a read comes first; a wrapper forwards it.

`VolumeReadStream::modified_at` carries the source file's own date beside its bytes, from whatever the opening already
read (a local `stat`, an S3 GET's headers), so a destination that stores dates as data (S3's `x-amz-meta-mtime`) keeps
it without a second request. A required method, so no backend skips it by omission; `None` means "store no date", ❌
never a made-up one; a wrapper stream (`CheckpointStream`) forwards its inner stream's answer.

`Volume::write_is_single_shot` says that a write goes out in ONE request after its source drained, ❌ not that a failed
one leaves nothing. The engine stages it all the same and asks `Volume::write_and_land` for it, which may give the file
its final name along with its bytes; what it answers is `LandedWrite` (`src/volume/landed_write.rs`), and the engine
side is `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Small uploads". The default writes the temp and
leaves the landing to the caller. ❗ A wrapper that intercepts `write_from_stream` over a volume with a `write_and_land`
of its own has to intercept that too.

`Volume::publishes_writes_whole` is the promise that spares a write its staging: the protocol publishes every write
whole (an object store's PUT). Only the transfer engine's staging decision reads it; the contract and what it does NOT
promise are on the trait method, the engine side in `crates/cmdr-operations/src/transfer/volume/DETAILS.md` §
"Whole-publish destinations".

Write callbacks receive one `StreamWriteProgress` value (`src/volume/write_progress.rs`, beside `StreamLength`). The
structured payload keeps cumulative progress and its denominator named rather than relying on two confusable positional
`u64`s. For a known write, every update carries the original `Known` length. Its third field, `continues_from`, is the
proven contiguous prefix a failed write can be carried on from (`Volume::continues_writes`), kept apart from
`bytes_written` because a pipelined destination's live count runs ahead of what it has proven (SMB's checkpoints:
`crates/cmdr-smb/DETAILS.md` § "Carrying an upload on"). Build it with `new` (proves nothing, `0`) or `in_order` (the
count is the prefix); a backend that proves its prefix separately adds `continuing_from`. A fourth field, `flushing`
(set with `as_flushing`), marks a report sent just before the destination waits on its own commit (SMB's checkpoint
FLUSH), so the engine names the destination as what a stall waits on until the next plain report.

`supports_atomic_replace_rename()` is a separate publication capability. It means `rename(from, to, force = true)`
replaces `to` in one atomic filesystem operation, not that rename merely accepts a force flag. Local POSIX opts in. SMB
deliberately does not: its force implementation clears the destination before the server rename. Generated-file
publishers therefore use one rename locally and the tracked displaced-destination aside/restore flow everywhere else.
The conservative default prevents a new backend from turning delete-then-rename into an accidental data-loss window.

## The faults `InMemoryVolume` can be told to have

Everything above is what the double gets RIGHT unconditionally. On top of that it can be told to misbehave in specific,
named ways, so a caller's defense against a hostile backend is testable rather than assumed. Each is test-only, and each
models something a real backend genuinely does:

- **`with_held_folders_only()`** is the one knob that makes the double STRICTER, not hostile: a listing of a folder it
  doesn't hold answers `NotFound` (a file, `NotADirectory`), as a disk does, where the default lists it empty. The
  browser demo turns it on (`crates/cmdr-demo/src/tree.rs`); tests leave it off because most build files without their
  parent folders.
- **`with_delete_failing()`** — `delete` returns an `IoError` instead of removing the entry. A backend that can't remove
  a path (a permission, a lock, a dead session).
- **`set_stat_failing(path)`** — `is_directory` and `get_metadata` (so `entry_kind` too) FAIL for that path rather than
  reporting it missing. The distinction is the whole point: `NotFound` is an ANSWER, and code that turns an unanswered
  stat into a confident "not a directory" routes a folder into a file-shaped, destructive branch.
- **`set_reported_type(path, is_directory)`** — the stat and the listing report a type the entry doesn't have, while its
  real contents stay put. A stale or racy directory entry, and the exact lie the original cross-volume copy bug rode in
  on.
- **`set_reported_size(path, bytes)`** — the listed size disagrees with the real streamed byte count. A remote source
  whose directory entry is stale; a transfer planning against the real stream still lands correct bytes.
- **`set_reported_name(path, name)`** — the listing reports a name the entry doesn't have, such as `../x` or `/x`. A
  hostile server, device, or archive; the transfer engines must refuse it through `ChildName`, not join it.
- **`set_modified_at(path, secs)`** — ages a file into the past or clears its mtime, for the conditional policies
  (`OverwriteOlder`).
- **`with_sibling_duplicates_allowed()`** — `create_directory_errors_on_existing_dir()` reports `false`, modeling MTP,
  which can't signal a same-name collision at all.
- **`with_read_range_failing(err)`**: positioned reads fail with `err`: `NotSupported` models a remote backend without
  the primitive, any other error a transient fault mid-read.
- **`with_read_chunk_delay(d)`** — each read chunk takes `d` to arrive. Not a fault so much as the passage of time: an
  in-memory read otherwise completes without ever yielding, so a whole file lands inside one poll and a test that has to
  CATCH a transfer mid-file (a cancel that must leave no partial, a pause that must park mid-stream) is racing something
  that never gives it a turn.

- **`with_attribute_model_under(path, answer)`** and **`set_attribute_write_lie(path, lie)`**: a subtree offering less
  ("Change attributes" model, an exFAT stick or a POSIX-only mount; a write there refuses what it doesn't cover), and an
  attribute write that's refused (`Refuse`), refused midway with the mode already landed (`RefuseAfterTheMode`, so
  `resulted: Some`), or lands with bits dropped (`DropsModeBits`, setgid). The engine's skip and journal paths stand on
  them. Every path otherwise answers `REFERENCE_ATTRIBUTE_MODEL` (every class); the mode is the listing's `permissions`,
  so `0` reads as mode `000`.

A fault the caller wants to arm on a call COUNT rather than on a path belongs one layer up, in the app's `FaultyVolume`
wrapper (`crates/cmdr-operations/src/transfer/volume/faulty_volume_test_support.rs`): it wraps any volume and fails the
Nth call to a named operation. ❌ Don't grow this list with fault shapes that aren't about what a real backend does.

## The server answers `InMemoryVolume` can be told to give

Not faults: capability answers that pick the transfer engine's routes, so a plain double (no wrapper) reaches each one
(`src/volume/in_memory/server.rs`; the engine cells are
`crates/cmdr-operations/src/transfer/volume/double_routes_tests.rs`). Each stands in for a named backend, and all are
off by default:

- **`with_atomic_replace_rename()`**: `supports_atomic_replace_rename` answers `true` (local disk, NFS, SMB's
  `ReplaceIfExists`), so a file→file Overwrite lands in one forced rename. Honest: the store's forced rename already
  replaces in one map update.
- **`with_copy_within()`**: `supports_copy_within` answers `true` and `copy_within` copies a file inside this very
  instance (SMB, SFTP, WebDAV, ADB), creating or replacing `to` whole once progress lets it go on, so a cancel leaves no
  partial. It passes `conformance::assert_copy_within_matches_what_is_offered`; `server_copies()` counts its copies.
- **`with_single_shot_writes()`**: `write_is_single_shot` answers `true` for a known length (a small upload to a share).
  Honest: the double stores a write only at its stream's end, and a source that failed before that leaves nothing at the
  name even with `with_continuable_writes`.
- **`with_remote_window(n)`**: `operations_are_local` answers `false` and `max_concurrent_ops` answers `n`: one is MTP's
  serial transport, more is SMB's `network.smbConcurrency`.
- **`with_concurrent_deletes(n)`**: `max_concurrent_deletes` answers `n`, as SFTP does with the person's setting.
- **`with_object_store_renames()`**: renames as S3 does (`cmdr-s3`'s `mutation.rs::rename_impl`): a file in one call, a
  server copy and then a delete of the source, so a refused delete (`with_delete_failing`) fails the rename with both
  names holding the bytes; a folder is `NotSupported`, and its `rename_work` answers `CopyThenDelete`, the bucket's top
  `OneCall`. Unlike `with_renames_by_copy` (every entry copies, `rename` refuses), the zip edit's swap and a file move
  take the rename S3 really answers.
- **`with_frozen_clock(secs)`**: every date the store stamps on its own (a write, a new folder, a parent touched by a
  child landing or leaving) is `secs`, never the wall clock, so a replayed run stamps the same dates however long it
  took (`cmdr-operations`' generated sequences, which freeze it past every seeded date).

## `InMemoryVolume` as one device (the browser demo)

The demo runs the real engines over one `InMemoryVolume`, which by default is a store of bytes that answers at memory
speed and never waits. Four opt-in knobs make it model a device (`src/volume/in_memory/device.rs`); every one is off
unless set, so a test that only cares about bytes sees the store it always did:

- **Content** (`InMemoryContent`, `with_content`): a file holds real bytes or a synthetic descriptor, "`len` bytes
  generated from `seed`". Generated bytes are a pure function of `(seed, offset)` (splitmix64 in counter mode), so a
  positioned read anywhere answers what a stream would there, and 1,200 demo photos cost a few bytes each. A write keeps
  a descriptor when every byte it was handed is one's: word 0 is `mix(seed)` and `mix` is a bijection, so the writer
  recovers the seed from the bytes and checks every later chunk against it (`ContentSink`). No side channel crosses from
  the reader to the writer, and ❗ one changed byte stores real bytes from the start, so an edited file never comes back
  generated. A file built from a listing alone (no content) still reads as empty.
- **Bandwidth** (`with_bandwidth`): ONE budget the whole volume shares: each chunk books the next slot on the device's
  timeline, so three concurrent readers each get a third of the rate, as on one disk (a per-stream rate would show three
  times the device's speed, since the copy runs `max_concurrent_ops()` streams). Decision/Why not
  `max_concurrent_ops = 1`: simpler, and the browser `JoinSet` would go, but it models the device by changing which copy
  driver runs, while a shared budget keeps the demo on the concurrent driver a desktop volume copy of three or more
  files takes. A reader back within `DEVICE_BURST` (50 ms) continues the timeline, so timer lateness and the copy's
  per-chunk work don't accrue; an idle device banks at most that window. Five milliseconds of slack was too tight for a
  page, whose gaps ran near 10 ms per 64 KiB chunk and cost the demo nearly half its 5 MiB/s (about 2.9 MB/s measured).
  A chunk whose slot already ended goes at once, with no timer: in a page even a past deadline costs a macrotask (4 ms
  or more), which held one stream on the 40 MB/s device near 5 MB/s.
- **Yielding** (`with_yielding`): every call and streamed chunk hands the thread back once a slice has passed since the
  last time (`rt::task::yield_now`, a macrotask in the browser), like a device waiting on I/O. That's what keeps the
  page painting and Cancel clickable during a 1,200-file delete.
- **A caller that polls once** (`rt::in_one_poll`, the browser viewer's bridge) skips both waits: it has no second poll
  to come back on, so a paced device would answer it `NotSupported`. Outside that scope the device paces as before.
  Pinned by `device_tests.rs`'s one-poll cell and `smoke-viewer.mjs`.
- **Pane patches** (`with_pane_patches(volume_id, listings)`, `src/volume/in_memory/panes.rs`): every create, delete,
  rename, and streamed write then patches the listings through the shared patcher (`patching.rs`), as SFTP and S3 do,
  and `notify_mutation` (the engine's own reports) goes there too. The demo hands it its listing engine
  (`crates/cmdr-demo/src/backend_listings.rs`). Without it nothing is patched, as before.
- **Capacity** (`with_capacity`): free space is the total minus what the files hold, read live, and a write that
  wouldn't fit is refused `StorageFull` before it reads a byte.

❗ Positioned reads (`read_range`, so the viewer's random access) are never paced: the viewer bridges sync-over-async on
an in-memory volume by polling once. These knobs model a device; ❌ they never relax a `Volume` contract.

## `process_memory`: the allocators, their accountants, and the one reader that spans them

### Which global allocator

**Decision**: macOS runs on the system allocator, Linux on mimalloc, and the `mimalloc` feature (the app's forwards to
this crate's) puts macOS on mimalloc too. `build.rs` folds that rule into one cfg, `cmdr_mimalloc`, and
`process_memory/allocator.rs` turns it into the `GLOBAL_ALLOCATOR` constant plus the `GlobalAlloc` type and
`GLOBAL_ALLOC` value the app's `main.rs` installs. Every allocator-specific line asks `cmdr_mimalloc` (or, outside this
crate, the constant); ❌ never `feature = "mimalloc"`, which is false on Linux where mimalloc is the default.

**Why macOS left mimalloc**: on David's dev Mac, 15 min after a search-and-listing burst, the system allocator settles
at a median 241 MiB against mimalloc's 403, and under the 300 MiB target in five of seven runs against two of eight
(`../../docs/notes/performance/allocator-slack-release-2026-09-27.md`). mimalloc's post-burst slack is fragmentation,
not retention: sparse pages pinned by a few long-lived blocks, which no allocator call returns. It used to cost search
speed to leave it, but the search loop no longer allocates per row, so that penalty is gone
(`../../docs/notes/performance/search-loop-allocations-2026-09-27.md`). What macOS pays: burst peaks ~500 MiB higher
(median 1,976 against 1,458 MiB), a transient that sometimes lasts past a minute after a burst, and an occasional bad
settle (382 MiB, mostly swapped malloc-zone memory). Idle footprint drops ~95 MiB
(`../../docs/notes/performance/allocator-comparison-2026-09-23.md`).

**macOS runs with libmalloc's large-block cache off** (`MallocLargeCache=0`, from `LSEnvironment` in the app's
`Info.plist`): the burst peak drops ~400 MiB, a restic index load holds half the footprint, and search and listing
throughput hold (`../../docs/notes/performance/malloc-large-cache-2026-11-03.md`). It's undocumented, so it has a
re-check per macOS release (`../../docs/maintenance.md` § "Per macOS release"), and a binary launched directly doesn't
get it.

**Why Linux keeps mimalloc**: glibc malloc is unmeasured under Cmdr's load, and its per-thread arenas behave very
differently from macOS malloc under thread churn, so the macOS numbers say nothing about it. Measure it before flipping
Linux; a feature to force the system allocator there is a one-line addition to `build.rs`.

**What Cmdr sets on mimalloc**: one option, `allow_thp` = 1, from `configure_global_allocator`, which `main` calls
first. mimalloc 3.7 defaults it to 2, which gives freed memory back only in whole 2 MiB huge pages. That kept ~85 MiB
more resident after a burst on Linux for at most 3–4% on big listings, inside the noise. 1 is what 3.3 defaulted to, and
with it 3.7.3 settles ~45 MiB below 3.3.2 (`../../docs/notes/performance/mimalloc-3-7-linux-2027-01-01.md`). ❌ Not 0:
that turns huge pages off through `PR_SET_THP_DISABLE`, which every program Cmdr starts would inherit.
`mi_option_set_default` leaves a `MIMALLOC_ALLOW_THP` from the environment alone.

**Why mimalloc's VM tag stays at its default (100, `IOAccelerator`)**: `os_tag` is a Mach tag, so it does nothing on
Linux, where mimalloc already names its mappings `mimalloc` through `PR_SET_VMA_ANON_NAME`. On macOS it only reaches a
`--features mimalloc` build, which doesn't ship, and `process_memory/vm_regions.rs` reads that build's heap off tag 100
(`MIMALLOC_ARENA_TAG`), so a new tag means moving that reader with it. How each build's heap reads from outside:
`../../docs/tooling/memory-debugging.md` § "First: which allocator holds the Rust heap".

**Why the choice lives here and not in the app**: every memory reader has to know which heap it's reading, and the
readers live here. With the choice beside them, the app's `main.rs` needs no cfg at all, and a reading can't disagree
with the allocator that's installed. The one exception: only a binary that installs `GLOBAL_ALLOC` runs on it, and test
binaries install their own counting allocator over `System`, so the mimalloc readers' tests allocate through `mi_malloc`
directly and run only in a `--features mimalloc` test build.

**What keeps the unused path alive**: the `clippy-mimalloc` check lane (pre-release, macOS: before every release tag and
nightly in CI) clippies the workspace with `cmdr/mimalloc` in its own target dir, and `rustdoc`'s `--all-features`
documents it. `THIRD-PARTY-NOTICES.md` credits mimalloc because Linux builds ship it, and that one file covers every
platform, so flipping macOS back needs no new credit.

### The readers

**`current_footprint` is the one reading every OS answers** (`process_memory/platform/`): macOS's `phys_footprint` from
`task_info`, Linux's `RssAnon` + `VmSwap` from `/proc/self/status` (anonymous memory in RAM and in swap; file-backed
pages stay out, as `phys_footprint` leaves them out), and Windows' `PrivateUsage` from `K32GetProcessMemoryInfo`
(committed private memory, Task Manager's "Commit size": it leaves out file-backed and shared pages, and unlike the
working set it doesn't drop when Windows trims the process). The index's memory watchdog keys on it (verified on Linux
6.18, a touched 256 MiB block shows in the reading, `the_real_reading_sees_a_touched_allocation`, 2026-11-11).
Everything below is macOS detail.

Under **mimalloc**, `query_rust_heap` reads `mi_process_info` (committed bytes), and mimalloc is not a registered malloc
zone, so `query_system_malloc_zones` sees every zone and none of the Rust heap. Under the **system allocator**, the Rust
heap IS the default malloc zone, shared with Objective-C and C code, so `query_rust_heap` reads that zone's statistics
(in use and reserved; macOS keeps no high-water mark) and `query_system_malloc_zones` skips it. Either way the two never
overlap, which the watchdog's `untracked` remainder relies on. The skip leans on libmalloc keeping the default zone
first in its registry; `a_malloc_block_lands_in_the_rust_heap_and_not_in_the_other_zones` pins it.

Neither can say what SHAPE the bytes are in, and that gap is what left a 643 MB block unnamed across three memory
investigations (`../../docs/notes/performance/idle-memory-profile-2026-07-28.md`).

`query_vm_regions` closes it. It walks the task's own VM map with `mach_vm_region_recurse` and folds the entries by
`user_tag`, so it produces the same rows `vmmap -summary` prints — in-process, with no `vmmap` to spawn and no
`MallocStackLogging` relaunch, and covering every allocator because every allocator ultimately takes its pages from the
kernel. mimalloc's arenas sit under tag 100 (`MIMALLOC_ARENA_TAG`, which macOS names `IOAccelerator`); the zones' pages
sit under `MALLOC_TAGS`.

The per-tag histogram of distinct region sizes is the part that names things. macOS routes any allocation past its 127
KB large-zone threshold to a VM region of exactly the requested size, so a repeated exact size under `MALLOC_LARGE` is a
fingerprint of whatever asked for that many bytes. That is how the CLIP Core ML towers were identified from a region
table alone: 101,187,584 bytes is the text tower's `49,408 × 512` fp32 token embedding and nothing else in the process
(`../cmdr-index/src/media_index/clip/DETAILS.md` § "What holding the towers costs"). The mechanism is asserted, not
assumed: `a_big_system_zone_block_becomes_a_malloc_large_region_sized_to_its_request`.

⚠️ **`<mach/vm_region.h>` lives inside `#pragma pack(push, 4)`, so `VmRegionSubmapInfo64` must be
`#[repr(C, packed(4))]`.** With plain `#[repr(C)]` the `u64` `offset` field gets 4 bytes of padding the kernel didn't
write, every field after it reads 4 bytes late, and the walk returns plausible-looking nonsense rather than an error:
tags above 255 (the tag space only goes to 255), a region count an order of magnitude short, and a freshly allocated 9
MiB block absent from the map entirely (verified on macOS 26.5, 2026-08-21).

Cost is one syscall per map entry, so it is snapshot-only — never per watchdog tick or per log line, unlike the
`task_info` readers beside it.

`query_rust_heap_snapshot` adds what the heap costs resident. Under the system allocator it also says how much of that
is live data: the zones count live bytes exactly, and the snapshot weighs every zone's against every malloc tag's
resident bytes, because the VM tags can't say which zone a page belongs to. Under mimalloc it reads tag 100's resident
bytes beside the committed total, and nothing says how much is live.

❌ **Never walk mimalloc's heap in a running app** (`mi_heap_visit_blocks`) to get that number back. In 3.7.3 the walk
also collects each page's freed blocks, on pages other threads are allocating from, so it can corrupt a live heap, and
no test can catch the race (read in `src/arena/arena-heap.c` of `libmimalloc-sys` 3.7.3, 2027-01-01).

## Bodies a backend gets for free

A backend whose only tools are a stat and a listing (SFTP, WebDAV) writes almost no `Volume` body of its own. Five
modules under `volume/` carry the arithmetic, each behind a trait or a function the backend supplies in a handful of
lines:

- **`scan_walk.rs`** (`ScanSource`: `scan_stat` + `scan_list`) answers `scan_for_copy`, `scan_for_copy_batch`, and
  `scan_for_conflicts`. Its walk keeps the folders it's inside on a `Vec`, ❌ never a future per level: that nests a
  poll per level, and a deep tree overflowed the 2 MiB worker a copy's scan runs on (#1541; pinned by
  `scan_walk_test.rs::a_tree_thousands_of_levels_deep_scans_on_a_small_stack`, 2,000 levels on 256 KiB). Both reads (and
  `PatchSource::patch_stat`) take an `AppPath`, as the `Volume` reads they forward to do, so an impl passes its path
  straight on: a bridged argument there would be a temporary the returned future borrows. The walk bridges its
  `std::path` arithmetic where it calls back, inside its own futures. A backend whose operations bill per object answers
  `keeps_files` true (S3), and `scan_trees` hands back every file's size and date in `BatchScanResult::files` for a cost
  estimate; everyone else gets `None` and holds no list. The walk lists and ❌ never stats a child, so a 1,000-file
  folder costs one round trip per DIRECTORY; `dedup_bytes` tracks `total_bytes` because a backend reaching this walk has
  no link count. ❌ Nothing here consults `authoritative_listing`: that shortcut needs a watcher behind it, and these
  backends have none. ❗ A symlinked directory counts as the ONE entry it is and is never walked: following one
  double-counts its target (Android's `/sdcard` and `/storage/emulated/0` are the same bytes) and a link aimed at an
  ancestor never terminates. `scan_preview.rs` makes the same promise app-side, so a copy estimate reads the same
  whichever walker produced it.
- **`mkdir_all.rs`** (`MakesDirectories`) answers `create_directory_all`, leaf first so the common case costs one
  request. ❗ Its `DirectoryCreation` answer is the load-bearing part: the transfer driver spends a `Created` by
  skipping its per-file destination conflict probe, so anything short of certainty (a lost race included) answers
  `AlreadyExisted`. It also reports the SHALLOWEST directory it created, which is the one listing worth patching. A
  taken name isn't a folder until somebody looks, so the trait's third method (`leads_to`, one stat that follows links)
  is what turns a file in the way into `NotADirectory`. ❗ It is asked only after a create was refused, so a walk that
  works pays nothing for it; when each look happens, and why an unclassified answer means "look further up", is in the
  module docs. The trait's DEFAULT `create_directory_all` (local, SMB, MTP, the double) keeps the same promise through
  `volume_path_leads_to`, which replaces its per-ancestor `exists()` at the same cost.
- **`patching.rs`** (`PatchSource`) answers `notify_mutation` and the created / deleted / renamed patches around it. A
  patch is a courtesy and ❌ never fails the mutation that earned it, so every function returns `()`. A rename across
  directories is two changes, ❗ never one `Renamed`.
- **A `MutationEvent` names a child by its row text** (`FileEntry.name`'s `wire()`, the app spelling its backend's
  alphabet made), on every backend and in every variant: `Deleted` / `Renamed.from` match a cached row by it, and
  `Created` / `Modified` / `Renamed.to` stat the child through the listed-name door (`AppName::from_listed_text`), which
  a remote or device backend decodes back to the name it listed (#1310). A producer holding an app name sends its
  `wire()` (`patching::parent_and_name`). One spelling for all four, so a caller holding a row's name and one holding an
  app path can't patch different rows. Pinned on MTP, whose names once read `Created` as app spelling (#1355), by
  `host_seam_test::a_mutation_event_names_a_child_by_its_listed_row_text` (`cmdr-mtp`).
- **`secret_store.rs`** is the only place a backend reads or writes a stored secret, always on a blocking task: the
  store can put a Keychain prompt in front of a call, and a modal dialog on the async runtime holds every other volume.
  A sign-in (`SignIn`, the trait's `reconnect_with_credentials` payload) is filed by `keep_signed_in_secret` only once
  it CONNECTED, and as its Remember box says: on saves, seeding an empty store; off only refreshes, since an empty store
  is the user having declined. Before the dial, a typo replaced the secret that worked (#530). The trait's
  `remember_sign_in` runs that same filing ❌ without a dial, for the sheet's "Try again" after a refused save: a second
  sign-in finds an SFTP or SMB session live, dials nothing, and so files nothing (#603). Each backend reaches one filing
  helper from both paths, so the two can't drift.
- **`read_window.rs`** (`ReadWindow`) keeps `depth` positioned chunk reads in flight over one byte range and hands them
  back in file order (`FuturesOrdered`), for a backend whose protocol names an offset on every read (SFTP, NFS). It owns
  only the offsets and the depth; filling a chunk is the backend's `read` fn, since every protocol says "end of file"
  differently. `crates/cmdr-sftp/DETAILS.md` § "The read window" has the depth curve.

SMB and MTP keep their own cache-aware batch scans (their watchers back the `authoritative_listing` shortcut) and borrow
only the pure halves, `conflicts_against` and `fold_batch`, so every backend hands a conflict dialog the same shape and
folds a batch the same way.

## The HTTP backends' connection lifecycle (`http_session`)

`cmdr-webdav`, `cmdr-s3`, and `cmdr-nfs` (whose "client" is one RPC connection) hold one client per volume and share
everything about losing and rebuilding it: `src/volume/http_session.rs` (the state enum, `UnattendedReconnect`, the
`HttpBackend` trait with `noting`, `note_lost_session`, and the reconnect entry points as provided methods, and the
`HttpSession` state) plus `src/volume/http_session/reconnect.rs` (the single-flight `rebuild`, `report`, the silence
watch's spawn, the store reads, and the 2/5/15/30/60/120 s backoff loop). A backend implements `HttpBackend` with only
what differs: its client (`SessionClient`: the `Liveness` it feeds and a `ping`), its probe and the map from its
refusals (`dial` → `DialRefusal::{Rejected, NeedsUser, Transient}`), where its secret is filed (`credential_key`), and,
for S3, the upload sweep a rebuilt client starts (`client_installed`). The account check of an attended sign-in and a
save-only "Try again" is shared too (`own_account`): a `SignIn` for another account than `credential_key().scope`
answers `NotSupported`.

- **A backend with no secret answers `credential_key` with `None`** (NFS: `AUTH_SYS` carries a uid, nothing to keep).
  `rebuild` then dials with an empty secret without reading the store, and `unattended_reconnect` answers `Possible`
  whenever the switch is on. ❗ Its `dial` must answer only `Transient`: `Rejected` / `NeedsUser` would park it in
  `NeedsCredentials`, a sign-in view with nothing to type. Pinned by `src/volume/http_session_test.rs`.
- **A backend's own silence ladder** goes in through `HttpSession::with_silence_timings` (NFS: 5 s quiet, two 5 s
  probes). When the transport watches the same `Liveness` itself, whichever watch starts first runs, so both carry it.

- **The first `DeviceDisconnected` acts once.** `noting` hands every error to `note_lost_session`, which flips
  `Connected → Disconnected` through `ConnectionReporter::lose`, takes the dead client out, cancels its `lost` token (so
  every other operation still waiting on it answers `DeviceDisconnected` at once rather than at its own budget), and
  starts the backoff when "reconnect automatically" is on. The pool goes with the client, so no request is ever handed
  one of its connections again.
- ❗ **An installed client counts as live only while the state says `Connected`.** The drop may still be on its way (a
  spawned task, when the lock was busy) when the frontend's reconnect fires on the event, so `rebuild` treats a client
  installed under any other state as the dead one and dials. The other half: a fresh client is installed and marked
  `Connected` under ONE write guard, and `drop_dead_client` takes only under a non-`Connected` state, so the late task
  can never take the fresh one. The same pair as `crates/cmdr-sftp/DETAILS.md` § "Coming back".
- ❗ **A failing request loses only the client it went out on.** HTTP holds no session, but the backend holds a CLIENT
  (its pool, and WebDAV's cookie jar), and every installed one gets the next generation (`ConnectionReporter::install`
  under the install's guard; an attended sign-in that replaces a live client counts too). `noting` reads the generation
  with the client, before the call runs, and `note_lost_session` flips only while it's still installed: a late
  `DeviceDisconnected` from a replaced client can't drop the fresh one and cut every request waiting on it. The read can
  only be older than the client `work` takes a moment later, which at worst leaves a real loss for the next call to
  notice. `Volume::connection_generation` answers the same counter, so a transfer whose request failed on the old client
  sees the volume live on a newer one and runs it again (`cmdr-operations`'s `transfer/volume_outage.rs`). Only an
  install moves it: ❌ not a loss, ❌ not a reconnect that found the client live or didn't take. A reconnect's own
  outcome (`report`) moves the state with a plain `set`, in the same poll as the failed attempt's return, before any
  next install could finish a probe.
- **Two switches, in order, and one unattended try.** "Reconnect automatically" off means no unattended probe at all
  (`NotSupported` + `Disconnected`); an empty store means nothing to try (`NeedsCredentials`). A `Rejected` dial latches
  `auth_attempt_spent` and moves to `NeedsCredentials`, which only a person clears. An attended sign-in
  (`reconnect_with_sign_in`) dials first and files the secret only once it connected, as its Remember box says
  (`secret_store::keep_signed_in_secret`, #530).

Pinned by both backends' suites, which drive this module through a real client: `reconnect_test.rs`
(`a_late_loss_from_a_replaced_client_*`, `only_an_installed_client_moves_the_generation`, the switch and store cells),
`connection_drop_test.rs`, and WebDAV's `slow_server_test.rs` (the silence watch end to end).

## `testing::disk_images`: a real removable volume, through one guarded runner

A test that needs a real removable volume (an eject `diskutil` can refuse, a drive that vanishes mid-scan) gets a
synthetic APFS or HFS+ disk image from `testing::disk_images` (macOS, behind `testing`). It lives here because the app's
eject pins and `cmdr-index`'s vanish pin both need it, and two copies of a runner whose whole value is its safety rules
would drift apart.

❌ Never a physical disk, and never a new FAT or exFAT image: an FSKit `msdos` unmount kernel-panicked a Mac
(`crates/cmdr-index/src/indexing/tests/CLAUDE.md`). `CreateFs::LegacyFat32` / `LegacyExFat` exist only for the hand-run
modules the `disk-images` lane subtracts (`diskImageHandRunTestAtoms`: `cmdr-index`'s `external_drive_fixture`,
`cmdr-local`'s `fat_attributes_hand_run`, and `cmdr-operations`' `fat_merge_hand_run` and `fat_delete_hand_run`),
through `DiskImage::attach_legacy_fat_fixture`, one attach and one detach per test. ❌ And never a bare `rmdir` on a
folder there that holds only `._` files: a FAT32 test hung in the kernel on one and could no longer be stopped, so its
image stayed mounted and kept the session lock (macOS 27.2.1, 2027-01-02, the refused `removeDirectory` was the last
call in the `msdos` driver's log).

- **The session.** `DiskImageSession::acquire()` takes an exclusive `flock` on `$TMPDIR/cmdr-disk-image-tests.lock` and
  hands back an `Arc`; every `DiskImage` holds a clone, so no image exists without the lock. The lock sits on its own
  open file description, so it serializes threads of one process as well as processes: two worktrees running real-image
  tests take turns, and one can't unmount under another. A second `acquire` on a thread that already holds one panics
  rather than waiting on itself forever.
- **The runner (`runner.rs`).** The closed `Call` enum IS the verb list: `hdiutil create` (blank, or with `-srcfolder`
  for `pack_folder`, whose image a test reads as a file and never attaches), `attach -plist -nobrowse`, and
  `info -plist`; `diskutil image create blank --fs APFS` (every plain APFS image; case-sensitive APFS, HFS+, and the
  legacy FAT shapes stay on `hdiutil create`, see "Off the deprecated `hdiutil` verbs" below), `eject <whole>` and
  `eject force <whole>` (the image's detach, `Call::Detach`), `info -plist`, `apfs addVolume … -nomount`,
  `partitionDisk … JHFS+ … R`, `mount -mountOptions nobrowse` (optionally `-mountPoint <dir>`, a mount inside a test's
  own folder), `image attach --mountOptions nobrowse` (the DiskImages2 path Finder takes, for `attach_stored_here`: an
  image on another image's volume, served by a `diskimagesiod` under its own uid), `unmount`, `unmountDisk`,
  `renameVolume`, and `eject`; plus `/sbin/umount`. `unmount` and `unmountDisk` are what a DiskArbitration approval test
  drives, since both go through DA. `/sbin/umount` is the opposite case and the one verb that isn't a disk tool: it goes
  straight to the kernel, so DA asks nobody and a session hears about it only afterwards, which is how a vanished drive
  is driven without pulling a real cable. It's ownership-checked like every other change. A verb gets added with its
  first caller. Every call is SIGKILLed past 30 s and reaped. Output goes to anonymous temp files rather than pipes, so
  a large plist can't stall the tool and a helper holding a pipe can't block a read past the kill.
- **Ownership before every change (`facts.rs`).** A call that changes a disk runs only after `diskutil info -plist`
  walks its target to the physical whole disk (a partition's `ParentWholeDisk`; for an APFS volume or container, through
  `APFSPhysicalStores` to the store's parent) and `hdiutil info -plist` lists BOTH the node and that whole disk under
  this image's `image-path`. A mount-point target must still be that volume's `MountPoint`. It's read fresh for every
  call because DiskArbitration hands a freed BSD unit to the next disk at once, so a node stored a second ago can name
  someone's Time Machine drive. A forced detach also refuses an image stored on another attached image, and an image
  another of the session's images is stored on (decided on the `statfs` host node of the session's OWN backing files, ❌
  never a stat of someone else's image).
- **`image-path` is compared exactly, never canonicalized.** `hdiutil info` spells the backing file the way
  `hdiutil attach` was given it (`/var/folders/…`, while its text-mode alias reads `/private/var/folders/…`), so the
  harness compares against the path it attached with. Canonicalizing another image's path would stat a file that can sit
  behind TCC or on a hung share.
- **Specs** (verified on macOS 26.6.2, a hand probe plus the `real_images` tests, 2026-09-14). `Apfs` (64 MB) and `Hfs`
  (256 MB) are one GPT volume, and so is `ApfsCaseSensitive` (64 MB, verified on macOS 27.0, 2026-12-24), which holds
  `Notes.txt` beside `notes.txt` and still takes both accent forms of a name for one. `ApfsTwoVolumes` is a 1.1 GB image
  plus `addVolume -nomount` and a nobrowse mount: `addVolume` answers -69493 on a small container. Every image is a
  plain `image.dmg`: `diskutil` makes RAW, which the APFS host stores sparse anyway (a 1.1 GB image takes about 2 MB),
  and its `m` counts 10^6 bytes where `hdiutil`'s counts MiB (verified on macOS 27.0.1, `ls -l` and `du` of a probe
  image, 2026-11-03). `HfsTwoPartitions` is `partitionDisk` into 60 MB plus the rest, which mounts both browsable, so
  each is unmounted and remounted nobrowse. A volume `addVolume` or `partitionDisk` made is found by its unique name
  among the nodes `hdiutil info` lists under the image (it lists them at once), ❌ never parsed from the tool's text.
  Names are `CMDR<pid><n>`.
- **A busy create (`create.rs`).** `hdiutil create` attaches the image it's building, runs `newfs_hfs` on it, and
  detaches it, all inside about a second. Any process with the transient `/dev/rdiskN` open at that detach makes the
  tool answer `hdiutil: create failed - Resource busy`, exit 1, and ❗ the image STAYS attached and unmounted under the
  path asked for (verified on macOS 27.0.1, a read-only hold on the node, 4 of 4 creates, 2026-10-31; a plain `open` of
  the backing file changes nothing, and a `flock` on it answers "Resource temporarily unavailable" instead).
  `diskutil image create blank` fails the same way under the same hold, in other words ("Newly created/modified
  partition disk not found : diskN", 8 of 8 APFS creates, none without the hold, 2026-11-03), so `says_device_held`
  reads both lines and a `real_images` pin per tool snapshots them. So a bare retry can't work: `create_image` clears
  the leftover with a plain detach, polled up to 10 s since the detach going through is the signal that the holder let
  go, deletes the file, and tries again, four attempts in all. Every failed create clears its leftover, retried or not.
  The exit code can't tell busy from anything else, so `says_device_held` reads the line, under the `LC_ALL=C` the
  runner sets, snapshotted by a `real_images` cell. The machine-wide lock already serializes creates, so the holder
  isn't another image of ours; a same-uid sample during healthy creates saw only `newfs_hfs`, and naming a root daemon
  takes `fs_usage`, so who holds it in the wild is unproven (others blame `XProtectBehaviorService`, GitHub
  `actions/runner-images#7522`). It came once in a `disk-images` lane (#832), and 80 plain creates under load 55–64
  didn't reproduce it, so the pins drive it with their own holder.
- **Teardown.** `DiskImage`'s `Drop` resolves the whole disk fresh, detaches, falls back to a guarded forced detach,
  waits until `hdiutil info` stops listing the image, and then its `TestDir` deletes the file. The wait is load-bearing:
  a detach can exit 0 while `hdiutil info` still lists the image, which flaked a test asserting "detached" right after
  the drop under load (#830, the sparse two-volume image, about 1 run in 100). An image that's already gone (an eject
  detached it) is fine; one that won't detach panics the test unless it's already panicking, so a leak never passes
  silently.
- **Leftovers are reclaimed at `acquire`**, because no `Drop` runs when the test process is SIGKILLed — which is what
  nextest does to a test past its cap, and what left six images attached on 2026-09-16. `reclaim_orphans` detaches only
  what `facts::orphan_verdict` proves is ours on EVERY count: the backing file under this process's temp dir, in a
  `cmdr_disk_image_*` directory, named `image.dmg`, with every mounted volume carrying the `CMDR<digits>` shape — then
  through the normal ownership check, and ❌ never `-force`. Anything failing a check is left alone, and logged when it
  looked like ours. ❗ Safe only at `acquire`: the machine-wide `flock` is held, and the kernel releases a dead
  process's `flock`, so no live session can own a matching attachment. The attach itself is covered separately: a failed
  or killed `hdiutil attach` re-checks and detaches what it left, since the guard that would own it doesn't exist yet.
- **`FileHolder`** holds a file open from a child `/bin/sleep`, so its volume refuses to unmount. The child descends
  from the test process, so anything classifying holders by ancestry reads it as the test's own: identify it by `pid()`.
- **`serving_pid()`** is the `hdid` process behind an attached image, which holds that image's backing FILE open for as
  long as the image stays attached. What a test needs to ask "who holds the volume the `.dmg` sits on".
- **Tests.** The pure decisions and the runner are default-suite unit tests. `real_images` attaches each spec for real,
  `#[ignore]`d in the `disk-image` nextest group, and runs with every real-image pin built on the harness in the opt-in
  `pnpm check disk-images` lane (`scripts/check/checks/DETAILS.md` § "The disk-image lane").
- **Off the deprecated `hdiutil` verbs** (#849). macOS 27 warns on `hdiutil create`, `attach`, and `detach` (stderr
  only; the harness reads stdout's plist). Each move was proven with the full `pnpm check disk-images` lane on an idle
  Mac (macOS 27.0.1, 2026-11-03).
  - **`create`: moved for APFS, kept for the rest.** `diskutil image create blank` offers `--fs` APFS, ExFAT, MS-DOS, or
    None, and no layout, so HFS+ (`Hfs`, `HfsTwoPartitions`, `attach_stored_here`) and the MBR FAT fixture have no
    `diskutil` spelling (verified on macOS 27.0.1, `--help` and a rejected `--fs HFS+`, 2026-11-03). Making HFS+ from
    `--fs None` plus `eraseDisk` would add a browsable mount and two more verbs to every HFS+ image, for a warning.
  - **`detach`: moved, except for the FAT fixture.** `Call::Detach` runs `diskutil eject <whole>`, which detaches the
    image (both the store and its synthesized APFS container leave), and `diskutil eject force <whole>` replaces
    `-force`: a `sleep` holding a file dissents the plain eject and the forced one goes through (verified on macOS
    27.0.1, a probe image, 2026-11-03). The real-image pins that force-detach (the unmount approver's ignored dissent,
    the mapped-file and `fault_guard` recoveries, the index's vanish) passed on it. ❗ A FAT or exFAT image keeps
    `hdiutil detach` (`legacy_fat`): its unmount is the FSKit `msdos` kernel-panic surface, and the fixture that makes
    one may never run in a lane, so nothing can prove the new verb there.
  - **`attach` stays**: `Call::Attach` and `Call::AttachThroughDaemon` differ on purpose (a same-uid helper versus a
    `diskimagesiod`), and moving every image to the daemon changes who a holder scan finds in the eject pins. The
    warning names `diskutil image attach` as the successor, so this is the next step once Apple removes the verb.
  - **`info` stays**: `diskutil image info` takes one image, and nothing lists every attached one, which the ownership
    guard needs.

## Comparing two files' contents

`volume::content_compare::compare_files` answers "do these two files hold the same bytes?" for any two volumes. Its
callers: a write clash's question (`crates/cmdr-operations/DETAILS.md` § "Comparing a clash's files"), and folder sync's
content pass, which Ask Cmdr's `find_copies` shares (`crates/cmdr-sync/DETAILS.md` § "The content pass"). The module doc
holds the contract; the decisions:

- **`open_read_stream_with_hint`, ❌ not `_for_scan`**: `_for_scan` belongs inside a scan session, which a comparison
  isn't, and the hint still buys SMB's one-round-trip compound read for a small file.
- **Every read runs in a detached task on the caller's runtime; the comparison waits only on a channel.** The 120 s
  stall limit is a timeout around a `recv`, ❌ never around a read, and a stop (a difference, Cancel, a stall) drops
  only the receiving end: the task finishes the read in flight and lets go of the stream with `cancel_and_release`.
  Dropping an MTP read mid-chunk wedges the phone until a replug (`crates/cmdr-mtp/CLAUDE.md`).
- **Each side reads two chunks ahead**, and the chunks are re-sliced, so a backend's chunk size never has to match the
  other's.
- **A declared length other than the expected size is `Differs` unread.** An unreadable side is `Unreadable(side)`, ❌
  never `Differs`: "can't tell" must not read as an answer.
- **Two sides that end together short of the expected size are `Unreadable`, ❌ never `Same`**: a read that stops early
  on both at the same byte (a backend capping its reads, MTP's `read_range` taking an empty chunk as its end) would
  otherwise vouch for bytes nobody compared.
- **Two empty files are opened like any others.** A caller that trusts its listing's zeros skips the call (folder sync
  does).
- **Two files on one phone read in turns** (`shares_one_pipe`: both volumes are MTP on one `lane_key`, so also its two
  storages). ❌ Not two phones: turns need `read_range`, which some MTP devices don't have, and streams do without. An
  MTP read session holds the device between chunks, so a second live stream on it would wait on the first forever. In
  turns, each side's `read_range` reads one 4 MiB window to its end, then the other side the same window.
- **It builds for the browser too**: it needs only `rt`'s spawn and clock, so the write engine calls it with no `cfg`.

## Comparing two files' metadata

`metadata::compare_local_metadata` (`src/metadata/compared.rs`) answers "do these two local files wear the same
metadata?" for a clash's prompt whose bytes matched (`crates/cmdr-operations/DETAILS.md` § "Comparing a clash's files").
The rule is plain code over a small reader trait, so macOS's names and values are tested on every OS; an OS arm only
lists names, reads values, and reads the resource fork in slices.

- **Only xattrs count, the resource fork among them** (#2209). Dates are on the prompt already; the mode, the ACL, and
  Locked and Hidden aren't compared.
- **`wears_what_its_copy_does` is for whoever deletes one of the two next**: a read that fails is a no there, while a
  prompt may take `Unknown` lightly. A disk with no place for attributes wears none. `compare_xattrs` is the same rule
  for what two servers told.
- **What the system keeps for itself never counts** (`is_system_kept`): nobody put those attributes there, and they
  differ between ordinary copies. ❗ A false alarm is worse than a missed difference here: it teaches people that the
  line means nothing. So a name that ordinary use makes differ goes on the list, even when it says something. Everything
  not listed counts. When an ordinary pair reads "different metadata", `xattr -l` on both files names the missing entry.
- **A name ending in `#` and an `N`, `B`, or `X` flag never counts** (`never_follows_a_copy`): `<xattr_flags.h>` has a
  copy leave those behind, so an ordinary copy lacks them by design (iCloud Drive's
  `com.apple.file-provider-domain-id#PN`).
- **What the list rests on** (macOS 27.0.1, 2026-12-23):
  - Compared on real files: a file and its copy by `cp`, `cp -p`, `ditto`, `NSFileManager`, and Cmdr's clone and chunked
    arms; downloads by Chrome and Firefox, which differ in quarantine and `kMDItemWhereFroms`; and one text saved by a
    Cocoa app, which adds `com.apple.TextEncoding`, and by a command-line tool, which doesn't.
  - Names found in the system's own binaries, their values unseen: `com.apple.last-used.time#PS`,
    `com.apple.trash.put-back.*`, `com.apple.assetsd.*`, `com.apple.clouddocs.*`, `com.apple.icloud.*`, the screenshot
    marks, and the File Provider names.
  - From the names' known uses alone: Safari's `kMDItemDownloadedDate`, and a disk image's checksum.
- **A sync app's own notes** are a shorter list of whole names (`is_sync_note`), since deleting an original for good
  goes by it too (`crates/cmdr-operations/src/delete/DETAILS.md`). What each rests on (2026-12-23):
  - Seen on this Mac (macOS 27.2): `com.dropbox.attrs` and `com.dropbox.internal` on 11,311 of 11,318 files in a Dropbox
    folder and on every folder, `com.google.drivefs.item-id#S` on 17,956 of 17,976 files in a Google Drive one, and
    `com.apple.fileprovider.dir#N`, one byte, on 19 folders.
  - From Dropbox's own help page (<https://help.dropbox.com/sync/extended-attributes>): `com.dropbox.attributes` and
    `com.dropbox.internal` on macOS and as streams on Windows, both with `user.` in front on Linux. That Windows gets
    `com.dropbox.attrs` too is from a user's report of a 26-byte stream by that name.
  - ❗ Left out, so they count: `com.dropbox.ignored` and `com.apple.fileprovider.ignore#P` (a person sets those), and
    `com.dropbox.apple.*` (where Dropbox keeps a Mac's tags, comments, and forks on Windows).
  - No name found for OneDrive, on a file here or in Microsoft's documentation, nor for Google Drive on Windows. If
    either writes one, such files stay put, which is the safe side.
- **Counted on purpose**: `com.apple.cs.*` (a script's code signature, which its app needs), and
  `com.apple.metadata:com_apple_backup_excludeItem` (someone or an app kept the file out of Time Machine).
- **Values are compared by what they say** (`Meaning`): tags as a set under Finder's own rule (§ "Finder tag names",
  color included), a comment as its text, and an empty one of either as none. FinderInfo keeps the type, the creator,
  and the flags someone set; its label color (Finder's mirror of a tag), its "Finder has seen it" and "Hide extension"
  bits (a save panel sets the second by itself), the icon position, and the fields the kernel fills in are dropped.
  Without that, tagging a file in Finder could read as "different metadata" rather than "different tags". The color,
  "Hide extension", and custom icon bits are where Apple's `Finder.h` says (macOS 27.0.1, set through `NSURL` and
  `NSWorkspace`, 2026-12-23).
- **`TagsDiffer` is only said when it's the whole difference**; tags plus anything else is `OthersDiffer`.
- **`Unknown` for a refused read and a filesystem without xattrs.** ❌ Never through the readers a copy uses
  (`local_xattrs`): they answer an empty list for "none" and "refused" alike, which would read as "the same" or, against
  a tagged twin, as "different".
- **The fork is compared 1 MiB at a time, and only when both lengths match**, asking `stopped` before each slice, so a
  huge one never sits in memory and never outlives its clash.

## Mapped-file faults: a dead page reads as zeros

`gix` maps pack files (plus `.idx`, the multi-pack index, the commit-graph, and packed-refs over 32 KiB), and Apple's
ImageIO, QuickLook, and PDFKit map what they read. When the disk under such a mapping goes away (a pulled cable, a
forced eject, a network volume dropping), the next read of a page that isn't resident raises SIGBUS, which used to kill
Cmdr (`CRASH-33865`: a status walk decoding a mapped pack half a second after a USB volume unmounted). `gix` has no way
to switch mapping off (GitHub #488 lists what was checked).

**What happens instead.** The crash reporter's handler calls `mapped_file_faults::recover` first. On a SIGBUS whose
address sits in a read-only, non-executable, file-backed region outside every loaded image, it bumps `generation()`,
maps one page of anonymous zeros over the faulting page with `MAP_FIXED`, and returns. The load re-executes and reads
zeros; a decoder sees corrupt data and errors out through its own path. Everything else goes on to the crash report.

- **Sound because nothing unwinds.** No `longjmp`, no skipped Rust frame: the faulting instruction runs again on valid
  memory. A reader that must not trust zeros compares `generation()` before and after (`cmdr-git`'s `fault_guard.rs`);
  the counter is process-wide because the fault lands on whatever thread read the page, often one the reader doesn't
  own.
- **❗ The generation moves before the zeros are there**, ❌ never after: another thread can read them, and finish its
  answer, without ever faulting. Both sides carry a full barrier (`announce_zeros`, `generation`), since ARM64 may
  otherwise order the reads of a mapping, or its replacement, around the counter (by reading the architecture's rules;
  no test can show it).
- **❗ Never a page of a loaded image.** Zeros in a code page execute as garbage, which is worse than the crash, so it
  must still crash and be reported. macOS fills a lock-free range table from `_dyld_register_func_for_add_image` at
  `prepare()` (normal context: the crash reporter's `install`), covering our binary, every dylib, and the shared cache;
  an image whose extent can't be read, or a table that runs out of its 4,096 slots, switches recovery off. The shared
  region is also a submap, which `mach_vm_region_recurse` at depth 0 reports as such, and a submap is never recovered.
  Linux has no add-image callback, so it calls a file an image when the same `(device, inode)` is also mapped
  executable.
- **Never a writable mapping**: a write into the anonymous page would look committed and never reach the file, which is
  silent data loss (SQLite's `-shm` is mapped writable). Never an executable or anonymous page either.
- **Async-signal-safe.** Atomic loads, one `mmap`, and on macOS one `mach_vm_region_recurse` (a Mach trap through the
  thread's MIG reply port, as crash reporters do from their own handlers); on Linux `open` / `read` / `close` of
  `/proc/self/maps` into stack buffers, a line cut at 256 bytes (the fields read sit in the first 100).
- **Linux gate**: `si_code == BUS_ADRERR`, what a read past a mapping's backing store raises. macOS reports this fault
  as SIGBUS with `si_code` 1, so it gates on the region alone.
- **The shape**: `platform/` holds one region reader per OS (`macos.rs`, `linux.rs`) behind `recover_page`, the Unix
  entry point and the `mmap` they share (`unix.rs`), and the pure verdict both ask (`verdict.rs`). Windows shares only
  the generation: `windows.rs` and its table (`view_table.rs`), below.

**Evidence** (Darwin 27.0.0 arm64, a C probe and then `real_image.rs`, 2026-10-19): an 8 MiB file on a RAM disk, mapped,
then `diskutil unmount force`: `mach_vm_region_recurse` still answers with `external_pager` set, 511 pages were
recovered and read as zeros, and the process lived. Without the handler the same read dies of signal 10. A plain
`diskutil unmount` fails while the mapping is open, which is why the unmount approver lets go of repos first
(`crates/cmdr-drives/DETAILS.md` § "The unmount approver").

**Tests.** The verdict, the range table, and the maps parser are pure cells in `tests.rs` (every host); the macOS cells
prove the table holds our own code and libSystem and that a plain file mapping qualifies. `platform/macos_test.rs` walks
hand-built Mach-O headers through `image_extent`, so Miri checks its pointer work (`desktop-rust-miri`). That walk
offsets from the raw header pointer dyld hands over, never from a `&MachHeader64`: a reference covers only the header's
32 bytes, and reading the load commands through it was undefined behavior Miri caught (2026-11-03). `real_image.rs`
force-detaches an APFS image under a live mapping, in the `pnpm check disk-images` lane. A consumer's cell moves the
generation with `simulate_recovery` (behind `testing`).

### Windows: a view that can be swapped for zeros

The same read raises `EXCEPTION_IN_PAGE_ERROR` there, and Windows has no `MAP_FIXED`: no call replaces one page of a
mapped view. `prepare()` (the crash reporter's setup calls it) installs a vectored exception handler and gives
`memmap2`, the crate `gix` maps with, a source for its read-only views (`vendor/memmap2/CMDR-PATCH.md`). From then on:

1. **A map takes a placeholder's place.** `VirtualAlloc2` reserves the range as a placeholder, `MapViewOfFile3` replaces
   it with a read-only view, and `view_table.rs` records it.
2. **The first dead page swaps the whole view.** The handler bumps the generation, unmaps the view with
   `MEM_PRESERVE_PLACEHOLDER`, and reserves memory over the placeholder. The addresses are never free in between.
3. **Zeros arrive 64 KiB at a time.** The range is reserved, not committed, so a gigabyte pack costs nothing up front.
   Each later read lands on uncommitted memory, raises an access violation in our own range, and gets its batch of
   zeros. Each batch bumps the generation too.

- **Why placeholders** (Decision/Why): unmapping a view and reserving the range again frees the addresses for a moment,
  and another thread's allocation that lands there would be read as pack data, or freed under its owner at the unmap.
  Rejected with it: suspending the other threads around the gap (one may hold a lock the memory calls need, and a new
  thread slips by), and a copy-on-write view (its pages still come from the dead file).
- **Why `memmap2` is patched** (Decision/Why): a view must be MADE this way, `gix`'s crates call `memmap2` themselves,
  and its object database takes no other data source. Rejected: patching the five `gix` crates that map (five forks to
  re-vendor at each `gix` release), and swapping every view in the process by hooking `MapViewOfFile`.
- **❗ Only our own views, only reads.** The handler looks the address up in the table; a write, a jump into data, an
  access violation in a view that still has its file, and any other view's page error go on to the crash reporter.
  That's stricter than Unix, where any read-only file mapping qualifies.
- **❗ Whoever maps through `memmap2` has to check `generation()`**, since its views turn to zeros. Today that's `gix`
  alone, behind `cmdr-git`'s guard; `deny.toml` lists the crates that may depend on it, so another one is a decision.
- **❗ A handler never sees a view being given back.** It pins the slot, then looks again; `remove` closes the slot,
  then waits for the pins. So even a stray read through a stale pointer can't commit zeros into memory that's someone
  else's by then. A second thread that faults during the swap yields and retries.
- **A fault that zeros can't cure ends in the crash.** Reading the zeros themselves back can fail, if Windows wrote them
  to a paging file that then died. A view answers 4,096 such errors, one per thread that was already faulting when the
  swap ended, and hands on the rest, where running the read again would never end.
- **What runs in the handler**: atomic loads and three memory calls, each one syscall. No heap, no lock, no logging.
  Microsoft documents none of the three as safe there, nor as unsafe: its only rule is no synchronization objects and no
  memory allocation (`PVECTORED_EXCEPTION_HANDLER`), which is about a heap or a lock the faulting code may hold. These
  calls take the kernel's own address-space lock, which no user code can be holding when it faults. The thread's
  last-error code is put back, since the interrupted code may be about to read it. The section handle stays open as long
  as the view, so the unmap in the handler is never what lets go of a file on a dead drive.
- **Without the calls** (before Windows 10 1803; Cmdr's floor is 22H2, `docs/specs/windows-port-plan.md` D4) they're
  looked up at run time, so the app starts and a dead view crashes as before. The same goes for a view past the table's
  4,096 slots.
- **`prepare` must run before the first map.** A view made earlier is an ordinary one. The app's crash reporter runs at
  startup, long before a repo opens; a test calls `install_test_handler` first.

- **❗ `MapViewOfFile3` gets the file's exact length**, though its documentation asks for whole pages, or 0 for the
  whole file. For files of 1, 5,000, and 65,537 bytes, Windows took the exact length and refused the other two (Windows
  Server 2025 build 26100, CI run 51405451500, 2026-12-23). Windows 10 22H2 build 19045.6466 takes the exact length too,
  for eight lengths around a page and an allocation unit. A Windows that refuses it gets `memmap2`'s own view, so a dead
  drive crashes there as before; `a_map_of_any_length_shows_its_file_and_gives_its_addresses_back` fails on it.
- **What it costs**: nothing measurable. In that run, a debug build made and dropped 1,000 maps in 16 ms against 17 ms
  for `memmap2`'s own, and read a cached 128 MiB in 38 ms either way. Swapping such a view and reading it all as zeros
  took 23 ms. Only pages somebody reads take memory.

**Tests and evidence.** `view_table_test.rs` runs the table's decisions on every host, and stray reads against views
that come and go, which Miri runs too. `windows_test.rs` runs the real calls: maps of lengths around a page and an
allocation unit, part of a file, a 5 GiB view, a full table, a swap stopped after each step, a view unmapped under its
handlers, readers of 100 views losing their file while two threads allocate, and child processes that must still die of
`EXCEPTION_ACCESS_VIOLATION`. Its `on_a_pulled_drive` cells detach a virtual disk (`testing::detachable_disk`,
`diskpart`) under a mapped file: a view of ours read as 8 MiB of zeros, on 32 threads at once too, and an ordinary view
of the same file ended its process with `EXCEPTION_IN_PAGE_ERROR`. (Verified on Windows Server 2025 build 26100, CI run
51405334951, and on Windows 10 22H2 build 19045.6466, a real PC, both with a virtual disk, 2026-12-23. Not yet run with
a real USB drive, over a network share, in the running app, nor on ARM64.) Without an administrator's token those cells
skip themselves; on CI they fail instead.
