package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"sort"
	"strings"

	"github.com/BurntSushi/toml"
)

const (
	macReleaseProfileRel  = "apps/desktop/src-tauri/release-profile-macos.toml"
	macColdCratesFileName = "mac-release-cold-crates.json"
)

// RunMacReleaseProfile fails unless every crate in the Mac app is listed as hot (built for speed,
// in `release-profile-macos.toml`) or cold (built for size, in `mac-release-cold-crates.json`).
//
// The profile's default is size, so a crate nobody thought about ships small and, if it does work
// per file or per byte, slow. Nothing else would say so: the lists are the only place where
// somebody decides. A local run drops cold crates that left the app; a new one is a decision, so
// nothing adds it.
func RunMacReleaseProfile(ctx *CheckContext) (CheckResult, error) {
	profile, err := readMacReleaseProfile(filepath.Join(ctx.RootDir, macReleaseProfileRel))
	if err != nil {
		return CheckResult{}, err
	}
	coldPath := filepath.Join(ctx.RootDir, "scripts", "check", "checks", macColdCratesFileName)
	cold, err := readMacColdCrates(coldPath)
	if err != nil {
		return CheckResult{}, err
	}
	shipped, err := macAppCrates(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}

	verdict := judgeMacReleaseProfile(profile, cold.Crates, shipped)
	if len(verdict.problems) > 0 {
		return CheckResult{}, fmt.Errorf("%s", indentOutput(strings.Join(verdict.problems, "\n")))
	}
	if len(verdict.goneCold) > 0 {
		gone := strings.Join(verdict.goneCold, ", ")
		if ctx.CI {
			// Nothing to decide, and a lockfile refresh by Renovate does it, so it mustn't go red.
			return Success(fmt.Sprintf("the next local run drops what the Mac app no longer has from %s: %s", macColdCratesFileName, gone)), nil
		}
		cold.Crates = slices.DeleteFunc(cold.Crates, func(name string) bool { return slices.Contains(verdict.goneCold, name) })
		if err := writeJSONAllowlist(coldPath, cold); err != nil {
			return CheckResult{}, err
		}
		return SuccessWithChanges(fmt.Sprintf("dropped %s from %s", gone, macColdCratesFileName)), nil
	}
	return Success(fmt.Sprintf("%d crates built for speed, %d for size", len(profile.hot), len(cold.Crates))), nil
}

// macReleaseProfile is what this check reads of `release-profile-macos.toml`.
type macReleaseProfile struct {
	settings crateProfile
	hot      map[string]crateProfile
}

type crateProfile struct {
	// OptLevel is a number or a string ("s") in a cargo profile.
	OptLevel     any   `toml:"opt-level"`
	CodegenUnits int64 `toml:"codegen-units"`
}

func (p crateProfile) is(level string, units int64) bool {
	return fmt.Sprint(p.OptLevel) == level && p.CodegenUnits == units
}

func readMacReleaseProfile(path string) (macReleaseProfile, error) {
	var file struct {
		Profile struct {
			Release struct {
				OptLevel     any                     `toml:"opt-level"`
				CodegenUnits int64                   `toml:"codegen-units"`
				Package      map[string]crateProfile `toml:"package"`
			} `toml:"release"`
		} `toml:"profile"`
	}
	meta, err := toml.DecodeFile(path, &file)
	if err != nil {
		return macReleaseProfile{}, fmt.Errorf("couldn't read the Mac release profile: %w", err)
	}
	// Any other setting reaches the shipped app unseen: `panic = "abort"` would end a copy in one pane
	// with a bad PDF in the other.
	if unknown := meta.Undecoded(); len(unknown) > 0 {
		return macReleaseProfile{}, fmt.Errorf("%s may only set `opt-level` and `codegen-units`, and it sets %v", macReleaseProfileRel, unknown)
	}
	release := file.Profile.Release
	return macReleaseProfile{
		settings: crateProfile{OptLevel: release.OptLevel, CodegenUnits: release.CodegenUnits},
		hot:      release.Package,
	}, nil
}

type macColdCrates struct {
	Comment string   `json:"$comment"`
	Crates  []string `json:"crates"`
}

func readMacColdCrates(path string) (macColdCrates, error) {
	var cold macColdCrates
	raw, err := os.ReadFile(path)
	if err != nil {
		return cold, fmt.Errorf("couldn't read the cold crates: %w", err)
	}
	if err := json.Unmarshal(raw, &cold); err != nil {
		return cold, fmt.Errorf("couldn't parse %s: %w", macColdCratesFileName, err)
	}
	return cold, nil
}

type macProfileVerdict struct {
	problems []string
	// goneCold are cold crates the app no longer has, which a local run drops.
	goneCold []string
}

