package checks

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// Rule 10 of `ci-coverage`: the docs-only fast path runs every check a docs-only PR can break.
//
// On such a PR `changes` runs `scripts/check-docs.sh` in the light lane's place and nothing else
// (`docs/tooling/ci.md` § The docs-only fast path). So a check that reads a doc of the class and
// isn't in that script would never see the edit that breaks it. The class is what `ci.yml`'s
// filters say it is: a tracked file `beyond-docs` doesn't match, and no lane's filter does either.
// Only the light lane's ungated checks matter: every other check sits behind a filter, which by
// that definition no file of the class turns on.

// docsOnlyScript is the one place that lists the docs checks, for CI and for a local run.
const docsOnlyScript = "scripts/check-docs.sh"

// docsOnlyFilterName and docsOnlyLightFilterName mirror `scripts/lane-markers/delta.go`.
const (
	docsOnlyFilterName      = "beyond-docs"
	docsOnlyLightFilterName = "light"
)

// docsOnlyOwnChecks are the checks the script runs itself rather than through this runner.
var docsOnlyOwnChecks = map[string]bool{"oxfmt": true}

// docsOnlySkippedChecks are the checks whose Inputs reach a doc of the class though editing or
// adding one can't break them, each with why. Deleting or renaming a doc is outside the class.
var docsOnlySkippedChecks = map[string]string{
	"analytics-event-catalog":              "the one doc it reads, `analytics/DETAILS.md`, is out of the class (`docs-with-readers`)",
	"analytics-settings-defaults":          "it compares a manifest generated from the settings registry's TypeScript, not the docs beside it",
	"desktop-group-policy-fresh":           "it compares the policy template files its generator writes, and the generator writes no doc",
	"desktop-rust-property-mutant-records": "a mutant record names Rust sources, never a doc",
	"file-length":                          "it measures source files, not Markdown (`fileLengthSourceExtensions`)",
	"go-version-single-source":             "it scans code and config, not Markdown (`goVersionScanExtensions`)",
	"website-trust-sources":                "it checks that each mapped path still matches a tracked file, which only a deletion or a rename can break",
}

var docsOnlyListRe = regexp.MustCompile(`(?m)^DOCS_CHECKS=([a-z0-9,-]+)$`)

// validateDocsOnlyChecks is rule 10.
func validateDocsOnlyChecks(rootDir, ciYml string) []string {
	script, err := os.ReadFile(filepath.Join(rootDir, filepath.FromSlash(docsOnlyScript)))
	if err != nil {
		return []string{fmt.Sprintf("%s: %v; the docs-only fast path runs it", docsOnlyScript, err)}
	}
	m := docsOnlyListRe.FindStringSubmatch(string(script))
	if m == nil {
		return []string{docsOnlyScript + " has no `DOCS_CHECKS=<ids>` line to read its checks from"}
	}
	docs, err := docsOnlyFiles(rootDir, ciYml)
	if err != nil {
		return []string{err.Error()}
	}
	ungated, err := ungatedLightChecks(rootDir)
	if err != nil {
		return []string{err.Error()}
	}
	return docsOnlyMisses(ungated, strings.Split(m[1], ","), docs)
}

// docsOnlyLightLane is the lane the docs step stands in for.
const docsOnlyLightLane = "light-lane.yml"

// ungatedLightChecks are the checks the light lane runs on every change.
func ungatedLightChecks(rootDir string) ([]CheckDefinition, error) {
	ids, err := laneFileCheckIDs(rootDir, docsOnlyLightLane)
	if err != nil {
		return nil, err
	}
	gated := map[string]bool{}
	for _, checks := range ciFilterGatedChecks {
		for _, id := range checks {
			gated[id] = true
		}
	}
	var out []CheckDefinition
	for _, id := range ids {
		if def := ciCoverageLookup(id); def != nil && !gated[def.ID] {
			out = append(out, *def)
		}
	}
	return out, nil
}

// docsOnlyFiles lists the tracked files of the class.
func docsOnlyFiles(rootDir, ciYml string) ([]string, error) {
	filters := parseCIFilters(ciYml)
	if len(filters[docsOnlyFilterName]) == 0 {
		return nil, fmt.Errorf("ci.yml has no `%s` filter, which defines the docs-only class", docsOnlyFilterName)
	}
	tracked, err := corpus.GitLsFiles(rootDir)
	if err != nil {
		return nil, err
	}
	var docs []string
	for _, f := range tracked {
		if !inDocsOnlyClass(f, filters) {
			continue
		}
		docs = append(docs, f)
	}
	return docs, nil
}

func inDocsOnlyClass(file string, filters map[string][]string) bool {
	for name, patterns := range filters {
		if name != docsOnlyLightFilterName && matchesAny(file, patterns) {
			return false
		}
	}
	return true
}

// docsOnlyMisses names every way the script's list and the light lane's checks disagree about docs.
func docsOnlyMisses(light []CheckDefinition, listed, docs []string) []string {
	runs := map[string]bool{}
	for _, id := range listed {
		runs[id] = true
	}
	var violations []string
	known := map[string]bool{}
	for i := range light {
		def := &light[i]
		known[def.ID] = true
		_, skipped := docsOnlySkippedChecks[def.ID]
		doc := firstMatch(docs, def.Inputs)
		switch {
		case doc == "":
			if skipped {
				violations = append(violations, fmt.Sprintf("docsOnlySkippedChecks names `%s`, which reads no doc of the class; drop the stale entry", def.ID))
			}
		case runs[def.ID] || docsOnlyOwnChecks[def.ID] || skipped:
		default:
			violations = append(violations, fmt.Sprintf(
				"`%s` reads `%s`, but a docs-only PR never runs it: add it to %s, or say in docsOnlySkippedChecks why a doc edit can't break it",
				def.ID, doc, docsOnlyScript))
		}
	}
	for _, id := range listed {
		if !known[id] {
			violations = append(violations, fmt.Sprintf("%s runs `%s`, which isn't a check the light lane runs on every change", docsOnlyScript, id))
		}
	}
	sort.Strings(violations)
	return violations
}

func firstMatch(files, patterns []string) string {
	for _, f := range files {
		if matchesAny(f, patterns) {
			return f
		}
	}
	return ""
}
