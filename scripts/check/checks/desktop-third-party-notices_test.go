package checks

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"
)

func TestParseDenyAllowList(t *testing.T) {
	// Shaped like the real deny.toml: trailing comments, an unrelated array
	// before the one we want, and a following section that must terminate it.
	deny := `
[licenses]
version = 2
unused-allowed-license = "deny"
allow = [
    "MIT",
    "Apache-2.0",
    "LicenseRef-BSL-1.1",       # Our own crate
    "bzip2-1.0.6",              # permissive BSD-style
]

[bans]
multiple-versions = "allow"
`
	got := parseDenyAllowList(deny)
	want := []string{"MIT", "Apache-2.0", "LicenseRef-BSL-1.1", "bzip2-1.0.6"}

	if len(got) != len(want) {
		t.Fatalf("got %d ids %v, want %d %v", len(got), got, len(want), want)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("id %d: got %q, want %q", i, got[i], want[i])
		}
	}
}

func TestParseDenyAllowListStopsAtTheClosingBracket(t *testing.T) {
	// A quoted string after the array must not be swept in; `[bans]` values
	// are not licenses.
	deny := `
allow = [
    "MIT",
]

[sources]
allow-git = ["https://github.com/vdavid/smb2"]
`
	got := parseDenyAllowList(deny)
	if len(got) != 1 || got[0] != "MIT" {
		t.Errorf("got %v, want exactly [MIT]", got)
	}
}

func TestParseDenyAllowListReturnsNothingWhenAbsent(t *testing.T) {
	// The caller turns this into a loud failure rather than generating a
	// notices file that silently credits nobody.
	if got := parseDenyAllowList("[bans]\nwildcards = \"deny\"\n"); len(got) != 0 {
		t.Errorf("got %v, want none", got)
	}
}

func TestSortPackagesIsCaseInsensitiveAndVersionStable(t *testing.T) {
	// Output has to be byte-stable or the check reports spurious drift.
	packages := []attributedPackage{
		{Name: "zlib", Version: "1.0"},
		{Name: "Inflector", Version: "0.11.4"},
		{Name: "adler2", Version: "2.0.1"},
		{Name: "Inflector", Version: "0.10.0"},
	}
	sortPackages(packages)

	want := []string{"adler2 2.0.1", "Inflector 0.10.0", "Inflector 0.11.4", "zlib 1.0"}
	for i, expected := range want {
		got := packages[i].Name + " " + packages[i].Version
		if got != expected {
			t.Errorf("position %d: got %q, want %q", i, got, expected)
		}
	}
}

func TestRenderNoticesIncludesEveryPackageAndText(t *testing.T) {
	rust := rustCollection{
		packages: []attributedPackage{
			{Name: "serde", Version: "1.0.228", License: "MIT OR Apache-2.0", URL: "https://github.com/serde-rs/serde"},
		},
		texts: []licenseText{
			{ID: "MIT", Text: "Copyright (c) Somebody\n\nPermission is hereby granted...", UsedBy: []string{"serde 1.0.228"}},
		},
	}
	npm := []attributedPackage{
		{Name: "@ark-ui/svelte", Version: "5.22.1", License: "MIT", URL: "https://ark-ui.com"},
	}

	out := string(renderNotices(rust.packages, npm, nil, rust.texts))

	for _, needle := range []string{
		"**serde** 1.0.228, MIT OR Apache-2.0, <https://github.com/serde-rs/serde>",
		"**@ark-ui/svelte** 5.22.1, MIT, <https://ark-ui.com>",
		"Copyright (c) Somebody",
		"Covers: serde 1.0.228",
		"- Rust crates: 1",
		"- npm packages: 1",
	} {
		if !strings.Contains(out, needle) {
			t.Errorf("rendered notices missing %q", needle)
		}
	}
}

func TestRenderNoticesOmitsTheUrlWhenUnknown(t *testing.T) {
	// One crate in the real graph has no repository; a bare `<>` would be a
	// dead link and `dead-links` would be right to complain.
	rust := rustCollection{packages: []attributedPackage{{Name: "mystery", Version: "1.0", License: "MIT"}}}
	out := string(renderNotices(rust.packages, nil, nil, rust.texts))

	if !strings.Contains(out, "- **mystery** 1.0, MIT\n") {
		t.Errorf("expected a URL-less entry, got:\n%s", out)
	}
	if strings.Contains(out, "<>") {
		t.Error("rendered an empty link target")
	}
}

