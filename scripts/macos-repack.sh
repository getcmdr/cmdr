#!/usr/bin/env bash
# Repacks what Tauri's bundler made so it downloads smaller: the same disk image compressed with LZMA,
# and the same update tar compressed with xz. Only Apple's own tools, since the release pipeline's
# `sign` job runs it with the signing keys on the machine. Why, and the numbers:
# `scripts/release-assets/DETAILS.md` § Smaller downloads.
#
#   macos-repack.sh dmg <image.dmg> [codesign args...]
#     Converts the image in place to ULMO (macOS 10.15+, our floor). Converting drops the image's
#     signature, so give `--sign <identity>` and `--keychain <path>` to sign it again.
#
#   macos-repack.sh update <in.app.tar.gz> <out.app.tar.xz>
#     Writes the gzip archive's tar as xz, and proves it holds the same bytes.
set -euo pipefail

die() {
  echo "macos-repack: $1" >&2
  exit 1
}

work=""
cleanup() { if [ -n "$work" ]; then rm -rf "$work"; fi; }
trap cleanup EXIT

repack_dmg() {
  local dmg="$1" small attempt format
  shift
  [ -f "$dmg" ] || die "no image at $dmg"
  # Beside the original, so the final `mv` is a rename, and under its name: `codesign` derives the
  # image's identifier from the filename.
  work=$(mktemp -d "$(dirname "$dmg")/.repack.XXXXXX")
  small="$work/$(basename "$dmg")"
  # `hdiutil` sometimes answers "Resource busy" on a loaded machine.
  for attempt in 1 2 3; do
    if hdiutil convert "$dmg" -quiet -format ULMO -o "$small"; then break; fi
    [ "$attempt" != 3 ] || die "couldn't convert $dmg after three tries"
    rm -f "$small"
    sleep 5
  done
  format=$(hdiutil imageinfo -format "$small")
  [ "$format" = ULMO ] || die "the converted image is $format, not ULMO"
  hdiutil verify -quiet "$small" || die "the converted image's checksum doesn't hold"
  if [ $# -gt 0 ]; then
    codesign --force --timestamp "$@" "$small"
    codesign --verify --strict "$small"
  fi
  report "$dmg" "$small"
  mv -f "$small" "$dmg"
}

repack_update() {
  local gz="$1" xz="$2"
  [ -f "$gz" ] || die "no archive at $gz"
  work=$(mktemp -d "$(dirname "$xz")/.repack.XXXXXX")
  gunzip -c "$gz" > "$work/Cmdr.tar"
  # `raw`: compress the tar as it is. Repacking its entries would rewrite their headers. Level 9's
  # 64 MiB dictionary is the most the app allows itself to decode with
  # (`crates/cmdr-update-trust/src/archive.rs`, `MAX_XZ_MEMORY_KIB`).
  /usr/bin/tar --format raw -cJf "$work/Cmdr.tar.xz" --options 'xz:compression-level=9' -C "$work" Cmdr.tar
  # Apple's other LZMA decoder has to give the same tar back.
  compression_tool -decode -a lzma -i "$work/Cmdr.tar.xz" -o "$work/back.tar"
  cmp "$work/Cmdr.tar" "$work/back.tar" || die "the xz archive doesn't hold the same tar"
  report "$gz" "$work/Cmdr.tar.xz"
  mv -f "$work/Cmdr.tar.xz" "$xz"
}

report() {
  echo "$(basename "$1"): $(stat -f %z "$1") bytes, repacked to $(stat -f %z "$2")"
}

case "${1:-}" in
  dmg)
    [ $# -ge 2 ] || die "usage: macos-repack.sh dmg <image.dmg> [codesign args...]"
    shift
    repack_dmg "$@"
    ;;
  update)
    [ $# -eq 3 ] || die "usage: macos-repack.sh update <in.app.tar.gz> <out.app.tar.xz>"
    repack_update "$2" "$3"
    ;;
  *) die "usage: macos-repack.sh dmg|update ... (see the top of this file)" ;;
esac
