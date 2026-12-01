package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestNonEnLocaleCountCountsCatalogDirsOnly(t *testing.T) {
	root := t.TempDir()
	messages := filepath.Join(root, "apps", "desktop", "src", "lib", "intl", "messages")
	for _, dir := range []string{"en", "de", "hu", "en-GB", "pt", "pt-PT", "zh", "zh-Hant", "en-XA", "screenshots", "empty"} {
		if err := os.MkdirAll(filepath.Join(messages, dir), 0o755); err != nil {
			t.Fatal(err)
		}
		if dir == "empty" {
			continue
		}
		if err := os.WriteFile(filepath.Join(messages, dir, "app.json"), []byte("{}"), 0o644); err != nil {
			t.Fatal(err)
		}
	}

	if got := nonEnLocaleCount(root); got != 7 {
		t.Errorf("nonEnLocaleCount = %d, want 7", got)
	}
}

func TestNonEnLocaleCountIsZeroWithoutACatalog(t *testing.T) {
	if got := nonEnLocaleCount(t.TempDir()); got != 0 {
		t.Errorf("nonEnLocaleCount on an empty root = %d, want 0", got)
	}
}

func TestMapCatalogCheckOutcomeMapsCleanWarnErrorAndCrash(t *testing.T) {
	root := t.TempDir()

	cleanRes, err := mapCatalogCheckOutcome(0, false, "All 12 i18n catalog checks clean across 16 non-en locales\n", root)
	if err != nil {
		t.Fatalf("clean exit returned error: %v", err)
	}
	if cleanRes.Code != ResultSuccess || !strings.Contains(cleanRes.Message, "All 12 i18n catalog checks clean") {
		t.Errorf("unexpected clean result: %+v", cleanRes)
	}

	warnOut := "=== Stale translations [stale] (warn) ===\nde: 2 stale key(s):\n  - a.b -> stale\n  - a.c -> stale\n\ni18n catalogs: warnings in [stale] across 16 non-en locales (11/12 checks clean)\n"
	warnRes, err := mapCatalogCheckOutcome(catalogCheckExitWarn, true, warnOut, root)
	if err != nil {
		t.Fatalf("warn exit must not fail the build, got error: %v", err)
	}
	if warnRes.Code != ResultWarning || warnRes.Issues != 2 {
		t.Errorf("expected ResultWarning with 2 issues, got %+v", warnRes)
	}

	errOut := "=== Placeholder and tag parity [parity] (fail) ===\n  - a.b -> mismatch\n\ni18n catalogs: failed [parity] across 16 non-en locales\n"
	if _, err := mapCatalogCheckOutcome(catalogCheckExitError, true, errOut, root); err == nil {
		t.Fatal("expected catalogCheckExitError to return a build-failing error")
	}

	if _, err := mapCatalogCheckOutcome(2, true, "SyntaxError: boom\n", root); err == nil || !strings.Contains(err.Error(), "exit 2") {
		t.Fatalf("expected unexpected exit code 2 to fail as script error, got %v", err)
	}
}
