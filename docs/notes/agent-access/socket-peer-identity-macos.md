# Who's on the socket (macOS)

Spike for question 1 of #1990: on a Unix domain socket, how strongly can Cmdr tell which app is calling?

Verified on macOS 27.2.1 (build 26B131), Apple silicon (arm64), unsandboxed uid 501, with throwaway Rust probes built
with rustc 1.100.1, 2026-12-19. Probe source and raw logs: the "spike-throwaway" commit on branch
worktree-agent-a0e917505ae553b1d (folder tools/spike-1990-macos).

## The answer

- **The peer itself: strong.** `LOCAL_PEERTOKEN` gives the peer's audit token, and `SecCodeCopyGuestWithAttributes` plus
  `SecCodeCheckValidity` against a requirement tells a Cmdr-signed binary from a self-signed one claiming the same
  identifier, an ad-hoc build, `node`, or `python3`, every time. One trap: the token isn't a snapshot (see "The exec
  race"), so the server pins it at accept and re-checks it after every read.
- **But in our design the peer is always `cmdr`**, our own stdio forwarder. Checking it proves "a genuine `cmdr` is
  connected", which anything running as the user can arrange. It says nothing about the agent.
- **The agent is `cmdr`'s parent, and that identity works as a label that locks nothing.** Cmdr can read the parent's
  pid, path, and code signature, and confirm the parent link with unique ids that never repeat. But any same-user
  process can make the parent look like whatever it likes (exec swap, editing an agent's MCP config, or launching a real
  agent with its own prompt), and the common parents (`node`, a terminal shell) are weakly hardened or shared.
- **The responsible process doesn't help.** For anything started from a terminal, it's the terminal app, the same for
  every agent in it. For an app started by LaunchServices, it's that app. Any process can reset it to itself.

So "this grant belongs to this app" holds against mix-ups and well-behaved agents, never against software already
running as the person. See "What a grant can honestly promise".

## What was tried

`server` binds a Unix socket and, for each connection, reads `LOCAL_PEERPID`, `LOCAL_PEEREPID`, and `LOCAL_PEERTOKEN`
(`SOL_LOCAL`, `0x6`), builds a `SecCode` from the audit token, prints identifier, Team ID, code-signing flags,
entitlements, designated requirement, and checks it against
`anchor apple generic and certificate leaf[subject.OU] = "83H6YAQMNP"` (the "Cmdr team" requirement). Then it walks four
ancestors (`proc_pidinfo` `PROC_PIDTBSDINFO` for the ppid, `PROC_PIDUNIQIDENTIFIERINFO` to confirm `p_puniqueid` of the
child equals `p_uniqueid` of the parent), and asks `responsibility_get_pid_responsible_for_pid` (private, exported from
libSystem; what TCC uses) for the responsible process.

The clients: one Rust client signed four ways (Developer ID "Rymdskottkarra AB" with hardened runtime, standing in for
`cmdr`; "Cmdr Dev" self-signed with the SAME identifier; ad-hoc linker-signed), plus `node` and `python3` connecting
directly, plus two app bundles started through `open`: `AgentApp.app` (signed "Cmdr Dev", standing in for a third-party
agent app) that starts the Cmdr-signed client, and a Cmdr-signed app bundle that connects itself.

## Results

What the server saw, per case (all from one run, q1-run.txt in the probe commit):

1. **Cmdr-signed client from a terminal**: `id=com.veszelovszki.cmdr.spike-client team=83H6YAQMNP flags=0x10000`
   (hardened runtime), satisfies the Cmdr team requirement. Parent `/bin/zsh` (Apple platform binary), grandparent the
   Claude Code CLI (`com.anthropic.claude-code`, Team `Q6L2SF6YDW`). Responsible: the terminal host app (here Rex
   Server, Team `AG92C3PT77`).
2. **Self-signed client claiming Cmdr's identifier**: same identifier, `team=-`, fails the Cmdr team requirement with
   `-67050`. An identifier is free to claim; only the anchor and Team ID mean anything.
3. **Ad-hoc client**: `id=client team=- flags=0x20002 (adhoc, linker-signed)`, fails.
4. **`/usr/bin/python3`**: the peer is `com.apple.python3`, Team `59GAB85EFG` (Apple's Command Line Tools). Every Python
   script on the Mac looks identical.
5. **`node`** (mise, v26): `id=node team=HX7739G8FX`, hardened runtime, but its entitlements are `get-task-allow`,
   `allow-dyld-environment-variables`, `disable-library-validation`, `allow-jit`, `allow-unsigned-executable-memory`,
   and `disable-executable-page-protection`. Any same-user process can attach a debugger or `DYLD_INSERT_LIBRARIES` into
   it, so "it's node" carries no weight even before counting scripts.
6. **mise's Python**: ad-hoc, `id=-`. No identity at all.
7. **`AgentApp.app` via LaunchServices starts the Cmdr-signed client**: peer passes the Cmdr team requirement; parent
   and responsible are both `com.example.spike-agent`, and the parent's parent is launchd. This is the shape of Claude
   Desktop or Codex starting `cmdr mcp`.
8. **Cmdr-signed app bundle via LaunchServices**: responsible is itself, parent is launchd.
9. **Cmdr-signed client connects, then `exec()`s `python3`, which talks**: the server sees `com.apple.python3`, fails.
10. **`node` starts the Cmdr-signed client**: peer passes; parent is `node`; responsible is the terminal app.

### The exec race

`LOCAL_PEERTOKEN` re-reads the CURRENT process each time; it isn't captured at `connect()`. Proof (q1-race.txt and
q1-race2.txt, server delayed 700 ms before looking):

