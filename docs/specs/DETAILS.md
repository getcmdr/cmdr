# specs/ details

Read this before adding, wiping, or reorganizing a spec.

- **What lives here**: design docs and plans for big planned work, each linked from the GitHub issue that tracks it and
  listed in § "The specs" below. They don't describe the current state of the codebase; they're working docs that aid a
  development while it's going, kept for reference like ADRs.
- **What doesn't**: open work, follow-ups, and decisions waiting on David. Those are GitHub issues on the "Cmdr backlog"
  project (labels such as `needs-decision`), where priorities get set, one self-contained issue per item. ❌ No
  follow-ups files.
- **Lifecycle**: a spec goes away once its work ships and its durable intent (the why behind decisions, guardrails,
  evidence) lives beside the code. What's still open then becomes an issue. Procedure: § "Wiping a shipped spec".
- **Discipline**: update § "The specs" whenever you add or remove one, so each stays discoverable.

## The specs

- `elevated-file-operations.md`: **A user couldn't move root-owned files out of a folder their macOS user can't change,
  and had to finish with `sudo`.** An out-of-process native alert, a 24-hour Cmdr admin right, and a tiny on-demand root
  helper. Issues: [#107](https://github.com/getcmdr/cmdr/issues/107),
  [#280](https://github.com/getcmdr/cmdr/issues/280).
- `error-report-triage-plan.md`: **Auto-sent error reports arrive one by one, and nothing says whether one is fixed,
  known, or new.** Signatures, the registry, and the daily limits are built; fix trailers, regressions, and the triage
  agent's part are open. Issue: [#108](https://github.com/getcmdr/cmdr/issues/108).
- `search-arena-snapshot.md`: **Opening search waits ~1 s on every reopen past the idle window, and seconds on a
  session's first open.** Map a journaled columnar arena in place. Issue:
  [#114](https://github.com/getcmdr/cmdr/issues/114).
- `swap-scan-plan.md`: **A rescan of a completed local index takes ~15 minutes; a fresh parallel scan takes two.** Build
  a fresh index beside the live one and swap it in atomically. Issues:
  [#242](https://github.com/getcmdr/cmdr/issues/242), [#243](https://github.com/getcmdr/cmdr/issues/243).
- `db-first-listings-plan.md`: **Serve directory listings from the SQLite index instead of `readdir` + `stat`**, so
  first paint is a query. Blocked on a measurement first. Issues: [#244](https://github.com/getcmdr/cmdr/issues/244),
  [#245](https://github.com/getcmdr/cmdr/issues/245).
- `windows-port-plan.md`: **Cmdr on Windows, starting from platform code scattered across ad hoc `cfg` patterns.**
  Platform seams, typed OS errors, file identity, backend-reported capabilities, and an N-platform release, each a win
  on its own, then the Windows arms behind them, then native feel. Phases 0–5 are done (a one-line index each); the plan
  keeps the live "Windows build state" register, the open tasks, and the open decisions for David. Evidence and the
  build log in `docs/notes/windows-port/`. Issue: [#942](https://github.com/getcmdr/cmdr/issues/942).
- `agent-access-plan.md`: **An agent on someone's computer can't use Cmdr's reach, index, journal, or rollback unless a
  person sits at the window.** One Cmdr driven through the window or through a `cmdr` CLI and MCP binary, with standing
  grants a person makes at the window, and a mode that runs with no window. Decided in shape; the spike comes first.
  Issue: [#1213](https://github.com/getcmdr/cmdr/issues/1213) (the umbrella, with the milestone issues).
- `agent-access-tools-plan.md`: **With no window there are no panes, so an agent can't copy a file from A to B.** The
  implementation plan for path-addressed tools in a new Tauri-free crate (`cmdr-agent-tools`): the host seam, the place
  shape, the job model, and parallel milestones, read side first. Issue:
  [#1993](https://github.com/getcmdr/cmdr/issues/1993).
- `typed-core-plan.md`: **The window and the agents reach the same engines through two doors, each with its own edge
  code.** Finds the engines already are the typed core every door calls, so it types the agent door (a typed request,
  answer, and failures behind one JSON adapter, schemas derived, every refusal token in `data.refusal`), gives every
  verb one engine start holding its checks and routing (move loses its second entry and the frontend's pick), makes
  provenance the backend's, and cuts the rest of the window's migration behind #1998's trigger. Reshapes #1993's plan.
  Issue: [#2103](https://github.com/getcmdr/cmdr/issues/2103).
- `agent-grants-plan.md`: **With no window open there's nobody to click, so an outside agent can do nothing useful in
  Cmdr.** The build plan for grants: a socket caller with an OS-proven identity and a scope (its grant's places, or a
  baseline that lends nothing), `admit` judging writes to run unattended or queue, a store only Cmdr's signature reaches
  on macOS, the dialog, Settings > Agents, the menu bar's announcements, attribution per agent, TC4b's sealed stamp, and
  the signing work with what David does when. Issue: [#1994](https://github.com/getcmdr/cmdr/issues/1994).
- `cli-output-contract.md`: **A script that runs `cmdr <verb>` needs an output it can count on.** The contract: how a
  tool becomes a command, the JSON for answers, refusals, and progress, the exit codes, waiting, `cmdr status`, what's
  stable, and the cards that build it. Issue: [#1995](https://github.com/getcmdr/cmdr/issues/1995).
- `network-flow-control-plan.md`: **Uploads to a network server run at fixed limits, so a NAS with a slow disk gets
  flooded until it stops answering** (a 155 GB copy died that way). One latency-driven controller per destination lane
  in `cmdr-operations`, for SMB, SFTP, and WebDAV: a live-resizable file window plus SMB's byte cap, an adaptive
  checkpoint rule, a pure core tested against simulated servers, and a shadow mode first. Issue:
  [#2118](https://github.com/getcmdr/cmdr/issues/2118), part of [#2122](https://github.com/getcmdr/cmdr/issues/2122).
- `disk-image-plan.md`: **To see what's in a `.dmg`, a person has to mount it in Finder.** Reading `.dmg`, `.iso`, and
  `.pkg` files like folders: what real downloads contain, which pure-Rust crates cover which layer, and the pieces we'd
  write, with sizes and risks. The proof on a Mac is done, and `.dmg`, `.iso`, and the outer level of a `.pkg` are
  built. Issue: [#1563](https://github.com/getcmdr/cmdr/issues/1563).
- `dropbox-sync-status-linux.md`: **Cloud badges on Linux, which today are simply absent.** Holds the Dropbox socket
  protocol research and what a Linux arm needs. Issue: [#288](https://github.com/getcmdr/cmdr/issues/288).

## Wiping a shipped spec

The wipe is a one-way door for the working tree, so it runs in this order, one spec at a time:

1. **Re-derive the status from the code and `git log`, never from the spec's own status line.** Statuses lag in BOTH
   directions: specs have read "SPECCED, not started" with every phase on `main`, and "the tap adapter is not built"
   after it was. Cited commit hashes are usually dangling, because a branch gets rebased or squashed before it lands, so
   verify against `file:line` instead.
2. **Move the durable intent into the colocated `CLAUDE.md` / `DETAILS.md` nearest the code**: design decisions and
   their why, guardrails that stop a regression, measured evidence, accepted tradeoffs and lossiness, edge-case
   registers, and gotchas that cost someone time. A recorded "we considered X and said no, because" counts: it stops the
   next agent re-deriving it.
3. **Let the process die**: milestone checklists, sequencing, parallelization notes, "what I checked", per-phase
   correction lists whose substance already landed in the code, and status narration.
4. **File what's still open as a GitHub issue** rather than keeping the whole spec alive for it: one self-contained
   issue per item, with any decision spelled out for David, and re-derive any numbers it quotes. ❌ Don't keep a
   follow-ups file.
5. **Repoint anything citing the spec for CONTENT** to the issue that now carries it. A bare backticked `docs/specs/…`
   path naming where a decision came from is deliberately exempt from `docs-dead-links` and stays.

⚠️ A spec that says "keep this doc for its gotchas" is describing work to do, not an exemption: rehome the gotchas and
wipe it anyway.
