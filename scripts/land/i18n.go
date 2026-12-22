package main

import (
	"errors"
	"fmt"
	"strings"
)

// The translation check before a land run. New English strings whose translations were still
// missing are the i18n failure CI reports most (at least seven of ten, 2026-12), minutes into a
// run a local check settles in seconds. So `land` asks the same check first and stops before it
// pushes. DETAILS.md § Decision: stop before the push when strings lack translations.

// catalogDirs is what the i18n catalog check judges: the message catalogs and the translator docs.
var catalogDirs = []string{"apps/desktop/src/lib/intl/messages/", "docs/i18n/"}

const catalogCheck = "desktop-i18n-catalogs"

func touchesCatalogs(files string) bool {
	for f := range strings.SplitSeq(files, "\n") {
		for _, dir := range catalogDirs {
			if strings.HasPrefix(f, dir) {
				return true
			}
		}
	}
	return false
}

// checkCatalogs runs CI's strict i18n catalog check when the branch touches what it reads.
func checkCatalogs(r runner, cfg config) error {
	if cfg.noWait || cfg.merge || cfg.skipI18n {
		return nil
	}
	files, err := r.git("diff", "--name-only", "origin/main...HEAD")
	if err != nil || !touchesCatalogs(files) {
		return nil
	}
	say("This branch changes the message catalogs, so checking them the way CI will...")
	out, err := r.cmd("", "./scripts/check.sh", "--ci", "--check", catalogCheck)
	if err == nil {
		return nil
	}
	return errors.New(catalogsNotReady(out, cfg.command()))
}

func catalogsNotReady(out, again string) string {
	return fmt.Sprintf("%s\n\nThe i18n catalogs aren't ready to land, so I didn't push: CI would go red on this. When it's new or changed English strings that lack translations, don't write them yourself: run a translator agent (docs/guides/i18n-translation.md), commit what it writes, and land again: %s\nTo push a milestone meanwhile: pnpm land -no-wait. If the check itself is broken here: %s -skip-i18n-check, and CI decides.", strings.TrimSpace(out), again, again)
}
