package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

// A land that pushes a fix over a land run that went red first settles that run (`DETAILS.md` §
// Decision: collect every failure before relaunching): the push cancels it, and a failure still
// hiding in one of its slower lanes would then cost a whole extra CI round. So before the push,
// `settlePreviousRun` reports the jobs that failed since `land` last reported that run, waits for
// its other lanes when they end soon enough, and only then pushes.

const (
	// relaunchWaitShare: wait for the old run's other lanes when they end within this share of a
	// land run's own expected time (from its start to `CI OK`); past it, relaunch at once.
	relaunchWaitShare = 0.45
	// relaunchPoll: how often the wait re-reads the old run's jobs.
	relaunchPoll = 30 * time.Second
)

// reportedFailures is the failed jobs `land` last named for a PR's land run, kept in the common
// git dir (`reportedPath`), so the next land of the PR can tell what came in since.
type reportedFailures struct {
	RunID   int64   `json:"run_id"`
	Attempt int     `json:"attempt"`
	Jobs    []int64 `json:"jobs"`
}

// add counts jobs' failures as reported: on the same run attempt it adds to the list, on another
// it starts over.
func (r reportedFailures) add(run workflowRun, jobs []runJob) reportedFailures {
	if r.RunID != run.ID || r.Attempt != run.RunAttempt {
		r = reportedFailures{RunID: run.ID, Attempt: run.RunAttempt}
	}
	r.Jobs = slices.Clone(r.Jobs)
	for _, j := range jobs {
		if j.failed() && !slices.Contains(r.Jobs, j.ID) {
			r.Jobs = append(r.Jobs, j.ID)
		}
	}
	return r
}

func (r reportedFailures) has(run workflowRun, job runJob) bool {
	return r.RunID == run.ID && r.Attempt == run.RunAttempt && slices.Contains(r.Jobs, job.ID)
}

type relaunchStep int

const (
	// relaunchNow: nothing failed, or the old run finished: push.
	relaunchNow relaunchStep = iota
	// relaunchReport: jobs failed since `land` last reported the run: stop and name them.
	relaunchReport
	// relaunchWait: every failure is known, and the run's other lanes end soon: wait for them.
	relaunchWait
	// relaunchCancel: every failure is known, and the rest would take too long: push, which
	// cancels the old run.
	relaunchCancel
)

// nextRelaunchStep decides what a land does with the PR's previous land run before it pushes a new
// head. jobs are the run's; remaining is how long until its `CI OK` should report, and total how
// long a land run takes from its start to `CI OK` (the run's own estimate, `estimate`), 0 when
// unknown. It returns the failures that are news. The gate's own red only echoes the lanes', so it
// never counts.
func nextRelaunchStep(run workflowRun, jobs []runJob, reported reportedFailures, remaining, total time.Duration) (relaunchStep, []runJob) {
	var failed, fresh []runJob
	for _, j := range jobs {
		if j.RunAttempt != run.RunAttempt || !j.failed() || j.Name == ciCheck || j.Name == lightGate {
			continue
		}
		failed = append(failed, j)
		if !reported.has(run, j) {
			fresh = append(fresh, j)
		}
	}
	switch {
	case len(failed) == 0:
		return relaunchNow, nil
	case len(fresh) > 0:
		return relaunchReport, fresh
	case run.Status == "completed":
		return relaunchNow, nil
	case total > 0 && remaining <= time.Duration(float64(total)*relaunchWaitShare):
		return relaunchWait, nil
	default:
		return relaunchCancel, nil
	}
}

// reportedPath is the PR's record, in the common git dir beside the ETA's cache.
func reportedPath(r runner, pr int) (string, error) {
	dir, err := r.git("rev-parse", "--path-format=absolute", "--git-common-dir")
	if err != nil {
		return "", err
	}
	return filepath.Join(dir, "land", "reported", fmt.Sprintf("pr-%d.json", pr)), nil
}

// loadReported reads the PR's record; none, or an unreadable one, is empty, so every failure is
// news once, which costs one extra stop at most.
func loadReported(r runner, pr int) reportedFailures {
	var rec reportedFailures
	if path, err := reportedPath(r, pr); err == nil {
		if raw, err := os.ReadFile(path); err == nil {
			_ = json.Unmarshal(raw, &rec)
		}
	}
	return rec
}

