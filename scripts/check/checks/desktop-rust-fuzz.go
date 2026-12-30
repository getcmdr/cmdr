package checks

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
)

// cargoFuzzVersion is the cargo-fuzz this lane installs when the one on PATH
// differs. Pinned like every other tool install (`checks/CLAUDE.md`).
const cargoFuzzVersion = "0.13.2"

// CargoFuzzVersion exposes the pin to the CLI (`--print-cargo-fuzz-version`), so a
// workflow step that runs cargo-fuzz before the lane installs the same version.
func CargoFuzzVersion() string { return cargoFuzzVersion }

// defaultFuzzSeconds is each target's run time when `CMDR_FUZZ_SECONDS` is unset:
// a smoke that drives every target past its seeds, not a hunt. Longer hunts set it.
const defaultFuzzSeconds = 60

// fuzzTargetOverride loosens one target's limits for a documented, known upstream
// finding. Keep the map empty otherwise.
type fuzzTargetOverride struct {
	// libFuzzerArgs go after the shared flags.
	libFuzzerArgs []string
	// asanOptions is set as `ASAN_OPTIONS`; cargo-fuzz appends its own to it.
	asanOptions string
}

// fuzzTargetOverrides: empty. Every target runs with the default per-allocation
// and RSS limits.
var fuzzTargetOverrides = map[string]fuzzTargetOverride{}

// fuzzTargetMaxLen sets `-max_len` for the targets whose deep code needs inputs
// bigger than their seeds. Without it, libFuzzer caps inputs at its largest
// starting input (4 KiB at least), which no bug that needs megabytes gets past.
// Each target here has large seeds shaped to reach that code (`fuzz/DETAILS.md`
// § "Large inputs"). libFuzzer still starts small and grows lengths as coverage
// pays (`-len_control`), so a large cap costs little until the corpus earns it.
var fuzzTargetMaxLen = map[string]int{
	// A stored block at the format's 4 MiB maximum, plus its frame.
	"adb_lz4": 4<<20 + 64<<10,
	// A file past the target's 256 KiB read in each format, and trees of
	// hundreds of entries, uncompressed.
	"archive_index": 4<<20 + 64<<10,
	// A whole filesystem, uncompressed.
	"disk_image": 1280 << 10,
	// A READ answering past the client's 1 MiB `MAX_PAYLOAD`, plus its headers.
	"nfs_reply": 1<<20 + 4<<10,
	// The program decoder's `MAX_INPUT_LEN` (`cmdr-operations/src/fuzzing/program.rs`):
	// bytes past it are ignored, so libFuzzer mutating them is wasted work.
	// `TestFuzzMaxLenMatchesTheWriteSequencesDecoder` keeps the two equal.
	"write_sequences": 56,
}

// fuzzTargetRustflags adds to `RUSTFLAGS` for one target, on every cargo-fuzz
// command that builds it (build, run, cmin); the property-mutants runner gives
// every target all of them (`fuzzMutantBuildCmd`). cargo-fuzz 0.13.2 appends an
// inherited `RUSTFLAGS` after its own (`Project::cargo`), so these ride on top
// of the sanitizer and coverage flags. A flagged target builds alone, into its own
// `--target-dir` (`fuzzTargetDir`): `RUSTFLAGS` reach every crate in the graph,
// so sharing `fuzz/target/` would rebuild the whole graph each time the lane
// switched between flagged and unflagged targets.
var fuzzTargetRustflags = map[string]string{
	// Seeds tokio's RNG so `select!` picks branches deterministically; the
	// builder's `rng_seed` exists only under this cfg. The target's harness has a
	// `compile_error!` for a fuzz build without it.
	"write_sequences": "--cfg tokio_unstable",
}

// fuzzCorpusBudget is the size past which a target's grown corpus is
// minimized after its run (`cargo fuzz cmin`), so the CI cache that carries it
// from run to run stays small under GitHub's 10 GB ceiling.
const fuzzCorpusBudget = 32 << 20

