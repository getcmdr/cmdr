package checks

import (
	"fmt"
	"os"
	"regexp"
	"sort"
	"strings"
)

// The guard that keeps new leaks out of the temp folder: a test lane lists it before and
// after a passing run, and warns about what the tests left there. Nothing is deleted here;
// `tmp-sweep.go` collects old leftovers by name.
//
// Only where the job has the machine to itself: there, whatever appeared is this run's. On a
// laptop, a second worktree's live fixtures look exactly like a leak, and so do another job's
// on the M1, whose CI slots run as one user with one temp folder. So the macOS-only tests are
// judged on GitHub's own Macs: the nightly, the release gate, and any land run sent there.
//
// A warning, not a failure: a test's background thread can lose a race with its folder's
// removal and put it back, and that's no reason to hold up a landing.

// testLeftoverName matches what tests name their scratch: `cmdr-…`, and `cmdr_…` (`TestDir`).
// ❌ Not a bare `tempfile::tempdir()` (`.tmp…`): one or two in 20,000 tests lose the race above
// (measured on Linux, 2026-12-23), so most runs would warn and nobody would read it.
var testLeftoverName = regexp.MustCompile(`^cmdr[-_]`)

// keptOnPurpose matches what the check runner itself writes there while a test lane runs.
var keptOnPurpose = regexp.MustCompile(`^cmdr-(?:vitest-|nextest-binaries-|svelte-coverage-)`)

// tempFolderListing is the names in the temp folder at one moment; nil when nobody's watching.
type tempFolderListing map[string]bool

// listTempFolder takes the "before" listing for a lane, on a CI machine of its own only.
func listTempFolder(ctx *CheckContext) tempFolderListing {
	// GitHub sets `RUNNER_ENVIRONMENT` to `github-hosted` or `self-hosted` in every job.
	if !ctx.CI || os.Getenv("RUNNER_ENVIRONMENT") == "self-hosted" {
		return nil
	}
	return listTempFolderAt(os.TempDir())
}

func listTempFolderAt(dir string) tempFolderListing {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	listing := tempFolderListing{}
	for _, entry := range entries {
		listing[entry.Name()] = true
	}
	return listing
}

// leftoversIn names the test scratch in `after` that wasn't there before, sorted. Without a
// "before" there's nothing to compare, so nothing is a leftover.
func (before tempFolderListing) leftoversIn(after tempFolderListing) []string {
	if before == nil {
		return nil
	}
	var left []string
	for name := range after {
		if !before[name] && testLeftoverName.MatchString(name) && !keptOnPurpose.MatchString(name) {
			left = append(left, name)
		}
	}
	sort.Strings(left)
	return left
}

// warnAboutLeftovers turns a clean pass into a warning when the run left scratch behind.
// Anything else comes back as is: a killed or retried test never reached its cleanup.
func (before tempFolderListing) warnAboutLeftovers(result CheckResult) CheckResult {
	if before == nil || result.Code != ResultSuccess {
		return result
	}
	left := before.leftoversIn(listTempFolderAt(os.TempDir()))
	if len(left) == 0 {
		return result
	}
	result.Code = ResultWarning
	result.Message += fmt.Sprintf("; the tests left %d %s in the temp folder (clean up in the test: `docs/testing.md` § \"Scratch directories (Rust)\"):\n%s",
		len(left), Pluralize(len(left), "item", "items"), indentOutput(strings.Join(left, "\n")))
	result.Issues = len(left)
	return result
}
