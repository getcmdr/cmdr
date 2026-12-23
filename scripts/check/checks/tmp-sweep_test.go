package checks

import (
	"os"
	"path/filepath"
	"runtime"
	"testing"
	"time"
)

// The sweep's whole job is telling a run-scoped leftover from something that isn't
// one. Getting that wrong in the generous direction deletes a live run's evidence;
// getting it wrong in the mean direction deletes the 170 MB fixture cache every run
// depends on, or a person's hand-made data dir, and both are silent.
func TestE2EArtifactIsSweepable(t *testing.T) {
	t.Parallel()

	sweepable := []string{
		"cmdr-e2e-report-mtp-4242.json",
		"cmdr-e2e-report-nonmtp1-4242.json",
		"cmdr-e2e-report-linux-4242.json",
		"cmdr-e2e-report-linux-4242-in-page-menus.json",
		"cmdr-e2e-playwright-mtp-1700000000-4242.log",
		"cmdr-e2e-playwright-build-1700000000-4242.log",
		"cmdr-e2e-linux-1700000000.log",
		"cmdr-e2e-results-mtp-4242",
		// The isolation re-run's evidence, one pair per attempt.
		"cmdr-e2e-rerun-report-4242-1.json",
		"cmdr-e2e-rerun-results-4242-2",
		"cmdr-e2e-data-mtp-4242",
		"cmdr-e2e-data-nonmtp2-4242",
		// Linux pids reach six digits.
		"cmdr-e2e-data-nonmtp2-424242",
		"cmdr-e2e-fixtures-e2e-mtp-4242-1700000000",
		"cmdr-mtp-e2e-fixtures-4242",
		"tauri-playwright-nonmtp1-4242.sock",
		// The Linux fixture root: a bare millisecond timestamp.
		"cmdr-e2e-1700000000000",
		// Test scratch a killed run left behind.
		"cmdr-boot-guard-a1B2c3",
		"cmdr-port-file-test-a1B2c3",
		"cmdr-plugin-client-a1B2c3",
		"cmdr-e2e-askpass-a1B2c3",
		"cmdr-viewer-hscroll-a1B2c3",
		"cmdr-viewer-text-cursor-4242.txt",
		"cmdr-demo-operation-log-4242-0.db",
		"cmdr-demo-operation-log-4242-0.db-wal",
		"cmdr-demo-operation-log-4242-0.db-shm",
		"cmdr-unit-test-data",
		"cmdr-unit-test-data-4242-0123456789abcdef",
		"cmdr_extract-rollback_a1B2c3",
		"cmdr_restic_reload_source_a1B2c3",
		"cmdr_autoyield_cancel_dst_a1B2c3",
		"cmdr_trash_test_trash_locked_item_a1B2c3",
		// What a busy Mac's 8 s cap stops.
		"cmdr_write-sequences_a1B2c3",
		"cmdr_deep-tree-move-shared-scan_a1B2c3",
		"cmdr_inspect_xlsx_flips_a1B2c3",
		"cmdr_git_repo_status_4242_0_1700000000000000000",
	}
	for _, name := range sweepable {
		if !checkArtifactIsSweepable(name) {
			t.Errorf("checkArtifactIsSweepable(%q) = false, want true", name)
		}
	}

	keep := []string{
		// Shared on purpose, rebuilt only when the fixture shape changes, and older
		// than any cutoff. Sweeping it costs every worktree a 170 MB rebuild.
		"cmdr-e2e-fixtures-cache",
		"cmdr-e2e-fixtures-cache-tmp-4242",
		// Hand-made throwaways from a manual run. `test_mode.rs` suggests the first
		// one by name, and none of them belong to a run we can date.
		"cmdr-e2e-data",
		"cmdr-e2e-data-eta",
		"cmdr-e2e-data-wt-copyfocus",
		"cmdr-mtp-e2e-fixtures",
		"cmdr-e2e-app.log",
		"cmdr-e2e-app.pid",
		// Machine-wide by design: the per-fixture lease refcounts that let concurrent
		// runs share one container stack each.
		"cmdr-smb-leases",
		"cmdr-sftp-leases",
		// The app's own working copy of an archive on a server; tests make one too.
		"cmdr-remote-archive-edit-e17a4d6e-7fdc-478e-815d-a02326682c3e",
		// Somebody else's.
		"com.apple.launchd.abc123",
		"cmdr-xattr-bench",
		// Shaped like a `TestDir`, and just as well a person's own folder.
		"cmdr_photos_backup",
		"cmdr_git_notes",
		"cmdr_restic_photos_backup",
		"cmdr_restic_photos_a1B2c3",
		"cmdr-plugin-client-backup",
		"cmdr-viewer-tail-202612",
		// Holds a mounted image while its test runs, and has a reaper of its own.
		"cmdr_disk_image_a1B2c3",
		// The app's own, shared by every run.
		"cmdr-icon-samples",
	}
	for _, name := range keep {
		if checkArtifactIsSweepable(name) {
			t.Errorf("checkArtifactIsSweepable(%q) = true, want false", name)
		}
	}
}

