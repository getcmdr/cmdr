package main

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// `scripts/macos-repack.sh` runs Apple's tools, so these run on a Mac only.
func repackTool(t *testing.T) func(args ...string) (string, error) {
	t.Helper()
	if runtime.GOOS != "darwin" {
		t.Skip("macos-repack.sh runs hdiutil, codesign, and macOS's own tar")
	}
	return func(args ...string) (string, error) {
		out, err := exec.Command(filepath.Join(repoRoot(t), "scripts/macos-repack.sh"), args...).CombinedOutput()
		return string(out), err
	}
}

func macRun(t *testing.T, name string, args ...string) string {
	t.Helper()
	out, err := exec.Command(name, args...).CombinedOutput()
	if err != nil {
		t.Fatalf("%s %v: %v\n%s", name, args, err, out)
	}
	return string(out)
}

func appFolder(t *testing.T) string {
	t.Helper()
	root := filepath.Join(t.TempDir(), "root")
	must(t, os.MkdirAll(filepath.Join(root, "Cmdr.app", "Contents"), 0o755))
	must(t, os.WriteFile(filepath.Join(root, "Cmdr.app", "Contents", "data"), bytes.Repeat([]byte("cmdr "), 50_000), 0o644))
	return root
}

func TestRepackDmgMakesASignedLzmaImageWithTheSameFiles(t *testing.T) {
	repack := repackTool(t)
	root := appFolder(t)
	dmg := filepath.Join(t.TempDir(), "Cmdr_1.0.0_aarch64.dmg")
	macRun(t, "hdiutil", "create", "-quiet", "-srcfolder", root, "-volname", "CmdrRepackTest", "-fs", "HFS+", "-format", "UDZO", dmg)
	if out, err := repack("dmg", dmg, "--sign", "-"); err != nil {
		t.Fatalf("%v\n%s", err, out)
	}
	if got := strings.TrimSpace(macRun(t, "hdiutil", "imageinfo", "-format", dmg)); !strings.HasSuffix(got, "ULMO") {
		t.Errorf("the image is %s", got)
	}
	macRun(t, "codesign", "--verify", "--strict", dmg)
	if sig := macRun(t, "codesign", "-dv", dmg); !strings.Contains(sig, "Identifier=Cmdr_1.0.0_aarch64") {
		t.Errorf("the signature's identifier isn't the bundler's:\n%s", sig)
	}
	mount := filepath.Join(t.TempDir(), "mount")
	macRun(t, "hdiutil", "attach", "-quiet", "-readonly", "-nobrowse", "-mountpoint", mount, dmg)
	defer func() { macRun(t, "hdiutil", "detach", "-quiet", "-force", mount) }()
	macRun(t, "diff", "-r", filepath.Join(root, "Cmdr.app"), filepath.Join(mount, "Cmdr.app"))
	if left, err := filepath.Glob(filepath.Join(filepath.Dir(dmg), ".repack.*")); err != nil || len(left) > 0 {
		t.Errorf("left %v behind (%v)", left, err)
	}
}

func TestRepackUpdateHoldsTheSameTar(t *testing.T) {
	repack := repackTool(t)
	dir := t.TempDir()
	gz, xz := filepath.Join(dir, "Cmdr.app.tar.gz"), filepath.Join(dir, "Cmdr_1.0.0_aarch64.app.tar.xz")
	macRun(t, "/usr/bin/tar", "-czf", gz, "-C", appFolder(t), "Cmdr.app")
	if out, err := repack("update", gz, xz); err != nil {
		t.Fatalf("%v\n%s", err, out)
	}
	raw, err := os.ReadFile(xz)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.HasPrefix(raw, []byte("\xfd7zXZ\x00")) {
		t.Fatalf("not an xz file: % x", raw[:min(len(raw), 6)])
	}
	if got := macRun(t, "/usr/bin/tar", "-tf", xz); !strings.Contains(got, "Cmdr.app/Contents/data") {
		t.Errorf("the archive lists %s", got)
	}
}

// A damaged input stops the step, and leaves no output an upload could pick up.
func TestRepackRefusesADamagedInput(t *testing.T) {
	repack := repackTool(t)
	dir := t.TempDir()
	gz, xz := filepath.Join(dir, "Cmdr.app.tar.gz"), filepath.Join(dir, "out.app.tar.xz")
	macRun(t, "/usr/bin/tar", "-czf", gz, "-C", appFolder(t), "Cmdr.app")
	raw, err := os.ReadFile(gz)
	if err != nil {
		t.Fatal(err)
	}
	must(t, os.WriteFile(gz, raw[:len(raw)/2], 0o644))
	if out, err := repack("update", gz, xz); err == nil {
		t.Errorf("a cut archive was repacked:\n%s", out)
	}
	if _, err := os.Stat(xz); !os.IsNotExist(err) {
		t.Errorf("a refused repack left %s", xz)
	}
}

// `sign` has to repack before anything reads or uploads the image, and while the keys are there.
func TestThePipelineRepacksBeforeItChecksAndUploads(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), ".github/workflows/release-pipeline.yml"))
	must(t, err)
	src, at := string(raw), -1
	for _, step := range []string{
		"Bundle, sign, and notarize",
		"Repack the disk image smaller",
		"Repack the update archive as xz",
		"Check the DMG holds only the signed app",
		"Build, sign, notarize, and staple the installer package",
		"Remove the signing material",
		"Upload the build to the release",
	} {
		next := strings.Index(src, "- name: "+step+"\n")
		if next <= at {
			t.Errorf("step %q is missing or out of order", step)
		}
		at = next
	}
}
