# Linux E2E Docker infrastructure details

`CLAUDE.md` holds the must-knows. This file holds the build-caching mechanics, the SMB networking detail, the full
webkit2gtk caret investigation, the Playwright-on-26.04 workaround detail, and the Ubuntu test VM playbook.

## Scope: one app per container, no per-instance fixture isolation

Each container runs one app and one Playwright worker, so the per-instance fixture isolation built for parallel macOS
shards (`/tmp/cmdr-e2e-fixtures-<instance>-<ts>/` plus a hardlink cache at `/tmp/cmdr-e2e-fixtures-cache/`) is out of
scope. `e2e-linux.sh` calls `createFixtures()` without an instance ID, falling back to the legacy shared
`/tmp/cmdr-e2e-<ts>/` root with no cache. The 170 MB regen cost is paid once per run and is dominated by container
startup; the bookkeeping for one app isn't worth it. CI's four slices (§ CI: build once, test in four slices) each run
in a container of their own on a runner of their own, so they share nothing either (the MTP fixture root included).

## A second launch: Windows' in-page right-click menus

After the suite, shard 1's container stops the app and launches it again with `CMDR_E2E_CONTEXT_MENUS=inPage`, then runs
`--grep @in-page-menus` against it (`in-page-context-menus.spec.ts`, which skips itself on the first launch). It's how
Windows' in-page right-click menus run on a lane whose OS keeps native ones: the override moves `contextMenus` alone,
and only a `playwright-e2e` build reads it (`src/lib/context-menu/DETAILS.md` § Running them off Windows). A grep that
doesn't name `in-page` skips it. Its JSON report goes beside the suite's as `<report>-in-page-menus.json`, bind-mounted
to the host like the suite's, so the suite's report keeps every result and the Go checker records both
(`scripts/check/checks/desktop-svelte-e2e-linux.go` `linuxE2EReportPaths`); a failure there still fails the run.

## The translator screenshots

`e2e-linux.sh --i18n-shots` builds the app like a test run does, then runs `scripts/i18n-capture.ts` in a container
instead of the suite: the Mac capture's own orchestrator, which finds its Linux half in `scripts/capture-host.ts`.
`pnpm i18n:shots:linux` is that plus the host's two steps, which need the main clone and the host's `node_modules`: copy
the pictures into the store and write the couplings. What the pictures are for, and which ones stay:
`src/lib/intl/messages/DETAILS.md` § "Another system's pictures".

- **An image of its own**, the `i18n-shots` target in `docker/Dockerfile`, over the test image: GNOME's interface font,
  color emoji, and Tesseract. ❌ Not in `Dockerfile.base`: another default font would move every layout the specs
  measure.
- **The container is the clean machine**, and `scripts/e2e-linux-i18n-shots.sh` says what each flag keeps out: a fixed
  host name, no USB devices of the host's, UTC, GNOME, a 2x display, and `CMDR_E2E_STEADY_FIXTURES=1` (the file tree at
  one path, with one date).
- **The app runs without the container's bind mounts** (`docker/launch-alone.sh`): its volume list showed `/app`,
  `/target`, and Docker's `/etc/hosts` as drives. So the app can't write into the checkout either, and its raw shots go
  through the temp folder (`stagingDir` in `i18n-capture-config.ts`).
- **What no flag can hide, the harness pins**, for these runs only (`i18n-capture-steady.ts`): the host disk's size, and
  a caret or a spinner mid-move. ❌ Don't mount a tmpfs on `/tmp` for a fixed disk size instead: the panes then sit on
  no volume the app lists, and the drive badges and the staged error pane never show.
- **Two runs write the same pictures**, byte for byte, unless the UI changed or the shutter met a pane whose folder
  sizes were still being counted (two of 40 pictures differed that way on a 4-core cloud machine, 2026-12-23). The diff
  is then a few hashes and sizes in `ocr-text.json`, and no coupling moves.
