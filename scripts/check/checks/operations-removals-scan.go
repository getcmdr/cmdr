package checks

import (
	"path/filepath"
	"slices"
	"strings"
)

// What `operations-removals` counts, read from the masked source of the write engine's shipped files
// (`walkRustModuleTreeWithout`, on every OS's arm). `DETAILS.md` § "Operations removals" has the
// decisions and the blind spots.

// operationsRemovalMethods are `Volume`'s own, counted on any receiver but a bare `self`: a volume
// is always a field or an argument in the engine, and `self.delete(…)` is a type's own method, whose
// body is read like any other. The last two are what macOS and Windows call their trash by.
var operationsRemovalMethods = []string{
	"delete", "delete_with_cancel", "delete_directory", "delete_files", "rename",
	"trashItemAtURL_resultingItemURL_error", "DeleteItem",
}

// operationsRemovalFunctions are counted by name, under any path or `use` that reaches them, and as
// methods too (the leftover sweep has its two surfaces behind a trait of the same names).
//
// The last group is the engine's own thin wrappers: they remove or rename without asking anything,
// so the question belongs to whoever calls them.
var operationsRemovalFunctions = []string{
	// `cmdr_fs::disk` and `cmdr_fs::dir_read`, and `std::fs`, which Clippy bans here.
	"remove_file", "remove_dir", "remove_dir_all",
	// `cmdr_fs::metadata`: the same, past a lock or an ACL.
	"remove_file_clearing_blockers", "remove_dir_clearing_blockers", "remove_tree_clearing_blockers",
	// `cmdr_local`, and the systems' own.
	"remove_leaf", "rename_local_exclusive", "rename_local_exclusive_at",
	"renamex_np", "renameat2", "renameat", "unlink", "unlinkat", "rmdir",
	"MoveFileExW", "ReplaceFileW", "DeleteFileW", "RemoveDirectoryW",
	// The engine's own wrappers.
	"rename_exclusive", "rename_no_replace", "delete_clearing_blockers",
}

// operationsRemovalAmbiguous are function names too common to count by themselves (`disk::rename`,
// `trash::delete`): they need a path, or a `use` that names them.
var operationsRemovalAmbiguous = []string{"rename", "delete"}

// operationsRemoval is one counted call. name has a leading dot for a method.
type operationsRemoval struct {
	// file is relative to the crate's `src/`.
	file string
	line int
	name string
	text string
}

// scanOperationsRemovals reads the whole crate, and answers its calls by file and line, and how many
// files it read.
func scanOperationsRemovals(rootDir string) ([]operationsRemoval, int, error) {
	srcDir := filepath.Join(rootDir, operationsSrcDir)
	tree, err := walkRustModuleTreeWithout(srcDir, (*cfgNode).neverShips)
	if err != nil {
		return nil, 0, err
	}
	found := make([][]operationsRemoval, len(tree))
	inParallel(len(tree), func(i int) { found[i] = tree[i].operationsRemovals(srcDir) })
	calls := slices.Concat(found...)
	slices.SortStableFunc(calls, func(a, b operationsRemoval) int { return strings.Compare(a.file, b.file) })
	return calls, len(tree), nil
}

// neverShips is isTestOnly for a crate with test features: no release carries `testing` or
// `fuzzing` (`shippableFeatures`, which `index-crate-isolation` asks cargo about), so
// `any(test, feature = "testing")` holds test code there.
func (n *cfgNode) neverShips() bool {
	switch {
	case n.children == nil && n.name == "feature":
		return n.hasValue && !shippableFeatures[n.value]
	case n.children == nil:
		return n.name == "test" && !n.hasValue
	case n.name == "all":
		return slices.ContainsFunc(n.children, (*cfgNode).neverShips)
	case n.name == "any":
		return len(n.children) > 0 && !slices.ContainsFunc(n.children, func(c *cfgNode) bool { return !c.neverShips() })
	}
	return false
}

// operationsRemovals returns one file's calls in source order.
func (f *rustModuleFile) operationsRemovals(srcDir string) []operationsRemoval {
	imports := f.rustImports()
	// What each word in this file may stand for: the names themselves, and what a `use` calls them.
	words := map[string]string{}
	for _, name := range slices.Concat(operationsRemovalMethods, operationsRemovalFunctions) {
		words[name] = name
	}
	imported := map[string]bool{}
	for _, imp := range imports {
		if name := lastPathSegment(imp.path); isOperationsRemovalFunction(name) && !inRegions(f.testSpans, imp.start) {
			words[imp.name], imported[imp.name] = name, true
		}
	}

	lineStarts := lineStartOffsets(f.source)
	lines := strings.Split(f.source, "\n")
	type hit struct {
		at   int
		name string
	}
	var hits []hit
	for _, word := range sortedKeys(words) {
		for at := range rustWords(f.masked, word) {
			if inRegions(f.testSpans, at) || imports.cover(at) {
				continue
			}
			// A function also counts as a value handed on: whoever gets it calls it out of the scan's sight.
			if name := f.removalAt(at, word, words[word], imported[word], imports); name != "" {
				hits = append(hits, hit{at, name})
			}
		}
	}
	slices.SortFunc(hits, func(a, b hit) int { return a.at - b.at })
	out := make([]operationsRemoval, 0, len(hits))
	for _, h := range hits {
		line := lineForOffset(lineStarts, h.at)
		out = append(out, operationsRemoval{file: f.relPath(srcDir), line: line, name: h.name, text: strings.TrimSpace(lines[line-1])})
	}
	return out
}

