# Releasing

How to release a new version of Cmdr. An agent runs the whole flow by following § The release procedure: it drafts the
CHANGELOG, monitors the build, verifies the public surface afterwards, and handles failure recovery. The human's role is
to review the CHANGELOG draft, confirm the version, and click any macOS permission prompts.

Related guides for the signing and distribution steps: `apple-signing-and-notarization.md` and `homebrew-cask.md`.

## Prerequisites

- The signing secrets in the `release` GitHub environment (next section).
- Where the update archives get signed, set by the `RELEASE_UPDATE_SIGNING` variable: in `ci` mode the updater key is
  among those secrets, in `local` mode it's in this laptop's sops store (§ Who signs the update archives).

## Signing secrets

The secrets that sign, notarize, and updater-sign a build live in the `release` environment on `getcmdr/cmdr`, and only
only the `sign` jobs declare `environment: release` (`compile`, which runs the third-party build code, doesn't: § How a
release build is split). The environment's deployment policy admits `v*` tags only and requires David's approval, with
admin bypass off, so every release pauses once, at `sign` (one approval covers its three jobs), until he approves it
under "Review deployments" on the build run's page. A hijacked agent or a stolen token can start a release build but
can't get it signed. No signing secret exists at repo level, so a workflow on a branch can't reach them. A waiting job
doesn't burn its `timeout-minutes` (the clock starts when it runs), and `release-finish.sh` prints it as "waiting for
David's approval" (`scripts/release-finish/ci.go`, `ciJob.state`). Where each value comes from: the vault note
`projects/Cmdr/workflow/Cmdr signing keys.md`.

- **The eight secrets**: `APPLE_API_KEY`, `APPLE_API_KEY_BASE64`, `APPLE_API_ISSUER`, `APPLE_SIGNING_IDENTITY`,
  `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_INSTALLER_CERTIFICATE`, and
  `APPLE_INSTALLER_CERTIFICATE_PASSWORD`. The `.p12` files and their passwords come from Bitwarden, which agents can't
  reach; set or replace one with `gh secret set <NAME> --env release -R getcmdr/cmdr` (it prompts for the value).
- ❌ **Never add a signing secret at repo level.** `release.yml` calls the pipeline with `secrets: inherit`, so a
  repo-level copy reaches every job, and any branch workflow could read it. (The repo-level copies were deleted on
  2026-10-08, after v0.51.0 signed and notarized from the environment alone.)
- **`release-m1`** is the M1 fallback's environment, with the same policy and no secrets except inside the break-glass
  window `release-finish.sh` opens (§ The M1 fallback for `sign`).
- **The updater key isn't on GitHub at all**: it signs on the laptop (§ Who signs the update archives). Its
  `TAURI_SIGNING_*` copies were deleted from the `release` environment on 2026-10-15, after v0.53.0, the first `local`
  release, shipped and an installed copy updated to it. Going back to `ci` mode puts them back (§ Switching modes).

## The provisioning profile

A release's app carries three entitlements that let it own the agent grant store's keychain group, and macOS launches it
only with a provisioning profile from our team that allows them. What they are, and why none is a hole:
`docs/security.md` § Entitlements.

- **The profile**: "Cmdr Developer ID", a Developer ID profile for App ID `83H6YAQMNP.com.veszelovszki.cmdr` that allows
  the team identifier and the `83H6YAQMNP.*` keychain groups on every Mac. It's committed at
  `apps/desktop/src-tauri/macos/embedded.provisionprofile`, public by nature since it ships inside every app; it holds
  Apple's certificates and our Developer ID Application certificate, no secret.
- **How it gets in**: the `sign` job's bundle overlay embeds it as `Contents/embedded.provisionprofile` and swaps in
  `Entitlements.release.plist`. A local `pnpm build` does the same on a Mac holding the Developer ID identity
  (`apps/desktop/scripts/DETAILS.md` § A local release build signs like a release when it can); every other macOS build
  signs with the empty `Entitlements.plist`.
- ❗ **It's load-bearing for every launch.** AMFI kills the app at launch (exit 137) if the profile has expired, doesn't
  list the certificate that signed the app, or doesn't allow its entitlements, installed copies included once it
  expires. So the `sign` job fails the release, never the users, when the app holds anything but the three keys, the
  profile doesn't list the signing certificate, or it expires within 180 days (`scripts/macos-entitlements/CLAUDE.md`),
  and then launches the updater archive it's about to upload, failing the release unless it starts and stops cleanly
  (`scripts/macos-launch-check/CLAUDE.md`). The first release carrying it is the first Cmdr that refuses to launch
  without it: read both steps' output in the run. What Apple does when the certificate or the profile expires:
  `docs/security.md` § When the certificate or the profile expires.
- **Today's facts**: valid until 2044-12-14; lists the Developer ID Application certificate with SHA-1
  `F8F226BA7F03E9CD043C424A7E63E496D26CF28F`, which expires 2031-03-03 (read from the committed file with
  `security cms -D -i`, 2026-12-20).
- **Renewal (David's portal clicks, an agent's commit)**: regenerate it in the same change that renews the application
  certificate (the `sign` job warns from 180 days before 2031-03-03), so the profile lists the new certificate and its
  18 years restart, and in any case years before 2044-12-14, since copies that never install a release with a newer
  profile stop launching on that day. Certificates, Identifiers & Profiles → Profiles → "Cmdr Developer ID" → Edit → the
  new certificate → Generate → Download. An agent reads the new file fully (`security cms -D -i`), replaces the repo
  file, runs `go test ./...` in `scripts/macos-entitlements/` (it decodes the committed profile), and lands it with the
  certificate's secrets, so the next release carries both. Until then releases stop at the check; installed apps keep
  launching until the old profile's expiry.
- **Dev builds** never carry it: they're signed "Cmdr Dev", which can never hold a restricted entitlement, so they keep
  a dev-only grant store, and a local release build without the Developer ID identity has none
  (`docs/specs/agent-grants-plan.md` § 7).

## Skipping the launch gate

The `sign` job's "Launch the app the release ships" step (`scripts/macos-launch-check/CLAUDE.md`) fails the release
unless the app it's about to upload launches. A skip is for a failure known to be the gate's, never the app's, such as a
runner image change that broke the frontend check.

- **First read the failure.** "killed by signal 9 … AMFI" is the gate doing its job: that build can't launch anywhere,
  so fix the build. "can't prove launch safety here" means the runner let a copy without its profile run (AMFI not
  enforcing, SIP off). Then the gate can't judge this runner either way, so rather than skipping, re-run, or route the
  `sign` jobs to the M1 (§ The M1 fallback for `sign`; SIP is on there, verified 2026-12-20, though it launches without
  the frontend check).
- **Before skipping, launch the build by hand**: download the draft's DMG for each arch you can, open it on a Mac (and
  the x64 one on the Catalina test Mac, § Pre-release smoke test on old macOS), and see the window list files.
- **Skip**: `gh variable set RELEASE_SKIP_LAUNCH_CHECK_TAG -R getcmdr/cmdr -b vX.Y.Z`, then "Re-run failed jobs". The
  step then warns and writes "Launch gate skipped" into the run summary, so the skip stays on record with the run.
- **After the release**: `gh variable delete RELEASE_SKIP_LAUNCH_CHECK_TAG -R getcmdr/cmdr`, and fix the gate before the
  next tag. The variable names one tag, so a forgotten one never skips another release.
- **Why a variable, not a workflow input**: a release starts from a tag push, which carries no inputs, and "Re-run
  failed jobs" replays the original event. A repository variable is read when the job runs, like
  `RELEASE_SIGN_ON_M1_TAG`.

## How a release build is split

Each arch builds in two jobs of `release-pipeline.yml`, so no third-party build code runs where the signing material is.
Two `compile` jobs (aarch64, x86_64) feed three `sign` jobs (aarch64, x64, universal). Compiling runs every npm install
script, Vite plugin, and crate `build.rs`, and the 2026-10-15 incident tabletop found all of that sharing one
`tauri-action` step with every signing secret.

- **`compile`** has no environment, a read-only token, and no credential left in `.git/config`. It installs the npm
  packages, then runs `pnpm tauri build --no-bundle`: `beforeBuildCommand` (the llama-server fetch and the Vite build),
  then cargo, stopping before the bundler, the only part of `tauri build` that signs. It hands on one file,
  `target/<triple>/release/Cmdr`, as the `compiled-<arch>` artifact.
- **`sign`** (`environment: release`) starts on a fresh runner once both `compile` jobs are green. It takes exactly that
  one regular file per arch and checks its `lipo -archs`. The universal job takes both and joins them with
  `lipo -create` into `target/universal-apple-darwin/release/Cmdr`, which is all
  `tauri build --target universal-apple-darwin` does after compiling both arches one after the other (that third compile
  was the release's critical path, 52 min in v0.55.0's run against 33 for aarch64). Then it installs the Tauri CLI with
  `pnpm install --ignore-scripts`, and fetches llama-server again (pinned by SHA-256). Only then does it set up the
  signing keychain and the notarization key, sign the llama-server binaries (`download-llama-server.go sign`, since the
  bundler signs the app but not the resources it copies in), package those as the local AI runtime (aarch64 job only, §
  The local AI runtime), and run `tauri bundle`, which bundles, signs, notarizes, staples, and updater-signs. It repacks
  the DMG with LZMA and signs it again (`scripts/macos-repack.sh`, `scripts/release-assets/DETAILS.md` § Smaller
  downloads). The universal job then builds the installer package from its own DMG (§ The installer package). It deletes
  the signing material, checks the app's entitlements and profile, launches the extracted updater archive (each slice,
  scratch dirs, `scripts/macos-launch-check/CLAUDE.md`), runs the macOS floor checks on the bundled binary, and uploads,
  checking each asset's SHA-256 on GitHub against the local file. The launch is the only time the app's own code runs in
  `sign`, so it comes after the signing material is gone.
- **Why the pkg lives in `sign`**: every macOS job waits for its own hosted runner. On v0.60.0 (2026-11-06) a separate
  `pkg` job twice found no runner in 15 minutes, which stalled the release by half an hour, and the separate tag-push
  `vet-update-archives` job queued 10 minutes. The universal `sign` job already holds a runner, the secrets, and the
  bundle, and the pkg adds about 2.5 minutes to it.
- **Why two jobs, not two steps**: code from one step can leave a process or a patched tool behind on its runner and
  read a later step's environment or keychain. A new job is a new machine.
- **What still runs next to the secrets**: the Tauri CLI (it's the signer), pnpm and node to start it, Go running our
  stdlib-only script, our `build-pkg.sh` (bash, `jq`, and Apple's tools), `cargo metadata`, Apple's tools, and the
  pinned actions. `tauri bundle` runs no `beforeBuildCommand` and no cargo build (verified on Tauri CLI 2.12.1 by
  reading the `bundle` command's source in the tauri repo, 2026-10-15).
- **What it doesn't protect**: the binary itself. A malicious dependency can still change what `compile` produces, and
  `sign` signs it. The split keeps the keys out of its reach, not the build.
- **The upload** names the assets `Cmdr_<version>_<arch>.dmg` and `Cmdr_<version>_<arch>.app.tar.gz[.sig]` (the bundler
  writes the DMG name; the archive is renamed from `Cmdr.app.tar.gz`). In `ci` mode the first job to get there creates
  the release (published, like every `ci` release) and the others find it; in `local` mode it uploads only into the
  `draft` job's draft. A draft in `ci` mode, or a published release in `local` mode, fails the job. Each file gets four
  tries with `--clobber`, since GitHub's asset API fails often enough to have cost v0.46.0 two runs.
- **Verified locally** (Tauri CLI 2.12.1, macOS 27.0, 2026-10-15): a `--no-bundle` compile, then `tauri bundle` on a
  copy of the binary in an empty target dir, gave the same `Cmdr.app` tree (file modes included), `Info.plist`, updater
  archive listing, and bundle folder as a one-step `tauri build`, with no `create-dmg` on `PATH` (the bundler ships its
  own `bundle_dmg.sh`). The DMGs came out `_aarch64`, `_x64`, and `_universal`. **Verified on GitHub** with the
  `v0.52.1-pipelinetest.1` test tag (run 38755716207, 2026-10-15): every job green, the three bundles Developer ID
  signed, notarized, and stapled, and an installed app updated itself to one
  (`docs/notes/2026-10-15-update-path-proof.md`).
- **The `lipo`'d universal app matches a one-step universal build** (Tauri CLI 2.12.3, `v0.55.1-pipelinetest.2`, run
  39741595209, 2026-10-22). Tauri's universal build is `lipo -create` of the two arch binaries into
  `target/universal-apple-darwin/release/Cmdr`
  ([`desktop.rs`'s `build`](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.3/crates/tauri-cli/src/interface/rust/desktop.rs)),
  and nothing else in the CLI or bundler special-cases the universal target. Against v0.55.0's universal app: identical
  file tree and modes, identical updater-archive listing, `Info.plist` differing only in the version, and every
  llama-server file byte-identical once its signature is stripped. Each slice of the universal binary is byte-identical
  to that arch's own app binary, signatures stripped. `codesign --verify --deep --strict` and `spctl` passed (Notarized
  Developer ID).

## The release gate

No update archive gets signed or published unless the macOS updater would install it. Since the updater requires Cmdr's
Developer ID code signature on the bundle (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Code signature), a release
whose bundle fails that check would strand every install on the version before it, and no later update could reach them
(only a manual download). The gate runs the app's own code, `cmdr-vet-update` (`crates/cmdr-update-trust/DETAILS.md`):
it unpacks each archive with the installer's extraction, checks the code signature, and requires the bundle's version to
be the release's.

- **On the laptop**, `release-finish.sh` runs it after the provenance check and before signing, dry runs included, and
  refuses to sign if any archive fails.
- **On GitHub**, the `vet-update-archives` job (macOS) runs it on the release's macOS update archives (the release asset
  manifest's, § The release asset manifest) in whichever run publishes (a `ci` mode tag push, or the `local` finishing
  dispatch), and `publish` needs it. A `local` tag push skips it: the laptop runs the same check on the same archives
  before signing, so the job would only cost a macOS runner. ❌ Don't fold it into `sign`: it compiles
  `cmdr-vet-update`, whose crates' build scripts would then run in the job holding the signing secrets (§ How a release
  build is split).
- **By hand**: `cargo run --release -p cmdr-update-trust --bin cmdr-vet-update -- --version X.Y.Z <archives>`.

`latest.json` has a gate of its own: no manifest goes out that a shipped Cmdr couldn't read or that disagrees with the
release. `publish` builds it only through `validateLatest` (every member typed, every URL an asset of this release,
every signature the release's own and by a trusted key, sizes that match, the tag's version, newer than the live one),
runs every reader that ever shipped over it (`cmdr-check-update-manifest`, built by the read-only `manifest-readers`
job), uploads it, then reads it back from the release and runs both again on those bytes, all before the mirror and the
Latest mark. By hand:
`./scripts/release-assets.sh validate-latest -version X.Y.Z -assets release.json -sigs DIR -base-url URL -file latest.json`
and `cargo run -p cmdr-update-manifest --bin cmdr-check-update-manifest -- latest.json`.
`scripts/release-assets/DETAILS.md` § The `latest.json` gate.

- **Dropping a platform** (Intel Macs, say) is a reviewed change to the release asset manifest (§ The release asset
  manifest): remove its rows, and `validateLatest` stops expecting its `platforms` key. The readers' gate then lets a
  manifest without it through and names who gets no update ("no darwin-x86_64 entry: installs on it get no update");
  what it still refuses is an old reader missing a key this build's reader finds.
- **Release notes**: empty notes (a hotfix tag with no `CHANGELOG.md` section) publish. Every reader takes an empty
  string, so `latest-json` warns about them and goes on; by then the release is signed, and refusing would only strand
  it. Draft the CHANGELOG section before tagging (§ Writing the CHANGELOG) so there's nothing to warn about.

## Testing the pipeline without releasing

Two levels, cheapest first:

- **The dry run** (`scripts/release-assets/pipeline_test.go`, part of `scripts-go-tests`): the real `run:` scripts of
  `guard`, `sbom`, `vet-update-archives`, `publish`, and `attest` against v0.61.0 as published, with `gh`, `cargo`, and
  friends faked, compared with golden files. It covers what the jobs upload (`latest.json` and `checksums.txt` byte for
  byte), what they hand to `cargo`, the mirror, and `release-finish.sh`, and each SBOM's attestation subjects. Run it
  after any change to those jobs; `scripts/release-assets/DETAILS.md` § The dry run says what it can't see.
- **A pipeline test tag**, below: the whole flow for real, signing and notarization included.

In `local` mode a tag push builds only into a private draft (`publish` skips, `latest.json` stays), so a pre-release tag
tests the whole flow for real: the release commit, its CI run beside the build, signing, notarization, the gate,
provenance. Done for `v0.52.1-pipelinetest.1` on 2026-10-15 (the record and the installed-app half:
`docs/notes/2026-10-15-update-path-proof.md`) and for the release flow itself with `v0.55.1-pipelinetest.4` on
2026-10-22 (the record: `git show 525581e564:docs/notes/2026-10-22-faster-release-flow.md`).

1. Confirm `RELEASE_UPDATE_SIGNING` is `local`. In `ci` mode the same push would PUBLISH, so `release.sh -test` refuses.
2. In a clean worktree whose branch carries what you're testing (the pipeline runs the workflow files at the tag's
   commit): `./scripts/release.sh -test X.Y.Z-pipelinetest.N`, with an `N` no tag on origin has yet
   (`git ls-remote --tags origin 'v*pipelinetest*'`). It runs the release prep on top of HEAD, with a one-line changelog
   section and no settings-defaults entry, then commits, tags, pushes, and starts CI and CodeQL as for a real release.
   The guard's `sort -V` ranks the pre-release above the live version.
3. While CI runs, `./scripts/release-finish.sh -dry-run -out <dir> X.Y.Z-pipelinetest.N` refuses (the run is still
   going), and `./scripts/release-ci-gate.sh X.Y.Z-pipelinetest.N` follows it.
4. When the build and CI are both green: the same dry run (dry runs take a pre-release version; never a real run on a
   test tag), then `codesign --verify --deep --strict` and `spctl -a -vv` on each extracted app.
5. Clean up: `./scripts/release.sh -abort X.Y.Z-pipelinetest.N` stops the test's runs and deletes its artifacts, draft,
   tag, and branch, on GitHub and locally. The run's attestations stay (on the repo and in Sigstore's public log) and
   describe assets nobody can fetch.

## Who signs the update archives

The updater key (minisign, key ID `A2601F36BB168C0A`) is the hardest release secret to rotate: its public half is
compiled into every installed copy, beside an offline backup key's (`B72B6B32B7D71B58`) that exists to replace it (§
Rotating to the backup updater key). With the Developer ID identity, whoever holds the private half can ship an update
to every Mac; alone, it can only re-sign genuine releases, since the updater also requires Cmdr's Apple code signature.
The repository variable `RELEASE_UPDATE_SIGNING` picks where it signs, read by the `guard` job of each tag push:

- **`ci`, or unset**: the tag push does everything, and the `sign` job signs each archive with `TAURI_SIGNING_*` from
  the `release` environment.
- **`local`**: the key never leaves this laptop. Decided 2026-10-06; the threat-model discussion is private issue
  `getcmdr/cmdr-reports#39`.

Read it with `gh variable get RELEASE_UPDATE_SIGNING -R getcmdr/cmdr` (an error means unset, so `ci`). Any other value
fails the guard. Both modes stay implemented in the same files (`release-pipeline.yml`, `release.yml`), so switching is
the variable alone.

### How a `local` release runs

1. **`release.sh`** commits the release on top of `origin/main`, tags that commit, pushes both, and starts the release's
   full CI run and CodeQL beside the build (§ The CI gate).
