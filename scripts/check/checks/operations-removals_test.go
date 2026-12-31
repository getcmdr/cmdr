package checks

import (
	"encoding/json"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

// runOperationsRemovalsOn runs the check on a fixture crate of the given files (paths below its
// `src/`) and accepted calls, and returns the list as the run left it.
func runOperationsRemovalsOn(t *testing.T, files map[string]string, accepted map[string][]operationsRemovalGroup, ci bool) (map[string][]operationsRemovalGroup, CheckResult, error) {
	t.Helper()
	root := t.TempDir()
	for rel, body := range files {
		mustWrite(t, filepath.Join(root, operationsSrcDir, rel), body)
	}
	seeded, err := json.Marshal(operationsRemovalsAllowlist{Files: accepted})
	if err != nil {
		t.Fatal(err)
	}
	listPath := filepath.Join(root, operationsRemovalsAllowlistRelPath)
	mustWrite(t, listPath, string(seeded))
	res, err := RunOperationsRemovals(&CheckContext{RootDir: root, CI: ci})

	data, readErr := os.ReadFile(listPath)
	if readErr != nil {
		t.Fatal(readErr)
	}
	var left operationsRemovalsAllowlist
	if jsonErr := json.Unmarshal(data, &left); jsonErr != nil {
		t.Fatal(jsonErr)
	}
	return left.Files, res, err
}

// removals is one group of accepted calls with a reason.
func removals(calls map[string]int) []operationsRemovalGroup {
	return []operationsRemovalGroup{{Calls: calls, Safe: "the stamp from before the copy still matches"}}
}

// removalCallsIn counts the calls the scan finds in one shipped file.
func removalCallsIn(t *testing.T, body string) map[string]int {
	t.Helper()
	root := t.TempDir()
	mustWrite(t, filepath.Join(root, operationsSrcDir, "lib.rs"), "mod sweep;")
	mustWrite(t, filepath.Join(root, operationsSrcDir, "sweep.rs"), body)
	calls, _, err := scanOperationsRemovals(root)
	if err != nil {
		t.Fatal(err)
	}
	counts := map[string]int{}
	for _, c := range calls {
		counts[c.name]++
	}
	return counts
}

func TestOperationsRemovals_FindsEverySpellingOfACall(t *testing.T) {
	for _, tc := range []struct{ name, body string }{
		{".delete", "async fn f(volume: &dyn Volume) { volume.delete(path).await; }"},
		{".delete", "async fn f(volume: &dyn Volume) {\n    volume\n        // the original\n        .delete(\n            path,\n        )\n        .await;\n}"},
		{".delete", "async fn f(&self) { self.volume.delete(path).await; }"},
		{".delete", "async fn f(&self) { self.0.delete(path).await; }"},
		{".delete_with_cancel", "async fn f(volume: &dyn Volume) { volume.delete_with_cancel(path, cancel).await; }"},
		{".delete_directory", "async fn f(volume: &dyn Volume) { volume.delete_directory(path, None).await; }"},
		{".delete_files", "async fn f(volume: &dyn Volume) { volume.delete_files(&paths).await; }"},
		{".rename", "async fn f(volume: &dyn Volume) { volume.rename(from, to, false).await; }"},
		{".rename", "async fn f(volume: &dyn Volume) { volume.rename(\n    &a(1, 2),\n    to,\n    force,\n).await; }"},
		{".remove_file", "async fn f<S: Surface>(surface: &S) { surface.remove_file(path).await; }"},
		{"delete", "async fn f(volume: &dyn Volume) { Volume::delete(volume, path).await; }"},
		{"delete", "fn f() { trash::delete(path); }"},
		{"rename", "use cmdr_fs::disk as fs;\nfn f() { fs::rename(a, b); }"},
		{"rename", "use cmdr_fs::disk::rename;\nfn f() { rename(a, b); }"},
		{"rename", "use cmdr_fs::disk::{metadata, rename as put};\nfn f() { put(a, b); }"},
		{"remove_file", "fn f() { cmdr_fs::disk::remove_file(path); }"},
		{"remove_file", "fn f() { cmdr_fs :: disk\n    :: remove_file(path); }"},
		{"remove_file", "use cmdr_fs::disk::*;\nfn f() { remove_file(path); }"},
		// Handed on as a value, it's called somewhere the scan can't follow.
		{"remove_file", "use cmdr_fs::disk as fs;\nfn f() { paths.iter().try_for_each(fs::remove_file); }"},
		{"remove_dir", "use cmdr_fs::disk as fs;\nfn f() { fs::remove_dir(path); }"},
		{"remove_dir_all", "fn f() { cmdr_fs::dir_read::remove_dir_all(path); }"},
		{"remove_file_clearing_blockers", "use cmdr_fs::metadata::remove_file_clearing_blockers;\nfn f() { remove_file_clearing_blockers(path); }"},
		{"rename_exclusive", "use crate::local_disk::rename_exclusive as rename_local_exclusive;\nfn f() { rename_local_exclusive(a, b); }"},
		{"rename_no_replace", "fn rename_no_replace(a: &Path, b: &Path) {}\nfn f() { rename_no_replace(a, b); }"},
		// Every OS's arm counts on every host.
		{"remove_file", "#[cfg(windows)]\nfn f() { cmdr_fs::disk::remove_file(path); }"},
		{"remove_file", "#[cfg(not(any(test, feature = \"testing\")))]\nfn f() { cmdr_fs::disk::remove_file(path); }"},
	} {
		if got := removalCallsIn(t, tc.body); !maps.Equal(got, map[string]int{tc.name: 1}) {
			t.Errorf("calls = %v, want one %s, for:\n%s", got, tc.name, tc.body)
		}
	}
}

func TestOperationsRemovals_LeavesOutWhatIsNoCall(t *testing.T) {
	for _, body := range []string{
		"// volume.delete(path)\n/* fs::rename(a, b) */\nfn f() {}",
		"/// `volume.delete(path)`\nfn f() { log(\"volume.delete(path)\", r#\"fs::remove_file(path)\"#); }",
		"use cmdr_fs::disk::{remove_file, rename};",
		"mod delete { pub mod trash {} }\nfn f() { crate::delete::trash::start(); }",
		"pub(in crate::delete) struct Listed;\nfn f(item: &DeleteItem) {}",
		"trait Surface { async fn remove_file(&self, path: &Path) -> Removal; }",
		// Its own method or parameter of the name: what that one does is counted where it does it.
		"impl Run { async fn go(&self) { self.delete(item).await; Self::delete(item); } }",
		"impl Publish { async fn go(self) { publish.rename(dest_volume).await; } }",
		"fn f(remove_file: impl Fn(&Path)) { remove_file(path); }",
		"fn f() { queue.delete_later(path); names.renamed(a, b, c); }",
	} {
		if got := removalCallsIn(t, body); len(got) > 0 {
			t.Errorf("calls = %v, want none, for:\n%s", got, body)
		}
	}
}

func TestOperationsRemovals_LeavesOutTestCode(t *testing.T) {
	const call = "async fn f(volume: &dyn Volume) { volume.delete(path).await; }"
	for _, gate := range []string{
		"cfg(test)",
		"cfg(all(test, unix))",
		"cfg(any(test, feature = \"testing\"))",
		"cfg(feature = \"fuzzing\")",
	} {
		inline := "#[" + gate + "]\nmod tests {\n    " + call + "\n}\n"
		if got := removalCallsIn(t, inline); len(got) > 0 {
			t.Errorf("%s: a module's calls count: %v", gate, got)
		}
		if got := removalCallsIn(t, "#["+gate+"]\n"+call); len(got) > 0 {
			t.Errorf("%s: a function's calls count: %v", gate, got)
		}
		files := map[string]string{"lib.rs": "#[" + gate + "]\nmod fixture;", "fixture.rs": call}
		if _, _, err := runOperationsRemovalsOn(t, files, nil, true); err != nil {
			t.Errorf("%s: a file's calls count: %v", gate, err)
		}
	}
}

func TestOperationsRemovals_ACallInANewFileFails(t *testing.T) {
	files := map[string]string{
		"lib.rs":       "mod sweep;\nmod fresh;",
		"sweep.rs":     "fn f() { cmdr_fs::disk::remove_file(path); }",
		"fresh/mod.rs": "async fn f(volume: &dyn Volume) {\n    volume.delete(path).await;\n}",
	}
	for _, ci := range []bool{false, true} {
		left, _, err := runOperationsRemovalsOn(t, files, map[string][]operationsRemovalGroup{
			"sweep.rs": removals(map[string]int{"remove_file": 1}),
		}, ci)
		if err == nil {
			t.Fatalf("ci=%v: a planted delete passed", ci)
		}
		for _, want := range []string{
			": 1 `.delete`, 0 listed", "crates/cmdr-operations/src/fresh/mod.rs:2",
			"src/removal/", operationsRemovalsAllowlistRelPath, "what proves it's safe",
		} {
			if !strings.Contains(err.Error(), want) {
				t.Errorf("ci=%v: no %q in:\n%v", ci, want, err)
			}
		}
		if strings.Contains(err.Error(), "sweep.rs") {
			t.Errorf("ci=%v: it names a file that's as listed:\n%v", ci, err)
		}
		if _, listed := left["fresh/mod.rs"]; listed {
			t.Errorf("ci=%v: the run listed the new call by itself", ci)
		}
	}
}

func TestOperationsRemovals_AHigherCountFailsAndNamesEverySite(t *testing.T) {
	files := map[string]string{
		"lib.rs":   "mod sweep;",
		"sweep.rs": "fn f() {\n    cmdr_fs::disk::remove_file(a);\n    cmdr_fs::disk::remove_file(b);\n    cmdr_fs::disk::remove_dir(c);\n}",
	}
	accepted := map[string][]operationsRemovalGroup{"sweep.rs": removals(map[string]int{"remove_file": 1, "remove_dir": 3})}
	left, _, err := runOperationsRemovalsOn(t, files, accepted, false)
	if err == nil {
		t.Fatal("a second call passed")
	}
	for _, want := range []string{": 2 `remove_file`, 1 listed", "sweep.rs:2", "sweep.rs:3"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("no %q in:\n%v", want, err)
		}
	}
	if groups := left["sweep.rs"]; len(groups) != 1 || groups[0].Calls["remove_dir"] != 3 {
		t.Errorf("a failing run changed the list: %v", left)
	}
}