// removalAt says which call the word at the offset is, or "" for none.
func (f *rustModuleFile) removalAt(at int, word, name string, imported bool, imports rustImportList) string {
	before := strings.TrimRight(f.masked[:at], " \t\r\n")
	next := skipRustSpace(f.masked, at+len(word))
	if receiver, isMethod := strings.CutSuffix(before, "."); isMethod && !strings.HasSuffix(receiver, ".") {
		return f.removalMethod(receiver, word, next)
	}
	if endsWithRustWord(before, "fn") || strings.HasPrefix(f.masked[next:], "::") && !strings.HasPrefix(f.masked[next:], "::<") {
		return "" // its definition, or a module of the name
	}
	if head, qualified := strings.CutSuffix(before, "::"); qualified {
		if endsWithRustWord(strings.TrimRight(head, " \t\r\n"), "Self") || endsWithRustVisibility(head) {
			return ""
		}
		return word
	}
	if imported {
		return name
	}
	if f.isCallAt(next) && f.reachesByBareName(word, imports) {
		return word
	}
	return ""
}

func (f *rustModuleFile) isCallAt(next int) bool {
	return next < len(f.masked) && f.masked[next] == '('
}

// removalMethod is removalAt for a word behind a dot, with what comes before the dot and after the
// word. It has to be called: a field can share the name.
func (f *rustModuleFile) removalMethod(receiver, word string, next int) string {
	isOurs := slices.Contains(operationsRemovalMethods, word) || slices.Contains(operationsRemovalFunctions, word)
	if !f.isCallAt(next) || !isOurs || endsWithBareSelf(receiver) {
		return ""
	}
	// `Volume::rename` takes both ends and `force`; a type's own `rename` rarely does.
	if word == "rename" && rustArgumentCommas(f.masked, next) < 2 {
		return ""
	}
	return "." + word
}

// reachesByBareName reports whether a bare name that no `use` spells out can be the function: it's
// from a glob, or defined right here. Else a parameter or a binding shares the name.
func (f *rustModuleFile) reachesByBareName(word string, imports rustImportList) bool {
	if slices.Contains(operationsRemovalAmbiguous, word) {
		return slices.ContainsFunc(imports, func(i rustImport) bool { return i.name == "*" && lastPathSegment(i.path) == "disk" })
	}
	return isOperationsRemovalFunction(word) &&
		(slices.ContainsFunc(imports, func(i rustImport) bool { return i.name == "*" }) || definesRustFunction(f.masked, word))
}

func isOperationsRemovalFunction(name string) bool {
	return slices.Contains(operationsRemovalFunctions, name) || slices.Contains(operationsRemovalAmbiguous, name)
}

// endsWithRustWord reports whether the text ends in this word, whole.
func endsWithRustWord(text, word string) bool {
	head, found := strings.CutSuffix(text, word)
	return found && (head == "" || !isRustIdentByte(head[len(head)-1]))
}

// endsWithRustVisibility reports whether the text ends in the start of a `pub(in crate::delete)`,
// whose path names a module.
func endsWithRustVisibility(text string) bool {
	path := strings.TrimRightFunc(text, func(r rune) bool { return r == ':' || r < 0x80 && isRustIdentByte(byte(r)) })
	head, found := strings.CutSuffix(strings.TrimRight(path, " \t\r\n"), "in")
	return found && strings.HasSuffix(strings.TrimRight(head, " \t\r\n"), "(")
}

// endsWithBareSelf reports whether a receiver is `self` alone, not a field called that.
func endsWithBareSelf(receiver string) bool {
	receiver = strings.TrimRight(receiver, " \t\r\n")
	return endsWithRustWord(receiver, "self") && !strings.HasSuffix(strings.TrimSuffix(receiver, "self"), ".")
}

// rustArgumentCommas counts the commas between the arguments of the call that opens at the offset.
func rustArgumentCommas(masked string, open int) int {
	depth, commas := 0, 0
	for i := open; i < len(masked); i++ {
		switch masked[i] {
		case '(', '[', '{':
			depth++
		case ')', ']', '}':
			if depth--; depth == 0 {
				return commas
			}
		case ',':
			if depth == 1 {
				commas++
			}
		}
	}
	return commas
}

func definesRustFunction(masked, name string) bool {
	for at := range rustWords(masked, name) {
		if endsWithRustWord(strings.TrimRight(masked[:at], " \t\r\n"), "fn") {
			return true
		}
	}
	return false
}
