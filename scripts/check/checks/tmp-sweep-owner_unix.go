//go:build unix

package checks

import (
	"io/fs"
	"os"
	"syscall"
)

// ownedByThisUser reports whether the entry itself (a link, never its target) belongs to the
// account this run is on. An owner it can't read counts as someone else.
func ownedByThisUser(info fs.FileInfo) bool {
	st, ok := info.Sys().(*syscall.Stat_t)
	return ok && int(st.Uid) == os.Getuid()
}
