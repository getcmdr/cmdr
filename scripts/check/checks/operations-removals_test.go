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
	left, res, err := runOperationsRemovalsWith(t, files, operationsRemovalsAllowlist{Files: accepted}, ci)
	return left.Files, res, err
}

func runOperationsRemovalsWith(t *testing.T, files map[string]string, accepted operationsRemovalsAllowlist, ci bool) (operationsRemovalsAllowlist, CheckResult, error) {
	t.Helper()
	root := t.TempDir()
	for rel, body := range files {
		mustWrite(t, filepath.Join(root, operationsSrcDir, rel), body)
	}
	for _, dir := range bareFolderRemovalDirs[1:] {
		mustWrite(t, filepath.Join(root, dir, "lib.rs"), "")
	}
	seeded, err := json.Marshal(accepted)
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
	return left, res, err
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
		{".rename", "async fn f(volume: &dyn Volume) { volume.rename(from, to, true).await; }"},
		{".rename", "async fn f(volume: &dyn Volume) { volume.rename(\n    &a(1, 2),\n    to,\n    force,\n).await; }"},
		{".rename", "async fn f(volume: &dyn Volume) { volume.rename(from, to, is_it(false)).await; }"},
		// `false` refuses a taken name, so it's a call of its own: one that turns `true` is a new one.
		{".rename(false)", "async fn f(volume: &dyn Volume) { volume.rename(from, to, false).await; }"},
		{".rename(false)", "async fn f(volume: &dyn Volume) { volume.rename(\n    &a(1, 2),\n    to,\n    false,\n).await; }"},
		{".publish_whole", "async fn f(volume: &dyn Volume) { volume.publish_whole(path, onto, length, stream, &tell).await; }"},
		{".remove_temp", "async fn f<S: Surface>(surface: &S) { surface.remove_temp(path).await; }"},
		{".remove_file", "async fn f<S: Surface>(surface: &S) { surface.remove_file(path).await; }"},
		{"delete", "async fn f(volume: &dyn Volume) { Volume::delete(volume, path).await; }"},
		{"delete", "fn f() { trash::delete(path); }"},
		{"rename", "use cmdr_fs::disk as fs;\nfn f() { fs::rename(a, b); }"},
		{"rename", "use cmdr_fs::disk::rename;\nfn f() { rename(a, b); }"},
		{"rename", "use cmdr_fs::disk::{metadata, rename as put};\nfn f() { put(a, b); }"},
		{"remove_file", "fn f() { cmdr_fs::disk::remove_file(path); }"},
		{"remove_file", "fn f() { cmdr_fs :: disk\n    :: remove_file(path); }"},
		{"remove_file", "use cmdr_fs::disk::*;\nfn f() { remove_file(path); }"},
		{"remove_file", "use cmdr_fs::disk::*;\nfn f() { let go = remove_file; }"},
		{"remove_file", "use cmdr_fs::disk::*;\nfn f() { paths.iter().try_for_each(remove_file); }"},
		{"rename", "use super::*;\nfn f() { rename(a, b); }"},
		{"rename", "use std::fs::*;\nfn f() { rename(a, b); }"},
		{"delete", "use trash::*;\nfn f() { delete(path); }"},
		// Given out under a name nobody looks for.
		{"remove_file", "pub(crate) use cmdr_fs::disk::remove_file as gone;"},
		{"rename", "pub use cmdr_fs::disk::{metadata, rename as put};"},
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
		"pub(crate) use cmdr_fs::disk::remove_file;",
		"mod delete { pub mod trash {} }\nfn f() { crate::delete::trash::start(); }",
		"pub(in crate::delete) struct Listed;\nfn f(item: &DeleteItem) {}",
		"trait Surface { async fn remove_file(&self, path: &Path) -> Removal; }",
		// Its own method or parameter of the name: what that one does is counted where it does it.
		"impl Run { async fn go(&self) { self.delete(item).await; Self::delete(item); } }",
		"impl Publish { async fn go(self) { publish.rename(dest_volume).await; } }",
		"fn f(remove_file: impl Fn(&Path)) { remove_file(path); }",
		"use super::*;\nfn f(rename: impl Fn() -> Done) { rename(); }",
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
		"sweep.rs": "fn f() {\n    cmdr_fs::disk::remove_file(a);\n    cmdr_fs::disk::remove_file(b);\n    cmdr_fs::dir_read::remove_empty_dir(c);\n}",
	}
	accepted := map[string][]operationsRemovalGroup{"sweep.rs": removals(map[string]int{"remove_file": 1, "remove_empty_dir": 3})}
	left, _, err := runOperationsRemovalsOn(t, files, accepted, false)
	if err == nil {
		t.Fatal("a second call passed")
	}
	for _, want := range []string{": 2 `remove_file`, 1 listed", "sweep.rs:2", "sweep.rs:3"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("no %q in:\n%v", want, err)
		}
	}
	if groups := left["sweep.rs"]; len(groups) != 1 || groups[0].Calls["remove_empty_dir"] != 3 {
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

// A call whose rename refuses a taken name needs a count and no reason; the day it replaces, it does.
func TestOperationsRemovals_ARenameThatRefusesATakenNameNeedsNoReason(t *testing.T) {
	refusing := `async fn f(volume: &dyn Volume) {
    volume.rename(from, to, false).await;
    rename_exclusive(a, b);
}
fn rename_exclusive(a: &Path, b: &Path) {}`
	files := map[string]string{"lib.rs": "mod sweep;", "sweep.rs": refusing}
	if _, _, err := runOperationsRemovalsWith(t, files, operationsRemovalsAllowlist{}, true); err == nil {
		t.Error("a new one passed uncounted")
	} else if !strings.Contains(err.Error(), "`refusesTakenName`") || strings.Contains(err.Error(), "vouched") {
		t.Errorf("the message asks for a reason:\n%v", err)
	}

	list := operationsRemovalsAllowlist{RefusesTakenName: map[string]int{"sweep.rs": 2}}
	if _, _, err := runOperationsRemovalsWith(t, files, list, true); err != nil {
		t.Errorf("counted, it fails: %v", err)
	}
	files["sweep.rs"] = strings.Replace(refusing, "false", "true", 1)
	if _, _, err := runOperationsRemovalsWith(t, files, list, true); err == nil || !strings.Contains(err.Error(), "1 `.rename`, 0 listed") {
		t.Errorf("the one that replaces now passed as the one that refused: %v", err)
	}

	files["sweep.rs"] = "fn f() {}"
	left, res, err := runOperationsRemovalsWith(t, files, list, false)
	if err != nil || !res.MadeChanges || len(left.RefusesTakenName) != 0 {
		t.Errorf("both gone: left %v, changes %v, err %v", left.RefusesTakenName, res.MadeChanges, err)
	}
}

// A pass-through asks nothing, so it names who does, and each of those has to have a reason.
func TestOperationsRemovals_APassThroughNamesWhoAsks(t *testing.T) {
	files := map[string]string{
		"lib.rs":     "mod unblock;\nmod undo;",
		"unblock.rs": "async fn delete_clearing_blockers(volume: &dyn Volume) { volume.delete(path).await; }",
		"undo.rs":    "async fn f() { crate::unblock::delete_clearing_blockers(volume).await; }",
	}
	list := func(callers ...string) operationsRemovalsAllowlist {
		return operationsRemovalsAllowlist{
			CallersAsk: map[string]operationsPassThrough{"unblock.rs": {Calls: map[string]int{".delete": 1}, Callers: callers}},
			Files:      map[string][]operationsRemovalGroup{"undo.rs": removals(map[string]int{"delete_clearing_blockers": 1})},
		}
	}
	if _, _, err := runOperationsRemovalsWith(t, files, list("undo.rs"), true); err != nil {
		t.Errorf("with its caller named: %v", err)
	}
	for name, callers := range map[string][]string{"none": nil, "a file that's gone": {"undone.rs"}, "itself": {"unblock.rs"}} {
		if _, _, err := runOperationsRemovalsWith(t, files, list(callers...), true); err == nil {
			t.Errorf("%s passed for its callers", name)
		}
	}
	twice := list("undo.rs")
	twice.Files["unblock.rs"] = removals(map[string]int{".delete": 1})
	if _, _, err := runOperationsRemovalsWith(t, files, twice, true); err == nil {
		t.Error("one call passed as asked for here and by its callers")
	}
	files["unblock.rs"] += "\nasync fn g(volume: &dyn Volume) { volume.delete(path).await; }"
	if _, _, err := runOperationsRemovalsWith(t, files, list("undo.rs"), true); err == nil {
		t.Error("a second call in a pass-through passed")
	}
	files["unblock.rs"] = ""
	left, res, err := runOperationsRemovalsWith(t, files, list("undo.rs"), false)
	if err != nil || !res.MadeChanges || len(left.CallersAsk) != 0 {
		t.Errorf("its call gone: left %v, changes %v, err %v", left.CallersAsk, res.MadeChanges, err)
	}
}

func TestOperationsRemovals_ReadsAModuleNamedByAKeyword(t *testing.T) {
	files := map[string]string{
		"lib.rs":                "mod transfer;",
		"transfer/mod.rs":       "mod r#move;",
		"transfer/move.rs":      "mod deep;",
		"transfer/move/deep.rs": "fn f() { cmdr_fs::disk::remove_file(a); }",
	}
	_, _, err := runOperationsRemovalsOn(t, files, nil, true)
	if err == nil || !strings.Contains(err.Error(), "src/transfer/move/deep.rs:1") {
		t.Errorf("`mod r#move;` hid what's below it: %v", err)
	}
}

func TestOperationsRemovals_ALowerCountTightensItself(t *testing.T) {
	files := map[string]string{
		"lib.rs":   "mod sweep;\nmod empty;",
		"sweep.rs": "fn f() { cmdr_fs::disk::remove_file(a); }",
		"empty.rs": "",
	}
	accepted := map[string][]operationsRemovalGroup{
		"sweep.rs": append(removals(map[string]int{"remove_file": 3, "remove_empty_dir": 1}), removals(map[string]int{".delete": 1})...),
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

// On a Mac the bare call deletes a person's `._` files, so no list entry allows one.
func TestOperationsRemovals_RefusesABareFolderRemoval(t *testing.T) {
	list := map[string][]operationsRemovalGroup{"lib.rs": removals(map[string]int{"remove_dir": 1})}
	_, _, err := runOperationsRemovalsOn(t, map[string]string{"lib.rs": "fn f() { std::fs::remove_dir(path); }"}, list, false)
	if err == nil || !strings.Contains(err.Error(), operationsSrcDir+"/lib.rs:1") {
		t.Errorf("err = %v, want the line named", err)
	}
}

// The crates below the engine too, past the calls each file may have.
func TestBareFolderRemovals_CountsPerFileBelowTheEngine(t *testing.T) {
	const call = "fn f() { std::fs::remove_dir(path); }\n"
	for _, tc := range []struct {
		body string
		want int
	}{
		{call, 0},
		{call + call, 2},
		{"#[cfg(test)]\nmod tests {\n" + call + call + "}\n" + call, 0},
		// An allowance for a call that left would let a new one in.
		{"fn f() {}\n", 1},
	} {
		root := t.TempDir()
		mustWrite(t, filepath.Join(root, "crates/cmdr-local/src/lib.rs"), "")
		mustWrite(t, filepath.Join(root, "crates/cmdr-fs/src/lib.rs"), "mod dir_read;")
		mustWrite(t, filepath.Join(root, "crates/cmdr-fs/src/dir_read/mod.rs"), tc.body)
		over, err := scanBareFolderRemovals(root, nil)
		if err != nil || len(over) != tc.want {
			t.Errorf("over = %v, %v, want %d, for:\n%s", over, err, tc.want, tc.body)
		}
	}
}
