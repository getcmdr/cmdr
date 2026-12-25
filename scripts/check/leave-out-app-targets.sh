#!/usr/bin/env bash
# Leaves targets of the app crate out of a CI job's test build, by editing its `Cargo.toml` in the job's
# throwaway checkout. Repo root, any bash (Git Bash included). `docs/tooling/ci.md` § The app's second copy.
#
#   Cmdr       the app's executable. It holds no test, yet its test build links the whole app once more.
#              ❗ The macOS lane reads that build (`DesktopTestBinary` in `checks/rust-test-build.go`), so
#              the committed manifest keeps it, and ❌ no macOS job may call this.
#   cmdr_lib   the app's library, for a job that tests every other crate.
#   examples   the app's examples. Any one of them, like the executable, makes cargo compile the app a
#              second time as a plain library. clippy checks them (`--all-targets`).
#
# ❗ Call it after the Rust cache restore and the Rust test scope: rust-cache hashes this manifest into its
# key, and the scope would read the edit as a change.
set -euo pipefail

manifest=apps/desktop/src-tauri/Cargo.toml
executable=apps/desktop/src-tauri/src/main.rs

if [ -z "${CI:-}" ]; then
  echo "This edits $manifest, so it only runs in CI." >&2
  exit 1
fi
if [ "$#" -eq 0 ]; then
  echo "usage: leave-out-app-targets.sh Cmdr|cmdr_lib|examples..." >&2
  exit 2
fi

# Puts a line right below the target's (or the package's) `name`, once.
set_below_name() {
  local name="$1" line="$2"
  below() { grep -A1 "^name = \"$name\"\$" "$manifest" | tail -1; }
  if [ "$(below)" != "$line" ]; then sed -i "s/^name = \"$name\"\$/&\n$line/" "$manifest"; fi
  if [ "$(below)" != "$line" ]; then
    echo "::error::Couldn't put \`$line\` below \`name = \"$name\"\` in $manifest." >&2
    exit 1
  fi
}

# A test in the executable would stop running wherever this script leaves it out, with every lane green.
refuse_tests_in_executable() {
  local found status=0
  found="$(grep -nE '#!?\[.*\btest\b|^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?mod[[:space:]]|include!' "$executable")" || status=$?
  if [ "$status" -eq 1 ]; then return; fi
  echo "::error::$executable has to stay without tests and modules, since CI leaves the executable's test build out. Move this into the library: ${found:-unreadable file}" >&2
  exit 1
}

for target in "$@"; do
  case "$target" in
    Cmdr)
      refuse_tests_in_executable
      set_below_name "$target" "test = false"
      ;;
    cmdr_lib) set_below_name "$target" "test = false" ;;
    examples) set_below_name cmdr "autoexamples = false" ;;
    *)
      echo "::error::leave-out-app-targets.sh knows no target \"$target\"." >&2
      exit 2
      ;;
  esac
done
