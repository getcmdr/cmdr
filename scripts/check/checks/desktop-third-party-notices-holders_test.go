package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const (
	testMITBody     = "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and\n  associated documentation files"
	testMITTemplate = "MIT License\n\nCopyright (c) <year> <copyright holders>\n\n" + testMITBody
)

// crateWith makes a crate whose source folder holds the given files.
func crateWith(t *testing.T, name string, files map[string]string, authors ...string) *crateSources {
	t.Helper()
	dir := t.TempDir()
	for file, text := range files {
		if err := os.WriteFile(filepath.Join(dir, file), []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return &crateSources{name: name, version: "1.0.0", dir: dir, authors: authors}
}

func TestNameCopyrightHoldersTakesTheCratesOwnFileThenTheListThenSaysNobodysNamed(t *testing.T) {
	crates := map[string]*crateSources{}
	for _, crate := range []*crateSources{
		// Under a name and a layout cargo-about passes over, CRLF and all.
		crateWith(t, "own", map[string]string{
			"license-mit":        "Copyright (c) Test Corp\r\n" + testMITBody,
			"license-apache-2.0": "Apache License",
		}),
		// Ships its own text, so the list's entry for it stays unused.
		crateWith(t, "own-and-listed", map[string]string{"COPYING": "Copyright (c) Own Holder\n" + testMITBody}),
		crateWith(t, "listed", nil, "Listed Author <listed@example.com>"),
		crateWith(t, "unnamed", nil, "Test Author <test@example.com>", "Second Author"),
	} {
		crates[crate.key()] = crate
	}
	licenses := &packageLicenses{entries: []*packageLicense{
		{Packages: []string{"listed"}, License: "MIT", Source: "https://example.com/LICENSE", text: "Copyright (c) Repo Holder\n" + testMITBody},
		{Packages: []string{"own-and-listed"}, License: "MIT", Source: "https://example.com/2", text: "stale"},
	}}
	texts := []licenseText{
		{ID: "MIT", Text: testMITTemplate, UsedBy: []string{"listed 1.0.0", "own 1.0.0", "own-and-listed 1.0.0", "unnamed 1.0.0"}},
		{ID: "Apache-2.0", Text: "Apache License", UsedBy: []string{"listed 1.0.0"}},
	}

	got, err := nameCopyrightHolders(texts, crates, licenses)
	if err != nil {
		t.Fatal(err)
	}
	byUser := map[string]licenseText{}
	for _, text := range got {
		for _, user := range text.UsedBy {
			byUser[text.ID+" "+user] = text
		}
	}
	for user, want := range map[string]string{
		"MIT own 1.0.0":            "Copyright (c) Test Corp\n",
		"MIT own-and-listed 1.0.0": "Own Holder",
		"MIT listed 1.0.0":         "Repo Holder",
		"MIT unnamed 1.0.0":        "<copyright holders>",
		"Apache-2.0 listed 1.0.0":  "Apache License",
	} {
		if !strings.Contains(byUser[user].Text, want) {
			t.Errorf("%s is credited with %q, want %q in it", user, byUser[user].Text, want)
		}
	}
	unnamed := byUser["MIT unnamed 1.0.0"]
	if !unnamed.NoHolder || len(unnamed.UsedBy) != 1 {
		t.Errorf("the standard text should cover only the unnamed crate, marked as such: %+v", unnamed)
	}
	if authors := strings.Join(unnamed.Authors, ";"); authors != "unnamed 1.0.0 by Test Author, Second Author" {
		t.Errorf("authors: %q", authors)
	}
	if byUser["Apache-2.0 listed 1.0.0"].NoHolder {
		t.Error("Apache-2.0's text has no copyright line to leave blank")
	}
	if unused := strings.Join(licenses.unused(), ","); unused != "own-and-listed" {
		t.Errorf("unused entries: %q", unused)
	}
}

func TestPackageLicensesPreferTheVersionedEntry(t *testing.T) {
	licenses := &packageLicenses{entries: []*packageLicense{
		{Packages: []string{"@scope/a"}, text: "any"},
		{Packages: []string{"@scope/a 1.0.0"}, text: "1.0.0"},
	}}
	for user, want := range map[string]string{"@scope/a 1.0.0": "1.0.0", "@scope/a 2.0.0": "any"} {
		if got, ok := licenses.find(user); !ok || got.Text != want {
			t.Errorf("%s: got %q, %v", user, got.Text, ok)
		}
	}
	if _, ok := licenses.find("b 1.0.0"); ok {
		t.Error("found a text for a package nobody listed")
	}
}

func TestNpmLicenseTextsReadTheInstalledCopies(t *testing.T) {
	withFile, without := t.TempDir(), t.TempDir()
	for file, text := range map[string]string{
		filepath.Join(withFile, "package.json"): `{"version":"1.2.3"}`,
		filepath.Join(withFile, "LICENSE"):      "Copyright (c) Npm Holder\n" + testMITBody,
		filepath.Join(without, "package.json"):  `{"version":"2.0.0"}`,
	} {
		if err := os.WriteFile(file, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	none := &packageLicenses{}
	texts, err := npmLicenseTexts(pnpmPackage{Name: "a", Paths: []string{withFile}}, "MIT OR Apache-2.0", none)
	if err != nil || len(texts) != 1 || texts[0].ID != "MIT" || texts[0].UsedBy[0] != "a 1.2.3" {
		t.Fatalf("got %+v, %v", texts, err)
	}
	texts, err = npmLicenseTexts(pnpmPackage{Name: "b", Author: "Test Author", Paths: []string{without}}, "MIT", none)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := creditUnnamedNpm(texts); err == nil || !strings.Contains(err.Error(), "b 2.0.0") {
		t.Errorf("a package without any text passed: %v", err)
	}
	merged, err := creditUnnamedNpm(append(texts, licenseText{ID: "MIT", Text: testMITTemplate, NoHolder: true, UsedBy: []string{"crate 1.0.0"}}))
	if err != nil || len(merged) != 1 || len(merged[0].UsedBy) != 2 || merged[0].Authors[0] != "b 2.0.0 by Test Author" {
		t.Errorf("got %+v, %v", merged, err)
	}
}

func TestThePackageLicenseListLoads(t *testing.T) {
	licenses, err := loadPackageLicenses(repoRootForTest(t))
	if err != nil {
		t.Fatal(err)
	}
	if len(licenses.entries) == 0 {
		t.Error("no entries: the list or the parse is broken")
	}
}