func TestRenderNoticesIsDeterministic(t *testing.T) {
	rust := rustCollection{
		packages: []attributedPackage{{Name: "b", Version: "1", License: "MIT"}, {Name: "a", Version: "1", License: "MIT"}},
	}
	sortPackages(rust.packages)
	first := string(renderNotices(rust.packages, nil, nil, rust.texts))
	second := string(renderNotices(rust.packages, nil, nil, rust.texts))
	if first != second {
		t.Error("two renders of the same input differ")
	}
}

func TestCrateRelativeSourceStripsTheRegistryPrefix(t *testing.T) {
	// The whole point: two machines must render the same line. An absolute path
	// would bake in a home directory and a registry index hash, so the file
	// could never match between a Mac and the Linux runner.
	cases := []struct {
		name  string
		given string
		want  string
	}{
		{
			name:  "registry crate",
			given: "/Users/someone/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/miniz_oxide-0.8.9/LICENSE-MIT.md",
			want:  "LICENSE-MIT.md",
		},
		{
			name:  "vendored file nested inside a registry crate",
			given: "/home/runner/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/libmimalloc-sys-3.7.3/mimalloc/LICENSE",
			want:  "mimalloc/LICENSE",
		},
		{
			name:  "workspace crate resolves against the repo instead",
			given: "/repo/crates/fsevent-stream/LICENSE",
			want:  "crates/fsevent-stream/LICENSE",
		},
		{
			name:  "a clarified crate already reports crate-relative",
			given: "LICENSE.txt",
			want:  "LICENSE.txt",
		},
		{
			name:  "no source file at all",
			given: "",
			want:  "",
		},
	}
	for _, testCase := range cases {
		t.Run(testCase.name, func(t *testing.T) {
			if got := crateRelativeSource(testCase.given, "/repo"); got != testCase.want {
				t.Errorf("got %q, want %q", got, testCase.want)
			}
		})
	}
}

func TestCrateRelativeSourceFallsBackToTheFileName(t *testing.T) {
	// Somewhere neither under the repo nor in a registry: still no absolute
	// path in the generated file.
	if got := crateRelativeSource("/somewhere/else/LICENSE", "/repo"); got != "LICENSE" {
		t.Errorf("got %q, want %q", got, "LICENSE")
	}
}

func TestFirstDifferenceNamesTheFileAndTheFirstDifferingLine(t *testing.T) {
	got := firstDifference("NOTICES.md", []byte("a\nb\nc\nd\n"), []byte("a\nb\nX\nd\n"))
	for _, want := range []string{"NOTICES.md", "line 3", "committed: c", "generated: X"} {
		if !strings.Contains(got, want) {
			t.Errorf("firstDifference output lacks %q:\n%s", want, got)
		}
	}
}

func TestFirstDifferenceReportsALengthOnlyDifference(t *testing.T) {
	got := firstDifference("f", []byte("a\nb\n"), []byte("a\nb\nc\n"))
	if !strings.Contains(got, "line 3") || !strings.Contains(got, "generated: c") {
		t.Errorf("a trailing extra line should be reported at line 3:\n%s", got)
	}
}

func TestFirstDifferenceIsEmptyForEqualFiles(t *testing.T) {
	if got := firstDifference("f", []byte("a\n"), []byte("a\n")); got != "" {
		t.Errorf("equal files should give no difference, got:\n%s", got)
	}
}

func TestVerifyClarificationsAcceptsThePinnedFiles(t *testing.T) {
	sources := map[string][]string{}
	for _, clarification := range licenseClarifications {
		for _, file := range clarification.files {
			sources[clarification.crate] = append(sources[clarification.crate], file.path)
		}
	}
	if err := verifyClarifications(sources); err != nil {
		t.Errorf("the real pins should verify against their own files, got: %v", err)
	}
}

