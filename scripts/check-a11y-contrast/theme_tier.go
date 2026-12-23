package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"os"
	"slices"
	"strings"
)

// The theme tier: every theme cmdr-theme completes (the built-ins and the
// synthetic edge themes in `builtin-themes.resolved.json`), layered over the
// house cascade through the real `app-theme.css`, runs the passes the house
// look runs (the rule walker's component pairs included), in each mode the theme paints, on macOS and under the Windows
// look. Increase contrast, Differentiate without color, and every size
// palette ride along, since each pass sweeps them itself. A built-in that
// misses AA fails the run like a house finding does; the fix goes in its TOML
// or a formula, never an exemption.
//
// The house entry isn't checked here: house parity (checkThemeTierInputs)
// proves it paints the house look, which the main run already checks.

// themeTierHouseID is the resolved file's house entry: the house inputs, house
// anchors included.
const themeTierHouseID = "house"

// builtinThemesResolved is the completed themes file, relative to this
// folder; cmdr-theme's drift tests write it.
const builtinThemesResolved = "testdata/builtin-themes.resolved.json"

// resolvedTheme is one theme of the file cmdr-theme generates.
type resolvedTheme struct {
	// Appearance is the theme's `appearance`: `light` or `dark` forces the
	// app's mode, so the other mode never shows; `system` follows the OS.
	Appearance string `json:"appearance"`
	// Inputs are the completed inputs per mode; a mode without an entry is
	// one the theme doesn't paint (the house look shows there).
	Inputs ThemeInputs `json:"inputs"`
	// Tints are, per mode, the mixes completion's contrast picks target,
	// keyed by the token that paints each (no `--`), as `#rrggbbaa`.
	Tints map[Mode]map[string]string `json:"tints"`
}

// loadResolvedThemes reads the completed themes file, keyed by theme id.
func loadResolvedThemes(path string) (map[string]resolvedTheme, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var file struct {
		Themes map[string]resolvedTheme `json:"themes"`
	}
	if err := json.Unmarshal(b, &file); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if _, ok := file.Themes[themeTierHouseID]; !ok {
		return nil, fmt.Errorf("%s has no %s theme", path, themeTierHouseID)
	}
	return file.Themes, nil
}

// paintedModes are the modes a user ever sees the theme in, light first.
func (t resolvedTheme) paintedModes() []Mode {
	var out []Mode
	for _, mode := range snapshotModes {
		if _, ok := t.Inputs[mode]; ok && (t.Appearance == "system" || t.Appearance == string(mode)) {
			out = append(out, mode)
		}
	}
	return out
}

// paintedInputs drops the inputs of a mode the theme's appearance never
// shows.
func (t resolvedTheme) paintedInputs() ThemeInputs {
	out := make(ThemeInputs)
	for _, mode := range t.paintedModes() {
		out[mode] = t.Inputs[mode]
	}
	return out
}

// setsAccent reports whether the theme carries its own accent in every mode
// it paints: then the App color has nothing to pick, and no accent sweep
// applies.
func (t resolvedTheme) setsAccent() bool {
	for _, mode := range t.paintedModes() {
		if _, ok := t.Inputs[mode][themeAccentKey]; !ok {
			return false
		}
	}
	return true
}

// modesLabel says which modes the tier checked a theme in, for its summary.
func (t resolvedTheme) modesLabel() string {
	modes := t.paintedModes()
	if len(modes) == 1 {
		return string(modes[0]) + " only"
	}
	return "light and dark"
}

// withoutAnchors drops the house anchor inputs, leaving what the formulas
// read.
func withoutAnchors(inputs ThemeInputs) ThemeInputs {
	out := make(ThemeInputs, len(inputs))
	for mode, values := range inputs {
		out[mode] = maps.Clone(values)
		maps.DeleteFunc(out[mode], func(key, _ string) bool { return strings.HasPrefix(key, houseAnchorPrefix) })
	}
	return out
}

