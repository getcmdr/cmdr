package main

import (
	"archive/zip"
	"bytes"
	"debug/pe"
	"encoding/binary"
	"encoding/json"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"text/template"
)

const (
	msixDir        = "apps/desktop/packaging/msix"
	srcTauriDir    = "apps/desktop/src-tauri"
	groupPolicyDir = "apps/desktop/packaging/group-policy"
	// exeName is the app's binary, as Tauri names it from `productName` and the manifest's
	// `Application/@Executable` names it.
	exeName = "Cmdr.exe"
	// handlerDLL is Explorer's "Open in Cmdr" handler (`crates/cmdr-explorer-command`), beside the
	// exe it starts; the manifest's `com:Class/@Path` names it.
	handlerDLL = "cmdr_explorer_command.dll"
	// placeholderPrefix marks an identity field David hasn't filled in from Partner Center yet.
	placeholderPrefix = "PLACEHOLDER_"
)

// linkScheme and linkParameters are the package's claim on settings links
// (`apps/desktop/src-tauri/src/settings_link/`). ❗ The link goes last, after the flag that ends
// Cmdr's reading of its arguments: a web page writes it, and Windows pastes it in as is.
const (
	linkScheme     = "cmdr"
	linkParameters = `--link "%1"`
)

// handlerExports are the two functions COM asks a handler DLL for.
var handlerExports = []string{"DllGetClassObject", "DllCanUnloadNow"}

// handlerKinds are the kinds of item "Open in Cmdr" shows on, by the manifest's names.
var handlerKinds = []string{"Directory", `Directory\Background`, "Drive"}

// logos are the manifest's images, from the icon set `tauri icon` generates
// (`apps/desktop/src-tauri/icons/`, made from `brand/logos/cmdr.svg`).
var logos = []string{"StoreLogo.png", "Square150x150Logo.png", "Square44x44Logo.png"}

// Tauri's bundle-type stamp (`tauri_utils::platform::bundle_type`, verified in tauri-utils
// 2.10.2's `platform.rs`, 2026-11-18): the bundler patches the placeholder in the binary it
// packages. An NSIS-stamped exe updates itself through the NSIS installer, so the Store's copy
// must carry the unpatched placeholder: then the updater reads it as "not an installed build"
// and stays off, and the Store delivers updates (D3).
var (
	unstampedMarker = []byte("__TAURI_BUNDLE_TYPE_VAR_UNK")
	stampedMarker   = regexp.MustCompile(`__TAURI_BUNDLE_TYPE_VAR_[A-Z]{3}`)
)

// registryHives are the files that would put registry keys into the package. A packaged app's
// registry is merged with the real one, so a key shipped here would mix into the `Policies` keys
// admins set (Microsoft Learn, "MSIX registry virtualization", read 2026-11-18); Cmdr ships none.
var registryHives = []string{"registry.dat", "user.dat", "userclasses.dat"}

type identity struct {
	Name                 string `json:"name"`
	Publisher            string `json:"publisher"`
	PublisherDisplayName string `json:"publisherDisplayName"`
	// ClaimsLinks: the package registers the link scheme. The release identity's does; a dev
	// package beside an installed Cmdr would compete with it for the person's links.
	ClaimsLinks bool `json:"claimsLinks"`
}

// errPlaceholderIdentity: an identity field still holds the `PLACEHOLDER_` value Partner Center's
// real one replaces (or is empty).
var errPlaceholderIdentity = errors.New("identity.json still holds a placeholder")

// loadIdentity reads one identity from `identity.json`. The release one must be Partner Center's:
// a placeholder fails here, before anything is built, naming the step that fills it in.
func loadIdentity(root, which string) (identity, error) {
	raw, err := os.ReadFile(filepath.Join(root, msixDir, "identity.json"))
	if err != nil {
		return identity{}, err
	}
	var ids map[string]identity
	if err := json.Unmarshal(raw, &ids); err != nil {
		return identity{}, fmt.Errorf("identity.json: %w", err)
	}
	id, ok := ids[which]
	if !ok {
		return identity{}, fmt.Errorf("identity.json has no %q identity (release or dev)", which)
	}
	for field, v := range map[string]string{"name": id.Name, "publisher": id.Publisher, "publisherDisplayName": id.PublisherDisplayName} {
		if v == "" || strings.HasPrefix(v, placeholderPrefix) {
			return identity{}, fmt.Errorf("%w: its %s.%s is %q, so copy it from Partner Center › Product identity first (docs/guides/releasing.md § Windows releases)", errPlaceholderIdentity, which, field, v)
		}
	}
	return id, nil
}

