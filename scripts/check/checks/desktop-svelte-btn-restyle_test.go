package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestBtnRestyleFlagsPrimaryRestyle(t *testing.T) {
	svelte := `<style>
  .btn-primary {
    color: red;
    background: blue;
  }
</style>`
	vs, as, _ := scanBtnRestyleFile("/root", "/root/apps/desktop/src/foo/Foo.svelte", svelte)
	if len(as) != 0 {
		t.Errorf("unexpected allowlist entries: %#v", as)
	}
	if len(vs) != 2 {
		t.Fatalf("want 2 violations (color + background); got %d: %#v", len(vs), vs)
	}
	if vs[0].Property != "color" || vs[1].Property != "background" {
		t.Errorf("unexpected props: %v / %v", vs[0].Property, vs[1].Property)
	}
}

func TestBtnRestyleIgnoresLayoutOnly(t *testing.T) {
	svelte := `<style>
  .btn {
    flex: 1;
    max-width: 200px;
    margin: 0;
  }
</style>`
	vs, _, _ := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 {
		t.Errorf("layout-only override should pass, got: %#v", vs)
	}
}

func TestBtnRestyleIgnoresSimilarlyNamedClasses(t *testing.T) {
	svelte := `<style>
  .btn-mini {
    color: red;
  }
  .btn-regular {
    background: blue;
  }
  .toggle-button {
    color: green;
  }
</style>`
	vs, _, _ := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 {
		t.Errorf("non-canonical class names should be ignored, got: %#v", vs)
	}
}

func TestBtnRestyleRespectsAllowlistComment(t *testing.T) {
	svelte := `<style>
  /* allowed-btn-restyle: rendered inside the high-contrast pre-onboarding modal where we explicitly want the dimmed look */
  .btn-primary {
    color: red;
  }
</style>`
	vs, as, _ := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 {
		t.Errorf("allowlisted rule should not violate, got: %#v", vs)
	}
	if len(as) != 1 {
		t.Fatalf("want 1 allowlist entry, got %d", len(as))
	}
	if !strings.Contains(as[0].Rationale, "high-contrast pre-onboarding") {
		t.Errorf("rationale not captured: %q", as[0].Rationale)
	}
}

func TestBtnRestyleEmptyRationaleNotAllowed(t *testing.T) {
	svelte := `<style>
  /* allowed-btn-restyle: */
  .btn-primary {
    color: red;
  }
</style>`
	vs, _, _ := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 1 {
		t.Errorf("empty-rationale comment shouldn't allowlist; got %d violations", len(vs))
	}
}

func TestBtnRestyleSkipsCanonicalButtonFileInTreeWalk(t *testing.T) {
	root := t.TempDir()
	uiDir := filepath.Join(root, "apps", "desktop", "src", "lib", "ui")
	featDir := filepath.Join(root, "apps", "desktop", "src", "lib", "feat")
	if err := os.MkdirAll(uiDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(featDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(uiDir, "Button.svelte"), []byte(`<style>.btn-primary { color: red; }</style>`), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(featDir, "Clean.svelte"), []byte(`<style>.btn-primary { flex: 1; }</style>`), 0o644); err != nil {
		t.Fatal(err)
	}

	res, err := RunBtnRestyle(&CheckContext{RootDir: root})
	if err != nil {
		t.Fatalf("expected Button.svelte to be skipped and Clean.svelte to pass, got error: %v", err)
	}
	if res.Code != ResultSuccess {
		t.Errorf("expected ResultSuccess, got %v", res.Code)
	}
}

func TestBtnRestyleDescendsIntoMediaBlocks(t *testing.T) {
	svelte := `<style>
  @media (prefers-color-scheme: dark) {
    .btn-primary {
      color: red;
    }
  }
</style>`
	// The walker bumps depth on `@`-rule braces without re-scanning inner rules
	// for selector matches. This test pins that behavior.
	vs, _, _ := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 {
		t.Errorf("nested @media rules currently not scanned; got %d", len(vs))
	}
}

func TestBtnRestyleFlagsOrphanCommentOnNonBtnRule(t *testing.T) {
	svelte := `<style>
  /* allowed-btn-restyle: stale, this rule no longer touches a btn class */
  .toggle-button {
    color: red;
  }
</style>`
	vs, _, orphans := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 {
		t.Errorf("non-btn rule should not violate, got: %#v", vs)
	}
	if len(orphans) != 1 {
		t.Fatalf("want 1 orphaned allowlist comment, got %d: %#v", len(orphans), orphans)
	}
	if orphans[0].Line != 2 {
		t.Errorf("want orphan at line 2, got %d", orphans[0].Line)
	}
}

func TestBtnRestyleFlagsOrphanCommentOnLayoutOnlyBtnRule(t *testing.T) {
	svelte := `<style>
  /* allowed-btn-restyle: stale, the color override below was removed */
  .btn-primary {
    flex: 1;
  }
</style>`
	_, _, orphans := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(orphans) != 1 {
		t.Fatalf("want 1 orphaned allowlist comment, got %d: %#v", len(orphans), orphans)
	}
}

func TestBtnRestyleUsedAllowlistCommentIsNotOrphan(t *testing.T) {
	svelte := `<style>
  /* allowed-btn-restyle: intentionally dimmed in the pre-onboarding modal */
  .btn-primary {
    color: red;
  }
</style>`
	vs, as, orphans := scanBtnRestyleFile("/root", "/root/x/Foo.svelte", svelte)
	if len(vs) != 0 || len(as) != 1 {
		t.Fatalf("expected the comment to excuse the rule (vs=%d, as=%d)", len(vs), len(as))
	}
	if len(orphans) != 0 {
		t.Errorf("used allowlist comment should not be an orphan, got: %#v", orphans)
	}
}
