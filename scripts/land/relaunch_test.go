package main

import (
	"slices"
	"strings"
	"testing"
	"time"
)

func redJob(id int64, name string, attempt int) runJob {
	return runJob{ID: id, Name: name, Status: "completed", Conclusion: "failure", RunAttempt: attempt}
}

func jobIDs(jobs []runJob) []int64 {
	var ids []int64
	for _, j := range jobs {
		ids = append(ids, j.ID)
	}
	return ids
}

// Shaped after Fredrik's PRs #1982–#1989 (2026-12-15): a Rust failure at minute four, while the
// Windows and E2E lanes, which failed later, were still going.
func TestNextRelaunchStep(t *testing.T) {
	going := workflowRun{ID: 9, Status: "in_progress", RunAttempt: 1}
	done := workflowRun{ID: 9, Status: "completed", Conclusion: "failure", RunAttempt: 1}
	rust := redJob(1, "Desktop (Rust) / Tests", 1)
	e2e := redJob(2, "E2E tests (Playwright, Linux) / E2E", 1)
	windows := runJob{ID: 3, Name: "Desktop (Rust, Windows) / Tests", Status: "in_progress", RunAttempt: 1}
	gate := redJob(4, ciCheck, 1)
	seenRust := reportedFailures{RunID: 9, Attempt: 1, Jobs: []int64{1}}
	cases := []struct {
		name             string
		run              workflowRun
		jobs             []runJob
		reported         reportedFailures
		remaining, total time.Duration
		want             relaunchStep
		wantNew          []int64
	}{
		{"nothing failed: an ordinary push over a going run", going, []runJob{windows}, reportedFailures{}, 20 * time.Minute, 25 * time.Minute, relaunchNow, nil},
		{"a failure came in since the last report", going, []runJob{rust, e2e, windows}, seenRust, 5 * time.Minute, 25 * time.Minute, relaunchReport, []int64{2}},
		{"no record of the run: every failure is news", going, []runJob{rust, windows}, reportedFailures{}, 5 * time.Minute, 25 * time.Minute, relaunchReport, []int64{1}},
		{"a record of an earlier attempt doesn't count", workflowRun{ID: 9, Status: "in_progress", RunAttempt: 2}, []runJob{redJob(5, "Desktop (Rust) / Tests", 2)}, reportedFailures{RunID: 9, Attempt: 1, Jobs: []int64{1}}, 5 * time.Minute, 25 * time.Minute, relaunchReport, []int64{5}},
		{"all known, the rest end soon: wait for them", going, []runJob{rust, windows}, seenRust, 10 * time.Minute, 25 * time.Minute, relaunchWait, nil},
		{"all known, the rest take too long: cancel", going, []runJob{rust, windows}, seenRust, 15 * time.Minute, 25 * time.Minute, relaunchCancel, nil},
		{"all known, no estimate: cancel", going, []runJob{rust, windows}, seenRust, 0, 0, relaunchCancel, nil},
		{"all known, the run finished: relaunch", done, []runJob{rust, gate}, seenRust, 0, 25 * time.Minute, relaunchNow, nil},
		{"the gate's own red is no news", done, []runJob{gate}, reportedFailures{}, 0, 25 * time.Minute, relaunchNow, nil},
	}
	for _, c := range cases {
		got, fresh := nextRelaunchStep(c.run, c.jobs, c.reported, c.remaining, c.total)
		if got != c.want || !slices.Equal(jobIDs(fresh), c.wantNew) {
			t.Errorf("%s: got %v %v, want %v %v", c.name, got, jobIDs(fresh), c.want, c.wantNew)
		}
	}
}

func TestReportedFailuresAdd(t *testing.T) {
	run := workflowRun{ID: 9, RunAttempt: 1}
	r := reportedFailures{}.add(run, []runJob{redJob(1, "A", 1), {ID: 2, Name: "B", Status: "in_progress", RunAttempt: 1}})
	r = r.add(run, []runJob{redJob(1, "A", 1), redJob(3, "C", 1)})
	if r.RunID != 9 || r.Attempt != 1 || !slices.Equal(r.Jobs, []int64{1, 3}) {
		t.Errorf("same run: got %+v", r)
	}
	r = r.add(workflowRun{ID: 9, RunAttempt: 2}, []runJob{redJob(4, "A", 2)})
	if r.Attempt != 2 || !slices.Equal(r.Jobs, []int64{4}) {
		t.Errorf("a re-run starts over: got %+v", r)
	}
}

func TestMoreFailuresMessage(t *testing.T) {
	run := workflowRun{ID: 9}
	jobs := []runJob{{ID: 2, Name: "E2E", Status: "completed", Conclusion: "failure", URL: "https://x/2"}}
	msg := moreFailures(run, "0123456789abcdef", jobs, map[int64][]string{2: {"1) a test"}}, "pnpm land").Error()
	for _, want := range []string{"0123456789ab", "/actions/runs/9", "  E2E: failure https://x/2\n      1) a test\n", "pnpm land"} {
		if !strings.Contains(msg, want) {
			t.Errorf("missing %q:\n%s", want, msg)
		}
	}
}
