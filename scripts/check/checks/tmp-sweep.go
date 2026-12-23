package checks

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"time"
)

// Housekeeping for the run-scoped artifacts the test lanes leave in /tmp: the E2E
// lanes' reports, logs, and fixture trees, and the Vitest lanes' saved transcripts. Plus,
// as a backstop, the scratch files the tests themselves remove unless the run is killed.
//
// Reports, logs, and Playwright's recordings deliberately OUTLIVE their run: they're
// what a post-mortem reads, and a lane that deleted them on the way out would be
// deleting the only picture of the failure it just reported. The cost is that /tmp
// grows without bound (2.8 GB of `cmdr-e2e-*` and 120 shard logs on this laptop before
// this sweep existed), so age is what collects them instead.
//
// The rule is deliberately narrow: a name must match one of the run-scoped shapes, be older
// than [checkArtifactMaxAge], AND belong to this user. The first two matter most. Matching alone would delete a
// concurrent suite's live report; age alone would delete `cmdr-e2e-fixtures-cache`,
// which is shared on purpose, rebuilt only when the fixture shape changes, and older
// than any cutoff worth having.

// checkArtifactMaxAge is how long a run's leftovers stay readable. A week covers "the
// nightly went red on Friday and I'm looking on Monday", and no run comes close to
// living that long, so nothing in flight can be caught by it.
const checkArtifactMaxAge = 7 * 24 * time.Hour

// checkRunScopedArtifacts matches the /tmp entries a run creates and names after
// itself. Each pattern is anchored and ends in the run's own number (a pid, or the
// launch timestamp for the Linux lane's), which is exactly what distinguishes a
// leftover from a hand-made path like `cmdr-e2e-data` that no run owns and no sweep
// should touch.
var checkRunScopedArtifacts = []*regexp.Regexp{
	// Saved Vitest transcripts: cmdr-vitest-<pid>-<random>.log
	regexp.MustCompile(`^cmdr-vitest-\d+-\d+\.log$`),
	// Playwright JSON reports: cmdr-e2e-report-<shard>-<pid>.json
	regexp.MustCompile(`^cmdr-e2e-report-[a-z0-9]+-\d+\.json$`),
	// The Linux lane's second launch (Windows' in-page menus): cmdr-e2e-report-linux-<pid>-in-page-menus.json
	regexp.MustCompile(`^cmdr-e2e-report-linux-\d+-in-page-menus\.json$`),
	// Shard and build logs: cmdr-e2e-playwright-<name>-<ts>-<pid>.log
	regexp.MustCompile(`^cmdr-e2e-playwright-[a-z0-9-]+-\d+-\d+\.log$`),
	// Linux lane log: cmdr-e2e-linux-<ts>.log
	regexp.MustCompile(`^cmdr-e2e-linux-\d+\.log$`),
	// Playwright output dirs: cmdr-e2e-results-<shard>-<pid>
	regexp.MustCompile(`^cmdr-e2e-results-[a-z0-9-]+-\d+$`),
	// The isolation re-run's own report and output dir: cmdr-e2e-rerun-{report,results}-<pid>-<attempt>.
	// Its own prefix, never a `cmdr-e2e-report-<name>-<pid>.json`: `scripts/e2e-test-timings`
	// takes the newest match of that shape, and a re-run's report holds one spec file.
	regexp.MustCompile(`^cmdr-e2e-rerun-report-\d+-\d+\.json$`),
	regexp.MustCompile(`^cmdr-e2e-rerun-results-\d+-\d+$`),
	// Per-shard data dirs: cmdr-e2e-data-<shard>-<pid>
	regexp.MustCompile(`^cmdr-e2e-data-(?:mtp|nonmtp\d+)-\d+$`),
	// Per-shard fixture trees: cmdr-e2e-fixtures-e2e-<shard>-<pid>-<ts>
	regexp.MustCompile(`^cmdr-e2e-fixtures-e2e-[a-z0-9]+-\d+-\d+$`),
	// The run's virtual MTP backing dir: cmdr-mtp-e2e-fixtures-<pid>
	regexp.MustCompile(`^cmdr-mtp-e2e-fixtures-\d+$`),
	// Playwright control sockets: tauri-playwright-<shard>-<pid>.sock
	regexp.MustCompile(`^tauri-playwright-[a-z0-9]+-\d+\.sock$`),
	// The Linux lane's fixture root: cmdr-e2e-<ms timestamp>
	regexp.MustCompile(`^cmdr-e2e-\d+$`),

	// From here on: scratch a test removes itself, left only by a run that was killed. ❌ No
	// pattern over every `TestDir` (`cmdr_<label>_<random>`): a hand-made `cmdr_photos_backup`
	// has that shape. Name the label instead.

	// Viewer specs' single files: cmdr-viewer-<label>-<pid>.txt
	regexp.MustCompile(`^cmdr-viewer-(?:selection|text-cursor)-\d+\.txt$`),
	// The demo engine's journal: cmdr-demo-operation-log-<pid>-<n>.db, with SQLite's two companions
	regexp.MustCompile(`^cmdr-demo-operation-log-\d+-\d+\.db(?:-wal|-shm)?$`),
	// A Rust test process's scratch root: cmdr-unit-test-data-<pid>-<random>. The bare name is
	// the folder older checkouts share; a run adds to it, so an old one has no run in it.
	regexp.MustCompile(`^cmdr-unit-test-data(?:-\d+-[0-9a-f]{16})?$`),
	// Git fixtures, which a failing test keeps on purpose: cmdr_git_<module>_<name>_<pid>_<n>_<nanos>
	regexp.MustCompile(`^cmdr_git_.+_\d+_\d+_\d{19}$`),
}

