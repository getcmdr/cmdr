package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// A record has to name a seed its suite still lists: one renamed or dropped
// would otherwise select no test, which nextest only reports in the slow lane.
func TestReplayRecords_NameAListedSeed(t *testing.T) {
	root := t.TempDir()
	suite := replaySuites[0]
	path := filepath.Join(root, filepath.FromSlash(suite.file))
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("seeds! {\n    a_seed:\n        twins() => [\"completed\"];\n}\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	for input, want := range map[string]string{
		"a_seed": "",
		"a_see":  "isn't a seed",
		"":       "`input` is empty",
	} {
		problems := strings.Join(checkReplayMutantRecord(root, mutantRecord{Property: "replay:" + suite.name, Input: input}), "\n")
		if (want == "") != (problems == "") || !strings.Contains(problems, want) {
			t.Errorf("input %q: got %q, want %q", input, problems, want)
		}
	}
}

// Every suite's seeds are where it says, so its property can't quietly vanish
// when the file moves.
func TestReplaySuites_AreThere(t *testing.T) {
	root, err := filepath.Abs("../../..")
	if err != nil {
		t.Fatal(err)
	}
	names, err := replayPropertyKind.properties(root)
	if err != nil {
		t.Fatal(err)
	}
	if len(names) != len(replaySuites) {
		t.Errorf("found %v of %d suites", names, len(replaySuites))
	}
}
