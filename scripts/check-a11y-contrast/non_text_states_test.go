package main

import "testing"

func nonTextFixture(t *testing.T, fieldBorder string) *VarTable {
	return nonTextFixtureWithBand(t, fieldBorder, "var(--color-accent-pop)")
}

// nonTextFixtureWithBand sets the focused tab band under Differentiate without
// color to dwcBand.
func nonTextFixtureWithBand(t *testing.T, fieldBorder, dwcBand string) *VarTable {
	t.Helper()
	vt := NewVarTable()
	vt.Light["color-bg-primary"] = "#ffffff"
	vt.Light["color-bg-secondary"] = "#f5f5f5"
	vt.Light["color-bg-dialog"] = "#ebebeb"
	vt.Light["color-field-border"] = fieldBorder
	vt.Dark["color-bg-primary"] = "#1e1e1e"
	vt.Dark["color-bg-secondary"] = "#2a2a2a"
	vt.Dark["color-bg-dialog"] = "#232323"
	vt.Dark["color-field-border"] = "#808080"
	vt.Light["color-accent"] = "#d4a006"
	vt.Light["color-accent-fg"] = "#1a1a1a"
	vt.Light["color-accent-pop"] = "color-mix(in oklch, var(--color-accent), black 40%)"
	vt.Dark["color-accent"] = "#ffc206"
	vt.Dark["color-accent-pop"] = "color-mix(in oklch, var(--color-accent), white 40%)"
	vt.Light["color-tab-band"] = "var(--color-accent)"
	vt.Light["color-tab-band-unfocused"] = "color-mix(in oklch, var(--color-accent), transparent 50%)"
	vt.Light["color-text-primary"] = "#1a1a1a"
	vt.Dark["color-text-primary"] = "#e8e8e8"
	vt.Light["color-text-on-selection"] = "#1a1a1a"
	vt.Dark["color-text-on-selection"] = "#e8e8e8"
	vt.Light["color-accent-selection"] = "#b08505"
	vt.Dark["color-accent-selection"] = "#836403"
	vt.Light["color-bg-tertiary"], vt.Dark["color-bg-tertiary"] = "#e8e8e8", "#333333"
	vt.Light["color-accent-subtle"] = "color-mix(in srgb, var(--color-accent), transparent 85%)"
	vt.Light["color-accent-ring"], vt.Dark["color-accent-ring"] = "#a07905", "#ffc206"
	vt.Light["color-focus-ring"] = "var(--color-accent-ring)"
	vt.Light["color-field-border-focus"] = "var(--color-accent-ring)"
	vt.Light["color-server-icon"] = "var(--color-accent-pop)"
	vt.Dark["color-server-icon"] = "var(--color-accent)"
	// The pinned Finder tag colors (`tag-colors.ts` computes them; app.css holds them).
	vt.Light["color-tag-ink"], vt.Dark["color-tag-ink"] = "#1a1a1a", "#1a1a1a"
	for token, pair := range map[string][2]string{
		"grey":   {"#949498", "#a8a8ad"},
		"green":  {"#58a64d", "#6fc463"},
		"purple": {"#b57cde", "#bd86e0"},
		"blue":   {"#5196e7", "#5ea0ee"},
		"yellow": {"#b88f0c", "#f0c54e"},
		"red":    {"#ee6862", "#ef6f6a"},
		"orange": {"#d68031", "#f09a4c"},
	} {
		vt.Light["color-tag-"+token], vt.Dark["color-tag-"+token] = pair[0], pair[1]
	}
	return withVariantCSS(t, vt, `
html.increase-contrast { --color-focus-ink: #1a1a1a; }
@media (prefers-color-scheme: dark) {
  html.increase-contrast { --color-focus-ink: #e8e8e8; }
}
html.differentiate-without-color { --color-tab-band: `+dwcBand+`; }
`)
}

