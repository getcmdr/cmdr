package checks

import (
	"fmt"
	"sort"
)

// shuttlePropertyKind: every interleaving test (`fn shuttle_*`, see
// `desktop-rust-shuttle.go`) is a property, named by its function. Its catcher
// is that one test, built and run the way the lane runs it. The tests explore a
// few hundred schedules each, so a mutant that needs a particular interleaving
// is still caught on every run, not on a lucky one.
var shuttlePropertyKind = propertyKind{
	name:       "shuttle",
	properties: shuttlePropertyNames,
	// A Shuttle record takes no field of its own: the test IS the input.
	checkRecord: func(_ string, r mutantRecord) []string {
		if r.Input != "" {
			return []string{"`input` is set; a shuttle record runs its test, which needs none"}
		}
		return nil
	},
	prepare: EnsureCargoNextest,
	build:   mutantTestBuild(shuttleMutantTest),
	run:     mutantTestRun(shuttleMutantTest),
}

// shuttlePropertyNames lists every interleaving test, sorted.
func shuttlePropertyNames(rootDir string) ([]string, error) {
	tests, err := shuttleTests(rootDir)
	if err != nil {
		return nil, err
	}
	names := make([]string, 0, len(tests))
	for name := range tests {
		names = append(names, name)
	}
	sort.Strings(names)
	return names, nil
}

// shuttleMutantTest is a record's interleaving test, built with the crate's
// `shuttle` feature as the lane builds it.
func shuttleMutantTest(tree string, r mutantRecord) (mutantTest, error) {
	_, name := r.kindAndName()
	tests, err := shuttleTests(tree)
	if err != nil {
		return mutantTest{}, err
	}
	c, ok := tests[name]
	if !ok {
		return mutantTest{}, fmt.Errorf("no interleaving test named %s in the tree", name)
	}
	return mutantTest{pkg: c.pkg, features: "shuttle", filter: fmt.Sprintf("test(/::%s$/)", name)}, nil
}