// RunFuzz builds the targets in `fuzz/` on the pinned nightly, then runs each one
// for `CMDR_FUZZ_SECONDS` (default 60) over its committed seeds plus a local,
// gitignored corpus that grows run to run. A crash, OOM, or hang fails the lane
// with the fuzzer's report and the artifact path; `fuzz/DETAILS.md` has the
// reproduce-and-fix loop. `CMDR_FUZZ_TARGETS` / `CMDR_FUZZ_SKIP_TARGETS`
// (comma-separated) narrow the targets it builds and runs (selectNamed), and
// `CMDR_FUZZ_LOG_DIR` keeps each run's libFuzzer log there (keepFuzzLog).
func RunFuzz(ctx *CheckContext) (CheckResult, error) {
	fuzzDir := filepath.Join(ctx.RootDir, "fuzz")
	seconds := defaultFuzzSeconds
	if raw := os.Getenv("CMDR_FUZZ_SECONDS"); raw != "" {
		parsed, err := strconv.Atoi(raw)
		if err != nil || parsed <= 0 {
			return CheckResult{}, fmt.Errorf("CMDR_FUZZ_SECONDS must be a positive whole number of seconds, got %q", raw)
		}
		seconds = parsed
	}

	if err := ensureNightlyToolchain(); err != nil {
		return CheckResult{}, err
	}
	if err := ensureCargoFuzz(); err != nil {
		return CheckResult{}, err
	}

	listed, err := RunCommand(cargoFuzzCmd(fuzzDir, "list"), true)
	if err != nil {
		return CheckResult{}, fmt.Errorf("failed to list fuzz targets\n%s", indentOutput(listed))
	}
	all := strings.Fields(listed)
	if len(all) == 0 {
		return CheckResult{}, fmt.Errorf("`cargo fuzz list` found no targets in %s", fuzzDir)
	}
	targets, err := selectNamed(all, os.Getenv("CMDR_FUZZ_TARGETS"), os.Getenv("CMDR_FUZZ_SKIP_TARGETS"), "fuzz target")
	if err != nil {
		return CheckResult{}, err
	}

	if err := buildFuzzTargets(fuzzDir, all, targets); err != nil {
		return CheckResult{}, err
	}

	var failures []string
	for _, target := range targets {
		finding, err := runFuzzTarget(fuzzDir, target, seconds)
		if err != nil {
			return CheckResult{}, err
		}
		if finding != "" {
			failures = append(failures, fmt.Sprintf("%s:\n%s", target, indentOutput(finding)))
		}
	}
	if len(failures) > 0 {
		return CheckResult{}, fmt.Errorf("%d of %d fuzz targets found something (reproduce: `fuzz/DETAILS.md`)\n%s",
			len(failures), len(targets), strings.Join(failures, "\n"))
	}
	return Success(fmt.Sprintf("%d fuzz targets ran %d s each, no findings", len(targets), seconds)), nil
}

// cargoFuzzCmd is `cargo +<nightly> fuzz <args>` in fuzzDir. Pass `-O -a`
// (optimized, with debug assertions, so overflow checks, on) to every command
// that builds, or `run` rebuilds what `build` just built.
func cargoFuzzCmd(fuzzDir string, args ...string) *exec.Cmd {
	cmd := exec.Command("cargo", append([]string{"+" + nightlyToolchain, "fuzz"}, args...)...)
	cmd.Dir = fuzzDir
	return cmd
}

// buildFuzzTargets builds the selected targets as fuzzBuildTargets plans it.
func buildFuzzTargets(fuzzDir string, all, selected []string) error {
	for _, target := range fuzzBuildTargets(all, selected, fuzzTargetRustflags) {
		buildCmd := cargoFuzzCmd(fuzzDir, "build", "-O", "-a")
		if target != "" {
			buildCmd = cargoFuzzTargetCmd(fuzzDir, "build", target)
		}
		if output, err := RunCommand(buildCmd, true); err != nil {
			return fmt.Errorf("fuzz targets don't build\n%s", indentOutput(output))
		}
	}
	return nil
}

// cargoFuzzTargetCmd is `cargo +<nightly> fuzz <sub> -O -a <target> <rest>` in
// fuzzDir, for any subcommand that builds one target (build, run, cmin). A
// target in fuzzTargetRustflags also gets its flags, appended to the inherited
// `RUSTFLAGS`, and its own `--target-dir`; every other target inherits the
// environment untouched.
func cargoFuzzTargetCmd(fuzzDir, sub, target string, rest ...string) *exec.Cmd {
	args := []string{sub, "-O", "-a"}
	flags, flagged := fuzzTargetRustflags[target]
	if flagged {
		args = append(args, "--target-dir", fuzzTargetDir(fuzzDir, target))
	}
	args = append(append(args, target), rest...)
	cmd := cargoFuzzCmd(fuzzDir, args...)
	if flagged {
		cmd.Env = withRustflags(os.Environ(), flags)
	}
	return cmd
}

// fuzzTargetDir is a flagged target's own cargo target dir, inside `fuzz/target/`
// so the fuzz build cache carries it like the rest.
func fuzzTargetDir(fuzzDir, target string) string {
	return filepath.Join(fuzzDir, "target", "rustflags", target)
}