// judgeMacReleaseProfile holds both lists to the crates the Mac app is built from.
func judgeMacReleaseProfile(profile macReleaseProfile, cold, shipped []string) macProfileVerdict {
	var v macProfileVerdict
	if !profile.settings.is("s", 1) {
		v.problems = append(v.problems, fmt.Sprintf("%s: the default has to stay `opt-level = \"s\"`, `codegen-units = 1`, which is what a cold crate gets", macReleaseProfileRel))
	}

	var unlisted []string
	for _, name := range shipped {
		_, hot := profile.hot[name]
		switch isCold := slices.Contains(cold, name); {
		case hot && isCold:
			v.problems = append(v.problems, fmt.Sprintf("%s is listed as hot and as cold", name))
		case !hot && !isCold:
			unlisted = append(unlisted, name)
		}
	}
	if len(unlisted) > 0 {
		v.problems = append(v.problems, fmt.Sprintf(
			"New in the Mac app, and on neither list: %s\n"+
				"  Work per file, row, byte, or keystroke: add it to %s (`opt-level = 3`, `codegen-units = 16`).\n"+
				"  Anything else: add its name to scripts/check/checks/%s. How to tell: scripts/check/checks/DETAILS.md § \"The Mac release profile\"",
			strings.Join(unlisted, ", "), macReleaseProfileRel, macColdCratesFileName))
	}

	for _, name := range sortedKeys(profile.hot) {
		if !slices.Contains(shipped, name) {
			v.problems = append(v.problems, fmt.Sprintf("%s: the Mac app no longer has %s, drop its block", macReleaseProfileRel, name))
		} else if !profile.hot[name].is("3", 16) {
			v.problems = append(v.problems, fmt.Sprintf("%s: %s has to be `opt-level = 3`, `codegen-units = 16`, the settings the benchmarks cleared", macReleaseProfileRel, name))
		}
	}
	for _, name := range cold {
		if !slices.Contains(shipped, name) {
			v.goneCold = append(v.goneCold, name)
		}
	}
	return v
}

// macAppCrates are the crates whose code is in the arm64 Mac app: what `cmdr` reaches through normal
// dependencies, without the procedural macros, which run in the compiler.
func macAppCrates(rootDir string) ([]string, error) {
	cmd := exec.Command("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "aarch64-apple-darwin")
	cmd.Dir = rootDir
	output, err := cmd.Output()
	if err != nil {
		return nil, fmt.Errorf("couldn't read the cargo dependency graph: %w", err)
	}
	return macAppCratesFrom(output)
}

func macAppCratesFrom(metadata []byte) ([]string, error) {
	var meta struct {
		Packages []struct {
			ID      string `json:"id"`
			Name    string `json:"name"`
			Targets []struct {
				Kind []string `json:"kind"`
			} `json:"targets"`
		} `json:"packages"`
		Resolve struct {
			Nodes []struct {
				ID   string `json:"id"`
				Deps []struct {
					Pkg      string `json:"pkg"`
					DepKinds []struct {
						Kind *string `json:"kind"`
					} `json:"dep_kinds"`
				} `json:"deps"`
			} `json:"nodes"`
		} `json:"resolve"`
	}
	if err := json.Unmarshal(metadata, &meta); err != nil {
		return nil, fmt.Errorf("couldn't parse `cargo metadata` output: %w", err)
	}

	names, macros := map[string]string{}, map[string]bool{}
	for _, pkg := range meta.Packages {
		names[pkg.ID] = pkg.Name
		for _, target := range pkg.Targets {
			macros[pkg.ID] = macros[pkg.ID] || slices.Contains(target.Kind, "proc-macro")
		}
	}
	linked := map[string][]string{}
	for _, node := range meta.Resolve.Nodes {
		for _, dep := range node.Deps {
			for _, kind := range dep.DepKinds {
				if kind.Kind == nil && !macros[dep.Pkg] {
					linked[node.ID] = append(linked[node.ID], dep.Pkg)
				}
			}
		}
	}
	for id, name := range names {
		if name == "cmdr" {
			return reachedNames(id, linked, names), nil
		}
	}
	return nil, fmt.Errorf("the workspace has no `cmdr` package, so this check would hold nothing")
}

// reachedNames are the names of every package reached from root, root included, sorted and once each.
func reachedNames(root string, next map[string][]string, names map[string]string) []string {
	seen, queue := map[string]bool{root: true}, []string{root}
	crates := map[string]bool{}
	for len(queue) > 0 {
		id := queue[0]
		queue = queue[1:]
		crates[names[id]] = true
		for _, dep := range next[id] {
			if !seen[dep] {
				seen[dep] = true
				queue = append(queue, dep)
			}
		}
	}
	out := make([]string, 0, len(crates))
	for name := range crates {
		out = append(out, name)
	}
	sort.Strings(out)
	return out
}
