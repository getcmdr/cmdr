package main

import "testing"

// TestFocusRingShadeHexMatchesTheAppsValues pins the Go mirror to what
// `accent-contrast.ts:focusRingShade` writes (`accent-contrast.test.ts` pins
// the same table), and app.css's first-paint ring to Cmdr gold's.
func TestFocusRingShadeHexMatchesTheAppsValues(t *testing.T) {
	table := loadHouseCascade(t).Table(HouseLook)
	want := map[string][2]string{
		"default":  {"#a07905", "#ffc206"},
		"blue":     {"#0875f5", "#087aff"},
		"purple":   {"#a54fa7", "#ad5faf"},
		"pink":     {"#d44489", "#f74f9f"},
		"red":      {"#da454a", "#ff5157"},
		"orange":   {"#c16615", "#f6821b"},
		"yellow":   {"#a27e01", "#ffc601"},
		"green":    {"#4a8f36", "#61bb46"},
		"graphite": {"#7c7d7d", "#8b8c8c"},
	}
	for i, mode := range snapshotModes {
		static, _ := resolveVar(table, mode, "color-accent-ring")
		if static.Hex() != want[defaultAccent.Name][i] {
			t.Errorf("app.css paints the first %s ring %s, want Cmdr gold's %s", mode, static.Hex(), want[defaultAccent.Name][i])
		}
	}
	for _, v := range AccentVariants {
		vars := withAccentOverride(table, v)
		for i, mode := range snapshotModes {
			got, _ := vars.Raw("color-accent-ring", mode)
			if got != want[v.Name][i] {
				t.Errorf("%s %s: %s, want %s", v.Name, mode, got, want[v.Name][i])
			}
		}
	}
}

// tierScopes is the order the tables below list a scope's value in.
var tierScopes = []tierScope{scopeWindow, scopePane, scopePaneTinted, scopeCursor}

// tierAccentTable is the accent each accent's App tiers mix from on the house
// look's light canvas, in tierScopes order. On the dark one it's the accent
// itself. `accent-contrast.test.ts` pins the window's.
var tierAccentTable = map[string][]string{
	"default":  {"#836304", "#8c6a04", "#7f6004", "#7b5d03"},
	"blue":     {"#0764d1", "#076be0", "#0660c9", "#0657b5"},
	"purple":   {"#98499a", "#a34ea5", "#934695", "#843f86"},
	"pink":     {"#b23972", "#be3d7a", "#ad376f", "#a13367"},
	"red":      {"#b83a3f", "#c73f44", "#b3393d", "#a33438"},
	"orange":   {"#9d5311", "#aa5a13", "#9b5211", "#944e10"},
	"yellow":   {"#806301", "#8a6b01", "#7d6100", "#7d6100"},
	"green":    {"#3c742b", "#417d2f", "#3a702a", "#386c29"},
	"graphite": {"#676868", "#6e6f6f", "#646565", "#5f5f5f"},
}

// darkTierFloorTable is each accent's App floors in the house look's dark
// mode, in tierScopes order. In light mode they're all 0%: the darkened accent
// already reads. `accent-contrast.test.ts` pins the window's.
var darkTierFloorTable = map[string][]string{
	"default":  {"0%", "0%", "0%", "0%"},
	"blue":     {"58%", "47%", "59%", "66%"},
	"purple":   {"62%", "53%", "62%", "66%"},
	"pink":     {"46%", "30%", "48%", "64%"},
	"red":      {"48%", "32%", "49%", "65%"},
	"orange":   {"0%", "0%", "12%", "59%"},
	"yellow":   {"0%", "0%", "0%", "0%"},
	"green":    {"0%", "0%", "0%", "57%"},
	"graphite": {"39%", "27%", "41%", "62%"},
}

// TestTierValuesMatchTheAppsValues pins the Go mirror to what
// `accent-contrast.ts` writes (`tierAccent`, `tierFloor`), and app.css's
// first-paint values to Cmdr gold's.
func TestTierValuesMatchTheAppsValues(t *testing.T) {
	table := loadHouseCascade(t).Table(HouseLook)
	check := func(who, accent string, vars *VarTable) {
		for _, mode := range snapshotModes {
			for i, scope := range tierScopes {
				wantFloor, wantAccent := "0%", tierAccentTable[accent][i]
				if mode == ModeDark {
					raw, _ := resolveVar(vars, mode, "color-accent")
					wantFloor, wantAccent = darkTierFloorTable[accent][i], raw.Hex()
				}
				if got, _ := vars.Raw("tier-floor-"+string(scope), mode); got != wantFloor {
					t.Errorf("%s: --tier-floor-%s (%s) is %s, want %s", who, scope, mode, got, wantFloor)
				}
				if got, _ := resolveVar(vars, mode, "color-tier-accent-"+string(scope)); got.Hex() != wantAccent {
					t.Errorf("%s: --color-tier-accent-%s (%s) is %s, want %s", who, scope, mode, got.Hex(), wantAccent)
				}
			}
		}
	}
	check("app.css", defaultAccent.Name, table)
	for _, v := range AccentVariants {
		check(v.Name, v.Name, withTierFloors(withAccentOverride(table, v)))
	}
}