// withRustflags returns env with extra appended to its `RUSTFLAGS` (or set, when
// there's none).
func withRustflags(env []string, extra string) []string {
	inherited := ""
	out := make([]string, 0, len(env)+1)
	for _, entry := range env {
		if value, ok := strings.CutPrefix(entry, "RUSTFLAGS="); ok {
			inherited = value
			continue
		}
		out = append(out, entry)
	}
	return append(out, "RUSTFLAGS="+strings.TrimSpace(inherited+" "+extra))
}

// fuzzBuildTargets says how to build the selected targets: [""] is one
// `cargo fuzz build` of every target, which is what the lane does when it runs
// them all and none carries its own `RUSTFLAGS`; otherwise it's one build per
// selected target, so a filtered run compiles only what it runs, and a flagged
// target never shares an invocation (one `RUSTFLAGS` per cargo call).
func fuzzBuildTargets(all, selected []string, rustflags map[string]string) []string {
	if len(selected) == len(all) && !slices.ContainsFunc(selected, func(t string) bool { _, ok := rustflags[t]; return ok }) {
		return []string{""}
	}
	return selected
}

// selectNamed narrows names to the comma-separated `only` list (when set), then
// drops the `skip` list, keeping names' order. Both empty keeps everything. A
// listed name that isn't in names fails, and so does a selection left empty, so
// a typo in a CI job's filter can't quietly run nothing. what names one item in
// the messages ("fuzz target").
func selectNamed(names []string, only, skip, what string) ([]string, error) {
	onlyNames, skipNames := splitNameList(only), splitNameList(skip)
	if len(onlyNames) == 0 && len(skipNames) == 0 {
		return names, nil
	}
	var unknown []string
	for _, name := range append(slices.Clone(onlyNames), skipNames...) {
		if !slices.Contains(names, name) {
			unknown = append(unknown, name)
		}
	}
	if len(unknown) > 0 {
		return nil, fmt.Errorf("no %s named %s; the %ss are: %s",
			what, strings.Join(unknown, ", "), what, strings.Join(names, ", "))
	}
	var selected []string
	for _, name := range names {
		if (len(onlyNames) == 0 || slices.Contains(onlyNames, name)) && !slices.Contains(skipNames, name) {
			selected = append(selected, name)
		}
	}
	if len(selected) == 0 {
		return nil, fmt.Errorf("the %s filters (only %q, skip %q) leave nothing to run", what, only, skip)
	}
	return selected, nil
}

// splitNameList reads a comma-separated list, trimming spaces and dropping
// empty entries.
func splitNameList(list string) []string {
	var out []string
	for part := range strings.SplitSeq(list, ",") {
		if part = strings.TrimSpace(part); part != "" {
			out = append(out, part)
		}
	}
	return out
}

// runFuzzTarget runs one target for `seconds` over its grown corpus, its seeds,
// and its unpacked large seeds, then minimizes the corpus once it's past
// fuzzCorpusBudget. finding is the fuzzer's report when it found something.
func runFuzzTarget(fuzzDir, target string, seconds int) (finding string, err error) {
	corpus := filepath.Join("corpus", target)
	if err := os.MkdirAll(filepath.Join(fuzzDir, corpus), 0o755); err != nil {
		return "", fmt.Errorf("failed to create %s: %w", corpus, err)
	}
	// New finds go to the first dir; the committed seeds are read only.
	corpusDirs := []string{corpus, filepath.Join("seeds", target)}
	largeSeeds, err := unpackLargeSeeds(fuzzDir, target)
	if err != nil {
		return "", err
	}
	if largeSeeds != "" {
		corpusDirs = append(corpusDirs, largeSeeds)
	}
	var lengthArgs []string
	if maxLen, ok := fuzzTargetMaxLen[target]; ok {
		lengthArgs = []string{"-max_len=" + strconv.Itoa(maxLen)}
	}
	override := fuzzTargetOverrides[target]
	args := append(corpusDirs, "--",
		"-max_total_time="+strconv.Itoa(seconds),
		// A unit past 20 s is a hang: the slowest seed parses in milliseconds.
		"-timeout=20",
	)
	args = append(append(args, lengthArgs...), override.libFuzzerArgs...)
	runCmd := cargoFuzzTargetCmd(fuzzDir, "run", target, args...)
	if override.asanOptions != "" {
		env := runCmd.Env
		if env == nil {
			env = os.Environ()
		}
		runCmd.Env = append(env, "ASAN_OPTIONS="+override.asanOptions)
	}
	output, err := RunCommand(runCmd, true)
	if logErr := keepFuzzLog(os.Getenv("CMDR_FUZZ_LOG_DIR"), target, output); logErr != nil {
		return "", logErr
	}
	if err != nil {
		if report := fuzzFindingReport(output); strings.TrimSpace(report) != "" {
			return report, nil
		}
		return err.Error(), nil
	}
	if dirSize(filepath.Join(fuzzDir, corpus)) > fuzzCorpusBudget {
		cminCmd := cargoFuzzTargetCmd(fuzzDir, "cmin", target, append([]string{corpus, "--"}, lengthArgs...)...)
		if output, err := RunCommand(cminCmd, true); err != nil {
			return "", fmt.Errorf("couldn't minimize the %s corpus\n%s", target, indentOutput(output))
		}
	}
	return "", nil
}

