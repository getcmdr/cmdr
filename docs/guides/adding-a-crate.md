# Adding a workspace crate

The steps for a new crate under `crates/`, in order. Each points to the doc that owns the mechanism; read that, not a
copy here. A recent small model to copy: `crates/cmdr-sort/` (vocabulary only), or `crates/cmdr-archive/` for a backend.

1. **Join the workspace.** Add the path to the root `Cargo.toml`'s `[workspace] members`. Copy a sibling's `[package]`
   block (`version = "0.0.0"`, `edition = "2024"`, `license = "LicenseRef-BSL-1.1"`, `publish = false`) and its
   `[lints] workspace = true`. A tool or a platform-bound crate declares `kind` / `platforms` in
   `[package.metadata.cmdr]`; the default is a portable `app` member (`scripts/check/checks/DETAILS.md` § "Workspace
   geometry: which members a Rust check reaches").
2. **Get scanned and tested.** `pnpm check workspace-member-coverage` proves every lane and scanner reaches the member.
   A Rust check never hardcodes a crate path: scanners take theirs from `ScannerRoots` / `ScannerMemberKinds`
   (`scripts/check/checks/CLAUDE.md`, and § "Workspace member coverage" in its `DETAILS.md`).
3. **Stay app-free.** Add the crate to `guardedIndexCrates` in `scripts/check/checks/index-crate-isolation.go`. Unless
   it's shared vocabulary like `cmdr-fs`, also give it a `surfaceGuardedCrates` entry in
   `index-crate-isolation-ceilings.go` at exactly what it exposes, with the rationale in the entry and in the crate's
   `DETAILS.md`. Raising a ceiling later is the one allowlist carve-out an agent may take, and only when the wider
   surface is genuinely better, said in that `DETAILS.md` and the commit (`scripts/check/checks/DETAILS.md` § "Allowlist
   consent"). Then `pnpm check index-crate-isolation`.
4. **No module cycles.** Run `pnpm check module-cycles` on the new crate before landing: it's slow and not in `--fast`,
   so a cycle there has slipped through to CI and failed it (`scripts/check/checks/DETAILS.md` § "Rust module cycles").
5. **The browser demo.** If `cmdr-demo` links the crate (directly or through another path dep), add it to
   `websiteDemoInputs` in `scripts/check/checks/inputs.go`, or the local website Docker build reuses a stale engine
   (`crates/cmdr-demo/DETAILS.md` § The build).
6. **Dependencies.** Each new dep follows `AGENTS.md` § Dependencies: latest stable version checked at the source, and
   `pnpm check desktop-rust-cargo-deny` green.
7. **The fuzz lockfile.** `fuzz/` keeps its own `Cargo.lock` (`fuzz/CLAUDE.md`), and CI builds it `--locked`. If a fuzz
   target reaches the new crate (through `cmdr-operations`, a backend, or anything above them), the lock must record it:
   `pnpm check fuzz-lock-in-step` (in `--fast`) adds it on a local run. Commit the rewritten `fuzz/Cargo.lock`.
8. **Docs.** Give the crate a `CLAUDE.md` + `DETAILS.md` pair (`AGENTS.md` § Docs), add it to `AGENTS.md` § File
   structure's `crates/` list with a two-to-four-word gloss, and to `docs/architecture.md` § Workspace crates: the
   app-free and capped-surface lists in its intro, plus a bullet saying what it owns and where its docs live.

## Moving code out of the app

What six moves for [#2562](https://github.com/getcmdr/cmdr/issues/2562) taught (volumes, secrets, state recovery, the
network, the file tools, the drives). A move makes the tests that leave with their code five to eight times faster (25 s
to about 5 s from saving an edit), and changes nothing for a test that stays in the app.

**The order**: hand things in while the code is still in the app, then move it by one script (kept in the commit
message), then the checks, then the docs. A person can review the first and the last; the middle one is mechanical.
Split a module that only half leaves before the move too, so the move is one `git mv`.

Handing things in:

- **A function gets what it uses as an argument.** A launch list (`FromApp`) exists only at a crate's border.
- **Ask lazily, ❌ never read at launch**: the index, the listings, and the keyring each open at their own point. What
  observes the listing engine is built before it, so it can only ask per call (`ListingSide` in `cmdr-drives`).
- **A lock or gate that was a global becomes part of the handed-in value**, and the app keeps one. OS callbacks and
  worker threads each hold a clone.
- **A volume host carries the app's runtime** (`VolumeHost::runtime`). A bare `tokio::spawn` panics on an OS thread,
  where `tauri::async_runtime` worked. Search the code for `tauri::`, a count of `crate::` calls misses it.
- **An early read ends the app with a message that names the missing call**, in a shipped build too, and a test pins the
  order in `lib.rs` (`drives_host.rs`).

The tests are the larger half:

- **Each test makes its own registry, network, or drives** (`OwnNetwork`, `OwnDrives`). What needs the running app stays
  there in a `*_cells/` folder, moved aside first.
- **A `cfg(test)` guard is off when the app's tests link the crate.** Use `any(test, feature = "testing")`, and let the
  app turn `testing` on as a dev-dependency only. Which secret store a test gets stays the app's own `cfg(test)`.
- **The app can't implement another crate's trait for a type that moved**: look for `impl … for <moved type>` first.
- **Shared test files compiled by `#[path]`** (`operations_host/backend_suites`) hide callers from a folder search.

The surface:

- **Start with everything `pub(crate)` and let the compiler open what the app calls**, on all three systems and with the
  E2E features: each asks for items the others don't.
- **`missing_docs` is on**, so write the doc lines before the move. A wire type's doc lines are in `bindings.ts`: give a
  field that has none `#[expect(missing_docs)]`, below the derive (above it, it cuts a `DEFAULT-OK` comment off).
- **One dependency section per crate**: `cfg-gate` reads one listed under macOS and again under Linux as macOS-only.

What goes quiet or wrong after a move:

- **Compare by script, before and after**: every log call as (level, target, text), every test by name, and
  `bindings.ts`. Every moved log line keeps its old target by name: filters and past reports know it.
- **Checks that name a path or a crate can pass on nothing**: `AndCrates` and the narrowed trees in
  `workspace-member-coverage.go`, `clippy-e2e-features`, and `fixture-lane-coverage`. Plant a violation in the new crate
  for each.
- **Lanes that pick tests by module path go empty**: the disk-image lane fails on zero tests, a nextest group doesn't.
- **Hand-run commands in comments run nothing and still look fine**: search for `nextest run -p cmdr` and
  `cargo test -p cmdr` in what moved, and for the old module path everywhere.
- **`.github/` names source paths** (`ci.yml`'s change filter, CodeQL's accepted findings), and changing them needs
  David's yes. `apps/website/src/lib/trust-sources.json` names some too.

Other systems: `clippy-linux` and `clippy-windows` run on every such landing, and find helpers only a Unix test uses.
For a quick answer on a Mac, `rustup target add` the two `-gnu` targets, give the C compiler stand-ins that do nothing
under the target's own variables (`CC_x86_64_unknown_linux_gnu`, ❌ never a `cc` on `PATH`: it also links the host's
build scripts), and run `cargo check --tests --target …`, about a minute a round.
