package main

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestPickAdoption(t *testing.T) {
	own := openPRHead{Number: 1849, URL: "https://github.com/o/r/pull/1849", HeadRefName: "worktree-agent-a1", HeadRefOid: "aaa"}
	other := openPRHead{Number: 1850, URL: "https://github.com/o/r/pull/1850", HeadRefName: "worktree-agent-b2", HeadRefOid: "bbb"}
	fork := openPRHead{Number: 77, URL: "https://github.com/o/r/pull/77", HeadRefName: "main", HeadRefOid: "ccc", IsCrossRepository: true}

	if a, err := pickAdoption(nil); err != nil || a.adopted() {
		t.Errorf("no match: got %+v, %v; want no adoption", a, err)
	}
	a, err := pickAdoption([]openPRHead{own})
	if err != nil || a.branch != "worktree-agent-a1" || a.lease != "aaa" || a.pr.Number != 1849 {
		t.Errorf("one match: got %+v, %v; want PR #1849 adopted with lease aaa", a, err)
	}
	for name, matches := range map[string][]openPRHead{"a fork": {fork}, "several": {own, other}} {
		a, err := pickAdoption(matches)
		if !errors.Is(err, errAdoptAmbiguous) || a.adopted() {
			t.Errorf("%s: got %+v, %v; want errAdoptAmbiguous", name, a, err)
			continue
		}
		for _, m := range matches {
			if !strings.Contains(err.Error(), m.URL) {
				t.Errorf("%s: the message doesn't name %s:\n%v", name, m.URL, err)
			}
		}
	}
}

func TestSamePatches(t *testing.T) {
	cases := []struct {
		name string
		a, b []string
		want bool
	}{
		{"same order", []string{"p1", "p2"}, []string{"p1", "p2"}, true},
		{"any order", []string{"p1", "p2"}, []string{"p2", "p1"}, true},
		{"one more", []string{"p1", "p2"}, []string{"p1"}, false},
		{"another patch", []string{"p1"}, []string{"p3"}, false},
		{"none says nothing", nil, nil, false},
	}
	for _, c := range cases {
		if got := samePatches(c.a, c.b); got != c.want {
			t.Errorf("%s: samePatches(%v, %v) = %v, want %v", c.name, c.a, c.b, got, c.want)
		}
	}
}

func TestMatchByHeadKeepsOnlyHEAD(t *testing.T) {
	prs := []openPRHead{{Number: 1, HeadRefOid: "aaa"}, {Number: 2, HeadRefOid: "bbb"}}
	if got := matchByHead(prs, "bbb"); len(got) != 1 || got[0].Number != 2 {
		t.Errorf("got %+v, want PR 2 alone", got)
	}
}

