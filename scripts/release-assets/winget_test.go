package main

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"cmdr/scripts/release-assets/manifest"
)

func wingetRelease(version string) manifest.Release {
	return manifest.ForOSes(version, manifest.MacOS, manifest.Windows)
}

func TestWingetWritesTheThreeManifestsForTheNSISInstaller(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "Cmdr_0.70.0_x64-setup.exe"), []byte("installer bytes"), 0o644); err != nil {
		t.Fatal(err)
	}
	out := filepath.Join(t.TempDir(), "winget")
	if err := writeWinget(wingetRelease("0.70.0"), dir, "https://download.getcmdr.com/v0.70.0/", out); err != nil {
		t.Fatal(err)
	}

	base := out
	installer := readWingetFile(t, filepath.Join(base, "Rymdskottkarra.Cmdr.installer.yaml"))
	sum := sha256.Sum256([]byte("installer bytes"))
	for _, want := range []string{
		"PackageIdentifier: Rymdskottkarra.Cmdr\n",
		"PackageVersion: 0.70.0\n",
		"InstallerType: nullsoft\n",
		"Scope: user\n",
		"InstallerUrl: https://download.getcmdr.com/v0.70.0/Cmdr_0.70.0_x64-setup.exe\n",
		// Uppercase, as winget-pkgs writes it.
		"InstallerSha256: " + strings.ToUpper(hex.EncodeToString(sum[:])) + "\n",
		"ManifestType: installer\n",
		"ManifestVersion: 1.12.0\n",
	} {
		if !strings.Contains(installer, want) {
			t.Errorf("installer manifest lacks %q:\n%s", want, installer)
		}
	}
	locale := readWingetFile(t, filepath.Join(base, "Rymdskottkarra.Cmdr.locale.en-US.yaml"))
	for _, want := range []string{"PackageLocale: en-US\n", "Publisher: Rymdskottkärra AB\n", "PackageName: Cmdr\n", "License: BSL-1.1\n", "ManifestType: defaultLocale\n"} {
		if !strings.Contains(locale, want) {
			t.Errorf("locale manifest lacks %q:\n%s", want, locale)
		}
	}
	version := readWingetFile(t, filepath.Join(base, "Rymdskottkarra.Cmdr.yaml"))
	for _, want := range []string{"DefaultLocale: en-US\n", "ManifestType: version\n", "ManifestVersion: 1.12.0\n"} {
		if !strings.Contains(version, want) {
			t.Errorf("version manifest lacks %q:\n%s", want, version)
		}
	}
}

func TestWingetRefusesAReleaseWithoutWindows(t *testing.T) {
	err := writeWinget(manifest.ForOSes("0.70.0", manifest.MacOS), t.TempDir(), "https://download.getcmdr.com/v0.70.0", t.TempDir())
	if err == nil || !strings.Contains(err.Error(), "ships no Windows installer") {
		t.Errorf("want a refusal naming the missing installer, got %v", err)
	}
}

func TestWingetRefusesAMissingInstallerFile(t *testing.T) {
	err := writeWinget(wingetRelease("0.70.0"), t.TempDir(), "https://download.getcmdr.com/v0.70.0", t.TempDir())
	if err == nil || !strings.Contains(err.Error(), "Cmdr_0.70.0_x64-setup.exe") {
		t.Errorf("want an error naming the installer, got %v", err)
	}
}

func readWingetFile(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}
