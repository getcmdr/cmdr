package main

import (
	"archive/zip"
	"debug/pe"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
)

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

func repoRoot(t *testing.T) string {
	t.Helper()
	root, err := filepath.Abs("../..")
	must(t, err)
	return root
}

// fakeRoot is a repo root holding the real manifest, identity file, Tauri config, and logos,
// plus the resource the build's `beforeBuildCommand` would have fetched.
func fakeRoot(t *testing.T) string {
	t.Helper()
	real, root := repoRoot(t), t.TempDir()
	files := []string{msixDir + "/Package.appxmanifest", msixDir + "/identity.json", srcTauriDir + "/tauri.conf.json", noticesName}
	for _, logo := range logos {
		files = append(files, srcTauriDir+"/icons/"+logo)
	}
	for _, f := range files {
		must(t, copyFile(filepath.Join(real, f), filepath.Join(root, f)))
	}
	must(t, os.MkdirAll(filepath.Join(root, srcTauriDir, "resources/ai"), 0o755))
	must(t, os.WriteFile(filepath.Join(root, srcTauriDir, "resources/ai/llama-server"), nil, 0o644))
	return root
}

func fakeExe(t *testing.T, marker string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), exeName)
	must(t, os.WriteFile(path, []byte("MZ...static "+marker+" ..."), 0o644))
	return path
}

// fakeHandler stands in for the compiled Explorer handler: the smallest file that reads as an x64
// DLL with COM's two exports, and with no imports.
func fakeHandler(t *testing.T) func(string) (string, error) {
	t.Helper()
	path := filepath.Join(t.TempDir(), handlerDLL)
	must(t, os.WriteFile(path, fakeDLL(pe.IMAGE_FILE_MACHINE_AMD64, handlerExports...), 0o644))
	return func(string) (string, error) { return path, nil }
}

// fakeDLL is a PE image of one section, which holds its export table, one name per `exports`.
func fakeDLL(machine uint16, exports ...string) []byte {
	const (
		headerAt, optionalSize = 0x80, 240
		sectionRVA, dataAt     = 0x1000, 0x200
		namesAt                = 40
	)
	le := binary.LittleEndian
	table := make([]byte, namesAt+4*len(exports))
	le.PutUint32(table[24:], uint32(len(exports)))
	le.PutUint32(table[32:], sectionRVA+namesAt)
	for i, name := range exports {
		le.PutUint32(table[namesAt+4*i:], uint32(sectionRVA+len(table)))
		table = append(append(table, name...), 0)
	}

	raw := make([]byte, dataAt, dataAt+len(table))
	copy(raw, "MZ")
	raw[0x3c] = headerAt
	copy(raw[headerAt:], "PE\x00\x00")
	file := raw[headerAt+4:]
	le.PutUint16(file[0:], machine)
	le.PutUint16(file[2:], 1) // sections
	le.PutUint16(file[16:], optionalSize)
	le.PutUint16(file[18:], pe.IMAGE_FILE_DLL)
	optional := file[20:]
	le.PutUint16(optional[0:], 0x20b)
	le.PutUint32(optional[108:], 16) // data directories, the first one the exports'
	le.PutUint32(optional[112:], sectionRVA)
	le.PutUint32(optional[116:], uint32(len(table)))
	section := optional[optionalSize:]
	copy(section, ".edata")
	le.PutUint32(section[8:], uint32(len(table)))
	le.PutUint32(section[12:], sectionRVA)
	le.PutUint32(section[16:], uint32(len(table)))
	le.PutUint32(section[20:], dataAt)
	return append(raw, table...)
}

