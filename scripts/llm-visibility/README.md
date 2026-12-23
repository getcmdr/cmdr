# LLM visibility

Asks several LLMs a fixed set of prompts and saves the answers, so the weekly `/cmdr-llm-visibility` check can count how
often they recommend Cmdr. The prompts, the models, the method, and the results log live in David's vault, in
`projects/Cmdr/marketing/LLM visibility.md`; this runner reads the first two from there.

```sh
cd scripts/llm-visibility && go run .
```

- It writes `llm-visibility-runs/YYYY-MM-DD.json` next to the note. Running it again the same day asks only for the
  answers that are still missing.
- `-only gemini` limits it to one model label, `-prompt 4` to one prompt.
- A model line in the note reads ``- Label: openrouter `vendor/model`, memory + search`` (or `anthropic`, or a single
  mode). The runner refuses a line it can't read.
- Keys come from the `secret` CLI: `ANTHROPIC_API_KEY` and `OPENROUTER_API_KEY`.
- "Search" uses the vendor's own web search for Claude, GPT, Grok, and Perplexity, and OpenRouter's default engine for
  the rest (`webPlugin` in `api.go` says why).
