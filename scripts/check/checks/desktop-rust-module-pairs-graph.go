package checks

import (
	"fmt"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
)

// The app crate's module map, read from source: which top-level module names which other one.
//
// It walks the `mod` tree from `lib.rs`, the way rustc does, rather than listing files, so a file
// counts for the module that declares it (`#[path]` included) and a `#[cfg(test)] mod` takes its
// whole subtree out. It never evaluates an OS cfg: every arm of every platform is read on every
// host, so the map is the same everywhere. `cargo modules` can't stand in for it: it takes
// about a minute, sees one platform, and draws no edge for an inline `crate::a::f()`.
// `scripts/check/checks/DETAILS.md` § "Two-way module pairs" has the blind spots.

// appModuleRef is one place where production code of module `from` names module `to`.
type appModuleRef struct {
	from, to string
	relPath  string
	line     int
}

// appModuleGraph is the app crate's top-level modules and the references between them. The crate
// root isn't a module here: `lib.rs` wires everything together, and that's its job.
type appModuleGraph struct {
	// modules are the top-level modules a production build has on some platform, sorted.
	modules []string
	// files counts each module's production files.
	files map[string]int
	// refs holds every reference by source and target module, in file and line order.
	refs map[string]map[string][]appModuleRef
}

// rustModuleFile is one production source file and where it hangs in the module tree.
type rustModuleFile struct {
	absPath string
	// modPath is the module the file IS, from the crate root: `["network", "smb"]`.
	modPath []string
	// childDir is where its `mod x;` lines look for files.
	childDir string
	// source and masked are filled by the scan; masked blanks comments and literal bodies.
	source, masked string
	literals       []rustLiteral
	testSpans      [][2]int
	inlineMods     []inlineRustMod
}

// inlineRustMod is a `mod name { … }`, from its keyword to its closing brace.
type inlineRustMod struct {
	name       string
	start, end int
}

// buildAppModuleGraph reads the crate under srcDir. A `mod` whose file can't be found is an
// error: a gap would read as references that went away, and a local run would then drop their
// pairs from the list.
func buildAppModuleGraph(rootDir, srcDir string) (*appModuleGraph, error) {
	files, err := walkRustModuleTree(srcDir)
	if err != nil {
		return nil, err
	}

	graph := &appModuleGraph{files: map[string]int{}, refs: map[string]map[string][]appModuleRef{}}
	known := map[string]bool{}
	macros := map[string]string{}
	for _, file := range files {
		if len(file.modPath) > 0 {
			known[file.modPath[0]] = true
			graph.files[file.modPath[0]]++
			for _, name := range file.exportedMacros() {
				macros[name] = file.modPath[0]
			}
		}
	}
	if len(known) == 0 {
		return nil, fmt.Errorf("found no modules in %s; update this check if the app crate moved", filepath.Join(srcDir, "lib.rs"))
	}
	graph.modules = sortedKeys(known)

	found := make([][]appModuleRef, len(files))
	inParallel(len(files), func(i int) { found[i] = files[i].references(rootDir, known, macros) })
	for _, refs := range found {
		for _, ref := range refs {
			if graph.refs[ref.from] == nil {
				graph.refs[ref.from] = map[string][]appModuleRef{}
			}
			graph.refs[ref.from][ref.to] = append(graph.refs[ref.from][ref.to], ref)
		}
	}
	return graph, nil
}

// inParallel runs work(0) … work(n-1) on a few goroutines and waits for them. The scan is CPU
// work over sources mostly in memory, and one core takes seconds for the app crate.
func inParallel(n int, work func(i int)) {
	const workers = 4
	var wg sync.WaitGroup
	for w := range workers {
		wg.Go(func() {
			for i := w; i < n; i += workers {
				work(i)
			}
		})
	}
	wg.Wait()
}

