package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func writeClippyToml(t *testing.T, dir, content string) {
	t.Helper()
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "clippy.toml"), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func fullTextExitBan() string {
	var b strings.Builder
	b.WriteString("disallowed-methods = [\n")
	for _, exit := range appPathTextExits {
		b.WriteString(`  { path = "` + exit + `", reason = "x" },` + "\n")
	}
	b.WriteString("]\n")
	return b.String()
}

func TestAppPathTextExitBanPassesWhenEveryCopyBansEveryExit(t *testing.T) {
	root := t.TempDir()
	writeClippyToml(t, root, fullTextExitBan())
	writeClippyToml(t, filepath.Join(root, "crates", "cmdr-x"), fullTextExitBan())
	// Vendored crates and build output aren't ours.
	writeClippyToml(t, filepath.Join(root, "vendor", "rfd"), "")
	writeClippyToml(t, filepath.Join(root, "target", "debug"), "")
	// The Linux Docker lane's cargo registry (gitignored, local only) holds third-party crates' own copies.
	writeClippyToml(t, filepath.Join(root, ".cargo-docker", "registry", "src", "index", "base64-0.22.1"), "")

	result, err := RunAppPathTextExitBan(&CheckContext{RootDir: root})
	if err != nil {
		t.Fatalf("want success, got %v", err)
	}
	if !strings.Contains(result.Message, "2 clippy.toml files") {
		t.Errorf("want both copies counted, got %q", result.Message)
	}
}

func TestAppPathTextExitBanNamesACrateCopyThatDropsAnExit(t *testing.T) {
	root := t.TempDir()
	writeClippyToml(t, root, fullTextExitBan())
	partial := strings.Replace(fullTextExitBan(), `"cmdr_fs::app_path::AppNameBuf::into_string"`, `"other"`, 1)
	writeClippyToml(t, filepath.Join(root, "crates", "cmdr-y"), partial)

	_, err := RunAppPathTextExitBan(&CheckContext{RootDir: root})
	if err == nil {
		t.Fatal("want a failure for the crate copy missing an exit")
	}
	if !strings.Contains(err.Error(), "crates/cmdr-y/clippy.toml doesn't ban `cmdr_fs::app_path::AppNameBuf::into_string`") {
		t.Errorf("want the file and the missing exit named, got %v", err)
	}
	if strings.Contains(err.Error(), "  clippy.toml") {
		t.Errorf("the root copy is whole and must not be named, got %v", err)
	}
}