// storeIdentity names the identity a package built outside a release should carry: `release` once
// Partner Center's values are in `identity.json`, `dev` while they're placeholders. A broken
// `identity.json` is an error, never a quiet `dev`. Releases never ask it: they pass `release`,
// which fails on a placeholder.
func storeIdentity(root string) (string, error) {
	_, err := loadIdentity(root, "release")
	switch {
	case err == nil:
		return "release", nil
	case errors.Is(err, errPlaceholderIdentity):
		if _, err := loadIdentity(root, "dev"); err != nil {
			return "", err
		}
		return "dev", nil
	default:
		return "", err
	}
}

var semverCore = regexp.MustCompile(`^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`)

// packageVersion is the MSIX version of a release: its three numbers and a zero, the fourth part
// the Store reserves. A prerelease has no MSIX spelling, so it's refused.
func packageVersion(version string) (string, error) {
	if !semverCore.MatchString(version) {
		return "", fmt.Errorf("-version must be a plain release version like 0.62.0 (an MSIX version can't carry a prerelease), got %q", version)
	}
	return version + ".0", nil
}

type msixInput struct {
	root, exe, out string
	identity       identity
	version        string
	// handler builds the Explorer handler and answers where it is (`buildHandler`; tests stand in
	// for it).
	handler func(root string) (string, error)
	// pack turns a staged folder into the package (`winappPack`; tests stand in for it).
	pack func(stage, manifest, out string) error
}

// buildMSIX stages, packs, and verifies the Store package.
func buildMSIX(in msixInput) error {
	if err := requireUnstamped(in.exe); err != nil {
		return err
	}
	handler, err := in.handler(in.root)
	if err != nil {
		return err
	}
	work, err := os.MkdirTemp("", "cmdr-msix-")
	if err != nil {
		return err
	}
	defer func() { _ = os.RemoveAll(work) }()
	// The package's files in `package/`, the manifest beside it: winapp packs every file in the
	// folder it's given, so a manifest inside would ship as a stray `Package.appxmanifest`.
	stage := filepath.Join(work, "package")

	if err := copyFile(in.exe, filepath.Join(stage, exeName)); err != nil {
		return err
	}
	if err := copyFile(handler, filepath.Join(stage, handlerDLL)); err != nil {
		return err
	}
	if err := stageResources(in.root, stage); err != nil {
		return err
	}
	for _, logo := range logos {
		if err := copyFile(filepath.Join(in.root, srcTauriDir, "icons", logo), filepath.Join(stage, "Assets", logo)); err != nil {
			return err
		}
	}
	manifest, err := renderManifest(in.root, in.identity, in.version)
	if err != nil {
		return err
	}
	manifestPath := filepath.Join(work, "Package.appxmanifest")
	if err := os.WriteFile(manifestPath, manifest, 0o644); err != nil {
		return err
	}
	if err := refuseRegistry(stage); err != nil {
		return err
	}
	if err := in.pack(stage, manifestPath, in.out); err != nil {
		return err
	}
	return verifyMSIX(in.out, in.identity, in.version)
}

// buildHandler compiles the Explorer handler, here rather than in each workflow that packs, so a
// package can't be made without it or with a stale one. `crt-static` puts the C runtime inside:
// `dllhost.exe` finds no `vcruntime140.dll` for us, and without it the DLL silently doesn't load. A
// target folder of its own, since the flag would otherwise invalidate the app's build.
func buildHandler(root string) (string, error) {
	const triple = "x86_64-pc-windows-msvc"
	target := filepath.Join(root, "target", "explorer-command")
	cmd := exec.Command("cargo", "build", "--release", "--locked", "--package", "cmdr-explorer-command", "--lib", "--target", triple, "--target-dir", target)
	cmd.Dir = root
	cmd.Env = append(os.Environ(), "RUSTFLAGS=-Ctarget-feature=+crt-static")
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Run(); err != nil {
		return "", fmt.Errorf("building the Explorer handler: %w", err)
	}
	return filepath.Join(target, triple, "release", handlerDLL), nil
}

