package checks

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"cmdr/scripts/check/filelock"
	"cmdr/scripts/check/targetsweep"
)

// The Linux lanes' target volume moves between the main clone and its worktrees in two
// directions:
//
//   - Seed: a worktree's first Linux lane run copies the main clone's volume in
//     (`seedLinuxTargetVolume`, from `ensureLinuxVolumes`), so it finds every third-party
//     crate fresh. A worktree that never runs a Linux lane never gets a volume.
//   - Promote: a worktree merged into `main` hands its volume back as the main clone's
//     (`scripts/check/linux-cache/`, run by the `pre-remove` worktree hook).
//
// Both copy with `copyLinuxTargetVolume`. Mechanism, races, and measurements:
// `DETAILS.md` § "The Linux Docker lanes share an image and a build cache".

// Exit codes of `linuxCopyScript`, so the caller reads the outcome from a code rather
// than from the script's wording.
const (
	// LinuxCopyExitBusy: a cargo build held a lock on one side past the wait, so the copy
	// didn't start.
	LinuxCopyExitBusy = 75
	// LinuxCopyExitNoReflink: the copy-on-write clone failed (not btrfs, or out of space).
	LinuxCopyExitNoReflink = 76
)

// linuxCopyScript copies `/from` into `/to` inside a container, holding every cargo lock
// on both sides (each profile dir's, the cross targets' `<triple>/debug/` included) so no
// build writes either tree mid-copy (flock holds across containers: one VM kernel). A lock
// still busy after `$LOCK_WAIT` seconds exits `LinuxCopyExitBusy` (0 means don't wait).
//
// The copy lands in `/to/.incoming` first. A seed then drops every fingerprint written
// after `$SEED_CUTOFF` (§ "A late seed can't trust newer fingerprints" in `DETAILS.md`).
// The mark-and-sweep (`target-sweep`, mounted at `/sweep` when it built) then deletes what
// no Linux lane needs from that copy, still under the locks, so neither volume ever holds
// a half-swept tree a build could see. Each top-level entry then swaps into place with
// `mv --exchange` (one `renameat2(RENAME_EXCHANGE)`), so an interrupted run leaves either
// the old tree or the new one at every path, never a half-copied `debug/`: cargo trusts
// any rlib it finds next to a matching fingerprint. Top-level entries the swept copy
// doesn't have go too, so the result is exactly the swept copy. A leftover `.incoming`
// from a killed run is ignored by cargo and cleared by the next handoff.
//
// On success the script's only output is the sweep's summary line.
var linuxCopyScript = fmt.Sprintf(`set -uo pipefail
shopt -s nullglob dotglob
for lock in /from/*/.cargo*lock /from/*/*/.cargo*lock /to/*/.cargo*lock /to/*/*/.cargo*lock; do
  exec {fd}<"$lock" || exit 1
  flock -w "$LOCK_WAIT" "$fd" || { echo "a build holds $lock"; exit %[1]d; }
done
rm -rf /to/.incoming && mkdir /to/.incoming || exit 1
for entry in /from/*; do
  name=${entry##*/}
  [ "$name" = .incoming ] && continue
  cp -a --reflink=always "$entry" /to/.incoming/ || { rm -rf /to/.incoming; exit %[2]d; }
done
INCOMING=/to/.incoming
%[3]s# A sweep that stops early still leaves a tree cargo can use (every deletion is safe on
# its own), so the handoff goes ahead whatever it exits.
if [ -x /sweep/target-sweep ]; then
  /sweep/target-sweep /to/.incoming "$SWEEP_MODE" || true
fi
keep=" .incoming "
for entry in /to/.incoming/*; do
  name=${entry##*/}
  keep="$keep$name "
  if [ -e "/to/$name" ]; then
    mv -T --exchange "$entry" "/to/$name" || exit 1
  else
    mv -T "$entry" "/to/$name" || exit 1
  fi
done
for entry in /to/*; do
  case "$keep" in *" ${entry##*/} "*) ;; *) rm -rf "$entry" ;; esac
done
rm -rf /to/.incoming
`, LinuxCopyExitBusy, LinuxCopyExitNoReflink, seedCutoffScript)

// seedCutoffScript drops from `$INCOMING` (a target dir) every fingerprint holding a file
// written after `$SEED_CUTOFF` (Unix seconds; unset or empty: nothing to do), in both
// cargo layouts (`<profile>/.fingerprint/<unit>/`, and cargo 1.100's
// `<profile>/build/<package>/<hash>/fingerprint/`), for every profile dir, a cross
// target's `<triple>/debug/` included. A profile dir is one holding a `.cargo-lock`. A
// missing fingerprint is one cargo rebuilds; the unit's outputs it overwrites.
const seedCutoffScript = `if [ -n "${SEED_CUTOFF:-}" ]; then
  ref=$(mktemp) && stale=$(mktemp) || exit 1
  touch -d "@$SEED_CUTOFF" "$ref" || exit 1
  for lock in "$INCOMING"/*/.cargo-lock "$INCOMING"/*/*/.cargo-lock; do
    p=${lock%/.cargo-lock}
    [ -d "$p/.fingerprint" ] && find "$p/.fingerprint" -mindepth 2 -maxdepth 2 -newer "$ref" -printf '%h\0' >>"$stale"
    [ -d "$p/build" ] && find "$p/build" -mindepth 4 -maxdepth 4 -path "$p/build/*/*/fingerprint/*" -newer "$ref" -printf '%h\0' >>"$stale"
  done
  sort -zu "$stale" | xargs -0r rm -rf || exit 1
  rm -f "$ref" "$stale"
fi
`

