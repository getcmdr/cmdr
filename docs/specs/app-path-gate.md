# App path gate: the rulebook

The type-level gate of `docs/specs/app-path-plan.md` § 10f ("First, the type-level gate") and § "Keeping it that way",
as work for many agents. Opus decided every form here; an applier only applies them. Issue:
[#1225](https://github.com/getcmdr/cmdr/issues/1225).

- **Half 1** (this rulebook, in progress): `FileEntry.path` is an `AppPathBuf` and `.name` an `AppNameBuf`, so no row
  reaches a `std::path` constructor untyped. The flip is in (`cmdr-fs` converted); every other crate's sites convert by
  the classes below.
- **Half 2** (§ "Half 2: the exits"): `as_str` and `into_string` on `AppPath` / `AppPathBuf` / `AppName` / `AppNameBuf`
  are in `clippy.toml`'s `disallowed-methods`, and the four types have no `Display`. Text leaves through `wire()`, the
  one named door (and `to_text()`, its refusing twin for a store that must read back what it writes). A reasoned
  `#[expect(clippy::disallowed_methods, reason = "…")]` sits only where a store writes the own spelling on purpose.
- The vocabulary's design and why: `crates/cmdr-fs/DETAILS.md` § "App paths" (the `wire()` and `FileEntry` bullets).

## The rule that overrides everything

**A site that fits no class below, or doesn't compile under its assigned form, is marked and bounced to the lead, ❌
never improvised.** Bounce = leave the site as is, add its row to your report with the class you tried and the
compiler's words. The loud rules of `app-path-plan.md` hold: byte-identical macOS and Linux, never lossy, wire
unchanged, no store migrations, `ESCAPES_LIVE` false. ❌ Never edit a pinned expectation to green a conversion.

## Why the forms keep every byte

Every `FileEntry` row is made from its old text through the listed doors (`FileEntry::from_listed_text` =
`AppName::from_listed_text` + `AppPath::from_listed_row`), and `wire()` is their exact inverse (property-tested in
`crates/cmdr-fs/src/app_path/wire_test.rs`). So `X.name.wire()` is, byte for byte, the `String` the field used to hold,
and `Display`, `Serialize`, `LogPrivate`, and the `PartialEq<str>` family all read that same text. ❌ Never `as_str()`
on a row's field: that's the value's own (escaped) spelling, which differs for a name literally holding a plane-16 code
point.

## The vocabulary

- `wire()` on `AppPath` / `AppName` (so on both fields): the old text, a `Cow<str>`.
- `as_app_name()` / `as_app_path()`: the typed borrow of the field.
- `FileEntry::new(AppNameBuf, AppPathBuf, is_dir, is_symlink)`; `FileEntry::from_listed_text(&str, &str, …)`
  (`Result<_, NotARow>`); tests: `FileEntry::test_row(name, path, …)` (both `impl AsRef<str>`, panics on a refused row)
  and `FileEntry::test_at(path, …)` (named by the path's last name).
- `cmdr_fs::app_name!("a.txt")` and `cmdr_fs::app_path!("/a")` in tests (both need `cmdr-fs`'s `testing` feature in the
  crate's dev-dependencies; add it if it's missing).
- Comparisons that already compile: `X.name == "a.txt"`, `X.name == some_string`, `X.path == cow`, `"a" == X.name`.
- `LogPrivate::path(&X.path)` and friends take the typed fields as they are: no edit.
- **A label row** (David, 2026-12-08): a row whose shown name isn't a file name (a git commit, stash, ref like
  `feature/foo`, tag, or submodule; a device's, share's, or server's row) is made by
  `FileEntry::labeled(label, path, …)` / `labeled_at_text`: `name` is the path's own last name (a root's: the label when
  it's one plain name, else a scheme root's authority), `label` the shown text, which the wire sends as `name`. A reader
  that shows, sorts, filters, or keys a row by the text the frontend knows it by reads `X.listed_name()` (the label or
  `X.name.wire()`); arithmetic that addresses the file reads `X.name`. ❌ Never join a label onto a folder: a label row
  is no addressable file. Decided in `wave1-labels-decisions.tsv`.

## The classes (half 1)

Each class: where it shows, the exact form, one example. `X` is the row expression (`entry`, `e`,
`listing.entries()[i]`), `F` is `name` or `path`.

### Mechanical

- **M1 text-arg**: `&X.F` where a `&str` is expected (E0308, the span is `&X.F`). Form: `&X.F.wire()`. Example:
  `normalize_path(&entry.path)` → `normalize_path(&entry.path.wire())`. If borrowck then says the temporary is dropped
  while borrowed (E0716), hoist: `let F_text = X.F.wire();` on the line above, and pass `&F_text`.
- **M2 owned-text**: `X.F` or `X.F.clone()` where a `String` is expected (a struct field, an argument, a tuple, an
  `Option`). Form: `X.F.wire().into_owned()`. Example: `name: entry.name,` → `name: entry.name.wire().into_owned(),`.
  When the error points at one arm of an `if` or `match` (E0308 "incompatible types"), the edit is the OTHER arm's `X.F`
  or `X.F.clone()`, by this same form.
- **M3 owned-text-collect**: E0277 "a value of type `Vec<String>` / `HashMap<String, _>` cannot be built from an
  iterator over `AppNameBuf` / `AppPathBuf`", or a closure whose inferred map now holds the typed value (E0308 on the
  closure). The edit is in the closure feeding it (usually a line or two above the span): each `X.F` / `X.F.clone()` it
  yields becomes `X.F.wire().into_owned()`. Example: `.map(|e| e.name.clone()).collect()` →
  `.map(|e| e.name.wire().into_owned()).collect()`.
