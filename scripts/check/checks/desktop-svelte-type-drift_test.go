package checks

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// runTypeDriftSaying runs the check over a stand-in `pnpm` that prints `output` and exits with `code`.
func runTypeDriftSaying(t *testing.T, output, code string) (CheckResult, error) {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("the stand-in is a shell script")
	}
	root, bin := t.TempDir(), t.TempDir()
	if err := os.MkdirAll(filepath.Join(root, "apps", "desktop"), 0o755); err != nil {
		t.Fatal(err)
	}
	script := "#!/bin/sh\necho '" + output + "'\nexit " + code + "\n"
	if err := os.WriteFile(filepath.Join(bin, "pnpm"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	return RunTypeDrift(&CheckContext{RootDir: root})
}

func TestTypeDriftReportsHowManyTypesItCompared(t *testing.T) {
	// pnpm echoes the script it runs first, and that line is no count.
	result, err := runTypeDriftSaying(t, "$ node scripts/check-type-drift.ts\n96 types in sync", "0")
	if err != nil {
		t.Fatal(err)
	}
	if result.Message != "96 types in sync" {
		t.Errorf("message = %q", result.Message)
	}
}

func TestTypeDriftFailsNamingTheDrift(t *testing.T) {
	drift := "MtpDeviceInfo.usbSpeed: Rust has this field"
	_, err := runTypeDriftSaying(t, drift, "1")
	if err == nil || !strings.Contains(err.Error(), drift) {
		t.Errorf("err = %v, want it to name the drift", err)
	}
}

// A script that compared nothing exits 0 too, and used to read as "All types in sync".
func TestTypeDriftFailsWhenNothingWasCompared(t *testing.T) {
	for _, output := range []string{"", "0 types in sync", "compared some types"} {
		if result, err := runTypeDriftSaying(t, output, "0"); err == nil {
			t.Errorf("%q passed as %q", output, result.Message)
		}
	}
}
