// Lane markers: lets a CI lane skip when the exact set of files it reads already passed in an
// earlier trusted run, so a follow-up push, a rebase, or a re-land doesn't rerun lanes whose
// inputs didn't change.
//
// A lane's hash covers the tracked files its dorny/paths-filter filters match at the commit (the
// same matching dorny does), its definition (the workflow file it sits in, every local `uses:`
// target it reaches), the toolchain pins, and the check runner. A lane that passes saves an
// Actions cache entry keyed `lane-green-<lane>-<hash>`; a later pull request run that finds that
// key in a scope it trusts skips the lane, and `CI OK` re-checks every such skip. Trust argument
// and wiring: `CLAUDE.md` and `DETAILS.md` here.
//
// # Usage
//
//	lane-markers hash [-lane ID] [-files]      print each lane's marker key (and its inputs)
//	lane-markers delta  <context flags>        the `changes` job: is this PR docs-only, and does Scorecard read it (`delta.go`)
//	lane-markers docs-only [-base REF]         the docs-only question off CI, for `pnpm land`
//	lane-markers plan   <context flags>        the `changes` job: decide every lane, write `lanes=<json>`
//	lane-markers verify <context flags> -needs JSON [-not-gated IDS] [-full-run-skips IDS]   the `CI OK` job: fail on any unproven skip
//	lane-markers prune -repo OWNER/NAME [-dry-run]   `ci-upkeep.yml`: delete superseded and closed-PR caches
//
// Context flags: -event, -ref, -repo, -head-repo, -run-all, -main-ref, -author-type, -author, -attest.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"strings"
)

func main() {
	if len(os.Args) < 2 {
		usage()
	}
	var err error
	switch os.Args[1] {
	case "hash":
		err = runHash(os.Args[2:])
	case "plan":
		err = runPlan(os.Args[2:])
	case "verify":
		err = runVerify(os.Args[2:])
	case "prune":
		err = runPrune(os.Args[2:])
	case "delta":
		err = runDelta(os.Args[2:])
	case "docs-only":
		err = runDocsOnly(os.Args[2:])
	default:
		usage()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "lane-markers:", err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, "usage: lane-markers hash|delta|plan|verify|prune|docs-only [flags] (see main.go)")
	os.Exit(2)
}

type commonFlags struct {
	dir, rev string
	ctx      runContext
}

func addCommon(fs *flag.FlagSet, withContext bool) *commonFlags {
	c := &commonFlags{}
	fs.StringVar(&c.dir, "dir", ".", "a directory inside the repo")
	fs.StringVar(&c.rev, "rev", "HEAD", "the commit whose tree to hash")
	if withContext {
		fs.StringVar(&c.ctx.event, "event", "", "github.event_name")
		fs.StringVar(&c.ctx.ref, "ref", "", "github.ref")
		fs.StringVar(&c.ctx.repo, "repo", "", "github.repository")
		fs.StringVar(&c.ctx.headRepo, "head-repo", "", "github.event.pull_request.head.repo.full_name (empty off PRs)")
		fs.BoolVar(&c.ctx.runAll, "run-all", false, "this is a run_all dispatch")
		fs.StringVar(&c.ctx.mainRef, "main-ref", "refs/heads/main", "the default branch's ref")
		fs.StringVar(&c.ctx.authorType, "author-type", "", "github.event.pull_request.user.type (empty off PRs)")
		fs.StringVar(&c.ctx.author, "author", "", "github.event.pull_request.user.login (empty off PRs)")
		fs.BoolVar(&c.ctx.attest, "attest", false, "a push to main that skipped its lanes on a landed green head (`verified`): copy trusted markers for its lane hashes into main's scope")
	}
	return c
}

// load reads the commit's tree, the lane config, and every lane's hash.
func (c *commonFlags) load() (*config, map[string]string, map[string][]entry, error) {
	t, err := loadGitTree(c.dir, c.rev)
	if err != nil {
		return nil, nil, nil, err
	}
	cfg, err := loadConfig(t)
	if err != nil {
		return nil, nil, nil, err
	}
	hashes, inputs := map[string]string{}, map[string][]entry{}
	for _, l := range cfg.lanes {
		in := laneInputs(t, cfg, l)
		inputs[l.id], hashes[l.id] = in, laneHash(l.id, in)
	}
	return cfg, hashes, inputs, nil
}