// zipPack stands in for winapp: it zips the staged folder the way MakeAppx lays a package out,
// with the manifest as `AppxManifest.xml`.
func zipPack(stage, manifest, out string) error {
	f, err := os.Create(out)
	if err != nil {
		return err
	}
	zw := zip.NewWriter(f)
	add := func(path, name string) error {
		w, err := zw.Create(name)
		if err != nil {
			return err
		}
		src, err := os.Open(path)
		if err != nil {
			return err
		}
		defer func() { _ = src.Close() }()
		_, err = io.Copy(w, src)
		return err
	}
	err = filepath.WalkDir(stage, func(path string, d os.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		rel, _ := filepath.Rel(stage, path)
		return add(path, filepath.ToSlash(rel))
	})
	if err != nil {
		return err
	}
	if err := add(manifest, "AppxManifest.xml"); err != nil {
		return err
	}
	if err := zw.Close(); err != nil {
		return err
	}
	return f.Close()
}

// The committed release identity is still Partner Center's placeholder, so a release build
// fails before packing anything, naming the step that fixes it.
func TestTheReleaseIdentityFailsLoudlyWhileItsAPlaceholder(t *testing.T) {
	_, err := loadIdentity(repoRoot(t), "release")
	if !errors.Is(err, errPlaceholderIdentity) {
		t.Fatalf("a placeholder release identity loaded: %v", err)
	}
	if _, err := loadIdentity(repoRoot(t), "dev"); err != nil {
		t.Fatalf("the dev identity: %v", err)
	}
}

// The CI artifact packs the dev identity while the release one is a placeholder, and Partner
// Center's the moment it's filled in; a broken file stops it rather than falling back.
func TestStoreIdentityFollowsIdentityJSON(t *testing.T) {
	write := func(t *testing.T, contents string) string {
		t.Helper()
		root := t.TempDir()
		dir := filepath.Join(root, msixDir)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "identity.json"), []byte(contents), 0o644); err != nil {
			t.Fatal(err)
		}
		return root
	}
	const dev = `"dev": {"name": "Rymd.Cmdr.Dev", "publisher": "CN=Cmdr Dev", "publisherDisplayName": "Cmdr dev build"}`
	cases := []struct {
		name, release, want string
	}{
		{"placeholder", `{"name": "PLACEHOLDER_A", "publisher": "PLACEHOLDER_B", "publisherDisplayName": "PLACEHOLDER_C"}`, "dev"},
		{"filled in", `{"name": "12345Test.Cmdr", "publisher": "CN=00000000-0000-0000-0000-000000000000", "publisherDisplayName": "Test publisher"}`, "release"},
		{"half filled", `{"name": "12345Test.Cmdr", "publisher": "PLACEHOLDER_B", "publisherDisplayName": "Test publisher"}`, "dev"},
	}
	for _, c := range cases {
		root := write(t, `{"release": `+c.release+`, `+dev+`}`)
		got, err := storeIdentity(root)
		if err != nil || got != c.want {
			t.Errorf("%s: got %q, %v; want %q", c.name, got, err, c.want)
		}
	}
	if got, err := storeIdentity(write(t, `{"release": `)); err == nil {
		t.Errorf("a broken identity.json answered %q", got)
	}
	if got, err := storeIdentity(repoRoot(t)); err != nil || got != "dev" {
		t.Errorf("the committed identity.json: got %q, %v; want dev until Partner Center's values are in", got, err)
	}
}

func TestAnMSIXHoldsTheUnstampedExeTheResourcesAndTheVersion(t *testing.T) {
	root := fakeRoot(t)
	id, err := loadIdentity(root, "dev")
	must(t, err)
	out := filepath.Join(t.TempDir(), "Cmdr_0.70.0_x64.msix")
	must(t, buildMSIX(msixInput{root: root, exe: fakeExe(t, string(unstampedMarker)), out: out, identity: id, version: "0.70.0.0", handler: fakeHandler(t), pack: zipPack}))

	zr, err := zip.OpenReader(out)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = zr.Close() }()
	var names []string
	for _, f := range zr.File {
		names = append(names, f.Name)
	}
	for _, want := range []string{"AppxManifest.xml", "Cmdr.exe", "cmdr_explorer_command.dll", "resources/ai/llama-server", noticesName, "Assets/StoreLogo.png"} {
		if !slices.Contains(names, want) {
			t.Errorf("the package has no %s: %v", want, names)
		}
	}
}

