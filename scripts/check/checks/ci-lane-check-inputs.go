package checks

import (
	"fmt"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// Rule 8 of `ci-coverage`: every path-filtered lane's filters cover the fingerprint of every
// check its lane file runs (`Inputs`, `GlobalInputs`, and the runner files its `Run` reaches),
// what its steps read of the runner outside a `--check` (`laneRunnerReads`), and what the lane
// runs outside the runner (`laneExtraInputs`).
//
// Why it matters twice over: a filter that misses a file a lane's check reads skips the lane
// when only that file changes, and lane markers hash a lane's FILTERS, so the miss also lets a
// follow-up push skip the lane on a marker that never saw the file (the CI gate review of
// 2026-11-05, F1: `clippy.toml`, `deny.toml`, `knip.json`, and more).
// The light lane is rule 7's (`ciFilterGatedChecks`): it gates checks section by section.

// laneExtraInputs are files a lane reads outside any `--check`: its own setup steps and
// scripts. Keyed by lane file.
var laneExtraInputs = map[string][]string{
	// `pnpm install --frozen-lockfile` before the checks.
	"svelte-lane.yml":  {"pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json"},
	"website-lane.yml": {"pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json"},
	// `e2e-linux.sh` builds the app in Docker from the lockfiles and the E2E harness.
	"e2e-linux-lane.yml": {"pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json", "apps/desktop/test/e2e-linux/**"},
}

// laneCheckNarrowedInputs names fingerprint patterns a lane's filters deliberately don't
// carry, per lane file, each with its reason. Every entry is a place a marker can vouch for
// a tree it didn't see, so keep it short.
var laneCheckNarrowedInputs = map[string]map[string]string{}

// laneFileCheckIDs lists the registry checks a lane file runs (`--check` on any line that
// mentions `scripts/check`, the same parse as rule 1).
func laneFileCheckIDs(rootDir, lane string) ([]string, error) {
	content, err := os.ReadFile(filepath.Join(rootDir, ".github", "workflows", lane))
	if err != nil {
		return nil, err
	}
	return extractWorkflowCheckNames(string(content)), nil
}

// laneRunnerFlags maps each flag a lane calls the runner with outside `--check` to the symbols of
// this package behind it (`scripts/check/rust_test_scope_flag.go`, `print_pins.go`). A step that
// passes any other flag is a violation until it's here, since nobody would know what it reads.
var laneRunnerFlags = map[string][]string{
	"--print-rust-test-scope":       {"ComputeRustTestScope"},
	"--print-host-cargo-args":       {"HostCargoLaneArgs"},
	"--print-desktop-test-binary":   {"DesktopTestBinary"},
	"--print-cargo-modules-version": {"CargoModulesVersion"},
	"--install-nextest":             {"EnsureCargoNextest"},
}

var (
	runnerCallRe      = regexp.MustCompile(`scripts/check/check(?:\.exe)?\s(.*)`)
	runnerFlagRe      = regexp.MustCompile(`(?:^|\s)(--[a-z][a-z-]*)`)
	runnerFileRe      = regexp.MustCompile(`\./(scripts/check/[A-Za-z0-9_./-]+)`)
	runnerPackageRe   = regexp.MustCompile(`\bgo (?:test|run|vet) (?:-\S+ )*\./([A-Za-z0-9_-]+)`)
	laneScriptRe      = regexp.MustCompile(`([A-Za-z0-9_-][A-Za-z0-9_./-]*\.sh)\b`)
	laneGoToolRe      = regexp.MustCompile(`\bgo -C (scripts/[A-Za-z0-9_/-]+) `)
	runnerBuiltBinary = map[string]bool{"scripts/check/check": true, "scripts/check/check.exe": true}
)

// laneScriptDirs are where a lane's step finds a script it names: the repo root, and the
// `working-directory` the E2E lanes call theirs from.
var laneScriptDirs = []string{"", "apps/desktop"}

// laneRunnerReads lists what a lane's steps read outside its `--check` runs, each with its reader:
// every script they call, the scripts those call, a Go tool under `scripts/`, and of the check
// runner what a one-shot flag reaches, a script that lives with it, and a package they run or test
// by themselves. It reads the lane file, the local actions it uses, and those scripts.
func laneRunnerReads(rootDir, lane string, sources *RunnerSourceIndex) (map[string]string, error) {
	actions, err := localActionsUsed(rootDir, ".github/workflows/"+lane)
	if err != nil {
		return nil, err
	}
	queue := []string{".github/workflows/" + lane}
	for _, a := range actions {
		queue = append(queue, ".github/actions/"+a+"/action.yml")
	}
	reads, seen := map[string]string{}, map[string]bool{}
	for len(queue) > 0 {
		file := queue[0]
		queue = queue[1:]
		if seen[file] {
			continue
		}
		seen[file] = true
		content, err := os.ReadFile(filepath.Join(rootDir, filepath.FromSlash(file)))
		if err != nil {
			return nil, err
		}
		for line := range strings.SplitSeq(string(content), "\n") {
			if strings.HasPrefix(strings.TrimSpace(line), "#") {
				continue
			}
			if err := addRunnerReads(rootDir, reads, file, line, sources); err != nil {
				return nil, err
			}
			for _, m := range laneGoToolRe.FindAllStringSubmatch(line, -1) {
				reads[m[1]+"/**"] = "a step in " + file
			}
			for _, script := range scriptsNamed(rootDir, file, line) {
				reads[script] = "a step in " + file
				queue = append(queue, script)
			}
		}
	}
	return reads, nil
}

// scriptsNamed lists the repo's scripts one line of file names, as paths from the root: found from
// one of `laneScriptDirs`, or beside the script that names it (`source "$SCRIPT_DIR/x.sh"`).
func scriptsNamed(rootDir, file, line string) []string {
	var out []string
	for _, m := range laneScriptRe.FindAllStringSubmatch(line, -1) {
		candidates := []string{path.Join(path.Dir(file), path.Base(m[1]))}
		for _, dir := range laneScriptDirs {
			candidates = append(candidates, path.Join(dir, m[1]))
		}
		for _, c := range candidates {
			if info, err := os.Stat(filepath.Join(rootDir, filepath.FromSlash(c))); err == nil && !info.IsDir() {
				out = append(out, c)
			}
		}
	}
	return out
}

// addRunnerReads records what one line of a lane's steps reads of the runner.
func addRunnerReads(rootDir string, reads map[string]string, file, line string, sources *RunnerSourceIndex) error {
	reader := "a step in " + file
	for _, call := range runnerCallRe.FindAllStringSubmatch(line, -1) {
		flags := runnerFlagRe.FindAllStringSubmatch(call[1], -1)
		if len(flags) == 0 {
			return fmt.Errorf("%s calls the check runner without a flag on the same line, so nobody can tell what it reads; put them on one line", file)
		}
		for _, m := range flags {
			if m[1] == "--check" || m[1] == "--ci" {
				continue
			}
			symbols, known := laneRunnerFlags[m[1]]
			if !known {
				return fmt.Errorf("%s calls the check runner with `%s`, which `laneRunnerFlags` doesn't know; name what it reads there", file, m[1])
			}
			for _, in := range inputs(GlobalInputs, sources.ForSymbols(symbols...)) {
				reads[in] = reader
			}
		}
	}
	for _, m := range runnerFileRe.FindAllStringSubmatch(line, -1) {
		if !runnerBuiltBinary[m[1]] {
			reads[m[1]] = reader
		}
	}
	for _, m := range runnerPackageRe.FindAllStringSubmatch(line, -1) {
		pkg := "scripts/check/" + m[1]
		if _, err := os.Stat(filepath.Join(rootDir, filepath.FromSlash(pkg))); err != nil {
			continue // another module's package
		}
		linked, err := runnerPackagesLinkedFrom(filepath.Join(rootDir, "scripts", "check"), m[1])
		if err != nil {
			return err
		}
		for _, p := range append(linked, m[1]) {
			reads["scripts/check/"+p+"/**"] = reader
		}
		reads["scripts/check/go.mod"], reads["scripts/check/go.sum"] = reader, reader
	}
	return nil
}

func validateLaneCheckInputs(rootDir, ciYml string) []string {
	jobs := extractWorkflowJobs(ciYml)
	filters := parseCIFilters(ciYml)
	outputToFilter := map[string]string{}
	for k, v := range jobOutputs(jobs["changes"]) {
		if m := filterOutputRefRe.FindStringSubmatch(v); m != nil && !strings.HasSuffix(k, "-changed") {
			outputToFilter[k] = m[1]
		}
	}
	sources := LoadRunnerSources(rootDir)

	var ids []string
	for id := range jobs {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	var violations []string
	for _, id := range ids {
		lane := jobLaneFile(jobs[id])
		if lane == "" || lane == "light-lane.yml" {
			continue
		}
		var patterns []string
		for _, line := range jobs[id] {
			for _, m := range changesOutputRefRe.FindAllStringSubmatch(line, -1) {
				if f, ok := outputToFilter[m[1]]; ok {
					patterns = append(patterns, filters[f]...)
				}
			}
		}
		missing, err := laneInputsMissingFrom(rootDir, lane, patterns, sources)
		if err != nil {
			violations = append(violations, fmt.Sprintf("couldn't read %s: %v", lane, err))
			continue
		}
		violations = append(violations, describeMissingLaneInputs(id, lane, missing)...)
	}
	return violations
}

// laneInputsMissingFrom maps each input a lane reads that its filter patterns don't cover to
// whoever reads it (its checks by ID, or the lane's own steps).
func laneInputsMissingFrom(rootDir, lane string, patterns []string, sources *RunnerSourceIndex) (map[string][]string, error) {
	checkIDs, err := laneFileCheckIDs(rootDir, lane)
	if err != nil {
		return nil, err
	}
	missing := map[string][]string{}
	need := func(in, reader string) {
		if strings.HasPrefix(in, "!") {
			return // an exclusion only narrows the set
		}
		if _, narrowed := laneCheckNarrowedInputs[lane][in]; narrowed {
			return
		}
		if !filterCoversInput(patterns, in) {
			missing[in] = append(missing[in], reader)
		}
	}
	for _, in := range laneExtraInputs[lane] {
		need(in, "the lane's own steps")
	}
	runnerReads, err := laneRunnerReads(rootDir, lane, sources)
	if err != nil {
		return nil, err
	}
	for in, reader := range runnerReads {
		need(in, reader)
	}
	for _, cid := range checkIDs {
		def := ciCoverageLookup(cid)
		if def == nil {
			continue // rule 1 reports an unknown name
		}
		for _, in := range inputs(def.Inputs, GlobalInputs, sources.For(def.ID)) {
			need(in, def.ID)
		}
	}
	return missing, nil
}

func describeMissingLaneInputs(job, lane string, missing map[string][]string) []string {
	var ins []string
	for in := range missing {
		ins = append(ins, in)
	}
	sort.Strings(ins)
	var out []string
	for _, in := range ins {
		readers := missing[in]
		sort.Strings(readers)
		out = append(out, fmt.Sprintf(
			"ci.yml: job `%s` runs `%s`, whose filters miss `%s` (read by %s), so a change there skips the lane, and a lane marker can vouch for a tree it never saw; add it to the filter",
			job, lane, in, strings.Join(compactStrings(readers), ", ")))
	}
	return out
}

func compactStrings(s []string) []string {
	var out []string
	for i, v := range s {
		if i == 0 || v != s[i-1] {
			out = append(out, v)
		}
	}
	return out
}