// TestAnalyzeNonTextStatesFlagsARawAccentServerGlyphInLightMode: raw gold is
// under 3:1 on white, which is why light mode draws the Servers list's SMB
// glyph in `--color-accent-pop`.
func TestAnalyzeNonTextStatesFlagsARawAccentServerGlyphInLightMode(t *testing.T) {
	vt := nonTextFixture(t, "#858585")
	vt.Light["color-server-icon"] = "var(--color-accent)"
	for _, f := range failingNonText(gatedNonText(vt)) {
		if f.Mode == ModeLight && f.Selector == "Servers list SMB server glyph on color-bg-primary" {
			return
		}
	}
	t.Error("a raw-accent server glyph passed the 3:1 gate on a white pane")
}

// TestAnalyzeNonTextStatesFlagsARawAccentFocusRing is the regression anchor for
// #454: the plain accent ring was 1.58:1 on white with Apple Yellow, and 2.57:1
// on a dark raised fill with Apple Purple.
func TestAnalyzeNonTextStatesFlagsARawAccentFocusRing(t *testing.T) {
	vt := nonTextFixture(t, "#858585")
	vt.Light["color-focus-ring"], vt.Dark["color-focus-ring"] = "var(--color-accent)", "var(--color-accent)"
	worst := map[Mode]string{}
	for _, f := range failingNonText(gatedNonText(vt)) {
		if f.Selector == "focus ring on color-bg-tertiary" {
			worst[f.Mode] = f.AccentVariant
		}
	}
	if worst[ModeLight] != "yellow" || worst[ModeDark] != "purple" {
		t.Errorf("want yellow caught in light mode and purple in dark, got %v", worst)
	}
}

// TestAnalyzeNonTextStatesFlagsAPaleTagColor: Finder-style yellow (#e6b93f) is 1.9:1 on white, so a tag
// dot drawn in it fails the 3:1 gate, and the dark ink on a too-dark fill fails the pill-text gate.
func TestAnalyzeNonTextStatesFlagsAPaleTagColor(t *testing.T) {
	vt := nonTextFixture(t, "#858585")
	vt.Light["color-tag-yellow"] = "#e6b93f"
	vt.Light["color-tag-blue"] = "#1d4f91"
	var dot, text bool
	for _, f := range failingNonText(gatedNonText(vt)) {
		dot = dot || (f.Mode == ModeLight && f.Selector == "Finder tag dot / pill fill on color-bg-primary")
		text = text || (f.Mode == ModeLight && f.Selector == "Finder tag pill text, color-tag-blue on color-tag-blue")
	}
	if !dot || !text {
		t.Errorf("pale yellow gated: %v, dark blue pill text gated: %v", dot, text)
	}
}

// TestTextSelectionFillHexMatchesTheAppsValues pins the Go mirror to what
// `srgb-mix.ts:textSelectionFill` writes at runtime (its own tests hold the JS
// side to the ratios), so the gate measures the fill the app actually draws.
func TestTextSelectionFillHexMatchesTheAppsValues(t *testing.T) {
	light := struct{ field, text RGBA }{mustColor(t, "#ffffff"), mustColor(t, "#1a1a1a")}
	dark := struct{ field, text RGBA }{mustColor(t, "#1e1e1e"), mustColor(t, "#e8e8e8")}
	for _, tc := range []struct{ accent, wantLight, wantDark string }{
		{"#d4a006", "#b08505", ""},
		{"#ffc206", "", "#836403"},
		{"#087aff", "#278bff", "#0765d2"},
		{"#a54fa7", "#b874b9", "#99499c"},
		{"#ffc601", "#ad8601", "#816501"},
		{"#8b8c8c", "#8b8b8b", "#676968"},
	} {
		if tc.wantLight != "" {
			if got := textSelectionFillHex(tc.accent, light.field, light.text); got != tc.wantLight {
				t.Errorf("light %s: got %s, want %s", tc.accent, got, tc.wantLight)
			}
		}
		if tc.wantDark != "" {
			if got := textSelectionFillHex(tc.accent, dark.field, dark.text); got != tc.wantDark {
				t.Errorf("dark %s: got %s, want %s", tc.accent, got, tc.wantDark)
			}
		}
	}
}