// One kind going down doesn't make room for another.
func TestOperationsRemovals_ASwappedCallFails(t *testing.T) {
	files := map[string]string{"lib.rs": "mod sweep;", "sweep.rs": "fn f() { cmdr_fs::disk::rename(a, b); }"}
	accepted := map[string][]operationsRemovalGroup{"sweep.rs": removals(map[string]int{"rename_exclusive": 1})}
	if _, _, err := runOperationsRemovalsOn(t, files, accepted, true); err == nil {
		t.Error("a replacing rename took the place of one that refuses")
	}
}

func TestOperationsRemovals_ALowerCountTightensItself(t *testing.T) {
	files := map[string]string{
		"lib.rs":   "mod sweep;\nmod empty;",
		"sweep.rs": "fn f() { cmdr_fs::disk::remove_file(a); }",
		"empty.rs": "",
	}
	accepted := map[string][]operationsRemovalGroup{
		"sweep.rs": append(removals(map[string]int{"remove_file": 3, "remove_dir": 1}), removals(map[string]int{".delete": 1})...),
		"empty.rs": removals(map[string]int{".delete": 1}),
	}
	left, res, err := runOperationsRemovalsOn(t, files, accepted, true)
	if err != nil || len(left) != 2 || !strings.Contains(res.Message, "stale") {
		t.Errorf("CI: left %v, message %q, err %v", left, res.Message, err)
	}
	left, res, err = runOperationsRemovalsOn(t, files, accepted, false)
	if err != nil || !res.MadeChanges {
		t.Fatalf("local: message %q, err %v", res.Message, err)
	}
	if got := slices.Sorted(maps.Keys(left)); !slices.Equal(got, []string{"sweep.rs"}) {
		t.Fatalf("left %v, want sweep.rs alone", got)
	}
	groups := left["sweep.rs"]
	if len(groups) != 1 || !maps.Equal(groups[0].Calls, map[string]int{"remove_file": 1}) || groups[0].Safe == "" {
		t.Errorf("sweep.rs = %v", groups)
	}
}