func TestVerifyClarificationsCatchesASilentFallBackToScanning(t *testing.T) {
	// What a stale checksum looks like from here: cargo-about warned, exited 0,
	// scanned the crate, and picked a different file. Left unchecked, the
	// notices file goes back to differing between macOS and CI.
	sources := map[string][]string{}
	for _, clarification := range licenseClarifications {
		for _, file := range clarification.files {
			sources[clarification.crate] = append(sources[clarification.crate], file.path)
		}
	}
	sources["miniz_oxide"] = []string{"LICENSE-MIT.md"}

	err := verifyClarifications(sources)
	if err == nil {
		t.Fatal("expected a failure when a pinned crate's text came from another file")
	}
	if !strings.Contains(err.Error(), "miniz_oxide") {
		t.Errorf("the failure should name the crate to fix, got: %v", err)
	}
}

func TestVerifyClarificationsCatchesACrateThatDroppedAFile(t *testing.T) {
	// rfd pins two files because two copyright holders ship code in the
	// binary. Crediting only one of them is a regression, not a rounding.
	sources := map[string][]string{
		"rfd":         {"LICENSE"},
		"miniz_oxide": {"LICENSE"},
	}
	if err := verifyClarifications(sources); err == nil {
		t.Error("expected a failure when a pinned file stopped contributing a text")
	}
}

func TestVerifyClarificationsChecksEachVersionOfAPinnedCrateOnItsOwn(t *testing.T) {
	// A bump can leave two versions of a pinned crate in the graph (`flate2`
	// 1.1.10 pulled `miniz_oxide` 0.9 beside the 0.8 others still use). Each one
	// took its text from the pinned file, so the pin held for both.
	sources := map[string][]string{
		"miniz_oxide 0.8.9": {"LICENSE"},
		"miniz_oxide 0.9.1": {"LICENSE"},
	}
	if err := verifyClarifications(sources); err != nil {
		t.Errorf("two versions that each used the pinned file should verify, got: %v", err)
	}

	sources["miniz_oxide 0.9.1"] = []string{"LICENSE-MIT.md"}
	if err := verifyClarifications(sources); err == nil {
		t.Error("expected a failure when one of two versions fell back to scanning")
	}
}

func TestVerifyClarificationsSkipsACrateThatDoesNotShip(t *testing.T) {
	// A pinned crate can leave the shipped graph, as `libmimalloc-sys` did when
	// macOS moved to the system allocator. There's no text then to have come from
	// the wrong file.
	sources := map[string][]string{
		"miniz_oxide": {"LICENSE"},
	}
	if err := verifyClarifications(sources); err != nil {
		t.Errorf("a pinned crate that doesn't ship has nothing to verify, got: %v", err)
	}
}

func TestRenderClarificationsCarriesEveryPinnedChecksum(t *testing.T) {
	// A file with no checksum would be written without one, and cargo-about
	// rejects that outright — but silently missing a checksum in the map is the
	// kind of thing a rename does quietly.
	rendered := renderClarifications()
	for _, clarification := range licenseClarifications {
		for _, file := range clarification.files {
			checksum, ok := clarificationChecksums[clarification.crate+"/"+file.path]
			if !ok || checksum == "" {
				t.Errorf("no checksum pinned for %s/%s", clarification.crate, file.path)
				continue
			}
			if !strings.Contains(rendered, checksum) {
				t.Errorf("rendered config omits the checksum for %s/%s", clarification.crate, file.path)
			}
		}
		if !strings.Contains(rendered, "["+clarification.crate+".clarify]") {
			t.Errorf("rendered config omits the [%s.clarify] section", clarification.crate)
		}
	}
}

func TestRenderNoticesNamesTheFileEachTextCameFrom(t *testing.T) {
	rust := rustCollection{
		texts: []licenseText{
			{ID: "MIT", Text: "Copyright", SourcePath: "mimalloc/LICENSE", UsedBy: []string{"libmimalloc-sys 3.7.3"}},
			{ID: "MIT", Text: "Other", UsedBy: []string{"synthesized 1.0"}},
		},
	}
	out := string(renderNotices(rust.packages, nil, nil, rust.texts))

	if !strings.Contains(out, "Text from: `mimalloc/LICENSE`") {
		t.Errorf("expected the source file to be named, got:\n%s", out)
	}
	// A text cargo-about synthesized rather than read has no file to name.
	if strings.Contains(out, "Text from: ``") {
		t.Error("rendered an empty source path")
	}
}

