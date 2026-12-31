# Strict review: the rest of the shell commands (#1995)

- **Branch**: `holiday/1995-rest` at `72d180060e` (base `b51ff56413` of `holiday/batch-dec31d`; the builder's report is its last, empty commit). **Push your fixes to** `holiday/1995-rest-r1`.
- The brief it was built from: `briefs/1995-rest.md`.

**Known already, from a Mac**: all 165 `cmdr-cli` tests pass there. `/var/folders/<xx>/<id>/0` belongs to the user, mode 755, so does its parent, and files in it are two years old, through many restarts. macOS's own bash is 3.2.

Attack part 1, the short socket address, first:
1. Another user of the machine, before the app ever ran, while it runs, and while it's quit. Anything they can make, enter, replace, or make us trust.
2. The two sides disagreeing: a data folder that's a link, isn't there yet, is renamed, or is spelled in two ways; `/tmp` against `/private/tmp`; the app sandboxed or started by another tool; an app one version older or newer than `cmdr`. Where the usual path fits, is every byte of the behavior as before?
3. A hash that two data folders share, a stale socket of a crashed app, two apps on two data folders.
4. The docs: `docs/threat-model.md` and `docs/security.md` say what's true now.

Then: `--params` (does a verb's own checks and its question to a person still see everything that's in the JSON? nothing gets in that the plain options would refuse), the completions (a file name with spaces, quotes, `$(...)`, or a newline must never run or break anything, in each of the four shells), and the reference page (true, and its check really fails when it's stale).

Verbs stay off in release builds. Run `rustdoc`, `module-cycles`, and `clippy` for what's touched, if they work there.
