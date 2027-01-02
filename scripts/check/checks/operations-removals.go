package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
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

// operationsPassThrough is a file's calls that ask nothing themselves, and the files that do, right
// before they come here.
type operationsPassThrough struct {
	Calls   map[string]int `json:"calls"`
	Callers []string       `json:"callers"`
}

// operationsRemovalsAllowlist is the on-disk shape. The files are relative to the crate's `src/`.
type operationsRemovalsAllowlist struct {
	Comment string `json:"$comment,omitempty"`
	// RefusesTakenName counts a file's renames that refuse a taken name, all of them together: none
	// can cost a file, so none needs a reason (`operationsRefusingNames`).
	RefusesTakenName map[string]int                      `json:"refusesTakenName,omitempty"`
	CallersAsk       map[string]operationsPassThrough    `json:"callersAsk,omitempty"`
	Files            map[string][]operationsRemovalGroup `json:"files"`
}

// RunOperationsRemovals fails when a shipped file of `cmdr-operations` makes a removing or renaming
// call that the list doesn't have. A green local run lowers the list to what's there.
func RunOperationsRemovals(ctx *CheckContext) (CheckResult, error) {
	calls, files, err := scanOperationsRemovals(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	bare, err := scanBareFolderRemovals(ctx.RootDir, calls)
	if err != nil {
		return CheckResult{}, err
	}
	if len(bare) > 0 {
		return CheckResult{}, fmt.Errorf("a bare folder removal, which on a Mac deletes the `._` files in a folder that holds nothing else:\n%s\n"+
			"Call `cmdr_fs::dir_read::remove_empty_dir`, which refuses a folder that holds anything. No list entry allows one (`bareFolderRemovalsAllowed`)",
			strings.Join(bare, "\n"))
	}
	allowlist, err := loadOperationsRemovalsAllowlist(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}
	counts, refusing := map[string]map[string]int{}, map[string]int{}
	inFiles := map[string]bool{}
	for _, c := range calls {
		inFiles[c.file] = true
		if c.refusesTakenName() {
			refusing[c.file]++
			continue
		}
		if counts[c.file] == nil {
			counts[c.file] = map[string]int{}
		}
		counts[c.file][c.name]++
	}
	if over := formatOperationsRemovalsOver(calls, counts, refusing, allowlist); over != "" {
		// The list stays as it is: after a file's rename, the entry to move is one of the gone ones.
		return CheckResult{}, fmt.Errorf("%s", over)
	}

	changes := shrinkOperationsRemovals(&allowlist, counts, refusing)
	if len(changes) > 0 && !ctx.CI {
		if err := writeJSONAllowlist(filepath.Join(ctx.RootDir, operationsRemovalsAllowlistRelPath), allowlist); err != nil {
			return CheckResult{}, err
		}
		reformatWithOxfmt(ctx.RootDir, operationsRemovalsAllowlistRelPath)
	}
	entries, open := allowlist.reasons()
	refused := 0
	for _, n := range refusing {
		refused += n
	}
	okMsg := fmt.Sprintf("%s %s scanned, no new delete or rename (%d %s in %d %s: %d %s a taken name, the others have %d %s, %d marked `TODO`)",
		FormatThousands(files), Pluralize(files, "file", "files"),
		len(calls), Pluralize(len(calls), "call", "calls"), len(inFiles), Pluralize(len(inFiles), "file", "files"),
		refused, Pluralize(refused, "refuses", "refuse"), entries, Pluralize(entries, "reason", "reasons"), open)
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
// empty, it would report every call as new. So is a group without a reason, a pass-through that
// doesn't lead to one, and a name in two entries of one file, since nobody could say which of them a
// removed call lowers.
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
		for _, name := range sortedKeys(list.CallersAsk[file].Calls) {
			if seen[name] {
				return list, fmt.Errorf("%s: %s has `%s` under both `files` and `callersAsk`", operationsRemovalsAllowlistRelPath, file, name)
			}
		}
	}
	for _, file := range sortedKeys(list.CallersAsk) {
		callers := list.CallersAsk[file].Callers
		if len(callers) == 0 {
			return list, fmt.Errorf("%s: %s, under `callersAsk`, names no caller", operationsRemovalsAllowlistRelPath, file)
		}
		for _, caller := range callers {
			if len(list.Files[caller]) == 0 {
				return list, fmt.Errorf("%s: %s, under `callersAsk`, names %s, which has no reason under `files`",
					operationsRemovalsAllowlistRelPath, file, caller)
			}
		}
	}
	return list, nil
}

// reasons counts the entries under `files`, and those of them marked `TODO`.
func (l operationsRemovalsAllowlist) reasons() (entries, open int) {
	for _, groups := range l.Files {
		entries += len(groups)
		for _, g := range groups {
			if strings.HasPrefix(g.Safe, "TODO") {
				open++
			}
		}
	}
	return entries, open
}

