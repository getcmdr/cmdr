package main

import (
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func baseline() budget {
	return budget{
		Parts:  map[string]part{partApp: {Bytes: 100_000_000}, partDMG: {Bytes: 50_000_000, Reason: "once"}},
		Crates: map[string]int64{"cmdr_lib": 40_000_000, "gone": 1_000_000},
	}
}

func TestAPartMayGrowTwoPercentAndNoMore(t *testing.T) {
	if problems := judge(baseline(), map[string]int64{partApp: 102_000_000, partDMG: 1}); len(problems) != 0 {
		t.Errorf("2%% over is allowed: %v", problems)
	}
	problems := judge(baseline(), map[string]int64{partApp: 102_000_001})
	if len(problems) != 1 || !strings.HasPrefix(problems[0], "app: 102.0 MB, 2.0% over its 100.0 MB") {
		t.Errorf("got %v", problems)
	}
}

func TestAShrunkPartAsksForALowerNumber(t *testing.T) {
	got := slack(baseline(), map[string]int64{partApp: 97_000_000, partDMG: 49_500_000})
	if want := []string{"app is 3.0 MB under its number"}; !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestAPartWithNoNumberFails(t *testing.T) {
	if problems := judge(baseline(), map[string]int64{partData: 1}); len(problems) != 1 {
		t.Errorf("got %v", problems)
	}
}

func TestGrowthIsNamedByCrateBiggestFirst(t *testing.T) {
	got := biggestGrowth(baseline().Crates, map[string]int64{"cmdr_lib": 41_000_000, "new_one": 3_000_000, "smaller": 0})
	if want := []string{"+3.0 MB new_one (new)", "+1.0 MB cmdr_lib"}; !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestShrinkingLowersTheNumberAndKeepsItsReason(t *testing.T) {
	b := baseline()
	crates := map[string]int64{"cmdr_lib": 1}
	changes, err := update(&b, map[string]int64{partApp: 100_000_001, partDMG: 40_000_000}, crates, "")
	if err != nil || len(changes) != 1 {
		t.Fatalf("got %v, %v", changes, err)
	}
	if b.Parts[partDMG].Bytes != 40_000_000 || b.Parts[partDMG].Reason != "once" {
		t.Errorf("dmg = %+v", b.Parts[partDMG])
	}
	if b.Parts[partApp].Bytes != 100_000_000 {
		t.Error("growth inside the limit must not move the number, or 2% a night adds up")
	}
	if b.Crates["cmdr_lib"] != 1 {
		t.Error("the crates belong to the numbers they were measured with")
	}
}

func TestRaisingTakesAReason(t *testing.T) {
	b := baseline()
	over := map[string]int64{partApp: 120_000_000}
	if _, err := update(&b, over, nil, ""); err == nil || b.Parts[partApp].Bytes != 100_000_000 {
		t.Errorf("raised without a reason: %v, %+v", err, b.Parts[partApp])
	}
	if _, err := update(&b, over, nil, "a PDF engine"); err != nil {
		t.Fatal(err)
	}
	if got := b.Parts[partApp]; got != (part{Bytes: 120_000_000, Reason: "a PDF engine"}) {
		t.Errorf("got %+v", got)
	}
}

// The committed budget has a number for every part, so no lane can pass by measuring nothing.
func TestTheCommittedBudgetIsWhole(t *testing.T) {
	b, err := readBudget(filepath.FromSlash(budgetRel))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range partOrder {
		if b.Parts[name].Bytes <= 0 {
			t.Errorf("no number for %s", name)
		}
	}
}