// walkRustModuleTree returns every production file of the crate, `lib.rs` first, then level by
// level in source order.
func walkRustModuleTree(srcDir string) ([]*rustModuleFile, error) {
	level := []*rustModuleFile{{absPath: filepath.Join(srcDir, "lib.rs"), childDir: srcDir}}
	var files []*rustModuleFile
	for len(level) > 0 {
		children := make([][]*rustModuleFile, len(level))
		testOnly := make([]bool, len(level))
		errs := make([]error, len(level))
		inParallel(len(level), func(i int) {
			if testOnly[i], errs[i] = level[i].load(); errs[i] == nil && !testOnly[i] {
				children[i], errs[i] = level[i].children()
			}
		})
		var next []*rustModuleFile
		for i, file := range level {
			if errs[i] != nil {
				return nil, errs[i]
			}
			if testOnly[i] {
				continue
			}
			files = append(files, file)
			next = append(next, children[i]...)
		}
		level = next
	}
	return files, nil
}

// load reads and lexes the file, and reports whether an inner `#![cfg(test)]` makes all of it
// test code.
func (f *rustModuleFile) load() (testOnly bool, err error) {
	if f.source, err = corpus.ReadFile(f.absPath); err != nil {
		return false, err
	}
	f.masked, f.literals = maskRustSource(f.source)
	for at := range rustWords(f.masked, "mod") {
		name, end := rustIdentAfter(f.masked, at+len("mod"))
		open := skipRustSpace(f.masked, end)
		if name == "" || open >= len(f.masked) || f.masked[open] != '{' {
			continue
		}
		if closeAt := matchBrace(f.masked, open); closeAt >= 0 {
			f.inlineMods = append(f.inlineMods, inlineRustMod{name: name, start: at, end: closeAt})
		}
	}
	return f.findTestSpans(), nil
}

// findTestSpans fills testSpans with every item only a test build compiles: `#[test]` functions
// and whatever a test-only cfg gates (`cfg(test)`, `cfg(all(test, …))`). `any(test, …)` isn't
// one, since a production build can satisfy it. It returns true when the whole file is gated.
//
// `testOnlyRegions` answers for braced items only. Here a gated `use` counts too, and so does a
// gated field, whose gate must not swallow the production code after it.
func (f *rustModuleFile) findTestSpans() bool {
	if strings.Contains(f.masked, "cfg") {
		for _, c := range parsedCfgsIn(f.masked, f.source) {
			if c.kind != "cfg" || !c.attr || !c.node.isTestOnly() {
				continue
			}
			if !c.inner {
				f.testSpans = append(f.testSpans, [2]int{c.start, endOfRustItem(f.masked, skipPast(f.masked, c.close, ']'))})
				continue
			}
			enclosing := f.enclosingMods(c.start)
			if len(enclosing) == 0 {
				return true
			}
			innermost := enclosing[len(enclosing)-1]
			f.testSpans = append(f.testSpans, [2]int{innermost.start, innermost.end})
		}
	}
	for _, marker := range []string{"#[test]", "#[tokio::test"} {
		for from := 0; ; {
			idx := strings.Index(f.masked[from:], marker)
			if idx < 0 {
				break
			}
			start := from + idx
			from = start + len(marker)
			closeAt := matchDelim(f.masked, start+1, '[', ']')
			if closeAt >= 0 {
				f.testSpans = append(f.testSpans, [2]int{start, endOfRustItem(f.masked, closeAt+1)})
			}
		}
	}
	return false
}

// enclosingMods returns the inline modules around an offset, outermost first.
func (f *rustModuleFile) enclosingMods(offset int) []inlineRustMod {
	var out []inlineRustMod
	for _, m := range f.inlineMods {
		if offset > m.start && offset < m.end {
			out = append(out, m)
		}
	}
	return out
}

// modPathAt is the module an offset sits in: the file's own, plus the inline ones around it.
func (f *rustModuleFile) modPathAt(offset int) []string {
	path := f.modPath
	for _, m := range f.enclosingMods(offset) {
		path = append(slices.Clip(path), m.name)
	}
	return path
}

