# Network support details

Pull-tier docs for `cmdr-network`: architecture, flows, and decision rationale. Read this before any non-trivial work
here. Must-know invariants and gotchas live in `CLAUDE.md`.

Discover, browse, and mount SMB network shares on macOS and Linux, and hold the saved-server stores, the connect wiring,
and the one-shot credential seam that SFTP, WebDAV, S3, and NFS share. Why SMB's auth flow is shaped the way it is:
`docs/notes/smb-auth-flow-redesign.md`.

Frontend counterpart: `apps/desktop/src/lib/file-explorer/network/CLAUDE.md` for the network browser, share picker,
login form, and reconnect-manager state.

Reference: `benchmarks/smb/CLAUDE.md` is a standalone throughput benchmark of the third-party `smb` (smb-rs) crate, the
alternative we measured before standardizing on the in-house `smb2`. It has its own `Cargo.toml` and isn't part of the
app build.

## What the app hands in

The crate reads no global of the app's: `from_app.rs::FromApp` is everything it's handed, and `network_host::network()`
is where the app keeps the one it built (`host_wiring/network.rs`).

- **`live`** (`live_volumes.rs`): the registry with `VolumeNews`, who hears when a volume in it changes. One value,
  because every connect, disconnect, and edit needs both.
- **`host`**: the `VolumeHost`. Also the way to the open listings (`listings()`), the drive index (`indexing()`), and
  the runtime (`runtime()`), so none of the three is a field.
- **`events`**: `NetworkEvents`, hosts, the kernel-mount notice, and the two refusals that point at tampering (a share
  listing's, a direct connection's), which the app files in its security log.
- **`secrets`**: the store passwords are in. The app's is asked per call: the first read opens the system keyring, which
  must wait for the first password anyone needs.
- **`data_dir`**: `None` when the folder couldn't be made, and then nothing is saved.
- **`run`** (`ThisRun`): whether it's an E2E run, and whether an update explains a blocked dial. Functions, asked per
  call: the app learns the second one only after it handed this over.
- **`favorites_follow`**: re-keys the favorites on a moved share. ❗ Waited for, and ❌ not part of
  `VolumeNews::share_moved`: a pane that followed first would show an id no favorite has yet
  (`smb_move_landing_test.rs`).

The organization's policy on encryption comes as an argument (`smb_encryption::PolicyRequires`) at each of the three
calls that decide it, read right there.

**Decision/Why: the struct is for the border.** A function the app calls takes `&FromApp` when it uses most of it;
inside, one takes the field it uses (`&VolumeManager`, `&LiveVolumes`, `&dyn SecretStore`, the folder). A function that
took the whole value for one field would say nothing about what it touches, and its test would have to build all of it.

**Tests** hold a `testing::OwnNetwork`: an empty registry, a folder, and a file store of their own, and a record of what
was said (`news.said()`, `events.heard()`). So no two share a folder or a store. What they still share in one process is
this crate's own memory (the saved lists, the approved host keys and pinned certificates, the session passwords, the
discovery list, the notice ledger), so a test names servers no other test does, and the person's switches (direct
connections, required encryption), which a few cells flip for the whole process: `smb_switched_off*`, and some in the
upgrade, encryption, mount-gate, and share-back suites. Those need a process each, which nextest gives them. A test
whose subject is a pane, a running operation, or a command needs the running app, so it lives in the app's
`network_cells/`, over `beside_the_app()`; the scripted servers, saved entries, and signed-in fixtures both sides use
are `testing/`.

The app's tests link this crate without `cfg(test)`, so what guards a test here (no real keychain, no real mount) hangs
on `any(test, feature = "testing")`, and the app turns `testing` on as a dev-dependency.

## The public surface

`index-crate-isolation` caps it at exactly what's exposed (measured 2026-12-26, at the extraction, #2562). It's wide
because the app is thin above it: a public module per place kind and per question a command, an event mapping, or the
volume wiring asks, with the wire types behind it. Everything started `pub(crate)`, and only what the app couldn't
compile without was opened. Argue a new public item here first.

