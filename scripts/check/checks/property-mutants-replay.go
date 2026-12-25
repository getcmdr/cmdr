package checks

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
)

// replaySuite is a list of committed programs, one `#[test]` each, that a
// harness replays under one judge.
type replaySuite struct {
	// name is the property: `replay:<name>`.
	name string
	// pkg is the crate whose unit tests hold the seeds.
	pkg string
	// file lists them, a `<seed>: <program> => <ends>;` line apiece.
	file string
	// module is the seeds' module path, as nextest spells it.
	module string
}

// replaySuites lists every suite. The local-disk write sequences are no fuzz
// target (they run on the real disk, and only a hand-run hunt draws new ones),
// so their judge proves it can fail here.
var replaySuites = []replaySuite{{
	name:   "local_sequences",
	pkg:    "cmdr-operations",
	file:   "crates/cmdr-operations/src/fuzzing/local/seeds_tests.rs",
	module: "fuzzing::local::seeds_tests",
}}

// replayPropertyKind: every suite is a property, and a record's `input` names
// the one seed that catches its mutant.
var replayPropertyKind = propertyKind{
	name: "replay",
	properties: func(rootDir string) ([]string, error) {
		var names []string
		for _, suite := range replaySuites {
			if fileExists(filepath.Join(rootDir, filepath.FromSlash(suite.file))) {
				names = append(names, suite.name)
			}
		}
		return names, nil
	},
	checkRecord: checkReplayMutantRecord,
	prepare:     EnsureCargoNextest,
	run:         runReplayMutantCatcher,
}

// replaySuiteOf finds the record's suite.
func replaySuiteOf(r mutantRecord) (replaySuite, bool) {
	_, name := r.kindAndName()
	at := slices.IndexFunc(replaySuites, func(s replaySuite) bool { return s.name == name })
	if at < 0 {
		return replaySuite{}, false
	}
	return replaySuites[at], true
}

// checkReplayMutantRecord: the record names a seed its suite still lists.
func checkReplayMutantRecord(rootDir string, r mutantRecord) []string {
	suite, ok := replaySuiteOf(r)
	if !ok {
		return nil // `checkMutantRecord` already says there's no such property.
	}
	if r.Input == "" {
		return []string{"`input` is empty; a replay record names the seed that catches it"}
	}
	data, err := os.ReadFile(filepath.Join(rootDir, filepath.FromSlash(suite.file)))
	if err != nil {
		return []string{fmt.Sprintf("`%s` can't be read: %v", suite.file, err)}
	}
	if !regexp.MustCompile(`(?m)^\s+` + regexp.QuoteMeta(r.Input) + `:`).Match(data) {
		return []string{fmt.Sprintf("`input` %q isn't a seed `%s` lists", r.Input, suite.file)}
	}
	return nil
}

// runReplayMutantCatcher replays the record's one seed in tree. A red nextest
// after a good build is the property failing.
func runReplayMutantCatcher(tree string, r mutantRecord) (mutantRun, error) {
	suite, ok := replaySuiteOf(r)
	if !ok {
		return mutantRun{}, fmt.Errorf("no replay suite named %q", r.Property)
	}
	filter := fmt.Sprintf("test(=%s::%s)", suite.module, r.Input)
	if output, err := RunCommand(replayNextest(tree, suite.pkg, "--no-run"), true); err != nil {
		return mutantRun{}, fmt.Errorf("the seeds don't build\n%s", indentOutput(trimBuildNoise(output)))
	}
	output, err := RunCommand(replayNextest(tree, suite.pkg, "-E", filter), true)
	var exitErr *exec.ExitError
	switch {
	case err == nil:
		return mutantRun{output: output}, nil
	case errors.As(err, &exitErr):
		return mutantRun{failed: true, output: output}, nil
	default:
		return mutantRun{}, fmt.Errorf("couldn't run the seed: %w", err)
	}
}

// replayNextest runs pkg's unit tests in tree, built in the mirror's own target
// dir, so a mutant's artifacts never meet the checkout's.
func replayNextest(tree string, pkg string, args ...string) *exec.Cmd {
	cmd := exec.Command("cargo", append([]string{"nextest", "run", "--locked", "-p", pkg, "--lib"}, args...)...)
	cmd.Dir = tree
	cmd.Env = append(cmd.Environ(), "CARGO_TARGET_DIR="+filepath.Join(cargoTargetDir(tree), "replay"))
	return cmd
}