// children resolves the file's production `mod x;` lines to files.
func (f *rustModuleFile) children() ([]*rustModuleFile, error) {
	var out []*rustModuleFile
	for at := range rustWords(f.masked, "mod") {
		name, end := rustIdentAfter(f.masked, at+len("mod"))
		semi := skipRustSpace(f.masked, end)
		if name == "" || semi >= len(f.masked) || f.masked[semi] != ';' || inRegions(f.testSpans, at) {
			continue
		}
		modPath := append(slices.Clip(f.modPathAt(at)), name)
		childDir, pathDir := f.childDir, filepath.Dir(f.absPath)
		if inline := f.enclosingMods(at); len(inline) > 0 {
			for _, m := range inline {
				childDir = filepath.Join(childDir, m.name)
			}
			pathDir = childDir
		}

		found := 0
		add := func(path, dir string) {
			if corpus.Exists(path) {
				found++
				out = append(out, &rustModuleFile{absPath: path, modPath: modPath, childDir: dir})
			}
		}
		paths, conditional := f.pathAttributes(at)
		for _, path := range paths {
			target := filepath.Join(pathDir, filepath.FromSlash(path))
			add(target, filepath.Dir(target))
		}
		if len(paths) == 0 || conditional {
			add(filepath.Join(childDir, name+".rs"), filepath.Join(childDir, name))
			add(filepath.Join(childDir, name, "mod.rs"), filepath.Join(childDir, name))
		}
		if found == 0 || found < len(paths) {
			return nil, fmt.Errorf("%s:%d: can't find a file for `mod %s;`, so the module map would have a hole",
				filepath.ToSlash(f.absPath), strings.Count(f.source[:at], "\n")+1, name)
		}
	}
	return out, nil
}

var rustPathAttr = regexp.MustCompile(`\bpath\s*=\s*"`)

// pathAttributes reads the `path = "…"` values on the `mod` at the offset, and whether any sits
// in a `cfg_attr`. A platform seam names one file per OS that way, and all of them count.
func (f *rustModuleFile) pathAttributes(mod int) (paths []string, conditional bool) {
	at := mod
	for {
		at = strings.LastIndexFunc(f.masked[:at], func(r rune) bool { return !strings.ContainsRune(" \t\r\n", r) }) + 1
		switch {
		case strings.HasSuffix(f.masked[:at], "pub"):
			at -= len("pub")
			continue
		case at > 0 && f.masked[at-1] == ')':
			// `pub(crate)`: the word before the parenthesis is handled next round.
			at = strings.LastIndexByte(f.masked[:at], '(')
			if at < 0 {
				return paths, conditional
			}
			continue
		case at > 0 && f.masked[at-1] == ']':
			start := strings.LastIndex(f.masked[:at], "#[")
			if start < 0 || matchDelim(f.masked, start+1, '[', ']') != at-1 {
				return paths, conditional
			}
			if m := rustPathAttr.FindStringIndex(f.masked[start:at]); m != nil {
				open := start + m[1]
				paths = append(paths, f.source[open:open+strings.IndexByte(f.masked[open:], '"')])
				conditional = conditional || strings.HasPrefix(f.masked[start:], "#[cfg_attr")
			}
			at = start
			continue
		}
		return paths, conditional
	}
}

var exportedMacro = regexp.MustCompile(`#\[macro_export[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*macro_rules!\s*([A-Za-z_][A-Za-z0-9_]*)`)

// exportedMacros names the file's `#[macro_export]` macros. Those live at the crate root, so
// using one names no module, yet it's the defining module that has to come along.
func (f *rustModuleFile) exportedMacros() []string {
	if !strings.Contains(f.masked, "#[macro_export") {
		return nil
	}
	var names []string
	for _, m := range exportedMacro.FindAllStringSubmatchIndex(f.masked, -1) {
		if !inRegions(f.testSpans, m[0]) {
			names = append(names, f.masked[m[2]:m[3]])
		}
	}
	return names
}

// rootNameHit is a name taken from the crate root, and where.
type rootNameHit struct {
	offset int
	name   string
}

// references lists the other top-level modules this file's production code names, in line order.
func (f *rustModuleFile) references(rootDir string, known map[string]bool, macros map[string]string) []appModuleRef {
	hits := slices.DeleteFunc(append(f.pathHits(), f.macroHits(macros)...), func(h rootNameHit) bool {
		return !known[h.name] || inRegions(f.testSpans, h.offset)
	})
	slices.SortStableFunc(hits, func(a, b rootNameHit) int { return a.offset - b.offset })

	relPath, err := filepath.Rel(rootDir, f.absPath)
	if err != nil {
		relPath = f.absPath
	}
	var refs []appModuleRef
	lineStarts := lineStartOffsets(f.source)
	for _, h := range hits {
		if modPath := f.modPathAt(h.offset); len(modPath) > 0 && h.name != modPath[0] {
			refs = append(refs, appModuleRef{
				from: modPath[0], to: h.name,
				relPath: filepath.ToSlash(relPath), line: lineForOffset(lineStarts, h.offset),
			})
		}
	}
	return refs
}

