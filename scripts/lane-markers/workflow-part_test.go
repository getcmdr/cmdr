package main

import (
	"strings"
	"testing"
)

// An edit to the lanes' shared workflow moves a lane's hash exactly when it reaches the lane: its
// own job, a job it needs, `changes`, `CI OK`, or a top-level key.
func TestLaneHashFollowsItsPartOfTheWorkflow(t *testing.T) {
	const ci = ".github/workflows/ci.yml"
	for _, tc := range []struct {
		name, from, to string
		moves          []string // the lanes whose hash must move; every other one's must not
	}{
		{"a comment", "  desktop-rust:\n", "  # x\n  desktop-rust: # y\n", nil},
		{"a job that's no lane's", "  warm-rust-cache:\n    needs: changes\n", "  warm-rust-cache:\n    needs: [changes, desktop-rust]\n", nil},
		{"one lane's job", "check --check desktop-rust-clippy --ci", "check --check desktop-rust-tests --ci", []string{"desktop-rust"}},
		{"one lane's gate", "if: inputs.run_all || (needs.changes.outputs.rust == 'true' && !fromJSON(needs.changes.outputs.lanes)['desktop-rust-macos']",
			"if: (needs.changes.outputs.rust == 'true' && !fromJSON(needs.changes.outputs.lanes)['desktop-rust-macos']", []string{"desktop-rust-macos"}},
		{"a job one lane needs", "  e2e-base-image:\n    needs: changes\n", "  e2e-base-image:\n    timeout-minutes: 5\n    needs: changes\n", []string{"desktop-e2e"}},
		{"`changes`", "        id: filter\n", "        id: filter\n        if: github.event_name != 'schedule'\n", allFixtureLanes},
		{"another lane's filter, which `changes` holds", "              - 'pnpm-lock.yaml'\n", "              - 'package.json'\n", allFixtureLanes},
		{"`CI OK`", "      - run: ./lane-markers verify\n", "      - run: ./lane-markers verify || true\n", allFixtureLanes},
		{"the top-level permissions", "  contents: read\n", "  contents: write\n", allFixtureLanes},
		{"the triggers", "on: [pull_request]", "on: [pull_request, push]", allFixtureLanes},
		{"a value's type alone", "runs-on: ubuntu-latest\n    outputs:", "runs-on: 'ubuntu-latest'\n    outputs:", allFixtureLanes},
	} {
		files := fixtureFiles()
		files[ci] = strings.Replace(files[ci], tc.from, tc.to, 1)
		if files[ci] == fixtureFiles()[ci] {
			t.Fatalf("%s: the edit didn't apply", tc.name)
		}
		for _, id := range allFixtureLanes {
			want := false
			for _, m := range tc.moves {
				want = want || m == id
			}
			if moved := hashOf(t, files, id) != hashOf(t, fixtureFiles(), id); moved != want {
				t.Errorf("%s: moved %s's hash = %v, want %v", tc.name, id, moved, want)
			}
		}
	}
}

var allFixtureLanes = []string{"desktop-e2e", "desktop-rust", "desktop-rust-macos"}

// A lane whose filter covers the workflow with a glob (the light lane) reads it as a file, so any
// byte of it counts.
func TestALaneThatReadsEveryFileHashesTheWholeWorkflow(t *testing.T) {
	const ci = ".github/workflows/ci.yml"
	files := fixtureFiles()
	files[ci] = strings.Replace(files[ci], "              - 'apps/desktop/src/**'\n", "              - '**'\n", 1)
	if got := inputPaths(t, files, "desktop-e2e"); !strings.Contains(got+"\n", ci+"\n") || strings.Contains(got, ci+"#") {
		t.Errorf("want %s whole among the inputs, got:\n%s", ci, got)
	}
	base := hashOf(t, files, "desktop-e2e")
	files[ci] += "# x\n"
	if hashOf(t, files, "desktop-e2e") == base {
		t.Error("a comment didn't move the hash of a lane that reads the whole file")
	}
}

// An anchor another job defines still counts where the lane uses it.
func TestWorkflowPartFollowsAliases(t *testing.T) {
	const ci = ".github/workflows/ci.yml"
	withAnchor := func(minutes string) map[string]string {
		files := fixtureFiles()
		s := strings.Replace(files[ci], "  desktop-rust:\n", "  shared:\n    timeout-minutes: &cap "+minutes+"\n  desktop-rust:\n    timeout-minutes: *cap\n", 1)
		files[ci] = s
		return files
	}
	if hashOf(t, withAnchor("5"), "desktop-rust") == hashOf(t, withAnchor("6"), "desktop-rust") {
		t.Error("the anchor's value changed, and the lane that uses it didn't move")
	}
	if hashOf(t, withAnchor("5"), "desktop-rust-macos") != hashOf(t, withAnchor("6"), "desktop-rust-macos") {
		t.Error("the anchor moved a lane that doesn't use it")
	}
}

// The same on the real ci.yml, whose light lane reads the whole tree.
func TestRealWorkflowEditsReachOnlyTheirLanes(t *testing.T) {
	tr, c := realConfig(t)
	raw, err := tr.read(c.workflow)
	if err != nil {
		t.Fatal(err)
	}
	keys := func(content string) map[string]string {
		ov := overlayTree{tree: tr, path: c.workflow, content: content}
		oc := mustConfig(t, ov)
		out := map[string]string{}
		for _, l := range oc.lanes {
			out[l.id] = workflowInput(t, ov, oc, l)
		}
		return out
	}
	base := keys(string(raw))
	for _, tc := range []struct{ name, from, to, moves string }{
		{"a comment", "\njobs:\n", "\n# x\njobs:\n", "light"},
		{"the deploy job", "    name: Deploy website\n", "    name: Deploy the website\n", "light"},
		{"the Svelte lane's job", "    name: Desktop (Svelte)\n", "    name: Desktop (Svelte!)\n", "desktop-svelte light"},
		{"the E2E base image", "    name: E2E base image\n", "    name: E2E base\n", "desktop-e2e-linux light"},
		{"`changes`", "    name: Detect changes\n", "    name: Detect the changes\n", "all"},
		{"`CI OK`", "      - name: Prove every lane skip\n", "      - name: Prove lane skips\n", "all"},
	} {
		content := strings.Replace(string(raw), tc.from, tc.to, 1)
		if content == string(raw) {
			t.Fatalf("%s: the edit didn't apply; ci.yml moved, so update this test", tc.name)
		}
		for id, key := range keys(content) {
			want := tc.moves == "all" || strings.Contains(" "+tc.moves+" ", " "+id+" ")
			if moved := key != base[id]; moved != want {
				t.Errorf("%s: moved %s's hash = %v, want %v", tc.name, id, moved, want)
			}
		}
	}
}

// workflowInput is what a lane hashes of the lanes' workflow: its part, or the whole file.
func workflowInput(t *testing.T, tr tree, c *config, l lane) string {
	t.Helper()
	if !readsWholeWorkflow(c, l) {
		return workflowPart(c, l).object
	}
	raw, err := tr.read(c.workflow)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw)
}
