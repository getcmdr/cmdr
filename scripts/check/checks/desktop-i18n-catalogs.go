package checks

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// Exit codes mirrored from `apps/desktop/scripts/i18n-check-catalogs.ts`:
//
//   - `0`  (`catalogCheckExitClean`): all twelve checks passed.
//   - `20` (`catalogCheckExitWarn`): only warn-class findings occurred (`stale`
//     outside release, local `coverage` gaps, `coverage` `englishBranches`,
//     `termbase` drift, `mechanics` typography past baseline, `term-consistency`,
//     `dont-translate`, `quoted-labels`).
//   - `21` (`catalogCheckExitError`): at least one error-class check failed
//     (`parity`, `icu`, `platform-select`, `plural`, `aria-label`, `coverage`
//     gaps under `--ci`, `stale` under `CMDR_I18N_STALE_STRICT=1`, or a schema
//     error in `termbase`, `mechanics`, or `@key.agreesWith`).
//   - Any other non-zero exit code: abnormal script or runtime crash.
const (
	catalogCheckExitWarn  = 20
	catalogCheckExitError = 21
)

// RunDesktopI18nCatalogs runs the unified single-pass Node validator
// (`apps/desktop/scripts/i18n-check-catalogs.ts`) across all locale catalogs
// and termbase files.
func RunDesktopI18nCatalogs(ctx *CheckContext) (CheckResult, error) {
	desktopDir := filepath.Join(ctx.RootDir, "apps", "desktop")
	args := []string{"scripts/i18n-check-catalogs.ts"}
	if ctx.CI {
		args = append(args, "--ci")
	}

	cmd := exec.Command("node", args...)
	cmd.Dir = desktopDir
	output, err := RunCommand(cmd, true)
	if err == nil {
		return mapCatalogCheckOutcome(0, false, output, ctx.RootDir)
	}

	var exitErr *exec.ExitError
	if !errors.As(err, &exitErr) {
		return CheckResult{}, fmt.Errorf("couldn't run the i18n catalog checks\n%s", indentOutput(output))
	}
	return mapCatalogCheckOutcome(exitErr.ExitCode(), true, output, ctx.RootDir)
}

func mapCatalogCheckOutcome(exitCode int, exitedWithErr bool, output, rootDir string) (CheckResult, error) {
	if !exitedWithErr && exitCode == 0 {
		if summary := lastNonEmptyLine(output); summary != "" {
			return Success(summary), nil
		}
		if n := nonEnLocaleCount(rootDir); n > 0 {
			return Success(fmt.Sprintf("all 12 i18n catalog checks clean across %d %s", n, Pluralize(n, "locale", "locales"))), nil
		}
		return Success("all 12 i18n catalog checks clean (English-only: no locales to check yet)"), nil
	}

	switch exitCode {
	case catalogCheckExitWarn:
		issues := countCatalogFindingBullets(output)
		summary := lastNonEmptyLine(output)
		if summary == "" {
			summary = fmt.Sprintf("%d i18n catalog %s (warn-only)", issues, Pluralize(issues, "warning", "warnings"))
		}
		msg := fmt.Sprintf("%s:\n%s", summary, indentOutput(output))
		return CheckResult{Code: ResultWarning, Message: msg, Total: -1, Issues: issues, Changes: -1}, nil

	case catalogCheckExitError:
		summary := lastNonEmptyLine(output)
		if summary == "" {
			summary = "i18n catalog check failed"
		}
		return CheckResult{}, fmt.Errorf("%s\n%s", summary, indentOutput(output))

	default:
		return CheckResult{}, fmt.Errorf("couldn't run the i18n catalog checks (exit %d)\n%s", exitCode, indentOutput(output))
	}
}

func countCatalogFindingBullets(output string) int {
	count := 0
	for line := range strings.SplitSeq(output, "\n") {
		if strings.HasPrefix(line, "  - ") {
			count++
		}
	}
	if count == 0 {
		return 1
	}
	return count
}

// lastNonEmptyLine returns the final non-blank line of `output`, or "" when
// there isn't one. Positional, so it carries no assumption about wording.
func lastNonEmptyLine(output string) string {
	lines := strings.Split(output, "\n")
	for i := len(lines) - 1; i >= 0; i-- {
		if line := strings.TrimSpace(lines[i]); line != "" {
			return line
		}
	}
	return ""
}

// nonEnLocaleCount counts the non-`en` locale directories under `messages/`
// the way `localesToCheck` in `i18n-catalog-lib.ts` does: directories holding
// at least one `.json`, excluding `en`, `screenshots/`, and `en-XA/`.
func nonEnLocaleCount(rootDir string) int {
	messagesDir := filepath.Join(rootDir, "apps", "desktop", "src", "lib", "intl", "messages")
	entries, err := os.ReadDir(messagesDir)
	if err != nil {
		return 0
	}
	count := 0
	for _, entry := range entries {
		if !entry.IsDir() || entry.Name() == "en" || entry.Name() == "screenshots" || entry.Name() == "en-XA" {
			continue
		}
		files, err := os.ReadDir(filepath.Join(messagesDir, entry.Name()))
		if err != nil {
			continue
		}
		for _, f := range files {
			if strings.HasSuffix(f.Name(), ".json") {
				count++
				break
			}
		}
	}
	return count
}
