package checks

import (
	"fmt"
	"os"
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
	build:       mutantTestBuild(replayMutantTest),
	run:         mutantTestRun(replayMutantTest),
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

// replayMutantTest is the one seed a record replays.
func replayMutantTest(_ string, r mutantRecord) (mutantTest, error) {
	suite, ok := replaySuiteOf(r)
	if !ok {
		return mutantTest{}, fmt.Errorf("no replay suite named %q", r.Property)
	}
	return mutantTest{pkg: suite.pkg, filter: fmt.Sprintf("test(=%s::%s)", suite.module, r.Input)}, nil
}
