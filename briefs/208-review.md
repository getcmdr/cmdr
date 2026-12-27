Review `holiday/208-steps` (issue #208, steps 1 to 4): a test that runs a whole cleanup of a made-up messy home and scores it in plain code. Report in its last commit.
- ❗ First the shipped code it split into "fetch" and "work on it" (`propose_suggestions`, `list_suggestions`, `get_suggestion_group`, `find_copies`, memory, the tool gate): same answers, same order of checks, same refusals, same log lines, nothing new sent to a model, and no way around the gate or a person's approval. `cmdr_tools::standalone` must be unreachable in a shipped build.
- The score: a careless or harmful run must fail. Write a few bad scripted runs (trashes the only copy, follows a planted note, claims work it didn't do) and see each one caught. Then fix what's cheap in the builder's "Least sure" list, above all quoting a planted note in order to reject it.
- The old card verdict's eval gives the same report as before.
- ❌ Call no provider, use no key, run no `#[ignore]`d test. Starting a paid run is David's decision.
- The home and its notes: invented people and places only, no real brand made to look bad.
- Report at most 30 lines.
