package manifest

import (
	"slices"
	"strings"
	"testing"
)

// The day xz updates are switched on.
var xzFrom070 = []Shipping{{OS: MacOS, Prereleases: true, XzUpdatesSince: "0.70.0"}}

func platformFiles(r Release) map[string]string {
	out := map[string]string{}
	for _, f := range r.Updates() {
		out[f.UpdaterKey] = f.Name
	}
	return out
}

// Offering xz is off until a release that reads it is out and proven (#2719). Turning it on is a
// reviewed change to `ShippedOSes` and to this test: `docs/guides/releasing.md` § Smaller updates.
func TestXzUpdatesAreOff(t *testing.T) {
	for _, version := range []string{"0.66.0", "0.67.0", "9.0.0"} {
		for _, f := range For(version).Files {
			if f.Kind == AppArchiveXz || strings.HasSuffix(f.Name, ".app.tar.xz") {
				t.Errorf("%s ships %s, but offering xz is off", version, f.Name)
			}
		}
	}
}

// Every installed version up to 0.66 reads only gzip, under `darwin-<arch>`. So with xz on, those
// keys still name the gzip archive, and the xz one has a key of its own that no old version asks for.
func TestXzUpdatesComeBesideGzipNeverInsteadOfIt(t *testing.T) {
	before, after := platformFiles(ForShipping("0.69.9", xzFrom070)), platformFiles(ForShipping("0.70.0", xzFrom070))
	if len(before) != 3 {
		t.Fatalf("a release before the switch updates from %v", before)
	}
	want := map[string]string{
		"darwin-universal":  "Cmdr_0.70.0_universal.app.tar.gz",
		"darwin-aarch64":    "Cmdr_0.70.0_aarch64.app.tar.gz",
		"darwin-x86_64":     "Cmdr_0.70.0_x64.app.tar.gz",
		"darwin-aarch64-xz": "Cmdr_0.70.0_aarch64.app.tar.xz",
		"darwin-x86_64-xz":  "Cmdr_0.70.0_x64.app.tar.xz",
	}
	if len(after) != len(want) {
		t.Errorf("updates = %v, want %v", after, want)
	}
	for key, name := range want {
		if after[key] != name {
			t.Errorf("%s = %q, want %q", key, after[key], name)
		}
	}
	r := ForShipping("0.70.0", xzFrom070)
	if err := r.Validate(); err != nil {
		t.Error(err)
	}
	// Signed, vetted (an update), and in provenance and the SBOM bindings like the gzip one, and
	// required: a release never goes out with half of them.
	for _, f := range r.Files {
		if f.Kind == AppArchiveXz && (!f.Signed() || !f.Binary() || f.Optional || f.Download() || f.SignsVersion()) {
			t.Errorf("%s has the wrong roles: %+v", f.Name, f)
		}
	}
	if got := Names(r.Updates())[:3]; !slices.Equal(got, Names(ForOSes("0.70.0", MacOS).Updates())) {
		t.Errorf("the gzip archives aren't first, in today's order: %v", got)
	}
}

// The mix-ups that would strand installs are refused by the manifest itself.
func TestValidateRefusesAnArchiveAnOldVersionCannotOpen(t *testing.T) {
	arm := func(kind Kind, file, key string) Asset {
		return Asset{OS: MacOS, Arch: AArch64, Kind: kind, File: file, UpdaterKey: key, Targets: []string{macARM}}
	}
	sbom := Asset{OS: MacOS, Arch: AArch64, Kind: RustSBOM, File: "Cmdr_{version}_aarch64.rust.cdx.json", Targets: []string{macARM}}
	for _, c := range []struct {
		name, want string
		rows       []Asset
	}{
		{"xz under the key old versions read", "darwin-aarch64, which versions that only open .tar.gz read",
			[]Asset{arm(AppArchive, "Cmdr_{version}_aarch64.app.tar.xz", "darwin-aarch64")}},
		{"gzip under the xz key", "darwin-aarch64-xz, which is for .tar.xz archives",
			[]Asset{arm(AppArchive, "Cmdr_{version}_aarch64.app.tar.gz", "darwin-aarch64"), arm(AppArchiveXz, "Cmdr_{version}_aarch64.xz.app.tar.gz", "darwin-aarch64-xz")}},
		{"xz with no gzip beside it", "no darwin-aarch64 archive beside darwin-aarch64-xz",
			[]Asset{arm(AppArchiveXz, "Cmdr_{version}_aarch64.app.tar.xz", "darwin-aarch64-xz")}},
	} {
		err := Resolve("0.70.0", append(c.rows, sbom)).Validate()
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: got %v, want %q", c.name, err, c.want)
		}
	}
}

func TestShippingProblemsNamesABadXzSwitch(t *testing.T) {
	if problems := ShippingProblems(xzFrom070); len(problems) > 0 {
		t.Fatal(problems)
	}
	got := strings.Join(ShippingProblems([]Shipping{{OS: MacOS, Prereleases: true, XzUpdatesSince: "0.70"}, {OS: Windows, XzUpdatesSince: "0.70.0"}}), "\n")
	for _, want := range []string{`xz updates ship since "0.70", which isn't a plain X.Y.Z`, "windows sets XzUpdatesSince, which only macOS has"} {
		if !strings.Contains(got, want) {
			t.Errorf("the problems don't say %q:\n%s", want, got)
		}
	}
}
