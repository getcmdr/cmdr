package main

import (
	"fmt"
	"path/filepath"
	"strings"
)

// Color tier coverage: the size tiers (`appearance.sizeColors`) and the date
// tiers (`appearance.dateColors`).
//
// The tier utility classes (`.size-bytes`, ..., `.age-fresh`, ...) are pure text
// utilities defined globally in `app.css`; they only declare `color:` and
// inherit the background of whatever container they're rendered in. The Svelte
// rule walker can't see this pairing because the global rules don't set a
// background.
//
// To plug the gap, we maintain an explicit list of every container background
// the size text actually renders against (footer, dialogs, tooltips, dropdowns,
// search results, viewer, AI toast, settings panels, error report). For each
// (tier × background × mode) we synthesize a Finding using the resolver +
// contrast math, so violations are reported in the same pipeline as the
// generic rule walker. The file list's rows, whose bg depends on the pane tint
// and the row state, are swept the way `row_state_matrix.go` does.
//
// Update this list whenever a new context starts using `<Size>` or a `size-*`
// class against a background different from the ones already listed.

// sizeBackground names a (CSS var, where-it-renders) pair. We resolve the var
// to a concrete color and report any violation with the label for context.
type sizeBackground struct {
	// VarName is the CSS custom-property name (without leading `--`).
	VarName string
	// Label is the user-facing context name used in violation output.
	Label string
}

// sizeTier names one tier class.
type sizeTier struct {
	// VarName is the size color CSS custom-property name (without `--`).
	VarName string
	// Class is the corresponding utility class name (for display).
	Class string
}

// Backgrounds where `<Size>` / `.size-*` text is rendered. Keep alphabetized
// by VarName for predictable output.
//
// Notes:
//   - `color-accent-subtle` is `ColumnList`'s cursor row, over the page.
//   - `color-bg-dialog` covers every `ModalDialog` panel (transfer, delete,
//     transfer-error), which is where most size text outside the file list sits.
//   - `color-bg-primary` covers the file list, the query dialogs' result well,
//     the viewer body, and settings pages.
//   - `color-bg-secondary` covers the SelectionInfo footer, viewer status bar,
//     search results panel, AiLocalSection rows, ErrorReportDialog body,
//     FileSystemWatchingSection sub-panel.
//   - `color-bg-tertiary` covers the VolumeBreadcrumb dropdown items, AI toast,
//     ErrorReportDialog file rows, AiLocalSection inner cards.
//   - `color-error-bg` covers the DeleteDialog danger row.
//   - `color-warning-bg` covers the TransferDialog / DeleteDialog warning rows
//     and the TransferProgressDialog warning summary.
var sizeBackgrounds = []sizeBackground{
	{"color-accent-subtle", "cursor row of a column list (search results, sync)"},
	{"color-bg-dialog", "dialog panel (transfer, delete, transfer-error)"},
	{"color-bg-primary", "page bg (file list, query results well, viewer)"},
	{"color-bg-secondary", "secondary panel (SelectionInfo, viewer footer, search, settings sub-panel)"},
	{"color-bg-tertiary", "tertiary surface (volume dropdown, AI toast, error-report file rows)"},
	{"color-error-bg", "danger row (DeleteDialog)"},
	{"color-warning-bg", "warning row (TransferDialog, DeleteDialog, transfer progress)"},
}

// Tier order matches the rainbow palette in app.css.
var sizeTiers = []sizeTier{
	{"color-size-bytes", "size-bytes"},
	{"color-size-kb", "size-kb"},
	{"color-size-mb", "size-mb"},
	{"color-size-gb", "size-gb"},
	{"color-size-tb", "size-tb"},
}

// tierFamily is one of the palettes that color text by magnitude: its tiers,
// its `data-*` palettes, and which of them are measured only.
type tierFamily struct {
	tiers    []sizeTier
	palettes []string
	// look returns the house look with one of the family's palettes set.
	look func(palette string) Look
	// ownsCursorRow: on the focused cursor row the cells keep their tier (the
	// size column) instead of taking the row's text.
	ownsCursorRow bool
	// measured palettes print their failing pairs without failing the run;
	// rowMeasured ones only on the file list's rows.
	measured, rowMeasured map[string]bool
}

