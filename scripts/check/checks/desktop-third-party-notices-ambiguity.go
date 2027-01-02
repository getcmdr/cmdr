package checks

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io/fs"
	"maps"
	"os"
	"path"
	"path/filepath"
	"runtime"
	"slices"
	"sort"
	"strings"
	"sync"
)

// This file catches the one way `third-party-notices` can't be green on macOS
// and in CI at once: a crate carrying one license in more than one file.
//
// cargo-about 0.9.1 (`src/licenses.rs`, `gather_file_system`) keeps ONE file
// per detected license per crate: it sorts the crate's license files by
// (license, confidence) and drops every later file with the same license. Two
// files askalono scores alike tie, the stable sort keeps them in walk order,
// and walk order is filesystem order, which APFS and ext4 don't share. It bit
// four times (`libmimalloc-sys`, `miniz_oxide`, `rfd`, `lz4rip`), each time as
// a CI-only diff whose advice ("regenerate and commit") changed nothing on the
// Mac. The cure is a pin in `licenseClarifications`; this file says so, with
// the pin ready to paste, before CI has to.
//
// "Scores alike" is askalono's call, which Go can't make, so the scan stands in
// with `licenseComparisonKey`: two files are the same license when they match
// once whitespace, case, and copyright lines are set aside, which is how
// askalono preprocesses a text before scoring it (`spdx` crate,
// `src/detection/preproc.rs`). That covers both shapes seen so far: identical
// copies (`lz4rip`'s `npm/LICENSE`, `miniz_oxide`'s extra blank line) and one
// license under two copyright holders (`rfd`, `libmimalloc-sys` 0.1). Different
// licenses (a dual-licensed crate's `LICENSE-MIT` + `LICENSE-APACHE`) never
// match, and are normal.

// crateSources is what the ambiguity scan needs to know about one shipped
// crate: where its sources live and the license texts cargo-about credited it
// with.
type crateSources struct {
	name    string
	version string
	// dir is the crate root (the directory of its manifest), "" when unknown.
	dir string
	// expression is the crate's declared license expression, which a pin has to
	// repeat verbatim (`crateClarification.license`).
	expression string
	// authors is the manifest's list, for a crate that names no copyright holder.
	authors []string
	texts   []crateText
}

func (c *crateSources) key() string { return c.name + " " + c.version }

// crateList is the collection's crates in a stable order.
func (c rustCollection) crateList() []*crateSources {
	list := make([]*crateSources, 0, len(c.crates))
	for _, key := range slices.Sorted(maps.Keys(c.crates)) {
		list = append(list, c.crates[key])
	}
	return list
}

// pinnedCrates is the set of crate names `licenseClarifications` covers.
func pinnedCrates() map[string]bool {
	pinned := map[string]bool{}
	for _, clarification := range licenseClarifications {
		pinned[clarification.crate] = true
	}
	return pinned
}

// crateText is one license text credited to a crate. sourcePath may name a file
// in ANOTHER crate: cargo-about shares one entry between crates with the same
// text and keeps the first crate's path.
type crateText struct {
	id         string
	text       string
	sourcePath string
}

// cargoAboutScanGlobs are the file names cargo-about's scan can look at.
//
// cargo-about (`src/licenses/scan.rs`, `scan_files`) walks the whole crate
// directory with the `ignore` crate, `max_depth` unset, hidden entries skipped,
// and a type filter of `TypesBuilder::add_defaults()` + `select("all")`: a file
// is scanned only when it matches one of `ignore`'s default type globs
// (`ignore/src/default_types.rs`). Every file that passes is then classified by
// askalono on CONTENT, so there is no license file-name rule as such. Mirroring
// all ~220 types would mostly add source files no license text lives in, so
// this list is the `license` type verbatim (ignore 0.4.34) plus the plain-text
// types license copies turn up under (`txt`, `markdown`, `rst`). Matching is
// case-sensitive, as `ignore`'s is. The content comparison below is what
// decides; these only keep the scan from reading every source file.
var cargoAboutScanGlobs = []string{
	// `license`
	"COPYING", "COPYING[.-]*",
	"COPYRIGHT", "COPYRIGHT[.-]*",
	"EULA", "EULA[.-]*",
	"licen[cs]e", "licen[cs]e.*",
	"LICEN[CS]E", "LICEN[CS]E[.-]*", "*[.-]LICEN[CS]E*",
	"NOTICE", "NOTICE[.-]*",
	"PATENTS", "PATENTS[.-]*",
	"UNLICEN[CS]E", "UNLICEN[CS]E[.-]*",
	"agpl[.-]*", "gpl[.-]*", "lgpl[.-]*",
	"AGPL-*[0-9]*", "APACHE-*[0-9]*", "BSD-*[0-9]*", "CC-BY-*", "GFDL-*[0-9]*",
	"GNU-*[0-9]*", "GPL-*[0-9]*", "LGPL-*[0-9]*", "MIT-*[0-9]*", "MPL-*[0-9]*", "OFL-*[0-9]*",
	// `txt`, `markdown`, `rst`
	"*.txt",
	"*.markdown", "*.md", "*.mdown", "*.mdwn", "*.mkd", "*.mkdn", "*.mdx",
	"*.rst",
}