func TestFirstNonEmpty(t *testing.T) {
	if got := firstNonEmpty("", "second", "third"); got != "second" {
		t.Errorf("got %q, want %q", got, "second")
	}
	if got := firstNonEmpty("", ""); got != "" {
		t.Errorf("got %q, want empty", got)
	}
}

func TestParseDenyTargetsReadsOneLineAndSeveral(t *testing.T) {
	oneLine := "[graph]\ntargets = [\"aarch64-apple-darwin\", \"x86_64-pc-windows-msvc\"]\n\n[advisories]\n"
	several := "[graph]\ntargets = [\n  \"aarch64-apple-darwin\",\n  \"x86_64-pc-windows-msvc\", # Windows\n]\n"
	want := []string{"aarch64-apple-darwin", "x86_64-pc-windows-msvc"}
	for name, deny := range map[string]string{"one line": oneLine, "several": several} {
		if got := parseDenyTargets(deny); !slices.Equal(got, want) {
			t.Errorf("%s: got %v, want %v", name, got, want)
		}
	}
	if got := parseDenyTargets("[bans]\n"); len(got) != 0 {
		t.Errorf("no targets: got %v", got)
	}
}

// --- license ambiguity ---

const mitText = "MIT License\n\nCopyright (c) 2024 Someone\n\nPermission is hereby granted, free of charge, to any person.\n"
const otherHolderMIT = "MIT License\n\nCopyright (c) 2020 Someone Else\n\nPermission is hereby granted, free of charge, to any person.\n"
const apacheText = "Apache License\nVersion 2.0, January 2004\n\nTERMS AND CONDITIONS FOR USE.\n"

