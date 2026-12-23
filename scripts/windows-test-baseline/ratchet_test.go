package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func entry(test string, status listStatus) listEntry {
	return listEntry{ID: testID{Crate: "cmdr-fs", Test: test}, Status: status, Reason: "a reason"}
}

func runOf(passed []string, failed []string, selfSkipped []string) report {
	r := report{Ran: map[testID]bool{}}
	for _, name := range passed {
		r.Ran[testID{"cmdr-fs", name}] = true
	}
	for _, name := range failed {
		id := testID{"cmdr-fs", name}
		r.Ran[id] = true
		r.Failures = append(r.Failures, failure{ID: id, Text: "panicked at src/a.rs:1:2:\nboom"})
	}
	for _, name := range selfSkipped {
		id := testID{"cmdr-fs", name}
		r.Ran[id] = true
		r.SelfSkipped = append(r.SelfSkipped, id)
	}
	return r
}

func TestARunMatchingItsListIsClean(t *testing.T) {
	list := []listEntry{entry("a", statusFails), entry("b", statusFlaky), entry("c", statusBuilder)}
	if v := judge(list, runOf([]string{"b", "ok"}, []string{"a"}, nil)); !v.clean() {
		t.Fatalf("got %+v", v)
	}
	// A flaky entry may fail too.
	if v := judge(list, runOf([]string{"ok"}, []string{"a", "b"}, nil)); !v.clean() {
		t.Fatalf("got %+v", v)
	}
}

func TestEachMismatchIsNamed(t *testing.T) {
	list := []listEntry{entry("fixed", statusFails), entry("renamed", statusFails), entry("still", statusFails)}
	v := judge(list, runOf([]string{"fixed"}, []string{"still", "new"}, []string{"linkless"}))
	if len(v.Regressions) != 1 || v.Regressions[0].ID.Test != "new" {
		t.Errorf("regressions: %+v", v.Regressions)
	}
	if len(v.NowPassing) != 1 || v.NowPassing[0].Test != "fixed" {
		t.Errorf("now passing: %+v", v.NowPassing)
	}
	if len(v.Stale) != 1 || v.Stale[0].Test != "renamed" {
		t.Errorf("stale: %+v", v.Stale)
	}
	if len(v.SelfSkipped) != 1 || v.SelfSkipped[0].Test != "linkless" {
		t.Errorf("self-skipped: %+v", v.SelfSkipped)
	}
}

func TestTighteningIsFreeAndLooseningTakesAReason(t *testing.T) {
	list := []listEntry{entry("fixed", statusFails), entry("still", statusFails)}
	r := runOf([]string{"fixed"}, []string{"still", "new"}, nil)
	tight := tighten(list, judge(list, r), "")
	if len(tight) != 1 || tight[0].ID.Test != "still" {
		t.Fatalf("tightened without a reason: %+v", tight)
	}
	if v := judge(tight, r); v.clean() {
		t.Fatal("the new failure must still show until it's listed with a reason")
	}
	loose := tighten(list, judge(list, r), "app paths")
	if v := judge(loose, r); !v.clean() {
		t.Fatalf("got %+v", v)
	}
	for _, e := range loose {
		if e.ID.Test == "new" && (e.Status != statusFails || e.Reason != "app paths") {
			t.Fatalf("new entry: %+v", e)
		}
	}
}