// An exe `tauri bundle` already stamped as NSIS would run the NSIS updater inside the Store's
// package, which the Store must update instead.
func TestAnMSIXRefusesAStampedExe(t *testing.T) {
	root := fakeRoot(t)
	id, err := loadIdentity(root, "dev")
	must(t, err)
	err = buildMSIX(msixInput{root: root, exe: fakeExe(t, "__TAURI_BUNDLE_TYPE_VAR_NSS"), out: filepath.Join(t.TempDir(), "x.msix"), identity: id, version: "0.70.0.0", handler: fakeHandler(t), pack: zipPack})
	if err == nil || !strings.Contains(err.Error(), "__TAURI_BUNDLE_TYPE_VAR_NSS stamp") {
		t.Fatalf("a stamped exe was packaged: %v", err)
	}
}

func TestVerifyMSIXCatchesAWrongPackage(t *testing.T) {
	root := fakeRoot(t)
	id, err := loadIdentity(root, "dev")
	must(t, err)
	exe := fakeExe(t, string(unstampedMarker))
	cases := []struct {
		name   string
		tamper func(stage, manifest string)
		want   string
	}{
		{"a registry hive", func(stage, _ string) { must(t, os.WriteFile(filepath.Join(stage, "Registry.dat"), nil, 0o644)) }, "registry keys"},
		{"another version", func(_, manifest string) {
			raw, _ := os.ReadFile(manifest)
			must(t, os.WriteFile(manifest, []byte(strings.Replace(string(raw), `Version="0.70.0.0"`, `Version="0.69.0.0"`, 1)), 0o644))
		}, `its version is "0.69.0.0"`},
		// winapp packs every file in its folder, which once shipped the template beside the real
		// manifest (seen on the builder, 2026-11-18).
		{"the template inside the package", func(stage, manifest string) {
			must(t, copyFile(manifest, filepath.Join(stage, "Package.appxmanifest")))
		}, "manifest template"},
		{"no third-party notices", func(stage, _ string) { must(t, os.Remove(filepath.Join(stage, noticesName))) }, "ships no " + noticesName},
		{"no Explorer handler", func(stage, _ string) { must(t, os.Remove(filepath.Join(stage, handlerDLL))) }, "has no " + handlerDLL},
		{"a handler for another processor", func(stage, _ string) {
			must(t, os.WriteFile(filepath.Join(stage, handlerDLL), fakeDLL(pe.IMAGE_FILE_MACHINE_ARM64), 0o644))
		}, "isn't built for x64"},
		{"a handler that isn't a DLL", func(stage, _ string) {
			must(t, os.WriteFile(filepath.Join(stage, handlerDLL), []byte("no"), 0o644))
		}, "isn't a Windows DLL"},
		{"a handler COM can't ask for a class", func(stage, _ string) {
			must(t, os.WriteFile(filepath.Join(stage, handlerDLL), fakeDLL(pe.IMAGE_FILE_MACHINE_AMD64, "DllCanUnloadNow"), 0o644))
		}, "exports no DllGetClassObject"},
		{"a program in the handler's place", func(stage, _ string) {
			raw := fakeDLL(pe.IMAGE_FILE_MACHINE_AMD64, handlerExports...)
			binary.LittleEndian.PutUint16(raw[0x80+4+18:], 0)
			must(t, os.WriteFile(filepath.Join(stage, handlerDLL), raw, 0o644))
		}, "isn't a DLL"},
		{"no menu item on a folder's background", func(_, manifest string) {
			raw, _ := os.ReadFile(manifest)
			must(t, os.WriteFile(manifest, []byte(strings.Replace(string(raw), `Type="Directory\Background"`, `Type="*"`, 1)), 0o644))
		}, `no "Open in Cmdr" on Directory\Background`},
		{"a menu item naming another class", func(_, manifest string) {
			raw, _ := os.ReadFile(manifest)
			must(t, os.WriteFile(manifest, []byte(strings.Replace(string(raw), `Clsid="2a727818`, `Clsid="00000000`, 1)), 0o644))
		}, "names the class 00000000-6e26-41d3-ad9c-90380fc9e147"},
		{"a class in another file", func(_, manifest string) {
			raw, _ := os.ReadFile(manifest)
			must(t, os.WriteFile(manifest, []byte(strings.Replace(string(raw), `Path="cmdr_explorer_command.dll"`, `Path="other.dll"`, 1)), 0o644))
		}, `its COM class is in "other.dll"`},
	}
	for _, c := range cases {
		pack := func(stage, manifest, out string) error {
			c.tamper(stage, manifest)
			return zipPack(stage, manifest, out)
		}
		err := buildMSIX(msixInput{root: root, exe: exe, out: filepath.Join(t.TempDir(), "x.msix"), identity: id, version: "0.70.0.0", handler: fakeHandler(t), pack: pack})
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: got %v, want %q", c.name, err, c.want)
		}
	}
}