func isCargoAboutScanned(name string) bool {
	for _, glob := range cargoAboutScanGlobs {
		// `path.Match` reads the `-` in `[.-]` as a range and rejects the
		// pattern, so it's escaped here, which keeps the list above verbatim.
		if matched, _ := path.Match(strings.ReplaceAll(glob, "[.-]", `[.\-]`), name); matched {
			return true
		}
	}
	return false
}

// normalizeLicenseWhitespace collapses every run of whitespace into one space,
// so two copies that differ only in wrapping, blank lines, or line endings
// compare equal (`miniz_oxide`'s two MITs differ by one blank line). Files
// equal by this measure are copies, and a pin needs only one of them.
func normalizeLicenseWhitespace(text string) string {
	return strings.Join(strings.Fields(text), " ")
}

// licenseComparisonKey is what two files share when askalono would detect them
// as the same license with the same score: the text minus case, whitespace, and
// copyright lines. Files equal by this measure but not by
// `normalizeLicenseWhitespace` carry different copyright holders, and a pin
// credits each.
func licenseComparisonKey(text string) string {
	var kept []string
	for line := range strings.SplitSeq(strings.ToLower(text), "\n") {
		trimmed := strings.TrimSpace(line)
		if strings.HasPrefix(trimmed, "copyright") || strings.HasPrefix(trimmed, "(c)") || strings.HasPrefix(trimmed, "©") {
			continue
		}
		kept = append(kept, trimmed)
	}
	return normalizeLicenseWhitespace(strings.Join(kept, "\n"))
}

// licenseAmbiguity is a crate with one credited license in two or more of its
// files, plus the pin that settles it.
type licenseAmbiguity struct {
	crate *crateSources
	// duplicates lists, per ambiguous license, the crate-relative files carrying it.
	duplicates [][]string
	pin        pinSuggestion
}

// pinSuggestion is a ready-to-paste `licenseClarifications` entry.
type pinSuggestion struct {
	crate      string
	version    string
	expression string
	files      []pinnedFileSuggestion
}

type pinnedFileSuggestion struct {
	path    string
	license string
	// checksum is the file's sha256, "" when the file couldn't be read.
	checksum string
}

// findLicenseAmbiguities scans every shipped crate that isn't already pinned
// and returns the ones whose credited texts live in more than one file. Texts
// that differ (a dual-licensed crate's `LICENSE-MIT` + `LICENSE-APACHE`) are
// normal and never flagged.
func findLicenseAmbiguities(crates []*crateSources, pinned map[string]bool) []licenseAmbiguity {
	var (
		mu      sync.Mutex
		found   []licenseAmbiguity
		wg      sync.WaitGroup
		pending = make(chan *crateSources)
	)
	for range runtime.NumCPU() {
		wg.Go(func() {
			for crate := range pending {
				if ambiguity, ok := scanCrateForAmbiguity(crate); ok {
					mu.Lock()
					found = append(found, ambiguity)
					mu.Unlock()
				}
			}
		})
	}
	for _, crate := range crates {
		if pinned[crate.name] || crate.dir == "" || len(crate.texts) == 0 {
			continue
		}
		pending <- crate
	}
	close(pending)
	wg.Wait()

	sort.Slice(found, func(i, j int) bool { return found[i].crate.key() < found[j].crate.key() })
	return found
}

