// Command linux-cache is the thin CLI seam the `pre-remove` worktree hook
// (`scripts/worktree-hooks/`) calls to hand a merged worktree's Linux target volume back to
// the main clone. The logic is `handoff.go`; the copy, volume names, and labels are the
// lanes' own, from `checks`. (The other direction, seeding a worktree's volume, happens in
// the lanes on its first Linux run, so no hook calls it.)
//
// Verb:
//
//	promote <worktree> <main-clone> [--dry-run]   copy a merged worktree's volume into the main clone's
//
// Prints at most two lines on stdout: the handoff's, then the sweep's. Exit 0 covers every
// "nothing to do" and "skipped" outcome (no Docker, no volume, not merged, a build holding
// the cache); exit 1 means a copy went wrong, with the reason on stderr.
package main

import (
	"fmt"
	"os"
	"path/filepath"
)

func main() {
	msg, err := run(os.Args[1:])
	if err != nil {
		fmt.Fprintf(os.Stderr, "linux-cache: %v\n", err)
		os.Exit(1)
	}
	if msg != "" {
		fmt.Println(msg)
	}
}

func run(args []string) (string, error) {
	dryRun := false
	var positional []string
	for _, a := range args {
		if a == "--dry-run" {
			dryRun = true
			continue
		}
		positional = append(positional, a)
	}
	if len(positional) != 3 {
		return "", usageErr()
	}
	worktree, err := filepath.Abs(positional[1])
	if err != nil {
		return "", err
	}
	mainClone, err := filepath.Abs(positional[2])
	if err != nil {
		return "", err
	}
	if positional[0] != "promote" {
		return "", usageErr()
	}
	return promote(worktree, mainClone, dryRun)
}

func usageErr() error {
	return fmt.Errorf("usage: linux-cache promote <worktree> <main-clone> [--dry-run]")
}
