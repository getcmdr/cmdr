package main

// The CI ratchet: the Windows test job's known-failures list (`ci-known-failures.tsv` beside this file), checked
// against the job's nextest JUnit report, and rewritten from one. A new failure fails the job, and joining the list
// takes a stated reason (`-write -add REASON`). The list may only shrink on its own: a listed test that passes, or no
// longer exists, is a warning on a PR and fails a `-strict` run (the nightly) until the list drops it, which
// `ratchet -write` does for free. A PR run covers only the crates it can affect (`scope.go`), and the list is judged
// for those alone. `docs/tooling/ci.md` § Windows lane.

import (
	"bufio"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"sort"
	"strings"
)

// listStatus is what the list says about one test.
type listStatus string

const (
	// statusFails: the test fails on the hosted runner today. Passing turns a `-strict` run red until the entry goes.
	statusFails listStatus = "fails"
	// statusFlaky: the test passes and fails across runs on the same tree. Neither outcome turns the job red.
	statusFlaky listStatus = "flaky"
	// statusBuilder: the hosted runner can't give the test what it needs (a real second drive, a folder mount, a
	// privilege), so CI leaves it out of the run and the Windows builder covers it.
	statusBuilder listStatus = "builder"
)

// listEntry is one line of the known-failures list.
type listEntry struct {
	ID     testID
	Status listStatus
	Reason string
}

const listHeader = "crate\ttest\tstatus\treason"

// readList parses the list: a header, then one tab-separated entry per line. `#` lines are comments.
func readList(r io.Reader) ([]listEntry, error) {
	var entries []listEntry
	seen := map[testID]bool{}
	scanner := bufio.NewScanner(r)
	scanner.Buffer(make([]byte, 1<<20), 1<<20)
	lineNo := 0
	for scanner.Scan() {
		lineNo++
		line := scanner.Text()
		if line == "" || strings.HasPrefix(line, "#") || line == listHeader {
			continue
		}
		fields := strings.Split(line, "\t")
		if len(fields) != 4 {
			return nil, fmt.Errorf("line %d: want 4 tab-separated fields (%s), got %d", lineNo, listHeader, len(fields))
		}
		e := listEntry{ID: testID{Crate: fields[0], Test: fields[1]}, Status: listStatus(fields[2]), Reason: fields[3]}
		switch e.Status {
		case statusFails, statusFlaky, statusBuilder:
		default:
			return nil, fmt.Errorf("line %d: status %q isn't fails, flaky, or builder", lineNo, e.Status)
		}
		if strings.TrimSpace(e.Reason) == "" {
			return nil, fmt.Errorf("line %d: %s `%s` has no reason", lineNo, e.ID.Crate, e.ID.Test)
		}
		if seen[e.ID] {
			return nil, fmt.Errorf("line %d: %s `%s` is listed twice", lineNo, e.ID.Crate, e.ID.Test)
		}
		seen[e.ID] = true
		entries = append(entries, e)
	}
	return entries, scanner.Err()
}

// writeList writes the list sorted by crate and test, after the comment block that heads the committed file.
func writeList(w io.Writer, preamble []string, entries []listEntry) error {
	sort.Slice(entries, func(i, j int) bool {
		if entries[i].ID.Crate != entries[j].ID.Crate {
			return entries[i].ID.Crate < entries[j].ID.Crate
		}
		return entries[i].ID.Test < entries[j].ID.Test
	})
	bw := bufio.NewWriter(w)
	for _, line := range preamble {
		fmt.Fprintln(bw, line)
	}
	fmt.Fprintln(bw, listHeader)
	for _, e := range entries {
		fmt.Fprintf(bw, "%s\t%s\t%s\t%s\n", e.ID.Crate, e.ID.Test, e.Status, e.Reason)
	}
	return bw.Flush()
}

// readPreamble keeps the file's leading `#` lines, so a rewrite doesn't drop the explanation at its top.
func readPreamble(data string) []string {
	var out []string
	for _, line := range strings.Split(data, "\n") {
		if !strings.HasPrefix(line, "#") {
			break
		}
		out = append(out, line)
	}
	return out
}

