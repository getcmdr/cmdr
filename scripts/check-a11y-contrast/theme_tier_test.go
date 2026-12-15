package main

import (
	"maps"
	"slices"
	"strings"
	"testing"
)

// The theme tier on the real house and sheet: the completed themes pass, a
// failing theme is caught and named, only painted modes are checked, and
// stale inputs fail before any pass runs.

func runTier(t *testing.T, themes map[string]resolvedTheme) *ThemeTierResult {
	t.Helper()
	tier, err := AnalyzeThemeTier(loadHouseCascade(t), loadAppThemeSheet(t), themes, nil)
	if err != nil {
		t.Fatal(err)
	}
	return tier
}

func gatedViolations(tier *ThemeTierResult) []Finding {
	return FilterViolations(slices.Concat(tier.Text, tier.NonText))
}

func TestEveryCompletedThemePassesTheTier(t *testing.T) {
	tier := runTier(t, mustLoadResolvedThemes(t))
	for _, f := range gatedViolations(tier) {
		t.Errorf("theme=%s %s (%s): %.2f, need %.1f", f.Theme, f.Selector, f.Mode, f.Ratio, f.Threshold)
	}
	if len(tier.Checked) != len(mustLoadResolvedThemes(t))-1 {
		t.Errorf("checked %v, want every theme but the house", tier.Checked)
	}
}

// failingTheme is the house inputs with the marked red pinned to the
// canvas, which no row can read.
func failingTheme(t *testing.T, appearance string) resolvedTheme {
	t.Helper()
	house := mustLoadResolvedThemes(t)[themeTierHouseID]
	return resolvedTheme{Appearance: appearance, Inputs: onCanvas(house, "selection-text")}
}

// onCanvas is the house inputs, anchors dropped, with key painted the
// canvas's color in every mode.
func onCanvas(house resolvedTheme, key string) ThemeInputs {
	out := make(ThemeInputs, len(house.Inputs))
	for mode, values := range withoutAnchors(house.Inputs) {
		pinned := make(map[string]string, len(values)+1)
		maps.Copy(pinned, values)
		pinned[key] = values["background"]
		out[mode] = pinned
	}
	return out
}

func TestTheTierCatchesAndNamesAFailingTheme(t *testing.T) {
	tier := runTier(t, map[string]resolvedTheme{
		themeTierHouseID:  mustLoadResolvedThemes(t)[themeTierHouseID],
		"invisible-marks": failingTheme(t, "system"),
	})
	violations := gatedViolations(tier)
	if len(violations) == 0 {
		t.Fatal("a theme whose marked red is its canvas passed")
	}
	looks := map[string]bool{}
	for _, f := range violations {
		if !strings.HasPrefix(f.Theme, "invisible-marks") {
			t.Fatalf("a finding names %q, not the theme", f.Theme)
		}
		looks[f.Theme] = true
	}
	if !looks["invisible-marks"] || !looks["invisible-marks, look=windows"] {
		t.Errorf("want findings on macOS and under the Windows look, got %v", slices.Sorted(maps.Keys(looks)))
	}
}

// A component's own rule is gated under a theme like the house look's: a
// theme whose text is its canvas can't hide behind a component pairing them.
func TestTheTierGatesComponentRules(t *testing.T) {
	house := mustLoadResolvedThemes(t)[themeTierHouseID]
	inputs := onCanvas(house, "text")
	component := ParseSvelteFile("Fixture.svelte", "<style>\n.label { color: var(--color-text-primary); background: var(--color-bg-primary); }\n</style>\n")
	tier, err := AnalyzeThemeTier(loadHouseCascade(t), loadAppThemeSheet(t), map[string]resolvedTheme{
		themeTierHouseID: house,
		"invisible-text": {Appearance: "system", Inputs: inputs},
	}, []*ParsedFile{component})
	if err != nil {
		t.Fatal(err)
	}
	for _, f := range gatedViolations(tier) {
		if f.Selector == ".label" {
			return
		}
	}
	t.Fatal("a component rule pairing a theme's text with its canvas passed the gate")
}