// commitFile commits a change to name, so the commit has a patch-id (an empty one has none).
func commitFile(t *testing.T, r runner, name, content string) string {
	t.Helper()
	if err := os.WriteFile(filepath.Join(r.dir, name), []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
	mustGit(t, r, "add", name)
	mustGit(t, r, "commit", "--quiet", "-m", "change "+name)
	return mustGit(t, r, "rev-parse", "HEAD")
}

// adoptScene: an agent pushed a one-commit branch, `main` moved after, and a lead branch carries
// the agent's commit cherry-picked onto the new `main` (how #1849/#1851 came about).
func adoptScene(t *testing.T) (origin string, agent, lead runner, agentHead string) {
	t.Helper()
	origin = testOrigin(t)
	agent = testClone(t, origin, "worktree-agent-a1")
	agentHead = commitFile(t, agent, "feature.txt", "the agent's change\n")
	mustGit(t, agent, "push", "--quiet", "origin", "HEAD:refs/heads/worktree-agent-a1")
	other := testClone(t, origin, "main")
	commitFile(t, other, "elsewhere.txt", "main moved\n")
	mustGit(t, other, "push", "--quiet", "origin", "main")
	lead = testClone(t, origin, "worktree-lead")
	mustGit(t, lead, "fetch", "--quiet", "origin", "worktree-agent-a1")
	mustGit(t, lead, "cherry-pick", agentHead)
	return origin, agent, lead, agentHead
}

func TestPatchIDsMatchACherryPickOntoANewerMain(t *testing.T) {
	_, _, lead, agentHead := adoptScene(t)
	want, wantN, err := patchIDs(lead, "HEAD")
	if err != nil {
		t.Fatal(err)
	}
	got, n, err := patchIDs(lead, agentHead)
	if err != nil {
		t.Fatal(err)
	}
	if wantN != 1 || n != 1 || !samePatches(want, got) {
		t.Errorf("the cherry-pick's patch-ids %v (%d) don't match the agent's %v (%d)", want, wantN, got, n)
	}
	commitFile(t, lead, "more.txt", "the lead's own change\n")
	more, _, err := patchIDs(lead, "HEAD")
	if err != nil {
		t.Fatal(err)
	}
	if samePatches(more, got) {
		t.Errorf("a lead branch with a commit of its own matched the agent's: %v vs %v", more, got)
	}
}

func TestPushAdoptedOverwritesTheMatchedHead(t *testing.T) {
	_, _, lead, agentHead := adoptScene(t)
	head := mustGit(t, lead, "rev-parse", "HEAD")
	a := adoption{pr: pullRequest{Number: 1849, URL: "https://github.com/o/r/pull/1849"}, branch: "worktree-agent-a1", lease: agentHead}
	got, pushed, err := pushAdopted(lead, a, head)
	if err != nil {
		t.Fatal(err)
	}
	if got != head || !pushed || originSHA(t, lead, "worktree-agent-a1") != head {
		t.Errorf("got %s (pushed %v), origin at %s; want the lead's head %s on the agent's branch", got, pushed, originSHA(t, lead, "worktree-agent-a1"), head)
	}
	if sha, _ := lead.remoteSHA("worktree-lead"); sha != "" {
		t.Errorf("the lead's own branch reached origin (%s), which would invite a second PR", sha)
	}
}

func TestPushAdoptedLeavesAHeadOriginHas(t *testing.T) {
	_, agent, _, agentHead := adoptScene(t)
	a := adoption{branch: "worktree-agent-a1", lease: agentHead}
	if got, pushed, err := pushAdopted(agent, a, agentHead); err != nil || pushed || got != agentHead {
		t.Errorf("got %s (pushed %v), %v; want %s untouched", got, pushed, err, agentHead)
	}
}

func TestPushAdoptedStopsWhenTheBranchMoved(t *testing.T) {
	_, agent, lead, agentHead := adoptScene(t)
	moved := commitFile(t, agent, "later.txt", "the agent pushed again\n")
	mustGit(t, agent, "push", "--quiet", "origin", "HEAD:refs/heads/worktree-agent-a1")
	a := adoption{pr: pullRequest{Number: 1849, URL: "https://github.com/o/r/pull/1849"}, branch: "worktree-agent-a1", lease: agentHead}
	_, _, err := pushAdopted(lead, a, mustGit(t, lead, "rev-parse", "HEAD"))
	if !errors.Is(err, errAdoptAmbiguous) || !strings.Contains(err.Error(), a.pr.URL) {
		t.Errorf("got %v; want errAdoptAmbiguous naming %s", err, a.pr.URL)
	}
	if got := originSHA(t, lead, "worktree-agent-a1"); got != moved {
		t.Errorf("origin's branch is at %s, want the agent's newer push %s kept", got, moved)
	}
}

func TestSplitOwn(t *testing.T) {
	prs := []openPRHead{
		{Number: 1, HeadRefName: "other"},
		{Number: 2, HeadRefName: "mine", IsCrossRepository: true},
		{Number: 3, HeadRefName: "mine", URL: "u3"},
	}
	own, others := splitOwn(prs, "mine")
	if own.Number != 3 || own.URL != "u3" || own.State != "OPEN" {
		t.Errorf("own = %+v, want PR 3", own)
	}
	if len(others) != 2 || others[0].Number != 1 || others[1].Number != 2 {
		t.Errorf("others = %+v, want PRs 1 and 2", others)
	}
	if own, _ := splitOwn(prs, "none"); own.Number != 0 {
		t.Errorf("a branch without a PR got %+v", own)
	}
}
