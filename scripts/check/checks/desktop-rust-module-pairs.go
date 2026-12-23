package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

// The two-way pair ratchet. Two top-level modules of the app crate that use each other can't be
// layered, tested apart, or moved into a crate of their own without the other. The app crate
// already holds a few dozen such pairs, listed in `module-pairs-allowlist.json`; this check stops
// new ones, and the list only shrinks.
//
// `module-cycles` doesn't see these: it works on the finest modules, where `a::x` using `b::y`
// and `b::z` using `a::w` is no circle at all. `DETAILS.md` § "Two-way module pairs".

// modulePairsAllowlistRelPath is where the accepted pairs live.
const modulePairsAllowlistRelPath = "scripts/check/checks/module-pairs-allowlist.json"

// modulePairsAllowlist is the on-disk shape: each pair as `a <-> b`, names in alphabetical order,
// the list sorted. It names pairs instead of counting them so a new pair can't take the place of a
// removed one, and it holds no reference counts, since those move with ordinary work.
type modulePairsAllowlist struct {
	Comment string   `json:"$comment,omitempty"`
	Pairs   []string `json:"pairs"`
}

// modulePair is two modules that use each other, a before b.
type modulePair struct{ a, b string }

func (p modulePair) String() string { return p.a + " <-> " + p.b }

// twoWayPairs lists the modules that use each other, sorted.
func (g *appModuleGraph) twoWayPairs() []modulePair {
	var pairs []modulePair
	for _, a := range g.modules {
		for _, b := range sortedKeys(g.refs[a]) {
			if a < b && len(g.refs[b][a]) > 0 {
				pairs = append(pairs, modulePair{a, b})
			}
		}
	}
	return pairs
}

func (g *appModuleGraph) linkCount() int {
	links := 0
	for _, targets := range g.refs {
		links += len(targets)
	}
	return links
}

func (g *appModuleGraph) summary() string {
	pairs, links := len(g.twoWayPairs()), g.linkCount()
	return fmt.Sprintf("%d %s, %s %s, %d two-way %s",
		len(g.modules), Pluralize(len(g.modules), "module", "modules"),
		FormatThousands(links), Pluralize(links, "link", "links"),
		pairs, Pluralize(pairs, "pair", "pairs"))
}

// appModuleGraphFor builds the graph of the app crate under rootDir.
func appModuleGraphFor(rootDir string) (*appModuleGraph, error) {
	roots, err := ScannerRoots(rootDir, "desktop-rust-module-pairs")
	if err != nil {
		return nil, err
	}
	if len(roots) != 1 {
		return nil, fmt.Errorf("expected the app's source tree alone, got %v", roots)
	}
	return buildAppModuleGraph(rootDir, roots[0])
}

