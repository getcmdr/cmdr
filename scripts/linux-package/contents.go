package main

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// trayFamily names the tray library and what only it pulls in, current and older spellings. GPL-3
// code sits in `libayatana-indicator3` (all of it), `libayatana-ido3` (some files), and
// `libdbusmenu` (its default license). Cmdr loads the system's copy at run time instead. By name,
// since linuxdeploy copies no `copyright` for a library Tauri's CLI hands it by path.
var trayFamily = []string{"appindicator", "ayatana", "indicator3", "dbusmenu", "libido3"}

// vetContents answers what's wrong with an unpacked AppImage: a file of the tray family (an
// unversioned leftover and a typelib too), or a package that's GPL and nothing else. An empty
// answer needs real contents: a folder with no library in it is a mistake, not a pass.
func vetContents(root string) ([]string, error) {
	var problems []string
	libraries := 0
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		relative, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		switch name := strings.ToLower(entry.Name()); {
		case strings.Contains(name, ".so") || strings.HasSuffix(name, ".typelib"):
			libraries++
			if inTrayFamily(name) {
				problems = append(problems, relative+" belongs to the tray library, which the system brings")
			}
		case filepath.ToSlash(filepath.Dir(filepath.Dir(relative))) == "usr/share/doc" && name == "copyright":
			text, err := os.ReadFile(path)
			if err != nil {
				return err
			}
			if gplOnly(string(text)) {
				problems = append(problems, fmt.Sprintf("the package %s is under the GPL alone (%s)", filepath.Base(filepath.Dir(path)), relative))
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	if libraries == 0 {
		return nil, errors.New("no library inside, so that's no unpacked AppImage")
	}
	return problems, nil
}

func inTrayFamily(name string) bool {
	for _, part := range trayFamily {
		if strings.Contains(name, part) {
			return true
		}
	}
	return false
}

// gplOnly reads a Debian `copyright` file in its machine-readable form: whether every file of the
// package is under the GPL with no other license to pick and no exception. The packaging
// (`debian/*`) doesn't count: it isn't in the library. A package that mixes the GPL with other
// licenses, usually for tools and tests, doesn't count either, and neither does a free-form file:
// those need a person's eyes (`scripts/release-assets/DETAILS.md`).
func gplOnly(copyright string) bool {
	judged := false
	for _, stanza := range strings.Split(strings.ReplaceAll(copyright, "\r\n", "\n"), "\n\n") {
		files, license := field(stanza, "Files"), field(stanza, "License")
		if files == "" || license == "" || strings.HasPrefix(files, "debian/") {
			continue
		}
		judged = true
		license = strings.ToUpper(license)
		if !strings.HasPrefix(license, "GPL") || strings.Contains(license, " OR ") || strings.Contains(license, "EXCEPTION") {
			return false
		}
	}
	return judged
}

// field answers the first line of a stanza's field, or "" when it has none.
func field(stanza, name string) string {
	for _, line := range strings.Split(stanza, "\n") {
		if value, ok := strings.CutPrefix(line, name+":"); ok {
			return strings.TrimSpace(value)
		}
	}
	return ""
}