// TestAnalyzeNonTextStatesFlagsTheTranslucentSelection is the regression anchor
// for the near-invisible text selection: the accent at 30% over the field was
// 1.16:1 on white for Apple Yellow.
func TestAnalyzeNonTextStatesFlagsTheTranslucentSelection(t *testing.T) {
	vt := nonTextFixture(t, "#858585")
	vt.Light["color-accent-selection"] = "color-mix(in oklch, var(--color-accent), transparent 70%)"
	for _, f := range failingNonText(gatedNonText(vt)) {
		if f.Mode == ModeLight && f.Selector == "text selection fill in a field on color-bg-primary" {
			return
		}
	}
	t.Error("a 30% accent selection fill passed the 3:1 gate on a white field")
}

func mustColor(t *testing.T, hex string) RGBA {
	t.Helper()
	c, ok := ParseColor(hex)
	if !ok {
		t.Fatalf("bad color %q", hex)
	}
	return c
}

// TestAnalyzeNonTextStatesGatesTheTabBandUnderDifferentiateWithoutColor: the
// focused pane's tab band only promises 3:1 under Differentiate without color,
// so a band left at the raw accent there fails, while the default look's raw
// accent band is measured, not gated.
func TestAnalyzeNonTextStatesGatesTheTabBandUnderDifferentiateWithoutColor(t *testing.T) {
	vt := nonTextFixture(t, "#858585")
	gated, measured := NewAnalyzer(vt).AnalyzeNonTextStates()
	for _, f := range failingNonText(gated) {
		t.Errorf("the accent-pop band failed: %s (%s) = %.2f:1", f.Selector, f.Mode, f.Ratio)
	}
	if len(measured) == 0 {
		t.Error("the default-look tab bands aren't measured")
	}
	vt = nonTextFixtureWithBand(t, "#858585", "var(--color-accent)")
	gated, _ = NewAnalyzer(vt).AnalyzeNonTextStates()
	if len(failingNonText(gated)) == 0 {
		t.Error("a raw-accent band passed the Differentiate without color gate")
	}
}

func gatedNonText(vt *VarTable) []Finding {
	gated, _ := NewAnalyzer(vt).AnalyzeNonTextStates()
	return gated
}

func failingNonText(findings []Finding) []Finding {
	var out []Finding
	for _, f := range findings {
		if !f.IsPassing {
			out = append(out, f)
		}
	}
	return out
}

// TestAnalyzeNonTextStatesFlagsAFaintFieldBorder is the regression anchor for
// the audit's 1.4.11 finding: text fields drew their edge in the decorative
// `--color-border` (#ddd, 1.36:1 on white), and no check measured a border at
// all. The non-text scenarios hold every field edge to 3:1 on the surfaces
// fields sit on.
func TestAnalyzeNonTextStatesFlagsAFaintFieldBorder(t *testing.T) {
	failing := failingNonText(gatedNonText(nonTextFixture(t, "#dddddd")))
	if len(failing) == 0 {
		t.Fatal("a #ddd field border passed the 3:1 non-text gate")
	}
	for _, f := range failing {
		if f.Threshold != 3.0 && f.Selector != "selected text in a field on color-accent-selection" {
			t.Errorf("non-text finding %q uses threshold %.1f, want 3.0", f.Selector, f.Threshold)
		}
	}
}

// TestAnalyzeNonTextStatesPassesTheControlBorder is the green twin: the 3:1
// control border clears every surface in both modes.
func TestAnalyzeNonTextStatesPassesTheControlBorder(t *testing.T) {
	if failing := failingNonText(gatedNonText(nonTextFixture(t, "#858585"))); len(failing) > 0 {
		for _, f := range failing {
			t.Errorf("%s (%s) = %.2f:1", f.Selector, f.Mode, f.Ratio)
		}
	}
}
