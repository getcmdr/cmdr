# cmdr-scope details

Read this before changing the grammar or adding a consumer. The product design (the editor, saved scopes, drive and
image indexing on scopes) is [#2150](https://github.com/getcmdr/cmdr/issues/2150); this crate is its matcher.

## Why its own crate

Search, drive indexing, and image indexing all ask the same question, and neither `cmdr-search` nor `cmdr-index` can own
the answer: they don't depend on each other, and `cmdr-index` doesn't build for the browser. `cmdr-fs` is the vocabulary
of what's on disk; a scope is a person's choice about it. So the crate is a leaf with three dependencies (`regex`,
`thiserror`, `unicode-normalization`), and the caller supplies every fact about the machine.

## The grammar

```
~/                         # the home folder
!~/Library                 # but not this one, or anything in it
~/Library/Mobile Documents # except this, back in
!node_modules              # a name, in any folder
!*.tmp
[naspi]/photos             # a folder on another volume
!@boring                   # a set Cmdr maintains
```

- **The last matching line decides.** A rule meets the entry's whole path, so a folder inside an excluded one can be
  included again (gitignore can't do that).
- **A pattern covers what it names and everything under it.** So `/photos`, `/photos/`, and `/photos/**` are one rule.
- **Where it starts**: `/…` and `~/…` are on the boot volume, `[Volume name]/…` on that volume. A bare name (`dist`) and
  a `**/…` path float: any depth, any volume.
- **Wildcards**: `*` and `?` stay inside a name, `**` as a whole path part is any number of folders. There are no
  `[abc]` classes: past the start of a line, a bracket is an ordinary character.
- **`#` starts a comment** at the start of a line or after a blank, so `notes#1` is a name.
- **`\` makes the next character ordinary**, for `\ ! # @ [ ] * ? ~` and any blank. Before anything else it's a problem,
  never dropped: `C:\Users` must not quietly read as `C:Users`. Inside `[…]` only `\` and `]` need one (`[Disk \]1]`).
- **Blanks around a line are trimmed**, a no-break space included (⌥Space types one on a Mac), so whoever writes a line
  for a folder whose name starts or ends in one escapes it.
- **`LineProblem`** lists what's refused. `parse` reports every bad line at once and returns no rules beside them, since
  a scope with a bad line never applies.

### Choices the spec left open

Settled here in the stricter or plainer direction, so each can be loosened without changing what a saved scope means.

- **A path that starts nowhere (`photos/2019`, `C:/Users`) is refused** (`RelativePath`). gitignore anchors it at the
  repository; a scope has no such root.
- **A name rule doesn't tell files from folders.** So `!*.tmp` also covers a folder named `x.tmp`, and the crate can't
  tell a folders-only consumer which lines are about files.
- **A `/` after a name or a glob (`dist/`) is refused** (`SlashAfterPattern`). gitignore reads it as "folders only".
  Accepted as a plain `dist`, it would change what saved scopes mean the day a line can say that, and quietly let files
  back in. It also catches `C:/`. After a whole path (`/photos/`, `~/`) it adds nothing, since a path names one entry.
- **A `/` rule on Windows** is on the boot drive, in that drive's own path space. There's no `C:/…` spelling;
  `[label]/…` names a drive.

## Volumes

A `Scope` is compiled for ONE volume and judges that volume's own paths (`/`-rooted at its root). A consumer of several
compiles one each. Rules on other volumes are left out of the tables, but they're still checked, so whether a scope
compiles never depends on the volume asked. They also still count for the start: `!~/Library` first means "everything
but", on every volume.

`ScopeContext::volumes` maps the label between the brackets to ids. **One label may have several ids**: a share reached
at two addresses is two volumes (#335), and listing both makes a rule cover both. Telling two volumes with one name
apart (`[Untitled (2)]`) is the caller's job, as is rewriting the text when a volume is renamed. A label is met in
either Unicode form on every platform, since the two look the same: a typed `é` is one character, and a Mac volume can
carry it as two. A label the caller doesn't know matches nothing and is listed in `unknown_volume_lines`: a drive that
was forgotten shouldn't make the rest of a scope unusable.

## Named sets

A `NamedSet` is a name and a list of patterns, handed over by the caller, so improving a set reaches every scope that
names it. All its members share the naming line's place in the order and its verdict. Members may be folders on any
volume. `@boring` is `cmdr_fs::system_dirs::SYSTEM_DIR_EXCLUDES`, turned into a set by search. A set can't hold another.

## How a verdict is reached

Each rule compiles into one kind of table, and every entry carries its rule's place in the scope. `evaluate` takes the
highest place that matches:

- **Exact names**: a hash map from folded name to the last rule with it, asked once per path part.
- **Folders**: a hash map from folded path to the last rule with it, asked for the entry and each folder above it. So a
  set of 100,000 folders costs the same lookups as one.
- **Name globs, path globs, and text prefixes**: walked from the last, stopping at the first that matches or that
  couldn't beat what's already found.

`tests::proptests::the_verdict_is_the_last_line_that_matches` holds the tables to a plain recursive reading of the
lines.

**`name_rule` and `path_text_rule` are the parts, for search.** Search judges an entry by the folders above it, not by
its own name (looking for `node_modules` should find the folder), and remembers each folder's answer across a scan. So
it walks the folders itself and asks one name at a time.

**Unicode forms.** APFS keeps whichever form a name was written in and treats both as one name. Exact names and folders
fold both sides (`NameFold::NfdLowercase`). A wildcard can't fold the candidate without allocating per question, so a
wildcard line compiles once per form instead, as search's patterns do (`crates/cmdr-search/DETAILS.md` § "The compiled
query"). `?` is one code point, so it doesn't meet a decomposed `é`. A name mixing both forms isn't met by a wildcard.

**`NameComparison` lowercases explicitly**, on top of the volume's fold: the reason is on `NameComparison::key`.

## Search's rules on the crate

`ExcludeRules::from_query` builds rules instead of text, because its raw input isn't this grammar: a `!` exclude with a
`/` is `Pattern::path_text`, one with a wildcard is `Pattern::name_glob`, and the rest are `Pattern::name`. The first
two differ from what a line means: `path_text` minds case even in a case-insensitive search, ignores where a name ends
(`/tmp/a` hides `/tmp/abc`), and takes wildcards literally; `name_glob` misses the other Unicode form on a Mac. The old
matching is kept as a test reference (`crates/cmdr-search/src/excludes/old_rules.rs`), so a difference shows as a
failure.

**Speed**: the move cost nothing the clock can see. Release build, Linux x86-64, 4 cores, five alternating runs of each
build (`bench_the_exclude_check`, 2026-12-23), best of 35 passes, before → after:

- 15 M checks, boring folders: 425 → 429 ms folding case, 207 → 207 ms case-sensitive.
- 15 M checks, boring folders plus two names and a glob: 899 → 896 ms. One name alone: 400 → 401 ms.
- A count-only one-letter search over 2 M rows (1,462,498 matches): 87 → 97 ms, and 96 → 99 ms with the names and the
  glob. That gap is noise: runs of one build differ by 20%.

Instructions counted instead of timed (callgrind, one thread, both versions linked into one release binary with thin
LTO, 2026-12-23): the whole scan over 100,000 rows costs the same (-0.03%), and a walked path's check +1.6% for its
eight folder names. That check took +9% while `last_match` was an iterator chain, which stayed a call on every name, so
keep it a loop that ends at once when there's no glob. Compiling the user's globs into both of `ExcludeRules`' scopes
takes about 0.04 ms per query.

## The public surface

Sixteen root promises, capped by `index-crate-isolation-ceilings.go`: `parse` with `InvalidLine` and `LineProblem`;
`Rule`, `Action`, `Target`, and `Pattern`; `Scope` with `ScopeContext`, `VolumeLabel`, `NamedSet`, `Verdict`, and
`CompileError`; `NameComparison` and `NameFold`; and `glob_to_regex`, which search's name pattern shares. A wider
surface is argued here first.
