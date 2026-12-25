package checks

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

// RunPropertyMutants applies every mutant record and runs its catcher, failing
// when a property stays green under the change its record says it catches (a
// vacuous property), goes red for some other reason, or is already red without
// the mutant (an input that proves nothing). It works in a mirror of the tree
// under `target/property-mutants/`, never in the checkout: a mutant left behind
// by an interrupted run must never reach a commit, and the lanes running beside
// this one must never compile one.
func RunPropertyMutants(ctx *CheckContext) (CheckResult, error) {
	return runPropertyMutants(ctx, propertyKinds, filepath.Join(ctx.RootDir, "target", "property-mutants"))
}

func runPropertyMutants(ctx *CheckContext, kinds []propertyKind, workDir string) (CheckResult, error) {
	records, problems, err := loadMutantRecords(ctx.RootDir, kinds)
	if err != nil {
		return CheckResult{}, err
	}
	if len(problems) > 0 {
		return CheckResult{}, fmt.Errorf("%d mutant %s can't be applied; `pnpm check mutant-records` lists them:\n  - %s",
			len(problems), Pluralize(len(problems), "record", "records"), strings.Join(problems, "\n  - "))
	}
	records, err = filterMutantRecords(records, os.Getenv("CMDR_MUTANT_PROPERTIES"), os.Getenv("CMDR_MUTANT_SKIP_PROPERTIES"))
	if err != nil {
		return CheckResult{}, err
	}
	if len(records) == 0 {
		return Success("no mutant records to run"), nil
	}

	for _, kind := range kinds {
		if kind.prepare == nil || !slices.ContainsFunc(records, func(r mutantRecord) bool {
			name, _ := r.kindAndName()
			return name == kind.name
		}) {
			continue
		}
		if err := kind.prepare(); err != nil {
			return CheckResult{}, err
		}
	}

	tree := filepath.Join(workDir, "tree")
	if err := syncMutantTree(ctx.RootDir, tree, filepath.Join(workDir, "tree-files.txt")); err != nil {
		return CheckResult{}, fmt.Errorf("couldn't mirror the tree into %s: %w", tree, err)
	}
	report := func(string) {}
	if ctx.CI {
		// A job that runs out of time says how far it got, and where the time went.
		report = func(line string) { fmt.Fprintln(os.Stderr, line) }
	}
	failures := killMutants(tree, kinds, records, report)
	if len(failures) > 0 {
		return CheckResult{}, fmt.Errorf("%d of %d mutant %s didn't prove %s property can fail (`scripts/check/checks/DETAILS.md` § \"Property mutants\"):\n%s",
			len(failures), len(records), Pluralize(len(records), "record", "records"),
			Pluralize(len(failures), "its", "their"), strings.Join(failures, "\n"))
	}
	return Success(fmt.Sprintf("%d %s caught, each by the property it's recorded against",
		len(records), Pluralize(len(records), "mutant", "mutants"))), nil
}

// filterMutantRecords keeps the records whose property the comma-separated
// `CMDR_MUTANT_PROPERTIES` / `CMDR_MUTANT_SKIP_PROPERTIES` lists select
// (`fuzz:write_sequences`, say), by selectNamed's rule: both empty keeps every
// record, and a name no record carries fails. It lets one CI job run a slow
// property's records while another skips them.
func filterMutantRecords(records []mutantRecord, only, skip string) ([]mutantRecord, error) {
	var properties []string
	for _, r := range records {
		if !slices.Contains(properties, r.Property) {
			properties = append(properties, r.Property)
		}
	}
	selected, err := selectNamed(properties, only, skip, "recorded property")
	if err != nil {
		return nil, err
	}
	if len(selected) == len(properties) {
		return records, nil
	}
	return slices.DeleteFunc(slices.Clone(records), func(r mutantRecord) bool {
		return !slices.Contains(selected, r.Property)
	}), nil
}