2. **The tag push's run** builds without publishing: `guard`, then `draft`, which creates the draft release up front
   (three parallel jobs each looking for a draft by tag could each create one; drafts can't be fetched by tag).
   `ci-gate` skips: nothing here is public, and CI is still running beside it. The two `compile` jobs and then the three
   `sign` jobs (which wait at `waiting` for David's approval of the `release` environment, § Signing secrets; one
   approval covers all three) build into it: the DMGs, the `.app.tar.gz` archives, and the pkg, no `.sig` files. `sbom`
   runs beside them, and `attest` attests the draft's assets. `publish` skips, so `latest.json` doesn't move and nothing
   is public.
   - The Tauri CLI won't bundle without an updater key once the config has a pubkey, and the archive must still come out
     of the bundler in the shape `ci` mode ships. So each `sign` job makes a throwaway key (a mismatch the bundler only
     warns about) and keeps its signatures on the runner (its upload step skips `.sig` files in `local` mode).
3. **On the laptop, `./scripts/release-finish.sh X.Y.Z`** (step 8 of § The release procedure starts it right after
   `release.sh`). It waits for that run (its macOS jobs: the Windows ones never hold it, § Windows releases) and the
   release's full CI run to go green, failing at the first red CI job, then requires the CodeQL gate. It downloads the
   three archives and runs `gh attestation verify` on each, pinned to `release-pipeline.yml` at the tag's commit
   (`--signer-digest`, `--source-digest`, `--source-ref`) on a GitHub-hosted runner. It refuses to sign anything that
   doesn't verify, or that the updater would refuse to install (§ The release gate). Then it signs with
   `tauri signer sign`, the key and password read from sops (`CMDR_TAURI_SIGNING_PRIVATE_KEY`,
   `CMDR_TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) into the signer's environment only, verifies each new signature against
   the pubkey in `tauri.conf.json` with its own minisign verifier (the check the app runs), uploads the `.sig` files,
   reads them back, and dispatches `release.yml` on the tag.
4. **The dispatched run** finishes it: `guard` (it also refuses a dispatch on a branch), `ci-gate` (the CI gate once
   more, server-side), `vet-update-archives` (§ The release gate), then `publish`, which needs both, verifies every
   archive's `.sig` against the app's trusted keys (main or backup), publishes the draft, and then runs exactly the `ci`
   mode steps (`latest.json` from the `.sig` assets, checksums, release notes, the EU mirror, marking the release
   Latest, the website deploy), then `attest`. `draft`, `compile`, `sign`, and `sbom` skip.
5. **Back into `main`**: `./scripts/release.sh X.Y.Z` again, once the release is published (§ Merging the release back
   into `main`).

`release-finish.sh` is resumable: re-run it after anything (a closed laptop, a red job). It holds no state of its own
and reads where the release stands on GitHub. A build or CI run still going gets waited for, a draft gets signed
(re-signing a draft is harmless, since nothing reads its signatures yet), a published release skips to the finishing
run, a red finishing run gets its failed jobs re-run once (a fresh dispatch would meet the guard, since `publish` may
have moved the manifest already), and a green one ends it. It doesn't read the variable: a release finishes in the mode
its tag push ran in.

**Dry run**: `./scripts/release-finish.sh -dry-run -out <dir> X.Y.Z` checks the CI gate once (it refuses while the run
is red or still going, never waits), stops after verifying the new signatures, and touches nothing on GitHub; it works
on a published release too. `-signer-workflow` (dry runs only) checks a release from before the reusable workflow, which
`release.yml` signed. (Verified on v0.50.0, 2026-10-06: provenance verified with
`-signer-workflow vdavid/cmdr/.github/workflows/release.yml`, the sops key signed all three archives and each signature
verified against the app's pubkey; the default pin refused the same archives; the verifier accepted v0.50.0's CI-made
signatures and rejected one swapped across arches.)

`release-finish.sh` asks `gh repo view` for the repo's current name instead of pinning it, and verifies an attestation
against the repo its signer workflow names. The repo moved from `vdavid/cmdr` to the `getcmdr` org (#476) after v0.60.0
with no code change here, and a dry run of v0.60.0 or an earlier release passes
`-signer-workflow vdavid/cmdr/.github/workflows/release-pipeline.yml` (or `release.yml`, above).

### What `local` mode protects, and what it doesn't

- **Protects against the key leaking from GitHub**: an exfiltrated secret, a workflow on a branch, or a compromised
  action step reading its environment. There's no copy of the key on GitHub to take.
- **Protects against an archive swapped on the release**: one that wasn't built by the pipeline at the signed tag has no
  matching provenance, so the laptop refuses it, and one swapped after signing fails the app's signature check.
- **Doesn't protect against a malicious build from inside the pipeline**: a compromised third-party action or dependency
  in the `compile` job produces an archive with valid provenance, and the laptop signs it. Provenance proves where an
  archive was built, not what went into it.
- **Moves the key's risk to the laptop**, which holds it in sops (the age key in its Keychain) either way.

### Attestations in `local` mode

`attest` runs twice. The tag push attests the draft's assets (DMGs, archives, SBOMs) before anything is signed, which is
what the laptop verifies; the draft's bytes are final, so "attest as published" still holds. The dispatch attests the
published release again, which adds `latest.json` and `checksums.txt` (and repeats the rest, which is harmless). It
skips the `.sig` files: the laptop made them, so provenance naming the workflow would be false, and a minisign signature
is its own proof of origin.

### Switching modes

- **To `local`**: `gh variable set RELEASE_UPDATE_SIGNING -R getcmdr/cmdr --body local`, before pushing the tag.
- **Back to `ci`** (the revert):
  1. `gh variable set RELEASE_UPDATE_SIGNING -R getcmdr/cmdr --body ci` (or `gh variable delete`).
  2. Put the key back in the `release` environment from sops, piped so the values never reach the shell history or the
     screen:
     `secret CMDR_TAURI_SIGNING_PRIVATE_KEY | gh secret set TAURI_SIGNING_PRIVATE_KEY --env release -R getcmdr/cmdr`,
     then the same for `CMDR_TAURI_SIGNING_PRIVATE_KEY_PASSWORD` into `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
  3. Release as usual. § The release procedure reads the variable and skips `release-finish.sh` in `ci` mode.

### Rotating to the backup updater key

Every build after 0.52.0 trusts two updater keys: the main key (`plugins.updater.pubkey` in `tauri.conf.json`, private
half in sops) and an offline backup (`apps/desktop/src-tauri/updater-backup.pub`, key ID `B72B6B32B7D71B58`, private
half only in David's Bitwarden as "Cmdr Tauri BACKUP updater key (offline)", never in sops, CI, or GitHub). An update
signed by either verifies, in the app and in `release-finish.sh`. How the app checks: the updater `DETAILS.md` § Two
updater keys.

**When**: the main key's private half leaked, or it's lost. One release signed with the backup key moves every install
that takes it onto a new pair. If you still hold the main key, signing the rotation release with it works too, and it
also reaches installs from 0.52.0 or earlier, which trust only the main key and refuse a backup-signed update.

**What the rotation release changes** (in one commit, before tagging):

1. **The backup becomes the main key**: copy `updater-backup.pub` into `plugins.updater.pubkey` in `tauri.conf.json`,
   and into `MAIN_PUBKEY_BASE64` in the updater's `signature.rs` (a test pins the two equal).
2. **A new backup**: David generates it offline, `pnpm exec tauri signer generate -w <file>`, stores the private key and
   its password in Bitwarden as the new backup item, deletes the file, and puts the new public key in
   `updater-backup.pub`.
3. **The leaked key is gone from the trust list**, since it's in neither place anymore.
4. Update the pinned key IDs: the Rust test `the_trusted_keys_are_the_main_key_then_the_backup`, the Go tests in
   `scripts/release-finish/minisign_test.go` (`cmdrPubkey`, the two key-ID tests), this guide, the updater `DETAILS.md`,
   `docs/threat-model.md`, and the vault note `projects/Cmdr/workflow/Cmdr signing keys.md`.

**How to sign it** (`RELEASE_UPDATE_SIGNING` must be `local`; in `ci` mode the sign job uses the GitHub copy of the main
key):

1. Release as usual up to the push (§ The release procedure).
2. Instead of the plain `release-finish.sh`, David copies the backup key and its password from Bitwarden into the shell,
   prompted so neither lands in the history:
   `read -rs CMDR_BACKUP_UPDATER_KEY; read -rs CMDR_BACKUP_UPDATER_KEY_PASSWORD; export CMDR_BACKUP_UPDATER_KEY CMDR_BACKUP_UPDATER_KEY_PASSWORD`
3. `caffeinate -i ./scripts/release-finish.sh -backup-key X.Y.Z`. It signs with the key from those two variables and
   never touches sops for it; the verification line names the key that signed (`key B72B6B32B7D71B58`).
4. Once it's published, `unset CMDR_BACKUP_UPDATER_KEY CMDR_BACKUP_UPDATER_KEY_PASSWORD`. The old backup is now the main
   key, so it takes the main key's place in sops (`secret edit`: `CMDR_TAURI_SIGNING_PRIVATE_KEY` and
   `CMDR_TAURI_SIGNING_PRIVATE_KEY_PASSWORD`), replacing the leaked one. From then on releases sign the usual way.
5. Update an installed copy and confirm it reaches the new version (§ Emergency release during an incident has the rest
   of the after-checks).

**Installs that never update keep trusting the leaked key**, and an older version's trust list can't be changed from
outside. On macOS the leaked key alone still can't ship a build to them, because the updater also requires Cmdr's
Developer ID code signature; with the Developer ID identity as well, it could. Linux builds have no code-signature
check.

## The release procedure

1. **Check the prerequisites**: find out who signs the update archives,
   `gh variable get RELEASE_UPDATE_SIGNING -R getcmdr/cmdr` (an error means unset, which is `ci`; § Who signs the update
   archives).
   - **`ci`**: run `gh secret list --env release` and verify that `TAURI_SIGNING_PRIVATE_KEY` and
     `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` both exist. If either is missing, warn the user and stop (§ Switching modes
     puts them back).
   - **`local`**: verify the key is readable from sops without printing it:
     `secret CMDR_TAURI_SIGNING_PRIVATE_KEY > /dev/null && secret CMDR_TAURI_SIGNING_PRIVATE_KEY_PASSWORD > /dev/null`.
     If it fails, warn the user and stop.
   - **CI is enabled**, since the CI gate and `land` wait on it. David sometimes disables it to save GHA minutes; if
     `gh workflow list --all` shows `CI` as `disabled_manually`, `gh workflow enable CI`, tell the user, and ask whether
     to disable it again after the release.
   - **The last nightly run is green**:
     `gh run list -R getcmdr/cmdr --workflow ci.yml --event schedule --limit 1 --json conclusion,url,createdAt`. The
     nightly is the only run besides the release itself that builds the browser demo from `main` and runs its full suite
     (`website-demo-e2e`), and the release's `demo` job runs that same suite, with `publish` waiting on it. A red
     nightly therefore means a red release build: fix and land it first. (v0.61.0's first tag was aborted over five demo
     tests the nightly had failed for two days, 2026-11-13.)
   - **No known exploitable vulnerability ships** (EU Cyber Resilience Act, Annex I Part I (2)(a)). List the open
     security gaps in the private tracker, the ones `docs/threat-model.md` calls "tracked privately":
     `gh issue list -R getcmdr/cmdr-reports --label security-gap --state open`. For each, read it and say whether this
     release's code is exploitable through it. David confirms. An exploitable one stops the release until it's fixed,
     unless David writes a risk decision on its issue. Then add one line to the vault's release log,
     `projects/Cmdr/business/CRA technical file/Release log.md`: the date, the version (filled in at step 6), the issue
     numbers reviewed, and "none exploitable" or links to the risk decisions. Step 13 adds the evidence under it. ❌ No
     exploit detail in this repo; the line stays in the vault.
2. **Sync `main`.** Everything the release ships must be landed already (`pnpm land`, `scripts/land/CLAUDE.md`). In the
   main clone: `git pull --ff-only origin main`. Nothing waits on `main` from here on: `release.sh` puts the release
   commit on top of whatever `origin/main` is when it runs, and its one CI run tests exactly that commit (§ The CI
   gate). A commit landing after this sync ships too, unlisted in the changelog unless you add it.
   - **Then start the Catalina smoke test right away**, as a background command, so it finishes while steps 3–6 run. CI
     has no Catalina runner, and Catalina breaks without any check failing (0.59.0 shipped a blank window there), so the
     Catalina test Mac (`ssh air`) is the only runtime gate for the macOS floor. Use the real-app recipe in
     `docs/notes/system-requirements-and-es2025.md` § Testing the frontend on the Catalina Mac, built from the synced
     `main`. Before copying the build to the Air, run
     `CMDR_MACOS_BINARY=<the smoke binary> pnpm check -m macos-framework-floor`, so a too-new framework shows up as a
     clear message instead of a dyld error over ssh. It passes when the log shows `FE:` lines, both panes list a folder,
     and there's no "Nothing showed the main window" line and no crash report. The Air's lid can stay closed and its
     screen locked, but then nothing proves that Cmdr paints: that takes an unlocked Air (same section). A failure gets
     fixed and landed like any bug, then `main` is synced again and the smoke test re-run, all before step 7. If the Air
     doesn't answer, tell David and ask whether to release without it; don't skip it silently.
3. **Draft the CHANGELOG** from the git commits since the last release, per § Writing the CHANGELOG, and present the
   draft for review.
   - **Draft the Security section from both sources**: the fix commits since the last release (our own flaws and
     dependency bumps, whose bodies name the advisory IDs), and any advisory the dependency scanners closed in that
     range. Each line takes one of the two forms in § Writing the CHANGELOG, with its ID or CVSS v4.0 score, severity,
     and affected versions worked out from git history and tags. Run `pnpm check changelog-security` on the draft.
   - **Ask David: "Does this release fix a vulnerability users should act on?"** Yes means an entry per fixed
     vulnerability in the security advisory list, beside its CHANGELOG Security line, per § Security advisories. Most
     releases add nothing. Leave the edit uncommitted: it rides the release commit, like the changelog.
4. **Self-hosted runner only** (`release-pipeline.yml`'s `build.runs-on` is GitHub-hosted `macos-26` today, so normally
   skip): right after presenting the draft, read the runner node's Finder Automation `auth_value` per § "`bundle_dmg.sh`
   hangs ~2 minutes then fails on every matrix job", so a denial surfaces before anything is tagged. `0` blocks the
   release until fixed; empty or `1` means the user stays at the keyboard to click Allow.
5. **Apply the roadmap and feature-status updates** (edit the files, don't just advise; the user reviews before
   committing).
   - **Roadmap** (`apps/website/src/lib/roadmap.ts`, the milestones; `roadmap.astro` is only the layout): add a dated
     milestone for each major development this release, and tick off or remove any "coming soon" item that just shipped.
     Match the existing curation: milestones only, not every release. Group under the month of the actual main
     development (from the commits), not the release date, adding a new `<h3>` when the month rolls over.
   - **Feature status** (`feature-status.json` at the repo root, the single source of truth behind the `/features` page
     and the in-app badges): review every feature against what shipped. Flip `planned` → `alpha` for a feature that just
     launched, and graduate `alpha` → `beta` → `stable` against the internal bar in `docs/feature-status.md` §
     Graduation criteria: read its evidence (the dashboard report's "Feature usage", recent CHANGELOG "Fixed" entries
     per feature, open `bug` issues by area) and propose each graduation to David with that evidence. Rewrite the note
     of every feature whose status changes, and refresh any note the release made stale. Keep notes to one honest line,
     website voice (no "I"/"we"). Schema and consumers: `docs/feature-status.md`. Changing the status of a feature that
     wears an in-app badge also means updating the pinned assertions in `apps/desktop/src/lib/feature-status.test.ts`
     and the badge tests that filenames. A new feature id also needs its card in
     `apps/website/src/lib/features-page.ts`, and a `planned` → `alpha` flip moves its card out of the `planned`
     chapter, or the page fails to build; `release.sh` lets that file (and `features.astro`) ride the release commit
     too. Present the diff for review.
   - **Start the website and open `/roadmap` and `/features` in David's Chrome**, every release, even when you changed
     neither file: he often edits the roadmap himself during prep and wants to see it rendered. Stop any running server
     first (`lsof -ti tcp:4829 -sTCP:LISTEN | xargs kill`; `astro dev stop` can't see it, since `--ignore-lock` skips
     the lock file), run `pnpm dev:website` as a background command, confirm `http://localhost:4829/roadmap` answers,
     then `open` both URLs. The script passes `--ignore-lock`, which keeps Astro in the foreground; without it, Astro
     7.3.8+ detaches the server whenever it detects an agent's env vars.
   - **Check the prep before asking for the go**: `pnpm check -m` (a plain full default run, about 5 minutes; `-m`
     because release prep happens in the main clone), and fix what it finds. The prep edits stay uncommitted until
     `release.sh` commits them, so no commit hook ever sees them, and a broken edit would otherwise surface only as a
     red release CI run. Two findings are expected: a new security advisory entry fails `desktop-security-advisories`
     (its `fixedIn` is newer than the app version until `release.sh` bumps it), and `website-e2e`'s changelog test fails
     on the `## [Unreleased]` heading (it wants every heading to be `[X.Y.Z] - date`, which `release.sh` writes).
6. **Advise the version** (patch: bug fixes, minor: new features, major: major launches), and give the user the
   `./scripts/release.sh x.x.x` command. Once the version is picked, **review the trust pages** per
   `docs/guides/trust-page-review.md` (start with `./scripts/trust-review.sh`) and stamp `verifiedAgainst` with it;
   `release.sh` refuses to run while the stamp names another version. The edits ride the release commit, and David
   reviews them with the rest of the prep.
7. **Offer to run the release script** once step 2's Catalina smoke test passed on the `main` you're releasing (or David
   said to go without it), and wait for confirmation before running it. Run it as a background command (a few minutes):
   it syncs `main`, runs the release-prep checks (§ Release prep checks that abort before tagging), commits
   `chore(release): vX.Y.Z` (call it R) on a `release/vX.Y.Z` branch on top of `origin/main`, signs the tag on R, pushes
   the branch, and starts R's full CI run and CodeQL on it. In `local` mode it pushes the tag right away, so the build
   (about 45 minutes) runs beside CI (well under the build; `pnpm land eta` prints its typical length); in `ci` mode,
   whose tag push publishes on its own, it waits for green CI first. Re-run it with the same version after any stop: it
   resumes. If it stops before tagging, fix what it says and re-run; if CI goes red later, § The CI gate says what to
   do.
8. **`local` mode: start `./scripts/release-finish.sh X.Y.Z` right after `release.sh`**, as a background command. It
   waits for the build and R's CI together, printing each job as it moves, and stops at the first red CI job (§ The CI
   gate: a flake gets its failed jobs re-run, a real failure aborts the release). Once both are green it requires the
   CodeQL gate, verifies each update archive's provenance, signs on this laptop, uploads the signatures, and dispatches
   the finishing run that publishes, then waits for that too. It's resumable: if it stops (a red job, a closed laptop),
   fix the cause and run it again; never sign or publish by hand. Its failure messages map to § `release-finish.sh`
   stopped. The laptop has to stay on until it ends, so tell the user that instead of the "laptop is free" note in
   step 10.
9. **Confirm the build started**: wait ~30 seconds, then run `gh run view <release-run-id> --json jobs` and check the
   `Compile (...)` jobs. On GitHub-hosted runners both should be `in_progress` together; the three
   `Sign and notarize (...)` jobs then sit at `waiting` until David approves the `release` environment ("Review
   deployments" on the run's page; once per release, § Signing secrets). Tell David the run's link so he can approve.
   `release-finish.sh` also pings his phone then (ntfy topic `alerts-cmdr`, high priority, the run's link attached), and
   again when the release is out or the run stops, so he can start a release and walk away. It reads the token
   `NTFY_CMDR_RELEASE_TOKEN` from sops; without it, or with `CMDR_RELEASE_NTFY=off`, it runs silent. The account and
   topic: the ntfy doc in the infra repo. Self-hosted: see § Keep the Mac awake during the build.
10. **Monitor the build.** Tell the user their laptop is free (the build runs on GitHub's hardware). Poll `gh run view`
    every few minutes in the background and report progress (which jobs are done, which are still running). A job at
    `waiting` is paused for David's approval, not stuck: remind him once, with the run's link, rather than treating it
    as a hang or re-running anything. Report when all jobs complete; if one fails, show the failure details and advise
    how to fix it. Suggest the user also track it at https://github.com/getcmdr/cmdr/actions.
11. **Merge the release back into `main`** once it's published: `./scripts/release.sh X.Y.Z` again, as a background
    command (§ Merging the release back into `main`). Its land puts the version bump and the changelog on `main`, and
    `main`'s push run that follows deploys the roadmap, feature-status, and landing-page changes (the release workflow
    only deploys the new `latest.json`). If it stops or goes red, fix it in the background and surface it when
    convenient; it doesn't block the shipped release.
12. **After the release run succeeds (in `local` mode: after `release-finish.sh` reports the finishing run green),
    verify the public surface** with `./scripts/release-evidence.sh verify X.Y.Z` (about a minute; what it checks:
    `scripts/release-evidence/main.go`). It stops at the first thing wrong and says what:
    - **A missing or tiny asset**: the three DMGs, the three `.app.tar.gz` and their `.sig`, `latest.json`,
      `checksums.txt`, the three `.cdx.json` SBOMs, `Cmdr_X.Y.Z.intoto.jsonl`, and `Cmdr_X.Y.Z_universal.pkg`. A release
      that shipped without the pkg on purpose (§ The installer package) takes `-no-pkg`.
    - **`getcmdr.com/latest.json` still on the old version** after its two-minute wait: the deploy webhook may have
      failed silently. Tell the user (the fix is re-triggering the website-deploy workflow via `workflow_dispatch`), but
      don't block release success on it, since the GitHub release and the EU mirror already carry the new files.
    - **An updater archive URL that doesn't name this release's file on `download.getcmdr.com` (or GitHub, for 0.59.0
      and older) or doesn't answer 200**: the workflow spells these `.app.tar.gz` names out by hand in two places (the
      `sign` job's upload and `publish`), so a naming drift between them surfaces here and nowhere else until installs
      stop updating.
    - **A red `attest` job** (in `local` mode it checks both the tag push's run and the finishing run) **or a failed
      `gh attestation verify`** on the Apple Silicon DMG (both commands in § Provenance and SBOM attestations, pinned to
      the tag's commit). Neither blocks release success: see § "The attest or sbom job failed".
    - **No green full CI run or CodeQL run** behind the release (step 13 says which runs it looks for). The release gate
      should have left both, so this means the tag skipped the gate.

    Once it passes, **stop the website dev server** started in step 5: the deployed site has replaced it.
    `lsof -ti tcp:4829 -sTCP:LISTEN | xargs kill` (its `--ignore-lock` hides it from `astro dev stop`).

13. **Record the release evidence** (EU Cyber Resilience Act, Annex VII 6 and 8). The technical file keeps each
    release's evidence for 10 years, and GitHub drops run logs and artifacts after 90 days, so every release saves its
    own. ❌ No archive host, share, or path in this repo: the release log note in the vault (the one step 1 wrote to)
    names the archive folder and the three environment variables below.
    - **Run** `./scripts/release-evidence.sh evidence X.Y.Z` with `CMDR_RELEASE_EVIDENCE_ARCHIVE` (the archive folder,
      `//host/share/path`; `-archive` overrides it), `SMB2_USER`, and `SMB2_PASS_COMMAND` set. Add `-old-macos-smoke`
      when § Pre-release smoke test on old macOS ran for this release, BEFORE the version
      (`evidence -old-macos-smoke X.Y.Z`): Go's flag parsing stops at the first non-flag, so a trailing flag reads as a
      second version and the script stops with "Give one release version". It runs step 12's checks again, then:
      - finds the runs: the full (`run_all`) `ci.yml` run on the tagged `chore(release)` commit, else on its parent (a
        hand-made security-only release, or one from before the release ran CI on its own commit; § The CI gate), the
        `codeql.yml` run on that same commit (the gate's dispatch, so the merge-back PR's later run can't displace it),
        and the `release.yml` runs for the tag (two in `local` mode: the tag push and the dispatch);
      - collects into a fresh `vX.Y.Z` folder (`-out DIR`, default a temp dir): the SBOMs, the `.intoto.jsonl`,
        `checksums.txt`, `latest.json`, each run's jobs JSON and gzipped log, one CodeQL SARIF per language, and
        `attestation-verify.txt`;
      - uploads it with the `smb2` CLI into `<archive>/vX.Y.Z` and lists it back, size for size. A re-run resumes a
        partial upload, and it uploads nothing if the folder holds anything else;
      - prints each test lane's result from the CI log and the release log's evidence sub-bullets.
    - **Paste the sub-bullets** under the release's line in the release log note, then add the judgment the script
      can't: what a `warn` test lane means (a confirmed defect, or load flakiness that passed alone), and what the
      `### Security` section covers. Trim each test lane to its count; the bullet only needs the gist.
    - `-no-upload` collects without uploading, for a dry look; the NAS copy bullet then says so.
14. **Minor or major release: offer to refresh the app-directory listings** (skip for patches), per § Refreshing the
    app-directory listings.

## Emergency release during an incident

A fix release during a declared security incident (`docs/security-incident-procedure.md`) runs § The release procedure
with these differences. The procedure pre-approves building and publishing it, so step 7 doesn't wait for a go-ahead.
`RELEASE_UPDATE_SIGNING` is `local` (set 2026-10-15), so `release-finish.sh` signs on this laptop.

**What needs David, or at least this laptop:**

- **The signed tag doesn't prompt while the SSH agent holds the key.** `release.sh` runs `git tag -s` with the Git SSH
  signing key (`gpg.format ssh`, `user.signingkey` names a passphrase-protected ed25519 key whose passphrase is in the
  login Keychain, loaded into the launchd `ssh-agent` through `UseKeychain` and `AddKeysToAgent`). Every agent commit is
  signed by the same key unattended, and so is the tag. After a reboot the agent starts empty until something loads the
  key: `ssh-add --apple-load-keychain` does it without a prompt once David has logged in. Without the key in the agent,
  the tag can't be signed unattended and `release.sh` aborts before pushing. (Verified on David's laptop with
  `git config`, `ssh-add -l`, and the `v0.52.0` tag's SSH signature, 2026-10-15; the reboot path is untested.)
- **Docker running**: `release.sh` aborts before tagging without it (§ Release prep checks that abort before tagging).
- **The laptop awake and online for about an hour after `release.sh`**, while `release-finish.sh` waits for the build
  and CI, signs, and waits for the finishing run. Run it as `caffeinate -i ./scripts/release-finish.sh X.Y.Z`, on power
  with the lid open. If it stops, re-run it: it's resumable.
- **David's approval of `sign`** in the build run ("Review deployments"), since the `release` environment requires it
  with no bypass (§ Signing secrets). Tell him the run's link as soon as the tag is pushed.
- MFA, Bitwarden, and the phone aren't needed: everything else runs on GitHub with credentials already in place.

**Before tagging:**

- Containment may have disabled the release workflow. Re-enable it: `gh workflow enable release.yml -R getcmdr/cmdr`.
- CI red for reasons outside the fix? Use the emergency bypass in § The CI gate, and clear `RELEASE_SKIP_CI_GATE_TAG`
  afterwards.
- If the updater key itself leaked, make the fix release the rotation release too: § Rotating to the backup updater key,
  which also says when to sign it with the backup key and when with the leaked one.
- If `main` carries unreleased features, cut the fix from the last release tag instead: § Security-only patch release.

**Timeline**, not yet measured on a real incident: two to three hours of agent work on the fix and changelog, then about
an hour from `release.sh` to `latest.json`: the 45-minute build with the release's CI run beside it, then signing and
the six-minute finishing run (v0.60.0, 2026-11-06: tag to green build 46 min, compiles 38 of them; a macOS runner
shortage added 30 more that day). A running copy checks every three hours by default, so it picks the fix up within
hours.

**After it ships:** run steps 12 and 13 of § The release procedure, then:

- Update an installed copy (**Cmdr > Check for updates**) and confirm it reaches the new version. For a key rotation,
  confirm the new build's `tauri.conf.json` pubkey is the new one.
- Confirm no release or tag exists that we didn't make (`gh release list -R getcmdr/cmdr`), and that `latest.json` names
  ours.
- Clear any bypass variable you set, and log the release with its UTC time in the `INCIDENT:` issue.

## Security-only patch release

When a security fix is ready and `main` already holds unreleased features, ship the fix on its own as a patch release
(X.Y.Z+1) cut from the last release tag. The EU Cyber Resilience Act asks for security updates separate from feature
updates where that's technically feasible (Annex I Part II (2)). If `main` holds nothing since the last tag but the fix
(`git log --oneline vX.Y.Z..main`), release from `main` as usual instead.

**What works from any tag, unchanged**: the whole tag-push pipeline (`guard`, `ci-gate`, `compile`, `sign`, the release
gate, `sbom`, `attest`, `publish`) and `release-finish.sh`. They read the tag, and `publish` marks the release Latest
(which is what the website serves) whichever branch the tag sits on. The CI gate takes the tagged commit's parent's full
run when the tagged commit is the `chore(release): vX.Y.Z` commit and has no full run of its own, on any branch (§ The
CI gate), which is what step 4 below gives it.

**What assumes `main` HEAD, and how this procedure gets around it:**

- ❌ **Don't run `release.sh`.** It runs on `main` only and puts its release commit on top of `origin/main`, which would
  ship every unreleased feature. Step 5 does its steps by hand.
- **The pipeline runs from the tag's own commit**, so the workflow files, `release-finish.sh`, and
  `.github/release-signers` are the old tag's. Before cutting, run
  `git diff vX.Y.Z main -- .github/workflows/release.yml .github/workflows/release-pipeline.yml scripts/release-finish.sh scripts/release-finish/ .github/release-signers`.
  A change there that a release depends on (a moved secret, a new signer key) has to come along to the patch branch.
- **The website and `CHANGELOG.md` on `main`** don't see the patch until step 7 merges it back.

Steps:

1. **Prerequisites and the known-gaps check**: § The release procedure, step 1.
2. **Branch from the tag** in a worktree: `~/.claude/scripts/new-worktree.sh security-vX.Y.Z+1 vX.Y.Z`.
3. **Land only the fix**, with its tests: no features, refactors, or unrelated dependency bumps. Write it on this branch
   first. If it already landed on `main`, `git cherry-pick -x` it. A dependency advisory fix bumps only that dependency.
4. **Get the gates green on the branch's HEAD**: push the branch (`git push origin HEAD`), then
   `gh workflow run ci.yml --ref <branch> -f run_all=true` and `gh workflow run codeql.yml --ref <branch>`. Watch the CI
   run (`gh run list --workflow ci.yml --event workflow_dispatch --commit $(git rev-parse HEAD) --limit 1`, then
   `gh run watch <id> --exit-status`), then run `./scripts/release-codeql-gate.sh --wait $(git rev-parse HEAD)`. The CI
   run doesn't deploy the website: `deploy-website` runs on `main` only.
   - **CI from an old tag can go red on what `main` has already fixed**, like a new dependency advisory or a lint from a
     newer tool. Bring over only what the gate needs, as its own commit. A red lane that has nothing to do with the fix
     can take the emergency bypass in § The CI gate.
   - **The CodeQL gate also requires no open high or critical alert on `main`.** That's on purpose: fix or triage the
     alert first.
5. **Changelog, then the release commit and tag.** Add a `## [Unreleased]` section with a one-line lead and only
   `### Security` entries, per § Writing the CHANGELOG, citing this branch's hashes. Add the fix's entry to the security
   advisory list too (§ Security advisories), and include it in the release commit. Review the trust pages from the last
   release's tag (`./scripts/trust-review.sh -since vX.Y.Z`, `docs/guides/trust-page-review.md`) and stamp
   `verifiedAgainst` with the new version. Run `pnpm check changelog-links --fresh changelog-security`, then do by hand
   every step of `scripts/release.sh` from the version bump (`npm pkg set version=...`) through `git tag -s`, in its
   order, with the new version: the settings-defaults stamp, `tauri.conf.json`, `Cargo.toml` plus
   `cargo update --workspace`, the CHANGELOG heading, the `LICENSE` change date, the visual baselines, both `oxfmt`
   passes, the strict `i18n-catalogs` check, the `chore(release): vX.Y.Z+1` commit, and the signed tag. Skip its pull,
   its pushes, and its CI dispatch (step 4 replaced them). The commit subject must match exactly, or the CI gate looks
   for a full CI run on the release commit itself and fails.
6. **Push the tag only** (`git push origin vX.Y.Z+1`), then follow § The release procedure from step 8 on: in `local`
   mode `release-finish.sh`, run from this worktree so it reads the tag's own `tauri.conf.json` pubkey, then the build
   monitoring, step 12's checks, and step 13's evidence. Step 11 doesn't apply: step 7 below merges the patch back.
7. **Merge the patch back into `main`** once it's published: from the patch worktree, `pnpm land -merge`, which has
   GitHub merge the tagged commit into `main` with a merge commit (§ Merging the release back into `main`). If GitHub
   can't merge it cleanly, merge by hand: in a fresh worktree off `main`, `git merge --no-ff vX.Y.Z+1`, then `pnpm land`
   (never `-squash`, which would flatten the merge; if `main` moved, `land` refuses to rebase a merge, so redo the merge
   on top of it). The merge is what puts the patch's `CHANGELOG.md` section on the website and in the next release's
   history, makes its hashes reachable for `changelog-links`, and moves `main`'s version up to the live one. Resolve
   conflicts in favor of the patch for the version files and the settings-defaults stamp, keep both sides in
   `CHANGELOG.md`, and keep `main`'s copy of a cherry-picked fix.
8. **Tear down the worktree**: `~/.claude/scripts/remove-worktree.sh security-vX.Y.Z+1`.

The next regular release drafts its CHANGELOG from `vX.Y.Z+1..main` and doesn't list the fix again.

## Writing the CHANGELOG

Mechanics, which the release script and the `changelog-links` check depend on:

- **Draft from a synced `main`** (`git pull --ff-only origin main`, step 2). Cite only landed commits: a hash on an
  unlanded branch changes if `land` rebases or squashes it, and `changelog-links` refuses any ref not on `main`.
- **List them with `git log --no-merges vX.Y.Z..main`.** `main` has GitHub's merge commits ("Merge pull request #N from
  …", `pnpm land` when `main` moved under a green PR); they carry no change of their own, and the commits they bring in
  are on that range with their own messages and hashes. Cite those, never a merge.
- **Read every commit's title AND body.** An entry may cite several commits.
- **Add a `## [Unreleased]` heading** right after the format preamble (before the first versioned section), and put the
  entries under it. The release script replaces it with the versioned heading, so the committed changelog has no
  `[Unreleased]` section between releases: you create it fresh each time.
- **Cite commits as bare hashes in a trailing group**: `- Some change (b626d7a4b, 2d41cc147)`. ❌ Never a markdown link:
  the website and the What's new popup linkify (or strip) the hashes themselves, and `changelog-links` rejects a
  `…/commit/<sha>` URL.
- **Get hashes from `git log --format='%h' --abbrev=9`**, ❌ never by extending a 7-char `--oneline` prefix by guessing.
  `changelog-links` enforces exactly 9 characters and rejects fabricated hashes, aborting the release either way. git
  widens `%h` when a prefix would be ambiguous, so a 10-character one means the whole file needs re-deriving one
  character wider: don't trim it by hand, raise it with David.

**Audience.** One file, two readers:

- **Primary: Cmdr users.** The lead and the Added / Changed / Fixed / Security sections become the GitHub release notes
  and the in-app "What's new" popup, rendered with hashes stripped and Non-app dropped. Every entry must work
  standalone, in plain English, with zero internals.
- **Secondary: David and agents tracing changes**, served by the hashes and the Non-app section. Non-app is the only
  place internals (tooling, refactors, infra, website) belong, and only the major ones.

**Scope: no inflated fixes.** A changelog is the diff between the last release and this one, not a diary of the work. A
bug earns a Fixed line only if a USER COULD HAVE HIT IT: the defect existed in the previous release's tree. A bug
introduced and fixed inside this release window doesn't qualify. `git cat-file -e v<prev>:<path>` helps when in doubt.

**Style: plain-sentence, dense, impact-focused.**

- **Write a short lead** under the `## [Unreleased]` heading, before `### Added`: what this release means for users,
  naming the highlights. It opens the release notes and the What's new popup, and it's the part most people read. Any
  CommonMark works (paragraphs, a numbered list of highlights, bullets nested under a highlight with a three-space
  indent); see recent releases for examples.
- **File each entry where a user would look for it.** A fix to previously shipped behavior is Fixed even when this
  release also adds a feature in that area; perf and behavior tweaks are Changed; pure internals go to Non-app. Only
  Added / Changed / Fixed / Security / Non-app; never invent sections like "Improved".
- **Each entry is one sentence**, and the headline IS the entry (no `**Bold title:** Body.`). Most land under 20 words,
  many under 10. Only a tentpole feature bundling many commits (think Linux alpha) runs several lines. Wrote a period
  and kept going? Merge with a colon or cut the rest.
- **Every Security entry is a fixed vulnerability, with its fields after a colon, before the hashes.** Hardening with no
  flaw behind it (a new check, a backup key) goes under Changed. The release the entry sits in is the remediation, so it
  needs no "update" clause. The contract is `SECURITY.md` § How fixed vulnerabilities are published; the
  `changelog-security` check enforces the form from 0.57.0 on, and `release.sh` runs it before tagging. Two forms:
  - **A flaw in a dependency**: the crate or package, the upstream advisory ID(s), the upstream severity in parens (or
    `(unrated)` when the advisory has none), and the affected Cmdr versions. No CVSS of our own, no GitHub advisory:
    "Stop a malicious `.git/config` from switching off path protections: `gix` GHSA-q54r-jf2p-rfr2 (high), Cmdr
    0.52.0–0.56.0 (70ae9eb83)". Collect the IDs from the bump commit's body, `cargo deny check advisories` /
    `osv-scanner` output, and `gh api /advisories/<GHSA>`. A bump that only touched a fuzz or benchmark lockfile, or an
    advisory whose affected range the shipped version wasn't in, isn't a Cmdr fix: no Security line.
  - **A flaw in Cmdr's own code**: score it with the [CVSS v4.0 calculator](https://www.first.org/cvss/calculator/4.0)
    (put the vector in the fix's commit body or issue), then the score, the rating in parens, and the affected versions:
    `Fix a path escape in zip extraction: CVSS v4.0 8.2 (high), Cmdr 0.31.0–0.53.0 (b626d7a4b)`. It may also need a
    GitHub advisory and CVE, per `SECURITY.md`.
  - **Affected versions**: the first release whose shipped tree had the flaw (`git log -S` on `Cargo.lock` or the code,
    then `git tag --contains <sha> --sort=v:refname`) through the release before this one, joined by an en dash. Two
    separate windows read `Cmdr 0.3.0–0.10.0 and 0.40.0–0.56.0`.
- **No trailing benefit clauses**: delete ", so you always know…" and every other ", so [reader benefit]" ending. A
  well-written entry implies the benefit.
- **No em-dashes**: use parens, commas, colons, or rephrase (en-dashes in ranges are fine). Vary the connector rather
  than defaulting to `;`.
- **Lead with a verb often**: `Add X`, `Fix X`, `Make Y`, `Drop Z`.
- **Cut aggressively**: strip internal type names, file paths, code fragments, and "why we picked X"; git history has
  those. Keep impactful, interesting value details.
- **Omit low-impact entries.** Tooling-only commits like "release script now stages oxfmt fixes" don't earn a line.
- **Calibrate on the two most recent release sections plus the bottom 160 lines** of the file; both are curated. Don't
  pattern-match on anything else, and never on your own draft: verbosity compounds release over release that way.

Before / after examples:

- Don't: "**Dynamic text size.** New `Settings > Appearance > Text size` slider (75–150 %, default 100 %) that compounds
  with the macOS Accessibility text-size setting. New `View > Zoom` submenu with `⌘+` / `⌘-` / `⌘0`…" Do: "Add dynamic
  text size slider in Settings (75–150%, ⌘+/⌘-/⌘0 shortcuts)".
- Don't: "Brief network blips no longer kick you out of the folder; only a real not-found triggers eviction". Do: "Fix
  temp network issues kicking users out of folders".
- Don't: "Friendly errors for the git browser: damaged repos, orphaned worktrees, shallow-boundary commits, locked
  indexes get plain-language explanations and a next step". Do: "Add friendly errors for git browser".
- Don't (multi-sentence narration): "Folders always merge on copy and move. A folder landing on a same-named folder now
  blends into it instead of asking you to overwrite, skip, or rename the whole folder. Your conflict choice…" Do:
  "Folders always merge on copy and move: your conflict choice (skip, overwrite, or rename) applies to the clashing
  files inside, and dest-only files survive".
- Don't (trailing benefit): "Add per-feature stability badges (ALPHA, BETA) in the app and a Feature status page on the
  website, so you always know how solid each feature is". Do: "Add stability badges (ALPHA, BETA) in the app and a
  feature status page on the website".
- Long is right for a true tentpole: "Add Linux support (alpha): volumes via /proc/mounts, file ops with reflink
  support, trash via FreeDesktop spec, inotify file watching, MTP ungated, SMB via mDNS + smbclient fallback, … (13
  SHAs)".

**Self-edit pass (mandatory)**, after drafting and before presenting:

- **Hold every entry to the UI-copy bar** of `docs/style-guide.md`: the What's new popup renders these exact sections.
- **Check every Fixed and Security entry against the scope rule above**: name the release the bug shipped in. If that's
  this release, fold the hash into the feature's Added entry and delete the line. This is the easiest pass to skip and
  the one that inflates a release most.
- Cut any entry over ~20 words unless it's a genuine tentpole, and merge or delete any second sentence.
- Delete any trailing ", so [benefit]" clause.
- Merge entries that share hashes or describe one change from two angles (a real past draft had a Fixed entry whose
  hashes were a strict subset of an Added entry's).
- Strip internal symbol names, file paths, and enum variants that survived the first pass.

## Security advisories

When a release fixes a vulnerability, the app says so: the restart toast leads with "This update fixes a security
issue." and links the advisory, and the What's new popup names it after the restart. Both read
`apps/desktop/src-tauri/resources/security-advisories.json`, which ships inside the signed bundle. The list, its
readers, and why it's never `latest.json`: `apps/desktop/src-tauri/src/security_advisories/DETAILS.md`.

- **What gets an entry**: every `### Security` line that carries a severity rating (all but the `(unrated)` ones), the
  same notes `SECURITY.md` § How fixed vulnerabilities are published describes.
- **The entry**: `id` (the GHSA id, or a date slug like `2026-10-16-smb-path` when there's no GitHub advisory),
  `fixedIn` (this release's version, no `v`), `severity` (`low` / `medium` / `high` / `critical`, the CVSS v4.0 rating
  in the CHANGELOG line), and `url` (the GitHub security advisory if there is one, else this release's changelog entry,
  `https://getcmdr.com/changelog#v<fixedIn>`, like `#v0.58.0`; `desktop-security-advisories` fails any other changelog
  form). For a dependency's flaw, `severity` is the upstream rating from the CHANGELOG line and `url` is the changelog
  entry (the app's link allowlist admits only Cmdr's own advisories); an `(unrated)` one gets no entry. Nothing else:
  the app shows generic, translated text. Write a GitHub advisory's link as
  `https://github.com/vdavid/cmdr/security/advisories/<id>` (it redirects): builds before v0.55.0 only admit that name
  (`apps/desktop/src-tauri/src/security_advisories/DETAILS.md` § The link allowlist).
- **Append, never prune.** The list is cumulative, which is how an install that skips releases still hears about every
  fix it jumped over.
- **Leave it uncommitted for `release.sh`**, which lets it through its dirty-tree guard and puts it in the release
  commit. `desktop-security-advisories` refuses a `fixedIn` newer than the app version, so committing it before the bump
  turns CI red (and step 5's `pnpm check -m` reports it, expectedly).
- **The GitHub advisory goes public after the release ships**, so a link to it 404s until then. Publish it in the same
  sitting, or, when its details are held back (`SECURITY.md`), link the changelog entry instead.

## Which runner builds the release

**GitHub-hosted (`macos-26`) builds every release**, set in `release-pipeline.yml` (`compile.runs-on` and
`sign-runner`'s hosted answer for `sign`, which must match). This repo is public, so hosted macOS minutes are free. The
M1's `cmdr-m1` CI slots never build a release.

- **Why the image and not `macos-latest`**: an image carries exactly one Xcode major, so that line picks the macOS SDK
  the bundle links against, and Apple gates behavior changes on it. A build step asserts the SDK major and fails before
  the compile, so a GitHub image bump can't quietly change the shipped app. What an SDK move would cost today, and what
  to check before making one: `apps/desktop/src-tauri/src/menu/DETAILS.md` § SF Symbol icons.

- **Why hosted, and why going back is unappealing**: `bundle_dmg.sh` drives Finder over AppleScript, which on a
  self-hosted Mac needs a TCC Automation grant for the runner's bundled `node`. That path changes on every runner
  auto-update, so the grant lapses silently, and once a prompt times out unattended the entry sticks at denied with no
  supported way to clear it short of a machine-wide `tccutil reset AppleEvents`. That failure took all three matrix jobs
  on the 0.37.0 release; the troubleshooting section below has the full anatomy. Hosted images have no such gate. A
  self-hosted Mac also has to stay awake for the whole build, or every in-flight job dies with
  `The self-hosted runner lost communication with the server`.
- **What hosted costs**: every job is ephemeral, so each pays a cold ~1000-crate Tauri compile instead of reusing a warm
  cargo cache. Partly offset by the two arch compiles running in parallel rather than queueing on one machine, so
  wall-clock is roughly one cold build.
- **What hosted needs that self-hosted didn't**: mise's action cache left on (there's no local tool dir to persist).
- **Hosted is also what makes the build split hold**: every job gets a fresh machine, so nothing `compile` ran can be
  waiting when `sign` unlocks the keys (§ How a release build is split). A self-hosted Mac runs both on one machine,
  where that's no longer true.

**If a self-hosted runner ever earns its keep again**, it's a from-scratch setup: register one with a token from
`gh api -X POST repos/getcmdr/cmdr/actions/runners/registration-token`, run `./config.sh` and `./svc.sh install`, then
set `runs-on: [self-hosted, macOS, ARM64]` on both jobs. Fix the Finder Automation grant before the first run, or the
DMG step hangs ~2 minutes and fails every job. Mind the runner version too: the pinned actions declare
`runs.using: node24` (`actions/checkout` and `actions/download-artifact` at their pinned commits, read 2026-10-15),
which needs `actions-runner` 2.327.0 or newer (added in that release, 2025-07-22); an older runner rejects the step
outright. The workflow still carries its self-hosted-specific guards (the stale-`/Volumes/Cmdr` detach, the keychain
search-list restore), so nothing else has to change, but the build split then protects much less (above).

**The one exception is `sign`'s break-glass fallback to the M1** (next section): never `compile`, and only after hosted
lost the sign jobs twice.

Re-enabling the persistent cargo target dir belongs with that switch, not before it: the old `CARGO_TARGET_DIR`
(`~/.cache/cmdr-release-target`, outside the workspace `actions/checkout` wipes) was safe ONLY because the jobs ran
sequentially on one machine. Under hosted runners they run concurrently, where a shared target dir would have cargo
locking and corrupting it. The directory is gone (reclaimed 21 GB); switching back recreates it, at the cost of one cold
compile.

## The CI gate

Nothing ships unless the release commit itself, R (the tagged `chore(release): vX.Y.Z` commit), has a green full CI run
and green CodeQL. One implementation decides it, `scripts/release-finish/ci.go`, and three places run it:

- **`release.sh`** starts the runs: right after it pushes the tag, it dispatches `ci.yml` with `run_all` and
  `codeql.yml` on `release/vX.Y.Z`, R's branch, so they run beside the build. In `ci` mode it waits for green before
  pushing the tag (`release-ci-gate.sh`), since that tag push publishes on its own.
- **`release-finish.sh`** waits for them beside the build and won't sign until they're green. Its dry run checks once
  and refuses while the run is red or still going.
- **`release-pipeline.yml`'s `ci-gate` job** checks again, without waiting, in whichever run publishes: before `publish`
  in the `local` finishing run, before `compile` in a `ci` mode tag push. So a tag pushed by hand can't skip it. A
  `local` tag push skips the job: it builds only a private draft.

`./scripts/release-ci-gate.sh X.Y.Z` follows the run on its own; `./scripts/release-finish.sh -ci-gate X.Y.Z` checks it
once.

- **Only a full run counts**: a `workflow_dispatch` run with `run_all`. ❗ A push or PR run doesn't: CI's change
  detection skips unchanged lanes, so a docs-only commit reads green while the commit before it broke Rust. The runs API
  carries no inputs, so `ci.yml` has a `Full run (run_all)` job that runs only with `run_all` on (`if: inputs.run_all`,
  no needs). The gate counts a run only when that job succeeded or hasn't finished, matching it by name
  (`fullRunMarker`): renaming the job means updating that.
- **Three jobs the nightly keeps, the release gate drops** (David's call, 2026-12-10), keyed on `changes`'
  `release-gate` output (a `run_all` dispatch, never the `schedule`). `CI OK` and both release tools accept the skips.
  - **The hosted Finder extension job** (`macos-lane.yml`): the release pipeline's compile jobs build the extension on
    the same `macos-26` image, and the job hung waiting for a runner until its timeout three times in about 30 runs,
    stopping `release-finish.sh`.
  - **The hosted macOS lane's module cycles step**: a drift detector against the Linux `module-cycles` job (which still
    runs), worth ~5 min on the critical path.
  - **The Windows lanes** (`desktop-rust-windows`, `desktop-e2e-windows`) while the version being released ships no
    Windows. `changes` asks `ShippedOSes` through `release-assets ships` for the version in `tauri.conf.json` and sets
    `windows-lanes=skip`, and `CI OK`'s `lane-markers verify` accepts exactly those skips (`-full-run-skips`). The
    release that turns Windows on runs them again without any edit here.
- **Which commit**: R's own full run whenever R has one, so a red or running run on R holds the release however green
  its parent is. R's parent's only when R is the `chore(release)` commit and has no full run at all: the hand-made
  security-only patch release (§ Security-only patch release, step 4).
- **CodeQL, on the same commit**: a green `codeql.yml` run on it, and no open high or critical CodeQL alert on `main`
  (`scripts/release-codeql-gate.sh`, `docs/tooling/ci.md` § CodeQL).
- **It fails fast**: a wait prints each job as it moves and stops at the first red job, naming it, its log
  (`gh api --allow-escape-sequences repos/getcmdr/cmdr/actions/jobs/<job id>/logs`, which works mid-run;
  `gh run view --log-failed` waits for the whole run), and the two ways on:
  - **A flake**: `gh run rerun <run id> --failed`, then re-run the command that stopped (`release-finish.sh` or
    `release-ci-gate.sh`). Its wait picks up the new attempt.
  - **A real failure**: `./scripts/release.sh -abort X.Y.Z`. It stops the release's runs and deletes the build
    artifacts, the draft, the tag, and the release branch (nothing was public: `latest.json`, which Homebrew's autobump
    also reads, moves only at publish), and puts the changelog and the other prep edits back as uncommitted edits. Fix
    it in a worktree, land the fix, sync `main`, and run `./scripts/release.sh X.Y.Z` again.
- **Emergency bypass** for a hotfix while CI is red for reasons outside the repo: `RELEASE_SKIP_CI_GATE=1` in the
  environment of `release-finish.sh` (in `ci` mode, `release.sh`), AND the repository variable
  `RELEASE_SKIP_CI_GATE_TAG` set to the exact tag (like `v0.51.1`) before the run that publishes starts. Same shape as
  `RELEASE_REPUBLISH_TAG`: it unblocks only the tag written in it. It skips the CodeQL half too. Clear it once that run
  finishes.
- **Verified** with pipeline test releases on 2026-10-22
  (`git show 525581e564:docs/notes/2026-10-22-faster-release-flow.md`): the build ran while CI ran, a dry run refused
  while CI was running and on a red run and went through signing once both were green, the `ci-gate` job passed in a
  finishing dispatch, and the wait stopped two minutes in on a deliberately misformatted file, with the Rust lanes still
  running.

## Merging the release back into `main`

R reaches `main` only once the release is published, so an aborted release never touches `main`. Re-running
`./scripts/release.sh X.Y.Z` on a published release lands R with `pnpm land -merge` from the main clone
(`scripts/land/CLAUDE.md`): a PR whose head is R, its CI run, then a fast-forward when `main` hasn't moved since R's
parent, else a merge commit GitHub makes onto whatever `main` is by then. ❌ Never a rebase or a squash: R has to stay
on `main`'s history as the exact commit CI tested and the tag names. A plain `pnpm land` refuses to rebase a tagged
commit.

- **Needs merge commits allowed on `main`**: the repository's "Allow merge commits" setting, and `merge` in
  `.github/rulesets/main-pr-required.json`'s `allowed_merge_methods` (applied with `pnpm land rulesets -apply`). If
  either is off, GitHub refuses the merge and `land` says so; the fast-forward works either way.
- **A conflict GitHub can't merge** (rare: R changes only the version files, `Cargo.lock`, `LICENSE`, and the
  release-prep files): `land` stops. Merge by hand as in § Security-only patch release, step 7.
- **Its PR's CI reports green in about a minute when `main` hasn't moved since R's parent**: the run tests R's exact
  tree, which the release's `run_all` run already passed, so `changes`' `verified` step skips every lane
  (`docs/tooling/ci.md` § Landing doesn't re-run the suite). If `main` moved, the merged tree is new, and only the lanes
  whose inputs `main` changed since R's parent run: the rest skip on the release's own `run_all` markers, which count
  while the tag exists and every run on the release branch was David's dispatch (`scripts/lane-markers/DETAILS.md` §
  Trust argument). ❗ So never run anything else on a `release/v*` branch: one push or another account's dispatch there
  makes the merge-back rerun every lane R touches.

## Release prep checks that abort before tagging

`scripts/release.sh` runs a few hard checks locally before it commits and tags, so a release that can't ship is never
tagged. Beyond the version/CHANGELOG checks and `oxfmt --ci`, five are worth knowing:

- **Changelog refs must be on `main`.** After its fast-forward pull, the script runs
  `pnpm check changelog-links --fresh`, which fails the release on any ref not reachable from HEAD (a commit cited from
  a branch that was rebased or squashed while landing). Fix: re-derive those refs from `main`, then re-run. Why
  `--fresh`: `scripts/check/checks/DETAILS.md` § "CHANGELOG commit refs".
- **Every Security line must carry its fields.** Right after, `pnpm check changelog-security` fails the release on a
  `### Security` line in `[Unreleased]` that lacks an upstream advisory ID or a CVSS v4.0 score, a severity, or the
  affected Cmdr versions. Fix the line per § Writing the CHANGELOG (or move hardening to Changed), then re-run.
- **The pre-release lane must be green.** Right after that, before any version bump, the script runs
  `pnpm check --pre-release --ci`: clippy with mimalloc on macOS (`clippy-mimalloc`). A few minutes, mostly its cold
  clippy build. The desktop bundle size isn't in it: `desktop-bundle-size` is a warn-only gauge, so a bigger bundle
  never stops a release. The same lane runs nightly in `slow-checks.yml`. What's in it and why:
  `scripts/check/DETAILS.md` § Pre-release lane.
- **Visual baselines are auto-refreshed (Docker required).** After the CHANGELOG/roadmap/version are finalized, the
  script runs `apps/website/scripts/update-visual-baselines.sh`, which re-shoots any stale website baseline in a pinned
  Playwright container and folds the result into the release commit. Docker must be running; a stopped Docker aborts the
  release before tagging. The baselines no longer include `/features`, so release-prep copy shouldn't move any of them;
  the call stays as a cheap guard. Mechanism: `apps/website/DETAILS.md` § Visual baselines.
- **No stale translations may ship.** A non-`en` translation whose stored `@key.sourceHash` no longer matches the
  current English value is STALE (it renders text translated from a sentence that no longer exists). Stale findings in
  `desktop-i18n-catalogs` (`i18n-catalogs`) are warn-only in normal `pnpm check` (a maintenance signal, not a daily-dev
  build breaker), but the release script escalates them to a build-failing ERROR by running
  `CMDR_I18N_STALE_STRICT=1 pnpm check i18n-catalogs`. With `set -e`, a stale finding aborts the release before tagging,
  so the re-translation lands first. Fix: re-translate the changed keys and refresh `@key.sourceHash` (and re-review),
  then re-run the release. English-only today, so this is a clean no-op until a real locale exists. Mechanism and
  schema: `apps/desktop/src/lib/intl/messages/DETAILS.md` § `@key` metadata schema.

## The settings-defaults stamp

Right after bumping `package.json`, `scripts/release.sh` runs `gen-analytics-defaults.ts --promote <version>`. That
records the release's settings defaults in the analytics manifest (an entry only when a default moved) and stamps
`promotedThrough` either way. `settings-defaults` fails while the stamp is behind `package.json`. If a release ever
skips the step, run the promote on a tree whose settings match that release's tag: a later working tree would record
defaults the release never shipped. Mechanism: `apps/desktop/scripts/DETAILS.md` § "The defaults manifest".

## Pre-release smoke test on old macOS

Cmdr opens on macOS 10.15 Catalina and up, which means two different old-WebKit paths, and both want a look before a
tag. The floor rationale and version evidence: `docs/notes/system-requirements-and-es2025.md`.

### Degraded but working: the `color-mix()` fallbacks

Safari below 16.2 doesn't support `color-mix()`, and below 16.4 not `color-mix(in oklch, …)`. We carry static sRGB
fallbacks in `app.css` (`@supports not (color: color-mix(...))` blocks) and via JS in `accent-color.ts` /
`volume-tint.svelte.ts`. They have to stay in sync as new tokens land.

1. On any Mac, run `VITE_CMDR_FORCE_OLD_WEBKIT=1 pnpm dev` from the repo root. This fakes `hasColorMix = false` (routing
   the JS branches through sRGB mix) and sets `data-force-old-webkit` on `<html>` (activating the mirror of the
   `@supports not (...)` blocks). It doesn't replicate Safari 15.x's renderer, but it proves the fallback values look
   reasonable.
2. Optionally, boot a Monterey 12.7+ VM or a real old Mac and open the dev build. Note that ARM Monterey VMs ship with
   current Safari (17.x), so the bug isn't reproducible there without an early-12.x IPSW.
3. Either way, confirm the four user-visible spots aren't broken:
   - The "Open System Settings" button hovers to a lighter gold (not black).
   - The per-pane disk usage bar fills with green/orange/red instead of just the gray track.
   - The file-list cursor row has a visible gold-tinted background.
   - In dark mode, file-list size column shows the rainbow tier colors (not uniform gray).
4. Grep the app log for `Old WebKit detected:` — `logWebkitCompat()` emits this on startup when `color-mix()` isn't
   supported (or when the dev override is on). If you see it on Monterey 12.7+, the fallback path is doing its job.

If a new `color-mix()` token lands without a matching entry in the `@supports not` blocks, those four spots silently
break on old WebKit. Keep the lists in `app.css` in sync, and prefer the JS-derivation pattern (`accent-color.ts`,
`volume-tint.svelte.ts`) for any token that depends on the live macOS accent color.

### Below the floor: the boot guard

Under Safari 15.4 the app can't run at all, and the inline guard in `apps/desktop/src/app.html` replaces the window with
a translated "Cmdr needs a newer Safari" screen instead of leaving a white one. Nobody on the team has that Safari, so
the dev override is the only routine way to see it.

1. Run `VITE_CMDR_FORCE_OLD_WEBKIT=unsupported pnpm dev` from the repo root. The flag is read at BUILD time by
   `vite.config.js`, so it has to be set before the dev server starts; restarting an already-running one won't pick it
   up.
2. Confirm the screen paints: title, one paragraph, one Quit button, centered, correct in both light and dark mode.
3. Click Quit. The app should exit. (It goes through `plugin:process|exit`, so the quit gate sees it like ⌘Q.)
4. Check a second language: set macOS to one of the shipped locales, or run the same command after temporarily pointing
   `navigator.language`'s answer at another tag in the dev tools. Copy comes from `main.oldWebkit.*` in the catalog, so
   any locale you can pick in Settings is one the guard can show.

Nothing here needs a real old Mac: `apps/desktop/scripts/app-boot-guard.test.ts` runs the actual guard with each Safari
15.4 capability removed in turn, and fails on ES6 syntax that old WebKit couldn't parse. The smoke test is about how the
screen LOOKS, which no test can judge.

## The M1 fallback for `sign`

GitHub sometimes never gives a hosted `macos-26` job a runner and cancels it about 20–30 minutes later. That hit all
three `Sign and notarize (...)` jobs of v0.64.0 (2026-12-10) and v0.65.0 (2026-12-18, run 50256300555: waiting from
09:16:53Z, cancelled 09:47:08Z), each after David had approved. `release-finish.sh` handles it by itself (`local` mode
only), and never signs or publishes anything by hand:

1. **It recognizes the loss** from GitHub's typed job fields, the same fingerprint `ci-upkeep.yml`'s nightly retry
   reads: `cancelled`, `runner_id` 0, no steps, a `macos-*` label (`lostToNoRunner` in `scripts/release-finish/m1.go`).
   Any other red job, or a sign job lost on the M1, stops the script as before.
2. **Attempt 1 lost them**: it re-runs the failed jobs on hosted (`gh run rerun --failed`) and pings David to approve
   `release` again.
3. **A later attempt lost them too**: it opens the break-glass window (below), re-runs the `Pick the sign jobs' runner`
   job (`sign-runner`), which re-runs `sign` and everything after it with a fresh answer, and pings David to approve
   `release-m1`. It waits for the three sign jobs, closes the window however they end, and goes on waiting for the rest
   of the run as usual.

**Approvals**: GitHub asks for a deployment approval on every attempt, a re-run included, and nothing in its settings
skips that while a reviewer is required. So the worst case is three: `release` (attempt 1), `release` again (the hosted
retry), and `release-m1` (the M1 attempt). The fallback itself costs one.

### How `sign` gets to the M1

- `sign-runner` (ubuntu, seconds) answers hosted `macos-26` and the `release` environment, unless the repository
  variable `RELEASE_SIGN_ON_M1_TAG` names this tag; then it answers `[self-hosted, cmdr-m1-sign]` and `release-m1`. A
  re-run keeps a passed job's outputs, so only re-running `sign-runner` itself changes the answer (the nightly's
  `macos-nightly-runner` works the same way). It refuses the M1 in `ci` mode, so the updater key never gets near it.
- `sign` takes `runs-on` and `environment` from it. On the M1 it also skips the Finder AppleScript that lays out the DMG
  window (`TAURI_BUNDLER_DMG_IGNORE_CI` is `false`, so the bundler's `CI` check passes `--skip-jenkins`): the signer
  user has no login session, so there's no Finder to script, and the Automation grant that path needs is what took
  self-hosted releases out of service (§ Which runner builds the release). An M1-signed DMG opens as a plain window; the
  app inside is the same.
- Every `sign` job then mounts its DMG read-only and requires that it shows only `Cmdr.app` and `Applications`, and that
  the app passes `codesign --verify --deep --strict`, `stapler validate`, and `spctl`, before anything goes up. On the
  M1 that matters most: while `bundle_dmg.sh` fills it, the DMG sits mounted read-write in a folder other local users
  can see.

### The break-glass window

`release-m1` holds **no secret between releases**. The window (`window` in `m1.go`) is the only time it does:

- **Before opening**, it checks the environment exists, a `cmdr-m1-sign` runner is online, and every value is in sops,
  and names each missing one instead of opening half-filled.
- **Opening**: each secret goes in with `gh secret set NAME --env release-m1`, the value on stdin (never an argument,
  never printed), then the variable last, so the M1 can't be picked with the environment half-filled.
- **What goes in**: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_API_KEY`, `APPLE_API_KEY_BASE64`,
  `APPLE_API_ISSUER`, `APPLE_INSTALLER_CERTIFICATE`, and `APPLE_INSTALLER_CERTIFICATE_PASSWORD`, each from the sops
  entry of the same name, plus `APPLE_SIGNING_IDENTITY` from `tauri.macos.conf.json` (a name, not a secret). Never the
  updater key. Where each value comes from: the vault note `projects/Cmdr/workflow/Cmdr signing keys.md`.
- **Closing** (on success, failure, the 4-hour wait running out, and Ctrl-C): it deletes every secret
  `gh secret list --env release-m1` shows and the variable, then lists again and fails loudly if anything is left.
- **A run that died with the window open** (a closed laptop, a killed terminal): every real `release-finish.sh` run
  closes a leftover window before anything else. A sign job already running keeps what it started with; one still
  waiting for approval then fails, and the next window reopens.

### Threat model

- **At rest, the signing secrets live only in the `release` environment and sops** (plus Bitwarden). The M1 sees them
  only inside a window David's own laptop opened for one tag, and only after he approves `release-m1`.
- **A dedicated runner, never the CI slots.** The `cmdr-m1` slots run trusted PR and `main` code (a fork's never reaches
  them: `docs/tooling/ci.md` § The M1 runner), and they keep state between jobs: `~/.cargo`, rustup, mise's tools, the
  pnpm store, the target dirs. A build script there could plant a patched `node`, `go`, or Tauri CLI that a later job
  runs, which is exactly what `compile`/`sign` being separate jobs guards against (§ How a release build is split). So
  `cmdr-m1-sign` must be its own runner as its own non-admin user, whose home `ci-runner` can't read, with a root-owned
  job-started hook that refuses every job but `release.yml`'s `sign` on a `refs/tags/v*` ref and wipes the user's caches
  and work dir before and after each job. That keeps it as clean as a hosted machine, one job deep.
- **Ephemeral on the machine**: the signing keychains live in `$RUNNER_TEMP` and are deleted, the search list reset,
  `~/private_keys` and any `.p12` removed, by the `always()` step, pass, fail, or cancel. GitHub masks secrets in
  self-hosted logs the same as hosted ones.
- **What stays weaker than hosted**: the M1 is a shared, long-lived Mac. Another local user can see `/tmp` and the DMG's
  read-write mount (hence the DMG check above), and a compromised box (root on it, or David's session) could read the
  secrets inside the window. The window keeps that to one job, approved by hand.
- **Provenance doesn't show it**: `attest` runs on hosted ubuntu and `release-finish.sh` verifies with
  `--deny-self-hosted-runners` against that, so the attestation names the pipeline and the tag either way. Note an
  M1-signed release in its CHANGELOG section if that matters for a reader.

### One-time setup (David)

Until all three exist, the M1 step stops with a message naming what's missing, and a hosted re-run
(`gh run rerun --failed`) stays the way out.

1. **The environment** (done, verified 2026-12-18): `release-m1` on `getcmdr/cmdr`, required reviewer David, admin
   bypass off, deployment policy `v*` tags only (like `release`), and no secrets.
2. **The runner** (done 2026-12-18): `m1-cmdr-sign`, label `cmdr-m1-sign`, as the `cmdr-signer` user, from the
   `sign_runner` Ansible role in David's infra repo (its m1mbp CLAUDE.md, § "Release signer runner"): the gate and wipe
   from § Threat model as root-owned job hooks, full Xcode usable by that user, a pinned `gh` and rustup's `cargo` (the
   Tauri CLI runs `cargo metadata`) on a PATH without Homebrew, and pf keeping it off the LAN. It updates itself
   (2.327.0 or newer is needed: the pinned actions are `node24`). One runner, so the three sign jobs run one after
   another, each fetching its toolchains fresh.
3. **sops**: the entries above that aren't there yet. On 2026-12-18 sops held only `APPLE_API_ISSUER` and
   `APPLE_API_KEY_BASE64`.

**Testing it**: `scripts/release-finish/m1_test.go` covers recognizing the loss, the window's open and close (values on
stdin, the variable last, nothing left), and the job names against the workflow. Only a real loss proves the rest: a
pipeline test tag (§ Testing the pipeline without releasing) can't make GitHub withhold a runner, but setting
`RELEASE_SIGN_ON_M1_TAG` to a test tag's name before its push routes its first attempt to the M1 (fill `release-m1` by
hand for it, and empty it after).

## Keep the Mac awake during the build (self-hosted only)

**Not needed today**: `runs-on` is a GitHub-hosted image, so the build happens on GitHub's hardware, this Mac can sleep,
and the laptop can close with no effect on the release. Everything below applies only if a self-hosted runner on this
Mac is ever set up again. The M1's signer runner (§ The M1 fallback for `sign`) needs none of it: that box stays awake
through its own always-on `disablesleep` guard.

How a self-hosted build looks from the outside: exactly one `Compile (...)` job goes `in_progress` and the other stays
`queued` (one machine, serialized), at ~5 min each on a warm cache, so the user keeps the laptop open for the whole
build. If both are still `queued` after ~30 s, the runner is down: confirm with `launchctl list | grep cmdr` (look for
`actions.runner.getcmdr-cmdr.*`) and restart with `cd ~/actions-runner && ./svc.sh start`, falling back to
`launchctl bootout` + `bootstrap` if `svc.sh` errors with "Load failed: 5: Input/output error". Queued jobs pick up
automatically once the runner reports in; no re-trigger or re-tag needed.

A self-hosted runner would live on this Mac. If the machine sleeps (even briefly, or just the display), GitHub Actions
drops the runner connection and every in-flight matrix job fails with
`The self-hosted runner lost communication with the server.` This bit us on the 0.13.0 release: all three jobs failed at
exactly 11m1s each.

Before pushing the tag, make sure `caffeinate` is holding the Mac awake. The release script does NOT do this
automatically; the agent running the release is responsible for it.

**Check first, then arm only if needed.** A `caffeinate -dimsu` may already be running (a previous release, or the user
started one). Don't stack a second one, and don't kill one you didn't start.

```bash
if pgrep -lf 'caffeinate -dimsu' >/dev/null; then
    echo "caffeinate already running, leaving it"
else
    caffeinate -dimsu &          # -d display, -i idle, -m disk, -s on AC, -u user active
    CAFFEINATE_PID=$!
    # ... push the tag, monitor the build ...
    kill $CAFFEINATE_PID         # once all matrix jobs are done (success or fail)
fi
```

Agents: check with `pgrep -lf 'caffeinate -dimsu'` right after the push. If one's already running, skip arming and skip
the disarm at the end. Otherwise arm it as a Bash `run_in_background` call and `kill` it once the release monitor
reports the run has finished (wait for the overall run to be `completed`, not just the build matrix) - but only if you
armed it yourself. If the release fails and the user wants to re-run failed jobs with no caffeinate running, re-arm it
first.

## Refreshing the app-directory listings (optional, minor and major releases)

Cmdr is listed on app directories (MacUpdate, AlternativeTo), each with a file in `brand/listings` holding every field
of that site's form, filled and ready to paste. Those files are the source of truth: edit them first, then paste from
them. Never retype a listing from the CHANGELOG at the form.

This is optional and deliberately not part of the release script:

- **Skip it for patch releases.** A patch's changelog isn't interesting enough to spend a review cycle on, and the
  listing pages age gracefully.
- **The download URL never goes stale**, so an outdated listing still hands visitors the current DMG. Only the version
  string and the changelog text on the page age. (`getcmdr.com/download/latest/<arch>` resolves at request time; see
  `apps/api-server/src/telemetry/DETAILS.md` § Download tracking.)
- **No directory offers an API**, so submitting is a human pasting into a web form. An agent prepares the text and stops
  there: submitting is an external action.

For a minor or major release, the agent updates `brand/listings/macupdate.md` in place:

- The version number. The Download URL is the dynamic `latest` link, so it needs no bump.
- The screenshots: run the five `magick` commands in its § 3. Media (keep them matching the screenshot list there), and
  give David the folder, `brand/listings/macupdate-media/`. The PNGs are gitignored; never commit them.
- The "Version changes" HTML, rewritten from the new CHANGELOG section into their `<h5>` + `<ul>` format (New / Improved
  / Fixed). Cover the whole minor line, patches included, since the listing skipped those.
- The description, but only where the release actually changed it: a feature that graduated out of alpha, a claim that
  no longer holds, a "coming soon" that shipped. Leave the wording alone otherwise; David reviews every human-facing
  string, and needless churn costs him a review.

Then hand David the submission link: https://member.macupdate.com/content/submit, where "Modify an existing listing?" at
the top takes the app name and loads the current listing. MacUpdate prefers updating an existing listing over a new one
(downloads keep accumulating, version history stays catalogued, and Watch List users get notified). Remind him to ping
the reviewer right after submitting: without a ping, a submission never gets reviewed (contact in the vault's directory
blitz plan).

`brand/listings/alternativeto.md` gets the same pass, minus the version (AlternativeTo shows none): fix any line the
release made false (language count, alpha list, a claim that broke), measure the description against its 3,000-character
cap after every edit, and record what changed and why in the file's status notes. Hand David
https://alternativeto.net/software/cmdr/about/ with the "Note about your changes" text.

## The release asset manifest

Every file a release publishes is a row in `scripts/release-assets/manifest/manifest.go`: os, arch, kind, filename,
`latest.json` updater key (update payloads only), optional (the pkg), and the Rust targets it's built from. Everything
that handles release files derives from it, so adding a platform is rows plus the jobs that build, vet, and attest them:

- **`guard`** runs `./scripts/release-assets.sh plan` and hands its outputs to the jobs below: the update archives, the
  macOS ones to vet, the required builds, the Rust SBOMs to generate, and each SBOM's attestation subjects. The plan
  fails when the manifest has an update payload for an OS `vet-update-archives` doesn't vet, or an SBOM `attest` has no
  step for (its `-vetted` and `-attested` flags name what those jobs do).
- **`publish`** writes `latest.json` (`release-assets.sh latest-json`, which validates what it writes), checks the
  uploaded copy (`validate-latest`), and picks the files `checksums.txt` covers (`checksum-files`).
- **`release-finish`, `release-mirror`, and `release-evidence`** import the package for what they sign, mirror, and
  expect.
- **The website** reads `latest.json`'s `downloads` (below).
- **The api-server's `/download/<version>/<os>/<arch>`** takes every non-DMG filename from the release's own
  `latest.json` `downloads`, and serves an OS only once `PUBLIC_DOWNLOAD_OSES` in `apps/api-server/wrangler.toml` lists
  it (`macos` today), so a release can carry Windows files before they're announced.
  `apps/api-server/src/telemetry/DETAILS.md` § Download tracking.

Not from it: the `compile` and `sign` matrices and `sign`'s upload names (the bundler's output paths). Design and the
dry run: `scripts/release-assets/DETAILS.md`.

❗ A Windows or Linux update payload must be signed with `tauri signer sign --app-version <version>`, keyed
`windows-x86_64` / `linux-x86_64`, or every off-macOS install refuses the release; such a release also ships the signed
advisory list and `latest.json`'s `securityAdvisories: { url, signature }`. `scripts/release-assets/DETAILS.md` § Update
payloads off macOS. The manifest's `ShippedOSes` picks which platforms a release builds; Windows is wired and off (§
Windows releases).

## What a release publishes

The release pipeline's `demo` job also builds and publishes the browser demo (`apps/website/DETAILS.md` § Browser demo),
and a release can't publish without it.

One GitHub release per tag, carrying these assets (the release asset manifest's rows, above) for each of the three
arches (`aarch64`, `x64`, `universal`):

- `Cmdr_<version>_<arch>.dmg`: what people download. `getcmdr.com/download/latest/<arch>`, the website's download
  buttons, and the Homebrew cask each rebuild this name from the version, so it's the one asset name the rest of the
  repo hard-codes.
- `Cmdr_<version>_<arch>.app.tar.gz` plus its `.sig`: the updater payload and its minisign signature, made in CI or on
  the laptop (§ Who signs the update archives).
- Later, `Cmdr_<version>_<arch>.app.tar.xz` plus its `.sig` for `aarch64` and `x64`: off today (§ Smaller updates (xz)).
- `latest.json`, the update manifest. `getcmdr.com/latest.json` serves the one on the release GitHub marks "Latest":
  each website deploy fetches it into the Docker build (`apps/website/scripts/fetch-live-manifest.ts`), and `publish`
  sets that mark only after uploading the manifest, so the mark is the one pointer to the live release and nothing
  commits to `main`. The copy committed at `apps/website/public/latest.json` is a frozen one that dev and the check
  lanes build with; ❌ never read the current version from it. Besides the updater's `platforms`, it carries `downloads`
  (one entry per download: os, arch, kind, file, size), which the website reads for its filenames and sizes, and
  `dmgSizes` (the three DMG sizes by arch), which website builds from before `downloads` read. ❌ Keep `dmgSizes`
  through the release after the first one with `downloads`, then drop it with the website's fallback
  (`scripts/release-assets/DETAILS.md` § `latest.json`).
- `checksums.txt`: one `shasum -a 256` line per DMG (plus the pkg when there is one), the only way a person who
  downloaded from the website (or from an aggregator listing) can check what they got. The Homebrew cask carries its own
  `sha256` and the updater verifies a minisign signature, so this covers the one install route that had nothing. The
  publish job builds it by downloading the DMGs back FROM the release, ❌ never from the runner's `target/`, so it
  describes what users actually receive, and it fails the job unless every download has its line. First published with
  v0.46.0 (uploaded by hand after the fact; every release from v0.47.0 on gets it from the workflow). The website links
  it as `SHA-256 checksums` in the download card through `getcmdr.com/download/latest/checksums`, an api-server redirect
  beside the per-arch DMG ones that resolves `latest` the same way; ❌ it writes no `downloads` row, since a checksum
  fetch is not an app download and would inflate the per-version counts.
- `Cmdr_<version>_universal.pkg`: the signed, notarized installer package for MDM deployment, once the installer
  certificate is set up (§ The installer package). Universal only: an MDM pushes one package to every Mac.
- `Cmdr_<version>_llama-runtime_aarch64.tar.gz`: the signed llama.cpp runtime local AI runs (§ The local AI runtime).
  Optional, and on the EU mirror.
- Three CycloneDX SBOMs, uploaded by the `attest` job: `Cmdr_<version>_aarch64.rust.cdx.json` and
  `Cmdr_<version>_x64.rust.cdx.json` (the Rust crate graph per target triple) and `Cmdr_<version>_frontend.cdx.json`
  (the npm packages whose code is in the built frontend). Details in § Provenance and SBOM attestations.

Every asset also carries a signed SLSA build provenance attestation, stored on the repo, and the same provenance is on
the release as `Cmdr_<version>.intoto.jsonl` (same section).

Two naming details are load-bearing:

- **Filenames say `x64`, never `x86_64`.** Tauri's CLI names the Intel bundles that way, while the rest of the repo (URL
  paths, D1 columns, Rust target triples) says `x86_64`. The mapping happens at the filename boundary only; see
  `apps/api-server/src/telemetry/DETAILS.md` § Gotchas.
- **Every bundle name carries the app version, `.app.tar.gz[.sig]` included.** The bundler writes `Cmdr.app.tar.gz`, and
  the `sign` job's upload step renames it. Releases up to 0.41.0 carry unversioned `Cmdr_<arch>.app.tar.gz` instead.

**The publish job owns `latest.json`**, with `https://download.getcmdr.com/<tag>/<file>` URLs on the EU mirror (§ Where
downloads are served from; releases up to 0.59.0 name `https://github.com/<repo>/releases/download/<tag>/<file>`). The
updater does a plain `reqwest` GET of that URL (`download_update` in `apps/desktop/src-tauri/src/updater/mod.rs`), so ❌
never GitHub API asset URLs (`api.github.com/repos/.../releases/assets/<id>`), which hand back JSON to a caller that
doesn't send `Accept: application/octet-stream`. The validator refuses a manifest whose URLs don't each name an asset
actually on the release (§ The release gate), and before marking the release Latest, the mirror step proves each URL
serves that asset's bytes: a name that drifts from what `sign` uploaded would strand every install in the field, with no
fallback in the app to recover.

## Where downloads are served from

Every update and website download comes from `download.getcmdr.com`, a public custom domain on the R2 bucket
`cmdr-releases-eu` (jurisdiction `eu`, so the files are stored in the EU), cached at Cloudflare's edge. GitHub Releases
stays the public mirror of every release and the only home of the SBOMs, the `.intoto.jsonl`, and the attestations.
Decided by David on 2026-11-04 in #805: switch directly, no waiting period.

- **What the bucket holds**: `v<version>/<file>` for each release's three `.app.tar.gz`, their `.sig`, the three DMGs,
  the pkg when there is one, and `checksums.txt`; plus `preflight/last-check.txt`, overwritten by every release run.
  Each object is `Cache-Control: public, max-age=31536000, immutable`, safe because a key names one version's one file
  and nothing rewrites it after the release. Cloudflare's default rules edge-cache the `.dmg` and `.gz` files (`HIT` on
  the second request); the `.sig`, `.txt`, and `.pkg` files (and `.xz`, § Smaller updates (xz)) come from the bucket
  every time, which is cheap. The bucket lists nothing (`/` is a 404). Not in it: `latest.json`, which `getcmdr.com`
  serves.
- **Who writes it**: `scripts/release-mirror.sh <version>` (`scripts/release-mirror/main.go`). It reads the release's
  assets with `gh`, downloads the mirrored set, checks each file against GitHub's own digest and the DMGs and pkg
  against `checksums.txt`, uploads each through Cloudflare's R2 REST API (the endpoint `wrangler r2 object put` uses, so
  the release job runs no third-party code beside its credentials), reads each back through `download.getcmdr.com`
  comparing SHA-256, and with `-manifest` checks that `latest.json` names only mirrored archives. It never deletes. By
  hand it backfills a release, with `CLOUDFLARE_API_TOKEN` (the sops one) and `CLOUDFLARE_ACCOUNT_ID` set.
- **In the pipeline**: the `guard` job runs `release-mirror.sh -preflight` (one small write), so a token that can't
  write the bucket fails in seconds, before the 45-minute build. `publish` writes `latest.json` with mirror URLs, and
  its "Mirror the downloads to the EU bucket" step runs after the checksums and before "Mark the release Latest". If it
  fails, the release stays un-Latest, so the website keeps the old manifest; "Re-run failed jobs" retries it. Both use
  the repo secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`, which need R2 write on the bucket.
- **The download redirect** (`api.getcmdr.com/download/<version>/<os>/<arch>`, its macOS alias
  `/download/<version>/<arch>`, and `/checksums`) sends 0.59.0 and later to the mirror and anything older to GitHub
  (`releaseFileUrl` in `apps/api-server/src/telemetry/download.ts`). The website's direct links (blog download
  dropdowns, dev builds) go to the mirror.
- **Why shipped versions follow it**: no updater Cmdr ever shipped checks the download host. The custom macOS updater
  fetches whatever HTTPS URL the manifest names, from its first version (`reqwest::get(&url)` in `190a637767`,
  2026-03-13) to today's `fetch_verified_tarball` through `server_request::send`, whose only gate is the managed policy,
  never a host. Before it, the Tauri updater plugin did the same, and the app's CSP doesn't apply (the download runs in
  Rust, not the webview). Trust rests on the minisign signature and the Developer ID check, neither tied to GitHub
  (verified by reading every updater version in git history, 2026-11-05).
- **The switch rides the next release**: the live manifest is the Latest release's own `latest.json`, so 0.59.0's keeps
  naming GitHub until a release built with this pipeline replaces it. `/trust` names both hosts until then.
- **Rollback** (the mirror is broken and installs can't update): upload a `latest.json` naming the same release's GitHub
  URLs to that release (`gh release upload vX.Y.Z latest.json --clobber`, built from the live one with the host swapped)
  and re-run the website deploy (`workflow_dispatch`); then revert the `BASE_URL` line in `publish` before the next
  release. A rollback to 0.59.0 or older (§ The tag guard, and rolling back) republishes a GitHub-URL manifest by
  itself.

## The local AI runtime

Local AI runs our signed build of llama.cpp. `apps/desktop/src-tauri/llama-runtime.json` says where an app gets it:
`null` means it's in the bundle, anything else is a published archive the app downloads and checks against the SHA-256s
there. How the app does that: `apps/desktop/src-tauri/src/ai/DETAILS.md` § The downloaded runtime.

The pin names signed bytes, which exist only once a release has signed them, so **an app always pins a runtime an
earlier release published**:

- **Every release publishes one.** The aarch64 `sign` job packages the llama.cpp files it signed
  (`download-llama-server.go package`), has Apple notarize them, and uploads
  `Cmdr_<version>_llama-runtime_aarch64.tar.gz`; `publish` mirrors it. A failure there is a red step in a green release:
  installed apps use an older one, so nothing breaks, but there's nothing new to pin.
- **Pinning it** is a commit on `main` after the release is out. It needs no credentials, so an agent can do it:
  1. `cd apps/desktop && go run scripts/download-llama-server.go pin https://download.getcmdr.com/v<version>/Cmdr_<version>_llama-runtime_aarch64.tar.gz`.
     It requires GitHub's digest of the asset, and our Developer ID and the hardened runtime on every file, writes the
     pin, and drops `resources/ai/*` from `tauri.conf.json`.
  2. Prove it on a Mac: `CMDR_RUNTIME_ARCHIVE=<that file>` with the opt-in test `a_signed_archive_installs_and_runs`,
     then set up local AI in a dev build, from nothing and over an existing install.
  3. Land it. The next release's app uses it.
- **The first pin is the switch** that takes llama.cpp out of the app. With it, also:
  - Say on `/trust` that local AI downloads its runtime from `download.getcmdr.com`: `networkConnections` and
    `allowlistHosts` in `apps/website/src/lib/trust.ts`, and the `llama-server` line in `trust.astro`.
  - Drop `go run scripts/download-llama-server.go &&` from `tauri.conf.json`'s two `before*Command`s, the Intel line
    from the pipeline's "Write the bundle overlay", and the macOS bundle test at the end of `ai/extract_test.rs`.
- **Bumping llama.cpp after that** takes two releases: bump `Version` in the script, release, pin. For a security fix,
  the first of them can be a release that holds only the bump.
- ❌ **Never delete or replace a `llama-runtime` object in the bucket**: installed apps pin its bytes, and have no other
  source. `release-mirror` leaves one that's there alone, even when a tag is built again with another signature.

## Provenance and SBOM attestations

Two jobs in `release-pipeline.yml`, beside the build-and-publish chain:

- **`sbom`** (the tag push only: right away in `local` mode, after `ci-gate` in `ci` mode; read-only token, no OIDC)
  runs beside the macOS builds. It generates the release asset manifest's SBOMs (three today): `cargo cyclonedx`
  (version pinned in the workflow, CycloneDX 1.5) on `apps/desktop/src-tauri/Cargo.toml` with default features, once per
  Rust SBOM row's target triple, and a frontend build with `CMDR_FRONTEND_SBOM=1` for the npm side, which lists the
  packages the bundler actually put in the app (`apps/desktop/scripts/vite-frontend-sbom.ts`; `package.json` can't say,
  since Svelte ships from devDependencies). It fails if a lockfile moved while resolving, or if an SBOM isn't CycloneDX,
  doesn't name this version as its root, or lists too few components (100 for Rust, 30 for the frontend). It hands them
  on as the `sboms` workflow artifact.
- **`attest`** (`needs: [publish, sbom]`, holds `id-token: write` and `attestations: write`) downloads every asset back
  from the published release, uploads the SBOMs to it, and runs `actions/attest`: one SLSA provenance attestation
  covering every asset (SBOMs included), then one SBOM attestation per SBOM, bound to the builds it describes, as
  `guard`'s plan lists them from the manifest (each Rust SBOM to every build of its target: its arch's DMG and tarball
  plus the universal ones and the pkg; the frontend SBOM to all of them). It also uploads the provenance's Sigstore
  bundle as `Cmdr_<version>.intoto.jsonl`: one file whose subjects are all the assets, for offline verification and for
  OpenSSF Scorecard's Signed-Releases check, which scores 10/10 only with an `*.intoto.jsonl` asset. A later run of the
  job replaces it (in `local` mode the dispatch's bundle, which adds `latest.json` and `checksums.txt`, wins). The
  repo-stored attestation stays what `gh attestation verify` reads.

Why it's shaped this way:

- **Attest the bytes as published.** Same rule as `checksums.txt`: the digests come from the release, ❌ never from
  `target/`, so they're what users get after signing, notarization, stapling, and the upload.
- **In `ci` mode nothing waits on `attest`.** It runs after `publish` has already shipped `latest.json`, so a Sigstore
  or attestation-API outage leaves the release exactly as it was before these jobs existed. `attest` also runs when
  `sbom` failed (its SBOM steps skip), so provenance never waits on SBOM tooling. In `local` mode the laptop waits on
  the tag push's `attest`, since it signs only what that provenance covers (§ Attestations in `local` mode).
- **The job that can sign runs no third-party code.** `cargo install` and `pnpm install` live in `sbom`, which has no
  OIDC grant; `attest` only downloads and calls `actions/attest`.
- **Every job lives in a reusable workflow.** `release.yml` is only the `v*` tag trigger: one job that calls
  `release-pipeline.yml` with the union of the jobs' permissions and `secrets: inherit`. So the attestation's signing
  certificate names `release-pipeline.yml` as the signer workflow, which is GitHub's recipe for SLSA Build Level 3
  (verified against GitHub's "Using artifact attestations and reusable workflows to achieve SLSA v1 Build Level 3",
  2026-10-05). ❌ Don't move jobs back into `release.yml`. Inside the call, `github.*` and `vars.*` are the caller's
  (the tag, this repo's variables), and job names show as `Release / <job>`.
- **The public claim is Level 3** on `/trust` and `/trust/development` (verified on v0.51.0, the first release through
  `release-pipeline.yml`, with the `--signer-workflow` check below, 2026-10-08).

Checking a release (step 12 of § The release procedure runs both through `release-evidence.sh verify`, also pinned to
the tag and its commit):

```bash
gh attestation verify Cmdr_X.Y.Z_aarch64.dmg --repo getcmdr/cmdr --format json \
  --signer-workflow getcmdr/cmdr/.github/workflows/release-pipeline.yml
gh attestation verify Cmdr_X.Y.Z_aarch64.dmg --repo getcmdr/cmdr --format json \
  --predicate-type https://cyclonedx.org/bom
```

The first checks provenance and that the reusable workflow signed it, the second the SBOM binding. Earlier releases were
signed by `release.yml` itself, so check those with `--signer-workflow` pointing at `release.yml`. The public
instruction on `/trust` is the shorter `gh attestation verify <file> --repo getcmdr/cmdr`.

**Two repo names, for good.** An attestation's signing certificate names the repo that built it, so releases up to and
including v0.60.0 verify with `--owner vdavid` and
`--signer-workflow vdavid/cmdr/.github/workflows/release-pipeline.yml`, and later ones with `getcmdr/cmdr`. `/trust` and
`/trust/development` show both. **Gotcha**: GitHub keeps an attestation with the account that owned the repo when it was
made, so `--repo vdavid/cmdr` finds nothing for those (it resolves to the moved repo and 404s); `--owner vdavid` or
`--bundle Cmdr_X.Y.Z.intoto.jsonl` works. The release tools and `scripts/released-demo.sh` look up by owner for that
reason (verified on v0.60.0's archive with `gh attestation verify`, 2026-11-09).

**Gotcha**: without `--format json`, `gh attestation verify` prints nothing when its output isn't a terminal (an agent's
shell, a pipe), only exit 0. Read the exit code, or keep the flag to see what it verified (`gh` 2.x, 2026-10-08).

## The installer package

MDMs deploy software as flat, signed, notarized `.pkg` installers, so each release can carry
`Cmdr_<version>_universal.pkg` beside the DMGs. The universal `sign` job in `release-pipeline.yml` builds it (§ How a
release build is split says why there and not in a job of its own); the packaging itself lives in
`scripts/build-pkg.sh`, which also runs locally. Admin-facing side (deploying it, the Full Disk Access profile):
`/trust#mdm-deploy`.

**How it's built.** Right after bundling, while the signing material is still on the runner and before any third-party
code runs, the job takes `Cmdr.app` out of its own universal DMG and checks it's stapled and Gatekeeper-accepted. It
uploads the pkg last, only after GitHub's SHA-256 of the uploaded DMG matches the local file, so the pkg wraps exactly
the app people download. `build-pkg.sh` then:

- runs `pkgbuild` with a component plist: **not relocatable** (otherwise Installer "upgrades" whatever copy with the
  same bundle id it finds, in Downloads or a dev build, instead of installing to `/Applications`), **not
  version-checked** (an admin can roll back by pushing an older pkg), upgrade in place, strict bundle id;
- installs to `/Applications`, owned `root:wheel` (`--ownership recommended`), with **no scripts**;
- wraps it with `productbuild` in a distribution that allows the system domain only, the app's own architectures, and
  macOS 10.15 and up; signs it with `Developer ID Installer: Rymdskottkarra AB (83H6YAQMNP)` (the application identity
  in `tauri.conf.json` with the kind swapped, so the team has one source);
- notarizes it (`notarytool`, the same API key as the DMGs), staples it, and checks it: `pkgutil --check-signature`,
  `spctl --assess --type install`, and the expanded package (install location, `relocatable="false"`, every Bom entry
  `0/0`, the binary in the payload).

Apple's guidance (Xcode docs, "Packaging Mac software for distribution", read 2026-10-07): sign with a Developer ID
Installer identity, notarize the outermost container, staple it. The app inside is already notarized from the DMG build,
which does no harm.

**Verified through a real MDM.** Fleet pushed `Cmdr_0.55.0_universal.pkg` over a `.pkg`-installed 0.52.0 with Apple's
`InstallEnterpriseApplication` command: installed in about six seconds with no prompt, the bundle still `root:wheel`,
`codesign --verify --deep --strict` and `spctl` passing, Full Disk Access intact after relaunch (verified on macOS
27.0.1, the M1 enrolled in David's Fleet test rig, 2026-10-22). Cmdr wasn't running during the install.

**Skips until the certificate exists.** Without `APPLE_INSTALLER_CERTIFICATE` in the `release` environment, the pkg
steps log a notice and the release ships without a pkg. `publish` and `attest` wait for `sign`, so `checksums.txt` and
the provenance cover the pkg.

**A failed pkg never stops the build upload** (its steps are `continue-on-error`). The job's last step, "Account for the
installer package", then decides by mode:

- **`ci`**: a warning, and the release ships without the pkg. `release-evidence.sh verify` (step 12) flags the missing
  asset.
- **`local`**: the universal `sign` job goes red, so `release-finish.sh` stops before signing. Fix the cause and re-run
  the failed jobs (this rebuilds the universal bundle; its notarization comes back fast for the same binary), or, if the
  pkg can't be fixed now, delete `APPLE_INSTALLER_CERTIFICATE` from the environment and re-run, which makes it skip.
  Stopping is the point: once published, a pkg can't join a release cleanly, since `checksums.txt` and the provenance
  are already taken.

**Signed in CI in both modes.** `RELEASE_UPDATE_SIGNING=local` keeps the updater key off GitHub because whoever holds it
can ship an update to every installed Cmdr, for good. The installer certificate can't: a pkg reaches a Mac only when an
admin or a user runs it, and the certificate is revocable like the application one that already signs in CI. Moving it
to the laptop would add a second signing round trip to every release for no reduction in reach.

**The updater on a pkg install.** The app lands in `/Applications` owned by root, so the in-app updater can't write it,
and no admin password would help (App Management refuses an admin-run helper on macOS 13+). It skips the download and
tells the user once per version: an administrator to download and drag in the new version, anyone else to ask their IT
team (`apps/desktop/src-tauri/src/updater/DETAILS.md` § A bundle that can't be written). Decided 2026-10-07: keep
`root:wheel` and no postinstall script. That's the norm for `/Applications` and what a security review expects, and a
`chown` to the console user would let any process running as that user rewrite an app that may hold Full Disk Access.
Managed Macs get each new version as a pkg pushed from the MDM, and setting `DisableUpdates` or `MaxUpdateVersion`
(`/trust#mdm`) also silences the per-release notice; the trust page says so.

**Testing the packaging locally**: `./scripts/build-pkg.sh` packages `/Applications/Cmdr.app` unsigned into a temp dir
(or `--app <path> --out <dir>`). It never installs: `installer` needs root, and a test install would replace the real
`/Applications/Cmdr.app`. So it reads the package instead (above). Expect `write: Permission denied` lines from
`pkgbuild` and a warning about `._` entries when an agent runs it: the agent's process stamps `com.apple.provenance` on
every file it copies, which nothing can strip (verified on macOS 27.0, 2026-10-07, building from 0.50.0).

**Verified**: the pipeline's signed, notarized pkg (verified on `v0.60.1-pipelinetest.1`, `pkgutil --check-signature`,
`spctl -a -t install`, and `stapler validate`, with the expanded pkg's `Cmdr.app` byte-identical to the universal DMG's,
2026-11-11), and an install through a real MDM (`getcmdr/cmdr#118`).

### Setting up the installer certificate

1. In Keychain Access, select the "Developer ID Installer: Rymdskottkarra AB (83H6YAQMNP)" certificate with its private
   key (My Certificates), then File › Export Items… as `developer-id-installer.p12` with a new password. Same steps as
   the application certificate: `docs/guides/apple-signing-and-notarization.md` § 1.5.
2. Add both to the `release` environment, with the values never on screen or in shell history:
   `base64 -i developer-id-installer.p12 | gh secret set APPLE_INSTALLER_CERTIFICATE --env release -R getcmdr/cmdr`,
   then `gh secret set APPLE_INSTALLER_CERTIFICATE_PASSWORD --env release -R getcmdr/cmdr` (it prompts).
3. Back up the `.p12` and its password where the other signing keys live (vault note
   `projects/Cmdr/workflow/Cmdr signing keys.md`), then delete the file.
4. Optional local proof before a release:
   `./scripts/build-pkg.sh --sign "Developer ID Installer: Rymdskottkarra AB (83H6YAQMNP)"` signs from the login
   keychain and runs `pkgutil --check-signature`.
5. The next release attaches the pkg.

### Renewing the Developer ID Installer certificate

David's calendar reminds him two months before expiry, then every 58 months (a certificate lasts about five years);
after a renewal, he moves the next reminder to two months before the new expiry. Steps 1–3 and 5–6 are his (portal and
Bitwarden), step 4 is an agent's. The Developer ID Application certificate (expires 2031-03-03) has its own reminder and
the same flow: pick "Developer ID Application" (G2 Sub-CA) in step 2, replace `APPLE_CERTIFICATE` and
`APPLE_CERTIFICATE_PASSWORD` in step 4, and check that the app's designated requirement still matches `/trust` and the
Full Disk Access profile. ❗ The application certificate also needs a regenerated provisioning profile landed with it,
or the next release stops at its entitlements check (§ The provisioning profile).

1. Keychain Access › Certificate Assistant › Request a Certificate From a Certificate Authority: his email, a common
   name, "Saved to disk".
2. At `developer.apple.com/account/resources/certificates/add`, choose **Developer ID Installer** and the **G2 Sub-CA**,
   upload the CSR, download the `.cer`, and double-click it to install.
3. ❗ The G1 trap: always pick G2 in the portal. A certificate made through Xcode on 2026-10-07 chained to the old
   "Developer ID Certification Authority" (G1) and expires 2027-02-01.
4. Export and set the secrets, keeping the password out of shell history (hand it to David once, for step 5):
   - `security export -k login.keychain-db -t identities -f pkcs12 -P "$PW" -o all.p12` exports every identity (with
     `PW=$(openssl rand -base64 24)` in the same shell).
   - Pull out the one identity: `openssl pkcs12 -in all.p12 -passin env:PW -nodes`, keep the "Developer ID Installer"
     certificate and the key whose `localKeyID` matches it, then `openssl pkcs12 -export -legacy` them into
     `developer-id-installer.p12` with `-passout env:PW` (without `-legacy`, macOS `security import` in CI may reject an
     OpenSSL 3 file). Check with `openssl pkcs12 -in developer-id-installer.p12 -passin env:PW -info -noout -legacy`.
   - Set both:
     `base64 -i developer-id-installer.p12 | gh secret set APPLE_INSTALLER_CERTIFICATE --env release -R getcmdr/cmdr`,
     then `printf %s "$PW" | gh secret set APPLE_INSTALLER_CERTIFICATE_PASSWORD --env release -R getcmdr/cmdr`. Delete
     `all.p12` and the PEM files.
5. David stores the `.p12` and its password in Bitwarden, then deletes the file.
6. Delete the previous certificate (and its private key) from the login keychain, and let it expire. The portal has no
   Revoke button for Developer ID certificates (verified 2026-10-08): revoking one invalidates everything it ever
   signed, so only Apple Developer Support does it. Ask them only if its private key may have leaked.

## Windows releases

Wired end to end and **off**: no release builds or publishes anything for Windows until `ShippedOSes` in
`scripts/release-assets/manifest/shipping.go` names `Windows` (today only macOS). That one line is the switch: every
tool reads it through `manifest.For`, `guard`'s plan turns it into `ships-windows`, and the Windows jobs and steps run
only on `true`. While it's off, the plan still holds `vet-update-archives` and `attest` to the Windows rows, and the dry
run walks the skipped steps, so the wiring can't rot. `TestReleasePipelineDryRunWithWindowsOn` runs the day-one path
with Windows on, against the v0.61.0 fixture (`scripts/release-assets/DETAILS.md` § The dry run). D3
(`docs/specs/windows-port-plan.md`): the Store's MSIX first, plus an unsigned "Run anyway" NSIS installer on the
website; no code-signing certificate.

What a Windows release adds (rows in the manifest):

- `Cmdr_<version>_x64-setup.exe` plus its `.sig`: the per-user NSIS installer, the website's download and the Windows
  updater's payload (`windows-x86_64`). Unsigned (no Authenticode) until D3 step 3; its minisign signature names the
  version (`--app-version`), which the updater requires.
- `Cmdr_<version>_x64.msix`: the Store package, unsigned (the Store signs it). Its updater is off, the Store updates it
  (`apps/desktop/packaging/msix/DETAILS.md`). Only from Windows' `StorePackageSince` in `ShippedOSes`
  (`scripts/release-assets/manifest/shipping.go`): before it, the leg ships without the MSIX.
- `cmdr-group-policy-<version>.zip`: the ADMX and en-US ADML files (`apps/desktop/packaging/group-policy/`), for admins.
- `Cmdr_<version>_x64.pdb`: the exe's PDB (public symbols), which no installer carries, kept so a Windows crash or panic
  report's `Cmdr.exe+0x…` frames resolve (`apps/desktop/src-tauri/src/crash_reporter/DETAILS.md` § Image base). One PDB
  serves the NSIS and the Store copy: both are the one link, stamped or signed after. Part of the leg (a release with
  Windows always keeps its symbols), but no download: off the mirror and `checksums.txt`.
- `Cmdr_<version>_windows_x64.rust.cdx.json`: the Rust SBOM of the Windows build, attested against the installer and the
  MSIX.
- `Cmdr_<version>_security-advisories.json` plus its `.sig`: the signed advisory list, named in `latest.json`'s
  `securityAdvisories`, since a Windows install can't read the list inside its update before running it. It ships with
  the Windows (or Linux) files; a macOS-only release stays byte-identical.

### Windows never holds the macOS release

The Windows files are the release's Windows leg (`scripts/release-assets/manifest/legs.go`), and the leg is all or
nothing: a release carries it only when every file and signature of it is up by the time the release's contents are
fixed. Otherwise the release ships macOS alone, with a `::warning::` naming what the leg lacked, and Windows installs
stay on their version until a later release carries their leg. No macOS job needs a Windows job, and the Windows jobs
are `continue-on-error`, so a red or slow Windows build never turns the run red or delays a macOS hotfix.

- **`ci` mode**: the contents are fixed by `publish`'s one look at the release ("Generate latest.json"). The read-back,
  the checksums, and the mirror follow the `latest.json` it wrote, and a re-run keeps that file's legs (the mirror's
  files are immutable). `windows-publish` refuses to upload once `latest.json` is up, so a late leg never sits on the
  release unreferenced.
- **`local` mode**: the contents are fixed when the laptop signs. `release-finish.sh` stops waiting once the build run's
  macOS jobs are green (it doesn't wait for the Windows ones), signs the macOS archives, and signs the Windows leg only
  if it's whole on the draft and passes provenance and vetting. To ship Windows in a `local` release whose Windows jobs
  are still going, wait for them before running `release-finish.sh` (it's resumable).
- **A prerelease tag** (`0.80.0-beta.1`) builds no Windows leg at all: the Store's MSIX version is `X.Y.Z.0`. The plan
  says so in a `::notice::` and sets `ships-windows=false`.

### How it runs

1. **`windows-build`** (`windows-2025`, no secrets): compiles once (`tauri build --no-bundle`), keeps that unbundled
   `Cmdr.exe` for the MSIX, bundles the NSIS installer (`tauri.windows.conf.json` makes no updater artifact: the
   bundler's signature can't name the version), packs the MSIX (`./scripts/windows-package.sh msix`, Microsoft's winapp
   CLI, pinned with its SHA-256), zips the policy template, vets the installer (`release-nsis.sh`), and hands exactly
   the planned files on as an artifact.
2. **`windows-publish`** (`release` environment, after macOS's `sign` so the release exists): takes from the artifact
   exactly the Windows files the manifest names for this version and refuses anything else by name
   (`release-assets.sh stage`, the trusted side's intake, as `sign` takes exactly one `Cmdr` per artifact), writes the
   advisory list from its own checkout, vets the installer, and in `ci` mode signs only those names
   (`tauri signer sign --app-version <v>` for the installer) and verifies each new signature against the keys the app
   ships (`release-finish.sh -verify-dir … -leg windows`). Then it uploads those names and their `.sig` files with a
   digest check (`scripts/release-upload.sh`). In `local` mode it uploads no `.sig`: `release-finish.sh` signs the leg.
   Last, it writes the winget manifest as an artifact (§ The winget manifest).
3. **`windows-attest`** attests the Windows files as published, so the laptop can verify them without `attest` waiting
   for the leg.
4. `vet-update-archives` re-vets the installer as published when it's up by then, `publish` writes the Windows
   `platforms` entry, `downloads`, and `securityAdvisories` when it carries the leg, and `attest` attests the Windows
   SBOM.

`vet-nsis` reads the installer without running it: its own version resource, the app it packs (version and publisher),
and its uninstall entry. It names the build; provenance and the updater signature prove where it came from
(`scripts/release-nsis/nsis/nsis.go`).

### What turning it on waits on (David)

Each step is David's, in order. Nothing here needs a certificate or a secret beyond the updater key the `release`
environment already holds.

1. **Open the Partner Center account** as Rymdskottkärra AB, a company account (free, per D3): start at
   <https://storedeveloper.microsoft.com/> (Get started › Company account), Microsoft's only supported entry for company
   onboarding; Partner Center's own registration page opens the legacy flow (verified on storedeveloper.microsoft.com
   and Microsoft Learn "Steps to open a developer account", read 2026-11-22). Microsoft verifies the company, which can
   take days. What to have at hand, the steps, and where companies get stuck: #1348.
2. **Reserve the app name** "Cmdr" in Partner Center › Apps and games › New product › MSIX or PWA app.
3. **Copy the product identity** from that product's Product management › Product identity into
   `apps/desktop/packaging/msix/identity.json`'s `release` block: `Package/Identity/Name` into `name`,
   `Package/Identity/Publisher` (the `CN=…` string) into `publisher`, and `Package/Properties/PublisherDisplayName` into
   `publisherDisplayName`. These are public values, not secrets: commit them. Until then the `PLACEHOLDER_` values make
   `windows-package msix` fail with a pointer here, so a Windows release can't ship a made-up identity. In the same
   commit, flip `TestTheReleaseIdentityFailsLoudlyWhileItsAPlaceholder` and the last assertion of
   `TestStoreIdentityFollowsIdentityJSON` (`scripts/windows-package/msix_test.go`), which pin the placeholder. From then
   on the weekly Store package build (§ The Microsoft Store) packs the real identity.
4. **Review the copy**: the MSIX's display name and description (`apps/desktop/packaging/msix/Package.appxmanifest`),
   and the NSIS installer's publisher, copyright, and short description
   (`apps/desktop/src-tauri/tauri.windows.conf.json`). A changed publisher means re-running
   `scripts/release-nsis/nsis/testdata/gen.sh` for the dry run's installer.
5. **Try a local build first** (§ Building the Windows packages locally) and install both on a Windows machine.
6. **Turn it on**, in one commit:
   1. Add `{OS: Windows, Since: "<the next version>"}` to `ShippedOSes` (never an empty `Since`: older releases must
      resolve as they were published, so the mirror, `release-evidence`, and a pending draft keep reading them right).
      Add `StorePackageSince: "<the same version>"` only once step 3's identity is committed; without it the leg ships
      the NSIS installer and no MSIX, and setting it later (to a later version) adds the MSIX from then on.
   2. Update `TestWindowsShipsOnlyOnceTurnedOn`.
   3. Drop `securityAdvisories` from `NOT_WRITTEN_YET` in `crates/cmdr-update-manifest/src/tests.rs`, with a
      `latest.built.json` fixture that carries the member (`scripts/release-assets/DETAILS.md` § Update payloads off
      macOS), so the readers' field-name guard covers it.

   The next tag builds and publishes the Windows files; watch `windows-build`, `windows-publish`, and `windows-attest`
   in that run, and check `publish` carried the leg (no "ships without its windows files" warning).

7. **Submit the MSIX** to the Store by hand from Partner Center (upload `Cmdr_<version>_x64.msix` from the release)
   until task 57 automates the submission. Store certification takes hours to days. What the first submission asks for:
   § The Microsoft Store.

8. **Make the download public**, once that release is out: add `windows` to `PUBLIC_DOWNLOAD_OSES` in
   `apps/api-server/wrangler.toml`. That one line turns the Windows download on at the API server's
   `/download/:version/:os/:arch` route (task 31) and on the website, whose buttons, download section, and
   `/trust#windows` read the same line at build time (`apps/website/DETAILS.md` § Download platforms). Until then a
   release carries the Windows files with the site still offering macOS only. The two deploy from separate workflows, so
   `deploy-website` first waits until the API serves the Windows file
   (`apps/website/scripts/wait-for-public-downloads.sh`, up to 15 minutes; a timeout fails the job and the old
   macOS-only site stays up, so re-run it once `deploy-api-server.yml` is green).

**Rolling the Windows download back** (a bad build, or a wrong flip), in this order:

1. Remove `windows` from `PUBLIC_DOWNLOAD_OSES` and land it. The API refuses Windows downloads the moment its deploy
   finishes; the site drops its Windows buttons, cards, and `/trust#windows` when `deploy-website` finishes, a few
   minutes later. In between, a Windows button answers the API's 404, which is the safe side: nobody gets the bad build.
   The wait step has nothing to wait for (only macOS is public), so the site deploy doesn't stall.
2. If the build itself is bad, ship a fixed release before turning Windows back on (step 8 again), and leave the bad
   release's files alone: release files are immutable, and the API no longer serves them.

Turning it on also wants, though nothing breaks without it: the Store link and the fuller "Run anyway" explainer on the
website (task 58). In `local` mode, `windows-publish` is a second `release` environment approval if it arrives after you
approved `sign`.

### The Microsoft Store (not live yet)

**Not live**: no Partner Center account yet (#1348), and nothing submits anything. The route, each finding's source, and
what's left: `docs/notes/windows-port/store-distribution.md`. David chose the Store for the first Windows alpha
(2026-11-24); the NSIS installer stays the internal test build.

What's ready:

- **The package, as a CI artifact**: `.github/workflows/windows-store-package.yml` compiles the app on `windows-2025`,
  packs the MSIX, verifies it, and keeps it as `cmdr-store-package-<version>-<identity>` for 14 days. It runs on PRs
  that touch the packaging or Explorer's "Open in Cmdr" (`crates/cmdr-explorer-command`), weekly, and by hand
  (`gh workflow run windows-store-package.yml --ref <branch>`). It holds no secrets and publishes nothing. Its identity
  is `windows-package store-identity`'s answer: the dev identity while `identity.json` holds placeholders, Partner
  Center's once step 3 above commits it, so that day's next run is a package the Store takes. The artifact also holds
  the same unstamped exe as `Cmdr_<version>_x64-portable.exe`, the quickest way to try a branch on a real Windows
  machine: dispatch the workflow on it, download, double-click (updater off).
- **A package's updater stands down**: a Store-signed package is `NotUpdatable::StorePackage`, and Settings says the
  Microsoft Store keeps it up to date; any other package (the CI artifact's dev identity, a sideload) is
  `SideloadedPackage` and says it doesn't update itself (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Who may
  check). Cmdr's managed update keys don't reach a package.

The first submission, by hand in Partner Center (the CLI can't create the first one):

1. **Packages**: the MSIX from a release, or from the artifact once it carries the release identity.
2. **Properties**: category, and the privacy policy URL (`https://getcmdr.com/privacy-policy`, once it covers Windows).
3. **Age ratings**: the IARC questionnaire.
4. **Submission options**: why Cmdr declares `runFullTrust` (a desktop file manager that reads and writes the user's
   files and drives with the user's own rights).
5. **Pricing and availability**: the audience (Private for the alpha: Public can't go back to Private), the price, and
   the third-party purchase note if the Commercial license stays on Paddle (policy 10.8.2).
6. **Store listing**: David's copy, screenshots, and the BSL as additional license terms.

Later submissions go through the Microsoft Store Developer CLI (`msstore`, Microsoft's
`microsoft/microsoft-store-apppublisher` action) from the release pipeline, which waits on an Entra ID tenant linked to
Partner Center, an app registration, and four repo secrets: `PARTNER_CENTER_TENANT_ID`, `PARTNER_CENTER_SELLER_ID`,
`PARTNER_CENTER_CLIENT_ID`, and `PARTNER_CENTER_CLIENT_SECRET`. The CLI updates free products only.

The MSIX has its own switch so a missing Store identity can't hold the NSIS installer back: `windows-build` packs it
(with `-identity release`) only when the plan names it, which it does from Windows' `StorePackageSince`. Set that before
the identity is committed and the Windows leg fails at packing, NSIS included, so commit the identity first.

### The winget manifest

Each release that carries the Windows leg writes a winget manifest for its NSIS installer: `windows-publish`'s "Write
the winget manifest" step (`./scripts/release-assets.sh winget`, `scripts/release-assets/winget.go`) hashes the staged
installer and keeps the three files as the run's `winget-manifest` artifact (90 days). Nothing submits it. The package
is `Rymd.Cmdr`, a per-user `nullsoft` installer served from `https://download.getcmdr.com/v<version>/`, with the
publisher, copyright, and short description read from `apps/desktop/src-tauri/tauri.windows.conf.json`.

Submitting it is David's step, once the release is public (the installer URL must answer):

1. Download the artifact: `gh run download <release run id> -n winget-manifest -D winget`.
2. Check it: `winget validate --manifest winget`, then on a Windows machine with local manifests on
   (`winget settings --enable LocalManifestFiles`, admin), `winget install --manifest winget`.
3. Submit it, either way:
   - `wingetcreate submit --token <a GitHub token with public_repo> winget` (Microsoft's
     [wingetcreate](https://github.com/microsoft/winget-create)): it forks `microsoft/winget-pkgs` under your account
     and opens the PR.
   - By hand: fork `microsoft/winget-pkgs`, put the three files in `manifests/r/Rymd/Cmdr/<version>/`, and open a PR.
4. Watch the PR: winget-pkgs' bots validate it and run the installer in a sandbox, and a moderator merges it (usually
   within days). The first PR for a new package takes the longest. Later versions are the same three files under the new
   version's folder; `wingetcreate update Rymd.Cmdr --version <v> --urls <installer url> --submit` can write them too.

The package identifier is `Rymd.Cmdr` (the `wingetPublisher` and `wingetApp` constants in `winget.go`; people type it,
so ASCII), the same vendor word as the Group Policy key `SOFTWARE\Policies\Rymd\Cmdr` (David, 2026-12-08). One choice is
David's before the first submission: whether to list the installer while it's unsigned (SmartScreen's "Run anyway", D3).

### Building the Windows packages locally

On a Windows machine with the repo's toolchain (the builder: `ssh mami`, `docs/tooling/ci.md` § Windows lane), plus the
winapp CLI on `PATH` (the release zip, unpacked: no installer needed):

```bash
cd apps/desktop && pnpm tauri build --no-bundle            # once
cp ../../target/release/Cmdr.exe /tmp/Cmdr.exe              # the unbundled exe, for the MSIX
pnpm exec tauri bundle --bundles nsis                       # target/release/bundle/nsis/Cmdr_<v>_x64-setup.exe
# `msix` also compiles the Explorer menu's handler DLL
cd ../.. && ./scripts/windows-package.sh msix -version <v> -exe /tmp/Cmdr.exe -out Cmdr_<v>_x64.msix -identity dev
./scripts/release-nsis.sh -version <v> target/release/bundle/nsis/Cmdr_<v>_x64-setup.exe
```

Run the dev MSIX unpacked in Developer Mode (no certificate; the steps are in `apps/desktop/packaging/msix/DETAILS.md` §
The two identities), and the installer with `Cmdr_<v>_x64-setup.exe /S` (uninstall:
`%LOCALAPPDATA%\Cmdr\uninstall.exe /S`). The last verified run: `docs/notes/windows-port/build-progress.md`.

## How updates work

- App asks `https://api.getcmdr.com/update-check/<version>?arch=<arch>` on start and every 3 hours by default
  (`advanced.updateCheckInterval`)
- If newer version found → downloads silently → shows "Restart to update" toast
- Signatures verified with public key embedded in app

## Smaller updates (xz)

**Off today. ❌ Don't turn it on before the steps below; the open work is
[#2719](https://github.com/getcmdr/cmdr/issues/2719).** An update as xz is about 45% smaller than as gzip (41% on
Intel), but every version up to 0.66 opens only gzip. So a release keeps its gzip archives under the keys those versions
ask for (`darwin-<arch>`), and adds xz ones under keys only newer versions ask for (`darwin-<arch>-xz`). How that's held
in place: `scripts/release-assets/DETAILS.md` § Smaller downloads.

**The switch** is one field in `scripts/release-assets/manifest/shipping.go`:

```go
var ShippedOSes = []Shipping{{OS: MacOS, Prereleases: true, XzUpdatesSince: "X.Y.Z"}}
```

`X.Y.Z` is the next version to release, never one that's already out. From it on, `sign` makes the two archives, and the
signing, the vetting, `latest.json`, the mirror, and the attestations take them from the plan.

**When**: once the first release whose app reads xz (the first one after 0.66.0 that holds `crates/cmdr-update-trust`'s
xz reader; call it R) has been out for at least a week, and steps 1–3 passed.

1. **Prove R reads what we'd ship**, with R's own code. In a worktree at R's tag, take R's published
   `Cmdr_<R>_aarch64.app.tar.gz` and `_x64`, run `./scripts/macos-repack.sh update <gz> <xz>`, then
   `cargo run --release -p cmdr-update-trust --bin cmdr-vet-update -- --version <R> <xz files>`. Both must pass. Run it
   with `--target x86_64-apple-darwin` too (Rosetta runs it): the decoder has code of its own for Intel.
2. **Prove the pipeline makes it**: a branch with the switch set to the test version's `X.Y.Z`, `TestXzUpdatesAreOff`
   (`scripts/release-assets/manifest/xz_test.go`) changed to expect xz from that version on (CI is red without that, and
   `release-finish.sh` refuses a red commit), and a pipeline test tag (§ Testing the pipeline without releasing). The
   draft must carry both `.app.tar.xz`, and `release-finish.sh -dry-run` must vet them. This is the first real run of
   `sign`'s xz step.
3. **Prove an installed R updates itself from xz**, the way `docs/notes/2026-10-15-update-path-proof.md` did.
4. **Give `.xz` an edge cache rule** on `download.getcmdr.com`: Cloudflare's default list has `.gz` and `.dmg`, not
   `.xz` ([its docs](https://developers.cloudflare.com/cache/concepts/default-cache-behavior/), read 2027-01-02).
   Without one every update download comes from the bucket: slower, still correct.
5. **Set the switch** for the real version, with the same test change.
6. **After that release**, check that installs of R move to it. If they don't, unset the switch and release again:
   everyone then gets gzip, which every version reads. An install whose xz update fails takes the gzip one right away by
   itself.

❌ Never drop the gzip archives: a Mac that was off for a year still asks for them. Raising the xz dictionary past 64
MiB needs this same wait, since the app refuses an archive that wants more than 80 MiB to decode. An ARM64 filter in
front of xz doesn't: it saves another 11% (45.8 to 40.7 MB on 0.66.0), and the reader already takes it.

## The tag guard, and rolling back

Pushing a `v*` tag runs the whole Release workflow, and `publish` makes whatever tag fired it the live manifest. It has
no idea which version that is, so re-pushing an old tag points the entire install base at an old build. The `guard` job
first verifies the annotated tag's SSH signature against `.github/release-signers`, then requires the tag's version to
be strictly greater than the live manifest's (the `latest.json` of the release marked "Latest"). ❗ Never the checkout's
`apps/website/public/latest.json`, a frozen dev copy that would let an old tag through. The release script creates that
signed tag with the configured Git signing key. A missing key or declined passphrase aborts locally, and an unsigned or
differently signed tag aborts in CI. The guard runs in seconds and blocks `build`, so a bad push never reaches the three
90-minute macOS jobs and never overwrites assets on an old release.

The signing key is replaceable. To rotate it, commit the new public key in `.github/release-signers` before cutting the
first release signed by its private half. An older tag keeps the signer file from its own tagged commit, so replacing
the current public key does not invalidate published releases or prevent their workflow jobs from being re-run.

Two consequences worth knowing before they surprise you:

- **Re-pushing the current version is refused.** That's a rebuild of something users already have. Retrying a _failed_
  build is unaffected: publish never ran, so the manifest still names the previous version and the tag is still ahead of
  it.
- **A full re-run after publish already marked the release Latest is refused too**, because by then the manifest names
  this very version. Use the override below, or re-run only the failed jobs rather than all of them.

**To roll back deliberately** (a shipped release turns out to be bad and you want everyone back on the previous one):

1. Set the repository variable `RELEASE_REPUBLISH_TAG` to the exact tag you're republishing, like `v0.41.0`. It's under
   Settings → Secrets and variables → Actions → Variables. It has to match the tag exactly, so a leftover value can
   never act as a blanket "always allow".
2. Push or re-run that tag. The guard logs a warning saying the downgrade is deliberate, and the release proceeds;
   `publish` marks the old release Latest again and redeploys the website.
3. **Clear the variable.** Nothing expires it for you.

The variable lives outside git on purpose. A tag push is the mistake this guards against, so no combination of tag
pushes should be able to unlock it.

## Troubleshooting

### Release build failed, need to retry same version

A flake (a notarization timeout, a runner hiccup): re-run the failed jobs (`gh run rerun <id> --failed`), then re-run
`release-finish.sh`. A failure that needs a code change: abort the release and start over, which is safe before publish,
since nothing was public yet:

```bash
./scripts/release.sh -abort X.Y.Z   # its runs, artifacts, draft, tag, and branch go; the prep edits come back
# ... fix in a worktree, pnpm land, then in the main clone: git pull --ff-only origin main ...
./scripts/release.sh X.Y.Z          # a fresh release commit on the new main, with its own CI run
```

The `guard` job doesn't get in the way here: the failed run never published, so the live manifest still names the
previous version and this tag is still ahead of it. It only refuses once the manifest already advertises this same
version, at which point the retry would be a rebuild of something users have.

### Draft release left on GitHub after failed build

In `ci` mode, delete the draft before retrying (the `sign` job refuses to upload into a draft there):
`./scripts/release.sh -abort X.Y.Z` does it with the rest of the cleanup. In `local` mode the draft is the point: a
re-run of the same tag's jobs reuses it (the `draft` job finds it, and the `sign` jobs replace same-named assets). Only
delete one by hand when the `draft` job reports more than one release on the tag.

### `release-finish.sh` stopped

Fix the cause, then run it again; it picks up where the release stands.

- **"the release's full CI run is red"**: § The CI gate. Re-run a flake's failed jobs and run this again; abort a real
  failure with `./scripts/release.sh -abort X.Y.Z`.
- **"there's no release-m1 environment", "no cmdr-m1-sign runner is online", or "sops lacks …"**: hosted lost the sign
  jobs twice and the M1 fallback isn't ready (§ The M1 fallback for `sign`, One-time setup). Re-run the failed jobs on
  hosted (`gh run rerun <id> --failed`) and run this again.
- **"couldn't close the M1 signing window"**: delete what it names by hand
  (`gh secret delete NAME --env release-m1 -R getcmdr/cmdr`,
  `gh variable delete RELEASE_SIGN_ON_M1_TAG -R getcmdr/cmdr`) and check
  `gh secret list --env release-m1 -R getcmdr/cmdr` is empty before anything else.
- **"no full CI run … on <sha>"**: the CI dispatch never happened. `./scripts/release.sh X.Y.Z` resumes and starts it.
- **"refusing to sign … its build provenance didn't verify"**: the tag push's `attest` job failed or didn't run, or the
  archive on the draft isn't the one the pipeline built at the tag. Check the `attest` job first (re-run failed jobs if
  it was an outage). ❌ Never sign around it, and never pass `-signer-workflow` outside a dry run (the tool refuses):
  that check is the whole point of signing locally.
- **"the build run ended failure"**: re-run its failed jobs, `gh run rerun <id> --failed`, then run this again.
- **"has N releases on GitHub"**: duplicate drafts on one tag. Keep the one with the assets, delete the rest.
- **"the signature for … doesn't verify against the app's trusted keys"**: the key in sops isn't the app's main key (key
  ID `A2601F36BB168C0A`; the error names the key that signed). Compare with the Bitwarden copy (vault note
  `projects/Cmdr/workflow/Cmdr signing keys.md`). The finishing run's `publish` job runs the same check
  (`release-finish.sh -verify-dir`) before it publishes the draft, so a dispatch with missing, empty, or foreign
  signatures fails there and nothing goes public.
- **"the finishing run failed again"**: it already re-ran the failed jobs once. Read the run; § Publish job failed but
  builds succeeded applies, as does § The attest or sbom job failed. ❌ Don't dispatch a fresh run by hand once
  `publish` has marked the release Latest: the guard refuses it. Re-run the failed jobs instead.

### Notarization answers 403, "A required agreement is missing or has expired"

Apple published a new developer agreement and the account holder hasn't accepted it, so it refuses every notarization
for the team. The first `sign` job to reach `Bundle, sign, and notarize` fails and the other two are cancelled. David
signs in at developer.apple.com/account and accepts the agreement in the banner (and any pending one under Business in
App Store Connect). Then it's the flake path: `gh run rerun <id> --failed`, David approves "Review deployments" again (a
re-run asks anew), and `release-finish.sh` runs again. Nothing was signed or published, so no abort. (v0.61.0,
2026-11-13: accepted, re-run right away, passed.)

### Apple notarization is slow (the `sign` job times out)

Apple's notarization can take anywhere from minutes to 20+ hours. If a `sign` job hits its 60-minute timeout waiting for
notarization, the publish job won't run, with no broken state.

To check notarization status manually:

```bash
KEY=$(mktemp -t AuthKey_C9VUN857DD)
trap 'rm -f "$KEY"' EXIT
secret APPLE_API_KEY_BASE64 | base64 -d > "$KEY"
xcrun notarytool info <SUBMISSION_ID> \
  --key "$KEY" \
  --key-id C9VUN857DD \
  --issuer "$(secret APPLE_API_ISSUER)"
```

The credentials live in the infra sops store, so nothing needs to sit unencrypted on disk. See
`docs/guides/apple-signing-and-notarization.md` for the full manual submit-and-staple path.

The submission ID is logged in the `sign` job's output before the timeout. Once the status shows `Accepted`, re-run the
failed job(s) in GitHub Actions; the `sign` job bundles the same compiled binary again and re-submits, Apple returns
`Accepted` immediately (same binary), and the job completes in minutes.

Use "Re-run failed jobs" (not "Re-run all jobs"): it re-runs only the failed `sign` jobs, and the `compile` jobs stay
done (their `compiled-<arch>` artifacts last seven days).

### Publish job failed but builds succeeded

The publish job downloads signatures from the release, generates and uploads `latest.json`, updates the release body,
marks the release Latest, and triggers a website deploy. If it fails:

- **Missing signatures**: check that all three `sign` jobs (in `local` mode, `release-finish.sh`) uploaded their `.sig`
  files. The publish job validates this upfront and fails fast with a clear message. It looks for
  `Cmdr_<version>_<arch>.app.tar.gz.sig`. (A Tauri CLI bump that renames a bundle fails the `sign` job's upload step
  before this, since it copies each file by its expected name.)
- **`latest.json` points at an asset that isn't on the release**: same cause, caught by the assertion the job runs
  before uploading the manifest. Compare `gh release view <tag> --json assets` against the names the workflow builds,
  and fix the workflow rather than the release.
- **Website deploy webhook failed**: re-run the publish job's failed steps, or SSH into the server and run the deploy
  script (`docs/guides/deploy-website.md` § Manual deploy). A deploy whose manifest fetch fails keeps the old site up;
  its log is in `/var/log/cmdr/deploy-website.log`.

### The attest or sbom job failed

The release already shipped, so nothing is urgent: users get the same build as before these jobs existed, just without
attestations (or without SBOMs). Read the failure, then use "Re-run failed jobs". That re-runs only the failed jobs and
the ones depending on them, so the guard, the builds, and `publish` stay as they were. ❌ Don't re-run all jobs: the
guard refuses, because the manifest already names this version.

- **`sbom` failed**: `attest` still ran and attested the other assets. Re-running `sbom` re-runs `attest` too, which
  then uploads the SBOMs and re-attests everything (a second provenance attestation for the same digests is harmless).
- **`attest` failed on the asset check**: an expected DMG or `.app.tar.gz` isn't on the release, which `publish` should
  have caught first. Compare `gh release view <tag> --json assets` against the names the job builds.
- **`attest` failed in `actions/attest`**: usually Sigstore or the attestation API. Retry later.
- **`attest` failed with "Unsupported SBOM format"**: the action accepts CycloneDX only with `bomFormat`, `specVersion`,
  AND `serialNumber`, and the last is optional in the spec, so neither generator writes it. The `sbom` job stamps a
  UUIDv5 serial and its validation requires one. ❗ A re-run can't repair a release that shipped without it: a re-run
  uses the workflow as it was at the tag, so the SBOMs stay published and unattested until the next release (v0.47.0
  shipped this way).

### `codesign` fails with `errSecInternalComponent` (and `gh` stops working after a release)

`errSecInternalComponent` from `codesign` means the signing key can't be resolved or accessed cleanly. Three ways this
happened on the self-hosted runner:

- **The llama-server signing leaned on the login keychain.** The bundler sets up its own signing keychain from
  `APPLE_CERTIFICATE`, but only inside `tauri bundle`; `download-llama-server.go sign` signs the bundled dylibs before
  that. The runner's launchd service runs with `SessionCreate=true` (GitHub's `svc.sh` plist), so its jobs live in their
  own security session where the login keychain's private key isn't usable (the exact same `codesign` command works from
  a GUI shell), and every matrix job failed ~30 s in. A runner-service restart doesn't help. The fix in
  `release-pipeline.yml` ("Set up llama-server signing keychain") imports the cert into a dedicated keychain that the Go
  script targets explicitly via `codesign --keychain` (`LLAMA_SIGN_KEYCHAIN`). The keychain must ALSO be in the user
  keychain search list: `--keychain` alone fails with the same `errSecInternalComponent` for a keychain outside the
  search list (verified empirically on this runner). The explicit `--keychain` is what keeps the login keychain's copy
  of the identity from making resolution ambiguous; the "Remove the signing material" cleanup step resets the list
  afterwards.

The other two are about the **same Developer ID identity being reachable from more than one keychain in the search
list** (ambiguous resolution):

- **A duplicate cert across keychains.** The Developer ID Application cert existed in both the login keychain (with its
  private key) and the System keychain (a stray keyless copy). Check with `security find-identity -v -p codesigning`: if
  the same identity (same SHA-1) appears twice, that's the cause. Remove the stray copy from the offending keychain, for
  example `sudo security delete-certificate -Z <SHA1> /Library/Keychains/System.keychain`. The login keychain copy (the
  one with the private key) is the one to keep. Verify local signing still works: `codesign -s <SHA1> --force /tmp/x`.
- **Double import in the workflow.** An earlier version of `release.yml` imported the cert manually _and_ let the
  bundler import it too, putting the cert in two keychains in the search list. The bundler owns the app's signing
  keychain (no manual `security import` for it), so only the llama-server keychain also holds the cert, and the Go
  script pins that one with `--keychain`. Don't add another cert-import step.

The companion symptom is **`gh` reporting an invalid token after a release**. `gh` stores its OAuth token in the login
keychain (secure storage, no `oauth_token` in `~/.config/gh/hosts.yml`). The old manual signing step ran
`security list-keychain -d user -s <temp>`, which _replaced_ the user search list and dropped the login keychain, so
`gh` (and any keychain-backed tool) couldn't find its token until the list was restored. The token is never actually
lost. Restore it with `security list-keychains -d user -s "$HOME/Library/Keychains/login.keychain-db"`. The `sign` job's
`Remove the signing material` step does this on every release (`if: always()`).

### `bundle_dmg.sh` hangs ~2 minutes then fails on every matrix job (self-hosted only)

This is the failure that moved releases to GitHub-hosted runners (see § "Which runner builds the release"). It can't
happen on a hosted image; read on only when running self-hosted.

The `actions-runner` auto-updated to a new version and its bundled `node` at
`~/actions-runner/externals.<version>/node20/bin/node` is a TCC client macOS has never seen. The first `osascript` call
in `bundle_dmg.sh` pops a "control Finder" prompt; if no one's at the keyboard, the prompt times out after ~2 minutes
and TCC records `auth_value=0` (denied) for that node path in `~/Library/Application Support/com.apple.TCC/TCC.db`.
Every subsequent DMG build hangs the same way until you flip the bit.

Read the state first, resolving the REAL path (`externals/` is a symlink into `externals.<version>/`, and tccd keys its
rows on the resolved path):

```bash
NODE=$(readlink -f ~/actions-runner/externals/node20/bin/node)
sqlite3 ~/Library/Application\ Support/com.apple.TCC/TCC.db \
  "SELECT auth_value FROM access WHERE client='$NODE' AND service='kTCCServiceAppleEvents' AND indirect_object_identifier='com.apple.finder';"
```

`auth_value` codes: 0=denied, 1=ask, 2=allowed. Empty or `1` just needs someone at the keyboard when the next build
runs. `2` is fine. `0` blocks every DMG build until it's cleared, and clearing it is the hard case:

- **The `externals/` symlink carries its OWN row**, left at `2` by earlier grants, so a check against the symlink path
  reports "allowed" while the resolved path sits at `0`. ❌ Never read the state through the symlink. This masked a real
  denial on the 0.37.0 release and cost all three matrix jobs.
- **You cannot fire the prompt from a Terminal or agent shell.** TCC attributes the request to the responsible process,
  which there is the already-granted shell, so `osascript` succeeds without ever asking about node and no row changes.
  Only the runner's launchd service (`SessionCreate=true`) puts node in that role, which is why the prompt appears
  during a real build and nowhere else.
- **System Settings → Privacy & Security → Automation may refuse to flip it.** A stuck `0` row's Finder checkbox can
  bounce straight back off (observed on the 0.37.0 release, macOS 26.5.2). Several older runner-node entries sit there
  allowed, which makes the broken one easy to miss.
- **`tccutil` can't target it**: it takes a bundle identifier, and this client is a bare binary path
  (`tccutil: No such bundle identifier`). The only supported clear is `tccutil reset AppleEvents` with no argument,
  which drops EVERY app's Automation grant on the machine, so every one of them re-prompts on next use. Get the user's
  explicit consent before running it; it's their whole system, not just the runner.
- ❌ Don't `UPDATE` the row to 2 by hand: tccd re-validates each row's `csreq` against the live binary's signature, plus
  there's an integrity layer on Sonoma+. It reads back fine via `SELECT` and still behaves as untrusted.

After a reset, start a build with the user at the keyboard: the prompt lands within a second or two of
`Running bundle_dmg.sh`, and one Allow authorizes that runner-node path until the runner auto-updates again.

Prevention: step 4 of § The release procedure reads the resolved path's `auth_value` right after the CHANGELOG draft, so
a denial is found before anything is tagged rather than after three jobs burn.

### `bundle_dmg.sh` fails fast (~3 s) on the universal/aarch64/x86_64 build

A leftover `/Volumes/Cmdr` mount (typically from a Finder double-click on an old DMG) makes the new bundle fail because
the volume name is already taken. Both `scripts/release.sh` and the release workflow detach `/Volumes/Cmdr*` mounts
before building, so this should be self-healing. If you hit it anyway (for example, you mounted a DMG between the
workflow's detach step and the actual build), detach manually and re-run failed jobs:

```bash
hdiutil detach /Volumes/Cmdr -force      # or "Cmdr 1", etc.
gh run rerun <release-run-id> --failed
```

### Tauri bundles unexpected binaries

Tauri's bundler includes all `[[bin]]` targets from the cmdr package, not just the main `Cmdr` binary. Dev-only tools
must live in separate workspace crates (like `crates/index-query/`) to stay out of the bundle. Non-`.rs` files in
`src/bin/` (like `CLAUDE.md`) also confuse the bundler; it strips the extension and tries to bundle the result as a
binary.
