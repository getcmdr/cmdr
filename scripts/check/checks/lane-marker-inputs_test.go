package checks

import (
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"testing"
)

// A lane skips when its marker says the files it reads already passed, so a file missing from the
// marker's input list (`scripts/lane-markers/`) is a lane reported green for a change it never
// saw. This holds that list to what each lane reads, worked out here from the registry and the
// runner's sources, file by file over the real tree.

// laneMarkerExtraReads is what a lane reads of the runner through its own scripts, too deep for
// `laneRunnerReads` to follow.
var laneMarkerExtraReads = map[string][]string{
	// `e2e-linux-fixtures.sh` leases the fixture stacks with `go run ./stack-lease`.
	"e2e-linux-lane.yml": {
		"scripts/check/go.mod", "scripts/check/go.sum",
		"scripts/check/stack-lease/**", "scripts/check/stacklease/**", "scripts/check/filelock/**",
	},
}

func TestLaneMarkersHashEverythingTheirLanesRead(t *testing.T) {
	root := repoRootForTest(t)
	data, err := CollectRepoFingerprintData(root)
	if err != nil {
		t.Fatal(err)
	}
	if data.runnerSources.Err != nil {
		t.Fatal(data.runnerSources.Err)
	}
	raw, err := os.ReadFile(filepath.Join(root, ".github", "workflows", "ci.yml"))
	if err != nil {
		t.Fatal(err)
	}
	jobs := extractWorkflowJobs(string(raw))
	files := workingTreeFiles(data)
	lanes := laneMarkerInputs(t, root)
	if len(lanes) < 8 {
		t.Fatalf("`lane-markers hash` lists %d lanes; the parse is broken, not the workflow", len(lanes))
	}
	for id, hashed := range lanes {
		lane := jobLaneFile(jobs[id])
		if lane == "" {
			t.Fatalf("lane %s calls no lane file", id)
		}
		missing := map[string][]string{}
		for reader, patterns := range laneReads(t, root, lane, data) {
			tests := readsRunnerTests(patterns)
			for _, f := range files {
				if hashed[f] || !matchesAny(f, patterns) || (isRunnerTestFile(f) && !matchesAny(f, tests)) || isUnreadAgentDoc(f, patterns) {
					continue
				}
				missing[f] = append(missing[f], reader)
			}
		}
		for _, f := range sortedKeys(missing) {
			sort.Strings(missing[f])
			t.Errorf("lane %s reads %s (%s), but its marker doesn't hash it: a change there would skip the lane. Add it to the lane's filter in ci.yml.",
				id, f, strings.Join(compactStrings(missing[f]), ", "))
		}
	}
}

// laneReads maps each reader in a lane to the patterns it reads: every check its file runs, its
// steps' own use of the runner, and what it reads outside the runner.
func laneReads(t *testing.T, root, lane string, data *RepoFingerprintData) map[string][]string {
	t.Helper()
	reads := map[string][]string{
		"the lane's own steps":   laneExtraInputs[lane],
		"the lane's own scripts": laneMarkerExtraReads[lane],
	}
	ids, err := laneFileCheckIDs(root, lane)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range ids {
		def := ciCoverageLookup(id)
		if def == nil {
			t.Fatalf("%s runs %s, which isn't a registered check", lane, id)
		}
		reads[def.ID] = data.PatternsFor(def)
	}
	steps, err := laneRunnerReads(root, lane, data.runnerSources)
	if err != nil {
		t.Fatal(err)
	}
	for in, reader := range steps {
		reads[reader] = append(reads[reader], in)
	}
	return reads
}

// isRunnerTestFile is a Go test of the check runner. The build a lane runs leaves these out, so
// they count only in a package the lane tests by itself (`readsRunnerTests`).
func isRunnerTestFile(path string) bool {
	return strings.HasPrefix(path, "scripts/check/") && strings.HasSuffix(path, "_test.go")
}

// readsRunnerTests narrows a reader's patterns to the whole runner packages among them.
func readsRunnerTests(patterns []string) []string {
	var out []string
	for _, p := range patterns {
		if strings.HasPrefix(p, "scripts/check/target") && strings.HasSuffix(p, "/**") {
			out = append(out, p)
		}
	}
	return out
}

// isUnreadAgentDoc is an agent doc that a reader's tree glob covers without the reader opening it:
// a check that does read agent docs takes the whole repo (`agentDocExclusions`). The lanes'
// filters leave them out for the same reason.
func isUnreadAgentDoc(path string, patterns []string) bool {
	base := filepath.Base(path)
	return (base == "CLAUDE.md" || base == "DETAILS.md") && !contains(patterns, wholeRepoInputs[0])
}

