package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestAppPathNativeCrossingCount(t *testing.T) {
	for _, tc := range []struct {
		name, line string
		want       int
	}{
		{"to_native", "let p = path.to_native()?;", 1},
		{"each method door", "f(a.to_native_plain(), b.to_native_row(), c.native_if_any(), d.to_native(), e.to_native_reported());", 5},
		{"qualified from_native", "let a = AppPathBuf::from_native(p)?;", 1},
		{"from_native_row", "let a = AppNameBuf::from_native_row(r);", 1},
		{"bare from_native after a use", "let a = from_native(p);", 1},
		{"other doors don't count", "from_native_os(n); from_native_units(u); from_native_text(t); from_native_unicode(p);", 0},
		{"a definition isn't a call", "pub fn from_native(p: &Path) -> Self {", 0},
		{"a longer name", "x.to_native_thing(); y.native_if_anything();", 0},
		{"two on a line count two", "let (a, b) = (AppPathBuf::from_native(x), AppPathBuf::from_native(y));", 2},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := appPathNativeCrossingCount(tc.line); got != tc.want {
				t.Errorf("appPathNativeCrossingCount(%q) = %d, want %d", tc.line, got, tc.want)
			}
		})
	}
}

func runAppPathNativeCrossingOn(t *testing.T, files map[string]string, list *appPathNativeCrossingAllowlist, ci bool) (CheckResult, string, error) {
	t.Helper()
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	srcDir := filepath.Join(root, "apps", "desktop", "src-tauri", "src")
	for rel, body := range files {
		full := filepath.Join(srcDir, rel)
		if strings.HasPrefix(rel, "crates/") {
			full = filepath.Join(root, rel)
		}
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatalf("mkdir: %v", err)
		}
		if err := os.WriteFile(full, []byte(body), 0o644); err != nil {
			t.Fatalf("write: %v", err)
		}
	}
	allowlistPath := filepath.Join(root, appPathNativeCrossingAllowlistRelPath)
	if list != nil {
		if err := os.MkdirAll(filepath.Dir(allowlistPath), 0o755); err != nil {
			t.Fatalf("mkdir: %v", err)
		}
		if err := writeJSONAllowlist(allowlistPath, *list); err != nil {
			t.Fatalf("write allowlist: %v", err)
		}
	}
	res, err := RunAppPathNativeCrossing(&CheckContext{RootDir: root, CI: ci})
	written, _ := os.ReadFile(allowlistPath)
	return res, string(written), err
}

const crossingX = "apps/desktop/src-tauri/src/volume/x.rs"

func TestAppPathNativeCrossing_FlagsACrossingOverItsBudgetNamingTheSite(t *testing.T) {
	body := "fn f(p: &AppPath) { let n = p.to_native()?; }\n"
	_, _, err := runAppPathNativeCrossingOn(t, map[string]string{"volume/x.rs": body}, nil, false)
	if err == nil || !strings.Contains(err.Error(), "volume/x.rs:1") || !strings.Contains(err.Error(), "existing door") {
		t.Fatalf("expected the site named, got %v", err)
	}
}

func TestAppPathNativeCrossing_SkipsTestsCommentsAndTheModuleItself(t *testing.T) {
	res, _, err := runAppPathNativeCrossingOn(t, map[string]string{
		"volume/x_test.rs":                 "fn t(p: &AppPath) { p.to_native().unwrap(); }\n",
		"volume/tests.rs":                  "fn t(p: &AppPath) { p.to_native().unwrap(); }\n",
		"testing/y.rs":                     "fn t(p: &AppPath) { p.to_native().unwrap(); }\n",
		"volume/z.rs":                      "// p.to_native() is a door\n",
		"crates/cmdr-fs/src/app_path/a.rs": "fn f(p: &AppPath) { p.to_native(); }\n",
	}, nil, false)
	if err != nil || res.Code != ResultSuccess {
		t.Fatalf("expected success, got %v / %+v", err, res)
	}
}

func TestAppPathNativeCrossing_ShrinkWrapsLocallyAndOnlyReportsInCI(t *testing.T) {
	body := "fn f(p: &AppPath) { let n = p.to_native()?; }\n"
	files := map[string]string{"volume/x.rs": body, "volume/gone.rs": "fn g() {}\n"}
	list := &appPathNativeCrossingAllowlist{Files: map[string]int{crossingX: 3, "apps/desktop/src-tauri/src/volume/gone.rs": 2}}
	_, written, err := runAppPathNativeCrossingOn(t, files, list, false)
	if err != nil {
		t.Fatalf("a budgeted crossing must pass, got %v", err)
	}
	if !strings.Contains(written, `"`+crossingX+`": 1`) || strings.Contains(written, "gone.rs") {
		t.Errorf("expected x.rs lowered to 1 and gone.rs dropped, got %s", written)
	}
	_, written, err = runAppPathNativeCrossingOn(t, files, list, true)
	if err != nil {
		t.Fatalf("CI must pass too, got %v", err)
	}
	if !strings.Contains(written, `"`+crossingX+`": 3`) {
		t.Errorf("CI must not rewrite the allowlist, got %s", written)
	}
}
