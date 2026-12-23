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