// requireUnstamped refuses an exe the bundler already patched (`stampedMarker`).
func requireUnstamped(path string) error {
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	return checkUnstamped(raw, path)
}

func checkUnstamped(raw []byte, name string) error {
	if bytes.Contains(raw, unstampedMarker) {
		return nil
	}
	if m := stampedMarker.Find(raw); m != nil {
		return fmt.Errorf("%s carries the bundler's %s stamp, so its updater would act as that install inside the Store package: package the exe `tauri build --no-bundle` left, from before `tauri bundle` ran", name, m)
	}
	return fmt.Errorf("%s carries no Tauri bundle-type marker, so it isn't a Cmdr build this tool knows", name)
}

// noticesName is the third-party license file every build ships, at the package's root.
const noticesName = "THIRD-PARTY-NOTICES.md"

// stageResources copies what `tauri.conf.json`'s `bundle.resources` puts beside the exe in the
// NSIS install, at the same relative paths, so the app finds them the same way. Each entry maps a
// source (a file, or a glob whose matches go into the target folder by name, as in Tauri's own
// `ResourcePaths`) to its place.
func stageResources(root, stage string) error {
	raw, err := os.ReadFile(filepath.Join(root, srcTauriDir, "tauri.conf.json"))
	if err != nil {
		return err
	}
	var conf struct {
		Bundle struct {
			Resources map[string]string `json:"resources"`
		} `json:"bundle"`
	}
	if err := json.Unmarshal(raw, &conf); err != nil {
		return fmt.Errorf("tauri.conf.json: %w", err)
	}
	for pattern, target := range conf.Bundle.Resources {
		matches, err := filepath.Glob(filepath.Join(root, srcTauriDir, filepath.FromSlash(pattern)))
		if err != nil {
			return err
		}
		if len(matches) == 0 {
			return fmt.Errorf("tauri.conf.json's resource %q matches nothing: run the build's `beforeBuildCommand` first (it fetches resources/ai)", pattern)
		}
		for _, m := range matches {
			to := filepath.Join(stage, filepath.FromSlash(target))
			if strings.Contains(pattern, "*") {
				to = filepath.Join(to, filepath.Base(m))
			}
			if err := copyFile(m, to); err != nil {
				return err
			}
		}
	}
	return nil
}

// renderManifest fills the committed manifest's identity and version, XML-escaped.
func renderManifest(root string, id identity, version string) ([]byte, error) {
	src, err := os.ReadFile(filepath.Join(root, msixDir, "Package.appxmanifest"))
	if err != nil {
		return nil, err
	}
	tmpl, err := template.New("manifest").Option("missingkey=error").Parse(string(src))
	if err != nil {
		return nil, err
	}
	esc := func(s string) string {
		var b strings.Builder
		_ = xml.EscapeText(&b, []byte(s))
		return b.String()
	}
	var b bytes.Buffer
	err = tmpl.Execute(&b, map[string]any{
		"Name": esc(id.Name), "Publisher": esc(id.Publisher), "PublisherDisplayName": esc(id.PublisherDisplayName), "Version": version,
		"ClaimsLinks": id.ClaimsLinks,
	})
	return b.Bytes(), err
}

// refuseRegistry fails on any registry hive in the staged folder (`registryHives`).
func refuseRegistry(stage string) error {
	return filepath.WalkDir(stage, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if slices.Contains(registryHives, strings.ToLower(d.Name())) {
			return fmt.Errorf("%s would ship registry keys inside the package, which a packaged app's merged registry view mixes into admins' policies", path)
		}
		return nil
	})
}

// winappPack runs Microsoft's winapp CLI: `--no-sign` for the Store, which signs the package
// itself, and telemetry off.
func winappPack(stage, manifest, out string) error {
	cmd := exec.Command("winapp", "pack", stage, "--manifest", manifest, "--executable", exeName, "--no-sign", "--output", out)
	cmd.Env = append(os.Environ(), "WINAPP_CLI_TELEMETRY_OPTOUT=1")
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Run(); err != nil {
		return fmt.Errorf("winapp pack: %w", err)
	}
	return nil
}