var sizeFamily = tierFamily{
	tiers:    sizeTiers,
	palettes: sizePalettes,
	look: func(palette string) Look {
		l := HouseLook
		l.SizeColors = palette
		return l
	},
	ownsCursorRow: true,
	// Rainbow's hues are fixed, tuned for the page and dialogs: on a tinted
	// pane or under the focused cursor some fall under AA (3.5:1 at worst).
	rowMeasured: map[string]bool{"rainbow": true},
}

// Tier order is newest to oldest, as in app.css.
var ageTiers = []sizeTier{
	{"color-age-fresh", "age-fresh"},
	{"color-age-recent", "age-recent"},
	{"color-age-aging", "age-aging"},
	{"color-age-old", "age-old"},
}

// dateFamily is `appearance.dateColors`. A date takes the row's text under the
// focused cursor.
var dateFamily = tierFamily{
	tiers:    ageTiers,
	palettes: datePalettes,
	look: func(palette string) Look {
		l := HouseLook
		l.DateColors = palette
		return l
	},
	// Wilting's fixed hues were tuned for the page alone, so its greenish
	// yellow falls under AA on cards and tinted panes (3.3:1 at worst).
	measured: map[string]bool{"wilting": true},
}

var tierFamilies = []tierFamily{sizeFamily, dateFamily}

// appPalette is the palette that mixes the accent in, in every family: its
// mixes stop at the runtime floors (`withTierFloors`), and it sweeps the
// accents. The others don't read the accent.
const appPalette = "app"

// AnalyzeColorTiers returns the worst finding per (family × palette × tier ×
// background × mode) across the accents, on the window's surfaces (under both
// platform looks) and on the file list's rows, split into the gated ones and
// the measured-only ones. A non-house look tags the selector
// (`[size-colors=app, look=windows]`).
func (a *Analyzer) AnalyzeColorTiers() (gated, measured []Finding) {
	for _, family := range tierFamilies {
		for _, palette := range family.palettes {
			look := family.look(palette)
			g, m := a.tiersOnWindow(family, palette, look)
			gated, measured = append(gated, g...), append(measured, m...)
			look.Windows = true
			g, m = a.tiersOnWindow(family, palette, look)
			gated, measured = append(gated, g...), append(measured, m...)
			look.Windows = false
			for _, tier := range []rowContrastTier{tierDefault, tierIncrease} {
				rows := a.tiersOnRows(family, palette, look, tier)
				if family.measured[palette] || family.rowMeasured[palette] {
					measured = append(measured, rows...)
				} else {
					gated = append(gated, rows...)
				}
			}
		}
	}
	return gated, measured
}

// accentTable is one accent's var table for a palette, or a plain table named
// `default` for a palette the accent doesn't touch.
type accentTable struct {
	name string // "" for the default accent
	vars *VarTable
}

func (a *Analyzer) tierAccentTables(vars *VarTable, palette string) []accentTable {
	if palette != appPalette {
		return []accentTable{{vars: vars}}
	}
	var out []accentTable
	for _, accent := range a.Accents() {
		if accent.IsDefault {
			out = append(out, accentTable{vars: withTierFloors(vars)})
			continue
		}
		out = append(out, accentTable{accent.Name, withTierFloors(withAccentOverride(vars, accent))})
	}
	return out
}

func (a *Analyzer) tiersOnWindow(family tierFamily, palette string, look Look) (gated, measured []Finding) {
	tables := a.tierAccentTables(a.Vars.WithLook(look), palette)
	for _, bg := range sizeBackgrounds {
		for _, tier := range family.tiers {
			for _, mode := range a.Modes() {
				selector := fmt.Sprintf(".%s on --%s (%s)%s", tier.Class, bg.VarName, bg.Label, sizeLookTag(look))
				f, ok := a.worstTier(tables, selector, tier, mode, func(v *VarTable) (string, bool) {
					raw, ok := v.Raw(bg.VarName, mode)
					if !ok {
						a.Warnings = append(a.Warnings, fmt.Sprintf("color tier: undefined bg var --%s (%s)", bg.VarName, mode))
					}
					return raw, ok
				})
				switch {
				case !ok:
				case family.measured[palette]:
					measured = append(measured, f)
				default:
					gated = append(gated, f)
				}
			}
		}
	}
	return gated, measured
}