// pathHits finds every path out of the crate root, in code and in attribute strings.
func (f *rustModuleFile) pathHits() []rootNameHit {
	var hits []rootNameHit
	add := func(text string, at, offset int) {
		for _, name := range rootTargets(text, at, len(f.modPathAt(offset))) {
			hits = append(hits, rootNameHit{offset, name})
		}
	}
	for _, word := range []string{"crate", "super"} {
		for at := range rustWords(f.masked, word) {
			add(f.masked, at, at)
		}
	}
	for _, lit := range f.literals {
		text := f.source[lit.contentStart:lit.contentEnd]
		if (strings.HasPrefix(text, "crate::") || strings.HasPrefix(text, "super::")) && f.isAttributeValue(lit.start) {
			add(text, 0, lit.start)
		}
	}
	return hits
}

// macroHits finds every use of an exported macro, as its defining module's name.
func (f *rustModuleFile) macroHits(macros map[string]string) []rootNameHit {
	var hits []rootNameHit
	for _, macro := range sortedKeys(macros) {
		for at := range rustWords(f.masked, macro) {
			if strings.HasPrefix(f.masked[at+len(macro):], "!") {
				hits = append(hits, rootNameHit{at, macros[macro]})
			}
		}
	}
	return hits
}

// isAttributeValue reports whether the literal at the offset is a value inside an attribute:
// `#[serde(with = "crate::a::wire")]` calls that path as surely as code does.
func (f *rustModuleFile) isAttributeValue(literal int) bool {
	if !strings.HasSuffix(strings.TrimRight(f.masked[:literal], " \t\r\n"), "=") {
		return false
	}
	open := strings.LastIndex(f.masked[:literal], "#[")
	return open >= 0 && matchDelim(f.masked, open+1, '[', ']') > literal
}

// rootTargets reads the path starting at `at` (its `crate` or first `super`), in code `depth`
// modules below the crate root, and returns the names it takes from the root: one for a plain
// path, one per member for a group (`crate::{a, b::C}`), none when it doesn't reach the root.
func rootTargets(text string, at, depth int) []string {
	if strings.HasPrefix(text[at:], "super") {
		at = climbToRoot(text, at, depth)
	} else {
		at = skipRustPathSep(text, at+len("crate"))
	}
	if at < 0 {
		return nil
	}
	if at < len(text) && text[at] == '{' {
		return groupHeads(text, at)
	}
	name, _ := rustIdentAfter(text, at)
	return []string{name}
}

// climbToRoot follows a chain of `super::`s from `depth` modules below the crate root, and returns
// where the path goes on, or -1 when it stops short of the root.
func climbToRoot(text string, at, depth int) int {
	if strings.HasSuffix(strings.TrimRight(text[:at], " \t\r\n"), "super::") {
		return -1 // a later step of a climb already read from its first `super`
	}
	for word := "super"; word == "super"; word, _ = rustIdentAfter(text, at) {
		depth--
		if at = skipRustPathSep(text, at+len("super")); at < 0 {
			return -1
		}
	}
	if depth != 0 {
		return -1
	}
	return at
}

// groupHeads returns the first name of each member of the `{…}` group opening at `open`.
func groupHeads(text string, open int) []string {
	closeAt := matchBrace(text, open)
	var names []string
	nested, expectName := 0, true
	for i := open + 1; i < closeAt; i++ {
		switch c := text[i]; {
		case c == '{':
			nested++
		case c == '}':
			nested--
		case c == ',' && nested == 0:
			expectName = true
		case expectName && isRustIdentByte(c):
			name, end := rustIdentAfter(text, i)
			names = append(names, name)
			expectName = false
			i = end - 1
		}
	}
	return names
}

// ── Lexing over masked source ────────────────────────────────────────