// verdict is one run held against the list.
type verdict struct {
	// Regressions failed and aren't listed: the job's red.
	Regressions []failure
	// NowPassing are `fails` entries that ran and passed: the list should drop them.
	NowPassing []testID
	// Stale are `fails` and `flaky` entries of a crate the run covered that didn't run (renamed, removed, or gated
	// off): the list should drop them.
	Stale []testID
	// Unlisted self-skips passed by skipping themselves (no symlink privilege, say), so CI doesn't cover them: the
	// list must name them `builder`.
	SelfSkipped []testID
	// Flaky are unlisted tests that failed a try and passed on a retry: named loudly, never red, so a timing cell on a
	// busy runner can't block a landing. Listed `fails` entries among them still count as failing.
	Flaky []failure
	// Ran and Failed count the run, for the summary.
	Ran, Failed int
	// OutOfScope counts the `fails` and `flaky` entries the run didn't cover, so it says nothing about them.
	OutOfScope int
	// Scope is what the run covered.
	Scope scope
}

func (v verdict) clean() bool {
	return len(v.Regressions) == 0 && len(v.NowPassing) == 0 && len(v.Stale) == 0 && len(v.SelfSkipped) == 0
}

// red says whether the run fails its job. A new failure or a self-skip always does. A list that can only shrink does
// on a strict run alone: it's an improvement, so it doesn't cost a PR another CI cycle, and the nightly's strict run
// keeps the list from rotting.
func (v verdict) red(strict bool) bool {
	return len(v.Regressions) > 0 || len(v.SelfSkipped) > 0 || (strict && !v.clean())
}

func judge(entries []listEntry, r report) verdict {
	listed := map[testID]listEntry{}
	for _, e := range entries {
		listed[e.ID] = e
	}
	// A test that failed any try still fails, for a `fails` entry: a retry that passed doesn't fix it.
	failing := map[testID]bool{}
	v := verdict{Ran: len(r.Ran), Failed: len(r.Failures), Scope: r.Scope}
	for _, f := range r.Failures {
		failing[f.ID] = true
		if _, ok := listed[f.ID]; !ok {
			v.Regressions = append(v.Regressions, f)
		}
	}
	for _, f := range r.Flaky {
		failing[f.ID] = true
		if _, ok := listed[f.ID]; !ok {
			v.Flaky = append(v.Flaky, f)
		}
	}
	v.judgeListed(entries, r, failing)
	for _, id := range r.SelfSkipped {
		if e, ok := listed[id]; !ok || e.Status != statusBuilder {
			v.SelfSkipped = append(v.SelfSkipped, id)
		}
	}
	sortFailures(v.Regressions)
	sortFailures(v.Flaky)
	sortIDs(v.NowPassing)
	sortIDs(v.Stale)
	sortIDs(v.SelfSkipped)
	return v
}

func sortFailures(failures []failure) {
	sort.Slice(failures, func(i, j int) bool {
		a, b := failures[i].ID, failures[j].ID
		if a.Crate != b.Crate {
			return a.Crate < b.Crate
		}
		return a.Test < b.Test
	})
}

// causeOf is what a failure's text says went wrong, as `: <its first panic line>`, or "" when it says nothing.
func causeOf(f failure) string {
	line := firstPanic(f.Text)
	if line == "" && strings.Contains(f.Text, "timeout") {
		line = "timed out"
	}
	if line == "" {
		return ""
	}
	return ": " + line
}

// judgeListed sorts the listed tests the runner can cover: fixed, gone, or out of the run's scope.
func (v *verdict) judgeListed(entries []listEntry, r report, failing map[testID]bool) {
	for _, e := range entries {
		switch {
		case e.Status == statusBuilder:
		case !r.Ran[e.ID] && !r.Scope.covers(e.ID.Crate):
			v.OutOfScope++
		case !r.Ran[e.ID]:
			v.Stale = append(v.Stale, e.ID)
		case e.Status == statusFails && !failing[e.ID]:
			v.NowPassing = append(v.NowPassing, e.ID)
		}
	}
}

// tighten applies a verdict to the list: drops what passes now or no longer runs, and, given a reason, adds the
// regressions as `fails` and the unlisted self-skips as `builder`.
func tighten(entries []listEntry, v verdict, addReason string) []listEntry {
	drop := map[testID]bool{}
	for _, id := range v.NowPassing {
		drop[id] = true
	}
	for _, id := range v.Stale {
		drop[id] = true
	}
	out := make([]listEntry, 0, len(entries))
	for _, e := range entries {
		if !drop[e.ID] {
			out = append(out, e)
		}
	}
	if addReason == "" {
		return out
	}
	for _, f := range v.Regressions {
		out = append(out, listEntry{ID: f.ID, Status: statusFails, Reason: addReason})
	}
	index := map[testID]int{}
	for i, e := range out {
		index[e.ID] = i
	}
	for _, id := range v.SelfSkipped {
		if i, ok := index[id]; ok {
			out[i].Status, out[i].Reason = statusBuilder, addReason
			continue
		}
		out = append(out, listEntry{ID: id, Status: statusBuilder, Reason: addReason})
	}
	return out
}