- **The webview photographs itself** (WebKitGTK's `snapshot()`, through the Playwright plugin), so nothing on the
  display, covered or not, reaches a picture, and the front-position rules of the Mac capture don't apply.

## CI: build once, test in four slices

`e2e-linux-lane.yml` splits the script's two phases across jobs. `build` runs `--build-app-only` (images plus the
`e2e-light`-profile binary, with the Cargo + target cache) and uploads the binary and its `.linux-target` marker as the
`e2e-linux-app` artifact. Four `tests` jobs download it into their target dir and run `--test-only --shard i/4`:
`--test-only` skips the cargo build and refuses to start without an executable `<triple>/e2e-light/Cmdr` there, and
`--shard` passes Playwright's `--shard` (by spec file, since the config isn't `fullyParallel`). `--no-bundle` leaves
nothing else the app needs beside the binary; the frontend is embedded. Each slice pays the base image pull, an
in-container `pnpm install`, and the fixture stacks (~2 min) for about a quarter of the ~14 min of tests (683 tests, run
51411695620, 2026-12-23).

- **The count lives in one place**: the matrix's length, which the job's name and `--shard` read as
  `strategy.job-total`. A slice more or less can't leave a part of the suite unrun.
- **A split that misses a test is red**: after a green slice, `apps/desktop/scripts/check-e2e-slices.ts` asks Playwright
  for the whole list and for every slice's (~5 s, no test starts), and fails when a test sits in no slice or in two,
  when a slice is empty (Playwright exits 0 there, verified on 1.66.1, 2026-12-24), or when the run's JSON report lacks
  one of its own. A run with `--grep` or `--repeat-each` skips it.
