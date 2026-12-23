package checks

import (
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"
)

// userImmutable is macOS's `UF_IMMUTABLE`, what Finder calls Locked.
const userImmutable = 0x2

func isLocked(t *testing.T, path string) bool {
	t.Helper()
	var st syscall.Stat_t
	if err := syscall.Lstat(path, &st); err != nil {
		t.Fatalf("lstat %s: %v", path, err)
	}
	return st.Flags&userImmutable != 0
}

// A killed Trash test leaves its file Locked, which refuses the removal. The sweep clears the
// flag inside the leftover and nowhere else: a Locked file it links to stays Locked.
func TestSweepRemovesALockedLeftoverAndUnlocksNothingElse(t *testing.T) {
	tmp, outside := t.TempDir(), t.TempDir()
	leftover := filepath.Join(tmp, "cmdr_trash_test_trash_locked_item_a1B2c3")
	if err := os.Mkdir(leftover, 0o755); err != nil {
		t.Fatal(err)
	}
	writeTestFile(t, leftover, "locked.txt", "x")
	writeTestFile(t, outside, "not-ours.txt", "x")
	locked, notOurs := filepath.Join(leftover, "locked.txt"), filepath.Join(outside, "not-ours.txt")
	if err := os.Symlink(notOurs, filepath.Join(leftover, "link")); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{locked, notOurs} {
		if err := syscall.Chflags(path, userImmutable); err != nil {
			t.Fatal(err)
		}
		// Whatever the sweep did, `t.TempDir` has to be able to clean up.
		t.Cleanup(func() { _ = syscall.Chflags(path, 0) })
	}
	if os.RemoveAll(leftover) == nil {
		t.Fatal("the Locked file didn't refuse a plain removal, so this test proves nothing")
	}

	if removed := sweepStaleCheckArtifactsIn(tmp, time.Now().Add(8*24*time.Hour)); removed != 1 {
		t.Errorf("sweep removed %d entries, want 1", removed)
	}
	if !isLocked(t, notOurs) {
		t.Error("the sweep unlocked a file outside the leftover")
	}
}
