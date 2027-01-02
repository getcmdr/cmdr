package checks

// The public-surface ceiling table behind `RunIndexCrateIsolation`, split out of
// index-crate-isolation.go to keep that file under its length cap. The mechanism
// (`countSurface` and friends) and the dependency-graph half of the check stay there;
// this file is data plus the per-crate rationale for each number.

// surfaceCeilings caps each bucket of the public surface. See each crate's entry in
// surfaceGuardedCrates for what justifies its numbers.
type surfaceCeilings struct {
	// RootPromises is what `lib.rs` exports: a `pub` there says "a host may rely on
	// this forever".
	RootPromises int
	// HandleMethods is the count of `pub fn` on the crate's one handle type, when it
	// has one. Zero (with an empty HandleType) means the crate has no such type.
	HandleMethods int
	// PublicModules is how many modules a host can name a path into, across the
	// whole crate.
	PublicModules int
	// SubsystemItems is every `pub` item inside those modules — the surface the
	// root re-exports don't capture.
	SubsystemItems int
}

// surfaceGuardedCrates are the guarded crates whose public surface is ALSO capped.
// Not every guarded crate is: `cmdr-fs` is deliberately absent, because it's shared
// vocabulary whose whole job is to be named from everywhere, so a count of its `pub`
// items would measure the wrong thing.
//
// HandleType names the one type whose methods get their own bucket, or is empty when
// the crate has no such type. A backend crate doesn't: its API is the `Volume` trait
// it implements, whose methods aren't a promise of its own.
var surfaceGuardedCrates = []struct {
	Name       string
	HandleType string
	Ceilings   surfaceCeilings
}{
	{
		Name: "cmdr-index",
		// Measured 2026-07-31, and each number is where the item-by-item audit
		// landed rather than where the code happened to be. `HandleMethods` is 35
		// rather than the audit's headline 34 because this count includes
		// `Index::builder`, the constructor.
		//
		// Raised once on 2026-08-05, with David's say-so, for ONE new concept:
		// COVERAGE — what the index can't answer for yet, and walking the rest.
		// He asked for the whole surface to be designed together and the ceilings
		// raised to match, rather than a bump per method, so both numbers below
		// carry the full concept:
		//
		//   - `RootPromises` 44 → 47: `CoverageMap` (the answer), `CoverageToken`
		//     (which state of the index it describes), `CoverageDimension` (the
		//     forward-compat axis content search will add itself to).
		//   - `HandleMethods` 35 → 38: `Index::coverage` and
		//     `Index::coverage_token`, both landed, plus ONE reserved slot for
		//     `Index::cover`, the walk half — it takes the frontier a coverage
		//     answer named and fills it in. That slot is spoken for; anything else
		//     arriving in it still has to be argued the same way these were.
		//
		// `Index::cover` landed on 2026-08-05 into its reserved slot, and brought
		// the three types its answer is made of. `RootPromises` 47 → 50:
		//
		//   - `CoverWalk` — the running walk: take batches off it, cancel it,
		//     finish it. A host can't drive a walk without a handle to it.
		//   - `CoveredEntry` — one entry the walk found, in the shape a result row
		//     needs. Decision 3 puts the matching host-side, so this type crossing
		//     the boundary is the whole point: it's what keeps a matcher out of
		//     this crate.
		//   - `CoverOutcome` — what the walk covered, and whether it was cancelled.
		//     The terminal state a search's UI phase reads.
		//
		// Nothing else is owed to the coverage concept. A fourth type here needs
		// the same argument these three did.
		//
		// Raised again on 2026-08-05, with David's say-so, for ONE more concept:
		// WHAT THE INDEX OCCUPIES ON DISK, and dropping all of it. Once a search
		// walks, a machine that indexes nothing still accumulates databases, and
		// the settings screen has to be able to show and reclaim them.
		// `HandleMethods` 38 → 40, and no new root promise (both answer in types
		// the crate already promises):
		//
		//   - `Index::disk_footprint` — the bytes every index database occupies,
		//     read off the FILES rather than the registry, which can't see the
		//     database a walk built and nothing re-registered after a restart.
		//   - `Index::forget_all_volumes` — the whole-index sibling of
		//     `forget_volume`, reaching those same unregistered databases.
		//
		// The concept is closed: measuring and clearing is all of it.
		//
		// Raised again on 2026-08-15, with David's say-so, for ONE item:
		// `CoveragePhase`, which phase of a drive's first index is running.
		// `RootPromises` 50 -> 51. The index owns the order and the path space that
		// classifies a root into it, so a host re-deriving the phase from that root
		// would need its own idea of firmlinks: right on one machine, wrong on the
		// next. It rides one event variant and the status response, which is what lets
		// a window that reloaded mid-index name the running phase instead of waiting
		// out the next boundary. Nothing else is owed to the concept: what each phase
		// is CALLED is the host's, and a second type here needs the same argument this
		// one got.
		//
		// Raised again on 2026-08-23, with David's say-so, `RootPromises` 51 -> 52, for
		// ONE item: `FolderChangeRollup`, carried by `IndexEvent::FolderActivity`. The
		// argument, and why the change-kind enum behind it stays crate-private, is in
		// the audit doc below under "A sixteenth followed".
		//
		// Raised on 2026-09-12, `RootPromises` 52 -> 53, for ONE item on an existing
		// method: `RemovableStop`, what `Index::stop_removable_volume` answers. The
		// method used to return once the stop was REQUESTED, which let an eject
		// unmount a drive while a drain, a scan start's handback, or a half-built
		// start still watched it (the FSKit wedge). A host has to be able to tell
		// "released" from "still releasing" to refuse the unmount, and neither
		// `bool` nor a new `IndexError` variant every other method would then have
		// to match says it. Why, in the audit doc below under "A seventeenth".
		//
		// Raised on 2026-10-06, `HandleMethods` 40 -> 41, for ONE method and no root promise:
		// `Index::follow_volume_move`, the host telling the index a mounted drive was
		// renamed (#157). Nothing on the handle carried "the host moved this volume", and
		// folding it into `resume_after_reconnect` would make one call mean two things by
		// volume kind. Why, in the audit doc below under "A drive whose mount point moved".
		//
		// Raised on 2026-11-14, `SubsystemItems` 156 -> 157, for ONE item:
		// `media_index::predicate::MediaKind::enriches_extension`, the index's own list of
		// formats it enriches, so the About card's "What it shows" row plans from it
		// rather than a second list that missed camera RAWs. Why, in the audit doc below
		// under "The ceiling that keeps this honest".
		//
		// Raised on 2026-12-03, `SubsystemItems` 157 -> 158, for ONE item:
		// `media_index::clip::install::recover`, the host's launch and semantic-search-off
		// call that settles a model swap a crash or I/O error left half done. No existing
		// call fits: `state` must stay cheap, and `downloads` plans fetches. Why, in the audit
		// doc below under "The ceiling that keeps this honest".
		//
		// Raised on 2026-10-26, `HandleMethods` 41 -> 42, for ONE method and no root promise:
		// `Index::scan_skips`, the scanner's own exclusion policy for a path, so Ask Cmdr's
		// live `list_dir` never shows ground the index skipped on purpose (#749). Copying the
		// lists would fork the policy. Why, in the audit doc below under "Ground the scanner
		// skips".
		//
		// Raised on 2026-12-19, `HandleMethods` 42 -> 43, for ONE method and no root promise:
		// `Index::entry`, one entry's row by path, so Ask Cmdr's `folder_sizes` reads a file's
		// size and a path's kind (a link earns no total) without listing a folder per path
		// (#1993 M5). Why, in the audit doc below under "One entry by path".
		//
		// The free `RootPromises` slot (52 of 53) went on 2026-12-15 to ONE item, no raise:
		// `ImageLook`, a look at a few images through the indexing engine with nothing
		// stored, so Ask Cmdr can see a photo while image indexing is off (#1923). The
		// engine is crate-private, so a host can't build one itself, and a scheduler
		// method would feed a look into the passes' own backends, which must never be
		// called concurrently.
		//
		// ⚠️ WHICH BUCKET a grant lands in is not a choice, so read the right counter
		// before assuming you have headroom. A value an event carries always spends a
		// ROOT PROMISE, never `SubsystemItems`. Why, in the audit doc below, under
		// "Which of the check's counters a new item spends is not a choice".
		HandleType: "Index",
		//
		// Raised on 2026-12-23, `HandleMethods` 43 -> 44 and `RootPromises` 53 -> 59, for ONE
		// concept (#2150): reading uncovered folders WITHOUT writing them down.
		// `Index::read_ground` is what search calls instead of `cover`, so that a search never
		// puts back what somebody told the index to leave out. Its six types are the read
		// (`GroundRead`), what it's asked (`GroundRoot`), what it hands over (`GroundBatch`,
		// with `GroundEntry` and `GroundRootSeen` in it), and how it ended (`GroundOutcome`).
		// Why it's neither a flag on `cover` nor `CoveredEntry` again, in the audit doc below
		// under "Coverage".
		// Raised on 2026-12-26 (#2051): what the app says ABOUT an index, which the frontend and the
		// agent tools both read: `StepsAheadMs`, `MediaIndexVolumeState`, `EnableIndexingOutcome`.
		// The tools became a crate, so a type they share with the app has to sit below both. Data
		// alone; the app fills them in. In the audit doc under "What the app says about an index".
		//
		// Lowered on 2026-12-26 (#2177), `SubsystemItems` 158 -> 157: visits left the crate, so
		// only passes write through `ImportanceScheduler::writer_for`, which is private now.
		//
		// Raised on 2026-12-27, `HandleMethods` 44 -> 45, for ONE method and no root promise:
		// `Index::read_files_below`, a folder's files at any depth handed to a caller that can
		// stop at any row, so the About card can say which kinds hold most of a folder's bytes
		// (#1180). Why no other call fits, in the audit doc below under "Every file below a folder".
		Ceilings: surfaceCeilings{
			RootPromises:   62,
			HandleMethods:  45,
			PublicModules:  17,
			SubsystemItems: 157,
		},
	},
	{
		// Measured 2026-08-22, at the extraction, with no headroom. What each item is
		// for: `crates/cmdr-smb/DETAILS.md` § "The public surface is capped".
		//
		// Raised on 2026-09-09, with David's say-so, `SubsystemItems` 18 -> 21, for
		// ONE concept: a mount's ANCHOR, where its mount point sits inside the share.
		// Four items in (`MountAnchor` with its two constructors, and
		// `SmbVolume::exchange_mount_roots_with`), one back (`SmbVolume::new` is
		// `pub(crate)`; outside, a volume is dialed). The app is the caller that got
		// this wrong (ERR-48RZX), so the type that forces the mount path and the
		// anchor to travel together belongs at the boundary the app crosses. The
		// argument item by item: the crate DETAILS section above.
		// Root 15 -> 16 and items 21 -> 22 for `try_open_share` (ERR-SHUSC): why, in
		// that same DETAILS section.
		// Items 22 -> 23 for `connection::probe_server_guid` (one NAS by two
		// addresses proven one share): why, in that same DETAILS section.
		// Root 16 -> 17 for `LinkConsents` (a DFS link's sign-in on another host needs a
		// person's yes, and the app holds the record): why, in that same DETAILS section.
		// Root 17 -> 18 for `SmbEncryption` (#932: "Always require SMB encryption", the
		// app's setting OR the managed policy): why, in that same DETAILS section.
		Name: "cmdr-smb",
		Ceilings: surfaceCeilings{
			RootPromises:   18,
			PublicModules:  4,
			SubsystemItems: 23,
		},
	},
	{
		// Measured with this check's own `countSurface`, and set to exactly what the
		// crate exposes — no headroom, so the first widening is a conversation rather
		// than a silent drift.
		//
		// Three public modules is the whole tree a host can name a path into: `auth`
		// (for `AuthRungUsed` and `UnattendedReconnect`), `transport` (for
		// `HostKeyPrompt` and its kind), and `volume` (for `approve_host_key`,
		// `HostKeyApproval`, and the `testing` fixtures). ❗ `errors`, `extensions`,
		// `known_hosts`, `params`, and `trust` stay `pub(crate)`, and the three types
		// the app needs from them arrive as root re-exports: `trust` and `known_hosts`
		// hold the man-in-the-middle decision, which nothing outside this crate has
		// any business reaching into.
		//
		// 27 items. The two per-server switches cost three
		// (`auth::UnattendedReconnect`, `SftpVolume::set_auto_reconnect`,
		// `SftpVolume::unattended_reconnect`), and narrowing `transport`'s
		// `presented_host_key` to `pub(crate)` (it returned a `pub(crate)` type, so
		// nothing outside could call it) gave one back. Saving an edit to a connected
		// place costs two, `SftpVolume::sharing_connection` and
		// `SftpVolume::set_redial_params`, and neither fits a disposition: the app
		// wiring calls both (no gate, no delete), only this crate can build an
		// instance over its private connection state (no facade), and they can't fold
		// into one, because the instance is built BEFORE the edit is checked while the
		// redial params may only move once it is accepted.
		//
		// Signing in with a picked key costs a net two: the vocabulary the app's wiring
		// and its IPC share (`auth::{AcceptedMethods, SignInWith, SignInRound,
		// SignInReason, SignInRefusal}` with their three questions, `SignInAnswer`,
		// `sign_in_to_sftp_volume`, `SftpVolume::{sign_in, redial_params}`), paid for by
		// narrowing the ladder, the reconnect policy, and the dial to `pub(crate)`.
		//
		// RAISED 29 -> 30 for `SftpVolume::home_folder`: a server with no start folder
		// opens in the account's home. Only this crate can ask the server for it, and only
		// the app holds the root and start folder it's weighed against.
		//
		// Item-by-item, and what each module is for: `crates/cmdr-sftp/DETAILS.md`
		// § "The public surface is capped".
		Name: "cmdr-sftp",
		Ceilings: surfaceCeilings{
			RootPromises:   10,
			PublicModules:  3,
			SubsystemItems: 30,
		},
	},
	{
		// Measured 2026-09-01, at the crate's first landing, and set to exactly
		// what it exposes. A WebDAV volume needs no host-key or auth-rung
		// vocabulary, so the whole promise is the params, the typed connect
		// error, the volume, its one unattended-reconnect answer, and the
		// constructor; `volume` is the only public module, and `volume::testing`
		// exists only behind the `testing` feature. Saving an edit to a connected
		// place adds two, `WebdavVolume::sharing_connection` and
		// `WebdavVolume::set_redial_root`, for the reasons `cmdr-sftp`'s entry gives
		// for its twins. Item-by-item:
		// `crates/cmdr-webdav/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-webdav",
		Ceilings: surfaceCeilings{
			RootPromises:   6,
			PublicModules:  1,
			SubsystemItems: 10,
		},
	},
	{
		// Measured 2026-10-01, when the crate first exposed a volume (connect
		// and browse), and set to exactly that. `cmdr-webdav`'s shape plus two:
		// `S3Provider` (the connect form's preset, which the host maps its saved
		// entry onto) and `InvalidProvider` (a preset that can't make an
		// endpoint, refused before anything is dialed). `volume` is the only
		// public module; `volume::testing` exists only behind the `testing`
		// feature. Item-by-item: `crates/cmdr-s3/DETAILS.md` § "The public
		// surface is capped".
		//
		// RAISED 8/1/8 -> 9/2/15 for cost estimates: `pub mod cost` (the price
		// table, `Workload`, `Estimate`, `LineItem`, `PriceTableError`) plus
		// `S3Volume::cost_workload` and `copies_on_server_from`. Wider is the
		// better design here: how many requests a write sends is this crate's
		// knowledge, so counting them beside the write paths keeps the two from
		// drifting apart, which an app-side copy of the counts would invite.
		//
		// RAISED 15 -> 16 for `volume::follow_account_move` (#545): the record of
		// unfinished uploads is keyed by endpoint, and only the app knows that a
		// server at a new address is the same storage, so it tells the crate. An
		// address-free key would hand one server's records to another sharing a key
		// id, which is worse.
		Name: "cmdr-s3",
		Ceilings: surfaceCeilings{
			RootPromises:   9,
			PublicModules:  2,
			SubsystemItems: 16,
		},
	},
	{
		// Measured 2026-10-20 and set to exactly that. The WebDAV shape, minus
		// the unattended-reconnect answer (an NFS place has no secret, so it
		// never waits on one), plus what an export needs: the server it's on
		// (`NfsServer`), who it acts as (`NfsIdentity`), and the add form's two
		// questions before a place exists (`list_exports`, `guess_identity`,
		// `NfsIdentityGuess`, `NfsIdentitySource`). EVERY module is private, so
		// all ten promises arrive as root re-exports (`cmdr-git`'s shape).
		// Item-by-item: `crates/cmdr-nfs/DETAILS.md` § "The public surface is
		// capped".
		Name: "cmdr-nfs",
		Ceilings: surfaceCeilings{
			RootPromises:   10,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-09-05, at the extraction, and set to exactly what the crate
		// exposes — no headroom, so the first addition has to be argued for.
		//
		// EVERY module is private, so a host can name no path into this crate at all
		// and all 11 promises arrive as root re-exports. That's why both other buckets
		// are zero, and it's the tightest shape any backend crate here has taken:
		// `GitPortal`'s own methods are reachable but unmeasured, so the item-by-item
		// argument in the crate's `DETAILS.md` is what holds them, not this number.
		//
		// The 11 serve four callers, and a new one should name which:
		// browsing (`GitPortal`, `GitPortalVolume`, `portal_route`), the chip
		// (`RepoInfo`, `repo_info`, `RepoHandle`), the status column (`EntryStatus`,
		// `EntryStatusCode`, `list_status`), and reporting a change
		// (`GitStateSink`, `no_git_state_sink`).
		//
		// LOWERED 12 -> 11 on 2026-09-05, no conversation needed because a tightening
		// isn't a loosening: `virtual_category_prefixes` lost its only caller when the
		// post-change listing refresh started matching by CANONICAL worktree root
		// instead of by string prefix, and this crate keeps no promise nothing reaches.
		//
		// Raised 11 -> 13 on 2026-11-14, David's go (#1188): `path_status`, `PathStatus`.
		// Item-by-item: `crates/cmdr-git/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-git",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-09-05, at the extraction, and set to exactly what the crate
		// exposes — no headroom, so the first addition has to be argued for.
		//
		// The session layer is most of this crate and NONE of it is a public module:
		// `connection` is private, so all 12 of its names arrive as root re-exports,
		// which is why the root bucket is large and the subsystem one tiny. Two public
		// modules is the whole tree a host can name a path into: `volume` (for
		// `MtpVolume`) and `virtual_device`.
		//
		// 10 of the 12 subsystem items are `virtual_device`'s, which reads oddly for a
		// fixture and is deliberate: the fake phone sits behind `virtual-device` rather
		// than `testing`, so the E2E build ships it and the counter measures it.
		//
		// 21st root promise (2026-10-28, David's OK): `MAX_NAME_UNITS`, re-exported
		// from `mtp-rs` 0.36.0, so the app's proposal-time phone-name check reads the
		// one limit the device layer refuses past instead of its own copy of 254.
		//
		// Back to 20 (2026-12-02): `MtpDeleteScope` went with the recursive delete
		// nothing called; `delete_object` stops at one node.
		//
		// Item-by-item, and which of the four audiences each one serves:
		// `crates/cmdr-mtp/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-mtp",
		Ceilings: surfaceCeilings{
			RootPromises:   20,
			PublicModules:  2,
			SubsystemItems: 12,
		},
	},
	{
		// Measured 2026-08-03, at the extraction, and set to exactly what the crate
		// exposes — no headroom, so the first addition has to be argued for.
		//
		// A backend's API is the `Volume` trait it implements, which is `cmdr-fs`'s
		// promise rather than this crate's, so everything counted here exists for one
		// of exactly three callers, and a new item should name which:
		//
		//   - the boundary detector the host routes with, parent-aware confirm
		//     included (`boundary`, 7 of the root promises),
		//   - the reading core the host's archive-edit driver and file viewer parse
		//     and stream through (`read`, 23 of them),
		//   - `ArchiveVolume` itself (with both constructors: `new_at`, the typed one the
		//     host routes with since 10c, beside `new`, which goes with its last
		//     `std::path` caller), plus `mutator` and `active_watch_count`.
		//
		// Four public modules is the whole module tree a host can name a path into:
		// `boundary`, `read`, `volume`, `watch`. `mutation` is private and reaches the
		// root only as the `mutator` re-export; `test_fixtures` is `testing`-gated and
		// counts apart.
		//
		// Raised to 34 module items on 2026-12-26 for extracting a whole archive (#728):
		// `volume::TopLevel`, what `ArchiveVolume::top_level` answers. The write engine's extract
		// and the agents' `extract_archive` both read the top of an archive, and one sorting of it
		// (what lands, the links, the unusable names) keeps them from drifting.
		Name: "cmdr-archive",
		Ceilings: surfaceCeilings{
			RootPromises:   33,
			PublicModules:  4,
			SubsystemItems: 34,
		},
	},
	{
		// Measured 2026-10-12, at the extraction, and set to exactly what the crate
		// exposes, with no headroom (David approved the rule in the #301 plan). What
		// each item is for, grouped by who calls it: `crates/cmdr-listing/DETAILS.md`
		// § "The public surface is capped".
		//
		// `HandleMethods` counts `Listings::builder` and `Listings::detached` (the
		// constructors) and `flush_pending_diffs`, which only the `playwright-e2e`
		// feature compiles. `host` is the one public module; its eight seam files are
		// `pub(crate)` and reach a host only through `host`'s re-exports, which is
		// what `SubsystemItems` counts. `testing` is gated and counts apart.
		//
		// `RowSpan` and `OnNoMatch` are named argument types that replaced
		// confusable positional `usize` / `bool` pairs on `file_range` and
		// `set_name_filter_guarded`.
		//
		// 47th method, 2026-10-22: `open_listing_paths`, for the NFS poller (one
		// GETATTR per shown directory). A typed question, ❌ not a fold into
		// `summaries`, whose triage snapshot isn't a contract to poll against.
		//
		// 48th method, 2026-12-02: `begin_directory_read`, the host's answer to
		// `ListingHost::begin_directory_read`, which dates a backend's own re-read
		// (MTP) before it reads so its `Replaced` can't undo a patch that landed
		// meanwhile (#1415). ❌ Not a fold into `begin_read`: that takes one
		// listing id, and a backend knows only a volume and a directory.
		//
		// 36th root promise, 2026-10-23: `EffectiveSort`, the only thing
		// `entry_comparator` and `sort_entries` take, built only by `resolve`, so a
		// sort outside a listing (search results) can't skip the date fallback.
		//
		// 37th root promise, 2026-10-26: `entries_as_stored`, the pane's open of a
		// typed path (stored-spelling fallback included) for Ask Cmdr's live
		// `list_dir`, which keeps no listing. Copying the fallback into the app
		// would fork the one foreign-path seam.
		//
		// 38th root promise, 2026-10-29: `RowFacts`, what a deferred visible-row
		// pass brings (Finder tags, packages macOS reports, #385). It folded
		// `apply_tags` into `apply_row_facts`, so the packages pass cost a type
		// rather than a 48th method, and the next such pass is one more variant.
		//
		// 39th-41st root promises, 2026-11-04: `SearchSortRow`, `SearchSortAnswer`,
		// and `sort_search_rows`, a search-results pane's order. Both hosts answer
		// `sort_search_results` (the desktop and the browser demo), and the order is
		// this crate's comparator, so the rows and the one sort live beside it.
		//
		// 49th method and 42nd root promise, 2026-12-13: `delete_selection` and
		// `DeleteSelection`, F8's guarded read (#1965): every path, the counts, and
		// only the dialog's preview rows whole, so 200k selected rows no longer clone
		// and ship 200k entries. ❌ Not a fold into `selection_snapshot` (transfer's
		// counts count a link to a folder as a folder, delete's as a file, and every
		// transfer would pay for sizes and a preview it never shows) nor into
		// `selection_entries` (its callers want every requested row whole).
		//
		// 43rd root promise, 2026-12-13: `PaneSelection`, a pane's selection as rows or
		// "a range except these", moved here from the app's `ui_state` so `stats` takes
		// it (#1969): ⌘A plus one deselection reaches the status bar's stats and the
		// Services push as a range and its exceptions, not 200k indices. ❌ Not a fold
		// into `PaneMarks` (that's a resort's cursor and indices), nor a predicate on
		// `stats` (the app would then own the range walk the engine already does).
		//
		// 50th method, 2026-12-19: `end_all`, for a frontend that went away whole
		// (background mode destroys the main window and keeps the process, #1991). It
		// cancels every read in flight, then ends every cached listing the way a
		// pane's close does. ❌ Not the app looping `summaries()` into `end` (a read in
		// flight isn't in the cache yet, so it would land a listing and a watcher
		// nobody ends until the 6 h reaper), nor a fold into `end` (one listing's close
		// and "the whole frontend is gone" are different promises).
		//
		// Three methods, two root promises, and two seam items, 2026-12-20 (#2129, the tags
		// sort): `resort_settled` (a re-sort to Tags waits for the tag sweep, which the
		// synchronous `resort` can't; ❌ not a fold into `resort`, whose demo and test callers
		// are synchronous), `set_wants` (what a pane wants read: ❌ not a fold into
		// `set_include_hidden`, which answers a resort), and `wanting_tags` (the host asks
		// before a watcher's tag re-read, so no tag I/O happens for a pane that wants none).
		// Root: `ListingWants` (`set_wants`'s argument) and `TagReads` (`EffectiveSort::resolve`'s
		// answer about the volume). Seam: `TagReader` and its no-op `NoTags`.
		//
		// One method and two root promises, 2026-12-24 (#2130, filtering a pane by tags; its plan
		// names each): `tags` (which tags the rows carry, once all are read: ❌ not a fold into
		// `stats`, which answers at once) with its row `ListingTag`, and `PaneFilter`
		// (`set_name_filter_guarded`'s argument, in the pattern's place).
		//
		// 55th method and 48th root promise, 2026-12-28: `files_around` and `FilesAround`, the
		// files the viewer's N / P step to (#1136). ❌ Not a fold into `file_beside` (its neighbor
		// may be a folder, and it has no answer for a file that's gone), nor into `with_rows` (its
		// caller has to know the pane's hidden-files setting, which a viewer window doesn't).
		Name:       "cmdr-listing",
		HandleType: "Listings",
		Ceilings: surfaceCeilings{
			RootPromises:   48,
			HandleMethods:  55,
			PublicModules:  1,
			SubsystemItems: 22,
		},
	},
	{
		// Measured 2026-10-16, at the extraction, and set to exactly what the crate
		// exposes, with no headroom (David approved the rule in the #415 plan).
		//
		// Two root promises, `NameCollator` (one locale's order) and `NameKey` (the
		// prebuilt key a bulk sort compares), and their four methods as the items:
		// `NameCollator::new`, `compare`, and `key`, and `NameKey::compare`. There is
		// no handle and no public module: the whole crate is `lib.rs`. Item-by-item:
		// `crates/cmdr-collation/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-collation",
		Ceilings: surfaceCeilings{
			RootPromises:   2,
			PublicModules:  0,
			SubsystemItems: 4,
		},
	},
	{
		// Measured 2026-11-04, at the extraction (#302), and set to exactly what the
		// crate exposes, with no headroom.
		//
		// Ten root promises: the store (`FontMetricsStore`, `FontMetrics`), the wire
		// zip and its error (`widths_from_parallel`, `FontMetricsError`), and the Brief
		// query (`BriefColumnsQuery`, `compute_brief_column_text_widths`) with its
		// answer and three error types. The handle is `FontMetricsStore`: `new`,
		// `insert`, `extend_with`, `contains`, and `retain` (raised 2026-12-09 for
		// custom themes: the app prunes a stale theme font's widths from memory as
		// well as disk). No public module. Item-by-item:
		// `crates/cmdr-brief-columns/DETAILS.md` § "The public surface is capped".
		Name:       "cmdr-brief-columns",
		HandleType: "FontMetricsStore",
		Ceilings: surfaceCeilings{
			RootPromises:   10,
			HandleMethods:  5,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-11-04, once the browser demo hosts the crate (#302), and set to
		// exactly what it exposes, with no headroom. The surface is the app's
		// `file_viewer/` before the move, kept so every `crate::file_viewer::…` path in
		// the app stands (`file_viewer/mod.rs` re-exports the core):
		//
		// - 55 root promises: the IPC wire types `bindings.ts` exports (open, rows,
		//   status, search, encodings, Markdown, media facts, `ViewerError`), the
		//   backend trait and seek types `inspect_file` drives headless, and
		//   `Viewer` itself.
		// - 28 `Viewer` methods: one per viewer command in `commands/file_viewer.rs`
		//   (the demo's `viewer.rs` answers the same names), plus the window
		//   registry, the pending opens, and `tokens` for the thumbnails.
		// - 21 public modules and their 135 items: the host seams (`host/`, six
		//   traits), the media and Markdown modules the app's scheme handler,
		//   thumbnails, and Markdown image fetches reach, `headless` for inspect,
		//   and the native-only `watcher`.
		//
		// Trimming the modules to facades is open work, ❌ not a reason to raise these.
		//
		// Raised on 2026-11-28 for ONE new concept, Compare by content (#1135), set to
		// exactly what it measures:
		//
		//   - `RootPromises` 55 → 56 and `PublicModules` 21 → 22: `pub mod compare`.
		//   - `HandleMethods` 28 → 33: one `Viewer` method per compare command in
		//     `commands/file_compare.rs` (open, rows, view, bytes, next change); the close
		//     is the viewer's own `close_session`.
		//   - `SubsystemItems` 135 → 139: the module's re-exports: its wire types (one
		//     glob, `bindings.ts` exports them), `CompareRequest` and `CompareOpenWatch`
		//     (the open), and `first_difference` (the byte scan #778 and #871 reuse).
		//
		// Raised on 2026-11-29 for the same concept's v2 wire (segments tying each side's
		// own rows together, the IntelliJ-style view):
		//
		//   - `HandleMethods` 33 → 34: v1's one rows call is now two reads, one side's
		//     display rows (`compare_lines`) and the segments over an axis's rows
		//     (`compare_segments`), each its own command in `commands/file_compare.rs`.
		//
		// Raised on 2026-12-06 (David's OK) for the compare's one-call answers:
		//
		//   - `HandleMethods` 34 → 35: `compare_row_of_line` replaces up to 64
		//     `compare_lines` probes the window made to find its reading position after
		//     a toggle, and `compare_byte_pair` (both sides plus a differs mask) replaces
		//     the retired one-side byte read. Folding the row lookup into
		//     `set_compare_view` was the alternative; it couples a read to a write.
		//
		// Raised on 2026-12-07 (approved for the typed app path work by the lead, per David's note that
		// day) when a session started opening by app path:
		//
		//   - `SubsystemItems` 139 → 141: `ViewerError::not_an_app_path`, the one wording
		//     both hosts (the app, the demo) answer a refused wire path with, and
		//     `PreviewTemp::unkeyed`, a temp no view switch reuses (Quick Look's, a
		//     document's picture), now that a keyed temp's key is a typed path. Folding
		//     the first into each host repeats the wording; folding the second into `new`
		//     makes every keyed caller pass an `Option`.
		//
		// Raised on 2026-12-14 for ONE new concept, the Hex and Binary views' byte
		// search (#300), set to exactly what it measures:
		//
		//   - `RootPromises` 56 → 60: its wire types, which `bindings.ts` exports: the
		//     query (`ByteQuery`), its typed refusal (`ByteQueryProblem`, worded by the
		//     frontend, never an English sentence), the start's answer
		//     (`ByteSearchStart`), and the poll (`ByteSearchPoll`: offsets, not rows).
		//   - `HandleMethods` 35 → 37: one `Viewer` method per new command
		//     (`byte_search_start`, `byte_search_poll`); the cancel is the text search's
		//     own `search_cancel`, since a session runs one search of either kind.
		//     Folding into `search_start` / `search_poll` was the alternative; it bends
		//     the text search's row-shaped wire around offsets it never carries.
		//
		// Raised on 2026-12-26 for `preview_temp` (#2051): the shape of a bounded local copy, its
		// cap, and a one-pass read's member, which the app's puller and the agents' reader both
		// name. One module, three items.
		Name:       "cmdr-viewer",
		HandleType: "Viewer",
		Ceilings: surfaceCeilings{
			RootPromises:   61,
			HandleMethods:  37,
			PublicModules:  23,
			SubsystemItems: 144,
		},
	},
	{
		// Measured 2026-10-16, at the extraction, and set to exactly what the crate
		// exposes, with no headroom (David approved the rule in the #415 plan).
		//
		// A backend's API is the `Volume` trait, `cmdr-fs`'s promise, so what's
		// counted here serves the app's reads of a local disk that don't go through a
		// volume. The 12 root promises are `LocalPosixVolume`, the two rename
		// functions, and the nine public modules: the reader and the mutation patch
		// (the watcher and tags read through them), space and live space (the poller,
		// the pre-flight, the IPC command), and the mount probes (`filesystem_kind`,
		// `mount_table`, `statfs`, `nsurl` on macOS, `linux_mounts` on Linux, all
		// counted whatever the platform). Most of the 39 items are `linux_mounts`'
		// `/proc/mounts` readers and the mount-table records. Raised to 13 / 10 / 41
		// on 2026-11-11 for `mounts` (`list`, `is_mount_point`), the one door to the
		// mount table, so the write engine stops naming the OS; the per-OS modules
		// stay public while the app's volume code still reads their records.
		// Raised to 43 items on 2026-11-21 for `reading::watch_os_path` and
		// `listing_spelling_of` (#1330): the listing watch's path crossing, down and
		// back up, without which the Windows watch can't open a long path or match an
		// event to a row. A type holding both counts its methods too, so it's no smaller.
		// Item-by-item: `crates/cmdr-local/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-local",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			PublicModules:  10,
			SubsystemItems: 44, // One more on 2026-12-24, `space::budget_at` (#2051): the viewer and the archive scratch share it.
		},
	},
	{
		// Measured 2026-10-16, at the extraction, and re-measured 2026-10-17, when
		// the journal API took `OperationId`; both times set to exactly what the
		// crate exposes, with no headroom (David approved the rule, and that one
		// re-measure, in the #415 plan). Tightened to 71 items on 2026-10-20, when
		// four accessors only the crate's own tests call went behind `cfg(test)`
		// (#467). Raised to 7 handle methods and 79 items on 2026-11-07 for the
		// item tree's backfill (#1033): `tree_backfills` (the per-log registry the
		// tree view and both hosts share), and in `query` the backfill job and its
		// four wire types plus `BackfillRegistry`, `BackfillProgress`, and
		// `UnbuiltReason`. Start and cancel folded onto `TreeBackfill::start` and the
		// registry instead of two more handle methods.
		//
		// The 11 root promises are `OperationLog`, `OpJournal`, `OpenError`,
		// `new_operation_id`, and the seven public modules: `store` and `query` (the
		// read API the IPC commands, the MCP tools, and the dump tool use), `writer`
		// and `capture` (the write engine journals through them), `types` (the
		// classification tokens that cross IPC, and `OperationId`), `rollback` (the
		// planner, its `RollbackRunner` / `VolumeLookup` traits, and the fail-safe
		// verdicts the engine's in-flight reversals share), and `retention`.
		// `HandleMethods` counts `detached`, `open`, `set_recording`, `writer`,
		// `spawn_retention`, `journal_open`, `tree_backfills`, and
		// `note_back_from_private_name`; the `testing`-gated `set_journal`
		// counts apart. Item-by-item:
		// `crates/cmdr-operation-log/DETAILS.md` § "The public surface is capped".
		//
		// Raised 79 -> 92 on 2026-11-07 for ONE concept, the Operation log's item
		// tree (#1033), whose window both hosts answer from the crate (16 items, three
		// of them the backfill's, counted once): `query`'s
		// `operation_tree` and the wire vocabulary its request and answer are made
		// of (the request, the view, a row, its key, role, checkbox, tally, and
		// unexpandable reason, the summary state with the backfill's progress and
		// unbuilt reason, the registry the host keeps, and the selection: base,
		// toggle, selection). Every one crosses into `bindings.ts`; a host-side copy
		// of any would let the desktop and the demo drift.
		//
		// Raised 92 -> 95 on 2026-11-08 for partial rollback (#1033), the engine half
		// of that same tree: in `rollback`, `rollback_operation_with_selection` (the
		// gate, which normalizes and refuses a selection), `execute_rollback_with_selection`
		// (the run, which `cmdr-operations`' managed dispatch calls), and
		// `SelectionRefusal` (the typed reason inside `RollbackRefusal::Selection`,
		// which crosses into `bindings.ts`).
		//
		// Raised 95 -> 97 on 2026-11-13 for "Tell me about this" (#1104): in `query`,
		// `landed_at` (which operation put the node now at a path there) and its
		// answer `LandedAt`. No existing read answers by where an item LANDED
		// (search matches source names), and the rule that makes the answer honest,
		// a row speaks only for the node it recorded, belongs beside the schema that
		// stores the node rather than re-derived by a host from raw rows.
		//
		// Raised 97 -> 98 on 2026-12-19 for the activity view (#198): in `query`,
		// `operations_started_by`, a keyset-paged feed of the operations several
		// initiators started. `recent_operations` pages by offset (a page shifts when
		// an op lands) and `search_operations` takes one initiator and orders by end
		// time; the keyset over the table's own columns belongs beside the schema.
		//
		// Raised 98 -> 99 on 2026-12-23 for an item something else holds (#2230): in
		// `rollback`, `InUseWaits`, how long a reversal waits before it tries such an item
		// again. The in-flight reversals in `cmdr-operations` wait by it too, like they share
		// `SkipTally`; a copy there would let a cancel and a Roll back give up at different
		// points on the same file.
		//
		// Raised 99 -> 102 on 2026-12-23 for a move back that's half done (#2299): in
		// `rollback`, `HalfMoved`, what the runner answers when the file is home and the moved
		// copy stays, and in `store`, `FileLook`, each file's size, date, and node. The runner
		// lives in `cmdr-operations` and is the only one that sees both files right around the
		// copy; the planner stores the looks and may delete a file on their word, so one type
		// has to carry them across. `CameHome`, both looks with their time, is a field of the item
		// row the history reads already answer.
		//
		// Raised 102 -> 104 on 2026-12-23 for what a person reads during those waits (#2349):
		// in `rollback`, `ItemsInUse` (one name, or a count), which rides the write engine's
		// progress events to the window, and `WaitPhase`, which of a run's two allowances a
		// wait comes off. One notice spans a whole run, so its files and folders share an
		// `InUseWaits`, and the caller has to say which it's on.
		//
		// Raised 104 -> 107 on 2026-12-23 for which agent did an operation (#1994, G5a1): in `types`,
		// `OperationAgent`, a field of the wire row; on the writer, `attribute_operation` and
		// `release_attributions`. The host credits an operation beside the engine's start, so the
		// engine never hears of an agent, and no existing verb writes to an operation another caller
		// opens, let alone one that isn't open yet.
		//
		// Raised 107 -> 109 items and 7 -> 8 handle methods on 2026-12-23 for an item a batch
		// rename left hidden (#2377). `OperationLog::note_back_from_private_name` and its
		// `writer::BackFromPrivateName`: the write engine's leftover sweep gives such an item a
		// name long after the rename ended, often before the log opens, and the rename's rows
		// have to follow or its undo takes another item for it. No open journal can carry it, and
		// the writer isn't reachable yet, so only the handle can keep it for `open`.
		// `rollback::HiddenItem`: what the runner writes down before an undo hides an item, whose
		// two names only the planner knows.
		//
		// Raised `HandleMethods` 8 -> 9 on 2026-12-23 for agent grants (#1994, G4a3):
		// `would_journal`, whether an operation opened now would be recorded. An agent's
		// write runs unasked only when it can be undone, so its host asks this before
		// anything starts. `journal_open` answers it too late, and `writer` stays `Some`
		// with recording switched off, so neither can stand in for it.
		//
		// Raised on 2026-12-26 by two handle methods and three `writer` items for editing a server's
		// file in the person's own app (#2577): `record_edit_save` with `EditSave`, `EditOriginal`,
		// and `EditRecorded`, and `note_edit_original_gone`. An editing session outlives any open
		// journal (it lasts days, across restarts), so neither `journal_open` nor an `OpJournal` can
		// carry it, and the recording switch each save has to read sits in the handle.
		//
		// Raised 112 -> 116 on 2026-12-30 for a copy or move that did part of what it was asked (#261), all
		// in `types`: `LoggedNotTransferred`, its `LoggedNotTransferredItem` and `LoggedNotSureItem`, and
		// `NotTransferredReason`. The engine hands the list in with the ending, and the history, an undo's
		// report, and the agents' answers read it back. No item row can stand in: what stayed has none, and a
		// row would let an undo act on it.
		//
		// Raised to 13 root promises and 12 handle methods on 2026-12-30 for the message after a crash
		// (#2670): `take_interrupted` with `InterruptedOperation`, since only `open` knows what it ended
		// and a query can't tell a crash's `failed` from any other, and `JobNote`, what the write engine
		// notes to name it by. The quit's mark is a method of the writer, which hosts hold already.
		//
		// Tightened 116 -> 112 on 2026-12-31 (#2599): `rollback_operation`, `execute_rollback`, and
		// `read_inverse_op` have only tests as callers, so they're `testing`-gated and count apart.
		Name:       "cmdr-operation-log",
		HandleType: "OperationLog",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			HandleMethods:  12,
			PublicModules:  7,
			SubsystemItems: 112,
		},
	},
	{
		// Measured 2026-10-17, at the extraction, and re-measured the same day when
		// the bench moved in and the test-only verbs left the handle; each time set
		// to exactly what the crate exposes, with no headroom (David approved the
		// rule in the #415 plan).
		//
		// Raised to 152 root promises and 82 handle methods on 2026-12-27 for "Start now" (#2555):
		// `start_queued_operation_now` runs a waiting operation beside the ones on its drives, and
		// `StartNowOutcome` says whether it did, or whether a person has to be asked about the order
		// first. The queue window, the browser demo, and the `queue` tool all call it, and no
		// reorder gets there: the first in line still waits for the drive.
		//
		// Raised by one handle method on 2026-12-23 for `undo_operations_announced` (#1994, G5a1):
		// `undo_operations` telling each reversal's own operation id as it starts. A reversal can
		// wait in the queue past its caller's own wait, and until it runs nothing else names it, so
		// a caller that has to record whose it is had no way to.
		//
		// Raised to 60 handle methods on 2026-11-18 for `name_rules_at` (#942, task
		// 14): which names a folder's filesystem takes. The engine's create and
		// rename refuse by it, and the rename editor's and New folder's keystroke
		// hints, Multi-Rename's preview, and the MCP `multi_rename` tool must ask
		// the SAME resolver, or a share's `CON` reads fine in the field and is
		// refused on Enter. No existing verb answers it without starting something.
		//
		// Raised to 100 root promises on 2026-12-13 for `local_move_is_rename` (#1949):
		// whether a move within the local disk renames in place, which the Move dialog
		// asks at mount to skip a scan preview the rename engine never reads (19 s for
		// 200,000 files). The engine's own `local_move_start` asks the same probe to
		// free a preview it was handed, and both compare with the engine's
		// `is_same_filesystem`; an app-side copy would let the dialog and the engine
		// disagree on which moves rename. Engine-free, so it's a function, ❌ not a
		// handle method.
		//
		// M7 (#1993) added one more root promise, `CreateOutcome`: a managed create's typed answer
		// (`Created(path)` or `ArchiveEditStarted(operation id)`), so a caller never guesses from a
		// string which it got.
		//
		// Raised to 118 root promises, 65 handle methods, and 27 `host` items on 2026-12-20
		// for a yes scoped to exactly what an agent's question showed (#1993, M8b1 review
		// round 3): `AgreedGround` (the places and kinds of ground a person agreed to, which
		// the engine checks every protected landing and carry against: a bool yes let one
		// caution lift the check for the whole operation), `host::Grounds` (which kinds of
		// ground an entry is, so a yes to private data never lifts the autostart check), and
		// `move_merges_folders` (whether an agent's move merges a folder into a folder at
		// all, so its question says what the move really does). Each answer is the engine's
		// own (the route, the rules' kinds as the hook reports them), so an app-side copy
		// would answer for a different operation than the one that runs.
		//
		// Raised to 117 root promises on 2026-12-19 for an agent's move that renames
		// (#1993, M8b1 review round 3): `CarriedProtected` and `CarryUnchecked`, the
		// typed answer of `protected_a_move_carries`, which walks a renaming move's
		// tree with the host's protected-entries hook so the agent tools can put what
		// it would carry in the person's question. The engine owns the route (which
		// moves rename) and the walk (the same one it repeats after admission to
		// refuse `HoldsProtected`), so an app-side copy would answer for a different
		// move than the one that runs. The method fits the 64 handle methods the
		// ceiling already allowed.
		//
		// Raised to 114 root promises, 64 handle methods, and 26 `host` items on
		// 2026-12-19 for an agent's write answering at start (#1993, M8a):
		// `plan_reversibility` and its vocabulary (`ReversibilityQuery`,
		// `PlannedWrite`, `Reversibility`, `ReversibilityUnknown`), the one
		// before-start verdict a grant and the path-addressed tools read, built from
		// routing, the conflict pre-flight, `has_trash`, and the compress exists
		// probe, all engine-side (an app-side copy would answer differently from
		// what the journal then records); `StartAnswers` and `ClashAnswer`, the start
		// config that never parks on a person (an unrepresentable `Stop`); the skip
		// list `write-settled` carries (`SkippedItems`, `SkippedItem`, `SkipCause`,
		// `DestinationEntry`), which the tools read typed; and the `ProtectedEntries`
		// seam, the host's leave-out check for an agent's copy or compress.
		//
		// Raised to 104 root promises and 63 handle methods on 2026-12-17 for the
		// Change attributes dialog's read (#2055): `attributes_summary` and its answer
		// (`AttributesSummary`, with `BitSummary` per attribute), which the app's
		// `get_attributes_summary` command passes through. It needs the registered
		// volumes, the routes, and the home-folder rule, all engine-side; an app-side
		// copy would read differently from what the start then refuses.
		//
		// Raised to 102 root promises and 62 handle methods on 2026-12-17 for Change
		// attributes (#2055): `start_change_attributes` and what it takes
		// (`AttributesConfig`, and `AttributesInside`, which items inside the
		// selected folders the change reaches). The app's start command (and later
		// the MCP tool) calls it. It is one recursive, journaled managed operation
		// with its own scan, access-ordered write, and skip tally, which no existing
		// start expresses; the per-path `AttributeChange` is `cmdr-fs`'s, so it adds
		// nothing here.
		//
		// Raised to 99 root promises and 61 handle methods on 2026-12-05 for the
		// synchronize run (#871): `start_sync` and the plan it takes (`SyncRun`,
		// `SyncStep`, `SyncSide`, `SyncDeleteHow`), what each landing is expected to
		// hold (`TargetExpectation`), and what a start hands back (`SyncStarted`, the
		// run's id and its parts' ids for an undo of the whole run). A run is one
		// managed operation over two folders, which no existing start expresses:
		// several starts would be several queue rows, pauses, and cancels, and could
		// not order deletes before copies or re-check each item right before it acts.
		//
		// Raised to 93 root promises on 2026-11-28 for `CompressEncryption`, the
		// password a fresh zip is encrypted with (#1556). It is `compress_files`'
		// own argument, ❌ never a `VolumeCopyConfig` field: that config is `Debug`,
		// cloned into retry recipes, and shared with copy and move. Its
		// `ArchivePassword` is reachable only through the field, so it adds nothing.
		//
		// Raised to 92 root promises on 2026-11-27 for `SourceUnread`, the typed reason
		// `SourceFingerprint::read_local` / `read_remote` give for a source with no
		// fingerprint (gone vs. unreadable, #1524). The approval preflight words a batch
		// left with nothing by it, and only the binding's own reader sees the errno or the
		// backend's `NotFound`: a second stat app-side would race and fork the rule.
		//
		// Raised to 91 root promises on 2026-11-23 for `RenameTarget`: `rename_managed`
		// takes it, and its only constructor refuses a `.` or `..` new name on the
		// sender's TEXT, before a typed reading folds `/docs/.` into `/docs` (#1229).
		// A guard on the typed target can't fire, and an edge-only check is skipped by
		// any caller that forgets it (the browser demo did), so the type is the guard.
		//
		// Raised to 90 root promises and 59 handle methods on 2026-11-05 for the
		// home-folder guard: `home_folder_guard` and its `HomeFolderAction` let
		// the frontend ask BEFORE a delete or move dialog or a folder's rename
		// editor renders, so no confirm UI ever shows for a refusal the starts
		// would make anyway. No existing verb answers "would this refuse?"
		// without starting something, and a frontend copy of the rule would let
		// MCP drift from it. `crates/cmdr-operations/DETAILS.md` § "The public
		// surface is capped".
		//
		// Raised to 89 on 2026-10-27 for `LandingClash`, the typed answer of
		// `TransferLeaves::check_landings`: the agent's proposal asks the start's
		// per-source name rules ahead of time rather than keeping a second copy.
		//
		// Raised to 86 on 2026-10-20 for `move_to_trash_sync`: the open-with reaper
		// moves a copy an app changed to the Trash, unjournaled (no undo should list
		// Cmdr's own leftovers), and a second objc trash call in the app would fork
		// the refusal classification this one owns.
		//
		// The 82 root promises are `Operations`, the public list `lib.rs`
		// re-exports (the queue's answers, the event sinks, instant mutations and
		// their reply-within-a-deadline contract, pre-flight, the source binding,
		// the transfer tree's window, the undo report, the engine-free helpers the
		// IPC edge asks, and the wire vocabulary), and the one public module,
		// `host` (the seams the app answers and their value types). The Criterion
		// bench's door is `testing::bench`, gated. `HandleMethods` counts the verbs
		// the app's IPC commands, MCP tools, quit gate, and drag-out call
		// one-to-one, `host` among them (the MCP rollback takes its sink factory).
		// The entry points only TEST cells drive from outside (the server suites in
		// `tests/backend_suites/` and the app's: a routed start, the queue's raw pause
		// gate) are `testing` functions instead. The
		// `testing`-gated module and methods count apart. Item-by-item:
		// `crates/cmdr-operations/DETAILS.md` § "The public surface is capped".
		//
		// Raised to 66 methods for `rollback_gate` (#1993 M10b): the gate a rollback dispatch
		// runs first (unknown, already rolling back, beyond undo, a volume gone), asked on its
		// own so a caller refuses or asks a person BEFORE anything is set `rolling_back`. No
		// existing verb answers it without starting a rollback, and a copy of the rule outside
		// the engine would drift from what the dispatch refuses.
		//
		// Raised to 121 root promises and 68 methods on 2026-12-21 for renaming a Finder tag
		// across files (#2131): `start_tag_rename` (a managed op with progress, Stop, and one
		// journal entry the history undoes, like `start_change_attributes`) and
		// `tag_rename_count` (the rename dialog's count before anything runs, the same finding
		// walk with no write, like `attributes_summary`), with their `TagRenameConfig`,
		// `TagRenameReach`, and `TagRenameCount`. An app-side walk would count by a different
		// rule than the operation writes by.
		//
		// Raised to 125 root promises and 69 methods on 2026-12-22 for comparing a clash's
		// two files while its question is up (#1739): `retry_conflict_compare`, for a side
		// that couldn't be read, and the four types that cross the wire (`CompareVolumes` on
		// the prompt, `ConflictCompareVerdict`, and the `write-conflict-compare-progress` /
		// `write-conflict-compared` payloads `EngineEvents` takes). The first comparison has
		// no verb: the engine starts it. Stopping it with its clash takes the conflict slot,
		// which only the engine holds.
		//
		// Raised to 70 methods on 2026-12-23 for the transfer dialog's word about extra data
		// streams a FAT or exFAT stick can't hold, before a move loses them (#1841):
		// `find_stream_left_behind` looks through the finished preview's items, which only the
		// engine holds, and the look has to end when an operation takes them. No existing verb
		// reads a preview's paths, and `naming_in_folder` answers for a folder alone.
		//
		// Raised to 126 root promises and 71 methods on 2026-12-23 for #2276: an agent's move
		// that copies leaves private data behind, and its question has to say so first.
		// `a_move_leaves_behind` and its answer `LeftBehind` (what stays, and whether the bounded
		// look covered everything). `protected_a_move_carries` can't answer it: what that one
		// finds becomes permission, and what stays must ❌ never turn into a yes that takes it.
		//
		// Raised to 130 root promises and 73 methods on 2026-12-23 for asking about an
		// archive Cmdr couldn't open (#2306): `answer_unopenable_archive` and
		// `pending_unopenable_archive`, the answer and the late-arriving read every parked
		// question has, and the four types that cross the wire (`WriteUnopenableArchiveEvent`,
		// `UnopenableArchiveAnswer`, `UnopenableArchiveAnswerOutcome`, and `AskedAboutArchive`
		// on the completion). Folding it into the Locked question's verbs would let one
		// question take the other's answer.
		//
		// Raised to 131 root promises on 2026-12-23 for an item Windows may have deleted for good
		// (#2301): `MayBeDeletedItems`, which the trash's endings carry and the app's
		// `move_to_trash` command returns, so it has to name it. Where the item landed
		// (`TrashLanding`) stays private.
		//
		// Raised to 132 root promises and 74 methods on 2026-12-23 for links a mounted share
		// hides (#2298): `hidden_links_guard`, so the delete dialog says before the press what
		// the start would refuse, off the same decision (a second one app-side could drift, and
		// a drift here deletes files nobody picked), and `LinkDoubt`, why nobody can tell a
		// share's links from its folders, which `OperationVolumes::connect_share` answers with
		// and the dialogs word.
		//
		// Raised to 75 methods on 2026-12-23 for `operation_left_the_list` (#2342): resolves
		// once the engine let go of an operation. Its end is announced a moment before, so an
		// agent that takes it back right away has to wait, and only the engine knows when the
		// record goes. A caller polling `list_operations` would be the alternative.
		//
		// Raised to 133 root promises on 2026-12-23 for `RenamedItemBack` (#2377): what the
		// host hears when the leftover sweep gave an item back its name that a batch rename had
		// left hidden. Its own type, ❌ not a `KeptLeftover`: that notice names a drive and is
		// silent for the startup disk, where this one matters most.
		//
		// Raised to 137 root promises on 2026-12-26 for the Change attributes dialog's request
		// (#2051): `AttributeChangeRequest` with its flag, DOS attribute, and "what's inside"
		// words. The app's command and the agents' `change_attributes` both build one, and it's
		// the wire twin of `AttributesConfig`, so it belongs with the engine's own.
		//
		// Raised on 2026-12-26 for saving a server's file edited in the person's own app (#2577), by
		// three methods (`save_back`, `save_beside`, `undo_edit`), ten root promises (what a save
		// takes, reports, and answers, `OriginalLook`, and an undo's `EditUndo` and `EditUndone`), and
		// `host::KeptOriginals`. No start fits: a transfer raises conflicts, toasts, and a journal
		// row per file, and none replaces a file only while it's the one the caller last saw.
		Name:       "cmdr-operations",
		HandleType: "Operations",
		// Raised on 2026-12-26 (#2051): `QuitOutcome` and `QuitAnswer`, what asking to quit answers while
		// operations run. The gate is the app's, and its `quit` tool is a crate of its own, so the
		// words between them sit beside `OperationSnapshot`, which they carry.
		//
		// Raised to 141 root promises and 78 methods on 2026-12-26 for extracting a whole archive
		// (#728): `start_extract` with `ExtractLanding`, since its sources and its folder's name are
		// settled at the operation's turn, which no copy a host starts can say, and `examine_archive`
		// with `ArchiveExamination`, what the dialog shows first, off the same naming rule. The two
		// enums are the app's commands' own wire types.
		//
		// Raised to 153 root promises and 83 methods on 2026-12-30 for the message after a crash
		// (#2670): `take_interrupted_jobs` and its one answer, `InterruptedJob`. Only the engine can read
		// the note it wrote of a job, and count a synchronize run's operations as one.
		Ceilings: surfaceCeilings{
			RootPromises:   153,
			HandleMethods:  83,
			PublicModules:  1,
			SubsystemItems: 28,
		},
	},
	{
		// Measured 2026-10-20, when the crate grew its volume (#422), and set to
		// exactly what it exposes, with no headroom.
		//
		// The five root promises are what the host's route, overlay, and write
		// guards need: detection (`is_restic_repo`), the lexical route
		// (`restic_route`, `VIRTUAL_ENTRY_NAME`), the hub (`ResticRepos`), and the
		// view (`ResticVolume`). Opening a repo, the snapshot list, and the trees
		// stay crate-private: the volume that uses them lives here. No public
		// module; the `testing`-gated `test_fixtures` counts apart. Item-by-item:
		// `crates/cmdr-restic/DETAILS.md` § "The public surface is capped".
		Name: "cmdr-restic",
		Ceilings: surfaceCeilings{
			RootPromises:   5,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-11-04, at the extraction, and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The 32 root promises are the nine public modules plus the flat re-exports
		// the host names: the arena and its builder, the name rules and the search
		// context, the seam (its two traits, typed errors, `ResolvedScope`, and
		// `search_covered`), and the wire types. The modules keep their app-side
		// paths (`crate::search::matcher`, ...) through the host's re-export, and each
		// item in them is `pub` only because the host's routing, live run, MCP
		// tools, or tests reach it; the rest stays `pub(crate)`. The `testing`-gated
		// fixtures count apart. Item-by-item: `crates/cmdr-search/DETAILS.md` §
		// "The public surface is capped".
		//
		// Raised 2026-11-04 by one module (`run`) and its 18 items, when a live
		// run's reporting joined the crate: the registry as a value (`SearchRuns`,
		// `LiveRun`, `RunOrigin`), `ResultStream` and its sink (`RunSink` plus the
		// three facts it hears), the five run-state DTOs, the terminal report's
		// inputs (`CoverageFacts`, `UnreadableGround`, `UnresolvedScope`), and the
		// two batch constants the host's pump and tests read. Each is a seam a second
		// host (the browser demo) needs to say what a desktop run says without
		// re-implementing it, so the wider surface is the better design.
		//
		// Raised 2026-11-04, `RootPromises` 33 -> 36, for ONE concept the search-crate
		// plan names public: a source over rows held in memory (`MemorySource`, the
		// `MemoryRow` it's built from, and `MemorySourceError`, why rows can't form a
		// tree). The browser demo's host builds one from its in-memory volume; its
		// module stays private, so the three are the whole promise.
		//
		// Raised 2026-11-04 by one module (`history`) and its eight items: a recent
		// search (`HistoryEntry`, `HistoryMode`, `HistoryFilters`), the default cap,
		// and the three canonical-key helpers the desktop's Selection history shares
		// (`normalize_query`, `filters_fingerprint`, `flag`, plus `HistoryMode::as_str`).
		// Both hosts keep a recents list with one dedupe key, so the key is the crate's.
		//
		// Raised 2026-11-04 by one module (`translate`) and its 13 flat re-exports,
		// when the natural-language pipeline left the app: the prompt, the reply's
		// parser and fallback, the assembler's five builders, the ISO date reader the
		// MCP tool uses, the two DTOs, and `LocalDays` (the host's calendar). Its
		// submodules stay private, so these are the whole promise; the host supplies
		// the clock and zone, which is why the pipeline could leave the app at all.
		//
		// Raised 2026-12-19, `SubsystemItems` 125 -> 127 (#1993, M4), by the folded answer a
		// live run hands a caller that can't listen: `LiveAnswer` and `AnswerEnding`, which
		// the host's fold fills and `cmdr-agent-tools`' `search` shapes for a model.
		//
		// Raised 2026-12-23, `RootPromises` 38 -> 39 and `SubsystemItems` 127 -> 133
		// (#2150), when what a search reads off disk stopped going into the index: two
		// sources answer for one volume, so one says which rows it leaves out (`RowSet`
		// with `insert` and `contains`), and their answers become one
		// (`CoveredHalf::merge`). The host lines the two up name by name
		// (`SearchIndex::children_of`) by the paths an arena speaks
		// (`query::to_index_relative`).
		//
		// Raised 2026-12-24, `RootPromises` 39 -> 40 and `SubsystemItems` 133 -> 137
		// (#2162), for search by Finder tag: `TagCoverage`, whether a drive's tags could
		// answer, which goes over the wire; `AskedTags` with `of` and `pass`, the one
		// tag rule all three of the host's evaluators ask; and `ResultStream::takes_rows`,
		// so a walk past the row cap doesn't read tags nobody will see.
		//
		// Raised 2027-01-01, `RootPromises` 40 -> 41 and `SubsystemItems` 141 -> 142
		// (#2674), for search by words: `RowMatcher`, the matcher over an arena's rows, which
		// reads the folders above each one, so the host's tag reads and a grant's row filter
		// don't climb parents their own way; and `CompiledQuery::matches_name_alone`, for the
		// callers whose queries are never words.
		Name: "cmdr-search",
		// Raised on 2026-12-26 (#2051): what a translation answers (`TranslateResult`, `AiTranslateError`,
		// its kind, and the policy's refusal) sits beside the translated query it carries. The app
		// calls the model; the dialog's commands and the agent tools' crate read the answer.
		Ceilings: surfaceCeilings{
			RootPromises:   41,
			PublicModules:  12,
			SubsystemItems: 142,
		},
	},
	{
		// Measured 2026-12-23, at creation, and set to exactly what the crate exposes, with
		// no headroom.
		//
		// Four root promises: `command_line` and `label_for`, public only so the pure half
		// isn't dead code off Windows, and `OPEN_FLAG` and `MAX_PATHS`, which the app's tests
		// hold to its own. The crate is a DLL Explorer loads, so nothing links it to use it: a
		// new item is argued in `crates/cmdr-explorer-command/DETAILS.md` first.
		Name: "cmdr-explorer-command",
		Ceilings: surfaceCeilings{
			RootPromises:   4,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-11-11, at creation, and set to exactly what the crate exposes,
		// with no headroom.
		//
		// One root promise, `emit`, the call every member's build script makes. The
		// cfg names and the host-OS list stay private: a member asks the cfg, never
		// the list, so the list can't be copied out and drift. A second item is a
		// second way to decide the platform, argued in
		// `crates/cmdr-platform-cfg/DETAILS.md` first.
		Name: "cmdr-platform-cfg",
		Ceilings: surfaceCeilings{
			RootPromises:   52,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2027-01-02, at creation, and set to exactly what the crate exposes,
		// with no headroom.
		//
		// The symbol file's two halves (`encode`, `names_at` with its `Name`, and what the
		// header says: `file_uuid`, `file_len`, `HEAD_LEN`), and the Mach-O
		// reading the release step and the running app share. Flat, with no public module.
		// A new item is argued in `crates/cmdr-symbols/DETAILS.md` first.
		Name: "cmdr-symbols",
		Ceilings: surfaceCeilings{
			RootPromises:   18,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-11-04, at the extraction, and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Three root promises, the sort vocabulary a pane asks with: `SortColumn`,
		// `SortOrder`, and `DirectorySortMode`. No methods, no public module. A new
		// item here is vocabulary every sort site sees, so it's argued in
		// `crates/cmdr-sort/DETAILS.md` first.
		Name: "cmdr-sort",
		Ceilings: surfaceCeilings{
			RootPromises:   3,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-23, at creation, and set to exactly what the crate exposes,
		// with no headroom.
		//
		// The scope text's reader and its typed problems, the rules, the compiled
		// matcher with what a caller hands it (names, volumes, sets), and the one glob
		// translation search's name pattern shares. Flat, with no public module. A new
		// item is argued in `crates/cmdr-scope/DETAILS.md` first.
		//
		// Raised on 2026-12-23, `RootPromises` 16 -> 19, for what an index that leaves
		// folders out asks (#2150): `folder_line` with its typed refusal, and `Inside`,
		// whether an excluded folder can be skipped whole.
		Name: "cmdr-scope",
		Ceilings: surfaceCeilings{
			RootPromises:   19,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-20, at the extraction, and set to exactly what the crate
		// exposes, with no headroom.
		//
		// 66 root promises, all vocabulary the app's grant book, admit, dialog, and store
		// share: identity (key, id, label), places and allowances, the grant set and its
		// records, the request state machine, the scope and its host facts, and the store
		// seam. Methods hang off those types (scope judging, the request machine, the set); no public module. A new item is argued in
		// `crates/cmdr-grants/DETAILS.md` first.
		Name: "cmdr-grants",
		Ceilings: surfaceCeilings{
			RootPromises:   65,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2051), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// One public module per store, since each is its own vocabulary: the panes, the soft
		// dialogs, the password prompt, and the two rings of recent endings. The root repeats the
		// three stores the app manages. A new item is argued in `crates/cmdr-ui-state/DETAILS.md`
		// first.
		Name: "cmdr-ui-state",
		Ceilings: surfaceCeilings{
			RootPromises:   8,
			PublicModules:  5,
			SubsystemItems: 57,
		},
	},
	{
		// Measured 2026-12-26, the day visits left the index (#2177), and set to exactly
		// what the crate exposes, with no headroom.
		//
		// Two root promises: `VisitStore`, whose deleting methods are the three `forget_*`, and
		// `VisitStoreError`. The items are the store's methods. ❗ A second way to delete visits is a decision about the
		// person's data, argued in `crates/cmdr-visits/DETAILS.md` first.
		//
		// 6 to 8 the same day: `record` became `note` (in memory, at once) and `save` (to disk), so a save the disk
		// refuses can be tried again, and `save_before_quitting` keeps the last visits.
		//
		// 8 to 9 on 2026-12-30: `forget_folder` (#2098), the × beside a visited folder in "Go to folder". It deletes only
		// what the person points at.
		//
		// 9 to 13 on 2026-12-30 (#2679): `set_counting` and `is_counting`, the person's switch; `forget_everything`, the
		// delete beside it; and `follow_moved_drive`, which keeps a moved server's visits within a later forget's reach.
		// Why each is the store's: `crates/cmdr-visits/DETAILS.md` § "What the surface holds".
		Name: "cmdr-visits",
		Ceilings: surfaceCeilings{
			RootPromises:   2,
			PublicModules:  0,
			SubsystemItems: 13,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Root promises alone, no public module: the registry (`VolumeManager`), what its routes
		// read (`RouteSources`), what its calls answer, the two path gates a caller asks before a
		// resolve, and the connection news. `VolumeManager`'s methods hang off the type. A new
		// item is argued in `crates/cmdr-volumes/DETAILS.md` first.
		//
		// Raised on 2026-12-26 (#2562) by `discovery`, which the app re-exports whole as its
		// `crate::volumes`: the module with its two for cloud drives, and the model, what a host
		// hands in, and what registers a cloud drive. The platform seam counts as one item, since
		// `platform/mod.rs` is where its functions are listed and pinned.
		Name: "cmdr-volumes",
		Ceilings: surfaceCeilings{
			RootPromises:   15,
			PublicModules:  3,
			SubsystemItems: 24,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The root reads, writes, and sets aside one state file, and holds what a host hears. Two
		// public modules: the lists a person built (`unsaved`) and what changed in one
		// (`person_list`). A new item is argued in `crates/cmdr-state-recovery/DETAILS.md` first.
		Name: "cmdr-state-recovery",
		Ceilings: surfaceCeilings{
			RootPromises:   14,
			PublicModules:  2,
			SubsystemItems: 13,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// ❗ People's passwords, so this is as narrow as its callers allow: the trait and its error, `open` with
		// what it takes and answers, `item_name`, and on macOS the module that borrows a password Finder
		// saved. No backend is public, so nobody can pick one past `open`. A new item is argued in
		// `crates/cmdr-secrets/DETAILS.md` first.
		Name: "cmdr-secrets",
		Ceilings: surfaceCeilings{
			RootPromises:   7,
			PublicModules:  1,
			SubsystemItems: 5,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// A module per question the system is asked. Its callers sit in the app and in the crates
		// above it, each in its own OS arm. A new item is argued in `crates/cmdr-os-shell/DETAILS.md` first.
		//
		// Raised the same day (#2562) by `macos_version`, whether this Mac is at least a version:
		// the file tools and the app both ask, and it needs no more than this crate has.
		Name: "cmdr-os-shell",
		Ceilings: surfaceCeilings{
			RootPromises:   2,
			PublicModules:  13,
			SubsystemItems: 64,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Many small tools, a public module each: its entry function, what that answers with, and
		// the wire types behind it. `from_app` is the one list the app hands over. A new item is
		// argued in `crates/cmdr-file-tools/DETAILS.md` first.
		Name: "cmdr-file-tools",
		Ceilings: surfaceCeilings{
			RootPromises:   24,
			PublicModules:  34,
			SubsystemItems: 217,
		},
	},
	{
		// Measured 2026-12-27, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The one `Drives` with what it's handed, the eject's answers, the gate's starts, the mount
		// watchers' start and stop, and the parts that follow the open listings. Only what the app
		// couldn't compile without was opened. A new item is argued in `crates/cmdr-drives/DETAILS.md` first.
		Name: "cmdr-drives",
		Ceilings: surfaceCeilings{
			RootPromises:   21,
			PublicModules:  28,
			SubsystemItems: 94,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2562), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Wide, since the app is thin above it: a public module per place kind and per question a
		// command, an event mapping, or the volume wiring asks, with the wire types behind it.
		// Only what the app couldn't compile without was opened. A new item is argued in
		// `crates/cmdr-network/DETAILS.md` § "The public surface" first.
		//
		// Up by one module and five items for opening a dropped share again (#2413): the app says
		// that a share left (`note_left`) or that a person let one go (`let_go`, `let_go_of`, and
		// `SmbServer::from_name` for the names a password was saved under), and the write engine's
		// wait asks for it back (`reopen`).
		//
		// Up by one module and one item for telling a share that answers again from another one
		// (#2582): `smb_same_share::AppSamePlace`, which the app hands to the volume host.
		Name: "cmdr-network",
		Ceilings: surfaceCeilings{
			RootPromises:   84,
			PublicModules:  65,
			SubsystemItems: 366,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2051), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The root holds the wire types of the Servers list and of a dial, the S3 place a store
		// keeps, and the ids a target, an S3 account, and an NFS server go by. One public module,
		// `server_fields`: the name and start-folder rules every store shares. A new item is
		// argued in `crates/cmdr-saved-servers/DETAILS.md` first.
		//
		// Raised the same day (#2051) by what an approved server card takes and answers: an edit's
		// fields (`PlaceEdit`) and why an SMB add was refused (`AddServerError`, `UnreachableHint`).
		// The app saves and probes.
		Name: "cmdr-saved-servers",
		// Raised on 2026-12-26 (#2051): how a connect to a saved place ended (`ServerConnectOutcome`,
		// `SavedPlaceRefusal`, `SavedPlaceDial`, `SftpHostKeyIdentity`, `DirectOffScope`) and a host
		// from the SSH config (`SshHost`, `SshProxy`). The app dials and reads the file; its servers
		// facade and the agent tools' crate both branch on the answer.
		Ceilings: surfaceCeilings{
			RootPromises:   24,
			PublicModules:  1,
			SubsystemItems: 12,
		},
	},
	{
		// Exactly what the app names, methods included, as the compiler listed it on 2026-12-27
		// (#2560), with no headroom. It links `tauri`, so it's capped without being on the app-free
		// list. It should fall; what the numbers hold is in `crates/cmdr-agent/DETAILS.md` under "The public surface is
		// capped".
		Name: "cmdr-agent",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			PublicModules:  31,
			SubsystemItems: 234,
		},
	},
	{
		// Exactly what the app and `cmdr-agent` name, methods included, as the compiler listed it on
		// 2026-12-27 (#2560), with no headroom. It links `tauri`, so it's capped without being on the
		// app-free list. It should fall; what the numbers hold is in
		// `crates/cmdr-tools/DETAILS.md` under "The public surface is capped".
		Name: "cmdr-tools",
		Ceilings: surfaceCeilings{
			RootPromises:   39,
			PublicModules:  24,
			SubsystemItems: 230,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2051), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The root holds proposing (`propose`, `add_group`, `repropose`, a selector's freeze and
		// the group it makes), the selector with its resolver seam, the pending set's moves, and
		// what the host connects. Two public modules. `facts`: a source's stat and what a group
		// would really run as, which the review and the approval both read. A new item is argued in
		// `crates/cmdr-suggested-ops/DETAILS.md` first.
		//
		// Raised the same day for the second, `server` (11 items): a server card's checks and
		// fields, which the propose tool, the review, and the approval all read.
		Name: "cmdr-suggested-ops",
		Ceilings: surfaceCeilings{
			RootPromises:   20,
			PublicModules:  2,
			SubsystemItems: 18,
		},
	},
	{
		// Measured 2026-12-28, at creation (#1996), and set to exactly what the crate exposes,
		// with no headroom.
		//
		// The two edits, their answers and the one refusal type, the entry that doubles as the
		// person's yes, where an app's file is, the program the entry starts, and what Claude Code
		// is run with. No public module. A new item is argued in
		// `crates/cmdr-agent-connect/DETAILS.md` first.
		Name: "cmdr-agent-connect",
		Ceilings: surfaceCeilings{
			RootPromises:   14,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2051), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The store with its landed write, the typed refusal and its token, the decision ring's name
		// and size, a lesson's weight, the note a turn carries, where the folder sits, and the
		// lexical half of the jail for display. No public module. A new item is argued in
		// `crates/cmdr-agent-memory/DETAILS.md` first.
		Name: "cmdr-agent-memory",
		Ceilings: surfaceCeilings{
			RootPromises:   10,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-26, at the extraction (#2051), and set to exactly what the crate
		// exposes, with no headroom.
		//
		// The root holds the file's lifecycle (`AgentStore`, `AgentDb`, the connections, the
		// typed error) and the consent records. Two public modules: `proposals`, the spine that
		// `cmdr-tools` writes and `cmdr-agent` answers, whose items are its shapes and the one function per
		// step of a group's life; and `types`, the words its columns hold. A new item is argued in
		// `crates/cmdr-main-db/DETAILS.md` first.
		//
		// Raised the same day, `RootPromises` 15 -> 16 (#2051): `AskCmdrSwitch`, which the gates
		// read beside the consent. The app reads the setting.
		Name: "cmdr-main-db",
		Ceilings: surfaceCeilings{
			RootPromises:   16,
			PublicModules:  2,
			SubsystemItems: 72,
		},
	},
	{
		// Measured 2026-12-17, at the extraction, and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Four root promises, the one image-format table: `IMAGE_FORMATS`, its row
		// `ImageFormat` with `ImageFamily`, and the `image_format` lookup. A new
		// capability is a field on the row, not an item; a new item is argued in
		// `crates/cmdr-image-formats/DETAILS.md` first.
		Name: "cmdr-image-formats",
		Ceilings: surfaceCeilings{
			RootPromises:   4,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-05, at the skeleton (#871), and set to exactly what the
		// crate exposes, with no headroom. Argued in `crates/cmdr-sync/DETAILS.md` §
		// "The public surface".
		//
		// Seven root promises, one module per concern (`model`, `classify`, `plan`,
		// `guards`, `presets`, and the host-only `walk` and `content`), whose wire
		// types keep their paths for the app's `bindings.ts`. The 53 module items are
		// the shared vocabulary and its arenas' accessors. The classify, plan, guard,
		// walk, and content entry points join as they land, each raise argued in that
		// DETAILS first.
		//
		// Raised 2026-12-05 by six for the host half (#871): `walk_pair` with its
		// `WalkProgress` and `WalkError`, and `compare_contents` with its
		// `ContentPair` and `ContentEvent`. The one-pair comparison stays private.
		//
		// Raised 2026-12-05 by seventeen for the pure half (#871): `classify`'s four
		// entry points (`pair_names` and `compare_files`, which ⇧F2 shares, plus
		// `classify` and `apply_content`), `plan`'s five (`default_action`, `plan`,
		// `set_action`, `acts_whole`, `summarize`) with their wire types
		// (`ActionRefusal`, `SyncSummary`, `SummaryGroup`), `guards::check`, and the
		// four preset list ops.
		//
		// Raised 2026-12-05 by one module and sixteen items for the dialog's grid
		// (#871): `view`, a concern of its own (which rows show under the show
		// filters and open folders, and a window of them), with its five wire types
		// (`SyncShowFilters`, `SyncCounts`, `SyncEntry`, `SyncRow`, `SyncRowRange`),
		// `SyncView`, and its ten methods the app's session calls.
		//
		// Raised 2026-12-06 by four for a person's picks across modes (#871):
		// `plan`'s `replan_keeping_changes` (the Mode control's switch, which keeps
		// the person's changes), `choices` (what a row's arrow cycles through), and
		// `ModeDeviation` (the wire type saying how the person's changes break the
		// mode's promise, which the guards' warning carries), and `view`'s
		// `UndecidedReason`, the wire type that says why a row shows `?`. The
		// deviation's count itself (`plan::deviation`) stays crate-private: the
		// guards are its one caller.
		//
		// Raised 2026-12-15 by one for Ask Cmdr's `find_copies` (#1922): `content`'s
		// one-pair `compare_content`. The tool proves a file against candidates on
		// several volumes, one pair at a time, which the batch (one left and one right
		// volume, rows keyed by a sync session's `ItemId`) can't express.
		Name: "cmdr-sync",
		// Raised on 2026-12-26 (#2051): `rel_path`, a row's path under its root, which the app's run and the
		// agent tools' `compare_folders` name rows by. Two copies would name one row two ways.
		Ceilings: surfaceCeilings{
			RootPromises:   8,
			PublicModules:  8,
			SubsystemItems: 98,
		},
	},
	{
		// Measured 2026-11-18, at the extraction (#942), and set to exactly what the
		// crate exposes, with no headroom. Argued in
		// `crates/cmdr-update-manifest/DETAILS.md` § "The public surface".
		//
		// Nine root promises: the reader (`parse`, `check_manifest`, `ManifestAnswer`,
		// `UpdateManifest`, `PlatformEntry`, `UpdateInfo`, `ManifestRefusal`,
		// `MAX_MANIFEST_BYTES`) and the `history` module, whose six items (`Reader`,
		// `Reading`, `read`, `gate`, and `Reader`'s `ALL` and `label`) the release gate
		// binary and the app's plugin mirror test call. Raised from 8 on 2026-11-18 for
		// `ManifestAnswer` (#1231): a newer release with no build for this install is its
		// own answer, where an `Option` read it as "up to date".
		Name: "cmdr-update-manifest",
		Ceilings: surfaceCeilings{
			RootPromises:   9,
			PublicModules:  1,
			SubsystemItems: 6,
		},
	},
	{
		// Measured 2026-11-04, at the extraction (#302), and set to exactly what the
		// crate exposes, with no headroom.
		//
		// Five root promises, the rules of a most-recently-used list: the
		// `RecentItem` trait an entry implements, and the four list verbs (`add_to`,
		// `trim_to`, `remove_from`, `dedupe_keeping_newest`). No public module. A
		// list's file and locks are the host's, so a persistence item here is a design
		// change, argued in `crates/cmdr-recents/DETAILS.md` first.
		Name: "cmdr-recents",
		Ceilings: surfaceCeilings{
			RootPromises:   5,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-07, at the extraction, and set to exactly what the crate
		// exposes, with no headroom.
		//
		// Nine root promises, the rules of a named presets list: the `Preset` trait an
		// entry implements, `name_key`, the cap (`MAX_PRESETS`), the two wire types
		// (`PresetSaveRefusal`, `PresetMove`), and the four list verbs (`save_in`,
		// `move_in`, `rename_in`, `delete_in`). No public module. A preset's payload
		// and file are each feature's, so anything more here is argued in
		// `crates/cmdr-presets/DETAILS.md` first.
		Name: "cmdr-presets",
		Ceilings: surfaceCeilings{
			RootPromises:   9,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-11-05, when the sessions, media reads, and apply joined the
		// pure engine, and set to exactly what the crate exposes, with no headroom.
		// Argued in `crates/cmdr-multi-rename/DETAILS.md` § "The public surface".
		//
		// 13 root promises: ten modules (`error`, `history`, `mask`, `media`,
		// `names_file`, `plan`, `presets`, `run`, `session`, `transform`), whose
		// paths the wire types keep for the app's `bindings.ts`, plus the engine
		// (`MultiRename`) and the host seam (`MultiRenameHost`, `RenamePlace`). The
		// handle's 18 methods are one per thing the sheet asks a session (open, the
		// media read's start, progress, overview, samples, and priority, preview,
		// page, row move, range samples, Results' write, read, and clear, the spec
		// for the history, apply, close), plus `builder` and `media_over` for the
		// MCP tool. The 110 module items are the wire types, the loader seam a host
		// fills (`Loader`, `FileJob`, `FileReader`, `ProgressEmit`), the
		// `SessionMedia` calls the MCP tool shares, and the pure engine's tokens,
		// list ops, and Results file. A wider surface is argued in that DETAILS first.
		Name:       "cmdr-multi-rename",
		HandleType: "MultiRename",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			HandleMethods:  18,
			PublicModules:  10,
			SubsystemItems: 113,
		},
	},
	{
		// Measured 2026-11-13, when the crate was written, and set to exactly what
		// it exposes, with no headroom. Argued in `crates/cmdr-about/DETAILS.md` §
		// "The public surface is capped".
		//
		// Eleven root promises, one module per concern: the coverage vocabulary
		// (`fact`), what each fact carries (`payload`, `owner`, `digest`), the pure
		// rules (`provenance`, `sniff`, `removal`, `headline`, `card`), sanitized
		// text (`text`), and the gathering engine (`gather`). The module items are
		// the wire types the card's IPC events and the model's projection carry,
		// plus the handful of functions a host calls with raw inputs. A new item is
		// a new thing every surface of the card can say, so it's argued in that
		// DETAILS first.
		//
		// 110 → 113 (2026-11-13, the app host): `OsCaps`, `usage_fact`, and
		// `AboutPlan::retain_kinds`, argued in that section.
		//
		// 113 → 119 (2026-11-13, the owner and importance rows): `OwnerQuestion`,
		// its `of` and `answer`, `KnownApp`, `OwnerLookups`, and
		// `ImportanceBand::of_score`, argued in that section.
		//
		// 119 → 120 (2026-11-13): `Signature::read`, which settles when a
		// notarization ticket is news, argued in that section.
		//
		// 120 → 129 (2026-11-13, a folder's digest and an app's Library data):
		// `Children`, `FolderDigest::of`, `FolderClass::of`, `ByteShare::unchanged`,
		// `AppData::of`, `app_data_place`, `APP_DATA_PLACES`, `SHOWN_CHILDREN`,
		// and `UNCHANGED_FOR_SECS`, argued in that section.
		//
		// 129 → 132 (2026-11-13, items reached through their volume): `GitSnapshot`,
		// `SnapshotKind`, and `Download::of_archive`, argued in that section.
		//
		// 11 → 12 modules and root promises, 132 → 139 items (2026-11-13, the
		// card's next actions): the `actions` module (`AboutAction`, `Actions`,
		// `ActionCaps` with `none`, `RemoveBy`, `actions`) and
		// `OwnerQuestion::app_folder_above`, argued in that section.
		//
		// 139 → 140 (2026-11-13): `RecursiveSize::into_fact`, which reads a lower
		// bound with nothing counted as not indexed, argued in that section.
		//
		// 12 → 13 modules and root promises, 140 → 146 items (2026-11-13, the
		// egress line): the `model` module (`ModelCard`, `model::for_model`,
		// `ProtectedReason`, `Speak`, `SpokenSize`, `AboutDisclosure`), the one
		// projection of a card for a model, argued in that section.
		//
		// 146 → 147 (2026-11-13): `text::hides_reordering`, whether a name hid a
		// direction override the sanitizer dropped, so the card can say so once,
		// argued in that section.
		//
		// 147 → 149 (2026-11-14, invisible characters): `text::shown_text`, the one
		// sanitizer the app's peek, Ask Cmdr's question facts, and the AI take's
		// words share, and `text::HiddenInName`, the wire answer that replaced
		// `hides_reordering`'s bool (now `hidden_in_name`), argued in that section.
		//
		// 149 → 151 (2026-11-14, a picture's "What it shows" row):
		// `payload::ImageContents`, a wire type, and `ImageContents::of`, which
		// tags and lines show, argued in that section.
		//
		// 151 → 153 (2026-11-14, the real app's card): `owner::StandardFolder`, a
		// wire type naming the folders the OS sets up, and `RealType::by_name`, the
		// Kind row where Cmdr reads no bytes, argued in that section.
		//
		// 153 → 154 (2026-11-18, Mac-only standard folders): `owner::DiskLayout`,
		// whose folder layout the item's disk follows, argued in that section.
		//
		// 154 → 157 (2026-12-02, Linux's `user-dirs.dirs` folders): `owner::HomeFolders`
		// and its `english` and `linux` constructors, where the home folder's standard
		// children are, argued in that section.
		//
		// 157 → 158 (2026-12-02, a tool's folder in home, #1179): `owner::HomeTool`,
		// the wire token naming the tool, argued in that section.
		//
		// 158 → 160 (2026-12-27, a folder's main kinds, #1180): `digest::MainKinds`, a wire
		// type, and `MainKinds::of`, which kinds a line names, argued in that section.
		Name: "cmdr-about",
		Ceilings: surfaceCeilings{
			RootPromises:   13,
			PublicModules:  13,
			SubsystemItems: 160,
		},
	},
	{
		// Measured 2026-12-09, at the crate's creation (#1632), and set to exactly
		// what it exposes, with no headroom. Argued item by item in
		// `crates/cmdr-theme/DETAILS.md` § "The public surface".
		//
		// 26 root promises, all flat re-exports (every module is private): the key
		// table (`THEME_KEYS`, `theme_key`, `ThemeKey`, `KeyGroup`, `ValueKind`,
		// `HouseDefault`), the value vocabulary (`Rgba`, `FontStack`, `FontFamily`,
		// `ThemeValue`, `ThemeValues`, `Appearance`), the parse (`parse_theme`,
		// `ParsedTheme`, `ThemeMetadata`, `KeyStatus`, `KeyOutcome`), the problems
		// (`ThemeProblem`, `ThemeProblemKind`, `TextPosition`, `Section`), the merge
		// (`ResolvedTheme`), `BuiltInTheme`, the completed payload (`ThemePayload`,
		// `ModePayload`), and the starter file (`starter_theme`).
		Name: "cmdr-theme",
		Ceilings: surfaceCeilings{
			RootPromises:   26,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
	{
		// Measured 2026-12-19 at the crate's creation (#1993, M0), exactly what it
		// exposes. Every later tool adds one fn to `schemas` and one to `jobs` (or its
		// family's module): raise with it. Argued item by item in
		// `crates/cmdr-agent-tools/DETAILS.md` § "The public surface"; `Host` is a plain
		// struct of values and seams, so no `HandleType`.
		//
		// M1 (#1993) added `pub mod place` (19 items: the place vocabulary and resolver the
		// app re-exports) and the `VolumeFactsSource` seam trait at the root. M3a (#1993)
		// added the `DiskAccess` seam: its trait and its `DiskAccessFact` answer, which a
		// host implements and names. M2 (the job reads) added the two seams a host answers
		// (`OperationLogReads`, `SettledOps` with its `SettledOp` / `SettledEnding`) and
		// three tools' schema and handler fns. Measured with all three, 2026-12-19.
		//
		// TC1 (the typed core, #2103) added `refusal_tokens()` at the root: the one list of the
		// refusal tokens the crate's typed tools answer, which the app's token list checks itself
		// against, so a token means one thing across every door.
		//
		// M6 (#1993) moved `about_item` in and added `pub mod read` (the read tools' family,
		// where M3b's and M4's tools join it): its schema fn and handler fn, plus the `About`
		// seam a host answers with its `AboutLookup` answer, both re-exported at the root like
		// the other seams. Measured 2026-12-19.
		//
		// M4 (`search` moves in, #1993) added `pub mod read` with its handler and the four fns
		// `ai_search` (which stays in the app, because it calls the model) reaches the run and
		// the shaping through (`run_search`, `shape_ai_search`, `row_limit`, `wait_budget`),
		// `schemas::search`, and the `LiveSearch` seam with its `LiveSearchError` at the root.
		// Merged M3b + M4 + M6, measured 2026-12-19: 39 root promises, 40 items.
		//
		// M3b (#1993) moved `list_dir` in: `pub mod read` (the family's module: `list_dir`
		// and `human_size`, the one spoken-size formatter the app's about card shares),
		// `schemas::list_dir`, the three seams a host answers (`IndexReads` with its
		// `IndexVolumeFact`, `LiveListing`, `Space`), and `shown_location`, the `location`
		// serializer the app's pane tools share. `is_zero` went crate-private (no app caller).
		//
		// M7 (#1993) added `pub mod write` (the write tools' family: `create_folder`,
		// `create_file`, `tag`), their three schema fns, the `Tags` seam a host answers
		// (its trait plus the six types it speaks: `TagChange`, `TagAction`, `TagColor`,
		// `TagsWritten`, `TagSkip`, `TagSkipReason`), and `path_fields` with its `PathField` and
		// `PathUse`: the path door's list for the crate's own tools, read off the request types.
		// The `ContentGate` seam and its `WriteTargetRefusal` fact (the write-target rules the creates ask) add two more.
		// Merged M3b + M4 + M6 + M7, measured 2026-12-19: 52 root promises, 46 items.
		// M5 (`folder_sizes`) adds its schema fn and its handler fn: 48 items.
		//
		// M8b1 (#1993, the transfer safety gate) adds two root promises, `PlaceIdentity` (the
		// fact a host reads for a destination's physical place, which the plan and the start
		// compare) and `leave_out_hook` (the one fn that turns the host's `ContentGate` into
		// the engine's protected-entries hook, so one rule feeds both), and three items in
		// `write`: `TransferKind`, `plan_transfer` (the intent the host's ask shows a person),
		// and `start_transfer` (the start that runs from what they agreed to). `copy` and
		// `move` call the same layer, so they add only their schema fn and handler fn.
		// The review round adds `Caution` (what a person must agree to knowingly: protected ground
		// under a source that moves or under a place a folder merges into), a field type of
		// `WriteIntent` the host's question words. Measured 2026-12-19: 55 root promises, 51 items.
		//
		// M8b2 (#1993, `copy`) adds exactly the two fns the line above promised: its schema
		// fn and its handler fn. Its request, answer, and refusal are the layer's, crate-private.
		// Measured 2026-12-20: 55 root promises, 53 items.
		//
		// The M8b2 review adds `Consent` (a call's standing on a person's yes: agreed, nobody to ask, or
		// not asked), the type `CallCtx::consent` carries, so a host can build one, and `SkipList` (where a
		// settled record's skip list stands: pending, known, or unrecorded), which a host's `SettledOp` carries: 57.
		//
		// M9b (#1993, `rename` and `compress`) adds six items: each tool's schema fn and
		// handler fn, and one `plan_*` fn each (`plan_rename`, `plan_compress`), since the host's ask plans
		// a rename or a compress from the call's params the way `plan_transfer` plans a copy. Their requests,
		// answers, and refusals stay crate-private (the layer's `TransferRefusal` carries the new tokens).
		// M9a (#1993, `move` and `trash`) adds five fns: each tool's schema fn and handler
		// fn, and `write::plan_trash`, the one the app's ask calls to plan a trash. A trash has no
		// destination, so it can't ride `plan_transfer`'s request without a variant every transfer step
		// would then have to refuse. Their requests, answers, and refusals stay crate-private. 57 root
		// promises, 58 items.
		//
		// M8c (#1993, `extract_archive`) adds exactly three items: its schema fn, its handler fn,
		// and `plan_extract` (the host's ask plans the archive's entries as a copy's sources, as
		// `plan_transfer` does for a copy). Its request, answer, and refusals stay crate-private.
		// Merged with M9b: 57 root promises, 67 items.
		//
		// M10b (#1993, `operations_rollback` moves in) adds four items: its schema fn, its handler
		// fn, `jobs::plan_rollback` (the host's ask plans a rollback against the journal's own gate,
		// so nobody is asked about what can't run), and `RollbackPlan` (what that plan answers, which
		// the host words as a question). Its request, answer, and refusals stay crate-private.
		// 57 root promises, 71 items.
		//
		// G5a1 (#1994) adds one root promise, `OperationCredit`: the seam that tells the host which
		// outside agent started an operation, so the write engine never hears of one.
		//
		// The agent path door (#1994, G4a3) raised three: `place` 19 -> 23, the one walk a
		// request's path takes (`request_steps`, `RequestSteps`, `physical_place`, `PlaceStop`),
		// shared by `list_dir` and the app's door so there's no second walk to drift; `write`
		// 17 -> 19 (`LightWrite`, `plan_light_write`: what a create or tag would do, for a host
		// deciding whether to ask); and the root's `WalkedPlaces`, a `CallCtx` field the door
		// fills. 59 root promises, 77 items.
		//
		// A caller with a grant (#1994) adds `GrantedGround`, the question `CallCtx.scope`
		// answers and only the host can, and `jobs::own_operations`, so the host's own views
		// and `await` ask the crate which operations an agent started instead of a second
		// rule beside it. 60 root promises, 78 items.
		//
		// The app's `tools` naming no app module (#2051) adds `zone` (this machine's calendar, the
		// `LocalDays` a desktop host hands in, with its three formatters) and `place`'s
		// `to_store_path` / `from_store_path`: 6 modules, 84 items. The same step adds `ContentTool`
		// and `ProtectedContent`, how a read of contents and a refusal of one is written down, which
		// the app's security log and the tools both name: 63 root promises.
		Name: "cmdr-agent-tools",
		// Raised on 2026-12-26 (#2051): `granted`, what a calling agent's grant opens on this computer
		// (`AgentScope`, `Ground`, the functions that read one), its lookup, and its live operations
		// (`AgentOps`). It came down from the app's `grants/` whole, since the tools' crate judges
		// every place by it; keeping grants and looking an agent up stay in the app.
		Ceilings: surfaceCeilings{
			RootPromises:   64,
			PublicModules:  7,
			SubsystemItems: 103,
		},
	},
	{
		// Measured 2026-12-26, when the crate was made (#2577), and set to exactly what it exposes,
		// with no headroom.
		//
		// Root promises alone, no public module: the reducer (`Session`) and the plain data it
		// speaks (events, effects, answers, status), the two stores and what a launch finds, the
		// ids, and the names. The record stays inside. A new item is argued in
		// `crates/cmdr-remote-edit/DETAILS.md` first.
		Name: "cmdr-remote-edit",
		// Raised the same day by what an expiry pass answers (`Expired`): the host has to tell a
		// dormant session that its original went.
		Ceilings: surfaceCeilings{
			RootPromises:   40,
			PublicModules:  0,
			SubsystemItems: 0,
		},
	},
}
