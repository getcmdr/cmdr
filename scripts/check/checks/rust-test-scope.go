package checks

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
)

// The Rust test scope: which workspace members' tests a change can affect, so a
// test lane runs those and skips the rest. Two halves, both here:
//
//   - COMPUTE (`ComputeRustTestScope`, behind `--print-rust-test-scope`): classify
//     every changed path against `rustTestScopeRules`, seed the members that own or
//     read it, and close the set over reverse dependencies from `cargo metadata`
//     (normal, build, AND dev edges: a crate whose tests use a changed crate is
//     affected too). Anything it can't place answers "all".
//   - CONSUME (`rustTestScopeFromEnv`, read by `runNextestLane`): the
//     `CMDR_RUST_TEST_SCOPE` value becomes a nextest `package(=…)` filterset ANDed
//     onto the lane's own filter. Unset means everything, which is the default.
//     Rustdoc documents the same crates (`desktop-rust-rustdoc-scope.go`).
//
// ❗ The build stays workspace-wide (`HostCargoLaneArgs`); only the RUN narrows. A
// `-p` build resolves features differently and thrashes the shared `target/`
// (`DETAILS.md` § "Why the cargo lanes stay on `--workspace`").
//
// The failure mode this file exists to rule out is a green run that never ran a
// test the change could break. So every doubt resolves to "all": an unknown path,
// a git or cargo error, an empty env value. `rust-test-scope_test.go` pins the rule
// table to the tree (every out-of-crate read the Rust sources make is classified,
// every `rust` CI filter path is classified, and every rule is reachable).

// rustTestScopeAll and rustTestScopeNone are the two non-list values of the scope.
const (
	rustTestScopeAll  = "all"
	rustTestScopeNone = "none"
)

// RustTestScope is the set of workspace members whose tests a change can affect.
//
// The zero value runs everything, so a lane nobody scoped behaves as it always did.
type RustTestScope struct {
	// Narrowed is false for "every test runs", today's behavior and the safe
	// answer. True means only Packages run.
	Narrowed bool
	// Packages are the affected members' package names, sorted. Empty with
	// Narrowed means no member is affected, and the lane skips.
	Packages []string
}

// String renders the scope the way `CMDR_RUST_TEST_SCOPE` takes it.
func (s RustTestScope) String() string {
	if !s.Narrowed {
		return rustTestScopeAll
	}
	if len(s.Packages) == 0 {
		return rustTestScopeNone
	}
	return strings.Join(s.Packages, " ")
}

// selectsNothing reports whether the scope affects no member at all.
func (s RustTestScope) selectsNothing() bool {
	return s.Narrowed && len(s.Packages) == 0
}

// includes reports whether the scope runs the given package's tests.
func (s RustTestScope) includes(pkg string) bool {
	if !s.Narrowed {
		return true
	}
	for _, p := range s.Packages {
		if p == pkg {
			return true
		}
	}
	return false
}

// nextestFilter is the filterset for the scope, or "" when it runs everything.
// `=` makes each match exact, so `cmdr` can't also select `cmdr-fs`.
func (s RustTestScope) nextestFilter() string {
	if !s.Narrowed {
		return ""
	}
	clauses := make([]string, 0, len(s.Packages))
	for _, p := range s.Packages {
		clauses = append(clauses, "package(="+p+")")
	}
	return strings.Join(clauses, " + ")
}

// note is the suffix a lane's success message carries, so a CI log says a green
// run was a scoped one.
func (s RustTestScope) note() string {
	if !s.Narrowed {
		return ""
	}
	return fmt.Sprintf(" (scoped to %d %s: %s)", len(s.Packages),
		Pluralize(len(s.Packages), "crate", "crates"), strings.Join(s.Packages, ", "))
}

// scopedNextestFilter ANDs the scope onto a lane's own filter. Both sides are
// parenthesised: a lane filter is a `+` union, and `&` binds tighter.
func scopedNextestFilter(laneFilter string, scope RustTestScope) string {
	scopeFilter := scope.nextestFilter()
	switch {
	case scopeFilter == "":
		return laneFilter
	case laneFilter == "":
		return scopeFilter
	default:
		return "(" + laneFilter + ") & (" + scopeFilter + ")"
	}
}

// errRustTestScopeSelectsNothing is what `runNextestLane` returns, with a nil lane,
// when the scope affects no member: there's nothing to build or run.
var errRustTestScopeSelectsNothing = errors.New("no workspace crate is affected by this change")

// rustLaneNotRun is the verdict for a lane `runNextestLane` didn't hand back: a
// skip when the scope selected nothing, else the build error as it came.
func rustLaneNotRun(err error) (CheckResult, error) {
	if errors.Is(err, errRustTestScopeSelectsNothing) {
		return Skipped(fmt.Sprintf("%s (%s=%s)", errRustTestScopeSelectsNothing, RustTestScopeEnv, rustTestScopeNone)), nil
	}
	return CheckResult{}, err
}

// parseRustTestScope parses a scope value against the workspace's package names.
func parseRustTestScope(raw string, members []string) (RustTestScope, error) {
	fields := strings.FieldsFunc(raw, func(r rune) bool { return r == ' ' || r == ',' || r == '\n' || r == '\t' })
	if len(fields) == 0 || (len(fields) == 1 && fields[0] == rustTestScopeAll) {
		return RustTestScope{}, nil
	}
	if len(fields) == 1 && fields[0] == rustTestScopeNone {
		return RustTestScope{Narrowed: true}, nil
	}
	pkgs, err := rustTestScopePackages(raw, fields, members)
	if err != nil {
		return RustTestScope{}, err
	}
	return RustTestScope{Narrowed: true, Packages: pkgs}, nil
}

