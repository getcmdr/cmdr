package checks

import (
	"encoding/json"
	"fmt"
	"maps"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// This file finds the real license text, copyright line included, for a shipped
// package cargo-about credited with the blank SPDX template, or an npm package
// that ships no license file.
//
// MIT, BSD, ISC, and Zlib ask for the copyright notice itself, and the template
// has none to carry ("Copyright (c) <year> <copyright holders>"). Two sources
// have the real one, in this order: a license file the package ships but
// cargo-about didn't recognize (its detector passes over Microsoft's indented
// `license-mit`, for one), and `packageLicensesPath`, hand-kept texts read from
// the package's own repo. A package with neither keeps the template, and the
// notices say that it names no holder. ❌ Never fill in a name from anywhere else.

// packageLicensesPath lists the license texts packages don't ship themselves.
const packageLicensesPath = "scripts/check/checks/third-party-package-licenses.json"

// thirdPartyLicensesDir holds the texts `packageLicensesPath` and the vendored
// credits name.
const thirdPartyLicensesDir = "scripts/check/checks/third-party-licenses"

// holderLicenses are the licenses whose text carries a copyright line, each with
// a phrase every copy of it holds, lowercase and single-spaced.
var holderLicenses = map[string]string{
	"MIT":          "permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated",
	"BSD-2-Clause": "redistribution and use in source and binary forms",
	"BSD-3-Clause": "redistribution and use in source and binary forms",
	"ISC":          "permission to use, copy, modify, and/or distribute this software for any purpose",
	"Zlib":         "this software is provided 'as-is', without any express or implied warranty",
}

// licenseFileName matches the names a package's own license file goes by.
var licenseFileName = regexp.MustCompile(`(?i)^(licen[sc]e|copying|copyright)`)

// packageLicense is one entry of `packageLicensesPath`.
type packageLicense struct {
	// Packages are crate or npm names, or "<name> <version>" for a package whose
	// versions differ.
	Packages []string `json:"packages"`
	License  string   `json:"license"`
	// File is the repo-relative text, Source the page it was read from.
	File   string `json:"file"`
	Source string `json:"source"`

	text string
	used bool
}

// packageLicenses answers a package's hand-kept text and remembers which it used.
type packageLicenses struct {
	entries []*packageLicense
}

// loadPackageLicenses reads and validates the list, reporting every problem at once.
func loadPackageLicenses(rootDir string) (*packageLicenses, error) {
	raw, err := os.ReadFile(filepath.Join(rootDir, filepath.FromSlash(packageLicensesPath)))
	if err != nil {
		return nil, fmt.Errorf("couldn't read %s: %w", packageLicensesPath, err)
	}
	var parsed struct {
		Comment string            `json:"comment"`
		Texts   []*packageLicense `json:"texts"`
	}
	if err := decodeStrict(raw, &parsed); err != nil {
		return nil, fmt.Errorf("couldn't parse %s: %w", packageLicensesPath, err)
	}
	var problems []string
	seen := map[string]bool{}
	for index, entry := range parsed.Texts {
		label := fmt.Sprintf("entry #%d (%s)", index+1, strings.Join(entry.Packages, ", "))
		if len(entry.Packages) == 0 {
			problems = append(problems, label+": `packages` is empty")
		}
		for _, name := range entry.Packages {
			if seen[name] {
				problems = append(problems, fmt.Sprintf("%s: `%s` is listed twice", label, name))
			}
			seen[name] = true
		}
		if problem := licenseExpressionProblem(entry.License); problem != "" {
			problems = append(problems, label+": "+problem)
		}
		if source, err := url.Parse(entry.Source); err != nil || source.Scheme != "https" {
			problems = append(problems, label+": `source` isn't an https link to the page the text was read from")
		}
		text, problem := readLicenseText(rootDir, entry.File)
		if problem != "" {
			problems = append(problems, label+": "+problem)
		}
		entry.text = text
	}
	if len(problems) > 0 {
		return nil, fmt.Errorf("%s has %d problem(s):\n%s", packageLicensesPath, len(problems), indentOutput(strings.Join(problems, "\n")))
	}
	return &packageLicenses{entries: parsed.Texts}, nil
}

// readLicenseText reads a committed license text, or says what's wrong with it.
func readLicenseText(rootDir, file string) (text, problem string) {
	if problem := creditedFileProblem(file, rootDir); problem != "" {
		return "", problem
	}
	if !strings.HasPrefix(file, thirdPartyLicensesDir+"/") {
		return "", fmt.Sprintf("`%s` isn't under `%s/`, which the check's `Inputs` fingerprint", file, thirdPartyLicensesDir)
	}
	raw, err := os.ReadFile(filepath.Join(rootDir, filepath.FromSlash(file)))
	if err != nil {
		return "", err.Error()
	}
	text = normalizeNewlines(string(raw))
	switch {
	case strings.TrimSpace(text) == "":
		return "", fmt.Sprintf("`%s` is empty", file)
	case strings.Contains(text, "```"):
		return "", fmt.Sprintf("`%s` holds a code fence, which would end its block in %s early", file, NoticesFileName)
	}
	return text, ""
}

// find answers the text for "<name> <version>", the versioned entry first.
func (licenses *packageLicenses) find(user string) (licenseText, bool) {
	name := user[:max(strings.LastIndex(user, " "), 0)]
	for _, key := range []string{user, name} {
		for _, entry := range licenses.entries {
			if slices.Contains(entry.Packages, key) {
				entry.used = true
				return licenseText{ID: entry.License, Text: entry.text, SourcePath: entry.Source}, true
			}
		}
	}
	return licenseText{}, false
}

// unused names the entries no shipped package needed in this run: the package
// left the graph, or ships its own file now. Only a note, never a failure, so a
// dependency bump doesn't stop on housekeeping.
func (licenses *packageLicenses) unused() []string {
	var names []string
	for _, entry := range licenses.entries {
		if !entry.used {
			names = append(names, entry.Packages[0])
		}
	}
	return names
}

// nameCopyrightHolders moves every crate on a blank template to its real text,
// where one of the two sources has it, and gives the rest their manifests'
// authors, as authors.
func nameCopyrightHolders(texts []licenseText, crates map[string]*crateSources, licenses *packageLicenses) ([]licenseText, error) {
	var found []licenseText
	for i := range texts {
		phrase, hasHolder := holderLicenses[texts[i].ID]
		if texts[i].SourcePath != "" || !hasHolder {
			continue
		}
		var unnamed []string
		for _, user := range texts[i].UsedBy {
			own, err := ownLicenseTexts(crates[user], texts[i].ID, phrase)
			if err != nil {
				return nil, err
			}
			if len(own) == 0 {
				if text, ok := licenses.find(user); ok {
					own = []licenseText{text}
				}
			}
			for _, text := range own {
				text.UsedBy = []string{user}
				found = append(found, text)
			}
			if len(own) == 0 {
				unnamed = append(unnamed, user)
			}
		}
		texts[i].UsedBy = unnamed
		texts[i].NoHolder = true
		for _, user := range unnamed {
			if crate := crates[user]; crate != nil && len(crate.authors) > 0 {
				texts[i].Authors = append(texts[i].Authors, user+" by "+strings.Join(withoutEmails(crate.authors), ", "))
			}
		}
	}
	texts = slices.DeleteFunc(texts, func(text licenseText) bool { return len(text.UsedBy) == 0 })
	return append(texts, mergeLicenseTexts(found)...), nil
}

// ownLicenseTexts reads the license files in a crate's root that hold the given
// license. Sorted by name (`os.ReadDir`), so every machine answers alike.
func ownLicenseTexts(crate *crateSources, id, phrase string) ([]licenseText, error) {
	if crate == nil || crate.dir == "" {
		return nil, nil
	}
	files, err := licenseFilesIn(crate.dir)
	if err != nil {
		return nil, fmt.Errorf("couldn't read `%s`'s sources: %w", crate.key(), err)
	}
	var own []licenseText
	for _, file := range files {
		if holdsLicense(file.Text, phrase) {
			file.ID = id
			own = append(own, file)
		}
	}
	return own, nil
}

// licenseFilesIn reads the license files right inside dir, by name.
func licenseFilesIn(dir string) ([]licenseText, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, err
	}
	var texts []licenseText
	for _, entry := range entries {
		if entry.IsDir() || !licenseFileName.MatchString(entry.Name()) {
			continue
		}
		raw, err := os.ReadFile(filepath.Join(dir, entry.Name()))
		if err != nil {
			return nil, err
		}
		texts = append(texts, licenseText{Text: normalizeNewlines(string(raw)), SourcePath: entry.Name()})
	}
	return texts, nil
}

