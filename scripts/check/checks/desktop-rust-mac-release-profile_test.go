package checks

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

var (
	coldSettings = crateProfile{OptLevel: "s", CodegenUnits: 1}
	hotSettings  = crateProfile{OptLevel: int64(3), CodegenUnits: 16}
)

func TestMacReleaseProfileVerdicts(t *testing.T) {
	good := macReleaseProfile{settings: coldSettings, hot: map[string]crateProfile{"cmdr-search": hotSettings}}
	shipped := []string{"cmdr", "cmdr-search"}

	cases := []struct {
		name    string
		profile macReleaseProfile
		cold    []string
		shipped []string
		problem string // a part of the one problem, "" for none
		gone    []string
	}{
		{"every crate in one list", good, []string{"cmdr"}, shipped, "", nil},
		{"a new crate on neither", good, []string{"cmdr"}, append(slices.Clone(shipped), "new-crate"), "on neither list: new-crate", nil},
		{"a crate on both", good, []string{"cmdr", "cmdr-search"}, shipped, "cmdr-search is listed as hot and as cold", nil},
		{"a hot crate that left", good, []string{"cmdr"}, []string{"cmdr"}, "no longer has cmdr-search", nil},
		{"a cold crate that left", good, []string{"cmdr", "gone"}, shipped, "", []string{"gone"}},
		{
			"a hot crate at other settings",
			macReleaseProfile{settings: coldSettings, hot: map[string]crateProfile{"cmdr-search": coldSettings}},
			[]string{"cmdr"}, shipped, "cmdr-search has to be `opt-level = 3`", nil,
		},
		{
			"a default that isn't small",
			macReleaseProfile{settings: hotSettings, hot: good.hot},
			[]string{"cmdr"}, shipped, "the default has to stay", nil,
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			v := judgeMacReleaseProfile(c.profile, c.cold, c.shipped)
			if c.problem == "" && len(v.problems) > 0 {
				t.Errorf("unexpected problems: %v", v.problems)
			}
			if c.problem != "" && (len(v.problems) != 1 || !strings.Contains(v.problems[0], c.problem)) {
				t.Errorf("got %v, want one problem with %q", v.problems, c.problem)
			}
			if !slices.Equal(v.goneCold, c.gone) {
				t.Errorf("gone = %v, want %v", v.goneCold, c.gone)
			}
		})
	}
}

// Normal dependencies only: a build script, a dev-dependency, and a procedural macro (with what it
// pulls in) put no code in the app.
func TestMacAppCratesFollowsWhatIsLinked(t *testing.T) {
	const metadata = `{
	  "packages": [
	    {"id": "app", "name": "cmdr", "targets": [{"kind": ["lib"]}]},
	    {"id": "a", "name": "linked", "targets": [{"kind": ["lib"]}]},
	    {"id": "b", "name": "linked-through", "targets": [{"kind": ["lib"]}]},
	    {"id": "m", "name": "a-macro", "targets": [{"kind": ["proc-macro"]}]},
	    {"id": "ms", "name": "only-the-macro-uses", "targets": [{"kind": ["lib"]}]},
	    {"id": "t", "name": "test-only", "targets": [{"kind": ["lib"]}]},
	    {"id": "s", "name": "build-only", "targets": [{"kind": ["lib"]}]}
	  ],
	  "resolve": {"nodes": [
	    {"id": "app", "deps": [
	      {"pkg": "a", "dep_kinds": [{"kind": null}, {"kind": "dev"}]},
	      {"pkg": "m", "dep_kinds": [{"kind": null}]},
	      {"pkg": "t", "dep_kinds": [{"kind": "dev"}]},
	      {"pkg": "s", "dep_kinds": [{"kind": "build"}]}
	    ]},
	    {"id": "a", "deps": [{"pkg": "b", "dep_kinds": [{"kind": null}]}]},
	    {"id": "m", "deps": [{"pkg": "ms", "dep_kinds": [{"kind": null}]}]}
	  ]}
	}`
	got, err := macAppCratesFrom([]byte(metadata))
	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"cmdr", "linked", "linked-through"}; !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestMacReleaseProfileRefusesAnyOtherSetting(t *testing.T) {
	path := filepath.Join(t.TempDir(), "profile.toml")
	const good = "[profile.release]\nopt-level = \"s\"\ncodegen-units = 1\n"
	for content, ok := range map[string]bool{good: true, good + "panic = \"abort\"\n": false} {
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		if _, err := readMacReleaseProfile(path); (err == nil) != ok {
			t.Errorf("%q: err = %v", content, err)
		}
	}
}
