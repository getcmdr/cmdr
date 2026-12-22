package main

import (
	"errors"
	"fmt"
	"net/url"
	"time"
)

// The wait for `CI OK` on the pushed head, and the reads it polls.

// readCI lists the CI runs on head, then the `CI OK` check runs once a run exists: `CI OK`
// decides even while GitHub still calls the run in progress. An unchanged answer is a free 304.
func readCI(r runner, head string, cfg config) ([]workflowRun, []checkRun, error) {
	var runs struct {
		WorkflowRuns []workflowRun `json:"workflow_runs"`
	}
	if err := r.ghAPI(&runs, ciRunsPath(head, cfg.merge)); err != nil {
		return nil, nil, err
	}
	var checks struct {
		CheckRuns []checkRun `json:"check_runs"`
	}
	if len(runs.WorkflowRuns) > 0 {
		if err := r.ghAPI(&checks, fmt.Sprintf("repos/%s/commits/%s/check-runs?check_name=%s&filter=all", repo, head, url.PathEscape(ciCheck))); err != nil {
			return nil, nil, err
		}
	}
	return runs.WorkflowRuns, checks.CheckRuns, nil
}

func waitForCI(r runner, pr pullRequest, head string, cfg config) error {
	start := time.Now()
	announced := false
	// The jobs `CI OK` needs: once one of them fails, `CI OK` will too, so the wait stops there.
	required := gateJobs(r, head)
	// Whether a run on head showed up yet. Once one has, a poll that lists none is GitHub's
	// list lagging, never a push that started nothing.
	seen := false
	// Past `appearWithin` with no land run listed: whether GitHub has one on its way.
	var watch askWatch
	var cancelled cancelWait
	var retaker slotRetaker
	var eta etaTracker
	var checkouts checkoutRetrier
	for {
		runs, checks, err := readCI(r, head, cfg)
		if err != nil {
			return err
		}
		v, run := ciVerdict(runs, checks)
		// A land run with a newer run beside it can't land the head: ask for a fresh one, never
		// push on its green (`needsFreshRun`).
		if again, delay, err := retaker.retake(r, &watch, pr, head, v, run, runs, cfg); err != nil {
			return err
		} else if again {
			cancelled = cancelWait{}
			// GitHub can keep the fresh run on its way for minutes, so the wait's bounds still apply.
			if err := waitBounds(start, eta.printed, cfg); err != nil {
				return err
			}
			time.Sleep(delay)
			continue
		}
		v = cancelled.verdict(v, run, time.Now())
		delay := pollDelay(v, time.Since(run.attemptStart()))
		var jobs []runJob
		red := false
		switch v {
		case verdictGreen:
			say("%s is green.", ciCheck)
			return nil
		case verdictRed:
			red = true
			jobs, _ = runJobs(r, run.ID)
		case verdictMissing:
			if delay, err = watch.missing(r, pr, head, runs, seen, time.Since(start), delay, cfg); err != nil {
				return err
			}
		case verdictPending:
			seen = true
			if !announced {
				say("Waiting for %s: https://github.com/%s/actions/runs/%d", ciCheck, repo, run.ID)
				announced = true
			}
			jobs, red = earlyRed(r, head, run, required, &eta)
		}
		if red {
			// `CI OK` can be red while GitHub still calls the run in progress.
			if err := checkouts.report(r, pr, run, jobs, run.Status != "completed", cfg); err != nil {
				return err
			}
		}
		if err := waitBounds(start, eta.printed, cfg); err != nil {
			return err
		}
		time.Sleep(delay + jitter(delay/4))
	}
}

// waitBounds ends the CI wait when it's due to yield to Claude Code or has run past `-timeout`.
func waitBounds(start time.Time, printed ciEstimate, cfg config) error {
	if shouldYield(cfg.yieldAfter, time.Since(processStart)) {
		return stillWaiting{yieldMessage(printed, time.Now(), cfg.command())}
	}
	if time.Since(start) > cfg.timeout {
		return fmt.Errorf("CI is still running after %s; land again to keep waiting: %s", cfg.timeout, cfg.command())
	}
	return nil
}

