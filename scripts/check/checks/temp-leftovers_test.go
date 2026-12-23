package checks

import (
	"slices"
	"testing"
)

func TestLeftoversInNamesOnlyNewTestScratch(t *testing.T) {
	t.Parallel()
	before := tempFolderListing{"cmdr_old_a1B2c3": true}
	after := tempFolderListing{
		"cmdr_old_a1B2c3":                true, // there before the run
		"cmdr_listing_sort_a1B2c3":       true,
		"cmdr-boot-guard-a1B2c3":         true,
		".tmpa1B2c3":                     true, // a bare `tempfile::tempdir()`, too noisy to judge
		"rustca1B2c3":                    true, // the compiler's
		"cmdr-vitest-4242-99.log":        true, // a red run's transcript
		"cmdr-nextest-binaries-123.json": true, // the lane's own, still in use
		"cmdr-svelte-coverage-123":       true,
		"playwright-transform-cache-0":   true,
	}
	want := []string{"cmdr-boot-guard-a1B2c3", "cmdr_listing_sort_a1B2c3"}
	if got := before.leftoversIn(after); !slices.Equal(got, want) {
		t.Errorf("leftoversIn = %v, want %v", got, want)
	}
}

// Outside CI nobody took a "before" listing: another worktree's live fixtures would read as leaks.
func TestLeftoversAreOnlyJudgedInCI(t *testing.T) {
	t.Parallel()
	before := listTempFolder(&CheckContext{CI: false})
	if left := before.leftoversIn(tempFolderListing{"cmdr_listing_sort_a1B2c3": true}); left != nil {
		t.Errorf("a local run judged %v", left)
	}
	if got := before.warnAboutLeftovers(Success("12 tests passed")); got.Code != ResultSuccess {
		t.Errorf("a local run's verdict changed to %v", got.Code)
	}
}

func TestLeftoversTurnOnlyACleanPassIntoAWarning(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("TMPDIR", dir)
	t.Setenv("TMP", dir) // Windows
	before := listTempFolder(&CheckContext{CI: true})
	if got := before.warnAboutLeftovers(Success("ok")); got.Code != ResultSuccess {
		t.Errorf("a run that left nothing got %v: %s", got.Code, got.Message)
	}

	writeTestFile(t, dir, "cmdr_listing_sort_a1B2c3", "x")
	if got := before.warnAboutLeftovers(Success("ok")); got.Code != ResultWarning || got.Issues != 1 {
		t.Errorf("a leftover got %v with %d issues, want a warning with 1", got.Code, got.Issues)
	}
	// A retry-rescued run already warns, and its killed attempt never reached its cleanup.
	flaky := CheckResult{Code: ResultWarning, Message: "flaky"}
	if got := before.warnAboutLeftovers(flaky); got.Message != "flaky" {
		t.Errorf("a flaky run's message became %q", got.Message)
	}
}
