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
	// via is what the line says instead of the module's name: an exported macro (`log_error!`) or a
	// name `lib.rs` re-exports. Empty for a plain path.
	via string
}

// at is where the reference sits, with what to look for there when the module isn't named.
func (r appModuleRef) at() string {
	if r.via == "" {
		return fmt.Sprintf("%s:%d", r.relPath, r.line)
	}
	return fmt.Sprintf("%s:%d (`%s`)", r.relPath, r.line, r.via)
}

// crateRootNames is what a path can take from the crate root and still mean a module: the modules
// themselves, and the names that live at the root while a module defines them.
type crateRootNames struct {
	modules map[string]bool
	// macros are the `#[macro_export]` ones, reexports what `lib.rs` pulls up with a `use`. Both map
	// a name to its module.
	macros, reexports map[string]string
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
	// isTestGate says which cfgs only a test build satisfies. The files below inherit it.
	isTestGate func(*cfgNode) bool
}

// inlineRustMod is a `mod name { … }`, from its keyword to its closing brace.
type inlineRustMod struct {
	name       string
	start, end int
}

// buildAppModuleGraph reads the crate under srcDir. Whatever it can't follow is an error (a `mod`
// whose file can't be found, a `use crate::*`): a gap would read as references that went away, and
// a local run would then drop their pairs from the list.
func buildAppModuleGraph(rootDir, srcDir string) (*appModuleGraph, error) {
	files, err := walkRustModuleTree(srcDir)
	if err != nil {
		return nil, err
	}

	graph := &appModuleGraph{files: map[string]int{}, refs: map[string]map[string][]appModuleRef{}}
	names := crateRootNames{modules: map[string]bool{}, macros: map[string]string{}}
	for _, file := range files {
		if len(file.modPath) > 0 {
			names.modules[file.modPath[0]] = true
			graph.files[file.modPath[0]]++
			for _, name := range file.exportedMacros() {
				names.macros[name] = file.modPath[0]
			}
		}
	}
	if len(names.modules) == 0 {
		return nil, fmt.Errorf("found no modules in %s; update this check if the app crate moved", filepath.Join(srcDir, "lib.rs"))
	}
	graph.modules = sortedKeys(names.modules)
	if names.reexports, err = files[0].reexports(rootDir, names.modules); err != nil {
		return nil, err
	}

	found := make([][]appModuleRef, len(files))
	errs := make([]error, len(files))
	inParallel(len(files), func(i int) { found[i], errs[i] = files[i].references(rootDir, names) })
	for i, refs := range found {
		if errs[i] != nil {
			return nil, errs[i]
		}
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
	return walkRustModuleTreeWithout(srcDir, (*cfgNode).isTestOnly)
}

// walkRustModuleTreeWithout is walkRustModuleTree for a caller with its own idea of which cfgs hold
// test code.
func walkRustModuleTreeWithout(srcDir string, isTestGate func(*cfgNode) bool) ([]*rustModuleFile, error) {
	level := []*rustModuleFile{{absPath: filepath.Join(srcDir, "lib.rs"), childDir: srcDir, isTestGate: isTestGate}}
	files := []*rustModuleFile{}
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
// Unlike `testOnlyRegions`, an inner gate in an inline module covers that module alone: here the
// rest of the file still counts.
func (f *rustModuleFile) findTestSpans() bool {
	f.testSpans = findRustTestRegions(f.masked)
	if strings.Contains(f.masked, "cfg") {
		for _, c := range parsedCfgsIn(f.masked, f.source) {
			if c.kind != "cfg" || !c.attr || !f.isTestGate(c.node) {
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
				out = append(out, &rustModuleFile{absPath: path, modPath: modPath, childDir: dir, isTestGate: f.isTestGate})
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

// reexports maps each name this file, the crate root, takes out of one of its modules to that
// module: after `pub use b::Thing;`, `crate::Thing` is a use of `b`. A private `use` counts too,
// since the whole crate can see what its root sees.
func (f *rustModuleFile) reexports(rootDir string, modules map[string]bool) (map[string]string, error) {
	names := map[string]string{}
	for at := range rustWords(f.masked, "use") {
		if inRegions(f.testSpans, at) {
			continue
		}
		text := f.masked[at+len("use"):]
		if !collectReexports(text[:skipPast(text, 0, ';')], modules, names) {
			return nil, fmt.Errorf("%s: this glob hides which names come from which module, so the module map would have a hole; name them instead",
				f.locate(rootDir, at))
		}
	}
	return names, nil
}

// reexportedName is a name a `use` ends on, its alias when it has one.
var reexportedName = regexp.MustCompile(`([A-Za-z_][A-Za-z0-9_]*)\s*[,;}]`)

// collectReexports adds what one `use` tree takes from the crate's modules. It returns false on a
// glob over one of them.
func collectReexports(tree string, modules map[string]bool, names map[string]string) bool {
	head, end := rustIdentAfter(tree, 0)
	switch open := skipRustSpace(tree, 0); {
	case head == "" && open < len(tree) && tree[open] == '{':
		for _, member := range rustGroupMembers(tree, open) {
			if !collectReexports(member+",", modules, names) {
				return false
			}
		}
	case head == "crate" || head == "self":
		if rest := skipRustPathSep(tree, end); rest >= 0 {
			return collectReexports(tree[rest:], modules, names)
		}
	case modules[head]:
		if strings.Contains(tree, "*") {
			return false
		}
		for _, m := range reexportedName.FindAllStringSubmatch(tree[end:], -1) {
			names[m[1]] = head
		}
	}
	return true
}

// locate renders an offset as `path:line` for a message.
func (f *rustModuleFile) locate(rootDir string, offset int) string {
	return fmt.Sprintf("%s:%d", f.relPath(rootDir), lineForOffset(lineStartOffsets(f.source), offset))
}

func (f *rustModuleFile) relPath(rootDir string) string {
	relPath, err := filepath.Rel(rootDir, f.absPath)
	if err != nil {
		relPath = f.absPath
	}
	return filepath.ToSlash(relPath)
}

// rootNameHit is a name taken from the crate root, and where.
type rootNameHit struct {
	offset int
	name   string
	via    string
}

// wholeRoot stands in for the name when a path takes the crate root itself: a glob over it, or an
// alias of it. What the code then names can't be followed.
const wholeRoot = "*"

// references lists the other top-level modules this file's production code names, in line order.
func (f *rustModuleFile) references(rootDir string, names crateRootNames) ([]appModuleRef, error) {
	hits := slices.DeleteFunc(append(f.pathHits(names), f.macroHits(names.macros)...), func(h rootNameHit) bool {
		return h.name != wholeRoot && !names.modules[h.name] || inRegions(f.testSpans, h.offset)
	})
	slices.SortStableFunc(hits, func(a, b rootNameHit) int { return a.offset - b.offset })

	relPath := f.relPath(rootDir)
	var refs []appModuleRef
	lineStarts := lineStartOffsets(f.source)
	for _, h := range hits {
		modPath := f.modPathAt(h.offset)
		if len(modPath) == 0 || h.name == modPath[0] {
			continue
		}
		if h.name == wholeRoot {
			return nil, fmt.Errorf("%s: this takes the whole crate root, which hides the modules used after it, so the module map would have a hole; "+
				"import what you need by name instead (`use crate::settings;`)", f.locate(rootDir, h.offset))
		}
		refs = append(refs, appModuleRef{
			from: modPath[0], to: h.name,
			relPath: relPath, line: lineForOffset(lineStarts, h.offset), via: h.via,
		})
	}
	return refs, nil
}

// pathHits finds every path out of the crate root, in code and in attribute strings.
func (f *rustModuleFile) pathHits(names crateRootNames) []rootNameHit {
	var hits []rootNameHit
	add := func(text string, at, offset int) {
		for _, name := range rootTargets(text, at, len(f.modPathAt(offset))) {
			hit := rootNameHit{offset: offset, name: name}
			if module := names.reexports[name]; module != "" && !names.modules[name] {
				hit.name, hit.via = module, name
			}
			hits = append(hits, hit)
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
				hits = append(hits, rootNameHit{at, macros[macro], macro + "!"})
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
// path, one per member for a group (`crate::{a, b::C}`), wholeRoot for a glob or an alias, none
// when it doesn't reach the root.
func rootTargets(text string, at, depth int) []string {
	if strings.HasPrefix(text[at:], "super") {
		at = climbToRoot(text, at, depth)
	} else {
		after := at + len("crate")
		if next, _ := rustIdentAfter(text, after); next == "as" {
			return []string{wholeRoot}
		}
		at = skipRustPathSep(text, after)
	}
	if at < 0 {
		return nil
	}
	if at < len(text) && text[at] == '{' {
		var names []string
		for _, member := range rustGroupMembers(text, at) {
			names = append(names, firstRootName(member))
		}
		return names
	}
	return []string{firstRootName(text[at:])}
}

// firstRootName is the name a path continuing from the crate root starts with.
func firstRootName(path string) string {
	name, _ := rustIdentAfter(path, 0)
	if name == "self" || name == "" && strings.HasPrefix(strings.TrimLeft(path, " \t\r\n"), "*") {
		return wholeRoot
	}
	return name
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

// rustGroupMembers splits the `{…}` group opening at `open` at its own commas.
func rustGroupMembers(text string, open int) []string {
	closeAt := matchBrace(text, open)
	if closeAt < 0 {
		return nil
	}
	var members []string
	nested, start := 0, open+1
	for i := start; i <= closeAt; i++ {
		switch c := text[i]; {
		case c == '{':
			nested++
		case c == '}' && i < closeAt:
			nested--
		case i == closeAt || c == ',' && nested == 0:
			members = append(members, text[start:i])
			start = i + 1
		}
	}
	return members
}