// writeCrate lays out a fake crate source tree and returns its root.
func writeCrate(t *testing.T, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	for rel, content := range files {
		full := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

func sha(content string) string {
	sum := sha256.Sum256([]byte(content))
	return hex.EncodeToString(sum[:])
}

func TestFindLicenseAmbiguities(t *testing.T) {
	tests := []struct {
		name  string
		files map[string]string
		// texts are what cargo-about credited the crate with.
		texts  []crateText
		pinned bool
		// wantDuplicates is nil when the crate must not be flagged.
		wantDuplicates [][]string
		wantPin        []pinnedFileSuggestion
	}{
		{
			name:           "an identical copy in a subdirectory (lz4rip's npm/LICENSE)",
			files:          map[string]string{"LICENSE": mitText, "npm/LICENSE": mitText, "src/lib.rs": "fn main() {}"},
			texts:          []crateText{{"MIT", mitText, "npm/LICENSE"}},
			wantDuplicates: [][]string{{"LICENSE", "npm/LICENSE"}},
			wantPin:        []pinnedFileSuggestion{{"LICENSE", "MIT", sha(mitText)}},
		},
		{
			name:           "copies that differ only in whitespace (miniz_oxide)",
			files:          map[string]string{"LICENSE": mitText, "LICENSE-MIT.md": strings.ReplaceAll(mitText, "\n\n", "\n\n\n")},
			texts:          []crateText{{"MIT", mitText, "LICENSE"}},
			wantDuplicates: [][]string{{"LICENSE", "LICENSE-MIT.md"}},
			wantPin:        []pinnedFileSuggestion{{"LICENSE", "MIT", sha(mitText)}},
		},
		{
			name:           "a CRLF copy deep in src",
			files:          map[string]string{"LICENSE": mitText, "src/backend/portal/LICENSE": strings.ReplaceAll(mitText, "\n", "\r\n")},
			texts:          []crateText{{"MIT", mitText, "LICENSE"}},
			wantDuplicates: [][]string{{"LICENSE", "src/backend/portal/LICENSE"}},
			wantPin:        []pinnedFileSuggestion{{"LICENSE", "MIT", sha(mitText)}},
		},
		{
			// cargo-about credits only the first, so both holders are pinned.
			name:           "one license under a second holder deep in src (rfd)",
			files:          map[string]string{"LICENSE": mitText, "src/backend/portal/LICENSE": otherHolderMIT},
			texts:          []crateText{{"MIT", mitText, "LICENSE"}},
			wantDuplicates: [][]string{{"LICENSE", "src/backend/portal/LICENSE"}},
			wantPin: []pinnedFileSuggestion{
				{"LICENSE", "MIT", sha(mitText)},
				{"src/backend/portal/LICENSE", "MIT", sha(otherHolderMIT)},
			},
		},
		{
			name: "two holders, one of them copied twice",
			files: map[string]string{"LICENSE": mitText, "npm/LICENSE": mitText,
				"vendor/c/LICENSE": otherHolderMIT},
			texts:          []crateText{{"MIT", otherHolderMIT, "vendor/c/LICENSE"}},
			wantDuplicates: [][]string{{"LICENSE", "npm/LICENSE", "vendor/c/LICENSE"}},
			wantPin: []pinnedFileSuggestion{
				{"LICENSE", "MIT", sha(mitText)},
				{"vendor/c/LICENSE", "MIT", sha(otherHolderMIT)},
			},
		},
		{
			name:           "the pin keeps the crate's other texts, since a pin replaces the scan",
			files:          map[string]string{"LICENSE-MIT": mitText, "docs/LICENSE-MIT.txt": mitText, "LICENSE-APACHE": apacheText},
			texts:          []crateText{{"Apache-2.0", apacheText, "LICENSE-APACHE"}, {"MIT", mitText, "docs/LICENSE-MIT.txt"}},
			wantDuplicates: [][]string{{"LICENSE-MIT", "docs/LICENSE-MIT.txt"}},
			wantPin: []pinnedFileSuggestion{
				{"LICENSE-APACHE", "Apache-2.0", sha(apacheText)},
				{"LICENSE-MIT", "MIT", sha(mitText)},
			},
		},
		{
			name:  "dual licensing with different texts is normal",
			files: map[string]string{"LICENSE-MIT": mitText, "LICENSE-APACHE": apacheText},
			texts: []crateText{{"Apache-2.0", apacheText, "LICENSE-APACHE"}, {"MIT", mitText, "LICENSE-MIT"}},
		},
		{
			name:   "an already pinned crate",
			files:  map[string]string{"LICENSE": mitText, "npm/LICENSE": mitText},
			texts:  []crateText{{"MIT", mitText, "LICENSE"}},
			pinned: true,
		},
		{
			name:  "a copy in a hidden directory, which cargo-about skips",
			files: map[string]string{"LICENSE": mitText, ".github/LICENSE": mitText},
			texts: []crateText{{"MIT", mitText, "LICENSE"}},
		},
		{
			name:  "a copy under a name cargo-about doesn't scan",
			files: map[string]string{"LICENSE": mitText, "src/license_text.rs": mitText},
			texts: []crateText{{"MIT", mitText, "LICENSE"}},
		},
		{
			name:  "identical files whose text cargo-about didn't credit",
			files: map[string]string{"LICENSE": mitText, "NOTICE": "Built with care.\n", "sub/NOTICE": "Built with care.\n"},
			texts: []crateText{{"MIT", mitText, "LICENSE"}},
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			crate := &crateSources{name: "demo", version: "1.0.0", dir: writeCrate(t, tt.files), expression: "MIT", texts: tt.texts}
			found := findLicenseAmbiguities([]*crateSources{crate}, map[string]bool{"demo": tt.pinned})
			if tt.wantDuplicates == nil {
				if len(found) != 0 {
					t.Fatalf("flagged %v, want nothing", found[0].duplicates)
				}
				return
			}
			if len(found) != 1 {
				t.Fatalf("got %d ambiguities, want 1", len(found))
			}
			if !reflect.DeepEqual(found[0].duplicates, tt.wantDuplicates) {
				t.Errorf("duplicates: got %v, want %v", found[0].duplicates, tt.wantDuplicates)
			}
			if !reflect.DeepEqual(found[0].pin.files, tt.wantPin) {
				t.Errorf("pin: got %v, want %v", found[0].pin.files, tt.wantPin)
			}
		})
	}
}

func TestLicenseAmbiguityErrorIsPasteReady(t *testing.T) {
	dir := writeCrate(t, map[string]string{"LICENSE": mitText, "npm/LICENSE": mitText})
	crate := &crateSources{name: "lz4rip", version: "0.3.0", dir: dir, expression: "MIT OR Apache-2.0",
		texts: []crateText{{"MIT", mitText, "npm/LICENSE"}}}
	found := findLicenseAmbiguities([]*crateSources{crate}, nil)
	if len(found) != 1 {
		t.Fatalf("got %d ambiguities, want 1", len(found))
	}
	message := licenseAmbiguityError(found).Error()
	for _, want := range []string{
		"`lz4rip 0.3.0`: one license in `LICENSE`, `npm/LICENSE`.",
		"crate:   \"lz4rip\",",
		// The declared expression, verbatim: a pin replaces it.
		"license: \"MIT OR Apache-2.0\",",
		"{\"LICENSE\", \"MIT\"},",
		"\"lz4rip/LICENSE\": \"" + sha(mitText) + "\",",
		"DETAILS.md",
	} {
		if !strings.Contains(message, want) {
			t.Errorf("message lacks %q:\n%s", want, message)
		}
	}
}

func TestIsCargoAboutScanned(t *testing.T) {
	tests := []struct {
		name string
		want bool
	}{
		{"LICENSE", true},
		{"LICENCE", true},
		{"license", true},
		{"LICENSE-MIT", true},
		{"LICENSE.txt", true},
		{"LICENSE-MIT.md", true},
		{"UNLICENSE", true},
		{"COPYING", true},
		{"NOTICE", true},
		{"APACHE-2.0.txt", true},
		{"third-party.LICENSE", true},
		{"notes.txt", true},
		{"README.md", true},
		{"lib.rs", false},
		{"Cargo.toml", false},
		{"License", false},
	}
	for _, tt := range tests {
		if got := isCargoAboutScanned(tt.name); got != tt.want {
			t.Errorf("isCargoAboutScanned(%q) = %v, want %v", tt.name, got, tt.want)
		}
	}
}

func TestFindLicenseSourceMismatch(t *testing.T) {
	notices := func(source, body string) []byte {
		return []byte("# Third-party notices\n\n## License texts\n\n### MIT\n\nCovers: lz4rip 0.3.0, other 1.0.0\n\n" +
			"Text from: `" + source + "`\n\n```text\n" + body + "\n```\n")
	}
	tests := []struct {
		name             string
		committed        []byte
		generated        []byte
		want             bool
		wantFrom, wantTo string
	}{
		{"only the source file differs", notices("LICENSE", "MIT"), notices("npm/LICENSE", "MIT"), true, "LICENSE", "npm/LICENSE"},
		{"the text itself differs", notices("LICENSE", "MIT"), notices("LICENSE", "MIT, changed"), false, "", ""},
		{"the generated file is a prefix", notices("LICENSE", "MIT"), notices("LICENSE", "MIT")[:20], false, "", ""},
		{"equal files", notices("LICENSE", "MIT"), notices("LICENSE", "MIT"), false, "", ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got, ok := findLicenseSourceMismatch(tt.committed, tt.generated)
			if ok != tt.want {
				t.Fatalf("ok = %v, want %v", ok, tt.want)
			}
			if !ok {
				return
			}
			if got.committed != tt.wantFrom || got.generated != tt.wantTo {
				t.Errorf("paths: got %q → %q, want %q → %q", got.committed, got.generated, tt.wantFrom, tt.wantTo)
			}
			if got.licenseID != "MIT" || !slices.Equal(got.covers, []string{"lz4rip 0.3.0", "other 1.0.0"}) {
				t.Errorf("header: got id %q covers %v", got.licenseID, got.covers)
			}
		})
	}
}

