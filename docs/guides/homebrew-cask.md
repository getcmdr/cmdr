# Homebrew cask

How Cmdr ships through Homebrew, and how the cask stays current.

Users install with `brew install --cask cmdr`. The cask lives in `Homebrew/homebrew-cask` as `Casks/c/cmdr.rb`, not in
this repo: Homebrew merged it on 2026-12-09 (Homebrew/homebrew-cask#309547), and that copy is the only one.

## Updates: nothing to do per release

`BrewTestBot` autobumps every cask in `Homebrew/homebrew-cask` unless it opts out (`no_autobump!`, a `livecheck` with
`skip`, or a deprecation). Every ~3 hours it runs the cask's `livecheck`, which reads `version` from
`https://getcmdr.com/latest.json` (the same manifest the in-app updater polls), and opens a bump PR with the new version
and both sha256s. So a release reaches Homebrew a few hours after `publish` marks it Latest. (Homebrew's `Autobump.md`,
read 2026-12-09.)

What would break the bump, so treat these as part of the cask's contract:

- **The download URL**: `https://license.getcmdr.com/download/#{version}/#{arch}` with `arch` `aarch64` or `x86_64`. The
  api-server maps `x86_64` to the `_x64.dmg` asset and 302s to the EU mirror (`download.getcmdr.com`). Renaming the DMG
  assets or that route breaks every Homebrew install and bump.
- **`latest.json`'s `version`**: a plain `MAJOR.MINOR.PATCH` string at the top level.
- **The `cmdr` command's path** `Cmdr.app/Contents/Helpers/cmdr` (the binary, from the release workflow's overlay),
  pinned in the cask's `binary` stanza and `cli::install::BUNDLE_COMMAND`. The cask still named the script
  (`Contents/Resources/bin/cmdr`) until the PR that moves it lands; the script forwards `cmdr mcp` to the binary, so
  both work.
- **The bundle id** `com.veszelovszki.cmdr`, which every `zap` path names.

## Why the cask looks the way it does

- **`url` points at our own domain, not GitHub.** The endpoint logs downloads to D1, so brew installs show up in our
  stats. `brew audit` checks only the declared `url` and `homepage` strings and never follows the redirect.
- **One DMG per arch** (`arch arm: "aarch64", intel: "x86_64"`), ~70 MB each, where the universal one is ~130 MB.
- **`auto_updates true`**: Cmdr updates itself, so `brew upgrade` skips it unless `--greedy`.
- **`depends_on :macos`, with no version.** Big Sur is Homebrew's own floor, so `brew style` flags
  `depends_on macos: :big_sur` as redundant (verified Homebrew 7.0.20, 2026-12-09). The app's floor is lower
  (`minimumSystemVersion` `10.15`), but nothing below `:big_sur` can be expressed, and Homebrew doesn't run on Catalina
  anyway: those users download from the site. Floor rationale: `../notes/system-requirements-and-es2025.md`.
- **`binary` puts the `cmdr` terminal command on PATH.** Homebrew links `<prefix>/bin/cmdr` to the command in the bundle
  and removes the link on uninstall. Cmdr's app menu sees `<prefix>/Caskroom/cmdr` next to that link, reads it as
  Homebrew's, and won't install or remove its own (`apps/desktop/src-tauri/src/cli/DETAILS.md` § "The menu item").
- **`zap` paths** are what a long-running prod install holds (verified on macOS 27.2, 0.63.0, listing `~/Library`,
  2026-12-09), including the Finder extension's `Application Scripts` and `Containers` folders
  (`com.veszelovszki.cmdr.finder-extension`). `HTTPStorages` and `Saved Application State` are absent: Cmdr doesn't
  create them. Keychain items are out of `zap`'s reach.