// noteReported adds the failed jobs a red report just named to the PR's record. Best effort: a
// failed write only makes the next land name them again.
func noteReported(r runner, pr int, run workflowRun, jobs []runJob) {
	path, err := reportedPath(r, pr)
	if err != nil {
		return
	}
	rec := loadReported(r, pr).add(run, jobs)
	if raw, err := json.Marshal(rec); err == nil && os.MkdirAll(filepath.Dir(path), 0o755) == nil {
		_ = os.WriteFile(path, raw, 0o644)
	}
}

// reportRed is the wait's red report (`ciFailure`), noted as reported for the next land.
func reportRed(r runner, pr pullRequest, run workflowRun, jobs []runJob, early bool, cfg config) error {
	noteReported(r, pr.Number, run, jobs)
	return ciFailure(run, jobs, jobLogSummaries(r, jobs), early, cfg.command())
}

// ciFailure names the failed jobs, each with why it failed (summaries, by job ID, from
// `jobLogSummaries`), and how to re-run them; flakes are expected, so that's the first thing to
// try. early: a job `CI OK` needs failed while the rest still run. The run goes on, so every
// failure still shows on the PR, and GitHub re-runs only a finished run.
func ciFailure(run workflowRun, jobs []runJob, summaries map[int64][]string, early bool, again string) error {
	// A cancelled land run with no newer one beside it (`newestLandRun`): a person stopped it.
	if run.cancelled() {
		return fmt.Errorf("CI was cancelled before %s reported, and no newer run is on this head: https://github.com/%s/actions/runs/%d\nRun it again, then land again:\n  gh run rerun %d -R %s && %s", ciCheck, repo, run.ID, run.ID, repo, again)
	}
	msg := fmt.Sprintf("CI is red: https://github.com/%s/actions/runs/%d\n", repo, run.ID)
	for _, job := range jobs {
		if job.Status == "completed" && job.Conclusion != "success" && job.Conclusion != "skipped" {
			msg += fmt.Sprintf("  %s: %s %s\n", job.Name, job.Conclusion, job.URL)
			for _, line := range summaries[job.ID] {
				msg += strings.TrimRight("      "+line, " ") + "\n"
			}
		}
	}
	if early {
		msg += fmt.Sprintf("%s will fail, so I stopped waiting. The other jobs keep running.\nA real failure? Fix it, commit, and land again: before it relaunches, it reports whatever else failed meanwhile, and waits for the rest when they're nearly done, so one push can fix every failure.\nA flake? Once the run finishes, re-run the failed jobs, then land again:\n", ciCheck)
	} else {
		msg += "A flake? Re-run the failed jobs, then land again:\n"
	}
	msg += fmt.Sprintf("  gh run rerun %d --failed -R %s && %s", run.ID, repo, again)
	if !early {
		msg += "\nA real failure? Fix it, commit, and land again."
	}
	return errors.New(msg)
}

// settlePreviousRun runs before a land pushes a new head over the PR's land run on an older one
// (`nextRelaunchStep`). It returns nil when the push may go, or the report of new failures. A
// failed read lets the push go: this only saves a CI round, it never guards `main`. A milestone
// push (`-no-wait`) and an adopted PR's push go as before.
func settlePreviousRun(r runner, state branchState, docsOnly bool, cfg config) error {
	if cfg.noWait || docsOnly || state.adopted.adopted() {
		return nil
	}
	pr, old, ok := previousHead(r, state.remote())
	if !ok {
		return nil
	}
	start := time.Now()
	s := settler{r: r, pr: pr, old: old, cfg: cfg}
	for {
		done, err := s.poll()
		if done || err != nil {
			return err
		}
		if shouldYield(cfg.yieldAfter, time.Since(processStart)) {
			return stillWaiting{fmt.Sprintf("Still waiting for the last land run's other lanes before relaunching (about %s more). Run `%s` again to keep waiting.", mins(s.remaining), cfg.command())}
		}
		if time.Since(start) > cfg.timeout {
			return nil
		}
		time.Sleep(relaunchPoll + jitter(relaunchPoll/4))
	}
}

