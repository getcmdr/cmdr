package checks

import (
	"strings"
	"testing"
)

func TestDocsOnlyMisses(t *testing.T) {
	docs := []string{"docs/tooling/ci.md", "apps/desktop/src/CLAUDE.md"}
	check := func(id string, inputs ...string) CheckDefinition { return CheckDefinition{ID: id, Inputs: inputs} }
	cases := []struct {
		name   string
		light  []CheckDefinition
		listed string
		want   string
	}{
		{"listed", []CheckDefinition{check("docs-x", "**")}, "docs-x", ""},
		{"reads no doc", []CheckDefinition{check("docs-x", "**"), check("rust", "crates/**"), check("svelte", "apps/desktop/src/**", "!**/CLAUDE.md")}, "docs-x", ""},
		{"reads a doc, unlisted", []CheckDefinition{check("docs-x", "**"), check("new", "docs/tooling/**")}, "docs-x", "`new` reads `docs/tooling/ci.md`"},
		{"runs in the script itself", []CheckDefinition{check("docs-x", "**"), check("oxfmt", "**")}, "docs-x", ""},
		{"skipped with a reason", []CheckDefinition{check("docs-x", "**"), check("file-length", "**")}, "docs-x", ""},
		{"a stale skip", []CheckDefinition{check("docs-x", "**"), check("file-length", "**/*.rs")}, "docs-x", "stale"},
		{"an unknown check", []CheckDefinition{check("docs-x", "**")}, "docs-x,gone", "`gone`, which isn't a check"},
	}
	for _, c := range cases {
		got := strings.Join(docsOnlyMisses(c.light, strings.Split(c.listed, ","), docs), "\n")
		if (c.want == "") != (got == "") || !strings.Contains(got, c.want) {
			t.Errorf("%s: got %q, want %q", c.name, got, c.want)
		}
	}
}

func TestInDocsOnlyClass(t *testing.T) {
	filters := map[string][]string{
		"light":             {"**"},
		"beyond-docs":       {"**", "!**/DETAILS.md", "!docs/tooling/**/*.md"},
		"api-server":        {"apps/api-server/**"},
		"docs-with-readers": {"a/DETAILS.md"},
	}
	for file, want := range map[string]bool{
		"docs/tooling/ci.md":         true,
		"crates/x/DETAILS.md":        true,
		"docs/i18n/hu/style.md":      false,
		"apps/api-server/DETAILS.md": false,
		"a/DETAILS.md":               false,
		"docs/tooling/x.json":        false,
	} {
		if got := inDocsOnlyClass(file, filters); got != want {
			t.Errorf("inDocsOnlyClass(%s) = %v, want %v", file, got, want)
		}
	}
}
