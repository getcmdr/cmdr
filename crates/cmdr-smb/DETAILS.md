# `cmdr-smb` details

## Where the boundary runs, and why

Two boundaries run through this crate, and they answer different questions.

**The backend / app boundary** is the `Volume` trait plus the `VolumeHost` seams: `SmbVolume` implements one and asks
everything else through the other, so nothing here names the app. What stayed up there is what genuinely needs the app:
finding a share and mounting it (`crates/cmdr-network`), minting an `SmbVolume` and registering it
(`crates/cmdr-network/src/smb_upgrade.rs`), and driving every copy, move, and delete with the real event sink and pause
gate (`crates/cmdr-operations/src/`). App call sites import this crate by name, the way they do `cmdr-sftp` and
`cmdr-webdav`.

**The protocol / app boundary** is older and sits beside `crates/cmdr-network`, whose code grew as one pile: mDNS
discovery, share listing, mounting, the keychain, the auto-upgrade passes, and the Tauri events, plus a handful of pure
functions over `smb2`'s own types that ended up there for no reason beyond proximity. `src/{types,errors,connection}.rs`
is those pure functions, plus the vocabulary they speak.

The test for the second one is a single question: **can the protocol and its own types answer this?**

Here, because the answer is yes:

- `smb_addr` — an `smb2` address string. `smb2` uses ONE string for the TCP dial and the UNC server name
  (`\\server\IPC$`), and some servers reject `.local` there, so an mDNS `.local` name is resolved (the system resolver
  answers it through mDNS, bounded at 5 s) and dialed by its IPv4 address. ❗ Never by the stripped name when the name
  resolves (#912): `nas` alone isn't an mDNS name, so a typed `testnas.local` with no discovered IP never connected.
  Only IPv6 dials as typed (a link-local scope can't ride an addr string); nothing resolved falls back to the stripped
  name for unicast DNS. Every dial goes through it (listings, `try_open_share`, `probe_server_guid`, `build_session`,
  the watcher), so a reconnect re-resolves. An IPv6 literal goes in bare (`fe80::1:445`) and still dials: an address
  that doesn't parse as a socket address reaches the resolver split on its LAST colon. Bare, bracketed, and expanded
  spellings all opened a share (verified on smb2 0.21.0 / tokio 1.53.1, `try_open_share` against the `guest` fixture
  through a `[::1]` forwarder, 2026-09-10), so brackets would change nothing. In every spelling smb2 takes the UNC
  server name as what comes before the FIRST colon, and Samba ignores it.
- `is_auth_error` / `classify_error` / `classify_authenticated_error` — reading an `smb2::Error`. Every retry, fallback,
  and sign-in path branches on the first one, and it's the reason the `UpgradeFailure` log can name a rejected password
  even though its own enum has no auth variant. A named login answered with a guest session (`GuestSessionRefused`, smb2
  0.31) counts as auth: it's how a Samba server set to `map to guest = bad user` answers a wrong password. A reply
  refused for its signature (`SignatureInvalid`) is ❌ not auth, and becomes `ShareListError::SignatureInvalid` /
  `VolumeError::SignatureInvalid`, never the `ProtocolError` that sends a listing down the CLI fallback. The same goes
  for a negotiation the server didn't confirm (`NegotiateValidationFailed`, smb2 0.41:
  `ShareListError::NegotiationInvalid`) and a server requiring encryption the connection has no cipher for
  (`Error::EncryptionUnavailable`, by variant: `ShareListError::EncryptionUnavailable`), and Cmdr's own requirement the
  connection can't meet (`Error::EncryptionRequired`, by variant: `ShareListError::EncryptionRequired`, § "Requiring
  encryption"). All three are connect-time answers; on a volume they arrive only through a rebuilt session (a reconnect,
  or an extra scan or transfer session). Each maps to its own `VolumeError` (`NegotiationInvalid`,
  `EncryptionUnavailable`, `EncryptionRequired`), never an `IoError` the reconnect backoff would retry (§ "Requiring
  encryption").
- Every smb2 error on the main session passes ONE funnel, `SmbVolumeInner::note_smb_error` (called by
  `handle_smb_result`, the streaming-read producer, the random reader, and the copy scan's stat pipeline), which calls
  `session::report_security_refusal` to tell the host's `security_refusal` seam about a tampering signal: a refused
  signature (`SecurityRefusal::ReplySignatureInvalid`) or an unconfirmed negotiation (`NegotiationInvalid`, #931). A
  session build never passes that funnel, so a failed reconnect reports its error itself (`report_reconnect_refusal`);
  the app records a listing's (a refused signature or an unconfirmed negotiation, both host-scoped) and a direct
  connection's (`apps/desktop/src-tauri/src/security_log/DETAILS.md`). A refused signature also drops the main session,
  like a lost connection (`state::ends_the_session`): nothing can vouch for a signed session's state after a refused
  reply, so the next dial (the pane's reconnect, the notice's Reconnect) builds a fresh, freshly signed one (#457).
- A reconnect the saved credentials can't bring back emits `VolumeConnection::GuestSessionRefused` when the server
  answered the named login with a guest session, else `NeedsCredentials` (`reconnect::credentials_refusal_state`), so
  the pane names what Cmdr refused.
- `try_list_shares_as_guest` / `try_list_shares_authenticated` — one connect and one `list_shares`, nothing else.
- `ShareInfo` / `AuthMode` / `ShareListResult` / `ShareListError` — what a listing attempt produced. `ShareListError`
  lives in `cmdr_fs::share_list` (a share list on the app's `network` volume refuses with it) and is re-exported here.

In the app, because the answer is no:

- **Discovery** (`crates/cmdr-network/src/mdns_discovery.rs`, `manual_servers.rs`, `virtual_smb_hosts.rs`) — mDNS is a
  different protocol, and the discovered-host registry is app state the frontend subscribes to.
- **Mounts** (`crates/cmdr-network/src/os_mount/platform/`, one arm per OS) — `NetFSMountURLSync` and `gio mount` are OS
  APIs, not SMB.
- **The keychain** (`crates/cmdr-network/src/keychain.rs`, `credential_store.rs`) — the backend asks for credentials
  through the `CredentialStore` seam; where they're stored is the host's business.
- **The CLI fallback** (the same arms: `smbutil` on macOS, `smbclient` on Linux) — subprocesses under the app's deadline
  wrapper, reading app settings.
- **The upgrade passes** (`crates/cmdr-network/src/smb_upgrade.rs`) — they decide when to replace a kernel mount with a
  direct session, which needs the volume registry, the index, and analytics.
- **Every event and every word** (`events/network_mapping.rs`'s `VolumeConnectionChanged`, `SmbFellBackToOsMount`,
  `os_mount_notice.rs`) — `tauri_specta` payloads and the once-per-server ledger behind them.

The full app-side story stays in `crates/cmdr-network/DETAILS.md`; this document doesn't restate it.

## Why `convert_shares` sits in `types.rs` rather than beside the classifiers

It builds `ShareInfo` out of `smb2::ShareInfo`, so it belongs with the type it produces. `errors.rs` answers one
question — what went wrong, and would credentials help — and keeping a successful-path mapper there blurred it.

smb2's listing already filters to disk shares, which is why `is_disk` is unconditionally true: the field exists for the
frontend's benefit, not as a filter this crate applies. Both `try_list_shares_*` ask with `include_hidden(true)`, and
`convert_shares` marks a hidden share (`is_hidden`: a trailing `$` or `STYPE_SPECIAL`, smb2's own rule) so the app's
share list can show it only while hidden files are shown (`apps/desktop/src/lib/file-explorer/network/DETAILS.md`).

## What the `testing` feature does, and the cargo rule behind it

Two things: it publishes `volume::testing` (the shared Docker fixtures, plus the `blake3` they hash with), and it
forwards `smb2/testing`. The app's `smb-e2e` feature turns it on for the second reason, reaching `smb2` through
`cmdr-smb` rather than naming `smb2/testing` directly.

That works because cargo unifies features per package across the whole resolved graph: there is one `smb2` node, and a
feature any dependent turns on is on for every dependent. So `crates/cmdr-network/src/virtual_smb_hosts.rs`, which calls
`smb2::testing::guest_port()` through the app's OWN direct `smb2` dependency, keeps compiling with no second forward.
(Verified with `cargo tree -p cmdr -e features -i smb2 --features smb-e2e` and a real
`cargo check -p cmdr --lib --examples --features smb-e2e` on cargo 1.9x, 2026-08-21: `smb2 feature "testing"` appears
only under the `smb-e2e` resolution.)

A self dev-dependency (`cmdr-smb = { path = ".", features = ["testing"] }`) turns the feature on for every dev target
and leaves it off for the lib, so `volume::testing` and its `blake3` exist in tests and in no shipped build. Without
that self dependency a `smb2/testing`-gated item would be unreachable from a plain `cargo test -p cmdr-smb`, because a
feature is off by default for the crate that declares it.

One consequence worth knowing: **a test that needs the Docker fixture ports can live on either side of the boundary.**
Whichever crate's test target enables the feature, the one `smb2` gets it.

## The public surface is capped

`index-crate-isolation` holds this crate to 18 root promises, 4 public modules, and 23 public items inside them. The
numbers were set to exactly what the crate exposed the day the extraction finished, with no headroom, so an addition has
to be argued for, and each raise since carries its argument below.

**A backend's API is the `Volume` trait it implements**, which is `cmdr-fs`'s promise rather than this crate's, so none
of its methods are counted here. Everything that IS counted exists because something outside has to build a share or ask
after one, and a new item should name which of three audiences it serves:

- **The protocol layer**, for `network/`'s discovery, share-listing, and mount passes: `smb_addr`, the two
  `try_list_shares_*` calls, `try_open_share`, `probe_server_guid` (the server GUID a NEGOTIATE answers; a live
  session's comes off `SmbVolume::diagnostics`), the three `classify_*` / `is_auth_error` readers, `convert_shares`, and
  the four vocabulary types that cross IPC.
- **Recording a person's yes**: `LinkConsents` (§ "Signing in through a link"). Every smb2 session here has to read the
  set, and the app owns the file and the question, so one type crosses, with no module and no reader: only the crate can
  ask it.
- **Requiring encryption**: `SmbEncryption` (§ "Requiring encryption"). The same shape for the same reason: every
  session reads the switch, and the app owns the setting and the policy. Root 17 → 18 (2026-11-05, #932). The four
  dispositions: a facade would be the app setting `ClientConfig::require_encryption` itself, on configs it never builds;
  folding it into `SmbConnectionParams` would miss both listings (they take no params) and freeze the value a reconnect
  reads at the volume's first dial; folding it into `LinkConsents` would weld two unrelated consents into one name; and
  it's the feature, so neither deletable nor gateable.
- **Constructing and asking after a share**, for `crates/cmdr-network/src/smb_upgrade.rs` and the debug window's
  diagnostics dashboard: `connect_smb_volume`, `SmbVolume` with `volume_id` / `session_state` / `diagnostics`,
  `SmbConnectionParams` with its five fields, and `ConnectionState`. `SmbVolume::new` is `pub(crate)`: outside, a share
  is dialed, which is the only way to get the connected client and tree it takes.
- **Placing a mount inside its share**, for the same upgrade path: `MountAnchor` with `at_share_root` and `new`, and
  `SmbVolume::exchange_mount_roots_with`. § "A mount anchored inside the share" has what they're for.

**The item bucket was raised 18 → 21 on 2026-09-09**, with David's say-so, for that third audience: four items in, one
back. The anchor concept is worth a bump because the app is exactly the caller that got it wrong. `smb_upgrade.rs` read
a mount path off `statfs` and passed it alone, which keyed a DFS sub-mount as one place and addressed it as another
(ERR-48RZX); a pair of adjacent parameters would let the same thing happen again at the same seam. `MountAnchor` makes
that unrepresentable, so it earns its place at the boundary the app crosses rather than only inside the crate. The
constructors come with it: `at_share_root` names the ordinary mount, which is nearly every call site, and `new` folds
the anchor to NFC, which no caller may skip. `exchange_mount_roots_with` replaced three narrower methods, so the
bookkeeping the registry needs crosses the boundary once.

**`try_open_share` is one root promise and one item past the extraction's numbers**, for the protocol-layer audience.
When a kernel mount can only say "not found", the app needs the server's own answer to "may this identity open this
share" (`crates/cmdr-network/DETAILS.md` § "A share that says not found", ERR-SHUSC). The four dispositions each lose: a
facade would be the app building an `smb2::SmbClient` itself, which no app code does and which is what this crate exists
to stop; folding it into a listing call would TreeConnect `IPC$` rather than the share; gating is no answer for
production code; and the probe is the fix, so it can't be deleted. It takes `SmbConnectionParams`, so the NFC fold and
the `Guest` default come with it rather than being rebuilt by the caller.

**`connection::probe_server_guid` is one more item (22 → 23), for the protocol-layer audience, with no root re-export.**
The app proves two saved shares one share by the server GUID their NEGOTIATE answers (`serverGuid`,
`crates/cmdr-network/DETAILS.md` § "Which server a share is on"). A live direct session already hands it over through
`SmbVolume::diagnostics` (no new item), but a share saved before Cmdr kept GUIDs has no session to read, and the fix is
a credential-free NEGOTIATE of its saved address. The four dispositions: a facade would be the app dialing an `smb2`
connection itself, which this crate exists to stop; no existing call can fold it in, since both listings and
`try_open_share` run a session setup, which is exactly what this probe must not do; it can't be deleted without leaving
those shares unprovable forever; and it's production code, so there's nothing to gate. It answers the raw
`smb2::pack::Guid`, all zeros included: the "an all-zero GUID is no GUID" rule lives in the app's `ServerGuid`, beside
the store that keeps it.

Four public modules is the whole tree a host can name a path into: `connection`, `errors`, `types`, `volume`. Everything
under `volume` except the four items above is private, `SmbVolumeInner` included. `volume::testing` and
`detach_session_for_test` are `testing`-gated, and the counter skips a gated module and a gated item outright, so they
sit outside all three numbers — which is what keeps the app's SMB suites from becoming a reason to widen this, and also
means nothing measures the fixture module's own growth. Keep it a fixture module by reading § "Which side a test lives
on", not by watching a number.

**`try_open_share` answers the first rows of the share's top folder**, for the caller that has to tell a share that came
back from another under the same name (`crates/cmdr-network/src/smb_top_folder.rs`): a Samba server's GUID can't. Folded
in rather than an item of its own: it's one more query on a session that's up, and the kernel-mount diagnosis drops the
rows. The live side of that comparison needs nothing here, since `list_directory` and `reached_node` answer it.

`SmbVolume::lost_sign_in` is one item for two answers, whether the connection is lost and who it was signed in as, so
the app can't take a share's password while its session is up, save for the moment after an outage that the caller names
(`lately`): macOS drops a dead mount only once the server answers. It's for the one caller that opens a dropped share
again (`crates/cmdr-network/DETAILS.md` § "Opening a dropped share again").

## Layout

- **`volume/volume_impl.rs` holds the ENTIRE `impl Volume for SmbVolume`** because a trait impl can't be split across
  files, and NOTHING else. Every method body that runs to more than a few lines lives as an inherent `*_impl` method in
  the concern module that owns it, with `volume_impl.rs` left holding one-line delegators plus the capability flags,
  whose whole content is the reasoning in their doc comments. A new trait method goes here and delegates; don't try to
  move a trait method out.
- **The concerns are named modules, and each one answers a single sentence.** `paths` translates between the app's
  volume-relative paths and the share-relative ones smb2 speaks; `query` reads the share without changing it (listings,
  metadata, existence, space); `mutation` changes it and patches the listings that showed it; then `session`,
  `session_build` (opens a fresh smb2 session, for every owner of one), `reconnect`, `state`, `read_stream` (a file read
  as chunks), `write_stream` (a stream written into a file), `checkpointed_write` (the streamed upload a long outage
  carries on, § "Carrying an upload on"; `write_stream` calls down into it, never the reverse), `write_carries` (the
  values both pass around: what a write carries onto its file and learns closing it, a leaf so that edge stays one-way),
  `random_reader` (one held-open `FileReader` read by offset, which the file viewer keeps for a whole session, #303, and
  a remote archive's byte source for one parse or entry read), `resume` (how a held handle waits for the session after
  the one it lost), `scan`, `scan_pool`, `transfer_session` (the extra session byte-moving calls ride), `dfs_links` (any
  call through a DFS link inside the share), `link_watch` (a shown link's own watch), `switched_off` (§ "Switched off by
  a person"), `same_share` (§ "Is it still the same share?"), `watcher`, `foreground_yield`, `links` (what a stat reads
  as through a link), `slow_calls` (the rolled-up `warn` for a metadata call the server held over a second),
  `space_refusal` (§ "A share that refuses the space query"), `attributes` (Hidden and Locked by path), `xattrs`
  (`Volume`'s xattr methods, over named streams), `access` and `access_list` (§ "Who may open a saved file"),
  `apple_double` (a deleted file's `._` sidecar), and the stateless `mapping`. Splitting further needs a responsibility
  you can name the same way; a line count is not one. `e5ea10d02` reverted four splits invented to satisfy the counter,
  and every one of them had widened a visibility or torn a struct from its trait impl to do it. These carry the same
  `pub(super)` the crate already used and leave no module reaching into another's internals.
- **`volume/foreground_yield.rs` answers "should a background transfer stand aside?" from the WORK, not the transport.**
  MTP has an explicit holder for its single scarce USB pipe; SMB frames just interleave over a connection, so there is
  nothing on the transport to count. It survives the transfer session because the copy and the pane still share the link
  and the server's disks (§ "The transfer session"). A foreground LISTING is a scoped operation, though, so it holds a
  per-volume lease for its real duration, and the share stays busy for `TRANSFER_FOREGROUND_IDLE_THRESHOLD` after the
  last one ends. The two halves are composed once, in `cmdr_fs::volume::host::activity::volume_busy_for_user`. Scope is
  PER VOLUME on purpose, so browsing a local folder never slows a NAS copy. `CheckpointStream`'s auto-yield parks on
  these two functions and `SmbVolume`'s `Volume` foreground-yield methods delegate to them.
- **`SmbVolumeInner` is private to `volume/`**, and nothing outside it may name the type. What the app gets is
  `SmbVolume`, `SmbConnectionParams`, `ConnectionState`, and `connect_smb_volume`.

## Which side a test lives on

The suites split by what a cell ASSERTS, never by what it connects to. Both sides connect to the same containers through
`volume::testing`.

- **Here**, if the assertion is about this backend: the `Volume` contract against a real server, the byte path, the
  shared conformance promises, the retirement wiring, the watcher's archive-refresh routing, and every session-free unit
  case. § "The suites" below has the file-by-file map.
- **In the write engine's crate**, if the assertion is about a transfer: `crates/cmdr-operations/tests/backend_suites/`
  holds the transfer suites (`smb_transfer_safety_test.rs`, `smb_transfer_semantics_test.rs`,
  `smb_full_concurrency_test.rs`, `smb_stress_test.rs`, `smb_soak_test.rs`), the remote-archive cells
  (`smb_archive_integration_test.rs`), the local-source stream write (`smb_stream_write_integration_test.rs`), and the
  fixture wiring they share (`smb_test_support.rs`).
- **In the app**, if the assertion is about what the APP does with a share, and the cell sits beside the app code it
  asserts on rather than beside the backend. `apps/desktop/src-tauri/src/operations_host/backend_suites/` holds the
  transfer cells that need the registry's archive routing or the upgrade's hand-over
  (`archive_routing_integration_test.rs`, `smb_replaced_volume_test.rs`). `listing_host/tests/` holds the pane-close
  watcher regression (`smb_pane_close_watch_integration_test.rs`), and `file_system/volume/` holds the two cells where
  the index crate meets a real share (`smb_index_scan_test.rs`, `smb_media_fetch_integration_test.rs`).

**These are WHITE-BOX tests, and that is why they're here.** They build an `SmbVolumeInner` by struct literal, drive
`do_attempt_reconnect` directly, and read the client, tree, and scan pool out of the session. ❌ Don't widen the
backend's surface to keep one app-side: measured 2026-08-21, anything satisfying `.inner.client` / `.inner.tree` /
`.inner.scan_pool` is the whole struct. `volume::testing` is the opposite shape on purpose — it hands out fixtures and
three numbers, never state.

The app reaches `volume::testing` through its own `smb_test_support.rs`, which shadows `make_docker_volume` with one
that passes the app's real `VolumeHost`. That difference is the whole reason the wrapper exists: a backend test wants a
host that answers nothing, and an app test wants the listing cache and the activity tracker to see what the share
reports.

## SMB live-reconnect lifecycle

When a hot-path op hits an error that ends the session (§ "Which session a loss is about"), the funnel flips state to
`Disconnected` and `transition_to_disconnected` emits `volume-connection-changed { volumeId, state: "disconnected" }`.
The frontend reconnect manager listens for this event and runs a per-volume backoff cycle (timer-driven, calling the
`reconnect_smb_volume(volumeId)` Tauri command on each tick).

**A connection the server closed while idle comes back on the next lease, silently.** Samba's `deadtime` (`10` minutes
on David's QNAP, verified 2026-11-05 via `testparm -sv` over SSH) hangs up on a connection with no open files. With
nothing outstanding, no call sees it go: smb2's receiver logs `idle teardown (no waiters)` and the share still reads
`Direct` (prod logs showed it about every 11 minutes of quiet, the watcher's own session staying up). `clone_session`
checks the leased connection's `is_disconnected()`, and on a torn-down one calls `revive_idle_closed`: the same
`reconnect_once` rebuild below, allowed past its "already `Direct`" exit because it names the closed session's
generation. The state never leaves `Direct`, so `transition_to_direct` reports no flip and the pane shows nothing; the
call that found it runs on the new session. Only a revival that fails calls `transition_to_disconnected`, which
announces the loss and starts the frontend's cycle. ❌ No keepalive to stop the hang-up: it would hold a session (and
the NAS's disks) awake forever, and the dial costs about 0.2 s. Pinned by
`smb_integration_a_connection_the_server_closed_while_idle_comes_back_on_next_use` and its failure-path sibling.

`SmbVolume::do_attempt_reconnect` is the single source of truth for re-establishing the session:

1. Acquires `reconnect_lock` (single-flight: concurrent FE-cycle and lazy-nav callers wait here).
2. If state is already `Direct`, returns Ok cheaply.
3. Tries `build_session()` with the cached `SmbConnectionParams` (the credentials that worked at original connect).
   Every wait in it is bounded (§ "deadline and keepalive defaults"), so a server that accepts TCP and never answers
   fails it in ~10 s and the lock is released; no caller queued on `reconnect_lock` waits forever.
4. If that fails with an auth error, calls `refresh_credentials_from_store` (which re-reads through
   `host.credentials()`, share-level first then server-level) and retries once with the fresh creds. On success, the new
   credentials replace the cached ones via `params.write()`.
5. While an operation holds the share, asks whether the session leads to the same one (§ "Is it still the same share?").
   If that isn't proven, the attempt fails with `DeviceDisconnected`, which every caller tries again.
6. On success: installs the new client + tree under the next session generation (bumped in the same critical section, §
   "Which session a loss is about"), restarts the watcher with `spawn_watcher` for that generation (the prior watcher is
   cancelled via `stop_watcher` first), then `transition_to_direct` flips state and emits
   `volume-connection-changed { state: "connected" }`. Doing the state flip last means observers wake up to a
   fully-installed session, and no call gets a lease on the new session before it.
7. On failure: state stays `Disconnected`. The FE backoff cycle decides whether to retry. **Auth give-up is special**:
   when the failure is an auth error and the refreshed store creds also fail (or there are none), `do_attempt_reconnect`
   emits `volume-connection-changed { state: "needs_credentials" }` before returning Err. `NeedsCredentials` is a
   transient signal for the frontend, not a `ConnectionState` variant: the backend state machine stays binary
   Direct/Disconnected, which is why `From<ConnectionState> for VolumeConnection` (in
   `crates/cmdr-smb/src/volume/state.rs`) only ever produces the other two and the give-up path names the variant
   directly. That `VolumeConnection` is the BACKEND-FACING enum, `cmdr_fs::volume::host::events::VolumeConnection`, not
   the frontend's wire enum: the backend hands it to `host.events().connection_changed(...)`, whose app-side answer is
   `events::volume_mapping::TauriVolumeEvents`, and that adapter alone widens it into
   `events::network_mapping::VolumeConnection`. Converting straight into a `network` type here is what welded the
   backend and `network/` into one module cycle for months; the invariant that keeps it apart, and how it hid from grep,
   is `crates/cmdr-network/CLAUDE.md` plus `crates/cmdr-network/DETAILS.md` § "The one edge that must not come back".
   The reconnect manager flips to `needs-auth`, stops the futile backoff, and FilePane shows a "Sign in" prompt
   (`SmbReauthView`) instead of the generic "unreachable" banner. The user signs in via
   `Volume::reconnect_with_credentials` (Tauri `reconnect_smb_volume_with_credentials`), which updates the in-memory
   params, runs the reconnect, and ❗ only once a session came up files the credentials as the sheet's Remember box
   (`SignIn::remember`) says (`session::refresh_remembered_credentials`), so the next reconnect is silent. If the new
   creds are also wrong, it re-emits `needs_credentials` — a bad retry re-prompts rather than dead-ending.
   - **Which entry**: the one `refresh_credentials_from_store` reads (the share's own, else the server's), with the
     credentials that actually connected. ❗ A server-level entry for ANOTHER account stays: every other share on the
     server signs in with it, so Remember on files this share its own entry instead.
   - **Remember off refreshes, ❌ never creates.** An empty store, or a server entry for another account, gets nothing
     (the sheet forgot the entry before it dialed). Remember on seeds the SERVER's entry in an empty store.
   - **Why the server's** (#530): it's what every sign-in sheet writes, and what "Forget saved password" and Remember
     off take back. A share-scoped seed outlived both and, read first, came back on every sign-in. The app's
     `has_server_secret` / `forget_server_secret` cover a share's own entry too.
   - **Why dial first** (#530): writing before the dial let a typo replace the server-level password every share falls
     back to, and wrote one back even with Remember off.

Credentials are kept in memory for the lifetime of the `SmbVolume` (no security concern: they're already in the
process's address space for every smb2 call). Only re-pulled from the secret store on auth failure, in case the user
updated them.

### Is it still the same share?

`volume/same_share.rs`. A NAS that restarts can answer before its disks are up, and then serves the empty folder
underneath as the share. An operation resumes by itself, writes there, and a move deletes the originals. So
`reconnect_once` compares before it installs. It's the one place every way back passes: a pane's retry, the watcher
loop, an idle revival, the operation's own attempts, and a share a person opened again (the replaced instance rejoins
through its own reconnect).

- **Only while an operation holds the share** (`Volume::hold_same_place`, taken when it's registered, dropped when it
  settles; `crates/cmdr-operations/src/held_volumes.rs`). ❗ Holds, ❌ not "waits": a pane's retry or an idle revival
  can bring the session back between two calls of an operation that never noticed. With nobody holding it, whatever
  answers is installed, and the next look starts from there. The pane on a held share stays disconnected too, because
  it's the same session.
- **What's compared**: the server's GUID, the top folder's own file number, and the numbers behind its first names. The
  app judges (the `SamePlace` seam; rules: `crates/cmdr-network/DETAILS.md` § "Opening a dropped share again"). A
  detached host proves nothing, so a held share there never reconnects. ❗ A share of a whole Windows drive lists no `.`
  (MS-FSA § 2.1.5.6.3), so its own number is asked for (`connection.rs::first_rows`).
- **What it's compared to** is the last look, taken in the background over the main session: after the connect, when an
  operation takes hold, and after a reconnect that compared nothing (❗ only once the share reads `Direct`, or the look
  gets no session and the share stays unknown).
- **The operation's own work must never make it another share.** A name it makes or replaces in the top folder leaves
  the known look (`changed_on_share`), and while fewer than eight lasting names are known, each one asks for a new look.
  So an empty share becomes tellable by what the operation puts there.
- **Nor other people's.** What the watcher hears came, went, or was renamed counts the same (`heard_of_a_change`), or a
  folder everybody empties and fills (scans, an inbox) would have none of its first names left after an hour. ❗ Not
  "modified": a folder reads so with every file that lands in it, and it may be the only name known.
- **Somebody who comes back to the share after a time nobody held it** (an edited file's next save) asks
  `Volume::place_now` (`place_now_impl`) with the look they kept. Over the connection that look was taken over it's the
  same share, whatever its names did since; else the host judges.
- **Once the last operation lets go, a share turned away for its sake comes back by itself** (`turned_away`). The pane's
  own tries end after a minute, so nobody else would ask.
- **Can't be proven, so the operation waits** until it's canceled or its wait runs out: a top folder that won't list, a
  server that numbers nothing, a share that dropped before its first look landed, an empty share whose server has no
  GUID it minted, and a file system that hands out new numbers at each mount.
- **The transfer session** isn't compared, but while the share is held it only opens beside a main session that was up
  before the dial and still answers after it (`TransferSession::dial`), and every reconnect, held or not, closes the one
  there was: opened before the disks were up, it leads to the empty folder for as long as it lives. ❗ A small file
  rides it in one frame, renamed to its final name in the next.
- **Cost**: held, one open, query, and close per main reconnect, and one round trip per transfer session opened. Not
  held, nothing before the share is back.
- Pinned by `same_share_test.rs` on the in-memory server, and end to end, a move included, by the app's
  `apps/desktop/src-tauri/src/network_cells/smb_same_share_test.rs`.

### Which session a loss is about

A late error from a connection a reconnect already replaced must never take the new session down: every sibling copy on
it would then take an outage it never had (the `ERR-VEZUB` shape, #489). So the state machine knows WHICH session a loss
is about.

- **One predicate, `state::ends_the_session`**, by `smb2::Error::kind()` alone: `ConnectionLost`, `SessionExpired`,
  `SignatureInvalid`. The main session's funnel, the scan pool's members (`is_pool_member_dead`), and a write's date
  stamp (`stamping.rs::stamp_taken`) all ask it; ❌ no other `matches!` on those kinds outside `mapping.rs`. Since smb2
  0.32.0 the request whose own send broke gets `SendFailed` (kind `ConnectionLost`; every other waiter still gets
  `Disconnected`), and `Io` on an established connection means a LOCAL failure. So ❌ no errno arm: an `EACCES` or
  `ENOSPC` must never end the session, and `map_smb_error` keeps a local `Io`'s errno in `IoError::raw_os_error`.
- **A session generation.** `SessionCell` packs the state and the installed session's generation in one `AtomicU64`.
  `do_attempt_reconnect` bumps it (`advance`) in the same critical section that installs the rebuilt `MainSession`,
  which carries it. `clone_session` hands out a `SessionLease { tree, conn, generation }`, and every error goes through
  the funnel with the generation ITS call ran on (`handle_smb_result(op, path, generation, result)`), ❌ never a fresh
  read of the current one, which would silently disable the guard. The installed generation is also what
  `Volume::connection_generation` reports (`SessionCell::generation`), so a transfer whose call failed on an older
  session sees the share live on a newer one and runs the call again (`cmdr-operations`'s `transfer/volume_outage.rs`).
  A reconnect that finds the session already `Direct` installs nothing and moves nothing.
- **One guarded transition.** `transition_to_disconnected(ran_on)` is a CAS (`SessionCell::lose`) that flips only while
  `ran_on` is still installed, so a reconnect that installs between a check and the flip can't be overwritten.
  `transition_to_direct(generation)` is the same for the way up; `on_unmount` stores `Disconnected` whichever session is
  installed (`shut_down`: none will serve again).
- **Per-site generation**: the streaming-read producer and the random reader hold the share (`Arc<SmbVolumeInner>`) and
  their lease's generation; the watcher records the generation it was spawned for and its death marks only that one
  (`spawn_watcher_death_reconnect(share, generation)`; a watcher outliving a reconnect marks nothing, and the loop finds
  the share `Direct` and stops). The watcher doesn't classify its error by kind: any death of its dedicated session
  counts as the link failing, as before. The scan pool's members never touch the main state, so they carry no
  generation. A transfer lease carries `RanOn` (`state.rs`): `Main(generation)`, or `Transfer(TransferGeneration)` on
  the transfer session, whose loss `note_error` routes to `TransferSession::lose` and ❌ never to the main state (§ "The
  transfer session"). `handle_smb_result` and the stamp helpers take `impl Into<RanOn>`, so a main-session call passes
  its generation as before. Probes whose failure only means "no" or "couldn't tell" (`presence`, the rename's directory
  and destination stats) report nothing to the funnel.
- Pinned by `state_test.rs` (the cell, the predicate) and `reconnect_test.rs` (`a_late_loss_from_a_replaced_session_*`,
  `a_send_failure_and_a_disconnect_*`, `the_reported_generation_moves_only_when_a_session_is_installed`), through both
  `handle_smb_result` and `note_smb_error`.

### A replacement session names the one it replaces

Every client here runs `auto_reconnect: false`, so a reconnect builds a fresh client, and without help the server can't
tie the new session to the dropped one: it keeps the old session and its open handles until it notices the dead
connection itself. After a drop with no FIN (a real network loss) that's minutes, and a temp the old session had open
refuses its delete with `STATUS_SHARING_VIOLATION` meanwhile (#578, #581). So each replacement passes
`ClientConfig::previous_session_id` (smb2 0.33.0), and the server ends the old session, closing its handles, before the
new one's setup returns.

- **Who names whom.** `build_session(params, replaces)` takes the id. The main reconnect (`reconnect_once`) reads it off
  the still-installed `MainSession` before dialing. A scan-pool member sets its dead session's id aside in
  `PoolMember::retired` as `mark_member_dead` clears the slot, and its `reconnect_member` takes it. A dying watcher
  stores its own in `SmbVolumeInner::retired_watcher_session`, and the next `spawn_watcher` passes it to the new
  watcher's `ClientConfig`. The transfer session sets its lost session's id aside in `TransferSession::lose`, and its
  background reconnect takes it. ❌ Never a sibling's: each names only its own predecessor.
- **❗ Only a session smb2 tore down** (`session::retired_session_id`: `Some` only once the client's connection
  `is_disconnected()`). The server ends a named session whether or not it's still working, and every request on it after
  that comes back unsigned, so smb2 fails it as `SignatureInvalid`, which the app records as a security refusal. A main
  session that's lost while its connection is still up (a watcher death the main link didn't share) keeps serving its
  in-flight leases and closes when the last clone drops. With `auto_reconnect: false` a torn-down connection never
  revives, so nobody is using a session it names.
- **Where it does nothing.** Samba ignores the id for a guest login and for a different user's session (verified against
  Samba 4.20.6 by smb2, 2026-10-20), so a guest share still waits for the server to notice; the transfer cleanup's
  retries (`cmdr-operations`'s `transfer/leftover_cleanup.rs`) cover that case. DFS target connections start their own
  sessions and aren't named.
- **Durable handles.** On Windows 8.1+ naming the old session also closes its durable opens. Cmdr asks for none (writes
  open with no oplock, lease, or durable context; `volume_impl.rs`), so nothing is lost. A future durable-reclaim path
  must leave the id unset for the session it means to reclaim from.
- Pinned by `previous_session_integration_test.rs` against `smb-consumer-auth` through a `BlackHoleProxy` (the drop with
  no FIN): the held temp deletes on the first try after the reconnect, and a reconnect over a session still up leaves a
  call on it working.

### Backend-autonomous reconnect and index resume

The FE reconnect manager only runs its backoff while a `FilePane` subscribes to the volume, so before this a background
disconnect (no pane open, or a restart) left an enabled NAS index dark until the user manually re-enabled. Two backend
hooks close that, both funneling through the ONE reconnect path (`do_attempt_reconnect`):

- **`spawn_watcher_death_reconnect(share, generation)`** (in `crates/cmdr-smb/src/volume/reconnect.rs`, kicked from the
  watcher's fatal-error exit). The watcher runs on its own dedicated smb2 session; that session erroring proves the
  server connection broke. A background disconnect may not have touched the MAIN session yet, so it can still read
  `Direct` — meaning `do_attempt_reconnect` would no-op. So the kick FIRST marks the main session the watcher was
  spawned for `Disconnected` (a no-op once a reconnect replaced it), then drives `do_attempt_reconnect` on a bounded,
  growing backoff (`WATCHER_DEATH_RECONNECT_BACKOFF`: ~6 tries over ~4 min, then gives up quietly — never hammering a
  truly-down server). It re-upgrades its share handle each iteration (a retirement or an unmount can land inside any
  sleep) and stops early on unmount, on a race back to `Direct` (an FE reconnect won), or on an auth failure
  (`PermissionDenied` — the FE "Sign in" flow owns that; retrying risks locking the account). Single-flight
  `reconnect_lock` coalesces it with any concurrent FE reconnect.
- **`indexing::resume_smb_index_if_enabled(volume_id)`** fires at every session-install success — `do_attempt_reconnect`
  (in-place reconnect), `register_smb_volume` (launch/auto-upgrade), and `try_smb_upgrade` (manual "Connect directly").
  It's fire-and-forget (spawns, so it never starts the async indexer under `reconnect_lock` / a registry lock), a no-op
  if the index is already active, and gated on the PERSISTED per-volume state — resume ONLY when the share carries the
  user's enable AND they haven't turned indexing off (the sticky `user_disabled` marker; `disable_drive_index` keeps the
  DB for fast re-enable but records intent). Registering flows through the indexing lifecycle registration bus, so the
  media scheduler resumes enrichment with no scheduler changes. The resumed index loads Stale (we weren't watching while
  disconnected); a rescan restores Fresh. Canonical detail lives in `indexing/DETAILS.md` § "SMB indexing and the
  freshness model"; this bullet is the volume-side trigger map.

### Unmounted, then served again

`on_unmount` stops this instance for good: `unmounted` makes every reconnect bail, and the transfer session is closed.
Right for a share that left, wrong for one a long outage only knocked off its mount: macOS drops a dead SMB mount, the
registry lets the instance go (and retires it), and once the share is mounted again a NEW instance takes the id, while a
transfer waiting out the outage still holds the old one.

`SmbVolume::rejoin_as_superseded(successor)` is how that holder carries on (asked by the transfer's outage wait:
`crates/cmdr-operations/src/transfer/DETAILS.md` § "Waiting out a volume that went away"). It says yes only when this
instance is RETIRED (the registry let it go; a registered one isn't a holder's to revive) and `successor` is an
`SmbVolume` on the same volume id (server, port, and share). Then it reopens the transfer session and clears
`unmounted`, leaving the instance exactly as `on_superseded` would: retired, so the watcher, the scan pool, the link
watches, and the id's events stay off, but its own reconnect and transfer session work for its holders, on its OWN
credentials, until the last `Arc` drops. Cells: `reconnect_test.rs` `an_unmounted_share_*`.

### Switched off by a person

`Volume::off_switch` hands the app the way to close this share's sessions for good when a person switches direct
connections off (`switched_off.rs`; which sessions and when: `crates/cmdr-network/DETAILS.md` § "Switched off closes at
once"). It holds the share's inner weakly, so it reaches the session whichever instance is registered, and is spent once
the last holder lets go.

- **It isn't an unmount and isn't a drop.** The share may be fine, and served another way a moment later, so everything
  on this one answers `VolumeError::DirectConnectionOff` and the state reads `ConnectionState::SwitchedOff`. That error
  IS a transport fault, because what a cut-off call did is as unknown as after a drop and has to be settled the same
  way; it's the one `TransportFault` that `may_pass` says no to, so nothing retries it or waits it out.
- **Calls in flight end there** (`SmbVolume::guarded`, which every fallible trait method runs through): dropped where
  they stand, ❌ never left to a server that may take its time answering. ❗ A new trait method that touches the wire
  goes through it too.
- **In this order**: the reason, then `unmounted` (which every reconnect, pool, and lease already asks), then the
  connections, with no await before the last one reachable without a lock is dead. So whatever fails from there on is
  named, and nothing dials in between.
- **One-way.** `rejoin_as_superseded` refuses it, `attempt_reconnect` answers it, and a reconnect already dialing checks
  again under the session lock before it installs anything.

Pinned by `switched_off_test.rs` on the in-memory server.

### Carrying a handle across a reconnect

A handle outlives the call that opened it in two places: the random reader (`random_reader.rs`, held by the viewer for a
whole session, by restic per pack, and by a remote archive's byte source per entry read) and a streaming download's
producer (`read_stream.rs`). Before smb2 0.43 a reconnect killed both: every later `read_at` failed, and a copy failed
its file and the transfer engine ran it again from byte 0. Now each carries on, on the next session, from where it was
(`resume.rs`).

- **Same funnel, then wait.** The loss goes through `note_smb_error` / `note_error` with the handle's own generation
  like any call's, which marks its session lost. Then `Reattach` hands out tries on `REATTACH_BACKOFF` (at once, then 1,
  3, and 10 s, the transfer session's cadence), each bringing the share back through `do_attempt_reconnect` when it
  reads `Disconnected` (single-flight, so ten downloads meeting one outage dial once), and the owner leases and reopens.
  An error that ends the NEW session funnels as that session's and takes the next try. ❌ No second reconnect path, and
  no wait of its own past the steps: a copy still down after them reports the loss as before, and the transfer engine's
  outage wait (`cmdr-operations`' `transfer/volume_outage.rs`, which owns the budget, the Cancel, and the "waiting"
  line) takes it from there, restarting the file. Unmounted, or a reconnect a person must answer (auth, encryption,
  `reconnect_backoff_should_give_up`), stops at once.
- **smb2 proves the file, Cmdr never assumes.** The reader reopens with `Tree::reopen_file_reader`, the download with
  `resume_file_download` from `FileDownload::checkpoint()` (bytes handed out, never bytes in flight, so the consumer
  gets each byte exactly once). Both reopen read-only by path and compare the file's version (identity, length,
  last-write and change times); a file that changed is `Error::FileChanged`, mapped to `VolumeError::SourceChanged`. The
  reader then refuses every read with it at once (`changed`), the viewer reloads on it (`crates/cmdr-viewer/DETAILS.md`
  § "A file read through its volume"), and a copy stops on the file, ❌ never a quiet restart. The version is the FIRST
  open's, through every resume, so a change while the first download still read is caught at the resume. Best-effort: a
  server rewriting a file in place to the same length while holding back both times gets past it.
- **No durable handles.** `ReaderOptions::durable(true)` would reclaim the old open instead, at the price of a batch
  oplock that bills every other client's open of the file a break. A path reopen plus the version check is as safe for a
  reader, and the old session is named away anyway (§ "A replacement session names the one it replaces").
- **Reads that race one dead handle reopen once**: the reader's `reopening` lock, and a read that finds the handle
  already swapped reads through the new one.
- **A DFS link.** A reader or download opened through a link (`link_open_reader`, `open_link_download`) reopens through
  it: the reader by `or_through_link` (smb2's `SmbClient::reopen_file_reader` on the target tree), the download by
  `resume_link_download` (the link resolved again on the new session). A reader whose share session is still up when its
  handle's connection went lost only the TARGET's, so it funnels nothing and reopens at once
  (`installed_session_is_up`). **A target that's out of reach takes the next try** (`link_target_is_away`), for both: a
  server restarting behind the link is back in a moment, and even a healthy one can fail the first try, when that try's
  client still holds its own connection to the target that died with the handle's (smb2 drops it on the error, and dials
  a new one on the next call; #2242). Out of tries, the last `DfsTargetUnreachable` is the answer as long as the share
  is up, since it's the link's other server a person has to look at. ❌ Never through `ends_the_session`: a dead link
  would mark the whole share disconnected (vdavid/smb2#28). `DfsTargetNotAllowed`, a changed file, and a missing one end
  it at once. A download keeps the known gap below: its target's loss still marks the session it rode lost (the transfer
  session, or main), which then reconnects.
- **The download's hold** moves to the new lease (`Resumed.on`), so a dead transfer session's hold doesn't keep the idle
  close away.
- **Past these tries, the engine carries the copy on.** The streaming download names its version
  (`VolumeReadStream::source_version`, smb2's `FileVersion` off its own open) and `SmbVolume::resume_read_stream` opens
  it again from an offset through the same producer (`open_smb_download_stream`'s `from`), so when the transfer engine's
  outage wait outlasts `REATTACH_BACKOFF` the download to a local disk keeps what it already wrote. The engine side:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § "Carrying a file on after a long outage".
- Pinned by `reattach_integration_test.rs` (Docker: a reader across a no-FIN drop, eight racing reads, a rewritten file
  refused twice, a 32 MiB download byte for byte, a download refused for a file rewritten while the network stayed down
  through `BlackHoleProxy::refuse_new`), `dfs_links_integration_test.rs`
  (`smb_dfs_a_held_reader_behind_a_link_reopens_after_the_target_drops`, which also proves the share never flapped,
  `smb_dfs_a_download_behind_a_link_resumes_after_the_target_drops`, through `BlackHoleProxy::cut`, the two
  `…_waits_out_a_target_that_is_away_for_a_moment`, and
  `smb_dfs_a_target_that_stays_away_is_named_and_the_share_stays_up`), and `resume_test.rs` (the tries, server-free).

## Scanning: where the copy scan asks whether to carry on

`scan_recursive` walks off a work stack, ❌ never recursion, and asks `cmdr_fs::volume::descent::Descent` before going
into each listed folder: its listings carry index numbers, so a Samba `loop -> ..` (listed as a plain folder) stops on
its first lap, and depth backs it up (`cmdr-fs/DETAILS.md` § "A walk never loops through a link it can't see";
`link_loop_integration_test.rs`). It threads a `cmdr_fs::volume::ScanBoundary` and asks it at three places: once before
the top-level stat, `dir()` before every directory listing, and `file()` on every leaf. It walks in share-relative paths
but hands the boundary each entry under the CALLER's path (`caller_path`, carried down beside `smb_path`), which is what
the transfer tree's recorder places entries by (`crates/cmdr-fs/DETAILS.md` § "The recorder"). That is what a person's
Cancel and Pause reach, and before it existed the whole batch scan was one uninterruptible call — a wrong-share scan
over a NAS whose disks had spun down ran to completion whatever the user pressed.

❗ **`dir()` goes BEFORE the listing, never after.** A listing is the round trip, seconds of it on a cold share, so a
boundary on its far side is a Cancel the user waits out.

**Every read goes through `boundary.through_outages`**: the top-level stat (its session lease inside, so a run after the
wait takes the new session's), each listing, and the pipelined top-level stats as ONE read (`stat_leftovers`, which
counts nothing). A share that drops mid-walk is waited out by the scan's owner (a copy's pre-flight,
`crates/cmdr-operations/src/transfer/volume/scan_wait.rs`) and that one read runs again, so the walk carries on at the
level it was on and counts each entry once (`crates/cmdr-fs/DETAILS.md` § "`ScanBoundary`").

❌ **Don't ask inside the pipelined top-level stat drain.** Those futures each hold a cloned `Connection`, and parking
mid-drain would hold every one of them idle for as long as a person is thinking. The sizes it resolves are reported to
the boundary once the drain is over; the drain itself is O(top-level paths) and pipelined, so the wait it can add is
bounded, and the recursion after it is the long part.

A stopped scan comes back as `VolumeError::Cancelled`, ❌ never a short total — the shared contract, with the reasoning
in `crates/cmdr-fs/DETAILS.md` § "`ScanBoundary`". `conformance::assert_batch_scan_stops_when_told` and
`assert_batch_scan_asks_inside_the_walk` both run against the Docker share (`volume/conformance_test.rs`), because a
walk that ignores its boundary still returns the right numbers and nothing else in the suite would notice.

**What the batch scan owns, and what it borrows.** The oracle short-circuit is this backend's: the watcher is what earns
an `authoritative_listing` shortcut, so only a backend with one can take it. The conflict matcher and the batch fold are
`cmdr_fs::volume::scan_walk`'s, deliberately, so every backend hands the conflict dialog the same shape rather than each
growing its own near-miss.

## The transfer session

Canonical home for the share's transfer session (`crates/cmdr-smb/src/volume/transfer_session.rs`, getcmdr/cmdr#133).

One SMB connection is strictly ordered both ways: a listing response waits behind every READ response queued ahead of
it, a listing request waits behind every WRITE frame already in the send queue, and the server serializes per connection
on top (§ "SMB scan-connection pool" below). So while a copy shared the pane's session, browsing that share stalled for
as long as whatever was in flight took to drain: a `stat` waited 23.4 s behind an 8 MiB download at 375 KB/s, and Cmdr's
own 1 MiB WRITEs sat 5–12 s in the send queue on a loaded QNAP (ERR-CNK7M). The byte-moving calls now ride ONE extra
smb2 session (its own `SmbClient`, so its own TCP connection), and the main session stays free for navigation.

- **What rides it**: everything that takes a `TransferLease` from `SmbVolume::transfer_lease`: the streaming download
  (`read_stream.rs`), the hinted compound read (`volume_impl.rs`), `write_from_stream` (both arms), and the server-side
  copy (`copy.rs`, both ends on one lease, so the resume key never crosses sessions and a 16 MiB copychunk slice no
  longer holds up listings behind it). Listings, `stat`s, create, rename, delete, the copy's destination probes, and a
  failed write's partial-file delete stay on the main session (`clone_session`).
- **One per share, opened lazily, closed when idle.** The first lease opens it INLINE (single-flight on `opening`), so a
  lone big copy doesn't ride the main session because its first file got there first. `TransferHold`, carried by the
  lease (a download's producer task owns it), counts the transfers using it; `TRANSFER_SESSION_IDLE` (15 s) after the
  last one drops, it closes. A burst of small copies shares one login.
- **The share must read `Direct` to lease at all.** The main session stays the one answer to "is the share up", which is
  what a transfer's outage wait asks (`crates/cmdr-operations/src/transfer/volume_outage.rs`).
- **Which session a loss is about**: a lease carries `RanOn::Transfer(TransferGeneration)` and every error funnels
  through `SmbVolumeInner::note_error` with it, so a transfer-session loss marks only that session lost (§ "Which
  session a loss is about"). The failed file gets the engine's per-file retry (`transfer/retry.rs`), which rides the
  main session while this one reconnects in the background: attempt at once, then `1 s`, `3 s`, `10 s`, cut short when
  the main session comes back (`share_is_back`, from `do_attempt_reconnect`). It names its own dead predecessor
  (`retired_session_id`), ❌ never the main one's.
- **Gotcha/Why the reconnect tries at once and wakes on the main session's return**: with a 1 s sleep before its first
  attempt, the overwrite outage cell (`smb_outage_test.rs::smb_integration_an_overwrite_waits_out_a_dropped_network_*`)
  left a `.cmdr-tmp-*` behind about one run in four (base code 8 of 8 green; after the change 31 of 31). The temp was
  most likely the transfer session's, held open on the server until a reconnect named that session or the server noticed
  it gone, which a reconnect sleeping out its first step made late.
- **Degrades to today's behavior, never fails a copy.** A refused open (a server capping sessions per user, a transient
  failure) or a reconnect out of backoff leaves the slot `Down`: every transfer rides the main session until the share
  goes idle, and the next burst tries again. An auth refusal gives up at once; the main session owns the credential
  dance. Params are read fresh at each open, so a session after a sign-in uses what worked.
- **While an operation holds the share, it opens only beside a main session that's up** (§ "Is it still the same
  share?").
- **Liveness and the receive rate follow it.** `connection_liveness` and `connection_bytes_received` read
  `transfer_connection()`: the transfer session's `LiveConnection` while one is up, else the main one's, which is where
  a lease falls back to. The count restarts when it swaps; the watchdog only compares its own readings.
- **Credits follow it.** `credit_copy_capacity` is measured from the connection a transfer lease hands out;
  `clone_session` measures it only while no transfer session is up, so a small-window server clamps the very first batch
  too.
- **The one-frame write promise reads it.** `write_is_single_shot` asks the transfer session's `quick_write_limit` while
  one is up, else the main one's. A promise made on main and written on a fresh transfer session is covered: a write
  that was promised one frame goes by `max_write`, the same on both sessions of one server.
- **Footprint**: a share holds up to three sessions during a copy (main, watcher, transfer), seven while an index scan
  runs too, plus a session per DFS link a pane shows (§ "A DFS link inside the share"). Steady state between transfers
  is unchanged.
- ❗ **What it can't fix: the link.** Two TCP connections over one saturated Wi-Fi or WAN hop still share its queue
  (bufferbloat). The transfer session removes SMB-level and server-level head-of-line blocking, not physics, so a browse
  during a copy on a slow link still waits for the link's queue, just no longer for whatever the copy had in flight.
- **Scope**: Cmdr's own smb2 connections only. A share reached through the OS mount is macOS `smbfs`'s business. A file
  behind a DFS link rides the session too: § "A DFS link inside the share".
- Pinned by `transfer_session_test.rs` (Docker: a download and both upload shapes ride it while the main connection
  moves under 256 KiB, browsing mid-download, the idle close and reopen, a loss leaving the share `Direct` and falling
  back then reconnecting, a refused open falling back, the watchdog's readings; server-free: no lease while
  disconnected, nothing after unmount). The wire-shape suite counts frames across both sessions
  (`test_support.rs::request_counts`, which opens the transfer session before its "before").

**Measured** (smb2's `benchmarks/read-ahead/` with its side `stat` on a session of its own, `--probe-conn separate`,
against Samba in Docker, 2026-10-29; full tables and method: `docs/notes/smb-transfer-session-2026-10-29.md`):

- **Fast link**: a browse during a copy drops to 1–4 ms p50, and under two background writers the worst `stat` drops
  from 34 to 9 ms (upload) and 11 to 7 ms (download). A compound 8 MiB read no longer holds one behind it (8 → 2 ms).
- **Shaped slow link (+60 ms, 375 KB/s)**: no change, 1.44 s p50 both ways. netem's queue is one FIFO both connections
  share, and smb2's adaptive window already keeps about one chunk on the wire: the remaining wait is the link's, which
  is why the foreground yield stays (`foreground_yield.rs`).
- **Throughput**: equal or better in every cell (fast: 1,332 → 1,929 MB/s download, 253 → 950 MB/s upload; slow: within
  1%).
- **Not reproduced here**: the field cases (ten concurrent copies on a loaded QNAP, ksmbd serializing per connection). A
  by-hand copy-and-browse on the NAS is the open confirmation.

## SMB scan-connection pool

Canonical home for the per-scan connection pool (`crates/cmdr-smb/src/volume/scan_pool.rs`).

A cold NAS index scan is metadata-read-bound, but the ceiling is **per-connection serialization in the server's ksmbd**,
not the disks: one SMB connection can't drive the server's read queue deep enough regardless of the SMB in-flight
window. NAS-side measurement (2026-07-22) held total in-flight depth constant and varied only the TCP connection count;
4 connections raised read IOPS ~1.75× at flat disk latency and lifted cold client throughput ~3.8×. Evidence:
`~/projects-git/vdavid/smb2/docs/benchmark-findings.md` §§ "Directory-listing throughput probe" and "NAS-side ground
truth" — link, don't restate.

So background bulk work opens `SCAN_POOL_SIZE` (4) EXTRA smb2 sessions (separate TCP connections) for its duration and
spreads across them; the pane's own session keeps serving browsing. Two users today: the index scan's directory
listings, and media enrichment's parallel prefetch reads.

- **Lifecycle, refcounted.** Opened LAZILY on `Volume::begin_scan_session` (`SmbVolume::open_scan_pool`, idempotent),
  closed when the LAST concurrent scan session ends (`scan_session_refs`, a saturating counter — an index rescan and an
  enrichment pass can overlap, and either one's `end_scan_session` must not tear the pool out from under the other);
  `on_unmount` tears it down synchronously regardless (`close_scan_pool_sync` flips the pool's `closed` flag so
  reconnect loops bail — a member must not keep walking an unmounted volume). `on_superseded` does NOT close it (an
  in-flight scan is still drawing from it); it only stops a retired volume opening a NEW one. Steady-state footprint
  between scans is unchanged (`scan_pool: RwLock<Option<Arc<ScanPool>>>` is `None`). The index-scan lifecycle brackets
  the spawned walk task (`indexing/lifecycle/manager/network_scan.rs`); the media pass brackets via a drop-guard in its
  scheduler — both run `end` on every outcome.
- **Invisible to the scanner.** The `network_scanner` walk is unchanged and transport-agnostic; it keeps calling
  `list_directory_for_scan`, which draws from the pool (round-robin) when one is active and falls back to the main
  session otherwise. **Pacing stays in the scanner** (`network_scanner/scan_pace.rs`): the global in-flight budget caps
  the pool's total concurrency, so "drop to 1 while the user browses" survives for free. The pool never owns pacing.
- **A pool member is a full `SmbClient` + `Tree`** from the same `build_session` the main path uses; `Connection::clone`
  only multiplexes over ONE session, so separate connections mean separate `SmbClient`s. Each member has its own async
  `Mutex` (cloning the `Connection` needs `&mut`), so different members list truly in parallel; the lock is held only to
  clone (microseconds) or, behind a DFS link, for the one listing open through it (§ "A DFS link inside the share"),
  never across a `build_session`.
- **Selection is a pure, unit-tested `PoolSlots`** (round-robin `next_alive`, `mark_dead`/`mark_alive`, single-flight
  `try_begin_reconnect`), decoupled from the real sessions so the handout/replacement logic is testable server-free.
- **Failure handling.** A listing failing with an error that ends its session (`state::ends_the_session`) is retried on
  a sibling member, the dead member is dropped, and a single-flight background task reconnects it (`build_session`,
  bounded growing backoff `POOL_MEMBER_RECONNECT_BACKOFF`; gives up on auth — the MAIN session owns the
  credential-refresh / `needs_credentials` flow). A dead member NEVER transitions the main volume's connection state. A
  per-directory error (permission, not-found) is the same on any connection, so it's surfaced immediately, not retried.
  If every member is momentarily dead, the listing falls back to the main session, which keeps the scan progressing and,
  if it too is dead, yields the `DeviceDisconnected` the scanner's terminal-disconnect path expects. Members open
  STAGGERED at pool open; a rejected Nth session (server session cap) just means the pool runs with fewer.
- **Params are a snapshot.** If the main session refreshes credentials mid-scan (password change), members failing auth
  give up and listings fall back to the main session (documented degradation, not a correctness issue).
- **Reads: compound-only on members** (`open_read_stream_for_scan_impl`). Media enrichment's prefetch reads small HINTED
  files from pool members via the 1-RTT `read_file_compound` (dead member ⇒ sibling retry, exactly like a listing; size
  drift or a too-large file ⇒ main-session streaming). Members deliberately never serve STREAMING reads: a member dying
  mid-stream would surface as a transport error the pool can't transparently retry for the consumer — the main session,
  with its reconnect machinery and connection-state signaling, owns streaming. The pool's ceiling is a whole `max_read`,
  not the foreground read's `quick_read_limit()`: a member never streams, so it never measures its link and that limit
  stays at one chunk there, while enrichment fetches whole photos (1–8 MiB typically). That ceiling would push nearly
  all of them onto the main session the pane browses through. Its reasons (progress, not queuing ahead of the pane's
  listings) don't hold on a member.

## Listing a batch at a time

Every listing (the pane's, the scan's, and the pool members') goes through `query.rs::read_listing`, which reads smb2's
`DirectoryReader` one QUERY_DIRECTORY answer at a time (about 64 KiB of entries, a few hundred names). Three things fall
out of it, and the wire traffic is the same as smb2's own `list_directory`, which collects through the same reader:

- **Progress per batch.** `on_progress` ticks once per batch with the running tally, so the pane's "Loaded N entries"
  line climbs while a slow share lists a big folder. Per batch is per round trip, so it can't flood the IPC layer.
- **Cancel between batches.** A fired token ends the listing with `VolumeError::Cancelled` at the next batch boundary,
  so navigating away from a 100,000-entry folder stops reading it. The reader is closed on `host.runtime()` rather than
  awaited: its CLOSE has to wait for the batch in flight (smb2 orders them), and the caller has already moved on.
- **Mapped as it lands.** Each batch becomes `FileEntry` values before the next one is asked for, so the raw smb2
  entries of a big folder are never held whole.
- **Each row names its node.** Every listing asks for index numbers (`query.rs::listing_options`, the
  `FileIdBothDirectoryInformation` class: same round trips, 10 bytes more per row; smb2 falls back to the plain class on
  a server that doesn't know it), and `FileEntry::node_id` carries each as `ListedNode::InFolder`: the listing names no
  volume serial, so a walk takes the listing folder's. That's what lets the copy walk and the network index check a
  folder against the walk's path with no round trip (`cmdr-fs/DETAILS.md` § "A walk never loops through a link it can't
  see").

Pinned by `smb_integration_a_listing_reports_progress_per_server_batch` and
`smb_integration_a_cancelled_listing_stops_between_batches`, both seeding 600 long names so the folder spans several
batches.

## SMB archive push-refresh

The recursive share watcher already refreshes the DIRECTORY listing showing a changed `.zip` (its new size/mtime). On
top of that, `process_event_batch`'s Modified and RenamedNewName handlers call
`maybe_refresh_archive_listings(volume_id, entry_path)`: when `entry_path`'s name is a supported archive
(`archive::has_supported_archive_extension`, the single-source predicate `format_for_name` backs), it fires the same
`refresh_archive_listings` the local `archive::watch` fires, pushing an out-of-band edit of the `.zip` to any open
archive-INNER listing.

Why this is the whole fix, cheaply:

- **Same consumer, same key.** `refresh_archive_listings` scans the listing cache for keys at/inside the archive path
  and re-reads them; `volume_id` here is the parent DRIVE id, which is exactly what archive listings key on, so no
  rekeying. It's a no-op when the path isn't an archive or no inner listing is open, and the watcher already runs for
  the whole volume lifetime — so the only added cost is a re-parse when a `.zip` actually changes AND an inner pane is
  open.
- **`entry_path` is already the cache-facing path.** It's the watcher's `to_display_path` result: the anchor stripped
  and the mount root joined on, in the server's own bytes, like every other cache-facing path in
  `crates/cmdr-smb/src/volume/watcher.rs`. Passing the raw share-relative event filename would miss the cache.
- **Fires independent of the stat.** The refresh runs even when the pre-refresh `get_metadata` fails (a mid-write,
  truncated `.zip`): `refresh_archive_listings` keeps the previous inner listing on an unreadable parse rather than
  blanking the pane, and the next change event retries.
- **NOT a freshness claim.** This is a visible-listing UX nicety, a SEPARATE consumer from the write-op fresh-listing
  oracle. `ArchiveVolume::listing_watch_coverage` stays `None` for a remote parent regardless (the SMB watcher is lossy
  under load, so the oracle must keep re-reading pre-flight scans honestly). The remote-archive freshness decision and
  the guardrail test are in `crates/cmdr-archive/src/watch/DETAILS.md` § "remote archives have NO live watch". MTP keeps
  manual refresh (F5) as its contract.

Tests, split along the seam: the ROUTING (which events reach `refresh_archive_listings`, with what path) is
`crates/cmdr-smb/src/volume/watcher/archive_refresh_test.rs`, a `RecordingListings` assertion with no archive and no
filesystem in it; what a refresh DOES to the cache is
`apps/desktop/src-tauri/src/host_wiring/listing/backends.rs::the_archive_refresh_re_reads_the_listings_under_its_path`.

## SMB names are opaque bytes

An SMB name is a byte string the server matches exactly: no Unicode folding, no case folding. One directory can hold its
own name composed (NFC) and its children's composed or decomposed (NFD) in any mix, and case is significant too.
Measured against David's QNAP (`testshare`) with the `smb2` CLI on 2026-09-22: in a Google Takeout album whose directory
is NFC and whose `retusált -185.jpg` is NFD, only the `(NFC directory, NFD file)` spelling opened; the all-NFC, all-NFD,
and `(NFD, NFC)` spellings answered `STATUS_OBJECT_NAME_NOT_FOUND` or `STATUS_OBJECT_PATH_NOT_FOUND`, and so did the
right bytes in the wrong case. The fixture's Samba stores names as sent too (verified on the `smb-consumer-guest`
container, `unicode_names_integration_test.rs`, 2026-09-23). So "SMB servers use form X" is false (ERR-VETBX). The rule,
in three parts: **use the bytes the server gave you; a foreign path resolves once, where it enters; a name Cmdr creates
goes out composed.** Scale on that NAS (a recursive listing of `Takeout/Google Photos`, 497,120 entries, 2026-09-22):
all 235 directory names NFC or ASCII, 712 filenames NFD across six albums, and no two names colliding modulo form and
case, so a look-alike twin is rare but not impossible.

- **Server-derived paths go out byte-for-byte.** `to_smb_path` never normalizes, and `list_directory_impl` builds each
  entry's path from the listed directory's own path plus the entry's raw name, so every component of a path that came
  out of a listing is already exact.
- **The watcher keys on the same bytes.** Its event paths are the server's spelling, which is what a pane's path for the
  same directory carries, and the listing cache compares the two byte-for-byte (`ListingPath`). A fold on either side
  misses every directory not already in the folded form, so an outside change never reaches the open pane.
- **A name that isn't valid UTF-16 lists losslessly, in the app's unit escapes** (smb2#47, from smb2 0.43.3; #1310):
  NTFS can hold an unpaired surrogate, which smb2 spells inside a `String` as NUL + U+10E800 + (unit − 0xD800)
  (`smb2::name`) and decodes back on every path it sends. Decision/Why: this crate's boundary maps smb2's spelling
  through its units both ways (`paths.rs`: `app_spelling_of` is `escape_units(&smb2::name::to_utf16(..))` in,
  `smb_spelling_of` is `smb2::name::from_utf16(&path.to_native_units())` out), so the row carries the app path's unit
  escape (no NUL), every typed door takes it, the pane shows U+FFFD, and a rename, delete, or open reaches exactly the
  units the server listed. A file literally named with U+10E800 is a different name (two unit escapes), which lists and
  opens too. Stripping the NUL, or a U+FFFD row, would each collide with a real name. Pinned by
  `paths_test::a_name_that_isnt_utf16_lists_losslessly_and_reaches_the_server_as_listed`; Samba can't store one, so
  there's no Docker cell.
- **The one fold on a path is the mount anchor** (`MountAnchor::new`), because it never came out of a listing; its doc
  comment says why NFC.
- **Share and server names are a different namespace** (TreeConnect), and `SmbConnectionParams::new` keeps folding them.
- **A foreign path** (typed, restored, carried over from the macOS kernel mount, which decomposes every name on
  `readdir`) is not the server's spelling, and no single normalization spells a mixed-form path. Every `Volume` call
  here still sends it as given and misses; it becomes exact only through `Volume::find_stored_spelling`, § "Resolving a
  foreign path".
- **A NEW name Cmdr creates goes out composed** (`composes_new_names` answers `true`): a copy's free name, a new folder
  or file, a rename's target (bulk too), a new archive, a ` (N)` pick. The caller that knows it's creating respells it
  through `Volume::spell_new_name`; this crate never does, because a name that addresses an EXISTING entry (an
  overwrite, a merge, a same-share move) must keep the stored bytes or it plants a twin. Why composed: a decomposed name
  on a share is one Finder over the kernel mount (composes on lookup), Windows, and Linux clients list and can't open,
  and every name older Cmdr builds wrote to a share is composed. A policy, one override to revert:
  `crates/cmdr-operations/DETAILS.md` § "Look-alike names".
- **A name the share holds in another spelling is taken, never free**: a write that asked in the wrong spelling would
  stand a second, identical-looking entry beside it. The app's write layer finds it with one listing after a byte-exact
  miss (`crates/cmdr-operations/DETAILS.md` § "Look-alike names"). Docker-pinned by
  `crates/cmdr-operations/tests/backend_suites/smb_look_alike_test.rs`.

### Resolving a foreign path

`volume/spelling.rs` implements `Volume::find_stored_spelling`: where a foreign path is, spelled the server's way.
`Ok(None)` when the path opens as given or nothing matches; `VolumeError::AmbiguousName` when it can't tell which.

- **Per component, localized by the error code.** One `stat` of the whole path: it opening ends the search, and
  `STATUS_OBJECT_NAME_NOT_FOUND` says only the leaf is wrong. `…_PATH_NOT_FOUND` steps up one ancestor at a time until
  one opens or names itself missing, bottom-up because the wrong component usually sits near the leaf (an accented album
  one level up). The first wrong component's parent is listed, matched, substituted, and the walk re-probes from there,
  so a path with several wrong components costs one listing each. The mount anchor is never resolved.
- **Listing: the oracle first.** `authoritative_listing` answers free when a pane shows the parent under a live watch;
  otherwise a real `list_directory`. A 58,440-entry directory took 17.2 s over Tailscale (spec evidence, 2026-09-22), so
  the resolve checks its `CancellationToken` between round trips and the pane seam runs it inside the cancelable listing
  task; one listing itself is a single call.
- **Matching: NFC-and-lowercase fold (`cmdr_fs::name_fold`, the app's one such key), exact wins.** An entry with the
  wanted bytes wins even beside look-alikes, because it IS what the caller named. One folded match is the answer. Two or
  more with no exact one is `AmbiguousName`: picking one is a wrong-file hazard on the next delete or overwrite.
- **Corrections are remembered per share** (`SpellingCache`, on `SmbVolumeInner`, keyed by share-relative parent and the
  foreign bytes, capped at 256, oldest out). A remembered one is only a guess: the next probe checks it, a miss drops it
  and lists again (`a_stale_remembered_spelling_heals`), and the watcher forgets a directory's corrections on any event
  there, all of them on `STATUS_NOTIFY_ENUM_DIR`. Keyed on the foreign BYTES, not the fold, so an exact path can never
  be steered onto a remembered look-alike.
- **Decision: a resolve, never a fold inside the operations.** **Why:** a blanket NFC fold in `to_smb_path` makes every
  NFD name unreachable (ERR-VETBX: listed, sized, and impossible to open), and a resolve built into `get_metadata` /
  `list_directory` / `delete` can't tell "another spelling of this path" from "a different entry sharing its folded
  name, the named one having vanished". The transfer layer's existence probes and post-move `exists` checks, and a
  delete walker's listings, all hold server-derived paths where a miss means gone. So the resolve is its own call, made
  only at the app's seams where a foreign path enters: the pane's directory open, a backend swap's respell, and a Finder
  drop or paste (`crates/cmdr-listing/DETAILS.md` § "A pane path the volume stores another way").
- **Rejected: a normalization retry ladder** (as given, then all-NFC, then all-NFD). Cheap, but a path with n accented
  components has 2ⁿ spellings on the server and the ladder tries three, none mixed, so `(NFC directory, NFD leaf)` from
  an all-NFD path never resolves; it can't see case; and on a share holding twins it opens whichever it reaches first,
  which for a delete or an overwrite is a wrong-file write.
- **The fixture folds case, David's QNAP doesn't.** The `smb-consumer-guest` Samba runs the default
  `case sensitive = auto`, so a case-only difference opens as given there; the Docker cells mix case with Unicode form
  to reach the fold (verified 2026-09-23, `a_foreign_path_in_another_case_reaches_its_directory`). Case-only matching is
  pinned by `spelling_test.rs`.

## A mount anchored inside the share

A mount is not always the share ROOT. macOS follows a DFS referral by making a SECOND mount underneath the namespace
root: `smb://example.com/SYSVOL` leaves `/Volumes/SYSVOL/example.com` beside `/Volumes/SYSVOL`, carrying
`//user@example.com/SYSVOL/example.com` in its `f_mntfromname`. A subdirectory mount (`mount_smbfs //server/share/sub`,
or `mount -t cifs` on Linux) makes the identical shape on purpose. Both address a DIRECTORY inside the share.

**A share is ONE path segment, and the anchor is everything below it.** `MountAnchor` (`volume/mod.rs`) pairs a mount
path with the `share_root` that mount sits at inside the share: `/`-separated, no leading or trailing separator, empty
for the ordinary mount. The two travel as one value because a caller holding one always holds the other, and splitting
them is what lets a mount be keyed as one place and addressed as another. Reported as ERR-48RZX: `SYSVOL/example.com`
reached TreeConnect as a share name, the server answered `STATUS_BAD_NETWORK_NAME`, so the share stayed on the slow
kernel mount, picked up a second volume ID, and warned the user about a share already connected directly one level up.
`MountAnchor::new` NFC-folds the anchor in one place, the one fold on a path in this crate (§ "SMB names are opaque
bytes").

**The anchor lives on the INSTANCE** (`SmbVolume::share_root`), not on the shared inner: it is a fact about one mount
root, and one share can be mounted at roots that sit at different depths.

**Both path directions carry it** (`paths.rs`). `to_smb_path` joins the anchor onto a mount-relative path on the way to
the wire; `to_display_path` takes it back off. Stripping matches WHOLE COMPONENTS, so a sibling that merely shares a
name prefix (`domain.old` beside `domain`) can't be mis-stripped onto a directory nobody mounted. A path that isn't
under the anchor is left alone, which is what an unanchored mount does with every path anyway.

**The watcher carries it too, and it is the one place the anchor also FILTERS.** The change watch is a single recursive
`CHANGE_NOTIFY` on the share root shared by every mount of that share, so its event paths are share-relative. An
anchored mount therefore hears about the whole share: `watcher.rs` strips the anchor to get the mount-relative path the
listing cache is keyed on, and skips an event that isn't under the anchor at all rather than joining it on. Joining it
on names a path no pane has open, which leaves the listing that did change stale while invalidating one that doesn't
exist. Nothing else about the event path changes: it keeps the server's bytes. One implementation of the rule,
`paths::below_share_root`, serves both this and `to_display_path`: two copies would drift, and the two directions
disagreeing is exactly what patches a cache key nothing is watching.

**Gotcha: a burst of events under one extra top-level folder after a delete is a NAS recycle bin, not a DFS prefix.**
QNAP (`@Recycle`) and Synology (`#recycle`) move a deleted file to `<bin>/<its original path>` at the share root, so the
watch reports the delete's mirror image (the file plus each parent folder) one folder deeper. Those are real paths: ❌
don't strip a "leading folder" off event names. ERR-VC6Q7 read them as a DFS bug; the batches mirrored each deleted path
exactly, on two shares alike, and a Samba `msdfs root = yes` share reports plain share-relative names (verified on Samba
4.20 / Alpine 3.21 through smb2 0.43.1, another client's mkdir, write, rename, and delete, 2026-11-27).

**An anchored mount is the SAME volume as its share.** The ID keys on `(server, port, share)` and leaves the anchor out,
so the nested mount and the namespace root share one ID, one session, one index, and one set of saved paths, and a
redundant upgrade attempt short-circuits on `is_already_direct` rather than opening a second connection. Where the
anchor is read off the mount: `crates/cmdr-network/DETAILS.md`. How a mount source is parsed into share plus subpath, on
both platform twins: `crates/cmdr-volumes/src/discovery/DETAILS.md`.

## A share that is a DFS namespace root

An Active Directory domain normally publishes a share as `\\<domain>\<namespace>`, which is MS-DFSC § 2.2.1.4's
preferred form and is **not a share on the server answering that name**: `TREE_CONNECT` on it is refused with
`STATUS_BAD_NETWORK_NAME`, and the share enumeration that would have found it comes back with zero disk shares. macOS
mounts it happily (`smbutil statshares -a` shows `DFS_SHARE TRUE` with `SERVER_NAME` still the domain), so the volume
exists and works, and before smb2 0.22 every direct-connect attempt on it failed and left it on the kernel mount at a
fraction of the speed. Reported as ERR-HYPZG, on a real corporate domain.

smb2 resolves it: on that refusal, from a server that advertised `SMB2_GLOBAL_CAP_DFS`, it asks for a root referral and
connects whichever target comes back, on whatever server that turns out to be.

**`dfs_enabled` is on wherever we open a share, and off where we only enumerate.** `volume::session::build_session`,
`volume::watcher`, and `connection::try_open_share` all open one and all have it on; the watcher especially, or a
namespace-backed volume would list fine and never notice a change. The two `try_list_shares_*` paths never leave `IPC$`,
so there is no share name for a referral to resolve and it stays off. It costs nothing where it's on: the referral only
goes out after a TreeConnect has already been refused.

**This composes with the anchor above rather than competing with it.** A root referral answers with the namespace root's
own targets, so the tree lands where the namespace root is, and walking into a link underneath it earns
`STATUS_PATH_NOT_COVERED`, which smb2's older reactive path resolves. The share stays ONE path segment either way, which
is the invariant the anchor is built on.

## A DFS link inside the share

A share can hold an `msdfs:` link to a folder on another server (one to a different host only with a person's consent: §
"Signing in through a link"). smb2 follows one on every `SmbClient` call that takes a path (0.27.0, vdavid/smb2#15), but
Cmdr drives the lock-free `Tree` API on cloned connections, which doesn't, and the `SmbClient` calls take
`&mut SmbClient`. `dfs_links.rs` bridges it for every call that takes a path (getcmdr/cmdr#133 for the transfers,
getcmdr/cmdr#815 for the rest):

- **A known link goes straight to its target; any other path, Tree first.** Every path a call followed a link from is
  remembered by its link folder (`LinkPaths`). A call under one asks smb2's resolver (`SmbClient::resolve_dfs_link`,
  smb2 0.36.2, vdavid/smb2#27), which answers from its referral cache with nothing on the wire, and runs on the target's
  tree directly. Any other path runs on the `Tree` as always; only a CREATE refused with `STATUS_PATH_NOT_COVERED`
  (`is_behind_dfs_link`, the trigger smb2 uses) resolves the link (one referral round trip, then cached) and runs again
  there. A refused CREATE wrote nothing, so the retry is safe. A link the resolver no longer finds runs the call as
  given. The client is held for the resolve and that one call (for anything that streams, the OPEN only: the handle owns
  the target's connection, pooled on that client).
- **Main-session calls** (listings, every `stat`, `exists`, `entry_kind`, the copy scan and the batch scan's pipelined
  stats, `find_stored_spelling`, attributes, the random reader and `read_range`, create, `set_times`, rename, delete) go
  through `SmbVolume::or_through_link`, which takes the main client only while the lease's generation is still
  installed; after a reconnect the refusal stands. A rename goes through `around_link` with `LinkRoute::ShareTree`
  instead: its destination is a share path too, so it runs on the share's own tree and smb2 places both ends. The `op`
  it runs owns everything but the client, the tree clone, and the path, because rustc can't prove a borrowing future
  `Send` across that higher-ranked closure.
- **The scan pool's listings follow through their member's own client** (`ScanPool::open_through_link`, resolved the
  same way), so an index walk into a link stays off the main session. An enrichment prefetch refused at a link breaks to
  the streamed read, which follows it on the transfer session.
- **Errors funnel as the session the client belongs to** (`RanOn::Main` for the main client), and ❗ a dead link doesn't
  end it (vdavid/smb2#28). smb2 answers a link whose target is out of reach, or whose target connection dropped under
  the call, with `Error::DfsTargetUnreachable` (kind `DfsTargetUnreachable`, smb2 0.37.0), which `ends_the_session`
  doesn't count and `map_smb_error` turns into `VolumeError::LinkTargetUnreachable(path)`: a refusal of that path alone,
  with the share `Direct` and paths outside the link still answering. smb2 lets the dead target go, so the next call
  through the link dials it again; nothing here has to rebuild anything. Why not a separate "link" `RanOn`: a failure
  out of smb2's follow can also be the share's own connection (it re-sends to the share's tree first), and smb2 is the
  one that can tell them apart. A link on the share's own server, with that connection gone, stays a lost session.
  - **`LinkTargetUnreachable` is no transport fault**: the volume's connection is fine, so an outage wait would never
    end. A listing shows its own Transient panel with a retry hint; a transfer fails that file as
    `ConnectionInterrupted` and moves on.
  - **Known gap**: a handle ALREADY open through a link (a streaming download or upload) owns the target's connection
    and has no link to name, so a target dropping mid-stream still funnels as `ConnectionLost` on the lease's session:
    the transfer session for a transfer (the share stays up), the MAIN session for a stream on a main lease. A download
    then resumes through the link. The held reader is the exception: it checks whether its share session is still up and
    funnels nothing if so (§ "Carrying a handle across a reconnect"). Only an open or a one-shot call gets the typed
    refusal.
- **Cost**: under a known link, nothing extra on the share's connection
  (`smb_dfs_a_call_under_a_known_link_skips_the_refused_round_trip`: 0 requests there, 6 before the resolver). The first
  call into a link pays one refused CREATE and the referral. A streamed read or write under a known link opens through
  the link first; the hinted compound read and the one-frame write still try the tree first, then fall through. Every
  call through a link holds the client it runs on meanwhile. A link is the rare case.
- **Writes**: `create_file_writer[_exclusive]`, the one-frame `write_file_compound[_exclusive]`, and a small upload's
  `write_file_then_rename` (both names behind the one link) through the link, then the frame's date by path through the
  same client; a failed write's partial goes the same way.
- **Reads**: smb2's own adaptive `FileDownload` through the link, opened by `SmbClient::open_file_download` (smb2
  0.36.1, vdavid/smb2#26), which borrows the client for the open only and owns the target's connection after. ❗ Not
  `SmbClient::download`: that one borrows the client for the download's whole life, which would hold the main session's
  client (and so every listing) for as long as the file takes. The hinted compound read refused at a link falls through
  to it.
- **The server-side copy** answers `NotSupported` through a link (`handle_copy_result_about`), and the engine streams.
- ❗ **A link is watched only while a pane shows a folder behind it** (`link_watch.rs`, getcmdr/cmdr#822). The share's
  `CHANGE_NOTIFY` runs on the share's own server, and a link's target never reports to it. So every path a call followed
  a link from is remembered (`LinkPaths`, one entry per link a person walked into, kept for the share's life), and:
  - **The listing engine holds a watch per open listing** through `Volume::watch_listing` (taken on open, dropped on
    close: `crates/cmdr-listing/src/host/DETAILS.md` § "Observers"). `LinkWatches` counts the holds per `LinkPaths`
    entry; the first starts a task, the last stops it.
  - **Its own session**: the task opens a dedicated session to the share's server (`build_session`), resolves the link
    through it (`dfs_links::target_of`), and runs the `CHANGE_NOTIFY` on the target's connection, pooled inside that
    client. Two connections per watched link (share server, target), for as long as it's shown.
  - **The same pipeline as the share's watch** (`watcher::pump_events`, with the link path as the events' `root`), so a
    change lands under the path the pane keyed its listing on and its `stat` rides the main session through the link. An
    overflow re-reads the open listings behind the link.
  - **Coverage**: `listing_watch_coverage` answers `EveryWriter` at or below a link only while that link's watch is LIVE
    (armed, and the share `Direct`), `None` otherwise, so the fresh-listing oracle reads again while it arms, after a
    loss, and once it gives up.
  - **A loss is the link's alone**: ❌ it never marks the main session lost or the index stale (neither relied on it).
    The task re-arms on `WATCHER_DEATH_RECONNECT_BACKOFF` (starting over only after a watch that ran 60 s), names its
    own dead session, and re-reads the open listings behind the link once back, since their changes went unheard. An
    auth refusal or an exhausted backoff ends the task; the next listing to open there starts a new one. Unmount and
    supersede stop every link watch.
  - **Gaps**: a change between the listing's read and the watch arming goes unheard, as with the share's watch. The
    index's entries behind a link still freshen on rescans only, unless a pane happens to show them.
- **A move between two folders behind one link lands** (smb2 0.36.2, vdavid/smb2#21): smb2 places the SET_INFO's
  destination on the target when it sits inside the same link. A destination outside the link still answers
  `STATUS_PATH_NOT_COVERED`. `smb_dfs_a_move_between_folders_behind_a_link_lands` pins both the plain and the forced
  move.
- Verified against smb2's `smb-dfs-root` fixture (Samba on Alpine 3.21, smb2 0.36.0, 2026-10-29; the link watch, the
  resolver, and moves inside a link against smb2 0.36.2, 2026-10-30; a dead link's refusal against smb2 0.37.0, its
  target name pointed at a closed port, `smb_dfs_a_dead_link_target_refuses_the_path_and_leaves_the_share_up`,
  2026-10-31).
- Pinned by `dfs_links_integration_test.rs` against smb2's INTERNAL DFS fixtures (`smb-dfs-root` → `smb-dfs-target`),
  which Cmdr's vendored stack doesn't carry, one cell per call family. The fixture lane runs every ignored cell in this
  package, so each cell also skips (prints "skipped", passes) unless `CMDR_SMB_DFS_FIXTURE` is set; set and unreachable,
  it fails. The file's header says how to start the two containers. `LinkPaths` and the coverage answer are pinned
  server-free in `dfs_links_test.rs`, the link watches' hold counting in `link_watch_test.rs`, and another client's
  change reaching a shown folder behind a link in `smb_dfs_a_shown_folder_behind_a_link_hears_another_clients_change`.
  The target's container name reaches loopback through `session::TEST_DFS_TARGET_OVERRIDES` (`testing` builds only; a
  shipped build overrides nothing).

## Signing in through a link

A link's target comes from the share's server, and following one signs in there with the share's credentials. So a
malicious or compromised server could point a link at a machine of its own and capture that sign-in. **Nothing goes to a
different host until a person allows that (share's server, target host) pair**: not a sign-in, not a TCP connect.

- **smb2 asks before it dials** (`ClientConfig::dfs_target_policy`, smb2 0.38.0): its one target dial, its pooled-target
  lookup, and a target's reviver. Namespace roots and Interlinks go through the same dial. Every `ClientConfig` here
  carries `link_consent::dfs_target_policy()`, an `Ask` over the in-memory set, through `encryption::session_config()`
  (§ "Requiring encryption"); a config that forgets refuses everything different, since smb2's default is
  `SameServerOnly`.
- **"The same server" takes proof** (smb2's `same_server`): the same host once ASCII case, one trailing dot, and an IP's
  spelling are set aside, and the same port. A short name and its FQDN, or a name and its IP, count as different, and ❌
  `cmdr_network::server_identity` stays out of this: it pairs names through mDNS, which anyone on the network can
  answer.
- **A refusal is that path's alone.** smb2's `DfsTargetNotAllowed` isn't in `ends_the_session`, and `resolve_link` lets
  it through, unlike a referral that couldn't be had. `map_smb_error` makes it
  `VolumeError::LinkNeedsConsent { path, server, target }`, which `transport_fault` doesn't count, so nothing waits on
  it either. A target name no person could read (whitespace, or a character `link_consent::hides_text` names: controls,
  bidi marks, and every default-ignorable, tag characters and Hangul fillers included; `is_presentable_host`) is plain
  `PermissionDenied` with no prompt, because it could make the prompt read as another host. `hides_text` is a copy of
  `cmdr_about::text`'s `is_hidden`, kept equal by a parity test over every `char` (`cmdr-about` is a dev-dependency for
  it): `cmdr-about` depends on no Cmdr crate, so neither has a lower crate to share one from.
- **Only a pane asks**, and only when a person presses something. A listing's refusal renders the `linkNeedsConsent`
  error screen, whose "Review sign-in" button opens `SmbLinkConsentDialog`; Allow calls `allow_smb_link_target` and
  re-lists. It's a button, ❌ not a dialog raised by the failure: a restored tab, a refresh, and an agent's
  `nav_to_path` all land on that screen, and none of them may put a password prompt in front of someone. Transfers
  (`WriteOperationError::LinkNeedsConsent`), the index walk, the viewer, Ask Cmdr, and MCP take the typed refusal; no
  agent tool can call the allow command.
- **Remembered in `cmdr_network::smb_link_consents`** (`smb-link-consents.json`), loaded before any volume is built,
  forgotten in Settings > Servers. A file that doesn't read allows nothing. Forgetting stops a link on its next call,
  since smb2 asks every time; a handle already open through it finishes, and the pooled connection stays open with no
  new sign-in.
- **A link watch ends on the refusal** (`link_watch.rs`): only a yes changes the answer, and the next listing starts a
  new one.
- **Known limits**:
  - A share that IS a namespace on another host refuses at `connect_share`, so the direct connection fails with
    `UpgradeFailure::OtherServerNotAllowed` and the share stays on the OS mount, with a notice and no retry. Nothing
    there can ask, because the pane works through the mount: such a share has no way to go direct today.
  - The OS mount follows DFS by itself (macOS `smbfs`, Linux `gio`). Cmdr doesn't drive that sign-in, so this gate can't
    see it.
- Pinned by smb2's `dfs_consent` (a counting listener, 0 accepted connections) and
  `smb_dfs_a_link_to_another_host_hears_nothing_without_consent` (every call family against the fixture, connected as
  `localhost` so the pair differs from the one `dfs_volume` allows), plus
  `smb_dfs_a_link_to_another_host_stops_when_consent_is_forgotten` (verified against smb2 0.38.0, Samba on Alpine 3.21,
  2026-10-31).

## Requiring encryption

"Always require SMB encryption" (Settings > File systems > SMB/Network shares, or the managed policy's
`RequireSMBEncryption`) reaches this crate as ONE process-wide switch, `SmbEncryption::set_required` (`encryption.rs`).
The app's `cmdr_network::smb_encryption` sets it to the setting OR the policy; nothing else calls it.

- **Every `ClientConfig` here starts from `encryption::session_config()`** (`..session_config()` where a config would
  say `..Default::default()`): the volume's main session and every reconnect, the scan pool, transfer sessions, a link
  watch (all through `session_build::build_session`), the watcher, both share listings, and `try_open_share`. It also
  carries the DFS consent policy (§ "Signing in through a link"). `every_client_config_starts_from_session_config` scans
  the sources and fails on a literal that skips it. `probe_server_guid` builds no session (NEGOTIATE only, no
  credentials, no file data), so it has nothing to encrypt.
- **The switch is read when a session is BUILT.** ❗ Flipping it never touches a session that's up: tearing one down
  would cut a running copy, and smb2 decides encryption at session setup anyway. The next session built (a new share, a
  reconnect, a fresh pool member) follows the new value (decided 2026-11-05, #932).
- **What "can't encrypt" means** (smb2 0.41's `session_cipher`): no cipher negotiated (a dialect below SMB 3.0, or a
  server with encryption off), or a guest or anonymous session, which has no keys. Both fail the connect with
  `Error::EncryptionRequired` before anything past the login goes out. Samba at its default offers a cipher, so a NAS
  that never asks for encryption still gets an encrypted session when an account signs in.
- **No CLI fallback under the requirement**: `smbutil` / `smbclient` don't know about it, so the app's listing skips
  them while it's on, and a guest listing refused for it asks for an account (`crates/cmdr-network/DETAILS.md` §
  "Requiring SMB encryption").
- **The kernel mount isn't this crate's**: the app gates it (`crates/cmdr-network/DETAILS.md` § "Requiring SMB
  encryption", `smb_mount_gate.rs`) and refuses an SMB mount that doesn't prove encrypted with the same
  `VolumeError::EncryptionRequired`.
- **A rebuilt session the backend can't use is typed and final** (#966, #931). Three answers, whatever the credentials:
  Cmdr's own requirement (`Error::EncryptionRequired`), the share's requirement the session agreed on no cipher for
  (`Error::EncryptionUnavailable`; both read by variant, since smb2 files them under `ErrorKind::Unsupported`), and a
  negotiation the server didn't confirm (`ErrorKind::NegotiateValidationFailed`). `map_smb_error` turns each into its
  own `VolumeError`, and `do_attempt_reconnect` emits the matching `VolumeConnection`
  (`reconnect::session_refusal_state`) before returning it, so the frontend's backoff stops and the pane says why (and,
  for the first, offers the setting). The watcher-death loop (`reconnect_backoff_should_give_up`) and a transfer's
  outage wait (`cmdr-operations`'s `volume_outage.rs`, `Attempt::Hopeless`) stop on all three too: the same server
  answers the same until it or the setting changes. Why: as a generic `IoError` each read as a blip and was retried for
  minutes. A listing or a transfer that meets the last two (from an extra scan or transfer session) has its own words
  too: `ListingErrorReason::SmbNegotiationInvalid` / `SmbEncryptionUnavailable`, and
  `WriteOperationError::SmbNegotiationInvalid` / `SmbEncryptionUnavailable`, with no Retry.
- Pinned by `src/volume/encryption_integration_test.rs` against the `auth` fixture (encrypts) and a guest session on the
  `guest` fixture (can't), off and on, including a guest volume that reconnects after the switch turned on
  (`smb_integration_a_reconnect_that_cant_encrypt_says_so_and_stops`) (verified on smb2 0.41.0, Samba on Alpine,
  2026-11-05). No fixture negotiates below SMB 3.0, so "no cipher" rests on smb2's own unit tests.

## Re-rooting a share

macOS mounts one share at several roots (`/Volumes/testshare` AND `/Volumes/testshare-1`) and they all derive one volume
ID, so the registry tracks the SET of roots and promotes a survivor when the active one dies
(`crates/cmdr-volumes/src/registry/DETAILS.md` § "A volume ID owns a set of mount roots"). `SmbVolume` implements
`Volume::rerooted`, because the OS mount is only an addressing prefix here: Cmdr's own I/O rides the smb2 session.

**Shape**: `SmbVolume` is a thin instance over an `Arc<SmbVolumeInner>`. The instance holds what belongs to ONE mount
root (`name`, `mount_path`, `mount_root_gone`); the inner holds the session and everything scoped to the SHARE (client,
tree, params, connection state, watcher handle, scan pool, the retirement flag, refcounts). `rerooted` is therefore one
allocation over the same inner: no re-auth, no transport rebuild, no session churn.

**Why the instance's root is immutable**: `Volume::root()` hands out a `&Path`, with ~115 call sites. Making the root
interior-mutable to reroot in place would either change that signature across the codebase or hand out a borrow that can
change under the caller. A new instance moves the root without either.

**A promotion looks the anchor up per root.** Two roots of one share need not sit at the same depth inside it
(`/Volumes/SYSVOL` is the share root while `/Volumes/SYSVOL/example.com` is a directory in; § "A mount anchored inside
the share"), and nothing about a path reveals its anchor. So `SmbVolumeInner::share_root_by_mount` records where each
known root sits, the app fills it in as it registers each root (`SmbVolume::note_mount_root`), and `rerooted` reads the
answer there:

- An UNANCHORED instance promotes to any root, recorded or not, treating an unknown one as another mount of the share
  root. That's every ordinary mount, and roots reach the registry from places that never touch the SMB upgrade (the
  FSEvents watcher registers a fallback volume too), so refusing an unrecorded root would strand a share on a dead mount
  in the common case.
- An ANCHORED instance refuses a root nobody recorded, returning `None`. Applying its own anchor to a root that may sit
  somewhere else addresses a real path on the share that nobody asked for. The registry reads the `None` as
  `Promotion::BackendCantReroot` and leaves the volume where it is (`RootRemoval::ActiveRootStranded`): still browsable
  over smb2, no longer claiming its paths are OS-openable.

A reconnect builds a whole new instance while the registry keeps the roots it already had for that ID, so
`register_replacing_predecessor` trades the roots in both directions before the swap
(`SmbVolume::exchange_mount_roots_with`: the newcomer adopts every root the incumbent knew, and the incumbent learns
where the newcomer's own root sits). Both directions ship together because which instance survives is the registry's
call. Without it, whichever one it keeps would refuse a promotion the other would have allowed.

**A path at another root gets an instance of its own** (`Volume::addressed_at`): on Windows one pane can stand on `Z:/`
and another on `//server/share/`, so the registry asks for the share at the root a path is spelled at. Same inner, same
anchor lookup as a promotion, but the watcher stays with the active root, and the instance (`beside_the_active_root`)
answers `WatchCoverage::None`, ❗ since a delete skips re-reading a listing that claims more.

**The two instances overlap, briefly and by design.** For the moment between `rerooted` returning and the registry
dropping the old one, both address the same live session — and whoever grabbed the old one earlier (a running transfer,
an open viewer stream) keeps using it at the root it was handed, which is correct: its paths were built there. ❌ A
promotion must therefore NEVER call `on_superseded` or `on_unmount` on the old instance. Both act on the SHARED inner:
`on_superseded` stops the watcher and quiets the id, `on_unmount` drops the session outright — the teardown that once
killed a live NAS copy (§ "Supersede vs. unmount"). `crates/cmdr-volumes/src/registry/roots.rs::promote_to_best_root`
swaps the volume without either hook, which is what makes this safe.

**Honesty about the mount** (`mount_root_gone`): when the registry proves an instance's root is gone and has no live
sibling to promote to, it calls `Volume::note_root_mount_gone`
(`crates/cmdr-volumes/src/registry/roots.rs::tell_volume_if_its_root_is_dead`, run after every move of the active seat),
and `paths_are_os_visible()` answers `false` from then on. Cmdr keeps browsing the share over smb2 — which is why the
bug was invisible — but a `file://` URL under a dead mount opens nowhere, so the drag-out and Quick Look paths have to
stop being told it does. A PUSH rather than a pull: the volume can't ask (nothing may probe a mount), and a backend
reaching into the registry from a capability flag would invert the dependency and risk the registry's own lock. The flag
lives on the INSTANCE, since it's a fact about one mount root, so a promotion onto a live root starts honest again. ❌
Still not the same question as `supports_local_fs_access()`; see the Decision below.

**Known gap**: nothing detects a mount that dies WITHOUT an unmount event, and a NAS dropping off the network is exactly
that (macOS leaves the mount wedged). Probing is banned, and a direct `SmbVolume`'s lost connection carries no errno
(`map_smb_error` maps it to `DeviceDisconnected`), so `volume::note_root_failure` can't fire for one either. Until some
evidence arrives on its own, an SMB volume on a wedged mount still claims OS visibility.

**The watcher follows the active root.** It belongs to the session, not to one mount, and the absolute paths its
notifications carry decide which cached listing they patch. So `SmbVolumeInner::active_mount_path` (a std
`RwLock<PathBuf>`, shared with the watcher task and re-read once per event batch) is updated by a reroot; a watcher
pinned to the old root would keep feeding paths that no longer name anything.

## Dates on copies

The contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata".

- **Source half: both foreground read paths report the server's `LastWriteTime` and `CreationTime`** (the streamed
  download and the hinted one-frame compound read), from the read's own CREATE response: `FileDownload::info()` on the
  streamed path (`ChannelReadStream::with_metadata`), `read_file_compound_sized_with_info` on the compound one
  (`InlineReadStream::with_created`). No extra frame; the wire-shape cells pin a hinted read at `(1, 3)`, so a stat
  creeping back in shows there as `(2, 8)`.
- **The scan pool's prefetch stays dateless**: enrichment never copies those bytes.
- **Destination half: `write_from_stream_impl` stamps `LastWriteTime` and `CreationTime`**, both in the one
  `FILE_BASIC_INFORMATION` (`stamping.rs::source_times`; access and change times go as 0, "don't change"), so the
  creation date costs no frame. It asks the stream for `CREATED` and the flags (§ "Hidden and Locked on copies") and, on
  a share with named streams, the xattrs, which go on first (§ "Xattrs on copies"); a share has no mode. Best effort: a
  refused stamp is a `warn!` and the copy succeeds, and the write reports the creation date and Hidden refused
  (`stamping.rs::stamped`) for the copy's loss note. ❗ A stamp that meets the session ending fails the write with
  `DeviceDisconnected` through the funnel (`stamping.rs::stamp_taken`): a write never reports `Ok` past its own last
  step seeing the connection die, or the transfer lands the file or starts the next one on a dead session. The compound
  path deletes nothing on that error (its CLOSE already ran, at what may be the user's real name); the transfer finds
  the file at its name and puts the dates on again by path (§ "Small writes"). The streaming path cleans up as for a
  failed chunk. Gotcha/Why: the server rewrites a file's date when the handle that WROTE it closes, so the moment
  matters. The streaming writer stamps its own handle before `finish()` (`stamp_writer`, which `FileWriter::set_times`
  orders after the pending writes); the one-frame compound write has already closed its handle, so it stamps by path
  right after, one more compound frame (CREATE+SET_INFO+CLOSE). ❌ Never stamp by path while a writer is still open: its
  close wins. A small upload has its final name by then, so it shows the server's dates for that one frame.
- **The landing rename keeps `CreationTime`** (verified on the Docker guest share, Samba 4.20.6 with
  `store dos attributes = yes`,
  `conformance_test.rs::smb_integration_a_copy_keeps_the_creation_date_per_the_shared_contract`, 2026-10-11):
  `FileRenameInformation` doesn't touch `FILE_BASIC_INFORMATION`, and Samba keeps birth in its `user.DOSATTRIB` xattr,
  which the rename carries. A share with `store dos attributes = no` can't keep it; QNAP's answer is unverified.
- **Folding the one-frame write's stamp into its compound would save a round trip per small file, and Samba allows it**
  (verified on the Docker guest share, Samba 4.20.6, 2026-10-11: CREATE+WRITE+FLUSH+SET_INFO+CLOSE in one compound, five
  of five files listed the SET_INFO's dates, not the CLOSE's). Not adopted as such: a FLUSH must end its chain (Windows
  refuses one mid-chain, and Samba before 4.18 crashes on it). Since smb2 0.31.1 the CLOSE is already its own frame, so
  the natural fold is one more SET_INFO in the second frame, before the rename and the CLOSE, which needs `smb2` to take
  `FileTimes` in `write_file_then_rename`. Until then the stamp is a third frame.
- **Pinned by** `conformance_test.rs`: `smb_integration_a_copy_keeps_the_source_date_per_the_shared_contract` and
  `smb_integration_a_copy_keeps_the_creation_date_per_the_shared_contract` (the shared assertions, compound path,
  through a staging-shaped temp and its rename), `smb_integration_a_streamed_write_keeps_the_source_date` (the writer
  path, SMB to SMB, both dates), and `smb_integration_a_read_stream_reports_the_listed_date_on_both_read_paths` (the
  read half on a file aged inside the fixture container with `touch -d`, both dates on both paths);
  `wire_shape_integration_test.rs::smb_integration_a_dated_single_shot_write_adds_one_frame_for_its_date` counts the
  stamp's frame. Through the engine: `smb_transfer_semantics_test.rs`'s `..._keeps_the_creation_dates` cells.
- **Folders: `apply_metadata` stamps `CreationTime` and `LastWriteTime` by path** (`mutation.rs::set_times_impl`,
  `Tree::set_times`, which opens with no create options so a directory opens like a file; one frame for both), then
  patches the parent listing with a `Modified`. The copy engine calls it on each folder it created once the contents
  landed, after its xattrs (§ "Xattrs on copies"). Mode answers `NotApplicable`. Pinned by
  `smb_integration_apply_metadata_dates_a_folder`, the creation-date conformance cell, and the engine's
  `smb_integration_folders_copied_*` cells.

## Hidden and Locked on copies

The contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata". Finder's
Locked is the DOS `READONLY` attribute, its Hidden is `HIDDEN` (`mapping.rs`: `user_flags_of`, `attributes_of`).
Append-only and no-dump have no attribute and drop.

**Listed rows carry the DOS bits too** (`FileEntry.listed_flags`, `mapping.rs`: `dos_flags_of`): both
`directory_entry_to_file_entry` and `file_info_to_file_entry` read the four bits off the attribute word every listing,
refresh, and watcher re-stat already receives, as `Dos(...)` (always present, `Dos(NONE)` when none). `is_hidden` is
untouched (it ignores the DOS Hidden bit). Cell: `attributes_integration_test.rs`'s
`smb_integration_a_listed_row_carries_its_dos_attributes`.

- **Reads ride the CREATE response a read already gets**: `FileInfo.attributes` on both read paths (`read_stream.rs`),
  so a file's flags cost no frame. A folder has no read, so `folder_metadata` spends one `stat` (`attributes.rs`); the
  app asks only when its destination keeps a folder's flags.
- **A dotfile's Hidden is its name's, never a flag.** Samba reports every dotfile `HIDDEN` (`hide dot files`, on by
  default), and the name already hides it; a local copy wearing `UF_HIDDEN` too would stay hidden after a rename.
- **Hidden rides the write's dates frame** (`source_times`: `FileTimes::set_attributes` in the same
  `FILE_BASIC_INFORMATION`), so a Hidden file costs no frame. `METADATA_CAPS.staged_flags` says so to the engine.
- **Read-only goes on only after the landing**, through `apply_metadata` with the whole set and the dates in one
  compound (one frame for a Locked file alone). Gotcha/Why: Samba RENAMES a Read-only file, as Windows does, but refuses
  to DELETE one (`STATUS_CANNOT_DELETE`, files and folders alike), so a staged temp wearing it couldn't be taken away by
  a cancel or a failed landing.
- **Sending attributes REPLACES the settable set**: an empty set goes as `NORMAL`, which clears them. So
  `apply_metadata` sends nothing for a set with neither flag, and a Hidden or Locked copy doesn't wear the `ARCHIVE` a
  fresh Samba file gets (nothing on a Mac reads it).
- **`STATUS_CANNOT_DELETE` maps to `VolumeError::PermissionDenied`** (by status, `map_smb_error`), which is what lets a
  reversal clear and retry: `Volume::clear_blockers` reads the attributes (one `stat`) and drops `READONLY`, keeping the
  rest. Only the app's reversals call it, on an item they verified as their own.
- **Evidence** (verified on the Docker guest share, Samba 4.20.6, default `map readonly = no` and
  `store dos attributes = yes`, 2026-10-12): `attributes_integration_test.rs`, which pins Hidden on the write (one-frame
  and streamed), Read-only after it, the rename and the refused delete, the unlock, and the dotfile rule. Through the
  engine: `crates/cmdr-operations/tests/backend_suites/smb_flags_test.rs` (onto and off the share, and a rollback of
  Locked copies). The QNAP answer is unverified.

## Changing attributes

"Change attributes" (`change_attributes.rs`): the four DOS attributes, so `uniform_attribute_model` answers
`AttributeModel::DOS`; Read-only applies to files only (`AttributeChange::target` never writes it on a folder, where
it's Explorer's customization marker). A share has no mode. The shared contract: `crates/cmdr-fs/DETAILS.md` § "Changing
attributes".

- **Read** is one `stat_with_identity` (`FILE_OPEN_REPARSE_POINT`: a link reads as the link), through `or_through_link`
  for a path behind a DFS link. `identity` is the volume serial and `FileInternalInformation`'s index (Samba answers it,
  so a swapped-in item refuses as `NotTheScannedItem`).
- **Write** reads, runs the shared guards (`refusal_before_writing`: a link refuses before anything is sent), then sends
  the item's WHOLE word with the four replaced (`word_with_dos`) in one SET_INFO, since SET_INFO replaces every settable
  attribute: `TEMPORARY`, `OFFLINE`, and `NOT_CONTENT_INDEXED` survive. smb2's `FileTimes::set_attributes` masks to
  `SETTABLE` and sends `NORMAL` for an empty word (0 would mean "don't change"), so nothing here re-implements either.
  The SET_INFO opens the item itself (`FILE_OPEN_REPARSE_POINT`), so even a link swapped in after the read is changed as
  the link, never its target.
- ❗ **It notifies nothing**: `set_basic_info_quietly`, ❌ never `set_basic_info_impl`, which notifies, while the engine
  notifies once per change. Pinned by
  `host_seam_test.rs::an_attribute_write_reports_nothing_and_leaves_the_notice_to_its_caller`.
- ❗ **A DFS link is a wall.** Its folder reads as a link (`kind: Symlink`, so a selected one is skipped), and
  `Volume::leads_to_another_drive` answers `true` for it, so a recursive walk counts it `OtherDrive` and never enters.
  How it's told, cheaply: only on a DFS share (`Tree::is_dfs`; any other share answers with nothing on the wire), a
  `stat` on the share's OWN tree is refused with `STATUS_PATH_NOT_COVERED` at or behind a link, and the link's own
  folder is the one whose parent still answers there. A path behind the link (the selection already inside one) is no
  new crossing, unless the link's target share is a DFS root itself: then the same question moves there
  (`is_a_link_folder`), with the link resolved on the main client (`SmbVolumeInner::resolve_on_main`, from smb2's
  referral cache once known, so nothing on the wire), and a link inside it is a wall too (#2068). Why it has to: smb2
  follows a link once per call, and the target share's own `SmbClient` call follows the next, so a nested link folder
  read through the outer one came back as a plain folder on yet another share. Anything that can't answer (a referral
  refused, the session gone, links nested past `MAX_LINK_DEPTH`) is a wall. Costs one `stat` per folder on a DFS share,
  two at a link; behind a link, a cached resolve plus, only where the target is a DFS root, one `stat` there (two at a
  nested link). The listing can't say it: Samba lists an `msdfs:` link as a plain folder. Verified against smb2's
  `smb-dfs-root` → `smb-dfs-target` fixture
  (`dfs_links_integration_test.rs::smb_dfs_change_attributes_treats_the_link_as_a_wall`, smb2 0.44.0, 2026-12-17), and
  nested (`smb_dfs_change_attributes_treats_a_nested_link_as_a_wall`, which seeds a `nest` DFS-root share with an
  `inner` link on the target through `docker exec`, Samba 4.20.6, 2026-12-17).
- **What Samba did** (verified on the guest fixture, Samba 4.23.8 with its defaults `store dos attributes = Yes`,
  `map archive = Yes`, `map hidden = No`, `map system = No`, `map readonly = no`, asserted by each cell through
  `testparm`, `change_attributes_integration_test.rs`, 2026-12-17): the shared contract holds (a symlink to a file and
  to a folder refused, target untouched); all four set then all four cleared read back exactly; a folder takes Hidden,
  System, and Archive and keeps its Read-only bit; a dotfile stays `HIDDEN` whatever is written (`hide dot files`), so
  the write answers what resulted and the engine counts it not fully applied.
- **Known limit, Samba 4.20 and older**: they ignore `FILE_OPEN_REPARSE_POINT`, so a Unix symlink reads as its target
  (`kind: File`, the TARGET's identity) and a DOS-attribute write lands on the target (inside the share unless
  `wide links` is on), the same gap § "Junctions and symlinks" records for a delete (verified on Samba 4.20.6, smb2's
  `smb-dfs-root` container, `link.txt -> target.txt`: `read_attributes` on the link answered the target's node, and
  Hidden written there read back on `target.txt`, smb2 0.44.0, 2026-12-17). Accepted: the change is only the four DOS
  bits, stays inside the share by default, and History undoes it exactly (journaled with the target's before and after).
  A link inside a folder is told apart now (`link_sense.rs`, through `entry_kind`), one picked itself isn't asked about.
  The fix is the SMB3 POSIX extensions, which report the link as one (#2062; decided in #2067).
- **Skips**: a refusal is `PermissionDenied` with no errno (SMB words its own), so the engine counts `NoAccess` (#2066);
  `ReadOnly` (a read-only share) counts as such.

## Saving an edited file back

A file on a share opens in the person's own app through a working copy (`opens_by_working_copy`) exactly while the share
has no mount: an `smb-in-app://` root, or one whose mount is gone. A mounted share's files open in place.

- **The landing is one `ReplaceIfExists` rename** (`mutation.rs::replacing_rename`), so the file is never missing from
  its name. What the new file keeps, and what it can't: `crates/cmdr-operations/DETAILS.md` § "Saving an edited file
  back".
- **Its own access list comes along**: § "Who may open a saved file".
- **What a look can tell**: size and whole-second date. A `stat` here gives no node number.
- **A share mounted while one of its files is being edited** moves to the mount's root, where the session's
  `smb-in-app://` path names nothing. Its next save says the file is gone; the edit stays on this computer.
- Cells: `crates/cmdr-operations/tests/backend_suites/smb_save_back_test.rs`, and its by-hand `nas_saves_*` one for a
  real server (passed on a QNAP with named streams, 2026-12-27: landing, a file changed meanwhile, a cancel, the kept
  attributes, date, and tags, and a Read-only file). On a QNAP with its recycle bin on, the partial upload of a canceled
  save lands in `@Recycle`, like every delete there.

## Who may open a saved file

A new file on a share gets its folder's access list. So a file that takes another's place (a save, its undo, every zip
edit), or lands beside it, goes up through `Volume::write_giving_access` (`access.rs`): the staged file gets the other
one's DACL while it's empty, then the bytes.

- **On the wire**: open the writer, read both descriptors at once, and only where they differ set the DACL, read it
  back, and ask beside that whether the file can still be deleted. One round trip more than an upload, or four; a small
  save also gives up the one-frame write (two round trips more), whose bytes land with the CREATE. Pinned by
  `access_integration_test.rs::smb_integration_giving_access_costs_two_reads_and_only_a_different_file_more`.
- **Beside the open writer**, ❌ never on a file made first and opened again: a list that forbids this account to write
  would refuse the second open. A writer keeps the access it opened with
  (`smb_acl_a_list_that_forbids_writing_doesnt_stop_the_upload`).
- **A lean zip edit** gives the list to an empty file, and the server's own copy then goes into it (`copy_within`
  empties and reuses what's there, ❌ never a new file).
- ❗ **"Done" proves nothing.** A Samba share squeezes the list into Unix permissions, and one with
  `nt acl support = no` says yes and does nothing. Only the read back counts.
- **And once more right before the swap** (`Volume::renew_access`, for `archive_edit::place_file.rs::make_ready`): the
  upload can take minutes, and somebody who locks the original down meanwhile would see that undone by the landing. Both
  lists are read again, one round trip (two reads at once), pinned by
  `smb_integration_access_tightened_during_the_upload_goes_on_before_the_swap`. The same people as before: nothing more.
  Else the new list goes on the written file and is checked like the first, and a no there refuses the save. ❗ "The
  same" is `weigh`'s here, not "written alike", or a server that keeps a list its own way got it again at every save. ⚠️
  What stays open: a change behind this answer (the swap's last look and its rename), and one made while a share that
  dropped in the middle of the swap was away.
- **What a difference means** (`access_list.rs::weigh`, pure). Somebody may do more: the save is refused with nothing
  uploaded (`NotPublished::AccessWouldChange`). Fewer may, or it can't be told (an entry of a kind Cmdr doesn't know, a
  deny whose meaning hangs on who is in which group, a list the folder may change later where it couldn't before): it
  lands, and the person is told to look (`GivenAccess::unsure`). The old list can't be read: the same.
- **A lost deny is somebody let in** (`List::kept_from`). Old "deny Eve, allow Users", new "allow Users": nobody's own
  entry gained a thing, yet Eve reads the file as a user. So a right somebody was kept from, and no longer is, refuses
  the save once the new list gives it to anybody they could be a member of. An entry that names somebody and allows
  nothing is one of those: a Unix ACL's `user:eve:---` beats what her groups may, and reads as an allow of zero rights.
  ❌ Not everyone's own (`other::---`), which is in most lists there and says nothing about a group.
- **A list isn't different because the owner is.** A replaced file belongs to whoever saved it, and a Samba without an
  ACL module names the owner and the group in every list, so a colleague's save always reads back with other entries.
  The new owner and `OWNER RIGHTS` are left out of the comparison (they made the file and may always change its list),
  and so is what the OLD owner gains (they could always give themselves any right). What the new owner's GROUP gains
  counts: nobody shared the file with it. An owner that's a whole group isn't excused, where its SID says so: a server's
  own group (`Administrators`, `S-1-5-32-…`), a Unix group (`S-1-22-2-…`). ⚠️ A domain's group can't be told from a
  domain's user (both `S-1-5-21-…`, and only the domain knows which), so one that owns a file passes for one account,
  and what it gains goes unsaid. That takes a server that makes a group the owner of what its members create. Without
  these rules every save by a colleague raised the alarm, which would make it worth nothing.
- **Another owner or another group is said** (`changed_hands`, off the same two descriptors, so it costs nothing): a new
  file gets its maker's main group, and on a share of plain Unix modes `ls` then shows other group bits as well.
- **No list at all** (`nt acl support = no`, a filesystem without permissions): nothing to keep, nothing said.
- ❗ **Only the server's own answer counts as one** (`SmbVolume::refusal`). A session that broke or went silent at any
  step fails the write as the transport fault it is, ❌ never as "it has no permissions".
- **Under a list that lets this account only read, in a folder that lets nobody delete what's in it, a staged file could
  neither land nor be taken away again**, by a sweep either. So right after the list goes on, an open for deleting that
  changes nothing asks (`SmbVolume::can_be_deleted`), and a no puts the file's first list back, deletes it, and refuses
  before the upload. Beside the open writer, which shares its file with nobody, a yes reads as a sharing violation: the
  server weighs who's asking first (verified on Samba 4.20.6, the `smb-acl` fixture, 2026-12-27; ⚠️ Windows not seen,
  and one that answered the other way round would leave such a file behind, as before). It answers `AccessWouldChange`,
  since other access is the only way in, and then "Save as a new file" is on offer.
- What servers keep of a DACL, entry by entry: `~/projects-git/vdavid/smb2/docs/notes/security-descriptors.md`. Cells:
  `access_list_test.rs` (the rules), `access_integration_test.rs` (the wire, with a proxy that says no or goes away),
  and through the engine `crates/cmdr-operations/tests/backend_suites/smb_access_test.rs`. The `smb_acl_*` ones need
  smb2's `smb-acl` container.

## Extended attributes

`src/volume/xattrs.rs`, behind `Volume::read_xattr_many` / `write_xattr` / `remove_xattr`. An xattr is a named stream of
the same name, stored the way macOS's own client stores it, so a mount of the same share sees it byte for byte. Finder
tags are their one caller today (`crates/cmdr-file-tools/DETAILS.md` § "Finder tags"). What each server does, measured
by smb2: `~/projects-git/vdavid/smb2/docs/notes/named-streams-and-xattrs.md`. Sweep numbers:
`docs/notes/smb-finder-tags-2026-10-31.md`.

- **`list_xattrs_many`** lists each path's streams, 32 at once on the main session (`xattrs.rs`): a delete of originals
  asks it 256 files at a time. No frame on a share without named streams. A server that refuses to list streams answers
  an `Err` per file, and the delete keeps those files.
- **A read of up to 125 paths rides the MAIN session** with smb2's window of 16, which keeps it fair to what else is on
  that connection: past 16 only adds latency. A longer read is a sweep and spreads over extra sessions (§ "Tag sweep
  pool").
- **A path behind a DFS link answers `DfsReferral` in a batch**, so each such item retries by itself through
  `or_through_link`.
- **Every failure funnels with its lease's generation**, like every other call. A store's own refusal doesn't:
  `NamedStreamsUnsupported` (a plain Samba) and `StreamDeleteIgnored` (a QNAP keeping a stream it reported deleted) are
  `VolumeError::NotSupported`, an answer rather than a failing session.
- **`supports_xattrs` is the share's `supports_named_streams` bit**, asked once at connect (`learn_xattr_support`, one
  round trip). `FileFsAttributeInformation`'s NAME says `NTFS` on every Samba tested, so only the bit means anything. A
  failed ask keeps the optimistic `true`.
- ❗ **A QNAP keeps two streams it reports deleted**: `_kMDItemUserTags` and `AFP_Resource`. So `remove_xattr` on a tag
  answers `NotSupported` there, and tags clear by writing the empty plist. (verified on QTS hero with Samba 4.20, by
  smb2, 2026-10-31)
- **A stream write moves the modification date on `streams_xattr` and not on a QNAP** (`qnap_macea`), which is why a tag
  writer skips a file already in the target state, and why the watcher's follow-up stat can't notice a tag.
- **The watcher opts into the metadata bits** (`WatchOptions::metadata`). Another client's tag then arrives as a
  `Modified` under the plain filename; `listings.row_xattrs_may_have_changed` is how a pane reads it again. Neither
  Samba tested sends the stream actions (6–8), which `watcher.rs::fold_stream_event` folds into `Modified` for a server
  that does.
- Pinned by `xattrs_integration_test.rs` against `smb-consumer-fruit`: the shared contract, a batch's order, working
  with the mount gone, another client's tag reaching the listing host, and against the plain guest fixture, a server
  with no streams saying so.

## Tag sweep pool

`src/volume/tag_pool.rs`. A whole-folder tag read (Tags sort, filter) is the one place a share does tens of thousands of
xattr opens, and the ceiling is the server serving one connection from one process (about 0.8 ms a file on a QNAP), not
round trips. Extra sessions lift it. Measured on a QNAP (LAN, 20,000 files): about 1,050 files/s on one session, about
2,000 on two, about 2,200 on four; Tailscale 1,050 to 1,800. Per-server numbers and the failed skip experiment:
`docs/notes/smb-finder-tags-2026-12-20.md`.

- **Sweep means more than `TAG_CHUNK` (125) paths in one `read_xattr_many`.** A visible range, a toggle's re-read, and a
  rollback's batch are one chunk and never open a pool. A sweep call's paths split into chunks that run at once, one per
  pool session (round-robin); the app's 500-path calls give four.
- **The sessions are a `ScanPool`** (`scan_pool.rs`), so dead-member retry, reconnect, and credentials (the main
  session's own `params`, no prompt) are the scan pool's. A chunk whose member died retries on a sibling, then on the
  main session.
- **One login budget.** With an index scan's pool open, a sweep draws from IT (no second pool). A scan starting under a
  sweep's own pool closes it (`open_scan_pool`); the sweep's in-flight chunks fall back to the main session. Never eight
  logins.
- **Lazy open, idle close.** The first sweep opens it (`SCAN_POOL_SIZE` sessions at once, same logins as a scan); a
  reaper closes it after 30 s without a sweep, at unmount, or when the share is retired. The opener holds the slot's
  write lock across its logins, so `on_unmount` (the FSEvents thread) only `try_write`s it: a held lock means an opener
  mid-login, which re-checks `unmounted` afterwards and drops its sessions, and the reaper closes one that slipped in.
- **The wire follows the tag density** (`tag_density.rs`). The app asks `AssumePathsExist` (a gone row reads as no
  tags); below about 20% tagged (a running average per share) `read_xattr_many_impl` lists streams first (`Verified`'s
  wire, cheaper for an untagged file on a QNAP) and maps "not found" to no tags, from 20% up it opens by name. A share
  starts sparse. A caller that asks `Verified` gets `Verified` unchanged. A batch where EVERY file fails on the listing
  wire with a refusal (`Unsupported`, `InvalidData`, `Other`; never not-found, a dropped connection, or a timeout) means
  the server can't list streams: the share switches to opening by name for good and re-reads that batch
  (`note_listing_batch`). Without it, the density never sees an answer and such a server would read no tags at all.
- **More sessions or deeper windows don't help** past four (measured to 12 sessions, eight chunks in flight).
- **No skip filter.** `EaSize` in the listing is 0 for tagged files on a QNAP (both listing classes), so nothing in the
  listing says a file is untagged. A per-share calibration would need smb2 to expose `ea_size`.
- Pinned by `xattrs_integration_test.rs` (`smb_integration_a_tag_sweep_*`) and `tag_pool::tests`; the bench takes
  `CMDR_TAG_POOL_SIZE` and `--inflight N`.

## Xattrs on copies

`copy_xattrs.rs`. A direct-SMB copy keeps a file's and a folder's Finder tags, comments, custom icons (FinderInfo), and
resource forks, both ways, on a share with named streams, as the streams macOS's own client stores them in (smb2's xattr
mapping: `AFP_AfpInfo`, `AFP_Resource`, and each other xattr under its own name with `:` as `U+F022`). So Finder through
a mount of the same share sees what Cmdr wrote, and the other way round. On a share without streams the copy lands and
the loss note names them. The contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the
source's metadata".

- **Caps per share**: `metadata_caps()` is `NAMED_STREAM_CAPS` (`METADATA_CAPS` plus `XATTRS` stored, reported, and kept
  on folders) only when the connect probe found `supports_named_streams` (`learn_xattr_support`). A backend-wide claim
  would lie on a plain Samba.
- **Source: the listing rides the read's own frame.** The engine tells the open what the copy will ask
  (`Volume::open_read_stream_for_copy`, `cmdr_fs::metadata::MetadataAsk`), and `XattrAsk::of` turns it into a listing
  only for a share with streams and a copy that asks about xattrs: smb2's `read_file_compound_sized_with_streams`
  (CREATE + READ + QUERY_INFO + CLOSE) or `download_with_streams` (CREATE + QUERY_INFO). A file listing none costs no
  round trip more (pinned `(1, 4)` against today's `(1, 3)`); a file with some costs one, its values read overlapped
  (`Tree::get_xattrs`, `(2, 7)` for one tag). Values only for a destination that keeps them; for one that can't, the
  names alone go to `metadata_outline` for the loss note (❌ never to `metadata`, where an empty value would be written
  as a real one). A read that isn't a copy's, and a file behind a DFS link, lists nothing.
- **Destination: on the staged temp (a small upload has its final name already), before the dates.**
  `write_from_stream_impl` asks the stream for `XATTRS` on a share that has them and `put_copied_xattrs` writes them
  overlapped (`set_xattrs_on_new_file`, one round trip for small ones, no existence probe: the copy just made the file).
  The one-frame path writes them after its CLOSE and before the path stamp; the streaming path beside the still-open
  writer and before `stamp_writer`. Gotcha/Why: a stream write moves the file's `LastWriteTime` on `streams_xattr`, so
  anything after the dates would undo them. A refusal (a value past the server's limit, a name that isn't UTF-8, a path
  behind a DFS link) is `Refused` in the write's report, a counted loss; only the session ending fails the write, as
  `stamp_taken` does.
- **Folders** through `apply_metadata` after their subtree lands: the xattrs through smb2's `set_xattr` (which checks
  the folder is still there), then the dates and flags in one frame. `folder_metadata` reads a source folder's with a
  listing and one overlapped read.
- **Copychunk moves no streams**, so a copy inside the share carries them itself: the listing runs beside the source's
  open and stat (no round trip of its own), then a tagged file pays one to read them and one to write them on the open
  copy, before its dates. Pinned by `smb_integration_a_server_side_copy_carries_the_streams_copychunk_leaves_behind`.
- **Evidence** (verified on `smb-consumer-fruit`, Samba 4.20.6 with `catia fruit streams_xattr`, 2026-11-03, smb2 0.40.0
  and `copy_xattrs_integration_test.rs`): a stream opens beside a `FileWriter` holding the file with `ShareAccess(0)`;
  the writer's own date stamp outlasts the stream writes; the landing rename keeps every stream, one-frame and streamed
  alike; a delete takes them with the file, so both rollbacks leave nothing behind
  (`smb_xattrs_test.rs::smb_integration_a_rollback_takes_back_tagged_copies_on_the_share`). A plain Samba answers the
  compounded listing with the default stream alone, so a read there reads "none". The fixture's file system keeps all of
  a file's xattrs in one 4 KiB block (`STATUS_DISK_FULL` past it): a large resource fork needs a real NAS.
- **On a QNAP** (verified on David's TS-464, QuTS hero, Samba 4.20 with `catia fruit qnap_macea streams_depot`,
  2026-11-03, smb2's `nas_a_copy_keeps_its_xattrs_and_a_deleted_temp_leaves_its_fork_file` and a one-off probe through
  `SmbVolume`): tags, a comment, FinderInfo, a 300 KiB resource fork, and a plain xattr round-trip byte for byte, and
  the landing rename keeps them. The resource fork lives in a visible `._<name>` file (`fruit:resource = file`), and the
  share's recycle bin turns a delete into a move that leaves it behind, through macOS's own client too. So every delete
  takes its `._` file along, a staging temp's included: § "AppleDouble sidecars".
- **Cost** (`examples/copy_xattrs_bench.rs`, `docs/notes/smb-copy-xattrs-bench-2026-11-03.md`): big-file reads and
  writes unchanged within noise; a plain small file's read with the listing costs about 20–40 µs more of the server's
  time on loopback (8–18% of a 0.2 ms read) and 0.3–0.4 ms on the QNAP over the LAN (+5–7% of a 6 ms read, one at a
  time); a tagged file's read about 0.25 ms more and its write 0.5–1.4 ms more on loopback.
- **Not verified**: a Synology, and Finder showing the tags through a mount (the byte-level match is smb2's proof).
- **The Finder-mounted share keeps them on its own path** (the native chunked arm through `smbfs`; on the guest fixture,
  which has no `vfs_fruit`, as `._` sidecars, and a resource fork is lost:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § "Local copies stage").

## AppleDouble sidecars

`apple_double.rs`. A QNAP keeps a file's resource fork in a visible `._<name>` (`vfs_fruit` with
`fruit:resource = file`), and its recycle bin (`recycle bin = yes`) turns a delete into a move that leaves the `._` file
behind, through macOS's own client and Finder too (`~/projects-git/vdavid/smb2/docs/notes/named-streams-and-xattrs.md`,
seen over SSH on 2026-11-03). So after `delete_impl` (and a failed write's `delete_partial`) takes `<name>`, the volume
deletes `._<name>` beside it when that file's first four bytes are AppleDouble's magic `00 05 16 07`; a person's own
`._notes` stays.

- **Cheap**: nothing goes out on a share without named streams, behind a DFS link, or before the share has shown a
  sidecar: `Sidecars::seen` flips on a listing or stat naming a `._` entry (`read_listing`, `get_metadata_impl`) or a
  copy writing `com.apple.ResourceFork` (`put_copied_xattrs`, `apply_xattrs_by_path`). Then each delete sends ONE probe
  after it, `read_file_compound_sized` of 4 KiB (CREATE+READ+CLOSE, `NotFound` the usual answer; a bigger file reads its
  head through a `FileReader`), and the delete only when the magic matches. Pinned `(1, 3)` before and `(2, 6)` after by
  `apple_double_integration_test.rs`. Decision/Why sequential and not beside the delete: an open of `._<name>` racing
  the delete could stand in the way of a server that unlinks the sidecar itself (`vfs_fruit` without a recycle bin).
- **A share without streams keeps its `._` files.** There they're Finder's own AppleDouble (smbfs writes xattrs that
  way), which a copy never reads, so a move off the share would lose them for good. On a share with streams a copy
  carries the fork as the `AFP_Resource` stream (§ "Xattrs on copies"), so the sidecar is a duplicate once the file is
  gone.
- **A walk's own delete of a taken sidecar is done.** A folder delete lists `._a` beside `a`; if `a` goes first, the
  walk's delete of `._a` would answer `NotFound`, which the volume walker reads as a failure on a first try
  (`crates/cmdr-operations/src/delete/DETAILS.md` § "Waiting out a dropped share"). So a taken sidecar is remembered
  (FIFO, 4,096, `Sidecars::take_back`) BEFORE its delete goes out, and one later `NotFound` for exactly that path
  answers `Ok`. A batch (`delete_files`) already reads `NotFound` as done.
- **Best-effort**: a probe that can't read logs at debug, a sidecar that won't delete at warn, and neither fails the
  user's delete. A taken sidecar patches its folder's listing with its own `Deleted`.
- **Folders** too: `._Folder` beside a deleted folder goes the same way.
- **Rename and move within the share**: the server takes the sidecar along (verified on the QNAP by smb2, 2026-11-03),
  so Cmdr does nothing there. A move OFF the share is a copy plus a delete of the source, so the delete takes it.
- **Trash**: SMB has no trash (`trash_dir_for_path` answers `None`), so a direct-SMB "trash" is a delete. A Finder mount
  trashes through macOS, which moves the sidecar itself.
- **Undo and the recycle bin**: a delete isn't rollbackable, and the sidecar isn't journaled; the deleted file's own
  journal row is unchanged. A rollback that deletes a copy Cmdr made takes its server-made sidecar too, and an undone
  move off the share writes the fork back as a stream, which the server stores as a fresh `._` file. On a QNAP the
  sidecar's delete is a move into `@Recycle` beside its file, so restoring both there restores the fork (by design of
  the recycle bin; not verified).
- **Not verified on the QNAP itself**: the fixture is the guest share playing one (visible `._` files plus a forced
  `stores_xattrs`), since `smb-consumer-fruit` vetoes `._` names (`fruit:veto_appledouble`'s default).

## Carrying an upload on

**Decision**: a streamed write into a staging temp (`.cmdr-tmp-*`) takes smb2's `FileWriter::flush_checkpoint` every
`CHECKPOINT_EVERY` (64 MiB) and reports the checkpoint's offset as `StreamWriteProgress::continues_from`, so
`SmbVolume::continues_writes` says yes and the engine carries an upload on after a long outage rather than sending it
again (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Carrying a file on after a long outage"). Code:
`src/volume/checkpointed_write.rs`; `write_stream.rs` hands its streaming path to it.

**Why a checkpoint, not the count.** `FileWriter::bytes_written` adds WRITEs up as they're answered, out of order, so it
isn't a contiguous prefix, and an answered WRITE isn't durable until a FLUSH: a NAS that reboots can come back with a
hole. A checkpoint is a drained window plus a FLUSH, so every byte before it is on the server's disk. The progress bar
still shows the live count; only the carry-on point is the checkpoint.

**A FLUSH says it's waiting.** Before each checkpoint and before the closing `finish()` (the same fsync), the loop sends
a report marked `as_flushing()`, so the engine puts the task in `FlushingDestination` and a slow one blames the
destination (ERR-Z3MBR: a NAS took 15–22 s per checkpoint, and the notice blamed nothing). It's a report, not a cancel
poll: its `ControlFlow` is ignored, and the per-chunk report after it polls.

**How:**

- **Kept as it's taken.** Each checkpoint goes into `SmbVolumeInner::write_checkpoints` by share path, so a write future
  the engine drops (the stall watchdog) still leaves one. A transport fault (a write, the FLUSH, the source, `finish`)
  closes the handle and keeps the temp; a source fault takes one more checkpoint first, since the share is up. Any other
  failure, and a cancel, deletes the temp and forgets its checkpoint, as before. A landed write, a delete of the path
  (`delete_impl`, which the engine's `abandon_attempt` reaches), and a fresh write to it forget it too.
- **❗ Proven before a byte goes out.** `continue_write_from_stream` takes the kept checkpoint (refusing an `at` past
  it; an earlier `at` is fine, every byte before it is flushed), stats the temp, and requires the same `FileIdentity`
  AND the creation time read at the temp's first checkpoint, then opens it with smb2's `resume_file_writer`, which
  checks identity and length again. The rest streams through the same loop, checkpointing as it goes, and smb2's
  `finish` cuts what the failed write left past the last byte.
- **Why the creation time too.** `FileIdentity` is the volume serial plus the server's index number, which on Samba is
  the inode, and a filesystem hands an inode out again (ext4 does at once). A temp deleted and recreated at its name
  could wear the old identity and pass smb2's check with someone else's bytes; it can't wear the old birth. Pinned by
  the "reborn" cell, which fails with the check removed.
- **Falls back, never splices.** A refusal (no checkpoint, past it, gone, replaced, reborn, shorter, `ResumeRefused`,
  any server error) answers `NotSupported`, and the engine deletes the temp and runs the file from its first byte. A
  transport fault before the reopen answers puts the checkpoint back for the next try.
- **Bytes the dead session still had on their way** can land after the continuation's: they're the same source version
  (the engine proved it) at the same offsets, so they rewrite identical bytes, and none sits past the file's end.
- **Out of scope**: the one-frame compound path (a temp up to `max_write`, 8 MiB on Samba once the uplink is measured)
  has nothing to carry on; a temp behind a DFS link fails the stat on the share's own tree, so it never checkpoints; a
  server that won't identify the file never checkpoints either. An in-place rewrite of the temp that keeps its identity,
  birth, and length is undetectable short of reading it back; nothing but Cmdr writes a `.cmdr-tmp-*` name.

**What a checkpoint costs** (verified on the Docker guest share, Samba 4.23.8 on Alpine over overlayfs, macOS 27.0.1
loopback, debug build, `smb_integration_checkpoint_cost` with 256 MiB × 5 rounds interleaved, two runs, 2026-11-11):
with none 867–975 MB/s; every 1 MiB 301–340 MB/s (+2.0–2.3 ms per checkpoint); every 4 MiB 739–762 MB/s (+0.8–1.2 ms);
every 16 MiB 961–1,084 MB/s; every 64 MiB 1,243–1,259 MB/s. From 16 MiB up the checkpointed write was FASTER than the
unflushed one: the FLUSH keeps the server's dirty data bounded instead of leaving it all to the last `finish`. So a
checkpoint costs about 2 ms of loopback time, a LAN adds about one round trip to that, and at 64 MiB that's well under 1
% even at gigabit speed (64 MiB is about 0.6 s there). 64 MiB keeps what an outage sends again to at most 64 MiB plus a
window; smaller buys little and costs more round trips on a slow link.

**On a real NAS** (verified on David's QNAP TS-464, ksmbd, ZFS raidz1 of HDDs, over Wi-Fi at about 61 MB/s, 1 GiB × 5
rounds interleaved, release build, three runs, 2026-12-04): a checkpoint costs about 8–10 ms, the same on a
`sync=standard` dataset (a real intent-log commit) as on `sync=disabled` (a no-op FLUSH), so the drained window is most
of it. Every 64 MiB costs 0.5–0.8 % of throughput, every 16 MiB 3–4 %, every 256 MiB nothing measurable; no speed-up
like the fixture's. That's why 64 MiB stays. Numbers, method, and a `sync=disabled` caveat (the FLUSH is a lie there, so
a NAS crash can undo a checkpoint): `docs/notes/smb-upload-checkpoint-interval-2026-12-04.md`.

**smb2 gaps worth closing upstream** (not blocking): `FileWriter` could hand out the CREATE response's creation time
beside `identity()`, saving the stat at the first checkpoint, and `WriteCheckpoint` / `resume_file_writer` could carry
and check it, so the reborn-inode case is closed inside smb2 for every consumer.

## Server-side copy (copychunk)

`write_at.rs` implements `Volume::write_at_offset` with smb2's writer opened at an offset (`create_file_writer_at`,
`FileOpenIf`, no truncation), the second half of a remote zip add: copychunk copies the archive, then only the tail is
written over it (`crates/cmdr-operations/src/archive_edit/DETAILS.md` § "Remote edit: the lean commit"). A DFS link
answers `NotSupported`, so the caller uploads whole. Pinned on the Docker fixture by
`copy_test.rs::smb_integration_copy_then_write_at_an_offset_rebuilds_the_file`.

`copy.rs` implements `Volume::copy_within` and `copy_on_server` with `FSCTL_SRV_COPYCHUNK`, so duplicating a file inside
one share, or between two shares of one server, sends no file bytes over the link. A move between shares rides it too
(SMB can't rename across shares, so the engine copies, then deletes). The engine-side contract (staging, fallback,
cancel): `crates/cmdr-fs/DETAILS.md` § "Server-side work".

- **Which sources qualify** (`SmbVolume::server_copy_peer`, the one test `may_copy_on_server_from` and `copy_on_server`
  both ask, shaped like S3's `same_account_peer`): this share through any mount root (one `SmbVolumeInner`), or another
  `SmbVolume` whose params name the same server, port, and account (case-insensitive). Same server because the copy
  names the source's share on the destination's session; same account because it reads with that session's rights. The
  sync gate reads the params with `try_read` (a credential refresh holding one answers "ask"); `copy_on_server`
  re-checks under the lock (`signs_in_like`).
- **Both ends ride the DESTINATION's session.** The resume key is valid only in the session that requested it (MS-SMB2
  §3.3.5.15.6), so a sibling share's source opens on a tree that session connects to the source's share
  (`Tree::connect`, public in smb2, so no smb2 change was needed), ❌ never on the source volume's own sessions. On the
  transfer session the tree is kept on the `Member` (`sibling_trees.rs`: one TREE_CONNECT per share per session, gone
  with the member, forgotten after a failed copy); on the main-session fallback it's connected for the one copy and
  disconnected after. The same share name (case-insensitive) uses the destination's own tree.
- **Errors about the source** go through `handle_copy_result_about` / `handle_smb_result_about`: the loss lands on the
  destination's session (the one the call rode), the payload names the file under the SOURCE's mount. ❌ Never the
  source volume's funnel: its generations count other sessions, and a coinciding number would mark the wrong one lost.
- **A server that refuses across shares** streams: a sibling TREE_CONNECT that fails without ending the session, or
  `ACCESS_DENIED` on the resume key or a chunk across shares (`handle_copychunk_result`), answers `NotSupported`. Inside
  one share `ACCESS_DENIED` stays `PermissionDenied`.

- **Shape**: `stat` and the source open in one round trip (the dates come from the stat), then the resume key, then the
  destination open, then 16 MiB slices (`COPY_SLICE_BYTES`, one copychunk request at smb2's opening limits) through
  `Tree::server_side_copy_range`, then the dates and Hidden on the copy's own handle before it closes (as `stamp_writer`
  does). ❌ Never smb2's whole-file `server_side_copy_file`: one call has no progress and no place to stop.
- **Cancel and pause**: `copy_on_server` asks `ServerCopyProgress::checkpoint` before each slice (a pause parks there,
  holding both handles; a session lost meanwhile fails the copy, and the engine streams the file instead) and `advanced`
  after it. `copy_within` wraps its bare callback as `ProgressOnly`, with no pause. Any failure or cancel closes the
  handle and deletes the partial before answering.
- **A server without copychunk refuses the resume key** (`NOT_SUPPORTED`, `INVALID_DEVICE_REQUEST`, smb2's
  `ErrorKind::Unsupported`), before `to` is touched. `handle_copy_result_about` maps that to `NotSupported`, the
  engine's "stream it", ❌ never an `IoError`. `map_smb_error` keeps `Unsupported` as `IoError` for every other
  operation.
- **The destination is created or truncated**, per the trait: smb2's public read-write open (`open_file_readwrite`,
  `FileOpenIf`) keeps what's there, so a non-empty one is emptied in place first (an empty `write_file_compound`, which
  keeps the file's identity) and reopened. The engine's fresh staging temp never pays that.
- **A FLUSH before the close**, after the dates, as a streamed write's `finish()` has it: a server answers a copychunk
  from its cache, and `flush_writes` answers `OnTheDrive`, on which a move between two shares deletes its original. A
  refused one fails the copy and takes the partial with it. smb2's `flush_handle` is crate-private, so `copy.rs` sends
  the request itself. Pinned against `MemorySmbServer`, which knows what was flushed.
- **Evidence** (verified on the Docker guest share, Samba 4.20.6, 2026-10-14): `copy_test.rs` pins byte-for-byte across
  slices, one progress report and one checkpoint per slice, cancel and a stopped checkpoint leaving nothing, a longer
  destination truncated, an empty file, both dates kept, and the shared `copy_within` handshake. No fixture lacks
  copychunk, so the fallback is pinned by the refusal mapping's unit cells, plus the engine's
  `strategy_server_side_copy_tests.rs` fallback cell with a double. The QNAP answer is unverified.
- **Evidence across shares** (verified on the Docker `smb-consumer-50shares` container, Samba 4.23.8, `share_01` to
  `share_02` over one connection, 2026-12-02): Samba copies across shares of one session. `copy_across_shares_test.rs`
  pins a 33 MB copy byte-for-byte with under 512 KB on both volumes' wires (`testing::wire_bytes`), the same on the
  main-session fallback, one kept sibling tree across three files, cancel at a checkpoint leaving nothing, and the
  fallback: a share the session can't connect (`share_99`) answering `NotSupported` with the destination untouched. The
  engine's `crates/cmdr-operations/tests/backend_suites/smb_cross_share_test.rs` pins a folder MOVE between two shares
  through the real engine with only control frames on the wire. Whether a QNAP allows copychunk across shares is
  unverified; a refusal streams.

## Copy concurrency and the credit window

Every SMB2 request spends credits from a budget the server grants (smb2 steers toward a ~512-credit window), and the
charge follows the size of the RESPONSE the request asks for, one credit per 64 KB. Credits and in-flight bytes are
therefore the same quantity seen twice, which decides both halves of how a copy is sized. The incident that established
all of this, with the log extract and the arithmetic: `docs/notes/smb-credit-stall-2026-09-01.md`.

**The hinted read asks for the file's size, never `max_read`.** `open_read_stream_with_hint` takes the compound
fast-path (CREATE+READ+CLOSE in one frame) for any hint that fits the connection's `quick_read_limit()`, and drives
`Tree::read_file_compound_sized(conn, path, size)`. The unsized `read_file_compound` asks for `max_read` whatever the
file weighs, which is what stalled a 300 GB copy of 4 MB files: 130 credits each, three of them in a 512-credit window,
seven of ten copy slots parked. The scan pool's prefetch (`scan_pool.rs::open_read_stream_for_scan_impl`) reads the same
way, for the same reason.

`expected_size` is a HARD bound, not a hint: smb2 compares the server's authoritative size (it rides the same compound
frame, in the CREATE response) against the length asked for and refuses with `ErrorKind::TooLarge` rather than hand back
a prefix. That splits the two size-drift arms in the fast path cleanly, and both are load-bearing. A file that GREW
since the scan comes back `TooLarge` and falls through to streaming, which serves it whole; one that SHRANK comes back
short of the hint (`data.len() != size`) and falls through the same way. Neither ever hands the copy a prefix under the
file's final name. ❌ Never "simplify" either arm away, and never call the unsized `read_file_compound` from a path that
knows the size: an 8 MB request against a 4 MB file is both the over-charge and a guard that can't fire.

**A window too small to carry ONE compound frame: every fast path sizes to the credit ceiling.** A server granting a
small window (embedded NAS firmware, a router's USB share, Samba built with a low `smb2 max credits`) paired with a
LARGE `max_read` / `max_write` can leave a 5 MiB file's 83-credit chain unfundable (a small `max_read` is safe, since
`read_file_compound_sized` clamps to it). Both reference servers grant 513. smb2 (0.24.4+) learns the server's window
ceiling once it declines to grow it (`Connection::credit_ceiling`), refuses a request wider than that at once with
`Error::CreditStarvation` before anything reaches the wire, and sizes everything it picks the size of to half the
ceiling. So each fast path here decides up front and keeps a reactive arm for the ceiling arriving or shrinking between
the check and the send:

- **The foreground read**: `quick_read_limit()` counts the ceiling, so an unfundable hinted read streams from the start.
  The `CreditStarvation` arm in `open_read_stream_with_hint` catches the race. A server that stopped granting altogether
  starves the stream too, which then reports it, so the arm can't hide a dead server.
- **The scan pool's prefetch** (up to `max_read`, on purpose) matches `CreditStarvation` and falls through to
  main-session streaming, like a file too big for one READ, instead of skipping the photo as unreadable.
- **The write**: `write_is_single_shot` answers on smb2's `quick_write_limit()`, which never exceeds
  `compound_write_limit()`, so the transfer stages a write the window can't fund, and the `FileWriter` streams it in
  chunks the window carries. `write_and_land` takes the frame up to `max_write`, the most any promise could have
  covered, and streams the drained bytes onto the temp if smb2 refuses it. `write_from_stream` branches on
  `write_stream::one_frame_write_limit`: a `.cmdr-tmp-*` dest follows today's limit (and streams if the frame is
  refused), a real name keeps `max_write`, and a refused frame there fails the write with nothing at the name. ❌ Never
  let a refused frame to a non-scratch name fall back to streaming: a cut in its many round trips leaves a partial.
- **The drained buffer must be exactly the promised size, or nothing is opened** (`source_broke_its_length`). A source
  still growing (a log, a recording, a download finishing) is refused the moment it outruns `Known(size)`, before any
  CREATE and without buffering the rest; one that came up short is refused after the drain. Before this, a buffer that
  outgrew one frame fell through to the multi-round-trip streaming writer AT THE REAL NAME, so a drop or a quit in those
  round trips left a truncated file wearing the user's filename (#520). So the only drained buffer that ever streams is
  a `.cmdr-tmp-*` temp's, after a `CreditStarvation`. The copy engine already holds its streams to their length
  (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source is held to its declared length"); this guard is
  the backend's own, for every other caller. Pinned by
  `smb_integration_a_single_shot_source_that_breaks_its_length_creates_nothing` against `smb-consumer-maxreadsize`.
- Pinned by the `credit_cap_proxy.rs` cells in `wire_shape_integration_test.rs` (hinted read, staged write, refused
  final-name write in both `WriteMode`s, refused frame to a taken name, `CreateNew` temp streaming without clobbering,
  prefetch), which cap the guest fixture's window at 64 credits. smb2 pins the same against a real 64-credit Samba (its
  `smb-smallcredits` fixture).
- ❌ Don't retry `CreditStarvation` generically: it reports `is_retryable() == true` and classifies as
  `ErrorKind::TimedOut`, though an unfundable request never succeeds.

**`max_concurrent_ops` is clamped by what the window can carry.** The answer is
`min(setting, credit_capacity_for(512 KB))`, floored at 1 and never raised above what the user chose.
`Connection::credit_capacity_for` is sync but the connection lives behind an async mutex, so `transfer_lease` stores the
figure in `SmbVolumeInner::credit_copy_capacity` on its way through (every read and write passes there, measuring the
session it rides), `clone_session` too while no transfer session is up, and the sync method reads the atomic; `0` means
nothing has measured it yet and the setting stands.

`credit_capacity_for` divides the smaller of smb2's `CREDIT_TARGET` (512) and the server's known credit ceiling by the
request's charge. On a generous server (both reference servers grant 513, and Samba's default maximum is 8,192) the
ceiling is never seen, the answer is 51 (an 8 MB `max_read`) to 170 (a 64 KB one), and `min(setting, capacity)` is the
setting for every `network.smbConcurrency` value (1..=32). It binds only on a small-window server: 64 credits carry six
512 KB copies at once. ❌ Don't tune `REPRESENTATIVE_COPY_REQUEST_BYTES` to make it bite on generous servers: a value
small enough to bind there would throttle them on a guess.

The 512 KB question is the judgement call in it. There's no per-file knowledge at that seam, and the risk isn't
symmetric: because charge and in-flight bytes are the same quantity, extra slots beyond what the window carries only
park until a peer finishes (the wire is already full), while too FEW slots leave the window half empty and cost real
throughput no retry gets back. So the figure has to sit at or below the typical copy request, not at the worst one:
`max_read` would answer three or four slots and throttle a queue of 4 MB files the window carries seven of. One
pipelined streaming READ (smb2 chunks a download at ~512 KB) is the smallest request a copy slot actually sends, so the
cap stays clear of a healthy session and bites only where it must, on a server whose whole window can't carry the slots
the setting asks for. Per-file sizing would be the accurate answer, and it belongs at the read, not here: it would need
the transfer driver to budget slots by size rather than by count.

Only the transfer driver reads `max_concurrent_ops` (`crates/cmdr-operations/src/transfer/volume/copy.rs`), so this
clamp never slows a listing, a stat, or the watcher; those share the same window and are better off for the headroom.

## Junctions and symlinks

A Windows share holds junctions (`mklink /J`, relocated game libraries, Dropbox folders, build caches) and symlinks; a
Samba share can serve a Unix symlink. Each NAMES another place, so anything that walks through one acts on its target: a
delete that descended into a junction deleted the target's files, a folder tree outside the selection (#516).

- **A link is `is_link()`, never the `REPARSE_POINT` bit.** `mapping.rs` sets `FileEntry.is_symlink` from smb2's
  `DirectoryEntry::is_link` (listings) and `FileInfo::is_link` (`get_metadata`, through `file_info_to_file_entry`): the
  tag's name-surrogate bit, so mount points, symlinks, and any other link. Deduplicated files and OneDrive or
  cloud-files placeholders carry the reparse bit too, and they're real files and folders: as a "link", a delete would
  refuse their folder and a copy would skip its contents. Pinned by `mapping_test.rs`.
- **A link keeps the `is_directory` its listing gives it**, like a local symlink to a folder (`cmdr-local`'s
  `reading.rs`), so a pane opens it as a folder, while every walk that asks `EntryKind` (delete, the index's
  `index_walk`, a rename's tally, a merge's dir-vs-dir test) treats it as one leaf. `BackendKind::Smb` is in
  `has_symlinks`, so a delete's top-level probe asks `entry_kind`. A cross-volume COPY materializes a link, the same
  stance it takes on every backend (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Symlinks are opaque to a move").
- **Every delete is smb2's `delete_link`**: `delete_impl` and a forced rename's `clear_rename_destination`. It opens the
  reparse point itself with no file-or-directory condition, so ONE frame takes a file, an empty folder, or a link AS the
  link (a junction is a folder on Windows, a Samba symlink a file), and refuses a non-empty folder as the trait
  promises. A cross-volume move off the share sweeps its sources through the same `Volume::delete`. Pinned by
  `wire_shape_integration_test.rs`'s delete cell (one frame for a file and a folder; the old file-then-folder pair cost
  a folder two) and `links_integration_test.rs`.

**What smb2 0.34 changed under each call site.** `delete_file`, `delete_directory`, `rename`, `stat` (and siblings), and
`set_times` open the link itself (`FILE_OPEN_REPARSE_POINT`), where 0.33 and earlier opened its target. Audited
2026-10-20:

- `rename_impl` (both arms) renames the link, never the target folder it used to move on Windows. Right as is.
- `set_basic_info_impl` and `write_stream.rs`'s by-path stamp date the link itself, the `lutimes` stance; Cmdr's own
  writes are never links. `stamping.rs` stamps an open handle, unaffected.
- `get_metadata`, `is_directory`, and the copy scans' top-level stats (`scan.rs`) decide how a SELECTED item is read, so
  they go through `links.rs::stat_through_link`: a link the stat calls a non-directory is opened through, as a folder or
  else as a file, and takes its target's kind and size (its dates stay the link's), while `is_symlink` still comes from
  the tag. So a selected link copies the way every cross-volume copy treats one, materializing its target, as a local
  link does (`crates/cmdr-operations/src/transfer/volume/copy_selected_link_tests.rs`). Up to two extra round trips, for
  such a link only. Pinned by `links_integration_test.rs`.
- `presence`, `attributes_impl`, the rename's `either_end_is_a_directory`, and `copy_on_server`'s date stat describe the
  link itself. On Windows a junction or `mklink /D` link keeps its `DIRECTORY` attribute, so nothing that asks "folder?"
  changes. `spelling.rs`'s probe only asks whether a prefix opens, which a link does.
- `write_stream.rs` and `copy.rs` delete only a partial they wrote, never a link.

**Samba** (verified on 4.23.8, the fixtures' `alpine:3.24`, by `links_integration_test.rs` on smb2 0.34.0, 2026-10-20;
4.20.6 and 4.23.10 by
[smb2's Samba note](https://github.com/vdavid/smb2/blob/main/docs/notes/samba-symlinks-and-reparse-points.md), same
date):

- **Listings never mark a Unix symlink**, on any version: it lists as what it points to. A delete of a FOLDER that held
  a symlink to another folder in the share descended it and deleted the target's files (#613). So
  `BackendKind::Smb.listings_mark_links()` is `false`, and the volume delete walk asks `entry_kind` of every listed
  folder before descending it (`crates/cmdr-operations/src/delete/DETAILS.md` § "A link is a leaf"). SMB's `entry_kind`
  is a bare `stat` (`query.rs::entry_kind_impl`), ❌ never `stat_through_link`: one compound frame per folder, link or
  not, where following a link would add two, and beside it the questions a Samba needs more (§ "Which servers name a
  link"). Every merge that reads a listing (a same-volume move's rename-merge, a copy onto the share) marks such links
  first (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Symlinks are opaque to a move"); the move's source sweep
  and `remove_tree` already asked `entry_kind` of every folder.
- **4.23 honors `FILE_OPEN_REPARSE_POINT`**: a `stat` reports the link (`ReparseTag::SYMLINK`), so a SELECTED symlink is
  a leaf and deleting it removes the link alone. That stat calls every symlink a non-directory sized by its link text
  (six bytes for `-> target`), so a copy streamed a selected folder symlink as a file and its READ failed with
  `STATUS_INVALID_DEVICE_REQUEST`; `stat_through_link` resolves it to its target.
- **4.20 ignores the flag**: a stat follows the link, and deleting a link deletes its target, whatever the client sends.
  What removes something there asks about each path first (below).

### Which servers name a link

`Volume::tells_links_apart` (`link_sense.rs`) says whether this server can, once per session, in a few round trips.
Measured with links to a folder elsewhere, a folder beside, a folder above, and a file, on real servers in containers
(2026-12-23, `link_servers_integration_test.rs`). "Set" is the empty `FSCTL_SET_REPARSE_POINT` below:

| Samba                    | `stat` names a link | Its name is  | A delete or rename acts on | Set              | `LinkSense`   |
| ------------------------ | ------------------- | ------------ | -------------------------- | ---------------- | ------------- |
| 4.22.3, 4.23.8           | yes                 | the link's   | the link                   | `ACCESS_DENIED`  | `Stat`        |
| 4.21.4                   | no                  | the target's | **the target**             | `ACCESS_DENIED`  | `StatAndName` |
| 4.20.4                   | no                  | the target's | **the target**             | buffer size      | `PerhapsName` |
| 4.18.9, 4.19.5           | no                  | the link's   | the link                   | buffer size      | `PerhapsName` |
| 4.12.2, 4.15.13, 4.16.10 | no                  | the link's   | the link                   | no reparse point | `Place`       |
| any, with `wide links`   | **no**              | the link's   | the link                   | as above         | as above      |

- ❗ **`wide links = yes` hides every link again**, on 4.23 too: smbd resolves them below everything a client can ask,
  so a stat, the name, and `FSCTL_GET_REPARSE_POINT` all answer for a folder. Nothing on the wire says that a share has
  it. NAS boxes offer it as "allow symbolic links between shared folders", so a share that has links often does.
- **Where a folder sits gives a link away anyway, on every version and with `wide links`**: a listing opens with `.` and
  `..`, with their file ids, and a link's `..` is the folder above its target. So `entry_kind` asks for those two rows
  beside the stat (`dot_ids`, one frame, 220 bytes) and compares `..` with the id of the folder it was listed in, which
  is kept from that folder's own question, for five seconds: a folder moved away and replaced leaves its old id behind,
  and a link into it from the new one then has the right `..`. ❗ Ask for `*`: from 4.20 on, `..` as a pattern finds
  nothing.
- **A link to a folder BESIDE it has the right `..`.** Inside a picked folder it costs nothing, since both go. Picked
  itself, it's the one its target would go for, so `Volume::undecided_folder` lists the folder it sits in and looks for
  a second folder with its id; where neither is named as the link (`FolderTwins`), the person is asked, with both names.
  ❗ Only where a folder is among the picked items (asked one by one, up to 256): a listing costs what the folder holds,
  so a few photos picked out of a big folder would wait for all of its rows, twice. ❗ Picked under both names it goes
  either way, but not for a synchronize, which deletes by path (`FoldersGo::InPart`): what goes under one name is gone
  under the other, where it may be meant to stay.
- **That's enough from 4.18 on** (`LinkSense::tells`): 4.18 to 4.20 name fewer links than later versions, but the place
  gives every one away except a link to a folder beside it, and `undecided_folder` finds that one. So a plain folder
  there goes without a question (#2439). A QNAP answers the same (QTS's Samba 4.20.0 with `wide links`, 2026-12-24).
- **What nothing gives away, and nobody is asked about**: a picked link to a folder beside it that the share keeps out
  of listings (`veto files`), with `wide links` on any version, and on 4.18 and 4.19 without. Going through it takes
  that folder's files.
- **What never counts as telling**: Samba before 4.18, and a server nobody measured. An operation there asks the person.
  The same questions are asked all the same, so what the person agreed to rarely costs a file.
- **`PerhapsName` and `StatAndName` act on a link's target**: `del link.txt` removed the target FILE, `rename` moved the
  target folder away, and deleting a link to an empty folder removed that folder (4.20.4 and 4.21.4, any client that
  opens by path). So there `delete` and `rename` ask about their own path first (`refuse_acting_through`), files too,
  one more round trip each, and refuse a link with `LinkActsOnTarget`, whose words say that only the server can change
  it. ❗ The OS's mount has no such door: deleting a link to a file there takes the file it leads to (seen through
  `smbclient` and GVFS on 4.20.4, 4.21.4, 4.22.3, and 4.23.8, which only name a link to a client that asks for it).
- ❗ **A forced rename (`ReplaceIfExists`) onto a link goes through it on 4.22 and later**, though a plain rename and a
  delete of the link act on the link (4.23.8, 2026-12-24, Cmdr over a mounted share). 4.18.9 replaces the link, and 4.21
  is refused by `refuse_acting_through`. The write engine asks first (`crates/cmdr-operations/DETAILS.md` § "Links a
  share hides").
- **macOS's own mount acts through a link, and worse for a file landing on one** (macOS 27.2, 4.20.6, 4.21.4, and
  4.23.8, no `wide links`, 2026-12-24): a delete takes the target file, a rename takes the target away, and a rename
  onto the link's name lands on the target. On a share that keeps attributes as named streams
  (`vfs objects = fruit streams_xattr`), the OS's `com.apple.provenance` attribute, written to
  `file.txt:com.apple.provenance`, then replaces the file's CONTENT, since Samba drops a stream's name behind a link.
  4.18.9, 4.19.9, and every version with `wide links` act on the link itself.
- **The same slip gives a link away, with no connection of ours**: reading an attribute nobody set answers with the
  target's content for a link to a file (`ERANGE` where it doesn't fit the buffer), `EINVAL` for one to a folder, and
  `ENOATTR` for anything that's no link, an item below a linked folder included. `gives_away_a_link`
  (`crates/cmdr-fs/src/dir_read/hidden_loops/`) asks that way, and the write engine leaves such a link alone
  (`crates/cmdr-operations/DETAILS.md` § "Links a share hides"). ❗ Only with a buffer: asking for the length alone says
  `ENOATTR` for a link too. One small read, 1 to 10 ms over loopback, whatever the file's size.
  - ❗ **Any answer with a length is a link**, whatever size the mount shows: that one can be stale (a target emptied a
    moment ago). And only a top of the share that ANSWERS as a link clears the item: a top the person may not read
    answers `EACCES`, and the link was missed for it (4.20.6 to 4.25.4, 2026-12-24).
  - **It says nothing** on a share without named streams, where macOS keeps attributes in `._` files (Samba's own
    default), though the mount acts through links there on 4.20 and later all the same. Nothing else does either (macOS
    27.2.1 against 4.18.11, 4.20.6, 4.21.9, 4.22.10, and 4.25.4, 2026-12-24): the file ids in a listing and a stat are
    the client's own, made from the PATH, so a link and its target never share one; and the link count, size, blocks,
    mode, flags, parent id, `..`, `F_GETPATH`, and `readlink` are what a plain item's are.
  - **Nor for a target the person may not read**: a link to one and a plain unreadable file both answer `EACCES`.
  - **No false alarms were found**: folders on vfat, exfat, and tmpfs disks inside a share, 250-byte and mangled names,
    empty and locked files, and `fruit` with its defaults all answer `ENOATTR`.
- ❗ **A named stream never goes to a link** (`refuse_a_stream_behind`), over the direct connection on 4.23 and later
  too, which act on the link itself in every other call: the stream's name is dropped there as well, so a Finder tag put
  on a link REPLACED the content of the file it leads to, and taking one off DELETED that file, or an empty folder
  (4.20.6 to 4.25.4, 2026-12-24). On 4.18, 4.19, and with `wide links` the stream is the target's, and nothing is lost.
- ❗ **Through macOS' mount every change does that**, a `chmod` or a new date among them: the OS writes
  `com.apple.provenance` along with it (4.22.10, 2026-12-24).
- **No version is on the wire**, so the server's age is read off what it does. The requests are
  `FSCTL_SET_REPARSE_POINT` and `FSCTL_DELETE_REPARSE_POINT` with no data, on a handle to the share's own folder that
  may only read attributes: newer Samba checks the handle's access first, older ones the request. Neither can change
  anything either way.
- **`FILE_SUPPORTS_REPARSE_POINTS`** in the file system's attributes means Windows, whose stat names links (from the
  spec, not run against a Windows server). Every Samba measured leaves it unset, with `vfs objects = offline` too.
- **What was learned holds for one session.** A server can come back from a restart as another Samba. Where the new one
  names fewer links, `entry_kind` refuses to call anything a folder while somebody may still work on the old answer
  (`LinkSenseCell::broke_its_word`), until `tells_links_apart` is asked anew. The gap: an operation paused across such a
  swap while another one asks.
- **Any other answer reads as `Nothing`**: a server nobody measured, or one without file ids, gets the person asked, ❌
  never a guess that it can.
- **Cost**: 1,000 folders one after another over loopback took 1.2 to 1.6 s (debug build, 2026-12-23), a stat and the
  two rows side by side.

To measure a version, serve a folder `/share` from a container (`guest ok`, `read only = no`, and once more with
`wide links = yes` and `unix extensions = no`), and run the ignored cells with `SMB_LINK_SERVERS=4420/pub,4420/wide`
(host port and share name). Ubuntu's own images carry 4.15, 4.19, 4.20, and 4.22, and `crazymax/samba` the rest.

**Windows** follows MS-SMB2 § 2.2.13 and MS-FSCC § 2.1.2.1 (spec-based, not run against a Windows server, 2026-10-20).
No fixture serves a junction.

## Decisions

**Decision**: `SmbVolume::to_smb_path` returns `Result<String, VolumeError>` and refuses a path outside the mount root
**Why**: it turns a path the frontend sent into the share-relative string that goes on the wire, and every way of
GUESSING an answer for an out-of-root path put a real request at a real, wrong place. It compared the root as a raw
STRING, so with root `/Volumes/testshare` a path under the sibling mount `/Volumes/testshare-1/x` stripped to `-1/x` — a
legal filename on the share, which the server would happily create or delete. Anything that matched neither fell through
to "strip the leading slash", so `/Users/me/notes.txt` went out as the share-relative `Users/me/notes.txt`. Matching
whole path COMPONENTS (`Path::strip_prefix`) kills the first, and `VolumeError::NotFound` for the rest kills the second:
a path that isn't on this volume genuinely isn't found there, and the caller surfaces that instead of acting elsewhere.
`presence` maps the error to `Absent` (the honest answer to the question it was asked; a refusal or a session that won't
clone is `Unknown`, `mapping.rs::stat_presence`), and the post-mutation listing-cache patches go through
`display_path_for`, which returns an `Option` so a write that already succeeded is never reported as failed because its
parent path didn't convert. The Docker integration tests address the fixture share the same way production does, through
`volume::testing::share_path` (and, app-side, `smb_index_scan_test::unique_base`), so a test path is either relative or
absolute under `TEST_MOUNT_ROOT`; ❌ never a bare `format!("/{name}")`, which reads as a real absolute path somewhere
else entirely.

**Decision**: every body and helper takes `&AppPath`, and paths are read by their own `/`-separated text, ❌ never
`std::path`. **Why**: on Windows `Path` calls `/Volumes/x/a` relative, splits a Finder-saved `a\b` at the `\`, and reads
a `C:` name as a drive, so a share path went to the wrong place there. What each piece does:

- `to_smb_path` is `smb_path_of` over the app path's text: the root aliases (`""`, `.`, `/`), relative text under the
  anchor as spelled (a row-spelled value can still be relative), and an absolute path's names below the mount root
  matched by whole components (`//` and `.` names don't count), the rest trimmed as `Components::as_path` trims it. Byte
  for byte `Path::strip_prefix`'s answer on macOS and Linux (a differential harness compared 5,075,828 cases with none
  differing, 2026-11-21); the relative and alias pins in `paths_test.rs` go through `smb_path_of` directly.
- A drive-rooted mount (Windows' mapped drive, `Z:/`) reads a drive-led path (`Z:/x`, `z:`) as absolute, its letter
  matched without case, and refuses another drive or a drive-relative `Z:x`. Only for such a mount, so a POSIX mount's
  reading is unchanged. Without it the pane's `Z:/` went to the server as a share path (real-Windows check, 2026-12-08:
  "Path not found: Z://Z:/"). At the share's UNC root a drive-led path is `NotFound` too, for the same reason (#1905).
  `to_display_path` joins with one `/` after a root that ends in its own.
- `to_smb_path` reads an app path through SMB's own alphabet (`smb_spelling_of`, UTF-16 units) and `app_path_of` builds
  names through its inverse (`app_name_of`), `crates/cmdr-fs/DETAILS.md` § "App paths" (#1310): a name listed with an
  escape-range code point or an unpaired surrogate reaches the server as listed, and a byte escape (a Linux name that
  isn't UTF-8 joined onto a share) is `InvalidName`. `smb_path_of` takes LISTED text (the scan's re-list of a row's
  display path passes that straight in).
- A listing row's `path` keeps `to_display_path`'s text (the mount root as the OS spells it), so panes see the same
  bytes as before. The listing-cache patches are typed: `display_path_for` / `app_path_of` join the share path's names
  onto the mount root by the app path's own join (empty and `.` names drop, a `..` is no patch), the name is the row's
  text (`paths::row_name`, `patching`'s rule), and the listing host takes the app path as is. The watcher's paths are
  app paths too (`watcher::to_display_path`: the mount root crossed once, then the app path's own join name by name, so
  a `\` in an SMB name stays one name on Windows).
- The copy-scan walk reports to its `ScanBoundary` under typed caller paths joined by `ListedFolder`, the shared walk's
  rule, crossing nothing; a listed name that isn't one plain name fails it as `InvalidName`.
- The mount root is a native OS mount point (`MountAnchor.mount_path`), held as a `MountRoot` (the native path plus its
  app spelling from `AppPathBuf::from_native_row`, made once) and answered by `root()`; the watcher reads it at the same
  door (`watcher::to_display_path`). What still bridges: `rerooted` (the registry promotes between native mount points,
  and a POSIX fixture root has no Windows spelling for `to_native`: it goes when the registry speaks app paths) and
  `testing`'s `std::path` forms the app's suites call (`hash_volume_file`, `cleanup_test_prefix`; tests here use
  `testing::app_at` and `hash_volume_file`). The UNC root fold the plan names (`strip_volume_prefix`) waits for Windows
  direct sessions, which don't exist yet: on Windows a mapped drive stays on the OS mount.

**Decision**: `map_smb_error` maps `ErrorKind::InvalidName` to its own `VolumeError::InvalidName`, never the `IoError`
catch-all **Why**: `STATUS_OBJECT_NAME_INVALID` means the server refused the NAME, so it never looked for the file and
the identical request can only fail the identical way. As an `IoError` it inherited the wrong behavior: the dialog would
have offered "couldn't copy the file" plus a Retry button instead of the one thing that works (rename it). The typed
variant carries end to end: `friendly_error::kinds::invalid_name` on the listing path (`NeedsAction`, ❌ no retry hint)
and `WriteOperationError::InvalidName` on the write path, which names the failing file so a 5,000-item transfer says
WHICH one to rename. smb2 ≥ 0.18 maps the characters SMB2 forbids outright (`"`, `*`, `:`, `<`, `>`, `?`, `\`, `|`,
control characters, trailing space or period) into the Unicode private-use area, so those copy through fine
(`forbidden_chars_integration_test.rs`); what still reaches this arm is a reserved Windows device name (`CON`, `NUL`,
`LPT1`), a name past the server's own length limit, or a character its filesystem can't store. The status is also in
smb2's table now, so the technical-details line reads `STATUS_OBJECT_NAME_INVALID` rather than bare `0xC0000033`.

**Decision**: `SmbVolume::supports_local_fs_access()` returns `false`, but `paths_are_os_visible()` answers for the
mount **Why**: `SmbVolume` handles listing updates via `notify_mutation` using its own smb2 `get_metadata`. A
`std::fs`-based synthetic diff path (`emit_synthetic_entry_diff`) would be redundant and would go through the slow OS
mount. Returning `false` skips it. But "Cmdr shouldn't use `std::fs` here" is a different claim from "no other app can
open these paths": the sneaky mount keeps the share at `mount_path` and every path this volume hands out is an absolute
path under it. The macOS drag-out path needs the second answer, so it reads `paths_are_os_visible()`. While it read the
first one, a drag out of an SMB pane published `NSFilePromiseProvider` items with an empty pasteboard, which Finder
accepts and every other drop target (browser upload widget, mail composer, editor) rejects — so dragging NAS files into
an email did nothing while the same drag from Finder's mount worked. ❌ Don't collapse the two flags: five write/caching
call sites read `supports_local_fs_access()` as "is this remote?", where `false` stays the honest answer.
`paths_are_os_visible()` is `true` only while the mount is actually there — see § "Re-rooting a share" for how the
registry tells the volume otherwise.

**Decision**: the main session is one `Mutex<Option<MainSession>>` (`SmbClient` + `Arc<Tree>`), held only to clone
**Why**: `smb2::Connection` is `Clone` (cheap `Arc::clone`, all clones multiplex frames over one SMB session) and the
tree is an `Arc`, so `clone_session` locks just long enough to clone both out, then drives `Tree::download` /
`Tree::read_file_compound` / `Tree::write_file_compound` on the clones with no lock held. N concurrent copies on one
`SmbVolume` pipeline N operations over the single session instead of queuing on the mutex. The streaming-write path uses
the same clone-and-release shape (see the `write_from_stream` Decision below), so the mutex is never held across I/O.
The client and the tree share ONE lock because a tree only works on the connection it was connected on: they used to sit
behind two, `clone_session` read the tree before it locked the client, and a reconnect landing between the two handed
out the old tree with the new connection. smb2 0.30 refuses that pair with `HandleInvalidated`, which classifies as
`ConnectionLost`, so the volume read a healthy session as dead and reconnected again. Pinned by
`smb_integration_a_session_swapped_mid_clone_is_handed_out_whole`.

**Decision**: `SmbVolume::local_path()` returns `None` **Why**: `local_path()` is checked in `volume/copy.rs` to decide
whether to use native OS copy APIs. If SmbVolume returned `Some(mount_path)`, copies would go through the slow OS mount,
which is exactly what we're trying to avoid. `root()` still returns the mount path for frontend path resolution.

**Decision**: SmbVolume background watcher runs on a dedicated smb2 session, not a clone of the volume's main connection
**Why**: smb2 0.10 made `Watcher` `'static` (owns a `Connection` clone), so technically the watcher could share the
volume's session via `clone_session`. Empirically it can't: stacking the watcher's CHANGE_NOTIFY long-polls on the same
TCP session as heavy concurrent writes wedges Samba — `smb_integration_concurrent_streaming_writes_no_deadlock` hangs
against `smb-consumer-maxreadsize` (64 KB max read/write, 8 concurrent writers, 200 × 1 MB files). The dedicated session
keeps the watcher's traffic out of the writers' way at the cost of a separate TCP+auth. What we _do_ keep from the new
API: the watcher is `'static` (no borrow on the watcher task's `client`), and the pipelining (one CHANGE_NOTIFY
pre-issued so events during consumer processing don't fall in a re-arm gap). Stat calls for new/modified files still go
through the share's own `get_metadata` at its active root, reached by a `SelfHandle` (the main session, never the
watcher's), so the cmdr-side `notify_mutation` cache patch from our own writes lands first regardless.

**Decision**: A change batch's follow-up stats run together (`WATCHER_STAT_CONCURRENCY`, 8), answered in event order
**Why**: a busy QNAP holds a single `stat` for up to 6 s while its session stays healthy, and asked one after another
that one stall delayed every later change in the batch by the same 6 s. `process_event_batch_with` queues every stat the
batch needs up front and drains them through `buffered`, which yields in queue order, so the listing hears the changes
exactly as before (a removal keeps its place between two slow additions). ❗ The queue mirrors the emit loop (same map,
same order, one `stat_for` per `needs_stat` event whose path is under the anchor); change one and change the other.
Pinned by `watcher/stat_concurrency_test.rs`.

**Decision**: A batch's stats that find nothing log ONE line per batch (`StatMisses`: the count and the first path), ❌
never one per file, and `get_metadata`'s input echo is `trace`. **Why**: a copy onto the share stages each file on a
`.cmdr-tmp-*` name and renames it in, so most `Added`/`Modified` events name a temp that's gone by its stat. Per file,
one NAS copy wrote 10,895 "couldn't stat" lines plus 19,665 `get_metadata` echoes (about 14 MB of a 17 MB log) in six
minutes, and rotated the copy's own lines out of ERR-BGEKC's bundle. Batches debounce at 200 ms, so a copy now costs a
few lines a second at most. Pinned by `watcher/stat_misses_test.rs`.

**Decision**: Watcher task is not stored on `SmbVolume`, only the cancel sender is **Why**: The spawned task owns its
own `Watcher` and `SmbClient`. Storing them on the struct alongside the cancel sender would just duplicate ownership
without buying anything — `watcher.next_events()` is `&mut self`, so the task is the only thing that can drive it
anyway. The `watcher_cancel: Mutex<Option<oneshot::Sender<()>>>` on the struct provides clean shutdown.

**Decision**: Watcher doesn't reconnect itself; on death it KICKS the one reconnect path **Why**: When `next_events`
errors with anything but `NOTIFY_ENUM_DIR`, the watcher's task returns. It must NOT run its own reconnect-with-backoff
loop: two state machines tracking the same "is the session alive" question diverge — the watcher's internal retries
would swallow real disconnections the FE reconnect manager surfaces. So the watcher still owns no reconnect logic; it
just calls `spawn_watcher_death_reconnect(volume_id)`, which drives `do_attempt_reconnect` (the single source of truth)
on a bounded backoff. One reconnect path, one source of truth — now triggered on watcher death too, not only by the next
hot-path op / FE backoff tick. See § "Backend-autonomous reconnect and index resume" for why the kick marks the volume
`Disconnected` first.

**Decision**: we run `smb2`'s deadline and keepalive defaults unchanged (the handshake aside, below), and read none of
them as a liveness verdict **Why**: every wait a request can make is bounded by the crate, so Cmdr needs no timeout
layer of its own. A frame gets 20 s to reach the socket (`Error::SendTimeout`); once out, the server gets 30 s of
SILENCE (not elapsed time — every interim `STATUS_PENDING` restarts the clock, so a multi-minute write to a loaded NAS
is never cut off), stretched to 6× that on a connection an ECHO probe has just proven alive. A breach tears the
connection down, which is why `retry.rs` sees a typed `DeviceDisconnected` / `ConnectionTimeout` instead of a hang. The
ECHO keepalive (5 s, on by default) only probes when the wire has gone quiet with work outstanding, so a busy transfer
pays nothing for it. ❌ **A missed probe is NOT evidence of death** and nothing here may treat it as such: a QNAP TS-464
drops probes precisely while it writes (measured 2026-08-02: 1 of 3 dropped under write load, 0 of 3 idle). The crate
agrees — its only death verdict, `Error::ServerUnresponsive`, needs a request to burn its whole deadline AND the
connection to have put nothing at all on the wire meanwhile, the bytes of a response still arriving counted as they land
(0.23.0+). Since 0.45.2 a probe still in line behind our own data counts for nothing while that data keeps leaving, and
the log line of a session given up on says what the verdict rested on (`SmbVolumeInner::why_unresponsive`): a probe
unanswered with nothing left to send points at the server or the network, one stuck behind unsent megabytes at a server
that may only be busy.

**The handshake is the one place we pick a number** (`connection::HANDSHAKE_RESPONSE_TIMEOUT`, 10 s, via
`connect_volume_client`, used by `build_session` and the watcher's session). smb2 bounds NEGOTIATE only through
`ClientConfig::response_timeout` (0.29.0+; before that a server that accepts TCP and never answers, like a NAS whose
`smbd` is still starting or a middlebox swallowing the frame, held `build_session` and its `reconnect_lock` forever:
`#406`, verified on 0.28.0 against a silent loopback listener, 2026-10-14). That knob is per connection, so we set 10 s
for NEGOTIATE and SESSION_SETUP, then restore smb2's 30 s default before TreeConnect and everything after.

- **Why 10 s**: both are answered from the server's memory, so 10 s is generous for a slow or busy NAS; a spun-down disk
  is woken by TreeConnect or the first CREATE, which keep the full 30 s. A give-up that was too eager costs one retry
  against a server that's warm by then.
- **Why it has to be under 15 s**: the transfer's outage wait drops any attempt past `OutagePolicy::attempt_timeout` (15
  s). With the TCP connect at 10 s and NEGOTIATE at 10 s, a dead host and a silent server each end the attempt on their
  own with a typed error, so the outer bound is a safety net (a slow TCP accept followed by silence can still reach it).
  A test in `connection.rs` pins the 10 s under that 15 s.
- **What it closes**: the frontend's reconnect tick and the watcher-death loop both go through `do_attempt_reconnect`,
  which had no outer bound of its own. Its worst case is now bounded (TCP 10 s, NEGOTIATE and each SESSION_SETUP leg 10
  s of silence, TreeConnect 30 s), so `reconnect_lock` can no longer be held forever. Pinned by `connection.rs`'s
  `a_volume_connect_to_a_silent_server_gives_up_at_the_handshake_deadline`.
- The one-shot probes (`try_list_shares_*`, `try_open_share`) pass their caller's `timeout` as the response deadline, so
  every step there ends in a typed `Error::Timeout`, under the caller's own outer bound.

`SmbVolume::connection_liveness()` reads the `ServerUnresponsive` verdict as pollable state (`Connection::liveness()`),
before any request has paid for it, off a handle swapped in lockstep with the client (`src/volume/liveness.rs`, which
owns the mapping), for the connection a transfer rides (§ "The transfer session"). What the transfer watchdog does with
it: `crates/cmdr-operations/src/transfer/DETAILS.md` § "The watchdog ACTS".

**The numbers stay as they are, and the case for widening them is closed.** The base deadline no longer has to be sized
for the slowest healthy case, because the ECHO stretch already covers a connection that is alive but busy; and a breach
that does land reaches the per-file retry as a typed transport fault (`VolumeError::transport_fault`), so a retry on a
rebuilt session absorbs it as a blip rather than a failed file. Nothing measured says the defaults hurt.

**Read `sent_age` before drawing any conclusion from a stall.** `None` means the request never reached the wire, so the
server has not been asked yet and none of the deadlines above are even running; a `Some` age is the only number that
says how long the server has actually been silent.

**Silence measured across a frozen Cmdr is discounted, not counted** (`smb2` 0.18.1+). Every clock in the crate measures
wall time, so a stretch where this process was not scheduled at all — a laptop sleep, an App Nap, a machine starved by a
parallel build — used to read as the server going quiet, and the reconnect that followed was against a NAS that had been
answering the whole time (2026-08-08: three freezes of 62 s, 175 s, and 355 s in twelve minutes). The crate now
recognizes the gap from its own loop cadence and shifts every liveness clock forward by it. Two consequences for Cmdr:
an `SmbVolume` reconnect after a wake is now evidence about the _network_, not about the sleep, and
`MetricsSnapshot::scheduling_stalls` (surfaced through `commands/smb_diagnostics.rs`) is the counter that says whether
the app stopped running. ❌ Don't add a Cmdr-side sleep/wake hook for this — the crate handles any stall from any cause,
and a hook would only cover the one macOS reports.

**Decision**: the watcher's dedicated session is probed like any other, and a watcher death stays cheap **Why**:
CHANGE_NOTIFY is exempt from the request deadline by design (it waits for an event that may never come), so that
connection is bounded by connection-wide silence instead — which is the only thing that lets a watcher on a dead session
ever find out, and it's what feeds `spawn_watcher_death_reconnect`. The cost of a false one is small by construction:
the kick marks the volume `Disconnected` and rebuilds the session, while an in-flight transfer holds its own
`Arc<Tree>` + `Connection` clone and runs on. ⚠️ Unverified: whether a NAS busy enough to drop 6 consecutive probes (30
s of total silence on that session) can trigger this during a large copy. It has not been observed; if watcher deaths
ever cluster with heavy transfers, that is the mechanism to suspect, and the fix is `Connection::set_response_timeout`
on the watcher's session alone.

**Decision**: Watcher debounces 200ms per batch, `FullRefresh` above 50 events per directory **Why**: Prevents 1000
individual stat calls when 1000 files are copied. The 200ms window collects events that arrive in rapid succession. The
50-event threshold for `FullRefresh` avoids O(n) stat calls for bulk operations.

**Decision**: `write_from_stream` uses a cloned `Connection` + `Arc<Tree>` (owned `FileWriter`) **Why**: `FileWriter`
owns its `Connection` (cheap `Arc::clone`) and `Arc<Tree>` rather than borrowing `&'a mut Connection`.
`write_from_stream` calls `clone_session` once up front and drives both the compound fast-path AND the streaming
fallback on the same owned `Connection` clone. The client mutex is held only for the few microseconds of
`clone_session()`, never across I/O. **Don't switch back to a borrowed `FileWriter<'a>` that holds the client mutex
across the upload**: that shape deadlocks under sustained concurrent pressure (the two-phase brief-clone-then-long-hold
pattern is the QNAP deadlock reproducer). The regression is pinned by
`smb_integration_concurrent_streaming_writes_no_deadlock`. The architectural property we get from owned `FileWriter`: N
concurrent streaming writes on one `SmbVolume` pipeline N WRITE chains over a single SMB session, multiplexed by
`MessageId` in smb2's receiver task. No external locking, no mutex contention on the hot copy path.

**Decision**: `write_from_stream` ERROR paths delete the partial file, mirroring the cancel branch **Why**: Once the
streaming `FileWriter` is open and bytes have streamed into it, an early error (mid-stream source-read error,
`write_chunk` failure, `finish` failure, the compound-fallback writer's `write_chunk`/`finish`) would otherwise leave a
half-written file at the user's intended destination name — corrupt bytes presented as a real file (violates AGENTS.md
principle #4). The cancel branch already cleaned up (`writer.abort()` + best-effort `delete_file` on a fresh cloned
session); every owned-writer error site now does the same. **`abort()` before delete is load-bearing**: dropping a
`FileWriter` without `finish()`/`abort()` leaks the SMB handle (smb2's `FileWriter::Drop` only logs, never sends CLOSE),
so a fresh-session `delete_file` (CREATE-with-delete-on-close) hits a sharing violation against the still-open handle
and the partial lingers. So: `write_chunk`/source-read errors `writer.abort().await` first (writer still owned), then
`delete_partial()`. `finish()` consumes the writer, so on its failure the handle is already gone — best-effort
`delete_partial()` only. The one-frame path has rules of its own (§ "Small writes"). The original error always
propagates (never `Cancelled`); cleanup is best-effort and never masks it. Pinned by
`smb_integration_write_from_stream_source_error_deletes_partial` (source errors after the first chunk; asserts the
propagated `IoError` and that no file remains at the destination). Don't refactor the owned-writer error sites into a
post-block catch-all that loses the writer — you'd lose the `abort()` and the delete would no-op against the leaked
handle.

**Decision**: `SmbVolume` overrides `scan_for_copy_batch` to pipeline per-path stats over a single SMB session **Why**:
A naive scan phase that loops `scan_for_copy` per top-level source costs N sequential RTTs before the copy phase can
start. For a 100-file copy over a ~60 ms Tailscale link that's ~5 s of serial stats. The override takes one
`clone_session`, clones its `smb2::Connection` per path (cheap `Arc::clone`, all clones multiplex over the same SMB
session), then drives `tree.stat(&mut conn, path)` on each clone inside a `FuturesUnordered`. Empty root paths skip the
stat. Single-path batches fall through to `scan_recursive` so one-file drag-drops don't pay the batch machinery cost. ⚠️
A single DIRECTORY path takes that same branch and walks its whole subtree: a batch of one is not a stat. A caller that
only wants "what is this path?" stats it directly (the model:
`apps/desktop/src-tauri/src/commands/file_system/volume_copy.rs`'s `stat_source_paths`, one `get_metadata` per top-level
path). Directories found during the stat phase recurse sequentially afterward; parallel directory recursion is a future
enhancement. Measured 6.5× wall-clock win at 100 × 10 KB: 6.11 s → 947 ms. See `docs/notes/phase4-rtt-investigation.md`
for the wire trace. **Oracle layered on top**: before the pipelined-stat block runs, every input path's parent is
checked against the fresh-listing oracle (`host.listings().authoritative_listing(volume_id, parent)`). Oracle-served
paths get their size + `is_directory` from the cached `FileEntry` and are removed from the leftover set; only the
leftover paths go through the pipelined stat. Decision is per-parent: one batch can mix oracle-served and pipelined-stat
paths, and if every path resolves via the oracle the stat pipeline is skipped entirely.

**Decision**: `SmbVolume` has a compound fast-path in `open_read_stream_with_hint` for files up to the connection's
`quick_read_limit()` (`read_stream::fits_one_compound_read`) and in `write_from_stream` for files that fit one compound
frame (`write_stream::fits_one_compound_write`) **Why**: The streaming open+read+close sequence costs 3 RTTs per file.
For small files (typical 10 KB copies on a NAS) that dominates wall-clock at high-latency links (~60 ms RTT → ~180
ms/file just for protocol overhead, not data). `smb2` already exposes `Tree::read_file_compound` (CREATE+READ+CLOSE in a
single compound frame = 1 RTT) and `Tree::write_file_compound` (CREATE+WRITE+FLUSH in one frame, then CLOSE = 2 RTTs),
with `write_file_compound_exclusive` (`FileCreate`) for `WriteMode::CreateNew`, the same pair as `create_file_writer` /
`create_file_writer_exclusive` on the streaming path, so every branch of `write_from_stream` (the frame, a staging
temp's streamed fallback, a too-big write) honors the mode (why the mode matters: § "Small writes"). The copy pipeline
feeds per-file size hints from the pre-copy scan; when the size is known and fits the threshold, we take the compound
path. The read side stops at what the link moves in 250 ms (smb2's `quick_read_limit`: one 512 KiB chunk until a
download of two or more chunks has measured the link, then `rate × 250 ms`, capped at `max_read_size`; the rate expires
after 30 s and a reconnect clears it), because a bigger compound READ carries the whole file with no progress, queued
ahead of every listing on the connection (cmdr-reports#15: 23 s for 8 MiB at 375 KB/s), while `Tree::download` streams
it through an adaptive read-ahead. Under the limit, the compound saves the stream's CREATE round trip. The rate is the
link's capacity (timed from READ answers that queued behind each other), not the last download's pace, so on a fast link
the limit rises well past what a small window's pace would give; it still errs low. The 250 ms is a fixed budget for how
long a listing may wait behind one frame, deliberately apart from the read-ahead window's own headroom, which smb2
learns per connection (30–500 ms) and which shrinks to tens of milliseconds on a quiet LAN, where a cut-off tied to it
would stream small files at an extra round trip or two each. The arithmetic stays in smb2. The numbers sit on
`fits_one_compound_read`. The scan pool's prefetch keeps `max_read_size` on purpose (§ "SMB scan-connection pool", the
reads bullet). Falls back cleanly to the streaming reader/writer when the hint is missing or the file is too big. Small
compound reads return a `Vec<u8>` wrapped as a single-chunk `InlineReadStream` so the consumer API stays shaped the
same. See `docs/notes/phase4-rtt-investigation.md` for the measurement. The write side stops at the same 250 ms, the
other way round: smb2's `quick_write_limit` (one 512 KiB upload chunk until an upload of two or more WRITEs has measured
the uplink's capacity, then `rate × 250 ms`, capped at `compound_write_limit`, the upload rate kept apart from the
download one because home links are asymmetric), since one compound WRITE carries the whole file up the link with
nothing else moving: at 375 KB/s a `stat` waited 23 s behind an 8 MiB upload and 1.5 s behind a streamed one
([smb2's upload benchmark](https://github.com/vdavid/smb2/blob/main/benchmarks/read-ahead/results/adaptive-uploads.md),
smb2 0.25.0, 2026-09-23). The numbers sit on `fits_one_compound_write`. The compound write is two round trips on every
server: smb2 ends the chain on the FLUSH and closes separately, because a server may fail an op that goes async
mid-chain (MS-SMB2 § 3.3.5.2.7; Windows answers `STATUS_INTERNAL_ERROR`), and Samba 4.4–4.17 (bug 15172, common in NAS
firmware) then crashes its `smbd` and resets the connection (smb2 0.31.1, reproduced on Samba 4.15.13, 2026-10-19; a
user's NAS dropped six times in 30 minutes on it). The data is flushed when the call returns, and a refused FLUSH is an
error. The WRITE side's condition is also a promise: `write_is_single_shot` answers with `fits_one_compound_write` on
that limit, and the fast path takes the frame for every size such an answer could cover (`one_frame_write_limit`: a
staging temp takes today's limit, a real name keeps `max_write`, because the limit moves with every upload and expires
after 30 s). What the transfer layer does with it: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Small
uploads".

**Decision**: `one_frame_small_writes` stays off (smb2 0.45.0's option, off by default, on `ClientConfig` and
`Connection`) **Why**: it puts the CLOSE in the small write's frame too, one round trip instead of two, which leaves the
FLUSH mid-chain, exactly what the paragraph above says some servers can't take: Samba 4.4 through 4.15 (and early 4.16.x
and 4.17.x) drops the connection within a file or two, and Windows refuses the write with the file already created. smb2
offers it for a server you know, and people connect Cmdr to any NAS. (smb2 0.45.0's `ClientConfig` docs, 2026-12-23.)
`encryption.rs::nothing_turns_on_one_frame_small_writes` scans for it, because no fixture would notice.

**Decision**: a streamed read (`open_smb_download_stream`) ends the consumer's stream at its last byte, before the
CLOSE's answer **Why**: smb2's `FileDownload::next_chunk` puts the CLOSE on the wire before it hands out the last chunk,
and only the call after it waits for the answer. Waiting for that `None` before dropping `chunk_tx` cost every streamed
file one round trip (+200 ms: 4 MiB about 830 → 630 ms). The producer breaks on `bytes_received() == total_size`, drops
`chunk_tx`, then collects the CLOSE's answer, logging an error at debug and feeding a dead connection to the volume's
state. A file that shrank mid-download still ends on `None`, which smb2 sends its CLOSE for inline. Pinned by
`smb_integration_a_streamed_read_ends_before_the_close_is_answered` on the `slow` fixture. **Delete safety**: the read
rides the transfer session and a delete the main one, so nothing orders that CLOSE against the delete on the wire, and a
delete that overtakes it leaves the file delete-pending: still listed, its folder refusing removal, until the CLOSE
lands (`closing_reads.rs`, pinned by `smb_integration_a_file_deleted_right_after_its_read_is_gone_from_the_listing`). An
undo read such a folder as not empty and left it behind (#638, about 2 in 1,000 under 16 concurrent loops). So the read
registers its path before handing out the last byte, and `delete_impl` waits for that path alone, which keeps both this
round trip's saving and "a delete that returned means the file is gone" as far as our own reads go. Another client's
handle can still hold a deleted entry listed for a moment: with a second session listing a folder in a loop, 21 of 2,000
deletes of it were still listed right after and none 100 ms later (Samba 4.20.6, Docker guest share, 2026-11-01). It
clears by itself and no client can prevent it, so a suite on the shared fixture waits for a listing after a delete to
settle (`network_named_leaves_test_support.rs::names_settle_to`).

**Decision**: streaming-write progress reports the SERVER-CONFIRMED byte count (`FileWriter::bytes_written()`), never
the count handed to the pipeline **Why**: `write_chunk` returns as soon as a chunk's WRITEs are on the wire, inside
smb2's write-behind window, so accepted and acknowledged bytes differ by up to a full window per file (up to 4 MiB
adaptive; the fixed 32-WRITE window smb2 had before 0.25 made it far more), and by `concurrency x window` across an
operation. In ERR-9WZRR (a 10-wide copy of 66 MB files to a NAS over a 6.7 MB/s link) that was ~320 MiB of pre-credited
bytes: the bar ran ~48 s of wire time ahead, then flatlined while the queue drained, the ETA was built on bytes nothing
had committed, and the transfer watchdog read the flatline as "no byte movement for 20s" on a healthy copy. `finish()`
drains the window and returns the confirmed total, so the loop reports the acknowledged count per chunk and one final
call credits the last window. The per-chunk call still happens even when the count hasn't moved, because it doubles as
the cancel poll.

❗ **Size any test that means to reach this path off `negotiated_max_write()`.** A payload that fits one compound write
silently takes the fast path instead, so the test passes without ever touching the pipelined loop it was written for.

The compound fast-path reports differently on purpose: it has no acknowledgement to report until the one frame returns,
so it reports bytes buffered during the source drain. That lie is bounded by `max_write_size`.

An unknown-length generated stream bypasses the compound drain. It feeds bounded chunks through the owned streaming
writer, reports `StreamLength::Unknown` with server-confirmed bytes, and succeeds only after `FileWriter::finish` has
drained, flushed, and closed the handle. Known-length decisions stay unchanged.

**Decision**: `rename(force = true)` is smb2's `rename_with(replace_if_exists)`, so SMB answers
`supports_atomic_replace_rename()` true **Why**: the server swaps the source in under the taken name in the same
SET_INFO that renames it (`ReplaceIfExists`, MS-FSCC § 2.4.42.2), so the old file is never removed in a step of its own
and a refusal leaves it intact. That's the promise a validated-file publisher needs to land generated output with one
force rename rather than the tracked aside/restore. It also costs one round trip where the stat-delete-rename it
replaced cost three (pinned on the wire by `smb_integration_a_forced_rename_replaces_the_file_in_one_frame`).

- **A directory at either end is the one fallback.** smb2 replaces only a file: Samba refuses a directory with
  `AlreadyExists`, Windows with `AccessDenied`. On either refusal `replacing_rename` stats both ends, and only when one
  is a directory does it clear the destination (`clear_rename_destination`: delete the file, or the empty directory) and
  rename plainly. That path isn't atomic and doesn't have to be: the capability promises a FILE. Any other refusal
  stands as it came, with the original untouched.
- ❌ **Never clear a destination that names the source under another case.** On a case-insensitive share the destination
  stat finds the SOURCE, and the delete-first force path deleted it before the rename, so a forced `report.txt` →
  `Report.txt` lost the file. The replacing rename handles a case-only change in place; `same_name_ignoring_case` keeps
  the fallback from ever reaching it. Pinned by `smb_integration_a_forced_case_only_rename_keeps_the_file` (red before:
  `NotFound` after the source was deleted).
- **A plain rename sends no stat first.** The server refuses a taken name itself (smb2 sends `ReplaceIfExists = false`,
  answered `STATUS_OBJECT_NAME_COLLISION`), so the wire is the no-clobber guarantee and a stat beside it bought nothing
  but a round trip and one bug: on a case-insensitive share it found the source under a case-only new name, so renaming
  `report.txt` to `Report.txt` in a pane was refused as taken. Pinned by
  `smb_integration_a_case_only_rename_isnt_refused_as_taken` (red before) and the shared no-clobber conformance cell.

**Gotcha/Why**: a test that means to exercise the streaming writer MUST size its file off `negotiated_max_write()`, not
a literal. The fixture Samba negotiates a `max_write` far above any round number you would reach for, so a "4 MiB,
surely multi-chunk" file takes the compound path and the test silently exercises nothing. Pinned by
`smb_integration_write_progress_reports_confirmed_bytes_not_queued_ones`, which asserts the acknowledged count STALLS
while the window fills (a strictly increasing sequence is the signature of counting queued bytes) and asserts
`write_is_single_shot` is false up front.

## Small writes

`small_write.rs` owns a file that fits one frame. **One frame isn't all or nothing**: a server that dies, is cut off, or
runs out of space inside it leaves an empty or short file. So:

**Decision**: the transfer engine's small upload goes to a `.cmdr-tmp-*` and gets its final name in the next frame
(`write_and_land_impl`, smb2's `write_file_then_rename`: CREATE+WRITE+FLUSH, then rename+CLOSE on the same handle).
**Why**: the name never holds part of the file, for the same two round trips as writing straight to it. The rename
doesn't replace. smb2 says how far it got, and each answer maps to one `LandedWrite`:

- **`BeforeRename`**: an error, with nothing at the final name. A `CreditStarvation` streams the drained bytes onto the
  temp (`OnTemp`).
- **`NameTaken`, `RenameRefused`**: `RenameRefused`, and the engine takes the temp away.
- **`RenameUnanswered`**: `CutOff`. The engine looks at both names.

**Dates and xattrs go on by path after the rename**, since the CLOSE that rides with it stamps the server's own dates
over any set earlier, and smb2 sends both frames in one call with no room for a step between them. A connection lost
there is `CutOff` too, and the engine puts them on again.

**Decision**: a folder that refuses the staging still gets its small files, at their final names (`write_unstaged`).
**Why**: a folder can let people add files and not rename or delete them (a drop folder). The CREATE is refused (a
rename needs DELETE access) or the rename is. Only an `ACCESS_DENIED` for one of those two counts (`refuses_staging`),
the name has to be free (`write_file_compound_exclusive`), and `StagingRefused` remembers the folder only once the
unstaged write worked: one nobody may write to refuses the same way and says nothing about staging. ❗ In such a folder
a cut can leave a short file at a real name, and nothing on the client's side can prevent it. So it's remembered per
folder, ❌ never per share, at the cost of one refused frame for each such folder: the folders beside it keep the
staging.

**Decision**: a failed new file is deleted by NAME only on `Leftover::Kept` (`settle_frame`). **Why**: smb2 takes the
file back through its own open handle, which shares nothing, so it can't hit anybody else's. After `Removed`, what's at
the name is someone else's; after `Unknown`, nobody can tell, so it stays, with a `warn!` and smb2's own words in the
error. `Kept` says the file is ours and still there. A write that may replace (`write_file_compound`) says nothing about
whose file is left, so nothing is deleted. A cut-short WRITE is `Error::ShortWrite` inside any of these;
`Error::InvalidData` is only ever a reply smb2 couldn't read. The STREAMED write needs none of it: an open `FileWriter`
is the proof that the file is ours, so its failures clean up whatever the error.

Pinned by `small_write_test.rs` (each `Leftover`, and the cost), `cut_short_write_integration_test.rs`,
`small_write_integration_test.rs`, and, through whole copies,
`crates/cmdr-operations/tests/backend_suites/smb_small_upload_test.rs`.

## What a `VolumeError` payload carries

`VolumeError::NotFound`, `PermissionDenied`, `AlreadyExists`, `IsADirectory`, `DeletePending`, and `FileInUse` (smb2's
`ErrorKind::SharingViolation`: `STATUS_SHARING_VIOLATION` or `STATUS_FILE_LOCK_CONFLICT`, a file open somewhere else,
cmdr-reports#110) are DEFINED to carry the PATH (`cmdr-fs/src/volume/types.rs`), and the transfer layer takes that
literally: `transfer_error.rs::map_volume_error` forwards the payload straight into `SourceNotFound { path }` /
`DestinationNotFound { path }`, which the frontend renders as the name of the file the user is missing.

So `mapping.rs::map_smb_error` takes the path it is mapping a failure for, and `session.rs::handle_smb_result` takes the
share-relative path beside its `op_name` and hands `map_smb_error` the display form. The server's own NTSTATUS wording
goes to the log line in `handle_smb_result`, never into the payload. The variants that carry a DIAGNOSTIC rather than a
path (`DeviceDisconnected`, `ConnectionTimeout`, `StorageFull`, `InvalidName`, `IoError`) still get `err.to_string()`:
that string is the technical-details text, not something the frontend reads a filename out of. An `IoError` from smb2's
`Io` (a local failure) also keeps the OS errno off the typed `io::Error` (`mapping.rs::local_errno`), ❌ never parsed
from the message.

- **Held to it by** `cmdr_fs::volume::conformance::assert_not_found_carries_the_path`, wired into
  `conformance_test.rs`'s `smb_integration_not_found_honors_the_shared_path_payload_contract` (Docker-gated like the
  rest of the lane), plus the payload assertions in `mapping_test.rs`.
- **Which path, for the two-path operations.** A `rename` refusal names the DESTINATION on `AlreadyExists` and the
  SOURCE on everything else, the same split `local_posix.rs::rename_error` makes. `get_space_info` is about the share,
  so it names the share root.

## A share that refuses the space query

The space poller asks `get_space_info` every 5 s for as long as a pane shows the share, so a server that refuses the
query refuses every poll, and the WARN `handle_smb_result` writes would land ~720 times an hour. `space_refusal.rs`
makes it one WARN per share, then DEBUG, until the share answers again (which re-arms it). A refusal is the typed
`smb2::Error::Protocol` (the server answered with an NTSTATUS), ❌ never the status's wording; a lost session or any
other failure keeps its WARN every time, and a lost session still goes through `note_error` either way.

- **What the person sees**: nothing breaks. The failed read maps to a `VolumeError`, the poller falls back to the mount
  table (`space_poller::fetch_space_for_path`, `None` for a share with no OS mount) and skips the tick, so the pane
  footer shows no free-space text and no usage bar. Listing, copying, and everything else on the share work as usual.
- **The case that found it**: a QNAP "portal folder" share is a Samba `msdfs root = yes` share, and smb2 before 0.43.1
  opened its root for the query with an empty name where a DFS share wants `host\share`. The server answered
  `STATUS_INVALID_PARAMETER` during the CREATE on every poll while listings and stats worked (verified on QNAP TS-464,
  QTS 5.2.9 build 20260514, smb2 CLI `df`, 2026-11-25). smb2 0.43.1 fixed the query; this keeps the next server that
  refuses it for its own reasons from flooding the log.

## Gotchas

**Gotcha**: Watcher filenames from SMB use backslashes; must normalize to forward slashes **Why**: SMB servers send
paths like `papers\new-file.txt`. The watcher normalizes these to `papers/new-file.txt` before extracting parent
directories and constructing display paths.

**Gotcha**: a guest session is asked for with the username `Guest`, ❌ never an empty (anonymous) one **Why**: some
servers accept the named `Guest` login but refuse an anonymous one (Windows with anonymous access restricted, some NAS
configurations), so switching would break guest access for real users, and nothing here can verify it against real
hardware. smb2 0.25.0 refused a guest session to any named login, `Guest` included, which failed every guest volume;
0.25.1 and later treat `Guest` (any ASCII case) as a guest login on purpose, like an empty name. ❌ So don't pin smb2 to
0.25.0.

**Gotcha**: a share name reaches the wire NFC, so `SmbConnectionParams` must be built with `new` **Why**: `new` runs the
NFC normalization; a struct literal filled from a raw `statfs` mount name carries macOS's NFD spelling straight to the
server, which answers `STATUS_BAD_NETWORK_NAME` for a share whose name has any composed character in it. The failure is
loud and immediate, which is the only reason this doesn't sit in `CLAUDE.md`.

**Gotcha**: a successful delete doesn't mean the name is free **Why**: smb2 deletes by opening with `FILE_SHARE_DELETE`
and setting the delete disposition, which succeeds while ANOTHER open still holds the file (another client, or macOS's
own mount of the same share). Until that handle closes, every CREATE on the name answers `STATUS_DELETE_PENDING`.
`get_metadata` waits that out across three tries (`DELETE_PENDING_BACKOFF`, 0.8 s) before reporting `DeletePending`,
because a move's destination probe used to end the whole move on it (cmdr-reports#17). Pinned by
`smb_integration_get_metadata_{waits_out_a_brief,reports_a}_delete_pending*`.

**Gotcha**: `specta` is pinned to the app's exact version, and a bump has to move both **Why**: `tauri-specta` collects
the app's commands transitively, so the `Type` impls this crate derives have to come from the SAME `specta` crate the
app links. Two `specta` nodes in one graph make them different traits, and the collection stops compiling.

## The suites

Which side each one lives on, and why: § "Which side a test lives on" above.

- **Server-free, colocated with the module each covers**: `mapping_test.rs` (`DirectoryEntry`→`FileEntry`,
  `FsInfo`→`SpaceInfo`, `smb2::Error`→`VolumeError`), `state_test.rs` (the binary state machine and how it widens),
  `paths_test.rs` (path translation both ways), `spelling_test.rs` (the foreign-path fold, match rule, and correction
  cache), `volume_impl_test.rs` (re-rooting and every capability flag), `reconnect_test.rs` (the reconnect early-exits,
  the transitions and the events they suppress, the watch-coverage gate, both retirement paths), `read_stream_test.rs`
  (the channel-backed read-stream consumer and the compound read's limit), `write_stream_test.rs` (the one-frame write's
  limit and the promise it makes), `small_write_test.rs` (§ "Small writes"), `scan_test.rs` (the progress ticker),
  `resume_test.rs` (when a held handle gets a try at the next session, and when it stops), `retirement_test.rs`,
  `watcher/archive_refresh_test.rs`, `switched_off_test.rs` and `same_share_test.rs` (against the in-memory server
  below), and the inline `mod tests` in `foreground_yield.rs` and `scan_pool.rs`. These run by default.
- `host_seam_test.rs` — the PACE of what this backend tells the listing seam, which no type can hold: one call per
  mutation, none per directory entry. Its server-free cells pin the addressing and that an un-stattable creation patches
  nothing; its Docker cell seeds a directory, walks it with a listing and a copy scan, and asserts
  `RecordingListings::change_count` doesn't move, which is what would catch a `notify_mutation` drifting into an entry
  loop. The rule and the instrument: `crates/cmdr-fs/src/volume/host/DETAILS.md`.
- `integration_test.rs` — what a share does with FILES against a real server: core CRUD, single-chunk streaming smoke,
  the copy and conflict scans, space info, and an anchored mount (`make_docker_volume_anchored`) listing, writing, and
  deleting inside its own directory rather than at the top of the share.
- `unicode_names_integration_test.rs` — names in both Unicode forms, seeded through a raw smb2 session so they sit on
  disk exactly as spelled: every operation on a listed NFD name inside an NFC directory (read, hinted read, scan, copy
  off and within the share, rename, delete, open), and the watcher reporting an outside change under the pane's own
  spelling of an accented directory (a 20 s delivery budget, because the fixture's `notifyd` lags under a shared lane:
  `docs/testing.md` § "Sanctioned slow-test exceptions"). Then the foreign-path resolve: an all-NFD path to an NFC file
  and to ERR-VETBX's mixed shape, a case-and-form-differing directory, look-alike twins refusing, a pane path carried
  over from the kernel mount, and a stale remembered correction healing (§ "Resolving a foreign path").
- `forbidden_chars_integration_test.rs` — names carrying the characters SMB2 forbids (`?`, `*`, `:`, `\`, trailing space
  or period, and so on), which the `unicode` fixture container seeds in the private-use bytes macOS smbfs writes: they
  list as the characters themselves with no private-use code point left, open and read (also through a directory whose
  own name carries one), and a name Cmdr writes round-trips.
- `apple_double_integration_test.rs` — a delete taking its AppleDouble sidecar along (§ "AppleDouble sidecars"), on the
  guest share playing a QNAP; `apple_double_test.rs` holds its server-free half.
- `transfer_session_test.rs` — the transfer session against a real server, plus two server-free cells (§ "The transfer
  session").
- `dfs_links_integration_test.rs` — every call family through a DFS link, against smb2's internal DFS fixtures, run by
  hand (§ "A DFS link inside the share").
- `session_integration_test.rs` — what the SESSION does: the connection gate the fresh-listing oracle reads, the
  reconnect cycle, the refcounted scan pool, and what a supersede leaves alone.
- `previous_session_integration_test.rs` — a reconnect naming the session it replaces, on the `auth` fixture through
  `black_hole_proxy.rs` (§ "A replacement session names the one it replaces").
- `reattach_integration_test.rs` — a held reader and a streaming download carrying on after their connection drops, and
  refusing a file rewritten meanwhile (§ "Carrying a handle across a reconnect"), through `black_hole_proxy.rs`.
- `src/connection_integration_test.rs` — the three answers `try_open_share` hears from the `both` fixture: a guest
  refused at TreeConnect, the allowed account let in, and a missing share's bad network name. What the app makes of them
  is `crates/cmdr-network/src/os_mount/share_access_test.rs`.
- **The byte path is split by contract**, all declared from `volume/mod.rs`. A new byte-path cell adds itself to the
  matching contract rather than growing one file; a cell that straddles goes where its ASSERTION lives, not where its
  setup does.
  - `read_stream_integration_test.rs` — what `open_read_stream` / `open_read_stream_with_hint` hand back: a plain read,
    a multi-MB read across chunk boundaries, cancel-by-drop, and both size-drift arms of the hinted fast path (a file
    that grew, a file that shrank) serving the file as it is now.
  - `write_stream_integration_test.rs` — what `write_from_stream` does with a source: the bytes that land, progress
    shape (server-confirmed, never queued), cancel and mid-write cancel, multi-chunk sources, and the error /
    partial-cleanup path with the `ErroringReadStream` double. The cross-volume streaming copy is here because every
    assertion it makes is about what arrived on the share, even though its source is an `InMemoryVolume`.
  - `cut_short_write_integration_test.rs` — a one-frame write the server takes only part of, through `frame_proxy.rs`:
    it fails and only a new file goes, and another writer's file survives an unreadable refusal.
  - `small_write_integration_test.rs` — the transfer engine's small upload (§ "Small writes"): its frames (`(3, 10)`,
    and one more for a date), a name taken in between, and a connection cut inside it.
  - `checkpointed_write_integration_test.rs` — `continue_write_from_stream` (§ "Carrying an upload on"): a temp cut on
    the transport carries on from its checkpoint, or from an earlier one, byte for byte; a tail past the checkpoint is
    overwritten and trimmed; a temp past its checkpoint, truncated, replaced, reborn (same identity, another creation
    time), gone, or never checkpointed is refused with nothing created; a refusal that isn't the transport keeps
    nothing. Plus `smb_integration_checkpoint_cost`, the interval measurement: opt-in with
    `CMDR_MEASURE_CHECKPOINT_COST=1` and `--nocapture`, a no-op in the fixture lane (a full run outran its nextest cap);
    its `CHECKPOINT_COST_*` variables point it at a real server.
  - `wire_shape_integration_test.rs` — what a byte-path op COSTS, which neither of the above asks: the hinted read's ONE
    compound frame and the `quick_read_limit` boundary where it gives way to streaming (on a cold connection `(1, 3)` at
    512 KiB, `(1, 8)` one byte over (the open is a compound carrying its version), in two chunks; after a measuring
    download, `(1, 3)` for 2 MiB), the streamed read ending at its last byte rather than at the CLOSE's answer (timed on
    the `slow` fixture, where that answer is 200 ms away), the one-frame write promise (the wire proof and the
    `write_is_single_shot` predicate behind it, kept together, and where that promise stops: one upload chunk on a cold
    connection, what a measured uplink moves in 250 ms after, with a staged write over it streaming and a promised one
    still `(2, 9)`), the copy-slot clamp, and a delete's one frame (§ "Junctions and symlinks"). Its frame assertions
    read `test_support.rs::request_counts`, the diagnostics-metric reader, on a volume with no watcher
    (`make_counting_volume`: a watcher stats every change on the fixture's shared share over the main session, so
    another suite's writes landed in a count, #638). **Every cell here asserts on the PAIR
    `(compound_requests_sent, requests_sent)`, because `requests_sent` alone reads like a frame count and is not one**:
    smb2 ticks it once per sub-op of a chain (`allocate_msg_id` is the funnel every send path goes through), while
    `compound_requests_sent` counts the chain, and `execute_compound` hands the whole chain to one `send_and_count`. So
    a hinted read is `(1, 3)` for one frame carrying CREATE+READ+CLOSE, and the one-frame write is `(2, 9)` for two
    frames, its own four ops and the post-write stat's five (CREATE, three QUERY_INFOs, the last the reparse tag, CLOSE;
    verified against Samba 4.23.8 in the `smb-consumer` container on smb2 0.34.0, 2026-10-20). Reading the second number
    as round trips costs an afternoon: it makes `requests == 1` look like the fast path's proof, and that assertion is
    unsatisfiable by construction. The pair also asserts more than either half: a streaming open reads as `(0, 3)`, a
    loose round trip beside the compound as `(1, 4)`. The copy-concurrency cell exercises neither byte path; it sits
    here because its subject is the credit window of § "Copy concurrency and the credit window", which the sized read
    and the slot clamp are the two halves of.
- `links_integration_test.rs` — a Unix symlink made inside the guest container (`run_in_the_guest_container`): a stat
  reports it, deleting it leaves its target, a selected folder symlink scans and reads as its folder, Samba's listing
  doesn't mark it, and `entry_kind` names it without a wait (§ "Junctions and symlinks").
- `link_servers_integration_test.rs` — the same on every Samba named in `SMB_LINK_SERVERS`, skipped without it: no link
  called a folder where the server is said to tell, no target touched by a delete or a rename, and a server that comes
  back older (§ "Which servers name a link").
- `conformance_test.rs` — the `cmdr_fs::volume::conformance` promises, answered by a real server rather than an
  in-process double: `STATUS_DIRECTORY_NOT_EMPTY`, `STATUS_OBJECT_NAME_COLLISION`, `STATUS_OBJECT_NAME_NOT_FOUND`. That
  last one is the conflict scan's: `scan_for_conflicts_impl` keeps its own cache-aware listing but reads a `NotFound`
  from it as an empty conflict list, which is the trait's contract for every backend (`Volume::scan_for_conflicts`), so
  pasting into a folder the transfer is about to create isn't refused.
- `src/volume/testing/memory_server.rs`: `MemorySmbServer`, real SMB 2.1 frames on a loopback port over files in memory,
  for what no container can do: stop at a chosen request, before or after performing it, for as long as a test needs
  (`hold`), say how many connections are open, and say whether a file's bytes were flushed (`on_its_disk`). No sleeps,
  no Docker. It keeps TCP keepalive on, since macOS can lose a client's hang-up (`ask_if_still_there`). ❌ It decides
  nothing a real server decides (signing, encryption, DFS, xattrs, whether it copies for itself, change events), so a
  promise about those stays in the Docker suites. Behind the `testing` feature, so the app's
  `apps/desktop/src-tauri/src/network_cells/smb_switched_off_test.rs` drives it too.
- `frame_proxy.rs`: a test-only SMB-aware TCP proxy that hands each message to a rewriter, for playing a server no
  fixture is (unsigned guest traffic only).
- `credit_cap_proxy.rs`: a `frame_proxy.rs` that rewrites credit grants so a connection's credit window (unspent plus in
  flight, as Samba's `smb2 max credits` bounds it) never exceeds a set number, the small-window server. ❌ Don't cap
  only the unspent balance: the window would swell with every request in flight, and smb2 reads the server's ceiling off
  that window.
- `test_support.rs` — the session-free builders (a struct-literal `SmbVolumeInner` with no client and no tree), the
  vocabulary every suite globs, a re-export of `volume::testing` so one `use` covers all three, and `drain`, which lives
  here rather than in one suite because the read and wire-shape files both drain a hinted read.

Every Docker cell is `#[ignore]`d, so a default run skips it. Start the containers with
`apps/desktop/test/smb-servers/start.sh` and run `cargo nextest run -E 'package(cmdr-smb)' --run-ignored only` — select
by PACKAGE, not by the `smb_integration` name, or a cell named for what it asserts drops out of your run. A new Docker
cell here can be named that way precisely because `desktop-rust-integration-tests` selects this whole package's ignored
tests: every `#[ignore]` in a crate with no app around it IS a Docker cell, so a cell that needs a container the
consumer stack lacks (the DFS cells, § "A DFS link inside the share") skips itself unless its own variable is set. The
app's SMB cells have no such luxury and still need the `smb_integration_` prefix the same lane filters them by, which
`fixture-lane-coverage` enforces rather than asks for. The fixture ports come from the environment
(`SMB_CONSUMER_GUEST_PORT` and friends, defaulting to smb2's own 10480 / 10481 / 10488 / 10493); Cmdr's stack publishes
11480+ so both harnesses coexist, and the check runner exports the override. The full container list:
`apps/desktop/test/smb-servers/README.md`.

## Diagnostic privacy

Every log line marks its share (`LogPrivate::volume`), share-relative or mount path (`file_path` / `dir_path`, `path`
where the site can't tell), and account by kind with `cmdr_fs::log_private::LogPrivate`, under its typed key (`{:?}`, so
a share's own quote or newline can't escape the field). The slow-call line is a `Display` (`slow_calls::SlowCallLine`)
so its marked share never becomes a `String`. Operation failures log `error_kind=` (`smb2::ErrorKind`), `nt_status=`
(`smb2::Error::status`), and the backend's `Display` whole in `detail=`, marking the operation's path in it. Reports
redact and cap that field, scrubbing the line's own `share=` from it: `apps/desktop/src-tauri/src/redact/DETAILS.md` §
"External-text fields". Error mapping still receives the original `smb2::Error`. `smb2`'s own lines key and quote every
path, share, name, host, and user, so reports keep its DEBUG (`apps/desktop/src-tauri/src/logging/provenance.rs`).