// killMutants runs every record's catcher without its mutant, which must pass,
// and with it, which must fail printing the record's `expect`. It returns one
// message per record that didn't hold up, and leaves the tree clean. report gets
// a line per build and per run, with its time.
func killMutants(tree string, kinds []propertyKind, records []mutantRecord, report func(line string)) []string {
	var failures []string
	perKind := make([][]numberedMutant, len(kinds))
	for i, r := range records {
		name, _ := r.kindAndName()
		at := slices.IndexFunc(kinds, func(k propertyKind) bool { return k.name == name })
		if at < 0 {
			failures = append(failures, fmt.Sprintf("  %s: no property kind runs it", r.label()))
			continue
		}
		perKind[at] = append(perKind[at], numberedMutant{mutantRecord: r, number: i + 1})
	}
	for i, kind := range kinds {
		k := mutantKiller{tree: tree, kind: kind, total: len(records), report: report}
		k.kill(perKind[i])
		failures = append(failures, k.failures...)
	}
	return failures
}

// mutantKiller works through one kind's records.
type mutantKiller struct {
	tree     string
	kind     propertyKind
	total    int
	report   func(line string)
	failures []string
	// cleanBuilds is set once the tree is known to build with no mutant in it.
	cleanBuilds bool
}

func (k *mutantKiller) fail(r numberedMutant, format string, args ...any) {
	k.failures = append(k.failures, fmt.Sprintf("  %s: %s", r.label(), fmt.Sprintf(format, args...)))
}

// kill puts every mutant it can behind a switch in one build, and gives the rest
// a build each.
func (k *mutantKiller) kill(records []numberedMutant) {
	if len(records) == 0 {
		return
	}
	if k.kind.build == nil {
		k.killOneByOne(records)
		return
	}
	var switched, alone []numberedMutant
	for _, r := range records {
		if err := k.switchable(r); err != nil {
			k.report(fmt.Sprintf("  mutant %d/%d %s gets its own build: %v", r.number, k.total, r.Property, err))
			alone = append(alone, r)
		} else {
			switched = append(switched, r)
		}
	}
	k.killOneByOne(append(alone, k.killSwitched(switched)...))
}

func (k *mutantKiller) switchable(r numberedMutant) error {
	source, err := os.ReadFile(filepath.Join(k.tree, filepath.FromSlash(r.File)))
	if err != nil {
		return err
	}
	_, err = mutantSwitchSpot(string(source), r.mutantRecord)
	return err
}

// killSwitched builds every record's mutant into the tree at once and runs the
// one build with each of them on in turn. It returns the records that need their
// own build: a mutant that doesn't compile takes the whole build down, so a
// failed one is split in half until the mutant at fault is alone.
func (k *mutantKiller) killSwitched(records []numberedMutant) (alone []numberedMutant) {
	if len(records) == 0 {
		return nil
	}
	restore, err := applySwitches(k.tree, records)
	if err != nil {
		k.report(fmt.Sprintf("  %d %s can't share a build: %v", len(records), Pluralize(len(records), "mutant", "mutants"), err))
		return records
	}
	built := k.build(fmt.Sprintf("%d switched %s", len(records), Pluralize(len(records), "mutant", "mutants")), records)
	if built == nil {
		k.runSwitched(records)
	}
	if err := restore(); err != nil {
		k.fail(records[0], "couldn't restore the mirror (the next run re-copies it): %v", err)
	}
	if built == nil {
		return nil
	}
	if len(records) == 1 {
		return records
	}
	if !k.cleanBuilds && !k.buildClean(records) {
		return nil // The tree itself is broken: no half of it would build either.
	}
	half := len(records) / 2
	return append(k.killSwitched(records[:half]), k.killSwitched(records[half:])...)
}

