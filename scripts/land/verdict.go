package main

import (
	"cmp"
	"slices"
	"strings"
	"time"
)

// What the CI runs and `CI OK` check runs on a commit say about landing it (`ciVerdict`).

// checkRun is one `CI OK` check run on the head SHA; a re-run adds a new one with a higher id.
type checkRun struct {
	ID         int64     `json:"id"`
	Status     string    `json:"status"`
	Conclusion string    `json:"conclusion"`
	StartedAt  time.Time `json:"started_at"`
	CheckSuite struct {
		ID int64 `json:"id"`
	} `json:"check_suite"`
}

// ofAttempt says whether the check belongs to the run's current attempt. Every attempt shares
// the run's check suite, so an earlier attempt's `CI OK` (it stays in the list) is told apart by
// starting before this attempt did; one still going can't be an earlier attempt's, since a
// re-run starts only once the run finished (verified on run 41854674280's three attempts,
// `gh api .../check-runs`, 2026-11-05). Another run on the same SHA (a release's dispatch run
// beside its PR run) has a suite of its own.
func (c checkRun) ofAttempt(run workflowRun) bool {
	if run.CheckSuiteID != 0 && c.CheckSuite.ID != run.CheckSuiteID {
		return false
	}
	return c.Status != "completed" || !c.StartedAt.Before(run.attemptStart())
}

type verdict int

const (
	// verdictMissing: no CI run on the SHA yet (just pushed, or the PR isn't open).
	verdictMissing verdict = iota
	verdictPending
	verdictGreen
	verdictRed
)

// lightRunPrefix starts a light run's title (`ci.yml`'s `run-name`): a PR run nobody asked to land,
// which skips the macOS and Linux E2E lanes and reports `CI light`, never `CI OK`.
const lightRunPrefix = "Light: "

// isLightRun tells a light run from a land run before either finishes. A title that lies only
// makes the wait follow the wrong run: a light run never reports `CI OK`, so it reads red, never
// green.
func (r workflowRun) isLightRun() bool {
	return strings.HasPrefix(r.DisplayTitle, lightRunPrefix)
}

// labelRunPrefix starts the title of a run some other label started (`ci.yml`'s `run-name`): it
// checks nothing and its gate is `CI label only`. It's a light run too, so it never lands a head.
const labelRunPrefix = lightRunPrefix + "checks nothing ("

// isLabelRun tells a label's do-nothing run from a real light run, which the ETA learns from.
func (r workflowRun) isLabelRun() bool {
	return strings.HasPrefix(r.DisplayTitle, labelRunPrefix)
}

// landRuns drops the light runs: only a land run can report the `CI OK` that lands a head.
func landRuns(runs []workflowRun) []workflowRun {
	return slices.DeleteFunc(slices.Clone(runs), workflowRun.isLightRun)
}

// cancelled: the run ended cancelled (a newer run in its concurrency group, or a person).
func (r workflowRun) cancelled() bool {
	return r.Status == "completed" && r.Conclusion == "cancelled"
}

// byAge orders runs oldest first: `created_at` has one-second precision, so a tie goes to the
// higher ID, the one GitHub made later.
func byAge(a, b workflowRun) int {
	return cmp.Or(a.CreatedAt.Compare(b.CreatedAt), cmp.Compare(a.ID, b.ID))
}

// newestLandRun picks the land run the wait follows: the newest, except that a cancelled one
// gives way to a live run created in the same second. One PR event burst can start several land
// runs in one second, and their concurrency group cancels all but one (PR #982, 2026-11-05: three
// land runs at 11:39:48Z, the first listed a cancelled one). A cancelled run with nothing as new
// beside it was cancelled by a person, and stays the verdict's run: not green.
func newestLandRun(runs []workflowRun) workflowRun {
	newest := slices.MaxFunc(runs, byAge)
	if !newest.cancelled() {
		return newest
	}
	live := slices.DeleteFunc(slices.Clone(runs), func(r workflowRun) bool {
		return r.cancelled() || !r.CreatedAt.Equal(newest.CreatedAt)
	})
	if len(live) == 0 {
		return newest
	}
	return slices.MaxFunc(live, byAge)
}

// ciVerdict reads the CI runs and `CI OK` check runs on one SHA. A light run without a `CI OK` of its
// own doesn't count (`landingRuns`): `land` asks for a land run before it waits (`nextLandAsk`). The newest land
// run's (`newestLandRun`) current attempt's `CI OK` decides as soon as it completes, whatever the run's status says:
// it's the exact check `main`'s ruleset demands, and GitHub can mark the run completed many minutes
// later (PR #944, 2026-11-04: `CI OK` done at 16:19:55Z, the run at 16:35:58Z). An earlier
// attempt's or another run's `CI OK` never counts (`ofAttempt`), so an old green can't beat a
// re-run in flight. With no such check, a finished run is red (`CI OK` never ran) and an unfinished
// one pending. Only `success` is green: GitHub would also accept a skipped check, which is never
// what a finished CI run should produce.
func ciVerdict(runs []workflowRun, checks []checkRun) (verdict, workflowRun) {
	return verdictOf(landingRuns(runs, checks), checks)
}

// landingRuns are the runs that can land the head: the land runs, and any light run that reported
// `CI OK` itself, as one does on a docs-only change (`docs.go`).
func landingRuns(runs []workflowRun, checks []checkRun) []workflowRun {
	return slices.DeleteFunc(slices.Clone(runs), func(r workflowRun) bool {
		return r.isLightRun() && !slices.ContainsFunc(checks, func(c checkRun) bool { return r.CheckSuiteID != 0 && c.CheckSuite.ID == r.CheckSuiteID })
	})
}

// verdictOf is `ciVerdict` on the runs that count.
func verdictOf(runs []workflowRun, checks []checkRun) (verdict, workflowRun) {
	if len(runs) == 0 {
		return verdictMissing, workflowRun{}
	}
	run := newestLandRun(runs)
	current := slices.DeleteFunc(slices.Clone(checks), func(c checkRun) bool { return !c.ofAttempt(run) })
	if len(current) == 0 {
		if run.Status == "completed" {
			return verdictRed, run
		}
		return verdictPending, run
	}
	check := slices.MaxFunc(current, func(a, b checkRun) int { return cmp.Compare(a.ID, b.ID) })
	switch {
	// GitHub can report the run completed a moment before its `CI OK` job runs.
	case check.Status != "completed":
		return verdictPending, run
	case check.Conclusion == "success":
		return verdictGreen, run
	default:
		return verdictRed, run
	}
}
