//go:build unix

package checks

import (
	"io/fs"
	"os"
	"syscall"
	"testing"
)

// infoOwnedBy is a file whose owner the test picks: making a real one takes root.
type infoOwnedBy struct {
	fs.FileInfo
	uid uint32
}

func (i infoOwnedBy) Sys() any { return &syscall.Stat_t{Uid: i.uid} }

func TestOnlyThisUsersLeftoversAreOurs(t *testing.T) {
	t.Parallel()
	info, err := os.Lstat(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if !ownedByThisUser(info) {
		t.Error("a folder this test made reads as someone else's")
	}
	if ownedByThisUser(infoOwnedBy{info, uint32(os.Getuid()) + 1}) {
		t.Error("another account's folder reads as ours")
	}
}