func runHash(args []string) error {
	fs := flag.NewFlagSet("hash", flag.ExitOnError)
	c := addCommon(fs, false)
	only := fs.String("lane", "", "only this lane")
	files := fs.Bool("files", false, "also list each lane's input files")
	_ = fs.Parse(args)
	cfg, hashes, inputs, err := c.load()
	if err != nil {
		return err
	}
	if len(cfg.lanes) == 0 {
		fmt.Fprintf(os.Stderr, "No job in %s reads its entry of `needs.%s.outputs.%s` yet, so there are no lanes.\n", cfg.workflow, cfg.changesJob, laneOutput)
	}
	for _, l := range cfg.lanes {
		if *only != "" && l.id != *only {
			continue
		}
		fmt.Printf("%s\t%d files\t%s\n", l.id, len(inputs[l.id]), markerKey(l.id, hashes[l.id]))
		if *files {
			for _, e := range inputs[l.id] {
				fmt.Printf("  %s\n", e.path)
			}
		}
	}
	return nil
}

func runPlan(args []string) error {
	fs := flag.NewFlagSet("plan", flag.ExitOnError)
	c := addCommon(fs, true)
	docs := fs.Bool("docs-only", false, "a docs-only change (`delta`): no lane's filter is on, so no marker is looked up")
	_ = fs.Parse(args)
	cfg, hashes, _, err := c.load()
	if err != nil {
		return err
	}
	if len(cfg.lanes) > touchSlots {
		return fmt.Errorf("%d lanes, but `.github/actions/touch-lane-markers` and `.github/actions/attest-lane-markers` handle at most %d markers; add slots to both and raise `touchSlots`", len(cfg.lanes), touchSlots)
	}
	gh := ghLister{repo: c.ctx.repo}
	var markers []marker
	var trusted map[string]bool
	if !*docs {
		markers, trusted, err = trustedMarkers(gh, gh, c.ctx, laneKeys(cfg, hashes))
	}
	if err != nil {
		// Fail toward running: no markers means no lane skips on one, and nothing is copied.
		fmt.Printf("::warning::Couldn't list lane markers, so every lane runs on its filters: %v\n", err)
		markers, trusted = nil, nil
	}
	plan := map[string]decision{}
	for _, l := range cfg.lanes {
		d := decide(l.id, hashes[l.id], c.ctx, markers, trusted)
		plan[l.id] = d
		fmt.Printf("%s: %s (%s)\n", l.id, d.reason, d.Key)
	}
	saves := keysToSave(c.ctx, plan, markers, trusted)
	for _, k := range saves {
		fmt.Printf("Copying %s into this run's scope (%s): a trusted run passed these exact inputs.\n", k, c.ctx.ref)
	}
	out, err := json.Marshal(plan)
	if err != nil {
		return err
	}
	if err := writeOutput(laneOutput, string(out)); err != nil {
		return err
	}
	for name, keys := range map[string][]string{verifiedKeysOutput: touchKeys(c.ctx, plan), attestKeysOutput: saves} {
		if keys == nil {
			keys = []string{}
		}
		raw, err := json.Marshal(keys)
		if err != nil {
			return err
		}
		if err := writeOutput(name, string(raw)); err != nil {
			return err
		}
	}
	return nil
}

// laneKeys is every lane's marker key at this commit: the keys whose scopes `resolveTrust` judges.
func laneKeys(cfg *config, hashes map[string]string) map[string]bool {
	keys := map[string]bool{}
	for _, l := range cfg.lanes {
		keys[markerKey(l.id, hashes[l.id])] = true
	}
	return keys
}

// attestKeysOutput is the plan step's output listing the trusted markers this run copies into its
// own scope (`keysToSave`), as a JSON array. `.github/actions/attest-lane-markers` saves each.
const attestKeysOutput = "attest-keys"

// verifiedKeysOutput is the plan step's output listing the marker keys the plan trusted, as a
// JSON array. `.github/actions/touch-lane-markers` restores each one right away, so the marker
// reads as freshly used and is among the last entries LRU eviction takes while this run's lanes
// go. A marker that's only listed reads as least recently used, and losing one between `plan`
// and `CI OK`'s `verify` turned a run red with every lane green (#1368).
const verifiedKeysOutput = "verified-keys"

// touchSlots is how many restore steps `.github/actions/touch-lane-markers` has (`[0]` to
// `[touchSlots-1]`). `TestTouchActionHasOneSlotPerPossibleLane` holds the two together, and
// `plan` refuses more lanes than slots, so no verified marker goes untouched.
const touchSlots = 10

