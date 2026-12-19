package checks

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// A lane seeds a worktree's volume from its main clone's, found through the worktree's
// `.git` file; the main clone itself has nothing to seed from. The cutoff (the checkout
// time) must not postdate any tracked file the checkout wrote, or a fingerprint built
// between the two would pass as fresh against that file.
func TestMainCloneOfAWorktreeAndItsCheckoutTime(t *testing.T) {
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	mainClone := filepath.Join(root, "main")
	worktree := filepath.Join(root, "wt")
	if err := os.Mkdir(mainClone, 0o755); err != nil {
		t.Fatal(err)
	}
	runGitIn(t, mainClone, "init", "-q", "-b", "main")
	if err := os.WriteFile(filepath.Join(mainClone, "a.txt"), []byte("a\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	runGitIn(t, mainClone, "add", ".")
	runGitIn(t, mainClone, "commit", "-qm", "init")
	runGitIn(t, mainClone, "worktree", "add", "-q", worktree, "-b", "wt")

	if got, ok := mainCloneOf(worktree); !ok || got != mainClone {
		t.Errorf("mainCloneOf(worktree) = %q, %v; want %q", got, ok, mainClone)
	}
	if got, ok := mainCloneOf(mainClone); ok {
		t.Errorf("the main clone has no main clone, got %q", got)
	}
	if got, ok := mainCloneOf(t.TempDir()); ok {
		t.Errorf("a dir outside any repo has no main clone, got %q", got)
	}

	cutoff, err := checkoutTime(worktree)
	if err != nil {
		t.Fatal(err)
	}
	tracked, err := os.Stat(filepath.Join(worktree, "a.txt"))
	if err != nil {
		t.Fatal(err)
	}
	if cutoff.After(tracked.ModTime()) {
		t.Errorf("checkout time %v is after a checked-out file's mtime %v", cutoff, tracked.ModTime())
	}
}

// The seed drops every fingerprint written after the cutoff, in both cargo layouts and in
// every profile dir (the Windows cross-lint's `<triple>/debug/` too), and nothing else:
// not an older fingerprint, not a unit's outputs, not a `fingerprint` dir inside a build
// script's `out/`. Needs GNU find and touch (Linux, where CI runs it; the container on a
// Mac); skipped elsewhere.
func TestSeedCutoffScriptDropsOnlyNewerFingerprints(t *testing.T) {
	if exec.Command("find", ".", "-maxdepth", "0", "-printf", "").Run() != nil ||
		exec.Command("touch", "-d", "@0", filepath.Join(t.TempDir(), "probe")).Run() != nil {
		t.Skip("needs GNU find and touch")
	}
	dir := t.TempDir()
	cutoff := time.Now().Add(-time.Hour)
	before, after := cutoff.Add(-time.Hour), cutoff.Add(time.Minute)
	files := map[string]time.Time{
		"debug/.cargo-lock": before,
		"debug/.fingerprint/old-1111111111111111/lib-old":                    before,
		"debug/.fingerprint/new-2222222222222222/lib-new":                    after,
		"debug/build/oldpkg/3333333333333333/fingerprint/x":                  before,
		"debug/build/oldpkg/3333333333333333/out/lib.rlib":                   before,
		"debug/build/newpkg/4444444444444444/fingerprint/x":                  after,
		"debug/build/newpkg/4444444444444444/out/lib.rlib":                   after,
		"debug/build/gen/5555555555555555/out/fingerprint/y":                 after,
		"x86_64-pc-windows-gnu/debug/.cargo-lock":                            before,
		"x86_64-pc-windows-gnu/debug/build/w/6666666666666666/fingerprint/x": after,
	}
	for rel, at := range files {
		full := filepath.Join(dir, rel)
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
		if err := os.Chtimes(full, at, at); err != nil {
			t.Fatal(err)
		}
	}

	cmd := exec.Command("bash", "-c", "set -uo pipefail\n"+seedCutoffScript)
	cmd.Env = append(os.Environ(), "INCOMING="+dir, "SEED_CUTOFF="+seedCutoffArg(cutoff))
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("seedCutoffScript: %v\n%s", err, out)
	}

	gone := map[string]bool{
		"debug/.fingerprint/new-2222222222222222/lib-new":                    true,
		"debug/build/newpkg/4444444444444444/fingerprint/x":                  true,
		"x86_64-pc-windows-gnu/debug/build/w/6666666666666666/fingerprint/x": true,
	}
	for rel := range files {
		_, err := os.Stat(filepath.Join(dir, rel))
		if exists := err == nil; exists == gone[rel] {
			t.Errorf("%s: exists = %v, want %v", rel, exists, !gone[rel])
		}
	}
}

// Without a cutoff (promotion), the pass does nothing.
func TestSeedCutoffScriptIsANoOpWithoutACutoff(t *testing.T) {
	dir := t.TempDir()
	fp := filepath.Join(dir, "debug/.fingerprint/new-2222222222222222/lib-new")
	if err := os.MkdirAll(filepath.Dir(fp), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(fp, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command("bash", "-c", seedCutoffScript)
	cmd.Env = append(os.Environ(), "INCOMING="+dir, "SEED_CUTOFF=")
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("seedCutoffScript: %v\n%s", err, out)
	}
	if _, err := os.Stat(fp); err != nil {
		t.Errorf("the fingerprint went without a cutoff: %v", err)
	}
}

// The copy script carries the cutoff pass, and takes the cross targets' locks too.
func TestLinuxCopyScriptSeedsSafely(t *testing.T) {
	for _, want := range []string{seedCutoffScript, "/from/*/*/.cargo*lock", `flock -w "$LOCK_WAIT"`} {
		if !strings.Contains(linuxCopyScript, want) {
			t.Errorf("linuxCopyScript lacks %q", want)
		}
	}
}

// The sweep is cross-built for the Docker VM, whose architecture Docker names the kernel's
// way; one it doesn't know gets no sweep rather than a binary that can't run.
func TestSweeperBuildsForDockersArchitecture(t *testing.T) {
	for in, want := range map[string]string{"aarch64": "arm64", "arm64": "arm64", "x86_64": "amd64", "amd64": "amd64", "riscv64": ""} {
		got, ok := goarchFor(in)
		if got != want || ok != (want != "") {
			t.Errorf("goarchFor(%q) = %q, %v; want %q", in, got, ok, want)
		}
	}
}