func TestTheListRoundTripsWithItsPreamble(t *testing.T) {
	data := "# what this is\n" + listHeader + "\ncmdr-fs\tb\tfails\twhy b\ncmdr\ta\tbuilder\tno second drive\n"
	entries, err := readList(strings.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := writeList(&out, readPreamble(data), entries); err != nil {
		t.Fatal(err)
	}
	want := "# what this is\n" + listHeader + "\ncmdr\ta\tbuilder\tno second drive\ncmdr-fs\tb\tfails\twhy b\n"
	if out.String() != want {
		t.Fatalf("got:\n%s\nwant:\n%s", out.String(), want)
	}
}

func TestAnEntryWithoutAReasonIsRefused(t *testing.T) {
	if _, err := readList(strings.NewReader("cmdr-fs\ta\tfails\t \n")); err == nil {
		t.Fatal("want an error")
	}
	if _, err := readList(strings.NewReader("cmdr-fs\ta\tbroken\twhy\n")); err == nil {
		t.Fatal("want an error for an unknown status")
	}
}

func TestTheBuilderFilterLeavesOnlyBuilderEntriesOut(t *testing.T) {
	got := builderFilter([]listEntry{entry("a", statusFails), entry("x::y", statusBuilder)})
	if got != "not ((package(cmdr-fs) & test(=x::y)))" {
		t.Fatalf("got %q", got)
	}
	if builderFilter([]listEntry{entry("a", statusFails)}) != "" {
		t.Fatal("no builder entry, no filter")
	}
}

// nextest's JUnit for a run with retries: a pass after a failed try carries `flakyFailure`, a failure on every try
// carries `failure` plus a `rerunFailure` per retry.
const retriedJUnit = `<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="3" failures="1" errors="0">
  <testsuite name="cmdr-index" tests="3" failures="1">
    <testcase name="store::tests::flips" classname="cmdr-index"><flakyFailure message="timeout" type="test timeout"/><system-out>running 1 test</system-out></testcase>
    <testcase name="store::tests::always" classname="cmdr-index"><failure message="boom" type="test failure"/><rerunFailure message="boom" type="test failure"/><rerunFailure message="boom" type="test failure"/></testcase>
    <testcase name="store::tests::fine" classname="cmdr-index"/>
  </testsuite>
</testsuites>`

func writeJUnit(t *testing.T, xml string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "junit.xml")
	if err := os.WriteFile(path, []byte(xml), 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestARetriedRunReadsPassesOnARetryApartFromFailures(t *testing.T) {
	r, err := readReport(writeJUnit(t, retriedJUnit))
	if err != nil {
		t.Fatal(err)
	}
	if len(r.Failures) != 1 || r.Failures[0].ID.Test != "store::tests::always" {
		t.Fatalf("failures: %+v", r.Failures)
	}
	if len(r.Flaky) != 1 || r.Flaky[0].ID.Test != "store::tests::flips" {
		t.Fatalf("flaky: %+v", r.Flaky)
	}
	if len(r.Ran) != 3 {
		t.Fatalf("ran: %v", r.Ran)
	}
}

// The failed try is the only place the cause shows, so the summary and the annotation both carry its panic.
func TestAPassOnARetrySaysWhyTheFailedTryFailed(t *testing.T) {
	r, err := readReport(writeJUnit(t, `<testsuites><testsuite name="cmdr-operations">
    <testcase name="trash::tests::flips"><flakyFailure type="test failure"><system-err>thread &apos;trash::tests::flips&apos; panicked at src\trash.rs:46:18:
no Recycle Bin</system-err></flakyFailure></testcase>
  </testsuite></testsuites>`))
	if err != nil {
		t.Fatal(err)
	}
	v := judge(nil, r)
	var summary, annotations strings.Builder
	writeVerdict(&summary, nil, v)
	annotate(&annotations, v, false)
	for _, out := range []string{summary.String(), annotations.String()} {
		if !strings.Contains(out, "trash::tests::flips") || !strings.Contains(out, ": no Recycle Bin\n") {
			t.Fatalf("the cause is missing:\n%s", out)
		}
	}
}

// nextest types a timeout, so output that only mentions one can't pass for it: an abort says it aborted. The markup is
// what cargo-nextest 0.9.154 writes.
func TestACauseWithoutAPanicIsReadFromNextestsOwnWords(t *testing.T) {
	r, err := readReport(writeJUnit(t, `<testsuites><testsuite name="cmdr-fs">
    <testcase name="aborts"><flakyFailure message="process aborted with signal 6 (SIGABRT)" type="test abort">process aborted with signal 6 (SIGABRT)<system-err>the connection timeout is 30 s</system-err></flakyFailure></testcase>
    <testcase name="exits"><flakyFailure type="test failure with exit code 3"><system-err></system-err></flakyFailure></testcase>
    <testcase name="hangs"><flakyFailure type="test timeout"><system-out>running 1 test</system-out></flakyFailure></testcase>
    <testcase name="refuses"><failure message="Error: &quot;bad drive&quot;" type="test failure with exit code 101">Error: &quot;bad drive&quot;</failure><system-err>a timeout setting</system-err></testcase>
  </testsuite></testsuites>`))
	if err != nil {
		t.Fatal(err)
	}
	var summary strings.Builder
	writeVerdict(&summary, nil, judge(nil, r))
	for _, want := range []string{
		"`aborts`: process aborted with signal 6 (SIGABRT)\n",
		"`exits`: test failure with exit code 3\n",
		"`hangs`: timed out\n",
		"`refuses`: Error: \"bad drive\"\n",
	} {
		if !strings.Contains(summary.String(), want) {
			t.Errorf("missing %q in:\n%s", want, summary.String())
		}
	}
}

func TestAListedFailureThatPassesOnARetryStillFails(t *testing.T) {
	list := []listEntry{entry("a", statusFails)}
	r := runOf(nil, nil, nil)
	r.Ran[testID{"cmdr-fs", "a"}] = true
	r.Flaky = []failure{{ID: testID{"cmdr-fs", "a"}}}
	if v := judge(list, r); !v.clean() {
		t.Fatalf("a listed failure that failed once and then passed isn't fixed: %+v", v)
	}
}

func TestAnUnlistedPassOnARetryIsNamedLoudlyButStaysGreen(t *testing.T) {
	r := runOf([]string{"b"}, nil, nil)
	r.Flaky = []failure{{ID: testID{"cmdr-fs", "b"}}}
	v := judge(nil, r)
	if !v.clean() {
		t.Fatalf("a pass on a retry must not block a landing: %+v", v)
	}
	if len(v.Flaky) != 1 || v.Flaky[0].ID.Test != "b" {
		t.Fatalf("flaky: %+v", v.Flaky)
	}
	var out bytes.Buffer
	writeVerdict(&out, nil, v)
	if !strings.Contains(out.String(), "Passed on a retry (1)") || !strings.Contains(out.String(), "cmdr-fs `b`") {
		t.Fatalf("verdict:\n%s", out.String())
	}
	// A listed flaky entry that flipped is what the entry says, so it's not named again.
	if v := judge([]listEntry{entry("b", statusFlaky)}, r); len(v.Flaky) != 0 {
		t.Fatalf("flaky: %+v", v.Flaky)
	}
}

func TestATestNamedTwiceInTheReportIsRefused(t *testing.T) {
	twice := `<testsuites><testsuite name="cmdr-fs"><testcase name="a"/></testsuite><testsuite name="cmdr-fs::integration"><testcase name="a"/></testsuite></testsuites>`
	if _, err := readReport(writeJUnit(t, twice)); err == nil {
		t.Fatal("two binaries of one crate with one test name can't be told apart on the list: want an error")
	}
}

func TestAMismatchNamesTheExactCommandForThisRun(t *testing.T) {
	t.Setenv("GITHUB_RUN_ID", "44941795618")
	v := judge([]listEntry{entry("fixed", statusFails)}, runOf([]string{"fixed"}, nil, nil))
	var out bytes.Buffer
	writeVerdict(&out, []listEntry{entry("fixed", statusFails)}, v)
	if !strings.Contains(out.String(), "go -C scripts/windows-test-baseline run . ratchet -run 44941795618 -write") {
		t.Fatalf("verdict:\n%s", out.String())
	}
}

func TestAnEmptyOrMissingReportFails(t *testing.T) {
	if _, err := loadRun(writeJUnit(t, `<testsuites name="nextest-run" tests="0"></testsuites>`), "", ""); err == nil {
		t.Fatal("a report where nothing ran must fail")
	}
	if _, err := loadRun(filepath.Join(t.TempDir(), "absent.xml"), "", ""); err == nil {
		t.Fatal("a missing report must fail")
	}
	if _, err := loadRun(writeJUnit(t, `<testsuites><testsuite name="cmdr"><testcase name="a">`), "", ""); err == nil {
		t.Fatal("a truncated report must fail")
	}
}

func TestAScopedRunDoesntJudgeTheCratesItLeftOut(t *testing.T) {
	inScope, outOfScope := entry("gone", statusFails), entry("x", statusFails)
	outOfScope.ID.Crate = "cmdr-index"
	list := []listEntry{inScope, outOfScope}
	r := runOf([]string{"ok"}, nil, nil)
	r.Scope = scope{crates: []string{"cmdr-fs"}}
	v := judge(list, r)
	if len(v.Stale) != 1 || v.Stale[0] != inScope.ID || v.OutOfScope != 1 {
		t.Fatalf("only the covered crate's missing test is stale: %+v", v)
	}
	// Rewriting from a scoped run must not drop what the run never looked at.
	if tight := tighten(list, v, ""); len(tight) != 1 || tight[0].ID != outOfScope.ID {
		t.Fatalf("tightened: %+v", tight)
	}
	// The same report without a scope is a full run, where a listed test that didn't run is stale.
	r.Scope = scope{}
	if v := judge(list, r); len(v.Stale) != 2 || v.OutOfScope != 0 {
		t.Fatalf("full run: %+v", v)
	}
}

func TestAnImprovementBlocksOnlyAStrictRun(t *testing.T) {
	list := []listEntry{entry("fixed", statusFails), entry("gone", statusFails)}
	better := judge(list, runOf([]string{"fixed"}, nil, nil))
	if better.red(false) {
		t.Error("a list that can shrink must not block a PR")
	}
	if !better.red(true) {
		t.Error("the nightly must go red on it, or the list rots")
	}
	for name, v := range map[string]verdict{
		"a new failure": judge(list, runOf([]string{"fixed"}, []string{"new"}, nil)),
		"a self-skip":   judge(list, runOf([]string{"fixed"}, nil, []string{"linkless"})),
	} {
		if !v.red(false) {
			t.Errorf("%s must block every run", name)
		}
	}
	var out bytes.Buffer
	annotate(&out, better, false)
	if !strings.HasPrefix(out.String(), "::warning ") {
		t.Errorf("annotation: %s", out.String())
	}
	out.Reset()
	annotate(&out, better, true)
	if !strings.HasPrefix(out.String(), "::error ") {
		t.Errorf("strict annotation: %s", out.String())
	}
}

func TestTheScopeRecordedBesideTheReportIsRead(t *testing.T) {
	path := writeJUnit(t, retriedJUnit)
	r, err := loadRun(path, "", "")
	if err != nil || !r.Scope.all() {
		t.Fatalf("no scope file means a full run: %+v, %v", r.Scope, err)
	}
	record := func(value string) {
		if err := os.WriteFile(filepath.Join(filepath.Dir(path), scopeFile), []byte(value), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	record("cmdr cmdr-index\r\n")
	if r, err = loadRun(path, "", ""); err != nil || !r.Scope.covers("cmdr-index") || r.Scope.covers("cmdr-fs") {
		t.Fatalf("scope: %+v, %v", r.Scope, err)
	}
	// A report of tests the scope leaves out was recorded beside another run's scope.
	record("cmdr\n")
	if _, err = loadRun(path, "", ""); err == nil {
		t.Fatal("want an error")
	}
	record("\n")
	if _, err = loadRun(path, "", ""); err == nil {
		t.Fatal("an empty scope says nothing about what ran: want an error")
	}
}

func TestEachShardFiltersItsPartOfTheScope(t *testing.T) {
	builder := []listEntry{entry("x", statusBuilder)}
	const noBuilder = "(not ((package(cmdr-fs) & test(=x))))"
	for _, tc := range []struct {
		shard shard
		scope string
		list  []listEntry
		want  string
	}{
		{shardApp, "all", nil, "package(=cmdr)"},
		{shardCrates, "all", nil, "not package(=cmdr)"},
		{shardCrates, "all", builder, noBuilder + " & (not package(=cmdr))"},
		{shardApp, "cmdr cmdr-fs", nil, "package(=cmdr)"},
		{shardCrates, "cmdr cmdr-fs cmdr-sort", builder, noBuilder + " & (package(=cmdr-fs) + package(=cmdr-sort))"},
		{shardCrates, "cmdr", builder, "none"},
		{shardApp, "cmdr-demo", nil, "none"},
		{shardApp, "none", nil, "none"},
		{shardCrates, "none", nil, "none"},
	} {
		var out bytes.Buffer
		if err := printFilter(&out, tc.list, tc.shard, tc.scope); err != nil {
			t.Fatal(err)
		}
		if got := strings.TrimSpace(out.String()); got != tc.want {
			t.Errorf("%s of %q: got %q, want %q", tc.shard, tc.scope, got, tc.want)
		}
	}
	for _, bad := range []string{"", "cmdr all", "none cmdr"} {
		if err := printFilter(&bytes.Buffer{}, nil, shardApp, bad); err == nil {
			t.Errorf("scope %q: want an error", bad)
		}
	}
	if err := printFilter(&bytes.Buffer{}, nil, "both", "all"); err == nil {
		t.Error("an unknown shard: want an error")
	}
}

// shardDir lays out both shards' downloaded artifacts: each a scope and, unless empty, a JUnit report.
func shardDir(t *testing.T, scopes, junits map[shard]string) string {
	t.Helper()
	dir := t.TempDir()
	for _, s := range shards {
		own := filepath.Join(dir, s.reportDir())
		if err := os.MkdirAll(own, 0o700); err != nil {
			t.Fatal(err)
		}
		for name, data := range map[string]string{scopeFile: scopes[s], "junit.xml": junits[s]} {
			if data == "" {
				continue
			}
			if err := os.WriteFile(filepath.Join(own, name), []byte(data), 0o600); err != nil {
				t.Fatal(err)
			}
		}
	}
	return dir
}

func suite(crate, test string) string {
	return `<testsuites><testsuite name="` + crate + `"><testcase name="` + test + `"/></testsuite></testsuites>`
}

func TestTheShardsMergeIntoOneRun(t *testing.T) {
	both := func(value string) map[shard]string { return map[shard]string{shardApp: value, shardCrates: value} }
	r, err := loadRun("", shardDir(t, both("all\n"), map[shard]string{shardApp: suite("cmdr", "a"), shardCrates: suite("cmdr-fs", "b")}), "")
	if err != nil {
		t.Fatal(err)
	}
	if !r.Scope.all() || !r.Ran[testID{"cmdr", "a"}] || !r.Ran[testID{"cmdr-fs", "b"}] {
		t.Fatalf("merged: %+v", r)
	}
	// A shard the scope leaves empty has no report, and that's fine.
	if r, err = loadRun("", shardDir(t, both("cmdr"), map[shard]string{shardApp: suite("cmdr", "a")}), ""); err != nil || len(r.Ran) != 1 {
		t.Fatalf("app only: %+v, %v", r, err)
	}
	if r, err = loadRun("", shardDir(t, both("none"), nil), ""); err != nil || !judge([]listEntry{entry("a", statusFails)}, r).clean() {
		t.Fatalf("nothing affected: %+v, %v", r, err)
	}
}

func TestAShardThatCouldHideATestIsRefused(t *testing.T) {
	app, crates := suite("cmdr", "a"), suite("cmdr-fs", "b")
	for name, tc := range map[string]struct{ scopes, junits map[shard]string }{
		"a shard with something to run and no report": {
			map[shard]string{shardApp: "all", shardCrates: "all"}, map[shard]string{shardApp: app}},
		"a shard whose report ran nothing": {
			map[shard]string{shardApp: "all", shardCrates: "all"}, map[shard]string{shardApp: app, shardCrates: "<testsuites/>"}},
		"a shard that left no scope": {
			map[shard]string{shardApp: "all"}, map[shard]string{shardApp: app, shardCrates: crates}},
		"shards of different scopes": {
			map[shard]string{shardApp: "all", shardCrates: "cmdr"}, map[shard]string{shardApp: app}},
		"a test in the wrong shard": {
			map[shard]string{shardApp: "all", shardCrates: "all"}, map[shard]string{shardApp: app, shardCrates: suite("cmdr", "b")}},
	} {
		if _, err := loadRun("", shardDir(t, tc.scopes, tc.junits), ""); err == nil {
			t.Errorf("%s: want an error", name)
		}
	}
}
