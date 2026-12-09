package checks

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// appPathTextExits are the app path types' text exits that `clippy.toml` bans: the second half
// of the type-level gate (docs/specs/app-path-gate.md § "Half 2: the exits"). Each is the
// value's own escaped spelling; text leaves through `wire()`.
var appPathTextExits = []string{
	"cmdr_fs::app_path::AppPath::as_str",
	"cmdr_fs::app_path::AppName::as_str",
	"cmdr_fs::app_path::AppPathBuf::into_string",
	"cmdr_fs::app_path::AppNameBuf::into_string",
	"cmdr_fs::app_path::RelativeAppPath::as_str",
}

// RunAppPathTextExitBan keeps the ban whole in every `clippy.toml`. Clippy reads the FIRST
// `clippy.toml` walking up from a package's manifest and never merges, so a crate with its own
// copy (the ones that ban their own clocks and spawns) drops the root's ban unless it repeats
// it, and a new copy would silently opt its crate out of the gate.
func RunAppPathTextExitBan(ctx *CheckContext) (CheckResult, error) {
	files, err := findClippyTomls(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	var problems []string
	for _, rel := range files {
		data, readErr := os.ReadFile(filepath.Join(ctx.RootDir, rel))
		if readErr != nil {
			return CheckResult{}, fmt.Errorf("reading %s: %w", rel, readErr)
		}
		if missing := missingTextExitBans(string(data)); len(missing) > 0 {
			problems = append(problems, fmt.Sprintf("  %s doesn't ban %s", rel, strings.Join(missing, ", ")))
		}
	}
	if len(problems) > 0 {
		return CheckResult{}, fmt.Errorf("every clippy.toml bans the app path types' text exits (copy the block from the root's):\n%s",
			strings.Join(problems, "\n"))
	}
	return Success(fmt.Sprintf("%d clippy.toml %s ban the app path text exits", len(files),
		Pluralize(len(files), "file", "files"))), nil
}

// missingTextExitBans answers the exits a `clippy.toml`'s text doesn't name in a
// `path = "…"` entry.
func missingTextExitBans(toml string) []string {
	var missing []string
	for _, exit := range appPathTextExits {
		if !strings.Contains(toml, `path = "`+exit+`"`) {
			missing = append(missing, "`"+exit+"`")
		}
	}
	return missing
}

// findClippyTomls lists the repo's Rust `clippy.toml` files: the root's and each workspace
// crate's and app's own, skipping vendored crates and build output.
func findClippyTomls(root string) ([]string, error) {
	var out []string
	err := filepath.WalkDir(root, func(path string, d os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if d.IsDir() {
			switch d.Name() {
			case "node_modules", "target", "vendor", ".git", ".claude":
				return filepath.SkipDir
			}
			return nil
		}
		if d.Name() == "clippy.toml" || d.Name() == ".clippy.toml" {
			rel, relErr := filepath.Rel(root, path)
			if relErr != nil {
				return relErr
			}
			out = append(out, filepath.ToSlash(rel))
		}
		return nil
	})
	sort.Strings(out)
	return out, err
}