// builderFilter is the nextest filterset that leaves every `builder` entry out of the run, or "" when there's none.
func builderFilter(entries []listEntry) string {
	var clauses []string
	for _, e := range entries {
		if e.Status == statusBuilder {
			clauses = append(clauses, fmt.Sprintf("(package(%s) & test(=%s))", e.ID.Crate, e.ID.Test))
		}
	}
	if len(clauses) == 0 {
		return ""
	}
	return "not (" + strings.Join(clauses, " | ") + ")"
}

// writeVerdict prints what a run found against the list, as Markdown (the job summary renders it).
func writeVerdict(w io.Writer, entries []listEntry, v verdict) {
	counts := map[listStatus]int{}
	for _, e := range entries {
		counts[e.Status]++
	}
	fmt.Fprintf(w, "**Windows tests**: %s ran, %s failed. The list holds %d `fails`, %d `flaky`, and %d `builder` entries.\n\n",
		thousands(v.Ran), thousands(v.Failed), counts[statusFails], counts[statusFlaky], counts[statusBuilder])
	if !v.Scope.all() {
		fmt.Fprintf(w, "Scoped to the crates this change can affect (%s), so %d listed entries of other crates weren't judged; the nightly runs everything.\n\n",
			v.Scope, v.OutOfScope)
	}
	section := func(title, hint string, ids []testID) {
		if len(ids) == 0 {
			return
		}
		fmt.Fprintf(w, "### %s (%d)\n\n%s\n\n", title, len(ids), hint)
		for _, id := range ids {
			fmt.Fprintf(w, "- %s `%s`\n", id.Crate, id.Test)
		}
		fmt.Fprintln(w)
	}
	if len(v.Flaky) > 0 {
		fmt.Fprintf(w, "### Passed on a retry (%d)\n\nGreen, but each failed a try first: a race or a timing cap a busy runner reaches. Fix it, or list it as `flaky` with why it flips.\n\n", len(v.Flaky))
		writeFailures(w, v.Flaky)
	}
	if v.clean() {
		fmt.Fprintln(w, "Every failure is on the list, and every listed failure still fails.")
		return
	}
	if len(v.Regressions) > 0 {
		fmt.Fprintf(w, "### Newly failing (%d)\n\nFix them, or list them with a reason (`ratchet -write -add REASON`).\n\n", len(v.Regressions))
		writeFailures(w, v.Regressions)
	}
	section("Listed as failing, passing now", "Tighten the list: `ratchet -write` drops them.", v.NowPassing)
	section("Listed but didn't run", "Renamed, removed, or gated off: `ratchet -write` drops them.", v.Stale)
	section("Passed by skipping themselves", "CI doesn't cover them; list them as `builder` with the missing capability as the reason.", v.SelfSkipped)
	fmt.Fprintf(w, "**The fix**: `%s`, then commit `scripts/windows-test-baseline/ci-known-failures.tsv` and push. %s (`docs/tooling/ci.md` § Windows lane).\n", rewriteCommand(v), rewriteHint(v))
}

// writeFailures lists tests as Markdown, each with what its failure said.
func writeFailures(w io.Writer, failures []failure) {
	for _, f := range failures {
		fmt.Fprintf(w, "- %s `%s`%s\n", f.ID.Crate, f.ID.Test, causeOf(f))
	}
	fmt.Fprintln(w)
}

// rewriteCommand is the one line that rewrites the list from this run: the run's own ID in CI, a placeholder elsewhere.
func rewriteCommand(v verdict) string {
	runID := os.Getenv("GITHUB_RUN_ID")
	if runID == "" {
		runID = "<run-id>"
	}
	cmd := "go -C scripts/windows-test-baseline run . ratchet -run " + runID + " -write"
	if len(v.Regressions) > 0 || len(v.SelfSkipped) > 0 {
		cmd += ` [-add "<reason>"]`
	}
	return cmd
}

