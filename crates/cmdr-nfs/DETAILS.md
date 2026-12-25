# cmdr-nfs details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. Must-knows and the module map:
`CLAUDE.md`. Where the design came from: `docs/specs/nfs-support-plan.md` (issue
[#304](https://github.com/getcmdr/cmdr/issues/304)). The pass against a real QNAP NAS is
[#1635](https://github.com/getcmdr/cmdr/issues/1635).

## The model

A server is the ACCOUNT and an export is its PLACE (SMB's host and shares, S3's account and buckets): one saved entry
and one volume per export. `NfsServer` is the account half (host, the port the address named, and the fixture-only
portmap port override; MOUNT's port always comes from portmap); `NfsConnectionParams` adds the export, the identity, the
start folder, and the auto-reconnect switch.

**Decision: the uid and groups are a setting of the place, not its identity.** `AUTH_SYS` carries no secret, so they're
a preference like SMB's username, and fixing a uid typo must not orphan the place's tabs and favorites. A changed
identity redials over a new connection under the same volume id.

**Decision: the identity port is the canonical one.** `NfsServer::identity_port` answers the port the address named,
else 2049, ❌ never what portmap answered: that can move when the server restarts.

## App paths

`cmdr_fs::volume::nfs_app_root(host, port, export)` mints `nfs://<host>:<port>/<export segment>`. The export is made
canonical first (`canonical_nfs_export`: `normalize_remote_path`'s spelling, its bytes otherwise kept, no case or
Unicode folding), then escaped into ONE segment: the leading `/` dropped, `%` → `%25`, `/` → `%2F`, and the root export
`/` as `%2F`. Why: `server_of_path` mints a volume id from a path alone (index routing, error classification), and with
nested exports (`/share` and `/share/Public`) an unescaped path can't say which export it belongs to. The cost,
accepted: a file under nested exports has two spellings, one per place. A volume's `RemoteRoot` is rooted at that prefix
with `/` under it, so the paths the volume speaks are export-relative. No account rides in the authority.

- **The bodies speak `AppPath`**: every one takes the typed path and gets its server path from `RemoteRoot::to_remote`;
  ❌ never `Path::file_name`/`parent`/`join` on an app or server path (on Windows they split `a\b`). A stat's name is
  the server path's last `/`-name. Server paths stay `String` (`paths::child_of`, `components`), POSIX on every host.
- ❗ **The wire text keeps `RemoteRoot::to_app_path`'s spelling**: `Volume::root` (`app_root()`) and every row's
  `FileEntry.path` (`app_path_of`). Why: the export root's text is `nfs://h:2049/export/`, WITH its trailing `/`, and a
  canonical app path (`RemoteRoot::app`, `to_app`) drops it; the frontend compares root text (`path === root`). Pinned
  by `the_export_root_keeps_its_trailing_slash_on_the_wire`. The typed `to_app` serves only where an `AppPathBuf` is
  needed and `Eq` is component-wise (`patch_app_path`).
- A server name no app path holds (a NUL) keeps today's row text; the patcher makes no patch for it. One holding an
  escape-range code point spells through the server's own alphabet (bytes) both ways, the row escaping it as literal
  (#1310, `crates/cmdr-fs/DETAILS.md` § "App paths"), so its patch and every request name it as listed.
- **A server path inside this crate is SPELLED** (`paths.rs`'s header, Decision/Why): the bytes alphabet's app spelling
  (`RemoteRoot::to_remote_spelled`), a name that isn't UTF-8 as its byte escape, a literal escape-range code point as
  its four. Each name becomes the server's bytes only at the wire (`wire_name`, every LOOKUP, CREATE, MKDIR, REMOVE,
  RMDIR, and RENAME), and a listed name or link target enters through `spelled_name` (`escape_bytes`). So the walk, the
  handle cache, the poller, and the error paths keep one `String` per server path, and a listed `caf\xE9.txt` reads,
  renames, and deletes as itself (`fake_volume_test.rs`'s
  `a_name_that_isnt_utf8_is_read_renamed_and_deleted_by_its_own_bytes`). Rejected: `Vec<u8>` server paths, a rewrite of
  every module for no gain over one decode at the wire. A link target that isn't UTF-8 is followed by its byte escapes
  like any name (`follow_link`, pinned by `paths_test.rs`).

## Connecting

`connect_nfs_volume(name, params, host, cancel)` takes what the person picked or typed and resolves the real export
first (the dial's split, § "The dial": longest match against `EXPORT`, or `MNT` on ever-shorter prefixes when listing is
refused); the rest of a typed path becomes the start folder when none was given. So the caller learns the id from the
returned volume (`NfsVolume::volume_id`) and saves its resolved `NfsVolume::params`. A cancel at any point closes what
the attempt opened and answers `Cancelled`.

`list_exports` answers the canonical export paths, or `ListingRefused` when the server won't list them to this client (a
typed export may still mount). `guess_identity` takes this Mac's identity as its fallback and answers it as
`NfsIdentitySource::ThisMac` when nothing at the export root has a non-zero owner; otherwise `MostCommonOwner` (the most
common non-zero owner among the root's entries, ties to the lower uid) or `RootOwner` (the root's own, which is also the
answer when a squashed probe is refused the listing).

**Decision: the guessed other groups are the groups the export uses.** Every non-zero gid on the root's entries and the
root itself, minus the primary, most common first, at most 16; a `ThisMac` guess appends this Mac's own other groups
(what a macOS `mount_nfs` would send). Why someone else's files count: a group on another person's file is exactly how a
person reads it, and `AUTH_SYS` proves nothing either way, so this claims no more than guessing the owner's uid already
does. It's a starting value the form shows and the person can edit.

## The dependency decision

**Decision (revisit in review): our own XDR types and codec, ❌ not `nfs3_types`.** Checked on crates.io's and GitHub's
APIs, 2026-10-20: `Vaiz/nfs3` (`nfs3_types` 0.5.2, `nfs3_macros` 0.5.0, `nfs3_client` 0.9.0) is alive but thin (25
stars, one maintainer, last push 2026-07-25). Why not take it:

- **Its decoder allocates what the wire says**: `Opaque::unpack` does `vec![0u8; len]` from a server-sent `u32` before
  reading a byte (read in its 0.5.2 source), so a hostile server can ask for 4 GiB per field. It also copies every READ
  payload into an owned `Vec`, where `xdr.rs` hands out a `Bytes` slice of the record.
- **`cargo deny` refuses it**: it's Unlicense, which `deny.toml`'s `[licenses].allow` doesn't list, and loosening that
  needs David's OK.
- **What it would save** is about 1,100 lines of type definitions plus MOUNT and portmap, mechanical against RFC 1813,
  RFC 5531, and RFC 1833. The Unlicense is a public-domain dedication, so its definitions and test vectors may be read
  as a cross-check with nothing owed.

Fallback if our codec ever fights us: allow `Unlicense` and take `nfs3_types` for the type definitions only, decoding
from a length-capped record and keeping `transport.rs` either way. `nfs3_client` is out regardless: one request in
flight (upstream #29), undefined state after a failed reply (#157), IP literals only (#154), IPv4 only (#153).

## The protocol layer

Our own ONC RPC client, no dependency (§ "The dependency decision").

- **`xdr.rs`**: a `Decoder` over one received record (`Bytes`). Every length is checked against the field's limit and
  then against what's left before anything is sliced; opaque data (a READ payload) is a zero-copy slice. An array count
  is checked against its smallest element first, so a 4 GiB claim in a 100-byte record reserves nothing. The `fuzzing`
  feature exposes `fuzzing::reply`, which runs one record through `decode_reply` and every reply decoder (portmap,
  MOUNT, NFSv3); the `nfs_reply` target drives it, seeded from the knfsd captures (`fuzz/DETAILS.md`).
- **`transport.rs`**: `RpcConnection` is one TCP connection with a writer task and a reader task; calls pipeline and
  find their reply by XID (process-wide, randomly seeded, so no repeat across reconnects). The rules:
  - Dropping a call's future forgets its XID; a late reply is dropped. v3 is stateless, so ❌ never drop the connection
    for it.
  - A framing error (a mark past `record_cap`, 1 MiB + 64 KiB; a close or reset mid-record) poisons the connection:
    every waiting call answers `Disconnected` at once. A framed reply that won't decode fails only its call.
  - Every byte heard and every record sent feeds `cmdr_fs::volume::liveness`, with NFS's 5 s quiet / 5 s probe / two
    probes; the probe is `NULL` on a FRESH connection from an ephemeral port. The ladder giving up poisons.
  - ❗ **A reply that never comes**: a call unanswered for `stuck_after` (20 s) while a call sent AFTER it was answered
    is resent once, same XID, if `Repeat::Safe`; `Repeat::Never` (CREATE, MKDIR, REMOVE, RMDIR, RENAME, SETATTR) fails
    `Unanswered` (`IoError` `ETIMEDOUT`) and RETIRES the connection (new calls answer `Retired`, in-flight ones finish);
    a resent call silent again poisons. With nothing later answered it's the ladder's case and nothing is resent.
  - The reserved port: random in 600–1023 then walking down, `SO_REUSEADDR`, `EADDRINUSE` / `EADDRNOTAVAIL` move on at
    `bind` and at `connect`, 32 tries; `EACCES` / `EPERM` or exhaustion falls back to ephemeral as
    `ReservedPort::Unavailable`. MOUNT and NFS take one; portmap and the probe don't.
  - `RpcConnection::over_stream` takes any byte stream and a `Probe` closure: the seam an in-process fake rides (the
    transport cells use `tokio::io::duplex` on a paused clock). `src/proto/server.rs` (test-only) is the server half of
    the framing plus `nfs3_wire` encoders, the seed for the volume's in-process fake NFS server.
- **`src/proto/nfs3/`**: `Nfs3Client`, one typed method per procedure, answering `Result<_, NfsError>` (`Status` by
  number, `Call`, `NoProgress`). Only the success arm decodes. `JUKEBOX` is retried after 1 s, three times. Metadata and
  mutations carry the client's budget (60 s); READ, WRITE, and COMMIT none. `list_dir` is the whole listing: READDIRPLUS
  with the verifier echoed and the next cookie taken from the page's LAST entry (even a dropped `..`), the READDIR +
  LOOKUP fallback on a first-page `NOTSUPP`, missing handles and attributes filled (16 in flight), an entry gone by its
  LOOKUP left out, `BAD_COOKIE` restarting (signalled as `ListingEvent::Restarted`) up to three times.
- **Statuses map by number, with the path carried** (`errors.rs`): `NOENT` / `STALE` / `BADHANDLE` → `NotFound`, `ACCES`
  / `PERM` → `PermissionDenied`, `EXIST` → `AlreadyExists`, `NOTDIR` / `ISDIR` → `NotADirectory` / `IsADirectory`,
  `NOTEMPTY` → `IoError` (`NotEmpty`), `NOSPC` / `DQUOT` → `StorageFull`, `ROFS` → `ReadOnly`, `NAMETOOLONG` →
  `InvalidName`, `NOTSUPP` → `NotSupported`, and the rest an `IoError` of its errno class. A path-bearing refusal names
  the path, ❌ never server text.
- **Why 20 s**: it sits well inside the 60 s metadata budget, so a GETATTR, LOOKUP, or READDIRPLUS whose reply was
  dropped is resent and answered instead of timing out (`transport_test.rs` pins it on a paused clock).
- **`AUTH_SYS`** carries a stamp, this Mac's host name (at most 255 bytes), the uid, the gid, and `gids` from
  `NfsIdentity::credential_gids`: the primary group, then the place's `other_gids`, each once (RFC 5531 caps the list at
  16 and the body at 400 bytes). With 16 others the primary gives up its slot, since it still travels in the `gid`
  field, so every group a person listed goes out. A place with no others sends `gids = [gid]`. A file readable only
  through a group not listed answers `PermissionDenied`. Whether the groups count is the server's: knfsd started with
  `--manage-gids` replaces them with its own lookup. `root_squash` and `all_squash` are the server's business: no
  detection, and a refusal reads as `PermissionDenied` with the path.
- **Decision (revisit in review): the timeouts.** A 5 s TCP connect per address and 15 s for the whole dial; the silence
  ladder at 5 s quiet, 5 s per probe, two probes (gone after 15 s, against the 30 s the other backends allow); 60 s on
  metadata and mutations; none on READ and WRITE as a whole, where silence is the signal (WebDAV's rule). Why: #304 asks
  for a friendly error in seconds, an RPC server answers `NULL` from its RPC layer even when busy, and a stopped `nfsd`
  on a live host answers at once with a TCP reset, so a short ladder has no false alarms to fear.
- **Why the reserved port works without root**: macOS lets an unprivileged process bind below 1024 (#304 dialed from
  port 811 as uid 501). `SO_REUSEADDR` is on because a reconnect inside `TIME_WAIT` would otherwise exhaust the range,
  and portmap and the probe dial ephemeral so a ladder probing every 5 s doesn't burn it.

## The dial

`dial/`: resolve (IPv4 and IPv6, each address in order) → portmap `GETPORT` for MOUNT v3 and NFS v3 over TCP (an
explicit port skips the NFS lookup; MOUNT always comes from portmap) → `EXPORT` and `MNT` → `FSINFO` and `GETATTR` on
the root, under a 15 s budget with 5 s per connect. It answers `MountedExport` (the client, the addresses and credential
a redial needs, the resolved split, the root, `FsInfo`); `connect_nfs` dials NFS alone, `unmount` is best-effort `UMNT`.
The volume redials through the whole `mount` (§ "The volume").

- **Who asks**: `dial/platform/` answers the machine name and the uid and gid `AUTH_SYS` carries for `EXPORT`
  (`gethostname`, `getuid`, `getgid` on both Unixes), and the supplementary groups `NfsIdentity::of_this_process` offers
  the app (`getgroups`). Windows has no uid, so it asks as `nobody` (65534), what a server maps an unknown caller to
  anyway, with no groups and the DNS host name (`GetComputerNameExW`) as the machine name; a place that needs another
  identity sets its own uid and gid.

- **The split**: the longest listed export the typed path is at or under. Only when `EXPORT` is refused does `MNT` walk
  ever-shorter prefixes, and a refusal on the walk moves on, deciding the answer only when no prefix mounts. Why: knfsd
  mounts a SUBFOLDER of an export, and answers `MNT3ERR_ACCES` for a path it doesn't export (verified against the
  fixture, 2026-10-20).
- **A listed server's other spellings** (#1646): QTS lists `/naspi` while its `/etc/exports` and `MNT` take
  `/share/ZFS18_DATA/naspi`, and knfsd's `rpc.mountd` resolves a symlink before matching. So a typed path no listed
  export holds by its text goes by ROOT HANDLE (`resolve_by_root_handle`): the longest prefix whose `MNT` answers a
  listed export's root handle is that export, under its LISTED spelling, the rest the folder. Decision: handles over a
  QTS-only rule or a message listing the exports, since it's exact (a handle names one object), costs nothing on a match
  by text, and keeps one place per export. A prefix that mounts but is no listed root never becomes a place (it'd mint a
  second id for the same files), so no match is still `ExportNotFound`; the listed exports are `MNT`ed (16 at a time)
  only once some prefix mounts, so a typo costs the walk alone; every probe not kept is `UMNT`ed. Pinned by
  `src/volume/split_test.rs` (fake) and `a_path_through_a_symlink_to_an_export_lands_on_the_listed_export` (knfsd,
  verified 2026-12-02). On QTS both spellings `MNT` to the same root handle, and `/share/ZFS18_DATA/naspi`, its
  trailing-`/` form, and a folder under it all land on `/naspi` (verified on QuTS hero 5.2.9 build 20260514, a read-only
  dial over the LAN with NFS on for the run, 2026-12-02). A server whose handles differ per spelling gets
  `ExportNotFound`, as before.
- **Refusals by number**: knfsd refuses a non-reserved port with `MNT3ERR_ACCES` on `MNT` and `NFS3ERR_PERM` on later
  calls (`apps/desktop/test/nfs-servers/README.md` § "Reaching /secure"), others with `AUTH_TOOWEAK` / `AUTH_BADCRED`.
  Each is `ReservedPortRequired` when the connection's port was `Unavailable`, else `ExportRefused`. `PROG_UNAVAIL` /
  `PROG_MISMATCH` or a portmap with no v3 registration is `NoNfsV3`. An `MNT` naming no flavors counts as `AUTH_SYS`
  (the Linux client's reading); one listing only others is `ExportRefused`.
- **Decoding fixtures**: `src/proto/testdata/knfsd/` holds real knfsd replies, captured by
  `dial_fixture_test::capture_knfsd_replies_as_decoding_fixtures` with `NFS_CAPTURE_DIR` set, and decoded to the last
  byte in `src/proto/knfsd_replies_test.rs`.

### The E2E portmapper override

With the crate's `playwright-e2e` feature (turned on only by the app's E2E build), `NfsServer::new` reads
`CMDR_NFS_PORTMAP_PORT` into `portmap_port`, so every place the app builds (the add sheet's export list, the identity
guess, the connect, a saved place) asks the portmapper there instead of on 111. Why: the Docker fixture publishes its
`rpcbind` on 15480, binding 111 on a Mac takes root, and nothing a person types names a portmapper port, so without it
no app-driven run (`pnpm marketing:clips`' `reach-network`) reaches NFS. Decision: a compile-time feature, ❌ not a soft
`CMDR_E2E_MODE` hook, because it REPLACES where production dials, and with the feature off the read isn't compiled in at
all (`a_build_without_the_e2e_feature_always_asks_portmap_on_111`). Unset, empty, zero, or not a port keeps 111. The
port isn't identity (§ "The model"), so ids and app paths don't change with it.

## The volume

`NfsVolume` is WebDAV's shape (`{ name, root, inner }`, `sharing_connection` sharing `inner`) over
`cmdr_fs::volume::http_session`, with one RPC connection as the session's client (`reconnect.rs`'s `NfsClient`: the
`Nfs3Client`, the export's root handle, `FsInfo`, the `NULL` probe, and where `UMNT` goes).

- **No secret.** `credential_key` is `None`, so the lifecycle dials unattended with nothing and never reads the store;
  every redial refusal is `DialRefusal::Transient` (a refused export on a REDIAL keeps backing off), so the volume never
  rests in `NeedsCredentials`, and `sign_in_prompt` is `Nothing`.
- **One ladder.** `SessionClient::liveness` is the transport's own `Liveness`, and the session takes NFS's 5/5/2 timings
  (`HttpSession::with_silence_timings`): whichever watch starts first runs, so both must agree. A silent server is
  `DeviceDisconnected` 15 s in, every waiting call at once (`fake_volume_test.rs`, paused clock).
- **A redial is a whole dial** (`Dialer`, portmap through `GETATTR`), ❌ not `connect_nfs` alone: a restarted server may
  have moved its ports, and a stale root needs a fresh `MNT` anyway. The handle cache is cleared on each.
- **`on_unmount`** ends the session (the connection closes when the last call riding it ends) and sends `UMNT`, best
  effort, from the target the last dial recorded.
- **`Dialer`** is the one way in, first connect and redial alike: `over_tcp` in production, `fake_nfs.rs`'s
  `duplex_dialer` for paused-clock cells.

### Handles

`handles.rs`. A walk from the root handle, LOOKUP per component, with a bounded cache (8,192 folders, the older half
forgotten at once) of FOLDER handles under their REAL path. Files are looked up fresh every time: their attributes are
the length and date the caller wants.

- **Links**: a link in the middle of a path is always followed; at the end per `Follow` (`Never` for `entry_kind`,
  `IfInside` for `get_metadata`, which answers the link itself when it can't go, `Always` for open and list, where it
  can't go is `NotSupported`). Only a relative target that stays inside the export is followed (`paths::follow_link`,
  checked per `..`), at most 40 hops. Listings show a link as a link (SFTP's shape).
- **`STALE`** on a cached handle forgets it and its subtree and walks once more uncached; a second is `NotFound`. A
  stale ROOT is `DeviceDisconnected`, so the lifecycle redials (a fresh `MNT`).
- **A handle that moved without going stale** (another client renamed its folder) is caught by
  `NfsVolume::dir_for_mutation`: each cached folder carries its parent's `(mtime, ctime)` from the LOOKUP that found it,
  and one pipelined round of `GETATTR`s on the chain must match every one; the first level that moved is forgotten and
  re-LOOKUPed. A folder only a LISTING found (`HandleCache::offer`) has no stamp and so always re-LOOKUPs for a
  mutation. `HandleCache::note_dir_changed` moves the stamps our own mutation's `wcc_data` vouches for.

### Listings and reads

- **Listings**: `list_dir` pages of `dtpref` clamped to 8–128 KiB (about 600 entries each), `on_progress` per page, a
  child folder's handle offered to the cache. A name that isn't UTF-8 lists by its byte escape (§ "App paths"). A pane's
  listing goes through `list_for_pane`, the poller's cue; a scan lists through `list_directory_impl` and never starts
  it.
- **The read window** (`streams.rs`): `cmdr_fs`'s `ReadWindow` (shared with SFTP) over positioned READs of `rtpref`
  within `rtmax` and 1 MiB, depth 8. A short answer is re-asked from where it stopped; only `eof` or an empty answer
  ends a chunk. The length is the fresh LOOKUP's `size` (always present in `fattr3`, so `Known`). `read_range` and
  `open_read_stream_at_offset` run the same window. 200 MiB off the knfsd fixture streams at about 76 MB/s in a debug
  build over loopback (2026-10-20, `fixture_test.rs`).
- **Why depth 8 stays**: on a real NAS the window stops mattering by depth 2. A 488 MB file off the QNAP, cache-warm,
  streamed at 25.3 MB/s at depth 1, 29.4 at 2, and 28.6–30.6 at 4, 8, 16, and 32 alike, the link's ceiling (the kernel
  client read the same file at 18.6 MB/s). Depth 8 costs nothing there and keeps headroom for a longer round trip
  (verified on QuTS hero h6.0.1, knfsd, Wi-Fi 6 at about 3 ms RTT from macOS 27, release build,
  `live_nas_test::live_nas_streams_a_file_at_each_depth`, 2026-12-02). Not measured: wired gigabit, and Tailscale (QTS
  exports to `192.168.1.0/24` only, so a tailnet address gets no `MNT`).

### Live NAS pass

`live_nas_test.rs` (`live-nas` feature, `#[ignore]`d, env-gated) runs the backend against a real server:
`NFS_LIVE_HOST`, `NFS_LIVE_EXPORT` (as `EXPORT` lists it), optional `NFS_LIVE_UID`/`NFS_LIVE_GID` (default 1000/100),
`NFS_LIVE_BIG_DIR`, `NFS_LIVE_READ` (an existing file to stream), `NFS_LIVE_DEPTHS`, `NFS_LIVE_ROUNDS`,
`NFS_LIVE_WRITE_MIB`, `NFS_LIVE_SCRATCH`, `NFS_LIVE_OUTAGE_SECS`. Run it with
`cargo test -p cmdr-nfs --release --features live-nas --lib live_nas -- --ignored --nocapture`, ❌ not nextest (its 30 s
cap ends the depth and outage cells). It compiles only under the `live-nas` feature: the fixture lane runs every
`#[ignore]`d test in this crate as a Docker cell, so an ignored live cell failed there on `NFS_LIVE_HOST is unset`. It
writes only inside a scratch folder it creates fresh and removes. What the QNAP pass found (verified on QuTS hero
h6.0.1, Wi-Fi 6, macOS 27, release build, this file, 2026-12-02):

- **Connect and list**: the dial took 36–242 ms; a 6,309-entry folder listed in 250–1,230 ms; the root in about 10 ms.
- **The export is named by its alias.** QTS's `EXPORT` lists `/naspi`, while its `/etc/exports` (and a `mount_nfs`) say
  `/share/ZFS18_DATA/naspi`. Typing the long spelling answers `ExportNotFound`, since the split trusts the list.
- **A nested dataset is invisible.** A ZFS dataset mounted inside the export (a separate filesystem, like QTS's
  `@Recently-Snapshot`) is absent from READDIRPLUS and answers `NOENT` to LOOKUP. The macOS kernel client sees the same
  24 entries, so this is knfsd without `crossmnt`, ❌ not our listing.
- **Write**: 256 MiB `CreateNew` at 18.0 MB/s (the kernel client: 15.7 MB/s), read back byte-exact, then `rename` and
  `delete`.
- **Outage**: with the NFS service stopped, the next call answered `DeviceDisconnected` within one listing tick (about 2
  s) and every call after it at once (0 ms), ❌ never a hang. The service back, the redial landed at the backoff's next
  step (2, 5, 15, 30, 60, 120 s, `http_session/reconnect.rs`), here 51 s after the server answered again.
- **Space** is `FSSTAT` on the root (`abytes` is this identity's room, used is total minus free), polled every 5 s.
  `write_access_at` is one `ACCESS` asking `MODIFY | EXTEND`: `EXTEND` granted is `Writable`, anything else
  `Unwritable { Unexplained }` (a read-only export and a refused permission look the same), a failure `Unknown`.

### Writes

`writes.rs`. The engine stages every write (`write_is_single_shot` stays `false`), so a write lands on its temp and
takes the user's name only through the landing rename.

- **Spans.** The source goes out in 8 MiB spans (`COMMIT_EVERY`) of `UNSTABLE` WRITEs, 8 in flight, each of `wtpref`
  within `wtmax` and the record cap; each span ends in a COMMIT and stays in memory until that COMMIT is good, since a
  resend needs it. Decision (revisit in review) on the 8 MiB: it bounds both the memory per upload and the bytes a
  server restart can cost. `FILE_SYNC` replaces `UNSTABLE` when `FSINFO` reports no write sizes at all.
- **The verifier.** The reference is the first verifier this file's WRITEs answered. A span whose `UNSTABLE` WRITEs
  disagree, or whose verifier or COMMIT isn't the reference, is resent whole with the new verifier as the reference; the
  second change fails the write (`EIO`). A span answered all `FILE_SYNC` / `DATA_SYNC` needs no COMMIT. So nothing is
  reported written that a COMMIT didn't vouch for (RFC 1813 § 3.3.21).
- **Short and empty WRITEs.** The rest goes again from the offset the server answered; a WRITE that takes nothing fails
  rather than spins.
- **The CREATE carries the mode alone**: `GUARDED` for a name that must be free (`create_file`, `CreateNew`),
  `UNCHECKED` with size 0 for the engine's own temp. The file streams as `0600`; the source's date (as mtime and atime)
  and its mode, folded by `routed_mode`, go on in one SETATTR after the last COMMIT (`copy.rs`). Why after: a WRITE
  bumps the mtime, and the landing rename touches only the `ctime`.
- **Every failure removes the partial**, cancel and a byte count that disagrees with the declared length included,
  through `remove_if_ours`: a LOOKUP first, and the REMOVE only while the name still holds the `fileid` this write made.
- **A write of unknown length is taken** (`supports_unknown_length_writes` → `true`): the WRITEs are addressed by offset
  into a file the CREATE already made, so nothing needs the total up front; the pump runs to the stream's end and checks
  only a declared length. So a single `.gz` copies onto an export in one decode. Pinned by
  `writes_test.rs::a_write_of_unknown_length_runs_to_the_streams_end` (fake server) and the fixture's
  `conformance_test.rs::unknown_write_runs_to_the_streams_end`.

### Mutations

`mutation.rs`. Every one acts in a folder `dir_for_mutation` just proved (§ "Handles"), by `dir handle + name`.

- **Rename without clobbering.** v3 `RENAME` replaces, so `force = false` LOOKUPs the target (taken by another file:
  `AlreadyExists`, no call sent), then claims the name with `CREATE GUARDED` or, for a folder, `MKDIR`, and `RENAME`s
  onto the empty claim. A failed rename removes the claim only while it's still the claim's `fileid` (a `RENAME` whose
  reply never came may have landed, and the name then holds the user's file); a claim that can't be removed is an
  `IoError` naming its path. A target that is the source itself (same `fileid` and `fsid`) claims nothing.
  `force = true` is one `RENAME`, atomic, and a folder only ever replaces an empty one.
- **Delete** is `REMOVE` or `RMDIR` by a fresh LOOKUP's own attributes, so a link goes as the link; ❌ never recursive.
- **After a success**, the reply's `wcc_data` refreshes the folder's cached stamps, and a folder that moved or went is
  forgotten with its subtree: its handle would still answer, for the new place.
- **Folders**: `MKDIR` with this Mac's default folder mode; `create_directory_all` is the shared leaf-first walk. A walk
  through a file names the FILE (`NotADirectory`), the thing to move aside.
- **Metadata caps**: a file's and a folder's mode and a folder's date. No `CREATED` (v3 has none) and no `XATTRS`
  (dropped, ❌ no `._` sidecars), so the copy's loss note names them. `apply_metadata` takes a fresh handle by LOOKUP.

### Changing attributes

`attributes.rs`: the mode, and nothing else (v3 attributes carry no flags or DOS attributes), so
`uniform_attribute_model` answers `AttributeModel::POSIX`. The shared contract: `crates/cmdr-fs/DETAILS.md` § "Changing
attributes".

- **Read and write both start with a fresh `LOOKUP`** in the `dir_for_mutation` parent (the export root: its own
  `GETATTR`). `LOOKUP` doesn't follow the last name, so its `file_type` is the link check, and the handle it answers
  pins that object: the check and the write hit one node, with no window. `identity` is `(fsid, fileid)`.
- **The guards and the mode to send are shared** (`AttributeState::mode_to_land`, as SFTP's).
- **The write is one `SETATTR` carrying the mode alone, guarded by the `ctime` that `LOOKUP` read.** A change landing in
  between is refused by the server with `NFS3ERR_NOT_SYNC`, which answers `AttributeRefusal::NotTheScannedItem` (the
  engine counts `Vanished`). The result is the reply's post-op attributes, else a `GETATTR`.
- **Refusals map by number before the general fold** (`attributes.rs::attribute_refusal`): `errors.rs` folds `NOT_SYNC`
  into an unclassified `IoError`, and `PERM` into a classless `PermissionDenied` (elsewhere it's also a `secure` export
  refusing the port). On a `SETATTR`, `PERM` is "not the owner" (RFC 1813), so it carries the host's `EPERM` class and
  the engine counts `NotOwner` (Windows has no such errno: there it reads as no access). ❌ Not `copy.rs::set_attrs`: it
  logs and swallows a refusal, since a copy's metadata is best effort.
- **What knfsd did** (verified on the fixture's knfsd, `conformance_test.rs`'s attributes cells, 2026-12-17): all twelve
  bits land and read back (`7755`, `000`, `644`); a chmod of the uid-0 `hello.txt` as uid 1000 under `root_squash` is
  `NFS3ERR_PERM`, mode unchanged; the seeded `link-inside` is refused before anything is sent.
- `fake_nfs.rs` honors the guard and can change an item just before the next `SETATTR` (`change_before_next_setattr`),
  so `attributes_test.rs` proves the client sends the `ctime` it read.
- **`write_attributes` doesn't notify**; the engine's caller does. It runs through the shared lifecycle's
  `HttpBackend::noting_attribute_write`, which passes the volume's own error through `noting`, so a lost server is still
  noticed.

### Polling for changes

`poll.rs`, the one exception to "subscribe, don't poll": NFSv3 has no change notification. **Decision: one `GETATTR` per
directory a pane shows, every 3 s, and a `FullRefresh` only when its `(mtime, ctime)` moved.** Why: 3 s feels live, a
`GETATTR` is about 100 bytes each way, and a NAS answers it from its inode cache. `listing_watch_coverage` stays `None`:
a change that comes and goes inside a tick is missed, so a poll can't vouch for a pre-flight.

- **What's shown** is `ListingHost::open_listing_paths(volume_id)`, an in-memory read of the listing store. With nothing
  shown, nothing is sent, and the poller stops after one quiet tick; a pane's listing (`list_for_pane`, ❌ never a
  scan's) starts it again, and so does a connect, since panes may already show an id a redial replaced.
- **What it saw is keyed by SERVER path** (`/photos`): the listing names a folder by its app path, the store by its own
  `std::path` key (read through `RemoteRoot::to_remote_path` until the listing host speaks app paths), and both come
  down to one key. Two store spellings of one folder share one stamp, and both hear its change.
- **The baseline is the listing's own stamp**: `Nfs3Client::list_dir` answers the folder's attributes from its FIRST
  page, so a change between the listing and the next tick is a change, and one during a later page re-lists.
- ❗ **Only while `Connected`**, ❌ never a `GETATTR` on top of the backoff. The round runs through `noting`, so a poll
  that finds the server gone is the detector when nobody else is asking.
- The handle comes from the cache the listing filled, so a steady tick costs no `LOOKUP`; a `STALE` one is looked up
  once more, and a folder gone from under its name is reported once. A change for a directory the store no longer shows
  after the round is dropped.

### Coming back

The lifecycle is `http_session`'s (§ "The volume"); what NFS adds is pinned in `reconnect_test.rs` and
`connection_drop_test.rs`. A refused redial is transient at every step, so the volume rests in `Disconnected`, ❌ never
`NeedsCredentials`; the switch off dials nothing unattended, and `attempt_reconnect` answers `NotSupported`. A call in
flight on a replaced connection finishes there (the connection closes when its last call ends), and only the new
`connection_generation` reads as the volume's state, which is what the transfer engine's outage wait keys on. A start
folder edited on a connected place moves the live params (`NfsVolume::set_start_folder`), so the next redial and every
`params()` reader see it at once.

### Which side a test lives on

- `fake_nfs.rs` (in-process, over TCP or `tokio::io::duplex`): listings over both READDIR shapes, the cache rules, the
  window under reordered and short READs, links, the redial, the silence ladder on a paused clock, and the write side
  (`writes_test.rs`, `mutation_test.rs`), the poller (`poll_test.rs`), and the reconnect policy (`reconnect_test.rs`).
  Its knobs (`fake_nfs/knobs.rs`): `rotate_verifier` and `rotate_verifier_on(procedure, nth)`, `answer_writes_short`,
  `set_write_max`, `refuse_next(procedure, status)`, `touch`, `drop_one_reply`, `go_silent`, `reset_mid_reply`,
  `refuse_dials`, `require_reserved_port`, `refuse_readdirplus`, and for the split `export_also`, `mount_alias`,
  `list_nothing` (its `MNT` mounts a subfolder, knfsd's way); and what a cell reads back: `calls(procedure)`,
  `call_log`, `mount_calls`, `last_create`, `largest_write`.
- `conformance_test.rs` (`#[ignore]`d, `/insecure`): every applicable `cmdr_fs::volume::conformance` cell, plus a 9 MiB
  `UNSTABLE` round trip. The link cells don't run: this backend makes no links.
- `fixture_test.rs` (`#[ignore]`d, the knfsd fixture): the seeded tree byte-exact, 200 MiB streamed, `read_range`,
  links, the split, a missing export, `/secure` refused through a published port and accepted on the Linux direct path,
  `list_exports`, `guess_identity` answering 1000.
- `connection_drop_test.rs` (`#[ignore]`d, the knfsd fixture through a `TcpProxy` on its NFS port): refused and silent
  drops, recovery on its own, and the switch off.
- `live_nas_test.rs` (`live-nas` feature, `#[ignore]`d, env-gated): a real NAS over the LAN, § "Live NAS pass".
- **The fixture** is real knfsd in Docker (`apps/desktop/test/nfs-servers/README.md`). Its `rpc.nfsd` and `rpc.mountd`
  listen on the very numbers the host publishes, so a `GETPORT` answer means something on the host and a cell only moves
  `portmap_port` (§ "The portmap port trick" there). `/secure` can only be refused from macOS, since every path OrbStack
  offers rewrites the source port; the accepting half runs on Linux CI against the container's IP (the measurement: §
  "Reaching /secure" there).
- `volume::testing` (`testing` feature, also re-exported at the root): the fixture's server, params, `connect_insecure`,
  `app_path` (a typed path under the root, joined by the app path's own arithmetic), `scratch_dir_at`, and `clean_deep`,
  for this crate's cells and the write engine's suites (`nfs_transfer_*` in
  `crates/cmdr-operations/tests/backend_suites/`). Those suites read the typed dir at
  `cmdr_operations::testing::std_view` where they still build `std::path` values.
- **Scratch folders share the export root with the seeded tree**, and every worktree on the machine shares the stack, so
  a cell that lists the root skips `SCRATCH_PREFIX` names: another run's cell can be mid-flight there, and a cell that
  fails or hits the nextest cap never reaches its `clean_deep`. `scratch_dir_at` sweeps scratch folders older than an
  hour (read off the name's own timestamp), so those leftovers don't pile up.

## Not built

Deliberately out, so a reader doesn't take the gap for a bug: NFSv4, Kerberos, NLM locks, NFS over UDP, and WebNFS
public handles; Bonjour discovery of NFS servers (the Servers list says so in one line instead); `._` sidecars, read or
written; a link whose target is absolute or leaves the export (shown as a link, opening it is `NotSupported`);
background indexing and thumbnails past what `read_range` gives; server-side copy (v3 has none); and `MKNOD`, `LINK`,
and `SYMLINK`.

## The public surface is capped

Every module is private, so all 10 promises arrive as root re-exports (`cmdr-git`'s shape), and both other buckets are
zero: `NfsServer`, `NfsIdentity`, `NfsConnectionParams`, `NfsConnectError`, `NfsVolume`, `connect_nfs_volume`,
`list_exports`, `guess_identity`, `NfsIdentityGuess`, and `NfsIdentitySource`. The app needs each one: the params to
dial and save a place, the error to map onto `ServerConnectOutcome`, the volume to register and to edit live
(`sharing_connection`, `set_auto_reconnect`, `set_start_folder`), and the two discovery calls for the add form.
`index-crate-isolation` is pinned at exactly 10 / 0 / 0 (measured 2026-10-20). `volume::testing` rides the root as
`testing` only under the `testing` feature, for the app's Docker suites.