- **M4 str-method**: E0599 "no method named `to_lowercase` / `starts_with` / `ends_with` / `contains` / `parse` / `len`
  / `is_empty` / `chars` / `trim…` found for `AppNameBuf`". Form: `X.name.wire().method(…)`. Example:
  `a.name.to_lowercase()` → `a.name.wire().to_lowercase()`. The same on `AppPathBuf` (`rfind`, `rsplit`, `split`,
  slicing) is B4, ❌ not this.
- **M5 text-key**: a lookup in a `String`-keyed map or set (`get`, `contains`, `contains_key`, `remove`) with `&X.F`
  (E0277 "`String: Borrow<AppNameBuf>`", or E0308 on the argument). Form: `&*X.F.wire()`. Example:
  `dot_hidden.contains(&entry.name)` → `dot_hidden.contains(&*entry.name.wire())`.
- **M6 format-name**: `X.name` as a `{}` argument of `format!` / `write!` / `panic!` / an assert message (E0277
  "`AppNameBuf` doesn't implement `Display`"). Form: `X.name.wire()`. Example: `format!("{}/{}", dir, entry.name)` →
  `format!("{}/{}", dir, entry.name.wire())`.
- **M7 redundant-door**: the field's text read back through a listed door: `AppName::from_listed_text(&X.name)`,
  `AppName::from_app_spelling(&X.name)`, `AppPath::from_listed_row(&X.path)` (E0308 on `&X.F`). The field already is
  that value. Forms, by how the result was handled:
  - followed by `?`, `.ok()?`, `.unwrap()`, `.expect(…)`, or `.map_err(…)?` → `X.name.as_app_name()` (or
    `X.path.as_app_path()`), the handling dropped;
  - `let Ok(v) = DOOR else { … };` or `let Some(v) = DOOR.ok() else { … };` → `let v = X.name.as_app_name();`, the
    `else` block dropped;
  - followed by `.ok()` that feeds a chain (`.and_then(…)`) → `Some(X.name.as_app_name())`, the `.ok()` dropped;
  - a later `.into_owned()` on the result → `.to_owned()`; a closure, import, or variable left unused → deleted.
  - Example: `let name = AppName::from_listed_text(&entry.name).ok()?;` → `let name = entry.name.as_app_name();`.
- **M8 typed-ctor**: a typed value made text to build or assign a row: in `FileEntry::new(…)` or `X.F = …`, an argument
  that is an `AppPath` / `AppPathBuf` / `AppName` / `AppNameBuf` (check its type) followed by `.to_string()`,
  `.as_str().to_string()`, `.as_str().to_owned()`, or `.into_string()`. Form: the typed value itself (`v.to_owned()` for
  a borrow, `v` when owned). A string literal name in a TEST becomes `cmdr_fs::app_name!("lit").to_owned()`. Example:
  `entry.path = own.as_str().to_string();` → `entry.path = own.to_owned();`. If the value is a `&str` or `String`, it's
  B1 (production) or M9 (test).
