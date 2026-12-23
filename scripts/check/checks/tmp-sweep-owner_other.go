//go:build !unix

package checks

import "io/fs"

// ownedByThisUser is always true off Unix: Windows gives each account a temp folder of its own.
func ownedByThisUser(fs.FileInfo) bool { return true }
