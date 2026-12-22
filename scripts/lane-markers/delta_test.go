package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// docsFixture adds the docs filter to the fixture workflow, next to a catch-all light filter and
// a filter for a doc that a check outside the docs step reads.
func docsFixture(t *testing.T) *config {
	t.Helper()
	files := fixtureFiles()
	ci := strings.Replace(fixtureCI, "            svelte:\n", `            light:
              - '**'
            beyond-docs:
              - '**'
              - '!**/CLAUDE.md'
              - '!**/DETAILS.md'
              - '!docs/tooling/**/*.md'
            docs-with-readers:
              - 'apps/desktop/src-tauri/src/analytics/DETAILS.md'
            svelte:
`, 1)
	if ci == fixtureCI {
		t.Fatal("the fixture's svelte filter moved")
	}
	files[".github/workflows/ci.yml"] = ci
	return mustConfig(t, newMemTree(files))
}

func modified(p string) change { return change{status: 'M', mode: "100644", path: p} }

var ownPR = runContext{event: "pull_request", ref: "refs/pull/7/merge", mainRef: "refs/heads/main",
	repo: "getcmdr/cmdr", headRepo: "getcmdr/cmdr", authorType: "User", author: "test_user_1"}

func TestDocsOnly(t *testing.T) {
	cfg := docsFixture(t)
	cases := []struct {
		name    string
		changes []change
		heads   map[string]string
		want    bool
	}{
		{"one doc", []change{modified("docs/tooling/ci.md")}, nil, true},
		{"agent docs anywhere, one of them new", []change{modified("apps/desktop/src-tauri/CLAUDE.md"), {status: 'A', mode: "100644", path: "crates/x/DETAILS.md"}}, nil, true},
		{"nothing changed proves nothing", nil, nil, false},
		{"a doc and a source file", []change{modified("docs/tooling/ci.md"), modified("crates/cmdr-fs/src/lib.rs")}, nil, false},
		{"a doc outside the allowlist", []change{modified("docs/i18n/hu/style.md")}, nil, false},
		{"an embedded prompt", []change{modified("apps/desktop/src-tauri/src/agent/prompts/system.md")}, nil, false},
		{"the workflow that defines the class", []change{modified(".github/workflows/ci.yml")}, nil, false},
		{"an allowlisted doc another lane's filter reads", []change{modified("apps/desktop/src/lib/DETAILS.md")}, nil, false},
		{"an allowlisted doc a check outside the docs step reads", []change{modified("apps/desktop/src-tauri/src/analytics/DETAILS.md")}, nil, false},
		{"a deleted doc", []change{{status: 'D', mode: "000000", path: "docs/tooling/ci.md"}}, nil, false},
		{"a doc turned into a symlink", []change{{status: 'T', mode: "120000", path: "docs/tooling/ci.md"}}, nil, false},
		{"a new symlink", []change{{status: 'A', mode: "120000", path: "docs/tooling/new.md"}}, nil, false},
		{"a doc made executable", []change{{status: 'M', mode: "100755", path: "docs/tooling/ci.md"}}, nil, false},
		{"a doc with a shebang", []change{modified("docs/tooling/ci.md")}, map[string]string{"docs/tooling/ci.md": "#!/bin/sh\n"}, false},
		{"a doc with binary content", []change{modified("docs/tooling/ci.md")}, map[string]string{"docs/tooling/ci.md": "a\x00b"}, false},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got, why := docsOnly(cfg, delta{changes: c.changes, heads: c.heads})
			if got != c.want {
				t.Errorf("docsOnly = %v (%s), want %v", got, why, c.want)
			}
		})
	}
}

func TestDocsOnlyNeedsItsFilter(t *testing.T) {
	cfg := mustConfig(t, newMemTree(fixtureFiles()))
	if got, _ := docsOnly(cfg, delta{changes: []change{modified("docs/tooling/ci.md")}}); got {
		t.Error("docs-only without a `beyond-docs` filter to define it")
	}
}

// The docs step replaces the light lane only in a run this repo's own people started: a fork's or
// a bot's PR takes the ordinary lanes.
func TestDocsOnlyRunsAreTrustedPullRequests(t *testing.T) {
	with := func(f func(*runContext)) runContext { c := ownPR; f(&c); return c }
	cases := []struct {
		name string
		ctx  runContext
		want bool
	}{
		{"own PR", ownPR, true},
		{"fork", with(func(c *runContext) { c.headRepo = "someone/cmdr" }), false},
		{"deleted fork", with(func(c *runContext) { c.headRepo = "" }), false},
		{"bot", with(func(c *runContext) { c.authorType = "Bot" }), false},
		{"push", with(func(c *runContext) { c.event, c.ref = "push", "refs/heads/main" }), false},
		{"full run", with(func(c *runContext) { c.runAll = true }), false},
	}
	for _, c := range cases {
		if got := c.ctx.mayRunDocsOnly(); got != c.want {
			t.Errorf("%s: mayRunDocsOnly = %v, want %v", c.name, got, c.want)
		}
	}
}