func TestLicenseSourceMismatchErrorNamesTheCrateThatHoldsTheFiles(t *testing.T) {
	lz4rip := &crateSources{name: "lz4rip", version: "0.3.0", expression: "MIT",
		dir:   writeCrate(t, map[string]string{"LICENSE": mitText, "npm/LICENSE": mitText}),
		texts: []crateText{{"MIT", mitText, "npm/LICENSE"}}}
	// Shares the text, so it's on the same `Covers:` line, but holds neither file.
	other := &crateSources{name: "other", version: "1.0.0", expression: "MIT",
		dir: writeCrate(t, map[string]string{"COPYING": mitText})}
	crates := map[string]*crateSources{lz4rip.key(): lz4rip, other.key(): other}
	mismatch := licenseSourceMismatch{licenseID: "MIT", covers: []string{"lz4rip 0.3.0", "other 1.0.0"},
		committed: "LICENSE", generated: "npm/LICENSE"}

	message := licenseSourceMismatchError(mismatch, crates, "1 Rust crates").Error()
	for _, want := range []string{
		"regenerating on a Mac won't fix it",
		"`lz4rip 0.3.0` carries that license in more than one file",
		"{\"LICENSE\", \"MIT\"},",
		"\"lz4rip/LICENSE\": \"" + sha(mitText) + "\",",
		"DETAILS.md",
	} {
		if !strings.Contains(message, want) {
			t.Errorf("message lacks %q:\n%s", want, message)
		}
	}
	if strings.Contains(message, "`other 1.0.0`") {
		t.Errorf("blamed a crate that holds neither file:\n%s", message)
	}
}

