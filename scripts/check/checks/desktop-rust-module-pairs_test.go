package checks

import (
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// runModulePairsOn runs the check on a fixture app of modules a to d with the given files and
// accepted pairs.
func runModulePairsOn(t *testing.T, files map[string]string, accepted []string, ci bool) (string, CheckResult, error) {
	t.Helper()
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	for rel, body := range withFourModules(files) {
		mustWrite(t, filepath.Join(root, modulePairsFixtureSrc, rel), body)
	}
	seeded, err := json.Marshal(modulePairsAllowlist{Comment: "why", Pairs: accepted})
	if err != nil {
		t.Fatal(err)
	}
	mustWrite(t, filepath.Join(root, modulePairsAllowlistRelPath), string(seeded))
	res, err := RunRustModulePairs(&CheckContext{RootDir: root, CI: ci})
	return root, res, err
}

func acceptedPairsOnDisk(t *testing.T, root string) modulePairsAllowlist {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(root, modulePairsAllowlistRelPath))
	if err != nil {
		t.Fatal(err)
	}
	var list modulePairsAllowlist
	if err := json.Unmarshal(data, &list); err != nil {
		t.Fatal(err)
	}
	return list
}

var pairAB = map[string]string{
	"a.rs": "use crate::b::X;\nuse crate::b::Y;",
	"b.rs": "\nfn f() { crate::a::go() }",
}

func TestModulePairs_ANewPairFailsAndSaysWhatToDo(t *testing.T) {
	for _, ci := range []bool{false, true} {
		root, _, err := runModulePairsOn(t, pairAB, []string{}, ci)
		if err == nil {
			t.Fatalf("ci=%v: a new pair passed", ci)
		}
		for _, want := range []string{
			"a <-> b",
			"a -> b: 2 references", "b -> a: 1 reference",
			modulePairsFixtureSrc + "/b.rs:2", // the thin side is the one to cut
			"--module-map",
			"module-pairs-allowlist.json",
		} {
			if !strings.Contains(err.Error(), want) {
				t.Errorf("ci=%v: the message doesn't say %q:\n%s", ci, want, err)
			}
		}
		if got := acceptedPairsOnDisk(t, root).Pairs; len(got) != 0 {
			t.Errorf("ci=%v: a failing run accepted the pair itself: %v", ci, got)
		}
	}
}

func TestModulePairs_AnAcceptedPairAndOneWayUsePass(t *testing.T) {
	files := map[string]string{"c.rs": "use crate::d::X;"}
	for rel, body := range pairAB {
		files[rel] = body
	}
	_, res, err := runModulePairsOn(t, files, []string{"a <-> b"}, true)
	if err != nil {
		t.Fatalf("unexpected failure: %v", err)
	}
	if res.Code != ResultSuccess || !strings.Contains(res.Message, "1 two-way pair") {
		t.Errorf("result = %+v", res)
	}
}

func TestModulePairs_ARemovedPairShrinksTheListLocally(t *testing.T) {
	root, res, err := runModulePairsOn(t, pairAB, []string{"a <-> b", "a <-> c", "gone <-> b"}, false)
	if err != nil {
		t.Fatalf("unexpected failure: %v", err)
	}
	if !res.MadeChanges || !strings.Contains(res.Message, "a <-> c") {
		t.Errorf("the run doesn't say what it dropped: %+v", res)
	}
	list := acceptedPairsOnDisk(t, root)
	if !slices.Equal(list.Pairs, []string{"a <-> b"}) || list.Comment != "why" {
		t.Errorf("list on disk = %+v", list)
	}
}

func TestModulePairs_ARemovedPairIsReportedInCI(t *testing.T) {
	root, res, err := runModulePairsOn(t, pairAB, []string{"a <-> b", "a <-> c"}, true)
	if err != nil {
		t.Fatalf("unexpected failure: %v", err)
	}
	if res.Code != ResultWarning || !strings.Contains(res.Message, "a <-> c") {
		t.Errorf("CI doesn't ask for the smaller list: %+v", res)
	}
	if got := acceptedPairsOnDisk(t, root).Pairs; len(got) != 2 {
		t.Errorf("CI rewrote the list: %v", got)
	}
}