// appxManifest is the part of `AppxManifest.xml` the checks read.
type appxManifest struct {
	Identity struct {
		Name                  string `xml:"Name,attr"`
		Publisher             string `xml:"Publisher,attr"`
		Version               string `xml:"Version,attr"`
		ProcessorArchitecture string `xml:"ProcessorArchitecture,attr"`
	} `xml:"Identity"`
	Applications struct {
		Application []struct {
			Executable string `xml:"Executable,attr"`
			Extensions struct {
				Extension []manifestExtension `xml:"Extension"`
			} `xml:"Extensions"`
		} `xml:"Application"`
	} `xml:"Applications"`
}

// manifestExtension is one `Extension`: the COM classes it declares, the Explorer menu items, or the
// URL schemes.
type manifestExtension struct {
	Classes []struct {
		ID   string `xml:"Id,attr"`
		Path string `xml:"Path,attr"`
	} `xml:"ComServer>SurrogateServer>Class"`
	Menus []struct {
		Type  string `xml:"Type,attr"`
		Verbs []struct {
			Clsid string `xml:"Clsid,attr"`
		} `xml:"Verb"`
	} `xml:"FileExplorerContextMenus>ItemType"`
	Protocols []struct {
		Name       string `xml:"Name,attr"`
		Parameters string `xml:"Parameters,attr"`
	} `xml:"Protocol"`
}

// msixPackage is a built package's files, by lowercased `/`-separated name.
type msixPackage struct {
	path  string
	files map[string]*zip.File
}

func (p msixPackage) read(name string) ([]byte, error) {
	f, ok := p.files[strings.ToLower(name)]
	if !ok {
		return nil, fmt.Errorf("%s has no %s", p.path, name)
	}
	rc, err := f.Open()
	if err != nil {
		return nil, err
	}
	defer func() { _ = rc.Close() }()
	return io.ReadAll(rc)
}

// verifyMSIX opens a built package and holds it to what the Store should get: this identity
// and version for x64, an `Application` running `Cmdr.exe`, that exe unstamped (its updater
// off), the Explorer handler declared and loadable, the logos and the bundle's resources present,
// and no registry hive.
func verifyMSIX(path string, id identity, version string) error {
	zr, err := zip.OpenReader(path)
	if err != nil {
		return fmt.Errorf("%s isn't an MSIX package: %w", path, err)
	}
	defer func() { _ = zr.Close() }()
	pkg := msixPackage{path: path, files: map[string]*zip.File{}}
	for _, f := range zr.File {
		name := strings.ReplaceAll(f.Name, "\\", "/")
		pkg.files[strings.ToLower(name)] = f
		if slices.Contains(registryHives, strings.ToLower(filepath.Base(name))) {
			return fmt.Errorf("%s ships %s, registry keys a packaged app's merged view would mix into admins' policies", path, name)
		}
	}
	raw, err := pkg.read("AppxManifest.xml")
	if err != nil {
		return err
	}
	problems, err := manifestProblems(raw, id, version)
	if err != nil {
		return fmt.Errorf("%s's AppxManifest.xml: %w", path, err)
	}
	problems = append(problems, contentProblems(pkg)...)
	if len(problems) > 0 {
		return fmt.Errorf("%s isn't the Store package of Cmdr %s:\n  - %s", path, version, strings.Join(problems, "\n  - "))
	}
	fmt.Printf("%s: Cmdr %s for x64 as %s, updater off, Explorer handler in, no registry keys\n", filepath.Base(path), version, id.Name)
	return nil
}

