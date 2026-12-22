package checks

import (
	"reflect"
	"strings"
	"testing"
)

const ciOKGateFixture = `name: CI

on:
  pull_request:
  push:
    branches:
      - main

jobs:
  changes:
    name: Detect changes
    runs-on: ubuntu-latest
    outputs:
      verified: ${{ steps.verified.outputs.verified }}
      land: ${{ steps.mode.outputs.land }}
      ignored: ${{ steps.mode.outputs.ignored }}
      docs-only: ${{ steps.delta.outputs.docs-only || 'false' }}
      docs-checked: ${{ steps.docs-checks.outcome }}
      lint: ${{ steps.verified.outputs.verified != 'true' && steps.filter.outputs.lint || 'false' }}
      lint-changed: ${{ steps.filter.outputs.lint }}

  lint:
    name: Lint
    needs: changes
    if: needs.changes.outputs.lint == 'true'

  deploy-website:
    needs: lint

  desktop-e2e-windows:
    needs: changes
    if: needs.changes.outputs.lint == 'true'

  ci-ok:
    name:
      ${{ (github.event_name != 'pull_request' || needs.changes.outputs.land == 'true' ||
      needs.changes.outputs.docs-only == 'true') && 'CI OK' ||
      needs.changes.outputs.ignored == 'true' && 'CI label only' || 'CI light' }}
    needs:
      [
        changes,
        lint, # trailing comment
      ]
    if: always()
    steps:
      - run: echo ok
`

func TestCIOKGateAcceptsAFullGate(t *testing.T) {
	if got := validateCIOKGate(ciOKGateFixture); len(got) != 0 {
		t.Errorf("want no violations, got:\n%s", strings.Join(got, "\n"))
	}
}

// The regression anchor: `changes` outside the gate's needs is how a failed change
// detection skipped every lane and still yielded a green `CI OK`.
func TestCIOKGateFlagsAJobOutsideItsNeeds(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "        changes,\n", "", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "`changes`") {
		t.Errorf("want one violation naming `changes`, got:\n%s", strings.Join(got, "\n"))
	}
}

func TestCIOKGateFlagsASkippableGate(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "    if: always()", "    if: ${{ !cancelled() }}", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "always()") {
		t.Errorf("want one violation about always(), got:\n%s", strings.Join(got, "\n"))
	}
}

// A light run skips the heavy lanes because nobody asked to land; a gate named `CI OK` there would
// be a green required check over lanes that never ran.
func TestCIOKGateFlagsAGateNamedCIOKOnEveryRun(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture,
		"    name:\n      ${{ (github.event_name != 'pull_request' || needs.changes.outputs.land == 'true' ||\n      needs.changes.outputs.docs-only == 'true') && 'CI OK' ||\n      needs.changes.outputs.ignored == 'true' && 'CI label only' || 'CI light' }}\n",
		"    name: CI OK\n", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "CI light") {
		t.Errorf("want one violation about the gate's name, got:\n%s", strings.Join(got, "\n"))
	}
}

// PR #1326: the `claude-created` label's do-nothing run reported a green `CI light` beside the
// real light run's red one, and read as the verdict. Its gate must carry a name of its own.
func TestCIOKGateFlagsALabelRunNamedCILight(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, " ||\n      needs.changes.outputs.ignored == 'true' && 'CI label only' || 'CI light' }}", " || 'CI light' }}", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "CI label only") {
		t.Errorf("want one violation about the gate's name, got:\n%s", strings.Join(got, "\n"))
	}
}

func TestCIOKGateFlagsAnIgnoredOutputNotFromTheModeStep(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "ignored: ${{ steps.mode.outputs.ignored }}", "ignored: 'false'", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "`ignored`") {
		t.Errorf("want one violation about the `ignored` output, got:\n%s", strings.Join(got, "\n"))
	}
}

func TestCIOKGateFlagsALandOutputNotFromTheModeStep(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "land: ${{ steps.mode.outputs.land }}", "land: 'true'", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "`land`") {
		t.Errorf("want one violation about the `land` output, got:\n%s", strings.Join(got, "\n"))
	}
}

