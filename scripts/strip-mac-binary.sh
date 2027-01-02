#!/usr/bin/env bash
# Turns a release build's Mac executable into the one that ships: writes its symbol file, keeps the
# unstripped copy, then strips it in place. The release's `compile` job runs it
# (`docs/guides/releasing.md` § Symbols), and so does a local release build you want to measure.
#
# Usage: strip-mac-binary.sh <executable> <symbol file> <unstripped .tar.xz> [<sizes.json>]
#   executable           a thin (one-CPU) `Cmdr`, stripped in place
#   symbol file          written for the app's `Contents/Resources/symbols/<arch>.cmdrsym`
#   unstripped .tar.xz   written with the untouched executable, for `atos`
#   sizes.json           written with the machine code each crate is behind, for the size budget
#
# Apple's `strip`, not `strip = true` in the profile: rustc's `rust-objcopy` stops on a load command
# Xcode 27.2's linker writes, warns, and leaves every symbol in (rustc 1.101.0, 2027-01-02).
set -euo pipefail

[ $# = 3 ] || [ $# = 4 ] || { sed -n '6,10s/^# \{0,1\}//p' "$0" >&2; exit 2; }
binary=$1 symbols=$2 unstripped=$3 sizes=${4:-}
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

uuid() { xcrun dwarfdump --uuid "$1" | awk '{ print $2 }'; }
size() { stat -f %z "$1"; }

mkdir -p "$(dirname "$symbols")" "$(dirname "$unstripped")"
before_uuid=$(uuid "$binary")
before_size=$(size "$binary")

# First, while the names are still there. It reads every function back before it succeeds.
cargo run --quiet --release --locked --manifest-path "$root/Cargo.toml" -p cmdr-symbols --bin cmdr-write-symbols -- "$binary" "$symbols" ${sizes:+"$sizes"}
tar --options xz:compression-level=6,xz:threads=0 -cJf "$unstripped" -C "$(dirname "$binary")" "$(basename "$binary")"

# -r keeps what dyld looks up, -S drops debug entries, -T Swift's, -x the local symbols.
xcrun strip -rSTx "$binary"

# The UUID is what ties a crash address, the symbol file, and the unstripped copy together.
after_uuid=$(uuid "$binary")
if [ -z "$before_uuid" ] || [ "$after_uuid" != "$before_uuid" ]; then
  echo "strip-mac-binary: stripping changed the UUID from '$before_uuid' to '$after_uuid', so no crash address would resolve" >&2
  exit 1
fi
# `strip` that quietly does nothing is how the profile's `strip = true` failed. Under the 64 from which
# the app takes a build for unstripped (`cmdr_symbols::has_function_names`).
left=$(xcrun nm "$binary" 2>/dev/null | grep -c ' [tT] ' || true)
if [ "$left" -ge 64 ]; then
  echo "strip-mac-binary: $left function symbols are still in $binary" >&2
  exit 1
fi
echo "$binary: $before_size bytes, $(size "$binary") stripped ($left function symbols left)"
