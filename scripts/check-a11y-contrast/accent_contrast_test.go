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

// tierFloorTable is each accent's App floors in the house look, by mode, in
// tierScopes order. `accent-contrast.test.ts` pins the same table.
var tierFloorTable = map[string]map[Mode][]string{
	"default":  {ModeLight: {"97%", "70%", "84%", "89%"}, ModeDark: {"0%", "0%", "0%", "0%"}},
	"blue":     {ModeLight: {"83%", "33%", "57%", "90%"}, ModeDark: {"58%", "47%", "59%", "66%"}},
	"purple":   {ModeLight: {"65%", "2%", "41%", "91%"}, ModeDark: {"62%", "53%", "62%", "66%"}},
	"pink":     {ModeLight: {"91%", "50%", "71%", "89%"}, ModeDark: {"46%", "30%", "48%", "64%"}},
	"red":      {ModeLight: {"91%", "50%", "70%", "89%"}, ModeDark: {"48%", "32%", "49%", "65%"}},
	"orange":   {ModeLight: {"95%", "65%", "81%", "89%"}, ModeDark: {"0%", "0%", "12%", "59%"}},
	"yellow":   {ModeLight: {"98%", "80%", "89%", "88%"}, ModeDark: {"0%", "0%", "0%", "0%"}},
	"green":    {ModeLight: {"98%", "70%", "84%", "89%"}, ModeDark: {"0%", "0%", "0%", "57%"}},
	"graphite": {ModeLight: {"96%", "57%", "76%", "88%"}, ModeDark: {"39%", "27%", "41%", "62%"}},
}

// TestTierFloorsMatchTheAppsValues pins the Go mirror to what
// `accent-contrast.ts:tierFloor` writes, and app.css's first-paint floors to
// Cmdr gold's.
func TestTierFloorsMatchTheAppsValues(t *testing.T) {
	table := loadHouseCascade(t).Table(HouseLook)
	scopes := []tierScope{scopeWindow, scopePane, scopePaneTinted, scopeCursor}
	check := func(who string, vars *VarTable, want map[Mode][]string) {
		for _, mode := range snapshotModes {
			for i, scope := range scopes {
				if got, _ := vars.Raw("tier-floor-"+string(scope), mode); got != want[mode][i] {
					t.Errorf("%s: --tier-floor-%s (%s) is %s, want %s", who, scope, mode, got, want[mode][i])
				}
			}
		}
	}
	check("app.css", table, tierFloorTable[defaultAccent.Name])
	for _, v := range AccentVariants {
		check(v.Name, withTierFloors(withAccentOverride(table, v)), tierFloorTable[v.Name])
	}
}
