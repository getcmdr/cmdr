# Favorites (backend) details

User-editable favorites. The frontend's favorites menu (⌃D) is fully user-owned: add, remove,
rename, reorder, and assign letter shortcuts. This module owns the ordered `favorites.json` store; the IPC layer
(`commands/favorites.rs`) is a thin pass-through. Read `CLAUDE.md` first for the
must-knows.

## What it replaces

Favorites used to be a hardcoded `Vec<LocationInfo>` of four folders, computed fresh on every
`get_favorites()` call with no write path. Now `get_favorites()` (in the macOS and Linux arms,
`crates/cmdr-volumes/src/discovery/platform/macos/mod.rs` and `crates/cmdr-volumes/src/discovery/platform/linux/mod.rs`) reads `favorites::store::list()` and maps each entry to a
`LocationInfo` with `category: Favorite`. The frontend already tells favorites apart from volumes via
`category`, so no extra "user-removable" flag is needed: every favorite is now a user favorite.

## On-disk shape

`favorites.json` in the app data dir, typed in `model.rs`:

```json
{
  "_schemaVersion": 1,
  "favorites": [
    { "id": "9f1c…", "path": "/Applications", "name": "Applications", "shortcut": "A",
      "volume": { "id": "root", "root": "/", "name": "Macintosh HD" } },
    { "id": "a83e…", "path": "/Volumes/testshare/docs", "name": "docs",
      "volume": { "id": "smb-testshare-…", "root": "/Volumes/testshare", "name": "testshare on testnas.local" } }
  ],
  "volumeShortcuts": { "root": "C", "network": "S", "smb-testshare-…": "T" },
  "defaultLetters": 1
}
```

- `id`: a random UUID minted on add, never derived from `path`. The frontend exposes it as
  `LocationInfo.id = "fav-<id>"`.
- `path`: the folder as an app path, spelled the way it was when last seen live: an OS path for a
  mounted volume, a `scheme://` path for a server or a phone.
- `name`: the display label. Defaults to the path's filename on add; the user can override via
  rename.
- `shortcut`: an optional uppercase ASCII letter, the favorite's picker letter (§ Picker letters).
  Omitted for unassigned and older entries.
- `volume`: which volume the folder lives on (`cmdr_fs::volume::FavoriteVolume { id, root, name }`), as it was when
  the favorite was added or last claimed. The id is the registry id, the same identity a tab's
  `volumeId` carries, so a saved share, server, or phone names its row even while offline. `root` is
  what `path` sits under, which is what lets the listing rebase a mount-rooted favorite onto a moved
  mount point. `name` words a pick when the volume has no row at all. Absent on an entry written
  before the field existed until a listing claims it (§ Claiming legacy entries).

Order in the array is the display order.

Beside the list: `volumeShortcuts`, the picker letters of every row that isn't a favorite, by
volume id (omitted while empty), and `defaultLetters`, which set of default letters the store was
offered (absent reads `0`). Both additive, so no schema bump.

