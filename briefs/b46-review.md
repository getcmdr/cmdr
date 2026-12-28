Joint review of batch 46, three finished pieces the lead stacked on `main`, never built together:

- **#2599, the dead-code sweep of the app crate** (the first 7 commits): NOT reviewed yet, so this is its review. Did anything alive go: an event a window listens to, a setting somebody's file holds, a command, a debug or E2E path, a macOS- or Windows-only caller? `bindings.ts` was edited by hand.
- **#1375, Finder tags on Windows drives** (6 commits): strictly reviewed. Owed on a Mac: compile and tests.
- **#2552, what happens to originals off a phone without dates** (16 commits): strictly reviewed, with three more on top that look at each original right before it leaves. Its scope is settled: don't widen it, follow-ups have their own cards.

Conflicts the lead solved, look at each: `settings/loader.rs` (two unused fields go), `licensing/mod.rs` (which names are exported, two only for tests), `navigation/DETAILS.md` (the new text about USB speed, with `cmdr_fs::volume::UsbSpeed`), `forward_volume_arms_test_support.rs` (the `fresh_metadata` arm moved there).

Then where they meet each other and batch 45. Checks: `clippy`, `clippy-windows`, the tests of every crate the batch touches, `rustdoc`, `module-cycles`, `module-pairs`, `jscpd-rust`, `demo-wasm`, `desktop-ipc-unused`, `type-drift`, `svelte-check`, `svelte-tests-related`, `go-tests`, `nextest-filters`, `--fast` after every edit. Name each lane, never `pnpm check rust`. `bindings-fresh` and a Mac's own tests come at the landing: name what they have to show. The whole test suites too: here only what the batch touches. Report at most 40 lines, verdict first.
