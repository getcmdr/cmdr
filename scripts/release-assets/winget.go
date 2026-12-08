package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"cmdr/scripts/release-assets/manifest"
)

// The winget manifest (task 53 of `docs/specs/windows-port-plan.md`): the three files a
// `microsoft/winget-pkgs` PR adds for one version of the NSIS installer. The release pipeline writes them as a
// workflow artifact and submits nothing; David submits them (`docs/guides/releasing.md` § The
// winget manifest).

// wingetSchema is the manifest syntax the files declare: the newest the winget-pkgs docs list
// (verified on github.com/microsoft/winget-pkgs `doc/manifest/schema/1.12.0/`, 2026-12-08).
const wingetSchema = "1.12.0"

// wingetPublisher and wingetApp make the package identifier, `Rymd.Cmdr`: short ASCII, since the
// identifier is what people type (`winget install Rymd.Cmdr`), and the same vendor word as the Group
// Policy key `SOFTWARE\Policies\Rymd\Cmdr`, while the manifest's `Publisher` keeps the company's
// real name.
const (
	wingetPublisher = "Rymd"
	wingetApp       = "Cmdr"
)

// wingetMeta is what the locale manifest says about the app, read from the Tauri config the
// installer is built from, so the listing and the installer's own metadata can't drift.
type wingetMeta struct {
	ProductName      string
	Publisher        string
	Copyright        string
	ShortDescription string
}

// readWingetMeta reads the app's name and the NSIS installer's publisher, copyright, and short
// description from the Tauri configs under root.
func readWingetMeta(root string) (wingetMeta, error) {
	var base struct {
		ProductName string `json:"productName"`
	}
	var windows struct {
		Bundle struct {
			Publisher        string `json:"publisher"`
			Copyright        string `json:"copyright"`
			ShortDescription string `json:"shortDescription"`
		} `json:"bundle"`
	}
	dir := filepath.Join(root, "apps", "desktop", "src-tauri")
	for name, into := range map[string]any{"tauri.conf.json": &base, "tauri.windows.conf.json": &windows} {
		raw, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			return wingetMeta{}, err
		}
		if err := json.Unmarshal(raw, into); err != nil {
			return wingetMeta{}, fmt.Errorf("reading %s: %w", name, err)
		}
	}
	meta := wingetMeta{
		ProductName: base.ProductName, Publisher: windows.Bundle.Publisher,
		Copyright: windows.Bundle.Copyright, ShortDescription: windows.Bundle.ShortDescription,
	}
	for field, value := range map[string]string{
		"productName": meta.ProductName, "bundle.publisher": meta.Publisher,
		"bundle.copyright": meta.Copyright, "bundle.shortDescription": meta.ShortDescription,
	} {
		if strings.TrimSpace(value) == "" {
			return wingetMeta{}, fmt.Errorf("the Tauri config has no %s for the winget manifest", field)
		}
	}
	return meta, nil
}

func runWinget(o options, release manifest.Release) error {
	if o.from == "" || o.out == "" || o.baseURL == "" {
		return errors.New("winget needs -from (the staged Windows files), -base-url (where the installer is served), and -out")
	}
	return writeWinget(release, o.from, o.baseURL, o.out)
}

// writeWinget hashes the release's NSIS installer in dir and writes its three manifests under out.
func writeWinget(release manifest.Release, dir, baseURL, out string) error {
	meta, err := readWingetMeta(wingetRoot())
	if err != nil {
		return err
	}
	var installer *manifest.File
	for i, f := range release.Files {
		if f.OS == manifest.Windows && f.Kind == manifest.NSIS {
			installer = &release.Files[i]
			break
		}
	}
	if installer == nil {
		return fmt.Errorf("%s ships no Windows installer, so there's no winget manifest to write", release.Version)
	}
	sum, err := fileSHA256(filepath.Join(dir, installer.Name))
	if err != nil {
		return err
	}
	id := wingetPublisher + "." + wingetApp
	v := release.Version
	header := func(kind string) string {
		return fmt.Sprintf("# Written by Cmdr's release pipeline (scripts/release-assets/winget.go).\n"+
			"# yaml-language-server: $schema=https://aka.ms/winget-manifest.%s.%s.schema.json\n\n"+
			"PackageIdentifier: %s\nPackageVersion: %s\n", kind, wingetSchema, id, v)
	}
	footer := func(kind string) string {
		return fmt.Sprintf("ManifestType: %s\nManifestVersion: %s\n", kind, wingetSchema)
	}
	files := map[string]string{
		id + ".installer.yaml": header("installer") +
			// Tauri's per-user NSIS installer (`installMode: currentUser`): no elevation, and winget
			// passes nullsoft's own `/S` for a silent install.
			"InstallerLocale: en-US\nInstallerType: nullsoft\nScope: user\n" +
			"InstallModes:\n- interactive\n- silent\nUpgradeBehavior: install\n" +
			"Installers:\n- Architecture: x64\n" +
			fmt.Sprintf("  InstallerUrl: %s/%s\n  InstallerSha256: %s\n", strings.TrimSuffix(baseURL, "/"), installer.Name, sum) +
			footer("installer"),
		id + ".locale.en-US.yaml": header("defaultLocale") +
			"PackageLocale: en-US\n" +
			fmt.Sprintf("Publisher: %s\nPublisherUrl: https://getcmdr.com\n", meta.Publisher) +
			fmt.Sprintf("PackageName: %s\nPackageUrl: https://getcmdr.com\n", meta.ProductName) +
			"License: BSL-1.1\nLicenseUrl: https://github.com/getcmdr/cmdr/blob/main/LICENSE\n" +
			fmt.Sprintf("Copyright: %s\nShortDescription: %s\nMoniker: cmdr\n", meta.Copyright, meta.ShortDescription) +
			"Tags:\n- file-manager\n- dual-pane\n- keyboard\n" +
			fmt.Sprintf("ReleaseNotesUrl: https://github.com/getcmdr/cmdr/releases/tag/v%s\n", v) +
			footer("defaultLocale"),
		id + ".yaml": header("version") + "DefaultLocale: en-US\n" + footer("version"),
	}
	// Flat in out: `wingetcreate submit <out>` takes the folder as is, and in winget-pkgs the three
	// go to `manifests/r/Rymd/Cmdr/<version>/`.
	target := out
	if err := os.MkdirAll(target, 0o755); err != nil {
		return err
	}
	for name, body := range files {
		if err := os.WriteFile(filepath.Join(target, name), []byte(body), 0o644); err != nil {
			return err
		}
	}
	fmt.Printf("Wrote the winget manifest for %s %s to %s\n", id, v, target)
	return nil
}

// wingetRoot is where the Tauri configs live: `RELEASE_ASSETS_ROOT` (`../release-assets.sh` sets
// it), else this module's own place in the repo, for `go test`.
func wingetRoot() string {
	if root := os.Getenv("RELEASE_ASSETS_ROOT"); root != "" {
		return root
	}
	return filepath.Join("..", "..")
}

// fileSHA256 is a file's SHA-256 in uppercase hex, as winget-pkgs writes it.
func fileSHA256(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return strings.ToUpper(hex.EncodeToString(h.Sum(nil))), nil
}
