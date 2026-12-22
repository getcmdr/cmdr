package main

// What a CI run covered, and which of its two shards covered it.
//
// On a pull request the Windows test jobs run only the crates the change can affect (`CMDR_RUST_TEST_SCOPE`, from
// `scripts/check`'s `--print-rust-test-scope`). Each records that value beside its JUnit report, so the ratchet, here
// or later through `-run`, never reads an out-of-scope listed test as "didn't run".
//
// The suite runs as two shards on two runners: the app crate, whose test binary is most of the build, and every other
// crate. The second is defined as "not the first", so a new crate can't fall between them.

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const (
	// scopeFile sits beside `junit.xml`, in the job's report dir and in the `windows-test-report` artifact.
	scopeFile = "scope.txt"
	// scopeAll is the scope value of a run that covers every crate.
	scopeAll = "all"
	// scopeNone is the scope value of a change that affects no crate, and the filter of a shard with nothing to run.
	scopeNone = "none"
)

// scope is the crates a run covered. The zero value is every crate.
type scope struct {
	crates []string
	// none is a change that affects no crate, so nothing ran.
	none bool
}

func (s scope) all() bool { return len(s.crates) == 0 && !s.none }

func (s scope) String() string {
	switch {
	case s.none:
		return scopeNone
	case s.all():
		return scopeAll
	default:
		return strings.Join(s.crates, ", ")
	}
}

func (s scope) covers(crate string) bool { return s.all() || slices.Contains(s.crates, crate) }

// filter is the nextest filterset for the scope, or "" for every crate. nextest refuses a name no package has.
func (s scope) filter() string {
	clauses := make([]string, 0, len(s.crates))
	for _, crate := range s.crates {
		clauses = append(clauses, "package(="+crate+")")
	}
	return strings.Join(clauses, " + ")
}

// shard is one of the two halves the suite runs in.
type shard string

const (
	shardApp    shard = "app"
	shardCrates shard = "crates"
	// appCrate is the one crate the app shard runs.
	appCrate = "cmdr"
)

var shards = []shard{shardApp, shardCrates}

// holds says whether the shard runs a crate's tests: exactly one shard does, for any crate.
func (s shard) holds(crate string) bool { return (crate == appCrate) == (s == shardApp) }

// part is the nextest filterset for the shard's part of a run's scope. The bool is false when the scope leaves the
// shard nothing to run.
func (s shard) part(run scope) (string, bool) {
	if run.all() {
		if s == shardApp {
			return "package(=" + appCrate + ")", true
		}
		return "not package(=" + appCrate + ")", true
	}
	var own scope
	for _, crate := range run.crates {
		if s.holds(crate) {
			own.crates = append(own.crates, crate)
		}
	}
	return own.filter(), len(own.crates) > 0
}

// reportDir is the shard's artifact name, and the dir its report lands in when one is downloaded.
func (s shard) reportDir() string { return "windows-test-report-" + string(s) }

// readShards merges the shards' reports under dir into the run's one report. It refuses whatever could hide a test
// that never ran: a missing shard, a shard with something in scope and no test in its report, shards that disagree on
// the scope, and a test in the wrong shard's report.
func readShards(dir string) (report, error) {
	merged := report{Ran: map[testID]bool{}}
	for i, s := range shards {
		shardDir := filepath.Join(dir, s.reportDir())
		raw, err := os.ReadFile(filepath.Join(shardDir, scopeFile))
		if err != nil {
			return report{}, fmt.Errorf("the %s shard left no scope, so its report can't be judged: %w", s, err)
		}
		covered, err := parseScope(string(raw))
		if err != nil {
			return report{}, err
		}
		if i == 0 {
			merged.Scope = covered
		} else if merged.Scope.String() != covered.String() {
			return report{}, fmt.Errorf("the shards ran different scopes: %s and %s", merged.Scope, covered)
		}
		if _, any := s.part(covered); !any {
			continue
		}
		r, err := loadReport(filepath.Join(shardDir, "junit.xml"))
		if err != nil {
			return report{}, err
		}
		for id := range r.Ran {
			if !s.holds(id.Crate) {
				return report{}, fmt.Errorf("%s `%s` ran in the %s shard, which doesn't hold its crate", id.Crate, id.Test, s)
			}
			merged.Ran[id] = true
		}
		merged.Failures = append(merged.Failures, r.Failures...)
		merged.SelfSkipped = append(merged.SelfSkipped, r.SelfSkipped...)
		merged.Flaky = append(merged.Flaky, r.Flaky...)
	}
	return merged, nil
}

// parseScope reads a `CMDR_RUST_TEST_SCOPE` value: "all", "none", or a list of crates.
func parseScope(raw string) (scope, error) {
	fields := strings.Fields(raw)
	if len(fields) == 1 && fields[0] == scopeAll {
		return scope{}, nil
	}
	if len(fields) == 1 && fields[0] == scopeNone {
		return scope{none: true}, nil
	}
	if len(fields) == 0 || slices.Contains(fields, scopeAll) || slices.Contains(fields, scopeNone) {
		return scope{}, fmt.Errorf("scope %q: want %q, %q, or a list of crates", raw, scopeAll, scopeNone)
	}
	slices.Sort(fields)
	return scope{crates: fields}, nil
}

// readScope reads the scope recorded in a report's dir. No file is a full run, which judges every entry.
func readScope(dir string) (scope, error) {
	data, err := os.ReadFile(filepath.Join(dir, scopeFile))
	if errors.Is(err, fs.ErrNotExist) {
		return scope{}, nil
	}
	if err != nil {
		return scope{}, err
	}
	return parseScope(string(data))
}

// joinFilters is the filterset both sides select, either of which may be "" (everything).
func joinFilters(a, b string) string {
	if a == "" || b == "" {
		return a + b
	}
	return "(" + a + ") & (" + b + ")"
}
