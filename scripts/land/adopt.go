package main

import (
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"
)

// Adopting an open PR: a land from a branch with no PR of its own, whose commits an open PR
// already carries (the lead copied an agent's commits into its own worktree), pushes HEAD to that
// PR's branch and lands that PR. Opening a second PR beside it ran CI twice for one change
// (#1835/#1837, #1839/#1840, #1844–#1845/#1846, #1849/#1851). `DETAILS.md` § Decision: adopt the
// open PR that carries the same commits.

// openPRHead is an open PR as `gh pr list` reports it, enough to match and adopt it.
type openPRHead struct {
	Number            int       `json:"number"`
	URL               string    `json:"url"`
	HeadRefName       string    `json:"headRefName"`
	HeadRefOid        string    `json:"headRefOid"`
	IsCrossRepository bool      `json:"isCrossRepository"`
	Labels            []prLabel `json:"labels"`
}

// adoption is the open PR a land pushes to and lands instead of opening its own; zero when the
// land uses its own branch.
type adoption struct {
	pr     pullRequest
	branch string
	// lease is the SHA origin's branch was at when the PR matched: the push overwrites only that.
	lease string
}

func (a adoption) adopted() bool { return a.branch != "" }

// errAdoptAmbiguous: open PRs carry HEAD's commits, but not exactly one land can push to.
var errAdoptAmbiguous = errors.New("can't pick the open PR to land")

// pickAdoption decides what the matching open PRs mean: none, the land opens its own PR; one of
// this repo's, the land adopts it; a fork's, or several, the land stops and names them, since
// pushing to a fork isn't possible and guessing among several would leave the others open.
func pickAdoption(matches []openPRHead) (adoption, error) {
	switch {
	case len(matches) == 0:
		return adoption{}, nil
	case len(matches) == 1 && !matches[0].IsCrossRepository:
		m := matches[0]
		return adoption{
			pr:     pullRequest{Number: m.Number, State: "OPEN", URL: m.URL, Labels: m.Labels},
			branch: m.HeadRefName,
			lease:  m.HeadRefOid,
		}, nil
	case len(matches) == 1:
		return adoption{}, fmt.Errorf("%w: the open PR %s carries these same commits, but it's from a fork, which land can't push to. Land it as a contributor's PR (docs/guides/handling-prs.md), or close it, then land again", errAdoptAmbiguous, matches[0].URL)
	}
	urls := make([]string, len(matches))
	for i, m := range matches {
		urls[i] = "  " + m.URL
	}
	return adoption{}, fmt.Errorf("%w: several open PRs carry these same commits, so I didn't open another:\n%s\nClose all but one, then land again", errAdoptAmbiguous, strings.Join(urls, "\n"))
}

// matchByHead keeps the PRs whose head is HEAD itself: the surest match, and what a re-run of an
// adopting land finds once it pushed.
func matchByHead(prs []openPRHead, head string) []openPRHead {
	var out []openPRHead
	for _, pr := range prs {
		if pr.HeadRefOid == head {
			out = append(out, pr)
		}
	}
	return out
}

// samePatches reports whether two branches' patch-ids (`git patch-id --stable`, one per commit)
// are the same commits, in any order. No patch-ids at all (empty commits only) never match, since
// that says nothing about the content.
func samePatches(a, b []string) bool {
	if len(a) == 0 || len(a) != len(b) {
		return false
	}
	a, b = slices.Clone(a), slices.Clone(b)
	slices.Sort(a)
	slices.Sort(b)
	return slices.Equal(a, b)
}

// parsePatchIDs reads `git patch-id` output ("<patch-id> <commit>" per line) into patch-ids.
func parsePatchIDs(out string) []string {
	var ids []string
	for line := range strings.SplitSeq(out, "\n") {
		if id, _, ok := strings.Cut(strings.TrimSpace(line), " "); ok {
			ids = append(ids, id)
		}
	}
	return ids
}

// patchIDs lists the patch-ids of the commits on tip past `origin/main`, and how many commits
// that is (a merge or an empty commit has no patch-id, so the count guards the comparison).
func patchIDs(r runner, tip string) ([]string, int, error) {
	count, err := r.git("rev-list", "--count", "origin/main.."+tip)
	if err != nil {
		return nil, 0, err
	}
	n, err := strconv.Atoi(count)
	if err != nil || n == 0 {
		return nil, n, err
	}
	log, err := r.cmd("", "git", "log", "-p", "--no-color", "origin/main.."+tip)
	if err != nil {
		return nil, 0, err
	}
	out, err := r.cmd(log, "git", "patch-id", "--stable")
	if err != nil {
		return nil, 0, err
	}
	return parsePatchIDs(out), n, nil
}

