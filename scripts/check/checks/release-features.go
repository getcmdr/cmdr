package checks

import (
	"fmt"
	"os/exec"
	"sort"
	"strings"
)

// The features a shipped build must never carry. Each opens a test door (fault
// injection, scripted devices, a file-backed secret store, the E2E socket bridge),
// and cargo unifies features per crate: one `features = ["testing"]` on a normal
// dependency anywhere in the tree turns the door on for the release, with every
// test and lint still green, because dev builds have it on anyway.
//
// `index-crate-isolation` runs this: it already reads the cargo graph, in the same lane.

// releasePackages are the packages the release pipeline builds and ships.
var releasePackages = []string{"cmdr", "cmdr-cli", "cmdr-explorer-command"}

// testOnlyFeatures are the feature names no shipped build may resolve, on any crate.
var testOnlyFeatures = map[string]bool{
	"testing":        true,
	"fuzzing":        true,
	"playwright-e2e": true,
	"smb-e2e":        true,
	"tooling":        true,
	"virtual-device": true,
	"virtual-mtp":    true,
}

// releaseFeatureViolations asks cargo's own resolver what a release build of each
// shipped package turns on: default features, every target, no dev-dependencies.
func releaseFeatureViolations(rootDir string) ([]string, error) {
	var problems []string
	for _, pkg := range releasePackages {
		cmd := exec.Command("cargo", "tree", "--locked", "-p", pkg, "-e", "no-dev,features", "--target", "all", "--prefix", "none")
		cmd.Dir = rootDir
		output, err := cmd.Output()
		if err != nil {
			return nil, fmt.Errorf("couldn't read the features `%s` ships with: %w", pkg, err)
		}
		for _, found := range testOnlyFeaturesIn(string(output)) {
			problems = append(problems, fmt.Sprintf("a release build of `%s` turns on %s: name it only in `[dev-dependencies]` "+
				"(`cargo tree -p %s -e no-dev,features --target all -i <crate>` shows who asks)", pkg, found, pkg))
		}
	}
	return problems, nil
}

// testOnlyFeaturesIn reads `cargo tree -e features --prefix none` output, whose feature
// lines are `<crate> feature "<name>"`, and answers each forbidden one once, sorted.
func testOnlyFeaturesIn(tree string) []string {
	seen := map[string]bool{}
	for line := range strings.Lines(tree) {
		crate, rest, isFeature := strings.Cut(line, ` feature "`)
		if !isFeature {
			continue
		}
		if name, _, closed := strings.Cut(rest, `"`); closed && testOnlyFeatures[name] {
			seen[fmt.Sprintf("`%s/%s`", crate, name)] = true
		}
	}
	found := make([]string, 0, len(seen))
	for item := range seen {
		found = append(found, item)
	}
	sort.Strings(found)
	return found
}
