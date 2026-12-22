package main

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestDocsVerdict(t *testing.T) {
	t0 := time.Date(2026, 12, 21, 12, 0, 0, 0, time.UTC)
	run := func(id int64, title, status, conclusion string) workflowRun {
		return workflowRun{ID: id, CheckSuiteID: id, DisplayTitle: title, Status: status, Conclusion: conclusion, CreatedAt: t0.Add(time.Duration(id) * time.Second)}
	}
	ciOK := func(suite int64, status, conclusion string) checkRun {
		c := checkRun{ID: suite, Status: status, Conclusion: conclusion, StartedAt: t0.Add(time.Hour)}
		c.CheckSuite.ID = suite
		return c
	}
	label := run(9, "Light: checks nothing (the x label): docs", "completed", "success")
	cases := []struct {
		name   string
		runs   []workflowRun
		checks []checkRun
		want   verdict
		held   bool
	}{
		{"nothing listed yet", nil, nil, verdictMissing, false},
		{"only a label's run", []workflowRun{label}, nil, verdictMissing, false},
		{"going, no gate yet", []workflowRun{run(1, "Light: docs", "in_progress", "")}, nil, verdictPending, false},
		{"green on a light run", []workflowRun{run(1, "Light: docs", "in_progress", "")}, []checkRun{ciOK(1, "completed", "success")}, verdictGreen, false},
		{"a red docs check", []workflowRun{run(1, "Light: docs", "completed", "failure")}, []checkRun{ciOK(1, "completed", "failure")}, verdictRed, false},
		{"finished as an ordinary light run", []workflowRun{run(1, "Light: docs", "completed", "success")}, nil, verdictRed, true},
		{"cancelled by a newer push", []workflowRun{run(1, "Light: docs", "completed", "cancelled")}, nil, verdictRed, false},
	}
	for _, c := range cases {
		got, _, held := docsVerdict(c.runs, c.checks)
		if got != c.want || held != c.held {
			t.Errorf("%s: verdict %v held %v, want %v %v", c.name, got, held, c.want, c.held)
		}
	}
}

// A light run that reported `CI OK` itself (a docs-only milestone push) lands its head without a
// land run; one that didn't never does.
func TestCIVerdictCountsALightRunsOwnCIOK(t *testing.T) {
	t0 := time.Date(2026, 12, 21, 12, 0, 0, 0, time.UTC)
	light := workflowRun{ID: 1, CheckSuiteID: 11, DisplayTitle: "Light: docs", Status: "completed", Conclusion: "success", CreatedAt: t0}
	own := checkRun{ID: 1, Status: "completed", Conclusion: "success", StartedAt: t0.Add(time.Second)}
	own.CheckSuite.ID = 11
	if v, _ := ciVerdict([]workflowRun{light}, []checkRun{own}); v != verdictGreen {
		t.Errorf("a light run's own CI OK: %v, want green", v)
	}
	other := own
	other.CheckSuite.ID = 12
	if v, _ := ciVerdict([]workflowRun{light}, []checkRun{other}); v != verdictMissing {
		t.Errorf("another run's CI OK: %v, want missing", v)
	}
}

func TestOnlyLostCheckouts(t *testing.T) {
	step := func(name, conclusion string) jobStep { return jobStep{Name: name, Conclusion: conclusion} }
	lost := runJob{Name: "Website", Conclusion: "failure", Steps: []jobStep{step("Set up job", "success"), step("Checkout code", "failure"), step("Install mise", "skipped")}}
	broken := runJob{Name: "Checks", Conclusion: "failure", Steps: []jobStep{step("Checkout code", "success"), step("Check the docs", "failure")}}
	gate := runJob{Name: "CI OK", Conclusion: "failure", Steps: []jobStep{step("Check all jobs passed", "failure")}}
	lostGate := runJob{Name: "CI OK", Conclusion: "failure", Steps: []jobStep{step("Checkout code", "failure")}}
	timedOut := runJob{Name: "E2E", Conclusion: "timed_out"}
	passed := runJob{Name: "Rust", Conclusion: "success", Steps: []jobStep{step("Checkout code", "success")}}
	for _, c := range []struct {
		name string
		jobs []runJob
		want bool
	}{
		{"one lost, the gate echoing it", []runJob{passed, lost, gate}, true},
		{"only the gate's own checkout", []runJob{passed, lostGate}, true},
		{"a real failure too", []runJob{lost, broken, gate}, false},
		{"a timeout too", []runJob{lost, timedOut, gate}, false},
		{"only the gate, for its own reasons", []runJob{passed, gate}, false},
		{"nothing failed", []runJob{passed}, false},
	} {
		if got := onlyLostCheckouts(c.jobs); got != c.want {
			t.Errorf("%s: %v, want %v", c.name, got, c.want)
		}
	}
}

func TestTouchesCatalogs(t *testing.T) {
	for _, c := range []struct {
		files string
		want  bool
	}{
		{"", false},
		{"docs/tooling/ci.md\nCargo.lock", false},
		{"apps/desktop/src/lib/intl/messages/en/settings.json", true},
		{"docs/i18n/hu/style.md", true},
		{"apps/desktop/src/lib/intl/index.ts", false},
	} {
		if got := touchesCatalogs(c.files); got != c.want {
			t.Errorf("%q: %v, want %v", c.files, got, c.want)
		}
	}
}

// A finished run is re-run once per attempt, and its stale red (GitHub's list lags the re-run) is
// waited out rather than reported or re-run again.
func TestCheckoutRetrier(t *testing.T) {
	old := pause
	var waits []time.Duration
	pause = func(d time.Duration) { waits = append(waits, d) }
	t.Cleanup(func() { pause = old })
	t.Setenv("PATH", fakeTool(t, "gh", "exit 0"))

	jobs := []runJob{{Name: "Website", Conclusion: "failure", Steps: []jobStep{{Name: checkoutStep, Conclusion: "failure"}}}}
	at := func(attempt int, status string) workflowRun {
		return workflowRun{ID: 7, RunAttempt: attempt, Status: status}
	}
	c := &checkoutRetrier{}
	for i, step := range []struct {
		run   workflowRun
		keep  bool
		waits int
	}{
		{at(1, "in_progress"), true, 0},
		{at(1, "completed"), true, 1},
		{at(1, "completed"), true, 1}, // the list still shows attempt 1
		{at(2, "completed"), true, 2},
		{at(2, "completed"), true, 2},
		{at(3, "completed"), false, 2},
	} {
		if keep := c.retry(runner{dir: t.TempDir()}, step.run, jobs); keep != step.keep || len(waits) != step.waits {
			t.Errorf("step %d: keep waiting %v after %d waits, want %v after %d", i, keep, len(waits), step.keep, step.waits)
		}
	}
	if (&checkoutRetrier{}).retry(runner{}, at(1, "completed"), []runJob{{Name: "Checks", Conclusion: "failure"}}) {
		t.Error("a real failure was held back")
	}
}

// fakeTool puts a shell script named name on a PATH of its own and returns that PATH.
func fakeTool(t *testing.T, name, body string) string {
	t.Helper()
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, name), []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	return dir
}
