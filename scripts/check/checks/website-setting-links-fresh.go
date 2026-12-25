package checks

import (
	"encoding/json"
	"fmt"
)

// The setting names the website's `/go/settings/` page shows, and the generator that owns them.
const (
	settingLinksFile      = "apps/website/src/lib/setting-links.generated.json"
	settingLinksGenerator = "scripts/gen-setting-links.ts"
)

// RunWebsiteSettingLinksFresh keeps the names on the website's page for setting links equal to the
// desktop settings registry: a setting added, removed, moved, or relabeled without regenerating
// would leave the page calling a real setting unknown, or sending someone to where it used to be.
func RunWebsiteSettingLinksFresh(ctx *CheckContext) (CheckResult, error) {
	content, changed, err := regenerateFile(ctx, settingLinksGenerator, settingLinksFile)
	if err != nil {
		return CheckResult{}, err
	}
	if ctx.CI && changed {
		return CheckResult{}, fmt.Errorf(
			"%s is stale: a setting was added, removed, moved, or relabeled. Run `pnpm settings:links` from "+
				"`apps/desktop/` and commit the rewrite", settingLinksFile)
	}

	var sections map[string]map[string]any
	if err := json.Unmarshal(content, &sections); err != nil {
		return CheckResult{}, fmt.Errorf("couldn't parse %s: %w", settingLinksFile, err)
	}
	count := 0
	for _, settings := range sections {
		count += len(settings)
	}
	summary := fmt.Sprintf("%d setting names across %d %s", count, len(sections), Pluralize(len(sections), "section", "sections"))
	if changed {
		return SuccessWithChanges(summary + ", file regenerated"), nil
	}
	return Success(summary), nil
}