- **The slices are weighted**: Playwright splits by test count, in file order, and the later files' tests take longer,
  so even shares gave slices of 3.0, 2.0, 3.6, and 5.5 min (run 51481521987, 2026-12-24), hardly better than three. The
  lane's `PWTEST_SHARD_WEIGHTS` sets each slice's share. When one slice keeps ending last, lower its number. The
  variable is undocumented (read in 1.66.1's `filterForShard`), so what an update does to it matters: dropped, the
  slices are even again; another separator or a wrong count of weights is an error; and read as something else, say as
  numbers of tests, it would leave most of the suite unrun with four green slices, which is what the check above is for.

## Architecture

```
e2e-linux.sh
├─ Build Tauri binary in Docker (--profile e2e-light --features playwright-e2e,virtual-mtp,smb-e2e)
├─ start_fixture_stacks (e2e-linux-fixtures.sh, sourced)
│   ├─ Lease + probe SMB (smb-consumer-guest, -auth, -50shares, -unicode)
│   └─ Lease + probe one server each of SFTP, WebDAV, NFS, and S3 (sftp-fixture-openssh, webdav-fixture-apache,
│      nfs-fixture-knfsd, s3-fixture-versitygw)
├─ Launch E2E container on all five stacks' `_default` networks
│   ├─ entrypoint.sh: Xvfb + dbus + GVFS + optional VNC
│   ├─ e2e-linux-in-container.sh, from here down
│   ├─ Create fixtures, start Tauri app (with SMB_E2E_*_HOST/PORT env vars)
│   ├─ Wait for /tmp/tauri-playwright.sock
│   └─ Run: npx playwright test --config test/e2e-playwright/playwright.config.ts
└─ Report results
```

Files:

- `../../scripts/e2e-linux-i18n-shots.sh`: the translator capture's container run, sourced by `e2e-linux.sh`.
- `../../scripts/e2e-linux-in-container.sh`: the test run inside the container, started by `e2e-linux.sh` through the
  repo's bind mount: node_modules, the app's launch and its stack dumps, and the two Playwright runs. `e2e-linux.sh`
  sets every env var it reads.
- `../../scripts/e2e-linux-fixtures.sh`: the fixture stacks, sourced by `e2e-linux.sh`: one lease model for SMB, SFTP,
  WebDAV, NFS, and S3, the published-port probes, and the `--network` and env args the E2E container gets.
- `base-image.sh`: the base image's tag, and whether a registry holds it. `e2e-linux.sh` names the image by it, and CI
  looks it up with it.
- `docker/Dockerfile.base`: Ubuntu 26.04 system layer (Tauri prereqs, Xvfb, Rust, Node, patchelf).
- `docker/Dockerfile`: thin final layers over `cmdr-e2e-base:<hash>`: `test` (the entrypoint) and, over that,
  `i18n-shots` (the translator capture's fonts and OCR).
- `docker/entrypoint.sh`: Xvfb/dbus/GVFS/VNC setup for headless GUI.

## Build caching

### Docker images: content-addressed base + thin final layer

The image is split in two so per-run builds never re-install the slow system layer.

- **Base image** (`docker/Dockerfile.base`): apt packages (Tauri prereqs, GVFS, patchelf), Node, pnpm, Rust.
  `e2e-linux.sh` tags it `cmdr-e2e-base:<first 12 hex of sha256(Dockerfile.base)>` (plus `latest`), so invalidation is
  automatic: editing `Dockerfile.base` changes the hash, the tag is missing, and the next run rebuilds. An unchanged
  file reuses the existing image with zero build work. After building a new base, the script prunes older
  `cmdr-e2e-base` tags (~3.5 GB each).
- **Final image** (`docker/Dockerfile`): `FROM <base>` + `entrypoint.sh`. Rebuilt every run (~1 s with layer cache), so
  `entrypoint.sh` and `Dockerfile` edits propagate automatically (no `--build` needed).

Force-rebuilding the base (`pnpm test:e2e:linux:build` or `./scripts/e2e-linux.sh --build`) rebuilds with `--no-cache`.
Only needed to refresh content baked into cached layers (stale apt lists, a newer rustup or Node point release); file
edits invalidate on their own. `--build-only` builds the images and exits without running tests. The dev packages the
build needs (`libwebkit2gtk-4.1-dev`, `patchelf`, friends) are baked into the base.

### CI base image

CI runners start fresh, so the base image lives in GitHub's container registry as
`ghcr.io/<owner>/cmdr-e2e-base:<hash>`, the same content-hash tag as locally. `e2e-linux.sh` reads two env vars, and a
local run sets neither, so it behaves as above:

- `E2E_BASE_REGISTRY` (`ghcr.io/<owner>`): when the local tag is missing, pull it from there before building. A failed
  pull falls back to a local build with a warning.
- `E2E_BASE_PUSH=true`: push a freshly built base there. `--base-only` always publishes what it built, and with
  `E2E_BASE_PUSH_REF_FILE` set it writes the ref there for the caller to push instead.

`ci.yml`'s `changes` job asks the registry for the tag first (`base-image.sh lookup`: two small requests, no login). If
it's there, `desktop-e2e-linux` starts right away and `e2e-base-image` skips. Any other answer (missing, a timeout, a
refusal) runs `e2e-base-image` before the lane. That job runs `--base-only`: its own manifest lookup, and a build only
when the registry lacks the tag, after which its next step runs the `docker push` (in `ci.yml`, so OpenSSF Scorecard
reads the workflow as packaging and waives the job's `packages: write`). So the lane only ever pulls. The owner comes
from `github.repository_owner`, so a repo move needs no edit: the first run under the new owner builds and pushes there.
The old owner's package then needs a manual delete, and the new one has to be made public: the lookup is anonymous, so
on a private package `changes` warns on every land run and the lane waits for `e2e-base-image`.

- **Why a registry**: the image used to be a `docker save` tar in the Actions cache. That cache evicts its least
  recently used entries above the repo's 10 GB budget, and on a miss the test job rebuilt the base inside its own 40-min
  cap. On 2026-10-22, slow apt mirrors stretched that rebuild past 30 min and the job timed out with no test failure.
- **The build's own guards**: `Dockerfile.base` sets apt retries and a 30-s connection timeout, and the job has a 60-min
  cap.
- **Access**: the build adds an `org.opencontainers.image.source` label for the repo, which links the package to it, so
  the workflow token can pull it. Each job that touches the registry runs `docker login ghcr.io` with that token.

A PR can read only its own and `main`'s caches, and a verified `main` push skips the E2E lane, so `ci-upkeep.yml`'s
`warm-e2e-linux-cache` job rebuilds the E2E Cargo + target cache on `main` (through `e2e-linux.sh --build-app-only`:
images plus the Tauri binary, no fixtures, no tests) whenever the current key has no entry there. Without it, each new
PR's first run built cold, ~21 min against ~11 (`docs/tooling/ci.md` § Build caching).

### Volumes (cargo, target, node_modules, .svelte-kit)

One volume is global, because it's content-addressed and expensive to refill:

- `cmdr-cargo-cache` → `/root/.cargo/registry`: the downloaded crate index and `.crate` sources (NOT compiled
  artifacts). Remove to force a full crate re-download.

The other four are **per checkout**, suffixed `-<dir name>-<8 hex of the checkout's absolute path>` (so
`cmdr-target-cache-transfer-fixes-25dacb0e` for a worktree at `.claude/worktrees/transfer-fixes`):

- `cmdr-target-cache-<key>` → `/target`: the whole Linux `CARGO_TARGET_DIR`, ~4.6 GB fresh. Remove to force a full app
  recompile.
- `cmdr-root-node-modules-cache-<key>` → `/app/node_modules`: root `node_modules/`. Remove to force `pnpm install`.
- `cmdr-desktop-node-modules-cache-<key>` → `/app/apps/desktop/node_modules`: same for the desktop package.
- `cmdr-desktop-sveltekit-cache-<key>` → `/app/apps/desktop/.svelte-kit`: the frontend build state, including the
  container-private adapter output (`CMDR_FRONTEND_BUILD_DIR`).

`./scripts/e2e-linux.sh --clean` drops exactly this checkout's four; it leaves the shared registry and every other
checkout alone.

**Why they're keyed, and what it costs.** All four hold state built from the sources bind-mounted at `/app`, and `/app`
is whichever clone or worktree launched the script. Under one shared set the container paths are identical across
checkouts, so cargo compares your source mtimes against an rlib another worktree built, calls it fresh, and links a
`cmdr-fs` from someone else's branch. The tell is a build failure naming API your branch legitimately has
(`no volume_busy_for_user in volume::host::activity`) with `Compiling cmdr` as the ONLY compile line. `node_modules` and
`.svelte-kit` are the same class of state, and two checkouts running at once would race inside them. Keying on the path
rather than the branch is deliberate: the bind mount is what the cache belongs to, so a branch rename or a second
worktree on the same branch doesn't move a cache.

**What the split costs, measured** (M4 Max, 2026-09-02, `pnpm check desktop-e2e-linux` wall clock; the shared cargo
registry was warm throughout, and the 320-test run dominates every number): 8m55s on a cold target volume, 8m15s with
one Rust file edited, 7m13s with nothing to rebuild. So a new checkout pays about **1m40s once**, not a fresh
workspace's worth of compiling, and a fresh volume weighs ~4.6 GB. Worth knowing before optimizing this: the single
shared volume it replaced had drifted to 17.4 GB of artifacts from branches long gone, so per-checkout volumes plus the
reaper below use LESS disk in practice, not more.

**Stale volumes reap themselves.** The script labels the four with `com.cmdr.e2e-linux-cache=1` and
`com.cmdr.e2e-linux-checkout=<abs path>`, and every run removes labelled volumes whose checkout path is gone from disk;
in-use volumes refuse removal, so a concurrent run is safe. Labelling happens BEFORE any `docker run -v`, which matters:
`-v` also creates a missing volume but without labels, and `docker volume create` won't add labels to a volume that
already exists (verified on Docker 29.4.0, 2026-09-02), so a volume born from `-v` would be invisible to the reaper
forever.

The Rust Linux check lanes (`clippy-linux`, `rust-tests-linux`) key and label their target volume the same way, so this
reaper collects theirs too: `scripts/check/checks/DETAILS.md` § "The Linux Docker lanes share an image and a build
cache".

`CARGO_VOLUME`, `TARGET_VOLUME`, `ROOT_NODE_MODULES_VOLUME`, `DESKTOP_NODE_MODULES_VOLUME`, and
`DESKTOP_SVELTEKIT_VOLUME` each override the name. An override is taken verbatim: no suffix, no label, no reaping. CI
sets the first two to host bind-mount paths (`/tmp/cmdr-docker-cache/...`) so `actions/cache` can persist them (it can't
cache Docker named volumes), and a CI runner has one checkout anyway.

### The `e2e-light` cargo profile

The binary builds with `--profile e2e-light` (root `Cargo.toml`), shared with the Windows smoke: `release` with our own
crates at `opt-level = 1` and no LTO, dependencies still at `opt-level = 3`, and `debug-assertions` and
`overflow-checks` pinned to release's values. It lands at `/target/<triple>/e2e-light/Cmdr`. This build gates every land
and nothing ships it, so build time wins over the app's speed. On one runner with warm dependencies, cargo took 285 s
against 488 on `e2e` (EPYC 9V45, run 51027457750, 2026-12-22). The tests don't notice: Playwright's time in three slices
was 5.3, 3.3, and 5.4 min there, against 4.5–5.2, 3.1–3.4, and 5.4–6.4 on `e2e` (runs 50950696152 and 50973566967), with
the same tests passing and the same one flaky.

❌ Not `opt-level = 0`: unoptimized frames overflow the app's stack on Windows (the profile's comment has the runs). The
macOS Playwright build stays on `e2e`, its base, and adds `CARGO_INCREMENTAL=1`; this one stays non-incremental, because
its `target/` is a CI cache entry that incremental state would bloat toward GitHub's 10 GB repo cap
(`scripts/check/checks/DETAILS.md` § "The Playwright lane's binary is fingerprinted").

## SMB E2E networking

The E2E container joins the `smb-consumer_default` Docker network so it can reach the four SMB containers by name on
:445: `smb-consumer-guest` (no-auth public share), `smb-consumer-auth` (testuser/testpass), `smb-consumer-50shares` (a
server exposing 50 shares, for share-list scale), and `smb-consumer-unicode` (shares with CJK, emoji, and accented
names). They come from smb2's consumer test harness; `e2e-linux.sh` starts exactly this set (via
`smb-servers/start.sh e2e`) and passes per-container env vars (`SMB_E2E_GUEST_HOST` / `_PORT`, plus the `AUTH` /
`50SHARES` / `UNICODE` equivalents) to the Tauri app, which `virtual_smb_hosts.rs` reads to inject the correct
addresses. On macOS (local dev) the app dials the published host ports instead, cmdr's 11480+ range (guest 11480, auth
11481, 50shares 11483, unicode 11484), which the lease helper pins (`stacklease.SMB` in
`scripts/check/stacklease/registry.go`).

