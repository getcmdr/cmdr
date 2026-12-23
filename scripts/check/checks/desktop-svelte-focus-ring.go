package checks

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// AllowFocusRingComment is the per-declaration opt-out:
// `/* allowed-focus-ring: <reason> */` trailing the `outline` declaration or
// on the line above it, with a non-empty reason (for example, a container
// that's focusable only programmatically and shows no ring by design).
const AllowFocusRingComment = "/* allowed-focus-ring:"

var focusRingDirectiveRE = regexp.MustCompile(`/\*\s*allowed-focus-ring:\s*((?:[^*]|\*[^/])*?)\s*\*/`)

// focusPseudoRE matches the focus pseudo-classes a ring hangs off.
var focusPseudoRE = regexp.MustCompile(`:focus(?:-visible|-within)?\b`)

type focusRingKind int

const (
	// focusRingHandWritten is an `outline` ring drawn in a component's focus rule.
	focusRingHandWritten focusRingKind = iota
	// focusRingRemovedBare is an `outline: none` with no indicator in its place.
	focusRingRemovedBare
	// focusRingRawAccent is a focus rule drawing its edge in the raw accent.
	focusRingRawAccent
)

// focusRingAccentRE matches the raw accent in a declaration's value.
var focusRingAccentRE = regexp.MustCompile(`var\(--color-accent(?:-hover|-subtle)?\)`)

// focusRingFinding is one flagged `outline` declaration.
type focusRingFinding struct {
	File     string
	Line     int
	Selector string
	Decl     string
	Kind     focusRingKind
}

// RunFocusRing scans `<style>` blocks in `apps/desktop/src/**/*.svelte` for
// focus rings that bypass the shared one or can't be seen:
//
//   - an `outline` (or `outline-color` / `-style` / `-width`) drawn in a
//     `:focus`, `:focus-visible`, or `:focus-within` rule: use the shared ring
//     (the global `:focus-visible` rule for buttons and links, or the
//     `.focus-ring` class and `--spacing-focus-ring-*` tokens), and
//   - an `outline: none` / `outline: 0` (or `outline-style: none`,
//     `outline-width: 0`) with no replacement indicator: a `box-shadow` or
//     `border` change in the same rule or, for a base rule, in a focus rule
//     of the same selector in the file (`docs/design-system.md` § Focus
//     indicators, the inputs pattern). A background change doesn't count: it
//     usually misses the 3:1 non-text contrast a focus indicator needs, and so
//     does a `--shadow-focus` / `--shadow-focus-contrast` glow on its own.
//   - an `outline`, `border`, or `box-shadow` a focus rule paints in the raw
//     `--color-accent` (or its hover and subtle steps), here and in the `.css`
//     files: that's under 3:1 in light mode with a pale accent, so it takes
//     `--color-accent-ring`. No opt-out.
//
// `:focus:not(:focus-visible)` rules are exempt: hiding the ring for mouse
// focus while the keyboard keeps it is the intended pattern.
func RunFocusRing(ctx *CheckContext) (CheckResult, error) {
	findings, orphans, scanned, err := scanFocusRingTree(ctx.RootDir)
	if err != nil {
		return CheckResult{}, fmt.Errorf("scanning svelte styles for focus rings: %w", err)
	}
	if len(findings) == 0 && len(orphans) == 0 {
		return Success(fmt.Sprintf("%d %s scanned, every focus ring is the shared one",
			scanned, Pluralize(scanned, "component", "components"))), nil
	}
	details := formatFocusRingFindings(findings)
	if len(orphans) > 0 {
		if details != "" {
			details += "\n\n"
		}
		details += formatOrphanDirectives(AllowFocusRingComment, orphans)
	}
	return CheckResult{}, fmt.Errorf("%s\n%s", focusRingSummary(findings, orphans), indentOutput(details))
}

func focusRingSummary(findings []focusRingFinding, orphans []orphanDirective) string {
	handWritten, bare, rawAccent := 0, 0, 0
	files := map[string]bool{}
	for _, f := range findings {
		files[f.File] = true
		switch f.Kind {
		case focusRingHandWritten:
			handWritten++
		case focusRingRemovedBare:
			bare++
		case focusRingRawAccent:
			rawAccent++
		}
	}
	msg := fmt.Sprintf(
		"%d hand-written focus %s, %d `outline: none` without a replacement indicator, and %d in the raw accent, in %d %s; "+
			"use the shared focus ring (`.focus-ring`, `--spacing-focus-ring-*`), or opt out of the first two with `/* allowed-focus-ring: <reason> */`",
		handWritten, Pluralize(handWritten, "ring", "rings"), bare, rawAccent, len(files), Pluralize(len(files), "file", "files"),
	)
	if len(orphans) > 0 {
		msg += fmt.Sprintf("; %d unused opt-out %s", len(orphans), Pluralize(len(orphans), "comment", "comments"))
	}
	return msg
}

