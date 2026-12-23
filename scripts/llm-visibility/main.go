// Command llm-visibility asks several LLMs the prompts in David's "LLM visibility" vault note and
// writes every answer to one JSON file per run. Scoring is done by reading the answers.
package main

import (
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

const (
	marketingDir = "Library/CloudStorage/Dropbox/obsidian/projects/Cmdr/marketing"
	// Calls in flight per model. `post` backs off when a vendor says it is too many.
	perModel = 8
)

// Answer is one model's reply to one prompt in one mode, or why there isn't one.
type Answer struct {
	Model  string `json:"model"`
	Mode   string `json:"mode"`
	Number int    `json:"number"`
	Prompt string `json:"prompt"`
	Reply  *Reply `json:"reply,omitempty"`
	Error  string `json:"error,omitempty"`
}

// Run is the file one run writes.
type Run struct {
	Date    string   `json:"date"`
	Models  []Model  `json:"models"`
	Prompts []string `json:"prompts"`
	Answers []Answer `json:"answers"`
}

func main() {
	home, err := os.UserHomeDir()
	if err != nil {
		fatal(err)
	}
	dir := filepath.Join(home, marketingDir)
	note := flag.String("note", filepath.Join(dir, "LLM visibility.md"), "the note holding the prompts and models")
	out := flag.String("out", filepath.Join(dir, "llm-visibility-runs"), "where run files go")
	date := flag.String("date", time.Now().Format(time.DateOnly), "the run's date, which names its file")
	only := flag.String("only", "", "ask only models whose label contains this")
	prompt := flag.Int("prompt", 0, "ask only this prompt number")
	flag.Parse()

	raw, err := os.ReadFile(*note)
	if err != nil {
		fatal(err)
	}
	prompts, models, err := parseNote(string(raw))
	if err != nil {
		fatal(err)
	}
	path := filepath.Join(*out, *date+".json")
	earlier, err := load(path)
	if err != nil {
		fatal(err)
	}
	run := plan(*date, prompts, models, earlier)
	todo := pending(run, *only, *prompt)
	fmt.Printf("%d answers planned, %d to ask now\n", len(run.Answers), len(todo))

	keys := fetchKeys(models)
	askAll(&run, todo, keys)
	if err := save(path, run); err != nil {
		fatal(err)
	}
	summarize(run, path)
}

// plan lays out every model, mode, and prompt, keeping the answers an earlier attempt today already got.
func plan(date string, prompts []string, models []Model, earlier Run) Run {
	type slot struct{ model, mode, prompt string }
	have := map[slot]*Reply{}
	for _, a := range earlier.Answers {
		if a.Reply != nil {
			have[slot{a.Model, a.Mode, a.Prompt}] = a.Reply
		}
	}
	run := Run{Date: date, Models: models, Prompts: prompts}
	for _, m := range models {
		for _, mode := range m.Modes {
			for i, p := range prompts {
				run.Answers = append(run.Answers, Answer{
					Model: m.ID, Mode: mode, Number: i + 1, Prompt: p, Reply: have[slot{m.ID, mode, p}],
				})
			}
		}
	}
	return run
}

// pending returns the indexes of the answers still missing, within the flags' scope.
func pending(run Run, only string, prompt int) []int {
	var todo []int
	for i, a := range run.Answers {
		label := modelByID(run.Models, a.Model).Label
		inScope := strings.Contains(strings.ToLower(label), strings.ToLower(only)) && (prompt == 0 || prompt == a.Number)
		if a.Reply == nil && inScope {
			todo = append(todo, i)
		}
	}
	return todo
}

func askAll(run *Run, todo []int, keys map[string]string) {
	slots := map[string]chan struct{}{}
	for _, m := range run.Models {
		slots[m.ID] = make(chan struct{}, perModel)
	}
	var wg sync.WaitGroup
	for _, i := range todo {
		wg.Go(func() {
			// Each goroutine writes only its own element.
			a := &run.Answers[i]
			slots[a.Model] <- struct{}{}
			defer func() { <-slots[a.Model] }()
			m := modelByID(run.Models, a.Model)
			key := keys[m.API]
			if key == "" {
				a.Error = "no API key"
				return
			}
			reply, err := ask(m, key, a.Prompt, a.Mode)
			if err != nil {
				a.Error = err.Error()
				fmt.Printf("  ✗ %s %s #%d: %v\n", m.Label, a.Mode, a.Number, err)
				return
			}
			a.Reply = &reply
			fmt.Printf("  ✓ %s %s #%d\n", m.Label, a.Mode, a.Number)
		})
	}
	wg.Wait()
}

func modelByID(models []Model, id string) Model {
	for _, m := range models {
		if m.ID == id {
			return m
		}
	}
	return Model{}
}

// fetchKeys reads each API's key from the sops store. A missing one is reported and its models are skipped.
func fetchKeys(models []Model) map[string]string {
	keys := map[string]string{}
	for _, m := range models {
		if _, done := keys[m.API]; done {
			continue
		}
		name := strings.ToUpper(m.API) + "_API_KEY"
		value, err := exec.Command("secret", name).Output()
		if err != nil {
			fmt.Printf("  ✗ can't read %s: %v\n", name, err)
		}
		keys[m.API] = strings.TrimSpace(string(value))
	}
	return keys
}

func load(path string) (Run, error) {
	var run Run
	raw, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return run, nil
	}
	if err != nil {
		return run, err
	}
	return run, json.Unmarshal(raw, &run)
}

func save(path string, run Run) error {
	raw, err := json.MarshalIndent(run, "", "  ")
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, append(raw, '\n'), 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, path)
}

func summarize(run Run, path string) {
	got, cut, cost := 0, 0, 0.0
	for _, a := range run.Answers {
		if a.Reply == nil {
			continue
		}
		got++
		cost += a.Reply.CostUSD
		if a.Reply.StopReason == "length" || a.Reply.StopReason == "max_tokens" {
			cut++
		}
	}
	fmt.Printf("%d of %d answers in %s (%d cut off at the token limit)\nOpenRouter cost: $%.2f\n", got, len(run.Answers), path, cut, cost)
	if got < len(run.Answers) {
		fmt.Println("Run it again to ask only for the missing ones.")
	}
}

func fatal(err error) {
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}
