package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"cmdr/scripts/release-assets/manifest"
)

// The release pipeline dry run with xz updates switched on, the way `pipeline_windowson_test.go`
// does Windows: the same harness and v0.61.0 fixture, the release tools built `-tags cmdr_xz_on`
// (`manifest/shipping_xz_on.go`). The goldens are `testdata/golden/xz-on/`; review a moved one, then
// `go test -run TestReleasePipelineDryRunWithXzOn -update`. `sign`, which makes the archives with
// Apple's tools, isn't here: `repack_test.go` covers what it runs.

// xzArchives is what a release carries beside today's assets with xz on.
var xzArchives = []string{
	"Cmdr_0.61.0_aarch64.app.tar.xz", "Cmdr_0.61.0_aarch64.app.tar.xz.sig",
	"Cmdr_0.61.0_x64.app.tar.xz", "Cmdr_0.61.0_x64.app.tar.xz.sig",
}

var xzScenarios = []scenario{
	{name: "guard", job: "guard", event: "push", mode: "ci"},
	{name: "vet", job: "vet-update-archives", event: "push", mode: "ci", add: xzArchives},
	// An xz archive that isn't on the release stops it before anything is public.
	{name: "vet-missing-xz", job: "vet-update-archives", event: "push", mode: "ci", add: xzArchives[:2]},
	{name: "publish-ci", job: "publish", event: "push", mode: "ci", add: xzArchives, artifacts: gateArtifact},
	{name: "publish-missing-sig", job: "publish", event: "push", mode: "ci", add: xzArchives[:3], artifacts: gateArtifact},
	{name: "sbom", job: "sbom", event: "push", mode: "ci"},
	{name: "attest-ci", job: "attest", event: "push", mode: "ci", before: "sbom", add: xzArchives, artifacts: map[string]string{"sboms": "sbom"}},
}

func TestReleasePipelineDryRunWithXzOn(t *testing.T) {
	list := slices.Clone(xzScenarios)
	for i := range list {
		list[i].xzOn = true
	}
	runScenarios(t, readPipeline(t), list, filepath.Join("testdata", "golden", "xz-on"))
}

const xzOnFixture = fixtureDir + "/latest.xz-on.json"

// The `latest.json` the writer makes with xz on, held to the fixture the Rust readers run over
// (`crates/cmdr-update-manifest/src/tests.rs`), so what they prove is about the real thing.
func TestTheXzOnFixtureIsTheWritersOutput(t *testing.T) {
	in, _ := published(t)
	in.release = manifest.ForShipping("0.61.0", []manifest.Shipping{{OS: manifest.MacOS, Prereleases: true, XzUpdatesSince: "0.61.0"}})
	in.sigDir = t.TempDir()
	for _, f := range in.release.Updates() {
		to := filepath.Join(in.sigDir, f.Signature())
		if f.Kind == manifest.AppArchive {
			copyFile(t, filepath.Join(fixtureDir, f.Signature()), to, 0o644)
			continue
		}
		must(t, os.WriteFile(to, []byte(dryRunSignature(t, "timestamp:1763049596\tfile:"+f.Name)), 0o644))
		in.assets = append(in.assets, releaseAsset{Name: f.Name, Size: 1, State: "uploaded"})
	}
	got, err := buildLatest(in)
	must(t, err)
	compareGolden(t, xzOnFixture, got)
}

// The manifest the pipeline writes on day one, next to today's: every entry an installed version
// reads is unchanged, and the xz archives sit under keys of their own.
func TestXzOnChangesNoEntryAnInstalledVersionReads(t *testing.T) {
	platforms := func(name string) map[string]map[string]string {
		raw, err := os.ReadFile(filepath.Join("testdata", "v0.61.0", name))
		must(t, err)
		var doc struct {
			Platforms map[string]map[string]string `json:"platforms"`
		}
		must(t, json.Unmarshal(raw, &doc))
		return doc.Platforms
	}
	today, xz := platforms("latest.built.json"), platforms("latest.xz-on.json")
	for key, entry := range today {
		if xz[key]["url"] != entry["url"] || xz[key]["signature"] != entry["signature"] {
			t.Errorf("%s changed from %v to %v", key, entry, xz[key])
		}
		delete(xz, key)
	}
	for key, entry := range xz {
		if !strings.HasSuffix(key, "-xz") || !strings.HasSuffix(entry["url"], ".app.tar.xz") {
			t.Errorf("unexpected entry %s: %v", key, entry)
		}
	}
	if len(xz) != 2 {
		t.Errorf("%d xz entries, want one per arch", len(xz))
	}
}
