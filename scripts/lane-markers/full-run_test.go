package main

import (
	"encoding/json"
	"fmt"
	"reflect"
	"regexp"
	"sort"
	"strings"
	"testing"

	"go.yaml.in/yaml/v4"
)

// David's condition for narrow lane inputs (#1669): the nightly run and the run before a release
// run every lane, whatever the markers say, so a file a lane's inputs miss still gets tested
// within a day, and before anything ships. These run the real ci.yml's own expressions.

// releaseLessWindows is the one exception, and no marker's doing: a release gate leaves out the
// Windows lanes while the release ships no Windows (`changes`' `windows-lanes`).
var releaseLessWindows = []string{"desktop-e2e-windows", "desktop-rust-windows"}

// ciRun is one run of the real ci.yml, as far as its lanes go.
type ciRun struct {
	name         string
	event, ref   string
	inputs       map[string]any
	filters      string // what every filter output reads
	windowsLanes any    // the `windows-lanes` step's output, null when the step didn't run
	allVerified  bool   // hand the lanes a plan that says every marker matched, whatever the plan step would say
}

var (
	nightly     = ciRun{name: "the nightly", event: "schedule", ref: main_, inputs: map[string]any{}, filters: "", allVerified: true}
	releaseGate = ciRun{name: "the run before a release", event: "workflow_dispatch", ref: "refs/heads/release/v1.2.3",
		inputs: map[string]any{"run_all": true}, filters: "false", windowsLanes: "run", allVerified: true}
	releaseGateNoWindows = ciRun{name: "the run before a release without Windows", event: "workflow_dispatch", ref: "refs/heads/release/v1.2.3",
		inputs: map[string]any{"run_all": true}, filters: "false", windowsLanes: "skip", allVerified: true}
	pullRequest = ciRun{name: "a land run of a PR", event: "pull_request", ref: prRef, inputs: map[string]any{}, filters: "true"}
)

// evaluated is what ci.yml's expressions answer for one run.
type evaluated struct {
	runs    map[string]bool // job id → its `if:`
	outputs map[string]string
	ctx     runContext
	hashes  map[string]string // lane id → lane hash
	skips   string            // `CI OK`'s `FULL_RUN_SKIPS`
}

// expressions evaluates ci.yml's expressions with the run's `github` and `inputs`.
type expressions struct {
	t              *testing.T
	run            string
	github, inputs map[string]any
}

func (e expressions) eval(what, src string, more map[string]any) any {
	e.t.Helper()
	vars := map[string]any{"github": e.github, "inputs": e.inputs}
	for k, v := range more {
		vars[k] = v
	}
	v, err := evalExpression(src, vars, map[string]func([]any) (any, error){
		"cancelled": func([]any) (any, error) { return false, nil },
		"always":    func([]any) (any, error) { return true, nil },
	})
	if err != nil {
		e.t.Fatalf("%s: %s: %v\n%s", e.run, what, err, src)
	}
	return v
}

func (r ciRun) evaluate(t *testing.T, tr tree, c *config) evaluated {
	t.Helper()
	e := expressions{t: t, run: r.name, inputs: r.inputs,
		github: map[string]any{"event_name": r.event, "ref": r.ref, "event": map[string]any{}}}
	jobs := mapGet(c.doc, "jobs")
	out := evaluated{runs: map[string]bool{}, outputs: map[string]string{}, ctx: r.context(e, jobs)}
	var plan string
	plan, out.hashes = r.plan(t, tr, c, out.ctx)

	filters := map[string]any{}
	for name := range c.filters {
		filters[name] = r.filters
	}
	stepOutputs := func(m map[string]any) map[string]any { return map[string]any{"outputs": m} }
	steps := map[string]any{"steps": map[string]any{
		"filter":        stepOutputs(filters),
		"lanes":         stepOutputs(map[string]any{"lanes": plan}),
		"windows-lanes": stepOutputs(map[string]any{"lanes": r.windowsLanes}),
		"mode":          stepOutputs(map[string]any{"land": "true", "ignored": "false"}),
	}}
	outputs := map[string]any{}
	for name, src := range mapPairs(mapGet(mapGet(jobs, changesJobID), "outputs")) {
		value := asString(e.eval("output "+name, scalar(src), steps))
		out.outputs[name], outputs[name] = value, value
	}
	needs := map[string]any{"needs": map[string]any{changesJobID: map[string]any{"result": "success", "outputs": outputs}}}
	for _, l := range c.lanes {
		for _, id := range l.jobs {
			out.runs[id] = truthy(e.eval("job "+id, scalar(mapGet(mapGet(jobs, id), "if")), needs))
		}
	}
	for _, s := range seqItems(mapGet(mapGet(jobs, gateJobID), "steps")) {
		if src := scalar(mapGet(mapGet(s, "env"), "FULL_RUN_SKIPS")); src != "" {
			out.skips = asString(e.eval("FULL_RUN_SKIPS", src, needs))
		}
	}
	return out
}