// checkThemeTierInputs proves the completed themes still describe the sheet
// and the house the tier layers them over, so it checks what users get: the
// house entry's anchors are the ones the sheet and the house imply, and the
// house inputs through the sheet land on the house look exactly, in every
// look and mode (house parity). Either failing means a sheet or app.css change
// went unblessed.
func checkThemeTierInputs(house *Cascade, sheet *ThemeSheet, themes map[string]resolvedTheme) error {
	snap, err := BuildHouseSnapshot(house)
	if err != nil {
		return err
	}
	houseInputs := themes[themeTierHouseID].Inputs
	anchors, err := BuildHouseAnchors(house, sheet, snap, withoutAnchors(houseInputs))
	if err != nil {
		return err
	}
	if stale := staleHouseAnchors(anchors, houseInputs); len(stale) > 0 {
		return fmt.Errorf("the completed themes carry stale house anchors (%s): bless the anchors here (`CMDR_BLESS_GOLDEN=1 go test -run TestHouseAnchorsMatchTheSheetAndTheGolden .`), then cmdr-theme's generated files (`CMDR_BLESS_GOLDEN=1 cargo nextest run -p cmdr-theme`)",
			strings.Join(stale, ", "))
	}
	misses, err := houseParityMisses(house, sheet, snap, houseInputs)
	if err != nil {
		return err
	}
	if len(misses) > 0 {
		return fmt.Errorf("app-theme.css fed the house inputs misses %d %s (first look each); fix the formula or wrap it in a house anchor:\n%s",
			len(misses), plural(len(misses), "token", "tokens"), strings.Join(misses, "\n"))
	}
	return nil
}

// staleHouseAnchors names each anchor input the house entry has wrong, lacks,
// or has without an anchor behind it.
func staleHouseAnchors(anchors *HouseAnchors, houseInputs ThemeInputs) []string {
	var out []string
	for _, mode := range snapshotModes {
		inputs := houseInputs[mode]
		for _, name := range slices.Sorted(maps.Keys(anchors.Anchors)) {
			a := anchors.Anchors[name]
			if a == nil {
				continue
			}
			if half := *a.half(mode); half != nil && inputs[name] != half.Value {
				out = append(out, fmt.Sprintf("--theme-%s in %s", name, mode))
			}
		}
		for _, name := range slices.Sorted(maps.Keys(inputs)) {
			if a := anchors.Anchors[name]; strings.HasPrefix(name, houseAnchorPrefix) && (a == nil || *a.half(mode) == nil) {
				out = append(out, fmt.Sprintf("--theme-%s in %s (no anchor)", name, mode))
			}
		}
	}
	return out
}

// houseParityMisses resolves every snapshot token through the sheet fed the
// house inputs, in every look and mode, and names each token that misses the
// house value, at the first look it does.
func houseParityMisses(house *Cascade, sheet *ThemeSheet, snap *HouseSnapshot, houseInputs ThemeInputs) ([]string, error) {
	themed, err := house.WithTheme(sheet, houseInputs)
	if err != nil {
		return nil, err
	}
	tokens := slices.Sorted(maps.Keys(snap.Tokens))
	misses := map[string]string{}
	for _, l := range AllLooks() {
		table := themed.Table(l)
		for _, mode := range snapshotModes {
			r := NewResolver(table, mode)
			for _, name := range tokens {
				if _, seen := misses[name]; seen {
					continue
				}
				want, _ := snap.Value(name, l, mode)
				got, err := r.Resolve("var(--" + name + ")")
				switch {
				case err != nil:
					misses[name] = l.Key(mode) + ": " + err.Error()
				case rgbaHex(got) != want:
					misses[name] = l.Key(mode) + ": " + rgbaHex(got) + ", house " + want
				}
			}
		}
	}
	out := make([]string, 0, len(misses))
	for _, name := range slices.Sorted(maps.Keys(misses)) {
		out = append(out, "--"+name+" in "+misses[name])
	}
	return out, nil
}