The Docker image includes `smbclient` (for the `smb_smbclient.rs` fallback), `cifs-utils`, and GVFS packages (`gvfs`,
`gvfs-backends`, `gvfs-daemons`, `gvfs-fuse`). The entrypoint starts `gvfsd` so `gio mount` works for user-space SMB
mounting (what Cmdr's `mount_linux.rs` uses). Pre-mounting via `gio mount` produces the same GVFS paths the app expects
(`/run/user/<uid>/gvfs/smb-share:server=<host>,share=<share>`). The container runs `--privileged` because Docker's
default seccomp blocks the `mount` syscall even with `CAP_SYS_ADMIN`, and GVFS-FUSE needs `/dev/fuse`.

The SMB probe (`probe_smb_ports`) runs per-service TCP probes on :445 on both fresh-start and already-running paths,
because Docker reporting a container as `running` only means it's alive (smbd can be hung, OOM-killed, or still
initialising). A previous version trusted the running-check and skipped the probe, producing
`Cannot reach smb-consumer-X` failures whenever a stale stack from a prior run was unhealthy. The final probe (30 s
deadline) emits `SMB e2e stack ready: all 4 containers accepting TCP on :445`. A post-flight probe (after tests,
`set +e`-wrapped so it can't mask the test exit code) emits either
`SMB post-flight: all 4 containers still accepting TCP on :445` or
`...at least one container is no longer accepting TCP, likely died mid-run` plus per-service compose state. Both banners
are hoisted to the top of the failing-test summary (prefixed `[SMB]`): pre-OK + post-FAIL localises to "died mid-run",
both OK to Cmdr-side SMB code, both FAIL to infra / Docker networking.

## Server E2E networking

The server specs (`../e2e-playwright/DETAILS.md` § "Real SFTP and WebDAV servers") dial the stock SFTP server and the
Basic-auth WebDAV server, the only service in each stack's `e2e` mode, and `remote-edit-places.spec.ts` also dials the
NFS and VersityGW ones of their `minimal` modes. `e2e-linux-fixtures.sh::start_server_stacks` leases each stack with
holder `$$` (the fixture's own `start.sh` is the fallback when the Go helper can't run), probes the published port on
the host, and checks the stack's network exists. `e2e-linux.sh`'s `cleanup()` releases every lease through
`release_fixture_leases`; a stack downs only at its last holder.

The container joins every stack's `_default` network next to SMB's, with one `--network` flag per network on the same
`docker run` (Docker 25+, API 1.44). Inside, compose's service name is the host: `SFTP_E2E_HOST=sftp-fixture-openssh`,
`SFTP_E2E_PORT=22`, `WEBDAV_E2E_HOST=webdav-fixture-apache`, `WEBDAV_E2E_PORT=80`, read by
`../e2e-shared/server-fixtures.ts` for both what the sheet is told and the side door. The side door needs `ssh` and
`curl` in the image, and `Dockerfile.base` names both (`openssh-client`, `curl`). NFS and S3 have their own pair
(`NFS_E2E_*`, `S3_E2E_*`, `../e2e-shared/place-fixtures.ts`). ❗ The NFS server is the Docker host's kernel module, so a
Linux host runs `sudo modprobe nfsd` first (the CI lane does).

## App thread stacks on a failed or runaway run

`dump_app_stacks` (in `../../scripts/e2e-linux-in-container.sh`) runs
`gdb -p <app pid> -batch -ex "thread apply all bt"` into `/e2e-stacks`, a bind mount of the host's
`CMDR_E2E_STACK_DUMP_DIR` (default `/tmp/cmdr-e2e-stacks`, emptied at the start of each run). It fires twice at most:

- `app-stacks-after-failure.txt`: Playwright exited non-zero. The app is still alive then, so a hang that failed tests
  is still in place to read.
- `app-stacks-still-running.txt`: the tests have run `E2E_STACK_DUMP_AFTER_SECS` (default 900, against about 4 min in a
  green CI slice and 14 for the whole suite) AND a test has already failed its last attempt. The job's 40-min timeout
  kills the step before any on-failure hook runs, so a runaway needs a dump taken from inside. ⚠️ The second condition
  is what keeps the dump harmless: gdb stops every app thread while it reads them, which could push a test in flight
  past its timeout, so it only attaches to a run that's already lost. A slow run that's still passing is never paused.
  The gate greps the Playwright output (teed to `/tmp/playwright-progress.log` in the container) for the list reporter's
  final-failure line, a cross plus `(retry #1)`, which assumes `retries: 1` in `playwright.config.ts`.

CI uploads the folder as the `e2e-app-stacks` artifact on failure. Why it's permanent: the drive index hang (GitHub
issue #564) struck one run in two to seven and logged nothing at INFO, so only a dump already in place catches the next
hang. The container runs with `--cap-add SYS_PTRACE`: the runner kernel's Yama policy lets only an ancestor, or a holder
of that capability, attach, and gdb is the app's sibling. `gdb` comes from `Dockerfile.base`. The `e2e` profile keeps
the symbol table, so frames carry function names.

## webkit2gtk caret bug (why the base is `ubuntu:26.04`)

webkit2gtk 2.50.4 (ships with Ubuntu 24.04) returns `startOffset: 0` from `document.caretRangeFromPoint(x, y)` for ALL
x-coordinates inside text whose ancestor chain has `user-select: none`. It's what put this base image on 26.04:
`viewer.spec.ts` "drag within viewport selects the dragged range" got an empty selection, `runCopy()` returned
`{ kind: 'empty' }`, no toast appeared, the test timed out.

The production caret path doesn't touch that API. `routes/viewer/viewer-pointer.ts` hit-tests the rendered rows and
binary-searches `Range.getClientRects()` boxes; the reasoning is in `apps/desktop/src/routes/viewer/DETAILS.md` §
"Pointer → caret". So this bug alone doesn't decide the base image any more, and the pin is a plain "26.04 is what the
suite is green on". ❌ Still don't move it casually: the rest of the stack (Playwright's platform-registry workarounds
below, the apt package set) is tuned to 26.04, and only a full suite run can tell you an older base is fine.