// Swapping one pair for another keeps the count and still fails: the list names pairs, so a new
// one can't hide behind a removed one. The failing run says what's gone and leaves the list alone,
// since its reader may still have to rename an entry in it.
func TestModulePairs_ANewPairCannotReplaceARemovedOne(t *testing.T) {
	root, _, err := runModulePairsOn(t, pairAB, []string{"a <-> c"}, false)
	if err == nil || !strings.Contains(err.Error(), "a <-> b") || !strings.Contains(err.Error(), "a <-> c") {
		t.Fatalf("err = %v", err)
	}
	if strings.Contains(err.Error(), "renamed") {
		t.Errorf("both modules are still there, so nothing was renamed:\n%v", err)
	}
	if got := acceptedPairsOnDisk(t, root).Pairs; !slices.Equal(got, []string{"a <-> c"}) {
		t.Errorf("a failing run rewrote the list: %v", got)
	}
}

// A rename makes an accepted pair look new. The failure has to say so and leave the old entry in
// place, or its reader can only add one, which needs David's OK.
func TestModulePairs_ARenamedModuleIsNamedAndItsEntryStays(t *testing.T) {
	for _, ci := range []bool{false, true} {
		root, _, err := runModulePairsOn(t, pairAB, []string{"a <-> old_b"}, ci)
		if err == nil || !strings.Contains(err.Error(), "`old_b`") || !strings.Contains(err.Error(), "renamed") {
			t.Fatalf("ci=%v: the message doesn't name the module that's gone: %v", ci, err)
		}
		if got := acceptedPairsOnDisk(t, root).Pairs; !slices.Equal(got, []string{"a <-> old_b"}) {
			t.Errorf("ci=%v: list on disk = %v", ci, got)
		}
	}
}

// With as many references each way there's no thinner side, so it shows both and points at neither.
func TestModulePairs_AnEvenPairListsBothSides(t *testing.T) {
	_, _, err := runModulePairsOn(t, map[string]string{"a.rs": "use crate::b::X;", "b.rs": "\nuse crate::a::X;"}, []string{}, true)
	if err == nil || strings.Contains(err.Error(), "thinner") ||
		!strings.Contains(err.Error(), "\n      "+modulePairsFixtureSrc+"/a.rs:1") ||
		!strings.Contains(err.Error(), "\n      "+modulePairsFixtureSrc+"/b.rs:2") {
		t.Errorf("err = %v", err)
	}
}

// `log_error!` is what another check asks for, and its line doesn't show the module it uses.
func TestModulePairs_AReferenceThroughTheRootSaysWhatItUses(t *testing.T) {
	_, _, err := runModulePairsOn(t, map[string]string{
		"a.rs": "#[macro_export]\nmacro_rules! shout { () => {} }\nuse crate::b::{X};\nfn f() { crate::b::go() }",
		"b.rs": "fn f() { shout!() }",
	}, []string{}, true)
	if err == nil || !strings.Contains(err.Error(), "/b.rs:1 (`shout!`)") || !strings.Contains(err.Error(), "log it there") {
		t.Errorf("err = %v", err)
	}
	if _, _, err := runModulePairsOn(t, pairAB, []string{}, true); strings.Contains(err.Error(), "log it there") {
		t.Errorf("the macro advice shows with no macro around: %v", err)
	}
}

func TestModuleMap_PrintsEveryModuleAndTheTwoWayPairs(t *testing.T) {
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	files := withFourModules(pairAB)
	files["c.rs"] = "use crate::a::X;"
	for rel, body := range files {
		mustWrite(t, filepath.Join(root, modulePairsFixtureSrc, rel), body)
	}
	got, err := RenderAppModuleMap(root)
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{
		"4 modules, 3 links, 1 two-way pair",
		"a (1 file)\n  uses 1: b 2\n  used by 2: b 1, c 1",
		"d (1 file)\n  uses 0\n  used by 0",
		"a <-> b  (a -> b 2, b -> a 1)",
		"2 modules reach each other in a circle: a, b",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("the map doesn't say %q:\n%s", want, got)
		}
	}
}