// previousHead is the PR and origin's head of branch when a push would replace it: origin has
// the branch at another commit than HEAD, with an open PR.
func previousHead(r runner, branch string) (pullRequest, string, bool) {
	head, err := r.git("rev-parse", "HEAD")
	if err != nil {
		return pullRequest{}, "", false
	}
	old, err := r.remoteSHA(branch)
	if err != nil || old == "" || old == head {
		return pullRequest{}, "", false
	}
	pr, ok, err := findOpenPR(r, branch)
	if err != nil || !ok {
		return pullRequest{}, "", false
	}
	return pr, old, true
}

// settler is one settling wait on the PR's land run on old.
type settler struct {
	r         runner
	pr        pullRequest
	old       string
	cfg       config
	eta       etaTracker
	said      bool
	remaining time.Duration
}

// poll reads the old run once and acts on it: done when the push may go, or with the report.
func (s *settler) poll() (bool, error) {
	runs, _, err := readCI(s.r, s.old, s.cfg)
	if err != nil || len(landRuns(runs)) == 0 {
		return true, nil
	}
	run := newestLandRun(landRuns(runs))
	jobs, err := runJobs(s.r, run.ID)
	if err != nil {
		return true, nil
	}
	remaining, total := s.eta.span(s.r, s.old, run, jobs, time.Now())
	s.remaining = remaining
	step, fresh := nextRelaunchStep(run, jobs, loadReported(s.r, s.pr.Number), remaining, total)
	switch step {
	case relaunchReport:
		noteReported(s.r, s.pr.Number, run, jobs)
		return true, moreFailures(run, s.old, fresh, jobLogSummaries(s.r, fresh), s.cfg.command())
	case relaunchCancel:
		if total > 0 {
			say("The last land run's other lanes need about %s more, past %d%% of the %s a land run takes, so relaunching now, which cancels it.", mins(remaining), int(relaunchWaitShare*100), mins(total))
		} else {
			say("No estimate for when the last land run's other lanes end, so relaunching now, which cancels it.")
		}
		return true, nil
	case relaunchWait:
		if !s.said {
			say("Before relaunching, waiting for the last land run's other lanes, in case they find more to fix: they should end in about %s (a land run takes about %s): https://github.com/%s/actions/runs/%d", mins(remaining), mins(total), repo, run.ID)
			s.said = true
		}
		return false, nil
	}
	return true, nil
}

// span is how long until the run's `CI OK` should report, and how long that is from the run's
// start; both 0 until its lanes are picked.
func (t *etaTracker) span(r runner, head string, run workflowRun, jobs []runJob, now time.Time) (time.Duration, time.Duration) {
	listed, changed := listedLanes(jobs)
	if !changed {
		return 0, 0
	}
	if !t.loaded {
		t.model = loadModel(r, now)
		ciYml, _ := r.git("show", head+":.github/workflows/"+ciWorkflow)
		t.wf = workflowJobBodies(ciYml)
		if all, err := fetchLoadJobs(r); err == nil {
			t.load = measureLoad(all, run.ID)
		}
		t.loaded = true
	}
	e := estimate(run, jobs, plannedLanes(t.wf, listed, t.model), t.model, t.load, now)
	return e.typical.Sub(now), e.typical.Sub(run.attemptStart())
}

// moreFailures names the jobs that failed in the previous land run since `land` last reported it.
func moreFailures(run workflowRun, old string, jobs []runJob, summaries map[int64][]string, again string) error {
	var b strings.Builder
	fmt.Fprintf(&b, "Before relaunching: more jobs failed in the last land run (on %s) since I last reported it: https://github.com/%s/actions/runs/%d\n", old[:min(12, len(old))], repo, run.ID)
	for _, job := range jobs {
		fmt.Fprintf(&b, "  %s: %s %s\n", job.Name, job.Conclusion, job.URL)
		for _, line := range summaries[job.ID] {
			b.WriteString(strings.TrimRight("      "+line, " ") + "\n")
		}
	}
	fmt.Fprintf(&b, "Fix these too, commit, and land again (%s). Already covered by your new commits, or a flake? Land again as is: each failure is reported once.", again)
	return errors.New(b.String())
}