- **`smb_share_back`** (#2413): the app's unmount handler, eject, and "Forget" say what left and what a person let go
  (`note_left`, `let_go`, `let_go_of`, with `SmbServer::from_name` for the names), and the write engine's wait asks for
  the share back (`reopen`). The rest of it stays inside.
- **`smb_same_share::AppSamePlace`** (#2582): the app hands it to the volume host as the `SamePlace` seam's answer.

## Architecture

- **Discovery**: `mdns_discovery.rs`: Pure Rust mDNS using `mdns-sd` crate. Cross-platform. `discovery_gate.rs` decides
  when it browses and `discovery_cache.rs` holds what it found (§ "Discovery runs only while something needs it").
- **Manual servers**: `manual_servers.rs`: User-added servers via the "Add server" sheet. Parses addresses
  (`manual_servers_address.rs`), checks TCP reachability (`manual_servers_reachability.rs`), persists to
  `manual-servers.json`, and injects synthetic `NetworkHost` entries with `source: Manual` into the discovery cache as
  pinned hosts, except one saved without contact until its first mount (§ "A manual server saved without contact").
  Loaded at startup. An entry's `displayName` is a name a person typed, read through `label()` / `is_named()` (§ "A
  manual server's name").
- **E2E testing**: `virtual_smb_hosts.rs`: Injects 14 synthetic `NetworkHost` entries for smb2's consumer Docker
  containers. Hosts come from `SMB_E2E_{SVC}_HOST` (default `localhost`). Ports come from `SMB_E2E_{SVC}_PORT` when set,
  else `smb2::testing::*_port()` (which reads `SMB_CONSUMER_*_PORT`, default 10480+). `SMB_E2E_*_PORT` is the test-suite
  contract (same var the frontend fixture reads), so backend and fixture agree on which port to connect to. This matters
  inside Docker where containers listen on `:445` internally but `SMB_CONSUMER_*_PORT` would point at the host-side
  mapping. Gated behind `smb-e2e` Cargo feature. Never enabled in production.
- **Share listing**: Split across multiple files:
  - `smb_client.rs`: Top-level share-listing entry point; orchestrates guest -> stored password -> sheet auth flow;
    tries smb2 first, then the OS's own share-list tool (`os_mount::list_shares_cli_*`)
  - `smb_cache.rs`: in-memory cache for share lists, keyed by server address, plus the listing budget a caller that
    names none gets: the person's `network.timeout` (default 15 s) and `network.shareCacheDuration` (default 30 s), read
    from `settings.json` at launch and pushed live by `settings-applier.ts`
  - The OS's share-list tools, one per arm of `os_mount/platform/`: `macos/smbutil.rs` (`smbutil view -G`, for older
    Samba/NAS servers; its output parser is `smbutil_output.rs`, compiled for the tests everywhere),
    `linux/smbclient.rs` (`smbclient -L`, needs the `samba-client` package; `linux/distro.rs` knows the distribution's
    command to install it), and none on Windows yet. Only Linux's takes a password (`list_shares_cli_with_password`
    answers `None` on macOS)
  - The protocol layer under all of them is the `cmdr-smb` crate: the addr builder, the guest / authenticated
    `smb2::SmbClient` listing calls, the `classify_*` / `is_auth_error` classification, and the `ShareInfo` / `AuthMode`
    / `ShareListResult` / `ShareListError` vocabulary. `crates/cmdr-smb/DETAILS.md` says what belongs there and what
    stays here
  - `smb_upgrade.rs`: Upgrade OS-mounted SMB volumes to direct smb2 connections. Shared by four upgrade paths (startup,
    mount-time watcher, pane-open, manual "Connect directly"). Contains `register_smb_volume`,
    `resolve_and_register_smb_volume` (the shared resolve+creds+register used by all three fire-and-forget auto-upgrade
    paths, which signs in per `smb_server_address::auto_sign_in`), `try_smb_upgrade`, the per-volume upgrade lock, and
    the bounded mount-identity read (`smb_mount_identity.rs`, a seam: each OS reads which share a mount is its own way).
  - `smb_pane_upgrade.rs`: the pane-open upgrade. A pane landing on an OS-mounted share Cmdr hasn't upgraded tries the
    direct connection for that one share, behind a per-share cooldown (§ "A pane on an OS-mounted share tries the direct
    connection").
  - `smb_server_address.rs`: who a `statfs` server string is: what to dial (`resolve_server_address`, § "A server
    nothing has discovered is not dialed"), what to call it (`friendly_server_name`, `resolve_ip_to_hostname*`), which
    saved credentials go with it (`get_keychain_password`, `system_keychain_aliases`), and who an auto upgrade signs in
    as (`auto_sign_in`). Shared by `smb_upgrade.rs` and `smb_connect_directly.rs`, so the auto and manual upgrade paths
    can't disagree about which server a mount is.
  - `smb_share_label.rs`: what the UI calls a share ("private on Home NAS"), the one builder every surface calls (§
    "Mount path disambiguation for same-name shares").
  - `smb_connect_failure.rs`: why an smb2 connect didn't get in, read by type. A `Refusal` (who the attempt went out as,
    and whether sign-in or the share said no, with the log advice for each) or an `UpgradeFailure` (read off a
    `FailedDial` plus `MountEvidence` by `of_dial`, § "This Mac refusing the route"); plus `UpgradeError` and
    `log_direct_connect_failure`. Shared by `share_access.rs` and both upgrade paths (§ "An auth rejection says what was
    actually rejected").
  - `smb_connect_directly.rs`: the manual "Connect directly" upgrade, with Cmdr's stored credentials (or as a guest,
    where the mount is a guest's), the sign-in sheet's, or Finder's saved password. Behind the three
    `upgrade_to_smb_volume*` commands, the MCP `upgrade_smb_to_direct` tool, and the indexer's `ensure_direct_smb`. Owns
    `UpgradeResult` (§ "Connect directly answers a gone volume").
  - `smb_direct_switch.rs`: the per-share "Use Cmdr's fast direct connection" switch, read and set by volume id for the
    volume switcher, and what a flip of it or of the setting for every share does right now. Behind
    `get_smb_direct_connection_enabled` / `set_smb_direct_connection_enabled` / `allow_smb_direct_connection`. Owns
    `DirectConnectionSwitch` (§ "The per-share direct-connection switch", § "Switched off closes at once").
  - `smb_launch_upgrade.rs`: the upgrade of the shares the OS had mounted already, at launch and on each Servers visit:
    `shares_to_adopt` (the pass's pick from the kernel mount table), `AdopterTries` (one try per share per run),
    `UpgradePass` (one pass at a time) (`file_system/volume/backends/DETAILS.md` § "SMB auto-upgrade lifecycle").
  - `smb_switches.rs`: the two switches for every share, "Connect directly to SMB shares" and "Keep SMB shares inside
    Cmdr only", as the app last set them.
  - `smb_direct_off.rs`: which of the two switches covers a share (`switched_off`, `DirectOffScope`), and closing the
    sessions it covers (`note_session`, `close_*`). A leaf under every path that dials (§ "Switched off closes at
    once").
  - `smb_share_parent.rs`: "Show “..” in the top folder", where `..` out of a share leads and its per-share override, by
    volume id. Behind `get_smb_share_parent` / `set_smb_share_parent_row` (§ "Show “..” in the top folder"). Its pure
    rule and the share key (`ShareRef`, `names_share`) sit in the leaf `share_choices.rs`, shared with `known_shares`.
  - `top_folder_parent.rs`: where `..` leads out of every server's top folder (a share list, a share, a place, a
    bucket), on every listing's `listing-complete` and `listing-error` (§ "`..` out of every server's top folder").
- **Mounting** (`os_mount/`, a platform seam: `os_mount/platform/mod.rs` pins each arm's fns; `MountResult` and
  `MountError` are defined once in `os_mount/mod.rs`):
  - `os_mount/platform/macos/mount.rs`: macOS `NetFSMountURLSync` for native `/Volumes/` mounts, each success confirmed
    against `statfs` (§ "A reported mount counts once it's there"); also `unmount_smb_shares_from_host` (iterates
    `/Volumes/`, matches via `statfs`, unmounts via `diskutil`)
  - `os_mount/platform/linux/mount.rs`: Linux `gio mount` for GVFS-based user-space mounts, confirmed the same way. A
    server's Disconnect goes through the eject (`crates/cmdr-drives/DETAILS.md` § "Eject", "Linux: a GVFS share")
  - `os_mount/platform/windows/`: a mapped drive through `WNetAddConnection2W` (`wnet.rs`), Windows' saved sign-ins in
    Credential Manager (`credential_manager.rs`); the pure rules (letters, UNC and target names, Win32 codes) are
    `os_mount/platform/wnet_rules.rs`, compiled for the tests everywhere (§ "Windows mounting via mapped drives")
  - `os_mount/share_access.rs`: every OS's second opinion on a mount's "not found", asked of the server itself through
    `os_mount::mount_share`, the one async mount entry point every arm shares (§ "A share that says not found")
  - `os_mount/mount_watch.rs`: the `warn` while a mount call is stuck in the system's mount service. `mount_share` moves
    a `MountWatch` into the blocking work, so it logs every 15 s (`SLOW_MOUNT`) for as long as the call is out, even
    past `DEFAULT_MOUNT_TIMEOUT_MS` (the timeout frees the caller, not the thread), and once more with the total when
    the call returns. Why: after a network change macOS's `NetAuthSysAgent` can wedge until `killall NetAuthSysAgent`,
    NetFS mounts queue behind it, and before this an error report couldn't say which share was waiting or since when.
    Server and share go out marked (`LogPrivate`); ❌ never `error` level, which files a report. Unmounts don't use it:
    they go through `diskutil` under the eject tool's own deadline.
- **Server identity**: `server_identity.rs`: `SmbServer` (host + port, compared with `SmbServer::is`) is the one answer
  to "which SMB server is this"; `same_machine` is the name equivalence under it (mDNS service name, `.local` hostname,
  IP, enriched from the discovery state) and only answers "which MACHINE": one machine can run several servers, so a
  port-blind caller is a bug. Callers that still compare machines alone, because no port exists there: the Finder
  system-keychain aliases, the direct-connection opt-out list (`ShareRef` has no port), the OS-mount notice ledger, and
  the Linux GVFS mount check. Used by the mount-path disambiguation and the already-mounted short-circuit so
  string-shape differences can't split one server into two.
- **Auth** (platform-agnostic):
  - `keychain.rs`: SMB credential management. Keeps them in the `SecretStore` it's handed (see
    `crates/cmdr-secrets/CLAUDE.md` for backend details)
  - `system_saved_password/`: the password macOS (Finder) saved for a server, for a share list's sign-in, read only on a
    person's action (§ "The password macOS saved")
- **Dialing a saved place**: `dial_flights.rs`: one dial per place, however many callers ask (the core is
  `apps/desktop/src-tauri/src/saved_servers/mod.rs`, under both the `connect_saved_place` command and Ask Cmdr's
  `connect_volume`). A caller with no typed secret joins a dial already out; one carrying a secret waits it out, then
  dials its own; each caller's cancel lets only that caller go, and the dial is called off once nobody waits. Why: a
  saved place registers only when its dial lands, so "already registered?" can't guard the 30 s a dial is out, and two
  dials register two volumes. The dial runs on the app's runtime, ❌ never its first caller's: an Ask Cmdr turn's ends
  with the turn, under whoever joined. The place is free again however the dial ends, a panic included (`Landing`). The
  flight dials under an attempt id of its own, so a call-off can arrive before an SFTP or S3 dial (which reads the
  Keychain first) has filed it: `connect_wiring::call_off_early` marks the id so the attempt registers already
  cancelled.
- **Server places**: `server_places.rs`: every SFTP, WebDAV, S3, and NFS place, saved or live, from the stores and the
  volume registry, ❌ never the wire (`server_places`), a place's name and root (`saved_place_name`, `place_root`), and
  the one way its session goes (`disconnect_place_inner`). `server_volumes.rs` turns them into rows of the volume list.
- **Events**: `events.rs`: `NetworkEvents`, the one sender everything here reports through, a typed method per event
  (discovery, the OS-mount fallback notice). The payloads, their wire names, and the sink that emits them are the app's:
  `events/network_mapping.rs`, with `volume-connection-changed` and `volume-reconnect-requested` (Ask Cmdr handing a
  dropped volume to the frontend's reconnect manager) beside them.
- **State**: `known_shares.rs`: Connection history in `known-shares.json` (usernames, last auth mode, timestamps), the
  saved SMB share places (rows with a share name, § "Saved SMB shares"), plus the shares switched off Cmdr's direct
  connection (`direct_connection_opt_outs`). `smb_saved_shares.rs` is the wiring around the share rows.
  `server_guid.rs` + `smb_server_guid.rs` record which server each share row is on (§ "Which server a share is on").

## Platform strategy

- **mDNS discovery**: `mdns-sd` (pure Rust) on both platforms.
- **SMB share listing**: the `smb2` crate on both platforms.
- **CLI fallback**: `smbutil view -G` on macOS, `smbclient -L` (from `samba-client`) on Linux.
- **Credential storage**: the `secrets` module everywhere: Keychain on macOS, Secret Service with an encrypted-file
  fallback on Linux, Credential Manager on Windows (plus Windows' own SMB entry, shared with Explorer).
- **Mounting**: `NetFSMountURLSync` → `/Volumes/` on macOS, `gio mount` → `/run/user/<uid>/gvfs/` on Linux,
  `WNetAddConnection2W` → a drive letter on Windows.

## Key decisions

### Discovery runs only while something needs it

An idle Cmdr browses nothing: no `mDNS_daemon` thread, no `mdns-event-loop` thread, no multicast queries. Measured
saving: `docs/notes/performance/mdns-browse-gating-2026-09-27.md`.

- **The gate** (`discovery_gate.rs`): every need holds a `DiscoveryLease`. The first lease starts the browse; after the
  last one drops, it lingers `LINGER` (10 s) and stops, so a pane that leaves the Servers view and comes straight back,
  or back-to-back upgrades, don't restart it. `BrowseGate` is the pure state machine (tested in
  `discovery_gate_test.rs`); `transition` carries out each step under the gate's lock, so a start and a stop can't land
  in the opposite order they were decided in.
- **The holders**, each for exactly its need:
  - The Servers list (a pane on `smb://`, `servers-list-pane.svelte.ts`): the frontend counts the panes showing it
    (`holdDiscoveryForServersView`) and sends `set_servers_view_shown` on the first and the last. A reloaded page sends
    its own truth from `initNetworkDiscovery`.
  - Every upgrade's `smb_server_address::discover_server`, for the whole dial (§ "SMB upgrade waits briefly for mDNS to
    warm" under Gotchas).
  - The startup upgrade pass, across its `wait_for_mdns_ready`.
  - A 10 s warm-up at launch (`LAUNCH_WARM_UP`) for returning users, so the Servers view opens on known servers.
- **The cache** (`discovery_cache.rs`) outlives the browse. Each browse gets a number, and an mDNS entry records the
  browse that last saw it and the one that last resolved it. Events from a stopped browse are dropped by number, so a
  late one can't write into the next browse. 10 s into a browse (`SETTLE_AFTER`), cached hosts it hasn't seen are
  dropped with `network-host-lost`.
- **Display vs. identity** (David's call, 2026-09-27): showing a cached server is fine; merging or matching two servers
  is not. `cached_discovered_hosts` (display: `list_network_hosts`, `friendly_server_name`) returns everything;
  `fresh_discovered_hosts` (every identity reader: `same_machine` callers, mount dedupe, credential keying and aliases,
  the per-share switch, the saved-server union) returns only pinned hosts and mDNS hosts the RUNNING browse resolved. A
  new browse's resolution replaces the cached address rather than merging with it, or an address from an earlier browse
  would ride along as fresh. Why stale pairings are dangerous: an IP reassigned to another server would hand it the
  first one's mount, index, or password.
- **Pinned hosts** (manual servers, E2E virtual hosts, through `on_host_found`) come from config and are always
  evidence.

### Lazy startup gated on the user toggle and the first-trigger flag

Two settings shape it:

- **`network.enabled`** (boolean, default `true`): top-level user toggle in `Settings > Network > SMB/Network shares`.
  When `false`, the picker shows "Network (disabled)", nothing browses whoever holds a lease, and no proactive smb2
  upgrades happen.
- **`network.firstTriggerDone`** (boolean, default `false`, hidden): tracks whether we've already performed a gated
  network action. Persisted across launches.

The runtime mirror of `network.enabled` lives in `network::NETWORK_ENABLED` (`AtomicBool`), and
`set_network_enabled_flag` also tells the gate. `lib.rs::setup` seeds it from the persisted settings;
`commands::network::set_network_enabled` keeps it in sync with the live toggle. `cmdr_network::is_network_enabled()` is
the runtime accessor.

At startup, the warm-up browse runs only if `network.enabled && (firstTriggerDone || smb-e2e feature)`. On a fresh
install, `firstTriggerDone == false` so we stay quiet and the macOS "Cmdr wants to find devices on local networks"
prompt doesn't fire at app launch.

The frontend calls `note_network_action` when the user takes a network action: opening the Servers view or "Connect to
server…", or hitting the OS-mount → direct-smb2 upgrade indicator. It reloads the manual servers and runs the upgrade
pass, and the frontend flips `firstTriggerDone = true`. The browse that fires the OS prompt is the Servers view's own
hold, or the upgrade's.

`set_network_enabled(false)` stops the browse and clears the cache, emitting `network-host-lost` events so the frontend
store empties. `set_network_enabled(true)` resumes the browse if a Servers view is holding it.

The E2E build feature (`smb-e2e`) bypasses the first-trigger gate so virtual SMB hosts are populated before tests run.

### `NetFSMountURLAsync` for SMB mounting (not `mount_smbfs` CLI)

Non-blocking (UI stays responsive), credentials passed via secure API (not exposed in process list), native Keychain
integration, and structured error codes instead of parsing stderr. Requires custom Rust FFI bindings for
NetFS.framework. Linux uses `gio mount` (GVFS) instead.

### Custom auth UI with Keychain integration (not system dialog)

Full UX control (login form appears in-pane), smart defaults (pre-fill username from connection history), and
guest/credentials toggle. `keychain.rs` stores through the `SecretStore` handed in, for platform-agnostic credential
storage (macOS Keychain, Linux Secret Service, encrypted file fallback). Passwords never stored in our settings file.
`CMDR_SECRET_STORE=file` forces the plain file backend in dev and E2E builds (set by `tauri-wrapper.ts`); release builds
ignore it (`crates/cmdr-secrets/CLAUDE.md`).

To make this hold, every NetFS mount sets `UIOption = NoUI` (`open_option_entries` in `macos/mount.rs`). Without it,
NetFS hands auth _failures_ to NetAuthAgent even when we pass explicit credentials: the agent pops a system dialog ("You
entered an invalid username or password...") on top of Cmdr, blocks the mount call while open, and returns
`kNetAuthErrorInternal` (-6600) when dismissed. With `NoUI`, the same failure returns immediately as a typed code
(`error_from_code` maps -6600 → `AuthFailed`, which a guest's attempt reads as `AuthRequired`, and -6004
`kNetAuthErrorGuestNotSupported` → `AuthRequired`) and the frontend renders its own login form.

### `smb2` for SMB share enumeration (not `pavao`/libsmbclient, `smb-rs`, or `smbutil`)

MIT license (compatible with BSL, allows dual-licensing for enterprise), pure Rust (no C dependencies), async-native (we
run it on tokio, its default runtime; it also runs on smol), cross-platform, and typed errors (`smb2::Error` variants vs
string pattern matching). David's own crate, a single dependency replacing the old `smb` + `smb-rpc` pair.
`smb2::list_shares()` returns pre-filtered disk shares with clean `String` fields (no NDR parsing needed). Fallback to
`smbutil`/`smbclient` is available for older Samba servers where smb2's RPC fails.

### Fix share-enumeration gaps in `smb2`, not via native macOS SMB SPI

The dominant trigger for the smbutil/smbclient fallback was an `smb2` bug: it failed to reassemble a `NetShareEnum`
srvsvc reply that a server split across multiple DCE/RPC fragments (older Samba / NAS firmware with many shares or long
comments returned `STATUS_BUFFER_OVERFLOW`, which smb2 treated as fatal). `smb2 0.11.3` fixes this (fragment reassembly

- `STATUS_BUFFER_OVERFLOW` follow), so those servers now enumerate over the pure-Rust path and never reach the fallback.
  The end-to-end regression test is `smb_client.rs::integration_tests::smb_integration_many_shares_enumerate_via_smb2`
  (lists 50 guest shares through Cmdr's own `list_shares` entry point).

We considered a native macOS SMB-enumeration API to drop the smbutil shell-out entirely, and rejected it. The auth half
exists only as **private SPI** (`SMBClient.framework`'s `SMBOpenServerEx`, no public headers), and the enumeration half
(`NetShareEnum` srvsvc + `RapNetShareEnum` legacy RAP, the exact path old servers need) is **not a framework API at
all**: it lives inside the `/usr/bin/smbutil` binary, so we'd link a fragile private framework for auth and still
reimplement enumeration ourselves. Since smb2 already owns that domain (in supported, cross-platform Rust), fixing the
root cause there is the cleaner path. Full evidence (disassembly, SDK header grep, in-memory-auth probe against the
Docker containers, effort estimate): `docs/notes/spike-native-smb-share-enumeration.md`.

Landing the smb2 fix also let us **drop the leaky macOS authed-smbutil path** (the `//user:password@host` URL leaked the
cleartext password into `ps`-readable argv). See the "smbutil / smbclient fallback" credential-channel note below.

### Always use IP when available

Always pass the resolved IP from mDNS discovery when one is available; fall back to the hostname otherwise. The `.local`
resolution that fallback needs is `cmdr_smb::smb_addr`'s, and the reason for it lives with that code.

### Guest-first auth flow

1. Try anonymous/guest access first, ❗ only when the caller passed no credentials
2. On auth error → check stored credentials
3. If no stored creds → prompt user
4. Never assume "guest only"; always offer "Sign in as…" when guest succeeds (can't distinguish guest-only from
   guest-or-creds at probe time)

❗ **"Sign in as…" sets that preference too** (`set_smb_account_preference` → `manual_servers::set_account`, saving the
host when nobody typed it in; `None` is "Browse as guest" and clears it). ❗ It takes the whole `NetworkHost` and saves
it where it's DIALED (`manual_servers::dialable_server_of`: its hostname, else its IP, on its port), ❌ never its
`name`: a discovered host's name is its Bonjour display name, and saving `SMB Test (Auth)` on 445 as an address made the
Servers list dial it literally (`NT_STATUS_INVALID_PARAMETER`). `get_username_hint` reads it back the same way. Every
store read goes through `manual_servers_dialable.rs::usable_entries`: an entry whose address isn't a hostname or IP is
logged once, then becomes the discovered host it names (by `same_machine`, keeping its account) or is skipped, so
nothing dials it, and the next write persists the repair. So does a sign-in that got a refused SHARE mounted
(`share-mount.svelte.ts`'s `remountWith`): without it, a share guests can list but not open asked for the password on
every mount (cmdr-reports#27). And a pane listing with no account typed this time signs in as the preferred account with
its session credential (`share_list_sign_in::list_for_pane`, over `keychain::session_credentials`: a sheet's answer or a
password this session already read). Without both, a later listing listed as guest, and "Sign in as testuser" read "as
guest" three seconds later.

❗ **Credentials skip guest, always** (`GuestAttempt::given_credentials`, applied before both the smb2 legs and the CLI
fallback, which lists as guest). Credentials are the question: someone pressed "Sign in as…" or the listing is using the
stored password. On a `map to guest = bad user` Samba a guest leg "succeeds" with the guest's list, which came back in
place of the account's.

❗ **Except for a host someone typed an account for** (`manual_servers::typed_username`, set by the add or edit sheet or
an `smb://user@host` address). The listing commands pass `smb_client::GuestAttempt::Skip` for it: no guest attempt, no
guest listing from the cache, and no CLI fallback (which lists as guest). Without credentials the answer is
`AuthRequired`, so the frontend tries the password macOS saved for that account (§ "The password macOS saved") and then
the sheet, prefilled with that account (`get_username_hint`, where the typed account wins over the share history). The
reason: on a `map to guest = bad user` Samba, guest "succeeds" with an almost-empty list, and the person already said
they want to sign in (cmdr-reports#7). The match is `SmbServer::is` (the entry's port, and its machine under any name),
so a Bonjour-named twin of a typed IP counts once discovery has paired the two.

### The password macOS saved

A server Finder signed in to with "Remember this password in my keychain" has an SMB internet password in the login
keychain, which Cmdr's own store can't see (`crates/cmdr-secrets/src/system_keychain_smb.rs`). Share lists used to list
such a server only by riding Finder's open session (`smbutil view -N`, § "smbutil / smbclient fallback"), so once
Disconnect unmounted its shares the server asked for a sign-in with an empty username. `system_saved_password/` reads
Finder's item for a share list:

- **The account, attributes only** (`account_for`, the `system_saved_smb_account` command): no prompt, so every sheet
  round asks it. It pre-fills the username, and its `can_try` says whether "Use the password macOS saved" may be
  offered: ❗ `false` once this run asked macOS and got nothing usable, so the button is never inert.
- **The password, a consent-dialog read** (`read_once`, through `share_list_sign_in::list_with_system_saved_password`,
  the `list_shares_with_system_saved_password` command). ❗ **Only a person's action reaches it**: it takes a
  `PersonAsked` (`system_saved_password/person_asked.rs`), whose one constructor the root `clippy.toml` refuses
  everywhere but in the app's `commands/system_saved_password.rs`, with a reason per command. So a background thread,
  prefetch, upgrade sweep, or launch path has none to pass, and one that made its own would fail clippy, whatever name
  it imported it under. **Decision** (David, 2026-11-27): a surprise Keychain prompt off a person's action "would be
  awkward", so ❌ the pane listing's ladder never tries it on its own: `list_directory_for_pane` also runs for a
  restored tab at launch. The frontend calls the command where the sheet would open (the listing a person started, the
  error screen's Sign in, the sheet's button).
- **Once per server per run, a denial included** (its own `ReadOnce`, keyed by `server_identity::credential_key` of the
  discovery name); a hit stays in memory so a retry after a server that didn't answer asks nothing, and a password the
  server turned down is dropped (`drop_rejected`) so the button stops offering it.
- **A typed account signs in only as itself** (`list_with`): the prompt-free account check runs first, so another
  account's saved password costs no consent dialog.
- **A listing that went through files the account as the server's session credential** under `names_for_sheet_answer`,
  exactly where a sheet's answer goes, so the re-list and the mounts after it sign in with it. ❌ It isn't copied into
  Cmdr's store: nobody ticked Remember, and macOS keeps it (its "Always Allow" silences the next run's ask).

Pinned by `system_saved_password/tests.rs` (the one ask, a miss remembered, another account never read). On Windows the
account comes from Credential Manager (`saved_account`) and `can_try` is always `false` (`READS_PASSWORD`): Windows
keeps the password for its own sign-in. On Linux both answer nothing. The Finder read in `smb_connect_directly` (the
"Connect directly" upgrade) is a separate door with its own priming dialog, and takes a `PersonAsked` too.

### smbutil / smbclient fallback

`smb2` crate may fail on older Samba servers with RPC incompatibility. Classify error as `ProtocolError`, then try a
platform-specific CLI fallback. Three error classes are NOT protocol errors and must not trigger the fallback (each kept
the fallback warn crying wolf when misclassified):

- A server name that doesn't resolve: smb2 (0.44+) answers `Error::HostLookupFailed`, which `classify_error` maps to
  `ShareListError::ResolutionFailed` ("couldn't find it on the network"), and the authenticated leg skips `smbclient -A`
  for it too: the CLI asks the same resolver. Before, it was an `Io` that read as "Something went wrong" (ERR-VPGWJ, a
  saved `NUC8`). The upgrade path reads it as `UpgradeFailure::HostNotFound`, a mounted volume's fresh dial as
  `DeviceDisconnected`. Pinned by
  `smb_client_test.rs::a_name_that_does_not_resolve_is_resolution_failed_without_a_cli_fallback`.

- A refused/unreachable TCP connect: `cmdr_smb::classify_error` maps `smb2::Error::Io` with `ConnectionRefused` /
  `HostUnreachable` / `NetworkUnreachable` io kinds to `ShareListError::HostUnreachable`, so an offline server skips the
  fallback (the same dead port refuses any client).
- A guest/anonymous SessionSetup the server rejects on auth grounds: macOS smbd answers with
  `STATUS_ACCOUNT_RESTRICTION` (0xC000006E), and smb2 ≥0.13.1 classifies the whole logon-rejection NTSTATUS family as
  `ErrorKind::AuthRequired`, so `is_auth_error` routes it to the credentials path (keychain → prompt) instead of the CLI
  fallback. Pinned by `crates/cmdr-smb/src/errors.rs::test_guest_rejection_status_is_auth_error`.

A server that hangs up on smb2's NEGOTIATE (ERR-BAJ53) is the one lost connection that also takes the guest fallback.
smb2 reports any dropped socket as `Error::Disconnected`, with no phase, so on a lost connection (`Disconnected` /
`SendFailed`) `smb_client::negotiate_hang_up` dials once more through `cmdr_smb::connection::probe_server_guid`, which
sends ONLY a NEGOTIATE (each step capped at 3 s; reusing it keeps `cmdr-smb`'s capped surface as is). If that drops too,
the server is online but won't speak SMB2, most likely an SMB1-only box, and the listing answers
`ShareListError::ProtocolUnsupported` instead of `HostUnreachable`. The phase is what the probe's own call proves, ❌
never a message match. A failed TCP connect, a silent server, or a reply smb2 reads keeps the listing's own
classification. `list_shares_uncached` then runs the guest CLI fallback (macOS `smbutil` still speaks SMB1), under the
same guest-only and encryption gates as `ProtocolError`; when the CLI can't list it either, `ProtocolUnsupported` stays
the answer, since its words point at the protocol. The authenticated leg probes too, and on Linux it prefers
`ProtocolUnsupported` over `smbclient -A`'s own refusal.

The fallback paths:

- **macOS:** `smbutil view -G -N` (guest) or `smbutil view -N` (`list_shares_cli_on_open_session`: it rides a session
  macOS already has open to the server, a share Finder mounted, and reads no Keychain item, so with every share
  unmounted it answers `AuthRequired`; verified by David's QA, macOS 26, 2026-11-27). Its account is nobody Cmdr can
  name, so the listing names no account (`share_list_sign_in::guest_leg_account`), ❌ never "as guest". **No
  authenticated smbutil fallback**; see the credential-channel note below.
- **Linux:** `smbclient -L` (from `samba-client` package), guest or authenticated. If `smbclient` is not installed,
  returns a `MissingDependency` error with a distro-specific install command (detected via `/etc/os-release`). The Linux
  arm's `list_shares_cli_*` delegate to it.
- **Other platforms:** stubs return `ProtocolError`.

When smb2's authenticated listing returns empty or errors, the fallback diverges by platform
(`smb_client.rs::list_shares_smb2`): **Linux** retries via `smbclient -A` (safe authfile); **macOS** surfaces the
underlying smb2 failure (classified via `classify_error`, or `AuthFailed` on an empty result) so the user gets a real
error and can still mount through the secure NetFS path.

**Credential channel (keeping the password out of argv):** `smbclient` gets credentials via a 0o600 temp authentication
file passed as `-A <file>` (`os_mount/platform/linux/smbclient.rs::write_smbclient_auth_file`), never `-U user%pass`, so
the password never lands in the world-readable process argument list (`ps aux` / `/proc/<pid>/cmdline`). The temp file
is created inside the blocking task and dropped (unlinked) the moment the call returns, success or error.

`smbutil` has **no argv-free channel** for an explicit password: `smbutil view` only accepts the password embedded in
the `//user:password@host` URL (per `man smbutil`), `nsmb.conf`/`~/.nsmbrc` has no password keyword (per
`man nsmb.conf`), there's no password env var, and the interactive prompt (omit `-N`) reads via `getpass()`/`/dev/tty`
which a TTY-less spawned child can't feed reliably. So Cmdr **never shells out to smbutil with an explicit password**:
`build_smbutil_url` only ever builds passwordless `//host` / `//host:port` URLs, used by the guest (`-G -N`) and
open-session (`-N`) paths. The old URL-embedded-password leak is closed. The primary macOS mount path
(`NetFSMountURLSync`) and smb2 share enumeration also never expose the password.

### Requiring SMB encryption

"Always require SMB encryption" (`network.requireSmbEncryption`, default off) or the managed policy's
`RequireSMBEncryption`: `smb_encryption.rs` ORs the two (`effective`) into `cmdr_smb::SmbEncryption`, which every SMB
session Cmdr builds reads at that moment (`crates/cmdr-smb/DETAILS.md` § "Requiring encryption"). Inputs: the stored
setting at launch (`init`, beside `load_smb_link_consents`, before any volume is built), the settings applier's push
(`set_require_smb_encryption`), and each policy change (`policy_effects.rs`). ❗ A session that's up keeps going until
it's rebuilt; nothing is torn down on a flip (it would cut a running copy).

What changes in this module while it's on:

- **No CLI fallback at all** (`smb_client.rs::cli_fallback_allowed`): not the guest `smbutil view -G` on a
  `ProtocolError`, not the open-session `smbutil view -N`, and not Linux's `smbclient -A`. The CLIs know nothing about
  the requirement, so their answer would come over a connection nobody checked.
- **A guest listing refused for encryption reads as `AuthRequired`** (`guest_refusal_wants_an_account`): a guest session
  has no keys, an account's may, so the frontend takes it to the Keychain and the sign-in sheet as it does for any guest
  refusal. A server that can't encrypt at all then refuses the account too, and that listing answers
  `ShareListError::EncryptionRequired` with its own words (`errors.shareList.encryptionRequired`).
- **A direct connection refused for it is `UpgradeFailure::EncryptionRequired`**, a stuck reason with its own sentence
  and no retry button (§ "Telling the user about a kernel-mount fallback"). Pinned by
  `smb_client_test.rs::smb_integration_required_encryption_sends_a_guest_listing_to_sign_in` against the `guest` and
  `auth` fixtures (verified on smb2 0.41.0, 2026-11-05).
- **The kernel mount is browsed only once it proves encrypted** (`smb_mount_gate.rs`, #966). macOS (or GVFS) negotiates
  the mount on its own terms, and against a server that only offers encryption it runs in the clear, so a share whose
  direct connection is refused, switched off, or not up yet would otherwise be browsed unencrypted.
  - **Decision**: refuse, ❌ never browse with a warning. The setting promises Cmdr doesn't use an unencrypted SMB
    connection, and `RequireSMBEncryption` makes the same promise to an organization. Not hostile in practice: Samba and
    most NAS boxes offer a cipher, so an account's direct session encrypts and replaces the mount within seconds.
  - **How**: under the requirement, `mount_volume` / `os_mount_volume` register an SMB kernel mount as an
    `UnverifiedSmbMount`, which answers `VolumeError::EncryptionRequired` (the pane's "This share's connection isn't
    encrypted" with "Open SMB settings"; a transfer's own stopped state). A background probe reads
    `smbutil statshares -m <root>` (`SMB_CURR_ENCRYPT_ALGORITHM`: `OFF`, or the cipher, like `AES-128-GCM`) and hands an
    encrypted mount to the plain `LocalPosixVolume`. A listing or stat waits for that same probe, so a pane opened
    meanwhile lists normally. ❗ Fail closed: a probe that can't tell (no row, a hung mount, Linux's GVFS, which says
    nothing about encryption) keeps the share refused (verified on macOS 27.0.1 against the `auth` fixture, a copy of it
    with `smb encrypt = required`, and a QNAP, 2026-11-05; snapshots in `smb_mount_gate_test.rs`).
  - **Every SMB kernel-mount volume is built there**: `mount_registration` (sweep, mount watcher, adoption),
    `cmdr_drives::startup::register_volumes`, Linux's mount watcher, and
    `smb_direct_switch::serve_without_direct_connection`.
  - **A flip applies at once** (`smb_encryption::apply` → `follow_requirement`): each SMB kernel mount swaps between the
    plain mount and the gate through `register_replacing_predecessor`, so work running on it finishes and open panes
    re-list. Unlike a direct session, the mount's own session can't be rebuilt by Cmdr, so waiting for "the next
    session" would never come. The gate also reads the switch per call, so a lifted requirement lists at once.
  - **The pane heals when the direct session lands**: live retry starts a new spell on `os_mount` → `direct`
    (`apps/desktop/src/lib/file-explorer/pane/connect/live-retry.svelte.ts`).
  - **No slow-connection notice for a refused mount**: `register_smb_volume` skips it when the direct connection was
    refused for encryption and `smb_mount_gate::refuses` the mount, since "you're still connected through macOS" would
    be untrue; the pane's refusal says why. An encrypted mount still gets the notice.

### A listing names each share once

Gotcha: a server can list one share name twice, and a share list keys its rows on the name (a listing's names are
unique), so the repeat crashed the window with Svelte's `each_key_duplicate` (cmdr-reports#81: a Mac on macOS 27,
authenticated listing, 6 disk shares; verified on 0.55.0 by rebuilding its frontend and mapping all three crash stacks
to that `{#each}`, 2026-10-23). Why the backend owns it: every fresh listing, smb2 or a CLI fallback, leaves
`smb_client::list_shares` through `with_unique_share_names` before it's cached, keeping the first of the names that fold
together (NFC, case-insensitive, the fold `smb_volume_id` keys a share by). Pinned by
`smb_client_test.rs::a_share_the_server_lists_twice_reaches_the_pane_once`.

### No persistent connection pool

smb2 connections are lightweight (one `SmbClient` per connection) and created on-demand. Caching is at the share list
level (`network.shareCacheDuration`, default 30 s), not TCP connection level.

### In-memory credential cache

After first credential fetch, credentials cached in `CREDENTIAL_CACHE` (LazyLock + RwLock). Prevents repeated
Keychain/secret-service round-trips during session. Cache keyed by `"smb://{server}/{share}"`.

### Credential storage via `secrets` module

All credential storage backends live in `crates/cmdr-secrets`. `keychain.rs` is platform-agnostic and works over the
store it's handed. The `is_file_backed()` check (used by the frontend to show a one-time info toast when the store fell
back to a file for lack of a keyring) asks the app's `secrets::is_file_backed()`.

### "Sneaky mount" for SmbVolume

When the user mounts an SMB share, we establish a parallel smb2 connection alongside the OS mount. The OS mount provides
Finder/Terminal/drag-drop compatibility, while Cmdr's file operations use the smb2 session for better performance and
fail-fast behavior. The `SmbVolume` is registered in `VolumeManager` before the FSEvents watcher fires, using `register`
(overwrite). When the watcher fires, `register_if_absent` is a no-op since the SmbVolume is already registered. See
`crates/cmdr-smb/src/volume/mod.rs` for the implementation.

### `register_replacing_predecessor` retires the displaced volume; it never unmounts it

Every `NSWorkspaceDidMountNotification` on an SMB share triggers a fresh `register_smb_volume` cycle, the user can
re-trigger the same path via manual "Connect directly", and the startup upgrade pass can land on an already-direct
volume. `register_replacing_predecessor` (in `smb_upgrade.rs`) is the one place a new `SmbVolume` takes an occupied
slot, and the one place a switched-off share's slot goes back to a `LocalPosixVolume`
(`smb_direct_switch::serve_without_direct_connection`): it `register`s the new volume and calls `Volume::on_superseded`
on the instance the registry hands back, through `connect_wiring::register_retiring_displaced`, which every other
network install uses too. ❌ Never retire what a `get` found beforehand: two installs of one place can race, and the
volume registered in between would keep its background work for good. Both `register_smb_volume` and `try_smb_upgrade`
route through it. It also emits `volumes-changed` after registering: the after-sign-in and already-mounted upgrade paths
have no FSEvents mount event to ride, so without the explicit broadcast the frontend keeps the stale `os_mount` dot on a
volume that's already `direct`.

**The open panes on the share are re-read through the new backend.** After `register` (unless the registry kept the
incumbent), `Listings::respell_on_volume` re-lists every cached listing on that volume id. A listing the kernel mount
produced carries its spelling in its own path and every entry path (the kernel decomposes every name), which the direct
connection, matching names byte-for-byte, misses: without the re-read, every accented entry in a pane open during the
upgrade opened nowhere. How the re-read re-keys the listing and tells the pane: `crates/cmdr-listing/DETAILS.md` § "A
pane path the volume stores another way". Pinned end to end by the Docker cell `smb_upgrade_respell_test.rs`.

**A replace is not a disconnect, and the predecessor's session must survive it.** The full lifecycle contract, the
in-flight holders it protects, and the id-scoped parts that do retire live in `file_system/volume/backends/DETAILS.md` §
"Supersede vs. unmount", the canonical doc, next to the `SmbVolume` code that implements it.

**Gotcha**: the `Volume::on_superseded` DEFAULT delegates to `on_unmount`, which uses `blocking_write()` /
`blocking_lock()` because its FSEvents-thread call site (`cmdr_drives::platform::lifecycle::handle_volume_unmounted`) is
sync. Inside `register_retiring_displaced` we're in an async context, so a direct call would panic ("cannot block_on
within a runtime") for any backend that hasn't overridden the hook. The helper wraps the call in
`tokio::task::spawn_blocking(...).await` so the lock acquisition runs on the blocking-thread pool. Don't switch back to
a direct call.

### Windows mounting via mapped drives

`os_mount/platform/windows/` mounts a share the way Explorer's "Map network drive" does: `WNetAddConnection2W` maps
`\\host\share` to a drive letter, and the drive watcher brings the drive in like any other
(`crates/cmdr-drives/DETAILS.md` § "Windows: drive arrival and removal"). The mount path is the drive's app root
(`Z:/`); `register_smb_volume` then tries the direct smb2 session on top, keyed by the drive table's id
(`smb_mount_identity/platform/windows.rs`).

- **Decision/Why: a free letter, ❌ not a letterless connection** (David's brief, task 45 of
  `docs/specs/windows-port-plan.md`). A mount should be what it is on macOS: visible to every app, a switcher row, and
  an arrival the watcher hears. A deviceless `\\server\share` connection is none of those. Letters go from `Z:` down to
  `D:`, as Explorer and `net use *` pick; a taken or remembered letter (`ERROR_ALREADY_ASSIGNED`,
  `ERROR_DEVICE_ALREADY_REMEMBERED`) moves to the next.
- **Not remembered, no dialog**: flags `0`, so the mapping ends at sign-out like a macOS mount ends at restart, and
  Windows shows nothing of its own (the `NoUI` rule's twin); every refusal is a Win32 code read by number
  (`wnet_rules::read_connect_code`): 1219 is `SignedInAsAnother`, 1272 (guests blocked by default) is `AuthRequired`,
  access denied is `PermissionDenied` for an account. A server off 445 is `PortNotSupported`: Windows' SMB client dials
  445 only.
- **Already mapped**: a letter mapped to the same whole share (server by identity, share folded) answers
  `already_mounted`, whoever mapped it. Disconnect (`os_mount::unmount_host_shares`) takes every letter mapped to the
  server's shares through `WNetCancelConnection2W`, unforced, as macOS unmounts Finder's mounts too. Windows has no SMB
  mount table (`volumes::smb_mounts` answers nothing), so a Servers row asks `os_mount::smb_mounts_from_host` (the
  mapped letters here, the mount table and GVFS's list elsewhere) before it offers Disconnect. ⏏ on a mapped share takes
  its one letter (`os_mount::platform::unmap_drive`, the eject's "unmount tool" in
  `crates/cmdr-drives/src/eject/platform/windows.rs`); a share with no letter lets go of its UNC root instead. Which
  letter: `crates/cmdr-drives/DETAILS.md` § "Eject".
- **Mapped again in the same session** (#1905): the share's session outlived its letter on the UNC root, so the upgrade
  has nothing to dial and tells the registry about the new letter instead (`VolumeManager::note_mapped_letter`).
- **Every letter Cmdr maps or takes away drops the cached drive table** (`volumes::forget_drive_table`): a letter reused
  within its 2 s would otherwise read as the share it mapped before.
- **The direct session sits at the letter's root** (`Z:/`, `wnet_rules::drive_root`): `cmdr-smb`'s path conversion reads
  a drive-led path as absolute on a drive-rooted mount, or `Z:/` went to the server as a share path (real-Windows check,
  2026-12-08: "Path not found: Z://Z:/").
- **Credential Manager, shared with Explorer**: Remember on a server-wide sign-in (`keychain::save_credentials` with no
  share) also writes Windows' own entry, a `CRED_TYPE_DOMAIN_PASSWORD` credential whose target is the host as a UNC path
  names it (`wnet_rules::credential_target`, what `cmdkey /add:<host>` writes), and Forget deletes it
  (`os_mount::{remember_os_sign_in, forget_os_sign_in}`, no-ops elsewhere). A mount that names no account signs in with
  that entry, so a password saved in Explorer opens the share in Cmdr too. ❗ A domain credential's password is readable
  only by Windows' authentication packages (learn.microsoft.com `CREDENTIALW`, read 2026-12-07): Cmdr reads its ACCOUNT
  (the sign-in sheet's pre-fill, `system_saved_password`) and keeps its own copy for smb2. A test build writes nothing
  through the hooks (`cfg!(test)`); `credential_manager_test.rs` uses a `cmdr-test-…invalid` target, in its own file so
  CodeQL skips its test passwords (the macOS-target scan reads this Windows module without cfgs, so an inline
  `#[cfg(test)]` module counts as shipped code).
- **Unverified on a real desktop** (2026-12-07): the whole arm is pinned by `wnet_rules_test.rs` on every OS and
  `credential_manager_test.rs` on the Windows lane; the end-to-end flow waits on the real-Windows QA pass.

### Linux mounting via GVFS

`gio mount` is used for user-space SMB mounting on Linux. It requires the `gvfs-smb` package. If `gio` is not available,
a helpful error message is returned. Mounts appear under `/run/user/<uid>/gvfs/`.

The password is fed to `gio mount` through the child's **stdin** (`run_gio_mount` spawns `gio` directly with a piped
stdin), never via a shell command line. An earlier `sh -c "echo 'PASS' | gio mount …"` shape leaked the cleartext
password into the process argument list (`ps` / `/proc/<pid>/cmdline`), the same argv exposure the macOS smbutil path is
careful to avoid. The already-mounted check (`find_gvfs_mount` → `match_gvfs_mount`) reads the GVFS folder names and
compares servers by identity (`server_identity::same_machine`), so a share mounted under one name (for example by
Nautilus using the hostname) is recognized when we look it up by another (the IP). It also matches port and account: a
guest lookup takes any account's mount of the share, an account lookup only its own.

### `HostSource` enum on `NetworkHost`

`NetworkHost.source` distinguishes mDNS-discovered hosts (`Discovered`, default) from user-added ones (`Manual`).
Defaults to `Discovered` via `#[serde(default)]` for backward compatibility with existing serialized data. The frontend
uses this to determine which hosts show a "Remove" option and to skip mDNS resolution for manual hosts.

### Concurrency strategy for persistence stores

`known_shares.rs` uses an in-memory `Mutex<KnownSharesStore>` as single source of truth. Disk is a snapshot of the
in-memory state, so concurrent mutations are safe (the mutex serializes all in-memory updates).

`manual_servers.rs` uses a file-based read-modify-write pattern (no in-memory cache of the entries; only the typed names
are mirrored, for share labels, `manual_servers_names.rs`). A global `STORE_LOCK` mutex protects the entire
read-modify-write cycle to prevent TOCTOU races where two threads could read the same disk state and one write clobbers
the other.

### Manual server ID convention

Manual server IDs use the format `manual-{address}-{port}` with dots/colons replaced by dashes. This is deterministic
(same address+port always produces the same ID), preventing duplicates. The `manual-` prefix avoids collision with
mDNS-derived IDs.

### A manual server's name

`ManualServerEntry::display_name` holds a name a person typed, or nothing. ❗ Entries written before the add form had a
Name field hold the derived address there (`host`, or `host:port`), so `is_named()` reads a name that spells the entry's
own derived label as UNNAMED, and `label()` agrees; no file rewrite is needed. The listing publishes `nameSource: user`
only for a named entry, so a Bonjour name still outranks an address nobody chose.

- **Re-adding keeps a name.** `add_server_entry_to_path` carries the stored name over an add that brings none: Add and
  open on an address someone saved earlier must not unname it.
- **Naming saves.** `name_server_entry_at_path` renames an entry, or creates one for a host only the share history knew
  (keyed by the id the listing published, which has to be one the address mints), so any saved SMB host can be named.
- **The host's own `name` never changes.** The injected `NetworkHost` keeps the address as its name, because that name
  keys the Keychain (`credential_key`) and the share cache; the Servers list reads the label off the saved list instead.

### TCP reachability check runs in the dialog, before the host is added

`add_manual_server` does a TCP connect to `host:port` and fails up front if the port is closed, so the dialog shows the
error inline and the host is never added on an unreachable address (with a Local Network hint when the kernel refused
the route to a LAN address: § "This Mac refusing the route"). Discovered hosts can sit in a "Resolving…" state because
mDNS guarantees they exist; a typed address has no such guarantee, so without the up-front check a typo or dead host
would clutter the list with an entry that never works. The check proves only that the port is open, not that SMB is
healthy: protocol/auth failures still surface later through the normal share-listing pipeline once the host is in the
list.

### A manual server saved without contact

`save_manual_server_without_contact` (`manual_servers_contact.rs`) is the SMB save behind an approved Ask Cmdr
suggestion, and the add sheet's "Add anyway" saves the same way (`add_manual_server` with `Reachability::Skip`): the
entry and the share its address names, and NO network contact. No reachability check; no `on_host_found`, since a host
in the discovery list is one the servers view may list shares of (signing in, as a guest where it can) while it's on
screen; and no GUID probe, which skips a share no mount went through (§ "Which server a share SMB share is on"). The
entry carries `awaitingFirstConnect: true` (absent reads `false`), so `load_manual_servers` (at launch and on every
network action) leaves it out of the list too.

- **Its first mount makes it ordinary** (`note_first_connect`, from `smb_saved_shares::remember_mount`, every Cmdr
  mount): the flag clears, and the next load lists it. The Servers list needs no discovery entry to show or open it: a
  saved host mDNS isn't seeing is a row off the saved listing, opening the share list at its address.
- **A contact-free save never hides an ordinary host**, and a checked add of a waiting host (the probe reached it) makes
  it ordinary: a re-save keeps the flag only while both saves say so (`add_server_entry_to_path`).
- **Its Servers row says "Not connected yet"**: the listing carries `SavedServer.awaitingFirstConnect`, and nothing
  lists its shares until the person opens it (no prefetch, #324).
- **Decision: "Add anyway" saves contact-free too** (David, 2026-10-28, #777). **Why**: one rule everywhere, saving a
  server is a store write and contact starts when the user connects. An approved card is as user-initiated as the sheet
  (`docs/design-principles.md`, "An approved action is the user's own"), so the two must not differ. The cost: a user's
  unchecked add no longer shows the host's shares right away; they appear once the user opens it.

### Servers behind mounted shares

`remember_mounted_servers` (`manual_servers_mounted.rs`) saves the SERVER of every SMB share the kernel has mounted
(Finder's, `mount_smbfs`'s, anyone's) that no store knows yet, so it shows in the Servers list and stays there after the
share unmounts. It runs at launch (not under E2E: `ThisRun::is_e2e`; on Linux once more when the GVFS shares are known)
and on every mount event (the macOS and Windows `lifecycle::handle_volume_mounted`, Linux's mount-table watcher and GVFS
watch), off the calling thread.

- **Only the server, ❌ never a share**: a share the person never opened in Cmdr is no history (§ "Saved SMB shares").
- **Not a server on this same machine off port 445** (`localhost`, `127.0.0.1`, `::1`): that's a test fixture or a
  tunnel, and running Cmdr's own checks filled the installed app's list with them (#2416). Adding one by hand or opening
  it in Cmdr still saves it. The cost: a server reached through a local tunnel and mounted in Finder needs that add.
- **A save that doesn't land is tried twice more, then waits for the next mount or launch**, with no notice: the person
  did nothing (`crates/cmdr-state-recovery/DETAILS.md` § "The unsaved-list notice").
- **Memory and the mount table only**: `volumes::smb_mounts()` (❌ no `statfs` per mount, which hangs on a dead share;
  on Linux the GVFS shares its watch last saw are in it too), both stores, and `fresh_discovered_hosts`. A server any
  manual entry or share-history row already is (by `SmbServer::is`) is skipped, and the write asks the entries again
  under `STORE_LOCK`, so passes are idempotent and two running at once never save one server twice.
- **Keyed by the mount's own spelling, port included**, ❌ never by `smb_share_parent::made_host`'s resolved address,
  which flips between an IP and a `.local` name with discovery timing (launches would save one NAS again and again). An
  mDNS service name in `statfs` is no hostname, so it's keyed by its `.local` one (`service_name_to_hostname`), which
  the Servers list pairs with the discovered host of that name.
- **Unnamed and marked `savedFromMount`**: the label is the address, which a Bonjour name and a typed name outrank. A
  server saved by IP is one Servers row with the Bonjour host at exactly that address and port, named after it, while
  the row still opens the saved address (§ "The Servers list's rows"). Like a host saved without contact, it stays out
  of `load_manual_servers`' discovery injection, so it never reads "Found nearby" off its own manual host. Nothing lists
  its shares unasked (#324), a Tailscale address included. A mount through Cmdr (`note_first_connect`), a person's own
  add of the address, or an address edit (`relocate_at_path`) makes it ordinary.
- **One NAS at two addresses is two servers** (LAN and Tailscale), ❌ never merged by GUID (§ "Which server a share is
  on"). Edit server moves one to a new address and refuses one another entry holds.
- **Forget offers to unmount first** while a share from the server is mounted (`servers-list-actions.ts`, F8 and the row
  menu's Forget), since the next mount event or launch would save it right back; a share that won't unmount keeps the
  server.

### Mount path disambiguation for same-name shares

When two servers have a share with the same name (for example, two NAS devices both sharing `public`), the mount code
detects the collision before calling `NetFSMountURLSync`. `disambiguated_mount_path` checks if `/Volumes/{share}` is
already taken by a different server (via `statfs`), and if so picks `/Volumes/{share}-1`, `-2`, etc. (Finder's
convention) and passes it as an explicit mount point to `NetFSMountURLSync`. The volume switcher shows
`{share} on {server}` for SMB mounts so the user knows which server each volume belongs to.

That label has one builder, `smb_share_label.rs`, which discovery is handed (`volumes::SmbShareLabel`) (mounted rows,
saved rows, favorites, a moved share, and Ask Cmdr's facts all call it). The server half is the Name typed in the Add
server sheet when a person named the server ("private on Home NAS", #913), matched by `SmbServer::is` (same port, same
machine), else the address with the port off 445. The names come from `manual_servers_names.rs`, an in-memory mirror of
the app's store refreshed on every read and write of that file (never a test's temp path), since the mount-table volume
list is built where nobody holds the data folder. Finder's Get Info still shows the address.

"Different server" is an identity comparison (`server_identity::same_machine`), never a string compare: `statfs` may
report the existing mount as `Testnas._smb._tcp.local` while we mount by `192.168.50.10`, and a string mismatch would
treat one NAS as two, force a second mount with `ForceNewSession`, and break session reuse. For the same reason,
`mount_share_sync` returns early with `already_mounted: true` when `find_mount_path_for_share` finds the same
server+share+port already mounted, skipping NetFS entirely.

### A mount gets its own session unless it shares server and account

NetFS reuses an existing SMB session to the same HOSTNAME whatever the port, and a guest mount names no user to tell it
otherwise. So `macos/mount.rs::needs_own_session` also sets `ForceNewSession` when another SMB mount is up on the same
machine at a different port (another server), or on this server under a different account (guest counts as its own
account). Without it, with 11482's `public` mounted at `public-1`, mounting 11480's `public` got NetFS's OK and nothing
mounted (it rode 11482's session), and a guest mount of 11480's `public` next to 11482's `testuser` mount came up as
`//testuser@localhost:11480/public`. The same account on the same server still shares a session.

The guard sees only sessions that have a MOUNT. One whose mount is still in flight, in this process or another, is
invisible to it and still gets ridden: the tree-connect lands on the wrong server, which answers "no such share", and
NetFS returns `ENOENT` after a failed DFS-referral retry (`ShareNotFound`). For a user that takes two servers behind one
hostname on different ports, mounted at the same moment. The fixture tests hit it on every parallel lane (every fixture
is `localhost`), so they take a machine-wide lock: `testing::NetfsFixtureLock`.

## A reported mount counts once it's there

NetFS has answered `0` for a share that never got mounted. In ERR-SHUSC, `observermch/data` came back OK, yet no
FSEvents mount followed, `/Volumes` held only `Macintosh HD`, and the returned path listed as "Path not found". Why
NetFS said so isn't known, so the code defends instead of explaining. `macos/mount.rs::settle_netfs_answer` is the one
place a NetFS code becomes a `MountResult`, and a success (`0` or `EEXIST`) lands on the first sighting where `statfs`
finds the mount:

- **Where it looks, in order**: NetFS's own `mountpoints` answer, the disambiguation guess (`public-1`, which NetFS
  isn't told about and may not have used), then every `/Volumes` entry named like the share.
- **What counts**: an SMB mount of the share on the port, the share compared folded (NFC, case-insensitive, like
  `smb_volume_id`). A path worked out here also needs the server by identity (`SmbServer::is`), since it could hold
  another server's same-named share. NetFS's own path doesn't: NetFS resolved our URL to it, and demanding identity
  there would fail a working mount whenever discovery hasn't yet paired an IP with an mDNS name.
- **Nothing found is `MountMissing`**, ❌ never a path made up from the share name. The made-up `/Volumes/{share}` is
  what bounced the pane to `/Volumes` and sent `register_smb_volume` to dial a mount nobody made, announcing a
  kernel-mount fallback whose retry could never work. The frontend shows it as the pane's error with "Try again", since
  no credential answers it.

Linux has the same shape: a zero exit from `gio mount` counts only for a folder GVFS lists under `/run/user/<uid>/gvfs`
whose name says it's this share (`linux/mount.rs::find_gvfs_mount`, § "Linux GVFS folder names" below). That folder can
show up a moment after `gio` exits, so the lookup waits up to 3 s for it (`wait_for_gvfs_mount`).

**No second guard in `register_smb_volume`.** Every caller hands it a live mount: the mount command only after the check
above, and the watcher and the startup pass take the path from a `statfs` read that just succeeded. A mount whose
identity reads `None` still dials, under the id built from the caller's server, port, and share.

Pinned by `mount_test.rs` (`a_netfs_success_with_no_mount_of_the_share_is_not_a_mount` and its siblings, over fabricated
`statfs` rows, since NetFS can't be made to lie on demand), `linux/mount.rs::a_share_is_found_by_its_port_and_account`,
and `share-mount.svelte.test.ts` for the pane.

### Linux GVFS folder names

GVFS names a share's folder after its mount spec (`g_mount_spec_to_string` in gvfs `common/gmountspec.c`): keys sorted,
values URI-escaped with UTF-8 kept, server and share lowercased, and `port`, `user`, and `domain` present only when the
mount URL carried them. So `smb://testuser@localhost:11481/private` lands at
`/run/user/<uid>/gvfs/smb-share:port=11481,server=localhost,share=private,user=testuser` (verified on gvfs 1.60 in the
`cmdr-e2e` image, `gio mount` then `ls`, 2026-10-10). Two consequences:

- **The mount path is FOUND, ❌ never built.** `find_gvfs_mount` reads the folder names (`gvfsd-fuse` answers that
  readdir from its own table, no server round trip) and matches each through `volumes::parse_gvfs_smb_dirname`. A path
  built from server and share alone missed every authenticated or off-445 share.
- **The id comes off the name.** `volumes::get_smb_mount_info` answers a GVFS share folder from its name (pure, no
  syscall), so `volume_id_for_mount`, `identity_from_statfs`, and the saved row all key it by the same
  `(server, port, share)`. The Linux E2E fixtures sit on 445 by container name, which is why a port-less id never
  tripped them.

## A mount refusal is data, and the frontend words it

`MountError` carries no sentence. Each variant holds what a message is built from: the `server` the mount addressed, the
`share`, the `username` a share turned away, and for the catch-all `Unexpected` a `detail` for the log. The frontend
words it from the `errors.mount.*` catalog (`apps/desktop/src/lib/file-explorer/network/mount-error-messages.ts`),
naming the host the way the pane shows it rather than by its address. ERR-SHUSC is why: a Hungarian UI showed the
backend's English `Share "data" not found on "observermch"`.

- **Every producer answers with data**: `macos/mount.rs::error_from_code` (NetFS codes), `settle_netfs_answer`
  (`MountMissing`), `share_access::clarified`, `linux/mount.rs::classify_mount_error` (`gio` stderr), and
  `cmdr_network::os_mount::mount_share`'s timeout, cancel, and join-failure arms (`netfs_wedge::read_given_up`). Each
  keeps its diagnostic detail in the log.
- **A variant exists where the fix differs.** `UnsupportedProtocol` (NetFS `-5996`) is fixed in the server's settings.
  `MountRefused` (NetAuth `-6602`) signed in and was still turned down, so ❌ it's not an auth question: the sign-in
  sheet would loop on a password that worked. `GvfsMissing` (Linux, no `gio`) is fixed by installing a package.
  `Unexpected` takes an unknown code, a URL `CFURLCreateWithString` rejects, a panicked task, and `gio` stderr nothing
  recognizes. `SignInHelperStuck` is fixed on THIS Mac by restarting a daemon (§ "A mount Cmdr gave up on, and a wedged
  sign-in helper"). NetFS's "no shares available" codes stay `ShareNotFound`: to someone who picked one share it's the
  same answer, and `share_access` clarifies both the same way.
- **A guest turned away is `AuthRequired`, ❌ never `AuthFailed`**: a guest typed no password to be wrong. NetFS answers
  a guest on a server that lets only accounts in with an auth code that maps to `AuthFailed` (-6600 in the field;
  verified on macOS 26.6.2 / 25G83 against the `auth` fixture,
  `smb_integration_mount_guest_on_an_accounts_only_server_asks_for_credentials`, 2026-09-11), so
  `cmdr_network::os_mount::mount_share` reads a guest's `AuthFailed` as `AuthRequired` on both platforms
  (`share_access::refusal_for_identity`). `gio`'s "permission denied" for a guest reads the same inside
  `classify_mount_error`, which is also the reading `share_access::clarified` gives any guest turned away.
- **The wire tags are snake_case** (`share_not_found`), and `smb-sign-in.ts` branches on them. Change a variant on both
  sides in one commit; the frontend's variant record stops compiling until the new one has words.

Pinned by `mount_test.rs::every_netfs_code_maps_to_typed_data`, `share_access_test.rs`, the Linux
`classify_mount_error_snapshot_*` tests, and `mount-error-messages.test.ts` (every variant has catalog words that follow
the error-copy rules).

## A mount Cmdr gave up on, and a wedged sign-in helper

`cmdr_network::os_mount::mount_share` waits on `mount_share_sync` until the timeout or the caller's `CancellationToken`,
whichever comes first. Neither stops the NetFS call: its blocking thread stays inside `NetFSMountURLSync`. That matters
because of the wedge in § Gotchas ("A wedged `NetAuthSysAgent` hangs every NetFS mount"): every call queues on the stuck
daemon, so a retry only stacks another thread behind the first. `os_mount/netfs_wedge.rs` owns both answers (#604,
ERR-PRTPK); the `warn` lines a stuck call leaves in the log come from `mount_watch.rs` (§ Module map), which rides the
same thread.

- **Reading a mount it gave up on** (`read_given_up`): waited at least `SUSPECT_AFTER` (10 s; a healthy mount takes 1–2
  s) AND the server's SMB port accepts a TCP connect within 2 s AND the call is still running →
  `MountError::SignInHelperStuck`. Anything else keeps its plain answer, `Timeout` or `Cancelled`. A cancel sooner than
  10 s is someone changing their mind, never evidence. The probe only runs past 10 s, so it never slows a quick cancel.
- **Not piling on** (`CallLedger`, process-wide as `NETFS_CALLS`): each NetFS call files an `InFlightCall` guard that
  moves INTO the blocking closure, so it drops when NetFS lets the thread go, ❌ not when the mount stops waiting. A
  call read as stuck is filed with the helper's pid. While one is still in flight, every new mount (any server: the
  wedge is daemon-wide) answers `SignInHelperStuck` before calling NetFS.
- **What clears it**: the stuck call coming back (logged with how long it took, which is the evidence the next report
  needs), or the helper running now not being the pid it got stuck in (a new pid, or none: launchd starts it on the next
  mount). That second check is what makes "run `killall NetAuthSysAgent`, then Try again" work even if NetFS never
  releases the old thread. A pid that couldn't be read at the time keeps blocking until the call comes back.
- **❌ Cmdr never restarts the helper itself.** It's a system daemon serving every app; the user runs the command, which
  the message spells out (`errors.mount.signInHelperStuck`, `servers.refusal.signInHelperStuck`).
- **macOS only** (`CAN_WEDGE`): Linux's `gio mount` keeps `Timeout`, and its `MountError` carries the variant only to
  keep one JSON shape.
- **Cancel reaches both mount paths.** The share-list mount (`mount_network_share`) files its `attempt_id` in `mod.rs`'s
  `MOUNT_ATTEMPTS`; the saved-share connect (`smb_saved_shares::connect_saved_share`) passes its own attempt's token.
  Both are called off by `cancel_server_connect`, and both read a cancel THROUGH `mount_share` (❌ not a `select!`
  around it), so a long cancel on a reachable server reads as the wedge too. The saved-share path maps it to
  `ServerConnectOutcome::SignInHelperStuck`.
- **Out of scope, a decision for later**: falling back to `mount_smbfs`, which mounts straight through the wedge but
  handles credentials differently and would mean two mount paths.

Pinned by `netfs_wedge_test.rs` (the ledger, the verdict against a real loopback listener, the pid lookup) and
`smb_saved_shares_test.rs` (the outcome).

## The mount URL is built, escaped, and NFC-normalized

`mount.rs::build_smb_mount_url` assembles `smb://host[:port]/share` from percent-encoded halves. `CFURLCreateWithString`
PARSES, it never escapes: hand it a string that isn't already a valid RFC 3986 URL and it returns NULL, so `café` and
`公開` couldn't be mounted at all while `public` on the same host mounted fine. Escaping the finished URL string instead
would eat the scheme, the `//`, the port colon, and the share separator, which is why the two data halves are escaped
separately and the structure assembled around them.

- **The escape set is RFC 3986 `unreserved`** (`urlencoding::encode`: keeps `A-Za-z0-9-._~`). Over-escaping is free (a
  reader decodes back to the same bytes); under-escaping is not: an unescaped `%` in a share named `100%` reads as a
  truncated escape and the URL is rejected outright, and `#` or `?` would silently cut the name short.
- **NFC first, both halves.** macOS hands out decomposed strings while SMB servers name their shares composed, so one
  visible share name is two byte strings and two different escapes, and TreeConnect only recognizes the NFC one. Share
  and server names only: paths INSIDE a share go out byte-for-byte (`crates/cmdr-smb/DETAILS.md` § "SMB names are opaque
  bytes"). The fixture host's `smb.conf` spells `café` NFC, matching what a real Samba server stores.
- **An IPv6 literal is the one host that isn't escaped**: it goes in brackets (`smb://[fe80::1]/public`, zone id as
  `%25` per RFC 6874) so its colons can't read as the port separator. mDNS hands us one whenever a host advertises no
  IPv4 address (`mdns_discovery::extract_preferred_ip`).

macOS keeps the ESCAPED form in `statfs`'s `f_mntfromname`, so the round trip closes in
`crates/cmdr-volumes/src/discovery/DETAILS.md` § "SMB mount sources are percent-escaped".
`smb_integration_mount_non_ascii_share` covers the whole path against the `unicode` fixture host, which is why the Rust
integration lane brings that container up.

## One SMB name, two spellings: every use of it folds NFC

The mount URL is one instance of a rule that holds everywhere an SMB server or share name is sent, keyed, or compared. A
name reaches us through two pipes that disagree: `statfs` (and the mount paths under it) spells an accented name
DECOMPOSED, while mDNS, the server's own share list, and the frontend spell it COMPOSED. One visible share is therefore
two byte strings, and every byte-exact use of it is a latent split.

The failure is not theoretical and not cosmetic. On a Synology share named `Régi NAS` the decomposed spelling reached
`TreeConnect` and came back `STATUS_BAD_NETWORK_NAME` while the composed one connected in the same second; the share sat
on the kernel mount and "Connect directly" could never fix it, because that path reads the name from `statfs`
(ERR-ABXW4). The same split, one layer over, hands one share two volume IDs and two Keychain entries.

Every one of these folds NFC, and a new use of a name has to join them:

- **The wire.** `cmdr_smb::SmbConnectionParams::new` folds `server` and `share_name`, which is what both `connect_share`
  calls read (the session and the watcher's own session). ❌ Never build those params by struct literal from a raw
  `statfs` name. Paths UNDER the share are the one thing never folded: `crates/cmdr-smb/DETAILS.md` § "SMB names are
  opaque bytes".
- **The mount anchor.** `cmdr_smb::volume::MountAnchor::new` folds where a mount sits inside its share, because that
  gets joined onto every path the mount sends (§ "A mount's identity comes off the mount, not the request").
- **Identity.** `cmdr_fs::volume::ids::smb_volume_id` folds both halves before it case-folds, so a share gets one
  `index-{id}.db`, one set of `lastUsedPaths`, and one `volumeId` however it was registered.
- **Credentials.** `keychain::make_account_name` folds the share half; `server_identity::normalize` folds the server
  half for every `credential_key` / `same_machine` answer.
- **Stores and comparisons.** `known_shares::share_key`, `mount::same_share_name`, `mount::mount_is_from`.
- **Never the password.** It's bytes the user typed; folding it would change the secret.

`path_volume_id` deliberately stays byte-exact: the kernel is self-consistent about how it spells a mount point.

## A mount's identity comes off the mount, not the request

`smb_mount_identity::identity_from_statfs` answers with a `MountIdentity`: the volume ID and the mount's anchor inside
the share, both read from one `statfs` row (one `/proc/mounts` row on Linux). They belong together because the caller
and the OS know different halves of the question. The caller knows which share it ASKED for; only the mount knows where
the OS actually put it, since macOS follows a DFS referral by making a second mount a directory inside the namespace
root. Deriving the two apart is how a mount ends up keyed as one share and addressed as another, which is what ERR-48RZX
was.

Statfs is also what makes the two registration sites agree on the ID at all: the `server` a caller passes may be an mDNS
service name or a display string that statfs would normalize to an IP, while the OS-event watcher has nothing but a
mount path. Both connect sites then build a `cmdr_smb::volume::MountAnchor` from the path and that anchor.

**An unreadable mount answers "share root", not "failure"** (`share_root_from_statfs`). That's what every ordinary mount
has, and a mount that's gone or isn't SMB has no anchor to honor anyway.

**A mount that doesn't answer is left alone.** `register_smb_volume` reads the identity through `read_identity_within`
under `MOUNT_READ_LIMIT` (5 s), since a `statfs` on a mount whose server went quiet waits 30–120 s, and the auto paths
would hold a tokio worker for all of it. A timeout returns before the upgrade lock or any dial, at WARN, and announces
nothing: without the identity there's no telling which volume the mount is, so a guessed id could file it under another
share, and the notice's retry would meet the same silent mount ("Connect directly" answers `MountNotResponding`). The
next mount event or upgrade pass asks again. Pinned by
`smb_upgrade_test.rs::a_mount_that_doesnt_answer_its_identity_read_is_not_waited_on`.

**`carry_mount_roots` hands anchors across a volume swap, in both directions.** `register_replacing_predecessor` runs it
before the swap, over `SmbVolume::exchange_mount_roots_with`: the newcomer adopts every root its predecessor knew, and
the incumbent is told where the newcomer's own root sits. Which direction matters depends on whether the registry keeps
the incumbent, so doing both unconditionally is cheaper than deciding and is idempotent. It's a no-op unless both sides
are `SmbVolume`s, since the registry deals in `dyn Volume` and an anchor is a notion only that backend has. Without it,
a promotion the predecessor would have allowed gets refused: `crates/cmdr-smb/DETAILS.md` § "Re-rooting a share".

## A server nothing has discovered is not dialed

`resolve_server_address` answers with a `ServerAddress`, and `UndiscoveredService` is a real answer rather than a
degraded one. An mDNS SERVICE instance name (`DS220j._smb._tcp.local.`) names a service, not a host, so `getaddrinfo`
can never resolve it: handing it to the dialer spends the resolver's whole timeout and fails every time. Measured at 8.2
s on the ERR-48RZX log, which also cost that user a "stuck on the kernel mount" warning and a retry offer for a share
that connected normally 30 s later, once discovery went active.

The two upgrade paths answer it differently, because they owe different things:

- The AUTO path returns without dialing, at DEBUG. An upgrade pass that runs before discovery settles hits this
  routinely and the pass after it connects, so a WARN here would cry wolf on the common case.
- The MANUAL path ("Connect directly") answers the user immediately with `UpgradeFailure::Unreachable`, which is what it
  means: we can't find this server on the network right now. Spending the resolver timeout first would reach the same
  answer, slower.

A bare single-label server (`DS718`, a NAS kernel-mounted by its NetBIOS name) is a host name, but `getaddrinfo` can't
resolve one on its own (ERR-BMDSB: five instant dials in 13 s while discovery had the address). So
`resolve_server_address` matches it against fresh discovered hosts (by name, or by its `.local` hostname's first label,
ignoring case) and dials what discovery found, like a service name. Undiscovered, both upgrade paths then run
`dialable_name`, a system-resolver check before smb2 dials: the name as it is when it resolves (a corporate search
domain), else `<name>.local`, else `NameNotFound`, which both paths read as `UpgradeFailure::Unreachable`. The check is
what makes the failure typed: smb2 reports a failed lookup as an uncategorized io error, which classifies only as
`Unexpected`. A lookup that doesn't answer within 3 s is no verdict, and the name goes to smb2 as it is.

Only hosts mDNS itself announced count as evidence (`bonjour_hosts`, `HostSource::Discovered`). The discovery cache also
pins every saved server as always-fresh, so a server saved as `NUC8` "resolved" `NUC8` and `NUC8._smb._tcp.local.` to
itself, an unresolvable name, while Bonjour had `NUC8` at `fileserver.local` (ERR-VPGWJ: Avahi in a container, whose
service name isn't its hostname).

The share list dials the same way (`share_list_sign_in::dial_address`, also the sign-in sheet's
`list_shares_with_credentials`). `share_list_path::resolve` prefers the fresh discovered twin of a saved name, so this
matters when no browse is live: right at launch, or any time after the browse lingered out. A saved server with no IP
and a bare single-label hostname runs `smb_server_address::single_label_dial_address`: what fresh discovery found, else,
when the system resolver doesn't know the name either, it holds a `DiscoveryLease` and polls up to 2 s for the browse to
find it. A name the resolver knows (a search domain, `/etc/hosts`) costs no wait. Only the dial moves: the server's
session names and typed account stay keyed by its saved name.

Decision: a server saved by its Bonjour name keeps that name as its address; ❌ no save rewrites it to the SRV target.
No UI flow saves a picked Bonjour host as a manual server: entries come from a typed address (the add sheet, also a
Go-to-path `smb://` prefill), an agent (`connect_to_server`, an Ask Cmdr suggestion), or a kernel mount's server
(`manual_servers_mounted::keyed_server`, which stores a service name as its `.local` name). ERR-VPGWJ's `NUC8` was the
bare name, so typed or agent-given (verified on its bundle, 0.63.0, 2026-12-09: the manual entry's host hash equals the
Bonjour instance name's, while Finder's kernel mount went by `NUC8._smb._tcp.local.`). The name is the identity the
person chose, it outlives the server's hostname and IP changing, and other clients file its password under it; the dial
above is what resolves it. The same bundle's ~15 share-list attempts in about four seconds were the pane's own re-lists
(`loadDirectory` each, ~130 ms apart, the reporter has a custom `pane.refresh` binding: key repeat, most likely), each
failing in milliseconds on the unresolvable name; no retry loop runs in Rust or the frontend.

## An auth rejection says what was actually rejected

A refused smb2 connect has two coordinates, and each changes what the refusal means:

- **Who it went out as** (`smb_connect_failure::SignInIdentity`). With nothing in the secret store the connection goes
  out as `Guest` (`SmbConnectionParams::new`'s no-username default). A refused guest had no password to be wrong, so
  telling the reader to fix a saved password sends them into Keychain for an entry that isn't there (ERR-48RZX).
- **Which step said no** (`RefusedAt::of`). `STATUS_ACCESS_DENIED` at SessionSetup is the server refusing to sign the
  identity in; the same status at TreeConnect means it signed in and the SHARE turned it away. ERR-SHUSC's Samba server
  answered a guest with the second, and the upgrade path, reading every access denied as a sign-in refusal, logged
  "guest access is turned off" and asked an account whose password worked to retype it. The fixture shows both answers:
  `crates/cmdr-smb/src/connection_integration_test.rs`.

`cmdr_smb::is_auth_error` can't tell the steps apart and doesn't try: it answers "would credentials help", and both say
yes. ❌ So never word or route a refusal off `is_auth_error` alone. `RefusedAt::of` reads the status AND the command: at
TreeConnect only access denied counts, and anywhere else an auth-class answer is a sign-in refusal.

`Refusal::advice` gives each of the four pairs its own fix for the log line, since that's what the next reader of an
error report acts on. The mount probe (`share_access::verdict_from`) and both upgrade paths (`UpgradeError::Refused`)
read refusals through the same `RefusedAt::of`, so the two can't disagree about one answer. Pinned by
`smb_connect_failure_test.rs`.

## A share that says not found

The kernel mount can't tell a missing share from a refused one. A guest mount of a share guests can list but not open
and a mount of a share that doesn't exist both return `ENOENT`, which `macos/mount.rs::error_from_code` maps to
`ShareNotFound`. A wrong password is not one of them: it comes back as an auth code (`AuthFailed`). (verified on macOS
26.6.2 / 25G83, `mount_share` against the `both` fixture's `private` share as guest, as `testuser` with a wrong and then
the right password, and against a share that doesn't exist, 2026-09-10.) The server itself answers precisely: guest
TreeConnect on `private` is `STATUS_ACCESS_DENIED`, a missing share is `STATUS_BAD_NETWORK_NAME` (same fixture, smb2
0.21.0, 2026-09-10). ERR-SHUSC is where it bit: a Samba server's guest-listable `data` share said "not found" five
times, with no way to sign in.

So `mod.rs::mount_share`, the async entry point both platforms' blocking `mount_share_sync` run under, answers a
`ShareNotFound` by asking. `share_access::clarify_share_not_found` dials `cmdr_smb::try_open_share` with the mount's own
identity (`ShareAttempt`, built through `SmbConnectionParams::new`, so the share is NFC-folded and a missing username
goes out as `Guest`), makes one TreeConnect, and reads the answer by type:

- **A guest refused at TreeConnect, or at sign-in** → `AuthRequired`, so the sign-in sheet opens asking for a password.
- **An account refused at TreeConnect** → `PermissionDenied`, so the sheet stays open saying that account can't open it.
  This is the only producer of `PermissionDenied` on macOS.
- **An account refused at sign-in** → the mount's own answer. NetFS answers a wrong password with an auth code, so a
  refusal only the probe saw says more about how the probe spelled the account (a domain, say) than about the share.
- **A bad network name, the probe getting in, or no answer** → the mount's own answer.

**Within the mount's budget, never after it.** The probe gets what's left of the mount timeout, capped at `PROBE_LIMIT`
(5 s), and a spent budget skips the dial. Bounding it with `tokio::time::timeout` is safe because the future is async
and owns its socket, unlike the `spawn_blocking` case § "Every SMB subprocess runs under a deadline" warns about.

**Linux takes the same path**, since `gio mount`'s "No such file or directory" is no more specific than `ENOENT` and the
server's answer doesn't depend on which client asked.

**The dial goes through `cmdr-smb`**, ❌ never an `smb2::SmbClient` built here. Why that took a surface raise:
`crates/cmdr-smb/DETAILS.md` § "The public surface is capped".

Pinned by `share_access_test.rs` (every identity against every verdict, every answer read by status and command), the
fixture cells `mount_test.rs::smb_integration_mount_guest_refused_share_asks_for_credentials` and
`smb_integration_mount_missing_share_stays_not_found`, and `crates/cmdr-smb/src/connection_integration_test.rs` for the
three raw answers. No fixture has a second account (each container has one, and the compose files are vendored), so the
account-refused rows are unit-tested only.

## Server-keyed answers are lookups, never maps

`known_shares` answers "what username should the sign-in sheet pre-fill" with
`get_username_hint(host) -> Option<String>` (the whole `NetworkHost`: the typed account is found where it's dialed, the
share history by its name), and "what do we know about this share" with `get_known_share(server_name, share_name)`. Both
do the keying HERE.

The alternative is what this used to be: a command returning `HashMap<server_key, username>` for every server at once,
which puts the KEY in the IPC contract. The caller then has to rebuild that key to read its own answer, so the rule
exists twice, in two languages, and only one of them is the real one. It had already drifted. Rust keyed on
`server_name.to_lowercase()` while the frontend looked up `host.name.toLowerCase()`, and neither is `credential_key`, so
a server saved as `Testnas` was invisible to a form opened on `Testnas._smb._tcp.local`, which is exactly the case a
hint exists for. The failure is silent (no pre-fill, no error), which is why it sat there.

Keying on [`server_identity::credential_key`] is what pairs the name forms, and it is deliberately the SAME identity the
stored password uses: a hint and a password answer the same question ("who did this person sign in as here"), so they
must agree about which server is which. Last match wins, because shares are appended in connect order.

The general rule: a command whose result is keyed by something the caller must reconstruct is a command with the wrong
signature. Take the identifier as an argument and answer for it.

## Every SMB subprocess runs under a deadline

`smbutil view` (macOS) and `smbclient -L` (Linux) are the last thing tried when smb2 can't list a host's shares, and the
share browser's spinner waits on them. Neither has a timeout flag, and neither gives up against a server that accepts
the connection and then goes quiet. `list_shares`'s `timeout_ms` only ever reached the smb2 attempt, so the CLI fallback
had no bound at all.

Both run under `cmdr_os_shell::subprocess::output_within` with a 20 s limit (`SMBUTIL_VIEW_LIMIT` /
`SMBCLIENT_LIST_LIMIT`), set well above the ~1 s a working tool takes on a slow LAN: the number only decides how long a
dead server is allowed to look alive.

❌ Don't "fix" a future one with `tokio::time::timeout` around `spawn_blocking`. That releases the caller and leaks both
the child and the blocking-pool thread parked in `wait()`; the pool caps at 512 threads and is shared with every
directory listing in the app. `output_within` bounds a `tokio::process` child with `kill_on_drop`, so expiry ends the
process. Rationale and the stdio trap it closes: the module doc on `crates/cmdr-os-shell/src/subprocess.rs`.

## The direct-connect fallback names its cause

When smb2 can't connect, the share stays on the OS mount for the session: slower, and without the direct session's
control surface. Both upgrade paths log that through `smb_connect_failure::log_direct_connect_failure`, on the
`smb_fallback` target, naming who was turned away (the account, or a guest) and at which step. The line names this OS's
own mount, machine, and route blockers from the `os_mount` seam's `MOUNT_LOG_WORDS` ("the macOS kernel mount" and "this
Mac" on macOS, "the OS mount (GVFS or CIFS)" and "this computer" on Linux, #1112), since these lines land in error
reports.

It reads the refusal itself (`Refusal::of`) rather than describing the failure with `UpgradeFailure`. **`UpgradeFailure`
has no refusal variant** and folds a rejected password into `Unexpected`: it crosses IPC to pick the network-error copy,
and a refusal reaches `CredentialsNeeded` instead. Describing a refusal with it makes a stale Keychain password read as
a flaky server.

Level follows what happens to the user, since that decides whether anything else will mention it: a share that silently
stays on the kernel mount is a WARN (nobody will be asked anything), while the manual "Connect directly" path's refusal
is an INFO (the sign-in sheet follows immediately). One carve-out: a refused GUEST that stays on the kernel mount is an
INFO. macOS mounts shares with accounts Cmdr has no credentials for, so that guest attempt is refused on every launch
with nothing to fix; a refused ACCOUNT (stale saved password, or no access to the share) stays a WARN. Pinned by
`a_refusal_that_stays_on_the_kernel_mount_warns_only_for_an_account`.

The non-refusal line carries the classification by name, the io side (`dial_detail`: the io kind per address, and the
raw errno when the error still carries one), and `slowest_attempt`, so a report shows `EHOSTUNREACH` at a glance. smb2's
per-address `ConnectAttempt` keeps the io kind but not the errno (smb2 0.27.0), so a `ConnectFailed` line names kinds
only; `HostUnreachable` is `EHOSTUNREACH`.

## This Mac refusing the route: `BlockedByThisMac`

**Incident** (ERR-XGS9X, macOS 27.0, user-confirmed 2026-09-30): the kernel SMB mount of a LAN server listed fine, while
every one of Cmdr's own smb2 dials to the same `IP:445` failed in 1–3 ms for minutes, across two launches; the Add
server probe to it logged `No route to host (os error 65)`. Another server on the same subnet connected directly between
those failures. The cause was the macOS Local Network permission for Cmdr: shown as on, and switching it off and on
fixed it at once. There's no API to ask whether an app has that permission (and here it read as on anyway), so detection
is behavioral.

**The rule** (`UpgradeFailure::of_dial`, fed by `connect_with_retry`'s `FailedDial` once its retries are spent): all
three of

- every address failed with io kind `HostUnreachable` or `NetworkUnreachable` (read by kind, ❌ never the message);
- every attempt failed within `BLOCKED_DIAL_CEILING` (250 ms), measured per attempt without the backoff sleeps;
- the share's kernel mount answered (`MountEvidence::Answered`): `register_smb_volume`'s bounded `statfs` identity read
  came back as an SMB mount, or, for "Connect directly", the `SmbMountInfo` `find_mounted_share_within` read under
  `MOUNT_READ_LIMIT`. That answer is the evidence the server is reachable from this Mac.

Anything short of all three keeps `Unreachable`. Why each half: a server that's off, or a router giving up on one,
answers `EHOSTUNREACH` too, so the errno alone proves nothing and the mount answering is what vouches for the server.
The speed says the refusal never left this Mac: an absent LAN host's first dial waited out the whole connect timeout,
and only its repeats failed fast, with `EHOSTDOWN` (`Uncategorized`, not `HostUnreachable`) (verified on macOS 27.0,
`nc -z` to an unused address on this LAN, 2026-09-30). The retries stay: the first dial after launch can get a transient
`EHOSTUNREACH` while the route and the permission settle (`CONNECT_RETRY_BACKOFF`'s doc), so classifying before the
retries are spent would call a blip a block.

**Every dial path reaches it**: the auto upgrades and Cmdr's own mount (`mount_network_share` → `register_smb_volume`,
announced through `SmbFellBackToOsMount`, which carries `display_name` for this sentence) and "Connect directly"
(`try_smb_upgrade` → `UpgradeResult::NetworkError`). The frontend's words and button:
`src/lib/file-explorer/network/DETAILS.md` § "This Mac blocked the connection".

**Right after an update it's the permission, and the quiet sweep speaks.** An in-place update can leave the Local
Network rule on the replaced binary's UUID (#1019, `apps/desktop/src-tauri/src/updater/DETAILS.md` § Local Network after
an update). The first launch after an update re-announces the bundle, which fixes it; when a dial is still blocked on
that launch, `os_mount_notice::effective_notice` turns even the launch sweep's `StayQuiet` into `Announce`, and the
event's `after_update` makes the notice name the update and the switch. Only on that launch: a fresh install's first
dial is refused the same way while macOS's prompt is still up, so the app's `after_update.rs` tells an update from a
first install (its version stamp, else an update check on record). And only where the OS has the permission
(`after_update::update_explains_a_block` asks `PlatformCapabilities::local_network_permission`): `of_dial` reads the
same evidence on Linux and Windows, where the blocker is a firewall whichever launch it is, so nothing is promoted and
`after_update` stays `false` there.

**The Add server probe only hints.** `check_reachability` has no mount to compare against, so a server that's off looks
the same: it answers `AddServerError::Unreachable` as always, with `hint: LocalNetworkPermission` when the kernel
refused the route (`EHOSTUNREACH` / `ENETUNREACH`) and every resolved address is on the LAN (RFC 1918, link-local, IPv6
unique-local), which is all that permission gates (`unreachable_hint`). It resolves first (`lookup_host`) so it knows
which addresses it dialed.

## Saved SMB shares

An SMB host is an account and each share is a place under it (`apps/desktop/src/lib/servers/DETAILS.md` § "The model"),
so a share is stored: a `known-shares.json` row with a share name is a saved share PLACE, and a row with an empty
`shareName` stays the host's sign-in history (`known_shares::KnownNetworkShare`). Every field below is `serde(default)`,
so no store is rewritten: a share mounted before rows existed becomes one on its next Cmdr mount. A share row carries:

- `serverName`, the name the person knows the host by (the Keychain's key), and `address`, what the mount dialed (an IP
  or a hostname). They differ for a host reached by IP under a Bonjour name.
- `port` (absent means 445), `volumeId` (the id the last mount reported; absent for a share an Add named and nothing
  mounted yet, which opens through the host's share list and gets its id there), `mountPath` (where the last mount sat),
  `pinned`, and the account the share was last opened with.
- `serverGuid` and `serverGuidProof` (§ "Which server a share is on"), which every upsert keeps and only their own two
  writers set.

What the code has to defend:

- **❗ Only Cmdr's own mounts write one**: `mount_network_share` and `connect_saved_place`'s SMB arm, both through
  `smb_saved_shares::remember_mount`, plus Add naming a share (`remember_named_share`, no place yet), plus favoriting a
  folder on a share nothing saved (`remember_favorited_share`: an explicit "remember this place", filed unpinned and
  only when no row holds the share, `favorites/DETAILS.md` § The add gate). ❌ Never the mount watcher, the adopter
  pass, the pane-open upgrade, or "Connect directly": they see mounts nobody asked Cmdr to save, and a row for one would
  invent history. That split is also why nothing dedupes by hand: every path keys the volume by the same `statfs` id
  (`smb_upgrade::mounted_volume_id`), so a saved row and a live mount meet on the id.
- **❗ `lastConnectedAt` means a connection happened, in every saved-server store.** A save that connected nothing (an
  Add naming a share, "Add anyway", an edit of an unconnected place, an approved Ask Cmdr card) files it EMPTY, and each
  store's `remember` (`upsert_share_row` for SMB) keeps the stored time when the incoming one is empty. Why: it's "Last
  used" and the Servers list's Last used sort, and `connect_volume` dials the most recently connected member of a share
  (`crates/cmdr-agent-tools/src/place/same_share.rs` `connect_target`), so a stamped save would steer a dial to a place
  nobody connected. Empty already reads as "never used" everywhere (the Servers row's date, which sorts never-used
  last). An SMB host's "saved at" is the manual entry's own `added_at`.
- **One row per share, keyed by server identity + folded share name, ❌ never by account**: an SMB volume id carries no
  username (`known_shares::upsert_share_row`). A replace keeps the pin, except that the FIRST mount pins it (rule 1 of
  the servers model). ❗ Two rows that both know their port (a mount filed each) are one share only on the same port: an
  address names a machine, and `public` on `localhost:11480` and on `localhost:11482` are two shares.
- **A mount records who opened the share last; an Add never erases a known account.** An Add (the row with no address)
  that names no user keeps the row's account: a plain re-Add of `smb://localhost:11481/private` filed it "as nobody",
  and the next open asked for a password that was stored all along. An Add that names a user replaces it.
- **A share's place id comes from `known_shares::place_id`**, for the listing and for every lookup by it
  (`share_by_volume_id`, `set_share_pinned`): the stored mount id, else the one a mount by the row's name would mint. A
  lookup that read only the stored id couldn't find a share an Add named, so Forget share and Pin missed it.
- **Forget drops EXACT rows** (`known_shares::forget_rows`), the ones the caller read: the listing's host group for
  Forget server, the one row a place id found for Forget share. ❌ Never "whatever this name matches", which reached
  rows on other ports of the same machine.
- **The volume id is stored as the mount reported it, ❌ never re-derived** from `server_name`: only the mount knows
  which spelling of the server it got. `saved_servers::saved_by_id` looks SMB ids up in the store for that reason. So a
  host that MOVED keeps each share's old id until a mount at the new address reports the real one (`pending_moves`, §
  "Moving a saved server to a new address").
- **The volume list** (`server_volumes::fold_saved_smb_shares`) gives an unmounted share a `saved` row at its last mount
  path and annotates a mounted, PINNED one with `pinned: Some(true)`. ❌ Never `Some(false)` on a mount row: a Linux
  mount row has no connection state, and the switcher's "live or pinned" rule would drop it.
- **Opening a saved share** (`smb_saved_shares::connect_saved_share`) mounts as the row's account with the Keychain's
  password for the host, and answers `NeedsCredentials` rather than trying guest when there is none. Cancel stops the
  wait; a kernel mount under way may still finish. A password the sheet offered is stored only after the mount went
  through.
- **A Linux GVFS mount saves its place like a CIFS one**: `smb_upgrade::mounted_volume_id` reads the share folder's name
  through `volumes::get_smb_mount_info`, the same read the mount row's id comes off (§ "Linux GVFS folder names"). An
  unmount from outside Cmdr unregisters the share, which brings the saved row back (`crates/cmdr-drives/DETAILS.md` §
  "Linux: watching GVFS shares").
- **A restored tab on an unmounted saved share keeps its folder**: launch leaves the path unprobed and keeps the share's
  id (`pane/initialization.ts::restoreShareTab`), the `saved` row dials, and the pane enters that folder or the nearest
  one still there (`pane/DETAILS.md` § "A pane on a saved place").
- **What a Forget takes**: Forget share drops the row and its pin, and leaves the mount and every password alone. Forget
  server drops the manual entry, the host's sign-in history, and every share row under it, unmounts nothing, and deletes
  the host's stored passwords only when its "Also forget the saved password" box is checked (the box and its gating:
  `apps/desktop/src/lib/file-explorer/network/DETAILS.md` § "Acting on a Servers row"; the passwords it reaches: §
  "Gotchas", "Every SMB secret Forget reads one scope").
- **Known limits.** One stored password per host (`keychain` keys SMB credentials by server), so a host holds one
  account's password at a time even though each share row remembers its own account. A share whose next mount lands on
  another mount path is re-read at the new path; one whose server spelling changed (by IP, then by Bonjour name) gets a
  new volume id, and a pane standing on the old id lands home.

## Opening a dropped share again

`smb_share_back.rs`. While an operation waits for a share whose mount macOS dropped, the write engine asks on every
reconnect tick (`OperationVolumes::reopen_share`), and this opens the share or leaves it to the person, whom the wait's
line then tells. Nothing else calls it: with no operation waiting, a dropped share stays closed.

- **Only a share that left by itself** has an entry in `DROPPED`. `cmdr-drives`'s unmount handler files it (`note_left`)
  when nobody asked for the unmount (`departures::somebody_asked`: Cmdr's own eject and Disconnect, and
  DiskArbitration's ask for Finder's and any other app's) AND the connection was lost by then. The second half is for a
  raw `umount`, which raises no ask: with the server fine, somebody did it. ❗ The connection is read off the socket
  (`SmbVolume::lost_sign_in`), ❌ not `connection_state`: macOS can drop the mount within 20 ms of the server hanging
  up, before any call has failed. ❗ And a connection that came back within the last minute counts as lost
  (`DROPS_LATE_WITHIN`): macOS often keeps a dead mount until the server answers and drops it only then, 30 ms to 12 s
  after Cmdr's own session is back (macOS 27.2.0, Docker Samba cut by a proxy and stopped, guest and account,
  2026-12-27). Read as "the server was fine", each of those left the share to the person. Residual: a raw `umount`
  during an outage, or in the minute after it, reads as a drop. That minute follows every reconnect of a lost session,
  so also a wake or a sign-in, and doesn't count sleep. Cmdr answers it once: the share it opened has a session of its
  own, which was never lost, so a second `umount` stands. An idle connection the server closed starts no minute.
- **What the person said stands, before the drop and after it.** Disconnecting the server, forgetting it, the share, or
  a password, and every ask to unmount (`let_go`, `let_go_of`) take out the entry AND the mount's own record
  (`MOUNTED`), so a later drop files nothing. ❗ Both: a dead server's mount can refuse the unmount and drop minutes
  later, and the lost session still knows a password the person had Cmdr forget. An eject Cmdr refused as busy says
  nothing. The record comes back with the share's next direct session.
- **Settings are read before each step and once more when the mount is there** (`is_still_wanted`): networking, both
  direct-connection switches, and "Keep SMB shares inside Cmdr only", which promises no system mount. NetFS takes a
  second or more, so a switch can flip under it.
- **As whom**: the lost connection's own account and password (`SmbVolume::lost_sign_in`), and only where the mount was
  signed in as the same one. ❌ No Keychain read, so nothing can prompt; NetFS gets `NoUI` as always.
- **The server first, over smb2.** A NEGOTIATE has to answer with the GUID the lost session saw (`smb_server_guid`), or
  no sign-in goes out: a DHCP lease can hand the address to another machine. A server without a GUID counts as another.
  Then one sign-in with `try_open_share`: any status at session setup, or access denied at the share, ends it for good
  and for every dropped share of that server, before NetFS ever sees the password. Sign-ins at one server take turns, so
  its other shares hear of the refusal first. **Decision/Why**: a second try is a step toward a locked account, and
  NetFS can't say as exactly what went wrong. "No such share" is retried, since a NAS answers before its disks are up.
  Where the mount names the server differently than the session dialed it, both addresses are asked: NetFS mounts by the
  first, and the operation carries on over the second.
- **The same things on it** (`is_the_same_share`). ❗ For Samba the GUID is only the server's name (§ "Which server a
  share is on"), and an operation that resumes overwrites files and deletes a move's originals. So the direct session
  lists the share's top folder once when it comes up (`learn_top_folder`), and the share has to have it still: the
  folder's own file number, and the old numbers behind most of the names that are there both times
  (`smb_top_folder.rs`). That tells another box under the same name, and a NAS whose disks aren't mounted yet, which
  serves the empty folder underneath. It's no refusal: the line asks for the person, and the next tick looks again. An
  empty top folder with a number every file system gives (2, 256) proves nothing, so there only a minted GUID counts.
  Residual: two servers cloned from one image, down to the file numbers. `keep_look` keeps the whole look asked for
  last: one a drop cut off proves nothing, an older one can answer late, and one from before the mount may have seen
  another share.
- **A direct connection that comes back is held to the same comparison** while an operation needs it
  (`smb_same_share.rs`, the backend's `SamePlace` seam), with the GUID required to match too. When and on what:
  `crates/cmdr-smb/DETAILS.md` § "Is it still the same share?".
- **Where**: NetFS picks the path, and only `/Volumes/<share>` (or a `-1` it chose before) can come back, so anything
  else, a folder mounted inside a share, or something in the way isn't tried. What's in the way is looked at again on
  each tick, because the old mount's own folder can outlast it for a moment. `os_mount::mount_share_if` then judges the
  mount on NetFS's own thread: the volume id and path have to be the old ones and somebody still waiting, or it's
  unmounted again. ❗ On that thread, because a NetFS call can't be called back: one that lands after a cancel or the
  timeout would otherwise stay.
- **Mounted, and no direct session yet** is no answer for the person, whose share is open: the next tick finds the mount
  and dials again.
- **An unmount nobody hears of** (none seen: five forced unmounts of a dead mount each raised
  `NSWorkspaceDidUnmountNotification`, macOS 27.2.0, Docker Samba behind a proxy, 2026-12-26) leaves the volume
  registered, and the operation carries on over its own direct session, which needs no mount.
- **One attempt per share** (`DialFlights`), however many files of however many operations wait. Dropping the last
  waiter calls it off.
- **Linux and Windows always leave it to the person** (`os_mount::TELLS_WHO_UNMOUNTED`). GVFS and the mount table don't
  say who took a share away. On Windows a mapped drive stays mapped while its server is away, and the session reconnects
  in place, so one that left was taken away.

Rules: `smb_share_back_test.rs`. Real mounts, a copy included:
`apps/desktop/src-tauri/src/drive_cells/share_back_live_test.rs`.

## Which server a share is on

One NAS reached by its LAN IP and by Tailscale mounts as two volumes with two ids. The only proof they're one share is
the GUID the server answers NEGOTIATE with, paired with the share name (the GUID names the BOX, so it never groups
alone), and only when the server MINTED that GUID. `server_guid.rs` holds it as `ServerGuid`, which can't be all zeros
(smb2 fills `Guid::ZERO` before a negotiate lands); `smb_server_guid.rs` records it, as a saved row's `serverGuid` (§
"Saved SMB shares"), with how it was learned beside it as `serverGuidProof` (`GuidProof`: `authenticated` or
`unauthenticated`). Ask Cmdr's tools read both to treat the two ids as one
(`crates/cmdr-agent-tools/src/place/same_share.rs`): any GUID makes a `sameShareAs` hint, and only an `authenticated`
one on BOTH rows lets one id answer for the other.

- ❗ **A Samba GUID proves only a name** (#1518). Samba doesn't mint one: it copies its lowercased NetBIOS name into the
  16 bytes, NUL-padded (a QNAP named `naspolya` negotiates `7073616e-6c6f-6179-0000-000000000000`, little-endian ASCII;
  verified from the dev log, 2026-11-26). So two Pis named `raspberrypi`, each with a `public` share, answer one GUID.
  `ServerGuid::origin()` reads the shape off the bytes (`GuidOrigin::NameDerived`: printable ASCII, then only NULs), and
  `share_identity.rs::same_share` takes only a `Minted` GUID as proof, so a Samba NAS by LAN and by Tailscale is two
  shares to Ask Cmdr: no `sameShareAs`, no redirect, signed in or not. The GUID is still recorded as is (its origin is
  derived, never stored). `GuidProof` is orthogonal: a signed-in Samba session still proves only a name.

- **The proof that won is the one recorded** (`known_shares::record_guid_in`): a fill by the probe or a guest session
  records `unauthenticated`; a session signed in as the ROW'S OWN account records `authenticated`, whether it overwrote
  the GUID or confirmed the one a probe filled. ❗ `record_guid_in` decides the proof itself, from the row's account and
  the session's (`signed_in_as`), so no writer can hand one in: a session signed in as someone else only fills. Its
  three callers are `record_negotiated_guid` (a session), `adopt_live_guid`, and `record_probed_guid`, one test each in
  `smb_server_guid_test.rs`. A row saved before the field reads `unauthenticated` until a signed-in session records its
  GUID again, and every refresh of a row (a remount, a share-list reconnect) keeps the GUID and its proof together
  (`keep_recorded_guid`).
- ❗ **Except across accounts: the one thing that moves a proof down.** A save that changes the share's account
  (`known_shares::share_account`, folded, a guest counting as none) keeps the GUID as a hint but demotes it to
  `unauthenticated`: proof earned signed in as one account must not let `same_share` answer a read with a session that
  opens the share as another. An add naming no account keeps the saved one, so it demotes nothing.

- **A direct session coming up records its GUID** (`record_session_guid`, from both `smb_upgrade` install paths, read
  off `SmbVolume::diagnostics` with no I/O). Signed in as an account it OVERWRITES the row's (a NAS restored or replaced
  mints a new one, and the latest authenticated answer is the truth), when that account is the row's; as a guest or
  another account it only fills. A live share with no saved row keeps it in memory (`live_share`, where the session
  vouches for itself), and the row a mount saves later adopts it (`adopt_live_guid`) under the same rule: the upgrade
  can land before `remember_mount`'s row does.
- **The probe fills the rest**: a NEGOTIATE-only dial of the saved address (`cmdr_smb::connection::probe_server_guid`,
  no session, no credentials, 3 s per step), only for rows with no GUID whose share name another row shares, one pass at
  a time, 20 s after startup and whenever a mount saves a share row. ❗ It only ever FILLS: whatever answers on a saved
  LAN IP from a hotel network isn't proven to be the share's server, so it can't replace a recorded GUID.
- ❗ **Only rows a mount went through count** (`volume_id` set), as a target or as a twin (`rows_to_probe`): a share an
  add named (`smb://host/share`, or an approved Ask Cmdr suggestion) is on a host nobody connected, and Cmdr doesn't
  dial one on its own initiative. Its first mount makes it count (`smb_server_guid_test.rs`).
- ❌ **Never from a tool handler**: a model's read must not dial a host. Nothing under `cmdr-agent`, `mcp/`, or
  `location/` names the recorder or the probe (`guid_probe_reach_test.rs::no_tool_handler_reaches_the_probe`).
- The Docker SMB fixtures answer distinct GUIDs per container (verified on smb2 0.35.0 with the `guest` and `auth`
  fixtures, `smb_integration_probe_reads_the_server_guid_without_credentials`, 2026-10-26) only because their hostnames
  (so their NetBIOS names) differ: each GUID is that name, so it's `NameDerived` and never pairs two shares. A test that
  needs a proven pair uses a minted GUID in a unit fixture.

## Telling the user about a kernel-mount fallback

The log above answers "why is this share slow" for whoever reads logs. `os_mount_notice.rs` answers it for the person
using the app: `announce_os_mount_fallback` emits
`SmbFellBackToOsMount { volume_id, share, reason, display_name, after_update, sign_in }`, and the frontend raises a
notice with a "Try connecting directly" button (`src/lib/file-explorer/network/DETAILS.md` § "The OS-mount fallback
notice").

**A refused dial says the share needs an account (`sign_in`).** `register_smb_volume` reads the failed dial through
`CredentialsNeededReason::of_refused_dial` (`Refusal::of`, status AND step): a guest turned away is `NoCredential`, a
saved account's password refused at sign-in is `CredentialRejected`, and a saved account the share won't open is
`AccountNotPermitted`. The notice then offers "Sign in". Decision: a separate field, ❌ not a new `UpgradeFailure`
variant, because `UpgradeFailure` is also the manual flow's `NetworkError` contract, which answers a refusal as
`CredentialsNeeded` and so would carry a variant it can never send. `reason` keeps its own reading beside it (a refusal
is `Unexpected` there), so the frontend reads `sign_in` first. Pinned by
`smb_connect_directly_test.rs::a_refused_dial_says_which_sign_in_the_share_needs`.

**A namespace on another server nobody allowed is `UpgradeFailure::OtherServerNotAllowed`**, which also drops the
button, with its own sentence: repeating can't help, and nothing on this path can ask (`crates/cmdr-smb/DETAILS.md` §
"Signing in through a link").

**A connection whose security didn't check out is `NegotiationInvalid` or `EncryptionUnavailable`** (smb2 0.41), which
drop the button too, each with its own sentence: smb2 closed a connection whose negotiation the server didn't confirm
(`ErrorKind::NegotiateValidationFailed`, SMB 3.0 / 3.0.2; possible tampering), or the share requires encryption the
connection agreed on no cipher for (`Error::EncryptionUnavailable`, read by variant since `EncryptionRequired` shares
its `Unsupported` kind). Repeating gets the same negotiation. The kernel mount stays, and it checks its own negotiation.
An unconfirmed negotiation also reaches the security log (`smb_dial_refusal::record_security_refusal`, both upgrade
paths; a share listing's through `smb_client.rs`, which also records a listing reply refused for its signature),
`apps/desktop/src-tauri/src/security_log/DETAILS.md`. So does a dial whose sign-in reply was refused for its signature
(`ErrorKind::SignatureInvalid`), marked `SmbSignatureSource::DirectConnection`: it raises its own security notice with
no Reconnect, since the share stays on the kernel mount and there's no Cmdr session to reconnect (#1007,
`apps/desktop/src-tauri/src/security_notices/DETAILS.md`). That notice replaces the fallback notice for this case:
`record_security_refusal` answers `SecurityRecord::RaisesNotice`, and the auto path then skips
`announce_os_mount_fallback`, whose "Try connecting directly" would only be refused again (#1013). An unconfirmed
negotiation answers `RecordOnly`, so its fallback notice stays. `EncryptionRequired` (Cmdr's own "Always require SMB
encryption", § "Requiring SMB encryption") is the third such reason: the same server gets the same answer until it or
the setting changes.

**The reason rides along so the notice can drop that button.** `UpgradeFailure::ShareNotOnServer` (the server answering
`STATUS_BAD_NETWORK_NAME` at TreeConnect) is the one failure here that repeating cannot fix: the same identity asking
the same server for the same share gets the same answer. Every other variant is a condition that can pass on its own,
including a DFS namespace whose targets are all down, which smb2 reports as `DfsNoReachableTarget` and which classifies
as `Unreachable` precisely because the storage may come back. ❌ Don't fold `ShareNotOnServer` back into `Unexpected`:
that is what put a button on screen that could only ever fail (ERR-HYPZG), and it read as "something went wrong" about a
server that had given a perfectly clear answer.

Two look-alikes carry the same status on the wire and deliberately never reach that arm, because smb2 gives each its own
variant: a scale-out cluster redirect (`Error::ShareRedirected`, MS-SMB2 § 2.2.2.2.2) and the namespace case above.
Pinned by `smb_connect_failure_test.rs::a_missing_share_is_read_as_such_and_its_look_alikes_are_not`.

**It speaks through `NetworkEvents`** (`events.rs`). A share's session-state transitions go out through the volume
host's event seam instead, so the SMB backend names no `tauri` type at all.

**Only the auto paths speak, and only when someone is watching.** `register_smb_volume` is the fallback that nothing
else announces: the startup pass over existing mounts, the FSEvents mount watcher, and Cmdr's own `mount_network_share`
all land there. `try_smb_upgrade` (the manual "Connect directly") returns its failure to the caller, who is a person
watching a spinner, so a notice there would say the same thing twice.

**Each auto caller states whether it may speak, as a `FallbackNotice`** (`os_mount_notice.rs`), threaded through
`resolve_and_register_smb_volume` and `register_smb_volume` into `announce_os_mount_fallback`. ❌ It has no `Default`,
so a new trigger must answer the question at the type level rather than inherit an answer.

- `Announce`: someone is looking at the share now. The FSEvents mount watcher (usually a share mounted in Finder a
  moment ago), `mount_network_share` (Cmdr's own connect), and the pane-open upgrade (`smb_pane_upgrade.rs`).
- `StayQuiet`: nobody asked. The adopter pass (`cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts`), at
  launch and on each networking intent. A notice arriving unprompted at launch read to an early user as Cmdr reaching
  out to their NAS uninvited and something breaking, while the share worked all along (issue #128). The yellow
  `os_mount` dot still marks the share, and its switcher row's direct-connection switch or the chip's dot still act on
  it.
- ❗ **A quiet caller never touches the ledger.** Claiming the server silently would mute a later `Announce` on it for
  the rest of the run: the same muting `clear_os_mount_notice` and `forget_unmounted_volume` exist to prevent, from the
  other direction. Pinned by `os_mount_notice_test.rs::a_quiet_caller_stays_silent_and_leaves_the_server_untold`.

**Once per SERVER per run, not once per share.** The auto paths call `register_smb_volume` once per MOUNTED SHARE, and
what failed is a property of the connection to the server: a stale password or a sleeping host rejects every share on it
identically. A NAS whose shares all remount at login would raise one notice per share, which is worse than the silence
it replaces.

**The ledger asks `server_identity::same_machine`, not a string key.** `statfs` echoes back whichever name form each
mount used, so one NAS arrives as `192.168.50.10` on one mount and `Testnas._smb._tcp.local` on the next. That's also
why the ledger is a `Vec` rather than a `HashSet`: identity here is an equivalence relation over the live mDNS state,
not a value to hash. Its one weak spot is the same one `same_machine` documents: before discovery warms, an IP and a
name look like two servers, so the worst case is two notices rather than one, never a missed one.

**An E2E run never gets here at all.** The notice's one trigger is the auto-upgrade of a mount the app didn't make, and
under E2E every such mount is the developer's own, on this machine reliably `/Volumes/testshare`. So the startup adopter
returns early (`ThisRun::is_e2e`, checked in `cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts` BEFORE the
scan), and no E2E run waits on mDNS for a real NAS, reaches for its Keychain entry, opens a session to it, or raises a
toast about it that then fails whichever spec is running. The FSEvents mount-time path is deliberately NOT gated: a
mount that appears DURING a run is the test's own fixture.

**One upgrade at a time per volume, so the notice can't be raised by a loser.** Every path re-checks `is_already_direct`
before connecting, but that alone is a check-then-act: the mount-time and startup paths both looked, both saw "not
direct", and both connected on one mount 20 ms apart. The attempt that failed announced a fallback that the other
attempt's session disproved 55 ms later, and nothing retracts a notice the frontend already has, so the user was told
they were on the slow path while a direct session served their files (ERR-ABXW4). `smb_upgrade`'s `lock_volume_upgrade`
holds a per-volume-id lock across the whole attempt and the re-check happens under it, turning the sequence into
lock-check-act: the second path waits, sees the first one's `Direct` volume, and skips. The redundant session, auth
round-trip, and volume replacement stop happening too. The lock is per volume, not global, so a NAS remounting every
share at login still warms them in parallel.

**A landed direct session clears the server's entry** (`clear_os_mount_notice`, called from both the auto and the manual
install paths). A notice describes a situation, not an event: once the server is off the slow path, the next genuine
regression is worth saying out loud again. Without the clear, one bad startup would mute the notice for the rest of the
run.

**So does the unmount of the share the notice named** (`forget_unmounted_volume`, called from both mount watchers when a
volume's last root goes). The frontend retires a notice once its share leaves the volume list, so a server still counted
as told would stay silent through a genuine fallback after a remount, with no notice on screen to account for the
silence. The ledger remembers which volume each server's notice named, and only that volume's departure counts: another
of the server's shares unmounting leaves the notice up, so the server stays told.

**So does switching that share's direct connection off, which also withdraws the notice** (`withdraw_os_mount_notice`,
called from `smb_direct_switch::set_direct_connection_for` on every switch-off). The notice's button would otherwise
offer exactly what the user just opted out of. The volume list doesn't carry the switch, so the frontend can't infer
this one: the backend forgets the ledger entry (same per-volume rule as the unmount) and emits
`SmbOsMountNoticeWithdrawn { volume_id }`, which the frontend bridge turns into a dismissal. Living in the switch's one
volume-keyed setter means every route to it (the switcher row today, MCP or anything later) withdraws the notice without
remembering to. A later fallback on another of the server's shares still speaks, since no notice is on screen for it
anymore; the switched-off share itself never dials, so it can't raise one. Pinned by
`smb_direct_switch_test.rs::switching_off_withdraws_the_shares_slow_connection_notice`.

## The per-share direct-connection switch

"Use Cmdr's fast direct connection" is a per-SHARE choice, defaulting to on. Running a direct session is a property of
one mount, and `register_smb_volume` already runs once per mounted share, so that's the grain the decision has. (The
fallback-notice ledger is per SERVER instead, because a stale password or a sleeping host fails every share alike:
different question, different grain.)

**Stored as an opt-out list, `KnownSharesStore::direct_connection_opt_outs`**, ❌ not a flag on `KnownNetworkShare`.
That type records Cmdr's own connects (server-level sign-in history, and the shares Cmdr itself mounted, § "Saved SMB
shares"), so a share macOS mounted has no row; minting one would invent a connection history that then shows up in the
Servers list. Absence means on, so a `known-shares.json` written before the setting existed keeps every share on the
fast connection. The store writes without being handed the folder (the path is kept at load), because "Connect directly"
records consent from code the MCP executor calls too.

**Matched by `server_identity::same_machine`, never a key.** `statfs` spells one NAS `192.168.50.10` on one mount and
`Testnas._smb._tcp.local` on the next, and a choice the other spelling can't see looks like the switch resetting itself.
Setting it clears every entry naming the share first, so one share keeps one entry. The auto path passes both the
`statfs` name and the address it resolved, so discovery that has just resolved the name is what pairs them.

**The gate: `smb_direct_off::switched_off` (both switches), read in `register_smb_volume` under `lock_volume_upgrade`,
right after `is_already_direct`.** Act time, like the direct re-check, so a switch flipped during the mDNS wait counts.
Read again once the dial lands (`register_session_unless_switched_off`): a flip meanwhile closes the session instead of
registering it. The startup pass, the FSEvents mount watcher, the pane-open upgrade, and Cmdr's own
`mount_network_share` all funnel through there (the pane-open upgrade also reads the switch early, only to skip a
pointless mDNS wait and Keychain lookup). ❗ **Any new auto trigger must reach the dial through `register_smb_volume` /
`resolve_and_register_smb_volume`, or ask `switched_off` itself before and after dialing**; one that dials some other
way makes the switch do nothing. Both take a `FallbackNotice` (§ "Telling the user about a kernel-mount fallback"). A
switched-off share returns before dialing, so it never fails and never raises the fallback notice.

**Asking is consent, and only a person's click asks.** The three `upgrade_to_smb_volume*` commands go through
`claim_mounted_share`, which turns the switch back on before dialing, so the switch can't strand someone in a state they
can't click out of. Neither switch gates them.

**Decision** (David, 2026-12-23): what a person switched off stays off, never behind their back. So an agent's
`upgrade_smb_to_direct` and the indexer's `ensure_direct_smb` take `connect_directly_unless_switched_off`, which reads
both switches, flips neither, and answers `DirectConnectionOff`. Through the click's door, turning drive indexing off
and on again would resume every indexed share and switch it back to direct for good. The agent gets the
`directConnectionOff` refusal, and "Turn on indexing" gets `DriveIndexRefusal::DirectConnectionOff`, which says where to
connect. Pinned by `smb_connect_directly_test.rs::an_upgrade_nobody_clicked_for_leaves_what_a_person_switched_off`.

On only saves; the frontend then runs "Connect directly" for an `os_mount` share, which owns sign-in and the toasts.
Every off also withdraws the share's slow-connection notice (§ "Telling the user about a kernel-mount fallback"), so ❗
a new route that switches a share off goes through `set_direct_connection_for`, not
`known_shares::set_direct_connection_enabled` directly.

## Switched off closes at once

**Decision** (David, #2336): when either switch goes off, Cmdr closes the direct connections it covers right away, even
in the middle of a transfer, and asks nothing first. A person who switches this off wants the connection gone; one that
lives on for as long as a copy runs, or comes back after a sleep, isn't.

The two flips, "Connect directly to SMB shares" (`set_direct_connections_enabled`) and a share's own switch
(`set_direct_connection_for`), run the same three steps:

1. **Store the choice.** From here on, no dial gets a session: each asks right before it dials and again as it lands
   (`register_session_unless_switched_off`), and closes its own session if the answer changed. A person's "Connect
   directly" asks too: it goes past a switch that was off when they clicked, not past one they flipped since
   (`smb_direct_off::AskedBy`). A share's own switch is saved by the names its mount goes by, or, when the mount hangs,
   by the ones its open session was dialed for.
2. **Close every session the switch covers** (`smb_direct_off`), all at once. ❗ Not off the registry, which knows only
   the newest volume under an id: a running copy can hold the one before it. So each session the app opens leaves its
   `Volume::off_switch` there (`note_session`), and it stays as long as anyone holds the session. The share's own switch
   closes by server and share rather than by volume id, since one share can be mounted under two ids. Which sessions is
   settled at the flip, so one a person clicks for right after it stays. What closing does inside a session:
   `crates/cmdr-smb/DETAILS.md` § "Switched off by a person".
3. **Serve the share without one** (`serve_without_direct_connection`), under `lock_volume_upgrade`, so it waits for a
   dial in flight. A session that's live by then is a newer choice, and stays:
   - The system has it mounted: a `LocalPosixVolume` at the same root takes over under the same id, through
     `register_replacing_predecessor`. It reports a watch gap, so the share's index reads stale: the session's watcher
     stopped with it, and the OS mount reports only this machine's changes.
   - Nothing else serves it (kept inside Cmdr only, or its mount went away): it's disconnected as Disconnect does it, so
     panes on it go home and the saved row stays in the Servers list. The switch answers `Disconnected`.

What that means for what's running:

- **An operation on the share stops with `WriteOperationError::DirectConnectionOff`**, keeping what it finished. ❗
  Neither it nor one still waiting its turn carries on over the system mount by itself: an operation keeps the volumes
  it was started on (`crates/cmdr-operations/src/transfer/DETAILS.md` § "A direct connection switched off"). Starting it
  again, or undoing it, is a new decision and runs on whatever serves the share by then.
- **The viewer's next read** answers `ViewerError::DirectConnectionOff`, with Retry.
- **A pane** re-lists through the mount, or goes home. A pane whose share was in its reconnect backoff leaves that view
  once the mount serves it (`smbReconnectManager.servedByOsMount`).

**How one could come back, and what stops each**: a wake, a drop's own retry, and the session's watcher meet the
volume's one-way `SwitchedOff`; app start, the mount watchers, and a pane landing on the share all dial through
`register_smb_volume`; the indexer and an agent through `connect_directly_unless_switched_off`; a restored tab, a saved
share, and the share list through `smb_in_app_only::way_in`; a waiting operation holds the closed volume.

❗ **Only the on-to-off flip closes anything.** The frontend may push "off" again, and a direct session under a
switched-off setting is one a person clicked "Connect directly" for since, so its reconnects are theirs too. ❗ A share
switched back on right away still loses the session that was closed, which nothing can bring back: the system mount
serves it until the next upgrade.

Pinned by `network_cells/smb_switched_off_test.rs`, end to end on the in-memory SMB server through the app's engine:
both switches, with a running copy each way, a running move, a file just being finished, a waiting operation, an undo, a
share kept inside Cmdr only, an open file in the viewer, a click still on its way, and everything that could reconnect.
Its `smb_switched_off_edits_test.rs` cuts off every step of an overwrite, a delete, a batch rename, a zip edit, "Move
into the archive", and an undo, then runs each again. The registry's half is `smb_upgrade_test.rs`.

## A delete or a move asks for the direct connection

Through the OS's mount nothing tells a link from a folder, so before the write engine removes a folder on a share it
asks for the share's direct connection (`crates/cmdr-operations/DETAILS.md` § "Links a share hides").
`smb_link_doubt.rs::connect_to_see_links` answers, through the engine's `OperationVolumes::connect_share`:

- **It follows the switches**, ❌ never "asking is consent": the person asked for a delete, not for a connection. The
  global switch and the share's are read before the mDNS wait and again under the upgrade lock (`try_smb_upgrade` as
  `AskedBy::Cmdr`), and each has its own `LinkDoubt`, since the dialog's advice differs.
- **It signs in as an auto upgrade does** (`auto_sign_in`), with the saved credentials looked up as person-started.
- **It says nothing itself**: no toast, no fallback notice. The dialog that asked shows the answer.
- **For a picked file or link it gives up early** (`connect_soon`, the engine's `connect_share_soon`): no question
  follows, so nobody should notice the wait. Three seconds, then the item goes through the mount while the dial goes on
  by itself, and a share it didn't work for is left alone for a minute, as a pane leaves it. A switch that's off is read
  each time.
- **A path under a mount counts whatever volume id it came with** (`share_at`), so a mount opened through the disk's own
  volume is asked too.

The person's own way out is the dialog's "Turn on direct connection", which is `connectDirectly` in the frontend and
goes through `claim_mounted_share` like every other press.

## Keeping an SMB share inside Cmdr only (no system mount)

"Keep SMB shares inside Cmdr only" (`network.smbInAppOnly`, off by default) makes a share Cmdr connects to exist only on
its direct smb2 session: no system mount is made, nothing appears in Finder, and no path on the share opens in another
app. The volume registers at a root only this app speaks, `smb-in-app://<server>:<port>/<share>` (`smb_in_app_only.rs`),
over the same `SmbVolume` as any upgraded share: path translation is text over the root, so a scheme-led root needed
exactly one fix (a root-led path must match the root before the relative-path read, `cmdr-smb`'s `paths.rs`).

- **The decision is one function**, `smb_in_app_only::way_in`, asked at ACT time by both Cmdr-initiated connects (the
  share-list mount `mount_network_share`, a saved share's connect). With the mode on and no system mount of the share
  already up, the share is dialed in-app-only, or, when either direct-connection switch is off, not at all. ❗ A share
  the OS mounted (Finder, a login item) is never unmounted by this mode: it adopts its direct session beside its mount
  as before, and a connect that finds it mounted takes that road too. The mount-exists read is the mount table snapshot
  (`volumes::smb_mounts`), which touches no mount, so it can't stall deciding.
- **Switched off, the share doesn't open** (`WayIn::SwitchedOff`): the mode leaves the direct session as the only way
  in, and a system mount is what it promises not to make. Both connects answer `DirectConnectionOff` with the server,
  the share, and which switch it is, before any dial or password question. The pane says so and offers "Switch on and
  open" (`apps/desktop/src/lib/file-explorer/network/allow-direct-connection.ts`): the share's own switch through
  `allow_smb_direct_connection`, the setting too when that's off, then the same open again. An agent's `connect_volume`
  answers `directConnectionOff` and is told it's the person's call.
- **The dial is `smb_in_app_only::register_smb_volume_in_app_only`**, the manual upgrade's twin with no mount to take
  over: same address resolution, per-volume lock, retry and GUID recording, but the anchor is the synthetic root and the
  answer is a typed `MountError` (mapped by `smb_in_app_only::mount_error_of` from the same refusal reading), so the
  credential ladder around it (`mount_with_session`, a sheet's answer, a saved share's stored password) behaves exactly
  as for a kernel mount, guest-turned-away retry included. ❗ No fallback notice: with no kernel mount there is nothing
  to fall back to, and the caller words the refusal itself.
- **The volume id keys on the resolved server**, there being no `statfs` row to read a canonical spelling off: the root
  minted, the connection params, and `smb_volume_id` all carry the one dialed spelling. A later Finder mount of the same
  share registers under its `statfs` id, which may spell the server differently; the two then coexist as two volumes for
  one share until one disconnects (accepted: the mode's promise is that Cmdr made no mount, not that it polices the
  person's).
- **Paths are never OS-visible.** `SmbVolume::paths_are_os_visible` answers false for a synthetic root from the first
  listing (the `cmdr-smb` `MountRoot` carries the fact), so drag-out publishes no `file://` URL and Open-with says the
  share has no outside path, exactly as for an SFTP place. A promotion onto a real OS mount (the person mounted the
  share meanwhile) answers true again, per instance.
- **Resolution and the switcher.** `resolve_path_to_volume` answers an `smb-in-app://` path from the registry's root set
  (`mount_id_for_path`), ❌ never by parsing the root back into a server and ❌ never dialing; before the `smb://` arm,
  so a disconnected share's path never lands on the Servers list. A restored tab doesn't ask it: launch keeps the tab on
  its saved share, and the pane dials it (§ "Saved SMB shares", `restoreShareTab`). The switcher row comes from
  `fold_saved_smb_shares`: a synthetic share's saved `mount_path` IS its root, so its row serves both lives (registered,
  enriched live; disconnected, the saved row that reconnects in-app-only).
- **Disconnect drops the session, nothing else.** `smb_in_app_only::disconnect_volume` (through
  `disconnect_place_inner`, eject, and `disconnect_smb`) unregisters and broadcasts; eject decides it by the synthetic
  root, never `diskutil`, whose FSEvents pipeline would unregister a session nobody dropped. Host-level Disconnect drops
  a host's in-app volumes beside unmounting its mounts, and "has mounts" counts them, so the menu doesn't vanish for a
  host whose shares were never system-mounted.
- **Saved is saved.** `remember_mount` resolves a synthetic root's volume id from the registry instead of `statfs`, and
  the row's `mount_path` is the synthetic root, which is also where a saved row lands and where the next connect
  re-enters in-app-only. Turning the mode off later reconnects through the kernel mount as before; the saved synthetic
  path then resolves to nothing and the row re-points at its mount.

Pinned by `smb_in_app_only.rs` tests (the mint, the refusal mapping) and
`commands/volumes.rs::resolve_location_unregistered_in_app_path_returns_none`.

## A server's share list is a listing on the `network` volume

`share_list_volume.rs::SmbServerVolume` is registered as `network` at startup (`lib.rs`), rooted at `smb://` (the
app-path grammar spells it `smb:///`). `smb://` lists the Servers list (§ "The Servers list's rows"); a server's share
list at `smb://<key>[:<port>]` lists one folder `FileEntry` per share, `smb://<key>/<share>`, carrying the server's
description as `cmdr_fs::share_meta::ShareMeta`; a path at or inside a share answers `NotConnected` (a share is mounted,
❌ never entered here). Every door in the frontend opens one by path
(`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "A server's share list (kind-from-path)"); design history:
getcmdr/cmdr#1511.

- **Only a pane the person pointed at a share list dials** (#324: listing signs in to the server). The engine's pane
  open reads through `Volume::list_directory_for_pane` (`cmdr_listing`'s `list_as_stored`) and ⌘R through
  `list_directory_for_refresh` (which drops the share cache first). Every other reader reaches
  `list_directory_with_cancel`: Ask Cmdr's `list_dir` (`cmdr_listing::entries_as_stored`), About, a size walk, a
  respell. Those get the share cache by `smb_client::cached_listing`'s rule, else `NotConnected`, ❌ never a dial.
  `get_metadata` reads memory and the cache only. **Decision**: a separate trait read the engine calls, ❌ not a
  listing-context flag: a flag would have to ride every read path into the backend, and the pane's open is already its
  own call site. Pinned by `share_list_volume_test.rs`'s `a_read_that_is_no_pane_never_dials`.
- **A saved share carries its place** (`ShareMeta.saved`, `cmdr_fs::share_meta::SavedShareMeta`): its volume id, its
  pin, `Connected` while the mount table holds it from that server (else `Saved`), and the account (the live mount's
  while connected, else the saved one). `servers_listing.rs::saved_shares_on` finds the server as the SAVED Servers row
  that opens this share list (`ServerOpens::ShareList` of the path's address), so the share list and its Servers row
  name one server (a Bonjour twin included), then matches its places by share name and the mount table by
  `server_identity::mount_is_from`. Memory, the stores, and the mount table only: ❌ no dial, ❌ no Keychain read. The
  frontend draws the dot, words the account, and offers Pin and Forget share from it. Pinned by
  `a_saved_share_carries_its_place_on_the_share_list`.
- **An open share list re-lists from the share cache when its saved facts may change** (`servers_relist.rs`: the same
  `volumes-changed` that every pin, Forget share, mount, and unmount republishes), through
  `SmbServerVolume::cached_share_list_entries`: the cached shares with their facts read afresh, ❌ never a dial. With
  nothing cached (the cache expired) it hands nothing, so the rows on screen stay until the next listing. Pinned by
  `a_share_list_relists_from_the_cache_with_fresh_saved_facts`.
- **Only a FORCED refresh re-reads it**: the volume answers `WatchCoverage::EveryWriter` with no watch armed (nothing in
  the app writes a share list), so the unforced `refresh_listing` a delete or trash sends to both panes short-circuits
  instead of dialing (and maybe reading the Keychain). ⌘R and MCP `refresh` force, so a share a server's admin added
  shows there or on the next open. **Decision**: the coverage answer, ❌ not a share-list arm in `refresh_listing`: the
  short-circuit is the one gate every unforced caller passes. Pinned by
  `only_a_forced_refresh_dials_an_open_share_list`.
- **The pane read signs in with `share_list_sign_in::list_for_pane`**: a typed account's session credential, else its
  stored password read ONCE, else `AuthRequired`; with no typed account, guest, and only a guest turned away (a sign-in
  class) falls to the session credential, else the one stored read. Every other reader (a non-pane read's cache rule)
  stays memory-only. Timeout and cache TTL are smb_client's defaults (15 s, 30 s): the frontend's `network.timeout` /
  `network.shareCacheDuration` settings don't reach the backend (a settings-plumbing gap, not this volume's).
- **The Keychain is read at most once per server per session** (`keychain::read_server_credentials_once` over
  `keychain_session.rs`'s `ReadOnce`, keyed by the server-level account name): a hit lands in the keychain's cache, a
  miss is remembered as spent, and a per-server turn lock makes a racing listing and mount ask once (per server, so one
  server's pending prompt never holds up another's: `a_pending_read_blocks_only_its_own_server`). ❌ Only a pane listing
  and a person's mount reach it (a bare share mount, and a saved share's dial, `smb_saved_shares.rs::stored_password`);
  pinned by `keychain_session_test.rs`, `share_list_sign_in_test.rs`, and
  `a_saved_share_reads_the_store_once_hit_or_miss`, and the no-dial pin (`a_read_that_is_no_pane_never_dials`) is also
  the no-read pin, since `ServerShares::list` is the only way to it. The OS-mount upgrade
  (`smb_server_address.rs::get_keychain_password`) shares the memo, under § "The OS-mount upgrade reads the Keychain
  only for a person".
- **The session credential**: a sheet's answer that worked (`list_shares_with_credentials`, or a mount sent credentials)
  becomes the server's (`keychain::remember_for_session`), Remember or not, under `share_list_sign_in::session_names`:
  the name the person knows it by, then each dialed address ❗ on ITS port (a bare hostname would sign the 445 server on
  the same machine in). ❗ That one function spells the set on both sides: the sheet's listing files under the host its
  share list resolved (`names_for_sheet_answer`, over `KnownHosts::by_id`, so a saved or a not-fresh host gets its name
  too), and the mount looks up under `mount_session_names`; pinned by
  `a_sheet_answer_is_filed_where_the_mount_looks_it_up`. A mount's answer also stands when the mount stopped short of
  judging it (out of reach, share missing: `mount_with_sheet_answer`), so the pane's Try again sends no password; one
  the server turned away (or the person cancelled) doesn't. The pane's re-list and `mount_network_share` with no
  credentials sign in as it (`share_list_sign_in::mount_with_session`: the session credential, else the stored read up
  front for a typed account, else guest, and a guest the share turns away costs the stored read and one more mount).
  Forget saved password (`forget_server_credentials`, `delete_credentials`) and Forget server (`forget_saved_smb_host`)
  drop it; the one-read memo stays spent.
- **Typed refusals**: a refused listing is `VolumeError::ShareListRefused` (`cmdr_fs::share_list::ShareListRefusal`: the
  `ShareListError` plus the server's discovery name). `friendly_error` turns a sign-in class
  (`ShareListError::wants_sign_in`: `auth_required`, `signing_required`, `auth_failed`) into the calm `shareListSignIn`
  reason with the `sign_in_to_server` action and no retry, and the rest into `shareListUnavailable`
  (`crates/cmdr-fs/src/volume/friendly_error/kinds.rs::share_list_refused` has the table); the frontend words both
  through `renderShareListError`. The security-log call stays in `smb_client::list_shares`.
- **The account it listed as** rides `listing-complete` as `shareListAccount` (`cmdr_fs::server_meta::ShareListAccount`,
  the frontend's `SignedInAs` shape), read from the volume's per-host memory (`SmbServerVolume::listed_account`); a
  cached list doesn't say, and a refusal clears it.
- **The path**: the frontend writes it (`apps/desktop/src/lib/servers/share-list-path.ts`, which says why the key is a
  Bonjour name or a typed address and ❌ never an IP); `share_list_path.rs` is the one Rust reader, and its
  `share_list_path` writes a Servers row's path to the frontend's bytes (JavaScript's lowercasing, final sigma and all,
  ❌ no NFC fold, which only the reader does). Both languages read `share-list-path-cases.json`, so the escaping and the
  case, NFC, and port folding can't drift.
- **Resolution** (`share_list_path::resolve`, memory only): fresh discovery first, a discovered host before a manual one
  (the frontend's `share-list-label.ts` picks the same, so a Servers row's actions sign in to the host the share list
  lists under), then the manual store (a launch where discovery hasn't loaded it), then a server an SMB share is mounted
  from (`KnownHosts::mounted`, made by `smb_share_parent::mounted_hosts` off the kernel's mount-table snapshot, the same
  host `..` out of that share opens), then a host only the display cache lists, ❗ with its IP dropped: that pairing is
  stale, and an IP DHCP handed to another machine must not get the dial.
- **Gotcha**: without the mounted tier, `..` out of a share macOS mounted by an address nothing else knows (a Tailscale
  IP) opened `smb://<ip>` and read "Path not found" (QA 2026-11-26). Every kind of server `..` can lead to is pinned to
  resolve: `every_kind_of_server_dot_dot_leads_to_is_one_its_share_list_resolves`, plus the SMB E2E's mount by IP.
- **What it isn't**: `BackendKind::ShareList`, read-only, unwatched (no watch arms; the coverage answer above is about
  writers), not indexable, no export, and `supports_local_fs_access` is `false` (the trait default `true` would hand
  `smb://<server>/<share>` to Quick Look and `std::fs`). `location::facts` skips it (it's no place), and favorites don't
  hold it. Its root stays `smb://` whichever server is listed, so the root history never reads a "move" that would
  rebase restored `smb://a` tabs onto `b` (`a_restored_share_list_tab_keeps_its_server_after_two_were_listed`).
- **Considered and rejected** (David, 2026-11-25): a listing overlay on a fake directory (overlays decorate a real
  listing, and a share list has no underlying directory); a frontend in-memory listing (the backend must own the sign-in
  ladder and the typed refusals); a volume id per server (`smb-server:<host>`) registered per visit (a lifecycle for
  something with no session to manage, while one `network` volume with path routing keeps the Servers list and its share
  lists on one volume, so the switcher, history, and the drop-foreign-listings prefix rule stay as they are).
- **The engine needed no change for the path**: `smb://<server>/` is its own scheme root in Rust (`smb:///` is another),
  and the listing engine never checks a listed path against the volume's root (verified by
  `the_engine_lists_a_share_list_as_folder_rows`, 2026-11-26).

## The saved-server listing

`saved_listing/` lists every saved server, one row per account or host; `saved_servers` re-exports it. Its wire types
are `cmdr-saved-servers`' (`crates/cmdr-saved-servers/src/listing.rs`), whose doc comments ship in `bindings.ts`.

- `listing(manual, known, hosts)` (`mod.rs`) is a pure fold over the stores: the manual SMB list, the share store, and
  the discovery list come in as arguments (the manual store reads a FILE), so a cell drives it without racing another
  over the process-global copies. SFTP, WebDAV, S3, and NFS are read from their stores inside.
- One `SavedServer` per account: SFTP and WebDAV are one place each (the account IS the place); an S3 account's places
  are its buckets plus its root (`s3_accounts.rs`); an NFS server's are its exports (`nfs_servers.rs`); an SMB host's
  are its saved shares (`smb_hosts.rs`).
- A place's `app_root` comes from `server_places::server_places()`, the one place that mints the spelling, ❌ never
  re-derived here.

### SMB hosts in the listing

- ❗ **A host's identity is where it dials, address AND port** (`smb_hosts.rs`), ❌ never the name a person gave it and
  never the address alone: one machine can run several servers (the Docker fixtures are ten on `localhost`). Its sign-in
  history and shares are filed under its discovery name (`localhost:11482`), so the listing matches store rows by that
  name, or by the address and port a mount dialed. Matching by the typed name once split a named host in two, and the
  made-up second row then took edits meant for the first. Its `address` carries the port off 445. Its saved shares are
  its places (§ "Saved SMB shares").
- **Manual entries go first**, because only a manual entry can carry a name a person typed; a share-history row for the
  same host then only lends it the time it was last used.

## The Servers list's rows

`servers_listing.rs::server_rows` decides the Servers list (`smb://` on the `network` volume): one flat row per saved
server, then one per host only mDNS knows. It's a pure fold over `ServerRowInputs` (the saved listing,
`fresh_discovered_hosts`, the volume list's connection states, the kernel's SMB mount table, and a snapshot of the
accounts share lists signed in as), so ❌ nothing in it dials, reads the Keychain, or `statfs`es a mount; a test injects
every input. The pane renders them through the standard views (`apps/desktop/src/lib/file-explorer/network/DETAILS.md` §
"The Servers list as a listing").

- **The volume lists them** (`SmbServerVolume`, `smb://`): one directory `FileEntry` per row (`server_entry`), with
  `server_meta`, the reserved icon id, and the last use as `modified_at` (a LAST USE: `supported_dates` answers
  `SupportedDates::LAST_USE` for `smb://`, so a Last used sort ranks the never-used last and isn't held in name order by
  "Folders always by name"), for EVERY reader (pane, ⌘R, `get_metadata` on a row's path; Ask Cmdr's location facts list
  no volume for `smb://`, so its `list_dir` doesn't reach them): memory, the stores, and the mount table only
  (`ServerShares::server_sources`), so #324 has nothing to gate. The listed accounts are a snapshot taken under the lock
  and released before anything else is read. Pinned by
  `the_servers_list_is_every_known_server_as_a_folder_for_every_reader` (no dial, no share-cache read).
- **Live, with no poll** (`servers_relist.rs`): `network-host-found` / `-lost` / `-resolved`, `volumes-changed` (every
  mount, unmount, saved-store write, and remembered mounted server republishes it), and a share list's listing (its
  account) each ask for a re-list; requests debounce for `QUIET` (150 ms, trailing edge, one per burst), and the quiet
  one hands the fresh rows to the panes as `DirectoryChange::Replaced`, which the engine diffs by path. ❗ With no
  listing open on `smb://` a request schedules nothing, and the quiet one checks again before building rows. The app
  asks for them (`events/network_mapping.rs::relist_servers_on_changes`): it listens by each typed event's `NAME` with
  an untyped listener and never reads the payload, so a payload it can't parse still re-lists (why typed listeners are
  banned: `apps/desktop/src-tauri/DETAILS.md` § "Typed events from Rust"). Pinned by `servers_relist_test.rs` and
  `the_engine_lists_the_servers_list_and_a_host_found_relists_it`.
- **Rows on other schemes**: a one-place server's row sits at its place (`sftp://…`), outside `smb://`. The engine keys,
  finds, and diffs rows by path and never checks a row's path against the listed one (pinned in
  `crates/cmdr-listing/src/cross_scheme_rows_test.rs`, 2026-11-26).
- **What a row carries**: its name, `cmdr_fs::server_meta::ServerMeta` (facts, no words: the row's own id, protocol,
  address, `ServerStatus`, account, saved, the one place a one-place server opens, its pin), the last-used time, a
  reserved icon id (`network:server-smb` for SMB, `network:server` for the rest, drawn by the frontend, ❌ no OS icon
  fetch), `ServerOpens`, where Enter leads (an SMB server's share-list address, `ShareListAddress::of_host`; a one-place
  server's place; an S3 account's root, its id plus the root's app root when the root is saved), and its `path`: the
  share-list path as the frontend writes it (`share_list_path`, so `..` from that share list selects the row by it), the
  place's app root, or the account's root (an unsaved root's is the root a bucket's app root sits under, the text a
  saved root's has).
- **Ids, targets, AND paths are unique, first writer wins**: the saved listing unions several stores, so one server can
  arrive twice, and the listing engine keys entries by path. Pinned by
  `never_emits_two_rows_under_one_id_whatever_the_sources_repeat`, `never_emits_two_rows_that_lead_to_one_place`, and
  `never_emits_two_rows_at_one_path`.
- **The merge** (`matching_hosts`: a saved SMB host claims every discovered host matching its id, its address as the
  host's discovery name or hostname ON THE SAVED PORT, or a label nobody chose; a discovered one speaks for the row; the
  name ranks a person's name, then the Bonjour name, then the stand-in). The label match compares lowercase strings, ❌
  not `server_identity`: it pairs a statfs-spelled LABEL with a Bonjour name, which no address-and-port identity
  answers. ❗ A name a person chose (`ServerNameSource::User`) never matches: the Tailscale entry renamed "Naspolya"
  claimed the LAN host mDNS found under that name and opened and signed in to the LAN address. An IP never matches here
  either; it's `bonjour_twins`' (below), because a matched host is what the row OPENS. Pinned by
  `a_name_the_person_chose_never_claims_a_discovered_host_at_another_address` and
  `a_saved_hostname_never_claims_a_discovered_host_on_another_port`.
- **The hosts a row stands for** (`ServerRow.hosts`): a saved SMB server's own id, its matched hosts, and its twins; a
  found host's own id. A share list listed under any of them (or under the host the row's own path resolves to) is that
  row's, by identity: Forget server drops their listed accounts and share-cache entries
  (`SmbServerVolume::forget_server_share_lists`, called by `forget_saved_smb_host` before the store rows go; a server
  saved by name lists under the DISCOVERED host's id, so a forget by the row's id left "as testuser" on the row and a
  reopen inside 30 s listed from the cache without asking), and `find_path_index` lands `..` from a twin's share list on
  the IP-saved row (`servers_row_path`), whose path is the IP's. Pinned by
  `forgetting_a_server_drops_its_share_lists_account_and_cache_under_the_host_it_resolves_to` and
  `a_share_list_at_a_twins_path_lands_on_the_row_that_stands_for_that_host`.
- **A server saved by IP merges with its Bonjour twin** (David, 2026-11-26): a DISCOVERED host whose resolved IP and
  port equal the saved address (`bonjour_twins`) is claimed too, so "Naspolya" at `192.168.1.111` is one row. ❗ The
  twin lends only its name and "found nearby"; the row keeps the saved server's id, account, and share list at the saved
  address. **Why**: the claimed host used to be what a row opened and signed in to, and an auth server added by IP then
  signed in to the discovered `SMB Test (Auth)` (the E2E leak `servers-list-flows.spec.ts` avoids). Plain
  address-and-port equality, ❌ never a GUID; another address of the machine (Tailscale) stays its own row.
- **Status**: a one-place server's (and an S3 account's most urgent place's) off the volume list's `ConnectionState`; an
  SMB server is `Connected` while a share from it is in the mount table (Cmdr's mount or the OS's), by
  `server_identity::mount_is_from` (address AND port, discovery pairing names with IPs), which wins over "Not connected
  yet"; else "Not connected yet" for a host saved without contact (#777), "Found nearby" only when a DISCOVERED host
  matches (❌ never the manual host Cmdr injects for it), "Saved" otherwise.
- **The account**: an SMB server's is the one its share list signed in as (by the matched host's id, then the row's),
  else the one it's set to be used with; an S3 account's is its key; a one-place server names none (its name says it).
- ❌ **Never merge two rows by server GUID**: a Samba GUID is the NetBIOS name (#1518), so one NAS at two addresses is
  two rows (`keeps_one_nas_at_two_addresses_as_two_rows`).
- **Not here**: the order (the pane sorts), a many-place server's places (a saved share's facts are on its share list),
  and every word (the frontend's).

## "Show “..” in the top folder"

In an SMB share's top folder, `..` opens the server's share list (#1238; the frontend flow:
`apps/desktop/src/lib/file-explorer/network/DETAILS.md` § "`..` out of a share's top folder"). `smb_share_parent.rs`
answers by volume id, reading the share mounted at the volume's root off the kernel's cached mount table
(`volumes::smb_mount_info_at`), so a share macOS mounted works like one Cmdr mounted.

- **Every top-folder listing carries the answer** (`ListingCompleteEvent::share_parent`, filled by
  `host_wiring::listing::events` only when the listed path is the volume root). Two reasons: the pane knows whether its
  top folder has a `..` row in the same frame as the rows (a late answer inserted the row and shifted every index by
  one), and an answer asked too early never sticks. ❗ Regression anchor: a saved share the pane landed on before its
  mount was up answered `None`, the frontend cached it per volume id, and the share's `..` stayed missing until the pane
  left it (verified in a dev log, 2026-11-25: the listing ran 13:24:28, the share's mount came up 13:24:30).
- ❗ **No `statfs` here, only memory and the cached table**: the listing asks on its way out, so a wait on the server
  would hold every top-folder listing of a quiet share.

- **One default plus per-share overrides, an override stored only while it differs.** The default is the frontend
  setting `network.showShareParentRow`, handed in on every write (`set_smb_share_parent_row`'s `default_show`), so a
  share set back to match it drops its entry. A default that changes later prunes nothing: each override is a choice
  someone made about that share, which is also what "Turn off for all shares" keeps.
- **Stored in `known_shares::parent_row_overrides` and matched like the direct-connection opt-outs** (`ShareRef` +
  `names_share`, server by `same_machine`, ❌ never by account), for the same reasons: a share macOS mounted has no
  saved row, and `statfs` spells one server several ways. A server that moves to a new address carries them along with
  the opt-outs (`move_host_rows_in` → `share_choices::carry_parent_row`).
- **The rule and the key live in the leaf `share_choices.rs`** (`ShareRef`, `names_share`, `fold_name`,
  `ParentRowOverride` and its three pure functions), which both `known_shares` and `smb_share_parent` import. ❌ Don't
  move them back into `smb_share_parent`: `known_shares` importing it closed a `module-cycles` tangle with
  `smb_direct_switch` (`smb_share_parent` → `smb_direct_switch` → `known_shares` → `smb_share_parent`).
- **Where `..` leads** (`get_smb_share_parent`): a host discovery knows (a resolved discovered one first, then a typed
  one), else one made from the mount's server the way Add server makes one (`create_network_host`), so it works with
  discovery off. Its name in words is the share label's (`smb_share_label::mounted`): a typed name, else the friendly
  name with the port off 445.
- ❗ **A mount maps to its SAVED server before its own spelling** (`known_shares::saved_share_of_mount`: the share row
  whose place has the mount's id, else the row of that share whose last mount sat at the mount's root). macOS reports a
  mount Cmdr made by a server's NAME under the address it resolved the name to (an IPv6 ULA), which no saved server is
  called: `..` made a new server for that address and asked for a sign-in beside the saved server and its account (QA
  2026-11-26). The same lookup gives the OS-mount upgrade the saved server's password
  (`smb_server_address.rs::get_keychain_password`, the saved name as the first key spelling), which otherwise went out
  as a guest. ❌ Never merged by server GUID (a Samba GUID proves nothing). Pinned by
  `the_host_is_the_saved_server_when_the_mount_is_spelled_by_another_address`,
  `the_upgrade_signs_in_as_the_saved_server_whatever_address_the_mount_has`, and `known_shares_test.rs`'s
  `a_mount_spelled_by_its_ipv6_address_finds_the_saved_share_it_filed`.

## `..` out of every server's top folder

`top_folder_parent.rs` answers where `..` leads from a folder whose `..` isn't the folder above it, for every server
kind: a share list → the Servers list on its row (`share_list_volume::servers_row_path`, by identity), a share → its
share list (the section above), and a saved place (SFTP, WebDAV, NFS, an S3 account root) → the Servers list on its row,
or, for an S3 bucket saved as its own place, → its account's bucket list on the bucket while the account root is saved
(else the account's row, where Enter saves the root). The frontend's one seam that reads it:
`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "`..` out of a server's top folder".

- **Read off the Servers list's own rows**, ❌ never a scheme sniffed off a path: a row holds its places
  (`ServerRow::places`, empty for SMB, whose shares answer through their mounts). A new protocol gets its `..` by being
  listed. A volume no row holds (an unsaved place) answers `None`: no `..`.
- **Every listing carries it, and says whether it's the volume's top** (`ListingCompleteEvent::at_volume_top`,
  `top_folder_parent`), so the pane never string-compares its path with `volume_root`, whose spellings drift
  (`s3://k@h:443` beside `s3://k@h:443/` made `..` on the bucket list land on `s3:/`, David's QA 2026-11-26). A failed
  listing carries it too (`ListingErrorEvent::top_folder_parent`): a refused top folder's error screen has no listing to
  carry its way up.
- **`at_volume_top` is the engine's (`ListingEnd::Complete::at_volume_top`), ❌ never `listed_path == volume_root`**: a
  routed read's `volume_root` is its container (a `.zip`, a `.git` portal), which sits inside the pane's volume.
  Treating an archive's root as the share's top sent its `..` to the server's share list instead of the folder holding
  the `.zip` (cmdr-reports#130; `listing_host`'s `an_archive_root_on_a_share_is_not_the_shares_top_folder`).
- **`switch` says which setting shows it** (`ParentRowSwitch`): a share list always, a share by its own switch over
  `network.showShareParentRow`, everything else `network.showServerParentRow`. The frontend reads the settings.
- ❗ Memory, the stores, and the mount table only, like `smb_share_parent`: it runs on a listing's way out.

## A pane on an OS-mounted share tries the direct connection

`smb_pane_upgrade::upgrade_on_pane_open` runs from `list_directory_start_streaming`, the command only a pane's listing
loader calls, so any pane landing on a share (either side, any tab) counts. It's the net under the adopter pass: a share
Finder mounted later, one whose launch-time attempt failed (a sleeping NAS, Wi-Fi not up yet), one handed back to the OS
mount. It upgrades the share being looked at, ❌ never every mount: the adopter pass already covers the shares macOS has
up, and nobody asked for the rest (issue #123).

**Which volumes qualify** (`plan`, pure, cheapest gate first, so a local navigation costs one prefix check):

1. The id is an SMB share's (`VolumeScheme::of` says `Smb`).
2. The registry serves it with something other than an `SmbVolume`. That pair IS "an OS mount Cmdr hasn't upgraded"; a
   share with a session, `Disconnected` included, owns its recovery through `attempt_reconnect`.
3. The kernel's mount table (`volumes::smb_mounts`, non-blocking) still lists an SMB mount at the volume's root, and
   that mount derives this very id.
4. The per-share switch is on: an early read only, so a switched-off share skips the mDNS wait and Keychain lookup. The
   binding read is `register_smb_volume`'s at act time.
5. The share's cooldown has run out.

**A 60 s per-share cooldown (`RETRY_COOLDOWN`)**, claimed when an attempt is planned. Browsing a share lists a directory
per step, and an unreachable server takes the whole connect timeout to say so; without it, every step would re-dial. A
switched-off share doesn't spend it. A share whose attempt succeeded never reaches the cooldown again, since gate 2
stops it. Concurrent paths on the same share (the adopter pass, the mount watcher, "Connect directly") still dedupe
through `lock_volume_upgrade` + `is_already_direct`.

**It dials through `resolve_and_register_smb_volume` with `FallbackNotice::Announce`**: the person is looking at the
share, so a failure raises the kernel-mount notice (once per server per run). Not gated under E2E, unlike the adopter
pass: a pane only lands on a share the test navigated to, and a fixture share Cmdr mounted already has its session.

## Connect directly answers a gone volume

`smb_connect_directly.rs` is the upgrade someone ASKED for: the three `upgrade_to_smb_volume*` commands (which kick mDNS
and delegate). The MCP `upgrade_smb_to_direct` tool and the indexer's `ensure_direct_smb` share its dial behind the
switches (§ "The per-share direct-connection switch"). Nothing in it takes an `AppHandle`, which is what lets the
generic MCP executor call it.

**Every answer is an `UpgradeResult` variant, ❌ never an `Err`.** `find_mounted_share` runs first on all three doors:
no volume under the id, or nothing at its root, is `VolumeGone`; something mounted there that isn't SMB is
`NotSmbMount`; an already-`Smb` backend is `Success`. A share vanishing between the offer and the press (an unmount, an
eject, a network drop) is an ordinary outcome the frontend words and retires the notice on. As a string `Err`, it
reached the frontend as a breakdown with no reason, and the OS-mount notice kept offering a retry on a volume that
didn't exist (ERR-SHUSC). The saved-password door looks before its Keychain read, so a gone share never costs a consent
dialog.

**Gone versus not-SMB is `Path::exists` on the root**, asked only after `get_smb_mount_info` found no SMB mount: macOS
removes a `/Volumes` mount point along with its mount. A mount point left behind as a plain directory reads as
`NotSmbMount`, which the frontend answers the same way.

**The mount read is bounded, and only the mount read.** `find_mounted_share` reads the root (`statfs`, then
`Path::exists`) through `deadline::blocking_with_timeout` under `smb_upgrade::MOUNT_READ_LIMIT` (5 s), the bound the
auto paths' identity read shares (§ "A mount's identity comes off the mount, not the request"). A mount whose server
went quiet blocks that read for 30–120 s, which kept "Connecting directly…" spinning for all of it; now it answers
`MountNotResponding` without dialing. ❌ Never bound the whole flow: the saved-password door goes on to wait for the
person's answer to the Keychain consent dialog. `try_smb_upgrade` takes the caller's `SmbMountInfo`, anchor included, so
an attempt never reads the mount a second time, and `system_has_saved_password` (the `system_has_saved_smb_password`
probe) goes through the same bounded read.

**`CredentialsNeeded` carries a typed `CredentialsNeededReason`, ❌ never a sentence.** `From<Refusal>` decides it: a
guest refused at either step offered nothing (`NoCredential`, as when nothing is saved), an account refused at sign-in
is `CredentialRejected`, and an account the share refused is `AccountNotPermitted`. ❗ It lives in
`smb_connect_failure.rs` beside `Refusal`, ❌ not in `smb_connect_directly.rs`: the kernel-mount notice carries it too,
and importing it from the manual flow closed a `module-cycles` tangle through `smb_upgrade`. The frontend maps each to
its refusal kind (`src/lib/file-explorer/network/DETAILS.md` § "Connect directly"). `username_hint` is the account the
refused attempt went out as, so the sheet's sentence can name it. The MCP `upgrade_smb_to_direct` tool words the same
reason for agents.

## The two SFTP stores, and why neither is a widened SMB one

`sftp_host_keys.rs` holds what this machine TRUSTS (`known-sftp-hosts.json`), `sftp_known_servers.rs` holds what the
user has CONNECTED TO (`known-sftp-servers.json`), and the secret store holds the passwords. Three files because they
answer three different questions and have three different lifetimes: forgetting a server from a list is not revoking its
password, and neither is deciding its identity changed. The commands keep that split (`forget_server`,
`forget_server_secret`, `forget_sftp_host_key`), so the UI can ask exactly what it means.

❗ **A server entry is keyed `(host, port, username)`**, the same triple `cmdr_fs::volume::sftp_volume_id` derives from,
with the same case rules (the host folds, the account doesn't). A drift there files one volume under two entries. A host
key is keyed `(host, port, algorithm)` instead, because a server may hold several key types and present any of them;
that is `crates/cmdr-sftp/DETAILS.md` § "Host-key trust".

❌ **Not a widened `KnownNetworkShare`.** That type carries a `share_name` an SFTP server has no equivalent of, and an
`AuthOptions` that can only say guest-or-credentials, which expresses neither a key file nor an ssh-agent. Bending it
would leave two backends sharing fields that mean different things in each.

**The two per-server switches live in two different places, on purpose.** "Remember the secret" IS the Keychain entry
(`save_sftp_credentials` writes it, `has_sftp_credentials` reads it, `delete_sftp_credentials` clears it), so there is
❌ no second flag anywhere that could disagree with the store: a user who deletes the entry through Keychain Access has
turned the switch off. "Reconnect automatically" is `KnownSftpServer::auto_reconnect`, which is per-server user intent
rather than a fact about a secret, so the saved-server list is its home. ❗ It reads as `true` when a stored entry
doesn't name it: SFTP has always come back on its own, and a missing field must not switch that off under servers saved
before the setting existed.

`sftp_volume_wiring::save_without_connecting` (behind `update_saved_server`, through `saved_servers/saves.rs` and, for
an edit that keeps its address, `server_move.rs`) moves both copies: the saved entry, and on a connected place the live
volume's switch, so it takes effect now rather than on the next connect. The row menus' checkbox takes the narrow twin,
`apply_auto_reconnect` (behind `set_place_auto_reconnect`): the same two copies, one field, through the store's own
in-place writer (`set_auto_reconnect`, shaped like `set_pinned`) so a menu can't write back a stale record. WebDAV
mirrors both. The `*_integration_the_reconnect_switch_moves_the_saved_entry_and_the_live_volume` cell in each wiring's
test file holds both copies moving, both ways, through `set_place_auto_reconnect`. § "Editing a connected place" has
everything else an edit moves live. What the two mean together, what the backend answers when one is on and can't work,
and what a UI shows: `crates/cmdr-sftp/DETAILS.md` § "The two switches".

`sftp_volume_wiring.rs` is the only path a volume gets registered on, and it does three things in one order: dial
through `cmdr_sftp::connect_sftp_volume` (an ABANDONED connect leaves the server nothing, because the SFTP hello's
teardown runs from a guard's `Drop`: `crates/cmdr-sftp/DETAILS.md` § "2. An abandoned `Sftp::new`"), register while
retiring any predecessor with `on_superseded`, and remember the server. `disconnect` downcasts through `Volume::as_any`
rather than guessing at the id's shape, then DROPS the session. ❌ Never `Sftp::close()`, which hangs forever over an
SSH channel.

### SSH config aliases

`ssh_config/` reads the servers a person named in `~/.ssh/config` (#194): `include.rs` does the bounded reading,
`parse.rs` turns text into blocks, and `mod.rs` resolves each alias to `SshHost` (address, port, account, key file,
proxy). Two consumers: the add form (`list_ssh_config_hosts`, `apps/desktop/src/lib/servers/DETAILS.md` § "Names from
the SSH config") and Ask Cmdr (`list_ssh_hosts` and `propose_server`'s `sshHost`,
`crates/cmdr-tools/src/suggestions/DETAILS.md` § By a name in the SSH config). Nothing is cached: each ask reads the
file.

- **❌ Never `ssh -G`.** It evaluates `Match exec`, which runs a program. So the reader is ours, and a `Match` block is
  skipped whole, `Match all` and `Match host` included.
- **As in `ssh`**: the first value of a setting wins, over every block that applies, so `Host *` fills in what an alias
  left out; one matching negated pattern takes the block out; an `Include` sits where it's written, applies only where
  the `Host` around it does, and is relative to `~/.ssh`; `ProxyJump` and `ProxyCommand` compete, and `none` settles it;
  no `User` is the local account. A wildcard pattern is never an alias.
- **Where it differs**: only `~`, `%h`, and `%%` expand. A `HostName` with another token leaves the alias out. A key
  file with one, with `${VAR}`, or relative is passed over for the next `IdentityFile`. `/etc/ssh/ssh_config` isn't
  read.
- **Bounded, because it's someone's file and an AI hears its names**: 1 MiB and 100 files in all, 16 includes deep,
  regular files only (a named pipe would block), 1,000 aliases, a 3 s wait. An alias is one plain, visible word of at
  most 64 characters. A missing, unreadable, or outsized file is no aliases.
- **❌ Nothing here logs a name or a value**: the agent can read Cmdr's log.
- A unit test and an automated run read nothing (`ssh_hosts_blocking`): the add form would differ by whose machine ran
  it.

### The attempt table, and why the id is the caller's

`connect_and_register` takes an `attempt_id`, files a `CancellationToken` under it in the module's `ATTEMPTS` map, and
`cancel_connect(attempt_id)` is what a dialog's cancel button reaches. What the token then does inside the dial is the
backend's, and `crates/cmdr-sftp/DETAILS.md` § "2b. Calling a connect off" owns it.

❗ **The id comes from the caller, and there is no version where the backend hands one back.** The connect command
(`connect_server` / `connect_saved_place`) doesn't answer until the connect is over (up to 30 s), so an id it returned
would arrive at exactly the moment a cancel stopped being useful. A second command to allocate one first would be a
round trip plus a state to leak whenever the connect never followed.

Two details keep the table honest:

- **An RAII `AttemptGuard` removes the entry**, however the connect ends. A connect leaves through eight arms, and the
  one that forgot would be a token nobody ever collects.
- **A serial beside each token**, so a repeated id can't strand one: the guard only takes its OWN entry out, and a
  second connect under the same id stays cancelable.

### The WebDAV twin

WebDAV has the same two stores: `webdav_certificates.rs` holds what this machine TRUSTS beyond the system roots
(`known-webdav-certificates.json`, one pinned SHA-256 per `(host, port)`, a self-signed NAS's certificate a person
approved; it answers the `TrustedCertificates` seam), and `webdav_known_servers.rs` holds what the user has connected to
(`webdav_known_servers.json`, keyed by the `(host, port, username)` triple `cmdr_fs::volume::webdav_volume_id` derives
from). The secret store holds the passwords. ❗ A pin is written as the prompt showed it, with no second handshake: only
that exact fingerprint is ever trusted (`crates/cmdr-webdav/DETAILS.md` § "Trusting a self-signed certificate").
`webdav_volume_wiring.rs` is the same three steps in the same order (dial, register while retiring the incumbent via
`on_superseded`, remember) with the same caller-owned attempt table. The connection states, the one unattended re-probe,
and every connect outcome: `crates/cmdr-webdav/DETAILS.md` § "Connecting from the frontend".

### The S3 twin, a place per entry

`s3_known_places.rs` holds one entry per PLACE (`s3_known_places.json`), ❗ not per account: an S3 account (endpoint
plus access key id) has many places, each bucket plus the account root that lists them, and each is its own volume with
its own id (`cmdr_fs::volume::s3_volume_id`), pin, and "reconnect automatically" switch. An entry is found by that
derived id, never by comparing fields. The provider preset rides as `S3ProviderChoice` (the wire and store twin of
`cmdr_s3::S3Provider`), so the endpoint is never stored for a preset. The secret is the ACCOUNT's (service
`s3+<scheme>://<host>:<port>`, scope the key id), so every bucket under one key reads one Keychain entry, and forgetting
one place's secret forgets it for its siblings. `s3_volume_wiring.rs` is WebDAV's three steps (dial, register retiring
the incumbent, remember). A place's edit changes only its switch, since provider, key id, and bucket ARE the place; the
switch reaches a live volume at once. `saved_listing/s3_accounts.rs` groups the places back under one Servers row per
account, and `server_volumes::server_volume_for_path` picks the MOST specific saved root, because the account root and a
bucket place spell one object the same way.

❗ **The name is the ACCOUNT's, ❌ never a place's**, the SMB host-and-shares shape: the account row shows the name a
person typed (else `key id@host`), a bucket place reads as its bucket exactly as the provider spells it, and the account
root reads as its account (`place_label`), which the account's Servers row opens. The store keeps one `KnownS3Account`
record per NAMED account beside the places (an unnamed one has none), and it goes with the account's last place on
Forget. Two writers, on purpose:

- `adopt_typed_name`, from an add or a connect (`connect_and_register`, `save_without_connecting`): a typed name renames
  the account (the newest typed wins, so two adds under one key with different names end on the second), and a blank one
  leaves it alone, so a second bucket added without retyping the name doesn't unname the account, and a redial of a
  saved place (which passes `""`) never touches it.
- `rename_account`, behind `update_saved_s3_account` (Edit on the account row): a blank name UNNAMES it. ❌ Never
  through `update_saved_server`: a target with no bucket would save the account ROOT as a new place. The same command
  moves an "Other S3-compatible" account to a new endpoint (`relocate_account`: every place under the key, and its name
  record, in one write), § "Moving a saved server to a new address".

A store written before the name moved carries a `displayName` per place; `migrate` (run at load, written back once)
gives each account the name of its most recently connected named place.

Enter on an S3 account's Servers row opens its root (`save_s3_account_root` → `save_account_root`): a root nobody saved
is saved first, copied off a sibling place (unpinned, never connected), since Enter is the person asking for it; then
the pane lands on the root's volume id, which IS the account's id. A saved root answers `AlreadySaved` and writes
nothing; an account with nothing left to copy from answers `NothingToCopy` and the pane stays.

❗ **`cancel_connect` on an id nobody is running answers `false`** rather than raising: a click landing just after a
connect finished is ordinary. And a `Cancelled` outcome never reaches `register` or `remember`, so a cancelled connect
leaves no volume, no saved server, and no secret.

### The NFS twin, a place per export, and no secret

`nfs_known_places.rs` is the S3 store's shape (`nfs_known_places.json`): one entry per EXPORT, each its own volume with
its own id (`cmdr_fs::volume::nfs_volume_id`, from host, the canonical port, and the export), pin, start folder, and
switch, found by that id. The name is the SERVER's (one `KnownNfsServer` record per named host plus port, written by
`adopt_typed_name`, the S3 account rule), and an export reads as its own path. `saved_listing/nfs_servers.rs` groups the
exports back under one Servers row per server, whose id is its root export's place id.

- **Decision (revisit in review): the uid and groups live in the entry, in plain JSON, ❌ not the Keychain.** `AUTH_SYS`
  sends them with every call and proves nothing, so they're a preference like SMB's username, and a Keychain prompt in
  front of a non-secret is friction. They're a SETTING of the place, ❌ not its identity, so fixing a typo later keeps
  the id, the tabs, and the favorites.
- **The id comes from what the dial RESOLVED.** `nfs_volume_wiring.rs` is WebDAV's three steps (dial, register retiring
  the incumbent, remember), but `cmdr_nfs::connect_nfs_volume` splits a typed `/share/Public/photos` into the real
  export and a start folder first, so the wiring registers under the returned volume's id and remembers its params.
- **An edit to a connected place**: the name, the start folder, and the switch ride the live connection
  (`live_server_edit.rs`, below). A changed uid or group is a NEW connection, since every call's credential carries
  them: it dials its own, confirms the start folder through it, and replaces the live volume through
  `install_retiring_incumbent`, so transfers on the old connection finish there. A refusal at any step moves nothing.
- **No address move.** The host, port, and export ARE the place, so `saved_servers/saves.rs` answers an edit naming
  another one `AccountChanged`; `server_move.rs` only calls off and drops NFS dials to the old ids.
- **No sign-in, anywhere.** The volume's `sign_in_prompt` is `Nothing`, and `commands/volume_sign_in.rs` answers
  `Nothing` for a saved export that isn't connected (its fallback would be `Password`). Refusals are typed
  (`NfsConnection`: `ExportNotFound`, `ExportRefused`, `ReservedPortRequired`, `NoNfsV3`, `TimedOut`, `Unreachable`),
  and the frontend words each one (`apps/desktop/src/lib/servers/DETAILS.md` § "NFS in add mode").
- **`manual_servers_address.rs` stays SMB-only**: an `nfs://` from Go to path or ⌘K opens the add sheet on NFS, which
  dials through `connect_server`.

### Moving a pin takes its own writer

`remember` runs on EVERY successful connect and deliberately preserves the STORED `pinned` on a replace, so a pin taken
from the caller would put an unpinned row back in the switcher the next time the session came back: an unpin that undoes
itself. That makes `remember` the one function that cannot change a pin, so both stores carry a `set_pinned`.

❗ It mutates the entry IN PLACE under the lock, ❌ never rebuilds the vec: the store is process-global, and a rebuild
drops whatever another thread appended between the read and the write. `commands/servers.rs::set_place_pinned` is its
only caller, and it emits `volumes-changed` afterwards, because the switcher's Network group is exactly the pinned and
the connected places and an unpin the list never hears about leaves a row nothing will remove.

### The start folder, and what a connect carries beside its params

A saved SFTP or WebDAV place has a remote root, which is a CEILING (`RemoteRoot::to_remote_path` refuses anything above
it), and an optional start folder: where a pane lands when the place itself is opened. `server_fields.rs` holds the rule
both stores share:

- **At or under the root, by whole path components.** Both sides go through
  `cmdr_fs::volume::remote_paths::normalize_remote_path`, the spelling `RemoteRoot` gives a root, so `/srv/data-1` and
  `/srv/data/../etc` are both outside `/srv/data`. A relative start folder is read from `/`, the way a relative root is.
- **One landing, one spelling.** A start folder stores normalized. An empty one stores as `None`, and so does the root
  itself, except on SFTP (`sftp_start_folder_under_root`): `None` there means home, so a typed root has to stay.
- **Where a person typed it, a refusal; where a connect carries it, a drop.** `start_folder_under_root` answers a typed
  `StartFolderOutsideRoot` for `save_without_connecting` and `connect_server`, and nothing is written.
  `start_folder_for_root` is the connect path's rule: a SAVED start folder carried across a root that changed under it
  lands the place at its root, because nobody is there to read a refusal.

❗ **Where a place opens is decided in ONE place**, `server_places.rs` (`ServerPlace::landing_path`, over
`server_fields::landing_folder`): the start folder, else, for a connected SFTP server, the account's home folder, else
the root. It sits there because that module already joins the store with the live registry, and every door reads its
answer: the volume row's `landing_path`, `place_landing` (the same, without waiting for `volumes-changed`), and
`connect_volume`'s `opensAt`. A folder the root doesn't hold, home included, is no landing.

**The home folder is SFTP's alone, asked of the server on connect and ❌ never saved** (`crates/cmdr-sftp/DETAILS.md` §
"The home folder"). So a saved row nobody connected has no landing yet, and the pane that dials it asks once it's live
(`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "A pane on a saved place").

❗ **A connect rebuilds the saved entry whole**, from `params` plus the `display_name` and `start_folder` passed beside
them (neither is a connection param). So a caller with no field of its own passes the SAVED values:
`connect_saved_place` reads them straight off the entry it already looked up (`saved_by_id`). Passing `None` would wipe
what an edit stored, the same trap `remember`'s pin rule closes for `pinned`.

### An unnamed server's label, and names that only repeat the address

An SFTP or WebDAV entry's `display_name` holds only a name a person typed; empty means unnamed. What the UI calls the
server is `server_fields::server_label`, reached through the stores' `label()`: the name when there is one, else
`username@host` (no port, scheme, or path, and the host alone for an account with no username). Every read goes through
it: `server_places::server_places` (the volume list and the switcher), `commands/servers.rs`'s listing (the Servers
list, which publishes `name_source: fallback` for an unnamed account so the frontend never derives a label), and both
wirings' `connect_and_register` (the name a live volume is built with).

❗ **A label that looks exactly like the address sends a person to edit the wrong field.** Unnamed servers were saved
with the whole typed address as their name (`sftp://test_user_3@192.168.50.10:22/share/ZFS1_DATA/testshare`), which left
the edit sheet's name as its only URL-shaped field, and a root got widened through the name. So each store's load runs
`clear_address_shaped_names`, which unnames an entry whose name `server_fields::spells_own_address` reads as that
entry's OWN address, and writes the file back only when one changed. Conservative, because a match erases a name:

- A spelling with a scheme (`sftp`/`ssh`, or `https`/`http`/`davs`/`dav`/`webdav`) may carry any path and may leave the
  account out, but its host and effective port must be the entry's; a missing port means the scheme's own.
- A scheme-less spelling has to name the account (`username@host[:port]`), since a bare host could be a chosen name.
  With no port it matches any port: the derived label drops the port too, so clearing it can't change what anyone sees.
- Another account, port, or host, a query or fragment, or anything that doesn't parse stays a label.
- The host folds ASCII case and sheds IPv6 brackets; the account compares exactly.

`KnownWebdavServer::endpoint` is the one reader of a stored URL's `(host, port)`, shared by the label, the cleanup,
`server_places`, and `webdav_volume_wiring::save_without_connecting`.

### Editing a connected place

Saving an edit to an SFTP or WebDAV place that is connected right now applies it to the live volume with no redial. Each
`*_volume_wiring::save_without_connecting` finds the registered volume (typed, by downcast) and knows its own protocol's
two moves; the protocol-free rest is `live_server_edit.rs`, so the order and the refusals are written once.

What moves, and when:

- **The label and the root**: a new instance over the SAME connection (`sharing_connection`), swapped in with
  `VolumeManager::replace_root_in_place`, then `volumes-changed`.
- **The start folder**: nothing in the registry; the panes learn the new landing from `volume-root-changed`.
- **"Reconnect automatically"**: the live switch, at once.
- **What the next redial dials with**: SFTP's root, key file, and agent switch (`set_redial_params`), and WebDAV's root
  (`set_redial_root`), which its reconnect re-probes. No redial now.
- **Not connected**: the store alone, with no existence check. A connect lands through `resolveValidPath`, which walks
  up to the root.

❗ **Check, then the live switches and redial params, then the store, then the install.** A refusal leaves all of them
untouched, the store included. The install runs after the store holds the edit.

**What the live session is asked** (`live_server_edit::check`). When the label or the root moved, the successor is built
FIRST and statted through, because the live instance refuses any path above its own root:

- **The root, only when it moved.** Missing, a file, or `PermissionDenied` → `SavedServerOutcome::RootNotFound`.
- **The start folder, only when the root or the landing moved.** The same → `StartFolderNotFound`.
- ❗ **Nothing, when neither moved**, even with a start folder set. The "reconnect automatically" switch is saved
  through this same path, and it's most needed exactly when the session is down.
- **Anything else a stat answers** (`DeviceDisconnected`, a timeout, a transport error) → `Unreachable`: nothing could
  be confirmed, so nothing is saved.
- ❗ **One budget for both stats** (`CHECK_BUDGET`, 5 s, the IPC writes tier). Each stat runs on its own task and the
  JOIN HANDLE is what times out, so a slow server finishes in the background rather than being dropped mid-request
  (`commands/CLAUDE.md` § timeouts).

❗ **Never install through `connect_wiring::install_retiring_incumbent`.** Its `on_superseded` retires the `Retirement`
the successor shares, standing the live place's reconnect loop and connection events down, and its identity guard
refuses a changed root anyway (`crates/cmdr-volumes/src/registry/DETAILS.md` § "Replacing a root in place"). A place
that disconnected between the check and the install (`RootReplacement::NotRegistered`) announces nothing: the store
holds the edit, and the next connect dials it. ❗ Neither does one that disconnected AND reconnected meanwhile
(`Superseded`): the install replaces only the instance the check asked (`AcceptedEdit::checked`), because the successor
rides that instance's connection, and a fresh one keeps serving the place.

**`volume-root-changed`** (`volume_broadcast::VolumeRootChanged`: `volumeId`, `oldRoot`, `newRoot`, `oldLanding`,
`newLanding`, and `kind: edited`; a renamed drive sends the same event as `moved`) goes out after the install, only when
the root or the landing moved. Every path is an APP path minted from the place's own prefix
(`cmdr_fs::volume::ids::sftp_app_root` or `webdav_app_root`), and a landing is the start folder, else SFTP's home folder
(`ConnectedPlace::home`), else the root. The old landing is the saved start folder only while the LIVE root holds it, so
a store that drifted from the session reports the old root. It isn't debounced, unlike `volumes-changed`, so it reaches
the panes first.

### Moving a saved server to a new address

An edit whose address differs from the saved entry's (SFTP: host or port; WebDAV: any part of the base URL; an S3
account on "Other S3-compatible": its endpoint, which every place under the key shares) MOVES the server rather than
saving a second one beside it: `src-tauri/src/server_move.rs`, reached from `update_saved_server` with the id the sheet
opened on, and from `update_saved_s3_account` with the account's id. A preset's region or account ID names other
storage, so changing one answers `AccountChanged`. Each store has a `relocate` (one lock, one write, the entry replaced
IN PLACE, its pin and `last_connected_at` kept), and refuses with the holder when another entry already has the address
(or, for WebDAV, the id the new URL mints). The order is the crash story: the secret is COPIED to the new key first, the
store moves, then the favorites, Go to path's recents, the live session (dropped through the wiring's `disconnect`, ❌
never `disconnect_place_inner`, whose `VolumeUnmounted` would send a pane home), the `server-place-moved` event, and the
old secret is deleted LAST. A move refuses (`OperationRunning`) while any write operation, queued, running, or paused,
names one of the places. Trusted host keys stay where they are, so the new address asks through the normal host-key step
on its first dial.

**A dial to the old address can't land after the move.** One that set out before Save and succeeded after it would
`remember` the old entry again, a second saved server beside the moved one. Decision: the guarantee is a landing check
under a lock, ❌ not cancellation. Each SFTP/WebDAV/S3 dial files its place ids (`register_dialing`, S3 adds the account
id) with a `DialTicket`, the move generation when it set out. ❗ A saved place's ticket is taken BEFORE
`connect_saved_place` reads its address from the store: taken at filing, a move landing between the read and the filing
would look older than the dial. The move holds `connect_wiring::start_move` (a write lock) from the secret copy to the
session drop and marks each place it left behind; a dial that succeeded takes the read side (`AttemptGuard::land`)
across went-through, install, and remember, and lets go of its volume as `Cancelled` when a place moved after it set
out. So a dial lands wholly before a move (which takes it along) or wholly after (and is refused). Why not cancellation
alone: a dial past its last token check lands anyway, and a store-lock check at remember time can't see the session it
already installed. The move also calls off in-flight dials to the old ids (`cancel_dials_to`), which only saves them the
trip.

A host-key prompt open for the old place is the same race stretched out: its approval runs `connect_saved_place` for the
old id. Resolving the target from the store by place id at that moment is the guarantee (a moved place answers
`NoSuchServer`, and one read just before the move is refused at landing by its ticket); the frontend also closes that
sheet on `server-place-moved` (`dismissSignInForPlaces`), so the approval never asks the old machine at all. The pane
ignores a dial's late answer once it stands on another place or dialed again (`place-connect.svelte.ts`), and a move
that keeps the id (a WebDAV base path) bumps the place's move count (`place-moves.svelte.ts`), which redials it at the
new URL on its own. The protocol and the account never move (`AccountChanged`). The inventory behind each step and why:
`docs/notes/server-address-move.md`.

**An SMB host's move is a PENDING one** (`src-tauri/src/server_move_smb.rs`, from `update_saved_smb_host` when the typed
address names another `(host, port)`): a share's id comes off its mount's `statfs`, so Save can't know the new ids. Save
moves the manual entry (`manual_servers::relocate_manual_server`), the rows (`known_shares::move_host_rows`), and the
passwords, and each saved share KEEPS its old id, filed in `known_shares::pending_moves` (on disk). The first mount at
the new address completes it: `remember_share` answers a `CompletedMove`, and `remember_mount` hands it to
`smb_move_landing::complete`, which re-keys favorites by id and emits `server-place-moved` with the new id's live state.
❗ Refused while a saved share is still mounted from the old address (`ShareMounted`): ❌ Cmdr never unmounts an OS
mount for a move. `connect_saved_share` lands through the same `AttemptGuard::land`, and the share-list mount
(`mount_network_share` → `remember_mount_since`) through `land_since` on the moved SERVER's key
(`MovablePlace::SmbServer`, no volume id), so a mount at the old address that finishes after Save isn't remembered. Why
each piece: `docs/notes/server-address-move.md` § "SMB: a pending move".

### A secret used for one dial and never stored

`connect_server` and `connect_saved_place` take ❌ no raw password argument, on purpose: a secret that never appears in
a connect param can't leak through an IPC argument, a log line, or a crash report, so both dials read the secret store
instead (a structured `SecretOffer`, below, is the one exception, and only for a sign-in sheet's own attempt). That
leaves "connect once without remembering" with nowhere to put the secret, and save → dial → delete is not an answer: a
Keychain entry that exists for a second is not what the user asked for, and a crash between the two steps leaves it
there forever.

`one_shot_credentials.rs` is the seam that closes it. Both wirings take `Option<SecretOffer>` (`{ secret, remember }`,
what a sign-in sheet just collected) and hand it to `host_for_dial`, which answers with the host that dial should run
against:

- **No offer**: the app's ordinary host. Every connect that isn't answering a sign-in.
- **An offer**: `VolumeHost::with_credentials(OneShotCredentials)`, which answers this one `(service, scope)` from
  memory, forwards every other key to the real store, and ❗ never writes while the offer is live (`save_credentials`
  answers `CredentialsNotStored`, the documented "the store said no" every backend already logs and carries on from).
  Once the offer is forgotten it forwards writes too, so a volume opened without remembering can still save later.
- **`remember: true`** additionally files the secret with `keychain::save_credentials`, on a blocking task with the same
  15 s deadline the secret commands use, ❗ only once the dial WENT THROUGH (`DialOffer::went_through`). Writing it
  before the dial left a password in the store for an Add the person cancelled at the host-key step, or one the server
  refused.

❗ **The wrapper wins over a stored entry for the same key.** A person typing a password is correcting the one that is
saved, and letting the stale one answer first is how a dial gets refused with the password the user just replaced.

❗ **The offer ends with the attempt, and that takes a guard.** `connect_*_volume` hands the dial's host to the volume
it builds, so the wrapper outlives the attempt whatever we do; `OneShotGuard`'s `Drop` empties it, so the reconnect that
comes later reads the real (empty) store and asks a person. That IS what the switch means (`crates/cmdr-sftp/DETAILS.md`
§ "The two switches"). The wiring holds it as `let (host, _offer) = …`, so it goes when the connect function returns,
however it returns.

❗ **A store that declines the `remember: true` write is logged and carried on from.** The place is connected; all
that's lost is "silent next time".

## The one edge that must not come back

This crate and the SMB backend (`crates/cmdr-smb/src/volume/`) sat in a single nine-module dependency cycle for a long
time, and the edge that closed it was invisible to grep: no line in here named `backends::smb`. It was an
`impl From<ConnectionState> for network::VolumeConnection` living in `crates/cmdr-smb/src/volume/state.rs`.
`cargo-modules` attributes an impl to the module that defines the type it PRODUCES, so the edge printed as
`network → backends::smb::state` and looked like this code reaching into the backend.

The cut: the backend converts into `cmdr_fs::volume::host::events::VolumeConnection`, the backend-facing enum every
connecting backend reports in, and `events::volume_mapping` widens that into the wire enum for the frontend. That
adapter already existed for backends on a `VolumeHost`; SMB now shares it instead of hand-rolling a second emit. With
the edge gone, `network` is in no cycle but its own parent ↔ `mdns_discovery` pair, and the backend's component is six
modules of parent ↔ child.

**So: a type in here must never be constructible from a backend type.** The direction that stays legal is the backend
naming `cmdr_fs` and `cmdr_smb` types, plus this crate calling into the backend explicitly the way `smb_upgrade.rs`
does. The trap and its four siblings are catalogued in `scripts/check/checks/DETAILS.md` § "Rust module cycles";
re-measure there before trusting any number.

## Gotchas

### Rules with no section of their own

- **A port-less Keychain entry belongs to port 445's server too.** `keychain::forget_server_credentials` removes every
  name on the server's own port, plus a port-less entry only when a lookup noted it found that server's password there
  (`note_found_under_portless`). Deleting one blind forgets another server's password.
- **`remember: false` writes nothing**: the secret rides `one_shot_credentials.rs` for that dial (§ "A secret used for
  one dial and never stored").
- **Credentials stay out of argv**: `smbclient` reads a 0o600 `-A` file, `gio mount` reads stdin, and
  `build_smbutil_url` only ever carries a passwordless account.
- **A saved list that can't be read is set aside, never saved over** (`server_list_file::{read, save}`): one bad row is
  skipped by `lenient_entries`, where `unwrap_or_default` would replace the person's list with an empty one.
- **Only a person's yes calls `smb_link_consents::allow`**: no agent tool may reach it.

### Diagnostic privacy

Discovery, manual-server, keychain, share-listing, and mount diagnostics put user-controlled identities in debug-escaped
typed fields (`server={server:?}`, never literal quotes around Display output) that `redact/` recognizes. OS, mDNS,
backend, and CLI output (`smbutil`, `smbclient`, `gio`, `diskutil`) is logged whole in `detail=` / `stderr=` / `stdout=`
fields next to its typed code (`code=`, `nt_status=`, `error_kind=`); reports redact and cap those fields. The
mechanism: `apps/desktop/src-tauri/src/redact/DETAILS.md` § "External-text fields". Classification and user-facing typed
errors still consume the original output.

A share listing that signed in and was refused logs one WARN line (`smb_sign_in_diagnostics.rs`, target `smb_sign_in`)
from the command layer: host, port, `refusal=auth_failed|auth_required`, `source=Typed|Saved` (the sheet versus a
Keychain entry or its session copy; the frontend passes `credentialSource` to `list_shares_with_credentials`), and the
credential's shape (`user_empty`, `user_domain=none|backslash|at`, `password_empty`). Never a value or a length.

- **Don't hold mutex during DNS resolution**: `get_host_for_resolution` / `update_host_resolution` extract host info and
  release the mutex before blocking DNS, then re-acquire to update. Holding the mutex across network calls risks
  deadlock.
- **Auth mode is a guess**: `GuestAllowed` means "guest worked, creds might also work." `CredsRequired` means "guest
  failed, must have creds." Can't detect guest-only vs guest-or-creds without trying both.
- **NetFS error 17 (EEXIST) is success** (macOS): the share is already mounted, so `already_mounted: true`, once
  `statfs` finds that mount (§ "A reported mount counts once it's there").
- **mDNS service type must include `.local.`**: `mdns-sd` requires full form `"_smb._tcp.local."` (trailing dot).
  Without it, browse() fails silently.
- **`mdns-sd` 0.21.5 is the floor**: older releases retry a failed IPv4 multicast join every 5 s, forever, on Macs whose
  VM or container runtime (OrbStack, Docker, UTM) brings `bridge1NN` interfaces up and down. The join comes back
  `AddrInUse`, the interface never got recorded, and every IP check retried it: 9,322 retries and 29 MB of logs from one
  `bridge102` in a 39-hour run. 0.21.5 treats `AddrInUse` as already joined and keeps a shared membership when one
  interface goes away (keepsimple1/mdns-sd#513). Windows reports a repeated join as `WSAEINVAL`, which 0.21.5 still
  retries (verified on 0.21.5, OrbStack network churn A/B and upstream CI, 2026-10-01).
- **Account name is keyed by server identity, not the raw string**: `make_account_name` runs the server through
  `server_identity::credential_key` (lowercase + strip the mDNS service suffix / `.local` down to the bare instance
  name), so `Testnas`, `testnas.local`, and `Testnas._smb._tcp.local` all key the same entry. Without this the frontend
  saved under the mDNS instance name while the OS-mount upgrade path looked up by the `statfs` service name, so a
  just-saved password was never found on the next connect (the picker kept showing the `os_mount` dot and re-prompted).
  IP literals have no bare form and pass through unchanged.
- **A port off 445 is part of the key** (`smb://localhost:11482`): `credential_key` keeps it in whichever form it
  arrives (the sheet's discovery name `testnas.local:11482`, or `server_identity::smb_server(host, port)` from the
  upgrade), and drops 445, so a standard NAS keys exactly as before. `smb_server_address::get_keychain_password` takes
  the mount's port and tries the port-keyed names first, then (off 445) the port-less ones a password saved earlier sits
  under. Without the port on the upgrade side, a password the sheet saved for `localhost:11482` was never found and the
  direct session went out as a guest while the macOS mount was signed in. ❗ The system-keychain (Finder) read in
  `smb_connect_directly` is still matched by server name only.
- **A trailing dot goes from the host half, before the port** (#915): the Add server sheet keeps a typed
  `testnas.local.:11481` as the discovery name, and `credential_key` used to trim the dot only off the whole string, so
  the sheet's sign-in filed `smb://testnas.local.:11481` while the upgrade and "Connect directly" filed
  `smb://nas:11481`. Now both key `nas:11481`. A forget also deletes the old spelling (`keychain::legacy_account_name`),
  so a password saved before the fix can't outlive its server.
- **Every SMB secret Forget reads one scope** (`saved_listing::smb_hosts::smb_secret_scope`, #915): a host's listing id
  or a share's place id, resolved to every name the host's password can sit under (`SmbHostGroup::credential_names`: the
  dialed address, the discovery name, each row's server name and mount address, a discovered twin) plus the shares whose
  own entries go. `forget_server_secret`, `has_server_secret`, and `forget_saved_smb_host_password` all use it. Keyed by
  the share row's server name alone, the share's Forget missed the entries a mount or "Connect directly" filed under the
  dialed IP or the resolved hostname, and an SMB host's listing id answered a silent `false`.
- **Linux `gio mount` requires GVFS**: The `gvfs-smb` package must be installed. Standard on Ubuntu/Fedora GNOME
  desktops. KDE desktops may need it explicitly.
- **macOS smbutil and NetFSMountURLSync fail with loopback IP + non-standard port**: `//127.0.0.1:10480` gives "Broken
  pipe", but `//localhost:10480` works. `build_smbutil_url` and `share-mount.svelte.ts` both fall back to hostname when
  IP is `127.0.0.1` or `::1`. This matters for E2E testing against Docker containers on localhost.
- **Mount URL must include port when non-standard**: `mount_share_sync` builds `smb://server:port/share` for non-445
  ports. The port is passed as a separate parameter through `mount_share` → `mount_share_sync`, not embedded in the
  server string (embedding it would cause `cmdr_smb::smb_addr` to double the port: `localhost:10480:10480`).
  `SmbMountInfo.port` extracts the port from `statfs` mount source for upgrade paths.
- **Manual hosts always set `hostname`**: The share listing pipeline guards on `host.hostname` being truthy.
  `create_network_host` always sets `hostname` (to the address, even for IPs) so manual hosts flow through the pipeline
  correctly.
- **SMB upgrade waits briefly for mDNS to warm**: the browse runs only while something needs it (§ "Discovery runs only
  while something needs it"), so every upgrade meets a cold cache: `statfs` gives an IP (or an mDNS service name) and
  nothing fresh pairs it with a name yet. Stored Keychain credentials are keyed by mDNS hostname
  (`smb://testnas/share`), not by IP, so a sync IP→hostname lookup misses and we'd prompt the user for credentials they
  already saved; a service name has nothing to dial at all. So every upgrade calls
  `smb_server_address::discover_server`, which holds the browse and polls the fresh host list every 100 ms up to 1500 ms
  for a private-range IPv4 or a service name. Other addresses (Tailscale, public DNS) skip the wait, since mDNS won't
  help there. The wait fails open: if mDNS never warms, the IP-only credential lookup still runs. The returned
  `DiscoveredServer` carries the lease, so keep it alive until the dial is done. **Every upgrade path is covered.** The
  three fire-and-forget paths, startup (`cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts`), mount-time
  (`cmdr_drives::platform::lifecycle::try_upgrade_smb_mount`, and
  `crates/cmdr-drives/src/platform/linux/gvfs_watcher.rs` for a GVFS share), and pane-open
  (`smb_pane_upgrade::upgrade_on_pane_open`), all go through the shared `smb_upgrade::resolve_and_register_smb_volume`,
  so the resolver choice can't drift between them (a startup copy that used the one-shot `resolve_ip_to_hostname` looked
  creds up by LAN IP, missed hostname-keyed creds, and fell back to guest → `STATUS_LOGON_FAILURE`). The manual "Connect
  directly" path (`smb_connect_directly`) stays separate because it surfaces `CredentialsNeeded` to prompt the user, but
  uses the same `discover_server` + `get_keychain_password` pair.
- **The OS-mount upgrade reads the Keychain only for a person** (#1515, `smb_server_address::CredentialLookup`, picked
  by each trigger, ❌ never inferred): the launch and Servers-visit adopter pass and the FSEvents mount watcher pass
  `SessionOnly` (memory only: a share-level or server-level entry this session read, or a sheet's session credential,
  under every key spelling); the pane-open upgrade and "Connect directly" pass `PersonStarted` (the store too, through
  `keychain::read_share_credentials_once` / `read_server_credentials_once`, so each key, share-level and port-less ones
  included, is read at most once per session, hit or miss, and the server read waits for a share-level miss). So a share
  whose password nobody read yet stays on the macOS mount after launch, which works, until a pane opens it; a guest
  share still upgrades at launch. A `SessionOnly` pass that found nothing stays quiet if its dial fails
  (`os_mount_notice::notice_for_lookup`): the open that does the read speaks. Pinned by
  `a_background_upgrade_never_reads_the_keychain`, `the_first_person_started_open_reads_once_then_the_upgrade_uses_it`,
  `a_person_started_miss_is_not_read_again`, and `a_background_upgrade_without_a_credential_raises_no_notice`.
- **An auto upgrade never signs a guest in behind an account's mount** (`smb_server_address::auto_sign_in`). With no
  saved password, a mount that names an account (`SmbMountInfo::username`, `//test_user_1@server/share`) stays on the
  kernel mount; only a guest's or an unnamed mount upgrades as a guest. Why: a server that admits guests read-only took
  the guest session, which listed everything and then refused every copy and rename with `STATUS_ACCESS_DENIED` at
  CREATE, while the account's own mount beside it wrote fine (a Samba NAS share, the session logged `Unauthenticated`,
  2026-12-15). The CREATEs asked for nothing smbfs wouldn't. "Connect directly" asks for the password, as it always did,
  and smb2 refuses a guest answer to a named account for the same reason (`is_guest_on_purpose`, whose line
  `auto_sign_in` copies: only `guest` in any ASCII case).
- **A wedged `NetAuthSysAgent` hangs every NetFS mount, and only restarting the daemon clears it**: `mount_share_sync`
  sits in `NetFSMountURLSync` → `NAAA_MountURL`, blocked on the MIG reply, while the daemon itself sits in `smb_mount` →
  `setNetworkAccountSID` → `LsarGetUserName` → `rpc__cn_assoc_receive_frag`, waiting on an LSARPC response fragment that
  never arrives. The `smb_integration_mount_*` fixture tests then time out against healthy containers, so the Docker
  stack looks guilty and isn't: restarting the containers changes nothing, and `mount_smbfs` keeps mounting the same
  share in well under a second, because only NetFS's CIFS plugin does the account-SID step. Confirm by sampling both
  sides (`sample $(pgrep -f 'deps/cmdr_lib-')` and `sample $(pgrep NetAuthSysAgent)`) rather than trusting the test
  name; clear it with `killall NetAuthSysAgent`, which launchd relaunches on demand. (Verified on macOS 26.6.2 / 25G83,
  2026-09-05: 39 consecutive timeouts across two commits and two worktrees, then a 1.5 s pass immediately after the
  restart, with no code change.) What the app does about it for a user: § "A mount Cmdr gave up on, and a wedged sign-in
  helper".
- **`statfs` can return mDNS service names instead of IPs**: When macOS auto-reconnects an SMB mount on login,
  `statfs.f_mntfromname` may contain `//user@Testnas._smb._tcp.local/share` instead of `//user@192.168.50.10/share`.
  These service names are not DNS-resolvable. `resolve_server_address()` in `smb_server_address.rs` detects these (by
  checking for `._tcp`/`._udp`) and resolves them to IPs via `fresh_discovered_hosts()`. All upgrade paths (startup,
  mount-time, manual) go through this resolution. Similarly, `friendly_server_name()` extracts the display name (e.g.,
  `Testnas`) for UI display.