// rustTestScopePackages validates a scope's package list: sorted, deduplicated,
// and every name a workspace member.
func rustTestScopePackages(raw string, fields, members []string) ([]string, error) {
	known := make(map[string]bool, len(members))
	for _, m := range members {
		known[m] = true
	}
	seen := make(map[string]bool, len(fields))
	var unknown []string
	for _, f := range fields {
		if f == rustTestScopeAll || f == rustTestScopeNone {
			return nil, fmt.Errorf("%s=%q mixes %q with other values; it's %q, %q, or a list of crates",
				RustTestScopeEnv, raw, f, rustTestScopeAll, rustTestScopeNone)
		}
		if !known[f] {
			unknown = append(unknown, f)
			continue
		}
		seen[f] = true
	}
	if len(unknown) > 0 {
		return nil, fmt.Errorf("%s names %s, which %s no workspace member; refusing to run a scope that would silently drop %s",
			RustTestScopeEnv, strings.Join(unknown, ", "), Pluralize(len(unknown), "is", "are"), Pluralize(len(unknown), "it", "them"))
	}
	pkgs := make([]string, 0, len(seen))
	for p := range seen {
		pkgs = append(pkgs, p)
	}
	sort.Strings(pkgs)
	return pkgs, nil
}

// ── Compute ───────────────────────────────────────────────────────────────────

// rustScopeEffect is what a changed path does to the scope.
type rustScopeEffect int

const (
	// scopeAll: the path can change any test's outcome (toolchain, lockfile,
	// manifests, the runner, the fixture servers).
	scopeAll rustScopeEffect = iota
	// scopeOwner: the path belongs to a member's tree, which seeds that member.
	// A path under the glob that's in NO member (a crate not yet in the
	// workspace) answers "all".
	scopeOwner
	// scopeReaders: the named members read this path (an `include_str!`, a
	// fixture, a build script input), so they're seeded, plus the owning member
	// if the path sits inside one.
	scopeReaders
	// scopeNothing: no Rust test or build reads the path.
	scopeNothing
)

// rustScopeRule classifies the changed paths a glob matches. First match wins.
type rustScopeRule struct {
	Glob    string
	Effect  rustScopeEffect
	Readers []string // scopeReaders only: the package names that read it
	Why     string
}