// context is what `plan` and `verify` are told about the run, from the two steps' own env.
func (r ciRun) context(e expressions, jobs *yaml.Node) runContext {
	e.t.Helper()
	runAll := func(job, step string) bool {
		e.t.Helper()
		for _, s := range seqItems(mapGet(mapGet(jobs, job), "steps")) {
			if scalar(mapGet(s, "name")) == step {
				return truthy(e.eval(step, scalar(mapGet(mapGet(s, "env"), "RUN_ALL")), nil))
			}
		}
		e.t.Fatalf("job %s has no step %q", job, step)
		return false
	}
	ctx := runContext{event: r.event, ref: r.ref, mainRef: main_, repo: repo, runAll: runAll(changesJobID, "Plan the lanes from their markers")}
	if r.event == "pull_request" {
		ctx.headRepo, ctx.authorType, ctx.author = repo, "User", "vdavid"
	}
	if verify := runAll(gateJobID, "Prove every lane skip"); verify != ctx.runAll {
		e.t.Fatalf("%s: `verify` gets run-all=%v and `plan` %v", r.name, verify, ctx.runAll)
	}
	return ctx
}

// plan is the `lanes` output with a marker for every lane's exact inputs sitting in `main`'s
// scope, and every lane's hash.
func (r ciRun) plan(t *testing.T, tr tree, c *config, ctx runContext) (string, map[string]string) {
	t.Helper()
	plan, hashes := map[string]decision{}, map[string]string{}
	for _, l := range c.lanes {
		hash := laneHash(l.id, laneInputs(tr, c, l))
		d := decide(l.id, hash, ctx, []marker{{key: markerKey(l.id, hash), ref: main_}}, map[string]bool{main_: true})
		if ctx.event != "pull_request" && d.Verified {
			t.Errorf("%s: the plan skips %s on its marker", r.name, l.id)
		}
		d.Verified = d.Verified || r.allVerified
		plan[l.id], hashes[l.id] = d, hash
	}
	raw, err := json.Marshal(plan)
	if err != nil {
		t.Fatal(err)
	}
	return string(raw), hashes
}

// asString is how an expression's value reads in a job output.
func asString(v any) string {
	if v == nil {
		return ""
	}
	return fmt.Sprint(v)
}

func skippedLanes(c *config, runs map[string]bool) []string {
	skipped := []string{}
	for _, l := range c.lanes {
		if !runs[l.id] {
			skipped = append(skipped, l.id)
		}
	}
	sort.Strings(skipped)
	return skipped
}