// runSwitched runs what killSwitched built.
func (k *mutantKiller) runSwitched(records []numberedMutant) {
	for _, r := range k.greenWithoutMutant(records) {
		on, cleanup, err := newMutantSwitch(r)
		if err != nil {
			k.fail(r, "couldn't make its mark's folder: %v", err)
			continue
		}
		start := time.Now()
		run, runErr := k.kind.run(k.tree, r.mutantRecord, on.env())
		k.report(progressLine("mutant", r, k.total, start))
		if runErr == nil && !on.tookEffect() {
			k.fail(r, "its switch NEVER TOOK EFFECT: the property ran without reaching the changed code in %s, so what it said isn't about the mutant. "+
				"Aim the record at code its property reaches:\n%s", r.File, indentOutput(run.output))
		} else {
			k.judge(r, run, runErr)
		}
		cleanup()
	}
}

// killOneByOne applies one mutant at a time and builds it: the way for a mutant
// no switch can hold.
func (k *mutantKiller) killOneByOne(records []numberedMutant) {
	if len(records) == 0 || !k.buildClean(records) {
		return
	}
	for _, r := range k.greenWithoutMutant(records) {
		restore, err := applyMutant(k.tree, r.mutantRecord)
		if err != nil {
			k.fail(r, "couldn't apply the mutant: %v", err)
			continue
		}
		start := time.Now()
		var run mutantRun
		runErr := k.kind.buildFor(k.tree, r.mutantRecord)
		if runErr == nil {
			run, runErr = k.kind.run(k.tree, r.mutantRecord, nil)
		}
		k.report(progressLine("mutant", r, k.total, start))
		if err := restore(); err != nil {
			k.fail(r, "couldn't restore %s in the mirror (the next run re-copies it): %v", r.File, err)
			continue
		}
		k.judge(r, run, runErr)
	}
}

// buildClean builds the tree with no mutant in it, and fails every record when
// it doesn't.
func (k *mutantKiller) buildClean(records []numberedMutant) bool {
	if err := k.build("no mutant", records); err != nil {
		for _, r := range records {
			k.fail(r, "doesn't build without the mutant: %v", err)
		}
		return false
	}
	k.cleanBuilds = true
	return true
}

// build compiles what records' catchers need, and reports the time. what names
// the state of the tree.
func (k *mutantKiller) build(what string, records []numberedMutant) error {
	if k.kind.build == nil {
		return nil
	}
	plain := make([]mutantRecord, len(records))
	for i, r := range records {
		plain[i] = r.mutantRecord
	}
	start := time.Now()
	err := k.kind.build(k.tree, plain)
	outcome := "built"
	if err != nil {
		outcome = "didn't build"
	}
	k.report(fmt.Sprintf("  %s: %s with %s: %.1f s", k.kind.name, outcome, what, time.Since(start).Seconds()))
	return err
}

// greenWithoutMutant runs the records' catchers with no mutant on, and returns
// the records whose catcher passed: a red one's failure can't show its mutant was
// caught. Records that run the same thing share the run.
func (k *mutantKiller) greenWithoutMutant(records []numberedMutant) []numberedMutant {
	type catcher struct{ property, input string }
	problems := map[catcher]string{}
	var green []numberedMutant
	for _, r := range records {
		c := catcher{property: r.Property, input: r.Input}
		problem, ran := problems[c]
		if !ran {
			start := time.Now()
			run, err := k.kind.run(k.tree, r.mutantRecord, nil)
			k.report(progressLine("clean", r, k.total, start))
			switch {
			case err != nil:
				problem = fmt.Sprintf("doesn't run without the mutant: %v", err)
			case run.failed:
				problem = "is red WITHOUT the mutant, so its failure can't show the mutant was caught:\n" + indentOutput(run.output)
			}
			problems[c] = problem
		}
		if problem != "" {
			k.fail(r, "%s", problem)
			continue
		}
		green = append(green, r)
	}
	return green
}

