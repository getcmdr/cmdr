package checks

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestFindCSSUnusedClassDefinitionsIgnoresImportFilenames(t *testing.T) {
	// An `@import` filename ends in `.css`, which the class-def regex must not
	// pick up as a `.css` class (regression: splitting app.css into @imported
	// partials introduced the first @import and surfaced this false positive).
	css := `@import './app-palette.css';
@import url("app-reset.css");
.real-class { color: red; }`

	got := findCSSUnusedClassDefinitions(css)

	if slices.Contains(got, "css") {
		t.Errorf("findCSSUnusedClassDefinitions picked up a `.css` class from an @import filename: %v", got)
	}
	if !slices.Contains(got, "real-class") {
		t.Errorf("findCSSUnusedClassDefinitions dropped a real class; got %v", got)
	}
}

func TestStripCSSUnusedImports(t *testing.T) {
	in := `@import './app-palette.css';
.keep { color: red; }
@import url("x.css");`
	out := stripCSSUnusedImports(in)
	if want := "\n.keep { color: red; }\n"; out != want {
		t.Errorf("stripCSSUnusedImports = %q, want %q", out, want)
	}
}

func TestRunCSSUnusedDetectsUnusedAndUndefined(t *testing.T) {
	root := t.TempDir()
	srcDir := filepath.Join(root, "apps", "desktop", "src")
	if err := os.MkdirAll(srcDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(srcDir, "app.css"), []byte(":root { --used-var: 1px; --orphan-var: 2px; }\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	svelte := `<script lang="ts">
  const ignoredClass = "not-a-template-class";
</script>
<div class="used-class ghost-class">{ignoredClass}</div>
<style>
  .used-class { width: var(--used-var); }
  .dead-class { color: red; }
</style>`
	if err := os.WriteFile(filepath.Join(srcDir, "Sample.svelte"), []byte(svelte), 0o644); err != nil {
		t.Fatal(err)
	}

	_, err := RunCSSUnused(&CheckContext{RootDir: root})
	if err == nil {
		t.Fatal("expected RunCSSUnused to fail on unused var/class and undefined class")
	}
	msg := err.Error()
	for _, want := range []string{"--orphan-var", ".dead-class", ".ghost-class"} {
		if !strings.Contains(msg, want) {
			t.Errorf("expected error output to mention %q, got:\n%s", want, msg)
		}
	}
	if strings.Contains(msg, "not-a-template-class") {
		t.Errorf("script string literal should not be scanned as template class usage:\n%s", msg)
	}
}
