# cmdr-scope

Scopes: one way to say "these folders and files, but not those", as text. `parse` reads it (one rule a line, `!`
excludes, the last match wins), `Scope::compile` readies it for one volume, and `Scope::evaluate` answers in or out,
with the line that decided. `folder_line` writes the line for a folder; `Scope::inside` says whether an excluded one can
be skipped whole. Pure Rust, no I/O. Search's `!` excludes run on it (`crates/cmdr-search/src/excludes.rs`).

## Module map

- **parse.rs** (text into `Rule`s, or every bad line with its typed `LineProblem`), **rule.rs** (`Rule`, `Pattern`),
  **glob.rs** (wildcards into regexes), **fold.rs** (`NameFold`, `NameComparison`), **scope.rs** (compile, evaluate, and
  `inside`), **write.rs** (a folder into its line).

## Must-knows

- **A scope never widens by accident.** A path no rule matches is out, unless the first rule is an exclude. A bad line
  refuses the whole text, and an unknown `@set` refuses to compile, ❌ never skipped: a dropped `!@private` lets private
  folders in.
- **A new character with a meaning goes into `write.rs` in the same change**, or a line Cmdr writes for "never index
  this folder" names another one. `a_written_line_means_exactly_its_folder` goes red for one in its alphabet: add it.
- **Only `Inside::Nothing` allows skipping a folder**, ❌ never `Unsure`: that's "look inside".
- **The start (in or out) is the whole scope's first rule**, ❌ never the first one that touches this volume.
- **Exact names and plain folders stay hash lookups; only a real glob is a regex.** `name_rule` runs ~15 M times for a
  one-letter search, so nothing on it may allocate for an ASCII name. Measure with `bench_the_exclude_check`
  (`crates/cmdr-search/src/excludes/bench.rs`).
- **Case and Unicode folding go through `NameComparison`** on both sides, keys and lookups. The caller picks it: search
  its Case-sensitive option, indexing the drive's own rule. ❌ No `cfg!` platform here.
- **`Pattern::path_text` and `Pattern::name_glob` are search's older rules, kept exact** (a bare text prefix; a glob in
  the one Unicode form it was typed in). ❌ Don't fix one here: that changes search results
  (`crates/cmdr-search/src/excludes/equivalence.rs` goes red). No line parses into either.
- **No copy here**: `LineProblem` and `CompileError` are typed for a caller to word.
- No `tauri`; the public surface is capped by `index-crate-isolation`.

The grammar, volumes, sets, how evaluation works, and the choices the spec left open: `DETAILS.md`. Read it before any
non-trivial work here: editing, planning, reorganizing, or advising.
