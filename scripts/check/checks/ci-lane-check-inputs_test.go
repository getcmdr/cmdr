package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Rule 8 on the real tree is in TestRegistryCIContract; these prove it bites.
func TestLaneCheckInputsFlagAMissingCheckInput(t *testing.T) {
	root := repoRootForTest(t)
	raw, err := os.ReadFile(filepath.Join(root, ".github", "workflows", "ci.yml"))
	if err != nil {
		t.Fatal(err)
	}
	yml := string(raw)
	if got := validateLaneCheckInputs(root, yml); len(got) != 0 {
		t.Fatalf("the real ci.yml should pass, got:\n%s", strings.Join(got, "\n"))
	}
	broken := strings.Replace(yml, "              - 'clippy.toml'\n", "", 1)
	if broken == yml {
		t.Fatal("ci.yml no longer lists clippy.toml; update this test")
	}
	got := strings.Join(validateLaneCheckInputs(root, broken), "\n")
	for _, want := range []string{"`desktop-rust` runs `rust-lane.yml`", "`desktop-rust-macos` runs `macos-lane.yml`", "`clippy.toml` (read by desktop-rust-clippy)"} {
		if !strings.Contains(got, want) {
			t.Errorf("want a violation containing %q, got:\n%s", want, got)
		}
	}
}

func TestLaneCheckInputsFlagAMissingLaneStepInput(t *testing.T) {
	root := repoRootForTest(t)
	raw, err := os.ReadFile(filepath.Join(root, ".github", "workflows", "ci.yml"))
	if err != nil {
		t.Fatal(err)
	}
	yml := string(raw)
	// The `website` filter's only listing of the workspace file `pnpm install` reads.
	broken := strings.Replace(yml, "              - 'eslint-plugins/**'\n              - 'pnpm-workspace.yaml'\n", "              - 'eslint-plugins/**'\n", 1)
	if broken == yml {
		t.Fatal("the website filter's pnpm-workspace.yaml line moved; update this test")
	}
	got := strings.Join(validateLaneCheckInputs(root, broken), "\n")
	// A check reading the file too joins the parenthetical (`..., website-docker-install-context`).
	if !strings.Contains(got, "`website` runs `website-lane.yml`, whose filters miss `pnpm-workspace.yaml` (read by the lane's own steps") {
		t.Errorf("want the website lane flagged for pnpm-workspace.yaml, got:\n%s", got)
	}
}

// A lane's own steps read files too: a script they call, one that script calls, and a Go tool under
// `scripts/`. An edit to any of them starts the lane, or it would skip on a step it never ran.
func TestLaneRunnerReadsTheScriptsAndToolsItsStepsCall(t *testing.T) {
	root := repoRootForTest(t)
	sources := LoadRunnerSources(root)
	for _, tc := range []struct{ lane, want string }{
		{"website-lane.yml", "scripts/released-demo.sh"},
		{"windows-lane.yml", "scripts/windows-test-baseline/shard-cargo-args.sh"},
		{"windows-lane.yml", "scripts/windows-test-baseline/**"},             // `go -C scripts/windows-test-baseline run .`
		{"e2e-linux-lane.yml", "apps/desktop/scripts/e2e-linux.sh"},          // from `working-directory: ./apps/desktop`
		{"e2e-linux-lane.yml", "apps/desktop/scripts/e2e-linux-fixtures.sh"}, // which `e2e-linux.sh` sources
		{"e2e-linux-lane.yml", "scripts/check/stack-lease/**"},               // which that one runs
		{"e2e-linux-lane.yml", "scripts/check/stacklease/**"},                // which that imports
		{"e2e-windows-lane.yml", "apps/desktop/scripts/e2e-windows.sh"},
	} {
		reads, err := laneRunnerReads(root, tc.lane, sources)
		if err != nil {
			t.Fatal(err)
		}
		if _, ok := reads[tc.want]; !ok {
			t.Errorf("%s: its steps read %s, but `laneRunnerReads` lists only %v", tc.lane, tc.want, sortedKeys(reads))
		}
	}
}
