package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The release plist is the spec this tool enforces on the signed app, so the two can't drift.
func TestReleasePlistIsTheSpec(t *testing.T) {
	got := readPlistDict(t, "apps/desktop/src-tauri/Entitlements.release.plist")
	if problems := checkAppEntitlements(got); len(problems) != 0 {
		t.Errorf("Entitlements.release.plist: %v", problems)
	}
}

// `tauri.macos.conf.json` points every macOS build at `Entitlements.plist`, and AMFI kills a
// bundle at launch that claims the release keys without the profile. Only the release
// pipeline's overlay swaps in the release plist and the profile.
func TestEveryOtherBuildSignsWithNoEntitlements(t *testing.T) {
	if got := readPlistDict(t, "apps/desktop/src-tauri/Entitlements.plist"); len(got) != 0 {
		t.Errorf("Entitlements.plist must stay an empty dict, holds %v", sortedKeys(got))
	}
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), "apps/desktop/src-tauri/tauri.macos.conf.json"))
	if err != nil {
		t.Fatal(err)
	}
	var conf struct {
		Bundle struct {
			MacOS struct {
				Entitlements string            `json:"entitlements"`
				Files        map[string]string `json:"files"`
			} `json:"macOS"`
		} `json:"bundle"`
	}
	if err := json.Unmarshal(raw, &conf); err != nil {
		t.Fatal(err)
	}
	if conf.Bundle.MacOS.Entitlements != "./Entitlements.plist" {
		t.Errorf("tauri.macos.conf.json's entitlements is %q, want ./Entitlements.plist", conf.Bundle.MacOS.Entitlements)
	}
	if _, ok := conf.Bundle.MacOS.Files["embedded.provisionprofile"]; ok {
		t.Error("tauri.macos.conf.json embeds the profile; only the release overlay may")
	}
}

// The `cmdr://` claim enters a bundle through the same overlay, and a release without it would
// ship links that do nothing.
func TestTheReleaseOverlayClaimsTheLinkScheme(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), ".github/workflows/release-pipeline.yml"))
	if err != nil {
		t.Fatal(err)
	}
	workflow := string(raw)
	overlay := stepBody(t, workflow, "- name: Write the bundle overlay")
	for _, want := range []string{"Info.release.plist", "infoPlist:"} {
		if !strings.Contains(overlay, want) {
			t.Errorf("the overlay step doesn't mention %s", want)
		}
	}
	if !strings.Contains(stepBody(t, workflow, "- name: Check the app claims cmdr links"), "CFBundleURLSchemes") {
		t.Error("the link step doesn't read the bundle's CFBundleURLSchemes")
	}
}

// The overlay is the one place the release plist and the profile enter a bundle, and this tool
// must run on what it made.
func TestTheReleaseOverlayAppliesAndIsChecked(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), ".github/workflows/release-pipeline.yml"))
	if err != nil {
		t.Fatal(err)
	}
	workflow := string(raw)
	overlay := stepBody(t, workflow, "- name: Write the bundle overlay")
	for _, want := range []string{"Entitlements.release.plist", "macos/embedded.provisionprofile", `"embedded.provisionprofile":`, "entitlements:"} {
		if !strings.Contains(overlay, want) {
			t.Errorf("the overlay step doesn't mention %s", want)
		}
	}
	check := stepBody(t, workflow, "- name: Check the app's entitlements and provisioning profile")
	if !strings.Contains(check, "scripts/macos-entitlements") {
		t.Error("the entitlements step doesn't run scripts/macos-entitlements")
	}
	bundle := strings.Index(workflow, "- name: Bundle, sign, and notarize")
	checked := strings.Index(workflow, "- name: Check the app's entitlements and provisioning profile")
	upload := strings.Index(workflow, "- name: Upload the build to the release")
	if bundle >= checked || checked >= upload {
		t.Error("the entitlements check must run after the bundle step and before the upload")
	}
}

func stepBody(t *testing.T, workflow, name string) string {
	t.Helper()
	start := strings.Index(workflow, name)
	if start < 0 {
		t.Fatalf("release-pipeline.yml has no step %q", name)
	}
	rest := workflow[start+len(name):]
	if end := strings.Index(rest, "- name:"); end >= 0 {
		rest = rest[:end]
	}
	return rest
}

func readPlistDict(t *testing.T, rel string) map[string]any {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), rel))
	if err != nil {
		t.Fatal(err)
	}
	value, err := parsePlist(raw)
	if err != nil {
		t.Fatalf("%s: %v", rel, err)
	}
	dict, ok := value.(map[string]any)
	if !ok {
		t.Fatalf("%s isn't a dict", rel)
	}
	return dict
}