**No schema bump for `volume`** (stays 1): the field is additive and optional, exactly like
`shortcut`. A bump would be actively harmful: `read_store_from_path` QUARANTINES a version mismatch,
so a beta user who downgrades would lose their whole list. An older build ignores `volume` (serde
ignores unknown fields; there's no `deny_unknown_fields`), drops it on its next write, and the next
newer build re-claims it.

## Seed-once contract

`favorites.json` existing means "already initialized." Four states:

- **File absent** (`read_store_from_path` returns `None`): first launch. Seed the platform defaults
  and write them. This is the only path that ever writes defaults.
- **File present, non-empty**: read verbatim.
- **File present, empty list**: the user cleared every favorite. Read verbatim (stays empty). Never
  re-seed.
- **File present but unreadable, corrupt, or wrong `_schemaVersion`**: set aside (`../state_recovery/DETAILS.md`,
  which also tells the person once, and holds the file against every write when the set-aside can't happen), then read
  as
  `Some(empty)` (NOT `None`). A broken file is "initialized but unreadable," so we must not re-seed
  the defaults over a user who had intentionally cleared their list.

Existing beta users (data dir present, no `favorites.json` yet) hit the absent branch on the first
launch after the update and get the platform defaults seeded, so there's no regression from the old
hardcoded behavior.

Platform defaults (`platform::default_seed`, one arm per OS, platform-native per `design-principles.md`):

- macOS: `/Applications`, `~/Desktop`, `~/Documents`, `~/Downloads` (the previous hardcoded four).
- Linux: Home, then the Desktop, Documents, and Downloads folders wherever `user-dirs.dirs` puts them
  (`crates/cmdr-os-shell/src/platform/xdg_user_dirs.rs`: a German desktop's `~/Schreibtisch`), English `~/Desktop` and so on when the file
  names none; one the file points at the home folder isn't seeded.
- Windows: User folder, then the Desktop, Documents, and Downloads known folders wherever Windows keeps them
  (`dirs`, which asks `SHGetKnownFolderPath`), so a moved folder or OneDrive's folder backup
  (`%USERPROFILE%\OneDrive\Documents`) seeds right; `home\<name>` only when Windows names none. ❌ Never "Home" for the
  first row: on Windows 11 that's File Explorer's landing page, a different place
  (`docs/notes/windows-port/copy-decisions.md` § Glossary).

Seeded names are English on every OS and in every UI language: a name is written to
`favorites.json` once, and it's the user's to rename from then on. Localizing the seed would need
the UI language at first launch, before any window has resolved it.

## Operations (pure core)

All in `store.rs`, unit-tested without disk or an `AppHandle`:

- `add(path, name?, volume)`: dedups by `(volume.id, path under volume.root)` when both sides know
  their volume, else by normalized path, so one share mounted at `/Volumes/testshare` and later at
  `/Volumes/testshare-1` is one favorite, and a legacy entry meets its own re-add. A re-add moves the
  existing entry to the end, keeps its id (applying a `name` override if given), and takes the add's
  `path` and `volume` (the root and name may have moved). A fresh add appends with a UUID id and a
  label defaulting to the path's filename. Move-to-end (not move-to-top) because favorites are a
  curated, ordered list, not a recency stack: a re-add shouldn't reshuffle the user's deliberate
  ordering more than necessary.
- `claim_volumes(claims)`: fills the `volume` of each named entry ❗ only where it's still `None`
  (§ Claiming legacy entries). Not a user gesture: `mutate_and_persist` takes a `StoreChange`, and
  `Claimed` reports nothing to analytics.
- `remove(id)`: drops by id. No-op if absent.
- `rename(id, name)`: updates the label by id. No-op if absent.
- `reorder(ordered_ids)`: reorders to match the given id list. Unknown ids are ignored; favorites
  whose ids are missing from the list are appended in their current relative order, so a partial or
  stale order from the frontend never drops an entry.
- `set_shortcut(id, shortcut)` / `set_volume_shortcut(volume_id, shortcut)`: a favorite's or any
  other row's picker letter (§ Picker letters).
- `follow_share_move(old_id, moved)`: an SMB share whose server moved, at its first mount at the new
  address (`crates/cmdr-network/src/smb_move_landing.rs`). Re-keyed BY VOLUME ID, with the path rebased from the favorite's
  own root onto the new mount path. ❌ Never by path prefix: a share's paths are OS paths, and another
  server's same-named share may hold the old mount point by then. Until that mount, the favorite keeps
  the old id, which still names the saved share and dials its new address.
- `follow_server_move(old_prefix, new_prefix, moved)`: a saved server moved to a new address
  (`../server_move.rs`), so a favorite on one of its places takes the place's new `FavoriteVolume`
  (id and name), and every `root` and `path` spelled under the old app prefix is respelled under the
  new one, by whole segments (`cmdr_fs::volume::app_paths::rebase`). A legacy entry with no volume
  yet moves its path too, so the claim pass finds the place. The favorite's own id, label,
  shortcut, and position stay. A moved place's own picker letter follows it to the new id, as does a
  moved share's in `follow_share_move`. `StoreChange::FollowedServerMove`, so it reports nothing to
  analytics: the person edited a server, not their list.

`normalize_for_dedup` strips a single trailing `/` (but keeps root `/`), so `sftp://u@h:22/` and
`sftp://u@h:22` are one root while `…/srv/data` and `…/srv/data-1` stay two. Case-sensitivity is a known
limitation, same as `go_to_path/history.rs`: on case-insensitive APFS `/Users/x/Foo` and
`/Users/x/foo` compare unequal (worst case: a duplicate-looking row). We don't `canonicalize()` (it
would resolve symlinks and require the path to exist).

## Picker letters

`letters.rs`. Any row of the location picker (⌥F1 / ⌥F2) can carry an A–Z letter, like drive
letters in Total Commander: a favorite, a drive, a cloud drive, the Servers row, a saved place, a
phone (getcmdr/cmdr#560, a user with ~10 SMB shares jumping between them all day).

- **One letter space.** A favorite's letter is its `shortcut`; every other row's is in
  `volumeShortcuts`. Assigning a letter takes it off whichever row held it, favorite or not, so a
  keypress is never ambiguous.
- **By volume id**, the same identity a tab carries, so a row's letter survives its share
  disconnecting, a restart, and an update. A saved place that isn't connected keeps its letter, and
  pressing it dials the place like a click does. The setter takes any id, a row that isn't listed
  right now included. A place whose server moves takes its letter to the new id.
- **Forgetting frees the letter.** A row gone for good gives its letter back
  (`store::forget_volume_letters`): `forget_server` frees the place's id, and
  `forget_saved_smb_host` frees the host's id and every saved share's place id
  (`known_shares::place_id`). Without it the letter stayed reserved for a row that no longer
  exists. A removed favorite needs nothing: its letter is its own `shortcut` and leaves with it.
  ❌ Never on a disconnect: a saved place that's away keeps its letter (above).
- **❗ A letter pins a saved server** (`set_volume_shortcut`, through `saved_servers::set_pinned`),
  and clearing it leaves the pin. Why (lead decision, 2026-12-04): the switcher lists a saved place
  only while it's connected or pinned, so an unpinned server's letter would vanish with its row the
  moment it disconnects, and the key would open nothing exactly when dialing is what it's for. A
  letter is a promise that the key always works, so the row has to stay. The clear doesn't unpin
  because the pin may predate the letter, and the person can still unpin from the row's menu; a
  leftover pin costs one listed row, while guessing wrong would hide a server they pinned on purpose.
  The rule lives in the command, ❌ not `letters.rs`: the store module stays free of the server
  stores (`saved_servers` and `favorites` don't name each other).
- **Published as one map beside the rows**: `volumes-changed` and `list_volumes` carry
  `shortcuts`, row id → letter (`fav-<id>` for a favorite, the volume id otherwise), built by
  `store::row_shortcuts` and read off the async runtime (`store::published_row_shortcuts`). ❌ Not
  a field on each row: the Servers row (`network`) is the frontend's own, synthesized in
  `navigation/volume-grouping.ts`, so no listed row could carry its letter.
- **Default letters** (`platform/`): `C` for the boot disk (`root`, the Windows drive letter
  people from Total Commander expect), `S` for Servers, `I` for iCloud Drive on macOS, and each
  seeded favorite's own (macOS: Applications `A`, Desktop `D`, Documents `O`, Downloads `W`; Linux
  Home `H`, Windows User folder `U`).
- **❗ Defaults are their own, versioned step**, ❌ not part of the seed, because the seed only
  reaches a new install (§ Seed-once contract). `load_or_seed` runs `apply_default_letters` on
  every load, and it acts once per `CURRENT_DEFAULT_LETTERS`: a default lands only where its
  letter is free AND its row has none (a favorite counts as the default row when its path is the
  seeded path). So a letter the user set always wins, and a default the user cleared stays
  cleared. Bump the constant to offer a new set once. (A downgrade drops `defaultLetters` with the
  rest of the unknown fields, so the next upgrade offers the set again; the free-letter rule keeps
  that harmless.)
- **IPC**: `set_favorite_shortcut(id)` and `set_volume_shortcut(volume_id)` both answer
  `SetShortcutError`. The frontend's one door to both is
  `src/lib/file-explorer/navigation/row-letters.svelte.ts`.

## Persistence and concurrency

- In-memory cache: `OnceLock<Mutex<Option<FavoritesStore>>>`. `None` until first access loads (and
  lazily seeds) from disk.
- `DISK_LOCK` (a separate `Mutex<()>`) serializes the read-modify-write cycle so concurrent commands
  can't clobber each other. `load_or_seed` re-checks the cache under the disk lock so two concurrent
  first-access callers can't both seed.
- Atomic writes via `cmdr_fs::durable::durable_write_json` (write-tmp + fsync + rename + parent-dir fsync),
  the same data-loss-class discipline the rest of the app uses.
- The disk lock is never held across an `.await`; the in-memory guard is always dropped before any
  `fs` call. (The commands themselves run the store calls inside `spawn_blocking`, so even the
  synchronous store API never blocks the IPC thread.)
- `list_cached()` is the never-waiting read: a `try_lock` on the in-memory cache alone, answering
  `None` when the cache is still cold or another thread is mid-mutation. It exists for the Dock tile
  menu, which AppKit builds on the main thread while the Dock holds the user's mouse-down, so ❌ it
  must not fall back to `list()` on a `None` — that seeds the file behind the disk lock. The
  guard-never-held-across-I/O rule above is exactly what makes the `try_lock` sound. Full contract:
  `../dock/menu/DETAILS.md`.

## IPC contract (`commands/favorites.rs`)

Thin async pass-throughs. The adding, removing, renaming, and reordering ones run in `favorite_gate.rs`, which the
agent tool calls too; the letter ones are the commands' own. Each is `blocking_typed_result_with_timeout` (5 s, the write tier) since the
store write touches the filesystem. After persisting, each re-emits `volumes-changed` via
`volume_broadcast::emit_volumes_changed()` so both panes' menus refresh live
(subscribe-don't-poll). Listing rides the existing `list_volumes` / `volumes-changed` path, so
there's no `list_favorites` command.

- `add_favorite(path: String, name: Option<String>) -> Result<(), AddFavoriteError>`
- `remove_favorite(id: String) -> Result<(), DeadlineError>`
- `rename_favorite(id: String, name: String) -> Result<(), DeadlineError>`
- `reorder_favorites(ordered_ids: Vec<String>) -> Result<(), DeadlineError>`
- `set_favorite_shortcut(id: String, shortcut: Option<String>) -> Result<(), SetShortcutError>`
- `set_volume_shortcut(volume_id: String, shortcut: Option<String>) -> Result<(), SetShortcutError>`

Remove, rename, and reorder answer in `DeadlineError` (`cmdr_fs::deadline`) rather than a vocabulary of their own,
because the store swallows its own write errors: a favorite that doesn't reach disk still applies in
memory, so a missed deadline (or a panicked blocking task) is the only thing they can report.
`add_favorite` can also REFUSE (§ The add gate), so it owns `AddFavoriteError`: the same two
deadline variants plus `NotAPlace` and `PlaceNotConnected`. The error-type map is
`docs/guides/error-handling.md`.
The two letter setters own `SetShortcutError` because they also reject anything other than
one ASCII letter (or `None`), including untrusted IPC callers, and `set_volume_shortcut` refuses a
favorite's row id (`NotAVolumeRow`).

Registered in the `ipc.rs` manifest, which feeds both runtime dispatch and the specta types.

## The read side

The listing builds a favorite row in two stages (`crates/cmdr-volumes/src/discovery/favorite_probe.rs` header), because neither alone sees
enough. ❗ Every stored favorite publishes a row, a missing or offline one included: hiding is what
made favorites on an unmounted share silently vanish.

**Stage 1, discovery** (each `crates/cmdr-volumes/src/discovery/platform/` arm's `favorite_location`). Blocking,
under `discover_local`'s 2 s timeout, so it may look at the disk but ❌ never at a network path:

- The containing mount's fs type comes from the mount-table snapshot the listing already took
  (lexical, can't hang), so there's no per-favorite `statfs`.
- `target::on_disk` decides whether the folder may be stat'd: a `scheme://` path and a folder under
  a network mount are `Unchecked`; (macOS) a TCC-protected folder while the FDA gate is pending is
  `Assumed`; only a folder on a local disk gets `exists()` → `Yes` / `No`. The NSWorkspace icon is asked only
  for `Yes` (it's a call on the path too).
- The row's `favorite_target` is seeded from the store (`FavoriteTarget::discovered`) with a
  provisional reach (`NotFound` for `No`, `Ready` otherwise). The stored volume and the `OnDisk`
  evidence ride along in a `#[serde(skip)]` field for stage 2; they never cross IPC.

**FDA-pending skip (macOS).** Even `Path::exists()` trips a macOS TCC popup for the
protected-folder service once the bundle is registered with tccd, which is exactly the
onboarding-flood the FDA modal exists to prevent. So while the gate is pending, a folder where
`restricted_paths::tcc_paths::is_potentially_tcc_restricted(path)` is true is taken on trust
(`Assumed`: reach `Ready`, and enough evidence for a boot-volume claim, since these are home
folders on the local disk). ❗ Without that, the seeded `~/Desktop`, `~/Documents`, and
`~/Downloads` (no stored volume yet) read "not found" all through onboarding. The gate is pending
only until the person answers the FDA question (a decline clears it too). Non-protected paths are still checked (for example `/Applications`
can be absent on slim systems). Linux has no TCC, so its twin has no gate.

**Stage 2, the reach pass** (`reach.rs::annotate`). Runs inside `volume_listing::complete` AFTER
registry enrichment, so every row's `connection_state` and `capabilities` are final, and reads rows
plus two in-memory settings (`ReachFacts`: MTP's manager bit, `adb::volume_wiring::is_adb_enabled`),
❌ never a disk. Per favorite: the target is the stored volume id, or a claim (§ Claiming legacy
entries). With a row for that id, `volume_root` is the row's path, a mount-rooted volume
(`VolumeScheme::is_mount_rooted`: root, local, path, SMB, cloud) has the favorite's `path` REBASED
from the stored root onto the row's (a share back at `/Volumes/testshare-1`, a renamed drive), and a
server or phone path stays verbatim (it's in that namespace; an edited remote root doesn't move it, and a server that
moved to a new address respells it in the store, `follow_server_move`).
Discovery's `OnDisk::No` counts only when no rebase happened, since it probed the stored path.

The reach table, one decision site:

- Row live (`connection_state` `None`, `Direct`, or `OsMount`), or a device row that's registered and
  ready → `Ready`, unless discovery saw the folder gone → `NotFound`. A path no longer under the
  row's root → `NotFound`.
- Row `Saved`, `Disconnected`, `NeedsSignIn`, `NeedsHostKeyApproval` → `Connects`: the pane's own
  views (place-connect, the reconnect banner, the sign-in and host-key sheets) take it from there.
- Device row listed but unregistered (an ADB phone not dialed yet), or `WaitingForAuthorization` →
  `Connects` (the pane's device view dials or waits for the tap).
- Device row `Unavailable { reason }` → `Unplugged { device: phone, reason }`.
- No row, MTP or ADB with its setting off → `AccessOff { backend }`; on → `Unplugged { phone }`, or
  `Unplugged { storage }` when the same MTP device is listed under another storage id (a swapped
  card, `mtp_ids::device_id_of_volume`).
- No row, root / local / path / cloud → `Unplugged { drive }` (also an NFS or AFP mount that's gone).
- No row, SMB / SFTP / WebDAV / S3 → `Forgotten`: nothing saved knows the id. Forget keeps the
  favorite, and the same place coming back mints the same id and revives it.
- No target at all (an unclaimable legacy entry) → `NotFound`.

## Claiming legacy entries

An entry written before `volume` existed (`volume: None`) is claimed lazily by the reach pass, ❌
never at load: load stays syscall-free and `AppHandle`-free.

- The claim is the NON-favorite row whose path is the deepest whole-segment prefix of the
  favorite's path (mount rows, the boot volume, cloud folders, saved SMB rows at their last mount
  path, server places, device storages).
- ❗ **Claim only from evidence.** The boot volume claims a folder only when discovery SAW it
  (`OnDisk::Yes`) or took a TCC-protected home folder on trust while the FDA gate is pending
  (`Assumed`). Otherwise `/Volumes/testshare/docs` on an unmounted share nobody saved would be
  claimed by `/`, written down, and read "not found" forever after the share comes back. Any other
  row names the volume by being there.
- Claims persist through `store::claim_volumes`, which fills `None` only, reports nothing to
  analytics, and emits no `volumes-changed` (the published row already shows the claimed facts). It
  writes a file, so `complete` runs it on the blocking pool, off the listing path; one that doesn't
  land is re-made by the next listing.
- A legacy favorite nothing can claim stays `volume: None` and reads `NotFound`, visible and greyed,
  and claims itself the first time its share is mounted.

## The add gate

A favorite points at a folder on a VOLUME the app can name: a local drive, an SMB share, an SFTP /
WebDAV / S3 place, or an MTP / ADB phone. `add_favorite` enforces that and records which volume,
and `favorite_gate.rs::favorite_volume_for` is the one place the rule lives.

**Why it has to exist.** The read side resolves every favorite through its stored volume id, the
same identity a tab carries, so a favorite with no volume behind it could never say where it
points or dial anything. Without a gate a `search-results://`, archive-inner, `.git`-portal, or
Servers list path would be written down with nothing able to reopen it.

**What it reads**, typed questions only, ❌ not one test on the path string:

1. `VolumeManager::path_routes_over_its_parent()`. An archive-inner or `.git`-portal path resolves to
   the parent DRIVE while the path itself has no folder of its own there. Same reading the
   write-op router and the agent's `WritableDestination` take.
2. **A folder on a connected network mount answers without the server**
   (`favorite_volume_on_network_mount`). The cached mount table (`volume_listing::network_mount_under`,
   `getfsstat(MNT_NOWAIT)` / `/proc/mounts`, lexical) names the network mount the path sits on, and
   if the registry holds a place backend AT that mount point (`find_by_root`), that's the volume,
   named as its switcher row is. ❗ AT, ❌ never above: a mount nested inside a registered share is
   another filesystem, and a prefix match would give it the share's id. On Linux a GVFS share names
   its own folder, ❌ never the one FUSE root serving them all (`crates/cmdr-volumes/src/discovery/platform/linux/DETAILS.md` § "A path
   inside a GVFS share resolves to the share"). Tests inject the resolver to see whether the gate
   asked it, ❌ not a zero deadline: Linux's lexical resolver beats the timer. Local disks skip this (their
   `statfs` is cheap, and the resolver knows a cloud folder on the boot disk is its own row); a miss
   goes on to step 3, never a refusal.
3. The canonical resolver (`location/path_volume.rs::resolve_path_volume_with_timeout`): protocol arms for `mtp://`,
   `adb://`, `sftp://`, `webdav://`, `s3://` (each from cached state, never dialing), `smb://` → the
   Servers list, the mount table otherwise.
4. **The volume must CONTAIN the path**, by whole segments (`cmdr_fs::volume::app_paths`). A scheme
   with no protocol arm (`search-results://`) reaches the mount table, which walks UP to `/`, and `/`
   doesn't contain it. That keeps the rule generic instead of a list of schemes to extend.
5. **The volume must be REGISTERED, and its backend admitted** by `backend_holds_favorites`, an
   EXHAUSTIVE match on `BackendKind` (❌ no `_` arm, so a new backend is a compile error here
   rather than a silent yes): `Local | Smb | Sftp | Webdav | S3 | Mtp | Adb` yes, `Archive |
   GitPortal` no. Registered means the folder was seen live. An unregistered saved place or listed
   device (a server that isn't connected, a phone not dialed yet) answers
   `AddFavoriteError::PlaceNotConnected`, so MCP can say "connect first"; anything else
   unregistered (the Servers list) answers `NotAPlace`.

It answers `FavoriteVolume { id, root, name }` from the resolved row. On macOS the resolver names an
SMB share the way its switcher row does ("testshare on testnas.local", `cmdr_network::smb_share_label`),
so a pick after the share is forgotten says which server it means; a bare share name couldn't. An OS-mounted SMB share
served by `LocalPosixVolume` reports `BackendKind::Local`, which is admitted like any drive.

**A folder on a share nothing saved saves the share** (D2; the writers: `crates/cmdr-network/DETAILS.md` § "Saved SMB shares").
A Finder-mounted share has no `known-shares.json` row, so once it unmounts nothing could dial the
favorite. For an SMB-scheme volume, `add_favorite` calls
`cmdr_network::smb_saved_shares::remember_favorited_share` before persisting: the server, port, share, and
account from the live mount's source, the gate's volume id, `pinned: false`, and ❗ an existing row
left exactly as it is (pin and account included). Visible effect: the share appears in the Servers
list, unpinned. Its password lives in Finder's Keychain item, so the first offline pick asks once
through the sign-in sheet. A GVFS share (Linux) reads the same fields off its folder name.

**Why step 2 sits in the gate and not in the shared resolver** (cmdr-reports#40, ERR-GQ6HQ: a share
answering in 2–2.6 s ran the resolver's `statfs` past its 2 s deadline, and the add failed). The gate
needs only `{ id, root, name }`, which the table and the registry give exactly. `resolve_path_volume`
hands the frontend a whole `LocationInfo` (icon, read-only, fs type) that only the `statfs` path
fills, so a registry answer there would publish a thinner row than discovery does.
`remember_favorited_share` reads the same cached table (`volumes::smb_mount_info_at` on macOS), so
the save after the gate doesn't wait on the server either.

**A resolver timeout is not a refusal.** It means the gate could not classify the path, so
`add_favorite` returns `AddFavoriteError::TimedOut` and does not persist anything; the frontend
words that one as "slow to respond, try again" (`add-favorite-folder.ts`), apart from every other
failure. A save that misses its own deadline answers `TimedOut` too and logs under `favorites`. Resolver-correctness
tests inject a generous filesystem timeout because a saturated blocking pool can spend the production
two-second budget waiting to schedule an otherwise fast mount-table read; a separate synthetic resolver
result pins the typed timeout outcome without depending on scheduler timing. The classification
itself (`favorite_volume_from`) takes the registry lookup as a closure, so its cells run without
touching the process-wide registry.

**Every add surface meets it**, because they all add through `favorite_gate::add_favorite`, ❌ never
`store::add`: the `favorites.add` palette / Go-menu handler and the MCP `favorites` tool by the
command, and the folder-row and `..` context menus from `menu/menu_handlers.rs`. The MCP tool maps
both refusals to `invalid_params` with words naming the rule rather than an internal problem. `rename_favorite` takes no path and
can't move one, so it needs no gate.

**The frontend predicate beside it is a different job, ❌ not duplication.** The favorites menu greys
its "Add current folder to favorites" row out on the pane's own capability reading, which is an
AFFORDANCE: it tells someone up front that this pane can't be favorited. This one is the
ENFORCEMENT, and it's authoritative — the MCP tool and the native menus never go near the frontend.
The frontend's half is `kindCanBeFavorited` / `paneFolderCanBeFavorited` in
`src/lib/file-explorer/pane/volume/volume-capabilities.ts`, reading the pane's ROUTED kind. The two give
the same answer set from different readings (pane kind vs backend kind: `local`, `smb`, `sftp`,
`webdav`, `s3`, `mtp`, `adb` yes; the Servers list, search results, an archive, and the `.git`
portal no, each switch exhaustive), so a change to one is a prompt to check the other.

## MCP consumer

The MCP `favorites` tool wraps the edits in `favorite_gate.rs`, as the commands do (add / rename / remove / reorder), and
`cmdr://state` `favorites:` reads the favorite rows of the completed listing (id, volume, reach), falling back to
`store::list()` when discovery timed out (`crates/cmdr-tools/src/resources/favorites.rs`). See `crates/cmdr-tools/src/resources/DETAILS.md`.

## Analytics

`mutate_and_persist` reports `favorite_changed` past its no-op guard, with the `FavoriteAction` of a
`StoreChange::Gesture` and the list's size after the change. The change is a required PARAMETER rather than something
inferred from the closure, so a new mutation can't be added without deciding what it reports; `StoreChange::Claimed`
(the listing's legacy-entry claims) reports nothing, since nobody did anything. The other half of the story, `favorite_opened`, is the frontend's
(`src/lib/file-explorer/navigation/favorites-analytics.ts`): this store can't see a navigation. Props and rationale:
`src-tauri/src/analytics/DETAILS.md` § "Starter event set".