// linuxCopyTimeout bounds the copy container past its lock wait. A reflink copy plus its
// sweep takes a few seconds (3.5 s for a 111 GiB source, 2026-11-12); anything near this
// is a wedged daemon.
const linuxCopyTimeout = 2 * time.Minute

// LinuxCopy is one handoff copy's parameters.
type LinuxCopy struct {
	Image, From, To string
	Mode            targetsweep.Mode
	// LockWait is how long to wait for a busy cargo lock; zero fails at once, which is
	// what a worktree hook wants (it must never stall teardown).
	LockWait time.Duration
	// SeedCutoff, when set, drops every fingerprint in the copy written after it.
	SeedCutoff time.Time
	// SweeperDir holds a built `target-sweep` (`BuildTargetSweeper`); empty skips the sweep.
	SweeperDir string
}

// CopyLinuxTargetVolume runs `linuxCopyScript` and returns its exit code (-1 when the
// container never ran it) with its output.
func CopyLinuxTargetVolume(c LinuxCopy) (int, string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), linuxCopyTimeout+c.LockWait)
	defer cancel()
	args := []string{"run", "--rm", "-v", c.From + ":/from:ro", "-v", c.To + ":/to",
		"-e", "SWEEP_MODE=" + string(c.Mode),
		"-e", fmt.Sprintf("LOCK_WAIT=%d", int(c.LockWait.Seconds())),
	}
	if !c.SeedCutoff.IsZero() {
		args = append(args, "-e", "SEED_CUTOFF="+seedCutoffArg(c.SeedCutoff))
	}
	if c.SweeperDir != "" {
		args = append(args, "-v", c.SweeperDir+":/sweep:ro")
	}
	cmd := exec.CommandContext(ctx, "docker", append(args, c.Image, "bash", "-c", linuxCopyScript)...)
	out, err := RunCommand(cmd, true)
	var exitErr *exec.ExitError
	if errors.As(err, &exitErr) {
		return exitErr.ExitCode(), out, nil
	}
	if err != nil {
		return -1, out, err
	}
	return 0, out, nil
}

// seedCutoffArg formats the cutoff for GNU `touch -d @<seconds>`, one second early:
// `find -newer` is strictly newer, and a fingerprint stamped in the checkout's own second
// may still predate a source file cargo would compare it with.
func seedCutoffArg(t time.Time) string {
	return fmt.Sprintf("%d", t.Add(-time.Second).Unix())
}

// LinuxCopyFailure words a copy that went wrong in one line.
func LinuxCopyFailure(code int, out string, err error) error {
	out = strings.TrimSpace(out)
	if err != nil {
		return fmt.Errorf("the Linux cache copy didn't run: %w: %s", err, out)
	}
	if code == LinuxCopyExitNoReflink {
		return fmt.Errorf("the Linux cache copy-on-write clone didn't work (not btrfs, or out of space?): %s", out)
	}
	return fmt.Errorf("the Linux cache copy exited %d: %s", code, out)
}

// seedLockWait is how long a lane's seed waits for a build in the main clone's volume (or
// another handoff) to let go: a seeded first run saves about half a cold one, so a short
// wait pays.
const seedLockWait = time.Minute