// missing acts on a poll that lists no land run on head (`nextMissingStep`), and returns the delay
// before the next poll: `slowPoll` while GitHub has one on its way (nothing to catch early in a
// lagging list), else delay. It ends the wait with why there's none. It reads GitHub only past
// `appearWithin`, and every read but the ask's is a REST GET whose unchanged answer is a free 304.
func (w *askWatch) missing(r runner, pr pullRequest, head string, runs []workflowRun, seen bool, waited, delay time.Duration, cfg config) (time.Duration, error) {
	if nextMissingStep(seen, waited, nil, false) == missingWait {
		return delay, nil
	}
	pull, err := r.readPull(pr.Number)
	if err != nil {
		return delay, err
	}
	onItsWay := false
	if pull.Mergeable == nil || *pull.Mergeable {
		if onItsWay, err = w.onItsWay(r, pr, head, runs); err != nil {
			return delay, err
		}
	}
	switch nextMissingStep(seen, waited, pull.Mergeable, onItsWay) {
	case missingGitHubSlow:
		if !w.said {
			say("No land run listed on %s after %s, but GitHub has the one the %q label asked for on its way (an Actions slowdown? https://www.githubstatus.com), so waiting for it rather than asking again.", head[:12], appearWithin, landLabel)
			w.said = true
		}
		return slowPoll, nil
	case missingConflict, missingGiveUp:
		return delay, errors.New(noRunMessage(head, cfg.command(), pull.Mergeable))
	case missingWait:
	}
	return delay, nil
}

// ciRunsPath lists the CI runs on head. With `-merge` only the PR's: a release commit also has its
// release's full dispatch run, and the CI ruleset reads only the newest run on a commit, which is
// the PR's once it starts. Landing on the older green run would be refused while the PR run goes.
func ciRunsPath(head string, merge bool) string {
	path := fmt.Sprintf("repos/%s/actions/workflows/%s/runs?head_sha=%s&per_page=20", repo, ciWorkflow, head)
	if merge {
		path += "&event=pull_request"
	}
	return path
}

// gateJobs names the jobs `CI OK` needs, read from head's own `ci.yml` (its `ci-ok` job's
// `needs`, the list the gate itself checks). nil when it can't, and the wait then stops on
// `CI OK` alone.
func gateJobs(r runner, head string) []string {
	ciYml, err := r.git("show", head+":.github/workflows/"+ciWorkflow)
	if err != nil {
		say("Couldn't read %s's required jobs from %s, so waiting for %s itself: %v", ciCheck, ciWorkflow, ciCheck, err)
		return nil
	}
	required := requiredJobNames(ciYml)
	if len(required) == 0 {
		say("%s has no %s job to read required jobs from, so waiting for %s itself.", ciWorkflow, ciGateJob, ciCheck)
	}
	return required
}

// earlyRed reads a running run's jobs, feeds them to the ETA, and reports whether one `CI OK`
// needs already failed, with the jobs for the report. Same cadence, one more call, and most polls
// of it are a free 304 too. A failed read only skips this poll's look, since `CI OK` still decides
// in the end.
func earlyRed(r runner, head string, run workflowRun, required []string, eta *etaTracker) ([]runJob, bool) {
	if run.Status == "completed" {
		return nil, false
	}
	jobs, err := runJobs(r, run.ID)
	if err != nil {
		return nil, false
	}
	eta.observe(r, head, run, jobs, time.Now())
	return jobs, len(failedRequiredJobs(jobs, required, run.RunAttempt)) > 0
}

// runJobs lists the run's jobs in its latest attempt, so a `gh run rerun --failed` reads its
// re-run jobs, not the red ones they replace.
func runJobs(r runner, runID int64) ([]runJob, error) {
	var page struct {
		Jobs []runJob `json:"jobs"`
	}
	err := r.ghAPI(&page, fmt.Sprintf("repos/%s/actions/runs/%d/jobs?filter=latest&per_page=100", repo, runID))
	return page.Jobs, err
}
