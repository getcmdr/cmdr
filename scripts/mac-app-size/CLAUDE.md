# Mac app size budget

Fails when the arm64 Mac app grows more than 2% over `scripts/check/checks/mac-app-size-allowlist.json`. Without it the
app went from 73 to 268 MB in nine months (`docs/notes/app-size-2027-01-02.md`).

## Module map

- **`measure.go`**: a bundle, its executable's Mach-O sections, its DMG. **`budget.go`**: the verdict, what grew by
  crate, and moving the numbers. **`main.go`**: the CLI.
- `../mac-app-size.sh` builds the app as a release does, signed ad hoc, and runs this on it.

## Where it runs

- **Nightly** (`slow-checks.yml`, `mac-app-size`): the whole app, and the crates behind any growth. A red night opens
  the `slow-checks` issue.
- **In a release** (`release-pipeline.yml`): `compile` holds the binary to it before anything is signed, `sign` the
  bundle and the DMG before the upload.
- Not on a PR: it takes a release build.

## Must-knows

- **It went red: make the app smaller first.** The output names the crates with the most new code. A new dependency, a
  generic stamped out in more places, and a cold crate moved to the hot list (`release-profile-macos.toml`) are the
  usual causes.
- **Lowering is free, and worth doing after any shrink**: `./scripts/mac-app-size.sh -write`, then commit the file. The
  nightly warns when a part is more than 2% under its number.
- ❌ **Raising needs David's OK**: then `-write -raise "<why>"`, which stores the reason on each part that grew.
- **Growth inside the 2% never moves the number.** Otherwise 2% a night adds up.
- **Stdlib only**: it runs in the `sign` job, which takes no third-party code.
- `cmdr-write-symbols` guards one more thing: a release binary holding specta's exporter fails there.

Attribution, and what each part counts: `DETAILS.md`.
