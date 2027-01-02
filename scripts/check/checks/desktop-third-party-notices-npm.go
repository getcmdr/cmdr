package checks

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
)

// The npm half of `third-party-notices`: what `pnpm licenses list` says ships in the
// desktop frontend.

type pnpmPackage struct {
	Name     string   `json:"name"`
	Versions []string `json:"versions"`
	License  string   `json:"license"`
	Homepage string   `json:"homepage"`
	Author   string   `json:"author"`
	// Paths are the installed copies, one or more per version.
	Paths []string `json:"paths"`
}

func collectNpmPackages(ctx *CheckContext, licenses *packageLicenses) ([]attributedPackage, []licenseText, error) {
	cmd := exec.Command("pnpm", "licenses", "list", "--json", "--prod", "--filter", "@cmdr/desktop")
	cmd.Dir = ctx.RootDir
	// stdout is the data and stderr the log: pnpm warnings (12.30's deprecated-setting
	// notice, for one) go to stderr and must never reach the JSON parse.
	var stdout, stderr bytes.Buffer
	if err := RunCommandTo(cmd, &stdout, &stderr); err != nil {
		return nil, nil, fmt.Errorf("`pnpm licenses list` failed\n%s", indentOutput(stdout.String()+stderr.String()))
	}

	byLicense, err := parsePnpmLicenses(stdout.String())
	if err != nil {
		return nil, nil, err
	}

	var texts []licenseText
	var packages []attributedPackage
	for license, entries := range byLicense {
		for _, entry := range entries {
			for _, version := range entry.Versions {
				packages = append(packages, attributedPackage{
					Name:    entry.Name,
					Version: version,
					License: firstNonEmpty(entry.License, license),
					URL:     entry.Homepage,
				})
			}
			found, err := npmLicenseTexts(entry, firstNonEmpty(entry.License, license), licenses)
			if err != nil {
				return nil, nil, err
			}
			texts = append(texts, found...)
		}
	}
	sortPackages(packages)
	return packages, mergeLicenseTexts(texts), nil
}

// npmLicenseTexts reads the license files each installed copy of a package ships,
// or its hand-kept text. A package with neither says "MIT" in its manifest and no more,
// like the crates `nameCopyrightHolders` leaves on the blank template.
func npmLicenseTexts(entry pnpmPackage, expression string, licenses *packageLicenses) ([]licenseText, error) {
	var texts []licenseText
	for _, dir := range entry.Paths {
		version, err := npmPackageVersion(dir)
		if err != nil {
			return nil, fmt.Errorf("couldn't read `%s`'s installed copy (run `pnpm install`): %w", entry.Name, err)
		}
		user := entry.Name + " " + version
		found, err := licenseFilesIn(dir)
		if err != nil {
			return nil, err
		}
		for i := range found {
			found[i].ID = detectLicense(found[i].Text, expression)
		}
		if len(found) == 0 {
			text, ok := licenses.find(user)
			if !ok {
				// No text yet: `creditUnnamedNpm` puts it on the crates' standard one.
				text = licenseText{ID: expression, NoHolder: true}
				if entry.Author != "" {
					text.Authors = []string{user + " by " + strings.Join(withoutEmails([]string{entry.Author}), "")}
				}
			}
			found = []licenseText{text}
		}
		for _, text := range found {
			text.UsedBy = []string{user}
			texts = append(texts, text)
		}
	}
	return texts, nil
}

// creditUnnamedNpm moves the npm packages without any text onto the standard one
// cargo-about gave the crates in the same position, under the same license.
func creditUnnamedNpm(texts []licenseText) ([]licenseText, error) {
	kept := make([]licenseText, 0, len(texts))
	var unnamed []licenseText
	for _, text := range texts {
		if text.NoHolder && text.Text == "" {
			unnamed = append(unnamed, text)
		} else {
			kept = append(kept, text)
		}
	}
	for _, text := range unnamed {
		at := slices.IndexFunc(kept, func(known licenseText) bool { return known.NoHolder && known.ID == text.ID })
		if at < 0 {
			return nil, fmt.Errorf("%s: no license file, and no text here to credit %s with. Read it from the package's own repo and add it to `%s`"+
				" (`scripts/check/checks/DETAILS.md` § License texts a package doesn't ship)",
				strings.Join(text.UsedBy, ", "), text.ID, packageLicensesPath)
		}
		standard := &kept[at]
		standard.UsedBy = append(standard.UsedBy, text.UsedBy...)
		standard.Authors = append(standard.Authors, text.Authors...)
	}
	return kept, nil
}

func npmPackageVersion(dir string) (string, error) {
	raw, err := os.ReadFile(filepath.Join(dir, "package.json"))
	if err != nil {
		return "", err
	}
	var manifest struct {
		Version string `json:"version"`
	}
	if err := json.Unmarshal(raw, &manifest); err != nil {
		return "", err
	}
	return manifest.Version, nil
}

// parsePnpmLicenses reads `pnpm licenses list --json` output: the first JSON object
// in it, skipping progress noise before it and ignoring anything after it, so a
// warning pnpm prints on the same stream can't break the parse.
func parsePnpmLicenses(output string) (map[string][]pnpmPackage, error) {
	start := strings.Index(output, "{")
	if start < 0 {
		return nil, fmt.Errorf("`pnpm licenses list` produced no JSON\n%s", indentOutput(output))
	}
	byLicense := map[string][]pnpmPackage{}
	if err := json.NewDecoder(strings.NewReader(output[start:])).Decode(&byLicense); err != nil {
		return nil, fmt.Errorf("couldn't parse `pnpm licenses list` output: %w", err)
	}
	return byLicense, nil
}