func holdsLicense(text, phrase string) bool {
	return strings.Contains(strings.ToLower(strings.Join(strings.Fields(text), " ")), phrase)
}

// mergeLicenseTexts reproduces a text once however many packages carry it.
func mergeLicenseTexts(texts []licenseText) []licenseText {
	type identity struct {
		id, text, source string
		noHolder         bool
	}
	byIdentity := map[identity]*licenseText{}
	var merged []*licenseText
	for _, text := range texts {
		key := identity{text.ID, strings.TrimSpace(text.Text), text.SourcePath, text.NoHolder}
		known, ok := byIdentity[key]
		if !ok {
			known = &licenseText{ID: text.ID, Text: text.Text, SourcePath: text.SourcePath, NoHolder: text.NoHolder}
			byIdentity[key] = known
			merged = append(merged, known)
		}
		known.UsedBy = append(known.UsedBy, text.UsedBy...)
		known.Authors = append(known.Authors, text.Authors...)
	}
	out := make([]licenseText, 0, len(merged))
	for _, text := range merged {
		slices.Sort(text.UsedBy)
		text.UsedBy = slices.Compact(text.UsedBy)
		slices.Sort(text.Authors)
		text.Authors = slices.Compact(text.Authors)
		out = append(out, *text)
	}
	return out
}