// RunRustModulePairs fails when two top-level modules of the app crate use each other and the
// list doesn't have them. A green local run drops the pairs that are gone.
func RunRustModulePairs(ctx *CheckContext) (CheckResult, error) {
	graph, err := appModuleGraphFor(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	allowlist, err := loadModulePairsAllowlist(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}

	accepted := map[string]bool{}
	for _, pair := range allowlist.Pairs {
		accepted[pair] = true
	}
	current := map[string]bool{}
	var added []modulePair
	for _, pair := range graph.twoWayPairs() {
		current[pair.String()] = true
		if !accepted[pair.String()] {
			added = append(added, pair)
		}
	}

	var gone []string
	allowlist.Pairs = slices.DeleteFunc(allowlist.Pairs, func(pair string) bool {
		if !current[pair] {
			gone = append(gone, pair)
		}
		return !current[pair]
	})
	if len(added) > 0 {
		// The list stays as it is: after a rename, the entry to edit is one of the gone ones.
		return CheckResult{}, fmt.Errorf("%s", strings.Join(
			appendNonEmpty([]string{formatNewModulePairs(graph, added)}, formatGoneBesideNew(graph, gone)), "\n"))
	}
	if len(gone) > 0 && !ctx.CI {
		if err := writeJSONAllowlist(filepath.Join(ctx.RootDir, modulePairsAllowlistRelPath), allowlist); err != nil {
			return CheckResult{}, err
		}
		reformatWithOxfmt(ctx.RootDir, modulePairsAllowlistRelPath)
	}
	goneMsg := formatGoneModulePairs(gone, ctx.CI)

	okMsg := graph.summary() + ", none new"
	switch {
	case goneMsg == "":
		return Success(okMsg), nil
	case ctx.CI:
		return CheckResult{Code: ResultWarning, Message: okMsg + "\n" + goneMsg, Total: -1, Issues: len(gone), Changes: -1}, nil
	}
	return SuccessWithChanges(okMsg + "\n" + goneMsg), nil
}

// loadModulePairsAllowlist reads the accepted pairs. A missing or broken file is an error: read as
// an empty list, it would report every old pair as new.
func loadModulePairsAllowlist(rootDir string) (modulePairsAllowlist, error) {
	var list modulePairsAllowlist
	data, err := os.ReadFile(filepath.Join(rootDir, modulePairsAllowlistRelPath))
	if err != nil {
		return list, err
	}
	if err := json.Unmarshal(data, &list); err != nil {
		return list, fmt.Errorf("%s: %w", modulePairsAllowlistRelPath, err)
	}
	return list, nil
}

func formatGoneModulePairs(gone []string, ci bool) string {
	if len(gone) == 0 {
		return ""
	}
	verb := "Dropped from " + modulePairsAllowlistRelPath + ", no longer two-way (commit the smaller list)"
	if ci {
		verb = "No longer two-way, so drop them from " + modulePairsAllowlistRelPath + " (a local `pnpm check module-pairs` does it)"
	}
	return fmt.Sprintf("%s:\n  - %s", verb, strings.Join(gone, "\n  - "))
}

// formatGoneBesideNew says which accepted pairs are gone while others are new. That's a swap, or a
// renamed module, whose accepted pairs all look new under its new name.
func formatGoneBesideNew(graph *appModuleGraph, gone []string) string {
	if len(gone) == 0 {
		return ""
	}
	var missing []string
	for _, pair := range gone {
		for _, module := range strings.Split(pair, " <-> ") {
			if quoted := "`" + module + "`"; !slices.Contains(graph.modules, module) && !slices.Contains(missing, quoted) {
				missing = append(missing, quoted)
			}
		}
	}
	msg := fmt.Sprintf("Accepted pairs that are gone (they leave the list on the next green local run, and don't make room for new ones):\n  - %s",
		strings.Join(gone, "\n  - "))
	if len(missing) == 0 {
		return msg
	}
	return fmt.Sprintf("%s\nThe app crate has no top-level module %s. If you renamed it, rename it in %s too: "+
		"the list doesn't grow, so that needs no OK.", msg, strings.Join(missing, " or "), modulePairsAllowlistRelPath)
}

// formatNewModulePairs names each new pair, both directions, and every reference of the thinner
// one, which is usually the cheaper side to cut. When they're even, it lists both.
func formatNewModulePairs(graph *appModuleGraph, added []modulePair) string {
	var sb strings.Builder
	fmt.Fprintf(&sb, "%d new two-way %s between top-level modules of the app crate:",
		len(added), Pluralize(len(added), "dependency", "dependencies"))
	viaMacro := false
	for _, pair := range added {
		thin, thick := graph.refs[pair.a][pair.b], graph.refs[pair.b][pair.a]
		if len(thin) > len(thick) {
			thin, thick = thick, thin
		}
		fmt.Fprintf(&sb, "\n  %s%s%s", ansiYellow, pair, ansiReset)
		listed := [][]appModuleRef{thin}
		if len(thin) == len(thick) {
			listed = append(listed, thick)
		} else {
			fmt.Fprintf(&sb, "\n    %s, for example %s", describeModuleLink(thick), thick[0].at())
		}
		for _, refs := range listed {
			fmt.Fprintf(&sb, "\n    %s:", describeModuleLink(refs))
			if len(listed) == 1 {
				sb.WriteString(" (the thinner side, so usually the one to cut)")
			}
			for _, ref := range refs {
				fmt.Fprintf(&sb, "\n      %s", ref.at())
				viaMacro = viaMacro || strings.HasSuffix(ref.via, "!")
			}
		}
	}
	sb.WriteString("\nMake one direction go away: move the shared type or helper into the module that's used, or into " +
		"a lower one both can use, or have the lower module take the value or a callback as a parameter. " +
		"`pnpm check --module-map` prints who uses whom.")
	if viaMacro {
		sb.WriteString("\nA macro like `log_error!` uses the module that defines it. To cut one, return the failure to a caller " +
			"that may use that module, and log it there.")
	}
	sb.WriteString("\nThe accepted pairs in " + modulePairsAllowlistRelPath + " may only shrink, so adding one needs David's OK " +
		"(scripts/check/checks/DETAILS.md § \"Two-way module pairs\").")
	return sb.String()
}

func describeModuleLink(refs []appModuleRef) string {
	return fmt.Sprintf("%s -> %s: %s %s", refs[0].from, refs[0].to,
		FormatThousands(len(refs)), Pluralize(len(refs), "reference", "references"))
}

// RenderAppModuleMap draws the app crate's whole module map for `pnpm check --module-map`: every
// module with what it uses and what uses it, then the two-way pairs, then the circles. The facts
// only; which module belongs in which layer is a person's call.
func RenderAppModuleMap(rootDir string) (string, error) {
	graph, err := appModuleGraphFor(rootDir)
	if err != nil {
		return "", err
	}
	usedBy := map[string]map[string][]appModuleRef{}
	for from, targets := range graph.refs {
		for to, refs := range targets {
			if usedBy[to] == nil {
				usedBy[to] = map[string][]appModuleRef{}
			}
			usedBy[to][from] = refs
		}
	}

	var sb strings.Builder
	fmt.Fprintf(&sb, "The app crate's top-level modules: %s.\n", graph.summary())
	sb.WriteString("Test code is left out, every platform's code is in, and the crate root (lib.rs) isn't a module. " +
		"The number after a module is how many places name it.\n")
	for _, module := range graph.modules {
		fmt.Fprintf(&sb, "\n%s (%d %s)\n  uses %s\n  used by %s\n", module,
			graph.files[module], Pluralize(graph.files[module], "file", "files"),
			describeModuleNeighbors(graph.refs[module]), describeModuleNeighbors(usedBy[module]))
	}

	sb.WriteString("\nTwo-way pairs\n")
	for _, pair := range graph.twoWayPairs() {
		fmt.Fprintf(&sb, "  %s  (%s -> %s %d, %s -> %s %d)\n", pair,
			pair.a, pair.b, len(graph.refs[pair.a][pair.b]), pair.b, pair.a, len(graph.refs[pair.b][pair.a]))
	}

	edges := map[string][]string{}
	for from, targets := range graph.refs {
		edges[from] = sortedKeys(targets)
	}
	circles := stronglyConnectedComponents(graph.modules, edges, nil)
	sortTanglesLargestFirst(circles)
	sb.WriteString("\nCircles\n")
	for _, circle := range circles {
		fmt.Fprintf(&sb, "  %d modules reach each other in a circle: %s\n", len(circle), strings.Join(circle, ", "))
	}
	return sb.String(), nil
}

// describeModuleNeighbors renders one side of a module's links, busiest first.
func describeModuleNeighbors(neighbors map[string][]appModuleRef) string {
	names := sortedKeys(neighbors)
	slices.SortStableFunc(names, func(a, b string) int { return len(neighbors[b]) - len(neighbors[a]) })
	parts := make([]string, len(names))
	for i, name := range names {
		parts[i] = fmt.Sprintf("%s %d", name, len(neighbors[name]))
	}
	if len(parts) == 0 {
		return "0"
	}
	return fmt.Sprintf("%d: %s", len(parts), strings.Join(parts, ", "))
}