// workingTreeFiles lists the files git sees in the working tree, new ones included.
func workingTreeFiles(data *RepoFingerprintData) []string {
	seen := map[string]bool{}
	for f := range data.indexBlobs {
		seen[f] = !data.deleted[f]
	}
	for f := range data.dirtyContentHashes {
		seen[f] = true
	}
	var out []string
	for f, there := range seen {
		if there {
			out = append(out, f)
		}
	}
	sort.Strings(out)
	return out
}

// laneMarkerInputs asks the `lane-markers` tool itself for every lane's input files in the working
// tree. The tool reads commits, so the tree is written as one first: on a copy of the index, into
// an object store of its own, which leaves the repo as it was.
func laneMarkerInputs(t *testing.T, root string) map[string]map[string]bool {
	t.Helper()
	temp := t.TempDir()
	gitPath := func(name string) string {
		out, err := gitStdout(root, "rev-parse", "--path-format=absolute", "--git-path", name)
		if err != nil {
			t.Fatal(err)
		}
		return strings.TrimSpace(out)
	}
	index, err := os.ReadFile(gitPath("index"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(temp, "index"), index, 0o600); err != nil {
		t.Fatal(err)
	}
	objects := filepath.Join(temp, "objects")
	if err := os.Mkdir(objects, 0o755); err != nil {
		t.Fatal(err)
	}
	env := append(os.Environ(),
		"GIT_INDEX_FILE="+filepath.Join(temp, "index"),
		"GIT_OBJECT_DIRECTORY="+objects,
		"GIT_ALTERNATE_OBJECT_DIRECTORIES="+gitPath("objects"))
	run := func(dir, name string, args ...string) string {
		cmd := exec.Command(name, args...)
		cmd.Dir, cmd.Env = dir, env
		var stderr strings.Builder
		cmd.Stderr = &stderr
		out, err := cmd.Output()
		if err != nil {
			t.Fatalf("%s %s: %v\n%s", name, strings.Join(args, " "), err, stderr.String())
		}
		return strings.TrimSpace(string(out))
	}
	run(root, "git", "add", "--all")
	tree := run(root, "git", "write-tree")
	listing := run(filepath.Join(root, "scripts", "lane-markers"), "go", "run", ".", "hash", "-files", "-rev", tree)

	lanes := map[string]map[string]bool{}
	current := map[string]bool{}
	for line := range strings.SplitSeq(listing, "\n") {
		if file, isFile := strings.CutPrefix(line, "  "); isFile {
			current[file] = true
			continue
		}
		id, _, _ := strings.Cut(line, "\t")
		current = map[string]bool{}
		lanes[id] = current
	}
	return lanes
}

func TestLaneRunnerReads(t *testing.T) {
	root := repoRootForTest(t)
	sources := LoadRunnerSources(root)
	for _, tc := range []struct{ lane, want string }{
		{"rust-lane.yml", "scripts/check/targetsweep/**"},                        // `go test ./targetsweep/`
		{"rust-lane.yml", "scripts/check/leave-out-app-targets.sh"},              // a step's own script
		{"rust-fixtures-lane.yml", "scripts/check/checks/rust-test-scope.go"},    // through the `rust-test-scope` action
		{"windows-lane.yml", "scripts/check/checks/tool-install.go"},             // `--install-nextest`
		{"windows-lane.yml", "scripts/check/leave-out-app-targets.sh"},           // through `shard-cargo-args.sh`
		{"macos-lane.yml", "scripts/check/checks/rust-test-build.go"},            // `--print-desktop-test-binary`
		{"macos-lane.yml", "scripts/check/checks/desktop-rust-module-cycles.go"}, // `--print-cargo-modules-version`
	} {
		reads, err := laneRunnerReads(root, tc.lane, sources)
		if err != nil {
			t.Fatal(err)
		}
		if _, ok := reads[tc.want]; !ok {
			t.Errorf("%s: its steps read %s, but `laneRunnerReads` lists only %v", tc.lane, tc.want, sortedKeys(reads))
		}
	}
	reads := map[string]string{}
	if err := addRunnerReads(reads, "x.yml", "run: ./scripts/check/check --check a --ci", sources); err != nil || len(reads) != 0 {
		t.Errorf("a plain check run reads nothing here, got %v, %v", reads, err)
	}
	if err := addRunnerReads(reads, "x.yml", "run: ./scripts/check/check --print-something-new", sources); err == nil {
		t.Error("a flag nobody mapped to what it reads went through")
	}
}
