package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// bareOperationIDAllowlistRelPath is the per-file budget of ids still declared as bare text.
const bareOperationIDAllowlistRelPath = "scripts/check/checks/bare-operation-id-allowlist.json"

// bareIDPattern matches an operation or listing id declared as bare text: a field, a parameter,
// or a `let` named `op_id`, `operation_id`, or `listing_id` (with any prefix, such as
// `inverse_op_id`) whose type is `String`, `&str`, or an `Option` of either.
var bareIDPattern = regexp.MustCompile(
	`\b(?:\w*_)?(?:op_id|operation_id|listing_id)\s*:\s*(?:Option\s*<\s*)?(?:&\s*(?:'\w+\s+)?)?(?:str|String)\b`)

// wireItemAttribute matches an attribute that makes an item part of the wire, where an id is
// text: a serde or specta derive (an IPC struct, an event, a tool's request), or an IPC command.
var wireItemAttribute = regexp.MustCompile(
	`#\[(?:derive\([^)]*\b(?:Serialize|Deserialize|Type)\b[^)]*\)|tauri::command\b[^\]]*)\]`)

type bareOperationIDAllowlist struct {
	Comment string         `json:"$comment"`
	Files   map[string]int `json:"files"`
}

// RunBareOperationID keeps operation and listing ids typed: in production Rust, one is an
// `OperationId` or a `ListingId`, and bare text only on the wire ([bareIDSites]). The budget
// that's left is the write engine's, and it only shrinks.
func RunBareOperationID(ctx *CheckContext) (CheckResult, error) {
	roots, err := ScannerRoots(ctx.RootDir, "desktop-rust-bare-operation-id")
	if err != nil {
		return CheckResult{}, err
	}
	var sites []appPathStdBridgeSite
	scanned := 0
	for _, root := range roots {
		rootSites, rootScanned, scanErr := scanForBareIDs(ctx.RootDir, root)
		if scanErr != nil {
			return CheckResult{}, fmt.Errorf("failed to scan Rust files: %w", scanErr)
		}
		sites = append(sites, rootSites...)
		scanned += rootScanned
	}

	allowlist := loadBareOperationIDAllowlist(ctx.RootDir)
	counts := siteCounts(sites)
	staleChanges := shrinkwrapCountAllowlist(allowlist.Files, counts, "no bare ids left")
	if len(staleChanges) > 0 && !ctx.CI {
		if err := writeJSONAllowlist(filepath.Join(ctx.RootDir, bareOperationIDAllowlistRelPath), allowlist); err != nil {
			return CheckResult{}, err
		}
		reformatWithOxfmt(ctx.RootDir, bareOperationIDAllowlistRelPath)
	}
	staleMsg := formatLockPoisonStaleness(staleChanges, ctx.CI)

	if over := overBudget(sites, counts, allowlist.Files); len(over) > 0 {
		return CheckResult{}, fmt.Errorf("%s", strings.Join(appendNonEmpty([]string{fmt.Sprintf(
			"found %d bare %s in files over their budget in %s: take an `OperationId` or a `ListingId`, and wrap text "+
				"with `from_wire` where it arrives (an IPC argument, an event's field, a store row), so an id can't be "+
				"swapped with a path or another id:\n%s",
			len(over), Pluralize(len(over), "id", "ids"), bareOperationIDAllowlistRelPath, formatSites(over))}, staleMsg), "\n"))
	}

	total := budgetTotal(allowlist.Files)
	okMsg := fmt.Sprintf("%d Rust %s scanned, %d bare %s left in %d %s",
		scanned, Pluralize(scanned, "file", "files"),
		total, Pluralize(total, "id", "ids"), len(allowlist.Files), Pluralize(len(allowlist.Files), "file", "files"))
	if staleMsg != "" {
		return SuccessWithChanges(okMsg + "; " + staleMsg), nil
	}
	return Success(okMsg), nil
}

// bareIDSites returns the ids one file declares as bare text, outside test code and outside the
// wire: an item with a serde or specta derive, and an IPC command's signature (its body holds
// typed ids like any other code).
func bareIDSites(relPath, source string) []appPathStdBridgeSite {
	masked := maskRustNonCode(source)
	matches := bareIDPattern.FindAllStringIndex(masked, -1)
	if len(matches) == 0 {
		return nil
	}
	exempt := findRustTestRegions(masked)
	for _, attr := range wireItemAttribute.FindAllStringIndex(masked, -1) {
		end := endOfRustItem(masked, attr[1])
		if strings.HasPrefix(masked[attr[0]:], "#[tauri::command") {
			if body := strings.IndexByte(masked[attr[1]:end], '{'); body >= 0 {
				end = attr[1] + body
			}
		}
		exempt = append(exempt, [2]int{attr[0], end})
	}
	lines := strings.Split(source, "\n")
	lineStarts := lineStartOffsets(source)
	var sites []appPathStdBridgeSite
	for _, m := range matches {
		// `operation_id: String::new()` builds a value; it declares nothing.
		if inRegions(exempt, m[0]) || strings.HasPrefix(masked[m[1]:], "::") {
			continue
		}
		line := lineForOffset(lineStarts, m[0])
		sites = append(sites, appPathStdBridgeSite{relPath: relPath, line: line, text: strings.TrimSpace(lines[line-1])})
	}
	return sites
}

// loadBareOperationIDAllowlist reads the budget. A missing or unparsable file yields an empty
// one, so every bare id gets reported.
func loadBareOperationIDAllowlist(rootDir string) bareOperationIDAllowlist {
	var list bareOperationIDAllowlist
	if data, err := os.ReadFile(filepath.Join(rootDir, bareOperationIDAllowlistRelPath)); err == nil {
		if json.Unmarshal(data, &list) != nil {
			list = bareOperationIDAllowlist{}
		}
	}
	if list.Files == nil {
		list.Files = map[string]int{}
	}
	return list
}

// scanForBareIDs returns the bare ids of every production Rust file under srcDir.
func scanForBareIDs(rootDir, srcDir string) ([]appPathStdBridgeSite, int, error) {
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
		if isRustTestFile(relPath) || strings.Contains(relPath, "/testing/") || strings.Contains(relPath, "test_support") {
			return nil
		}
		source, readErr := corpus.ReadFile(path)
		if readErr != nil {
			return readErr
		}
		sites = append(sites, bareIDSites(relPath, source)...)
		return nil
	})
	return sites, scanned, err
}
