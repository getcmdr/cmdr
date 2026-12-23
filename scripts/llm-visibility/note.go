package main

import (
	"fmt"
	"regexp"
	"strings"
)

// Model is one line of the note's `## Models` section.
type Model struct {
	Label string   `json:"label"`
	API   string   `json:"api"`
	ID    string   `json:"id"`
	Modes []string `json:"modes"`
}

const (
	modeMemory = "memory"
	modeSearch = "search"
)

var (
	modelLine  = regexp.MustCompile("^- ([^:]+): (anthropic|openrouter) `([^`]+)`, (memory \\+ search|memory|search)$")
	promptLine = regexp.MustCompile(`^(\d+)\. (.+)$`)
)

// parseNote reads the prompts and models out of the vault note, which is their single source.
// A malformed bullet is refused: a silently dropped model would read as a change in the trend.
func parseNote(note string) ([]string, []Model, error) {
	var prompts []string
	var models []Model
	section := ""
	for line := range strings.Lines(note) {
		line = strings.TrimSpace(line)
		if heading, ok := strings.CutPrefix(line, "## "); ok {
			section = heading
			continue
		}
		switch section {
		case "Prompts":
			m := promptLine.FindStringSubmatch(line)
			if m == nil {
				continue
			}
			if want := fmt.Sprint(len(prompts) + 1); m[1] != want {
				return nil, nil, fmt.Errorf("prompt numbered %s where %s was expected", m[1], want)
			}
			prompts = append(prompts, m[2])
		case "Models":
			if !strings.HasPrefix(line, "- ") {
				continue
			}
			m := modelLine.FindStringSubmatch(line)
			if m == nil {
				return nil, nil, fmt.Errorf("can't read this model line: %s", line)
			}
			models = append(models, Model{Label: m[1], API: m[2], ID: m[3], Modes: strings.Split(m[4], " + ")})
		}
	}
	if len(prompts) == 0 || len(models) == 0 {
		return nil, nil, fmt.Errorf("found %d prompts and %d models, need at least one of each", len(prompts), len(models))
	}
	return prompts, models, nil
}