// The pane's muted text is a row role under themes, and only there: the
// house look's own muted text misses it today (#1872).
func TestTheMutedPaneTextIsARowRoleInEveryLook(t *testing.T) {
	house := mustLoadResolvedThemes(t)[themeTierHouseID]
	inputs := onCanvas(house, "text-muted")
	tier := runTier(t, map[string]resolvedTheme{themeTierHouseID: house, "invisible-muted": {Appearance: "system", Inputs: inputs}})
	caught := false
	for _, f := range gatedViolations(tier) {
		caught = caught || strings.Contains(f.Selector, "color-pane-text-muted")
	}
	if !caught {
		t.Error("a theme whose muted text is its canvas passed the row matrix")
	}
	// The house look is gated too (#1872): its muted text clears AA on every row bg,
	// the purple-accent cursor on a brown tint included.
	checked := false
	for _, f := range NewAnalyzer(loadHouseCascade(t).Table(HouseLook)).AnalyzeRowStates() {
		if !strings.Contains(f.Selector, "color-pane-text-muted") {
			continue
		}
		checked = true
		if !f.IsPassing {
			t.Errorf("the house muted text fails %s in %s: %.2f", f.Selector, f.Mode, f.Ratio)
		}
	}
	if !checked {
		t.Error("the house look's row matrix doesn't check the muted pane text")
	}
}

func TestAForcedAppearanceChecksItsModeOnly(t *testing.T) {
	tier := runTier(t, map[string]resolvedTheme{
		themeTierHouseID: mustLoadResolvedThemes(t)[themeTierHouseID],
		"dark-marks":     failingTheme(t, "dark"),
	})
	if want := []string{"dark-marks (dark only)"}; !slices.Equal(tier.Checked, want) {
		t.Errorf("checked %v, want %v", tier.Checked, want)
	}
	for _, f := range slices.Concat(tier.Text, tier.NonText) {
		if f.Mode != ModeDark {
			t.Fatalf("%s checked in %s, which the theme never shows", f.Selector, f.Mode)
		}
	}
}

func TestStaleHouseAnchorsFailTheInputsCheck(t *testing.T) {
	house, sheet := loadHouseCascade(t), loadAppThemeSheet(t)
	themes := mustLoadResolvedThemes(t)
	if err := checkThemeTierInputs(house, sheet, themes); err != nil {
		t.Fatalf("the committed inputs: %v", err)
	}
	stale := make(map[string]resolvedTheme, len(themes))
	maps.Copy(stale, themes)
	light := make(map[string]string)
	maps.Copy(light, themes[themeTierHouseID].Inputs[ModeLight])
	light["house-error-bg"] = "#123456ff"
	inputs := ThemeInputs{ModeLight: light, ModeDark: themes[themeTierHouseID].Inputs[ModeDark]}
	stale[themeTierHouseID] = resolvedTheme{Appearance: "system", Inputs: inputs}
	err := checkThemeTierInputs(house, sheet, stale)
	if err == nil || !strings.Contains(err.Error(), "--theme-house-error-bg in light") {
		t.Fatalf("want the stale anchor named, got %v", err)
	}
}

// A per-mode table never lends a light-only theme input to dark: a house
// anchor that holds in light but drops in dark must stay undefined there.
func TestAThemedTableKeepsEachModesInputsApart(t *testing.T) {
	themed := mustLayer(t, loadHouseCascade(t), loadAppThemeSheet(t), ThemeInputs{
		ModeLight: {"house-error-bg": "#123456ff"},
		ModeDark:  {},
	})
	if _, ok := themed.Table(HouseLook).Raw("theme-house-error-bg", ModeDark); ok {
		t.Error("dark reads the light-only input")
	}
}
