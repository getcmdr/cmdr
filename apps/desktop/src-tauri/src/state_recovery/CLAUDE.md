# State recovery, the app's half

When Cmdr can't read one of its own state files, it keeps a copy, starts that state fresh, and tells the person once.
`crates/cmdr-state-recovery` does that (its `CLAUDE.md` first); this module connects it to the app and checks the plugin
stores.

## Module map

- `mod.rs`: the crate's names under `crate::state_recovery`, `install` (who hears: one security-log event, the
  `state-recovery-queued` and `unsaved-lists-changed` nudges, `log_error!`), and `init` (the app the nudges go through).
- `plugin_stores.rs`: `recover_plugin_stores`, the pre-load check of `settings.json`, `shortcuts.json`,
  `app-status.json`, and `license.json`, plus the fresh `settings.json` with the consent settings off.
- IPC: `../commands/state_recovery.rs`. Frontend: `apps/desktop/src/lib/state-recovery/CLAUDE.md`.

## Must-knows

- **`install` runs as `run()` starts**, ahead of anything that reads a state file: a recovery before it would miss the
  security log. A test holds its place in `lib.rs`.
- **`recover_plugin_stores` runs in `setup()` after the instance lock and `security_log::init`, before anything loads a
  plugin store.** It sets aside a file that can't be READ (a root-owned file, an `EIO`) as well as one that doesn't
  parse: the plugin reads both as empty. If the rename fails, the patched plugin refuses every save of that store for
  the session (`Error::LoadFailed`), so the empty store never lands over the file.
- **After a `settings.json` recovery, usage stats and crash reports are OFF** (`CONSENT_OFF_AFTER_RECOVERY`), in the
  fresh file both Rust and the frontend read. Whichever way the recovery went (even a file that stays unloaded),
  `recover_settings` opens the frontend's store with consents-off defaults first and Rust's consent reads go through
  `settings_for_consent`, ❌ never a raw `settings.json` read. `operationLog.enabled` stays ON (David, 2026-10-16).

Which store falls back how, and the decisions: `DETAILS.md`.