func TestLicenseSourceMismatchErrorWithoutTheSourcesStillExplains(t *testing.T) {
	// No crate resolves (sources not on this machine): the reader still learns
	// it's a pin problem, not a forgotten regeneration.
	mismatch := licenseSourceMismatch{licenseID: "MIT", covers: []string{"lz4rip 0.3.0"},
		committed: "LICENSE", generated: "npm/LICENSE"}
	message := licenseSourceMismatchError(mismatch, map[string]*crateSources{}, "1 Rust crates").Error()
	for _, want := range []string{"lz4rip 0.3.0", "licenseClarifications", "shasum -a 256"} {
		if !strings.Contains(message, want) {
			t.Errorf("message lacks %q:\n%s", want, message)
		}
	}
}

func TestLicenseSourceMismatchErrorPinsBothHoldersWhenTheFilesDiffer(t *testing.T) {
	rfd := &crateSources{name: "rfd", version: "0.17.2", expression: "MIT",
		dir:   writeCrate(t, map[string]string{"LICENSE": mitText, "src/portal/LICENSE": otherHolderMIT}),
		texts: []crateText{{"MIT", otherHolderMIT, "src/portal/LICENSE"}}}
	mismatch := licenseSourceMismatch{licenseID: "MIT", covers: []string{"rfd 0.17.2"},
		committed: "LICENSE", generated: "src/portal/LICENSE"}
	message := licenseSourceMismatchError(mismatch, map[string]*crateSources{rfd.key(): rfd}, "1 Rust crates").Error()
	for _, want := range []string{
		"\"rfd/LICENSE\": \"" + sha(mitText) + "\",",
		"\"rfd/src/portal/LICENSE\": \"" + sha(otherHolderMIT) + "\",",
	} {
		if !strings.Contains(message, want) {
			t.Errorf("message lacks %q:\n%s", want, message)
		}
	}
}

func TestLicenseComparisonKeyIgnoresCopyrightLinesButNotTheLicense(t *testing.T) {
	tests := []struct {
		name string
		a, b string
		same bool
	}{
		{"another copyright holder", mitText, otherHolderMIT, true},
		{"rewrapped and recased", mitText, strings.ToUpper(strings.ReplaceAll(mitText, " to ", "\nto ")), true},
		{"a different license", mitText, apacheText, false},
	}
	for _, tt := range tests {
		if got := licenseComparisonKey(tt.a) == licenseComparisonKey(tt.b); got != tt.same {
			t.Errorf("%s: same = %v, want %v", tt.name, got, tt.same)
		}
	}
}

// pnpm 12.30 started printing a `[WARN]` about deprecated workspace settings on
// every command, and the check used to parse stdout and stderr glued together, so
// the warning after the JSON broke the parse ("invalid character '[' after
// top-level value"). Only the first JSON value counts.
func TestParsePnpmLicensesIgnoresTrailingWarnings(t *testing.T) {
	output := "Progress: resolved 1\n" +
		`{"MIT":[{"name":"svelte","versions":["5.61.1"],"license":"MIT","homepage":"https://svelte.dev"}]}` +
		"\n[WARN] The following settings in pnpm-workspace.yaml are deprecated\n"
	byLicense, err := parsePnpmLicenses(output)
	if err != nil {
		t.Fatalf("parsePnpmLicenses: %v", err)
	}
	entries := byLicense["MIT"]
	if len(entries) != 1 || entries[0].Name != "svelte" || entries[0].Versions[0] != "5.61.1" {
		t.Fatalf("got %+v", byLicense)
	}
}

