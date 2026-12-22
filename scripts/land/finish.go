package main

import (
	"fmt"
	"net/url"
	"sync"
)

// The tidy-up after a land: sync local `main`, delete the landed remote branch, stop the
// branch's leftover runs, and drop the cancelled ones on the landed head.

// finish syncs local `main` with origin's, deletes the landed remote branch, and sorts its leftover
// runs, all at once. Each is best-effort: the land already happened, so trouble here is a message,
// not a failure. head is the SHA this land just put on `main` and has on origin's branch, or "".
func finish(r runner, branch, head string) error {
	// The push to `main` moved `origin/main` here too; only GitHub's merge has to be fetched.
	if head == "" || !r.isAncestor(head, "origin/main") {
		if _, err := fetchMain(r); err != nil {
			say("Couldn't fetch origin/main: %v", err)
			return nil
		}
	}
	var tasks sync.WaitGroup
	tasks.Go(func() { syncMain(r) })
	if deleteBranchAt(r, branch, head) {
		tidyLeftoverRuns(r, branch, head)
	} else {
		tidyLeftoverRuns(r, branch, deleteLandedBranch(r, branch))
	}
	tasks.Wait()
	return nil
}

// deleteBranchAt deletes origin's branch in one round trip while it's still at head, which `main`
// holds by now. Anything else (it moved, it's gone, head is unknown) is `deleteLandedBranch`'s.
func deleteBranchAt(r runner, branch, head string) bool {
	if head == "" || !r.isAncestor(head, "origin/main") {
		return false
	}
	_, err := r.git("push", "--quiet", "--no-verify", fmt.Sprintf("--force-with-lease=refs/heads/%s:%s", branch, head), "origin", ":refs/heads/"+branch)
	return err == nil
}

// deleteLandedBranch deletes origin's branch once `origin/main` holds all of it, whichever way it
// landed (a fast-forward, or a merge commit with the head as a parent). It asks `main`, never the
// local HEAD: a worktree that committed more while CI ran still has a fully landed remote branch.
// Best-effort, like the rest of `finish`. It returns the landed head it found on origin, or "" when
// origin's branch is gone or holds commits `main` lacks.
func deleteLandedBranch(r runner, branch string) string {
	remote, err := r.fetchBranch(branch)
	if err != nil {
		say("Couldn't read origin/%s, so I left it: %v", branch, err)
		return ""
	}
	if remote == "" {
		return ""
	}
	if !r.isAncestor(remote, "origin/main") {
		say("Left origin/%s alone: it points at %s, which has commits main doesn't.", branch, remote[:12])
		return ""
	}
	if _, err := r.git("push", "--quiet", "--no-verify", "origin", "--delete", branch); err != nil {
		say("Couldn't delete origin/%s: %v", branch, err)
	}
	return remote
}

// tidyLeftoverRuns sorts the landed branch's runs (`leftoverRuns`): it cancels the unfinished ones on
// older heads (an older push's CI, CodeQL, a land run) and deletes the cancelled ones on the landed
// head, so `main`'s badge reads what passed. Best-effort, like the rest of `finish`.
func tidyLeftoverRuns(r runner, branch, landed string) {
	var runs struct {
		WorkflowRuns []workflowRun `json:"workflow_runs"`
	}
	if err := r.ghAPI(&runs, fmt.Sprintf("repos/%s/actions/runs?branch=%s&per_page=100", repo, url.QueryEscape(branch))); err != nil {
		say("Couldn't list %s's runs to stop the leftovers: %v", branch, err)
		return
	}
	sorted := leftoverRuns(runs.WorkflowRuns, repo, landed)
	for _, run := range sorted.stop {
		// A run can finish between the list and the cancel, so a refusal is only a note.
		if _, err := r.gh("api", "-X", "POST", fmt.Sprintf("repos/%s/actions/runs/%d/cancel", repo, run.ID), "--silent"); err != nil {
			say("Couldn't stop leftover run %d (it may have just finished): %v", run.ID, err)
			continue
		}
		say("Stopped leftover run https://github.com/%s/actions/runs/%d, which nothing waits on now.", repo, run.ID)
	}
	for _, run := range sorted.drop {
		if _, err := r.gh("api", "-X", "DELETE", fmt.Sprintf("repos/%s/actions/runs/%d", repo, run.ID), "--silent"); err != nil {
			say("Couldn't delete cancelled run %d on the landed head, so main's badge may read red: %v", run.ID, err)
			continue
		}
		say("Deleted cancelled run %d on the landed head (%q), so main's badge reads green.", run.ID, run.DisplayTitle)
	}
}

// syncMain fast-forwards local `main` to `origin/main` as last fetched, never checking it out here:
// wherever it's checked out, that worktree moves only when it's clean.
func syncMain(r runner) {
	list, err := r.git("worktree", "list", "--porcelain")
	if err != nil {
		say("Couldn't list worktrees: %v", err)
		return
	}
	wt, checkedOut := worktreeOf(parseWorktrees(list), "main")
	if !checkedOut {
		if _, err := r.git("fetch", "--quiet", "origin", "main:main"); err != nil {
			say("Local main didn't fast-forward; see what it has that origin lacks: git log origin/main..main\n%v", err)
			return
		}
		say("Local main is at origin/main.")
		return
	}
	at := runner{dir: wt.path}
	if status, err := at.git("status", "--porcelain"); err != nil || status != "" {
		say("main is checked out at %s with uncommitted changes, so I left it. Fast-forward it when it's clean:\n  git -C %s merge --ff-only origin/main", wt.path, wt.path)
		return
	}
	if _, err := at.git("merge", "--quiet", "--ff-only", "origin/main"); err != nil {
		say("main at %s didn't fast-forward; see what it has that origin lacks: git -C %s log origin/main..main\n%v", wt.path, wt.path, err)
		return
	}
	say("Local main (%s) is at origin/main.", wt.path)
}
