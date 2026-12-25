package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"

	"github.com/BurntSushi/toml"
)

const appManifest = "apps/desktop/src-tauri/Cargo.toml"

// leaveOut runs `leave-out-app-targets.sh` on a copy of the app's manifest and `main.rs`, each passed
// through edit first, and returns the manifest it leaves behind.
func leaveOut(t *testing.T, edit func(path, content string) string, env []string, targets ...string) (string, string, error) {
	t.Helper()
	// CI's runners have GNU sed (Git Bash's included), which the script's `sed -i` needs.
	if runtime.GOOS != "linux" {
		t.Skip("the script runs in CI, on Linux and in Git Bash")
	}
	script, err := filepath.Abs("leave-out-app-targets.sh")
	if err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	for _, path := range []string{appManifest, "apps/desktop/src-tauri/src/main.rs"} {
		raw, err := os.ReadFile(filepath.Join("..", "..", path))
		if err != nil {
			t.Fatal(err)
		}
		copied := filepath.Join(root, path)
		if err := os.MkdirAll(filepath.Dir(copied), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(copied, []byte(edit(path, string(raw))), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	cmd := exec.Command("bash", append([]string{script}, targets...)...)
	cmd.Dir = root
	cmd.Env = append(slices.DeleteFunc(os.Environ(), func(v string) bool { return strings.HasPrefix(v, "CI=") }), env...)
	output, runErr := cmd.CombinedOutput()
	manifest, err := os.ReadFile(filepath.Join(root, appManifest))
	if err != nil {
		t.Fatal(err)
	}
	return string(manifest), string(output), runErr
}

func unedited(_, content string) string { return content }

// What cargo reads of the targets the script leaves out.
type appTargets struct {
	Package struct{ Autoexamples *bool }
	Lib     struct {
		Name    string
		Test    *bool
		Doctest *bool
	}
	Bin []struct {
		Name string
		Test *bool
	}
}

func targetsOf(t *testing.T, manifest string) appTargets {
	t.Helper()
	var targets appTargets
	if _, err := toml.Decode(manifest, &targets); err != nil {
		t.Fatalf("the edited manifest doesn't parse: %v", err)
	}
	if len(targets.Bin) != 1 || targets.Bin[0].Name != "Cmdr" || targets.Lib.Name != "cmdr_lib" {
		t.Fatalf("the app's targets are %+v, not one executable `Cmdr` and the library `cmdr_lib`", targets)
	}
	return targets
}

func TestLeaveOutAppTargetsTurnsOffTheNamedTargetsAlone(t *testing.T) {
	isOff := func(b *bool) bool { return b != nil && !*b }

	linux, output, err := leaveOut(t, unedited, []string{"CI=true"}, "Cmdr", "examples", "Cmdr", "examples")
	if err != nil {
		t.Fatalf("%v\n%s", err, output)
	}
	got := targetsOf(t, linux)
	if !isOff(got.Bin[0].Test) || !isOff(got.Package.Autoexamples) || got.Lib.Test != nil {
		t.Errorf("the Linux jobs' call has to leave out the executable and the examples, and keep the library's tests:\n%+v", got)
	}

	crates, output, err := leaveOut(t, unedited, []string{"CI=true"}, "Cmdr", "cmdr_lib")
	if err != nil {
		t.Fatalf("%v\n%s", err, output)
	}
	got = targetsOf(t, crates)
	if !isOff(got.Bin[0].Test) || !isOff(got.Lib.Test) || got.Package.Autoexamples != nil {
		t.Errorf("the Windows `crates` shard's call has to leave out the executable and the library:\n%+v", got)
	}
}

// With doctests on, `cargo test --no-run` compiles the app a second time as a plain library, whatever the
// script leaves out, and that copy took the Linux jobs to the edge of their runner's memory.
func TestTheAppLibraryHasNoDoctests(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("..", "..", appManifest))
	if err != nil {
		t.Fatal(err)
	}
	if doctest := targetsOf(t, string(raw)).Lib.Doctest; doctest == nil || *doctest {
		t.Errorf("`[lib]` in %s has to say `doctest = false` (docs/tooling/ci.md § The app's second copy)", appManifest)
	}
}

func TestLeaveOutAppTargetsRefusesWhatItCantDo(t *testing.T) {
	inMain := func(line string) func(path, content string) string {
		return func(path, content string) string {
			if strings.HasSuffix(path, "main.rs") {
				return content + line + "\n"
			}
			return content
		}
	}
	rename := func(old, renamed string) func(path, content string) string {
		return func(path, content string) string {
			if path == appManifest && !strings.Contains(content, old) {
				t.Fatalf("no %s in the manifest", old)
			}
			return strings.ReplaceAll(content, old, renamed)
		}
	}
	ci := []string{"CI=true"}
	for name, c := range map[string]struct {
		edit    func(path, content string) string
		env     []string
		targets []string
	}{
		"a renamed executable":        {rename("name = \"Cmdr\"", "name = \"Commander\""), ci, []string{"Cmdr"}},
		"a renamed library":           {rename("name = \"cmdr_lib\"", "name = \"app_lib\""), ci, []string{"cmdr_lib"}},
		"a renamed package":           {rename("name = \"cmdr\"", "name = \"app\""), ci, []string{"examples"}},
		"a target it doesn't know":    {unedited, ci, []string{"benches"}},
		"no target":                   {unedited, ci, nil},
		"a run outside CI":            {unedited, nil, []string{"Cmdr"}},
		"a test in main.rs":           {inMain("#[test]"), ci, []string{"Cmdr"}},
		"an async test in main.rs":    {inMain("#[tokio::test(flavor = \"current_thread\")]"), ci, []string{"Cmdr"}},
		"a gated test in main.rs":     {inMain("#[cfg(all(test, unix))]"), ci, []string{"Cmdr"}},
		"a module that may hold some": {inMain("pub(crate) mod launch;"), ci, []string{"Cmdr"}},
	} {
		t.Run(name, func(t *testing.T) {
			if _, output, err := leaveOut(t, c.edit, c.env, c.targets...); err == nil {
				t.Errorf("the script went on:\n%s", output)
			}
		})
	}
}