func TestParsePnpmLicensesFailsWithoutJSON(t *testing.T) {
	if _, err := parsePnpmLicenses("[WARN] nothing here\n"); err == nil {
		t.Fatal("want an error for output with no JSON object")
	}
}

func TestRenderAboutConfigCoversTheVettedTargetsPlusLinux(t *testing.T) {
	// `cargo deny` leaves Linux out on purpose, but a Linux build still has to
	// credit what it compiles in, mimalloc for one.
	deny := "[graph]\ntargets = [\"aarch64-apple-darwin\", \"x86_64-pc-windows-msvc\"]\n[licenses]\nallow = [\n  \"MIT\",\n]\n"
	config, err := renderAboutConfig(deny)
	if err != nil {
		t.Fatal(err)
	}
	want := `targets = ["aarch64-apple-darwin", "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]`
	if !strings.Contains(config, want) {
		t.Errorf("config misses %s:\n%s", want, config)
	}
}

func TestNoticesTargetsNamesATargetOnceWhenDenyVetsLinuxToo(t *testing.T) {
	got := noticesTargets([]string{"x86_64-unknown-linux-gnu"})
	if want := []string{"x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"}; !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestShareLicenseTextsCreditsTheWrapperWithItsSiblingsText(t *testing.T) {
	// `mimalloc` packages no license file, so cargo-about hands it the blank
	// template, which names no copyright holder.
	got, err := shareLicenseTexts([]licenseText{
		{ID: "MIT", Text: "Copyright (c) <year> <copyright holders>", UsedBy: []string{"block2 0.6.2", "mimalloc 3.7.3"}},
		{ID: "MIT", Text: "Copyright (c) Microsoft", SourcePath: "mimalloc/LICENSE", UsedBy: []string{"libmimalloc-sys 3.7.3"}},
	})
	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"block2 0.6.2"}; !slices.Equal(got[0].UsedBy, want) {
		t.Errorf("the template covers %v, want %v", got[0].UsedBy, want)
	}
	if want := []string{"libmimalloc-sys 3.7.3", "mimalloc 3.7.3"}; !slices.Equal(got[1].UsedBy, want) {
		t.Errorf("the sibling's text covers %v, want %v", got[1].UsedBy, want)
	}
}

func TestShareLicenseTextsDropsATemplateNobodyUsesAnymore(t *testing.T) {
	got, err := shareLicenseTexts([]licenseText{
		{ID: "MIT", Text: "template", UsedBy: []string{"mimalloc 3.7.3"}},
		{ID: "MIT", Text: "real", SourcePath: "mimalloc/LICENSE", UsedBy: []string{"libmimalloc-sys 3.7.3"}},
	})
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0].Text != "real" {
		t.Errorf("got %+v, want only the real text", got)
	}
}

func TestShareLicenseTextsSkipsACrateThatDoesNotShip(t *testing.T) {
	texts := []licenseText{{ID: "MIT", Text: "x", UsedBy: []string{"block2 0.6.2"}}}
	got, err := shareLicenseTexts(texts)
	if err != nil || len(got) != 1 {
		t.Errorf("got %+v, %v; want the texts unchanged", got, err)
	}
}

func TestShareLicenseTextsFailsWhenTheSharingNoLongerHolds(t *testing.T) {
	cases := map[string][]licenseText{
		"the sibling's text is gone": {
			{ID: "MIT", Text: "template", UsedBy: []string{"libmimalloc-sys 3.8.0", "mimalloc 3.8.0"}},
		},
		"the sibling is another version": {
			{ID: "MIT", Text: "template", UsedBy: []string{"mimalloc 3.8.0"}},
			{ID: "MIT", Text: "real", SourcePath: "mimalloc/LICENSE", UsedBy: []string{"libmimalloc-sys 3.7.3"}},
		},
		"the crate ships its own file now": {
			{ID: "MIT", Text: "own", SourcePath: "LICENSE", UsedBy: []string{"mimalloc 3.8.0"}},
			{ID: "MIT", Text: "real", SourcePath: "mimalloc/LICENSE", UsedBy: []string{"libmimalloc-sys 3.8.0"}},
		},
	}
	for name, texts := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := shareLicenseTexts(texts); err == nil {
				t.Error("expected a failure, got none")
			}
		})
	}
}
