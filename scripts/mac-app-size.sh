#!/usr/bin/env bash
# Builds the arm64 Mac app the way a release does, signed ad hoc, and holds it to its size budget.
# The nightly runs it (`slow-checks.yml`), and so do you before and after a change that could move
# the size. Takes a cold release build (11 min on a busy M3 Max) and about 6 GB in `target/`.
#
# Usage: ./scripts/mac-app-size.sh [-write [-raise "<why>"]]    (scripts/mac-app-size/CLAUDE.md)
#   CMDR_SKIP_COMPILE=1   measures the executable the last run left, for a second look
#
# Leaves `target/mac-app-size/`: the bundle, the DMG, the symbol file, the unstripped binary.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
triple=aarch64-apple-darwin
target="${CARGO_TARGET_DIR:-$root/target}"
release="$target/$triple/release"
out="$target/mac-app-size"
profile="$root/apps/desktop/src-tauri/release-profile-macos.toml"
version="$(jq -r .version "$root/apps/desktop/src-tauri/tauri.conf.json")"

if [ "${CMDR_SKIP_COMPILE:-}" != 1 ]; then
  rm -rf "$out"
  mkdir -p "$out"
  (cd "$root/apps/desktop" && pnpm exec tauri build --no-bundle --target "$triple" -- --locked --config "$profile")
  cargo build --release --locked --manifest-path "$root/Cargo.toml" -p cmdr-cli --target "$triple" --config "$profile"
  "$root/apps/desktop/finder-extension/build.sh" compile "$triple" "$out/CmdrFinderExtension"
  "$root/scripts/strip-mac-binary.sh" "$release/Cmdr" "$out/aarch64.cmdrsym" "$out/unstripped.tar.xz" "$out/crates.json"
fi

"$root/apps/desktop/finder-extension/build.sh" assemble "$out/CmdrFinderExtension.appex" "$version" \
  com.veszelovszki.cmdr.finder-extension - "$out/CmdrFinderExtension"
install -m 755 "$release/cmdr-cli" "$out/cmdr"
codesign --force --sign - --identifier com.veszelovszki.cmdr.cli "$out/cmdr"

# What `release-pipeline.yml`'s "Write the bundle overlay" adds, minus what needs the real signature.
jq -n --arg out "$out" '{bundle: {createUpdaterArtifacts: false, macOS: {signingIdentity: "-", files: {
  "PlugIns/CmdrFinderExtension.appex": "\($out)/CmdrFinderExtension.appex",
  "Helpers/cmdr": "\($out)/cmdr",
  "Resources/symbols/aarch64.cmdrsym": "\($out)/aarch64.cmdrsym"}}}}' > "$out/overlay.json"
# `CI` keeps the DMG bundler from laying its window out through Finder, which would pop up on your screen.
(cd "$root/apps/desktop" && CI=true pnpm exec tauri bundle --bundles app,dmg --target "$triple" -c "$out/overlay.json")

dmg="$release/bundle/dmg/Cmdr_${version}_aarch64.dmg"
"$root/scripts/macos-repack.sh" dmg "$dmg"

cd "$root/scripts/mac-app-size"
go run . -app "$release/bundle/macos/Cmdr.app" -dmg "$dmg" -crates "$out/crates.json" "$@"
