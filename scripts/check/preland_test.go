package main

import (
	"slices"
	"testing"

	"cmdr/scripts/check/checks"
)

// preLandRun selects and lane-filters a pre-land run the way main does, before
// the branch scoping.
func preLandRun(t *testing.T, args ...string) (*cliFlags, []checks.CheckDefinition) {
	t.Helper()
	flags, err := parseFlags(args)
	if err != nil {
		t.Fatalf("parseFlags(%v): %v", args, err)
	}
	selected, err := selectChecks(flags)
	if err != nil {
		t.Fatalf("selectChecks: %v", err)
	}
	return flags, applyLaneFilters(selected, flags)
}

func ids(defs []checks.CheckDefinition) []string {
	out := make([]string, len(defs))
	for i, d := range defs {
		out[i] = d.ID
	}
	return out
}

// Every lane the preset names must exist: a renamed check would drop out of the
// preset silently.
func TestPreLandChecksAllExist(t *testing.T) {
	for _, id := range slices.Concat(preLandChecks, preLandFixtureChecks) {
		if checks.GetCheckByID(id) == nil {
			t.Errorf("pre-land names %q, which isn't a check", id)
		}
	}
}

// The preset runs `--fast` plus its own lanes, slow and CI-only ones included,
// and leaves the fixture lane to `--with-fixtures`.
func TestPreLandSelectsFastPlusItsLanes(t *testing.T) {
	flags, got := preLandRun(t, "pre-land")
	gotIDs := ids(got)
	for _, id := range preLandChecks {
		if !slices.Contains(gotIDs, id) {
			t.Errorf("pre-land dropped %q", id)
		}
	}
	for _, c := range applyLaneFilters(checks.AllChecks, &cliFlags{fast: true}) {
		if !slices.Contains(gotIDs, c.ID) {
			t.Errorf("pre-land dropped the --fast lane %q", c.ID)
		}
	}
	if slices.Contains(gotIDs, preLandFixtureChecks[0]) {
		t.Errorf("pre-land ran the fixture lane without --with-fixtures")
	}
	if len(flags.checkNames) != 0 {
		t.Errorf("pre-land named %v, which would bypass the cache", flags.checkNames)
	}

	_, withFixtures := preLandRun(t, "pre-land", "--with-fixtures")
	if !slices.Contains(ids(withFixtures), preLandFixtureChecks[0]) {
		t.Errorf("pre-land --with-fixtures didn't run %q", preLandFixtureChecks[0])
	}
}

func TestPreLandRefusesWhatDoesntGoWithIt(t *testing.T) {
	for _, args := range [][]string{{"--with-fixtures"}, {"pre-land", "--pre-release"}, {"pre-land", "--only-slow"}} {
		if _, err := parseFlags(args); err == nil {
			t.Errorf("parseFlags(%v) took it, want an error", args)
		}
	}
}

func TestDropUntouchedKeepsFastAndNamedLanes(t *testing.T) {
	defs := []checks.CheckDefinition{
		{ID: "fast-lane", IsFast: true},
		{ID: "rust-lane"},
		{ID: "svelte-lane"},
		{ID: "named-lane", Nickname: "named"},
	}
	preset := []string{"fast-lane", "rust-lane", "svelte-lane", "named-lane"}
	touched := func(def *checks.CheckDefinition) bool { return def.ID == "svelte-lane" }
	kept, dropped := dropUntouched(defs, preset, []string{"named"}, touched)
	if want := []string{"fast-lane", "svelte-lane", "named-lane"}; !slices.Equal(ids(kept), want) {
		t.Errorf("kept %v, want %v", ids(kept), want)
	}
	if want := []string{"rust-lane"}; !slices.Equal(dropped, want) {
		t.Errorf("dropped %v, want %v", dropped, want)
	}
}

func TestFixtureCratesReached(t *testing.T) {
	if got := fixtureCratesReached(checks.RustTestScope{}); got != nil {
		t.Errorf("an unnarrowed scope reached %v, want none named", got)
	}
	scope := checks.RustTestScope{Narrowed: true, Packages: []string{"cmdr", "cmdr-fs", "cmdr-smb"}}
	if got := fixtureCratesReached(scope); !slices.Equal(got, []string{"cmdr-smb"}) {
		t.Errorf("got %v, want [cmdr-smb]", got)
	}
}