func runPrune(args []string) error {
	fs := flag.NewFlagSet("prune", flag.ExitOnError)
	repo := fs.String("repo", "", "github.repository")
	mainRef := fs.String("main-ref", "refs/heads/main", "the default branch's ref")
	dryRun := fs.Bool("dry-run", false, "print what it would delete, delete nothing")
	_ = fs.Parse(args)
	if *repo == "" {
		return fmt.Errorf("prune needs -repo")
	}
	// Caches first, open PRs second: a PR opened in between has no entry in this list, so it
	// can't read as closed.
	caches, err := listAllCaches(*repo)
	if err != nil {
		return err
	}
	open, err := listOpenPRs(*repo)
	if err != nil {
		fmt.Printf("::warning::Couldn't list open PRs, so no PR's caches go this time: %v\n", err)
		open = nil
	}
	verdicts := planPrune(caches, *mainRef, open)
	deleted := 0
	for _, v := range verdicts {
		fmt.Printf("Deleting %s on %s (%s)\n", v.entry.key, v.entry.ref, v.reason)
		if *dryRun {
			continue
		}
		// Another upkeep run's prune may have got there first; either way it's gone.
		if err := deleteCache(*repo, v.entry.id); err != nil {
			fmt.Printf("::warning::Couldn't delete %s: %v\n", v.entry.key, err)
			continue
		}
		deleted++
	}
	fmt.Printf("Deleted %d of the %d listed cache entries.\n", deleted, len(caches))
	return nil
}

func runVerify(args []string) error {
	fs := flag.NewFlagSet("verify", flag.ExitOnError)
	c := addCommon(fs, true)
	needsJSON := fs.String("needs", "", "toJSON(needs) of the CI OK job")
	notGated := fs.String("not-gated", "", "comma-separated lanes `CI OK` deliberately doesn't need (ci-ok-gate's `ciOKGateExempt`)")
	fullRunSkips := fs.String("full-run-skips", "", "comma-separated lanes this full run skips on purpose (the release gate's lanes for an OS no release ships yet)")
	_ = fs.Parse(args)
	var needs map[string]jobNeed
	if err := json.Unmarshal([]byte(*needsJSON), &needs); err != nil {
		return fmt.Errorf("-needs isn't toJSON(needs): %w", err)
	}
	cfg, hashes, _, err := c.load()
	if err != nil {
		return err
	}
	in := verifyInput{lanes: cfg.lanes, hashes: hashes, needs: needs, ctx: c.ctx, notGated: idSet(*notGated), fullRunSkips: idSet(*fullRunSkips)}
	docs, problem := verifyDocsOnly(cfg, needs, c.ctx, func() (delta, error) { return readDelta(c.dir, c.rev+"^1", c.rev) })
	if docs {
		// The docs step stood in for the light lane, and no lane skipped on a marker.
		fmt.Println("A docs-only change, by this job's own reading: `changes` ran the docs checks in the light lane's place.")
	} else {
		gh := ghLister{repo: c.ctx.repo}
		in.markers, in.trusted, in.listErr = trustedMarkers(gh, gh, c.ctx, laneKeys(cfg, hashes))
	}
	bad := verifyLanes(in)
	if problem != "" {
		bad = append(bad, problem)
	}
	if len(bad) > 0 {
		fmt.Println("These lanes skipped without proof that their inputs passed:")
		for _, b := range bad {
			fmt.Println("  " + b)
		}
		return fmt.Errorf("%d unproven lane skip(s)", len(bad))
	}
	fmt.Printf("Every skipped lane is a path-filter skip or a verified one (%d lanes).\n", len(cfg.lanes))
	return nil
}

// idSet parses a comma-separated list of lane ids.
func idSet(list string) map[string]bool {
	set := map[string]bool{}
	for _, id := range strings.Split(list, ",") {
		if id = strings.TrimSpace(id); id != "" {
			set[id] = true
		}
	}
	return set
}

// writeOutput appends `name=value` to $GITHUB_OUTPUT, or prints it off CI.
func writeOutput(name, value string) error {
	p := os.Getenv("GITHUB_OUTPUT")
	if p == "" {
		fmt.Printf("%s=%s\n", name, value)
		return nil
	}
	f, err := os.OpenFile(p, os.O_APPEND|os.O_WRONLY|os.O_CREATE, 0o644)
	if err != nil {
		return err
	}
	defer f.Close()
	_, err = fmt.Fprintf(f, "%s=%s\n", name, value)
	return err
}
