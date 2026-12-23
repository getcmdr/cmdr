package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// appPathNativeCrossingAllowlistRelPath is the per-file budget of native crossings.
const appPathNativeCrossingAllowlistRelPath = "scripts/check/checks/app-path-native-crossing-allowlist.json"

// appPathNativeCrossingPattern matches a call of a native door, the places an app path crosses
// to or from the OS: `.to_native(`, `.to_native_plain(`, `.to_native_reported(`, `.to_native_row(`, `.native_if_any(`,
// and `from_native(` / `from_native_row(` (as `AppPathBuf::from_native(`, any other path-qualified
// call, or a bare call after a `use`). `from_native_os`, `from_native_units`, `from_native_text`,
// and `from_native_unicode` are other doors and don't match.
var appPathNativeCrossingPattern = gateRegexp(regexp.MustCompile(
	`\.(to_native|to_native_plain|to_native_reported|to_native_row|native_if_any)\s*\(|\bfrom_native(_row)?\s*\(`))

// appPathNativeFnDefinition tells a door's own definition from a call.
var appPathNativeFnDefinition = regexp.MustCompile(`\bfn\s+$`)

type appPathNativeCrossingAllowlist struct {
	Comment string         `json:"$comment"`
	Files   map[string]int `json:"files"`
}

// RunAppPathNativeCrossing counts, per production Rust file, the calls of the app path's
// native doors, against a budget that only shrinks (`crates/cmdr-fs/DETAILS.md` § "App paths").
// The app path crosses to the OS only at named doors, so a new crossing is a reviewed decision.
func RunAppPathNativeCrossing(ctx *CheckContext) (CheckResult, error) {
	roots, err := ScannerRoots(ctx.RootDir, "desktop-rust-app-path-native-crossing")
	if err != nil {
		return CheckResult{}, err
	}
	var sites []appPathStdBridgeSite
	scanned := 0
	for _, root := range roots {
		rootSites, rootScanned, scanErr := scanForAppPathNativeCrossings(ctx.RootDir, root)
		if scanErr != nil {
			return CheckResult{}, fmt.Errorf("failed to scan Rust files: %w", scanErr)
		}
		sites = append(sites, rootSites...)
		scanned += rootScanned
	}

	allowlist := loadAppPathNativeCrossingAllowlist(ctx.RootDir)
	counts := siteCounts(sites)
	staleChanges := shrinkwrapCountAllowlist(allowlist.Files, counts, "no native crossings left")
	if len(staleChanges) > 0 && !ctx.CI {
		if err := writeJSONAllowlist(filepath.Join(ctx.RootDir, appPathNativeCrossingAllowlistRelPath), allowlist); err != nil {
			return CheckResult{}, err
		}
		reformatWithOxfmt(ctx.RootDir, appPathNativeCrossingAllowlistRelPath)
	}
	staleMsg := formatLockPoisonStaleness(staleChanges, ctx.CI)

	if over := overBudget(sites, counts, allowlist.Files); len(over) > 0 {
		return CheckResult{}, fmt.Errorf("%s", strings.Join(appendNonEmpty([]string{fmt.Sprintf(
			"found %d native %s in files over their budget in %s: the app path crosses to the OS only at named doors, "+
				"so cross at an existing door (a function that already crosses), or get David's OK for a new one "+
				"(scripts/check/checks/DETAILS.md § \"Allowlist consent\"; crates/cmdr-fs/DETAILS.md § \"App paths\"):\n%s",
			len(over), Pluralize(len(over), "crossing", "crossings"), appPathNativeCrossingAllowlistRelPath, formatSites(over))}, staleMsg), "\n"))
	}

	total := budgetTotal(allowlist.Files)
	okMsg := fmt.Sprintf("%d Rust %s scanned, %d native %s in %d %s",
		scanned, Pluralize(scanned, "file", "files"),
		total, Pluralize(total, "crossing", "crossings"), len(allowlist.Files), Pluralize(len(allowlist.Files), "file", "files"))
	if staleMsg != "" {
		return SuccessWithChanges(okMsg + "; " + staleMsg), nil
	}
	return Success(okMsg), nil
}

// appPathNativeCrossingCount counts the native-door calls on one line, a definition excepted.
func appPathNativeCrossingCount(line string) int {
	n := 0
	for _, m := range appPathNativeCrossingPattern.FindAllStringSubmatchIndex(line, -1) {
		if appPathNativeFnDefinition.MatchString(line[:m[0]]) {
			continue
		}
		n++
	}
	return n
}

// loadAppPathNativeCrossingAllowlist reads the budget. A missing or unparsable file yields an
// empty one, so every crossing gets reported.
func loadAppPathNativeCrossingAllowlist(rootDir string) appPathNativeCrossingAllowlist {
	var list appPathNativeCrossingAllowlist
	if data, err := os.ReadFile(filepath.Join(rootDir, appPathNativeCrossingAllowlistRelPath)); err == nil {
		if json.Unmarshal(data, &list) != nil {
			list = appPathNativeCrossingAllowlist{}
		}
	}
	if list.Files == nil {
		list.Files = map[string]int{}
	}
	return list
}

// scanForAppPathNativeCrossings returns, under srcDir and outside the app-path module (where
// the doors are defined) and test code, one site per native-door call.
func scanForAppPathNativeCrossings(rootDir, srcDir string) ([]appPathStdBridgeSite, int, error) {
	var sites []appPathStdBridgeSite
	scanned := 0
	err := corpus.WalkDir(srcDir, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() || !strings.HasSuffix(d.Name(), ".rs") {
			return nil
		}
		scanned++
		relPath, relErr := filepath.Rel(rootDir, path)
		if relErr != nil {
			relPath = path
		}
		relPath = filepath.ToSlash(relPath)
		if strings.HasPrefix(relPath, appPathModuleDir) ||
			isRustTestFile(relPath) || strings.Contains(relPath, "/testing/") || strings.Contains(relPath, "test_support") {
			return nil
		}
		lines, readErr := corpus.Lines(path)
		if readErr != nil {
			return readErr
		}
		for idx, line := range lines {
			if strings.HasPrefix(strings.TrimLeft(line, " \t"), "//") {
				continue
			}
			for range appPathNativeCrossingCount(line) {
				sites = append(sites, appPathStdBridgeSite{relPath: relPath, line: idx + 1, text: strings.TrimSpace(line)})
			}
		}
		return nil
	})
	return sites, scanned, err
}
