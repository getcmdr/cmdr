package main

import (
	"fmt"
	"slices"
	"time"
)

// Riding out a GitHub outage that takes jobs' checkouts. `actions/checkout` tries three times
// within a minute, and when GitHub's git side is down for longer the job fails having checked
// nothing (2026-12-18, 19:56–20:07Z: every one of the 22 lost checkouts of the last 200 red runs).
// `land` re-runs those jobs after a wait. DETAILS.md § Decision: re-run jobs that lost their
// checkout.

// checkoutStep is the name every workflow gives its `actions/checkout` step.
const checkoutStep = "Checkout code"

// checkoutRetryWaits is how long each re-run waits after the red one: the outage above outlasted
// checkout's own minute by ten.
var checkoutRetryWaits = []time.Duration{2 * time.Minute, 8 * time.Minute}

// jobStep is one of a job's `steps`.
type jobStep struct {
	Name       string `json:"name"`
	Conclusion string `json:"conclusion"`
}

// lostCheckout: the job failed on its checkout, so it says nothing about the code.
func (j runJob) lostCheckout() bool {
	return j.Conclusion == "failure" && slices.ContainsFunc(j.Steps, func(s jobStep) bool {
		return s.Name == checkoutStep && s.Conclusion == "failure"
	})
}

// onlyLostCheckouts: jobs failed, and each of them on its checkout. The gate's red only echoes the
// others', so it doesn't count unless its own checkout is what failed.
func onlyLostCheckouts(jobs []runJob) bool {
	lost := false
	for _, j := range jobs {
		switch {
		case j.lostCheckout():
			lost = true
		case j.Conclusion == "timed_out", j.Conclusion == "failure" && j.Name != ciCheck:
			return false
		}
	}
	return lost
}

// checkoutRetrier re-runs a land run whose only failures are lost checkouts, a few times.
type checkoutRetrier struct {
	tries int
	// attempt is the run attempt last re-run: GitHub's list can show it finished for a poll or two.
	attempt int
}

// retry handles a red (or reddening) run: true means keep waiting. While the run's other lanes go
// it only holds the red report back, since GitHub re-runs a finished run only.
func (c *checkoutRetrier) retry(r runner, run workflowRun, jobs []runJob) bool {
	if !onlyLostCheckouts(jobs) || (c.tries >= len(checkoutRetryWaits) && run.RunAttempt > c.attempt) {
		return false
	}
	if run.Status != "completed" || run.RunAttempt <= c.attempt {
		return true
	}
	wait := checkoutRetryWaits[c.tries]
	c.tries++
	c.attempt = run.RunAttempt
	say("GitHub's git side failed these jobs' checkouts, so they checked nothing. Re-running them in %s: https://github.com/%s/actions/runs/%d", mins(wait), repo, run.ID)
	pause(wait)
	if _, err := r.gh("run", "rerun", fmt.Sprint(run.ID), "-R", repo, "--failed"); err != nil {
		say("The re-run didn't start: %v", err)
		return false
	}
	return true
}

// report ends the wait with the red report, unless the run only lost checkouts and gets re-run.
func (c *checkoutRetrier) report(r runner, pr pullRequest, run workflowRun, jobs []runJob, going bool, cfg config) error {
	if c.retry(r, run, jobs) {
		return nil
	}
	return reportRed(r, pr, run, jobs, going, cfg)
}
