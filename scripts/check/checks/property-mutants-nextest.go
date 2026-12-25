package checks

import (
	"fmt"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
)

// The kinds whose catcher is one of a crate's unit tests (`shuttle`, `replay`)
// build and run it the same way.

// mutantTest is the unit test that catches a record's mutant.
type mutantTest struct {
	// pkg is the crate it's in, and features the crate features it needs.
	pkg, features string
	// filter is the nextest filterset that selects it alone.
	filter string
}

// mutantTestBuild is the `build` of a kind whose records name their test through
// testOf: the unit tests of every crate they're in.
func mutantTestBuild(testOf func(tree string, r mutantRecord) (mutantTest, error)) func(string, []mutantRecord) error {
	return func(tree string, records []mutantRecord) error {
		var built []mutantTest
		for _, r := range records {
			test, err := testOf(tree, r)
			if err != nil {
				return err
			}
			test.filter = ""
			if slices.Contains(built, test) {
				continue
			}
			built = append(built, test)
			if output, err := RunCommand(mutantNextest(tree, test, nil, "--no-run"), true); err != nil {
				return fmt.Errorf("%s's tests don't build\n%s", test.pkg, indentOutput(trimBuildNoise(output)))
			}
		}
		return nil
	}
}

// mutantTestRun is the `run` that goes with it.
func mutantTestRun(testOf func(tree string, r mutantRecord) (mutantTest, error)) func(string, mutantRecord, []string) (mutantRun, error) {
	return func(tree string, r mutantRecord, env []string) (mutantRun, error) {
		test, err := testOf(tree, r)
		if err != nil {
			return mutantRun{}, err
		}
		return runMutantCatcher(mutantNextest(tree, test, env, "-E", test.filter))
	}
}

// mutantNextest is `cargo nextest run` on a crate's unit tests in tree. Every
// kind that runs tests shares one target dir in the mirror, so they share the
// build of the dependencies, and a mutant's artifacts never meet the checkout's.
// env comes on top of the build's own environment.
func mutantNextest(tree string, test mutantTest, env []string, args ...string) *exec.Cmd {
	full := []string{"nextest", "run", "--locked", "-p", test.pkg, "--lib"}
	if test.features != "" {
		full = append(full, "--features", test.features)
	}
	cmd := exec.Command("cargo", append(full, args...)...)
	cmd.Dir = tree
	cmd.Env = append(append(mutantBuildEnv(), "CARGO_TARGET_DIR="+filepath.Join(cargoTargetDir(tree), "mutants")), env...)
	return cmd
}

// mutantBuildEnv is the environment of a mutant build: this process's, plus
// rustflags and the cfg that lets switched code compile. No debug info, which
// nothing here reads (an `expect` is a message, never a line number). Incremental,
// for the mutants that still rebuild their crate.
func mutantBuildEnv(rustflags ...string) []string {
	return append(withRustflags(noMutantOn(), strings.Join(append(rustflags, mutantSwitchRustflags), " ")),
		"CARGO_INCREMENTAL=1", "CARGO_PROFILE_DEV_DEBUG=0")
}