// scanCrateForAmbiguity groups the crate's candidate files by the license they
// carry (`licenseComparisonKey`), keeping only licenses cargo-about credited to
// this crate, so a stray identical README never counts.
func scanCrateForAmbiguity(crate *crateSources) (licenseAmbiguity, bool) {
	licenses := newCreditedLicenses(crate.texts)
	if len(licenses.order) == 0 {
		return licenseAmbiguity{}, false
	}
	_ = filepath.WalkDir(crate.dir, func(filePath string, entry fs.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if filePath != crate.dir && strings.HasPrefix(entry.Name(), ".") {
			if entry.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}
		if !entry.IsDir() && entry.Type().IsRegular() && isCargoAboutScanned(entry.Name()) {
			relative, _ := filepath.Rel(crate.dir, filePath)
			licenses.consider(filePath, filepath.ToSlash(relative), entry)
		}
		return nil
	})

	duplicates := [][]string{}
	pinGroups := []pinGroup{}
	for _, license := range licenses.order {
		sortByPreference(license.paths)
		if len(license.paths) >= 2 {
			duplicates = append(duplicates, license.paths)
		}
		pinGroups = append(pinGroups, license.pinGroups()...)
	}
	if len(duplicates) == 0 {
		return licenseAmbiguity{}, false
	}
	return licenseAmbiguity{crate: crate, duplicates: duplicates, pin: suggestPin(crate, pinGroups)}, true
}

// creditedLicenses indexes a crate's credited licenses by comparison key, in
// a stable order, for matching the files the walk turns up.
type creditedLicenses struct {
	byKey  map[string]*creditedLicense
	order  []*creditedLicense
	minLen int
	maxLen int
}

// creditedLicense is one credited license and the files carrying it.
type creditedLicense struct {
	id    string
	paths []string
	// copies maps each path to its whitespace-normalized text, which tells a
	// plain copy from the same license under another holder.
	copies map[string]string
}

func newCreditedLicenses(texts []crateText) *creditedLicenses {
	licenses := &creditedLicenses{byKey: map[string]*creditedLicense{}, minLen: -1}
	for _, text := range texts {
		key := licenseComparisonKey(text.text)
		if key == "" {
			continue
		}
		if _, ok := licenses.byKey[key]; !ok {
			license := &creditedLicense{id: text.id, copies: map[string]string{}}
			licenses.byKey[key] = license
			licenses.order = append(licenses.order, license)
		}
		if licenses.minLen < 0 || len(key) < licenses.minLen {
			licenses.minLen = len(key)
		}
		licenses.maxLen = max(licenses.maxLen, len(text.text))
	}
	return licenses
}

// consider reads one candidate file and records it under the license it
// carries, if it carries a credited one.
func (licenses *creditedLicenses) consider(filePath, relative string, entry fs.DirEntry) {
	// The comparison key only ever shortens a text, so a file shorter than the
	// shortest key can't match. The upper bound is generous: it only spares
	// reading the odd huge `.md`.
	info, err := entry.Info()
	if err != nil || info.Size() < int64(licenses.minLen) || info.Size() > int64(4*licenses.maxLen+4096) {
		return
	}
	raw, err := os.ReadFile(filePath)
	if err != nil {
		return
	}
	license, ok := licenses.byKey[licenseComparisonKey(string(raw))]
	if !ok || license == nil {
		return
	}
	license.paths = append(license.paths, relative)
	license.copies[relative] = normalizeLicenseWhitespace(string(raw))
}

// pinGroups splits the license's files by holder: copies of one text need one
// pinned file, each distinct holder needs its own.
func (license *creditedLicense) pinGroups() []pinGroup {
	groups := []pinGroup{}
	byText := map[string]int{}
	for _, p := range license.paths {
		if index, ok := byText[license.copies[p]]; ok {
			groups[index].paths = append(groups[index].paths, p)
			continue
		}
		byText[license.copies[p]] = len(groups)
		groups = append(groups, pinGroup{license: license.id, paths: []string{p}})
	}
	return groups
}

// pinGroup is one license text a pin must keep, and the files that carry it.
type pinGroup struct {
	license string
	paths   []string
}

// suggestPin picks one file per group (the most root-level one, then the
// alphabetically first) and checksums it. A group's text has to stay pinned
// even when it isn't the ambiguous one: a clarification REPLACES the crate's
// scan, so a text left out would drop out of the notices.
func suggestPin(crate *crateSources, groups []pinGroup) pinSuggestion {
	pin := pinSuggestion{crate: crate.name, version: crate.version, expression: crate.expression}
	for _, g := range groups {
		if len(g.paths) == 0 {
			continue
		}
		paths := make([]string, len(g.paths))
		copy(paths, g.paths)
		sortByPreference(paths)
		file := pinnedFileSuggestion{path: paths[0], license: g.license}
		if crate.dir != "" {
			if raw, err := os.ReadFile(filepath.Join(crate.dir, filepath.FromSlash(file.path))); err == nil {
				sum := sha256.Sum256(raw)
				file.checksum = hex.EncodeToString(sum[:])
			}
		}
		pin.files = append(pin.files, file)
	}
	sort.Slice(pin.files, func(i, j int) bool { return pin.files[i].path < pin.files[j].path })
	return pin
}

