package main

import "math"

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