// judge records what went wrong with a mutant's run, if anything: the property
// has to go red, and to say why.
func (k *mutantKiller) judge(r numberedMutant, run mutantRun, runErr error) {
	switch {
	case runErr != nil:
		k.fail(r, "the mutant doesn't run: %v", runErr)
	case !run.failed:
		k.fail(r, "SURVIVED. With `%s` turned into `%s` in %s, the property still passes, so it doesn't catch what the record says (%s). "+
			"Make the property assert it, or aim the record at code the property does guard.", r.Find, r.Replace, r.File, r.Why)
	case !strings.Contains(run.output, r.Expect):
		k.fail(r, "went red without printing %q, so something other than this property caught the mutant:\n%s", r.Expect, indentOutput(run.output))
	}
}

// progressLine says which run of which record finished, and how long it took.
func progressLine(phase string, r numberedMutant, total int, start time.Time) string {
	return fmt.Sprintf("  %s %d/%d %s: %.1f s", phase, r.number, total, r.Property, time.Since(start).Seconds())
}

// syncMutantTree makes tree a copy of every file git lists in rootDir, tracked
// or not yet added, writing only the files whose bytes differ. A file left
// alone keeps its mtime, so cargo's fingerprints stay warm across runs; a file
// written gets a fresh one, so nothing built from a mutant reads as up to date.
// Files listed last run (manifest) and gone now are deleted; build output the
// listing never names (each workspace's `target/`) stays.
func syncMutantTree(rootDir, tree, manifest string) error {
	files, err := corpus.GitLsFiles(rootDir, "-co", "--exclude-standard")
	if err != nil {
		return err
	}
	current := map[string]bool{}
	for _, rel := range files {
		copied, err := mirrorFile(filepath.Join(rootDir, filepath.FromSlash(rel)), filepath.Join(tree, filepath.FromSlash(rel)))
		if err != nil {
			return err
		}
		if copied {
			current[rel] = true
		}
	}
	if previous, err := os.ReadFile(manifest); err == nil {
		for rel := range strings.SplitSeq(string(previous), "\n") {
			if rel != "" && !current[rel] && isRepoRelative(rel) {
				if err := os.Remove(filepath.Join(tree, filepath.FromSlash(rel))); err != nil && !os.IsNotExist(err) {
					return err
				}
			}
		}
	}
	listed := sortedKeys(current)
	if err := os.MkdirAll(filepath.Dir(manifest), 0o755); err != nil {
		return err
	}
	return os.WriteFile(manifest, []byte(strings.Join(listed, "\n")+"\n"), 0o644)
}

// mirrorFile makes dst match src, a regular file or a symlink. It reports
// false for a source that's gone (a deletion git hasn't staged yet) or is
// neither, which the mirror then doesn't hold.
func mirrorFile(src, dst string) (bool, error) {
	info, err := os.Lstat(src)
	if os.IsNotExist(err) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	switch {
	case info.Mode()&os.ModeSymlink != 0:
		return true, mirrorSymlink(src, dst)
	case info.Mode().IsRegular():
		return true, mirrorRegularFile(src, dst, info.Mode().Perm())
	default:
		return false, nil
	}
}

func mirrorSymlink(src, dst string) error {
	target, err := os.Readlink(src)
	if err != nil {
		return err
	}
	if existing, err := os.Readlink(dst); err == nil && existing == target {
		return nil
	}
	if err := replaceInMirror(dst); err != nil {
		return err
	}
	return os.Symlink(target, dst)
}

// mirrorRegularFile leaves dst alone, mtime and all, when its bytes and mode
// already match.
func mirrorRegularFile(src, dst string, perm os.FileMode) error {
	want, err := os.ReadFile(src)
	if err != nil {
		return err
	}
	if info, err := os.Lstat(dst); err == nil && info.Mode().IsRegular() && info.Mode().Perm() == perm {
		if have, err := os.ReadFile(dst); err == nil && bytes.Equal(have, want) {
			return nil
		}
	}
	if err := replaceInMirror(dst); err != nil {
		return err
	}
	return os.WriteFile(dst, want, perm)
}

// replaceInMirror clears dst's spot, whatever holds it, and makes its parent.
func replaceInMirror(dst string) error {
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	if err := os.RemoveAll(dst); err != nil && !os.IsNotExist(err) {
		return err
	}
	return nil
}