// Both outputs behind the docs-only fast path: the claim that names the gate, and the proof that the
// docs were checked.
func TestCIOKGateFlagsADocsOnlyOutputNotFromItsStep(t *testing.T) {
	for from, output := range map[string]string{
		"docs-only: ${{ steps.delta.outputs.docs-only || 'false' }}": "docs-only",
		"docs-checked: ${{ steps.docs-checks.outcome }}":             "docs-checked",
	} {
		got := validateCIOKGate(strings.Replace(ciOKGateFixture, from, output+": 'true'", 1))
		if len(got) != 1 || !strings.Contains(got[0], "`"+output+"`") {
			t.Errorf("want one violation about the `%s` output, got:\n%s", output, strings.Join(got, "\n"))
		}
	}
}

func TestCIOKGateFlagsAPullRequestPathFilter(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "  pull_request:\n", "  pull_request:\n    paths-ignore:\n      - 'docs/**'\n", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "paths-ignore") {
		t.Errorf("want one violation about paths-ignore, got:\n%s", strings.Join(got, "\n"))
	}
}

func TestCIOKGateFlagsAStaleExemption(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "  deploy-website:\n    needs: lint\n", "", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "deploy-website") {
		t.Errorf("want one violation naming the stale exemption, got:\n%s", strings.Join(got, "\n"))
	}
}

// A landed SHA already carries a green `CI OK` from its PR, so the `main` push skips every
// lane. A lane that doesn't gate on `changes` would re-run the suite on every land.
func TestCIOKGateFlagsALaneThatIgnoresChangeDetection(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "    if: needs.changes.outputs.lint == 'true'\n", "", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "`lint`") {
		t.Errorf("want one violation naming `lint`, got:\n%s", strings.Join(got, "\n"))
	}
}

// A lane's `if:` folded onto the lines below it (`if: >-`) still reads as gated.
func TestCIOKGateReadsAFoldedLaneIf(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture, "    if: needs.changes.outputs.lint == 'true'\n",
		"    if: >-\n      inputs.run_all || (needs.changes.outputs.lint == 'true' &&\n      !fromJSON(needs.changes.outputs.lanes)['lint'].verified)\n", 1)
	if got := validateCIOKGate(yml); len(got) != 0 {
		t.Errorf("want no violations, got:\n%s", strings.Join(got, "\n"))
	}
	if got := jobScalar([]string{"    if: >-", "      a &&", "      b", "    uses: x"}, "if"); got != "a && b" {
		t.Errorf("jobScalar joined the folded block as %q, want %q", got, "a && b")
	}
}

func TestCIOKGateFlagsAFilterOutputNotGatedOnVerified(t *testing.T) {
	yml := strings.Replace(ciOKGateFixture,
		"lint: ${{ steps.verified.outputs.verified != 'true' && steps.filter.outputs.lint || 'false' }}",
		"lint: ${{ steps.filter.outputs.lint }}", 1)
	got := validateCIOKGate(yml)
	if len(got) != 1 || !strings.Contains(got[0], "`lint`") {
		t.Errorf("want one violation naming output `lint`, got:\n%s", strings.Join(got, "\n"))
	}
}

func TestJobNeedsForms(t *testing.T) {
	cases := []struct {
		name string
		body []string
		want []string
	}{
		{"scalar", []string{"    needs: changes", "    if: always()"}, []string{"changes"}},
		{"inline flow", []string{"    needs: [a, b-c]", "    steps:"}, []string{"a", "b-c"}},
		{"block sequence", []string{"    needs:", "      - a", "      - b", "    if: always()"}, []string{"a", "b"}},
		{"multi-line flow", []string{"    needs:", "      [", "        a,", "        b,", "      ]", "    if: always()"}, []string{"a", "b"}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := jobNeeds(tc.body); !reflect.DeepEqual(got, tc.want) {
				t.Errorf("got %v, want %v", got, tc.want)
			}
		})
	}
}
