package main

import (
	"math"
	"slices"
	"strconv"
)

// The accent shades `accent-color.ts` steps to a contrast target per accent.
// Mirrors `apps/desktop/src/lib/utils/accent-contrast.ts`; keep the two in
// sync (`TestFocusRingShadeHexMatchesTheAppsValues` pins the same values as
// its Vitest twin).

// ringTarget is WCAG 1.4.11's 3:1, a hair past it so rounding can't land under.
const ringTarget = 3.01

// ringShadeSteps is how finely the ring's shade is searched.
const ringShadeSteps = 200

// focusRingShadeHex is the accent, shaded just until it clears 3:1 on every
// surface: toward black on a light canvas, toward white on a dark one. An
// accent that already clears stays as is.
func focusRingShadeHex(accentHex string, canvas RGBA, surfaces []RGBA) string {
	accent, ok := ParseColor(accentHex)
	if !ok {
		return accentHex
	}
	end := RGBA{A: 1}
	if readableFgOn(canvas.Hex()) == "#ffffff" {
		end = RGBA{R: 255, G: 255, B: 255, A: 1}
	}
	under := luminances(surfaces)
	for step := range ringShadeSteps {
		if shade := rounded(MixSRGB(accent, end, float64(step)/ringShadeSteps)); lowestContrast(shade, under) >= ringTarget {
			return shade.Hex()
		}
	}
	return end.Hex()
}

// rounded is the 8-bit color the screen shows for c.
func rounded(c RGBA) RGBA {
	return RGBA{R: math.Round(c.R), G: math.Round(c.G), B: math.Round(c.B), A: c.A}
}

func luminances(colors []RGBA) []float64 {
	out := make([]float64, len(colors))
	for i, c := range colors {
		out[i] = RelativeLuminance(c)
	}
	return out
}

// lowestContrast is the worst WCAG ratio of c across surfaces, given as their
// luminances so a search measures each surface once.
func lowestContrast(c RGBA, surfaces []float64) float64 {
	own, lowest := RelativeLuminance(c), 21.0
	for _, l := range surfaces {
		lowest = min(lowest, (max(own, l)+0.05)/(min(own, l)+0.05))
	}
	return lowest
}

// ringSurfaceColors resolves the surfaces `accent-surfaces.ts` measures for
// the ring: the page, cards, raised fills, dialogs, and an accent-tinted row
// in a dialog.
func ringSurfaceColors(vars *VarTable, mode Mode) ([]RGBA, bool) {
	dialog, okDialog := resolveVar(vars, mode, "color-bg-dialog")
	subtle, okSubtle := resolveVar(vars, mode, "color-accent-subtle")
	if !okDialog || !okSubtle {
		return nil, false
	}
	var out []RGBA
	for _, name := range []string{"color-bg-primary", "color-bg-secondary", "color-bg-tertiary"} {
		c, ok := resolveVar(vars, mode, name)
		if !ok {
			return nil, false
		}
		out = append(out, c)
	}
	return append(out, dialog, CompositeOver(subtle, dialog)), true
}

// tierTarget is WCAG 1.4.3's 4.5:1, past it by what 8-bit rounding of a mixed
// color can take away.
const tierTarget = 4.55

// tierLcTarget is the checker's own floor for any text (`apcaFloor`), past it
// by the same rounding. It's the stricter one for a saturated accent on a dark
// canvas, where WCAG's ratio overrates what's readable.
const tierLcTarget = apcaFloor + 0.4

// readsAsText is whether c clears both tier targets on every surface.
func readsAsText(c RGBA, surfaces []RGBA, under []float64) bool {
	return lowestContrast(c, under) >= tierTarget && !slices.ContainsFunc(surfaces, func(s RGBA) bool {
		return math.Abs(APCALc(c, s)) < tierLcTarget
	})
}

// tierAccentHex is the accent the App tiers mix from: darkened on a light
// canvas (surfaces[0]) by the fewest whole percent that make it read on every
// surface, as is on a dark one, where tierFloor does the stepping.
func tierAccentHex(accentHex string, surfaces []RGBA) string {
	accent, ok := ParseColor(accentHex)
	if !ok || readableFgOn(surfaces[0].Hex()) == "#ffffff" {
		return accentHex
	}
	under := luminances(surfaces)
	for percent := range 100 {
		if shade := rounded(MixSRGB(accent, RGBA{A: 1}, float64(percent)/100)); readsAsText(shade, surfaces, under) {
			return shade.Hex()
		}
	}
	return "#000000"
}