// sortByPreference orders crate-relative paths root-level first, then
// alphabetically, so `LICENSE` wins over `npm/LICENSE`.
func sortByPreference(paths []string) {
	sort.Slice(paths, func(i, j int) bool {
		di, dj := strings.Count(paths[i], "/"), strings.Count(paths[j], "/")
		if di != dj {
			return di < dj
		}
		return paths[i] < paths[j]
	})
}

// render prints the pin as the two Go snippets it takes.
func (pin pinSuggestion) render() string {
	var b strings.Builder
	b.WriteString("  Add to `licenseClarifications` in scripts/check/checks/desktop-third-party-notices.go:\n")
	fmt.Fprintf(&b, "\t{\n\t\tcrate:   %q,\n\t\tlicense: %q,\n", pin.crate, pin.expression)
	b.WriteString("\t\t// <why this crate ships several license files>\n")
	b.WriteString("\t\tfiles: []clarifiedFile{\n")
	for _, file := range pin.files {
		fmt.Fprintf(&b, "\t\t\t{%q, %q},\n", file.path, file.license)
	}
	b.WriteString("\t\t},\n\t},\n")
	b.WriteString("  and to `clarificationChecksums`:\n")
	for _, file := range pin.files {
		checksum := file.checksum
		if checksum == "" {
			checksum = fmt.Sprintf("<shasum -a 256 ~/.cargo/registry/src/*/%s-%s/%s>", pin.crate, pin.version, file.path)
		}
		fmt.Fprintf(&b, "\t%q: %q,\n", pin.crate+"/"+file.path, checksum)
	}
	return b.String()
}

const licensePinDocPointer = "Background: scripts/check/checks/DETAILS.md § \"Key decisions\", the license-pin decision."

// licenseAmbiguityError is the local (and CI) failure for crates the scan
// flagged.
func licenseAmbiguityError(ambiguities []licenseAmbiguity) error {
	var b strings.Builder
	fmt.Fprintf(&b, "%d crate(s) carry one license in more than one file. cargo-about credits only the first of "+
		"them in filesystem order, and macOS and Linux order them differently, so %s would generate differently "+
		"here and in CI. Pin the files, one per copyright holder:\n", len(ambiguities), NoticesFileName)
	for _, ambiguity := range ambiguities {
		fmt.Fprintf(&b, "\n`%s`:", ambiguity.crate.key())
		for _, paths := range ambiguity.duplicates {
			fmt.Fprintf(&b, " one license in %s.", quotePaths(paths))
		}
		b.WriteString("\n")
		b.WriteString(ambiguity.pin.render())
	}
	b.WriteString("\n" + licensePinDocPointer)
	return fmt.Errorf("%s", b.String())
}

func quotePaths(paths []string) string {
	quoted := make([]string, 0, len(paths))
	for _, p := range paths {
		quoted = append(quoted, "`"+p+"`")
	}
	return strings.Join(quoted, ", ")
}

// --- the CI-side diagnosis of a stale file ---

// licenseSourceMismatch is a stale-file diff whose first difference is only
// which file a text was read from.
type licenseSourceMismatch struct {
	licenseID string
	// covers are the "<name> <version>" entries of the text's `Covers:` line.
	covers    []string
	committed string
	generated string
}

const textFromPrefix = "Text from: `"

// findLicenseSourceMismatch reports whether the first differing line of the
// notices is a `Text from:` line on both sides, and which text it belongs to.
func findLicenseSourceMismatch(committed, generated []byte) (licenseSourceMismatch, bool) {
	a := strings.Split(string(committed), "\n")
	b := strings.Split(string(generated), "\n")
	i := firstDifferingLine(a, b)
	if i >= len(a) || i >= len(b) {
		return licenseSourceMismatch{}, false
	}
	committedPath, ok1 := parseTextFrom(a[i])
	generatedPath, ok2 := parseTextFrom(b[i])
	if !ok1 || !ok2 {
		return licenseSourceMismatch{}, false
	}
	mismatch := licenseSourceMismatch{committed: committedPath, generated: generatedPath}
	// The lines above are shared, so either side's header names the text.
	for j := i - 1; j >= 0; j-- {
		line := a[j]
		if covers, ok := strings.CutPrefix(line, "Covers: "); ok && mismatch.covers == nil {
			mismatch.covers = strings.Split(covers, ", ")
		}
		if id, ok := strings.CutPrefix(line, "### "); ok {
			mismatch.licenseID = id
			break
		}
	}
	return mismatch, true
}