// tiersOnRows pairs the tiers with every unselected row bg of the file list.
// The None palette is left to the row matrix, whose muted role it paints
// there; so is a cursor row whose cells take the row's own text.
func (a *Analyzer) tiersOnRows(family tierFamily, palette string, look Look, contrast rowContrastTier) []Finding {
	if palette == "none" {
		return nil
	}
	look.IncreaseContrast = contrast.increase
	scoped := map[tierScope][]accentTable{}
	for _, t := range a.tierAccentTables(a.Vars.WithLook(look), palette) {
		for _, scope := range []tierScope{scopePane, scopePaneTinted, scopeCursor} {
			scoped[scope] = append(scoped[scope], accentTable{t.name, withTierScope(t.vars, scope)})
		}
	}
	var out []Finding
	for _, mode := range a.Modes() {
		for _, tint := range rowPaneTints {
			for _, variant := range rowBgVariants {
				if _, themed := resolveVar(a.Vars, mode, "color-cursor-fg"); variant == "cursor-active" && (themed || !family.ownsCursorRow) {
					continue
				}
				for _, tier := range family.tiers {
					selector := describeRowScenario(tier.Class, tint, variant, false) + sizeLookTag(look) + tierTag(contrast)
					f, ok := a.worstTier(scoped[rowTierScope(tint, variant)], selector, tier, mode, func(v *VarTable) (string, bool) {
						bg, ok := resolveRowBg(v, mode, tint, variant, false)
						return bg.Hex(), ok
					})
					if ok {
						out = append(out, f)
					}
				}
			}
		}
	}
	return out
}

// worstTier is one tier's lowest ratio across the accents. It's normal body
// text at 12–14px, so the threshold is the standard 4.5:1.
func (a *Analyzer) worstTier(tables []accentTable, selector string, tier sizeTier, mode Mode, background func(*VarTable) (string, bool)) (Finding, bool) {
	var worst Finding
	found := false
	for _, t := range tables {
		a.RulesEvaluated++
		fg, ok := t.vars.Raw(tier.VarName, mode)
		if !ok {
			a.Warnings = append(a.Warnings, fmt.Sprintf("color tier: undefined var --%s (%s)", tier.VarName, mode))
			continue
		}
		bg, ok := background(t.vars)
		if !ok {
			continue
		}
		// 0 fontPx, 400 fontWeight → 4.5:1 threshold (matches `evaluate`).
		f, _, ok := a.evaluateAt(t.vars, syntheticSizeTierPath(), 0, selector, fg, bg, 0, 400, false, mode)
		if !ok {
			continue
		}
		f.AccentVariant = t.name
		if !found || f.Ratio < worst.Ratio {
			worst, found = f, true
		}
	}
	return worst, found
}

// sizeLookTag names what sets a look apart from the house look, for the
// report line.
func sizeLookTag(look Look) string {
	var parts []string
	if look.SizeColors != HouseLook.SizeColors {
		parts = append(parts, "size-colors="+look.SizeColors)
	}
	if look.DateColors != HouseLook.DateColors {
		parts = append(parts, "date-colors="+look.DateColors)
	}
	if look.Windows {
		parts = append(parts, "look=windows")
	}
	if len(parts) == 0 {
		return ""
	}
	return " [" + strings.Join(parts, ", ") + "]"
}

// syntheticSizeTierPath is a marker path used in the Finding so the reporter
// shows where this came from. The file doesn't exist; `RelPath` falls through
// to the absolute path and we tag it with a leading marker.
func syntheticSizeTierPath() string {
	// Anchor to repo-relative for readable output.
	return filepath.Join("scripts", "check-a11y-contrast", "size_tiers.go")
}