// manifestProblems checks the packed `AppxManifest.xml`: identity, version, architecture, the one
// application, and no `Policies` registry path.
func manifestProblems(raw []byte, id identity, version string) ([]string, error) {
	var m appxManifest
	if err := xml.Unmarshal(raw, &m); err != nil {
		return nil, err
	}
	var problems []string
	if m.Identity.Name != id.Name || m.Identity.Publisher != id.Publisher {
		problems = append(problems, fmt.Sprintf("its identity is %q by %q, want %q by %q", m.Identity.Name, m.Identity.Publisher, id.Name, id.Publisher))
	}
	if m.Identity.Version != version {
		problems = append(problems, fmt.Sprintf("its version is %q, want %q", m.Identity.Version, version))
	}
	if m.Identity.ProcessorArchitecture != "x64" {
		problems = append(problems, fmt.Sprintf("its architecture is %q, want x64", m.Identity.ProcessorArchitecture))
	}
	if len(m.Applications.Application) != 1 || m.Applications.Application[0].Executable != exeName {
		problems = append(problems, "it should hold one application, running "+exeName)
	}
	problems = append(problems, handlerDeclarationProblems(m)...)
	problems = append(problems, linkClaimProblems(m, id)...)
	if strings.Contains(string(raw), `\Policies\`) {
		problems = append(problems, "its manifest names a Policies registry path")
	}
	return problems, nil
}

// handlerDeclarationProblems checks the Explorer menu's two halves against each other: one class, in
// the handler DLL, behind the item on each of `handlerKinds`. Windows registers a mismatch without a
// word and shows nothing.
func handlerDeclarationProblems(m appxManifest) []string {
	var classes, items, kinds []string
	var problems []string
	for _, app := range m.Applications.Application {
		for _, extension := range app.Extensions.Extension {
			for _, class := range extension.Classes {
				classes = append(classes, class.ID)
				if class.Path != handlerDLL {
					problems = append(problems, fmt.Sprintf("its COM class is in %q, want %s", class.Path, handlerDLL))
				}
			}
			for _, menu := range extension.Menus {
				for _, verb := range menu.Verbs {
					kinds = append(kinds, menu.Type)
					items = append(items, verb.Clsid)
				}
			}
		}
	}
	if len(classes) != 1 || len(items) == 0 {
		return append(problems, fmt.Sprintf("it declares %d COM classes and %d Explorer menu items, want one class behind each item", len(classes), len(items)))
	}
	for _, kind := range handlerKinds {
		if !slices.Contains(kinds, kind) {
			problems = append(problems, `it has no "Open in Cmdr" on `+kind)
		}
	}
	for _, item := range items {
		if item != classes[0] {
			problems = append(problems, fmt.Sprintf("an Explorer menu item names the class %s, but the package declares %s", item, classes[0]))
		}
	}
	return problems
}

// linkClaimProblems holds the package to its identity's claim: exactly the link scheme, handed over
// as `linkParameters`, or no scheme at all.
func linkClaimProblems(m appxManifest, id identity) []string {
	var claims []string
	for _, app := range m.Applications.Application {
		for _, extension := range app.Extensions.Extension {
			for _, protocol := range extension.Protocols {
				claims = append(claims, protocol.Name+" "+protocol.Parameters)
			}
		}
	}
	var want []string
	if id.ClaimsLinks {
		want = []string{linkScheme + " " + linkParameters}
	}
	if !slices.Equal(claims, want) {
		return []string{fmt.Sprintf("it claims the URL schemes %q, want %q for this identity", claims, want)}
	}
	return nil
}

// handlerProblems checks the packed handler DLL: x64, answering COM, and needing no library Windows
// doesn't have.
func handlerProblems(raw []byte) []string {
	file, err := pe.NewFile(bytes.NewReader(raw))
	if err != nil {
		return []string{fmt.Sprintf("its %s isn't a Windows DLL: %v", handlerDLL, err)}
	}
	defer func() { _ = file.Close() }()
	if file.Machine != pe.IMAGE_FILE_MACHINE_AMD64 {
		return []string{handlerDLL + " isn't built for x64"}
	}
	if file.Characteristics&pe.IMAGE_FILE_DLL == 0 {
		return []string{handlerDLL + " isn't a DLL"}
	}
	exports, err := exportedNames(file)
	if err != nil {
		return []string{fmt.Sprintf("%s's exports: %v", handlerDLL, err)}
	}
	for _, name := range handlerExports {
		if !slices.Contains(exports, name) {
			return []string{fmt.Sprintf("%s exports no %s, so COM can't use it", handlerDLL, name)}
		}
	}
	symbols, err := file.ImportedSymbols()
	if err != nil {
		return []string{fmt.Sprintf("%s's imports: %v", handlerDLL, err)}
	}
	return runtimeImportProblems(symbols)
}

// exportedNames reads a 64-bit PE image's export table, which `debug/pe` doesn't.
func exportedNames(file *pe.File) ([]string, error) {
	optional, ok := file.OptionalHeader.(*pe.OptionalHeader64)
	if !ok {
		return nil, errors.New("not a 64-bit image")
	}
	table := optional.DataDirectory[pe.IMAGE_DIRECTORY_ENTRY_EXPORT].VirtualAddress
	if table == 0 {
		return nil, nil
	}
	// The table, its name list, and the names all sit in one section.
	i := slices.IndexFunc(file.Sections, func(s *pe.Section) bool {
		return table >= s.VirtualAddress && table-s.VirtualAddress < s.VirtualSize
	})
	if i < 0 {
		return nil, errors.New("the table is outside every section")
	}
	section := file.Sections[i]
	data, err := section.Data()
	if err != nil {
		return nil, err
	}
	at := func(rva uint32) ([]byte, error) {
		if rva < section.VirtualAddress || uint64(rva-section.VirtualAddress) >= uint64(len(data)) {
			return nil, fmt.Errorf("address %#x is outside the table's section", rva)
		}
		return data[rva-section.VirtualAddress:], nil
	}
	word := func(rva uint32) (uint32, error) {
		raw, err := at(rva)
		if err != nil || len(raw) < 4 {
			return 0, errors.Join(err, errors.New("the table is cut short"))
		}
		return binary.LittleEndian.Uint32(raw), nil
	}
	// `NumberOfNames` and `AddressOfNames` of `IMAGE_EXPORT_DIRECTORY`.
	count, countErr := word(table + 24)
	list, listErr := word(table + 32)
	if err := errors.Join(countErr, listErr); err != nil {
		return nil, err
	}
	var names []string
	for n := range count {
		rva, err := word(list + 4*n)
		if err != nil {
			return nil, err
		}
		raw, err := at(rva)
		if err != nil {
			return nil, err
		}
		name, _, _ := bytes.Cut(raw, []byte{0})
		names = append(names, string(name))
	}
	return names, nil
}

// runtimeImportProblems refuses the C++ runtime's DLLs among a DLL's imports (`function:library`).
func runtimeImportProblems(symbols []string) []string {
	var problems []string
	for _, symbol := range symbols {
		_, library, _ := strings.Cut(strings.ToLower(symbol), ":")
		problem := fmt.Sprintf("%s needs %s, which a clean Windows doesn't have, so it wouldn't load: build it with crt-static", handlerDLL, library)
		if (strings.HasPrefix(library, "vcruntime") || strings.HasPrefix(library, "msvcp")) && !slices.Contains(problems, problem) {
			problems = append(problems, problem)
		}
	}
	return problems
}

// contentProblems checks the packed files: the exe unstamped, the Explorer handler, the logos, the
// resources, and the third-party notices.
func contentProblems(pkg msixPackage) []string {
	var problems []string
	if exe, err := pkg.read(exeName); err != nil {
		problems = append(problems, err.Error())
	} else if err := checkUnstamped(exe, exeName); err != nil {
		problems = append(problems, err.Error())
	}
	if handler, err := pkg.read(handlerDLL); err != nil {
		problems = append(problems, err.Error())
	} else {
		problems = append(problems, handlerProblems(handler)...)
	}
	for _, logo := range logos {
		if _, ok := pkg.files[strings.ToLower("Assets/"+logo)]; !ok {
			problems = append(problems, "it has no Assets/"+logo)
		}
	}
	if _, ok := pkg.files["package.appxmanifest"]; ok {
		problems = append(problems, "it carries the manifest template as Package.appxmanifest, beside the real AppxManifest.xml")
	}
	if !slices.ContainsFunc(slices.Collect(maps.Keys(pkg.files)), func(n string) bool { return strings.HasPrefix(n, "resources/") }) {
		problems = append(problems, "it has none of the bundle's resources/")
	}
	if notices, err := pkg.read(noticesName); err != nil || len(notices) == 0 {
		problems = append(problems, "it ships no "+noticesName+", which the licenses of what's inside ask for")
	}
	return problems
}

func copyFile(src, dst string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer func() { _ = in.Close() }()
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.Create(dst)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		_ = out.Close()
		return err
	}
	return out.Close()
}