func TestScorecardReads(t *testing.T) {
	cases := []struct {
		c    change
		head string
		want bool
	}{
		{modified("docs/a.md"), "# A\n", false},
		{modified("scripts/run.SH"), "echo\n", true},
		{change{status: 'D', mode: "000000", path: "tools/x.jar"}, "", true},
		{change{status: 'D', mode: "000000", path: "docs/a.md"}, "", false},
		{modified("apps/website/Dockerfile"), "FROM x\n", true},
		{modified(".github/workflows/x.yml"), "on: push\n", true},
		{modified("bin/tool"), "#!/usr/bin/env bash\n", true},
		{modified("assets/x.dat"), "ab\x00c", true},
		{modified("assets/late-nul.dat"), strings.Repeat("a", 1024) + "\x00", false},
		{change{status: 'M', mode: "120000", path: "link"}, "#!x", false},
	}
	for _, c := range cases {
		if got := scorecardReads(c.c, c.head); (got != "") != c.want {
			t.Errorf("%s: scorecardReads = %q, want a reason: %v", c.c.path, got, c.want)
		}
	}
}

func TestVerifyDocsOnly(t *testing.T) {
	cfg := docsFixture(t)
	docs := delta{changes: []change{modified("docs/tooling/ci.md")}}
	code := delta{changes: []change{modified("Cargo.lock")}}
	needs := func(result, claim, checked string) map[string]jobNeed {
		return map[string]jobNeed{"changes": {Result: result, Outputs: map[string]string{docsOnlyOutput: claim, docsCheckedOutput: checked}}}
	}
	cases := []struct {
		name   string
		needs  map[string]jobNeed
		ctx    runContext
		d      delta
		proven bool
		bad    bool
	}{
		{"no claim", needs("success", "false", ""), ownPR, docs, false, false},
		{"proven", needs("success", "true", "success"), ownPR, docs, true, false},
		{"the docs step didn't run", needs("success", "true", "skipped"), ownPR, docs, false, true},
		{"changes failed", needs("failure", "true", "success"), ownPR, docs, false, true},
		{"the change isn't docs", needs("success", "true", "success"), ownPR, code, false, true},
		{"a fork's claim", needs("success", "true", "success"), runContext{event: "pull_request", repo: "getcmdr/cmdr", headRepo: "x/cmdr"}, docs, false, true},
	}
	for _, c := range cases {
		proven, problem := verifyDocsOnly(cfg, c.needs, c.ctx, func() (delta, error) { return c.d, nil })
		if proven != c.proven || (problem != "") != c.bad {
			t.Errorf("%s: proven %v, problem %q; want proven %v, a problem: %v", c.name, proven, problem, c.proven, c.bad)
		}
	}
}

// Real git: the delta of a merge commit against its first parent, content included.
func TestReadDelta(t *testing.T) {
	dir := t.TempDir()
	git := func(args ...string) {
		t.Helper()
		cmd := exec.Command("git", append([]string{"-c", "user.name=t", "-c", "user.email=t@t.local", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"}, args...)...)
		cmd.Dir = dir
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}
	write := func(p, s string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, p), []byte(s), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	git("init", "-q", "-b", "main")
	write("a.md", "one\n")
	write("old name.md", "some text long enough to be a rename\n")
	git("add", ".")
	git("commit", "-qm", "base")
	git("switch", "-qc", "pr")
	write("a.md", "two\n")
	git("mv", "old name.md", "new.md")
	git("commit", "-qam", "change")
	git("switch", "-q", "main")
	write("other.md", "main moved\n")
	git("add", ".")
	git("commit", "-qm", "main moved")
	git("merge", "-q", "--no-ff", "-m", "merge", "pr")

	d, err := readDelta(dir, "HEAD^1", "HEAD")
	if err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, c := range d.changes {
		got = append(got, string(c.status)+" "+c.mode+" "+c.path)
	}
	want := "M 100644 a.md\nA 100644 new.md\nD 000000 old name.md"
	if strings.Join(got, "\n") != want {
		t.Errorf("changes:\n%s\nwant:\n%s", strings.Join(got, "\n"), want)
	}
	if d.heads["a.md"] != "two\n" {
		t.Errorf("a.md's head = %q", d.heads["a.md"])
	}
}
