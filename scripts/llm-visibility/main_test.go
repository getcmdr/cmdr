package main

import "testing"

func TestARerunKeepsAnswersAndAsksOnlyForTheMissingOnes(t *testing.T) {
	models := []Model{{Label: "Claude", ID: "a", Modes: []string{modeMemory, modeSearch}}}
	earlier := Run{Answers: []Answer{
		{Model: "a", Mode: modeMemory, Prompt: "First?", Reply: &Reply{Text: "kept"}},
		{Model: "a", Mode: modeSearch, Prompt: "First?", Error: "status 503"},
		{Model: "a", Mode: modeMemory, Prompt: "Reworded since", Reply: &Reply{Text: "stale"}},
	}}
	run := plan("2026-01-01", []string{"First?", "Second?"}, models, earlier)
	if len(run.Answers) != 4 || run.Answers[0].Reply == nil || run.Answers[0].Reply.Text != "kept" {
		t.Fatalf("unexpected plan: %+v", run.Answers)
	}
	if got := len(pending(run, "", 0)); got != 3 {
		t.Errorf("%d pending, want 3", got)
	}
	if got := len(pending(run, "claude", 2)); got != 2 {
		t.Errorf("%d pending for prompt 2, want 2", got)
	}
	if got := len(pending(run, "gemini", 0)); got != 0 {
		t.Errorf("%d pending for another model, want 0", got)
	}
}
