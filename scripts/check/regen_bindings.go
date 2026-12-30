package main

import (
	"os"

	"cmdr/scripts/check/checks"
)

// handleRegenBindingsFlag serves `--regen-bindings`, which is what `pnpm bindings:regen`
// runs: it rewrites `bindings.ts` the way the `bindings-fresh` check does, then the run
// is over. Returns true if the flag was passed.
func handleRegenBindingsFlag(flags *cliFlags, rootDir string) bool {
	if !flags.regenBindings {
		return false
	}
	awaitWorktreeWarming(rootDir)
	if err := checks.RegenBindings(rootDir, os.Stdout); err != nil {
		printError("Error: %v", err)
		os.Exit(1)
	}
	return true
}
