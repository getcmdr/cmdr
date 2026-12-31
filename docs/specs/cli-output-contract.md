# The `cmdr <verb>` contract

What a script may rely on ([#1995](https://github.com/getcmdr/cmdr/issues/1995)), and how commands come out of the tool
table. The plan around it: `docs/specs/agent-access-plan.md`.

**Status**: written 2026-12-28 against `main` at `58b16dc1fc`. The verbs run in dev builds (card 3). In a release build
every first word is a path until `CMDR_CLI_VERBS=1` is set (`crates/cmdr-cli/src/verb_switch.rs`), and what's left
before a release is in § Cards. David decided two things on 2026-12-28: the verbs are short (`cmdr copy`, not
`cmdr copy-items`), and a change waits until it's done unless `--no-wait` says not to. G6a, G9a, and G10 are milestones
of `docs/specs/agent-grants-plan.md`, not on `main` yet. Until G6a, an agent with no grant keeps today's rule: reads of
names and sizes run, and a person confirms each transfer, trash, rename, compress, extract, and rollback.

## The promise

**Stable** from the first release with verbs: the verbs, flags, and flag defaults; exit codes; which stream carries
what; every JSON field's name, type, and meaning; refusal tokens. A breaking change gets a new verb or flag, and the old
one keeps working. **May grow**, so write scripts that tolerate it: new verbs, optional flags, JSON fields, values in a
fixed set (a new `state` or `why`), refusal tokens, and exit codes. Read any code you don't know as "not done". **Never
parse**: plain output, stderr, `--help`, JSON key order, and the fields `message`, `detail`, `note`, `notes`, `next`,
`spoken`, and `…Human`. They change with the copy.

## From the table to a command

One required column in `crates/cmdr-tools/src/table.rs`, like `reach`: an entry without it doesn't compile.

```rust
cli: Cli::Verbs(&[Verb::new("copy", &["paths", "destination"])]),
cli: Cli::Reserved("rollback"),
cli: Cli::Not("moves a pane"),
```

- **Verb**: its name, and the schema fields it takes by position. One tool can have several, each fixing a param
  (`setting`): `queue` has eight.
- **Arguments**: a list takes every word the others leave. `renames/0/path` is a place in a list's first row.
  `creating("parent", "name")` takes one path for both fields: its last part is the name, so `cmdr mkdir ~/docs/new`
  works as people type it.
- **Flags**: every other field, camelCase to kebab-case (`onConflict` → `--on-conflict keepBoth`), values as in the
  schema. A nested field joins its path (`--find-query`), an array repeats its flag. A bare flag means true; `=false`
  says false. A field that means nothing to a verb is left out by name (`hiding`), so a new one always shows up.
- **`--params '<json>'`**, or `--params -` for stdin, gives the whole params object instead (many renames, say). Not
  built yet.
- **On every verb**: `--json`, `--jsonl`, `--help`. On changes that start a job: `--no-wait`. On `job`, a read that
  answers at once: `--wait`. Wherever something waits (those, `cancel`, `request-access`): `--timeout <seconds>`. A tool
  field with one of these names fails the check.
- **`--` ends the flags**, and every word after it is taken as it is. A flag's value that starts with a dash needs `=`.
- **An empty word is a wrong command line**, wherever it stands: it's a variable nobody set.
- **Paths**: tools refuse relative ones (`pathRelative`), so `cmdr` puts the shell's folder in front of a path that
  doesn't start with `/`, `~/`, a scheme (`mtp://`), or on Windows a drive or `\\`. It leaves every `..` for Cmdr to
  answer. `~name` is a name in this folder. **A path that can't be passed on exactly is a wrong command line**, never
  guessed: a name that isn't valid Unicode, a relative path beside `--volume-id` or `--destination-volume-id`, and `~`
  when this folder holds something named `~` (a `*` finds it, and `cmdr trash *` must not mean the home folder).
- **`trash`, `move`, and `rename` take no folder by its dots** (`.`, `..`, `a/..`), as `rm` and `mv` don't: in `sh` and
  macOS's `bash`, `.*` finds `..`, so `cmdr trash .*` would name the folder above.
- **A slash after a link or a file is a wrong command line** where a change acts on the item itself
  (`cmdr copy link/ b`). Cmdr drops that slash, so it'd act on the link, where `rm` refuses and `cp` copies what's
  behind it.
- **`cmdr list` without a path lists the shell's folder.** No other verb falls back to it: a change with its path
  forgotten is refused.
- **Which fields are paths** the file marks (`holds`), from `agent_path.rs` `fields`: `item` is one a change acts on,
  link and all, and `path` any other. In `search`'s `--scope`, each folder is made whole and each `!pattern` stays.
- **Help**: usage from `args`, the tool's `brief`, and each field's schema description. Descriptions name other tools
  (`list_volumes`), so the file says the verb instead (`cmdr volumes`), and the same swap runs over `message`. A name
  that's a plain word too (`copy`) is swapped only in backticks, so sentences quote it. A tool with no verb is "Cmdr"
  there, or a word of its own (`words` in the file).

`crates/cmdr-cli/src/verbs.json` is written from the column and the schemas, for the binary to embed, so parsing and
help work with Cmdr closed. `crates/cmdr-tools/src/cli/tests.rs` fails for a tool with neither a verb nor a reason, two
tools with one verb, a verb its schema doesn't fit, an action no verb asks for, and a file that's out of date. With the
first release that has verbs comes one more: the list of shipped verbs and flags may only grow.

### The verbs

The words people already type, where there is one, not the tools' names. **What only reads names the thing it shows**
(`volumes`, `jobs`, `size`), or is `list`, `search`, or `read`. **Every other verb changes something**, and `does` in
the file says which it is, from the tool's `access`, for help to group by.

- **Reads**: `list` (`list_dir`), `search`, `size` (`folder_sizes`), `read` (`inspect_file`), `ocr` (`image_facts`),
  `importance` (`folder_importance`), `volumes` (`list_volumes`), `jobs` (`operations_list`), `job`
  (`operation_status`), `job-items` (`operations_get`).
- **Changes to files**: `copy`, `move`, `trash`, `rename`, `compress`, `extract` (`extract_archive`), `mkdir`
  (`create_folder`), `create-file`, `tag` and `untag` (`tag`).
- **Changes to jobs**, all `queue`: `pause`, `resume`, `cancel`, `start-now`, `skip-missing` (`continue_without_gone`),
  `skip-locked`, `pause-all`, `resume-all`.
- **Changes to connections**: `connect` (`connect_volume`), `eject`.
- **`cmdr`'s own**, with no tool: `mcp`, `status`, `help`, `completions`, and #1996's `setup`.
- **Reserved until their tool is ready** (`Cli::Reserved`, and `request-access` until G6a adds its tool): `rollback`
  (`operations_rollback`, G10), `about` (`about_item`), `compare` (`compare_folders`), `find-copies`, `photos`
  (`search_photos`). A `Reach::Unscoped` tool refuses every agent with a grant, so it gets no verb until it keeps to
  one, and the test asks for the verb once it does.
- **`Cli::Not("why")`**: every other tool (panes, windows, settings, proposals, diagnostics).

Why these words, where another was close:

- **`copy`, `move`, `list`, not `cp`, `mv`, `ls`**: those come with flags people know by heart (`cp -r`, `ls -la`), and
  none of them would work.
- **`mkdir`, but `create-file`**: `mkdir` does what people expect of it, a taken name refused included. `touch` doesn't:
  on a file that's there it succeeds, and ours refuses.
- **`read`, not `inspect` or `cat`**: it says it changes nothing, and the answer is more than the bytes.
- **`tag` sets the colors to exactly those given, `untag` clears every tag.** `toggle` has no verb: a script would get
  another answer each time it ran.

### Renaming the MCP tools

Done, all 15 at once (David approved it on 2026-12-31), and first released with the next version. A name means one thing
on both sides, so `copy` copies as `cmdr copy` does, and what a tool needs from a person shows in its name.

- **Opens a dialog or an editor, so it has `initiate_`**: `copy` → `initiate_copy`, `move` → `initiate_move`, `compress`
  → `initiate_compress`, `rename` → `initiate_rename`, `delete` → `initiate_delete`, `change_attributes` →
  `initiate_change_attributes`.
- **Acts at once, but on a pane, so it has `_in_pane`**: `tag` → `tag_in_pane`, `mkdir` → `create_folder_in_pane`,
  `mkfile` → `create_file_in_pane`.
- **Takes paths, so it has the short name**: `copy_items` → `copy`, `move_items` → `move`, `compress_items` →
  `compress`, `rename_items` → `rename`, `tag_items` → `tag`, `trash_items` → `trash`.
- **Everything else kept its name.** No other pair can be mixed up, and each rename costs the people below something.

**An old client's call is refused, never read as the other tool** (`crates/cmdr-tools/src/renamed.rs`, which has the
list, and its tests).

- **Five names changed hands**: `copy`, `move`, `compress`, `rename`, and `tag`. Every old call to them has `pane`,
  which the new tool doesn't take, and lacks `paths` (`renames` for `rename`), which it requires. So the schema gate
  refuses twice over (`invalidParams`), before anyone is asked and before anything is read, and `renamedTo` says the
  pane tool's new name. The other way round, a new call to an older Cmdr has no `pane` and is refused the same way.
  Tests hold both, and that no path tool ever takes a `pane`.
- **The other ten old names mean nothing any more.** They answer `toolRenamed` (exit code 7) with the new name in
  `renamedTo`, and nothing runs. ❌ No alias that runs the new tool: the caller has to ask again by the new name. Where
  this OS doesn't have the tool, an old name is `unknownTool`, as the new one is.
- A refusal that comes before the schema gate (`needsGrant`, `refusedInBackground`) is the same as for any call, with no
  `renamedTo`: nothing ran either way.

**What breaks for people who use Cmdr's MCP server:**

- **A client's own rules go by name, and nothing refuses here.** "Always allow `copy`" was a yes to opening a dialog.
  Now it's a yes to copying by path. A rule that blocks or asks about `copy_items` matches nothing any more. Cmdr's own
  gate still applies: a person's yes today, and the grant's folders once there are grants, where a change inside them
  runs unasked. The release notes have to say to check these rules.
- **Prompts, scripts, and agent instructions** with an old name get a refusal that says the new one. A conversation
  that's open during the update may keep its old tool list until the client asks again.
- **Ask Cmdr's saved chats** keep each call under its tool's name. One migration of `main.db` (v19) renamed the stored
  calls, so an old `copy` shows and replays as `initiate_copy`: `crates/cmdr-main-db/DETAILS.md`.

### A path or a verb

- **The first word decides, and only by this list.** What's in the current folder never changes what a line means.
- **A script that opens a path writes `cmdr ./docs`, an absolute path, or `cmdr -- docs`.** None of these ever becomes a
  verb. A bare `cmdr docs` opens `docs` as today, until a verb takes that word, so it's for people. `cmdr --help` says
  so too.
- **A mistyped verb is a path that isn't there**: the script refuses it (exit code 1, as for any missing path) and says
  it's no verb. If something here has that very name, Cmdr opens there, and nothing changes.
- ❗ **A Cmdr from before the verbs reads every word as a path.** Where the folder holds something named `copy`,
  `cmdr copy a b` opens all three there and ends with 0, so `&& rm a` runs. With any option of a verb's (`--json`) it's
  refused (2). So a script that may meet an older Cmdr always passes `--json`. The reference page has to say it.
- `cmdr <path>`, its flags, and its exit codes stay as they are. Verb flags come after the verb.

## What comes out

**stdout has the answer, stderr has everything said to a person** (notes, progress, questions). Without `--json`, a
refusal is a sentence on stderr and stdout stays empty. Only color and live progress depend on a terminal.

**`--json`** prints exactly one JSON object and a newline, whatever happens (except when a signal ends the command):

- **An answer** is the tool's result as MCP carries it, unwrapped. `cmdr` adds and renames nothing. A change it waited
  for prints the job's end, as `cmdr job <id>` answers it; with `--no-wait`, the tool's own `started`.
- **A refusal** is the MCP error's `data` plus its sentence: `{ "refusal": "<token>", "message": "…", …facts }`.
  `refusal` is `null` when there's no token. No answer has a top-level `refusal`, and no fact is called `message`.
- **A miss** (nothing at that path, a volume that isn't connected) is an answer with `miss`, as it is in the tools.
- A read cut to one page says `truncated` (go on with `--offset` where the verb has it), and `search` says what it
  didn't cover in `coverage`. Both exit 0 and add a line on stderr.
- A name `cmdr` can't show exactly has `unaddressable: true`: don't send that path back.

**`--jsonl`** is `--json` as it happens, one object per line, each with `event`: `started` (with `answer`), `progress`
(with `operationId`, `state`, and `progress`, the fields `job` answers), and last, always, `end` with `exit` and
`answer` (what `--json` would print), unless Ctrl-C came before there was an answer. Skip events you don't know.

**Plain** is made from the same JSON:

- **A change that's over is one sentence**, "Copied 3 files, 2.93 MB.", and so is `cmdr job`. What was left out,
  skipped, or couldn't be done follows as a short list with the reason of each, only if there is any. One that a
  rollback undid since says so.
- **A read is a table** where the verb has `rows`, which names the list and its columns, and `field: value` lines
  otherwise. A folder's name in `list` ends with `/`, a link's never does.
- **Sizes are Cmdr's window's**: its units, as the person set them (`appearance.fileSizeFormat`), and its two decimals.
  The `…Human` fields of `--json` are for a model and always in MiB, so the two differ on purpose.
- Control characters in a name are escaped, and so are line separators and direction marks. An empty table prints
  nothing on stdout and says so on stderr.

### Exit codes

- **0**: done, all of it. With `--no-wait`, begun. Any answer no line below claims.
- **1**: something broke inside Cmdr: an error with no token (JSON-RPC -32603).
- **2**: the command line is wrong, and nothing happened. `cmdr`'s parser, -32602 with no token, `invalidParams`,
  `invalidValue`, `badDate`, `badSize`, `queryRefused`, `scopeSpansVolumes`, `sourcesSpanVolumes`, `pathEmpty`,
  `pathNotAPath`, `pathOffRoot`, `pathRelative`.
- **3**: Cmdr refused, and nothing changed. Every token not named here, new ones too; a `connect` that didn't.
- **4**: the grant doesn't allow it. `needsGrant`, `agentNotAllowed`, `outsideGrant`, `contentsNotGranted`, and
  `request-access` answering `notAllowed`, `notRaised`, or `off`.
- **5**: it takes a person's yes, and none came. `declined`, `expired`, `cancelled`, `changedWhileAsking`,
  `needsPerson`, `noWindow`, `dialogOpen`, and `request-access` answering `declined` or `pending`.
- **6**: it isn't there, or can't be read. `miss` (`size` and `read`: on every row), a job in `state: "unknown"`,
  `sourceUnavailable`, `parentNotFound`, `volumeNotFound`, `unknownOperation`, `notControllable`, and a `cancel` that
  found none of its jobs.
- **7**: Cmdr can't be reached, or is too old. The ten `Unreachable` tokens (`cmdrTooOld`: it can't say how a verb
  ended, so it isn't asked; `cmdrNotResponding`: it took the connection and said nothing for 10 seconds), `unknownTool`,
  and `toolRenamed`.
- **8**: **queued for a person, and nothing has changed.** `state: "queued"` with a `proposalId`.
- **9**: it ended, and not everything was done. A job that failed, was cancelled, or left something out (a taken name it
  skipped, a pipe or a socket, or a link in an archive, too), or that a rollback has undone since, all or in part; a
  partial rollback or tag.
- **10**: it isn't over. `--timeout` ran out, the job waits on a question, or `cmdr job` without `--wait` found it
  queued, running, or paused. The job goes on: `cmdr job <id> --wait` picks it up.
- **11**: nobody knows if it happened, so look before retrying. The connection broke after the call was sent
  (`outcomeUnknown`), `outcome: "unknown"`, an eject that ran out of time (`timedOut`: it may still land), an answer
  that came with no code, a job nobody knows the left-out items of any more (`leftOut: null`), or one whose drive never
  confirmed the last writes (`notConfirmed`).

`cmdr job <id>` uses them too, however long ago the job ended: the journal keeps what it left out, with the links an
extract and the swaps a batch rename never took on (`archiveLinksLeftOut`, `swapsLeftOut`), across a restart of Cmdr.
**A copy, move, trash, or change to an archive from before the journal kept it is 11**, unless its counts say already
that something stayed (9), and so is one that ended as Cmdr crashed.

Ctrl-C ends with 130 (before an answer, read it like 11), whatever became of the job. On macOS and Linux the signal
itself ends the command, so a script around it stops too, as with `cp`. The shell keeps 126 and up; ours stay below 64.
**A token never moves to another code**: its code stands beside it in `refusal_tokens.rs`, and the generator hands the
list to `cmdr`. For an answer, the app picks the code (`crates/cmdr-tools/src/exit_code.rs`) and sends it in the MCP
result's `_meta`, so `cmdr` never guesses.

## Changes, waiting, and people

- **A command ends when its work does**, as `cp` and `mv` do. Copy, move, trash, compress, extract, and `rollback` start
  a job, print its id and progress on stderr, and stay until it ends. So `cmdr copy a b && rm a` is safe: only a copy
  that left nothing out exits 0. Creates (outside an archive), tags, and one rename are over when the tool answers.

- **`--no-wait`** answers `started` and an `operationId` at once, and exits 0: begun, ❌ not done. It's for an agent
  whose shell ends long commands, and for several jobs side by side. `cmdr job <id> --wait` waits for one later.
- **The wait ends early** when the job needs someone (10: a question, or somebody paused it) and after
  `--timeout <seconds>` (10), which counts from the job's start. Neither stops the job: `cmdr cancel <id>` does, and
  stderr says so.
- **Ctrl-C cancels the job** (David, 2026-12-30), as it stops `cp`: what had arrived stays, nothing is rolled back, and
  the command stays until the job has stopped, then ends with 130. A second Ctrl-C ends the command right away, and the
  job stops on its own. For `cmdr job <id> --wait`, which only watches a job, maybe a person's, it ends the wait alone.
  So it does for `cancel`.
- **A closed terminal or a `kill` leaves the job going.** Nobody asked for less than all of it, and a copy that's cut
  short loses more than one that finishes. `cmdr jobs` lists it.
- **On a job**: `cancel` stays until what it cancelled has stopped, so the files are free after it, and ends with 0;
  with 9 when Cmdr had no such job for one of the ids. `pause`, `resume`, `start-now`, and the other queue verbs answer
  at once.
- **How it waits**: `operation_status` gets `untilProgress` (boolean): a wait may also end once the job got on, at most
  once per progress interval, with `waited: "progress"`. `cmdr` then asks again, past the 55 seconds one call may wait.
  MCP clients that send a progress token get the same ticks.
- **Two things are called queued.** `state: "queued"` with an `operationId` is a job waiting for its turn, which the
  command waits out. With a `proposalId` it waits for a person in "AI suggestions" (8): that can take days, so the
  command returns at once.
- **A question in Cmdr's window** (a create outside the grant; until G6a every change but creates and tags) blocks the
  command for up to five minutes, with `--no-wait` too, since nothing has started yet. After two seconds stderr says so.
  Ctrl-C takes the question down, and so does whatever else ends the command: a second Ctrl-C, a closed terminal, a
  `kill`. Cmdr sees the connection end, so no yes that comes later starts anything.
- **The question says that the destination is new** when nothing is there yet: `cmdr copy one.txt nowhere` makes a
  folder `nowhere`.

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

Some agents run commands that may not open a socket or start an app. When the OS refuses the socket, the answer is
`socketBlocked`, whose sentence names the one to allow, `agent-socket/cmdr.sock` in Cmdr's data folder. When it refuses
`open`, the answer is `cmdrNotFound`, whose sentence says to open Cmdr by hand. Both are built, for `cmdr mcp`:
`crates/cmdr-cli/DETAILS.md` § Reaching Cmdr. The reference page adds that the grant then decides what's reachable. ❌
No fallback over TCP or files.

## Five commands

Laid out by hand, since no verb exists. 1 to 3 hold what the tools on `main` answer (1: `list_dir`'s golden test; 2 and
3: test runs on 2026-12-28, 2 over a made-up copy, path and starter changed), and 2 and 3 show one copy both ways. 4 and
5 follow the grants plan.

```console
$ cmdr list ~/docs --sort-by size --limit 2                      # 1: exit 0
NAME   SIZE     MODIFIED
b.txt  1.00 kB  2023-11-14
a.txt  3 bytes  2023-11-14
cmdr: 2 of 3 shown. Go on with --offset 2.                       # stderr
$ cmdr copy a.txt b.txt ~/out --json                             # 2: exit 9, waited, b.txt was taken
{"operationId":"01a2ba38-f07d-712f-b3cc-9418dc0b34bd","state":"settled","kind":"copy","startedBy":"aiClient","outcome":{"ending":"completed","filesDone":1,"filesSkipped":1,"bytesDone":2048,"bytesDoneHuman":"2 KiB","leftOut":{"total":1,"items":[{"path":"/Users/test_user_1/out/b.txt","reason":{"kind":"conflict","destination":"file","destinationSize":null}}]},"next":"1 item not copied. Compare both places to see which, and tell the user."},"rollbackState":"rollbackable"}
$ cmdr copy a.txt b.txt ~/out --no-wait --json                   # 3: exit 0, started
{"started":"copy","operationId":"01a2ba38-f07d-712f-b3cc-9418dc0b34bd","sources":2,"reversibility":{"verdict":"fullyRollbackable"}}
$ cmdr list ~/docs --json                                        # 4: exit 4, a new agent (G6a)
{"refusal":"needsGrant","message":"You don't have access to files in Cmdr yet, so cmdr list can't run. Ask for access with cmdr request-access, and the person answers in Cmdr.","request":"pending"}
$ cmdr move ~/docs/a.txt /Volumes/test_drive --json              # 5: exit 8, outside the grant (G9a)
{"state":"queued","proposalId":12,"why":"outsideGrant"}
```

Without `--json`, 2 reads (stdout, exit 9):

```console
$ cmdr copy a.txt b.txt ~/out
Copied 1 file, 2.05 kB.
Left out 1 item:
  /Users/test_user_1/out/b.txt: something there has its name
```

### When the data folder's path is too long

A socket's address holds 103 bytes on a Mac. The default folder leaves 23 of them for the account's name
(`/Users/<name>/Library/Application Support/com.veszelovszki.cmdr/agent-socket/cmdr.sock`), so **this can happen to
people**: with an account name of 24 characters or more, as a company's directory makes from a full name, or a home
folder that isn't right under `/Users`. A developer meets it with a long worktree name. `cmdr` answers `addressTooLong`
(7), by how much, and what to do: a shorter `CMDR_DATA_DIR`, for Cmdr and the command alike. That starts with fresh
settings, so it's no real answer for a person. One would be a second, short address for such a folder.

## Cards

Each at most M and useful alone. **None ships before 1 to 5 are done**, since the promise starts with the first release.

1. **`queue` answers `{ action, operationIds, changed }` (S).** Done: `crates/cmdr-agent-tools/DETAILS.md` § What
   `queue` answers.
2. **The `cli` column, `verbs.json`, and its test (M).** Done: § From the table to a command, and the tools have their
   new names: § Renaming the MCP tools.
3. **Run a verb (M)**: Done: `crates/cmdr-cli/DETAILS.md` § The verbs. Left out: `--params`. An agent's name is still
   the program right above `cmdr`, which for a verb is the shell: #1994's rule for that has to land before a release
   with verbs.
4. **Plain output and help (S).** Done, with a sentence for each change: `crates/cmdr-cli/DETAILS.md` § The verbs. A
   verb's table (`showing`) and its own words (`saying`, `explaining`) stand in the column.
5. **Waiting (M)**: Done: `crates/cmdr-cli/DETAILS.md` § The verbs, and `untilProgress` and MCP progress in
   `crates/cmdr-agent-tools/DETAILS.md`.
6. **The sandbox: `socketBlocked` and its sentence (S).** Done, and helps `cmdr mcp` today.
7. **`status`, `request-access`, and the license in `initialize` (S).** The license is free; the rest needs 3 and G6a.
8. **Queued changes: code 8 (S).** Blocked by 3 and #1994's G9a, and lands with it: a day later, queued reads as 0.
9. **`rollback` (S).** Blocked by 3 and #1994's G10.
10. **Completions for zsh, bash, fish, and PowerShell, from `verbs.json` (S).** Blocked by 2.
11. **The reference under `docs/`, generated where it can be (S).** Blocked by 4 and 5.
12. **`cmdr <path>` moves from the `sh` script into the binary (M)**, held by the script's tests. Free.
