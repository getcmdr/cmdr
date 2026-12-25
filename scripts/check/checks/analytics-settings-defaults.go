package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

// The manifest the analytics dashboard resolves absent heartbeat config keys against,
// and the generator that owns it.
const (
	settingsDefaultsManifest  = "apps/analytics-dashboard/src/lib/server/settings-defaults.gen.json"
	settingsDefaultsGenerator = "scripts/gen-analytics-defaults.ts"
)

// settingsDefaultsFile is the committed manifest, as much of it as this check reads.
type settingsDefaultsFile struct {
	PromotedThrough string                    `json:"promotedThrough"`
	Versions        map[string]map[string]any `json:"versions"`
	Next            map[string]any            `json:"next"`
}

// RunAnalyticsSettingsDefaults keeps the settings-defaults manifest pinned to the settings
// registry, and keeps its version history honest.
//
// Why it's worth a check. `settings.json` persists only what a user explicitly changed, so the
// heartbeat's config shape carries deviation and never adoption. The dashboard fills the gap by
// resolving an absent key against the defaults that shipped in that install's app version, which
// works only while the manifest still describes the registry. Let it rot and nothing breaks
// loudly: every "how many people use X" number just quietly becomes wrong, including the ones
// already screenshotted into a decision.
//
// Two things are asserted:
//
//   - `next` matches the working tree. Same regenerate-and-diff shape as `native-strings-fresh`:
//     outside `--ci` the rewrite is kept so the fix is already staged, and in `--ci` the original is
//     restored and drift fails.
//   - A release never shipped defaults nobody recorded. `release.sh` promotes `next` into
//     `versions` under the new version number and stamps `promotedThrough`, whether or not the
//     release changed a default. If that step is skipped, the stamp falls behind `package.json` and
//     the installs running that release may be resolved against a predecessor's defaults.
func RunAnalyticsSettingsDefaults(ctx *CheckContext) (CheckResult, error) {
	regenerated, changed, err := regenerateFile(ctx, settingsDefaultsGenerator, settingsDefaultsManifest)
	if err != nil {
		return CheckResult{}, err
	}

	if ctx.CI && changed {
		return CheckResult{}, fmt.Errorf(
			"the settings-defaults manifest is stale: a setting was added, removed, or had its default changed "+
				"without regenerating %s. Run `node %s` from `apps/desktop/` and commit the rewrite. Until it's "+
				"regenerated, the dashboard resolves absent config keys against the wrong defaults and every "+
				"adoption number for this release is wrong",
			settingsDefaultsManifest, settingsDefaultsGenerator)
	}

	var manifest settingsDefaultsFile
	if err := json.Unmarshal(regenerated, &manifest); err != nil {
		return CheckResult{}, fmt.Errorf("couldn't parse %s: %w", settingsDefaultsManifest, err)
	}
	released, err := desktopPackageVersion(filepath.Join(ctx.RootDir, "apps", "desktop"))
	if err != nil {
		return CheckResult{}, err
	}
	if problem := unrecordedRelease(manifest, released); problem != "" {
		return CheckResult{}, fmt.Errorf("%s", problem)
	}

	summary := fmt.Sprintf("%d setting defaults across %d version %s",
		len(manifest.Next), len(manifest.Versions), Pluralize(len(manifest.Versions), "entry", "entries"))
	if changed {
		return SuccessWithChanges(summary + ", manifest regenerated"), nil
	}
	return Success(summary), nil
}