// Age is the second half of the rule: a run in flight owns paths that look exactly
// like a leftover, and the only thing separating them is the clock.
func TestSweepStaleE2EArtifactsKeepsTheYoungAndTheUnmatched(t *testing.T) {
	tmp := t.TempDir()
	now := time.Date(2026, 8, 14, 12, 0, 0, 0, time.UTC)

	write := func(name string, age time.Duration) string {
		p := filepath.Join(tmp, name)
		if err := os.WriteFile(p, []byte("x"), 0o644); err != nil {
			t.Fatalf("writing %s: %v", name, err)
		}
		stamp := now.Add(-age)
		if err := os.Chtimes(p, stamp, stamp); err != nil {
			t.Fatalf("aging %s: %v", name, err)
		}
		return p
	}

	old := write("cmdr-e2e-report-mtp-4242.json", 8*24*time.Hour)
	// A suite that has been running for two hours still owns this one.
	young := write("cmdr-e2e-report-mtp-4343.json", 2*time.Hour)
	cache := write("cmdr-e2e-fixtures-cache", 400*24*time.Hour)

	removed := sweepStaleCheckArtifactsIn(tmp, now)

	if removed != 1 {
		t.Errorf("sweep removed %d entries, want 1", removed)
	}
	if _, err := os.Stat(old); !os.IsNotExist(err) {
		t.Errorf("stale report survived the sweep")
	}
	for _, keep := range []string{young, cache} {
		if _, err := os.Stat(keep); err != nil {
			t.Errorf("sweep removed %s: %v", filepath.Base(keep), err)
		}
	}
}

// What a leftover points at isn't the leftover: a link goes, whatever it leads to stays.
func TestSweepNeverFollowsALink(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("making a symlink needs a privilege there")
	}
	tmp, outside := t.TempDir(), t.TempDir()
	keep := filepath.Join(outside, "keep.txt")
	writeTestFile(t, outside, "keep.txt", "x")
	leftover := filepath.Join(tmp, "cmdr-boot-guard-a1B2c3")
	if err := os.Mkdir(leftover, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, link := range []string{filepath.Join(tmp, "cmdr-port-file-test-a1B2c3"), filepath.Join(leftover, "link")} {
		if err := os.Symlink(outside, link); err != nil {
			t.Fatal(err)
		}
	}

	// Eight days from now both are old enough, link and folder alike.
	if removed := sweepStaleCheckArtifactsIn(tmp, time.Now().Add(8*24*time.Hour)); removed != 2 {
		t.Errorf("sweep removed %d entries, want 2", removed)
	}
	if _, err := os.Stat(keep); err != nil {
		t.Errorf("the sweep went through a link: %v", err)
	}
}

// A /tmp we can't read is not a reason to fail a test lane. Instrumentation and
// housekeeping never change a verdict.
func TestSweepStaleE2EArtifactsToleratesAMissingDir(t *testing.T) {
	t.Parallel()

	if removed := sweepStaleCheckArtifactsIn(filepath.Join(t.TempDir(), "nope"), time.Now()); removed != 0 {
		t.Errorf("sweep of a missing dir removed %d entries, want 0", removed)
	}
}