func parseTextFrom(line string) (string, bool) {
	rest, ok := strings.CutPrefix(line, textFromPrefix)
	if !ok || !strings.HasSuffix(rest, "`") {
		return "", false
	}
	return strings.TrimSuffix(rest, "`"), true
}

// licenseSourceMismatchError explains a CI-only `Text from:` diff: regenerating
// can't fix it, only a pin can. crates is keyed by "<name> <version>".
func licenseSourceMismatchError(mismatch licenseSourceMismatch, crates map[string]*crateSources, summary string) error {
	var b strings.Builder
	fmt.Fprintf(&b, "%s is stale (%s), and regenerating on a Mac won't fix it.\n", NoticesFileName, summary)
	fmt.Fprintf(&b, "Its first difference is only WHICH file a %s text was read from (committed: `%s`, generated here: `%s`).\n",
		firstNonEmpty(mismatch.licenseID, "license"), mismatch.committed, mismatch.generated)

	culprits := mismatchCulprits(mismatch, crates)
	if len(culprits) == 0 {
		fmt.Fprintf(&b, "A crate among %s carries that license in more than one file, and macOS and Linux list them "+
			"in a different order. Pin its files in `licenseClarifications` (with each one's `shasum -a 256` in "+
			"`clarificationChecksums`).\n", strings.Join(mismatch.covers, ", "))
	}
	for _, crate := range culprits {
		fmt.Fprintf(&b, "`%s` carries that license in more than one file, and cargo-about credits only the first "+
			"in filesystem order, which macOS and Linux don't share. Pin it:\n", crate.key())
		b.WriteString(suggestPin(crate, mismatchPinGroups(mismatch, crate)).render())
	}
	b.WriteString(licensePinDocPointer)
	return fmt.Errorf("%s", b.String())
}

// mismatchCulprits are the covered crates that hold either of the two files.
// A shared text covers several crates, but only the ambiguous one has them.
func mismatchCulprits(mismatch licenseSourceMismatch, crates map[string]*crateSources) []*crateSources {
	var culprits []*crateSources
	for _, key := range mismatch.covers {
		crate, ok := crates[key]
		if !ok || crate.dir == "" {
			continue
		}
		for _, p := range []string{mismatch.committed, mismatch.generated} {
			if _, err := os.Stat(filepath.Join(crate.dir, filepath.FromSlash(p))); err == nil {
				culprits = append(culprits, crate)
				break
			}
		}
	}
	return culprits
}

// mismatchPinGroups is the two files of the diff (one group when they're copies,
// two when they name different holders, who both get credited), plus every
// other text the crate is credited with, read from where the notices say.
func mismatchPinGroups(mismatch licenseSourceMismatch, crate *crateSources) []pinGroup {
	license := firstNonEmpty(mismatch.licenseID, "<SPDX id>")
	groups := []pinGroup{}
	seen := map[string]bool{}
	byText := map[string]int{}
	for _, p := range []string{mismatch.committed, mismatch.generated} {
		raw, err := os.ReadFile(filepath.Join(crate.dir, filepath.FromSlash(p)))
		if err != nil || seen[p] {
			continue
		}
		seen[p] = true
		text := normalizeLicenseWhitespace(string(raw))
		if index, ok := byText[text]; ok {
			groups[index].paths = append(groups[index].paths, p)
			continue
		}
		byText[text] = len(groups)
		groups = append(groups, pinGroup{license: license, paths: []string{p}})
	}
	for _, text := range crate.texts {
		if text.sourcePath == "" || seen[text.sourcePath] {
			continue
		}
		seen[text.sourcePath] = true
		if _, err := os.Stat(filepath.Join(crate.dir, filepath.FromSlash(text.sourcePath))); err != nil {
			continue
		}
		groups = append(groups, pinGroup{license: text.id, paths: []string{text.sourcePath}})
	}
	return groups
}
