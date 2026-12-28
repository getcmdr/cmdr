# The `cmdr <verb>` contract

What a script may rely on ([#1995](https://github.com/getcmdr/cmdr/issues/1995)), and how commands come out of the tool
table. The plan around it: `docs/specs/agent-access-plan.md`.

**Status**: written 2026-12-28 against `main` at `58b16dc1fc`; no verb is built. G6a, G9a, and G10 are milestones of
`docs/specs/agent-grants-plan.md`, not on `main` yet. Until G6a, an agent with no grant keeps today's rule: reads of
names and sizes run, and a person confirms each transfer, trash, rename, compress, extract, and rollback.

## The promise

**Stable** from the first release with verbs: the verbs, flags, and flag defaults; exit codes; which stream carries
what; every JSON field's name, type, and meaning; refusal tokens. A breaking change gets a new verb or flag, and the old
one keeps working. **May grow**, so write scripts that tolerate it: new verbs, optional flags, JSON fields, values in a
fixed set (a new `state` or `why`), refusal tokens, and exit codes. Read any code you don't know as "not done". **Never
parse**: plain output, stderr, `--help`, JSON key order, and the fields `message`, `detail`, `note`, `notes`, `next`,
`spoken`, and `…Human`. They change with the copy.

## From the table to a command

One new required column in `crates/cmdr-tools/src/table.rs`, like `reach`: an entry without it doesn't compile.

```rust
cli: Cli::Verbs(&[Verb { name: "copy", args: &["paths", "destination"], sets: &[], rows: None }]),
```

- **Verb**: `name`. One tool can have several, each fixing a param through `sets`: `queue` becomes `pause`, `resume`,
  `cancel`, `start-now`, `continue-without-gone`, `skip-locked`, `pause-all`, and `resume-all`.
- **Arguments**: `args` names the schema fields taken by position (`rename`: `renames/0/path`, `renames/0/newName`); an
  array takes the rest.
- **Flags**: every other field, camelCase to kebab-case (`onConflict` → `--on-conflict keepBoth`), values as in the
  schema. A nested field joins its path (`--left-volume-id`), an array repeats its flag. A bare flag means true;
  `=false` says false.
- **`--params '<json>'`**, or `--params -` for stdin, gives the whole params object instead (many renames, say).
- **On every verb**: `--json`, `--jsonl`, `--help`. On changes and `job`: `--wait`, `--timeout` (the last on
  `request-access` too). A tool field with one of these names fails the check.
- **Paths**: tools refuse relative ones (`pathRelative`), so `cmdr` puts the shell's folder in front of a path that
  doesn't start with `/`, `~`, a scheme (`mtp://`), or a Windows drive or `\\`. It leaves every `..` for Cmdr to answer.
  Beside `--volume-id`, a relative path is a wrong command line. Which fields are paths: `agent_path.rs` `fields`.
- **Help**: usage from `args`, the tool's `brief`, and each field's schema description. Descriptions name other tools
  (`list_volumes`), so the generator writes the verb instead, and the same swap runs over `message`.

The generator writes `crates/cmdr-cli/src/verbs.json`, which the binary embeds, so parsing and help work with Cmdr
closed. A test regenerates and compares it, so no tool ships without its command, and a list of shipped verbs and flags
may only grow.

The verbs, each with its tool (`cmdr`'s own have none: `mcp`, `status`, `help`, `completions`, and #1996's `setup`):

- **Reads**: `list` (`list_dir`), `search`, `sizes` (`folder_sizes`), `inspect` (`inspect_file`), `volumes`
  (`list_volumes`), `connect` (`connect_volume`).
- **Changes**: `copy`, `move`, `trash`, `rename`, `compress` (each `…_items`), `extract` (`extract_archive`),
  `create-folder`, `create-file`, `tag` (`tag_items`).
- **Jobs**: `jobs` (`operations_list`), `job` (`operation_status`), `job-items` (`operations_get`), `queue`'s eight.
- **Reserved until their tool is ready**: `request-access` (G6a), `rollback` (`operations_rollback`, G10), `about`
  (`about_item`), `compare` (`compare_folders`), `find-copies`. A `Reach::Unscoped` tool refuses every agent with a
  grant, so it says `Cli::Not` until it keeps to one (a cell checks).
- **`Cli::Not("why")`**: every other tool (panes, windows, settings, proposals, diagnostics).

### A path or a verb

- **The first word decides, and only by this list.** What's in the current folder never changes what a line means.
- **A script that opens a path writes `cmdr ./docs`, an absolute path, or `cmdr -- docs`.** None of these ever becomes a
  verb. A bare `cmdr docs` opens `docs` as today, until a verb takes that word, so it's for people.
- `cmdr <path>`, its flags, and its exit codes stay as they are. Verb flags come after the verb.

## What comes out

**stdout has the answer, stderr has everything said to a person** (notes, progress, questions). Without `--json`, a
refusal is a sentence on stderr and stdout stays empty. Only color and live progress depend on a terminal.

**`--json`** prints exactly one JSON object and a newline, whatever happens (except when a signal ends the command):

- **An answer** is the tool's result as MCP carries it, unwrapped. `cmdr` adds and renames nothing.
- **A refusal** is the MCP error's `data` plus its sentence: `{ "refusal": "<token>", "message": "…", …facts }`.
  `refusal` is `null` when there's no token. No answer has a top-level `refusal`, and no fact is called `message`.
- **A miss** (nothing at that path, a volume that isn't connected) is an answer with `miss`, as it is in the tools.
- A read cut to one page says `truncated` (go on with `--offset` where the verb has it), and `search` says what it
  didn't cover in `coverage`. Both exit 0 and add a line on stderr.
- A name `cmdr` can't show exactly has `unaddressable: true`: don't send that path back.

**`--jsonl`** is `--json` as it happens, one object per line, each with `event`: `started` (with `answer`), `progress`
(with `operationId`, `state`, and `progress`, the fields `job` answers), and last, always, `end` with `exit` and
`answer` (what `--json` would print). Skip events you don't know.

**Plain** is made from the same JSON: `rows` in the table names the list and columns to show, everything else prints as
`field: value`, with `…Human` in place of raw numbers. Control characters in a name are escaped.

### Exit codes

- **0**: done, or, for a change that answers `started`, begun. Any answer no line below claims.
- **1**: something broke inside Cmdr: an error with no token (JSON-RPC -32603).
- **2**: the command line is wrong, and nothing happened. `cmdr`'s parser, -32602 with no token, `invalidParams`,
  `invalidValue`, `badDate`, `badSize`, `queryRefused`, `scopeSpansVolumes`, `sourcesSpanVolumes`, `pathEmpty`,
  `pathNotAPath`, `pathOffRoot`, `pathRelative`.
- **3**: Cmdr refused, and nothing changed. Every token not named here, new ones too; a `connect` that didn't.
- **4**: the grant doesn't allow it. `needsGrant`, `agentNotAllowed`, `outsideGrant`, `contentsNotGranted`, and
  `request-access` answering `notAllowed`, `notRaised`, or `off`.
- **5**: it takes a person's yes, and none came. `declined`, `expired`, `cancelled`, `changedWhileAsking`,
  `needsPerson`, `noWindow`, `dialogOpen`, and `request-access` answering `declined` or `pending`.
- **6**: it isn't there, or can't be read. `miss` (`sizes` and `inspect`: on every row), a job in `state: "unknown"`,
  `sourceUnavailable`, `parentNotFound`, `volumeNotFound`, `unknownOperation`, `notControllable`.
- **7**: Cmdr can't be reached, or is too old. The seven `Unreachable` tokens, new `socketBlocked` and `unknownTool`.
- **8**: **queued for a person, and nothing has changed.** `state: "queued"` with a `proposalId`.
- **9**: it ended, and not everything was done. A settled job that failed, was cancelled, or left something out (a taken
  name it skipped, too); a partial rollback or tag.
- **10**: it isn't over. A job queued, running, paused, or waiting on a question; a rollback still going.
- **11**: nobody knows if it happened, so look before retrying. The connection broke after the call was sent
  (`outcomeUnknown`, new), or `outcome: "unknown"`.

`cmdr job <id>` uses them too. Ctrl-C ends with 130 (before an answer, read it like 11). The shell keeps 126 and up;
ours stay below 64. **A token never moves to another code**: its code stands beside it in `refusal_tokens.rs`, and the
generator hands the list to `cmdr`. For an answer, the app picks the code next to the tool's `shape` and sends it in the
MCP result's `_meta`, so `cmdr` never guesses.

## Changes, waiting, and people

- **Started isn't done.** Copy, move, trash, compress, and extract answer `started` and an `operationId`, and exit 0.
  `cmdr copy a b && rm a` is safe only with `--wait`. Creates (outside an archive), tags, and one rename are over when
  they answer.
- **`--wait`** stays until the job ends or needs someone, prints progress, and answers what `cmdr job <id>` answers. The
  id goes to stderr first. Ctrl-C and `--timeout <seconds>` (code 10) end the wait, `cmdr cancel <id>` the job.
- **How it waits**: `operation_status` gets `untilProgress` (boolean): a wait may also end on a progress tick, at most
  once per progress interval, with `waited: "progress"`. `cmdr` then asks again, past the 55 seconds one call may wait.
  MCP clients that send a progress token get the same ticks.
- **Two things are called queued.** `state: "queued"` with an `operationId` is a job waiting for its turn (10). With a
  `proposalId` it waits for a person in "AI suggestions" (8), and `--wait` returns at once.
- **A question in Cmdr's window** (a create outside the grant; until G6a every change but creates and tags) blocks the
  command for up to five minutes. After two seconds stderr says so. Ctrl-C takes the question down.

### A new agent's first command

- It refuses at once (4, `needsGrant`), raises the request in Cmdr, and doesn't wait: that'd look hung to a script.
- stderr adds one fact: `cmdr request-access` waits for the answer. It has to run next: **a request ends 60 seconds
  after its agent's last connection closes** (grants plan § 9).
- The grant is the program's above the shell, so it lasts across commands, and a person's is their terminal's.

### `cmdr status`

Never starts Cmdr, exits with 0, 4, or 7, and always prints its object:
`{ "running": true, "version": "0.66.0", "license": { "kind": "personal", "organization": null }, "grant": "none", "contents": null, "request": "pending" }`
(`grant` is `granted`, `none`, or `notAllowed`; plain: `license: personal` or the organization). It connects
(`initialize` gives the version, and the license as a new fact there) and asks `operation_status` about an id nobody
has: `unknown` means there's a grant, and then `request_access` says at once whether it covers contents; a refusal is
the grant answer itself. No exception in `admit`; like any first command, it raises the request.

### A sandboxed shell

Some agents run commands that may not open a socket or start an app. Today that reads as `couldNotConnect` ("quit and
reopen Cmdr"), or `cmdrNotFound` when `open` is blocked, and both mislead. The OS refusing the socket (`EPERM`,
`EACCES`) becomes `socketBlocked`, whose sentence names the one to allow, `agent-socket/cmdr.sock` in Cmdr's data
folder. `cmdrNotFound` also says to open Cmdr by hand. The reference page adds that the grant then decides what's
reachable. ❌ No fallback over TCP or files.

## Five commands

Laid out by hand, since no verb exists. 1 to 3 hold what the tools on `main` answer (1: `list_dir`'s golden test; 2 and
3: test runs on 2026-12-28, 3 over a made-up copy, path and starter changed). 4 and 5 follow the grants plan.

```console
$ cmdr list ~/docs --sort-by size --limit 2                      # 1: exit 0
NAME   SIZE    MODIFIED
b.txt  1000 B  2023-11-14
a.txt  3 B     2023-11-14
cmdr: 2 of 3 shown. Go on with --offset 2.                       # stderr
$ cmdr copy a.txt b.txt ~/out --json                             # 2: exit 0, started
{"started":"copy","operationId":"01a2ba38-f07d-712f-b3cc-9418dc0b34bd","sources":2,"reversibility":{"verdict":"fullyRollbackable"}}
$ cmdr job 01a2ba38-f07d-712f-b3cc-9418dc0b34bd --wait --json    # 3: exit 9, b.txt was taken
{"operationId":"01a2ba38-f07d-712f-b3cc-9418dc0b34bd","state":"settled","kind":"copy","startedBy":"aiClient","outcome":{"ending":"completed","filesDone":1,"filesSkipped":1,"bytesDone":2048,"bytesDoneHuman":"2 KiB","leftOut":{"total":1,"items":[{"path":"/Users/test_user_1/out/b.txt","reason":{"kind":"conflict","destination":"file","destinationSize":null}}]},"next":"1 item not copied. Compare both places to see which, and tell the user."},"rollbackState":"rollbackable"}
$ cmdr list ~/docs --json                                        # 4: exit 4, a new agent (G6a)
{"refusal":"needsGrant","message":"You don't have access to files in Cmdr yet, so cmdr list can't run. Ask for access with cmdr request-access, and the person answers in Cmdr.","request":"pending"}
$ cmdr move ~/docs/a.txt /Volumes/test_drive --json              # 5: exit 8, outside the grant (G9a)
{"state":"queued","proposalId":12,"why":"outsideGrant"}
```

## Cards

Each at most M and useful alone. **None ships before 1 to 5 are done**, since the promise starts with the first release.

1. **`queue` answers `{ action, operationIds, changed }` (S)**, where today it's a sentence (`OK: Paused …`). Free.
2. **The `cli` column, `verbs.json`, and its test (M).** Needs question 2.
3. **Run a verb (M)**: the parser, paths, the forward, `--json`, exit codes with their two sources, and the script
   handing verbs to the binary for old links. At most 5 ms over `cmdr mcp`'s start. Blocked by 1 and 2.
4. **Plain output and help (S).** Blocked by 3.
5. **`--wait`, `--timeout`, `--jsonl`, and `untilProgress` (M)**, MCP progress included. The tool half is free; the rest
   needs 3 and question 1.
6. **The sandbox: `socketBlocked` and its sentence (S).** Free, and helps `cmdr mcp` today.
7. **`status`, `request-access`, and the license in `initialize` (S).** The license is free; the rest needs 3 and G6a.
8. **Queued changes: code 8 (S).** Blocked by 3 and #1994's G9a, and lands with it: a day later, queued reads as 0.
9. **`rollback` (S).** Blocked by 3 and #1994's G10.
10. **Completions for zsh, bash, fish, and PowerShell, from `verbs.json` (S).** Blocked by 2.
11. **The reference under `docs/`, generated where it can be (S).** Blocked by 4 and 5.
12. **`cmdr <path>` moves from the `sh` script into the binary (M)**, held by the script's tests. Free.

## Questions for David

1. **Should a change wait by default?** (a) Yes, with `--no-wait` for the id at once. (b) No, with `--wait`, as #1995
   says and as written here. **Recommendation: (a).** Everyone writes `cmdr move … && next`, and (b) runs `next` too
   early. It can't change after the first release.
2. **Which words?** (a) Short verbs, as listed above. (b) The tool names, `cmdr copy-items`, as
   `docs/specs/agent-access-tools-plan.md` § 9 says. **Recommendation: (a)**, as #1995 says `jobs` and `pause`.
