package main

import (
	"fmt"
	"os"
	"slices"
	"strings"

	"cmdr/scripts/check/checks"
)

// `pnpm check pre-land`: before `pnpm land`, run locally what CI catches that
// `--fast` doesn't. It's `--fast` plus `preLandChecks`, each of which went red in
// CI after a green `--fast` (one night of real failures, up to 2026-12-09), narrowed to
// the lanes the branch can affect (`scopePreLand`). It's a lane selection, never a
// named run, so every lane stays cache-aware: a second pre-land on the same tree
// is all `OK (cached)`. DETAILS.md § "The pre-land preset".

// preLandSelector is the positional selector that asks for the preset.
const preLandSelector = "pre-land"

// preLandChecks are the lanes pre-land adds to `--fast`. They bypass the slow and
// CI-only filters, as named checks do, but stay cache-aware.
var preLandChecks = []string{
	"desktop-svelte-eslint-typecheck-typescript",
	"desktop-svelte-eslint-typecheck-svelte",
	"desktop-svelte-check",
	"desktop-svelte-tests-related",
	"desktop-rust-clippy",
	"desktop-rust-clippy-linux",
	"desktop-rust-clippy-windows",
	"desktop-rust-clippy-e2e-features",
	"desktop-rust-module-cycles",
	"desktop-rust-fuzz-targets-compile",
	"desktop-rust-property-mutant-records",
	"desktop-rust-app-path-std-bridge",
	"desktop-rust-app-path-text-exit-ban",
	"index-crate-isolation",
	"desktop-rust-demo-wasm",
	"scripts-go-tests",
	"desktop-bindings-fresh",
}

// preLandFixtureChecks join with `--with-fixtures`: the Docker fixture lane,
// scoped to the crates the branch touches (`CMDR_RUST_TEST_SCOPE`).
var preLandFixtureChecks = []string{"desktop-rust-integration-tests"}

// fixtureBackendCrates are the crates the fixture lane's Docker stacks serve. A
// branch whose Rust test scope reaches one gets a nudge toward `--with-fixtures`.
var fixtureBackendCrates = []string{"cmdr-smb", "cmdr-sftp", "cmdr-webdav", "cmdr-s3", "cmdr-nfs"}

// preLandIDs is the preset's own lane list for these flags.
func preLandIDs(withFixtures bool) []string {
	if !withFixtures {
		return preLandChecks
	}
	return slices.Concat(preLandChecks, preLandFixtureChecks)
}

// preLandSelection is every check the preset selects before lane filtering: the
// `--fast` set plus its own lanes. Nothing without `pre-land`.
func preLandSelection(flags *cliFlags) []checks.CheckDefinition {
	if !flags.preLand {
		return nil
	}
	var out []checks.CheckDefinition
	for _, c := range checks.AllChecks {
		if c.IsFast {
			out = append(out, c)
		}
	}
	for _, id := range preLandIDs(flags.withFixtures) {
		if c := checks.GetCheckByID(id); c != nil && !c.IsFast {
			out = append(out, *c)
		}
	}
	return out
}

// laneFilterNames is what the named-only and CI-only filters treat as named: the
// checks named on the command line, plus the preset's own lanes, which must run
// even though svelte-tests-related is named-only and clippy-windows slow.
func laneFilterNames(flags *cliFlags) []string {
	if !flags.preLand {
		return flags.checkNames
	}
	return slices.Concat(flags.checkNames, preLandIDs(flags.withFixtures))
}

// branchTouch says whether the branch's changed paths reach a check's inputs.
type branchTouch func(def *checks.CheckDefinition) bool

// dropUntouched removes the preset's own lanes that the branch can't affect; the
// `--fast` set and anything named stays. It returns the kept checks and the IDs it
// dropped.
func dropUntouched(defs []checks.CheckDefinition, preset, named []string, touches branchTouch) ([]checks.CheckDefinition, []string) {
	var kept []checks.CheckDefinition
	var dropped []string
	for _, def := range defs {
		own := slices.Contains(preset, def.ID) && !def.IsFast && !slices.Contains(named, def.ID) && !slices.Contains(named, def.Nickname)
		if own && !touches(&def) {
			dropped = append(dropped, def.ID)
			continue
		}
		kept = append(kept, def)
	}
	return kept, dropped
}

// scopePreLand narrows a pre-land run to the lanes the branch can affect: a lane
// whose inputs (the same set its cache fingerprint reads) hold none of the paths
// changed since `BranchBase` can only repeat `main`'s green. So a docs-only branch
// never builds Rust three times. When the branch's paths can't be read, nothing is
// dropped. It also sets up or suggests the fixture lane.
func scopePreLand(rootDir string, flags *cliFlags, defs []checks.CheckDefinition) []checks.CheckDefinition {
	if !flags.preLand {
		return defs
	}
	changed, err := checks.BranchChangedPaths(rootDir)
	if err != nil {
		fmt.Fprintf(os.Stderr, "pre-land: couldn't read what this branch changed, so every lane runs: %v\n", err)
		return defs
	}
	data, err := checks.CollectRepoFingerprintData(rootDir)
	if err != nil {
		fmt.Fprintf(os.Stderr, "pre-land: couldn't read the lanes' inputs, so every lane runs: %v\n", err)
		return defs
	}
	touches := func(def *checks.CheckDefinition) bool { return data.Touches(def, changed) }
	kept, dropped := dropUntouched(defs, preLandIDs(flags.withFixtures), flags.checkNames, touches)
	if len(dropped) > 0 {
		fmt.Printf("pre-land: skipping %d %s this branch doesn't touch: %s\n", len(dropped), checks.Pluralize(len(dropped), "lane", "lanes"), strings.Join(dropped, ", "))
	}
	preparePreLandFixtures(rootDir, flags, kept, touches)
	return kept
}

// preparePreLandFixtures scopes the fixture lane to the branch's crates when it
// runs. Without `--with-fixtures`, it says when the branch reaches a crate the
// lane serves.
func preparePreLandFixtures(rootDir string, flags *cliFlags, kept []checks.CheckDefinition, touches branchTouch) {
	runsFixtures := slices.ContainsFunc(kept, func(d checks.CheckDefinition) bool { return slices.Contains(preLandFixtureChecks, d.ID) })
	if flags.withFixtures && !runsFixtures {
		return
	}
	if !flags.withFixtures {
		lane := checks.GetCheckByID(preLandFixtureChecks[0])
		if lane == nil || !touches(lane) {
			return
		}
	}
	base, err := checks.BranchBase(rootDir)
	if err != nil {
		return
	}
	scope, _, err := checks.ComputeRustTestScope(rootDir, base, nil)
	if err != nil {
		return
	}
	if runsFixtures {
		if os.Getenv(checks.RustTestScopeEnv) == "" {
			_ = os.Setenv(checks.RustTestScopeEnv, scope.String())
		}
		return
	}
	if reached := fixtureCratesReached(scope); len(reached) > 0 {
		fmt.Printf("pre-land: this branch reaches %s, which the Docker fixture lanes test. Add them: pnpm check pre-land --with-fixtures\n", strings.Join(reached, ", "))
	}
}

// fixtureCratesReached names the fixture backends a narrowed scope runs. An
// unnarrowed one ("all") names none: it comes from a safety valve (a lockfile, the
// runner's own source), which says nothing about the backends.
func fixtureCratesReached(scope checks.RustTestScope) []string {
	if !scope.Narrowed {
		return nil
	}
	var out []string
	for _, c := range fixtureBackendCrates {
		if slices.Contains(scope.Packages, c) {
			out = append(out, c)
		}
	}
	return out
}