How we know it's this: probed at x = 25, 35, 50, 75, 200, 500 on `.line-text` (`user-select: none`); all return offset 0
on 2.50.4, but offset 1, 4, 7, 25, 68 (monotonic per-character) on 2.52.3 on the same Xvfb display server. Control:
probing the status-bar text (`user-select: text`) returns sensible offsets even on 2.50.4. So it's a `user-select: none`

- webkit2gtk 2.50.4 interaction, not Xvfb itself. Ruled out: `WEBKIT_DISABLE_COMPOSITING_MODE=1`,
  `WEBKIT_DISABLE_DMABUF_RENDERER=1`, `WEBKIT_SKIA_ENABLE_CPU_RENDERING=1` (none help); fonts (DejaVu Sans Mono present
  in both); GDK backend (Xwayland and Xvfb both work with 2.52.3). Real Linux users (Wayland or X11 with a real display
  server) were never affected, only the synthetic-pointer-event test path.

Kept because it's cheap evidence: if a future caret regression shows up only on Linux, this probe (offsets on
`user-select: none` text vs. the `user-select: text` status bar) is how you tell a webview bug from ours.

## No Playwright browser in the image

The container installs no Playwright browser. Upstream `tauriPage` destructures Playwright's `page` to serve its browser
mode, and Playwright sets up every fixture a fixture names, so each worker used to launch a headless Chromium that Tauri
mode never touches. Without one, every test failed at setup with `browserType.launch: Executable doesn't exist`.
`createTauriTest({ mode: 'tauri' })` in `../e2e-playwright/fixtures.ts` defines the fixture without `page`, so nothing
launches (verified with Playwright 1.65.1 and `PLAYWRIGHT_BROWSERS_PATH=/nonexistent`: pinned passes, unpinned fails,
2026-11-18).