// checkRandomlyNamedScratch is the same kind of test scratch, named by a label and six random
// characters. ❌ Never a wildcard for the whole label, for the reason above.
var checkRandomlyNamedScratch = []*regexp.Regexp{
	// `mkdtemp` folders: cmdr-<label>-<random>
	regexp.MustCompile(`^cmdr-(?:boot-guard|port-file-test|plugin-client|e2e-askpass|viewer-(?:hscroll|tail|enc|regex))-[A-Za-z0-9]{6}$`),
	// `TestDir`s seen to outlive killed runs: cmdr_<label>_<random>
	regexp.MustCompile(`^cmdr_(?:extract-rollback|restic_(?:[a-z_]+_source|oracle_[a-z]+|count_plan|routing)|[a-z]+_cancel_dst|trash_test_[a-z_]+|write-sequences|deep-tree-[a-z-]+|inspect_xlsx_flips)_[A-Za-z0-9]{6}$`),
}

// endsInAWordOrDate matches six characters a person may well have typed themselves:
// `cmdr-plugin-client-backup`, `cmdr-plugin-client-202612`. About one random suffix in 180
// reads like that too, and that leftover stays: keeping something is the cheap mistake.
var endsInAWordOrDate = regexp.MustCompile(`[-_](?:[a-z]{6}|[0-9]{6})$`)

// checkArtifactIsSweepable reports whether a bare /tmp entry name is a run-scoped test-lane
// artifact. Name only: age and owner are the caller's half of the decision.
func checkArtifactIsSweepable(name string) bool {
	for _, re := range checkRunScopedArtifacts {
		if re.MatchString(name) {
			return true
		}
	}
	if endsInAWordOrDate.MatchString(name) {
		return false
	}
	for _, re := range checkRandomlyNamedScratch {
		if re.MatchString(name) {
			return true
		}
	}
	return false
}

// sweepStaleCheckArtifacts collects the leftovers in /tmp that are older than
// [checkArtifactMaxAge]. Called at the start of a lane, where a failure to tidy up is
// never worth reporting: every error is swallowed, exactly as the per-test
// instrumentation swallows its own.
func sweepStaleCheckArtifacts(now time.Time) int {
	return sweepStaleCheckArtifactsIn(os.TempDir(), now)
}

// sweepStaleCheckArtifactsIn is [sweepStaleCheckArtifacts] against a named directory, so a
// test can age real files without writing into the machine's /tmp.
func sweepStaleCheckArtifactsIn(dir string, now time.Time) int {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return 0
	}
	cutoff := now.Add(-checkArtifactMaxAge)
	removed := 0
	for _, entry := range entries {
		if !checkArtifactIsSweepable(entry.Name()) {
			continue
		}
		info, err := entry.Info()
		// A modification time we can't read means we can't tell a leftover from a
		// live run's file, and keeping something too long is the cheap mistake.
		if err != nil || !info.ModTime().Before(cutoff) {
			continue
		}
		// `/tmp` is everyone's: another account's leftover is that account's to collect, and
		// trying anyway (as root, or in a folder it left open to all) would empty it.
		if !ownedByThisUser(info) {
			continue
		}
		if removeCheckArtifact(filepath.Join(dir, entry.Name())) == nil {
			removed++
		}
	}
	return removed
}

// removeCheckArtifact removes one leftover. On macOS a killed Trash test leaves its file
// Locked (`uchg`), which refuses the removal, so a refusal clears that flag inside the
// leftover (never through a link: `chflags -R` doesn't follow them) and tries once more.
func removeCheckArtifact(path string) error {
	err := os.RemoveAll(path)
	if err == nil || runtime.GOOS != "darwin" {
		return err
	}
	if exec.Command("chflags", "-R", "-P", "nouchg", path).Run() != nil {
		return err
	}
	return os.RemoveAll(path)
}