// keepFuzzLog writes one target run's whole output (libFuzzer's log: coverage,
// corpus size, and exec/s as the run went) to `<dir>/<target>.log`, so a CI job
// can upload it. `CMDR_FUZZ_LOG_DIR` names dir; empty keeps nothing.
func keepFuzzLog(dir, target, output string) error {
	if dir == "" {
		return nil
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return fmt.Errorf("couldn't keep the %s fuzz log: %w", target, err)
	}
	if err := os.WriteFile(filepath.Join(dir, target+".log"), []byte(output), 0o644); err != nil {
		return fmt.Errorf("couldn't keep the %s fuzz log: %w", target, err)
	}
	return nil
}

// unpackLargeSeeds writes each `fuzz/large-seeds/<target>/*.gz`, decompressed,
// to `fuzz/target/large-seeds/<target>/` and returns that dir relative to
// `fuzzDir`, or "" when the target has no large seeds. They live gzipped so a
// multi-megabyte seed costs git kilobytes; unpacked under `target/`, they're
// rebuilt from the committed copies on every run and never committed.
func unpackLargeSeeds(fuzzDir, target string) (string, error) {
	sources, err := filepath.Glob(filepath.Join(fuzzDir, "large-seeds", target, "*.gz"))
	if err != nil || len(sources) == 0 {
		return "", err
	}
	rel := filepath.Join("target", "large-seeds", target)
	dir := filepath.Join(fuzzDir, rel)
	if err := os.RemoveAll(dir); err != nil {
		return "", err
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", err
	}
	for _, source := range sources {
		unpacked, cleanup, err := materializeFuzzInput(source)
		if err != nil {
			return "", err
		}
		data, err := os.ReadFile(unpacked)
		cleanup()
		if err != nil {
			return "", err
		}
		name := strings.TrimSuffix(filepath.Base(source), ".gz")
		if err := os.WriteFile(filepath.Join(dir, name), data, 0o644); err != nil {
			return "", err
		}
	}
	return rel, nil
}

// dirSize is the total size of the regular files directly in dir (a libFuzzer
// corpus is flat); 0 when it can't be read.
func dirSize(dir string) int64 {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return 0
	}
	var total int64
	for _, entry := range entries {
		if info, err := entry.Info(); err == nil && info.Mode().IsRegular() {
			total += info.Size()
		}
	}
	return total
}

// fuzzFindingReport keeps the part of a failed run that says what was found: from
// the first report line (libFuzzer's or a panic's) to libFuzzer's `SUMMARY`, plus
// the line naming the saved input. The mutation log before it is noise. Without a
// report line (a build or tooling failure), the whole output passes through.
func fuzzFindingReport(output string) string {
	lines := strings.Split(output, "\n")
	start := -1
	for i, line := range lines {
		if strings.Contains(line, "==ERROR:") || strings.Contains(line, "ERROR: libFuzzer") ||
			strings.Contains(line, "panicked at") || strings.Contains(line, "stack overflow") {
			start = i
			break
		}
	}
	if start < 0 {
		return output
	}
	var kept []string
	for _, line := range lines[start:] {
		kept = append(kept, line)
		if strings.HasPrefix(line, "SUMMARY:") {
			break
		}
	}
	for _, line := range lines {
		if strings.Contains(line, "Test unit written to") {
			kept = append(kept, line)
		}
	}
	return strings.Join(kept, "\n")
}

// ensureCargoFuzz installs the pinned cargo-fuzz unless that exact version is on
// PATH. `cargo fuzz --version` prints `cargo-fuzz <version>`.
func ensureCargoFuzz() error {
	if CommandExists("cargo-fuzz") {
		output, err := RunCommand(exec.Command("cargo", "fuzz", "--version"), true)
		if err == nil && strings.TrimSpace(output) == "cargo-fuzz "+cargoFuzzVersion {
			return nil
		}
	}
	installCmd := exec.Command("cargo", "install", "cargo-fuzz", "--version", cargoFuzzVersion, "--locked")
	if output, err := RunCommand(installCmd, true); err != nil {
		return fmt.Errorf("failed to install cargo-fuzz %s\n%s", cargoFuzzVersion, indentOutput(output))
	}
	return nil
}