- **The `mode` option is our pnpm patch** (`patches/@srsholmes__tauri-playwright@0.4.1.patch`, wired in
  `pnpm-workspace.yaml`), offered upstream as `srsholmes/tauri-playwright` branch `vdavid:fix/tauri-mode-skip-chromium`.
  On a tauri-playwright bump: if the new version has `mode`, drop the patch; if not, re-apply it, or every test fails at
  setup again. The same patch adds `mcpTcpPort` (Tauri mode over loopback TCP, for Windows:
  `../e2e-playwright/DETAILS.md` § "The Windows arm"); keep it too until upstream has an equivalent.
- **The patch also serializes `PluginClient.send`.** The wire has no request ids (one reply line per command, in order),
  so an un-awaited command (a fire-and-forget `evaluate`) used to leave its reply for the NEXT command's waiter,
  shifting every later reply by one (macOS: the leak guard read `leaked.join is not a function`). Now one command is in
  flight at a time. Regression test: `../e2e-playwright/plugin-client-replies.test.ts`. Drop it only once upstream
  matches replies by id.
- **Why it mattered beyond the download**: Ubuntu 26.04 is newer than Playwright's platform registry, so installing
  Chromium took a `PLAYWRIGHT_HOST_PLATFORM_OVERRIDE` arch tag plus a hand-synced list of Chromium runtime libs (since
  `--with-deps` refuses 26.04), both re-checked on every Playwright bump. A Playwright bump now touches nothing here.

