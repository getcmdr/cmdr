package checks

import (
	"fmt"
	"os/exec"
	"path/filepath"
)

// The E2E builds compile the app with `playwright-e2e`, `virtual-mtp`, and
// `smb-e2e` (`apps/desktop/package.json`'s `test:e2e:playwright:build`), and the
// code behind those features compiles nowhere else: the default clippy lane takes
// only `cmdr/virtual-mtp` (`SharedTargetFeatureArgs`). A lint or a type error in
// that code first showed up as a red CI E2E lane, after a push. This lane clippies
// the app crate with all three so `pnpm check pre-land` catches it locally.
//
// Like `desktop-rust-clippy-mimalloc`, it runs in its OWN build directory, nested
// in the shared one so `cargo clean` takes it too: the feature flip reaches
// `cmdr-fs`, `cmdr-index`, and four more members, so sharing `target/` would
// rebuild them for the next lane that asks without the features.

// clippyE2EFeatures is the app's E2E feature set, package-qualified.
const clippyE2EFeatures = "cmdr/virtual-mtp,cmdr/smb-e2e,cmdr/playwright-e2e"

// clippyE2EFeaturesTargetDir is this lane's private cargo build directory.
func clippyE2EFeaturesTargetDir(rootDir string) string {
	return filepath.Join(cargoTargetDir(rootDir), "clippy-e2e-features")
}

// RunClippyE2EFeatures runs clippy over the app crate with the E2E features on.
func RunClippyE2EFeatures(ctx *CheckContext) (CheckResult, error) {
	// The app's build script wants the llama-server binaries, as in the default lane.
	download := exec.Command("go", "run", "scripts/download-llama-server.go")
	download.Dir = filepath.Join(ctx.RootDir, "apps", "desktop")
	if output, err := RunCommand(download, true); err != nil {
		return CheckResult{}, fmt.Errorf("failed to prepare llama-server binaries\n%s", indentOutput(output))
	}
	cmd := exec.Command("cargo", "clippy", "--locked", "-p", "cmdr", "--all-targets", "--features", clippyE2EFeatures, "--", "-D", "warnings")
	cmd.Dir = ctx.RootDir
	cmd.Env = append(cmd.Environ(), "CARGO_TARGET_DIR="+clippyE2EFeaturesTargetDir(ctx.RootDir))
	output, err := RunCommand(cmd, true)
	if err != nil {
		return CheckResult{}, fmt.Errorf("clippy with the E2E features (%s) found issues\n%s", clippyE2EFeatures, indentOutput(output))
	}
	return Success("Checked the app with the E2E features, no warnings"), nil
}