// rustTestScopeRules is the whole classification, in order, first match wins. A
// path no rule matches answers "all".
//
// `rust-test-scope_test.go` keeps it honest: every out-of-crate path a Rust source
// names (`include_str!`, a `CARGO_MANIFEST_DIR` join, a build script's
// `rerun-if-changed`) must classify to a rule that tests its reader, every path
// in ci.yml's `rust` filter must classify, every rule must be reachable past the
// ones above it, and every reader must be a member.
var rustTestScopeRules = []rustScopeRule{
	// Agent docs first: no Rust test or build reads one (the scanner test proves
	// it), and the `rust` filter and `agentDocExclusions` skip them too.
	{Glob: "**/CLAUDE.md", Effect: scopeNothing, Why: "agent docs; no Rust test or build reads one"},
	{Glob: "**/DETAILS.md", Effect: scopeNothing, Why: "agent docs; no Rust test or build reads one"},

	// The safety valves. Each can change what any member compiles to or how any
	// test runs.
	{Glob: "Cargo.toml", Effect: scopeAll, Why: "the workspace manifest: members, patches, profiles, lints"},
	{Glob: "crates/*/Cargo.toml", Effect: scopeAll, Why: "a member manifest; a feature or dependency change re-unifies features for the whole workspace build"},
	{Glob: "apps/desktop/src-tauri/Cargo.toml", Effect: scopeAll, Why: "the app's manifest; a feature or dependency change re-unifies features for the whole workspace build"},
	{Glob: "Cargo.lock", Effect: scopeAll, Why: "the resolved dependency versions every member builds against"},
	{Glob: "rust-toolchain.toml", Effect: scopeAll, Why: "the compiler every member builds with"},
	{Glob: ".mise.toml", Effect: scopeAll, Why: "tool versions (cargo-nextest, Go, Node) the lanes run with"},
	{Glob: ".cargo/config.toml", Effect: scopeAll, Why: "cargo's own config, read on every call"},
	{Glob: ".config/nextest.toml", Effect: scopeAll, Why: "nextest's per-test caps, retries, and groups"},
	{Glob: "vendor/**", Effect: scopeAll, Why: "patched third-party crates, swapped in for the whole graph via `[patch.crates-io]`"},
	{Glob: "apps/desktop/test/nfs-servers/**", Effect: scopeAll, Why: "a fixture server the integration lanes run against"},
	{Glob: "apps/desktop/test/s3-servers/**", Effect: scopeAll, Why: "a fixture server the integration lanes run against"},
	{Glob: "apps/desktop/test/sftp-servers/**", Effect: scopeAll, Why: "a fixture server the integration lanes run against"},
	{Glob: "apps/desktop/test/smb-servers/**", Effect: scopeAll, Why: "a fixture server the integration lanes run against"},
	{Glob: "apps/desktop/test/webdav-servers/**", Effect: scopeAll, Why: "a fixture server the integration lanes run against"},
	{Glob: ".github/workflows/ci.yml", Effect: scopeAll, Why: "defines how the Rust lanes run"},
	{Glob: ".github/workflows/rust-lane.yml", Effect: scopeAll, Why: "defines how the Linux Rust lane runs"},
	{Glob: ".github/workflows/rust-fixtures-lane.yml", Effect: scopeAll, Why: "defines how the fixtures Rust lane runs"},
	{Glob: ".github/workflows/macos-lane.yml", Effect: scopeAll, Why: "defines how the macOS Rust lane runs"},
	{Glob: ".github/workflows/windows-lane.yml", Effect: scopeAll, Why: "defines how the Windows Rust lane runs"},
	{Glob: "scripts/windows-test-baseline/**", Effect: scopeAll, Why: "the Windows lane's shards, ratchet, and known-failures list; a list edit has to be judged against every crate"},
	// The composite actions the Rust lane files use; another action (say `light-cache`) has no
	// rule, so it falls through to the unknown-path `all`, which only ever widens.
	{Glob: ".github/actions/free-disk-if-small/**", Effect: scopeAll, Why: "a composite action the Rust lanes use"},
	{Glob: ".github/actions/pinned-rust-toolchain/**", Effect: scopeAll, Why: "a composite action the Rust lanes use (the compiler they build with)"},
	{Glob: ".github/actions/windows-rust-setup/**", Effect: scopeAll, Why: "a composite action the Windows lanes use (the compiler they build with)"},
	{Glob: ".github/actions/tauri-linux-deps/**", Effect: scopeAll, Why: "a composite action the Rust lanes use (the system libraries they link)"},
	{Glob: ".github/actions/wasm-toolchain/**", Effect: scopeAll, Why: "a composite action the Rust lanes use"},
	{Glob: ".github/actions/rust-test-scope/**", Effect: scopeAll, Why: "computes this very scope in the Rust lanes"},
	{Glob: ".github/actions/install-mise/**", Effect: scopeAll, Why: "a composite action the Rust lanes use (installs the `.mise.toml` tools they run with)"},
	{Glob: ".github/actions/fseventsd-health/**", Effect: scopeNothing, Why: "checks the M1's `fseventsd` before the macOS lane builds; no test reads it"},
	{Glob: ".github/actions/lane-marker/**", Effect: scopeNothing, Why: "saves the lane's marker after its last check; no test reads it"},
	{Glob: "clippy.toml", Effect: scopeNothing, Why: "clippy's config; it changes lints, never a test's outcome"},
	{Glob: "rustfmt.toml", Effect: scopeNothing, Why: "rustfmt's config; it changes formatting checks, never a test's outcome"},
	{Glob: "deny.toml", Effect: scopeNothing, Why: "the notices and license policy the Linux lane's third-party-notices check reads, not a test"},
	{Glob: "pnpm-lock.yaml", Effect: scopeNothing, Why: "the npm lockfile; the Linux lane's notices check reads it, no Rust test does"},
	{Glob: "THIRD-PARTY-NOTICES.md", Effect: scopeNothing, Why: "checked by the notices check, embedded by no crate"},
	{Glob: "apps/desktop/src/lib/licensing/third-party-packages.gen.json", Effect: scopeNothing, Why: "the frontend's generated notices list, checked by the notices check"},
	{Glob: "fuzz/Cargo.lock", Effect: scopeNothing, Why: "the fuzz workspace's lockfile, which `desktop-rust-fuzz-lock-in-step` compares; no workspace test reads it"},
	{Glob: "fuzz/Cargo.toml", Effect: scopeNothing, Why: "the fuzz crate's manifest, which `desktop-rust-fuzz-targets-compile` compiles; no workspace test reads it"},
	{Glob: "fuzz/fuzz_targets/**", Effect: scopeNothing, Why: "the fuzz targets, which `desktop-rust-fuzz-targets-compile` compiles; outside the workspace, so no workspace test reads them"},
	// The runner's data only a check reads. Local runs tighten these lists by themselves, so they
	// ride along in many branches. Each is named: a new file stays under the valve below until
	// somebody looked at who reads it. `TestNoRustTestLaneReadsAListTheScopeIgnores` holds the claim.
	{Glob: "scripts/check/checks/a11y-coverage-allowlist.json", Effect: scopeNothing, Why: "only the `a11y-coverage` check reads it"},
	{Glob: "scripts/check/checks/app-globals-allowlist.json", Effect: scopeNothing, Why: "only the `app-globals` check reads it"},
	{Glob: "scripts/check/checks/app-path-native-crossing-allowlist.json", Effect: scopeNothing, Why: "only the `app-path-native-crossing` check reads it"},
	{Glob: "scripts/check/checks/app-path-std-bridge-allowlist.json", Effect: scopeNothing, Why: "only the `app-path-std-bridge` check reads it"},
	{Glob: "scripts/check/checks/claude-md-length-allowlist.json", Effect: scopeNothing, Why: "only the `claude-md-length` check reads it"},
	{Glob: "scripts/check/checks/desktop-bundle-size-baseline.json", Effect: scopeNothing, Why: "only the `desktop-bundle-size` check reads it"},
	{Glob: "scripts/check/checks/desktop-i18n-doc-citations-allowlist.json", Effect: scopeNothing, Why: "only the `desktop-i18n-doc-citations` check reads it"},
	{Glob: "scripts/check/checks/desktop-ipc-unused-allowlist.json", Effect: scopeNothing, Why: "only the `desktop-ipc-unused` check reads it"},
	{Glob: "scripts/check/checks/docs-reachable-allowlist.json", Effect: scopeNothing, Why: "only the `docs-reachable` check reads it"},
	{Glob: "scripts/check/checks/e2e-duration-allowlist.json", Effect: scopeNothing, Why: "only the E2E duration gate (`e2e-durations.go`) reads it"},
	{Glob: "scripts/check/checks/file-length-allowlist.json", Effect: scopeNothing, Why: "only the `file-length` check reads it"},
	{Glob: "scripts/check/checks/invariant-density-allowlist.json", Effect: scopeNothing, Why: "only the `invariant-density` check reads it"},
	{Glob: "scripts/check/checks/jscpd-frontend-allowlist.json", Effect: scopeNothing, Why: "only the frontend `jscpd` check reads it"},
	{Glob: "scripts/check/checks/jscpd-rust-allowlist.json", Effect: scopeNothing, Why: "only the Rust `jscpd` check reads it"},
	{Glob: "scripts/check/checks/lock-poison-allowlist.json", Effect: scopeNothing, Why: "only the `lock-poison` check reads it"},
	{Glob: "scripts/check/checks/macos-symbol-floor-allowlist.json", Effect: scopeNothing, Why: "only the `desktop-macos-symbol-floor` check reads it"},
	{Glob: "scripts/check/checks/member-coverage-allowlist.json", Effect: scopeNothing, Why: "only the `workspace-member-coverage` check reads it"},
	{Glob: "scripts/check/checks/module-cycles-allowlist.json", Effect: scopeNothing, Why: "only the `module-cycles` check reads it"},
	{Glob: "scripts/check/checks/module-pairs-allowlist.json", Effect: scopeNothing, Why: "only the `module-pairs` check reads it"},
	{Glob: "scripts/check/checks/operations-removals-allowlist.json", Effect: scopeNothing, Why: "only the `operations-removals` check reads it"},
	{Glob: "scripts/check/checks/os-test-gate-reason-allowlist.json", Effect: scopeNothing, Why: "only the `os-test-gate-reason` check reads it"},
	{Glob: "scripts/check/checks/platform-cfg-placement-allowlist.json", Effect: scopeNothing, Why: "only the `platform-cfg-placement` check reads it"},
	{Glob: "scripts/check/checks/property-mutants-allowlist.json", Effect: scopeNothing, Why: "only the `property-mutants` check reads it"},
	{Glob: "scripts/check/checks/scorecard-local-baseline.json", Effect: scopeNothing, Why: "only the `scorecard-local` check reads it"},
	{Glob: "scripts/check/checks/ui-primitive-coverage-allowlist.json", Effect: scopeNothing, Why: "only the `ui-primitive-coverage` check reads it"},
	{Glob: "scripts/check/checks/website-bundle-size-baseline.json", Effect: scopeNothing, Why: "only the `website-bundle-size` check reads it"},
	{Glob: "scripts/check/checks/index-crate-isolation-ceilings.go", Effect: scopeNothing, Why: "the public-surface numbers only `index-crate-isolation` reads"},
	{Glob: "scripts/check/**", Effect: scopeAll, Why: "the check runner that builds and runs the tests, this scope logic included"},
	{Glob: "scripts/check.sh", Effect: scopeAll, Why: "the check runner's entry point"},

	// Paths inside one member's tree that ANOTHER member's tests read. The owner
	// is seeded too.
	{Glob: "crates/cmdr-menu/src/**", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app embeds the menu bar's definition and ids (`menu/menu_items_test.rs`, `menu/macos_appkit.rs`, `menu/context_menu_icons_test.rs`), and the native-strings test walks the whole crate's sources for message keys (`intl/native_strings.rs`)"},
	{Glob: "crates/cmdr-tools/src/**", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app's tests scan the tools' sources for events, the GUID probe, and the visit signal (`agent_cells/chat/capability_tests.rs`, `network_cells/guid_probe_reach_test.rs`, `tool_cells/visit_signal_tests.rs`), and embed the `tools/list` fixture (`mcp/tests/`)"},
	{Glob: "crates/cmdr-cli/src/verbs.json", Effect: scopeReaders, Readers: []string{"cmdr-tools"},
		Why: "`cmdr-tools` writes it from the tool table, and its test compares the two (`cli/tests.rs`)"},
	{Glob: "crates/cmdr-agent/src/**", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app's tests scan the assistant's sources for the GUID probe and the visit signal (`network_cells/guid_probe_reach_test.rs`, `tool_cells/visit_signal_tests.rs`)"},
	{Glob: "crates/cmdr-fs/src/archive_format.rs", Effect: scopeReaders, Readers: []string{"cmdr-about"},
		Why: "`cmdr-about`'s type-claim test parses the browsable-suffix table so its archive extensions can't drift from it (`sniff.rs`)"},
	{Glob: "crates/cmdr-fs/src/volume/mod.rs", Effect: scopeReaders, Readers: []string{"cmdr-operations"},
		Why: "`cmdr-operations`' forwarding test parses the `Volume` trait so a method added without a forwarding arm fails (`transfer/volume/forward_volume_tests.rs`)"},
	{Glob: "crates/cmdr-operations/tests/backend_suites/*_test_support.rs", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app compiles the transfer scenarios for its phone cells (`operations_host/backend_suites/mod.rs`)"},
	{Glob: "fuzz/seeds/write_sequences/**", Effect: scopeReaders, Readers: []string{"cmdr-operations"},
		Why: "the generated-sequences replay reads each committed seed file, and a sync test holds them to the programs `fuzzing/seeds.rs` lists"},
	{Glob: "crates/cmdr-archive/test-fixtures/rar/**", Effect: scopeReaders, Readers: []string{"cmdr-operations", "cmdr"},
		Why: "the copy engine's one-pass and batch tests copy out of real RAR fixtures (`transfer/volume/sequential_batch_tests.rs`, `copy_sequential_batch_tests.rs`, `strategy_sequential_tests.rs`), and the agent grants' tests open a split one (`tool_cells/granted_escape_tests.rs`)"},

	// Paths outside every member that a member's tests or build read.
	{Glob: "docs/cli-reference.md", Effect: scopeReaders, Readers: []string{"cmdr-cli"},
		Why: "`reference.rs` holds the page to what the command says"},
	{Glob: "CHANGELOG.md", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "`whats_new` embeds it and a test parses it"},
	{Glob: "apps/desktop/src/lib/commands/command-ids.ts", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app's `build.rs` generates the breadcrumb vocabulary from it, and a drift test embeds it"},
	{Glob: "apps/desktop/src/lib/demo/engine-command-names.ts", Effect: scopeReaders, Readers: []string{"cmdr-demo"},
		Why: "the browser engines' command drift guard reads the demo's copy of their lists (`cmdr-demo/src/engine_command_names_test.rs`)"},
	{Glob: "apps/desktop/src/lib/file-explorer/drag/drag-drop.ts", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the capability test pins the temp drag image's `fs` scope to the frontend's file prefix (`capabilities.rs`)"},
	{Glob: "apps/desktop/src/lib/ipc/bindings.ts", Effect: scopeReaders, Readers: []string{"cmdr", "cmdr-demo"},
		Why: "the app's IPC tests compare against the generated bindings (`ipc.rs`), and the browser listing engine's event drift guard embeds them (`cmdr-demo/src/events_test.rs`)"},
	{Glob: "apps/desktop/src/lib/logging/bridge-redaction-cases.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the frontend-bridge redaction test embeds the shared case table (`redact/fe_bridge_tests.rs`)"},
	{Glob: "apps/desktop/src/lib/logging/error-templates.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the backend embeds the frontend's own error texts to know which lines may be signed (`logging/signature.rs`)"},
	{Glob: "apps/desktop/src/lib/logging/log-markers.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the frontend-bridge redaction test embeds the marker vocabulary (`redact/fe_bridge_tests.rs`)"},
	{Glob: "scripts/release-assets/testdata/v0.61.0/latest.json", Effect: scopeReaders, Readers: []string{"cmdr-update-manifest"},
		Why: "the manifest reader's history tests read the release writer's published `latest.json` (`cmdr-update-manifest/src/tests.rs`)"},
	{Glob: "scripts/release-assets/testdata/v0.61.0/latest.built.json", Effect: scopeReaders, Readers: []string{"cmdr", "cmdr-update-manifest"},
		Why: "the manifest reader's tests and the plugin mirror test read the release writer's output (`cmdr-update-manifest/src/tests.rs`, `updater/manifest.rs`)"},
	{Glob: "scripts/release-assets/testdata/v0.61.0/latest.xz-on.json", Effect: scopeReaders, Readers: []string{"cmdr-update-manifest"},
		Why: "the manifest reader's tests hold the writer's output with xz updates on to what each shipped version reads (`cmdr-update-manifest/src/tests.rs`)"},
	{Glob: "apps/desktop/src/lib/platform/conventions-on.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the platform conventions test pins the frontend's copy of the cross-target table (`platform/conventions.rs`)"},
	{Glob: "apps/desktop/src/lib/servers/share-list-path-cases.json", Effect: scopeReaders, Readers: []string{"cmdr-network"},
		Why: "the share-list path tests embed the shared path-grammar cases (`crates/cmdr-network/src/share_list_path_test.rs`)"},
	{Glob: "apps/desktop/src/lib/settings/types.ts", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the error report's triage-settings test checks every listed key is a setting id (`error_reporter/triage_settings.rs`)"},
	{Glob: "apps/desktop/src/lib/units/drive-figure-cases.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the space poller's tests embed the shared drive-figure table (`space_poller/readout.rs`)"},
	{Glob: "apps/desktop/src/lib/units/free-percent-cases.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the space poller's band tests embed the shared free-percent cases (`space_poller/readout.rs`)"},
	{Glob: "apps/desktop/src/lib/intl/messages/**", Effect: scopeReaders, Readers: []string{"cmdr", "cmdr-agent"},
		Why: "the native-string resolver's tests read the message catalogs (`intl/resolve.rs`), and the assistant's private-text test reads them (`cmdr-agent/src/private_text/tests.rs`)"},
	{Glob: "apps/desktop/src/lib/intl/platform-select-cases.json", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the native-strings test embeds the shared platform-select resolution table (`intl/native_strings.rs`)"},
	{Glob: "apps/desktop/src/lib/ask-cmdr/ask-cmdr-tool-label-keys.ts", Effect: scopeReaders, Readers: []string{"cmdr-tools"},
		Why: "the agent view tests read the tool-label key list (`cmdr-tools/src/tests/agent_view_tests.rs`)"},
	{Glob: "apps/desktop/test/fixtures/encodings/**", Effect: scopeReaders, Readers: []string{"cmdr", "cmdr-tools"},
		Why: "the encoding-inspect tests read these fixtures (`cmdr-tools/src/read/inspect/tests.rs`)"},
	{Glob: "apps/desktop/src-tauri/resources/bin/cmdr", Effect: scopeReaders, Readers: []string{"cmdr", "cmdr-cli"},
		Why: "`cmdr-cli` holds the script's list of verbs to its own, and runs the script end to end"},
	{Glob: "apps/desktop/scripts/download-llama-server.go", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the app's `build.rs` reruns on it"},
	{Glob: "apps/website/public/mdm/**", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the managed-policy drift guards embed the public MDM files (`managed_policy/`)"},
	{Glob: "apps/website/src/lib/trust-mdm.ts", Effect: scopeReaders, Readers: []string{"cmdr"},
		Why: "the managed-policy drift guards embed the `/trust` key list (`managed_policy/`)"},
	{Glob: "apps/website/public/theme.schema.json", Effect: scopeReaders, Readers: []string{"cmdr-theme"},
		Why: "the theme key table's drift tests diff the schema it generates (`cmdr-theme/src/generated_tests.rs`)"},
	{Glob: "apps/website/src/lib/theme-reference.generated.json", Effect: scopeReaders, Readers: []string{"cmdr-theme"},
		Why: "the theme key table's drift tests diff the reference data it generates (`cmdr-theme/src/generated_tests.rs`)"},
	{Glob: "apps/desktop/src/lib/theme/theme-keys.generated.json", Effect: scopeReaders, Readers: []string{"cmdr-theme"},
		Why: "the theme key table's drift tests diff the desktop key file it generates (`cmdr-theme/src/generated_tests.rs`)"},
	{Glob: "scripts/check-a11y-contrast/testdata/builtin-themes.resolved.json", Effect: scopeReaders, Readers: []string{"cmdr-theme"},
		Why: "the theme key table's drift tests diff the contrast checker's seeded inputs (`cmdr-theme/src/generated_tests.rs`)"},
	{Glob: "scripts/check-a11y-contrast/testdata/house-snapshot.golden.json", Effect: scopeReaders, Readers: []string{"cmdr-theme"},
		Why: "the theme key table's defaults test compares its house values with the house snapshot (`cmdr-theme/src/generated_tests.rs`)"},

	// The members' own trees. A test checks every member sits under one of these.
	{Glob: "crates/**", Effect: scopeOwner, Why: "a member crate's own tree"},
	{Glob: "apps/desktop/src-tauri/**", Effect: scopeOwner, Why: "the app crate's own tree"},

	// Trees no Rust test or build reads. Kept to the ones that are certain and
	// commonly touched; anything left out answers "all", which only costs time.
	{Glob: "apps/desktop/src/**", Effect: scopeNothing, Why: "the Svelte frontend; the files the Rust side reads are classified above"},
	{Glob: "apps/desktop/static/**", Effect: scopeNothing, Why: "frontend static assets"},
	{Glob: "apps/desktop/test/e2e-playwright/**", Effect: scopeNothing, Why: "the Playwright E2E suite, run by its own lane"},
	{Glob: "apps/desktop/test/e2e-shared/**", Effect: scopeNothing, Why: "E2E helpers and fixtures, run by the E2E lanes"},
	{Glob: "apps/desktop/test/fixtures/**", Effect: scopeNothing, Why: "Svelte and i18n fixtures of the frontend's tests; the encoding ones the Rust side reads are classified above"},
	{Glob: "apps/desktop/scripts/**", Effect: scopeNothing, Why: "dev, i18n, capture, and E2E scripts; the one the app's `build.rs` runs is classified above"},
	{Glob: "apps/desktop/coverage-allowlist.json", Effect: scopeNothing, Why: "only the `svelte-tests` coverage gate reads it"},
	{Glob: "apps/desktop/eslint-plugins/**", Effect: scopeNothing, Why: "frontend lint rules"},
	{Glob: "apps/desktop/finder-extension/**", Effect: scopeNothing, Why: "the Swift Finder extension, compiled by `desktop-finder-extension-compile`, not by cargo"},
	{Glob: "apps/website/**", Effect: scopeNothing, Why: "the marketing site; the files the Rust side reads are classified above"},
	{Glob: "apps/api-server/**", Effect: scopeNothing, Why: "the Cloudflare Worker"},
	{Glob: "apps/analytics-dashboard/**", Effect: scopeNothing, Why: "the metrics dashboard"},
	{Glob: "scripts/build-demo-wasm.sh", Effect: scopeNothing, Why: "built and smoke-run by `desktop-rust-demo-wasm`, not by nextest"},
	{Glob: "scripts/build-demo-wasm/**", Effect: scopeNothing, Why: "built and smoke-run by `desktop-rust-demo-wasm`, not by nextest"},
	// Not its `testdata/`: `cmdr-theme` reads two files there (above), and the rest answers "all".
	{Glob: "scripts/check-a11y-contrast/*.go", Effect: scopeNothing, Why: "the contrast checker, run by its own check"},
	{Glob: "scripts/check-a11y-contrast/go.mod", Effect: scopeNothing, Why: "the contrast checker's module file"},
	{Glob: "scripts/check-a11y-contrast/README.md", Effect: scopeNothing, Why: "the contrast checker's docs"},
	{Glob: "AGENTS.md", Effect: scopeNothing, Why: "agent docs; no Rust test or build reads it"},
	{Glob: "docs/**", Effect: scopeNothing, Why: "docs"},
	{Glob: "brand/**", Effect: scopeNothing, Why: "brand assets"},
	{Glob: "eslint-plugins/**", Effect: scopeNothing, Why: "shared frontend lint rules"},
}

// rustCrateGraph is the slice of `cargo metadata --no-deps` the scope needs.
type rustCrateGraph struct {
	// dirs maps each member's package name to its repo-relative dir, slash form.
	dirs map[string]string
	// dependents maps a member to the members that depend on it directly, over
	// every edge kind (normal, build, dev) and every target.
	dependents map[string][]string
	// docDeps maps a member to the members a build of it (not its tests) compiles
	// directly: normal and build edges, no dev ones.
	docDeps map[string][]rustCrateDep
	// features maps a member to the features it declares.
	features map[string][]string
}

// rustCrateDep is one member's dependency on another.
type rustCrateDep struct {
	name string
	// renamed says the manifest gives it another name (`package = "…"`), so
	// `--features <name>/…` doesn't reach it.
	renamed bool
}

// cargoMetadataNoDeps is the slice of `cargo metadata --no-deps` JSON read here.
type cargoMetadataNoDeps struct {
	WorkspaceRoot string `json:"workspace_root"`
	Packages      []struct {
		Name         string `json:"name"`
		ManifestPath string `json:"manifest_path"`
		// Features maps each feature to what it turns on; only the names matter here.
		Features     map[string][]string `json:"features"`
		Dependencies []struct {
			Name string `json:"name"`
			// Kind is null for a normal dependency, else "dev" or "build".
			Kind string `json:"kind"`
			// Rename is the name the manifest uses when it isn't the package's.
			Rename string `json:"rename"`
			// Path is set for path dependencies only, which is every edge between
			// two members (a `workspace = true` dep resolves to its path here).
			Path string `json:"path"`
		} `json:"dependencies"`
	} `json:"packages"`
}

// loadRustCrateGraph asks cargo for the workspace graph. `--no-deps` lists the
// members with their declared dependencies and needs no resolution, so it's fast
// (~40 ms) and works offline.
func loadRustCrateGraph(rootDir string) (rustCrateGraph, error) {
	cmd := exec.Command("cargo", "metadata", "--no-deps", "--format-version", "1", "--offline")
	cmd.Dir = rootDir
	var stdout, stderr bytes.Buffer
	if err := RunCommandTo(cmd, &stdout, &stderr); err != nil {
		return rustCrateGraph{}, fmt.Errorf("cargo metadata: %w\n%s", err, indentOutput(stderr.String()))
	}
	return parseRustCrateGraph(stdout.Bytes())
}

// parseRustCrateGraph builds the graph from `cargo metadata --no-deps` JSON.
func parseRustCrateGraph(raw []byte) (rustCrateGraph, error) {
	var meta cargoMetadataNoDeps
	if err := json.Unmarshal(raw, &meta); err != nil {
		return rustCrateGraph{}, fmt.Errorf("couldn't parse cargo metadata: %w", err)
	}
	graph := rustCrateGraph{
		dirs: map[string]string{}, dependents: map[string][]string{},
		docDeps: map[string][]rustCrateDep{}, features: map[string][]string{},
	}
	byDir := map[string]string{}
	for _, p := range meta.Packages {
		rel, err := filepath.Rel(meta.WorkspaceRoot, filepath.Dir(p.ManifestPath))
		if err != nil || strings.HasPrefix(rel, "..") {
			return rustCrateGraph{}, fmt.Errorf("member %s sits outside the workspace root %s", p.Name, meta.WorkspaceRoot)
		}
		graph.dirs[p.Name] = filepath.ToSlash(rel)
		byDir[filepath.Clean(filepath.Dir(p.ManifestPath))] = p.Name
		for f := range p.Features {
			graph.features[p.Name] = append(graph.features[p.Name], f)
		}
	}
	for _, p := range meta.Packages {
		seen := map[string]bool{}
		for _, d := range p.Dependencies {
			if d.Path == "" {
				continue
			}
			dep, ok := byDir[filepath.Clean(d.Path)]
			if !ok || dep == p.Name {
				continue
			}
			if d.Kind != "dev" {
				graph.docDeps[p.Name] = append(graph.docDeps[p.Name], rustCrateDep{name: dep, renamed: d.Rename != ""})
			}
			if seen[dep] {
				continue
			}
			seen[dep] = true
			graph.dependents[dep] = append(graph.dependents[dep], p.Name)
		}
	}
	return graph, nil
}

// owner returns the member whose dir holds path (longest dir wins), or "".
func (g rustCrateGraph) owner(path string) string {
	best, bestLen := "", -1
	for name, dir := range g.dirs {
		if (dir == "." || strings.HasPrefix(path, dir+"/")) && len(dir) > bestLen {
			best, bestLen = name, len(dir)
		}
	}
	return best
}

// closeOverDependents returns the seeds plus every member that depends on one of
// them, transitively, sorted.
func (g rustCrateGraph) closeOverDependents(seeds map[string]bool) []string {
	affected := map[string]bool{}
	queue := make([]string, 0, len(seeds))
	for s := range seeds {
		queue = append(queue, s)
	}
	for len(queue) > 0 {
		next := queue[0]
		queue = queue[1:]
		if affected[next] {
			continue
		}
		affected[next] = true
		queue = append(queue, g.dependents[next]...)
	}
	out := make([]string, 0, len(affected))
	for name := range affected {
		out = append(out, name)
	}
	sort.Strings(out)
	return out
}

// matchRustScopeRule returns the first rule matching path, or nil.
func matchRustScopeRule(rules []rustScopeRule, path string) *rustScopeRule {
	for i := range rules {
		if matchGlob(rules[i].Glob, path) {
			return &rules[i]
		}
	}
	return nil
}

// rustScopeDecision is why one changed path moved the scope; printed to stderr so
// a CI log says why a run was full.
type rustScopeDecision struct {
	Path   string
	Seeds  []string
	All    bool
	Reason string
}

// affectedRustScope classifies each changed path and closes the seeds over
// reverse dependencies. Any path that answers "all" makes the whole scope "all";
// the decisions say which.
func affectedRustScope(graph rustCrateGraph, rules []rustScopeRule, changed []string) (RustTestScope, []rustScopeDecision) {
	seeds := map[string]bool{}
	var decisions []rustScopeDecision
	all := false
	for _, path := range changed {
		path = filepath.ToSlash(strings.TrimPrefix(path, "./"))
		if path == "" {
			continue
		}
		d := classifyRustScopePath(graph, rules, path)
		if d.All {
			all = true
		}
		for _, s := range d.Seeds {
			seeds[s] = true
		}
		if d.All || len(d.Seeds) > 0 {
			decisions = append(decisions, d)
		}
	}
	if all {
		return RustTestScope{}, decisions
	}
	return RustTestScope{Narrowed: true, Packages: graph.closeOverDependents(seeds)}, decisions
}

// classifyRustScopePath is one path's verdict.
func classifyRustScopePath(graph rustCrateGraph, rules []rustScopeRule, path string) rustScopeDecision {
	d := rustScopeDecision{Path: path}
	rule := matchRustScopeRule(rules, path)
	if rule == nil {
		d.All, d.Reason = true, "no rule classifies it, so it could be anything"
		return d
	}
	d.Reason = rule.Why
	switch rule.Effect {
	case scopeAll:
		d.All = true
	case scopeOwner:
		owner := graph.owner(path)
		if owner == "" {
			d.All, d.Reason = true, "under "+rule.Glob+" but in no workspace member"
			return d
		}
		d.Seeds = []string{owner}
	case scopeReaders:
		d.Seeds = append(d.Seeds, rule.Readers...)
		if owner := graph.owner(path); owner != "" {
			d.Seeds = append(d.Seeds, owner)
		}
	case scopeNothing:
	}
	return d
}

// ComputeRustTestScope answers `--print-rust-test-scope`. `base` is the git ref
// the change is measured against: the scope covers every path that differs
// between that tree and the working tree (committed, staged, unstaged, and
// untracked). In CI that's the tree being tested against the PR's base commit; a
// base that's behind only widens the scope. `base` "-" reads the changed paths
// from stdin instead, one per line. The notes say why, for stderr.
func ComputeRustTestScope(rootDir, base string, stdin io.Reader) (RustTestScope, []string, error) {
	var changed []string
	var err error
	if base == "-" {
		changed, err = readPathList(stdin)
	} else {
		changed, err = changedPathsSince(rootDir, base)
	}
	if err != nil {
		return RustTestScope{}, nil, err
	}
	graph, err := loadRustCrateGraph(rootDir)
	if err != nil {
		return RustTestScope{}, nil, err
	}
	scope, decisions := affectedRustScope(graph, rustTestScopeRules, changed)
	return scope, renderRustScopeNotes(scope, decisions, len(changed)), nil
}

// renderRustScopeNotes says what drove the scope: the paths that forced "all",
// or each seed's paths.
func renderRustScopeNotes(scope RustTestScope, decisions []rustScopeDecision, changedCount int) []string {
	notes := []string{fmt.Sprintf("%d changed %s", changedCount, Pluralize(changedCount, "path", "paths"))}
	for _, d := range decisions {
		switch {
		case !scope.Narrowed && d.All:
			notes = append(notes, fmt.Sprintf("all: %s (%s)", d.Path, d.Reason))
		case scope.Narrowed:
			notes = append(notes, fmt.Sprintf("%s: %s", strings.Join(d.Seeds, ", "), d.Path))
		}
	}
	return notes
}

// readPathList reads one path per line, skipping blanks.
func readPathList(r io.Reader) ([]string, error) {
	var paths []string
	scanner := bufio.NewScanner(r)
	for scanner.Scan() {
		if line := strings.TrimSpace(scanner.Text()); line != "" {
			paths = append(paths, line)
		}
	}
	return paths, scanner.Err()
}
