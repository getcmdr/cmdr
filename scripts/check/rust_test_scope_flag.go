package main

import (
	"fmt"
	"os"

	"cmdr/scripts/check/checks"
)

// handleOneShotFlags answers the flags that do one job against the repo and exit,
// before any check runs. One call in `main`, so its complexity stays put.
func handleOneShotFlags(flags *cliFlags, rootDir string) bool {
	return handlePrintRustTestScopeFlag(flags, rootDir) || handlePrintHostCargoArgsFlag(flags, rootDir) ||
		handleEnsureE2EBinaryFlag(flags, rootDir) || handleRegenBindingsFlag(flags, rootDir) || handlePrintDesktopTestBinaryFlag(flags, rootDir) ||
		handleInstallNextestFlag(flags) || handleModuleMapFlag(flags, rootDir)
}

// handleModuleMapFlag answers `--module-map`: the app crate's top-level module map, whose
// two-way pairs the `module-pairs` check holds.
func handleModuleMapFlag(flags *cliFlags, rootDir string) bool {
	if !flags.moduleMap {
		return false
	}
	moduleMap, err := checks.RenderAppModuleMap(rootDir)
	if err != nil {
		printError("Error: %v", err)
		os.Exit(1)
	}
	fmt.Print(moduleMap)
	return true
}

// handleInstallNextestFlag answers `--install-nextest`, for a CI step that runs nextest itself
// (the Windows test job); every check that needs it installs it on its own.
func handleInstallNextestFlag(flags *cliFlags) bool {
	if !flags.installNextest {
		return false
	}
	if err := checks.EnsureCargoNextest(); err != nil {
		printError("Error: %v", err)
		os.Exit(1)
	}
	return true
}

// handlePrintDesktopTestBinaryFlag answers `--print-desktop-test-binary`: the path of
// the test lane's build of the app executable, for the macOS lane's framework-floor
// step (`checks.DesktopTestBinary`). The path is the only thing on stdout, and empty
// stdout means the scope selected no crate, so nothing was built to read.
func handlePrintDesktopTestBinaryFlag(flags *cliFlags, rootDir string) bool {
	if !flags.printDesktopTestBinary {
		return false
	}
	awaitWorktreeWarming(rootDir)
	path, err := checks.DesktopTestBinary(rootDir)
	if err != nil {
		printError("Error: %v", err)
		os.Exit(1)
	}
	if path == "" {
		fmt.Fprintf(os.Stderr, "%s selects no crate, so the Rust tests built nothing to read\n", checks.RustTestScopeEnv)
		return true
	}
	fmt.Println(path)
	return true
}

// handlePrintHostCargoArgsFlag answers `--print-host-cargo-args`: the package
// selection and features `HostCargoLaneArgs` gives every host cargo lane, one
// argument per line, so a CI step that calls cargo itself (the Windows test job)
// asks cargo what the check lanes ask, without restating it.
func handlePrintHostCargoArgsFlag(flags *cliFlags, rootDir string) bool {
	if !flags.printHostCargoArgs {
		return false
	}
	args, err := checks.HostCargoLaneArgs(rootDir)
	if err != nil {
		printError("Error: %v", err)
		os.Exit(1)
	}
	for _, arg := range args {
		fmt.Println(arg)
	}
	return true
}

// handlePrintRustTestScopeFlag answers `--print-rust-test-scope <base-ref>`: it
// prints the `CMDR_RUST_TEST_SCOPE` value for the change since that ref on stdout
// (one line: "all", "none", or space-separated package names) and why on stderr.
// `-` reads the changed paths from stdin instead.
//
// ❗ It never fails the caller. Any error (a ref git can't resolve, a missing
// cargo) prints "all" with a warning and exits 0, so a CI step that captures the
// line can only ever widen the run, never break or narrow it.
func handlePrintRustTestScopeFlag(flags *cliFlags, rootDir string) bool {
	if flags.printRustTestScope == "" {
		return false
	}
	scope, notes, err := checks.ComputeRustTestScope(rootDir, flags.printRustTestScope, os.Stdin)
	if err != nil {
		fmt.Fprintf(os.Stderr, "warning: couldn't scope the Rust tests, so they all run: %v\n", err)
	}
	for _, note := range notes {
		fmt.Fprintf(os.Stderr, "rust test scope: %s\n", note)
	}
	fmt.Println(scope.String())
	return true
}