// joinLicenseTexts makes the one list of texts the notices reproduce.
func joinLicenseTexts(rust, npm, vendored []licenseText) ([]licenseText, error) {
	texts, err := creditUnnamedNpm(slices.Concat(rust, npm, vendored))
	if err != nil {
		return nil, err
	}
	sortLicenseTexts(texts)
	return texts, nil
}

// sortLicenseTexts orders the texts by license, then by who they cover, then by
// where they come from: two texts may cover the very same package.
func sortLicenseTexts(texts []licenseText) {
	for i := range texts {
		texts[i].sortKey = texts[i].ID + "\x00" + strings.Join(texts[i].UsedBy, ",") + "\x00" + texts[i].SourcePath
	}
	slices.SortStableFunc(texts, func(a, b licenseText) int { return strings.Compare(a.sortKey, b.sortKey) })
}

// withoutEmails drops the address from each "Name <address>" in a manifest.
func withoutEmails(authors []string) []string {
	names := make([]string, 0, len(authors))
	for _, author := range authors {
		name, _, _ := strings.Cut(author, "<")
		if name = strings.TrimSpace(name); name != "" {
			names = append(names, name)
		}
	}
	return names
}

// unnamedPackages counts the packages whose text names no copyright holder.
func unnamedPackages(texts []licenseText) int {
	users := map[string]bool{}
	for _, text := range texts {
		if text.NoHolder {
			for _, user := range text.UsedBy {
				users[user] = true
			}
		}
	}
	return len(users)
}

// detectLicense names the license an npm package's file holds, which comes with no
// label of its own, or the package's whole expression when it can't tell.
func detectLicense(text, fallback string) string {
	if holdsLicense(text, "apache license version 2.0") {
		return "Apache-2.0"
	}
	for _, id := range slices.Sorted(maps.Keys(holderLicenses)) {
		// The two BSDs share a phrase, so the package's own expression decides those.
		if !strings.HasPrefix(id, "BSD-") && holdsLicense(text, holderLicenses[id]) {
			return id
		}
	}
	return fallback
}

func decodeStrict(raw []byte, into any) error {
	decoder := json.NewDecoder(strings.NewReader(string(raw)))
	decoder.DisallowUnknownFields()
	return decoder.Decode(into)
}