// matchByPatches keeps the PRs whose commits past `origin/main` are HEAD's, patch for patch. It
// fetches the heads this clone lacks first, in one fetch.
func matchByPatches(r runner, prs []openPRHead, head string) ([]openPRHead, error) {
	want, wantN, err := patchIDs(r, head)
	if err != nil || len(want) == 0 {
		return nil, err
	}
	var missing []string
	for _, pr := range prs {
		if _, err := r.git("cat-file", "-e", pr.HeadRefOid+"^{commit}"); err != nil {
			missing = append(missing, fmt.Sprintf("refs/pull/%d/head", pr.Number))
		}
	}
	if len(missing) > 0 {
		if _, err := r.git(append([]string{"fetch", "--quiet", "origin"}, missing...)...); err != nil {
			return nil, fmt.Errorf("couldn't fetch the open PRs' heads to check whether one already carries these commits:\n%w", err)
		}
	}
	var out []openPRHead
	for _, pr := range prs {
		ids, n, err := patchIDs(r, pr.HeadRefOid)
		if err != nil {
			return nil, err
		}
		if n == wantN && samePatches(want, ids) {
			out = append(out, pr)
		}
	}
	return out, nil
}

// listOpenPRs lists the open PRs into `main`: where both the branch's own PR and one to adopt are.
func listOpenPRs(r runner) ([]openPRHead, error) {
	var prs []openPRHead
	err := r.ghJSON(&prs, "pr", "list", "-R", repo, "--state", "open", "--base", "main", "--limit", "200", "--json", "number,url,headRefName,headRefOid,isCrossRepository,labels")
	return prs, err
}

// splitOwn takes the branch's own open PR out of the list.
func splitOwn(prs []openPRHead, branch string) (own pullRequest, others []openPRHead) {
	for _, pr := range prs {
		if pr.HeadRefName == branch && !pr.IsCrossRepository {
			own = pullRequest{Number: pr.Number, State: "OPEN", URL: pr.URL, Labels: pr.Labels}
			continue
		}
		others = append(others, pr)
	}
	return own, others
}

// findPR fills in which open PR the land uses, when there's a branch left to land: the branch's
// own, else one to adopt (`pickAdoption`): one whose head is HEAD, else one whose commits are
// HEAD's, patch for patch. read is a `listOpenPRs` already under way.
func findPR(r runner, state *branchState, read func() ([]openPRHead, error)) error {
	if state.landed || state.branch == "" {
		return nil
	}
	prs, err := read()
	if err != nil {
		return err
	}
	var others []openPRHead
	if state.own, others = splitOwn(prs, state.branch); state.own.Number != 0 {
		return nil
	}
	head, err := r.git("rev-parse", "HEAD")
	if err != nil {
		return err
	}
	matches := matchByHead(others, head)
	if len(matches) == 0 {
		if matches, err = matchByPatches(r, others, head); err != nil {
			return err
		}
	}
	state.adopted, err = pickAdoption(matches)
	if state.adopted.adopted() {
		say("%s already carries these commits, so landing that PR: pushing HEAD to its branch %s.", state.adopted.pr.URL, state.adopted.branch)
	}
	return err
}

// pushAdopted pushes HEAD to the adopted PR's branch, overwriting it only while it's still at the
// SHA that matched (an explicit lease: its commits are patch-identical, never in this branch's
// history, so `--force-if-includes` would refuse). It runs the pre-push hook first, like
// `pushBranch`, and returns the SHA on origin and whether it pushed.
func pushAdopted(r runner, a adoption, head string) (string, bool, error) {
	if head == a.lease {
		return head, false, nil
	}
	if err := runPrePushHook(r, a.branch, head, a.lease); err != nil {
		return "", false, fmt.Errorf("the pre-push hook stopped the push to %s's branch; fix what it says (commit any fix it made), then land again: pnpm land\n%w", a.pr.URL, err)
	}
	say("Pushing to %s...", a.branch)
	for retries := 0; ; retries++ {
		porcelain, err := r.git("push", "--porcelain", "--no-verify", fmt.Sprintf("--force-with-lease=refs/heads/%s:%s", a.branch, a.lease), "origin", "HEAD:refs/heads/"+a.branch)
		if err == nil {
			return head, true, nil
		}
		if reason, rejected := remoteRejection(porcelain, "refs/heads/"+a.branch); rejected {
			next, wait := afterGHFailure(nil, transientRetries-retries, 0, time.Now())
			if next != ghRetryTransient {
				return "", false, &errRemoteRejected{reason: reason, cause: err}
			}
			say("Origin turned the push away on its side (%s), so trying again in %s.", reason, wait.Round(time.Second))
			pause(wait + jitter(wait/10))
			continue
		}
		return "", false, fmt.Errorf("%w: the push to %s's branch %s didn't go through, most likely because it moved since I matched it (someone pushed to it). Look at it, then land again: pnpm land\n%w", errAdoptAmbiguous, a.pr.URL, a.branch, err)
	}
}