// listed is how many calls of this name the list has for the file.
func (l operationsRemovalsAllowlist) listed(file, name string) int {
	total := l.CallersAsk[file].Calls[name]
	for _, group := range l.Files[file] {
		total += group.Calls[name]
	}
	return total
}

// shrinkOperationsRemovals lowers every count to what's there and drops what's gone. Only for a run
// where nothing is over.
func shrinkOperationsRemovals(list *operationsRemovalsAllowlist, counts map[string]map[string]int, refusing map[string]int) []string {
	var changes []string
	lower := func(listed map[string]int, key string, now int, label string) {
		was := listed[key]
		if now == was && now > 0 {
			return
		}
		if listed[key] = now; now == 0 {
			delete(listed, key)
		}
		changes = append(changes, fmt.Sprintf("%s %d → %d", label, was, now))
	}
	lowerCalls := func(file string, calls map[string]int) {
		for _, name := range sortedKeys(calls) {
			lower(calls, name, counts[file][name], fmt.Sprintf("%s: `%s`", file, name))
		}
	}
	for _, file := range sortedKeys(list.RefusesTakenName) {
		lower(list.RefusesTakenName, file, refusing[file], file+": `refusesTakenName`")
	}
	for _, file := range sortedKeys(list.CallersAsk) {
		if lowerCalls(file, list.CallersAsk[file].Calls); len(list.CallersAsk[file].Calls) == 0 {
			delete(list.CallersAsk, file)
		}
	}
	for _, file := range sortedKeys(list.Files) {
		var kept []operationsRemovalGroup
		for _, group := range list.Files[file] {
			if lowerCalls(file, group.Calls); len(group.Calls) > 0 {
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
func formatOperationsRemovalsOver(calls []operationsRemoval, counts map[string]map[string]int, refusing map[string]int, list operationsRemovalsAllowlist) string {
	sites := func(sb *strings.Builder, isOne func(operationsRemoval) bool) {
		for _, c := range calls {
			if isOne(c) {
				fmt.Fprintf(sb, "\n    %s/%s:%d  %s", operationsSrcDir, c.file, c.line, c.text)
			}
		}
	}
	var unproven, uncounted strings.Builder
	for _, file := range sortedKeys(counts) {
		for _, name := range sortedKeys(counts[file]) {
			now, listed := counts[file][name], list.listed(file, name)
			if now <= listed {
				continue
			}
			fmt.Fprintf(&unproven, "\n  %s%s%s: %d `%s`, %d listed", ansiYellow, file, ansiReset, now, name, listed)
			sites(&unproven, func(c operationsRemoval) bool { return c.file == file && c.name == name })
		}
	}
	for _, file := range sortedKeys(refusing) {
		if now, listed := refusing[file], list.RefusesTakenName[file]; now > listed {
			fmt.Fprintf(&uncounted, "\n  %s%s%s: %d, %d listed", ansiYellow, file, ansiReset, now, listed)
			sites(&uncounted, func(c operationsRemoval) bool { return c.file == file && c.refusesTakenName() })
		}
	}
	var parts []string
	if unproven.Len() > 0 {
		parts = append(parts, "A delete, rename, or replace in the write engine that nobody has vouched for:"+unproven.String()+`
Ask first, right before the call, with what crates/cmdr-operations/src/removal/ has: `+"`stamp.rs`"+` (still the same file?), `+"`replace.rs`, `placeholder.rs`"+`.
Then list it in `+operationsRemovalsAllowlistRelPath+` yourself, with one line on what proves it's safe (the stamp compared, the record that Cmdr made it, the person's answer). Read the code that proves it first: a reason that isn't true is worse than none.
No proof? Then keep the file, and don't make the call. Only an entry that starts with `+"`TODO`"+` needs David's OK.`)
	}
	if uncounted.Len() > 0 {
		parts = append(parts, "More renames that refuse a taken name than counted:"+uncounted.String()+`
They can't replace a file, so they need no reason: set the file's number under `+"`refusesTakenName`"+` in `+operationsRemovalsAllowlistRelPath+`.`)
	}
	if len(parts) == 0 {
		return ""
	}
	if gone := list.filesWithNothingLeft(counts, refusing); len(gone) > 0 {
		parts = append(parts, fmt.Sprintf("Nothing is left to count in %s. If you renamed or moved it, move its entry along.", strings.Join(gone, ", ")))
	}
	return strings.Join(parts, "\n")
}

// filesWithNothingLeft lists the files with an entry and no call it could be about.
func (l operationsRemovalsAllowlist) filesWithNothingLeft(counts map[string]map[string]int, refusing map[string]int) []string {
	gone := map[string]bool{}
	for _, file := range slices.Concat(sortedKeys(l.Files), sortedKeys(l.CallersAsk)) {
		if len(counts[file]) == 0 {
			gone["`"+file+"`"] = true
		}
	}
	for file := range l.RefusesTakenName {
		if refusing[file] == 0 {
			gone["`"+file+"`"] = true
		}
	}
	return sortedKeys(gone)
}