// A dev package registered beside an installed Cmdr must leave the person's links alone, and the
// Store's must take them.
func TestOnlyTheReleaseIdentityClaimsLinks(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join(repoRoot(t), msixDir, "identity.json"))
	must(t, err)
	var ids map[string]identity
	must(t, json.Unmarshal(raw, &ids))
	if !ids["release"].ClaimsLinks || ids["dev"].ClaimsLinks {
		t.Errorf("identity.json: release claims links %v, dev %v; want true and false", ids["release"].ClaimsLinks, ids["dev"].ClaimsLinks)
	}
}

func TestAPackageClaimsTheLinkSchemeOnlyWhenItsIdentityDoes(t *testing.T) {
	root := fakeRoot(t)
	id, err := loadIdentity(root, "dev")
	must(t, err)
	for _, claims := range []bool{true, false} {
		id.ClaimsLinks = claims
		manifest, err := renderManifest(root, id, "0.70.0.0")
		must(t, err)
		if got := strings.Contains(string(manifest), "windows.protocol"); got != claims {
			t.Errorf("claimsLinks %v: the manifest declares a protocol: %v", claims, got)
		}
		problems, err := manifestProblems(manifest, id, "0.70.0.0")
		must(t, err)
		if len(problems) != 0 {
			t.Errorf("claimsLinks %v: %v", claims, problems)
		}
		other := id
		other.ClaimsLinks = !claims
		if problems, err := manifestProblems(manifest, other, "0.70.0.0"); err != nil || len(problems) != 1 {
			t.Errorf("a manifest made for claimsLinks %v passed for %v: %v, %v", claims, !claims, problems, err)
		}
	}

	// The two ways to get the claim wrong: a scheme that isn't for links, and a line where the
	// link's text could be read as something else.
	id.ClaimsLinks = true
	good, err := renderManifest(root, id, "0.70.0.0")
	must(t, err)
	for _, swap := range [][2]string{
		{`Name="cmdr" Parameters`, `Name="cmdr-cli" Parameters`},
		{`--link &quot;%1&quot;`, `&quot;%1&quot;`},
		{`--link &quot;%1&quot;`, `--link &quot;%1&quot; --open`},
	} {
		bad := strings.Replace(string(good), swap[0], swap[1], 1)
		if bad == string(good) {
			t.Fatalf("the manifest has no %q to swap", swap[0])
		}
		if problems, err := manifestProblems([]byte(bad), id, "0.70.0.0"); err != nil || len(problems) != 1 {
			t.Errorf("%q passed: %v, %v", swap[1], problems, err)
		}
	}
}

// The package's command line is the one the app reads, in its own words.
func TestTheLinkClaimIsTheAppsOwn(t *testing.T) {
	for file, want := range map[string]string{
		"apps/desktop/src-tauri/src/settings_link/parse.rs": `SCHEME: &str = "` + linkScheme + `"`,
		"crates/cmdr-cli/src/launch_mode.rs":                `LINK_FLAG: &str = "` + strings.Fields(linkParameters)[0] + `"`,
	} {
		raw, err := os.ReadFile(filepath.Join(repoRoot(t), file))
		must(t, err)
		if !strings.Contains(string(raw), want) {
			t.Errorf("%s no longer says %s", file, want)
		}
	}
}

