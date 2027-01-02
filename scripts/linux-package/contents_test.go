package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const lgplCopyright = `Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/

Files: *
Copyright: 2001, Test User
License: LGPL-2.1+

Files: tests/*
Copyright: 2001, Test User
License: GPL-2+
`

const gplCopyright = `Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/

Files: src/indicator.c
Copyright: 2001, Test User
License: GPL-3

Files: debian/*
Copyright: 2001, Test User
License: LGPL-2.1+

License: GPL-3
 The text of it.
`

// appDir writes an unpacked AppImage that passes, plus `extra` files.
func appDir(t *testing.T, extra map[string]string) string {
	t.Helper()
	root := t.TempDir()
	files := map[string]string{
		"usr/lib/libgtk-3.so.0":                 "",
		"usr/share/doc/libgtk-3-0t64/copyright": lgplCopyright,
	}
	for path, text := range extra {
		files[path] = text
	}
	for path, text := range files {
		full := filepath.Join(root, path)
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return root
}

func TestAnAppImageWithoutThemPasses(t *testing.T) {
	problems, err := vetContents(appDir(t, map[string]string{"usr/share/icons/appindicator.svg": ""}))
	if err != nil || len(problems) > 0 {
		t.Fatalf("got %v, %v", problems, err)
	}
}

func TestEveryTrayLibraryIsRefused(t *testing.T) {
	for _, path := range []string{
		"usr/lib/libayatana-appindicator3.so.1",
		"usr/lib/libayatana-appindicator3.so", // What the crate's old fallback would pick up.
		"usr/lib/libappindicator3.so.1",
		"usr/lib/libayatana-indicator3.so.7",
		"usr/lib/libindicator3.so.7",
		"usr/lib/libayatana-ido3-0.4.so.0",
		"usr/lib/libdbusmenu-gtk3.so.4",
		"usr/lib/girepository-1.0/AyatanaAppIndicator3-0.1.typelib",
	} {
		problems, err := vetContents(appDir(t, map[string]string{path: ""}))
		if err != nil || len(problems) != 1 || !strings.HasPrefix(problems[0], path) {
			t.Errorf("%s: got %v, %v", path, problems, err)
		}
	}
}

func TestAPackageUnderTheGPLAloneIsRefused(t *testing.T) {
	problems, err := vetContents(appDir(t, map[string]string{"usr/share/doc/libsomething1/copyright": gplCopyright}))
	if err != nil || len(problems) != 1 || !strings.Contains(problems[0], "libsomething1") {
		t.Fatalf("got %v, %v", problems, err)
	}
}

func TestGPLOnly(t *testing.T) {
	stanza := func(license string) string { return "Files: *\nLicense: " + license + "\n" }
	for text, want := range map[string]bool{
		stanza("GPL-3"):                         true,
		stanza("GPL-2+"):                        true,
		stanza("GPL-3 or LGPL-2.1"):             false,
		stanza("GPL-2+ with Libtool exception"): false,
		stanza("LGPL-3"):                        false,
		lgplCopyright:                           false,
		gplCopyright:                            true,
		"This package is MIT licensed.\n":       false,
	} {
		if got := gplOnly(text); got != want {
			t.Errorf("gplOnly(%q) = %v, want %v", text, got, want)
		}
	}
}

func TestNothingToVetIsNoPass(t *testing.T) {
	if _, err := vetContents(t.TempDir()); err == nil {
		t.Error("an empty folder passed")
	}
	if err := run([]string{"vet-appimage"}); err == nil {
		t.Error("no AppImage named, and it passed")
	}
	if err := run([]string{"vet-appimage", appDir(t, map[string]string{"usr/lib/libayatana-indicator3.so.7": ""})}); err == nil {
		t.Error("a refused AppImage left no failure")
	}
}
