package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
)

// growthLimitPct is how far over its baseline a part may go before the check fails.
const growthLimitPct = 2

// shownCrates is how many crates a failure names.
const shownCrates = 8

// budget is `scripts/check/checks/mac-app-size-allowlist.json`.
type budget struct {
	Comment string          `json:"$comment"`
	Parts   map[string]part `json:"parts"`
	// Crates is the machine code each crate was behind when the baseline was taken, to say what
	// grew. Nothing fails on one crate.
	Crates map[string]int64 `json:"crates"`
}

type part struct {
	Bytes int64 `json:"bytes"`
	// Reason is why the number was last raised. Empty until somebody raises it.
	Reason string `json:"reason,omitempty"`
}

func readBudget(path string) (budget, error) {
	var b budget
	raw, err := os.ReadFile(path)
	if err != nil {
		return b, fmt.Errorf("couldn't read the size budget: %w", err)
	}
	if err := json.Unmarshal(raw, &b); err != nil {
		return b, fmt.Errorf("couldn't parse the size budget: %w", err)
	}
	return b, nil
}

func (b budget) write(path string) error {
	var out bytes.Buffer
	enc := json.NewEncoder(&out)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(b); err != nil {
		return err
	}
	return os.WriteFile(path, out.Bytes(), 0o644)
}

// judge lists every measured part that's more than growthLimitPct over its baseline. A part nobody
// set a baseline for fails too: unmeasured growth is what the budget is against.
func judge(b budget, measured map[string]int64) []string {
	var problems []string
	for _, name := range partOrder {
		size, ok := measured[name]
		if !ok {
			continue
		}
		base, known := b.Parts[name]
		if !known {
			problems = append(problems, fmt.Sprintf("%s: %s, and the budget has no number for it", name, megabytes(size)))
			continue
		}
		if size*100 > base.Bytes*(100+growthLimitPct) {
			problems = append(problems, fmt.Sprintf("%s: %s, %.1f%% over its %s", name, megabytes(size),
				float64(size-base.Bytes)*100/float64(base.Bytes), megabytes(base.Bytes)))
		}
	}
	return problems
}

// slack names every part that's more than growthLimitPct under its number: room the app could grow
// back into with nobody noticing, until somebody lowers it.
func slack(b budget, measured map[string]int64) []string {
	var lines []string
	for _, name := range partOrder {
		size, ok := measured[name]
		if base, known := b.Parts[name]; ok && known && size*100 < base.Bytes*(100-growthLimitPct) {
			lines = append(lines, fmt.Sprintf("%s is %s under its number", name, megabytes(base.Bytes-size)))
		}
	}
	return lines
}

// biggestGrowth names the crates behind the most new machine code, biggest first.
func biggestGrowth(before, now map[string]int64) []string {
	type growth struct {
		crate string
		bytes int64
	}
	var all []growth
	for crate, size := range now {
		if grew := size - before[crate]; grew > 0 {
			all = append(all, growth{crate, grew})
		}
	}
	slices.SortFunc(all, func(a, b growth) int {
		if a.bytes != b.bytes {
			return int(b.bytes - a.bytes)
		}
		return strings.Compare(a.crate, b.crate)
	})
	var lines []string
	for _, g := range all[:min(len(all), shownCrates)] {
		note := ""
		if _, known := before[g.crate]; !known {
			note = " (new)"
		}
		lines = append(lines, fmt.Sprintf("%s %s%s", signedMegabytes(g.bytes), g.crate, note))
	}
	return lines
}

// update moves the baseline to what was measured. Down is free. Up takes a reason, which David has
// agreed to, and goes on every part that grew.
func update(b *budget, measured, crates map[string]int64, reason string) ([]string, error) {
	var changes, grew []string
	if b.Parts == nil {
		b.Parts = map[string]part{}
	}
	for _, name := range partOrder {
		size, ok := measured[name]
		if !ok {
			continue
		}
		base, known := b.Parts[name]
		switch {
		case !known:
			b.Parts[name] = part{Bytes: size}
			changes = append(changes, fmt.Sprintf("%s: %s, its first number", name, megabytes(size)))
		case size < base.Bytes:
			changes = append(changes, fmt.Sprintf("%s: %s -> %s", name, megabytes(base.Bytes), megabytes(size)))
			b.Parts[name] = part{Bytes: size, Reason: base.Reason}
		case size > base.Bytes && reason != "":
			changes = append(changes, fmt.Sprintf("%s: %s -> %s, raised", name, megabytes(base.Bytes), megabytes(size)))
			b.Parts[name] = part{Bytes: size, Reason: reason}
		case size*100 > base.Bytes*(100+growthLimitPct):
			grew = append(grew, name)
		}
	}
	if len(grew) > 0 {
		return nil, errors.New("over the budget: " + strings.Join(grew, ", ") + ". Raising it needs David's OK, then `-raise \"<why>\"`")
	}
	if len(changes) > 0 && len(crates) > 0 {
		b.Crates = crates
	}
	return changes, nil
}