// tierFloor is the smallest whole percentage of muted in a mix with the accent
// from which every greyer mix reads (4.5:1 and Lc 45) on every surface: where
// the App tiers stop stepping. 100 when only the plain muted text reads there.
func tierFloor(accent, muted RGBA, surfaces []RGBA) int {
	under := luminances(surfaces)
	reads := func(percent int) bool {
		c := rounded(MixSRGB(accent, muted, float64(percent)/100))
		return readsAsText(c, surfaces, under)
	}
	floor := 100
	for floor > 0 && reads(floor-1) {
		floor--
	}
	return floor
}

// tierScope is one place the App tiers are drawn, with its own floor: the
// window's surfaces, or the file list's rows by what's behind them.
type tierScope string

const (
	scopeWindow     tierScope = "window"
	scopePane       tierScope = "pane"
	scopePaneTinted tierScope = "pane-tinted"
	scopeCursor     tierScope = "cursor"
)

// rowTierScope is the scope app.css gives a row's tiers.
func rowTierScope(tint paneTintHue, variant string) tierScope {
	switch {
	case variant == "cursor-active":
		return scopeCursor
	case tint.VarName != "":
		return scopePaneTinted
	}
	return scopePane
}

// withTierFloors writes, per mode, the tier accents and floors
// `accent-color.ts` writes for the table's accent and look
// (`--color-tier-accent-*`, `--tier-floor-*`). A mode whose tokens don't
// resolve keeps app.css's first-paint values.
func withTierFloors(v *VarTable) *VarTable {
	out := v.withValues()
	for _, mode := range snapshotModes {
		bucket := out.Light
		if mode == ModeDark {
			bucket = out.Dark
		}
		accent, okAccent := resolveVar(v, mode, "color-accent")
		surfaces, ok := tierSurfaces(v, mode)
		if !ok || !okAccent {
			continue
		}
		for scope, on := range surfaces {
			mutedVar := "color-pane-text-muted"
			if scope == scopeWindow {
				mutedVar = "color-text-secondary"
			}
			if muted, ok := resolveVar(v, mode, mutedVar); ok {
				shadeHex := tierAccentHex(accent.Hex(), on)
				shade, _ := ParseColor(shadeHex)
				bucket["color-tier-accent-"+string(scope)] = shadeHex
				bucket["tier-floor-"+string(scope)] = strconv.Itoa(tierFloor(shade, muted, on)) + "%"
			}
		}
	}
	return out
}

// tierSurfaces resolves the surfaces each scope's tiers sit on, as
// `accent-surfaces.ts` measures them.
func tierSurfaces(v *VarTable, mode Mode) (map[tierScope][]RGBA, bool) {
	out := map[tierScope][]RGBA{}
	page, ok := resolveVar(v, mode, "color-bg-primary")
	if !ok {
		return nil, false
	}
	for _, bg := range sizeBackgrounds {
		c, ok := resolveVar(v, mode, bg.VarName)
		if !ok {
			return nil, false
		}
		out[scopeWindow] = append(out[scopeWindow], CompositeOver(c, page))
	}
	for _, tint := range rowPaneTints {
		for _, variant := range rowBgVariants {
			c, ok := resolveRowBg(v, mode, tint, variant, false)
			if !ok {
				return nil, false
			}
			scope := rowTierScope(tint, variant)
			out[scope] = append(out[scope], c)
		}
	}
	return out, true
}

// withTierScope points the tiers at a scope of the file list, as app.css's
// `.full-list-container` rules do (`TestTierScopesMatchAppCSS`).
func withTierScope(v *VarTable, scope tierScope) *VarTable {
	out := v.withValues()
	for name, value := range map[string]string{
		"color-tier-accent": "var(--color-tier-accent-" + string(scope) + ")",
		"tier-floor":        "var(--tier-floor-" + string(scope) + ")",
		"color-tier-muted":  "var(--color-pane-text-muted)",
	} {
		out.Light[name], out.Dark[name] = value, value
	}
	return out
}