// rustWords yields the offset of each whole-word occurrence of word.
func rustWords(masked, word string) func(yield func(int) bool) {
	return func(yield func(int) bool) {
		for from := 0; ; {
			idx := strings.Index(masked[from:], word)
			if idx < 0 {
				return
			}
			at := from + idx
			from = at + len(word)
			if at > 0 && isRustIdentByte(masked[at-1]) || from < len(masked) && isRustIdentByte(masked[from]) {
				continue
			}
			if !yield(at) {
				return
			}
		}
	}
}

// rustIdentAfter reads the identifier at or after the offset, whitespace aside, and where it
// ends. The name is "" when something else comes first.
func rustIdentAfter(masked string, at int) (name string, end int) {
	start := skipRustSpace(masked, at)
	end = start
	for end < len(masked) && isRustIdentByte(masked[end]) {
		end++
	}
	return masked[start:end], end
}

// skipRustPathSep returns the offset after a `::` and the whitespace around it, or -1 when
// there's none.
func skipRustPathSep(masked string, at int) int {
	at = skipRustSpace(masked, at)
	if !strings.HasPrefix(masked[at:], "::") {
		return -1
	}
	return skipRustSpace(masked, at+2)
}

// skipPast returns the offset after the next occurrence of b, or the end of the source.
func skipPast(masked string, at int, b byte) int {
	if idx := strings.IndexByte(masked[at:], b); idx >= 0 {
		return at + idx + 1
	}
	return len(masked)
}

// endOfRustItem returns the offset where the thing an outer attribute decorates ends, given the
// offset after that attribute. Three shapes:
//
//   - `use`, `let`, `const`, `static`, and `type` run to their `;`, braces and all.
//   - A function, module, type, or impl runs to the end of its body, or to its `;`.
//   - Anything else is a field, a match arm, or a statement: it ends at its body, `;`, or `,`, or
//     where the block around it closes.
func endOfRustItem(masked string, at int) int {
	at = skipRustAttributes(masked, at)
	toSemicolon, commaEnds := rustItemShape(masked, at)
	depth, angles := 0, 0
	for i := at; i < len(masked); i++ {
		switch c := masked[i]; c {
		case '(', '[', '{':
			depth++
		case ')', ']', '}':
			depth--
			bodyEnds := c == '}' && depth == 0 && !toSemicolon && !elseFollows(masked, i+1)
			if depth < 0 || bodyEnds {
				return i
			}
		case '<', '>':
			angles = max(0, angles+angleStep(masked, i))
		case ';', ',':
			if depth == 0 && (c == ';' || commaEnds && angles == 0) {
				return i
			}
		}
	}
	return len(masked)
}

// skipRustAttributes returns the offset of the item after any further outer attributes.
func skipRustAttributes(masked string, at int) int {
	at = skipRustSpace(masked, at)
	for strings.HasPrefix(masked[at:], "#[") {
		closeAt := matchDelim(masked, at+1, '[', ']')
		if closeAt < 0 {
			return len(masked)
		}
		at = skipRustSpace(masked, closeAt+1)
	}
	return at
}

func elseFollows(masked string, at int) bool {
	next, _ := rustIdentAfter(masked, at)
	return next == "else"
}

// angleStep is how the `<` or `>` at the offset moves the generics depth: the `>` of `->` and
// `=>` closes nothing.
func angleStep(masked string, at int) int {
	switch {
	case masked[at] == '<':
		return 1
	case at > 0 && (masked[at-1] == '-' || masked[at-1] == '='):
		return 0
	}
	return -1
}

// rustItemShape says how the item at the offset ends, from its leading keywords.
func rustItemShape(masked string, at int) (toSemicolon, commaEnds bool) {
	for {
		word, end := rustIdentAfter(masked, at)
		switch word {
		case "pub":
			at = skipRustSpace(masked, end)
			if at < len(masked) && masked[at] == '(' {
				at = skipPast(masked, at, ')')
			}
			continue
		case "const", "static":
			// `const fn` and friends are functions.
			next, _ := rustIdentAfter(masked, end)
			if next != "fn" && next != "async" && next != "unsafe" && next != "extern" {
				return true, false
			}
			return false, false
		case "use", "let", "type":
			return true, false
		case "async", "unsafe", "extern", "fn", "mod", "struct", "enum", "union", "impl", "trait", "macro_rules":
			return false, false
		}
		return false, true
	}
}