func scanFocusRingTree(rootDir string) ([]focusRingFinding, []orphanDirective, int, error) {
	srcDir := filepath.Join(rootDir, "apps", "desktop", "src")
	var findings []focusRingFinding
	var orphans []orphanDirective
	scanned := 0
	err := corpus.WalkDir(srcDir, func(path string, d os.DirEntry, walkErr error) error {
		if walkErr != nil {
			if os.IsNotExist(walkErr) {
				return nil
			}
			return walkErr
		}
		ext := filepath.Ext(path)
		if d.IsDir() || (ext != ".svelte" && ext != ".css") {
			return nil
		}
		content, readErr := corpus.ReadFile(path)
		if readErr != nil {
			return readErr
		}
		if ext == ".css" {
			// One line, so the file's own line numbers hold.
			findings = append(findings, focusRingRawAccents(relToRoot(rootDir, path), parseSvelteStyleRules("<style>"+content+"</style>"))...)
			return nil
		}
		scanned++
		f, o := scanFocusRingFile(relToRoot(rootDir, path), content)
		findings = append(findings, f...)
		orphans = append(orphans, o...)
		return nil
	})
	return findings, orphans, scanned, err
}

func scanFocusRingFile(relPath, content string) ([]focusRingFinding, []orphanDirective) {
	lines := strings.Split(content, "\n")
	tracker := newStyleDirectiveTracker(AllowFocusRingComment, content, lines)
	rules := parseSvelteStyleRules(content)

	// Base selectors (focus pseudo-classes stripped) whose focus rule draws an
	// indicator, for the inputs pattern: `outline: none` on the base, the ring
	// on `:focus`.
	var indicatedBases []string
	for _, r := range rules {
		if !focusRingHasIndicator(r.Decls) {
			continue
		}
		for _, part := range splitSelectorList(r.Selector) {
			if focusPseudoRE.MatchString(part) {
				indicatedBases = append(indicatedBases, stripFocusPseudos(part))
			}
		}
	}

	var out []focusRingFinding
	for _, r := range rules {
		parts := splitSelectorList(r.Selector)
		isFocusRule, mouseOnly := false, true
		for _, part := range parts {
			if focusPseudoRE.MatchString(part) {
				isFocusRule = true
			}
			if !strings.Contains(part, ":not(:focus-visible)") {
				mouseOnly = false
			}
		}
		if mouseOnly {
			continue
		}
		for _, d := range r.Decls {
			kind, flagged := focusRingClassify(d, r, parts, isFocusRule, indicatedBases)
			if !flagged || tracker.excuses(focusRingDirectiveRE, d.Line) {
				continue
			}
			out = append(out, focusRingFinding{
				File: relPath, Line: d.Line, Selector: r.Selector, Decl: d.Prop + ": " + d.Value, Kind: kind,
			})
		}
	}
	return append(out, focusRingRawAccents(relPath, rules)...), tracker.orphans(relPath)
}

// focusRingRawAccents flags the edges a focus rule paints in the raw accent.
func focusRingRawAccents(relPath string, rules []styleRule) []focusRingFinding {
	var out []focusRingFinding
	for _, r := range rules {
		if !focusPseudoRE.MatchString(r.Selector) {
			continue
		}
		for _, d := range r.Decls {
			isEdge := strings.HasPrefix(d.Prop, "outline") || strings.HasPrefix(d.Prop, "border") || d.Prop == "box-shadow"
			if isEdge && focusRingAccentRE.MatchString(d.Value) {
				out = append(out, focusRingFinding{
					File: relPath, Line: d.Line, Selector: r.Selector, Decl: d.Prop + ": " + d.Value, Kind: focusRingRawAccent,
				})
			}
		}
	}
	return out
}

// focusRingBaseIndicated reports whether a focus rule for `part` draws an
// indicator: a focus rule whose selector, focus pseudo-classes stripped, is
// `part` itself or `part` narrowed by more simple selectors
// (`.x:focus-visible:not([data-quiet])` covers `.x`).
func focusRingBaseIndicated(part string, indicatedBases []string) bool {
	for _, base := range indicatedBases {
		if base == part {
			return true
		}
		if strings.HasPrefix(base, part) && strings.ContainsRune(":[.", rune(base[len(part)])) {
			return true
		}
	}
	return false
}

