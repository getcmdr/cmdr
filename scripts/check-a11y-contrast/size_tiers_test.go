package main

import (
	"os"
	"slices"
	"strings"
	"testing"
)

// TestColorTiersAnalyzerEmitsAllCombos guards the synthetic finding count so
// adding/removing a context or tier surfaces as a test failure (and forces a
// reviewer to confirm the intent).
func TestColorTiersAnalyzerEmitsAllCombos(t *testing.T) {
	gated, measured := NewAnalyzer(loadHouseCascade(t).Table(HouseLook)).AnalyzeColorTiers()
	findings := slices.Concat(gated, measured)

	want := 0
	for _, family := range tierFamilies {
		rows := len(rowBgVariants)
		if !family.ownsCursorRow {
			rows--
		}
		onWindow := len(family.palettes) * 2 * len(sizeBackgrounds)                        // ×2 for macOS + Windows
		onRows := (len(family.palettes) - 1) * 2 * len(rowPaneTints) * rows                // no `none`; ×2 for Increase contrast
		want += (onWindow + onRows) * len(family.tiers) * len([]Mode{ModeLight, ModeDark}) // each per mode
	}
	if len(findings) != want {
		t.Fatalf("emitted %d findings, want %d", len(findings), want)
	}
	for _, f := range findings {
		if f.FG.A == 0 || f.BG.A == 0 {
			t.Errorf("unresolved color in %s (%s): fg=%v bg=%v", f.Selector, f.Mode, f.FG, f.BG)
		}
		if f.Threshold != 4.5 {
			t.Errorf("tiers should use the 4.5 threshold (normal body text), got %.1f for %s", f.Threshold, f.Selector)
		}
	}
}

// tierViolations maps each failing gated selector, its mode in front, to its
// worst accent.
func tierViolations(t *testing.T, css string) map[string]string {
	t.Helper()
	c, err := loadCascadeFrom(t, css)
	if err != nil {
		t.Fatal(err)
	}
	gated, _ := NewAnalyzer(c.Table(HouseLook)).AnalyzeColorTiers()
	out := map[string]string{}
	for _, f := range FilterViolations(gated) {
		out[string(f.Mode)+" "+f.Selector] = f.AccentVariant
	}
	return out
}

func readAppCSS(t *testing.T) string {
	t.Helper()
	b, err := os.ReadFile("../../apps/desktop/src/app.css")
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

const (
	tbOnPage    = "light .size-tb on --color-bg-primary (page bg (file list, query results well, viewer)) [size-colors=app]"
	kbOnPage    = "light .size-kb on --color-bg-primary (page bg (file list, query results well, viewer)) [size-colors=none]"
	bytesDialog = "light .size-bytes on --color-bg-dialog (dialog panel (transfer, delete, transfer-error)) [look=windows]"
)

// TestColorTiersSweepEveryPalette: every palette is gated on the window's
// surfaces, each under both platform looks.
func TestColorTiersSweepEveryPalette(t *testing.T) {
	failing := tierViolations(t, readAppCSS(t)+
		":root[data-size-colors='none'] { --color-size-kb: #bbbbbb; }\n"+
		":root[data-look='windows'] { --color-bg-dialog: #000000; }\n")
	for _, want := range []string{kbOnPage, bytesDialog} {
		if _, ok := failing[want]; !ok {
			t.Errorf("not flagged: %s", want)
		}
	}
}

// TestColorTiersGateTheRawAccent is the regression anchor for #1865: the App
// palette's top tier was the accent itself, 1.3:1 to 1.6:1 with Apple Yellow.
func TestColorTiersGateTheRawAccent(t *testing.T) {
	if failing := tierViolations(t, readAppCSS(t)); len(failing) > 0 {
		t.Fatalf("app.css as written fails: %v", failing)
	}
	failing := tierViolations(t, readAppCSS(t)+":root[data-size-colors='app'] { --color-size-tb: var(--color-accent); }\n")
	if failing[tbOnPage] != "yellow" {
		t.Errorf("want the raw accent caught at Apple Yellow, got %v", failing)
	}
	if _, ok := failing["light .file-entry .size-tb (tint=brown, cursor-active) [size-colors=app]"]; !ok {
		t.Error("the raw accent passed on a tinted cursor row")
	}
}

// TestColorTiersGateTheRawAccentOnDates is the regression anchor for #454:
// the App palette's newest dates were the accent itself, 2.4:1 with gold.
func TestColorTiersGateTheRawAccentOnDates(t *testing.T) {
	failing := tierViolations(t, readAppCSS(t)+":root { --color-age-fresh: var(--color-accent); }\n")
	for _, want := range []string{
		"light .age-fresh on --color-bg-primary (page bg (file list, query results well, viewer))",
		"light .file-entry .age-fresh (tint=none, plain)",
	} {
		if failing[want] != "yellow" {
			t.Errorf("%s: want the raw accent caught at Apple Yellow, got %q", want, failing[want])
		}
	}
}

// TestColorTiersMissingVarWarns covers the safety path: if a background var is
// removed from app.css without updating sizeBackgrounds, we warn rather than
// silently drop the check.
func TestColorTiersMissingVarWarns(t *testing.T) {
	vars := NewVarTable()
	// Only define one bg + one tier so the rest miss.
	vars.Light["color-bg-primary"] = "#ffffff"
	vars.Light["color-size-bytes"] = "#5c805c"
	vars.Dark["color-bg-primary"] = "#1e1e1e"
	vars.Dark["color-size-bytes"] = "#a8c4a8"

	a := NewAnalyzer(vars)
	_, _ = a.AnalyzeColorTiers()
	if len(a.Warnings) == 0 {
		t.Fatalf("expected warnings for undefined size/bg vars, got none")
	}
}

// TestTierScopesMatchAppCSS holds withTierScope to the rules that scope the
// tiers in the file list: the model re-points the same two tokens at the same
// values the list's selectors do.
func TestTierScopesMatchAppCSS(t *testing.T) {
	css := readAppCSS(t)
	for selector, want := range map[string]string{
		"\n.full-list-container {":                                        "--color-tier-accent: var(--color-tier-accent-pane);\n  --tier-floor: var(--tier-floor-pane);\n  --color-tier-muted: var(--color-pane-text-muted);\n}",
		"\n.file-pane[data-pane-tint] .full-list-container {":             "--color-tier-accent: var(--color-tier-accent-pane-tinted);\n  --tier-floor: var(--tier-floor-pane-tinted);\n}",
		"\n.full-list-container.is-focused .file-entry.is-under-cursor {": "--color-tier-accent: var(--color-tier-accent-cursor);\n  --tier-floor: var(--tier-floor-cursor);\n}",
	} {
		_, body, found := strings.Cut(css, selector)
		if !found || !strings.HasPrefix(strings.TrimSpace(body), want) {
			t.Errorf("%s should hold `%s`", strings.TrimSpace(selector), want)
		}
	}
}

// loadCascadeFrom parses css as app.css, its imports from the real folder.
func loadCascadeFrom(t *testing.T, css string) (*Cascade, error) {
	t.Helper()
	p := &cascadeParser{out: &Cascade{}}
	err := p.parseFile("app.css", css, fileImporter("../../apps/desktop/src"))
	return p.out, err
}