func rewriteHint(v verdict) string {
	if len(v.Regressions) == 0 && len(v.SelfSkipped) == 0 {
		return "Only tightening is needed, which is free"
	}
	return "Without `-add` it only tightens, and the new failures stay red until fixed; `-add` lists them, which is loosening and needs David's OK"
}

// annotate prints the verdict's headline as GitHub workflow commands, so it shows on the run's page and in
// `gh run view` without opening the log.
func annotate(w io.Writer, v verdict, strict bool) {
	for _, f := range v.Flaky {
		fmt.Fprintf(w, "::warning title=Windows test passed on a retry::%s %s%s\n", f.ID.Crate, f.ID.Test, causeOf(f))
	}
	if v.clean() {
		return
	}
	if !v.red(strict) {
		fmt.Fprintf(w, "::warning title=The Windows known-failures list can shrink::%d listed but passing, %d listed but not run. Not blocking here, but the next nightly goes red on it. Fix: %s\n",
			len(v.NowPassing), len(v.Stale), rewriteCommand(v))
		return
	}
	fmt.Fprintf(w, "::error title=Windows tests don't match the known-failures list::%d newly failing, %d listed but passing, %d listed but not run, %d skipped themselves. Fix: %s\n",
		len(v.Regressions), len(v.NowPassing), len(v.Stale), len(v.SelfSkipped), rewriteCommand(v))
}

// runRatchet is `ratchet`: check a run against the list, or with `-write` rewrite the list from it; `-filter` prints
// the nextest filterset for a run: the scope's crates, without the `builder` entries.
func runRatchet(args []string, out io.Writer) error {
	fs := flag.NewFlagSet("ratchet", flag.ContinueOnError)
	list := fs.String("list", defaultListPath(), "the known-failures list")
	junit := fs.String("junit", "", "one nextest JUnit report (a whole run on the Windows builder)")
	reports := fs.String("reports", "", "a dir holding both CI shards' reports (windows-test-report-app, windows-test-report-crates)")
	runID := fs.String("run", "", "a CI run ID: download its `windows-test-report-*` artifacts with gh and read those")
	write := fs.Bool("write", false, "rewrite the list from the run instead of checking it")
	add := fs.String("add", "", "with -write: list the run's new failures (as fails) and unlisted self-skips (as builder) with this reason")
	filter := fs.Bool("filter", false, "print the nextest filterset for -shard and -scope that leaves the builder entries out (or `none` when the scope leaves the shard nothing), and exit")
	shardName := fs.String("shard", "", "with -filter: app or crates")
	scopeValue := fs.String("scope", scopeAll, "with -filter: the crates to run, as CMDR_RUST_TEST_SCOPE spells them")
	strict := fs.Bool("strict", false, "fail on a list that can shrink too, not only on new failures (the nightly)")
	summary := fs.String("summary", "", "also append the verdict as Markdown to this file (the job summary)")
	if err := fs.Parse(args); err != nil {
		return err
	}
	data, err := os.ReadFile(*list)
	if err != nil {
		return err
	}
	entries, err := readList(strings.NewReader(string(data)))
	if err != nil {
		return fmt.Errorf("%s: %w", *list, err)
	}
	if *filter {
		return printFilter(out, entries, shard(*shardName), *scopeValue)
	}
	if *add != "" && !*write {
		return errors.New("-add only goes with -write")
	}
	r, err := loadRun(*junit, *reports, *runID)
	if err != nil {
		return err
	}
	if *write {
		if *runID != "" {
			warnIfAnotherTree(*runID)
		}
		return rewriteList(out, *list, string(data), entries, r, *add)
	}
	v := judge(entries, r)
	writeVerdict(out, entries, v)
	if os.Getenv("GITHUB_ACTIONS") == "true" {
		annotate(out, v, *strict)
	}
	if *summary != "" {
		if err := appendVerdict(*summary, entries, v); err != nil {
			return err
		}
	}
	if v.red(*strict) {
		return errors.New("the Windows test run doesn't match its known-failures list")
	}
	return nil
}

// printFilter prints the filterset one shard runs: its part of the scope, without the `builder` entries.
func printFilter(out io.Writer, entries []listEntry, s shard, scopeValue string) error {
	if !slices.Contains(shards, s) {
		return fmt.Errorf("-filter needs -shard, one of %v", shards)
	}
	covered, err := parseScope(scopeValue)
	if err != nil {
		return err
	}
	part, any := s.part(covered)
	if !any {
		fmt.Fprintln(out, scopeNone)
		return nil
	}
	fmt.Fprintln(out, joinFilters(builderFilter(entries), part))
	return nil
}

