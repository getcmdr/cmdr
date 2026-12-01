package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestCollidingNamesFindsTagsThatShadowParams(t *testing.T) {
	cases := []struct {
		name    string
		message string
		want    []string
	}{
		{
			name:    "same name as both tag and param",
			message: "The device is in use by <process>{process}</process>.",
			want:    []string{"process"},
		},
		{
			name:    "distinct names are fine",
			message: "The device is in use by <processName>{process}</processName>.",
			want:    nil,
		},
		{
			name:    "a tag with no same-named param is fine",
			message: "Read the <link>docs</link> for {count} more.",
			want:    nil,
		},
		{
			name:    "collision counts when param sits outside its tag",
			message: "{process} is holding it, see <process>here</process>.",
			want:    []string{"process"},
		},
		{
			name:    "two collisions in one message are both reported",
			message: "<a>{a}</a> and <b>{b}</b>",
			want:    []string{"a", "b"},
		},
		{
			name:    "self-closing tag collides too",
			message: "Restart <icon/> to free {icon}.",
			want:    []string{"icon"},
		},
		{
			name:    "no tags at all",
			message: "Moved {count} files.",
			want:    nil,
		},
		{
			name:    "ICU plural braces are not params",
			message: "<b>{count, plural, one {# file} other {# files}}</b>",
			want:    nil,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := collidingNames(tc.message)
			if strings.Join(got, ",") != strings.Join(tc.want, ",") {
				t.Errorf("collidingNames(%q) = %v, want %v", tc.message, got, tc.want)
			}
		})
	}
}

func TestCollidingNamesReservesTheInjectedPlatformArgument(t *testing.T) {
	cases := map[string][]string{
		"Open <platform>Settings</platform>.":                                                    {"platform"},
		"Restart <platform/> now.":                                                               {"platform"},
		"{platform, select, macos {<platform>Finder</platform>} other {Files}}":                  {"platform"},
		"{platform, select, macos {<link>Finder</link>} other {Files}}":                          nil,
		"<b>{count, plural, one {# file} other {# files}}</b> on <platformName>x</platformName>": nil,
	}
	for message, want := range cases {
		got := collidingNames(message)
		if strings.Join(got, ",") != strings.Join(want, ",") {
			t.Errorf("collidingNames(%q) = %v, want %v", message, got, want)
		}
	}
}

func TestCollidingNamesCatchesAPluralArgumentName(t *testing.T) {
	got := collidingNames("<count>{count, plural, one {# file} other {# files}}</count>")
	if len(got) != 1 || got[0] != "count" {
		t.Errorf("expected the plural argument name to collide, got %v", got)
	}
}

func TestParseTransUsagesReadsTheShapesTheAppActuallyUses(t *testing.T) {
	source := `<script lang="ts">
    import Trans from '#lib/intl/Trans.svelte'
</script>

<p><Trans key="a.simple" snippets={{ dir }} /></p>
<p><Trans key="b.renamed" snippets={{ kindName: kindSnippet, quickLookKey, openKey }} /></p>
<p><Trans key="c.withParams" params={{ name: currentDirName }} snippets={{ dir }} /></p>
<p>
    <Trans
        key="d.multiline"
        snippets={{ req: pathCode, land: pathCode }}
    />
</p>
<p><Trans key="e.noSnippets" params={{ count }} /></p>
<p><Trans key={messageKey} snippets={{ settingsLink }} /></p>
<p><Trans key="f.shorthandSnippets" {snippets} /></p>
<p><Trans key="g.snippetsVariable" snippets={builtElsewhere} /></p>
`

	usages, unresolvable := parseTransUsages(source)
	if unresolvable != 3 {
		t.Errorf("expected 3 unresolvable usages, got %d", unresolvable)
	}
	if len(usages) != 5 {
		t.Fatalf("expected 5 literal-key usages, got %d: %+v", len(usages), usages)
	}

	want := map[string]string{
		"a.simple":     "dir",
		"b.renamed":    "kindName,openKey,quickLookKey",
		"c.withParams": "dir",
		"d.multiline":  "land,req",
		"e.noSnippets": "",
	}
	for _, u := range usages {
		got := strings.Join(u.snippets, ",")
		if want[u.key] != got {
			t.Errorf("%s: snippets = %q, want %q", u.key, got, want[u.key])
		}
	}
}

func TestMessageTagsIgnoresParamsAndClosingTags(t *testing.T) {
	cases := []struct {
		message string
		want    string
	}{
		{"Actual <kindName>{kind}</kindName> instead.", "kindName"},
		{"Press <quickLookKey></quickLookKey> or <openKey></openKey>.", "openKey,quickLookKey"},
		{"Moved {count} files.", ""},
		{"A <b>bold</b> {thing} and <i>italic</i>.", "b,i"},
		{"Restart <icon/> now.", "icon"},
	}
	for _, tc := range cases {
		got := strings.Join(messageTags(tc.message), ",")
		if got != tc.want {
			t.Errorf("messageTags(%q) = %q, want %q", tc.message, got, tc.want)
		}
	}
}

func TestDiffNamesReportsBothDirections(t *testing.T) {
	missing, extra := diffNames([]string{"kindName", "openKey"}, []string{"kind", "openKey"})
	if strings.Join(missing, ",") != "kindName" {
		t.Errorf("missing = %v, want [kindName]", missing)
	}
	if strings.Join(extra, ",") != "kind" {
		t.Errorf("extra = %v, want [kind]", extra)
	}

	missing, extra = diffNames([]string{"a"}, []string{"a"})
	if len(missing) != 0 || len(extra) != 0 {
		t.Errorf("expected no drift, got missing=%v extra=%v", missing, extra)
	}
}

func TestARenamedTagWithoutItsSnippetIsCaught(t *testing.T) {
	missing, extra := diffNames(messageTags("view the actual <kindName>{kind}</kindName>"), []string{"kind"})
	if len(missing) != 1 || missing[0] != "kindName" {
		t.Errorf("expected kindName reported missing, got %v", missing)
	}
	if len(extra) != 1 || extra[0] != "kind" {
		t.Errorf("expected the stale kind snippet reported, got %v", extra)
	}
}

func TestScanCatalogsForI18nSourceCollectsEnglishAndFlagsCollisions(t *testing.T) {
	root := t.TempDir()
	enDir := filepath.Join(root, i18nMessagesDir, "en")
	deDir := filepath.Join(root, i18nMessagesDir, "de")
	screenshotsDir := filepath.Join(root, i18nMessagesDir, "screenshots")
	for _, d := range []string{enDir, deDir, screenshotsDir} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(enDir, "common.json"), []byte(`{
		"demo.clean": "Open <link>{name}</link>",
		"@demo.clean": { "description": "doc" }
	}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(deDir, "common.json"), []byte(`{
		"demo.clean": "Öffne <name>{name}</name>"
	}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(screenshotsDir, "report.json"), []byte(`{"ignored": "<x>{x}</x>"}`), 0o644); err != nil {
		t.Fatal(err)
	}

	findings, enMessages, count, err := scanCatalogsForI18nSource(root)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if count != 2 {
		t.Errorf("expected 2 messages scanned (screenshots ignored), got %d", count)
	}
	if enMessages["demo.clean"] != "Open <link>{name}</link>" {
		t.Errorf("enMessages not populated: %v", enMessages)
	}
	if len(findings) != 1 || !strings.Contains(findings[0], "de/common.json") {
		t.Errorf("expected 1 collision in de/common.json, got %v", findings)
	}
}
