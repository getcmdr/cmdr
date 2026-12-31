package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// The write engine's list of everything that deletes, renames, or replaces (#2657). This is the code
// that can lose a person's file, and it's the code that changes most, so each call says here what
// proves it's safe. It can't tell whether a reason is true: it makes sure that somebody wrote one
// down, and that a review sees it change.

const operationsRemovalsAllowlistRelPath = "scripts/check/checks/operations-removals-allowlist.json"

// operationsRemovalGroup is some of a file's calls that one reason covers: how many of each name
// (`.rename` is a method, `rename` a function), and what proves they're safe.
type operationsRemovalGroup struct {
	Calls map[string]int `json:"calls"`
	Safe  string         `json:"safe"`
}

// operationsRemovalsAllowlist is the on-disk shape. The files are relative to the crate's `src/`.
type operationsRemovalsAllowlist struct {
	Comment string                              `json:"$comment,omitempty"`
	Files   map[string][]operationsRemovalGroup `json:"files"`
}

// RunOperationsRemovals fails when a shipped file of `cmdr-operations` makes a removing or renaming
// call that the list doesn't have. A green local run lowers the list to what's there.
func RunOperationsRemovals(ctx *CheckContext) (CheckResult, error) {
	calls, files, err := scanOperationsRemovals(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	allowlist, err := loadOperationsRemovalsAllowlist(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	counts := map[string]map[string]int{}
	for _, c := range calls {
		if counts[c.file] == nil {
			counts[c.file] = map[string]int{}
		}
		counts[c.file][c.name]++
	}
	if over := formatOperationsRemovalsOver(calls, counts, allowlist); over != "" {
		// The list stays as it is: after a file's rename, the entry to move is one of the gone ones.
		return CheckResult{}, fmt.Errorf("%s", over)
	}

	changes := shrinkOperationsRemovals(&allowlist, counts)
	if len(changes) > 0 && !ctx.CI {
		if err := writeJSONAllowlist(filepath.Join(ctx.RootDir, operationsRemovalsAllowlistRelPath), allowlist); err != nil {
			return CheckResult{}, err
		}
		reformatWithOxfmt(ctx.RootDir, operationsRemovalsAllowlistRelPath)
	}
	entries, open := 0, 0
	for _, groups := range allowlist.Files {
		entries += len(groups)
		for _, g := range groups {
			if strings.HasPrefix(g.Safe, "TODO") {
				open++
			}
		}
	}
	okMsg := fmt.Sprintf("%s %s scanned, no new delete or rename (%d %s in %d %s, %d %s, %d marked `TODO`)",
		FormatThousands(files), Pluralize(files, "file", "files"),
		len(calls), Pluralize(len(calls), "call", "calls"), len(counts), Pluralize(len(counts), "file", "files"),
		entries, Pluralize(entries, "reason", "reasons"), open)
	switch {
	case len(changes) == 0:
		return Success(okMsg), nil
	case ctx.CI:
		return Success(fmt.Sprintf("%s; %d stale %s in %s (a local run lowers them):\n  - %s", okMsg,
			len(changes), Pluralize(len(changes), "entry", "entries"), operationsRemovalsAllowlistRelPath, strings.Join(changes, "\n  - "))), nil
	}
	return SuccessWithChanges(fmt.Sprintf("%s\nLowered %s (commit it, and see that each reason still fits):\n  - %s",
		okMsg, operationsRemovalsAllowlistRelPath, strings.Join(changes, "\n  - "))), nil
}

// loadOperationsRemovalsAllowlist reads the list. A missing or broken file is an error: read as
// empty, it would report every call as new. So is a group without a reason, and a name in two groups
// of one file, since nobody could say which of them a removed call lowers.
func loadOperationsRemovalsAllowlist(rootDir string) (operationsRemovalsAllowlist, error) {
	var list operationsRemovalsAllowlist
	data, err := os.ReadFile(filepath.Join(rootDir, operationsRemovalsAllowlistRelPath))
	if err != nil {
		return list, err
	}
	if err := json.Unmarshal(data, &list); err != nil {
		return list, fmt.Errorf("%s: %w", operationsRemovalsAllowlistRelPath, err)
	}
	for _, file := range sortedKeys(list.Files) {
		seen := map[string]bool{}
		for _, group := range list.Files[file] {
			if strings.TrimSpace(group.Safe) == "" {
				return list, fmt.Errorf("%s: an entry of %s has no reason under `safe`", operationsRemovalsAllowlistRelPath, file)
			}
			for _, name := range sortedKeys(group.Calls) {
				if seen[name] {
					return list, fmt.Errorf("%s: %s has `%s` in two entries; give it one, with a reason that covers all of them",
						operationsRemovalsAllowlistRelPath, file, name)
				}
				seen[name] = true
			}
		}
	}
	return list, nil
}

// listed is how many calls of this name the list has for the file.
func (l operationsRemovalsAllowlist) listed(file, name string) int {
	total := 0
	for _, group := range l.Files[file] {
		total += group.Calls[name]
	}
	return total
}

// shrinkOperationsRemovals lowers every count to what's there and drops what's gone. Only for a run
// where nothing is over.
func shrinkOperationsRemovals(list *operationsRemovalsAllowlist, counts map[string]map[string]int) []string {
	var changes []string
	for _, file := range sortedKeys(list.Files) {
		var kept []operationsRemovalGroup
		for _, group := range list.Files[file] {
			for _, name := range sortedKeys(group.Calls) {
				was, now := group.Calls[name], counts[file][name]
				if now == was && now > 0 {
					continue
				}
				if group.Calls[name] = now; now == 0 {
					delete(group.Calls, name)
				}
				changes = append(changes, fmt.Sprintf("%s: `%s` %d → %d", file, name, was, now))
			}
			if len(group.Calls) > 0 {
				kept = append(kept, group)
			}
		}
		if list.Files[file] = kept; len(kept) == 0 {
			delete(list.Files, file)
		}
	}
	return changes
}

// formatOperationsRemovalsOver renders every call name that a file has more often than the list, with
// all its lines, since a count can't tell the new one from the old. "" when there's none.
func formatOperationsRemovalsOver(calls []operationsRemoval, counts map[string]map[string]int, list operationsRemovalsAllowlist) string {
	var sb strings.Builder
	for _, file := range sortedKeys(counts) {
		for _, name := range sortedKeys(counts[file]) {
			now, listed := counts[file][name], list.listed(file, name)
			if now <= listed {
				continue
			}
			fmt.Fprintf(&sb, "\n  %s%s%s: %d `%s`, %d listed", ansiYellow, file, ansiReset, now, name, listed)
			for _, c := range calls {
				if c.file == file && c.name == name {
					fmt.Fprintf(&sb, "\n    %s/%s:%d  %s", operationsSrcDir, c.file, c.line, c.text)
				}
			}
		}
	}
	if sb.Len() == 0 {
		return ""
	}
	msg := "A delete, rename, or replace in the write engine that nobody has vouched for:" + sb.String() + `
Ask first, right before the call, with what crates/cmdr-operations/src/removal/ has: ` + "`stamp.rs`" + ` (still the same file?), ` + "`replace.rs`, `placeholder.rs`" + `.
Then list it in ` + operationsRemovalsAllowlistRelPath + `, with one line on what proves it's safe (the stamp compared, the record that Cmdr made it, the person's answer).
A new entry or a higher number needs David's OK. No proof? Then keep the file, and don't make the call.`
	var gone []string
	for _, file := range sortedKeys(list.Files) {
		if len(counts[file]) == 0 {
			gone = append(gone, "`"+file+"`")
		}
	}
	if len(gone) > 0 {
		msg += fmt.Sprintf("\nNothing is left to count in %s. If you renamed or moved it, move its entry along, which needs no OK.", strings.Join(gone, ", "))
	}
	return msg
}
