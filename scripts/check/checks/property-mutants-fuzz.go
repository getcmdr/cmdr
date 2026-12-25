package checks

import (
	"compress/gzip"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// fuzzPropertyKind: every target in `fuzz/` is a property. Its catcher is one
// input, run once through the target the way `fuzz/DETAILS.md` reproduces a
// finding, so a record is deterministic where a fuzzing run would not be.
var fuzzPropertyKind = propertyKind{
	name:        "fuzz",
	properties:  fuzzTargetNames,
	checkRecord: checkFuzzMutantRecord,
	prepare:     ensureNightlyToolchain,
	build:       buildFuzzMutantCatchers,
	run:         runFuzzMutantCatcher,
}

// fuzzBinNamePattern reads a `[[bin]]` table's `name = "…"` line.
var fuzzBinNamePattern = regexp.MustCompile(`^name\s*=\s*"([^"]+)"`)

// fuzzTargetNames reads the target names from `fuzz/Cargo.toml`, the list
// `cargo fuzz list` prints, without needing the nightly to ask it.
func fuzzTargetNames(rootDir string) ([]string, error) {
	data, err := os.ReadFile(filepath.Join(rootDir, "fuzz", "Cargo.toml"))
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var names []string
	inBin := false
	for line := range strings.SplitSeq(string(data), "\n") {
		line = strings.TrimSpace(line)
		if strings.HasPrefix(line, "[") {
			inBin = line == "[[bin]]"
			continue
		}
		if m := fuzzBinNamePattern.FindStringSubmatch(line); inBin && m != nil {
			names = append(names, m[1])
			inBin = false
		}
	}
	return names, nil
}

// checkFuzzMutantRecord: a fuzz record names the input that reaches the
// property, and that input is part of the target's corpus (a seed, or a
// gzipped large seed the fuzz lane unpacks), so the mutant run doubles as the
// coverage witness: every fuzzing run starts from an input that reaches the
// property.
func checkFuzzMutantRecord(rootDir string, r mutantRecord) []string {
	if r.Input == "" {
		return []string{"`input` is empty; a fuzz record names the input its target fails on"}
	}
	if !isRepoRelative(r.Input) {
		return []string{fmt.Sprintf("`input` %q isn't a repo-relative path", r.Input)}
	}
	info, err := os.Stat(filepath.Join(rootDir, filepath.FromSlash(r.Input)))
	if err != nil || !info.Mode().IsRegular() {
		return []string{fmt.Sprintf("`input` %s isn't a file", r.Input)}
	}
	_, target := r.kindAndName()
	inSeeds := strings.HasPrefix(r.Input, "fuzz/seeds/"+target+"/")
	inLargeSeeds := strings.HasPrefix(r.Input, "fuzz/large-seeds/"+target+"/") && strings.HasSuffix(r.Input, ".gz")
	if !inSeeds && !inLargeSeeds {
		return []string{fmt.Sprintf("`input` %s isn't in the target's corpus; put it in `fuzz/seeds/%s/`, "+
			"or gzipped in `fuzz/large-seeds/%s/`", r.Input, target, target)}
	}
	return nil
}

// buildFuzzMutantCatchers builds the records' targets in tree's `fuzz/`, in one
// cargo run.
func buildFuzzMutantCatchers(tree string, records []mutantRecord) error {
	var targets []string
	for _, r := range records {
		if _, target := r.kindAndName(); !slices.Contains(targets, target) {
			targets = append(targets, target)
		}
	}
	if output, err := RunCommand(fuzzMutantBuildCmd(filepath.Join(tree, "fuzz"), targets), true); err != nil {
		return fmt.Errorf("the %s\n%s", Pluralize(len(targets), "target doesn't build", "targets don't build"), indentOutput(trimBuildNoise(output)))
	}
	return nil
}

// runFuzzMutantCatcher runs the record's input through its target once. The
// target goes red with a panic, or `-timeout` for a hang.
func runFuzzMutantCatcher(tree string, r mutantRecord, env []string) (mutantRun, error) {
	_, target := r.kindAndName()
	fuzzDir := filepath.Join(tree, "fuzz")
	input, cleanup, err := materializeFuzzInput(filepath.Join(tree, filepath.FromSlash(r.Input)))
	if err != nil {
		return mutantRun{}, err
	}
	defer cleanup()
	// A red run saves its input here; the record already has it.
	artifacts, err := os.MkdirTemp("", "cmdr-mutant-artifacts-*")
	if err != nil {
		return mutantRun{}, err
	}
	defer func() { _ = os.RemoveAll(artifacts) }()
	cmd := exec.Command(filepath.Join(fuzzMutantTargetDir(fuzzDir), "debug", target),
		input, "-timeout=20", "-artifact_prefix="+artifacts+string(filepath.Separator))
	cmd.Dir = fuzzDir
	cmd.Env = append(noMutantOn(), env...)
	run, err := runMutantCatcher(cmd)
	if run.failed {
		run.output = fuzzFindingReport(run.output)
	}
	return run, err
}

// fuzzMutantBuildCmd builds targets to replay one input each, which is all a
// mutant needs: cargo's dev profile (debug assertions and overflow checks on, as
// the lane's `-O -a` has them), with none of cargo-fuzz's sanitizer and coverage
// flags. The lane's build optimizes whole crates and takes over ten times as
// long, and every record's `expect` is an assertion's own message, which needs no
// sanitizer (`DETAILS.md` § "Property mutants"). `--cfg fuzzing` is what
// cargo-fuzz sets. Every target gets every flagged target's flags, so they all
// share one build of the dependencies.
func fuzzMutantBuildCmd(fuzzDir string, targets []string) *exec.Cmd {
	args := []string{"+" + nightlyToolchain, "build", "--target-dir", fuzzMutantTargetDir(fuzzDir)}
	for _, target := range targets {
		args = append(args, "--bin", target)
	}
	cmd := exec.Command("cargo", args...)
	cmd.Dir = fuzzDir
	flags := []string{"--cfg fuzzing"}
	for _, name := range sortedKeys(fuzzTargetRustflags) {
		flags = append(flags, fuzzTargetRustflags[name])
	}
	cmd.Env = mutantBuildEnv(flags...)
	return cmd
}

// fuzzMutantTargetDir is the mutant builds' cargo target dir, in the mirror.
func fuzzMutantTargetDir(fuzzDir string) string {
	return filepath.Join(fuzzDir, "target", "mutants")
}

// materializeFuzzInput returns a path libFuzzer can read: the input itself, or
// a decompressed copy of a `.gz` one, which is how a large seed (a READ past
// 1 MiB, say) stays small in git.
func materializeFuzzInput(path string) (string, func(), error) {
	if !strings.HasSuffix(path, ".gz") {
		return path, func() {}, nil
	}
	compressed, err := os.Open(path)
	if err != nil {
		return "", nil, err
	}
	defer compressed.Close()
	reader, err := gzip.NewReader(compressed)
	if err != nil {
		return "", nil, fmt.Errorf("%s: %w", path, err)
	}
	out, err := os.CreateTemp("", "cmdr-mutant-input-*")
	if err != nil {
		return "", nil, err
	}
	cleanup := func() { _ = os.Remove(out.Name()) }
	if _, err := io.Copy(out, reader); err != nil {
		_ = out.Close()
		cleanup()
		return "", nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := out.Close(); err != nil {
		cleanup()
		return "", nil, err
	}
	return out.Name(), cleanup, nil
}
