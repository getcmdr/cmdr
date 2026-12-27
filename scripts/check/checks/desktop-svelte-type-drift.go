package checks

import (
	"fmt"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
)

// The script's success line (`apps/desktop/scripts/check-type-drift.ts`).
var typesInSync = regexp.MustCompile(`(?m)^(\d+) types? in sync$`)

// RunTypeDrift compares the frontend's hand-written types with the wire types Rust exports. Which files
// and which exceptions: `apps/desktop/scripts/check-type-drift-lib.ts`.
func RunTypeDrift(ctx *CheckContext) (CheckResult, error) {
	cmd := exec.Command("pnpm", "check:type-drift")
	cmd.Dir = filepath.Join(ctx.RootDir, "apps", "desktop")
	output, err := RunCommand(cmd, true)
	if err != nil {
		return CheckResult{}, fmt.Errorf("type drift detected between Rust and TypeScript\n%s", indentOutput(output))
	}
	return typeDriftResult(output)
}

// typeDriftResult reads how many types a passing run compared. ❗ None is a failure: a script that found
// nothing to compare would otherwise pass forever.
func typeDriftResult(output string) (CheckResult, error) {
	match := typesInSync.FindStringSubmatch(output)
	if match == nil {
		return CheckResult{}, fmt.Errorf("the type comparison didn't say how many types it compared\n%s", indentOutput(output))
	}
	count, err := strconv.Atoi(match[1])
	if err != nil || count == 0 {
		return CheckResult{}, fmt.Errorf("the type comparison compared no types\n%s", indentOutput(output))
	}
	return Success(fmt.Sprintf("%d %s in sync", count, Pluralize(count, "type", "types"))), nil
}
