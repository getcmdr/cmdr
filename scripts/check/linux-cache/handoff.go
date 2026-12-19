package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"cmdr/scripts/check/checks"
	"cmdr/scripts/check/targetsweep"
)

// promote is the handoff's main-clone direction: a worktree merged into `main` hands its
// Linux target volume back as the main clone's, since after the fast-forward its tree IS
// main's tree. The other direction, the seed, runs in the lanes themselves on a worktree's
// first Linux run (`checks.seedLinuxTargetVolume`). The copy, the volume names, labels,
// and stale-channel sweep are the lanes' own (`checks/desktop-rust-linux-cache-handoff.go`,
// `checks/desktop-rust-linux-container.go`), so the two can't disagree on a key.
// Mechanism, races, and measurements: `checks/DETAILS.md` § "The Linux Docker lanes share
// an image and a build cache".

// promote hands a merged worktree's Linux target volume to the main clone, replacing the
// main clone's volume's contents and dropping its volumes of other toolchain channels. It
// does nothing unless the worktree is merged (`mergedIntoMain`). It copies rather than
// moves, so the worktree keeps its volume until its own teardown reaps it, and a teardown
// that then refuses leaves nothing broken.
func promote(worktreeRoot, mainRoot string, dryRun bool) (string, error) {
	channel, ok := toolchainChannel(worktreeRoot)
	if !ok {
		return "", nil
	}
	from := checks.LinuxTargetVolume(worktreeRoot, channel)
	to := checks.LinuxTargetVolume(mainRoot, channel)

	if reason, down := checks.DockerDownReason(); down {
		return "no Linux cache promoted: " + reason, nil
	}
	if !checks.LinuxVolumeExists(from) {
		return "", nil
	}
	merged, why, err := mergedIntoMain(worktreeRoot, mainRoot)
	if err != nil {
		return "", err
	}
	if !merged {
		return fmt.Sprintf("not promoting %s: %s", from, why), nil
	}
	if dryRun {
		return fmt.Sprintf("would promote %s to the main clone's %s", from, to), nil
	}
	image, ok := anyLinuxImage()
	if !ok {
		return "no Linux cache promoted: no Linux lane image to copy with", nil
	}
	if err := checks.CreateLinuxTargetVolume(mainRoot, to); err != nil {
		return "", err
	}

	start := time.Now()
	sweeperDir, sweepNote := checks.BuildTargetSweeper(mainRoot)
	if sweeperDir != "" {
		defer func() { _ = os.RemoveAll(sweeperDir) }()
	}
	code, out, err := checks.CopyLinuxTargetVolume(checks.LinuxCopy{
		Image: image, From: from, To: to, Mode: targetsweep.ModePromote, SweeperDir: sweeperDir,
	})
	if code == checks.LinuxCopyExitBusy {
		return fmt.Sprintf("not promoting %s: a build is using it or the main clone's cache; kept the older one", from), nil
	}
	if err != nil || code != 0 {
		return "", checks.LinuxCopyFailure(code, out, err)
	}
	msg := fmt.Sprintf("promoted %s to the main clone's %s in %s", from, to, since(start))
	if dropped := checks.DropStaleLinuxTargetVolumes(mainRoot, to); len(dropped) > 0 {
		msg += fmt.Sprintf(" (dropped %s)", strings.Join(dropped, ", "))
	}
	return withSweepLine(msg, out, sweepNote), nil
}

// toolchainChannel reads the checkout's pinned channel. A checkout without a
// `rust-toolchain.toml` has no Linux lanes, so there's nothing to hand over.
func toolchainChannel(rootDir string) (string, bool) {
	toolchainFile, err := os.ReadFile(filepath.Join(rootDir, "rust-toolchain.toml"))
	if err != nil {
		return "", false
	}
	channel, err := checks.RustToolchainChannel(toolchainFile)
	return channel, err == nil
}

// anyLinuxImage picks any tag of the lanes' image: the copy needs only bash, GNU `cp`,
// `mv`, and `flock`, which every tag has, so a stale tag beats a pull or a 38 s build.
func anyLinuxImage() (string, bool) {
	tags := checks.LinuxImageTags()
	if len(tags) == 0 {
		return "", false
	}
	return tags[0], true
}

// withSweepLine appends the sweep's outcome to a handoff's line: the copy script's
// output on success (it prints nothing else), or why no sweep ran.
func withSweepLine(msg, copyOutput, sweepNote string) string {
	line := strings.TrimSpace(copyOutput)
	if sweepNote != "" {
		line = sweepNote
	}
	if line == "" {
		return msg
	}
	return msg + "\n" + line
}

func since(start time.Time) time.Duration {
	return time.Since(start).Round(100 * time.Millisecond)
}

// mergedIntoMain decides by git ancestry whether a worktree's build cache describes the
// main clone's tree: its HEAD must be an ancestor of (or equal to) the main clone's HEAD,
// and it must have no uncommitted changes to tracked files. The second half matters
// because cargo judges freshness by mtime: an rlib built from an uncommitted edit, next to
// the main clone's older, unedited copy of that file, would pass as fresh.
func mergedIntoMain(worktreeRoot, mainRoot string) (bool, string, error) {
	wtHead, err := gitOut(worktreeRoot, "rev-parse", "HEAD")
	if err != nil {
		return false, "", err
	}
	mainHead, err := gitOut(mainRoot, "rev-parse", "HEAD")
	if err != nil {
		return false, "", err
	}
	ancestor := exec.Command("git", "merge-base", "--is-ancestor", wtHead, mainHead)
	ancestor.Dir = mainRoot
	if err := ancestor.Run(); err != nil {
		var exitErr *exec.ExitError
		if errors.As(err, &exitErr) && exitErr.ExitCode() == 1 {
			return false, "its branch isn't merged into the main clone's HEAD", nil
		}
		return false, "", fmt.Errorf("git merge-base --is-ancestor: %w", err)
	}
	dirty, err := gitOut(worktreeRoot, "status", "--porcelain", "--untracked-files=no")
	if err != nil {
		return false, "", err
	}
	if dirty != "" {
		return false, "it has uncommitted changes, so its cache isn't the main clone's tree", nil
	}
	return true, "", nil
}

// gitOut runs git in dir and returns its trimmed stdout.
func gitOut(dir string, args ...string) (string, error) {
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	out, err := cmd.Output()
	if err != nil {
		return "", fmt.Errorf("git %s in %s: %w", strings.Join(args, " "), dir, err)
	}
	return strings.TrimSpace(string(out)), nil
}