- **M9 test-row**: `FileEntry::new(…)` in test code (`*_test.rs`, `*_tests.rs`, `tests.rs`, `tests/`, `testing.rs`,
  `test_*.rs`, `test_fixtures.rs`, a `#[cfg(test)]` module, a fixture helper only tests call) with TEXT arguments. Form:
  `FileEntry::test_row(…)`, dropping `.into()`, `.to_string()`, and `.to_owned()` inside the call; an empty placeholder
  name (`String::new()`, `""`) → `FileEntry::test_at(path, is_dir, is_symlink)`. Example:
  `FileEntry::new("a.txt".into(), "/x/a.txt".into(), false, false)` →
  `FileEntry::test_row("a.txt", "/x/a.txt", false, false)`. Scriptable:
  `perl docs/specs/app-path-gate/test-row.pl <files>` rewrites every call in a TEST file (❌ never a production one);
  then any argument that was a typed value's `.to_string()` fails to compile and takes M8.

### Silent (no compiler error; sweep for them in every file you touch, then by `half1-silent.tsv`)

- **S1 own-spelling**: `X.name.as_str()` / `X.path.as_str()` on a row still compiles (`AppName::as_str`) but answers the
  escaped spelling. Form: `X.F.wire()` (`&*X.F.wire()` where a `&str` is needed; `.wire().into_owned()` collected into a
  `Vec<String>`). Example: `lookup.contains(entry.name.as_str())` → `lookup.contains(&*entry.name.wire())`. ❗ Only on a
  `FileEntry`'s field: an `AppPath` variable's `as_str()` is half 2's.
- **S2 path-order**: `cmp`, `sort_by`, `sort_by_key`, `max_by`, `min_by`, or a `BTreeMap`/`BTreeSet` key on `X.path` now
  orders component-wise (`/docs/a` before `/docs-x`); a `String` ordered bytewise. Form: compare `X.path.wire()`.
  Example: `held.sort_by(|a, b| a.path.cmp(&b.path))` → `held.sort_by(|a, b| a.path.wire().cmp(&b.path.wire()))`. A site
  that WANTS the app's order (a new one) is B6.