// The DLL answers to one class id and is built under one name; the manifest asks for both. Nothing at
// run time says when they differ: the menu item just isn't there.
func TestTheManifestNamesTheHandlerItsCrateBuilds(t *testing.T) {
	root := repoRoot(t)
	source, err := os.ReadFile(filepath.Join(root, "crates/cmdr-explorer-command/src/platform/windows/mod.rs"))
	must(t, err)
	found := regexp.MustCompile(`CLSID_OPEN_IN_CMDR: GUID = GUID::from_u128\(0x([0-9a-f_]+)\)`).FindSubmatch(source)
	if found == nil {
		t.Fatal("couldn't read the handler's class id from its source")
	}
	manifest, err := os.ReadFile(filepath.Join(root, msixDir, "Package.appxmanifest"))
	must(t, err)
	if id := strings.ReplaceAll(string(found[1]), "_", "-"); !strings.Contains(string(manifest), `Id="`+id+`"`) {
		t.Errorf("the manifest declares no class %s, the one the handler answers to", id)
	}
	cargo, err := os.ReadFile(filepath.Join(root, "crates/cmdr-explorer-command/Cargo.toml"))
	must(t, err)
	if !strings.Contains(string(cargo), `name = "`+strings.ReplaceAll(strings.TrimSuffix(handlerDLL, ".dll"), "_", "-")+`"`) {
		t.Errorf("the crate's name no longer builds %s", handlerDLL)
	}
}

func TestAHandlerNeedingTheCppRuntimeIsRefused(t *testing.T) {
	system := []string{"CoTaskMemFree:ole32.dll", "SHStrDupW:SHLWAPI.dll", "malloc:api-ms-win-crt-heap-l1-1-0.dll"}
	if problems := runtimeImportProblems(system); len(problems) != 0 {
		t.Errorf("Windows' own libraries were refused: %v", problems)
	}
	problems := runtimeImportProblems(append(system, "memcpy:VCRUNTIME140.dll", "memset:VCRUNTIME140.dll"))
	if len(problems) != 1 || !strings.Contains(problems[0], "vcruntime140.dll") {
		t.Errorf("got %v, want the one library named once", problems)
	}
}

func TestPackageVersionRefusesAPrerelease(t *testing.T) {
	if v, err := packageVersion("0.70.0"); err != nil || v != "0.70.0.0" {
		t.Fatalf("0.70.0 → %q, %v", v, err)
	}
	for _, bad := range []string{"0.70.0-beta.1", "v0.70.0", "0.70"} {
		if _, err := packageVersion(bad); err == nil {
			t.Errorf("%q passed", bad)
		}
	}
}

// The zip holds what admins copy into PolicyDefinitions, and nothing else from the folder.
func TestTheGroupPolicyZipHoldsTheTemplateOnly(t *testing.T) {
	out := filepath.Join(t.TempDir(), "cmdr-group-policy-0.70.0.zip")
	must(t, zipGroupPolicy(filepath.Join(repoRoot(t), groupPolicyDir), out))
	zr, err := zip.OpenReader(out)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = zr.Close() }()
	var names []string
	for _, f := range zr.File {
		names = append(names, f.Name)
	}
	if want := []string{"cmdr.admx", "en-US/cmdr.adml", "en-US/rymd.adml", "rymd.admx"}; !slices.Equal(names, want) {
		t.Fatalf("the zip holds %v, want %v", names, want)
	}
	first, err := os.ReadFile(out)
	must(t, err)
	must(t, zipGroupPolicy(filepath.Join(repoRoot(t), groupPolicyDir), out))
	second, err := os.ReadFile(out)
	must(t, err)
	if string(first) != string(second) {
		t.Error("two zips of the same files differ, so the checksum would too")
	}
}