func focusRingClassify(d styleDecl, r styleRule, parts []string, isFocusRule bool, indicatedBases []string) (focusRingKind, bool) {
	switch d.Prop {
	case "outline", "outline-color", "outline-style", "outline-width":
	default:
		return 0, false
	}
	if !focusRingRemoves(d) {
		return focusRingHandWritten, isFocusRule
	}
	if focusRingHasIndicator(r.Decls) {
		return 0, false
	}
	if !isFocusRule {
		replaced := true
		for _, part := range parts {
			if !focusRingBaseIndicated(part, indicatedBases) {
				replaced = false
			}
		}
		if replaced {
			return 0, false
		}
	}
	return focusRingRemovedBare, true
}

// focusRingRemoves reports an `outline` declaration that hides the outline.
func focusRingRemoves(d styleDecl) bool {
	v := strings.ToLower(d.Value)
	switch d.Prop {
	case "outline":
		return v == "none" || v == "0" || v == "0px" || strings.HasPrefix(v, "none ") || strings.HasPrefix(v, "0 ")
	case "outline-style":
		return v == "none"
	case "outline-width":
		return v == "0" || v == "0px"
	}
	return false
}

// focusRingGlows are the translucent halos that go with an edge: about 1.2:1 on
// the page, so neither is an indicator on its own.
var focusRingGlows = map[string]bool{"var(--shadow-focus)": true, "var(--shadow-focus-contrast)": true}

// focusRingHasIndicator reports a rule that draws a visible indicator: a
// `box-shadow` (other than a glow) or a `border*` declaration (other than
// `none` / `0`), or an `outline` that isn't removed.
func focusRingHasIndicator(decls []styleDecl) bool {
	for _, d := range decls {
		v := strings.ToLower(d.Value)
		switch {
		case d.Prop == "box-shadow" || strings.HasPrefix(d.Prop, "border"):
			if v != "none" && v != "0" && !focusRingGlows[v] && !strings.HasPrefix(d.Prop, "border-radius") {
				return true
			}
		case strings.HasPrefix(d.Prop, "outline") && d.Prop != "outline-offset":
			if !focusRingRemoves(d) {
				return true
			}
		}
	}
	return false
}

func stripFocusPseudos(selector string) string {
	return strings.TrimSpace(focusPseudoRE.ReplaceAllString(selector, ""))
}

func formatFocusRingFindings(findings []focusRingFinding) string {
	if len(findings) == 0 {
		return ""
	}
	sort.SliceStable(findings, func(i, j int) bool {
		if findings[i].File != findings[j].File {
			return findings[i].File < findings[j].File
		}
		return findings[i].Line < findings[j].Line
	})
	var b strings.Builder
	for _, section := range []struct {
		kind  focusRingKind
		title string
		fix   string
	}{
		{focusRingHandWritten, "Hand-written focus rings", "Drop it and use the shared ring: buttons and links get it from the global `:focus-visible` rule; anything else takes `.focus-ring` or the `--spacing-focus-ring-*` tokens."},
		{focusRingRemovedBare, "`outline: none` without a replacement indicator", "Give the element a visible indicator (a `box-shadow` or `border` change in its focus rule; a `--shadow-focus` glow alone is too faint), or opt out with the reason it needs none."},
		{focusRingRawAccent, "Focus cues in the raw accent", "Paint it in `--color-accent-ring`, the accent shaded to 3:1 on every surface. The raw accent is under 3:1 with a pale accent in light mode."},
	} {
		var rows []focusRingFinding
		for _, f := range findings {
			if f.Kind == section.kind {
				rows = append(rows, f)
			}
		}
		if len(rows) == 0 {
			continue
		}
		if b.Len() > 0 {
			b.WriteString("\n")
		}
		fmt.Fprintf(&b, "=== %s (%d) ===\n", section.title, len(rows))
		for _, f := range rows {
			fmt.Fprintf(&b, "  %s:%d  %s { %s }\n", f.File, f.Line, f.Selector, f.Decl)
		}
		b.WriteString(section.fix + "\n")
	}
	b.WriteString("Opt out with `/* allowed-focus-ring: <reason> */` on the declaration or the line above it.")
	return b.String()
}
