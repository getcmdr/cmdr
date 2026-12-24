package checks

import (
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

// The frontend's tests hold it to case files and lists that live with the Rust code
// (`name_rules_cases.json`, `archive_format.rs`), and its sources import JSON and images from
// outside `apps/desktop/`. An edit to one of those has to start the Svelte lane, or the two sides
// drift apart behind a skipped lane that reads green.
//
// The scan reads path literals off the lines that open or import them, so a path put together from
// variables stays out of sight.

var (
	// outsideReadLineRE is a line of a test that opens a path, and outsideImportRE an import.
	outsideReadLineRE = regexp.MustCompile(`\b(?:resolve|join|readFile|readFileSync|URL)\(`)
	outsideImportRE   = regexp.MustCompile(`\bfrom ['"]\.\.|\bimport\(['"]`)
	// outsidePathRE is a quoted path into the Rust app (from `apps/desktop/`), another tree, or a file at the root.
	outsidePathRE = regexp.MustCompile(`['"](?:\.\.?/)*((?:src-tauri|crates|docs|brand|scripts|tools)/[^'"\s?]+)|['"](?:\.\./)+([\w.-]+\.(?:json|md|toml))['"]`)
)

// outsideReads lists the files and directories outside the frontend's own trees that one source
// opens or imports by a literal path.
func outsideReads(root, file, source string) []string {
	isTest := strings.Contains(file, ".test.")
	var out []string
	for line := range strings.SplitSeq(source, "\n") {
		opens := isTest && outsideReadLineRE.MatchString(line) || outsideImportRE.MatchString(line) ||
			path.Base(file) == "check-type-drift.ts" // the `type-drift` check itself, which lists what it compares
		if !opens {
			continue
		}
		for _, m := range outsidePathRE.FindAllStringSubmatch(line, -1) {
			p := strings.TrimSuffix(m[1]+m[2], "/")
			if strings.HasPrefix(p, "src-tauri/") {
				p = "apps/desktop/" + p
			}
			if _, err := os.Stat(filepath.Join(root, filepath.FromSlash(p))); err == nil {
				out = append(out, p)
			}
		}
	}
	return out
}

// isFrontendSource is a source of the desktop frontend, its tests, or its scripts.
func isFrontendSource(file string) bool {
	if !strings.HasPrefix(file, "apps/desktop/") || strings.HasPrefix(file, "apps/desktop/src-tauri/") {
		return false
	}
	ext := path.Ext(file)
	return ext == ".ts" || ext == ".js" || ext == ".svelte"
}

func TestSvelteInputsCoverWhatTheFrontendReadsOutsideItsTree(t *testing.T) {
	root := repoRootForTest(t)
	listed, err := gitStdout(root, "ls-files", "-z", "--cached", "--others", "--exclude-standard")
	if err != nil {
		t.Fatal(err)
	}
	files := strings.Split(listed, "\x00")
	watched := func(p string) bool {
		if matchesAny(p, svelteInputs) {
			return true
		}
		for _, f := range files {
			if strings.HasPrefix(f, p+"/") && matchesAny(f, svelteInputs) {
				return true // a directory the source adds file names to
			}
		}
		return false
	}
	found := 0
	for _, f := range files {
		if !isFrontendSource(f) {
			continue
		}
		source, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(f)))
		if os.IsNotExist(err) {
			continue // deleted, and not staged yet
		}
		if err != nil {
			t.Fatal(err)
		}
		for _, p := range outsideReads(root, f, string(source)) {
			found++
			if !watched(p) {
				t.Errorf("%s reads %s, which `svelteInputs` doesn't list: an edit there skips the Svelte lane. Add it there and to ci.yml's `svelte` filter.", f, p)
			}
		}
	}
	if found < 20 {
		t.Fatalf("found only %d reads outside the frontend's tree; the scan is broken, not the tree", found)
	}
}
