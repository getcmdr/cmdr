package checks

import (
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

const modulePairsFixtureSrc = "apps/desktop/src-tauri/src"

// appModuleGraphOf writes the files (paths relative to the app's `src/`) into a fixture repo
// and builds its graph.
func appModuleGraphOf(t *testing.T, files map[string]string) *appModuleGraph {
	t.Helper()
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	for rel, body := range files {
		mustWrite(t, filepath.Join(root, modulePairsFixtureSrc, rel), body)
	}
	graph, err := buildAppModuleGraph(root, filepath.Join(root, modulePairsFixtureSrc))
	if err != nil {
		t.Fatalf("build graph: %v", err)
	}
	return graph
}

// edgesOf lists the graph's edges as `from>to`, sorted.
func edgesOf(graph *appModuleGraph) []string {
	edges := []string{}
	for from, targets := range graph.refs {
		for to := range targets {
			edges = append(edges, from+">"+to)
		}
	}
	slices.Sort(edges)
	return edges
}

func wantEdges(t *testing.T, graph *appModuleGraph, want ...string) {
	t.Helper()
	if want == nil {
		want = []string{}
	}
	if got := edgesOf(graph); !slices.Equal(got, want) {
		t.Errorf("edges = %v, want %v", got, want)
	}
}

const fourModules = "mod a;\nmod b;\nmod c;\nmod d;\n"

func withFourModules(files map[string]string) map[string]string {
	all := map[string]string{"lib.rs": fourModules, "a.rs": "", "b.rs": "", "c.rs": "", "d.rs": ""}
	for rel, body := range files {
		all[rel] = body
	}
	return all
}

// Every spelling a file can name another top-level module by.
func TestModulePairs_FindsEverySpellingOfAReference(t *testing.T) {
	for name, tc := range map[string]struct {
		source string
		want   []string
	}{
		"a use":                      {"use crate::b::Thing;", []string{"a>b"}},
		"an inline path":             {"fn f() { crate::b::go() }", []string{"a>b"}},
		"a bare module":              {"use crate::b;", []string{"a>b"}},
		"an alias":                   {"use crate::b as other;", []string{"a>b"}},
		"a visibility on the use":    {"pub(crate) use crate::b::Thing;", []string{"a>b"}},
		"a group at the root":        {"use crate::{b, c::{d, X}, d::Y as Z};", []string{"a>b", "a>c", "a>d"}},
		"a group over lines":         {"use crate::{\n    // why\n    b::{X, Y},\n    c,\n};", []string{"a>b", "a>c"}},
		"a path over lines":          {"fn f() { crate\n    ::b\n    ::go() }", []string{"a>b"}},
		"a climb":                    {"use super::b::X;", []string{"a>b"}},
		"a climb with a group":       {"use super::{b, c::X};", []string{"a>b", "a>c"}},
		"a climb out of an inline":   {"mod inner { use super::super::b::X; }", []string{"a>b"}},
		"a macro's path":             {"macro_rules! m { () => { $crate::b::go() } }", []string{"a>b"}},
		"a path in a serde string":   {"struct S {\n    #[serde(default, with = \"crate::b::wire\")]\n    x: u8,\n}", []string{"a>b"}},
		"itself":                     {"use crate::a::X;", nil},
		"an item, not a module":      {"use crate::IgnorePoison;", nil},
		"a longer name":              {"use crate::bb::X; use mycrate::b::X;", nil},
		"a climb that stays inside":  {"mod inner { use super::b::X; }", nil},
		"a comment":                  {"// crate::b::X\n/* crate::c::X */\n/// [`crate::d`]\nfn f() {}", nil},
		"a string that isn't a path": {"fn f() { let x = \"crate::b::X\"; log(\"crate::c is busy\"); }", nil},
	} {
		t.Run(name, func(t *testing.T) {
			wantEdges(t, appModuleGraphOf(t, withFourModules(map[string]string{"a.rs": tc.source})), tc.want...)
		})
	}
}

// A `#[macro_export]` macro is named from the crate root, or bare, wherever it's defined.
func TestModulePairs_AnExportedMacroBelongsToItsModule(t *testing.T) {
	wantEdges(t, appModuleGraphOf(t, withFourModules(map[string]string{
		"a.rs": "#[macro_export]\nmacro_rules! shout { () => {} }\nmacro_rules! private { () => {} }",
		"b.rs": "fn f() { crate::shout!(); }",
		"c.rs": "fn f() { shout!(); }",
		"d.rs": "fn f() { private!(); my_shout!(); shout; }",
	})), "b>a", "c>a")
}

func TestModulePairs_NestedFilesCountForTheirTopLevelModule(t *testing.T) {
	graph := appModuleGraphOf(t, withFourModules(map[string]string{
		"a.rs":             "mod old_style;\nmod inline { mod deep; }\n#[path = \"elsewhere.rs\"]\nmod moved;",
		"a/old_style.rs":   "use super::super::b::X;",
		"a/inline/deep.rs": "use super::super::super::c::X;",
		"elsewhere.rs":     "use super::super::d::X;",
	}))
	wantEdges(t, graph, "a>b", "a>c", "a>d")
	if graph.files["a"] != 4 {
		t.Errorf("a counts %d files, want 4", graph.files["a"])
	}
	ref := graph.refs["a"]["b"][0]
	if ref.relPath != modulePairsFixtureSrc+"/a/old_style.rs" || ref.line != 1 {
		t.Errorf("the reference sits at %s:%d", ref.relPath, ref.line)
	}
}

// Tests reach across modules on purpose, so code only a test build compiles never makes an
// edge, however it's gated and whatever its file is called.
func TestModulePairs_IgnoresTestOnlyCode(t *testing.T) {
	for name, files := range map[string]map[string]string{
		"an inline test module":   {"a.rs": "#[cfg(test)]\nmod tests { use crate::b::X; }"},
		"a test function":         {"a.rs": "#[test]\nfn t() { crate::b::go() }"},
		"an async test function":  {"a.rs": "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t() { crate::b::go() }"},
		"a gated import":          {"a.rs": "#[cfg(test)]\nuse crate::b::{X, Y};"},
		"a gated item":            {"a.rs": "#[cfg(test)]\n#[allow(dead_code)]\npub(crate) fn f<A, B>(x: [u8; 2]) -> crate::b::X { crate::c::go() }"},
		"a gate with more to say": {"a.rs": "#[cfg(all(test, target_os = \"macos\"))]\nmod tests { use crate::b::X; }"},
		"a whole gated file":      {"a.rs": "mod helpers;", "a/helpers.rs": "#![cfg(test)]\nuse crate::b::X;"},
		"a file behind a gated mod, and its children": {
			"a.rs": "#[cfg(test)]\nmod support;", "a/support.rs": "mod more;\nuse crate::b::X;", "a/support/more.rs": "use crate::c::X;",
		},
		"a gated statement": {"a.rs": "fn f() { #[cfg(test)] if let Some(x) = crate::b::hook() { x() } else { crate::c::go() } }"},
	} {
		t.Run(name, func(t *testing.T) {
			wantEdges(t, appModuleGraphOf(t, withFourModules(files)))
		})
	}
}

// The gate covers one item and not a byte more: whatever follows it ships.
func TestModulePairs_ATestGateEndsWithItsItem(t *testing.T) {
	for name, source := range map[string]string{
		"after an import":      "#[cfg(test)]\nuse crate::c::X;\nfn f() { crate::b::go() }",
		"after a module":       "#[cfg(test)]\nmod tests { use crate::c::X; }\nfn f() { crate::b::go() }",
		"after a struct field": "struct S {\n    #[cfg(test)]\n    hook: Map<u8, crate::c::Hook>,\n    real: crate::b::X,\n}",
		"after a field value":  "fn f() -> S { S {\n    #[cfg(test)]\n    hook: crate::c::hook(1, 2),\n    real: crate::b::go(),\n} }",
		"after a match arm":    "fn f(x: E) { match x {\n    #[cfg(test)]\n    E::Fake => crate::c::go(),\n    E::Real => crate::b::go(),\n} }",
		"after a last field":   "struct S {\n    #[cfg(test)]\n    hook: crate::c::Hook\n}\nfn f() { crate::b::go() }",
		"after a constant":     "#[cfg(test)]\nconst X: crate::c::X = crate::c::X { a: 1 };\nfn f() { crate::b::go() }",
		"after a const fn":     "#[cfg(test)]\nconst fn x() { crate::c::go() }\nfn f() { crate::b::go() }",
		"not(test)":            "#[cfg(not(test))]\nfn f() { crate::b::go() }",
		"any(test, …)":         "#[cfg(any(test, feature = \"x\"))]\nfn f() { crate::b::go() }",
	} {
		t.Run(name, func(t *testing.T) {
			wantEdges(t, appModuleGraphOf(t, withFourModules(map[string]string{"a.rs": source})), "a>b")
		})
	}
}

// Production code in a file that only sounds like a test ships like any other.
func TestModulePairs_AnUngatedTestLookingFileCounts(t *testing.T) {
	wantEdges(t, appModuleGraphOf(t, withFourModules(map[string]string{
		"a.rs": "mod speed_test;", "a/speed_test.rs": "use crate::b::X;",
	})), "a>b")
}

// Every OS's code counts on every OS, so the answer never depends on the host.
func TestModulePairs_CountsEveryPlatformsCode(t *testing.T) {
	wantEdges(t, appModuleGraphOf(t, map[string]string{
		"lib.rs":   "mod a;\n#[cfg(target_os = \"macos\")]\nmod b;\n#[cfg(target_os = \"linux\")]\nmod c;\nmod d;",
		"a/mod.rs": "mod platform;",
		"a/platform/mod.rs": `
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;`,
		"a/platform/macos.rs":     "use crate::b::X;",
		"a/platform/linux/mod.rs": "use crate::c::X;",
		"a/platform/windows.rs":   "#[cfg(windows)]\nuse crate::d::X;",
		"b.rs":                    "#[cfg(target_os = \"macos\")]\nuse crate::a::X;",
		"c.rs":                    "", "d.rs": "",
	}), "a>b", "a>c", "a>d", "b>a")
}

func TestModulePairs_TestOnlyTopLevelModulesAreNotInTheMap(t *testing.T) {
	graph := appModuleGraphOf(t, map[string]string{
		"lib.rs": "mod a;\n#[cfg(test)]\npub(crate) mod test_support;\nfn run() { a::go() }",
		"a.rs":   "", "test_support.rs": "use crate::a::X;",
	})
	if !slices.Equal(graph.modules, []string{"a"}) {
		t.Errorf("modules = %v, want [a]", graph.modules)
	}
	wantEdges(t, graph)
}

// A file the walk can't find would drop its edges, and a local run would then shrink the
// list by them, so a gap stops the run.
func TestModulePairs_AnUnresolvedModuleIsAnError(t *testing.T) {
	for name, files := range map[string]map[string]string{
		"a missing file": {"lib.rs": "mod a;", "a.rs": "mod gone;"},
		"no modules":     {"lib.rs": "fn run() {}"},
	} {
		t.Run(name, func(t *testing.T) {
			root := t.TempDir()
			for rel, body := range files {
				mustWrite(t, filepath.Join(root, modulePairsFixtureSrc, rel), body)
			}
			if _, err := buildAppModuleGraph(root, filepath.Join(root, modulePairsFixtureSrc)); err == nil {
				t.Error("expected an error")
			} else if name == "a missing file" && !strings.Contains(err.Error(), "gone") {
				t.Errorf("the error doesn't name the module: %v", err)
			}
		})
	}
}

// A name `lib.rs` takes out of a module and hands to the whole crate is still that module's: left
// alone, one re-export would make an edge vanish, and a local run would drop its pair.
func TestModulePairs_ANameLibRsReexportsBelongsToItsModule(t *testing.T) {
	wantEdges(t, appModuleGraphOf(t, withFourModules(map[string]string{
		"lib.rs": fourModules + `
pub(crate) use b::Thing;
use crate::c::{deep::Inner as Renamed, other::{self, Last}};
use {d::OfD, tauri::Manager};
#[cfg(test)]
use d::OnlyInTests;
pub use outside::Foreign;`,
		"a.rs": "use crate::{Thing, Foreign};",
		"b.rs": "fn f() { crate::Renamed::new(); super::Last::new() }",
		"c.rs": "use crate::OfD;",
		"d.rs": "use crate::{Inner, OnlyInTests, Manager};",
	})), "a>b", "b>c", "c>d")
}

// These name the whole crate root, so the module names that follow are out of the scan's sight.
func TestModulePairs_HidingTheCrateRootIsAnError(t *testing.T) {
	for name, tc := range map[string]struct {
		files map[string]string
		fails bool
	}{
		"a glob":                      {map[string]string{"a.rs": "use crate::*;"}, true},
		"a glob by climbing":          {map[string]string{"a.rs": "\nuse super::*;"}, true},
		"a glob in a group":           {map[string]string{"a.rs": "use crate::{b::X, *};"}, true},
		"an alias":                    {map[string]string{"a.rs": "use crate as app;"}, true},
		"an alias in a group":         {map[string]string{"a.rs": "use crate::{self as app};"}, true},
		"a module's glob in lib.rs":   {map[string]string{"lib.rs": fourModules + "pub use b::*;"}, true},
		"a glob of one's own module":  {map[string]string{"a.rs": "mod inner { use super::*; }"}, false},
		"a glob of another module":    {map[string]string{"a.rs": "use crate::b::*;"}, false},
		"a glob in a test":            {map[string]string{"a.rs": "#[cfg(test)]\nuse super::*;"}, false},
		"another crate's in lib.rs":   {map[string]string{"lib.rs": fourModules + "use tauri::*;"}, false},
		"a restricted visibility":     {map[string]string{"a.rs": "pub(crate) fn f() {}\npub(super) fn g() {}"}, false},
		"a module's own self, nested": {map[string]string{"a.rs": "use crate::b::{self, X};"}, false},
	} {
		t.Run(name, func(t *testing.T) {
			root := t.TempDir()
			for rel, body := range withFourModules(tc.files) {
				mustWrite(t, filepath.Join(root, modulePairsFixtureSrc, rel), body)
			}
			_, err := buildAppModuleGraph(root, filepath.Join(root, modulePairsFixtureSrc))
			if (err != nil) != tc.fails {
				t.Fatalf("err = %v, want one: %v", err, tc.fails)
			}
			if name == "a glob by climbing" && !strings.Contains(err.Error(), modulePairsFixtureSrc+"/a.rs:2") {
				t.Errorf("the error doesn't say where: %v", err)
			}
		})
	}
}