- **Case 11**: an ad-hoc client sends its request, then `exec()`s the Cmdr-signed binary. Token at accept:
  `pidversion=59660754`, ad-hoc. Token read again after the delay: `pidversion=59660840`, and the `SecCode` from it is
  Cmdr-signed and PASSES the requirement. A server that looks late attributes an ad-hoc client's request to Cmdr.
- **The fix holds**: the token pinned at accept, looked up again after the exec, fails with `-67065` ("host has no guest
  with the requested attributes"). `exec()` bumps the pidversion, and a stale token resolves to nothing.

Rule for the implementation: read `LOCAL_PEERTOKEN` at accept and check that token; after reading each message, read it
again and close the connection if any byte changed; treat `-67065` as "gone", fail closed.

### The parent can be swapped

- **Case 12**: a Python process forks, the child `exec()`s the Cmdr-signed client, and the parent `exec()`s itself into
  `AgentApp`. The server's ancestor walk shows `AgentApp` (`com.example.spike-agent`) as the parent, with the unique-id
  link intact: `exec()` keeps pid and unique id. Combine that with a forked helper that keeps the pipe ends, and
  whatever drives `cmdr`'s stdin has nothing to do with the parent Cmdr sees.
- **Agent configs are same-user files.** Claude Desktop starts MCP servers from
  `~/Library/Application Support/Claude/claude_desktop_config.json`; CLI agents run hooks from their settings. Any
  same-user process can add an entry that runs its own program as a child of the real, Apple-anchored agent, then use
  the swap above to put `cmdr` directly under the agent. Reasoned from case 12 and the config locations; not run end to
  end against a real agent.
- **A real agent with someone else's prompt**: anything can run `claude -p "…"`. The signature is genuine and the intent
  isn't the person's.
- **Weak hardening**: besides `node` above, the Claude Code CLI has `disable-library-validation` (plus JIT), so a dylib
  it can be made to load runs inside it. Claude Desktop has hardened runtime without that entitlement, which is the
  strongest shape seen here.

### The responsible process can be reset

- **Case 14**: an ad-hoc program starts the Cmdr-signed client with `responsibility_spawnattrs_setdisclaim(attr, 1)`
  (what Terminal does for its shells). The server sees the client as its own responsible process. A process can't point
  responsibility at another app, but terminal-launched agents all share the terminal, so it never separates two agents.

## What a grant can honestly promise

Three identity levels, worked out per connection, shown in the grant dialog, and stored with the grant:

- **App** (the parent is a LaunchServices-launched app whose code passes an Apple-anchored requirement with a Team ID,
  hardened runtime, and none of `get-task-allow`, `allow-dyld-environment-variables`, `disable-library-validation`): the
  grant names the app by Team ID and identifier. Honest wording: "Cmdr gives this to Claude. Other software running as
  you could borrow it."
- **Command line** (the parent is a shell, an interpreter, or a weakly hardened CLI; the responsible process is a
  terminal): the grant names the terminal and the parent's path. Honest wording: "Anything you run in this terminal can
  use this."
- **Unknown** (ad-hoc or unsigned parent, or the check failed): no standing grant; per-operation confirmation as today.

What the grant can't promise on macOS is that only that agent uses it. Fitting the threat model (`docs/threat-model.md`
§ Actors: same-user processes are out of scope as attackers, "but we still avoid handing them anything for free"), the
honest promise is: "Cmdr knows which agent this is when nobody's pretending, records everything under that name, and
lends only what you granted." What same-user malware gains by borrowing a grant is the TCC-only reach Cmdr lends
(`docs/specs/agent-access-plan.md` § Grants, "What Cmdr lends is narrow"), so that's where a weaker identity level
should cost the most: suggestion for David, not decided here, is that Command line grants leave Desktop, Documents,
Downloads, external and network volumes unticked by default, and say why.

Grants bound to identity still earn their keep: two honest agents can't use each other's grants by accident, the journal
says which agent did what, and a person can revoke one agent without touching the others.

## Implementation notes for milestone 3 (the socket)

- **Pin the audit token at accept** and compare it after every read (above). Never check by pid.
- **The peer requirement for `cmdr`**:
  `identifier "<cmdr's id>" and anchor apple generic and certificate leaf[subject.OU] = "83H6YAQMNP"`, checked with
  `SecCodeCheckValidity` on the audit-token `SecCode`. A dev build (signed "Cmdr Dev") needs its own requirement,
  `certificate leaf = H"<sha1>"`, compiled in only for dev builds.
- **The parent check** goes by `pbi_ppid`, confirmed by the unique-id link, then `SecCodeCopyGuestWithAttributes` with
  the pid, then the unique id again. That race is closed; the exec swap isn't, and no API closes it.
- **Socket permissions stay the first gate**: the socket lives in an owner-only directory, so other users can't connect
  at all. Everything above is about same-user callers.
