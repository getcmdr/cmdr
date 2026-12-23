package main

import (
	"reflect"
	"testing"
)

const sampleNote = "## Models\n\nSome prose.\n\n- Claude: anthropic `model-a`, memory + search\n- Sonar: openrouter `vendor/model-b`, search\n\n## Prompts\n\n1. First?\n2. Second?\n\n## Results log\n\n- 2026-01-01: a line that isn't a model\n"

func TestParseNote(t *testing.T) {
	prompts, models, err := parseNote(sampleNote)
	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"First?", "Second?"}; !reflect.DeepEqual(prompts, want) {
		t.Errorf("prompts = %v, want %v", prompts, want)
	}
	want := []Model{
		{Label: "Claude", API: "anthropic", ID: "model-a", Modes: []string{"memory", "search"}},
		{Label: "Sonar", API: "openrouter", ID: "vendor/model-b", Modes: []string{"search"}},
	}
	if !reflect.DeepEqual(models, want) {
		t.Errorf("models = %v, want %v", models, want)
	}
}

func TestParseNoteRefusesWhatItCannotRead(t *testing.T) {
	for name, note := range map[string]string{
		"malformed model": "## Models\n- Claude, model-a\n## Prompts\n1. First?\n",
		"skipped number":  "## Models\n- Claude: anthropic `a`, memory\n## Prompts\n1. First?\n3. Third?\n",
		"no prompts":      "## Models\n- Claude: anthropic `a`, memory\n",
	} {
		if _, _, err := parseNote(note); err == nil {
			t.Errorf("%s: expected a refusal", name)
		}
	}
}
