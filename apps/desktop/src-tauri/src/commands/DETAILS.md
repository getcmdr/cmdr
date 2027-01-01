# Commands module: details

Per-file function inventory and decision rationale. `CLAUDE.md` holds the must-knows.

## File inventory

- **`mod.rs`**: re-exports. `eject` is gated behind `#[cfg(any(target_os = "macos", target_os = "linux"))]` until it
  gets a Windows arm; every other module compiles everywhere. `commands/volumes.rs` serves every OS over the `volumes`
  seam: `crates/cmdr-volumes/src/discovery/DETAILS.md` § "The seam".
- **`file_system/`**: directory module split by operation type. `mod.rs` has `expand_tilde()`, re-exports, tests.
  `listing.rs`: streaming + virtual-scroll listing (its start announces the folder to the write engine:
  `operations_host::announce_folder_listed`), `find_first_fuzzy_match` (type-to-jump),
  benchmarking, `get_brief_column_text_widths` (per-column widest-filename text widths for Brief mode). The guarded
  row commands (`resort_listing`, `set_listing_include_hidden`, `get_selection_snapshot`) delegate to the
  listing subsystem; their committed-revision contract is `crates/cmdr-listing/DETAILS.md` § "Diff event coalescing".
  `refresh_listing` takes a `force` flag. Unforced (the post-write top-ups: transfer, rename, mkdir) it short-circuits on fully-covered
  listings (`Volume::listing_watch_coverage(path) == WatchCoverage::EveryWriter`), because the cache is kept fresh by
  `notify_mutation` and a redundant full re-read after every transfer (the FE's `refreshPanesAfterTransfer`) wedges slow
  volumes (MTP 17 s + USB session collision). Forced (⌘R and the MCP `refresh` tool) it always re-reads: `EveryWriter`
  is a claim about the volume's own writes, so on SMB a cached answer to "re-read this" would be a lie. Logs at debug
  `target: "refresh_listing"` on short-circuit. The FE skips the top-up entirely where nothing changed: a cancel that
  processed no file re-reads no source folder (a local re-read is a full listing, 6 s at 200,000 entries, #1978).
  `write_ops.rs`: create, copy, move, delete, trash, scan preview, conflict resolution, synthetic diff helpers.
  `attributes.rs`: Change attributes: the dialog's read (`get_attributes_summary`, `cancel_attributes_summary`) and the
  start (`change_attributes`, a pass-through to `Operations::start_change_attributes`; the wire request becomes the
  engine's change in `crates/cmdr-operations/src/attributes_request.rs`).
  `move_rename_probe.rs`: `local_move_is_rename`, the Move dialog's "does this move within the local disk rename?" (#1949), a pass-through to `cmdr_operations`'s `rename_probe.rs` under a 2 s timeout and a `BlockingBudget`; any doubt answers `false`.
  `operations.rs`: the operation manager (list, cancel, pause, resume, reorder, dismiss, retry) and the transfer tree
  (`get_transfer_tree_view`, `release_transfer_tree`), mirroring the frontend's `tauri-commands/operations.ts`.
  `volume_copy.rs`: cross-volume copy/move/compress/scan. The three transfer commands are pass-throughs that build the
  `TauriEventSink` and hand everything to `Operations::start_volume_{copy, move, compress}`, which own the volume
  + destination-path resolution and the archive forks so a backend caller reaches the same routing
  (`crates/cmdr-operations/DETAILS.md` § "Routing a transfer"). `scan_volume_for_conflicts` is itself a thin
  wrapper around `Operations::scan_volume_for_conflicts_within` (`conflict_preflight.rs`), which owns the whole
  budgeted pre-flight check (`VolumeScanError`, `SourceItemInput`, the source-stat/self-collision machinery):
  `crates/cmdr-operations/DETAILS.md` § "The pre-flight conflict check".
  `extract.rs`: `extract_archive` starts the extract of one whole archive, and `examine_archive` looks inside one for the
  dialog, both pass-throughs (`crates/cmdr-operations/DETAILS.md` § "Extracting a whole archive"). The look answers
  `unknown` at 10 s and reads on, so the extract finds the archive parsed; two reads at most run at once, abandoned ones
  included, and past them the answer is `unknown` right away. `stat.rs`:
  `stat_paths_kinds(paths) -> TimedOut<Vec<Option<bool>>>`, a batched top-level "is this a directory?" probe for the
  drag-and-drop transfer path (`Some(true)` = dir, `Some(false)` = file, `None` = unknown / non-local / vanished). One
  `spawn_blocking` under the read timeout, never a subtree walk (a link reads as a link; `link_target_is_dir(volume_id,
  path) -> bool` FOLLOWS one, under a 2 s bound and for local volumes only: Enter's look at a link the listing left
  unfollowed, `crates/cmdr-local/DETAILS.md` § "Following a link"); per-item failures map to `None` so a virtual MTP/SMB
  path on the pasteboard can't poison the batch. The pure `stat_paths_kinds_blocking` helper is reused by
  `clipboard.rs::read_clipboard_files`. `drag.rs`: native drag, self-drag overlay (see "Drag session locality" below).
  `e2e_support.rs`: feature-gated E2E/debug commands. `path_checks.rs` holds the path limits and the existence probes: `path_exists` means these exact bytes; its twin `destination_exists` (the transfer and compress dialogs) also counts a name the volume holds in another Unicode spelling (`cmdr_operations::held_in_another_spelling`, one parent listing only after an exact miss of a non-ASCII name on a byte-exact volume), because the write lands on that entry, and, on a mounted share or a USB stick, a name the folder lists while no lookup finds it (`cmdr_local::TwinNames`), because the write refuses it. `free_archive_path` asks the same of `w.zip`, `w (1).zip`, … for the name the Compress dialog suggests (`cmdr_fs::numbered_names`), 100 at most, all within one 10 s deadline. All run detached (`deadline::timeout_detached_typed`) and are session-aware: a remote volume whose session
  drops returns an immediate `false`, so it re-checks `connection_state()` and reports `timedOut: true` unless the
  session is still live, and a transient blip can't evict the user from a network folder. An id nothing registered but
  something still names answers `timedOut: true` too, never a confident `false`: a phone its device provider lists but
  nobody dialed, or a saved SFTP / WebDAV server nobody connected (`cmdr_network::server_places::place_root`). On a volume `std::fs`
  reaches (`local_path()`), both stat it themselves (`path_checks.rs::local_exists`): only `NotFound` / `NotADirectory` is a
  "no", and any other error (EIO, ETIMEDOUT, EACCES from a struggling FUSE daemon like pCloud's) is `timedOut: true`,
  ❌ never a `false` that walks a pane off the drive. Every other volume is asked `Volume::presence`: only `Absent`
  (a `NotFound`) is a "no", and `Unknown` (a refusal, a locked archive, a dropped session) is `timedOut: true` (#1018: a
  share folder the account may not read once read as deleted). `Volume::exists` keeps folding "couldn't tell" into
  `false` for the copy/move conflict checks. `TimedOut<T>`'s TS twin lives in
  `#lib/tauri-commands/ipc-types.ts`; every typed error enum's twin is generated into `#lib/ipc/bindings.ts`.
- **`volumes.rs`** (macOS): `list_volumes`, `get_default_volume_id`, `get_volume_space`, `resolve_path_volume`
  (statfs-based, no volume enumeration), `resolve_location`. The latter two share one `resolve_path_to_volume` body
  in `location/path_volume.rs` (protocol dispatch for `mtp://` / `smb://` plus the local `statfs` branch), so a virtual path resolves the same way
  for both; `resolve_path_volume` returns the `VolumeInfo`, `resolve_location` maps it to a `Location` (`volume_id` +
  the input path, a `~/…` one made absolute: a pane checks its path against its volume's root as text, and `~/…` is
  under no root). `resolve_location` is the canonical path→volume resolver for navigation edges: the `Location` type
  lives in `crate::location` (shared across all three platform backends) and is the specta-export vehicle that lands
  `Location` + `ResolveLocationResult` in `bindings.ts`. The frontend wraps it as `resolveLocation`
  (`#lib/tauri-commands/storage.ts`, with the outer FE timeout layer) and
  `lib/file-explorer/navigation/resolve-location.ts` maps it to a typed `{ ok }` outcome. Calling
  `resolve_path_volume_fast` alone would return `None` for `smb://` / `mtp://` paths, so don't bypass the shared body.
- **`mtp.rs`**: the MTP on/off switch, the dial (`connect_mtp_device`), and the ptpcamerad workaround text. Browsing
  and file operations go through `MtpVolume`, and the device list reaches the frontend as volumes.
- **`sftp.rs`**: the SFTP surface minus connecting (that's `servers.rs`, below) and minus editing a saved entry
  without connecting (`servers.rs`'s `update_saved_server` calls `sftp_volume_wiring::save_without_connecting`
  directly now): `approve_sftp_host_key` / `forget_sftp_host_key` / `list_trusted_sftp_host_keys`,
  `save_sftp_credentials` (keyed `host:port` + username, on a blocking task because the Keychain can prompt; its
  `has` / `delete` siblings are crate-internal, reached through `servers.rs`'s `has_server_secret` /
  `forget_server_secret`), and `get_known_sftp_servers`. Cancelling, disconnecting, and forgetting are `servers.rs`'s
  protocol-agnostic `cancel_server_connect` / `disconnect_place` / `forget_server`. ❗ There is
  deliberately no command that returns a stored secret. The flow behind the commands is `cmdr_network::sftp_volume_wiring`;
  the frontend contract is `crates/cmdr-sftp/DETAILS.md` § "Connecting from the frontend".
  - ❗ **Reconnecting an SFTP volume, and asking what a sign-in would want, both go through `volume_sign_in.rs`**:
    `reconnect_volume`, `reconnect_volume_with_credentials`, `remember_volume_sign_in` (files a sign-in that already
    connected, without dialing, #603), and `get_volume_sign_in_state`. All four are
    backend-neutral: they delegate to a `Volume` trait method on whatever is registered, so no backend owns a copy.
  - ❗ **The connect outcome (`ServerConnectOutcome`, below) carries no rung**, and nothing about a later sign-in: the
    rung is a fact about that dial, and what a sign-in would ask for is decided per dial too, so it is a query
    (`get_sftp_unattended_reconnect`), not a payload.
  - ❗ **`cancel_server_connect` takes the CALLER's own `attempt_id`, made before the connect call.** The connect command
    doesn't answer for up to 30 s, so an id it returned would be useless for arming a cancel button. The table behind
    it: `crates/cmdr-network/DETAILS.md` § "The attempt table, and why the id is the caller's".
- **`webdav.rs`**: the WebDAV surface minus connecting and minus editing without connecting, shaped like `sftp.rs`
  with certificate pins for host keys: `approve_webdav_certificate` (pins the fingerprint the connect's
  `needs_certificate_approval` showed, with no second handshake) / `forget_webdav_certificate` /
  `list_trusted_webdav_certificates`, `save_webdav_credentials` (keyed `scheme://host:port` + username; `has` / `delete` are
  crate-internal, like SFTP's), `get_known_webdav_servers`, and `get_webdav_unattended_reconnect`. Same rules as SFTP: the `attempt_id` is the caller's, reconnect and sign-in go
  through `volume_sign_in.rs`, and no command returns a stored secret. The flow is `cmdr_network::webdav_volume_wiring`; the
  contract is `crates/cmdr-webdav/DETAILS.md` § "Connecting from the frontend".
- **`s3.rs`**: the S3 surface the facade has no reason to widen: the ACCOUNT's secret (`save` / `has` / `delete`, keyed
  `s3+<scheme>://<host>:<port>` + the access key id, shared by every bucket under the key), `get_known_s3_places` (each
  saved place with its provider, which an edit sheet resends), `get_s3_unattended_reconnect`, and
  `get_s3_bucket_versioning` (the delete dialog's versions note; detached past its 10 s deadline so a late answer still
  fills the volume's cache, `null` on every unknown). Connecting, saving,
  pinning, and forgetting all go through `servers.rs`. The flow is `cmdr_network::s3_volume_wiring`.
- **`servers.rs`**: the protocol-agnostic server family, a FACADE over the three above. The Servers list, the switcher, the
  sign-in sheet, and the pane banner speak about servers rather than about SFTP, WebDAV, and SMB, so this is the
  surface they call: `list_saved_servers` (the union of the two saved-server stores plus SMB hosts from
  `known_shares.rs` and `manual_servers.rs`), `connect_saved_place`, `connect_server`, `cancel_server_connect`,
  `disconnect_place`, `set_place_pinned`, `set_place_auto_reconnect`, `forget_server`, `forget_server_secret`,
  `update_saved_server`, and `saved_server_id` (the id a save is found by, from the same id funnel the listing uses:
  ❌ never by comparing a typed address with the listed one, which the stores normalize). Every core under
  these commands (the listing, the saves and edits, the dial, and how one ended: `ServerConnectOutcome`,
  `SavedPlaceRefusal`; the other wire types are `cmdr-saved-servers`') lives
  in `saved_servers/` (`apps/desktop/src-tauri/src/saved_servers/CLAUDE.md`), below `commands` so Ask Cmdr reads and saves through the same
  functions; this file re-exports what the wire needs.
  - `list_saved_servers` names an SFTP or WebDAV account by its label and publishes `name_source: fallback` when
    nobody named it, so the edit sheet can open an empty name field with the label as its placeholder, and nothing on
    the frontend derives one (`crates/cmdr-network/DETAILS.md` § "An unnamed server's label, and names that only repeat the
    address").
  - ❗ **`ServerConnectOutcome` is the SUPERSET** of the two per-protocol enums, so a sign-in UI branches once instead
    of twice. `auth_method_unsupported` stays its own outcome rather than collapsing into `authentication_rejected`: an
    NTLM-only server never judged the password, so "check your password" is the wrong fix to put in front of someone.
    Every refused SFTP sign-in is `needs_ssh_sign_in`, with the form to ask with and the reason: an absent place has no
    volume for `get_volume_sign_in_state` to ask. `sign_in_to_sftp_volume` (`sftp.rs`) answers a registered volume the
    same way. `crates/cmdr-sftp/DETAILS.md` § "The auth ladder".
  - ❗ **`connect_saved_place` refuses a REGISTERED id** (`SavedPlaceRefusal::AlreadyConnected`). Re-dialing would
    register a second volume under the same id; a session that dropped is mended by
    `volume_sign_in.rs::reconnect_volume_with_credentials`, which is what enforces the read-only username rule and the
    never-seeds rule. Neither refusal is something a person did, which is why they are an `Err` rather than an outcome:
    the frontend reads either as a `saved` row that went stale and moves on (reload or close), ❌ never a sentence
    (`apps/desktop/src/lib/servers/DETAILS.md` § The three arms).
  - ❗ **Both commands are thin over `saved_servers/`**, below `commands` so Ask Cmdr's `connect_volume` dials through
    the same core: one flight per place (`crates/cmdr-network/src/dial_flights.rs`), since the registered-id refusal can't guard the
    30 s a dial is out, so a second caller joins the first dial instead of starting one. `cancel_server_connect` asks
    the flights first; the backends only ever see the flight's own attempt id. `ServerConnectOutcome` and
    `SavedPlaceRefusal` live there too, re-exported here. Rules: the "Dialing a saved place" entry of
    `crates/cmdr-network/DETAILS.md`.
  - ❗ **An SMB host's identity is where it dials, address AND port**: `crates/cmdr-network/DETAILS.md` § "SMB hosts in the
    listing".
  - `eject_and_update_saved_smb_host` is `update_saved_smb_host` for the sheet's "Eject and save": the same id and
    fields plus the sheet's attempt id, which `cancel_server_connect` calls off. Both share `saved_servers::smb_hosts::plan_edit`, so
    they can't read one edit two ways (`docs/notes/server-address-move.md` § "SMB: a pending move").
  - ❗ **`update_saved_smb_host` and `forget_saved_smb_host` take the listing's id and nothing else**: they rebuild the
    same host groups (`smb_hosts::smb_host_group`) and act on the one with that id, so an edit or a Forget can only
    land on the row it was raised on, and Forget drops exactly the store rows that row showed
    (`known_shares::forget_rows`). ❌ Don't add an address or name parameter "for convenience": a second key is how a
    lookup ends up resolving to a different host than the row.
  - ❗ **`forget_server` drops the SESSION too**, unregisters the volume, and emits `VolumeUnmounted` BEFORE
    `volumes-changed`. A forgotten server is gone: leaving its session up would keep a switcher row no store knows about
    and no second "Forget" can reach, and the pane consumer needs the redirect to land ahead of the row's removal, or it
    is left standing on a volume nothing can name. A tab on a forgotten server becomes a home tab.
  - `disconnect_place` emits `VolumeUnmounted` as well, so a pane goes home rather than failing every listing against a
    registry that stopped answering. ❌ No ordering rule there: the ROW survives a disconnect (it becomes `saved`), so
    the consumer has nothing to race. ❌ And no new "you disconnected" pane state: a `saved` row dials on activation.
  - `update_saved_server` takes a `ServerTarget`, the same shape the add sheet collects, because an edit and an add
    differ only in whether the fields arrived prefilled. It carries no PIN: `set_place_pinned` is the one writer that
    moves one, because the stores' `remember` deliberately preserves a stored pin on every replace.
    `set_place_auto_reconnect` is the row menus' narrow writer for the one switch a checkbox flips, so a menu's stale
    snapshot can't overwrite a sheet edit; it moves the store and a connected volume's live switch through each
    wiring's `apply_auto_reconnect`, and `list_saved_servers` publishes the value (`auto_reconnect`, `None` for SMB). Its
    `editing` argument is the id of the saved place the edit sheet opened on (`None` for "Add anyway"), and
    `saved_servers/saves.rs` takes it from there: no id builds the `KnownSftpServer` / `KnownWebdavServer` and calls
    `*_volume_wiring::save_without_connecting` directly (there is no per-protocol command behind it any more); an id
    saves in place when the address is the same, else MOVES the server to the new one (`server_move.rs`). It answers a
    typed `SavedServerOutcome` (`crates/cmdr-saved-servers/src/server_fields.rs`), and a refusal writes nothing:
    `start_folder_outside_root` (connected or not), for a connected place, whose edit applies live, `root_not_found`,
    `start_folder_not_found`, and `unreachable` (`crates/cmdr-network/DETAILS.md` § "Editing a connected place"), and for a move
    `address_taken`, `secret_not_moved`, and `account_changed`. An id nothing is saved under any more answers
    `unreachable`, ❌ never a quiet re-save. All three commands are `async`, because a live edit asks the server.
  - ❗ **A saved edit republishes the volume list, whatever it changed** (`update_saved_server` requests
    `volumes-changed` on `Saved`). The rows carry each place's label and landing, and neither an unconnected place's
    edit nor a start-folder-only one moves anything in the registry that would announce it. The Servers list re-lists
    from `list_saved_servers` on the same broadcast, which is how it learns an edit landed.
  - ❗ **A start folder outside the remote root is a typed refusal on both writers a person types into.**
    `update_saved_server` answers `start_folder_outside_root`, and `connect_server` answers
    `ServerConnectOutcome::StartFolderOutsideRoot` BEFORE dialing, so nothing is registered or saved. Landing the pane
    somewhere else instead would hide the typo. The rule itself: `crates/cmdr-network/DETAILS.md` § "The start folder, and what a
    connect carries beside its params".
  - **This family is where a NEW backend plugs in**, and that is why it exists as a facade over correct, tested
    per-protocol enums rather than as a rewrite of them: one more `ServerTarget` arm, one more saved-server store, and
    whatever outcomes the protocol adds to the superset. The frontend then branches once, in a `switch` it already has.
    S3 plugged in that way: its account is an endpoint plus an access key, its places are buckets (plus the account root),
    and its sign-in is `SignInShape::AccessKeys`. The listing groups an account's places under ONE `SavedServer` whose
    id is the account root's place id, the SMB host → shares shape (`crates/cmdr-network/src/saved_listing/s3_accounts.rs`); every per-place command
    takes the place's own volume id. Its outcomes add `access_denied`, `bucket_list_refused`, `bucket_not_found`,
    `region_mismatch`, `clock_skewed`, and `not_an_s3_endpoint`, with a wrong secret reusing `authentication_rejected`.
- **`volume_sign_in.rs`**: the backend-neutral sign-in commands, one per `Volume` trait method: in-place reconnect
  (`reconnect_volume`: backend single-flighted via `Volume::attempt_reconnect`; `reconnect_volume_with_credentials`:
  the "Sign in" path after an auth-failure reconnect give-up, via `Volume::reconnect_with_credentials`), filing a
  sign-in that already connected (`remember_volume_sign_in`, via `Volume::remember_sign_in`, the sheet's "Try again"
  after a refused save, #603), and what FORM a sign-in takes (`get_volume_sign_in_state`, via
  `Volume::sign_in_prompt`, a `SignInShape` tagged on `kind`, read live when a banner renders, ❌ never carried on a
  connect result and ❌ never derived from the protocol or the sheet's mode; an unregistered id and a backend with no
  story of its own both answer `password`, the safe way to be wrong, and a share answers `username_password` because
  the share is the identity and the account is a field on it). Real on every OS.
- **`network.rs`**: SMB/network shares: discovery, share listing (the memory-only account ladder is
  `crates/cmdr-network/src/smb_account_ladder.rs`), keychain, mounting (with no credentials sent, `mount_network_share` signs in
  through `crates/cmdr-network/src/share_list_sign_in.rs`), direct-connection upgrade,
  per-volume disconnect (`disconnect_smb_volume`: macOS shells out to
  `diskutil unmount`, Linux drops the smb2 session). Borrow Finder's saved password (macOS):
  `system_has_saved_smb_password` (prompt-free probe driving the "Use saved password" offer) and
  `system_saved_password.rs`'s `upgrade_to_smb_volume_using_saved_password` (consent-gated read via `cmdr_secrets::system_keychain_smb` → direct smb2 →
  copies the password into Cmdr's own store so future reconnects are silent → `CredentialsNeeded` fallback if
  absent/denied). User-initiated only. Lazy-startup hooks: `note_network_action` (manual-server
  load + smb-mount upgrade on a user network action), `set_servers_view_shown` (holds the mDNS browse while a Servers
  view is on screen), and `set_network_enabled` (live-applies the `network.enabled` toggle). The "Connect directly"
  upgrade lives in `cmdr_network::smb_connect_directly` and the auto-upgrade in `cmdr_network::smb_upgrade`; the three
  `upgrade_to_smb_volume*` commands only delegate (each door holds the browse for its own run), and
  `system_has_saved_smb_password` delegates to `smb_connect_directly::system_has_saved_password`. They answer a bare
  `UpgradeResult`, with no `Err` channel: a volume that's gone, isn't an SMB mount, or whose mount didn't answer in time
  is a variant (`VolumeGone` / `NotSmbMount` / `MountNotResponding`) the frontend words, and elsewhere than macOS the
  saved-password one answers `CredentialsNeeded`. Their filesystem timeout lives in `cmdr-network`, around the mount read
  alone (`crates/cmdr-network/DETAILS.md` § "Connect directly answers a gone volume"), because the saved-password door goes on to
  wait for the Keychain consent dialog, which no deadline may cut off.
  `list_shares_with_credentials` carries `#[allow(clippy::too_many_arguments)]`: Tauri params must be top-level args.
- **`smb_diagnostics.rs`** (debug window only): `list_smb_volumes` (the dashboard's volume picker) and
  `get_smb_diagnostics(volume_id)` (a snapshot of one volume's `smb2::SmbClient`). The snapshot DTOs mirror
  `smb2::Diagnostics` & friends with `specta::Type` derives (so `smb2` needn't depend on specta), one `impl From` per
  type.
- **`memory_diagnostics.rs`** (macOS only): `get_memory_diagnostics(sizes_per_tag)`, one payload answering "what is
  Cmdr holding right now, and what shape is it in?". Folds `cmdr_fs::process_memory`'s readers together: the
  footprint, the Rust heap from whichever allocator is global, the malloc zones beyond it, and the kernel's VM map by tag with a per-tag
  region-size histogram. That last field is why it exists: a repeated exact region size is a fingerprint of whatever
  asked for those bytes, and it is what produced the first real candidate for a 643 MB block three investigations had
  left anonymous (`../../../../../docs/notes/performance/idle-malloc-large-clip-towers-2026-08-21.md`). `sqlitePageCache` adds the
  fifth accountant, `cmdr_fs::sqlite_util::query_page_cache_usage` plus `live_read_connections`: SQLite's page slab is a
  leaked Rust allocation, so it's a fixed 64 MiB inside the Rust heap total that no other field names, and the whole
  point of one payload is that nobody has to know to go ask SQLite separately. `rustHeap` is tagged by `allocator`,
  because the two allocators' numbers mean different things: the mimalloc variant carries its committed, peak, and
  resident bytes, the system one the default zone's live and reserved bytes plus a malloc-wide resident/slack
  split (`cmdr_fs::process_memory::query_rust_heap_snapshot`; `crates/cmdr-fs/DETAILS.md` § "Which global
  allocator"). Deliberately NOT
  `debug_assertions`-gated:
  the readings that matter come from a shipped build under a real workload, which is the one condition a debug-only
  command can't reach. Carries no paths or names, only counts. Runs off the IPC thread (one syscall per map entry) with
  a 5 s backstop. Its caller is the `memory_diagnostics` MCP tool (`crates/cmdr-tools/src/actions/memory.rs`), which is what makes the
  reading reachable from outside the app; recipes live in `docs/tooling/memory-debugging.md`.
- **`eject.rs`**: `eject_volume(volume_id)` + `eject_all_on_disk(volume_id)` + `get_busy_volume_ids()` + `get_ejecting_volume_ids()`, thin delegates.
  The teardown logic (joining an eject already running, kind dispatch, the pure unit-tested `decide_eject_action`, the
  busy-volume guard, and the `diskutil`/`umount`/MTP shell-out) lives in `cmdr_drives::eject`. `EjectError` IS the wire type, so the command returns it unchanged
  and the frontend words each variant from `errors.eject.*`. `get_busy_volume_ids()` bootstraps the picker's busy set (see
  `crates/cmdr-operations/DETAILS.md` § "Busy-volumes set").
- **`favorites.rs`**: `add_favorite`, `remove_favorite`, `rename_favorite`, `reorder_favorites`. Pass-throughs over
  `crate::favorites::store`; each persists `favorites.json` (5s write timeout) then re-emits `volumes-changed`. No
  `list_favorites` (listing rides `list_volumes` / `volumes-changed`). An add goes through the add gate
  (`../favorite_gate.rs`), which can refuse: `favorites/DETAILS.md` § The add gate.
- **`font_metrics.rs`**: `store_font_metrics`, `has_font_metrics`.
- **`known_dialogs.rs`**: `register_known_dialogs`, the main window's startup registration, which also clears what a
  reload orphaned: open dialogs, the archive-password mirror, and a waiting tool question.
- **`logging.rs`**: `batch_fe_logs` (forwards batched frontend log entries into the fern logger) and `set_log_level`.
- **`icons.rs`**: `get_icons`, `get_custom_folder_icon_ids` (visible-range custom-folder detection),
  `refresh_directory_icons`, cache clear.
- **`rename.rs`**: `move_to_trash` (delegates to `Operations::trash_single_journaled`, over `move_to_trash_sync`),
  `check_rename_permission`, `check_rename_validity`, `rename_file`. `rename_file` calls `notify_mutation` after success
  to update the listing cache (both local and volume-aware paths). ❗ `check_rename_validity` and
  `check_rename_permission` stay UNMANAGED: they answer while someone is typing, so they take the snappy read-only path
  instead of `manager::run_instant`, which busy-marks the volume for a mutation that isn't happening yet.
  `check_rename_validity` sizes its wait with `file_system::volume::io_budget_for_volume`: on a live session a stalled `stat` once
  failed the user's rename with `TimedOut`. `rename_file` has no timeout answer at all: see the next bullet.
- **`volume_id` on the write commands.** `create_directory` / `create_file` / `rename_file` only expand tilde (root),
  resolve the `volume_id`, and answer within `MUTATION_REPLY_DEADLINE` (2 s) through `cmdr_operations::reply_within`:
  `Done`, the typed `MutationError`, or `StillRunning { pendingId }` with the real end following on `mutation-settled`
  (`crates/cmdr-operations/src/mutation_reply.rs`). Each has a `*_replying` twin taking the settle delivery, which the tests and
  the MCP rename tool call; the logic and the managed instant op live
  in `cmdr-operations`' `create.rs` and `rename.rs`. For a non-root `volume_id`, `delete_files` uses the volume-aware
  delete and skips the local existence check (MTP virtual paths fail `symlink_metadata`), and `rename_file` passes the id
  through. The local rename notifies the listing cache via `notify_rename_in_listing`, the volume one via its own
  `notify_mutation`. `check_rename_permission` takes the id too, and hands the whole decision to
  `Operations::check_rename_permission_for_volume`: its three syscalls only speak plain POSIX paths, so a
  volume whose `supports_local_fs_access()` is false (and an id that resolves to no volume at all) answers `Ok`
  untouched. ❗ It used to run unconditionally, which made every F2 on an SFTP / WebDAV / ADB pane fail with a
  `NotFound` naming the scheme-prefixed path (ERR-KVERS).
- **`operation_log.rs`**: the journal's read side (`get_recent_operation_log_entries`, `get_operation_log_detail`, and
  the item tree's window `get_operation_log_tree`, all thin pass-throughs over `operation_log::query` on a short-lived
  read-only connection) plus two write entries over the same rollback engine. `rollback_operation` reverses ONE and returns after DISPATCH, so the history dialog's Roll back
  button hands the reversal to the operation queue, and its optional `selection` (the item tree's, `null` for
  everything) narrows the run to what's checked; `undo_operations` reverses SEVERAL and awaits each, because Ask
  Cmdr's rename undo has to report a tally. Both refuse with the typed `RollbackRefusal`, never a sentence. The item
  tree's backfill: `start_operation_log_tree_backfill` answers `TreeBackfillStart` at once and drives a started job on
  the blocking pool, emitting each step as `operation-log-tree-backfill`; `cancel_operation_log_tree_backfill` asks it to
  stop (`crates/cmdr-operation-log/DETAILS.md` § "Tree summary"). `get_operation_log_tree` hands the read the log's
  own registry (`tree_backfills`), so an op its backfill is building answers `building`.
- **`platform/pending_reveals.rs`** (macOS and Windows): `drain_pending_reveals`, the frontend's "I'm listening now". It runs a
  parked jump-list task (`shell_open/`), then delivers the parked reveals (`reveal::delivery::drain`).
- **`restricted_paths.rs`**: `get_restricted_paths`: read-only snapshot for the frontend store bootstrap. See
  `crate::restricted_paths` for the state machine and the `restricted-paths-changed` event payload.
- **`file_viewer.rs`**: session lifecycle, regex/literal search with mode flags, word wrap, menu state (including
  `viewer_set_search_input_focused`, which greys the viewer bar's Edit > Cut / Paste with its search box), encoding
  pickers (`viewer_set_encoding` / `viewer_get_encoding_options`), tail mode (`viewer_set_tail_mode`), `viewer_reload`.
  `viewer_get_lines` runs through `get_lines_within`, which flips the fetch's cancel flag when its deadline fires
  (`apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § Tauri commands).
- **`file_compare.rs`**: the compare window's seven `compare_*` commands, thin over the viewer core's compare
  (`crates/cmdr-viewer/DETAILS.md` § "Compare by content"). `compare_open` takes the viewer's pulling-open shape (no total
  deadline, the 45 s `PULL_STALL_LIMIT` stall rule, `compare-open-progress` to the window). The reads take the 2 s tier:
  `compare_get_lines` (one side's display rows, at most 1,000 or 4 MiB, short answers normal), `compare_get_segments`
  (the segments over a window of one axis's rows, `left`, `right`, or `aligned`), `compare_get_byte_pair` (both sides
  plus a differs bitmask, one call per binary-view scroll step), `compare_find_change` (with an `inclusive` flag), and `compare_row_of_line`. The last two are binary searches but stay
  async on the read tier anyway: a sync command runs on the main thread. `compare_set_view` (a re-diff) gets 30 s with its
  cancel flag flipped on timeout, and only the newest view change installs.
- **`menu.rs`**: the context-menu popups (file / breadcrumb / parent row / tab / a file list header's date Sort by /
  function key bar / the viewer's text / a queue row), plus `update_menu_context`, and their in-page twin in
  `menu_in_page.rs`, `open_context_menu_in_page` + `pick_context_menu_item` (Windows), which stash through the same helpers
  (`apps/desktop/src-tauri/src/menu/DETAILS.md` § Right-click menus a page draws).
- **`menu_state.rs`**: the pushes that keep the menu BAR in step with the frontend: the view-mode + hidden-files +
  pin-tab + reopen-tab + same-kind-label + UI-language sync commands, the greying setters, and `activate_window_menu`
  (per-window focus-gain: swaps the macOS app menu bar between main/viewer, then enables/disables file-scoped items via
  `menu::set_menu_context`, in `menu/item_states.rs`; see `menu/DETAILS.md`). Each push ends in
  `menu::page_bar::notify_bar_changed`. Also the bar for a page that draws it: `get_menu_bar`, `get_viewer_menu_bar`,
  and `pick_menu_bar_item`, pass-throughs to `apps/desktop/src-tauri/src/menu/page_bar.rs` (`menu/DETAILS.md` § The bar a page draws).
  - ❗ **`show_file_context_menu` holds a `ServicesLoan` across `popup()`** (macOS): AppKit's one Services menu is
    borrowed for the life of the menu and pointed at the right-clicked rows. `popup()` runs the whole tracking loop, so
    the binding is `let _services_loan = …` and ❌ never `let _ = …`; see `menu/DETAILS.md` § Services in the
    right-click menu.
  - ❗ **An anchored popup goes through `popup_context_menu`, and its point is LOGICAL.** `show_file_context_menu`,
    `show_parent_row_context_menu`, and `show_header_sort_menu` take an optional `MenuAnchor` (the keyboard `⌃⏎` path
    and the date header's chevron fill it; a right-click leaves
    it `None` and macOS uses the pointer). It becomes a `tauri::LogicalPosition`, because muda runs
    `position.to_logical(backingScaleFactor)` and then positions inside the window's CONTENT view — so the frontend's
    viewport CSS pixels pass straight through, and ❌ a `Physical` position would halve every coordinate on a Retina
    display. Why viewport and window coordinates coincide for Cmdr's window, with the measurement:
    `apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § Keyboard context menu.
  - ❗ **`show_file_context_menu` asks nothing slow on its own thread** (macOS). It's a sync command, so it runs on the
    MAIN thread (which is also what lets `popup()` work), and a disk or provider question there freezes the app for a
    network round trip. The slow facts start first on `../menu/context_menu_facts.rs`'s pool and get 100 ms; the rest land
    on the open menu. It arms the `Share` offer itself, with this thread's `MainThreadMarker`, because
    `file_system::share` pairs the offer with the click by index through a main-thread thread-local.
    `menu/DETAILS.md` § "Slow facts and the live menu".
  - ❗ **Every native popup is shown through `menu.rs`'s `on_main_thread`, from an `async` command.** A sync popup
    command runs inside the IPC dispatch (the main thread) and holds it for as long as the menu stays up, which
    `ipc_dispatch.rs` logs as a slow command (1.8 s seen). The helper hops to the main thread (`popup()` needs it) and
    awaits a oneshot filled when the body returns, so the invoke still resolves on close (the date menu button's
    `aria-expanded` rides on that). The file menu's body keeps its main-thread assumptions (`MainThreadMarker`, the
    loans, the 100 ms facts grace). `menu_popup_tests.rs` guards that no `show_*` is sync.
  - No popup here for a volume switcher row, a favorite, or a Servers row: their actions are the in-app `Menu`'s
    (`apps/desktop/src/lib/file-explorer/navigation/row-menu.ts`), which read Rust's busy set from the pushed
    `volumes-busy-changed` store rather than calling in here.
  - ❗ **The breadcrumb's Eject crosses as the typed `VolumeContextActionKind`**, ❌ never a free string.
    `menu_handlers.rs` maps menu id → action through one table, so what it recognizes and what it emits can't drift.
- **`quick_look.rs`**: `quick_look_open` / `quick_look_set_path` / `quick_look_close` (native `QLPreviewPanel`
  singleton on macOS, no-op stubs elsewhere; 2 s main-thread-hop timeout). Close passes the state mutex to the
  controller, which releases it before `orderOut` can notify the close observer. See `crate::quick_look`.
- **`confirm_dialog.rs`**: `confirm_with_checkbox`, a native NSAlert sheet whose suppression button carries one option
  (Forget server's "Also forget the saved password"), because `tauri-plugin-dialog`'s `ask` has no checkbox. Begins the
  sheet, then runs a modal session its completion handler stops (rfd's own pattern). Off macOS it answers `unsupported`
  and the frontend asks without the option, leaving it unchecked.
- **`window_ordering.rs`**: `show_main_window` / `order_window_to_back`. `show_main_window` is the ONE path that makes
  Cmdr visible (the window is created `"visible": false`; the frontend calls it from `onMount`), and it takes a
  `ShowReason`: a `launch` show follows `show()` with `set_focus()`, a `repaint-repair` re-show doesn't. The activation
  is load-bearing, because `show()` is only `makeKeyAndOrderFront:`, which makes the window key within Cmdr without
  making Cmdr the active app: a relaunch that spawns the binary directly (Tauri 2.12.1 and older, which older builds
  still run when they update), bypassing LaunchServices, is granted no activation and its window opens behind whatever
  is frontmost (verified on macOS 15.5 with Tauri 2.11.5, from a user-reported background
  start after "Restart now", 2026-08-27). `order_window_to_back` is E2E-only z-ordering (order to back without focus),
  a no-op off macOS / outside E2E, and the E2E branch of `show_main_window` orders back instead of showing.
  `raise_child_window(label)` is how a singleton opener (Settings, Keyboard shortcuts, the queue) brings its
  already-open window back: on macOS it deminiaturizes if needed, then `makeKeyAndOrderFront:`. It deliberately skips
  `set_focus`, which tao makes a silent no-op on a minimized or hidden window, so a minimized queue window used to
  ignore every click on the corner chip (verified in the tao 0.37.1 source of its macOS `set_focus`, from
  ERR-APXNK, 2026-10-24).
- **`file_actions.rs`**: direct file actions from the palette / menus: `reveal_in_file_manager` (async; Finder; File Explorer with the item selected via `SHOpenFolderAndSelectItems` on Windows, waited on for 5 s; the parent folder on Linux; a typed `RevealError` the frontend words in `../../../src/lib/file-explorer/file-manager-reveal.ts`; on Windows a packaged (Store) Cmdr's AppData item is shown at the package's private `LocalCache` copy when that exists, since Explorer outside the package can't see the virtualized path, `file_actions/platform/msix_appdata.rs`, #1467), `open_trash_view` (Windows' Recycle Bin opens in File Explorer, a typed `TrashView`; `noView` elsewhere, `crates/cmdr-operations/src/delete/DETAILS.md` § "Windows: the Recycle Bin"), `get_info`, `open_in_editor`,
  `copy_to_clipboard`, and `cloud_make_available_offline` / `cloud_remove_download` (iCloud Drive download/eviction via
  `FileManager` ubiquity APIs; see `crates/cmdr-file-tools/src/cloud_actions.rs`). `google_drive_links(path)` returns a Drive item's
  `viewUrl` plus its `geminiUrl` (absent for folders) or `None`, backing the three Drive menu items from ONE
  resolution; that resolution lives in `crates/cmdr-file-tools/src/google_drive/`, and a timeout yields `None` rather than an error
  because a missing link only means the caller shows nothing. Plus the "open terminal
  here" pair,
  `list_terminal_apps(app_choice)`, `open_terminal_here(path, volume_id, app_choice)`, and the sync
  `terminal_app_display_name(app_choice)`, all pass-throughs to `crates/cmdr-file-tools/src/terminal/mod.rs`, which owns the table, the
  recipes, and the volume gate. The chosen app arrives as an argument because the frontend owns the settings store.
  The display-name lookup is I/O-free on purpose: the toast that needs it fires exactly when the app it names has been
  uninstalled, so the table is all that's left to read a name from. `open_in_editor(path, app_choice,
  ask_about_other_editors, ignore_rules)` is F4's launch, passing through to `crates/cmdr-file-tools/src/text_editor/`: async on macOS (5 s),
  answering an `EditorOpenReport` or a typed `OpenInEditorError`, and a sync `xdg-open` with a plain report on Linux.
  Beside it sits the macOS-only `list_text_editors(app_choice)` (2 s, `TimedOut`). `open_path(path, volume_id)` is the
  default-app open, async on every platform and passing through to `crates/cmdr-file-tools/src/default_app.rs`, answering a typed
  `OpenPathError`. `view_in_app(path, volume_id, listing_id)` is ⌥F3's, through `crates/cmdr-file-tools/src/view_in_app.rs` with
  the same errors, handing in the copy launch for a file inside an archive (`file_actions/platform/`, macOS only).
  `open_path`, `view_in_app`, `open_in_editor`,
  `open_terminal_here`, `reveal_in_file_manager`, and `open_trash_view` all record into `crate::open_mock` instead of launching under
  `playwright-e2e`, so a suite run leaves no orphan windows, and `get_info` skips Finder there too: Finder takes the
  front position, which blanks capture shots.
- **`child_window_state.rs`**: also `show_child_window(label)` and `close_child_window(label)`, pass-throughs to
  `crate::child_window_lifecycle` (the slide in and out, and the WebKit-safe close every close path lands in; see its
  `CLAUDE.md`). `raise_child_window` cancels a close under way, so a reopen brings the window back.
- **`child_window_state.rs`**: `get_child_window_rect` / `set_child_window_rect(label, rect)` cache per-label
  child-window geometry via `State<ChildWindowRectStore>`, dropping writes while the window slides. Session-only for
  every singleton child window. The `"viewer"` key is the viewers' shared frame, which the backend records itself and
  keeps across launches (`crate::child_window_state`); `set_child_window_rect` ignores a page's write to it. The main
  window persists via `window_state/`.
- **`settings.rs`**: port availability check, watcher debounce, menu accelerator updates, live-apply setters for
  `network.directSmbConnection`, `advanced.showSafeSaveFiles`, `advanced.showStagingTempFiles`,
  `network.smbConcurrency`, `network.deleteConcurrency`, and the restricted-window
  pair `get_restricted_window_settings` / `persist_restricted_window_setting` (the viewer's typed settings surface; see
  `capabilities/CLAUDE.md` § viewer).
- **`mcp.rs`**: `set_mcp_enabled`, `set_mcp_port` (live start/stop/port-change without app restart), `get_mcp_token`
  (returns the per-instance bearer token for in-process / E2E callers; see `mcp/DETAILS.md` § Authentication).
- **`licensing.rs`**: status query, activation, expiry, reminder, key validation.
- **`whats_new.rs`**: `get_whats_new(since_version, max)` (release entries for the What's New dialog) and
  `whats_new_dev_override` (dev-only).
- **`indexing.rs`**: `start_drive_index`, `get_index_status`, `get_dir_stats`,
  `get_dir_stats_batch`, `clear_drive_index`, `set_indexing_enabled`, `get_index_debug_status` (dev-only). Uses
  `State<IndexManagerState>`. Two of these carry the MASTER drive-indexing switch (the model lives in
  `indexing/lifecycle/DETAILS.md` § The two indexing switches): `set_indexing_enabled` moves the gate first, then stops
  every volume or resumes only the drives whose per-drive intent says yes, and `enable_drive_index` refuses once,
  transport-neutrally, with `EnableIndexingOutcome::IndexingDisabled` so the FE has one shape to match. The other
  non-`Started` arms the FE must answer are the two deferrals: something else holds the drive (`DeferredUntilSearchEnds`
  a search walking it, `DeferredUntilScanEnds` a full walk already running), so the index remembers the request and runs
  it when that holder ends (`indexing/lifecycle/DETAILS.md` § The one walk a volume remembers), a promise the UI has to
  voice, since nothing else marks the wait, and they stay two variants because the user's next question differs. Every
  per-drive start (`enable_drive_index`, `rescan_drive_index`, the resume loop) and `disable_drive_index` go through
  `crates/cmdr-drives/src/drive_release/` (`crates/cmdr-drives/DETAILS.md` § "One release, one start"): a person's start
  waits out an unmount in progress and answers `DriveLeaving` when the drive leaves, and the resume loop skips a leaving
  drive.
- **`media_index/`**: the media-index IPC surface, one module per family: `search.rs` (OCR, tag, semantic,
  find-similar, dedup), `state.rs` (per-volume state, read in `../media_index_state.rs` with the ONE enabled-volume rule, + covered-count preview), `reclaim.rs` (preview + prune),
  `file_status.rs` (per-file overlay + per-folder badge), `clip_model.rs` (install state, download, delete),
  `thumbnail.rs` (picture tiles' tokens, which never download a cloud-only file), and `policy.rs` (the coverage-CHANGING setters). `mod.rs` keeps the hit-limit clamp,
  and glob-re-exports the rest so `generate_handler!` can resolve each command's hidden
  `__cmd__*` macros through the same path. The subsystem itself is reached through `media_index::read` / `gate` /
  `network::config`. Behavior rationale: `media_index/DETAILS.md` § "The IPC surface".
- **`visits.rs`**: `record_visit(Location)`, the fire-and-forget navigation-visit feeder, plus the switch
  (`set_folder_visits_enabled`) and `delete_all_folder_visits`. What counts: `apps/desktop/src-tauri/src/visits_host/which_folders.rs`. The store:
  `crates/cmdr-visits/DETAILS.md`.
- **`clipboard.rs`**: `copy_paths_to_clipboard` / `cut_paths_to_clipboard` (paths by value: the frontend resolves a
  pane selection through the revision-checked `get_selection_snapshot` first, never sends row numbers),
  `copy_remote_paths_to_clipboard` / `cut_remote_paths_to_clipboard` (the same for a server's or a phone's rows, with
  their volume), `read_clipboard_files`, each refusing with `ClipboardFilesError`. Each OS's clipboard is
  `clipboard::platform` (NSPasteboard on macOS, `CF_HDROP` on Windows; on Linux only a server's or a phone's files), called in
  `spawn_blocking`. `read_clipboard_files` returns `ClipboardReadResult { paths, is_cut, is_directory, remote_source }` (app paths;
  `is_cut` from Cmdr's cut state or the clipboard's own cut mark) where
  `is_directory` is an index-aligned `Vec<Option<bool>>` from a batched off-main-thread `stat_paths_kinds_blocking`, so
  the paste toast can split files vs. folders without walking trees.
- **`crash_reporter.rs`**: `check_pending_crash_report`, `dismiss_crash_report`, `send_crash_report`. Send passes only
  the preview's report id and optional `AttachedEmail` into `crash_reporter`, which reloads and transforms the
  backend-owned pending file, verifies the id, uploads, and conditionally deletes it. Network is skipped in debug
  builds, E2E builds (`playwright-e2e`, release builds whose reports would otherwise look real), and CI. A send that
  doesn't land returns the shared `ServerRequestError` and keeps the crash file for the next launch.
- **`data_wipe.rs`**: `data_wipe_summary` (sizes and the license flag, 30 s deadline), `delete_all_app_data`, and
  `quit_after_data_wipe` (through the quit gate). The delete has NO deadline on purpose: a "timed out" while deletion
  carries on would lie. Errors are `DataWipeError`. Logic in `../data_wipe/CLAUDE.md`.
- **`beta_signup.rs`**: `beta_signup(email)` POSTs ONLY the email (never an install id) to `POST /beta-signup`. Returns a
  typed `BetaSignupResult` (`subscribed`/`invalidEmail`/`softFailure`). Network, not filesystem, so no
  `blocking_with_timeout` (the `reqwest` client carries its own 10 s timeout). An E2E build answers `subscribed` without
  sending, so a spec can't put an address on the real mailing list.
- **`error_reporter.rs`**: Flow A's `prepare_error_report_preview(userNote?, email?)` and
  `send_error_report(userNote?, email?, id?)`, two-step so the preview dialog is deterministic without shipping the
  full bundle through IPC twice. Hand the preview's `id` back to the send or the report lands under a different one
  than the dialog showed. Plus `get_auto_sent_report_preview()` (what Flow B already sent, with `can_amend`; `null`
  when nothing was auto-sent this run) and `amend_error_report(userNote?, email?)`, which adds a note to that one
  report and so takes no id (it resolves the target from the stash, then supplies
  `error_report_amend_url(id)` the way the send path supplies its own URL). `flow_a_request` is the single place note validation, id reuse, and wrapping an address in
  `AttachedEmail` happen. Uploads use localhost in debug builds and skip network only in CI and E2E builds. The two preview commands are dispatch-only (a `BundleManifest`
  holds a `serde_json::Value`, which specta can't describe), so the frontend reaches them by raw invoke. Every upload
  (send, amend, `send_crash_log_report`) asks `server_request::check_policy` first, so a managed
  `DisableCrashAndErrorReports` refuses it typed: `../managed_policy/DETAILS.md` § "Where the gates live".
- **`analytics.rs`**: `track_event(name, props_json)`, a thin pass-through to `events::capture` for the open set of
  frontend feature events. No capability entry; the PII-free prop contract lives in `analytics/CLAUDE.md`.
- **`usage.rs`**: `get_launch_day_count()`, the read seam over the on-device launch-day ledger, so the frontend can gate
  a hint on "at least N days of use". Read-only (Rust appends at startup) and 2 s-deadlined; a missing, unreadable, or
  slow ledger answers 0 so a hint stays silent. Not telemetry and deliberately not a setting: `../usage/CLAUDE.md`.
- **`feedback.rs`**: `send_feedback(feedback_text, email?, include_logs)` POSTs to `/feedback` via `crate::feedback`
  (and, with `include_logs`, then uploads a Flow A bundle the feedback names), returning a typed `SendFeedbackResult`
  (`SentWithoutLogs` when the feedback landed and the logs didn't, `Invalid` on a bad text, etc.). The POST is network,
  not filesystem, so no `blocking_with_timeout` (the `reqwest` client carries its own 10 s timeout).
- **`search.rs`**: thin IPC wrappers over the `search` module. `resolve_ai_backend` for AI provider config. Post-filters
  directory sizes after `fill_directory_sizes`.
- **`selection.rs`**: Selection-dialog backend (parallel to `search.rs`), thin wrappers over `crate::selection`:
  `translate_selection_query` (AI translation via `crate::ai` + `crate::selection::ai`) plus the recent-selections
  history (`get_recent_selections`, `add_recent_selection`, `remove_recent_selection`, `clear_recent_selections`,
  `apply_recent_selections_max_count`). The request's words never reach the log, only its length
  (`selection_request_for_log`): the file log is always debug, and an error report carries it.
- **`go_to_path.rs`**: the "Go to path" quick-nav surface: `resolve_go_to_path(input, base_dir, read_as)` plus recent-paths
  history (`get_recent_paths`, `add_recent_path`, `remove_recent_path`, `clear_recent_paths`).
- **`sync.rs`**: Synchronize folders (⌘S), pass-throughs over `crate::sync::app::app_sync()` and the presets file:
  `sync_open` (answers the session id at once; the walk runs on), `sync_wait_ready`, `sync_cancel`, `sync_close`, the
  grid (`sync_get_rows`, `sync_set_expanded`, `sync_set_filters`), actions (`sync_set_action`, `sync_reset_action`),
  `sync_set_options`, `sync_compare_contents`, `sync_summary`, `sync_start`, and the preset list
  (`get_`/`save_`/`delete_`/`rename_`/`move_sync_preset`). Every error is `SyncError`. Decision/Why no total deadline:
  the long work runs in the session's own task, and each listing and read carries its own stall limit
  (`crates/cmdr-sync/DETAILS.md` § "The walk"); a frontend that stops waiting calls `sync_cancel`. The grid commands
  are `async` though in-memory: a filter change re-reads every row. `../sync/DETAILS.md`.
- **`sync_status.rs`**: `get_sync_status`: macOS delegates to `file_system::sync_status`; non-macOS returns an empty map
  via `#[cfg]` on the function itself (not the module).
- **`e2e.rs`**: E2E/test-support hooks. The three READERS are always compiled in (reading an unset env var is a no-op in
  production): `get_e2e_start_path`, `is_e2e_mode`, `is_force_onboarding`. Everything below them
  is `#[cfg(feature = "playwright-e2e")]`, so no production binary carries a command that CHANGES behavior:
  `set_test_throttle`,
  `set_test_rollback_throttle` (the same idea for the operation-log rollback engine's item loop and a
  Rollback-cancelled transfer's own reversal, on its own knob so
  pacing a reversal doesn't pace the copy that staged it), `set_test_scan_preview_delay`, `flush_file_watcher`, `force_agent_wake` (stages one folder's activity on the wake
  loop's real channel and makes it act now, on that folder alone; it skips the timer and the proactive toggle, never a
  gate, and its `quiet` flag picks which script the wake's fake assistant plays), `stage_agent_rollup` (the same
  staging without the wake, so a spec can prove the force reports on its own folder). Both are in
  `crates/cmdr-agent/src/wake/DETAILS.md` § Forcing a wake. `hold_about_verdict` (dispatch-only) holds or releases the card's AI take
fake before its last delta (`about/DETAILS.md` § The E2E fake). `e2e_propose_suggestions` (dispatch-only) runs the real
  `propose_suggestions` handler over a spec's own call, so a spec reviews exactly the group a model would have staged
  (`suggested-ops-named-move.spec.ts`). `e2e_propose_server` (dispatch-only) does the same for `propose_server`, as on
  a turn the user started (`suggested-ops-server-card.spec.ts`).

## Decisions

`agent/` is the one command domain split into a directory, because it carries five unrelated command families plus the
wire DTOs they share: `views.rs` (the specta DTOs and their pure mappings; one row's `MessageView` projection lives in
`crates/cmdr-agent/src/chat/message_view.rs`, because the live stream carries it too, and is re-exported here),
`chat.rs` (send + cancel), `attachments.rs`, `bulk_rename.rs`, `conversations.rs`, `legacy_opt_in.rs` (the one-time
read of Ask Cmdr's old opt-in for the `askCmdr.enabled` mapping), `cost.rs`, `wake.rs` (the live-apply pushes for the
proactive loop's settings and the Ask Cmdr switch). Cloud AI consent's commands live in `ai/cloud_consent.rs`. `mod.rs`
glob-re-exports each submodule, which is load-bearing: `#[tauri::command]` generates companion items next to the
function, and the `ipc.rs` manifest registers by the `crate::commands::agent::<name>` path, so a NAMED re-export
would leave those hidden items behind and fail to compile. `mod.rs` also owns the two shared `main.db` connection
helpers.

`chat.rs` adapts Ask Cmdr's channel-only stream events. Its `ProposalReady` snapshot is display-only; rename review
commands accept only opaque proposal and row ids.

Its four pre-turn gates (no agent store, consent not accepted, no resolvable provider, a local context window under the
one-turn floor) are also the ONLY account of the Ask Cmdr funnel's top, because none of them reach `run_turn`. That's
why `AskCmdrSendRefusal` has two constructors and no struct literal: `of` and `detailed` both report the anonymous
`ask_cmdr_turn` refusal, and a literal would silently lose the gate. `crates/cmdr-agent/src/chat/DETAILS.md` § The turn event. `apply_bulk_rename` consumes an exact accepted preflight then delegates
the batch to `Operations::start_renames`; it never accepts frontend paths or model approval. `preflight_bulk_rename` and apply's recheck are the exception to the timeout tiers, on purpose: they report progress and stop on `cancel_bulk_rename_check`, because a slow-but-working job must not fail (`crates/cmdr-tools/src/propose/DETAILS.md` § A check with no time limit).

**One commands file per domain, no business logic in commands.** Tauri command functions are the IPC boundary
(deserialization, state extraction, error mapping). Mixing business logic here makes it untestable (Tauri commands need
a running app to invoke); thin pass-throughs keep the real logic in independently unit-testable subsystem modules.

**Platform gating at the module level in `mod.rs`, not inside functions.** Entire command surfaces (MTP, network,
volumes) are platform-specific. Module-level gating makes the compiler exclude unused code entirely rather than compile
stub functions, and prevents calling an unsupported command (the Tauri command isn't registered at all).

**`blocking_with_timeout` for ALL filesystem-touching commands, not just read-only ones.** `spawn_blocking` alone
doesn't protect against hung NFS/SMB mounts where even `path.exists()` can block indefinitely. The timeout wrapper
returns a fallback (or error) instead of freezing the IPC thread or exhausting the blocking pool. Commands that already
use `spawn_blocking` wrap it with `tokio::time::timeout` instead.

**Timeout-aware return types** (`TimedOut<T>`, or a variant of the family's own error enum):
`crates/cmdr-fs/src/deadline/DETAILS.md` § "Decision: timeout-aware return types".

**Every command's `Err` is a typed enum, and there is deliberately no shared one.** A generic
`IpcError { message, timed_out }` with a `from_err` constructor once carried every command's failure. Being ergonomic, it spread to
39 call sites and stringified whatever typed error reached it, so `EjectError::Busy` (a proper enum with fields and doc
comments) arrived on the frontend as an English sentence that a translated toast then interpolated verbatim. The rule
that replaced it: reuse the vocabulary the command belongs to (`MutationError` for a mutation, `ViewerError` for the
viewer, `VolumeError` nested inside either), or add a small enum beside the family. Two types are shared, each because
it exhausts the failure modes of the work it wraps, and neither carries a sentence. `DeadlineError` is for commands whose
wrapped work genuinely cannot refuse (the favorites writes, `resolve_go_to_path`), where "the deadline passed" and "the
task panicked" are all there is. `ServerRequestError` (`crate::server_request`) is for a request to Cmdr's own api
server, where unreachable, timed out, refused, an unreadable answer, and a request that never got built are all there
is; a command with failures of its own nests it (`ErrorReportSendError::Server`). The frontend renders every variant
from the message catalog: `docs/guides/error-handling.md`.

### What a write or job command keeps, and what the engine owns

The rule: no door picks a volume or repeats a check the engine owns (`docs/specs/typed-core-plan.md`, TC2b). The audit
of `file_system/{write_ops,volume_copy,attributes}.rs`, `rename.rs`, and `operation_log.rs` found these, by item.

- **Moved into the engine**: the scan preview's volume pick (a routed archive or `.git` source, the local disk, a
  registered volume, or `SourceNotConnected`), now `Operations::start_scan_preview`'s `scan_source_volume`, so the
  command passes the id and the demo's host gets the same pick; and `trash_files`' route refusal, which
  `trash_files_start` already made (its refusal carries the routed volume's root and name, where the command's own
  named the text the pane sent).
- **The window's own (stays in the commands)**:
  - Reading the wire: `~` expansion on a local `root` (`expand_parent`, `tilde_expanded_checked`, the validity and
    permission checks), `wire_path::start_path(s)`, and the typed `..` a person typed in a destination box
    (`transfer_destination`), which the engine never sees.
  - What only the window needs: the webview sinks, the drop and cut claims after a start
    (`drop_in::folders::claim_for_operation`, `clipboard::cut_paste::claim_for_operation`), the `downloads` watcher's
    pending-write note, IPC reply deadlines (`reply_within`, the 2 s and 15 s tiers, `trash_routing_for_paths`'
    timeout), and the S3 price on a rename's validity answer.
  - Dialog reads over a volume looked up by id (`destination_write_access`, `destination_root_echo`, `box_volume`):
    they name the dialog's own volume, pick none.
  - The history dialog's reads (`operation_log.rs`: a read-only connection to the journal's file, the tree backfill's
    window events) and `undo_operations`' `Initiator::User` (provenance is TC4a and TC4b's).
- **`rename_file`'s volume guess** (`volumes::local_volume_id_for_path`, also behind `check_rename_permission`,
  `check_rename_validity`, and `path_checks`' two probes) is the caller's: the window's wire lets a pane omit
  `volumeId`, and the answer is the OS drive table (one `root` on macOS and Linux, a per-drive id on Windows), which
  only the app holds. Every other door names its volume, and the engine's starts take a required id. Making `volumeId`
  required on the wire would remove the guess; that's a frontend change of its own.
- **`prepare_search_index`'s warm-up** is the caller's: it's the search dialog's lifecycle (`DIALOG_OPEN`, the idle
  timer, a `search-index-ready` event to the window), and a search run loads its volume lazily on the first query
  (`ensure_volume`), so no other door needs a warm-up. Search itself is #1993 M4's.
- **Open gap, not this milestone's**: `move_to_trash` (the single-item trash) takes no route check, where
  `trash_files_start` refuses a routed path. `trash_single_journaled` is sync on a blocking thread, so refusing in the
  engine means an async start; a `.git/worktrees` category row's real folder is the path that would pass today.

### Sent paths

Two files hold it. `../wire_path.rs` only turns the text into a path (`app_path`, `native`, `local`, `start_path`,
`on_volume`) and asks no volume, so modules below the command edge read through it too. `wire_path.rs` here re-exports
it for the commands and adds the readings that ask a volume (`routes_over_its_parent`, the destination box's).

A path the frontend sends is read as an app path at the command edge, through
`AppPathBuf::from_wire` (its canonical form, trailing dots and spaces, and case: `crates/cmdr-fs/DETAILS.md` § "App
paths"). Why each rule, so it can't change which file a path names, or changes it toward the safe answer:

- **A repeated `/` collapses** (POSIX and every backend read `a//b` as `a/b`; a leading `//` is the UNC root only under
  the Windows flavor). S3 keys never go through `parse`: there `a//b` and `a/b` are two objects
  (`crates/cmdr-s3/DETAILS.md`).
- **The Unicode form is never touched**: NFC and NFD `café` are two values (one file on APFS, two on ext4); a folded
  compare is the volume's `NameRules`.
- **A trailing dot or space on Windows stays** for every sent path: only text a person types into the address bar or a
  go-to dialog reads as Explorer reads it (`from_person_typed`), so `dup` and `dup.` stay two files.

The rules at this edge:

- **A trailing `/`, a repeated `/`, and a `.` name go.** POSIX resolves `x/link/` THROUGH a symlink, so a stat named
  the target and a delete emptied it. Rows never carry one (`join` builds them), so only odd senders see a change.
- **A `..` name is refused, typed, and logged as a bug** (`log_error!`): the OS reads `x/link/../y` as the link
  target's sibling, and only a volume answers that. Every sender of these paths builds them from a row or a pane's own
  path; text a person or an agent types resolves first (go-to-path's typed-path resolver). A write start answers the
  generic `IoError` ("Couldn't delete the file", the path in the technical details), a volume call `VolumeError::IoError`,
  and the drag-and-drop stat an unknown kind. No new copy: it's a bug-class event.
- **A viewer or compare open takes an app path** (`file_viewer.rs::sent_path`: `~` expanded on every volume, as the
  viewer core always did, then `on_volume`); a refusal is the generic `ViewerError::Io` (`not_an_app_path`), or a
  compare's `Side` around it.
- **A write start takes app paths** (`start_path` / `start_paths`, which are `on_volume`): copy, move, delete, trash,
  rename, rename-by-move, compress, new folder and new file (their parent), and the rename validity check (its
  folder), plus the suggested-ops approval's sources. Text that names no place (relative,
  empty) is refused with the `..`, as no row or pane sends it. The same-`root` move's destination anchors on the boot
  volume through the typed `anchor_at_root` (`start_destination`, after `transfer_destination` resolved a `..`).
  The trash's route refusal lives in the engine's `trash_files_start` (the command repeats nothing), and a path with
  no native spelling (a scheme path, a POSIX `/x` on Windows, a name Win32 can't store) is refused there too, fail
  closed: skipping it let a Windows box's native `C:\…\a.zip/x`, anchored as one name under `C:/`, past every route
  check (`apps/desktop/src-tauri/src/operations_host/trash_routing_tests.rs`).
  The rename pre-flight and the home-folder pre-check take app paths too (`start_path`, `pre_check_paths`). The
  OS-only single trash and trash-folder lookup cross down once at the edge (`local`: `app_path`, then `to_native`;
  text naming no file here is nothing there to trash). The scan preview reads its rows the same way
  (`pre_check_path`), leaving out a refused row (the start refuses it), and crosses them to its walks after the
  home-folder guard (`crates/cmdr-operations/src/wire_paths.rs`).
- **A volume call takes the typed path** (`on_volume`), a POSIX `/x` on Windows read as volume-relative; text that names
  no place is refused like a `..`. `read_on_volume` is the same without the bug report, for an agent's stored text.
  The unlock commands (and the MCP `unlock` tool) read their container path through `on_volume` before the route;
  the probes pick their volume through `path_checks::box_volume` (`resolve` on the text's `read_on_volume` reading,
  else the volume by id); `stat_paths_kinds` routes a route-served path through `app_path`. The scan preview's route
  is the engine's (`Operations::start_scan_preview` reads the first app path; the command only reads the rows).
- **An OS integration takes the native file** (`native`: `app_path`, then `to_native`): Finder's Get Info, the
  editor and terminal launches, iCloud's download and eviction, Google Drive links, the clipboard's files (in their
  PLAIN form, `to_native_plain`, which other apps read: `clipboard/DETAILS.md` § Windows), the
  context menu's services and facts, the git chip, the viewer's Save as, the media thumbnail, a favorite's mount
  lookup. Text with no native file (a `..`, relative text, a scheme path) is refused typed (`NoNativePath`), and each
  command answers it as "nothing to open there" in its own vocabulary: the terminal's `NotALocalPath`, an empty link,
  a clipboard copy refused whole (a partial copy would toast a success). ❌ Never a `Path::new` of wire text: on
  Windows it isn't the native spelling. `native` is the verbatim `\\?\` form on Windows; code that compares with plain
  OS spellings (home, tabs, mounts) or feeds the shell takes `app_text::native_plain`.
- **The route gate reads the app path too** (`routes_over_its_parent`, over `app_path_routes_over_its_parent`): no
  route serves text that's no app path.
- **One reading of app text for every layer**: `apps/desktop/src-tauri/src/app_text.rs` (`parse`, `native`) is what
  `wire_path` reads through, and what the subsystems that get rows as `String`s use below the command edge (the sync
  badges' cache, a favorite's folder, the About card's probe and route, the icons, the Dock menu's names), ❌ never a
  `Path::new` of a row. `parse_on_volume` reads text that may be ANY volume's (a journal row, a card's place, an index
  row): host flavor, else POSIX, so a phone's `/DCIM/x` reads on Windows too. `last_name` reads through it.
- **Native text has its own doors**: `apps/desktop/src-tauri/src/native_text.rs` (`os_path`, `os_path_buf`,
  `env_path`) for a path the OS or the environment spelled (an env var, a settings value naming a binary or key file, a
  process's executable, a test's native fixture literal), and `cmdr_fs::app_path::mount_text::os_mount_path` for mount-table text. ❌ Neither
  takes app text.
- **No app text crosses into `std::path` as text.** Each engine entry takes the app path (the scan preview, the git
  portal's rows, the operation log's lookup, the inspect tool's route and materializer, a promise drag's rows, which
  Finder's fulfillment reads back through the source volume), and `root_echo` takes the volume's typed root plus the
  box's text as typed. A path another app or the OS opens (Open with, Services, a local drag, the inspect tool's plain
  read, Quick Look's NSURL) crosses through `app_text::native` / `to_native`. The git chip's `repo_root` is the
  exception that proves it: NATIVE text `RepoInfo` reported, handed back as is (`reported_root`) (Gotcha: `\\?\C:\…` on
  Windows, so `native` refused it and the chip went dark; Why: the frontend hands back the root it was given).
- **An escape in wire text is live**: the lossless spelling of a native byte or unit that isn't Unicode text, decoded
  back at `to_native`.
- **The transfer dialog's destination box is person-typed and VOLUME-RELATIVE.** Its probes (`path_exists` /
  `destination_exists`, `destination_write_access`) anchor through the typed `anchor_at_root` (`anchored`): `/photos`
  on a share is under its root. Another volume's path has no anchor, so the probe answers "couldn't tell". The writes
  themselves and `get_name_rules` anchor through `cmdr_operations::resolve_dest_path`: on Windows the boot volume's
  `C:/` takes the Move dialog's `/Users/x` as `C:/Users/x` (a same-root move once handed the engine the bare `/Users/x`,
  which its `from_wire` refused as "a path shaped for another OS"). The other same-root commands (delete, trash,
  rename, create) take row or pane paths, never the box.
- **A `..` in the box is the person's, and the backend resolves it** (`wire_path::destination`, over the
  rule the browser demo shares, `cmdr_fs::typed_destination`): the part before the first `..` anchors on the root, then
  `AppHost::on_volume(dest)` asks the volume doing the write, so `x/link/../dst` (with `x/link -> real/sub`) is `real/dst`, where `ls` puts it. The probes resolve
  inside their own detached budget (a hung volume is "couldn't tell"), and the starts (`copy_between_volumes`,
  `move_between_volumes`, `compress_files`) and `scan_volume_for_conflicts` take `transfer_destination` /
  `box_destination`, so the engine never sees a `..`. A refusal is typed: a volume that didn't answer in 2 s is
  `ConnectionInterrupted`, a `..` that leads off the volume (a link to another disk, above a share's root) or names no
  place is `DestinationNotFound`. Text with no `..` is untouched, byte for byte. The frontend keeps only a relative
  input's LEADING `..`s (lexical, from the source folder, as the pane's `..` row goes) and sends every later `..` as
  typed (`transfer-dialog-utils.ts::toAbsoluteTarget`). `on_volume`, ❌ not `registry()`: the registry's longest-root
  pick ties between volumes sharing a root, and a mounted share under the boot volume is written through the boot
  volume's OS calls. The probes then ask the place's own volume (`probed_destination` routes it again), so
  `x/a.zip/sub/../y` is checked inside the archive, as `x/a.zip/y` is. Known limit: the frontend picks a local
  destination's volume by the text before the `..`, so `/Volumes/Ext/../Users/x` lands on `Ext`, resolves off it, and
  refuses as `DestinationNotFound` (never a wrong place). No "lands through a link" preview line in the dialog yet
  (go-to's `crossedLink`).
- **A pane never stands on a `..`**, or every row under it would carry one and each delete, trash, or move from it
  would refuse as a bug: the listing start takes its path as sent, so the senders that can hold a `..` are closed
  before a pane takes one. The CLI refuses it (`cli/open_url.rs`), go-to-path resolves it, and every MCP tool's path input
  resolves it as the volume does before a handler reads it (`crates/cmdr-tools/src/agent_path.rs`). A tab persisted on a `..` path
  before that still lists, and its rows' writes refuse.
- **A same-root move's destination on macOS and Linux** is the one sent for every absolute path (the root is `/`); a
  relative or empty one anchors on `/` as a copy's does (`foo` is `/foo`, as the dialog's own validation already read
  it). `move_between_volumes` is the one move command: it reads sources with `start_paths` (❌ no `~` expansion: pane
  rows are absolute) and the box through `transfer_destination`, and `EarlyTransfer::begin_move` picks the engine.
- **A copy and a move answer with their id before their list is read** (#1975): the command reads the first
  `EarlyTransfer::SOURCES_AHEAD` paths, and the engine reads the rest once the id exists. So a `..` among the first few
  refuses the command, and one further on ends the operation (`write-error`), or refuses the command too when it was
  asked to answer after its checks. What else hangs on the files: a pasted cut is held from the id on
  (`cut_paste.rs::HeldCut`) and goes back if the paste never runs; the drop folder is claimed once the checks end
  (`claim_what_it_takes`), for one that started or was canceled. `crates/cmdr-operations/DETAILS.md` § "An id before the checks".
- **Which edges read this way**: `delete_files`, `trash_files`, `move_to_trash` (the single trash, its refusal
  `MutationError::Unexpected`), and `move_between_volumes` (sources), `stat_paths_kinds`,
  `share_link`, and the three destination probes (the agent's destination check reads the store's typed
  `ProposalGroup.destination`, `crates/cmdr-main-db/src/proposals/mod.rs::typed_place`); the transfer box's destination at every start and the conflict scan (above). The
  listing start, the create commands, rename, the pre-checks (`check_home_folder_guard`, `trash_routing_for_paths`),
  the scan preview's sources, and the volume transfers' sources take the text as sent: rows, pane paths, or typed text, and a listing of `x/link/` lists the target's rows under `x/link` either way.

**Native text the OS handed the WEBVIEW crosses at `native_paths.rs`** (`app_paths_from_native`, #1311): a drop's
`paths` and a folder picker's or Save panel's answer are the OS's spelling (`C:\Users\…` on Windows), so the frontend's
door (`src/lib/tauri-commands/native-paths.ts`) sends them here before anything compares or stores them. The crossing is
`AppPathBuf::from_native` (a name that isn't Unicode text crosses with its escape); a path no app path
names answers `Refused`, warned with the path as
`LogPrivate`, and the caller says so. macOS and Linux answer the text sent. Pure text, no I/O, so no deadline; async
only to keep a big drop off the main thread. What stays native on purpose: the adb binary and an SFTP key file (only the
OS reads them, and a person types the same native text into those fields), and the macOS `.app` picker.

**JSON for all Tauri IPC, not binary (MessagePack/Protobuf).** Benchmarked with real directory listings: MessagePack is
34-58% SLOWER than JSON despite being 17-19% smaller. Tauri serializes `Vec<u8>` as a JSON array of numbers, so binary
data gets wrapped in JSON anyway, negating size benefits and adding decode overhead. See
[benchmark data](../../../../../docs/notes/json-ipc-benchmarks.md).

**The index subsystems' commands DO live here, unlike `ai` and `space_poller`.** `indexing/`, `media_index/`, and
`importance/` are being extracted into a Tauri-free crate, so a `#[tauri::command]` inside them is a back-edge by
construction. That reverses the co-location argument below for those three only: the commands sit here, and each one
stays thin over the subsystem's own read/gate/config entry points.

**No `ai` or `space_poller` module under `commands/`.** Both subsystems have their own complex lifecycle (model
loading / suggestion pipelines / secret-store keys; poller init/start/watch). A thin wrapper would be pure boilerplate
forwarding, so they register directly from their own modules, keeping the command surface co-located with the
frequently-changing implementation. Space-poller commands: `watch_volume_space`, `unwatch_volume_space`,
`set_disk_space_threshold`.

## Drag session locality

`start_drag_paths` picks a session locality through `file_system/drag/platform/locality.rs` (shared by the macOS and Windows arms),
keyed on `Volume::paths_are_os_visible()`. macOS builds the session on the main thread (`run_drag_on_main_thread`);
Windows returns at once and runs `SHDoDragDrop` on the UI thread after a worker builds the items
(`apps/desktop/src/lib/file-explorer/drag/DETAILS.md` § Windows, which also says what Windows offers per locality). The
question a drop
target asks is whether a `file://` URL built from the path opens in ANOTHER app, not whether Cmdr can read it through
`std::fs`:

- **Local** (local disks, OS-mounted shares, direct SMB while its mount is alive): each item gets a file URL plus the
  legacy filenames representation, matching Finder. No path text, which once broke browser uploads.
- **Virtual** (MTP, search-results, archive-inner paths, a direct SMB share whose mount vanished): each item gets an
  `NSFilePromiseProvider`, which only Finder can read. Archive-inner paths force Virtual even though the source volume
  is the local parent drive; the `.zip` itself stays Local.
- An unknown or absent `volume_id` resolves to Local, the back-compatible default.

❌ Don't key this on `supports_local_fs_access()`: direct SMB answers `false` there while handing out perfectly openable
`/Volumes/…` paths, and promise-only drags are rejected by every target except Finder. The mistake looks like "drag to
Mail or a browser silently does nothing" while a Finder drop keeps working.

## What a dispatch costs the main thread

An async command's body runs on a worker, but its dispatch runs on the main thread, whose stack is 1 MB on Windows (8 MB
on macOS and Linux, which hides a deep one). Two things decide the cost, and an unoptimized Windows build overflowed on
a rename over both (#2168; main-thread frames read in gdb on a Linux build with `opt-level = 0` and no debug assertions,
2026-12-22):

- **The dispatch table: one handler per command** (`ipc.rs`'s `define_command_handlers!`). One `generate_handler![]`
  over all 640 commands is one function whose unoptimized frame holds a slot for each: 545 KB, paid by every dispatch.
- **The command's future: 8 KB at most**, held by `ipc_dispatch_stack_tests.rs`. It's built on the main thread and moved
  by value through about eight frames between Tauri's wrapper and tokio's task cell, so its size counts many times over:
  `rename_file`'s 20 KB came to about 490 KB. Over the cap, box the part that makes it big: the `cmdr_fs::deadline`
  helpers and `reply_within` box the work they're handed (`crates/cmdr-fs/src/deadline/DETAILS.md` § "The work is
  boxed"), and anything else takes a `Box::pin` where the command awaits it. Ordinary commands don't come near it: the
  largest is 5.8 KB on macOS and Linux, and 8 of macOS's 661 pass 4 KB (2026-12-23). A future's size differs per OS, and
  a macOS-only command is measured only by a Mac's `pnpm check` or the macOS CI lane.

The deepest the main thread's stack went over the smoke's flows (list, navigate, copy, rename, delete, menu bar, quit),
on Linux, before and after both (`[stack]` in `/proc/<pid>/maps`, `e2e-light` at each level, 2026-12-22):

| Build           | Before   | After  |
| --------------- | -------- | ------ |
| `opt-level = 3` | 588 KB   | 188 KB |
| `opt-level = 0` | 1,136 KB | 348 KB |

At level 3 the compiler folds the dispatch table's slots away, and the rename's future alone took the stack past half of
what Windows has. **To reproduce a Windows overflow on Linux**, start the app under `ulimit -s 1024`: the old
unoptimized build died on the rename there just as on Windows.

`ipc_dispatch.rs` watches the real thing: after each dispatch on Windows it reads how deep the main thread's stack has
ever gone (`platform::stack_use`), logs each new depth, and warns past half. The Windows E2E smoke fails past that half
(`docs/tooling/ci.md` § Windows E2E smoke).

## IPC deadlines detach, never drop

An IPC deadline is a promise about the REPLY, not permission to abandon half-written work. `tokio::time::timeout(d,
fut)` breaks that: when the deadline fires it drops `fut` wherever it happens to be.

For anything that can reach a device backend (any command taking a `volume_id`: `rename_file`,
`check_rename_validity`, `scan_volume_for_conflicts`), dropping mid-flight means dropping a PTP
transaction mid-data-phase on MTP, which leaves the phone expecting bytes nobody will send and wedges it until replug.
See `crates/cmdr-mtp/src/connection/DETAILS.md` § "No dropping timeouts".

`util::timeout_detached_typed` is the shape to use: it spawns the future and races the deadline against the resulting
JOIN HANDLE. On expiry the handle is dropped, which DETACHES the task rather than cancelling it, so the caller returns
its own `TimedOut` variant on schedule and the transaction finishes safely behind it. The cost is that the work isn't
actually stopped, which is the right trade for a device op (the alternative is a bricked device) and harmless for a
local one (the deadline only ever fires on a hung mount, where dropping the future wouldn't unblock the syscall
either).

For a WRITE that detached work will still land, a `TimedOut` answer is a lie the user sees disproven seconds later (a
new folder that "timed out" and then appeared, ERR-AREUV). Those commands use `deadline::race_detached` through
`cmdr_operations::reply_within` instead, which keeps the join handle and reports the real end
(`crates/cmdr-operations/src/mutation_reply.rs`).

The `blocking_*` helpers already have this property for free: they wrap `spawn_blocking`, so their timeout races a join
handle too, and the blocking closure is never interrupted.

**Detached work a read re-issues needs a bound on what it leaves behind.** Each detached task stuck on a hung mount
holds a blocking-pool thread until the kernel answers, so a read the frontend repeats piles them up. Where the thread
is spawned deeper down (a volume's `get_metadata`, a link walk), `BlockingBudget::run` can't wrap it: take a
`BlockingBudget::try_hold` slot, move it INTO the detached work, and answer "couldn't check" when none is left. The
Suggested ops list adds a single-flight per destination on top (`agent/suggested_ops_checks.rs`).

**The one deliberate drop: an unlock.** `unlock_container` (over `../file_system/volume/unlock.rs`, which the agent tools' `unlock` calls too) drops the container's unlock
future on its 30 s budget or its cancel token, because detaching would be the bug here: a detached repo
unlock finishes behind the reply and keeps the password after the person was told it didn't. It's safe because
`PasswordLocked::unlock` is cancel-safe by contract (`crates/cmdr-fs/src/volume/password_locked.rs`): the slow part runs
on the blocking pool, which a drop never interrupts, and state is committed only after it returns, with no await
before the answer. The Keychain save is NOT part of the unlock: `unlock_within` calls `remember_password` only after an
`Unlocked` answer nobody cancelled, awaited to the end (a store write lands in the person's Keychain), and a Cancel that
lands as the unlock answers makes the container forget the password instead. `forget_container_password` is that
in-memory forget (the dialog's Cancel); `forget_saved_container_password` is the person's "forget it everywhere"
(`PasswordLocked::forget_saved_password`), answering the typed `PasswordForgotten`.

The dialog's Cancel reaches the token by name: the frontend picks an `unlock_id` per check and hands it to both
`unlock_container` and `cancel_container_unlock`, which share a small in-flight registry in `file_system/unlock.rs`. Two IPC calls
aren't ordered, so a cancel that overtakes its unlock leaves a cancelled token the unlock then claims (answering
`Cancelled` at once), and an unlock's guard removes its entry however it ends. A cancel that lands after its unlock
finished leaves a marker nothing claims; past 32 entries a cancel sweeps the cancelled ones, so they can't pile up.

### An optional leg gets a sub-budget, never the whole deadline

When a command has one leg that MUST answer and another whose failure it treats as non-fatal, the optional leg runs on
`deadline.fraction(divisor)`: a budget worth `1/divisor` of the deadline's original total, and never outliving what's
left of the parent. `scan_volume_for_conflicts` does this with `SOURCE_STAT_BUDGET_DIVISOR` (3), so the source stats
get 10 s of the check's 30 s and the mandatory destination scan keeps the rest.

Why it matters: sharing one `Deadline` lets a wedged optional leg spend everything, after which the leg that actually
answers the question fails instantly on an empty budget. The user then reads a timeout blamed on a device the command
never got around to asking (here: "couldn't read the destination" for a hung SOURCE share), which sends them debugging
the wrong end.
