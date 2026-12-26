package checks

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// allowlistedLogErrorSites lists files where raw `log::error!` calls are intentional.
// Anything outside this list must use `log_error!` so the auto-dispatcher (Flow B) sees
// user-visible errors. The macro's own body (`logging/log_error.rs`) needs no entry: it
// builds its record by hand, so it carries the caller's module and line.
//
// Paths are relative to the repo root.
var allowlistedLogErrorSites = map[string]bool{
	// The tools before the app is connected: the app's way to raise an error is what's missing.
	"crates/cmdr-tools/src/from_app/mod.rs": true,
}

type logErrorSite struct {
	relPath string
	line    int
	text    string
}

// RunLogErrorMacro greps the desktop Rust crate for `log::error!` calls and fails on
// any site outside the allowlist. It also fails on stale allowlist entries: a file
// that no longer exists, or one with no `log::error!` calls left (so the entry no
// longer excuses anything). The convention is documented in
// `apps/desktop/src-tauri/src/error_reporter/CLAUDE.md` § Convention.
//
// This is the ONE Rust scanner deliberately pinned to the app tree (and `cmdr-tools`,
// whose own `log_error!` hands an error to the app) rather than derived from the
// workspace members. `log_error!` is a `macro_rules!` at the app
// crate's root, and a separate crate can't invoke a crate-root macro across the
// boundary — so pointing this check at `crates/` would turn every diagnostic
// `log::error!` there into a hard failure with no legal alternative. Crates raise
// errors as typed values the app re-raises through `log_error!` instead.
func RunLogErrorMacro(ctx *CheckContext) (CheckResult, error) {
	roots, err := ScannerRoots(ctx.RootDir, "desktop-rust-log-error-macro")
	if err != nil {
		return CheckResult{}, err
	}

	var violations []logErrorSite
	var stale []string
	scanned := 0
	for _, root := range roots {
		rootViolations, rootStale, rootScanned, scanErr := scanForRawLogError(ctx.RootDir, root)
		if scanErr != nil {
			return CheckResult{}, fmt.Errorf("failed to scan Rust files: %w", scanErr)
		}
		violations = append(violations, rootViolations...)
		stale = append(stale, rootStale...)
		scanned += rootScanned
	}

	var parts []string
	if len(violations) > 0 {
		sort.Slice(violations, func(i, j int) bool {
			if violations[i].relPath == violations[j].relPath {
				return violations[i].line < violations[j].line
			}
			return violations[i].relPath < violations[j].relPath
		})
		var sb strings.Builder
		for _, v := range violations {
			sb.WriteString(fmt.Sprintf("  %s:%d: %s\n", v.relPath, v.line, v.text))
		}
		parts = append(parts, fmt.Sprintf(
			"found %d raw `log::error!` %s outside the allowlist (use `crate::log_error!` instead; see error_reporter/CLAUDE.md):\n%s",
			len(violations), Pluralize(len(violations), "site", "sites"), strings.TrimRight(sb.String(), "\n"),
		))
	}
	if len(stale) > 0 {
		parts = append(parts, fmt.Sprintf(
			"%d stale `allowlistedLogErrorSites` %s — remove from desktop-rust-log-error-macro.go:\n  %s",
			len(stale), Pluralize(len(stale), "entry", "entries"), strings.Join(stale, "\n  "),
		))
	}
	if len(parts) > 0 {
		return CheckResult{}, fmt.Errorf("%s", strings.Join(parts, "\n"))
	}

	return Success(fmt.Sprintf(
		"%d Rust %s scanned, no raw `log::error!` outside the allowlist",
		scanned, Pluralize(scanned, "file", "files"),
	)), nil
}

// scanForRawLogError walks the given source dir and returns every `log::error!` call
// site that isn't in the allowlist, plus stale allowlist entries (file gone, or no
// `log::error!` calls left). Returns the count of files scanned for reporting.
func scanForRawLogError(rootDir, srcDir string) ([]logErrorSite, []string, int, error) {
	var violations []logErrorSite
	allowlistHits := make(map[string]int, len(allowlistedLogErrorSites))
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
		allowlisted := allowlistedLogErrorSites[relPath]
		if allowlisted {
			// Still scan it: zero hits means the entry no longer excuses
			// anything and should go.
			allowlistHits[relPath] = 0
		}

		lines, readErr := corpus.Lines(path)
		if readErr != nil {
			return readErr
		}

		for lineIdx, line := range lines {
			lineNum := lineIdx + 1
			if !strings.Contains(line, "log::error!") {
				continue
			}
			// Skip lines that are clearly comments: `///`, `//`, `//!`.
			trimmed := strings.TrimLeft(line, " \t")
			if strings.HasPrefix(trimmed, "//") {
				continue
			}
			if allowlisted {
				allowlistHits[relPath]++
				continue
			}
			violations = append(violations, logErrorSite{
				relPath: relPath,
				line:    lineNum,
				text:    strings.TrimSpace(line),
			})
		}
		return nil
	})
	if err != nil {
		return nil, nil, 0, err
	}

	return violations, staleLogErrorEntries(relToRoot(rootDir, srcDir), allowlistHits), scanned, nil
}

// staleLogErrorEntries reports the allowlist entries under srcRel that excuse nothing anymore.
func staleLogErrorEntries(srcRel string, hitsOf map[string]int) []string {
	var stale []string
	for path := range allowlistedLogErrorSites {
		// Another tree's entry is that tree's scan to judge.
		if !strings.HasPrefix(path, srcRel+"/") {
			continue
		}
		hits, visited := hitsOf[path]
		switch {
		case !visited:
			stale = append(stale, fmt.Sprintf("%s (file no longer exists)", path))
		case hits == 0:
			stale = append(stale, fmt.Sprintf("%s (no `log::error!` calls left)", path))
		}
	}
	sort.Strings(stale)
	return stale
}