// unrecordedRelease reports the release whose defaults were never written into the manifest, or
// "" when the history is intact.
//
// The rule: `release.sh` runs `--promote` for every release, and every promote stamps
// `promotedThrough`, including one for a release that changed no default and so earned no entry. So
// the stamp must be exactly the last released version. A stamp behind it means a release skipped the
// step, and nothing vouches for what its installs resolve against. `versions` alone can't say: a
// release that changed nothing and a release nobody recorded leave it looking the same, which is why
// the stamp exists. A stamp ahead of it, or an entry newer than it, describes a version no install
// has run.
func unrecordedRelease(manifest settingsDefaultsFile, released string) string {
	if len(manifest.Versions) == 0 {
		return fmt.Sprintf("%s has no version entries at all, so the dashboard can't resolve any install's "+
			"defaults. Rebuild it with `node %s --backfill` from `apps/desktop/`",
			settingsDefaultsManifest, settingsDefaultsGenerator)
	}
	if unreleased := versionsAbove(manifest.Versions, released); len(unreleased) > 0 {
		return fmt.Sprintf("%s records %s, which %s newer than the released v%s. Entries describe SHIPPED "+
			"releases; an entry for an unreleased version would be resolved against installs that never ran it",
			settingsDefaultsManifest, strings.Join(unreleased, ", "),
			Pluralize(len(unreleased), "is", "are"), released)
	}
	if manifest.PromotedThrough == "" {
		return fmt.Sprintf("%s has no `promotedThrough` stamp, so nothing says which releases had their defaults "+
			"recorded. Run `node %s --promote %s` from `apps/desktop/` on a tree whose settings match the v%s tag",
			settingsDefaultsManifest, settingsDefaultsGenerator, released, released)
	}
	if compareVersions(manifest.PromotedThrough, released) > 0 {
		return fmt.Sprintf("%s is stamped as promoted through v%s, which is newer than the released v%s. The "+
			"stamp records SHIPPED releases, so an unreleased one would vouch for defaults no install has run",
			settingsDefaultsManifest, manifest.PromotedThrough, released)
	}
	if compareVersions(manifest.PromotedThrough, released) < 0 {
		return fmt.Sprintf("v%s shipped without its settings defaults being recorded: %s was last promoted through "+
			"v%s, so installs running v%s may be resolved against an older release's defaults. Run `node %s --promote "+
			"%s` from `apps/desktop/` on a tree whose settings match the v%s tag, which is what `scripts/release.sh` "+
			"does for a normal release",
			released, settingsDefaultsManifest, manifest.PromotedThrough, released, settingsDefaultsGenerator,
			released, released)
	}
	return ""
}

// versionsAbove lists the manifest entries newer than the last released version, sorted.
func versionsAbove(versions map[string]map[string]any, released string) []string {
	var above []string
	for version := range versions {
		if compareVersions(version, released) > 0 {
			above = append(above, "v"+version)
		}
	}
	sort.Slice(above, func(i, j int) bool { return compareVersions(above[i][1:], above[j][1:]) < 0 })
	return above
}

// desktopPackageVersion reads the last released version off the desktop `package.json`, which
// `release.sh` bumps as part of cutting a release.
func desktopPackageVersion(desktopDir string) (string, error) {
	data, err := os.ReadFile(filepath.Join(desktopDir, "package.json"))
	if err != nil {
		return "", fmt.Errorf("couldn't read apps/desktop/package.json: %w", err)
	}
	var pkg struct {
		Version string `json:"version"`
	}
	if err := json.Unmarshal(data, &pkg); err != nil {
		return "", fmt.Errorf("couldn't parse apps/desktop/package.json: %w", err)
	}
	if pkg.Version == "" {
		return "", fmt.Errorf("apps/desktop/package.json has no version field")
	}
	return pkg.Version, nil
}

// compareVersions orders `MAJOR.MINOR.PATCH` numerically. Negative when a < b.
func compareVersions(a, b string) int {
	partsA, partsB := strings.Split(a, "."), strings.Split(b, ".")
	for i := 0; i < len(partsA) || i < len(partsB); i++ {
		if diff := versionPart(partsA, i) - versionPart(partsB, i); diff != 0 {
			return diff
		}
	}
	return 0
}

func versionPart(parts []string, index int) int {
	if index >= len(parts) {
		return 0
	}
	value, err := strconv.Atoi(parts[index])
	if err != nil {
		return 0
	}
	return value
}
