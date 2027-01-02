#!/bin/bash
# Rebuilds the NSIS fixtures `nsis_test.go` vets, with `makensis` (NSIS 3; `brew install makensis`
# on a Mac): a good installer of 0.70.0, one packing an app of another version, one whose
# uninstall entry names another publisher, and one without the third-party notices. Plus the Windows-on dry run's installer
# (`scripts/release-assets/pipeline_windowson_test.go`): v0.61.0 by the publisher `tauri.windows.conf.json` names, so
# re-run this when that changes. Run it from anywhere; it writes beside itself.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app() { # app <version> <publisher> <out>, an absolute path (makensis resolves paths from the script's folder)
  makensis -V2 -DVERSION="$1" -DPUBLISHER="$2" -DOUT="$3" payload.nsi > /dev/null
}
echo "Test notices" > "$work/notices.md"
installer() { # installer <version> <publisher> <payload> <out> [no-notices]
  local notices=(-DNOTICES="$work/notices.md")
  [ "${5:-}" != no-notices ] || notices=()
  makensis -V2 ${notices[@]+"${notices[@]}"} -DPRODUCTNAME=Cmdr -DVERSION="$1" -DPUBLISHER="$2" -DPAYLOAD="$3" -DOUT="$PWD/$4" installer.nsi > /dev/null
}

app 0.70.0 "Test Publisher AB" "$work/Cmdr.exe"
mkdir -p "$work/old" && app 0.69.0 "Test Publisher AB" "$work/old/Cmdr.exe"
installer 0.70.0 "Test Publisher AB" "$work/Cmdr.exe" good-0.70.0-setup.exe
installer 0.70.0 "Test Publisher AB" "$work/old/Cmdr.exe" stale-app-0.70.0-setup.exe
installer 0.70.0 "Other Publisher AB" "$work/Cmdr.exe" other-publisher-0.70.0-setup.exe
installer 0.70.0 "Test Publisher AB" "$work/Cmdr.exe" no-notices-0.70.0-setup.exe no-notices

publisher=$(jq -r .bundle.publisher ../../../../apps/desktop/src-tauri/tauri.windows.conf.json)
mkdir -p "$work/dryrun" && app 0.61.0 "$publisher" "$work/dryrun/Cmdr.exe"
installer 0.61.0 "$publisher" "$work/dryrun/Cmdr.exe" dryrun-0.61.0-setup.exe
ls -l ./*.exe
