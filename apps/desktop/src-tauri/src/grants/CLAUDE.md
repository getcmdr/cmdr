# Agent grants (the app's side)

Binds `cmdr-grants` (pure vocabulary and rules) to the running app: who is calling (`lookup.rs`, `view.rs`), what a grant
covers on this computer (`this_computer.rs`, over `cmdr_agent_tools::granted`), and where grants are kept (`store/`). The grant book and the dialog arrive in
#1994's later milestones (`docs/specs/agent-grants-plan.md`).

## Module map

- **`lookup.rs`, `view.rs`**: the caller's standing, and what a surface shows of an agent.
- **`agent_ops.rs`**: this app's `AgentOps`: which agent each live operation belongs to (bounded; the history has the rest).
- **`this_computer.rs`**: this computer's places (`HostPlaces`) and the ground a place is judged on, read for
  `AgentScope` (`crates/cmdr-agent-tools/src/granted/scope.rs`).
- **`store/`**: `select.rs` (pure: facts to backend), `keychain_group.rs` (macOS release: one data protection keychain
  item), `file.rs` (MAC'd `agent-grants.json`), `entitlements.rs` (macOS: does this code hold our group), `mod.rs`
  (`NoStore`, `start_at_launch`, `forget`).

## Must-knows

- ❌ **Nothing here imports `crate::tools`** (`module-pairs`): volume facts and the never-grantable rules are handed in.
- ❌ **The only lookup that carries a scope is `#[cfg(test)]`** until the grant book exists. No tool, setting, environment
  variable, or file makes a grant.
- **A missing host fact means no scope**, ❌ never a wider one. `DETAILS.md` § The host's places.
- ❌ **The backend is chosen by what the code IS, never by an error.** macOS: own entitlements hold our group, then the
  keychain; else `E2E_HONORED`, then the file; else no store. A fault never downgrades a release build to the file.
- ❌ **A macOS build that isn't entitled and isn't `E2E_HONORED` never writes `agent-grants.json` and never calls
  `crate::secrets` for the key** (that's the legacy login keychain there: its ACL prompt hangs an unattended core). The
  file store is only built after `select` picked it.
- ❌ **Never touch the legacy keychain, and no access-control flags that could prompt.** The keychain queries always
  carry `use_protected_keychain` and our access group.
- ❌ **A credit never delays or fails an operation**, and `AgentRef.name` is never the client's own claim.
- **Fail closed.** A store that can't be read or verified grants nothing: `load` returns a typed `StoreFault`, launch
  records one `AgentGrantsSetAside` security event (typed token, no path) and one notice, and the file store moves the
  untrusted file aside (`agent-grants.json.set-aside-<millis>`). A key store that can't answer (`Unreadable`) leaves the
  file alone: a transient fault loses nothing.
- **Saves are atomic** (`private_file::write_atomically`, or one keychain add-or-update) and refuse over caps (the
  `GrantSet` can't hold more). A failed save leaves the old set.
- **`NoStore` loads `Unavailable` and refuses every save**: the book treats it as empty (`why: noStore`).

Decisions, the file format, the test-binary limits: `DETAILS.md`.
