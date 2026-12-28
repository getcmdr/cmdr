Write the output contract for `cmdr <verb>` (#1995): a document, no code. New file `docs/specs/cli-output-contract.md` on `holiday/1995-cli-contract`, wired into the specs' index, at most 200 lines.
- Read the issue with its comments (the newest wins), `docs/specs/agent-access-plan.md`, the tool table, the typed results, and `apps/desktop/src-tauri/src/tools/refusal_tokens.rs`. Everything you state about today's code gets checked on `main`.
- Settle: how a tool becomes a command, its flags, and its help, from the table alone; the shape of `--json` for results, refusals, and streamed progress; the complete exit-code map, with an own code for "queued"; what goes to stdout and stderr; the plain output at a terminal; `--wait`; `cmdr status` without a grant; a new agent's first command; how `cmdr <path>` and a verb are told apart; a sandboxed shell.
- Judge it as somebody who writes a shell script against it and can't have it change under them: say what's stable and how it may grow.
- Show five commands with their real output, a refusal and a queued change among them.
- Then cut the building into cards of at most M, each standing alone, and name which are blocked and by what.
- Product questions for David: at most three, each with options and a recommendation. Settle the rest yourself.
