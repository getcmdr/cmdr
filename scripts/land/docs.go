package main

import (
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
)

// The docs-only fast path, `land`'s side. CI gives a PR that touches only inert docs its `CI OK`
// from two short jobs, on any run (`docs/tooling/ci.md` § The docs-only fast path). So `land` asks
// for no land run there: the one run the PR's opening (or a push) starts is the one that lands it.
// DETAILS.md § Decision: a docs-only land skips the waits.

const (
	// docsPoll is how often the wait looks for `CI OK` on a docs-only head, whose CI takes under a
	// minute once it has runners. A run still going after docsPollFor is queueing for them, so the
	// usual cadence takes over.
	docsPoll    = time.Second
	docsPollFor = 2 * time.Minute
)

// docsOnlyHead asks lane-markers, whose answer CI's own decision comes from, whether HEAD changes
// only inert docs past `origin/main`. It only picks how to wait: CI decides again from its own
// checkout, so any trouble here reads as "no" and costs nothing but time. It doesn't wait for the
// start's fetch: a stale `origin/main` can only add other people's changes to the diff.
func docsOnlyHead(r runner) bool {
	// Pinned first: the start may rebase while this runs.
	head, err := r.git("rev-parse", "HEAD")
	if err != nil {
		return false
	}
	base, err := r.git("merge-base", "origin/main", head)
	if err != nil {
		return false
	}
	out, err := r.cmd("", "go", "-C", "scripts/lane-markers", "run", "-trimpath", ".", "docs-only", "-base", base, "-rev", head)
	if err != nil {
		return false
	}
	verdict, _, _ := strings.Cut(out, "\n")
	return verdict == "true"
}

// errNoDocsRun: the docs-only run can't land the head, so it needs a land run like any other: CI
// judged the change differently, GitHub cancelled or hid the run, or never listed one.
var errNoDocsRun = errors.New("no usable docs-only CI run")

// waitForDocsCI waits for `CI OK` from the one run a docs-only head's push or PR started: no label,
// no ETA, no early red. Everything unusual goes back to the ordinary wait as errNoDocsRun.
func waitForDocsCI(r runner, pr pullRequest, head string, cfg config) error {
	announced := false
	for start, delay := time.Now(), docsPoll; ; time.Sleep(delay) {
		runs, checks, err := readCI(r, head, cfg)
		if err != nil {
			return err
		}
		v, run, held := docsVerdict(runs, checks)
		_, hidden := needsFreshRun(v, run, runs)
		switch {
		case held, hidden, run.cancelled():
			return errNoDocsRun
		case v == verdictGreen:
			say("%s is green.", ciCheck)
			return nil
		case v == verdictRed:
			jobs, _ := runJobs(r, run.ID)
			if onlyLostCheckouts(jobs) {
				return errNoDocsRun
			}
			return reportRed(r, pr, run, jobs, run.Status != "completed", cfg)
		case v == verdictMissing && time.Since(start) > docsPollFor:
			return errNoDocsRun
		case v == verdictPending && !announced:
			say("A docs-only change, so waiting for one short CI run: https://github.com/%s/actions/runs/%d", repo, run.ID)
			announced = true
		}
		if err := waitBounds(start, ciEstimate{}, cfg); err != nil {
			return err
		}
		if time.Since(start) > docsPollFor {
			delay = pollDelay(v, time.Since(run.attemptStart()))
		}
	}
}

// docsVerdict is `ciVerdict` for a docs-only head: any run but a label's do-nothing one counts,
// light or not, since each reports `CI OK`. held says the run finished without that check, so CI
// judged the change differently.
func docsVerdict(runs []workflowRun, checks []checkRun) (v verdict, run workflowRun, held bool) {
	v, run = verdictOf(slices.DeleteFunc(slices.Clone(runs), workflowRun.isLabelRun), checks)
	held = v == verdictRed && run.isLightRun() && !run.cancelled() &&
		!slices.ContainsFunc(checks, func(c checkRun) bool { return c.ofAttempt(run) })
	return v, run, held
}

// docsPR is a docs-only head's PR: the one the start found, or a new one.
func docsPR(r runner, state branchState, commits []commit) (pullRequest, error) {
	switch {
	case state.adopted.adopted():
		return state.adopted.pr, nil
	case state.own.Number != 0:
		return state.own, nil
	}
	pr, err := openDocsPR(r, state.branch, commits)
	if err == nil {
		say("Opened %s", pr.URL)
	}
	return pr, err
}

// openDocsPR opens a docs-only head's PR through one REST call, with no label: a label starts a CI
// run of its own, which checks nothing yet hides the real run's `CI OK` from GitHub's ruleset when
// it's the newer one (DETAILS.md § Gotcha: GitHub reads only the newest run on a commit).
func openDocsPR(r runner, branch string, commits []commit) (pullRequest, error) {
	var opened struct {
		Number int    `json:"number"`
		URL    string `json:"html_url"`
	}
	out, err := r.gh("api", "-X", "POST", fmt.Sprintf("repos/%s/pulls", repo),
		"-f", "base=main", "-f", "head="+branch, "-f", "title="+prTitle(commits), "-f", "body="+prBody(commits))
	if err != nil {
		return pullRequest{}, err
	}
	if err := decodeJSON(out, &opened); err != nil || opened.Number == 0 {
		return pullRequest{}, fmt.Errorf("GitHub opened a PR but answered %q", out)
	}
	return pullRequest{Number: opened.Number, State: "OPEN", URL: opened.URL}, nil
}