- **S3 debug-text**: `{:?}` of `X.name` / `X.path` now prints `AppName("a")` where it printed `"a"`. Matters only where
  the text is compared or stored (a test's expected string, an error message a test pins). Form: `{:?}` of `X.F.wire()`.

### Bounce (the lead decides, per site)

- **B1 row-text-ctor**: production code builds a row (`FileEntry::new`, `X.F = …`) from TEXT a backend spelled. The lead
  decides where the typed values come from (often the backend already holds an `AppPathBuf` one level up), or takes
  `FileEntry::from_listed_text` with a typed refusal, which is a behavior change for a name no row can hold.
- **B2 label-row** (decided: `FileEntry::labeled`, § "The vocabulary"): the name isn't the path's last plain name: a git
  stash or commit label (`stash@{0}: WIP on a/b`), a volume's or share's display name on its root row, an empty
  placeholder in production.
- **B3 hostile-cell**: a test plants a name or path no row can hold (`..`, `a/b`, `""`, a climbing path), or calls
  `InMemoryVolume::set_reported_name` with one (it panics now). The defense it pinned moved to where a backend makes the
  row; the lead rewrites or retires the pin.
- **B4 text-arithmetic**: path text split, sliced, or joined by hand (`rfind('/')`, `rsplit('/')`, `[i..]`,
  `format!("{dir}/{name}")` into a row's path). Typed `parent` / `file_name` / `join` answer differently on bridge
  values, so the lead picks.
- **B5 borrowed-text-return**: a function or trait method returns `&str` / `Option<&str>` borrowed from the field
  (`SortableEntry::name`, `Observed::path`): a signature decision.
- **B6 other**: generic or inference fallout that no form above fixes, a site that wants the typed order or equality on
  purpose, and every form that doesn't compile.
- **F fallout**: a secondary error on the same statement as a classed site (a `?` whose type follows the constructor, a
  slice after an `rfind`). Re-check after the primary edit; ❌ no edit of its own.

## Procedure for an applier

1. Take the crates of the current wave (below), one crate per agent. Read the crate's `CLAUDE.md` chain first.
2. `cargo check -p <crate> --all-targets --message-format=short`. Each error: find its row in `half1-sites.tsv` (or
   classify a new one by the list above), apply the class's form, nothing else.
3. Sweep the files you touched for S1–S3, and the crate's rows in `half1-silent.tsv`.
4. Repeat until the crate checks clean, except bounced sites. Then `pnpm check clippy` and the crate's tests
   (`cargo nextest run -p <crate>`). A test that fails after a mechanical form is a bounce, ❌ never a pin edit.
5. Report: sites converted per class, every bounce (site, class tried, the compiler's words).

## The site lists

- `app-path-gate/half1-sites.tsv`: every error site the compiler shows on the flipped tree (2026-12-08, the flip
  commit): crate, target, file, line, column, error code, the expression, the message, and the wave. 150 sites: 103 from
  wave 1's libraries (`cargo check --workspace --all-targets --keep-going`) and 47 from `cmdr-listing`'s browser half
  (`cargo check -p cmdr-demo --target wasm32-unknown-unknown`, where `cmdr-listing` builds without `cmdr-sync`).
- `app-path-gate/half1-decisions.tsv`: those 150, each with its class, the source line, and the exact replacement line
  (empty for a bounce).
- `app-path-gate/wave1-decisions.tsv`, `app-path-gate/wave2-decisions.tsv`: every edit of a wave, exact before/after,
  class, and note. Apply with `perl docs/specs/app-path-gate/apply-decisions.pl <tsv>` from the repo root: rows apply in
  order, each replacing its `before` exactly `occurrences` times (default 1), and a count that doesn't match fails the
  row as a bounce. Then `cargo fmt -p <crate>` for every crate touched: rustfmt only re-wraps the lines the rows wrote.
  Wave 2 (158 rows, 202 sites) also carries five `cfg(windows)` test sites wave 1 left in `cmdr-local`.
- `app-path-gate/wave3-decisions.tsv` (161 rows) and `app-path-gate/wave4-decisions.tsv` (16 rows): the same shape. Wave
  3's test rows were cut from the compiler-clean tree hunk by hunk, so each applies exactly; its library and test
  targets check clean with the wave 1 label stand-ins in (`interim` column) and the `WAIT` rows untouched otherwise.
- `app-path-gate/wave5-sites.tsv` and `app-path-gate/wave5-silent.tsv`: wave 5's compiler sites and S1/S2 regex
  candidates, listed on waves 1–4 applied with the label stand-ins in.
- `app-path-gate/wave1-labels-decisions.tsv` (46 rows) then `app-path-gate/wave5-decisions.tsv` (164 rows): the same
  shape, cut from the compiler-clean tree hunk by hunk (each `before` unique as the rows apply in order). Applied in
  that order on waves 1–4 plus the `FileEntry.label` commit, the workspace checks clean (native, `wasm32` demo, clippy)
  and the app's and every touched crate's tests pass.
- `app-path-gate/half1-silent.tsv`: regex candidates for S1 (201) and S2 (22), an upper bound (the regex can't tell a
  row from another type's field). Line numbers drift: re-derive with the check before acting.

## Waves

A crate shows its own errors only once everything it builds on compiles, and its test targets wait on its own library
too (each crate's dev-dependencies name itself with the `testing` feature).

- **Wave 0**: `cmdr-fs`. Done in the flip commit, except the three bounced cells (§ "Open decisions").
- **Wave 1**: `cmdr-adb`, `cmdr-archive`, `cmdr-git`, `cmdr-index`, `cmdr-local`, `cmdr-mtp`, `cmdr-nfs`,
  `cmdr-operation-log`, `cmdr-restic`, `cmdr-s3`, `cmdr-sftp`, `cmdr-smb`, `cmdr-sync`, `cmdr-viewer`, `cmdr-webdav`
  (and `cmdr-media-meta`, `cmdr-search`: no sites). Library lists COMPLETE now. Test targets: complete for
  `cmdr-operation-log`, `cmdr-viewer`, and `cmdr-sync`; every other crate's tests wait on its own library, and
  `cmdr-restic`'s also on `cmdr-local` and `cmdr-smb`.
- **Wave 2**: `cmdr-listing`, decided whole in `wave2-decisions.tsv` (native and `wasm32` halves, its tests, and its
  silent sites). Two signatures change there: `SortableEntry::name` and `Observed::path` answer `Cow<str>` (the row's
  `wire()`), since a `&str` borrowed from a typed field would be its escaped spelling. `index-query` and
  `operation-log-dump` name no `FileEntry`: no sites, silent ones included.
- **Wave 3**: `cmdr-operations` (tests also on `cmdr-adb`, `cmdr-local`, `cmdr-s3`, `cmdr-sftp`, `cmdr-smb`,
  `cmdr-webdav`), `cmdr-brief-columns`. Listed on wave 2 applied: `wave3-sites.tsv` (65 sites: `cmdr-operations`'
  library 64, 37 of them on `wasm32` too via `cmdr-demo`; `cmdr-brief-columns`' tests 1, its library already compiles)
  and `wave3-silent.tsv` (regex candidates: S1 20, S2 3). `cmdr-operations`' tests wait on its library, and on the
  `cmdr-smb` label row. Decided whole in `wave3-decisions.tsv`. One signature changes: `TreeOrder::sort`'s `facts`
  answers `Cow<str>`, so tree order (the progress tree's and a fresh zip's entry order) sorts by each row's `wire()`.
  Every site that decides a reap, a landing name, "same name", or a journal row keeps its exact text (`.wire()` on the
  doors it passed, ❌ not M7, where an `Err` arm refuses). The hostile cells (B3) re-pin at the row door
  (`FileEntry::from_listed_text` answers `NotARow`); `listed_path` reads the typed field.
- **Wave 4**: `cmdr-multi-rename`, decided whole in `wave4-decisions.tsv`.
- **Wave 5**: the app (`apps/desktop/src-tauri`, package `cmdr`) and `cmdr-demo` (native and `wasm32`). Listed:
  `wave5-sites.tsv` (169 sites: the app 152, lib and lib test together; `cmdr-demo` 17, 11 of them on `wasm32` too) and
  `wave5-silent.tsv` (S1 90, S2 3). The app's other test targets wait on its library. Decided whole in
  `wave5-decisions.tsv` (164 rows), applied after `wave1-labels-decisions.tsv`. Text exits of a row's SHOWN name (About,
  the AI prompt, the agent's listing and pane state) read `listed_name()`; the rest reads `.wire()`. Two signatures
  change: `server_entry` answers `Option` (a server row no row can hold is skipped and counted) and `share_entry`
  answers `Result<_, NotARow>`. The drag-out hostile cell (B3) re-pins at the row door. Of the 93 silent candidates, the
  compiler (a temporary `#[deprecated]` on `as_str`) found 22 typed, 18 of them a row's field; both S2 candidates sort
  another type.
- **Labels** (`wave1-labels-decisions.tsv`, 46 rows): the 10 wave 1 label rows (`FileEntry::labeled`; a commit row keeps
  its sha as its name and sets `label` after, as it set the name), plus `cmdr-listing`'s readers of the text the
  frontend knows a row by (sort, filter, fuzzy jump, selection, patch keys, the overlay dedupe, the index oracle) and
  `cmdr-git`'s pins on a row's shown name, moved to `listed_name()`.
- **The label sweep** (`wave134-label-sweep-decisions.tsv`, 8 rows, applied after `wave5-decisions.tsv`): of the name
  readers in waves 1, 3, and 4 (193 grep hits), the ones about the text a row shows move to `listed_name()`: the git
  portal's category sorts (branches, tags, submodules, worktrees), its worktree and submodule stat lookups (a
  `vendor/inner` submodule is named `inner`, so `name` missed it; a new cell pins it), and Brief's column width. Every
  other reader means the file's real last name (the write engine, the index, sync, Multi-Rename, the backends) and stays
  on `name`.

## The sample (half 1's 150 visible sites, all classed)

- M1 48, M4 13, M3 11, M2 10, M5 6, M7 6, M8 3, M6 2, M9 2; S-classes aren't errors and aren't counted here.
- B1 35, B2 5, B4 4, B5 2; F 3.
- Mechanical: 101 of 150 (67%). Purely textual, a line rewrite with no judgment (M1, M2, M4, M5, M6, M9): 81 (54%).
  Bounced: 46 (31%), nearly all production row constructors in the backends, which wave 1 is made of; the later waves
  are mostly consumers and tests, so expect the mechanical share to rise there.
- Checked by applying: every M1–M6, M8, and M9 row of `half1-decisions.tsv` applied to the tree compiled, except one M6
  whose `if` arm needed M2 too (the rule above now says so).

## Open decisions (for the lead)

- **The `cmdr-fs` cells that fail on purpose** (never edited to green): `scan_walk_test`'s
  `a_listed_name_that_is_no_plain_name_fails_the_walk_typed` and `a_refused_listed_name_names_the_folder_that_listed_it`
  plant `..` and `a/b` as listed names, and `patching_test`'s `a_parent_with_no_canonical_twin_still_patches_its_child`
  plants a row path holding `..`. No row can hold those now. Recommended: re-pin each at the row door
  (`FileEntry::from_listed_text` refuses `NotARow`) and keep the walk's refusal as defense in depth.
- **B2's label rows**: decided by David (2026-12-08), `FileEntry.label` (§ "The vocabulary"; `cmdr-fs`'s `DETAILS.md` §
  "App paths"). The 10 wave 1 rows apply by `wave1-labels-decisions.tsv`, which also moves `cmdr-listing`'s readers of
  the text the frontend knows a row by to `listed_name()`.
- **`InMemoryVolume`'s root row**: decided with the labels. A scheme root (`sftp://host`) lists as a label row showing
  the empty name it always had, standing on the root's authority (`keys::listed_row`), so `cmdr-operations`'
  `every_root_shape_journals_each_files_source_and_destination` passes with the oracle unrelaxed.
- **B1's refusal policy**: a hostile server listing a name no row can hold used to list it (and fail a later walk);
  `from_listed_text` refuses it at the listing. Recommended: skip and count such a row, as a walk counts a skip, ❌
  never fail the whole folder.

## Half 2: the exits

The ban and `cmdr-fs`'s own conversion are in (the half-2 foundation commit): `clippy.toml` (the root's and every crate
copy, kept whole by `app-path-text-exit-ban`) refuses `AppPath::as_str`, `AppName::as_str`, `AppPathBuf::into_string`,
and `AppNameBuf::into_string`, and `AppPath` / `AppPathBuf` / `AppName` have no `Display`. Every other crate converts by
the three tables below. Decided by the effort's lead (2026-12-09): `wire()` is the one named door, so it stays open; an
expect sits only where the own spelling is wanted on purpose (X1, X2).

### Why `wire()` keeps every byte

`as_str` is the value's own spelling; `wire()` is `to_text()` or, for a name no literal text spells, that same own
spelling. The two differ only for a name literally holding an escape-range code point (U+10E800–U+10EFFF,
U+10FE80–U+10FEFF), where `as_str` was the #1524 bug (its text reads back as a different path). So every class below is
byte-identical for every other name on macOS and Linux, and the wire, the rows, and the stores keep their bytes.

### The classes (half 2)

`X` is the typed value (`path`, `entry.path`, `self.root.app()`). Mechanical:

- **W1 text-arg**: `X.as_str()` where a `&str` is taken → `&X.wire()` (`&*X.wire()` where no auto-deref reaches it: a
  generic parameter, a comparison); a method on it → `X.wire().method(…)`; a `let t = X.as_str();` → `let t = X.wire();`
  and its uses borrow (`&t`). When borrowck says the temporary is dropped while borrowed (E0716, E0515), hoist:
  `let x_text = X.wire();` on the line above. Example: `climbs_above_the_root(text, self.root.app().as_str())` →
  `climbs_above_the_root(text, &self.root.app().wire())`.
- **W2 owned-text**: `X.as_str().to_owned()` / `.to_string()`, `X.into_string()`, and `X.to_string()` (`Display`, gone)
  → `X.wire().into_owned()`. Example: `path: path.into_string(),` → `path: path.wire().into_owned(),`.
- **W4 format**: `X` (or `X.as_str()`) as a `{}` argument of `format!` / `write!` / `panic!` / an assert → `X.wire()`;
  an inline `{x}` capture of a typed `x` → a named argument `x = x.wire()` appended to the call. Example:
  `panic!("listing {dir}: {e:?}")` → `panic!("listing {dir}: {e:?}", dir = dir.wire())`.
- **W5 log-typed**: `LogPrivate::path(X.as_str())` (and `dir_path`, `name`, `new`) → `LogPrivate::path(X)`, `&X` when
  `X` is owned: `LogPrivate` logs the wire text itself.
- **W6 fn-path**: `.map(AppPathBuf::into_string)` → `.map(|path| path.wire().into_owned())`; `AppPath::as_str` as a
  function → `|path| path.wire()`, plus `.as_deref()` where the result meets an `Option<&str>`.
- **W7 escape-view**: an escape question on the own spelling asks the typed value: `X.as_str().chars().any(is_escape)` →
  `X.holds_escape()`, `listed_text(X.as_str())` → `X.listed_text()`, `listed_row_name(X.as_str())` →
  `X.listed_row_text()`.
- **W8 import**: a `use` the conversion left unused goes, or one it needs (`std::borrow::Cow`) comes.
- **X1 store-expect**: a store whose text IS the own spelling, decoded by the store's own rule: the index's
  `stored_text` and its scan root's key (`ScanContext::new`), the journal's `StoredPath::stored`. They keep `as_str`
  under `#[expect(clippy::disallowed_methods, reason = "store writer: …")]`, byte for byte.
- **X2 own-spelling round trip**: text handed straight back to a door that reads the own spelling: the write
  destination's anchor (`routing/destination.rs`, `anchor_at_root` reads `from_wire`, twice) and the size count's
  volume-relative names (`listing_index_sizes/count/measure.rs`, `RelativeAppPath::new`). They keep `as_str` /
  `into_string` under `reason = "own-spelling round trip: …"`; `wire()` there broke
  `routing::tests::a_literal_escape_range_code_point_anchors_as_the_bridge_spelled_it`.
- **H hand-decided**: a signature that now answers `Cow<str>` or a typed value (`in_flight_sweep_surface`'s `log_text`
  answers `&AppPath`; the fuzz harness's `Routes::path` / `renames` answer `Cow`), a typed comparison, or a redundant
  door dropped. The row's before/after is the decision.

Bounce classes (none open: every site is decided in the tables):

- **B-own**: a consumer that reads the OWN spelling on purpose, other than a store: an app-spelling door
  (`from_normalized`, `from_app_spelling`) fed `as_str`, byte arithmetic paired with other own-spelling offsets, an
  escape function with no typed view. Decide per site: a typed operation (no text at all), a new typed view in `cmdr-fs`
  (as W7's), or, for this crate's own code only, `spelling()`.
- **B-sig**: a function or trait method returning `&str` borrowed from the value (`fn path(…) -> &str`): a signature
  decision (`Cow<str>`, or the typed value).

### The tables

Cut by `cut-decisions.pl` from the validated tree, hunk by hunk, against the foundation commit (each `before` unique as
the rows apply in order); classes by `half2-classes.pl`. Apply in order, each with `apply-decisions.pl`, then
`cargo fmt --all` (a no-op on the validated tree):

1. `half2-wave1-decisions.tsv` (315 rows): `cmdr-adb`, `cmdr-archive`, `cmdr-git`, `cmdr-index`, `cmdr-listing`,
   `cmdr-local`, `cmdr-mtp`, `cmdr-nfs`, `cmdr-operation-log`, `cmdr-restic`, `cmdr-s3`, `cmdr-sftp`, `cmdr-smb`,
   `cmdr-sync`, `cmdr-viewer`, `cmdr-webdav`.
2. `half2-wave2-decisions.tsv` (117 rows): `cmdr-operations`.
3. `half2-wave3-decisions.tsv` (351 rows): the app (340) and `cmdr-demo` (11).

Classes over the 783 rows: W1 339, W2 191, W5 129, W4 29, W6 26, W8 15, W7 14, X1 3, X2 3, H 34. Validated on the three
applied, on half 1 as landed (macOS host, 2026-12-09): `cargo clippy --workspace --all-targets` clean, and with
`-p cmdr --features virtual-mtp,smb-e2e,playwright-e2e`; `desktop-rust-clippy-windows` and `desktop-rust-clippy-linux`
green; `cmdr-demo` and `cmdr-viewer` clean on `wasm32`; `desktop-rust-demo-wasm` green; `cargo nextest run` over the app
and every touched crate (18,700 tests) green.

### Not covered (follow-ups for the lead)

- `wire()` open means `Path::new(&*x.wire())` compiles: the soundness the plan asked of the gate (an escape reaches
  `std::path` only through a reviewed `expect`) holds only once `wire()` is banned too, or once `app-path-std-bridge`'s
  text tripwire matches a `.wire()` handed to a `std::path` constructor.
- `ScanContext::new` keys a scan root by its `as_str`, while the index stores every row through `stored_text`: for a
  root holding an escape the two differ (kept byte for byte here, an X1 expect).