// themeTierLooks are the platform looks each theme is checked under. Mica
// adds nothing: its blocks re-point only the glass, which no pass pairs.
var themeTierLooks = []Look{HouseLook, {SizeColors: HouseLook.SizeColors, DateColors: HouseLook.DateColors, Windows: true}}

// ThemeTierResult is what the theme tier found, split the way main reports
// the house look.
type ThemeTierResult struct {
	// Text are the text pairs, gated: the rule walker's component pairs and
	// the text synthesizers'.
	Text []Finding
	// NonText are the gated non-text marks; MeasuredMarks and MeasuredSizes
	// the measured-only ones.
	NonText, MeasuredMarks, MeasuredSizes []Finding
	Warnings                              []string
	// Checked names each theme with the modes it was checked in.
	Checked []string
	// Evaluated counts the pairs the passes evaluated.
	Evaluated int
}

// AnalyzeThemeTier runs every theme but the house entry through the passes,
// with files as the rule walker's input (the parsed Svelte files and
// app.css's own rules).
func AnalyzeThemeTier(house *Cascade, sheet *ThemeSheet, themes map[string]resolvedTheme, files []*ParsedFile) (*ThemeTierResult, error) {
	out := &ThemeTierResult{}
	for _, id := range slices.Sorted(maps.Keys(themes)) {
		if id == themeTierHouseID {
			continue
		}
		if err := out.analyzeTheme(house, sheet, id, themes[id], files); err != nil {
			return nil, fmt.Errorf("theme %s: %w", id, err)
		}
	}
	return out, nil
}

func (r *ThemeTierResult) analyzeTheme(house *Cascade, sheet *ThemeSheet, id string, theme resolvedTheme, files []*ParsedFile) error {
	modes := theme.paintedModes()
	if len(modes) == 0 {
		return errors.New("it paints no mode")
	}
	layered, err := house.WithTheme(sheet, theme.paintedInputs())
	if err != nil {
		return err
	}
	themed := layered.WithRuntimeAccent()
	r.Checked = append(r.Checked, fmt.Sprintf("%s (%s)", id, theme.modesLabel()))
	for _, look := range themeTierLooks {
		a := NewAnalyzer(themed.Table(look))
		a.modes = modes
		if theme.setsAccent() {
			a.accents = []AccentVariant{{Name: "theme", IsDefault: true}}
		}
		label := id
		if look.Windows {
			label += ", look=windows"
		}
		var text []Finding
		for _, pf := range files {
			text = append(text, a.AnalyzeFile(pf)...)
		}
		text = append(text, a.AnalyzeRowStates()...)
		text = append(text, a.AnalyzeDropdownStates()...)
		text = append(text, a.AnalyzeQueryDialogStates()...)
		text = append(text, a.AnalyzeToastStates()...)
		var nonText, measured []Finding
		if !look.Windows {
			// As for the house: the Windows look's field edge is WinUI's
			// hairline, with the 3:1 on its bottom stroke, which the surface
			// marks don't model.
			nonText, measured = a.AnalyzeNonTextStates()
		}
		rowMarks, measuredRowMarks := a.AnalyzeRowMarks()
		nonText = append(nonText, rowMarks...)
		measured = append(measured, measuredRowMarks...)
		var measuredSizes []Finding
		if !look.Windows {
			// The size tiers sweep the Windows look themselves.
			var sizes []Finding
			sizes, measuredSizes = a.AnalyzeColorTiers()
			text = append(text, sizes...)
		}
		r.Text = append(r.Text, tagTheme(text, label)...)
		r.NonText = append(r.NonText, tagTheme(nonText, label)...)
		r.MeasuredMarks = append(r.MeasuredMarks, tagTheme(measured, label)...)
		r.MeasuredSizes = append(r.MeasuredSizes, tagTheme(measuredSizes, label)...)
		for _, w := range a.Warnings {
			r.Warnings = append(r.Warnings, "theme="+label+": "+w)
		}
		r.Evaluated += a.RulesEvaluated
	}
	return nil
}

func tagTheme(findings []Finding, label string) []Finding {
	for i := range findings {
		findings[i].Theme = label
	}
	return findings
}