func TestOperationsRemovals_ARenamedFileKeepsItsEntryToMove(t *testing.T) {
	files := map[string]string{"lib.rs": "mod swept;", "swept.rs": "fn f() { cmdr_fs::disk::remove_file(a); }"}
	accepted := map[string][]operationsRemovalGroup{"sweep.rs": removals(map[string]int{"remove_file": 1})}
	left, _, err := runOperationsRemovalsOn(t, files, accepted, false)
	if err == nil {
		t.Fatal("the file under its new name passed without an entry")
	}
	if want := "Nothing is left to count in `sweep.rs`"; !strings.Contains(err.Error(), want) {
		t.Errorf("no %q in:\n%v", want, err)
	}
	if len(left["sweep.rs"]) != 1 {
		t.Errorf("the entry to move is gone: %v", left)
	}
	moved := map[string][]operationsRemovalGroup{"swept.rs": accepted["sweep.rs"]}
	if _, _, err := runOperationsRemovalsOn(t, files, moved, true); err != nil {
		t.Errorf("with its entry moved: %v", err)
	}
}

func TestOperationsRemovals_AnEntryHasToBeReadable(t *testing.T) {
	files := map[string]string{"lib.rs": "mod sweep;", "sweep.rs": "fn f() { cmdr_fs::disk::remove_file(a); }"}
	noReason := removals(map[string]int{"remove_file": 1})
	noReason[0].Safe = " "
	// In two groups, nobody could say which count a removed call lowers.
	twice := append(removals(map[string]int{"remove_file": 1}), removals(map[string]int{"remove_file": 1})...)
	for name, groups := range map[string][]operationsRemovalGroup{"no reason": noReason, "one call in two groups": twice} {
		if _, _, err := runOperationsRemovalsOn(t, files, map[string][]operationsRemovalGroup{"sweep.rs": groups}, true); err == nil {
			t.Errorf("%s passed", name)
		}
	}
}

func TestOperationsRemovals_CountsTheOpenOnes(t *testing.T) {
	files := map[string]string{"lib.rs": "mod sweep;", "sweep.rs": "fn f() { cmdr_fs::disk::remove_file(a); }"}
	open := removals(map[string]int{"remove_file": 1})
	open[0].Safe = "TODO: say what proves it."
	_, res, err := runOperationsRemovalsOn(t, files, map[string][]operationsRemovalGroup{"sweep.rs": open}, true)
	if err != nil || !strings.Contains(res.Message, "1 marked `TODO`") {
		t.Errorf("message %q, err %v", res.Message, err)
	}
}