// seedLinuxTargetVolume gives a linked worktree, on its first Linux lane run, a copy of
// the main clone's target volume for the same toolchain channel, created with the reapers'
// labels. The caller holds `lockLinuxTargetVolume` and has seen the volume missing. It
// never fails the lane: it returns the note the lane's message carries (empty when there
// was nothing to seed from, as in the main clone itself), and leaves the volume absent
// when it didn't seed, so the caller creates it empty.
func seedLinuxTargetVolume(rootDir, image, channel string) string {
	mainRoot, ok := mainCloneOf(rootDir)
	if !ok {
		return ""
	}
	to := LinuxTargetVolume(rootDir, channel)
	from := LinuxTargetVolume(mainRoot, channel)
	if !LinuxVolumeExists(from) {
		return ""
	}
	cutoff, err := checkoutTime(rootDir)
	if err != nil {
		return "Linux cache starts cold: " + err.Error()
	}
	if err := CreateLinuxTargetVolume(rootDir, to); err != nil {
		return "Linux cache starts cold: " + err.Error()
	}

	start := time.Now()
	sweeperDir, _ := BuildTargetSweeper(mainRoot)
	defer func() {
		if sweeperDir != "" {
			_ = os.RemoveAll(sweeperDir)
		}
	}()
	code, out, err := CopyLinuxTargetVolume(LinuxCopy{
		Image: image, From: from, To: to, Mode: targetsweep.ModeSeed,
		LockWait: seedLockWait, SeedCutoff: cutoff, SweeperDir: sweeperDir,
	})
	if err != nil || code != 0 {
		// The volume is ours and brand new, and the caller holds the seed lock, so nothing
		// can have mounted it yet: drop it rather than hand over a partial one.
		_, _ = RunCommand(exec.Command("docker", "volume", "rm", to), true)
		if code == LinuxCopyExitBusy {
			return "Linux cache starts cold: a build kept the main clone's cache busy"
		}
		return "Linux cache starts cold: " + LinuxCopyFailure(code, out, err).Error()
	}
	return fmt.Sprintf("seeded the Linux cache from the main clone's in %s", time.Since(start).Round(100*time.Millisecond))
}

// mainCloneOf finds the main clone of a linked worktree: the dir holding the repo's common
// git dir. False for the main clone itself, or for a layout it can't read.
func mainCloneOf(rootDir string) (string, bool) {
	dirs := linkedGitDirs(rootDir)
	if len(dirs) == 0 || filepath.Base(dirs[0]) != ".git" {
		return "", false
	}
	return filepath.Dir(dirs[0]), true
}

// checkoutTime is when the worktree's files were written: its `.git` file's mtime, which
// `git worktree add` writes just before it checks the tree out, and nothing rewrites
// short of `git worktree repair`. Every tracked file the worktree hasn't touched since
// carries an mtime at or after it.
func checkoutTime(rootDir string) (time.Time, error) {
	info, err := os.Stat(filepath.Join(rootDir, ".git"))
	if err != nil {
		return time.Time{}, err
	}
	return info.ModTime(), nil
}

// lockLinuxTargetVolume serializes the "exists? else seed" step across runs on this host
// (two `pnpm check` runs in one worktree), so a run never builds into a volume another
// run is still seeding. Held for seconds; the returned func releases it.
func lockLinuxTargetVolume(volume string) (func(), error) {
	f, err := os.OpenFile(filepath.Join(os.TempDir(), "cmdr-linux-volume-"+volume+".lock"), os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	if err := filelock.Lock(f); err != nil {
		_ = f.Close()
		return nil, err
	}
	return func() {
		_ = filelock.Unlock(f)
		_ = f.Close()
	}, nil
}

// LinuxVolumeExists reports whether a Docker volume exists.
func LinuxVolumeExists(name string) bool {
	return dockerSucceeds("volume", "inspect", name)
}

// sweeperBuildTimeout bounds the cross-build. Warm, it takes about a second; the first
// one on a machine also compiles the standard library for Linux.
const sweeperBuildTimeout = 90 * time.Second

// BuildTargetSweeper cross-builds `target-sweep` from `checkoutRoot` for the Docker VM's
// architecture into a new temp dir, which the caller removes. The sweep runs INSIDE the
// copy container, under its locks, so it's a Linux binary; its logic is `targetsweep`,
// unit-tested on the host. It never fails a handoff: on "" the note says why, and the copy
// goes ahead unswept.
func BuildTargetSweeper(checkoutRoot string) (dir, note string) {
	arch, ok := dockerGOARCH()
	if !ok {
		return "", "didn't sweep the Linux cache: Docker's architecture isn't one the sweep builds for"
	}
	dir, err := os.MkdirTemp("", "cmdr-target-sweep-")
	if err != nil {
		return "", fmt.Sprintf("didn't sweep the Linux cache: %v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), sweeperBuildTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, "go", "build", "-o", filepath.Join(dir, "target-sweep"), "./target-sweep")
	cmd.Dir = filepath.Join(checkoutRoot, "scripts", "check")
	cmd.Env = append(os.Environ(), "GOOS=linux", "GOARCH="+arch, "CGO_ENABLED=0")
	if out, err := RunCommand(cmd, true); err != nil {
		_ = os.RemoveAll(dir)
		return "", fmt.Sprintf("didn't sweep the Linux cache: building the sweep didn't work: %v: %s", err, strings.TrimSpace(out))
	}
	return dir, ""
}

// dockerGOARCH maps the Docker VM's architecture to Go's name for it.
func dockerGOARCH() (string, bool) {
	out, err := RunCommand(exec.Command("docker", "info", "--format", "{{.Architecture}}"), true)
	if err != nil {
		return "", false
	}
	return goarchFor(strings.TrimSpace(out))
}

func goarchFor(dockerArch string) (string, bool) {
	switch dockerArch {
	case "aarch64", "arm64":
		return "arm64", true
	case "x86_64", "amd64":
		return "amd64", true
	}
	return "", false
}
