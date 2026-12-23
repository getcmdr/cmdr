package main

import (
	"fmt"
	"slices"
)

// Non-text contrast (WCAG 1.4.11): the edges and rings that carry a control's
// shape or state, held to 3:1 against the surfaces they sit on.
//
// Text pairs are the rule walker's job; nothing there measures a border or a
// focus ring, so a field edge drawn in the decorative `--color-border` (1.36:1
// on white) shipped unseen. Each scenario names the mark's token and the
// surfaces it meets, and runs in both modes, under every accent variant, and
// in each look it names. These findings stay out of the APCA text floor:
// APCA's Lc scale is for text, not a 1px edge. Marks on file-list rows, whose
// bg depends on the pane tint and the row state, live in `row_mark_states.go`.

type nonTextScenario struct {
	// Selector is the human-readable owner of the mark, for the report.
	Selector string
	// MarkVar is the token the edge or ring is painted in (without `--`).
	MarkVar string
	// Surfaces are the bg tokens the mark sits on.
	Surfaces []string
	// Gated looks are held to Threshold; Measured looks are only reported (a cue
	// kept subtle there by design). A look in neither isn't painted.
	Gated, Measured []rowContrastTier
	// Threshold is the ratio a gated look must clear; 0 means the non-text 3:1.
	Threshold float64
}

// fieldSurfaces are the backgrounds a text field sits on: the main window, a
// card or the settings pane, and a dialog panel.
var fieldSurfaces = []string{"color-bg-primary", "color-bg-secondary", "color-bg-dialog"}

// activeTabSurface is the active tab's own surface, which its accent band sits
// on (`TabBar.svelte`).
var activeTabSurface = []string{"color-bg-secondary"}

// ringSurfaces are what a focus ring meets: the field surfaces, a tertiary
// card or toolbar, and an accent-tinted row in a dialog (nonTextBackdrops),
// which a listbox's active option draws its ring inside.
var ringSurfaces = append(slices.Clone(fieldSurfaces), "color-bg-tertiary", "color-accent-subtle")

// nonTextBackdrops name what a translucent surface sits on, where that isn't
// `--color-bg-primary`.
var nonTextBackdrops = map[string]string{"color-accent-subtle": "color-bg-dialog"}

