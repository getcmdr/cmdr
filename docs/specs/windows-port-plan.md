# Windows port plan

**Cmdr runs on macOS (and builds on Linux), and had zero Windows code when this plan started.** This plan gets there
gradually: most steps are refactors that make the codebase better on their own (platform seams, decoupling, typed
errors), each landable on a Mac, so the Windows-only work at the end shrinks to filling in arms behind seams that
already exist.

Planned 2026-11-04 at `7a199a9705`. Tracking issue: [#942](https://github.com/getcmdr/cmdr/issues/942) (its latest
checkpoint comment has the readiness numbers). Phases 0–5 are done; their shape lives in the colocated docs each task
line names. App paths (shipped, #1225): `crates/cmdr-fs/DETAILS.md` § "App paths". Linux precedent:
`docs/notes/linux-gaps-2026-08-10.md`.

## The architectural wins

Each is worth landing even if Windows never ships. Together they're most of the port.

1. **Platform seams, one shape everywhere.** `<feature>/platform/{mod,macos,linux,windows}.rs`, with `mod.rs` pinning
   every exported signature (`const _: fn(&Path) -> Option<String> = imp::fetch_icon;`) so each arm must match, a
   `compile_error!` for unknown targets, and a check that keeps platform cfgs inside seams. Kills six ad hoc dispatch
   patterns, 63 IPC commands defined once per OS, and about 1,000 lines of hand-mirrored stubs; gives Linux compile-time
   parity with macOS.
2. **Remote backends stop depending on OS-mount code.** Un-gating ADB, SFTP, WebDAV, S3, NFS, and saved servers from
   `any(macos, linux)` and putting the OS-mount half of `network/` behind its own seam is the biggest layering fix.
3. **Typed OS-error classes at the volume boundary.** Classify once in `VolumeError::from_io_at`; consumers match a
   class, network backends construct one instead of faking `libc::EIO`. Raw errnos stop crossing layers (their numbers
   differ per OS), which is the type-level version of the no-string-match rule.
4. **One file-identity vocabulary** (`FileId`, `same_node`, `device_of`, `link_count`) replaces about 30 scattered
   `dev()`/`ino()` sites asked three different ways, and deletes the unsafe "don't know, say no" stubs.
5. **The backend tells the frontend what exists.** A synchronous platform value plus a typed capability set (Quick Look,
   Services, FDA, drag-out, OS file-manager name, …) replaces the UA sniff, so features hide on purpose and tests can
   run each platform.
6. **Name validity follows the destination filesystem, not the host OS.** An exFAT stick or an SMB share on a Mac takes
   Windows' forbidden names but stores something else (private-use stand-ins, a mangled 8.3 name for `CON`), so this
   fixes real macOS cases and makes Windows a data entry.
7. **N-platform release and services.** One release asset manifest drives `latest.json`, checksums, SBOM, vetting, and
   the website; downloads and telemetry gain an explicit `os`. The Linux release falls out of the same work.
8. **Smaller seams with Linux payoffs**: a watcher backend trait (Windows then gets watching from `notify`), one mount
   façade, process stats behind one module (Linux gains the memory watchdog it lacks), platform-variant UI copy (Linux
   needs it too), a per-platform keymap (task 26, which also fixed the `Ctrl+D` clash off macOS).

## Decisions

Settled (each one's why lives where named):

- **Image ML indexing (Vision, Core ML CLIP) doesn't ship on Windows**: an explicit "unavailable" backend
  (`crates/cmdr-index/src/media_index/backend/DETAILS.md`). `Windows.Media.Ocr` can come back later as its own effort.
- **Native window decorations on Windows** (as on Linux), an NSIS installer per user with the WebView2 bootstrapper
  embedded, MSI only if enterprise asks: `apps/desktop/src-tauri/DETAILS.md` § "Tauri config per platform".
- **D1. The path model** (David, 2026-11-04): every local path on Windows is an absolute forward-slash path whose first
  component names its root (`C:/Users/test_user_1`, `//server/share/x`); each drive and UNC share is its own volume;
  backslashes exist only inside the Windows local backend and the one display formatter; case sensitivity is a
  per-volume property. Shipped: the typed app path (D6) carries the model through all Rust code, and backslashes appear
  only at the native crossings (`to_native`) and the display formatter. Why and the rejected options (volume-relative
  paths, native `\` on the wire, MSYS `/c/`): `apps/desktop/src/lib/path/DETAILS.md` and `crates/cmdr-fs/DETAILS.md` §
  "App paths".
- **D2. MTP ships on Windows** (David, 2026-11-04), through `mtp-rs`'s WPD COM backend. `mtp-rs` picks it automatically
  behind its high-level `mtp::` API, with no driver install (verified on a Pixel 9 Pro XL, per its README), and
  `cmdr-mtp` uses only that API, never the USB-only `ptp::` layer. Windows' MTP driver can stall any call for 5–6
  minutes after files change on the phone; that's a Windows quirk every app and library meets (File Explorer too), so
  Cmdr shows it as a "the phone is busy" state with a timeout, never as a hang or an error. Task 56.
- **D3. Code signing and distribution** (David, 2026-11-04): the Microsoft Store's MSIX first, an unsigned "Run anyway"
  NSIS installer on the website, Azure Artifact Signing once Windows pays for it. Why:
  `apps/desktop/packaging/msix/DETAILS.md` § "Decision/Why: the Store first".
- **D4. Minimum Windows version** (David, 2026-11-04): Windows 10 22H2 and Windows 11, x86_64 first, ARM64 later. Why:
  `apps/desktop/src-tauri/DETAILS.md` § "Which Windows runs Cmdr".
- **D5. The menu model** (David, 2026-11-18, after running the menu spike on Windows 11): off macOS, Cmdr draws its
  menus in the page from `cmdr-menu`'s data. Windows, KDE, and other Linux desktops get an in-window menu bar
  (`windowMenuBar`), GNOME a "Main menu" button opened by F10 (`primaryMenu`), and a "Show menu bar" setting flips
  between the two. On Windows: one style on 10 and 11 (Windows 11's Fluent look, matched precisely), the right-click
  menus in-page too, access keys as underlines, full ARIA, and the accepted limit that a menu can't extend past the
  window. Task 63; evidence and rejected options (XAML Islands, muda's native bar):
  `docs/notes/windows-port/menu-model.md` and `docs/notes/windows-port/menu-spike.md` § Decision.
- **D6. App paths are a type** (David, 2026-11-18, #1225 option a). Shipped: every `Volume` method, `FileEntry`, and IPC
  carrier holds a typed `AppPath`, and the transition bridge is gone; design, decisions, and the checks that keep it:
  `crates/cmdr-fs/DETAILS.md` § "App paths". (Numbered D6 because the menu model's branch already held D5.)
- **D7. The Group Policy key** (David, 2026-11-18): `SOFTWARE\Policies\Rymd\Cmdr`, settled for good. Canonical:
  `apps/desktop/src-tauri/src/managed_policy/DETAILS.md` § The Windows registry keys.
- **D8. Volume ids on Windows** (David, 2026-11-18): a volume's id is the disk's identity, its root only its address (a
  drive or folder mount keys on its volume GUID, a mapped drive and its UNC spelling are one `smb-` volume, a `subst`
  drive keys on its path, the system drive stays `root`), plus a saved last root per volume. Why and the rejected
  options: `apps/desktop/src-tauri/src/volumes/DETAILS.md` § "Windows: a volume per drive". Task 34.

Open, waiting on David:

- **macOS hand checks** from the keymap work (task 26).

## Windows build state

Which members compile for Windows is `windowsPending` in `scripts/check/checks/member-coverage-allowlist.json` (the
check shrinks it). Milestones and what the builder ran: `docs/notes/windows-port/build-progress.md`. Every test failure
there by cause: `docs/notes/windows-port/windows-test-failures.md`. The first real-desktop check of the menus, browser
keys, and look (tasks 34, 60, 62, 63, 67), with its open problems:
`docs/notes/windows-port/real-windows-check-2026-11-19.md`.

Honest stubs: Windows arms that compile and answer "unsupported", "unknown", or nothing, each waiting for the task that
owns its real body. Remove a line when its body lands.

- `cmdr_fs::metadata` (`metadata/platform/windows.rs`), tasks 35 and 36: the mode, xattrs as alternate data streams
  (#1375), and the DACL answer `NotApplicable`. Real: dates, and the read-only (a FILE's, as Locked) and hidden
  attributes as user flags a copy reads and puts back (`flags_of`, `add_flags`; #1352), the Locked a move asks about
  included (`removal_lock`, `clear_blockers`, #1331).
- `cmdr_fs::mapped_file_faults` (`mapped_file_faults/platform/windows.rs`), task 47: recovers nothing, so a read of a
  mapping whose disk left still crashes; Windows' answer is a vectored handler for `EXCEPTION_IN_PAGE_ERROR` beside the
  crash reporter.
- `cmdr_fs::durable` directory syncs, task 36: `File::open` on a folder fails on Windows (it needs backup semantics), so
  `DeviceBarriers`' pass logs and skips each noted folder, and `cmdr-operations`' `fsync_dir` returns the error, which
  fails a copy's flush. Files sync through `open_to_sync`, which opens for write on Windows.
- `cmdr_fs::name_fold::normalize_for_comparison` (`name_fold/platform/windows.rs`), task 35: the drive index's key
  lowercases with Unicode rules, where NTFS folds through its own upcase table; they disagree on a handful of characters
  (dotted and dotless I, final sigma).
- `cmdr_fs::validation::MAX_PATH_BYTES`: Windows borrows Linux's 4,096 bytes. Task 14 kept path length on the host's
  limit for every volume, so a per-destination limit has no task yet.
- `memory_diagnostics` (`apps/desktop/src-tauri/src/commands/memory_diagnostics.rs`), task 13: macOS only, as on Linux,
  since its snapshot is the Mach VM map and malloc zones. The footprint (`PrivateUsage`) and the CPU census (Toolhelp)
  are real, so the watchdog, the RAM gauge, and `cpu_diagnostics` run on Windows.
- `cmdr-sftp` agent (`transport/platform/windows.rs`), task 46: asks the OpenSSH agent's pipe (or `SSH_AUTH_SOCK`),
  never Pageant.
- `cmdr_local::LocalWindowsVolume` (`platform/local_windows.rs`), task 35: no ADS-backed xattrs (the contract doesn't
  map onto streams cleanly: #1375). It keeps the trait's conservative default, and each conformance cell it can't pass
  yet is `#[ignore]`d with its piece (`local_conformance_test.rs`). Real since 2026-11-22: streams, the copy scan,
  `node_identity`, metadata (dates, read-only and hidden as flags, the caps), and links (symlink and junction targets,
  reparse tags told apart, file vs folder symlinks made without elevating), and `write_access_at` (the volume's
  read-only flag and the DACL), and a lister off `read_dir`'s find data (`crates/cmdr-local/DETAILS.md` § "The Windows
  sibling").
- `cmdr_local::reading` Windows arm (`reading/platform/windows.rs`), task 35: no allocation size and mode `0`; only
  `FILE_ATTRIBUTE_HIDDEN` is real. No owner or group by decision (a SID per entry, and nothing shows the owner yet:
  `crates/cmdr-local/DETAILS.md` § "The Windows sibling").
- `cmdr_operations::local_disk` Windows arm (`local_disk/platform/windows.rs`), tasks 35 and 36: `set_mode` refuses as
  unsupported (a copied folder's mode narrowing is skipped), and there's no purgeable-space figure. Real: a copied link,
  as the same kind of link (`cmdr_local::LocalLink`, #1376; a symlink without Developer Mode refuses as
  `LinksNeedDeveloperMode`), the write probe (a `FILE_WRITE_DATA` open plus the DACL), free space
  (`GetDiskFreeSpaceExW`), the folder volume (`LocalWindowsVolume`), and a read-only file as Locked (`is_locked_item`,
  `locked_against_removal`).
- `cmdr_operations` local copy strategy on Windows (`transfer/copy_strategy.rs`), task 36: a file takes `CopyFileExW`
  (`transfer/windows_copy.rs`: streams, attributes, block clone, SMB offload; staged, cancellable, live progress), and
  the chunked loop only where the call answers "unsupported". Still stubbed: a FOLDER the copy creates gets no alternate
  data streams (it says so only onto a drive that can't hold any, #1841) or attributes beyond Hidden
  (`copy/folder_metadata.rs`), and a write through the volume engine (`LocalWindowsVolume::write_from_stream`, the
  cross-volume routes) streams the main stream only.
- `cmdr_fs::file_identity` on Windows (`file_identity/platform/windows.rs`), tasks 35 and 36: the path readers are real
  (`FileId::at`, `same_node_at`, `device_at`, through a handle), but every `Metadata` reader (`FileId::of`, `device_of`,
  `link_count`) answers `None`, since stable std's `Metadata` carries no id, serial, or link count there. So a walk's
  hardlink dedup counts each name (the total over-counts), the journal's `NodeIdentity` is absent, and a delete walk's
  per-folder mount test skips the device shortcut and asks the mount table for every folder. Each `Metadata` consumer
  moves to a path reader as it needs one; the guards that hold a path already ask by path, and so do the copy ledger's
  node (`WrittenIdentity::node_of_stat`, which falls back to `FileId::at`) and `LocalWindowsVolume::node_identity`.
- `cmdr-operations` tests on Windows: 65 test files that drive `LocalPosixVolume`, POSIX modes, or errnos are
  `#![cfg(unix)]` (three single cells too), and `lib.rs` allows `dead_code` and `unused_imports` in a Windows test build
  for the fixtures only they use. Each file un-gates as `LocalWindowsVolume` grows.
- Tests ignored on Windows by issue: one `sqlite_util` deletion test (#1226). The app-path ignores (#1225) are gone with
  the typed app path. `cmdr-index`'s suite isn't green there yet: 158 of 1,911 fail, filed as #1232.
- The drive table on Windows (`volumes/platform/windows/`), task 39a: read at startup, on each switcher refresh, and
  whenever the drive watcher (`volumes/platform/windows/watcher/`) hears a drive come or go, which also lets go of a
  drive's handles on Windows' removal query (`volumes/DETAILS.md` § "Windows: drive arrival and removal"). A mapped
  share carries no `SmbMountInfo`, so only a share Cmdr maps itself upgrades to a direct session (on its mount, task
  45); one Explorer mapped stays on the redirector. `live_volume_space`, `mount_identity_at`, and `network_mount_under`
  answer nothing (task 35; the mount table they'd read is `cmdr_local::mounts`, real since 2026-11-21).
- The app's eject on Windows (`file_system/volume/eject/platform/windows.rs`), task 39b: a stick, a hot-plug disk, a
  disc, and a mounted VHD or ISO eject through `drive_flight` (`file_system/volume/DETAILS.md` § "Windows: the drive
  flight"), and a refusal names who holds the drive (§ "Windows: who holds the drive" there); a share's unmount takes
  its drive letter away; an SMB Disconnect drops the direct session, as on Linux. MTP, ADB, SFTP, and WebDAV ejects are
  every-OS code and work.
- Code only the missing Windows arms will call is dead there, held by one crate-root
  `cfg_attr(target_os = "windows", expect(dead_code))` in the app's `lib.rs` (plus `unused_imports` in the test build,
  for imports only the macOS and Linux cells use): stored favorites in the switcher
  (`favorites::target::{on_disk, FavoriteTarget::discovered}`: Windows lists three home folders and the root, never the
  favorites store), and the native-crash conversion (`next_launch::to_iso8601`, `symbolicate`; task 47). `expect`, so
  the build fails once nothing's dead and the line can go.
- App tests on Windows: 31 test files are `#![cfg(unix)]` and 36 more gate their POSIX-only cells (and helpers) with
  `#[cfg(unix)]`, each for `LocalPosixVolume`, POSIX modes, inodes, `libc` errnos, or `std::os::unix`. Each un-gates as
  `LocalWindowsVolume` grows (task 35).

## Task list

Sizes per `docs/tooling/backlog-board.md` (XS: one agent under 200k tokens; S: one agent 200–400k; M: one agent with up
to three subagents; L: 4–13 agents). "Win" means worth it without Windows; "Windows" means Windows-only. Each task names
its prerequisites; tasks without any can start any time. Order within a phase is a suggestion.

### Phases 0–5: done

One line per task, with where its shape lives now. "Win" tasks were worth it without Windows.

1. [XS] Win. Done (#943, #1001): media ML off macOS is unavailable, and its settings hide
   (`crates/cmdr-index/src/media_index/backend/DETAILS.md`).
2. [XS] Win. Done: small fixes (`osLabel`, the MCP instructions' "for macOS", `Cascadia Mono` in `--font-mono`).
3. [XS] Win. Done: honest crate manifests (unix-only deps under `cfg(unix)`).
4. [XS] Win. Done: honest app manifest (cross-platform deps declared for every OS).
5. [S] Windows. Done: the Windows lane (`docs/tooling/ci.md` § Windows lane).
6. [XS] Win. Done: Tauri config split per OS (`apps/desktop/src-tauri/DETAILS.md` § "Tauri config per platform").
7. [S] Win. Done: one seam shape and the `cmdr_host` cfg (`docs/guides/platform-seams.md`).
8. [S] Win. Done: the crates' negated OS gates, 138 → 18, held by `platform-cfg-placement`.
9. [S] Win. Done: `cmdr_fs::file_identity` (`crates/cmdr-fs/DETAILS.md` § "File identity").
10. [M] Win. Done: typed OS-error classes, `OsErrorClass` (`crates/cmdr-fs/DETAILS.md` § "OS error classes"); the
    Windows gaps it left are task 36's.
11. [S] Win. Done: the mount façade, `cmdr_local::mounts`.
12. [S] Win. Done: `DriveWatcher` over a `WatcherBackend` trait (`crates/cmdr-index/src/indexing/watch/DETAILS.md`).
13. [S] Win. Done for macOS and Linux: process memory behind `cmdr_fs::process_memory` (Windows: § "Windows build
    state").
14. [S] Win. Done: name validity keyed on the destination filesystem (`crates/cmdr-fs/DETAILS.md` § "Name rules").
15. [XS] Win. Done: `cmdr_fs::testing`'s platform helpers.
16. [XS] Win. Done: `cmdr-http`'s `OsSystem` seam.
17. [S] Win. Done: `cmdr-fs` metadata per OS in `metadata/platform/`.
18. [M] Win. Done: one command per pinned seam for every command not tied to volumes.
19. [S] Win. Done: the startup seam, `platform/startup/`.
20. [M] Win. Done: one `volumes/` model (`apps/desktop/src-tauri/src/volumes/DETAILS.md`).
21. [M] Win. Done: the remote backends and saved servers un-gated from `any(macos, linux)`.
22. [M] Win. Done: `network/os_mount/`, the OS-mount half of `network/` behind its own seam.
23. [S] Win. Done: the icons, intl, viewer read, and crash-reporter seams; the size measurer's inode dedup was left for
    task 9's vocabulary.
24. [S] Win. Done: `#lib/platform`, no UA sniff (`apps/desktop/src/lib/platform/CLAUDE.md`).
25. [S] Win. Done: `PlatformCapabilities` (`apps/desktop/src/lib/platform/DETAILS.md`).
26. [S] Win. Done (#1102): the per-platform default keymap (`apps/desktop/src/lib/commands/DETAILS.md` § "Default keys
    per platform", `docs/notes/windows-port/keymap-decisions.md`).
27. [M] Win. Done (#1103): platform-variant copy (`apps/desktop/src/lib/intl/DETAILS.md`,
    `docs/notes/windows-port/copy-decisions.md`).
28. [L] Win. Done: the per-OS branches translated in every full locale.
29. [S] Windows. Done: drive and UNC roots in `lib/path/grammar.ts` (`apps/desktop/src/lib/path/DETAILS.md`).
30. [M] Win. Done: one release asset manifest (`scripts/release-assets/DETAILS.md`).
31. [M] Win. Done, deployed: downloads and telemetry carry an explicit `os` (migration `0033`,
    `apps/api-server/DETAILS.md`).
32. [S] Win. Done: the download page for three OSes, gated by `PUBLIC_DOWNLOAD_OSES` (`apps/website/DETAILS.md` §
    Download platforms); David reviews its copy and design.
33. [S] Win. Done: updater trust parity off macOS (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Windows and Linux);
    not yet verified on a real Windows or Linux machine.

### Phase 6: Windows implementation

Each lands behind a seam from Phases 1–5, verified on the Windows lane (task 5).

34. [M] Windows. Done (2026-11-18, D8): the multi-root path model in the app, a volume per drive, folder mount, and
    mapped share, path resolution for any drive and UNC path, and each volume's last roots saved across sessions
    (`apps/desktop/src-tauri/src/volumes/DETAILS.md` § "Windows: a volume per drive"); the typed app path under it
    shipped too (D6, `crates/cmdr-fs/DETAILS.md` § "App paths"). Left for later tasks: arrival and removal (39), a
    mapped share's direct-SMB upgrade (45), and the mount table's identity and space readers (35).
35. [L] Windows. `LocalWindowsVolume` in `cmdr-local`, a sibling of `LocalPosixVolume`. Needs 9, 10, 34. **Mostly real**
    (shape: `crates/cmdr-local/DETAILS.md` § "The Windows sibling"; the lister's numbers:
    `docs/notes/windows-port/windows-lister-2026-11.md`): app paths through `\\?\`, the find-data lister, the no-replace
    and atomic-replace renames, create, delete (a junction or directory symlink as the link), the conflict scan, space,
    streams, the copy scan, node identity, metadata (read-only and hidden as flags), links (symlink and junction
    targets, reparse tags, file vs folder symlinks without elevating), `write_access_at`, file identity by path
    (`FileId::at`, #1291), the mount table (`cmdr_local::mounts`), and the listing watch (#1330,
    `apps/desktop/src-tauri/src/file_system/DETAILS.md` § "Windows listing watches"). Decided against: owner names (no
    consumer, a SID per entry) and, for now, ADS-backed xattrs (#1375). Left:
    - The `Metadata` identity readers (`device_of`, `link_count`, walk dedup; the ledger records `Unverifiable`), and
      the app's `live_volume_space`, `mount_identity_at`, and `network_mount_under` arms.
    - An open watch blocks renaming an ANCESTOR of the watched folder and likely vetoes a removable drive's eject, so
      the watch has to let go on demand (#1340, partly task 39); a deleted folder on a drive other than `C:` re-lands on
      itself (#1341).
    - A per-directory case-sensitive folder (`fsutil file setCaseSensitiveInfo`, what WSL sets) holds `A` and `a` side
      by side, which a per-volume `NameRules` folds together and the drive index's lowercase key collides on: make case
      a per-directory property of the local Windows volume.
    - The ignored cells in `local_conformance_test.rs` are the checklist; the failing cells:
      `docs/notes/windows-port/windows-test-failures.md` § "By milestone", item 9.
36. [M] Windows. `cmdr-operations` arms. Needs 35. **Done**: the Recycle Bin (`delete/DETAILS.md` § "Windows: the
    Recycle Bin", #1332), read-only as Locked on delete, Overwrite, and move (#1331, #1352;
    `crates/cmdr-operations/DETAILS.md` § "Moving Locked items"), sharing violations as a typed refusal
    (`TrashRefusalKind::InUse`, `FileInUse`), the per-file guard refusing an overwrite it can't tell from its source
    (`CantTellIfSameFile`, #1291), local copies landing on the real desktop, and the honest `Unknown`-identity rule
    (`cmdr_fs::file_identity` module docs, `transfer/DETAILS.md` § "Self-collision"): a copy or move onto a name it
    can't tell from its source asks, and the replace refuses. The local engine's app paths shipped (#1225): a local
    start crosses into the native engines typed (`crates/cmdr-operations/CLAUDE.md`, `wire_paths::start_native`). Left,
    in data-safety order:
    - The `CopyFileExW` strategy: built (`transfer/DETAILS.md` § "Copy + move semantics", Copy strategy selection),
      pinned on the CI Windows lane; left is the real-desktop pass (ReFS / Dev Drive block clone, SMB offload, an EFS
      file, a FAT32 stick with streams, a long path).
    - The typed-OS-error gaps task 10 left: a backend-built error carries its class only through `host_code`, and
      Windows has no Win32 code for `Busy`, `WouldBlock`, `LinkLoop`, `Protocol`, `BadMessage`, `FileTooLarge`,
      `TooManyLinks`, `Remote`, or `DeviceNotConfigured`, so WebDAV's `423 Locked` and NFS's `JUKEBOX` lose their
      transient class there, and `Io`'s host code is `ERROR_CRC`. The fix: a backend-built `VolumeError` carries its
      `OsErrorClass` directly (wire format unchanged), and only a real OS error carries a code. It also fixes the NFS
      and ADB backends reading a server's or a phone's Linux errno through Windows codes. Deciders still on raw errnos:
      `cmdr-local` `local_posix.rs` (the no-replace rename's fallback, the write-access probe), `local_posix/links.rs`,
      `reading/bulk.rs`; `cmdr-fs` `durable.rs`; the app's `network/smb_connect_failure.rs`; and `cmdr-smb`
      `volume/mapping.rs` (`local_errno`).
37. [S] Windows. Cloud Files placeholders (OneDrive and friends: sync badges, cloud trash) and Mark of the Web on
    extract (`cmdr-operations` + `cmdr-archive`). Needs 36. **Done in code** (2026-12-08), pinned on the Windows lane:
    the placeholder state off the item's folder record (`cmdr_fs::cloud_files`), the row badge through the sync-status
    service (online-only, synced, and a new "always available" for a pinned item), an online-only placeholder's trash
    routed to the permanent delete (`crates/cmdr-operations/src/delete/DETAILS.md`), and an extract's Mark of the Web on
    each file (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "An extract carries the archive's quarantine").
    Left: the real-desktop check with a signed-in OneDrive (badges per state, a sync root's own folder carrying the
    cloud tag, nothing hydrating on list, sort, or F8), and no uploading or downloading badge on Windows.
38. [S] Windows. Identity and system bundle. **Done** (2026-11-18), each behind its seam: the device id (`MachineGuid`,
    hashed like Linux's machine id), secrets in Credential Manager with no file fallback on any OS (`secrets/DETAILS.md`
    § Windows), the OS version and memory, the "already running" `MessageBoxW`, managed policy from the registry with a
    live watch (D7), the Windows half of `/trust` (drafted, hidden until a release carries a Windows download), and the
    Group Policy template (`apps/desktop/packaging/group-policy/DETAILS.md`). Gotcha: the Credential Manager round trips
    fail over SSH with `ERROR_NO_SUCH_LOGON_SESSION` (a key-based OpenSSH logon gets no credential vault) and pass as
    SYSTEM from a scheduled task. Left: the instance lock's holder pid reads as unknown on Windows (`LockFileEx` locks
    the bytes the pid sits in), and the template isn't yet loaded in the Group Policy editor or Intune (task 55).
39. [M] Windows. Drives: drive letters and labels, the device-arrival watcher (`CM_Register_Notification`), mapped and
    UNC drives, eject. Needs 20, 34. **Eject seam in place** (2026-11-18): eject is every-OS code, and what differs sits
    in `file_system/volume/eject/platform/` (the tool, ejectability, whether an SMB disconnect unmounts). The Windows
    arm is the stub in § "Windows build state"; the real one is `CM_Request_Device_EjectW` for a removable drive, the
    open-handle table plus the Restart Manager for holders, and `WNetCancelConnection2W` once 45 makes OS SMB mounts.
40. [S] Windows. System look: accent color, text scale, high contrast and transparency, UI language and formats, all
    live-updating (`UISettings`, `WM_SETTINGCHANGE`). Light/dark already arrives through WebView2. Needs 19, 23.
    - **Built** (2026-11-19), all through the existing channels, live from one settings window
      (`system_look/platform/windows/`: `WM_SETTINGCHANGE`, `WM_THEMECHANGED`, `WM_SYSCOLORCHANGE`, and `UISettings`'
      change events posted onto its thread), never polled. Accent: `UISettings` with WinUI's fill shades
      (`SystemAccent.fill`, `AccentDark1` / `AccentLight2`), which the Windows control tokens fill with
      (`--color-accent-fill`). Contrast themes: `SPI_GETHIGHCONTRAST` into `increase_contrast` and `reduce_transparency`
      (the colors stay WebView2's `forced-colors`). Transparency effects: `AdvancedEffectsEnabled` into
      `reduce_transparency`. Language and formats: `GetUserPreferredUILanguages` and `GetUserDefaultLocaleName` into
      `get_os_locales`, live through `intl`'s watcher on the same window (`apps/desktop/src-tauri/src/intl/DETAILS.md` §
      Windows). Text size: reports `1.0`, because WebView2 already zooms the page with it, live (Chromium's
      `UwpTextScaleFactor`); the trade (the whole page zooms, where WinUI grows text alone) is David's call
      (`docs/notes/windows-port/type-and-motion.md`). Unverified until someone changes the settings on a real Windows:
      that each Settings page broadcasts or fires its `UISettings` event, the shades on screen, a contrast theme's look,
      and the Text size zoom.
41. [S] Windows. File icons via `SHGetFileInfoW` / `IShellItemImageFactory`. Needs 23.
42. [S] Windows. Clipboard (`CF_HDROP`, `Preferred DropEffect` for cut) and drag-out of plain paths (OLE). Needs 18.
    **Plain text read done** (2026-11-19): `clipboard/platform/arboard_text.rs` answers `read_text` on Windows and Linux
    through `arboard` (the in-page text-field Paste needs it); the file arms stay `unsupported.rs`'s.
43. [M] Windows. Drag-out of virtual files (MTP, SMB, archives) via `CFSTR_FILEDESCRIPTORW` / `FILECONTENTS`. Needs 42.
    **Built** (2026-12-08), unverified on a real desktop: an MTA-resident, asynchronous data object whose descriptors
    flatten folders and whose streams read the volume, with the failure toast and the manual checklist in
    `apps/desktop/src/lib/file-explorer/drag/DETAILS.md` § Windows.
44. [S] Windows. Open with, default app, text editors, terminal (`SHAssocEnumHandlers`, `wt -d`). Needs 18.
45. [S] Windows. SMB OS mounts via `WNetAddConnection2W` and Credential Manager SMB credentials. Needs 22. **Built**
    (2026-12-07), unverified on a real desktop: a share mounts as a mapped drive on the highest free letter, Disconnect
    cancels the server's mapped letters, refusals are typed by Win32 code (1219 is `SignedInAsAnother`, off-445 is
    `PortNotSupported`), and Remember and Forget share Windows' own Credential Manager entry with Explorer
    (`apps/desktop/src-tauri/src/network/DETAILS.md` § "Windows mounting via mapped drives"). Left: `SmbMountInfo` for a
    drive Explorer mapped (so the adopter and pane-open passes upgrade it too), and the mapped drive's Eject row
    (`WNetCancelConnection2W` through the eject seam).
46. [S] Windows. Small backend arms: `cmdr-nfs` identity (`GetComputerNameExW`, configurable uid/gid), `cmdr-adb`
    `adb.exe` discovery, special folders (`SHGetKnownFolderPath`), thread QoS (EcoQoS, not background mode), WinHTTP
    system proxy. Needs 8, 16. **Done** (2026-11-19), each arm behind its seam:
    - NFS identity (2026-11-18): `cmdr-nfs`' `dial/platform/windows.rs` asks as `nobody` with no groups, the machine
      name from `GetComputerNameExW(ComputerNameDnsHostname)`, and the app's `this_mac_identity` reads it through
      `NfsIdentity::of_this_process`; a place sets its own uid and gid in the add form, as on every OS.
    - `adb.exe`: the search (already `adb.exe` and `%LOCALAPPDATA%\Android\Sdk`) adds WinGet's and Scoop's per-user
      command folders (only folders the user or an admin controls: `docs/security.md` § "Helper tools"), and
      `adb start-server` runs with `CREATE_NO_WINDOW` (`cmdr-adb/src/server/platform/`), so a GUI Cmdr flashes no
      console window.
    - Special folders: the favorites seed reads the Desktop, Documents, and Downloads known folders (`dirs`, which calls
      `SHGetKnownFolderPath`), so OneDrive's folder backup and a moved folder seed right; the special-folder icon keys
      already classify both spellings.
    - Thread QoS: `cmdr_fs::thread_qos/platform/windows.rs`, `THREAD_PRIORITY_BELOW_NORMAL` plus EcoQoS (the
      execution-speed power throttle), ❌ never background mode.
    - System proxy: `cmdr-http` reads the user's Internet settings (`WinHttpGetIEProxyConfigForCurrentUser`) and walks
      WPAD, the setup script, then the manual proxy and bypass list; PACs run in WinHTTP's async resolver
      (`WinHttpGetProxyForUrlEx`, typed SOCKS and HTTPS answers) behind the shared PAC cache, and WPAD is discovered
      once per network in the background, both dropped on a network change (`crates/cmdr-http/DETAILS.md` § "The Windows
      answer").
    - Verified on the builder: `docs/notes/windows-port/build-progress.md` (2026-11-19, task 46). Not verified: a real
      proxy, PAC server, or WPAD network configured in Windows' settings (the builder's stay untouched), Windows 11's
      EcoQoS read-back, and a WinGet / Scoop `adb` install. Left: the `cmdr-sftp` agent's Pageant support (§ "Windows
      build state").
47. [S] Windows. Native-crash capture (our own unhandled-exception filter and record, no minidump: why in
    `apps/desktop/src-tauri/src/crash_reporter/DETAILS.md` § Windows native crashes) and Windows-shaped crash cards in
    the api-server. Needs 23.
48. [XS] Windows. Done: WebView2 specifics (`mediaUrl` through `convertFileSrc`, the restated CSP, Roaming vs Local app
    dirs: `docs/tooling/instance-isolation.md` § "Data dir").
49. [S] Windows (taskbar progress is a win: Dock progress too). Shell integration: an "Open in Cmdr" Explorer verb,
    taskbar progress for long operations (`Window::set_progress_bar`), jump lists of recent folders. **Progress part
    done**: `shell_progress/` folds the write queue into one bar (Dock tile, taskbar button, Linux launcher entry), its
    Windows arm unit-tested on every host; real-machine checks are in task 55. **Explorer verb and jump list done**
    (`apps/desktop/src-tauri/src/shell_open/`): NSIS registry verbs on folders, drives, and folder backgrounds (under
    "Show more options" on Windows 11), a second launch handing off to the running Cmdr over a named pipe, and a jump
    list of Go to path's recents plus two tasks; pure parts unit-tested on every host, real-machine checklist in
    task 55. The MSIX's verb, in Windows 11's top-level menu too, is a COM `IExplorerCommand` handler
    (`crates/cmdr-explorer-command/`). Left: that entry for the NSIS install, which needs a signed sparse package.
50. [S] Windows, later (D3 step 3). `cmdr-update-trust` Authenticode check (`WinVerifyTrust` plus a pinned signer) for
    the signed direct download's updater artifact. Needs 33, 51.
51. [XS] Windows, David, later (D3 step 3). Azure Artifact Signing account and org validation for Rymdskottkärra AB,
    once Windows sales cover it; an agent writes the click-path. Then `signCommand` with OIDC `azure/login` in task 52's
    job and an Authenticode verify in `vet-update-archives`.
52. [M] Windows. Windows release build: a `windows-latest` job that builds once and packages twice, the MSIX (via
    Microsoft's `winapp` CLI) and the unsigned NSIS installer, plus the minisign `.sig` for the NSIS updater artifact in
    both signing modes and the `windows-x86_64` manifest row. Task 33's updater refuses any off-macOS signature without
    a `version:` field, so every row whose `File.SignsVersion()` is true is signed with
    `tauri signer sign --app-version <v>`: `release-finish` does (`signerArgs`), `windows-publish` does in `ci` mode,
    and `latest-json` refuses a `.sig` without it. `Validate` already holds the key to one the app reads
    (`windows-x86_64[-nsis]`, `linux-x86_64[-appimage]`). Also publish the advisory list as a release asset with its own
    `.sig` and write the optional top-level `securityAdvisories: { url, signature }` into `latest.json` (`latest.go`);
    without it Windows and Linux show no security notice (the update still installs). Once it's written, drop
    `securityAdvisories` from `NOT_WRITTEN_YET` in `crates/cmdr-update-manifest/src/tests.rs`
    (`scripts/release-assets/DETAILS.md` § Update payloads off macOS). Needs 6, 30.
    - **Ship no `Policies` keys inside the MSIX**: a packaged app reads the real policy hive through a merged view with
      the package's own keys, so a shipped key would mix into what admins set (Microsoft Learn's MSIX registry
      virtualization page, read 2026-11-18). Task 57 holds the read-only half.
    - **Wired, off by default** (2026-11-18): the manifest rows (NSIS as `windows-x86_64`, MSIX, the Windows Rust SBOM,
      task 53's Group Policy zip, and the signed advisory list), `ShippedOSes = [macos]` as the one switch (keyed by a
      `Since` version, prereleases skipping Windows), the `windows-build`, `windows-publish`, and `windows-attest` jobs
      as a leg that never holds or fails the macOS release (`scripts/release-assets/manifest/legs.go`), `vet-nsis`
      (stub, packed app, and uninstall entry), `securityAdvisories` in `latest.json`, a Windows-on dry run in CI, and
      `scripts/windows-package/` (MSIX via winapp, unsigned, from the unbundled exe so its updater stays off; no
      registry keys). `docs/guides/releasing.md` § Windows releases has the flow and David's steps (Partner Center
      account, the product identity into `apps/desktop/packaging/msix/identity.json`, copy review, the switch).
      `NOT_WRITTEN_YET` keeps `securityAdvisories` until the release that turns Windows on.
53. [S] Windows. Release vetting and distribution: `deny.toml` triple, third-party notices and SBOM, checksums for both
    packages, and a winget manifest for the NSIS installer. Needs 52.
    - **The Group Policy template**: attach `apps/desktop/packaging/group-policy/` to each release as one zip
      (`cmdr-group-policy-<version>.zip`, the folder's layout: two ADMX files plus `en-US/` with their ADMLs), as a
      manifest row with its checksum, and link the latest one from `/trust#windows-policy` once that section is public.
      The release reads the committed files (`desktop-group-policy-fresh` already holds them to `policies.json`).
    - **The winget manifest is in (53b, 2026-12-08)**: `windows-publish` writes the installer, locale, and version files
      for `Rymd.Cmdr` (`scripts/release-assets/winget.go`) as the `winget-manifest` artifact, so it runs only on a
      release that carries the Windows leg (`ShippedOSes`). Submitting is David's step (`docs/guides/releasing.md` § The
      winget manifest).
54. [S] Windows. E2E smoke on `windows-latest`: `tauri-plugin-playwright` over TCP, three-way helpers, a Windows fixture
    root, a small spec subset. Needs the app to run on Windows (34–36).
    - **The Rust half is in (2026-11-21)**: the Windows lane's `tests` job runs every member's suite on `windows-latest`
      against a shrink-only known-failures list (`scripts/windows-test-baseline/ci-known-failures.tsv`, 239 entries on
      2026-11-21), on every Rust-touching land, required like clippy again since 2026-12-09, once its flaky cells were
      fixed (`docs/tooling/ci.md` § Windows lane).
    - **The smoke is in (2026-12-08, PR #1804)**: `smoke.spec.ts` (list, navigate, copy, rename, delete to the Recycle
      Bin, the in-page menu bar, Quit with exit code 0) over loopback TCP, run by `apps/desktop/scripts/e2e-windows.sh`
      in `e2e-windows-lane.yml` on light and land runs that reach the app, outside `CI OK` until it's stable
      (`docs/tooling/ci.md` § Windows E2E smoke). Left: promote it into the gate, native failure screenshots, and more
      specs (`apps/desktop/test/e2e-playwright/DETAILS.md` § "The Windows arm").
55. [M] Windows. Windows QA pass on a real machine: an agent drives the checklist and fixes what it finds; David QAs
    look, feel, and timing-sensitive UI. Open from the first real-Windows check (2026-11-19,
    `docs/notes/windows-port/real-windows-check-2026-11-19.md`): the check's three low findings, now #1305 (the "Skip
    Mac-only hidden files" toggle on Windows, a decision), #1306 (the MCP bridge runs nothing), and #1307 (Settings slow
    under load). Fixed (2026-11-21, PR #1304): #1292 (the Copy dialog refused every local copy: the frontend expanded
    `~` against Tauri's native `homeDir()`) and #1291 (an Overwrite copy skipped silently: no file identity).
    - **Keyboard (from task 26; unit tests cover the data, these need the real OS)**:
      - What WebView2 reports for AltGr (`AltGraph`, `ctrlKey`, `altKey`) on German and Hungarian layouts, for
        LeftCtrl+LeftAlt+E, and for right Alt with empty modifiers (Multi-rename's `Alt+<letter>` would then need the
        left Alt).
      - The browser keys WebView2 keeps until task 67 (#1115) lands: `Shift+F5`, `Ctrl+F5`, `F5`, `F3`, `F7`, `Ctrl+R`,
        `Ctrl+J`, `Ctrl+G`, `Ctrl+Shift+G`, `Ctrl+Shift+C`, `Ctrl+Shift+P` (the menu spike's page opened WebView2's
        Print dialog on it), `Ctrl+0` / `Ctrl++` / `Ctrl+-`, and `Alt+←/→` reach Cmdr.
      - `F6` and `Shift+F6` (Move, Rename), `Ctrl+M`, and `Ctrl+Shift+M` in windowed hosting: if `F6` moves focus out,
        #1115 needs a per-key `IsBrowserAcceleratorKeyEnabled(FALSE)` for it. Also `Ctrl+PageUp/PageDown` and
        `Ctrl+Shift+PageUp/PageDown` (Chromium's tab keys).
      - `F11` toggles full screen (and WebView2's own `F11` stays off), and Escape leaves it.
      - `Alt+F4` closes the main window through the quit gate (work in flight holds it and asks), and File > Exit Cmdr
        does the same.
      - `Ctrl+Alt+→/←` (Next and Previous tab) on Intel graphics drivers, whose legacy control panel rotates the screen.
      - The bare `Ctrl+Shift` and `Alt+Shift` layout switches during `Ctrl+Shift+<key>` and `Alt+Shift+←/→`, on a
        machine with two layouts.
      - The global go-to-latest hotkey `Ctrl+Alt+Win+J` registers and isn't one of Windows' own; try `Win+Alt+J` as a
        simpler default there.
      - The menu bar (task 63; D5's bar is in-page, so no Win32 accelerator is in play): a lone Alt tap and F10 reach
        the page and focus the bar, without Windows' menu loop stalling IPC (`SC_KEYMENU`; a click on the panes still
        answers within a second); Alt+Space still opens the system menu; with the search dialog or Multi-rename open,
        `Alt+F` / `Alt+S` / `Alt+V` and `Alt+F` / `Alt+E` / `Alt+G` stay the dialog's and the bar doesn't open; with
        "Show menu bar" off, Alt and F10 show it until focus leaves.
      - The download toast's hotkey animation: its PC key caps read `Ctrl`, `Fn`, `Win`, and `Alt` where a Windows
        laptop has them.
      - With a text field focused, a menu CLICK on a file-moving command (File > Delete, Edit > Move here) runs, and the
        same command's key still doesn't (`routes/(main)/text-field-gate.ts`): task 63's in-page bar knows a click from
        a key (its step 9).
      - The browser demo for a Windows or Linux visitor: the search dialog's new query keeps `Ctrl+N`, which Chromium
        keeps from the page, because a fixed-key command can't be seeded (`lib/demo/browser-shortcuts.ts`). Task 63
        gives the demo the visitor's own bar (its step 11), which picks the demo-only key.
    - **Taskbar progress (from task 49; `apps/desktop/src-tauri/src/shell_progress/DETAILS.md` has the rules and a QA
      recipe)**:
      - A large copy shows a green bar on the main window's taskbar button, filling in whole percents, and the scan
        before it shows the marquee.
      - Pause (and a conflict dialog left open) turns it yellow; a failure left in the queue turns it red, full when
        nothing else runs; cancel and completion clear it within half a second.
      - With the main window hidden or minimized to the tray, nothing throws or logs a warning (`shell_progress`
        target), and the bar comes back on the button once the window shows.
      - After quitting with a failure still shown, no button keeps a stale bar (pinned taskbar icon included).
      - On Linux (whenever a Linux desktop is at hand, Ubuntu Dock or KDE): the bar appears at all, which needs Tauri's
        `<package name>.desktop` to match the installed `.desktop` file's name.
    - **"Open in Cmdr" and the jump list (from task 49)**: the checklist in
      `apps/desktop/src-tauri/src/shell_open/DETAILS.md` § "Windows checklist".
    - **Group Policy (from task 38; the schema check and the registry reads are covered, these need a real policy
      store)**. On a machine where changing local policy is fine (a VM or a fresh test box, ❌ not mami while it's
      shared):
      - Copy `rymd.admx`, `cmdr.admx`, and `en-US\` from `apps/desktop/packaging/group-policy/` into
        `C:\Windows\PolicyDefinitions` (the local store), open `gpedit.msc`, and find Administrative Templates › Rymd ›
        Cmdr under both Computer and User Configuration, each policy with its explain text, the "Highest version" text
        box, and the "Hosts" list. No "resource not found" or namespace warning when the editor opens.
      - Enable "Turn off usage stats" for the computer, run `gpupdate /force`, and
        `reg query HKLM\SOFTWARE\Policies\Rymd\Cmdr` shows `DisableUsageStats REG_DWORD 0x1`; a running Cmdr locks the
        setting within a second (the watch). Disable it: `0x0`, unlocked. Not configured: the value is gone.
      - "Allowed cloud AI hosts" with two entries writes `...\Rymd\Cmdr\AllowedCloudAIHosts` with values `1` and `2`,
        and Cmdr's Settings lists both hosts in its summary of what the organization manages. Disable it: whatever is
        left of the subkey reads as no restriction.
      - The same policy set to Enabled for the user and Disabled for the computer: the computer's wins.
      - Intune (needs a tenant): import `rymd.admx` + `rymd.adml`, then `cmdr.admx` + `cmdr.adml` (Devices ›
        Configuration › Import ADMX), both reach Available, and an "Imported Administrative templates" profile shows the
        Cmdr policies.
      - Remove the files from `PolicyDefinitions` and the test GPO's settings afterwards.
    - **WebView2 and data dirs (from task 48; unit tests cover the URL and dir rules, these need the real OS)**:
      - An image, a PDF, a Markdown document's local pictures, image search's thumbnails, and the bulk-rename review's
        previews all load over `http://cmdr-media.localhost/<token>`, with no CSP violation in the devtools console, and
        a PDF range request (scrolling a big PDF) answers `206`.
      - The data dir lands in `%APPDATA%\com.veszelovszki.cmdr` and the drive index in
        `%LOCALAPPDATA%\com.veszelovszki.cmdr\drive-index`; a `pnpm dev` build's in its `-dev` twins. Run
        `config_os_dirs_test` there too: it pins the dir model to the known folders `dirs` reads.
      - (Task 57 owns where MSIX redirects them.)
    - **First launch (verified on Windows 10 22H2 build 19045, mami, the debug `pnpm tauri build --debug` binary run in
      the signed-in console session by a one-off scheduled task, MCP over an SSH tunnel, 2026-11-18;
      `docs/notes/windows-port/build-progress.md` has the run)**:
      - [x] The main window opens with the menu bar, both panes, and the function-key bar, and "What's new" shows on a
            first launch. No panic, nothing in the Application event log.
      - [x] The first run opens `~` and `~/Downloads` (`C:/Users/<account>`), listed through `LocalWindowsVolume`.
      - [x] Up from `~` twice lands on the system drive's root and lists `C:\`; Enter on `Windows` lists `C:\Windows`
            (107 entries).
      - [x] Alive and idle (no CPU over 10 s) more than two minutes after the last action.
      - [x] The data dir is `%APPDATA%\com.veszelovszki.cmdr` and `drive-index`, `logs`, and `EBWebView` are under
            `%LOCALAPPDATA%\com.veszelovszki.cmdr`.
      - [x] Real arrow and Enter key presses (`SendKeys`) move the cursor and enter a folder; Go to `C:/` and the four
            favorites resolve to the root volume.
      - [ ] The breadcrumb at the root reads `C:\`: it shows nothing past the volume at `/` and `\Windows` one level
            down, where `~/Downloads` keeps its `/`.
      - [ ] A digit picks a favorite in the `Ctrl+D` menu (a `SendKeys` `2` left it open with nothing picked).

56. [S] Windows. MTP via `mtp-rs`'s WPD backend (D2): Windows device arrival and removal for phones, the 5–6-minute
    driver stall shown as a "the phone is busy" state with a timeout (a dropped future is safe, later calls queue behind
    it, and a delete can still finish after we gave up), and a QA pass on a real phone. Needs 5.
57. [S] Windows, partly David. Microsoft Store channel (D3 step 1): the company developer account and listing (David
    opens the account and reviews the listing copy), Store submission automated from the release pipeline, the Store
    build's own updater off, and a check of where MSIX redirects Cmdr's data and cache folders so the data dir, the
    drive index, and "Delete all Cmdr data" all find them. Needs 52.
    - **The Store build only reads policy keys, never writes them**: policies are the admin's, and a packaged app's
      registry view is merged and virtualized (Microsoft Learn's MSIX registry virtualization page, read 2026-11-18).
      Task 52 keeps `Policies` keys out of the package.
    - **Done without the account** (2026-11-24): the route and its sources
      (`docs/notes/windows-port/store-distribution.md`), the MSIX as a CI artifact (`windows-store-package.yml`), the
      `StorePackage` and `SideloadedPackage` install kinds (by the package's origin), the MSIX's own release switch
      (`StorePackageSince`), and the Windows triple in `deny.toml` and the notices (53a). Left: the account (#1348), the
      first submission by hand, `msstore` automation, and the data-dir virtualization fix (the note's § Capabilities).
58. [XS] Windows. The website's "Run anyway" download (D3 step 2): the unsigned NSIS installer on the download page with
    a short explainer of SmartScreen's "More info → Run anyway" step, next to the Store link. David reviews the copy.
    Needs 32, 52.

Added after the list was numbered, so it carries the next free number (a separate list, so a Markdown formatter keeps
its start number):

67. [XS] Windows. WebView2's browser keys off in every window (#1115, David's decision of 2026-11-12). Not in the tree
    yet (checked 2026-11-18: nothing in `apps/desktop/src-tauri/` sets `AreBrowserAcceleratorKeysEnabled`, and Tauri
    2.12.5 doesn't expose it; tauri-apps/tauri#16397, which adds `browserAcceleratorKeys`, is still open). The menu
    spike showed the cost: `Ctrl+Shift+P`, which the spike's page didn't claim, opened WebView2's Print dialog. In the
    main window the page's `preventDefault` on a bound key wins (the spike measured that for `F5`, `Ctrl+R`, and
    `Alt+←`), so the exposure is any window or state that doesn't claim a key: Settings, the viewer, a text field, a
    gated command.
    - Scope: a new `on_webview_ready` hook on the `cmdr-platform` plugin (`platform_plugin` in
      `apps/desktop/src-tauri/src/tauri_builder.rs`, which reaches every webview, the JS-created ones too) runs a
      `#[cfg(windows)]` `with_webview` that casts the core's settings to `ICoreWebView2Settings3` and calls
      `SetAreBrowserAcceleratorKeysEnabled(false)`, as the menu spike's `set_browser_keys` did
      (`git show c15f567151:tools/menu-spike/src/win.rs`). Use #16397's config field instead if it has shipped.
    - Landmines: the setting applies from the next navigation, so the first page of each window must be covered (set it
      before the first load, or check that it holds on the first page); `F6`, `Shift+F6`, `Ctrl+M`, and `Ctrl+Shift+M`
      may sit outside the global switch (#1115's comment), which then needs the per-key
      `IsBrowserAcceleratorKeyEnabled(FALSE)` in an `AcceleratorKeyPressed` handler (the spike's `install` shows the
      handler's wiring).
    - Tests: a Rust test can't reach WebView2; the check is the real machine (mami or a laptop).
    - Done when: #1115's list (`F5`, `Ctrl+R`, `Ctrl+F`, `Ctrl+P`, `Ctrl+Shift+P`, `Ctrl+J`, `Ctrl+G`, `Shift+F5`,
      `Ctrl+F5`, `Alt+←/→`, `F7`) does only what Cmdr binds, and nothing where it binds nothing, in the main window,
      Settings, and the viewer. Needs the app running on Windows (done).
    - **Built** (2026-11-18): `platform::prepare_webview`, called from the `cmdr-platform` plugin's `on_webview_ready`,
      turns the switch off in every webview (`apps/desktop/src-tauri/DETAILS.md` § Every webview's native setup).
      Clippy-clean for `x86_64-pc-windows-gnu` (the Mac cross-check). Not yet run on a signed-in Windows desktop: the
      done-when keys, the first page of each window, and `F6` stay on task 55's keyboard list.

### Phase 7: native feel

Phases 1–6 make Cmdr run correctly on Windows. This phase makes it feel like a Windows app, which is the goal David set
on 2026-11-11: not "a macOS app ported to Windows" and not a "cross-platform app" (a spork: good at everything, great at
nothing), but native controls, native conventions, native words and keys, and every macOS goodie in its Windows form
(`docs/design-principles.md` § "Platform-native, not generic"). Tasks 26 (keymap) and 27 (copy) serve the same goal.
None of it blocks a first Windows alpha; all of it is expected before Windows is called done.

Linux rides along as a decision, not as leftover: each task below states what Linux does for that aspect (follows macOS,
follows Windows, splits by desktop, or its own way), so the Linux version can grow into it without rework. The Linux
choices, checked against the GNOME and KDE guidelines in task 59 (2026-11-18; sources, dates, and what stayed
unverified: `docs/notes/windows-port/platform-conventions.md`):

- **Shortcuts**: Windows (Ctrl-based), minus what GNOME and KDE reserve (task 26's per-desktop survey). GNOME's HIG also
  keeps Alt+letter for access keys, which task 61 gives every Linux desktop.
- **Window chrome**: Windows (native decorations, already decided).
- **Paths, Trash, permissions**: macOS (POSIX).
- **Dialog button order**: splits by desktop, GNOME like macOS (its HIG) and KDE like Windows (Qt's `KdeLayout`; the KDE
  HIG is silent). Other desktops follow GNOME, since most are GTK-based.
- **Control styling**: its own, one neutral theme following the system accent and dark mode.
- **Words**: its own, desktop-specific where GNOME and KDE differ.
- **Screen reader**: its own (Orca, which the KDE HIG names), on the same ARIA groundwork.
- **Menu model**: splits by desktop (D5, task 63): KDE and other desktops follow Windows (an in-window bar), GNOME gets
  its HIG's primary menu.

59. [S] Win. Done: platform conventions as data, `PlatformConventions` (`apps/desktop/src/lib/platform/DETAILS.md` §
    Conventions; evidence `docs/notes/windows-port/platform-conventions.md`).
60. [M] Windows. A Windows theme for the `lib/ui` primitives, following Fluent 2: buttons, dropdowns, checkboxes,
    switches, text fields, scrollbars, focus visuals, and tooltips, as tokens keyed on the platform so components stay
    one implementation. Menus (the bar, its flyouts, and the context menus) are task 63's step 3, which sets the token
    shape and the source rule this task follows: WinUI's own theme resources (`microsoft/microsoft-ui-xaml`,
    `controls/dev/CommonStyles/*_themeresources.xaml`), matched precisely, one look on Windows 10 and 11 (D5). David
    reviews the design. Linux: its own neutral theme, same token set. Needs 59.
    - **Built** (2026-11-18), awaiting David's design review: the control look tokens in `app-controls*.css`
      (`apps/desktop/src/DETAILS.md` § Control look tokens), covering buttons, text fields, checkboxes, switches, radio
      buttons, sliders, progress bars, the select and combobox, tooltips, `ModalDialog`'s chrome, focus rings, and
      scrollbars, light, dark, and contrast themes. macOS and Linux keep the house look, proven unchanged by a
      catalog-wide computed-style diff. Sources, the gaps CSS can't close (the accent shade ramp, the select's chevron,
      WinUI's control animations, overlay scrollbars), and what stays house-styled:
      `docs/notes/windows-port/control-look-tokens.md`. Left for later: Linux's neutral theme (Linux keeps the house
      look until then). The accent's `Dark1` / `Light2` shades arrived with task 40 (`--color-accent-fill`).
61. [S] Windows. Done: dialog conventions inside `ModalDialog` (`apps/desktop/src/lib/ui/DETAILS.md` § Platform
    conventions, with the per-dialog Return table).
62. [S] Windows. Typography and motion: Segoe UI Variable through the system font stack, the Windows type ramp, Windows
    animation curves and durations, and the system's animation setting. Linux: follows the desktop's font and
    reduced-motion settings. Needs 40.
    - **Built** (2026-11-19), awaiting David's design review: `apps/desktop/src/app-type-motion-windows.css`
      (`apps/desktop/src/DETAILS.md` § Typography and motion). The Windows look's `--font-system` is
      `'Segoe UI Variable Text', 'Segoe UI'` (Chromium resolves only the variable font's named instances), read by
      `html, body` so inherited text follows; `--font-size-lg` takes the ramp's BodyLarge 18 (12, 14, and 20 were
      already Caption, Body, and Subtitle); `--transition-fast` / `-base` are WinUI's 83 ms `BrushTransition`, `-slow`
      250 ms on the fast-out-slow-in curve. Windows' Animation effects and Linux's reduced-animation settings reach the
      page as `prefers-reduced-motion` with no backend reader; Linux keeps the house stack's `system-ui`. macOS and
      Linux unchanged: 0 differing pixels across the demo's Mac shots. Unverified until a real Windows run: that
      WebView2 resolves the font name, and the reduced-motion mapping. Gaps: optical size (every size draws the Text
      cut) and WinUI's theme animations; Windows text scale is WebView2's own zoom (task 40). Evidence:
      `docs/notes/windows-port/type-and-motion.md`.
63. [L] Windows and Linux. The menu model (D5). **Built** (steps 1–12): off macOS the page draws the menus from
    `cmdr-menu`'s data, an in-window bar on Windows, KDE, and other Linux (`windowMenuBar`), a "Main menu" button on
    GNOME (`primaryMenu`), the "Show menu bar" setting, Alt and F10, access-key underlines, the in-page right-click
    menus on Windows, and `tools/menu-spike/` deleted (its source: `git show c15f567151:tools/menu-spike/README.md`).
    Shape: `crates/cmdr-menu/DETAILS.md`, `apps/desktop/src-tauri/src/menu/DETAILS.md`,
    `apps/desktop/src/lib/ui/DETAILS.md`, and `apps/desktop/src/routes/(main)/DETAILS.md`; evidence:
    `docs/notes/windows-port/menu-model.md`, `menu-spike.md`, and `menu-look-tokens.md`.
    - **Open**: (1) the real-Windows check of the bar, Alt and F10, `SC_KEYMENU`, the in-page context menus, and the
      hidden bar (task 55's menu entry); (2) David's design review of the Fluent look against Notepad and File Explorer;
      (3) the demo remainder (step 11, below); (4) the Windows and Linux bars captured per language (#1638's step 4; the
      per-OS titles themselves are in every catalog, 2026-12-08).
    - **Step 11, the demo's open item**: the desktop draws the bar in the page, so the demo should answer that bar's
      commands from the WASM engine and drop its own strip for a Windows or Linux visitor: `get_menu_bar`,
      `get_viewer_menu_bar`, and `pick_menu_bar_item` answered from `DemoMenuBar` in `lib/demo/answers.ts` (today
      `getMenuBar` answers an empty bar) and taken off `coverage.ts`'s `IN_PAGE_MENUS`, plus a `menu-bar-changed` emit;
      the demo's own strip (`lib/demo/menu-bar.svelte.ts`) kept for a macOS visitor only; the demo's menu tests and
      `smoke.mjs` moved onto the app's bar. The macOS demo stays as is.
    - **Step 11, Windows paths for a Windows visitor** (not started, David's call): paths stay POSIX for every visitor
      today. Windows paths would take the demo volume rooted at `C:/` with the tree under `C:/Users/you`
      (`cmdr-listing-wasm`'s `tree.rs`, `lib/demo/demo-tree.ts`), `demoPath`'s `~` expansion against the new home,
      `getNameRules` answering Windows' rules for that visitor, Copy path in Windows spelling, and the volume answers
      and the website suite's path assertions per visitor. Landmine: a Windows visitor's frontend already reads today's
      POSIX paths in Windows flavor (`hostPathFlavor`), and no test pins which grammar helper a POSIX path survives.
    - QA: task 55 (keys), task 64 and David (Narrator, NVDA, JAWS, and Orca read the bar and the menus as menus; high
      contrast).
64. [M] Windows. Screen reader parity: a JAWS, NVDA, and Narrator pass (task 59's `screenReaders`) over the main flows
    (panes, dialogs, Settings, the viewer, operations in progress), fixing what the ARIA work for VoiceOver doesn't
    carry through WebView2 and UI Automation, plus the Windows contrast themes (`forced-colors`). The menus arrive with
    their roles and `forced-colors` styles from task 63 (its steps 3 and 4); this pass checks them with each reader
    rather than building them, and David runs the high-contrast and Narrator part himself. The findings become part of
    task 55's checklist. Linux: the same pass with Orca, later.
    - **Code side done** (2026-12-08): contrast-theme styles for the panes, tabs, lines, dots, segmented controls, and
      Settings' current section (`apps/desktop/src/DETAILS.md` § Contrast themes), and the progress dialog's spoken
      phases and quarters. Left: David's pass, `docs/notes/windows-port/screen-reader-and-contrast-checklist.md`.
65. [S] Windows. System surfaces: native file pickers, toast notifications under Cmdr's app identity, a dark title bar
    in dark mode, and Mica or another system backdrop on Windows 11. Linux: portals for pickers and notifications. Needs
    52 for the app identity.
    - **Windows status** (2026-12-08): pickers are the Common Item Dialog already (`tauri-plugin-dialog` through
      `vendor/rfd`'s `win_cid` backend). The dark title bar is tao's (`DWMWA_USE_IMMERSIVE_DARK_MODE`), following
      `setTheme` and, on System, `WM_SETTINGCHANGE` live. The AppUserModelID and toasts:
      `apps/desktop/src-tauri/src/platform/windows_app_identity.rs`. Mica is on for the glass child windows on Windows
      11 (`MICA_BACKDROP`, `apps/desktop/src-tauri/src/platform/windows/mod.rs`), over Mica-tuned tokens
      (`apps/desktop/src/DETAILS.md` § Glass material, 2026-12-09). Left: David's look at it on a real Windows 11
      desktop, and the real-desktop QA pass.
66. [S] Windows, David. A native-feel checklist for task 55: per surface, what "native" means on Windows with reference
    screenshots from Windows' own apps, so the QA pass has something to check against. An agent drafts it; David owns
    it. **Drafted** (2026-12-08): `docs/notes/windows-port/native-feel-checklist.md`, each line marked built, missing,
    or unknown. Left: David's review, the reference screenshots, and the decisions it lists (Explorer's Ctrl+Z,
    Ctrl+Shift+N, Alt+Enter, and drag modifiers).

### Later, not in the first Windows release

- OCR via `Windows.Media.Ocr`, CLIP on ONNX Runtime + DirectML.
- Explorer shell-extension verbs in Cmdr's own context menu (`IContextMenu`), preview handlers, ARM64 builds.