- **No `uninstall` stanza.** We proposed a script that cleared the global `NSFileViewer` key when it still named Cmdr,
  so "Show in Finder" keeps working after `brew uninstall`. The maintainer declined it: no cask edits a global
  preference, and the script would also run on `brew reinstall` and `--greedy` upgrades, switching the setting off for
  people who want it. For such a copy the Settings warning names `brew uninstall` instead (#1848); the background is
  `apps/desktop/src-tauri/src/reveal/DETAILS.md` § "The uninstall problem".
- **`desc "Two-pane file manager"`** is the maintainer's wording: Homebrew's description guidelines want what the app
  is, not how it's used.

## Changing the cask

A shape change (a new `zap` path, a changed `binary`) is a PR to `Homebrew/homebrew-cask` that David opens. Homebrew's
AI rules (`docs.brew.sh/Responsible-AI-Usage`, and the repo's `AGENTS.md` and `CONTRIBUTING.md`): the human discloses AI
use, reviews the result (including `zap` paths), ticks only checks they performed, and answers review comments without
AI. Non-maintainers may have one AI-assisted PR open at a time. Their PR template is mandatory: a bot closes PRs that
skip it.

An agent's part:

1. Sync David's fork (`gh repo sync vdavid/homebrew-cask -b main`), branch it, and commit the change as one commit
   authored by David, titled `cmdr: <what changed>` (50 characters max). No comments in the cask: Homebrew's style guide
   allows none beyond the Cask Cookbook's.
2. Test it (below), then fill the PR form in David's Chrome, unsubmitted, with the template and a short description.
3. If a reviewer's suggestion can't be committed from the UI (a plain message with a code block), apply it as an amended
   single commit and force-push the branch.

### Testing a cask change locally

`brew audit` needs a tap; it won't take a bare file path.

```bash
TAP_DIR="$(brew --repository)/Library/Taps/vdavid/homebrew-localtest"
mkdir -p "$TAP_DIR/Casks"
cp cmdr.rb "$TAP_DIR/Casks/"
(cd "$TAP_DIR" && git init -q && git add -A && git commit -qm init)
brew trust vdavid/localtest

brew style vdavid/localtest/cmdr                                         # expect: no offenses
brew livecheck --cask vdavid/localtest/cmdr                              # expect: current version on both sides
brew audit --new --cask --online vdavid/localtest/cmdr && echo PASS
brew audit --cask --online --arch=all --os=all vdavid/localtest/cmdr && echo PASS

brew untap vdavid/localtest
```

To refresh both sha256s by hand:

```bash
VERSION=$(curl -s https://getcmdr.com/latest.json | jq -r .version)
for ARCH in aarch64 x86_64; do echo "$ARCH $(curl -sL "https://license.getcmdr.com/download/$VERSION/$ARCH" | shasum -a 256)"; done
```

To test install and uninstall on a Mac that already has Cmdr in `/Applications`, install into a separate folder so the
real install stays put: `brew install --cask --appdir="$HOME/cask-test-apps" vdavid/localtest/cmdr`, then
`brew uninstall --cask` it. ❌ Never `--zap` there: it would take the real install's data. The M1 (`ssh m1mbp`) has no
`NSFileViewer` set, which makes it the better test box. `HOMEBREW_NO_INSTALL_FROM_API=1` clones `homebrew/core` (~1.5
GB) as a side effect, and `brew untap` refuses to remove it, so delete `"$(brew --repo homebrew/core)"` afterwards.

## The retired tap

Before the official cask, Cmdr shipped through David's tap, `vdavid/homebrew-tap`
(`brew install --cask vdavid/tap/cmdr`, from 2026-06-11), which release CI bumped on every release. The tap still hosts
the `smb2` and `mtp-rs` formulas. Its `tap_migrations.json` maps `cmdr` to `homebrew/cask`, so a tap install moves to
the official cask on its next `brew update`.

Install-channel stats count both the same way: a tap cask's Caskroom folder carries no tap prefix, so `Caskroom/cmdr`
means Homebrew either way (`apps/desktop/src-tauri/src/analytics/DETAILS.md` § "Install channel").