func TestTheNightlyAndTheReleaseGateRunEveryLane(t *testing.T) {
	tr, c := realConfig(t)
	statusCall := regexp.MustCompile(`\b(cancelled|always|failure)\(\)`)
	for _, tc := range []struct {
		run     ciRun
		skipped []string
	}{
		{nightly, []string{}},
		{releaseGate, []string{}},
		{releaseGateNoWindows, releaseLessWindows},
	} {
		got := tc.run.evaluate(t, tr, c)
		if !got.ctx.runAll || got.outputs["full"] != "true" {
			t.Errorf("%s isn't a full run: run-all=%v, full=%q", tc.run.name, got.ctx.runAll, got.outputs["full"])
		}
		if skipped := skippedLanes(c, got.runs); !reflect.DeepEqual(skipped, tc.skipped) {
			t.Errorf("%s skips %v with every marker matching, want %v", tc.run.name, skipped, tc.skipped)
		}
		excused := idSet(got.skips)
		for _, l := range c.lanes {
			// A job skips along with one it needs, unless its `if:` asks for the status itself.
			cond := scalar(mapGet(mapGet(mapGet(c.doc, "jobs"), l.id), "if"))
			for _, need := range l.jobs {
				if !got.runs[need] && got.runs[l.id] && !statusCall.MatchString(cond) {
					t.Errorf("%s: %s would skip along with %s", tc.run.name, l.id, need)
				}
			}
			// And if a lane did skip, `CI OK` is red, marker or not.
			needs := map[string]jobNeed{changesJobID: {Result: "success", Outputs: got.outputs}}
			for _, other := range c.lanes {
				needs[other.id] = jobNeed{Result: "success"}
			}
			needs[l.id] = jobNeed{Result: "skipped"}
			bad := verifyLanes(verifyInput{
				lanes: c.lanes, hashes: got.hashes, needs: needs, ctx: got.ctx,
				markers: []marker{{key: markerKey(l.id, got.hashes[l.id]), ref: main_}}, trusted: map[string]bool{main_: true}, fullRunSkips: excused,
			})
			if red := len(bad) > 0; red == excused[l.id] {
				t.Errorf("%s: with %s skipped, `CI OK` is red = %v (%v)", tc.run.name, l.id, red, bad)
			}
		}
		if want := idSet(strings.Join(tc.skipped, ",")); !reflect.DeepEqual(excused, want) {
			t.Errorf("%s: `CI OK` excuses %v, want exactly %v", tc.run.name, excused, want)
		}
	}
}

// The same evaluation of a pull request, where matching markers do skip every lane: without it, an
// evaluator that called everything true would pass the test above.
func TestAPullRequestSkipsLanesOnTheirMarkers(t *testing.T) {
	tr, c := realConfig(t)
	got := pullRequest.evaluate(t, tr, c)
	if skipped := skippedLanes(c, got.runs); len(skipped) != len(c.lanes) {
		t.Errorf("only %v skip, want all %d lanes", skipped, len(c.lanes))
	}
}

// Both runs also have to happen: the nightly on a daily schedule, and the release's as a dispatch
// with `run_all` on, which `scripts/release-finish` then waits for by its marker job.
func TestTheFullRunsAreStarted(t *testing.T) {
	tr, c := realConfig(t)
	daily := regexp.MustCompile(`^\d+ \d+ \* \* \*$`)
	schedules := seqItems(mapGet(mapGet(c.doc, "on"), "schedule"))
	if len(schedules) != 1 || !daily.MatchString(scalar(mapGet(schedules[0], "cron"))) {
		t.Errorf("ci.yml has no single daily schedule")
	}
	script, err := tr.read("scripts/release.sh")
	if err != nil {
		t.Fatal(err)
	}
	if !regexp.MustCompile(`(?m)^\s*dispatch_on_branch ci\.yml -f run_all=true$`).Match(script) {
		t.Error("scripts/release.sh no longer dispatches ci.yml with run_all on")
	}
	fullRun := mapGet(mapGet(c.doc, "jobs"), "full-run")
	if scalar(mapGet(fullRun, "name")) != "Full run (run_all)" || scalar(mapGet(fullRun, "if")) != "inputs.run_all" {
		t.Error("the job that tells the release gate a run was full changed its name or its `if:`")
	}
}

// The full-run test bites: here is a lane whose `if:` lost its full-run clause.
func TestAFullRunTestSeesALaneThatHeedsItsMarker(t *testing.T) {
	tr, c := realConfig(t)
	raw, err := tr.read(c.workflow)
	if err != nil {
		t.Fatal(err)
	}
	const clause = "needs.changes.outputs.full == 'true' || (needs.changes.outputs.svelte == 'true' &&"
	broken := strings.Replace(string(raw), clause, "(needs.changes.outputs.svelte == 'true' &&", 1)
	if broken == string(raw) {
		t.Fatal("the Svelte lane's `if:` moved; update this test")
	}
	ov := overlayTree{tree: tr, path: c.workflow, content: broken}
	oc := mustConfig(t, ov)
	for _, r := range []ciRun{nightly, releaseGate} {
		if skipped := skippedLanes(oc, r.evaluate(t, ov, oc).runs); !reflect.DeepEqual(skipped, []string{"desktop-svelte"}) {
			t.Errorf("%s skips %v, want the Svelte lane", r.name, skipped)
		}
	}
}
