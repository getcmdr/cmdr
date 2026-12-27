# Written rules a machine could hold (2026-12-27)

The `❌` rules in the `CLAUDE.md` files that nothing enforces, ranked by what breaking one costs and how well a type, an
existing lint, or a check of ours could hold it (#2557). Read from about 1,150 marked rules on 2026-12-27; "clean" and
"N uses" come from a `git grep` that day, so check again before you start. Left out: rules that need a reader's
judgment, everything in `cmdr-operations`, `cmdr-operation-log`, and `cmdr-search`, and `type-drift`.

**Held now** (the rule's text shrank with it):

1. No test-only feature in a release build: `index-crate-isolation` asks cargo (`release-features.go`).
2. ❌ gix's own `Repository::is_dirty`, which can run a repo's commands: `clippy.toml`.
3. ❌ Tauri's restart, which skips the quit gate: `clippy.toml`.
4. ❌ `Sftp::close()`, which never returns: `clippy.toml`.
5. ❌ `getCurrentWindow().close()` in a child window, which can crash WebKit: `no-restricted-syntax`.

**Worth doing next**, best first:

6. `cmdr-git`: ❌ open a repo around the cache. Lint: `gix::open`. Two production uses and the fixtures need a reason or
   a door.
7. HTTP backends: ❌ `ClientBuilder::read_timeout`. Lint: `clippy.toml`. Clean.
8. Backends: ❌ `tokio::spawn`, use `host.runtime()`. Lint: a `clippy.toml` per crate, as `cmdr-listing` has. NFS, S3,
   SFTP, SMB, and WebDAV still do it in production code (mostly `spawn_blocking` for a credential read), so those move
   first.
9. Path crates: ❌ `std::path` arithmetic on an app or server path. Type: `AppPath` further out. The biggest win and the
   biggest job.
10. `commands/`: ❌ a bare `tokio::time::timeout`. Lint, once the uses that are meant carry a reason.
11. `cmdr-webdav`: ❌ `.text()` / `.bytes()` on an answer. Type: a wrapper that only reads up to a cap.
12. File list: ❌ `Math.min(...selection)`, which overflows at 200,000 rows. Type: a selection that isn't an array.
13. Licensing: ❌ `app.store("license.json")` by bare name. Lint: ban `StoreExt::store` outside one door.
14. `cmdr-archive`: ❌ `SimpleFileOptions::default()` without a date. A function that takes the date; four uses in
    `mutation/mutator.rs`, more in tests.
15. Media index: ❌ `above_threshold` directly. Type: narrow its visibility.
16. Listing host: ❌ `Listings::directory_changed` from app code. Lint, with the one door exempt.
17. Themes: ❌ `Window::theme` while holding the lock. Type: read it before the lock is reachable.
18. App shell: ❌ `@media (prefers-reduced-transparency)`. Lint: stylelint's `media-feature-name-disallowed-list`.
    Clean.
19. Updates: ❌ `@tauri-apps/plugin-updater`. Lint: `no-restricted-imports`. Clean, and the package isn't installed.
20. Svelte scripts: ❌ `import.meta.env.DEV`, which blinds knip. Lint, for `.svelte` files.
21. App mode: ❌ `getAppMode() === 'e2e'` for behavior. Lint. Clean outside tests.
22. Menus: ❌ Tauri's `Menu::default()`. Lint: `clippy.toml`. Clean.
23. Errors: ❌ `anyhow` in our crates. `deny.toml`, with the crates that bring it in named as wrappers. Clean.
24. Dock menu: ❌ `stat` or `exists()` on a favorite, which can hang for minutes. A path type without them.
25. E2E specs: ❌ `keyboard.press('Escape')` to close an overlay. Lint for the spec folder.
