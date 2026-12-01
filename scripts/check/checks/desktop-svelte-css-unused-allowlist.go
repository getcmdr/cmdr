package checks

import "strings"

// Allowlists for CSS classes and custom properties that static analysis cannot
// trace (runtime template strings, imperative DOM classes, palette scales).
// Add entries here with a comment explaining why they are needed.

// cssUnusedAllowedClasses lists CSS classes defined in stylesheets and applied
// dynamically at runtime.
var cssUnusedAllowedClasses = map[string]bool{
	// Size tier classes applied dynamically via triad.tierClass in FullList.svelte and SelectionInfo.svelte.
	"size-bytes": true,
	"size-kb":    true,
	"size-mb":    true,
	"size-gb":    true,
	"size-tb":    true,
	// Date age tier classes applied dynamically via tierClassForAge() in FullList, SelectionInfo,
	// RenameConflictDialog, and SearchResults.
	"age-fresh":   true,
	"age-recent":  true,
	"age-aging":   true,
	"age-old":     true,
	"age-ancient": true,
	// SettingSelect.svelte: classes used with :global() for Ark UI Select component styling.
	"custom-highlighted": true,
	"select-content":     true,
	// DualPaneExplorer.svelte: applied imperatively via classList.add during drag-and-drop.
	"folder-drop-target": true,
	// app.css: toggled on <html> by JS to opt surfaces out of translucency (WKWebView doesn't
	// honor the prefers-reduced-transparency media query, so the app drives the class itself).
	"reduce-transparency": true,
	// app.css: macOS Increase contrast, toggled on <html> by `#lib/display-accessibility`.
	"increase-contrast": true,
	// app.css: macOS Differentiate without color, toggled on <html> the same way.
	"differentiate-without-color": true,
	// app-utilities.css: macOS Show borders, toggled on <html> the same way.
	"show-borders": true,
	// Button.svelte: classes constructed dynamically via template strings (btn-{variant}, btn-{size}).
	"btn-primary":   true,
	"btn-secondary": true,
	"btn-danger":    true,
	"btn-mini":      true,
	"btn-regular":   true,
	// ProgressBar.svelte: applied dynamically via class="track {size}" template string.
	"sm": true,
	"md": true,
	// ErrorPane.svelte: icon color class applied via dynamic $derived binding (iconColorClass).
	"icon-warning": true,
	"icon-error":   true,
	// Tooltip: singleton DOM node created and managed by tooltip.ts action, not in Svelte templates.
	"cmdr-tooltip":      true,
	"cmdr-tooltip-kbd":  true,
	"cmdr-tooltip-rich": true,
	"visible":           true,
	// PathPills.svelte: hidden-pill markup is built as an HTML string and injected
	// into the singleton tooltip DOM via the tooltip action. Static analysis only sees
	// the `:global` rules in `PathPills.svelte`, not the matching markup.
	"hidden-pills": true,
	"hidden-pill":  true,
	"hidden-sep":   true,
	// ConnectionDot.svelte: connection-indicator state classes applied dynamically via
	// `smb-indicator-{state}` template string, where `state` is the ConnectionState enum value.
	"smb-indicator-direct":                  true,
	"smb-indicator-os_mount":                true,
	"smb-indicator-disconnected":            true,
	"smb-indicator-needs_sign_in":           true,
	"smb-indicator-needs_host_key_approval": true,
	"smb-indicator-saved":                   true,
	// UsbSpeedDot.svelte: USB-speed indicator tier classes applied dynamically via
	// `usb-speed-indicator-{tier}` template string, where `tier` is the UsbSpeed enum value.
	"usb-speed-indicator-low":        true,
	"usb-speed-indicator-full":       true,
	"usb-speed-indicator-high":       true,
	"usb-speed-indicator-super":      true,
	"usb-speed-indicator-super_plus": true,
	// DriveIndexBadge.svelte: freshness state color classes applied dynamically via
	// `drive-index-badge-{state}` template string, where `state` is the DriveIndexState value.
	"drive-index-badge-disabled": true,
	"drive-index-badge-scanning": true,
	"drive-index-badge-fresh":    true,
	"drive-index-badge-stale":    true,
	"drive-index-badge-failed":   true,
	// ImageIndexDriveBadge.svelte: image-index state color classes applied dynamically via
	// `image-index-drive-badge-{state}` template string, where `state` is the ImageIndexDriveState value.
	"image-index-drive-badge-off":      true,
	"image-index-drive-badge-indexing": true,
	"image-index-drive-badge-done":     true,
}

// cssUnusedAllowedVariables lists CSS custom properties defined for runtime
// composition or theming.
var cssUnusedAllowedVariables = map[string]bool{
	// Design system tokens defined for overlay stacking.
	"z-base":    true,
	"z-overlay": true,
	"z-sticky":  true,
	// Disk usage bar colors referenced via dynamic inline styles in JS.
	"color-disk-ok":      true,
	"color-disk-warning": true,
	"color-disk-danger":  true,
	// macOS accent color palette applied dynamically based on system accent.
	"color-apple-blue":     true,
	"color-apple-graphite": true,
	"color-apple-green":    true,
	"color-apple-orange":   true,
	"color-apple-pink":     true,
	"color-apple-purple":   true,
	"color-apple-red":      true,
	"color-apple-yellow":   true,
	// Volume-tint palette: 12 swatches selected at runtime by `appearance.tint{Local,Smb,Mtp}`.
	// Read via `var(--color-tint-${color})` from SettingColorSwatchPicker.svelte and
	// composed into a color-mix() expression by volume-tint.svelte.ts applied to FilePane.
	"color-tint-amber":  true,
	"color-tint-blue":   true,
	"color-tint-brown":  true,
	"color-tint-cyan":   true,
	"color-tint-green":  true,
	"color-tint-indigo": true,
	"color-tint-lime":   true,
	"color-tint-orange": true,
	"color-tint-pink":   true,
	"color-tint-purple": true,
	"color-tint-red":    true,
	"color-tint-teal":   true,
	// Pane tint mix percentages referenced from the color-mix() expression built in
	// volume-tint.svelte.ts and overridden by the prefers-contrast: more media query.
	"pane-tint-bg-pct": true,
	"pane-tint-fg-pct": true,
}

// cssUnusedAllowedVariablePrefixes lists `--color-<prefix>` families kept whole
// on purpose, where most steps stay unreferenced by design (the Tailwind color
// scale in `app-palette.css`).
var cssUnusedAllowedVariablePrefixes = []string{
	"color-red-", "color-orange-", "color-amber-", "color-yellow-", "color-lime-",
	"color-green-", "color-emerald-", "color-teal-", "color-cyan-", "color-sky-",
	"color-blue-", "color-indigo-", "color-violet-", "color-purple-", "color-fuchsia-",
	"color-pink-", "color-rose-", "color-slate-", "color-gray-", "color-zinc-",
	"color-neutral-", "color-stone-", "color-mauve-", "color-olive-", "color-mist-", "color-taupe-",
}

func isCSSUnusedAllowedVarPrefix(varName string) bool {
	for _, prefix := range cssUnusedAllowedVariablePrefixes {
		if strings.HasPrefix(varName, prefix) {
			return true
		}
	}
	return false
}

// cssUnusedAllowedUndefinedClasses lists classes used in templates that don't
// need CSS definitions (used for JS selection, third-party libs, or semantic hooks).
var cssUnusedAllowedUndefinedClasses = map[string]bool{
	// Ark UI component class passed for API purposes without custom styling.
	"slider-root": true,
}
