# `cmdr-sftp`

Cmdr's SFTP backend: one SSH connection and one SFTP channel per volume. No `tauri` or user-facing words.

## Module map

- `transport.rs` + `transport/` (the ONLY place naming `russh`: the dial, the sign-in ladder, the agent seam),
  `trust.rs` + `known_hosts.rs` (host-key decisions), `auth.rs` (the rung ladder), `extensions.rs`, `errors.rs`.
- `volume/`: the `Volume` impl by job: `paths`, `query`, `streams`, `writes`, `copy`, `scan`, `mutation`, `attributes`,
  `state` + `reconnect`, `home`, `mapping`, `volume_impl`, `testing`.
- **The scan, `mkdir -p`, and every listing-cache patch are `cmdr_fs::volume`'s** (`ScanSource`, `MakesDirectories`,
  `PatchSource`). ❌ Never re-copy one here. `crates/cmdr-fs/DETAILS.md` § "Bodies a backend gets for free".

## Must-knows

- **❗ Keep `russh` in `transport`.** A bump stays one place's problem.
- **❌ Never call `Sftp::close()`** — it hangs forever over a `russh` channel; dropping the session IS the shutdown.
- **❗ `File::close()` is the opposite: awaited, and only by its LAST clone.** A surviving clone makes it a silent
  no-op, and the upload loses bytes.
- **❗ A hello that never arrives ends in `transport::stop_engine`, ❌ never a bare `drop(session)`**: the engine's
  tasks hold the channel and a sender the session lives on, so the socket would stay open for the life of the process.
  `transport::PendingEngine` owns the pair so every ending reaches it, an ABANDONED dial's too (its `Drop`). ❌ Poll its
  handle only in `race`: re-polling panics. `DETAILS.md` § 2.
- **❗ A connect is called off with a `CancellationToken`**: it answers `Cancelled` and registers, remembers, and stores
  nothing, in every phase.
- **Host-key trust keys on `(host, port, algorithm)` AND pins negotiation to it** — ❌ never one without the other. ❌
  Never record a fingerprint without re-asking the server (`volume::approve_host_key`).
- **❌ Never anchor an out-of-root path; refuse it**, and ❌ no `std::path` arithmetic on an app or server path (a `\`
  is a name). `DETAILS.md` § "Path handling".
- **❌ Never read through `File`'s own offset or `read_all`**: it advances by the length it ASKED for, so one short
  answer holes the file. Name every offset.
- **❌ Never wire `rename(force = false)` to `Fs::rename`** — `posix-rename@openssh.com` REPLACES the destination.
- **❌ Never stat a path to decide whether to write it**: a TOCTOU window.
- **❗ Capabilities are read once, at dial** (`SshConnection::extensions()`). ❌ Never a `Sftp::support_*` call site.
- **❗ What this backend SAYS is as load-bearing as what it does.** The copy engine gates on `supports_export` before
  calling anything, and `NotFound` / `PermissionDenied` carry the PATH — ❌ never the server's wording.
- **❗ Two independent switches gate a reconnect, `auto_reconnect` first, then the rung.** Off means no unattended dial
  at all: `NotSupported` + `Disconnected`, ❌ never `NeedsCredentials`. An attended sign-in files its secret only as its
  Remember box says.
- **❗ Only a method the server says it takes is offered** (`none` first), ❌ and never an agent key without `use_agent`
  or a person's pick; an encrypted key file asks the agent for ITSELF only.
- **❌ A secret is offered once unattended, then a person** (`auth::reconnect_policy`), on both the password and the
  encrypted-key rungs.
- **❗ Operations ARE how a dead session is found** (no watcher here), so every wire-touching delegator in
  `volume_impl.rs` wraps itself in `noting`. ❌ Keep `build_config`'s keepalive: nothing else ends a wait on a silent
  server.
- **❗ Report through `ConnectionReporter`**, ❌ never `host.events()`.
- **❗ Names are BYTES**: hand the client the `ServerPath`, ❌ never its `spelled()` text (another file).
- **❗ Every `#[ignore]`d test here is a Docker cell** (the lane runs `--run-ignored only`). ❌ Never gate on
  `cfg(test)`; use `any(test, feature = "testing")`.

The rest: `DETAILS.md`. Read it first.
