// Command mac-app-size holds the Mac app to its size budget,
// `scripts/check/checks/mac-app-size-allowlist.json`. What it measures, where it runs, and how to
// lower or raise a number: CLAUDE.md beside this file.
//
//	go run . [-binary <Cmdr>] [-app <Cmdr.app>] [-dmg <file>] [-crates <sizes.json>] [-write [-raise "<why>"]]
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"strings"
)

const budgetRel = "../check/checks/mac-app-size-allowlist.json"

func main() {
	binary := flag.String("binary", "", "the stripped arm64 executable, for the code, unwind tables, and data")
	app := flag.String("app", "", "the arm64 `Cmdr.app`: its total, its resources, and its executable's parts")
	dmg := flag.String("dmg", "", "the arm64 DMG")
	cratesPath := flag.String("crates", "", "machine code per crate (`cmdr-write-symbols`), to name what grew")
	budgetPath := flag.String("budget", budgetRel, "the budget file")
	write := flag.Bool("write", false, "lower the budget to what was measured")
	raise := flag.String("raise", "", "with -write, also raise it, for this reason (needs David's OK)")
	flag.Parse()

	measured, err := measure(*binary, *app, *dmg)
	if err != nil {
		fail(err.Error())
	}
	crates, err := readCrates(*cratesPath)
	if err != nil {
		fail(err.Error())
	}
	b, err := readBudget(*budgetPath)
	if err != nil {
		fail(err.Error())
	}
	for _, name := range partOrder {
		if size, ok := measured[name]; ok {
			line := fmt.Sprintf("%-14s %10s", name, megabytes(size))
			if base, known := b.Parts[name]; known {
				line += fmt.Sprintf("  (%s on %s)", signedMegabytes(size-base.Bytes), megabytes(base.Bytes))
			}
			fmt.Println(line)
		}
	}

	if *write {
		changes, err := update(&b, measured, crates, *raise)
		if err != nil {
			fail(err.Error())
		}
		if len(changes) == 0 {
			fmt.Println("The budget already says this.")
			return
		}
		if err := b.write(*budgetPath); err != nil {
			fail(err.Error())
		}
		fmt.Println(join(changes))
		return
	}

	problems := judge(b, measured)
	if len(problems) == 0 {
		if lines := slack(b, measured); len(lines) > 0 {
			// `::warning::` puts it on the run's page in GitHub, and reads fine anywhere else.
			fmt.Printf("::warning::The Mac app shrank, so lower its budget: `./scripts/mac-app-size.sh -write`. %s\n", strings.Join(lines, "; "))
		}
		return
	}
	if len(crates) > 0 {
		if grew := biggestGrowth(b.Crates, crates); len(grew) > 0 {
			problems = append(problems, "", "Machine code that grew the most, by the crate behind it:")
			problems = append(problems, grew...)
		}
	}
	fail(fmt.Sprintf("The Mac app is more than %d%% over its size budget.\n%s\n\nMake it smaller, or ask David about a higher number: scripts/mac-app-size/CLAUDE.md", growthLimitPct, join(problems)))
}

// measure reads whatever it's given: `compile` has only the executable, `sign` the whole app.
func measure(binary, app, dmg string) (map[string]int64, error) {
	measured := map[string]int64{}
	if app != "" {
		parts, err := measureApp(app)
		if err != nil {
			return nil, err
		}
		maps.Copy(measured, parts)
		if binary == "" {
			binary = filepath.Join(app, "Contents", "MacOS", "Cmdr")
		}
	}
	if binary != "" {
		parts, err := measureExecutable(binary)
		if err != nil {
			return nil, err
		}
		maps.Copy(measured, parts)
	}
	if dmg != "" {
		info, err := os.Stat(dmg)
		if err != nil {
			return nil, err
		}
		measured[partDMG] = info.Size()
	}
	if len(measured) == 0 {
		return nil, fmt.Errorf("nothing to measure: pass -binary, -app, or -dmg")
	}
	return measured, nil
}

func readCrates(path string) (map[string]int64, error) {
	if path == "" {
		return nil, nil
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var crates map[string]int64
	if err := json.Unmarshal(raw, &crates); err != nil {
		return nil, fmt.Errorf("couldn't parse %s: %w", path, err)
	}
	return crates, nil
}

func fail(problem string) {
	fmt.Fprintln(os.Stderr, problem)
	os.Exit(1)
}