// loadRun reads a run's report: one JUnit file, the shards' reports under a dir, or a CI run's artifacts.
func loadRun(junit, reports, runID string) (report, error) {
	switch {
	case runID != "":
		dir, err := downloadReports(runID)
		if err != nil {
			return report{}, err
		}
		return readShards(dir)
	case reports != "":
		return readShards(reports)
	case junit != "":
		return loadReport(junit)
	default:
		return report{}, errors.New("ratchet needs -junit, -reports, or -run")
	}
}

// loadReport reads one JUnit report and the scope recorded beside it.
func loadReport(path string) (report, error) {
	r, err := readReport(path)
	if err != nil {
		return report{}, err
	}
	if len(r.Ran) == 0 {
		return report{}, fmt.Errorf("%s: no test ran, so there's nothing to hold against the list", path)
	}
	if r.Scope, err = readScope(filepath.Dir(path)); err != nil {
		return report{}, err
	}
	for id := range r.Ran {
		if !r.Scope.covers(id.Crate) {
			return report{}, fmt.Errorf("%s: %s `%s` ran, though the recorded scope (%s) leaves its crate out: the scope file isn't this run's", path, id.Crate, id.Test, r.Scope)
		}
	}
	return r, nil
}

// rewriteList tightens the list from the run (and, given a reason, loosens it), writes it back, and says what still
// doesn't match.
func rewriteList(out io.Writer, listPath, data string, entries []listEntry, r report, addReason string) error {
	tightened := tighten(entries, judge(entries, r), addReason)
	f, err := os.Create(listPath)
	if err != nil {
		return err
	}
	if err := writeList(f, readPreamble(data), tightened); err != nil {
		f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	fmt.Fprintf(out, "Rewrote %s: %d entries (was %d).\n", listPath, len(tightened), len(entries))
	if after := judge(tightened, r); !after.clean() {
		writeVerdict(out, tightened, after)
		return errors.New("the list still doesn't match the run: the failures above need a fix or `-add REASON`")
	}
	return nil
}

func appendVerdict(path string, entries []listEntry, v verdict) error {
	f, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return err
	}
	writeVerdict(f, entries, v)
	return f.Close()
}

// defaultListPath is `ci-known-failures.tsv` beside this tool, wherever `go run` is called from.
func defaultListPath() string {
	if _, err := os.Stat("ci-known-failures.tsv"); err == nil {
		return "ci-known-failures.tsv"
	}
	return filepath.Join("scripts", "windows-test-baseline", "ci-known-failures.tsv")
}

// warnIfAnotherTree says so when the run tested a commit other than HEAD: a list rewritten from it drops the entries of
// tests that run didn't have yet (a `main` merged in since), and the next run reports them as new failures.
func warnIfAnotherTree(runID string) {
	ran, err := exec.Command("gh", "run", "view", runID, "--repo", "getcmdr/cmdr", "--json", "headSha", "--jq", ".headSha").Output()
	if err != nil {
		return
	}
	head, err := exec.Command("git", "rev-parse", "HEAD").Output()
	if err != nil {
		return
	}
	if r, h := strings.TrimSpace(string(ran)), strings.TrimSpace(string(head)); r != h {
		fmt.Fprintf(os.Stderr, "Heads-up: run %s tested %.10s, and HEAD is %.10s. If HEAD merged `main` since, entries for tests that run didn't have are dropped too; check the diff.\n", runID, r, h)
	}
}

// downloadReports fetches a CI run's `windows-test-report-*` artifacts into a temp dir, one dir per shard.
func downloadReports(runID string) (string, error) {
	dir, err := os.MkdirTemp("", "windows-test-report-")
	if err != nil {
		return "", err
	}
	for _, s := range shards {
		cmd := exec.Command("gh", "run", "download", runID, "--repo", "getcmdr/cmdr", "-n", s.reportDir(), "-D", filepath.Join(dir, s.reportDir()))
		cmd.Stderr = os.Stderr
		if err := cmd.Run(); err != nil {
			return "", fmt.Errorf("gh run download %s -n %s: %w", runID, s.reportDir(), err)
		}
	}
	return dir, nil
}