## Ubuntu test VM (faster than CI roundtrips)

David runs a UTM-Apple-Virtualization Ubuntu VM that mounts the repo via VirtioFS. File edits on the Mac side are
visible inside the VM immediately, so iterating on Linux-only test code (the Linux arm of `system_look`,
`volume::mtp_linux`, GVFS / D-Bus paths) is much faster than pushing to CI. Setup is in `CONTRIBUTING.md` § "Linux
testing (Ubuntu VM)". The host is on DHCP, so the IP rotates; ask the user, or run
`ip -4 addr show enp0s1 | awk '/inet /{print $2}'` inside the VM. User is `veszelovszki`; SSH is key-based.

Iterate loop from the Mac:

```bash
VM=10.139.81.203                    # replace with current IP
ssh veszelovszki@$VM 'bash -lc "cd ~/cmdr/apps/desktop/src-tauri && cargo nextest run --no-fail-fast <test-name>"'
```

The repo is bind-mounted at `~/cmdr` (= `/mnt/cmdr/cmdr`). `target/` and `node_modules/` are intentionally on the VM's
local disk, not VirtioFS (virtiofs is slow for the millions of small files cargo and pnpm produce). That local disk is
small (62 GB), so on `No space left on device`:

```bash
ssh veszelovszki@$VM 'df -h /mnt/cmdr/cmdr/target'                  # check usage
ssh veszelovszki@$VM 'rm -rf /mnt/cmdr/cmdr/target/release \
                            /mnt/cmdr/cmdr/target/debug/incremental \
                            /mnt/cmdr/cmdr/target/debug/Cmdr'      # free 10 GB in seconds
```

A full `cargo clean` works but loses all dep artifacts (next build pays ~10 min on aarch64). Prefer the targeted
cleanup.

Gotchas:

- On first SSH after the VM reboots, `rustup` may re-sync the toolchain (~1 min) before `cargo` returns. Wrap the first
  test invocation in a high timeout.
- The VM has a half-configured D-Bus (session-bus socket present, daemon serving), exactly the shape that broke
  `read_accent_color_returns_valid_hex` in CI for 4 days. Linux unit tests with bounded probes can exercise the live
  D-Bus path here, in addition to Docker (where the bus is absent entirely). That dual coverage is the reason to keep
  the VM for unit tests, not just E2E.