var nonTextScenarios = []nonTextScenario{
	// The keyboard focus ring in the house look (`accent-color.ts` darkens the accent per
	// accent, `focusRingShadeHex` here): the raw accent was 1.58:1 on white with Apple Yellow.
	{
		Selector: "focus ring",
		MarkVar:  "color-focus-ring",
		Surfaces: ringSurfaces,
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	{
		Selector: "focused text field's edge and ring",
		MarkVar:  "color-field-border-focus",
		Surfaces: ringSurfaces,
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	{
		Selector: ".text-field / Combobox / NumberInput edge",
		MarkVar:  "color-field-border",
		Surfaces: fieldSurfaces,
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	{
		Selector: "focus ring ink layer",
		MarkVar:  "color-focus-ink",
		Surfaces: fieldSurfaces,
		Gated:    []rowContrastTier{tierIncrease},
	},
	// A focused ToggleGroup cell that's also the active one: its fill is the accent,
	// so the ring is drawn inside it in `--color-accent-fg` (`ToggleGroup.svelte`).
	{
		Selector: "focused active ToggleGroup cell's ring",
		MarkVar:  "color-accent-fg",
		Surfaces: []string{"color-accent"},
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	// The focused pane's active-tab band: the raw accent by default (a pane-level
	// extra, measured: Apple Yellow is 1.45:1 on the tab), `--color-accent-pop`
	// under Differentiate without color, where it must clear 3:1.
	{
		Selector: "focused pane's tab accent band",
		MarkVar:  "color-tab-band",
		Surfaces: activeTabSurface,
		Gated:    []rowContrastTier{tierDifferentiate},
		Measured: []rowContrastTier{tierDefault},
	},
	// A text selection in a field (`::selection` in `app-field.css`). The page walker skips
	// pseudo-elements, so both of its pairs live here: the fill against the field it's drawn in,
	// and the field's text on top of it. Read-only fields (`--color-bg-secondary`) are measured
	// only: in dark mode, light text leaves no shade that clears both there.
	{
		Selector: "text selection fill in a field",
		MarkVar:  "color-accent-selection",
		Surfaces: []string{"color-bg-primary"},
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	{
		Selector: "text selection fill in a read-only field",
		MarkVar:  "color-accent-selection",
		Surfaces: []string{"color-bg-secondary"},
		Measured: []rowContrastTier{tierDefault},
	},
	{
		Selector:  "selected text in a field",
		MarkVar:   "color-text-on-selection",
		Surfaces:  []string{"color-accent-selection"},
		Gated:     []rowContrastTier{tierDefault, tierIncrease},
		Threshold: 4.5,
	},
	// An SMB server row's filled monitor in the Servers list (`FileIcon.svelte`,
	// `network:server-smb`): the glyph's edge carries its shape, so it clears 3:1 on the pane
	// under every accent. Rows sit on the pane's own surface; only the header row is
	// `--color-bg-secondary`.
	{
		Selector: "Servers list SMB server glyph",
		MarkVar:  "color-server-icon",
		Surfaces: []string{"color-bg-primary"},
		Gated:    []rowContrastTier{tierDefault, tierIncrease},
	},
	// The unfocused pane's band, at half the accent: faint on purpose.
	{
		Selector: "unfocused pane's tab accent band",
		MarkVar:  "color-tab-band-unfocused",
		Surfaces: activeTabSurface,
		Measured: []rowContrastTier{tierDefault},
	},
}

// AnalyzeNonTextStates evaluates every non-text scenario and returns the
// worst-case finding per (scenario, surface, mode, look), split into the gated
// ones and the measured-only ones.
func (a *Analyzer) AnalyzeNonTextStates() (gated, measured []Finding) {
	for _, sc := range nonTextScenarios {
		for _, tier := range sc.Gated {
			gated = append(gated, a.nonTextFindings(sc, tier)...)
		}
		for _, tier := range sc.Measured {
			measured = append(measured, a.nonTextFindings(sc, tier)...)
		}
	}
	return gated, measured
}

func (a *Analyzer) nonTextFindings(sc nonTextScenario, tier rowContrastTier) []Finding {
	base := tableFor(a.Vars, tier)
	var out []Finding
	for _, surface := range sc.Surfaces {
		for _, mode := range a.Modes() {
			out = append(out, a.worstNonText(base, sc, surface, mode, tier))
		}
	}
	return out
}

// worstNonText sweeps the accent variants for one (scenario, surface, mode,
// tier) and returns the lowest ratio. A token that doesn't resolve is a
// failure, not a skip: a renamed token must not turn the gate green.
func (a *Analyzer) worstNonText(base *VarTable, sc nonTextScenario, surface string, mode Mode, tier rowContrastTier) Finding {
	selector := fmt.Sprintf("%s on %s%s", sc.Selector, surface, tierTag(tier))
	threshold := sc.Threshold
	if threshold == 0 {
		threshold = 3.0
	}
	worst := Finding{File: syntheticNonTextPath(), Selector: selector, Mode: mode, Threshold: threshold, Ratio: -1}
	for _, accent := range a.Accents() {
		vars := base
		if !accent.IsDefault {
			vars = withAccentOverride(base, accent)
		}
		a.RulesEvaluated++
		bg, okBg := resolveVar(vars, mode, surface)
		mark, okMark := resolveVar(vars, mode, sc.MarkVar)
		if !okBg || !okMark {
			worst.Ratio, worst.IsPassing = 0, false
			worst.Warnings = append(worst.Warnings, fmt.Sprintf("%s: couldn't resolve --%s or --%s", selector, sc.MarkVar, surface))
			return worst
		}
		if !bg.Opaque() {
			under, named := nonTextBackdrops[surface]
			if !named {
				under = "color-bg-primary"
			}
			if backdrop, ok := resolveVar(vars, mode, under); ok {
				bg = CompositeOver(bg, backdrop)
			}
		}
		if !mark.Opaque() {
			mark = CompositeOver(mark, bg)
		}
		ratio := ContrastRatio(mark, bg)
		if worst.Ratio < 0 || ratio < worst.Ratio {
			worst.FG, worst.BG, worst.Ratio = mark, bg, ratio
			worst.AccentVariant = ""
			if !accent.IsDefault {
				worst.AccentVariant = accent.Name
			}
		}
	}
	worst.IsPassing = worst.Ratio >= worst.Threshold
	return worst
}

func syntheticNonTextPath() string {
	return "scripts/check-a11y-contrast/non_text_states.go"
}

// tagColorTokens are the Finder tag colors (`--color-tag-*`, pinned from
// `apps/desktop/src/lib/file-explorer/selection/tag-colors.ts`, whose Vitest test also holds them
// to APCA Lc 45).
var tagColorTokens = []string{
	"color-tag-grey", "color-tag-green", "color-tag-purple", "color-tag-blue",
	"color-tag-yellow", "color-tag-red", "color-tag-orange",
}

// The tag colors have two jobs in the file list: a dot (or pill) that must stand out from the pane
// (non-text, 3:1), and the fill a named tag's pill writes its name on (`--color-tag-ink`, 4.5:1). The
// pill's fill is set inline, so the rule walker never pairs it with the ink; both pairs live here.
func init() {
	for _, token := range tagColorTokens {
		nonTextScenarios = append(nonTextScenarios,
			nonTextScenario{
				Selector: "Finder tag dot / pill fill",
				MarkVar:  token,
				Surfaces: []string{"color-bg-primary"},
				Gated:    []rowContrastTier{tierDefault},
			},
			nonTextScenario{
				Selector:  "Finder tag pill text, " + token,
				MarkVar:   "color-tag-ink",
				Surfaces:  []string{token},
				Gated:     []rowContrastTier{tierDefault},
				Threshold: 4.5,
			},
		)
	}
}
