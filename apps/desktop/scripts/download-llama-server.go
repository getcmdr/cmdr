// Prepare llama-server binary and shared libraries for bundling.
//
// Downloads the llama.cpp release tarball, extracts only the files needed at
// runtime (llama-server binary + dylibs), and places them in src-tauri/resources/ai/:
// each dylib once, as a real file, under the one name the loader asks for (see
// placeUnderLoadedNames).
//
// Usage: go run scripts/download-llama-server.go
//
// Signing is its own subcommand, which the release workflow's signing job runs
// after the compile, so no build-time code shares a step with the identity:
//
//	APPLE_SIGNING_IDENTITY=... go run scripts/download-llama-server.go sign
//
// It codesigns each prepared binary with hardened runtime + secure timestamp so
// Apple notarization passes.
//
// Each release also publishes the signed files as an archive of their own, which a later Cmdr
// downloads in place of carrying them (`docs/guides/releasing.md` § The local AI runtime):
//
//	go run scripts/download-llama-server.go package <archive.tar.gz>
//	go run scripts/download-llama-server.go pin <url>
//
// `package` runs in the signing job. `pin` runs by hand once the release is out: it checks the
// published archive and writes it into the app as the only runtime it will download.
//
// The script is idempotent: it skips work if the marker file matches the
// expected version and layout.
//
// On non-macOS platforms (e.g., Linux CI), creates an empty placeholder file
// since the AI feature is macOS-only.

package main

import (
	"archive/tar"
	"compress/gzip"
	"crypto/sha256"
	"debug/macho"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"
)

// Version is the llama.cpp release version.
// Check for new versions at: https://github.com/ggml-org/llama.cpp/releases
// A bump fails `pnpm check third-party-notices` until its credits are re-read against the new
// release: `scripts/check/checks/DETAILS.md` § Vendored credits.
const Version = "b7815"

// ExpectedSHA256 checksum of the upstream release archive.
// To compute for a new version:
//
//	curl -L "<url>" | shasum -a 256
const ExpectedSHA256 = "244d0d961821fa40dc1a621e292d38129698ed03cab4eac2518512fabce427e7"

// DownloadURL constructed from the version.
var DownloadURL = fmt.Sprintf(
	"https://github.com/ggml-org/llama.cpp/releases/download/%s/llama-%s-bin-macos-arm64.tar.gz",
	Version, Version,
)

// Marker is what a prepared DestDir's MarkerFile holds: the release plus how its files are laid out.
// Change the suffix when the layout changes, so a copy from before gets prepared again.
const Marker = Version + " one-name-per-library"

// ServerBinary is the executable everything else here is loaded by.
const ServerBinary = "llama-server"

// DestDir is the directory where extracted files are placed, relative to apps/desktop.
const DestDir = "src-tauri/resources/ai"

// PlaceholderFile is the single file created on non-macOS for Tauri resource bundling.
const PlaceholderFile = "src-tauri/resources/ai/llama-server"

// MarkerFile holds Marker once DestDir is fully prepared, enabling idempotency.
const MarkerFile = "src-tauri/resources/ai/.version"

func main() {
	if len(os.Args) > 1 {
		if err := runSubcommand(os.Args[1:]); err != nil {
			fail(os.Args[1], err)
		}
		return
	}

	// On non-macOS platforms, create a placeholder file for CI builds.
	// The AI feature is macOS-only, but Tauri requires the resource to exist.
	if runtime.GOOS != "darwin" {
		if err := createPlaceholder(PlaceholderFile); err != nil {
			fail("create placeholder", err)
		}
		return
	}

	// Check if already extracted for this version. A DestDir that is itself a
	// symlink is the retired share-by-symlink worktree scheme: its marker
	// resolves THROUGH the link into the main clone, so it "matches" — but the
	// link dangles inside the Linux-E2E Docker bind-mount (the container can't
	// see the host's main clone), breaking the in-container build. Fall through
	// so the clone path below replaces it with a self-contained copy.
	if isPrepared(MarkerFile) && !isSymlink(DestDir) {
		fmt.Printf("llama-server %s already prepared, skipping\n", Version)
		return
	}

	// In a linked worktree, clone the main clone's populated resources/ai/
	// (APFS clonefile: instant, no extra space) instead of downloading 30 MB.
	// Falls through to the download path if we're in the main clone or the main
	// clone has a stale/missing version.
	if tryCloneFromMainClone() {
		return
	}

	if err := prepareForDarwin(); err != nil {
		fail("prepare llama-server", err)
	}
}

func runSubcommand(args []string) error {
	switch {
	case args[0] == "sign" && len(args) == 1:
		return signPrepared()
	case args[0] == "package" && len(args) == 2:
		return packagePrepared(args[1])
	case args[0] == "pin" && len(args) == 2:
		return pinPublished(args[1])
	}
	return fmt.Errorf("unknown arguments %q; the subcommands are `sign`, `package <archive>`, and `pin <url>`", args)
}

func fail(stage string, err error) {
	_, _ = fmt.Fprintf(os.Stderr, "Error: %s: %v\n", stage, err)
	os.Exit(1)
}

// prepareForDarwin runs the full macOS pipeline: download → verify → extract →
// name → write the version marker. Each step returns a wrapped
// error so main() handles exit codes in one place.
func prepareForDarwin() error {
	tmpPath, cleanup, err := makeTempArchive()
	if err != nil {
		return err
	}
	defer cleanup()

	fmt.Printf("Downloading llama-server %s...\n", Version)
	fmt.Printf("URL: %s\n", DownloadURL)
	if err := downloadFile(DownloadURL, tmpPath); err != nil {
		return fmt.Errorf("download: %w", err)
	}

	if err := verifyChecksum(tmpPath, ExpectedSHA256); err != nil {
		return err
	}
	fmt.Println("Download verified")

	if err := resetDir(DestDir); err != nil {
		return err
	}

	extracted, links, err := extractNeededFiles(tmpPath, DestDir)
	if err != nil {
		return fmt.Errorf("extract: %w", err)
	}
	if err := placeUnderLoadedNames(DestDir, extracted, links); err != nil {
		return fmt.Errorf("name the libraries: %w", err)
	}
	fmt.Printf("Extracted %d files\n", len(extracted))

	if err := os.WriteFile(MarkerFile, []byte(Marker), 0o644); err != nil {
		return fmt.Errorf("write version marker: %w", err)
	}
	fmt.Println("llama-server prepared")
	return nil
}

// makeTempArchive creates a temp file path for the upstream tarball and returns
// a cleanup func that removes it. The file is closed before returning so the
// downloader can open it for writing.
func makeTempArchive() (string, func(), error) {
	tmpFile, err := os.CreateTemp("", "llama-server-*.tar.gz")
	if err != nil {
		return "", nil, fmt.Errorf("create temp file: %w", err)
	}
	tmpPath := tmpFile.Name()
	_ = tmpFile.Close()
	return tmpPath, func() { _ = os.Remove(tmpPath) }, nil
}

// verifyChecksum re-hashes the downloaded archive and bails on a mismatch.
func verifyChecksum(archivePath, expected string) error {
	actual, err := computeSHA256(archivePath)
	if err != nil {
		return fmt.Errorf("compute checksum: %w", err)
	}
	if actual != expected {
		return fmt.Errorf("checksum mismatch: expected %s, got %s", expected, actual)
	}
	return nil
}

// resetDir wipes and recreates dir so every version change starts from a clean slate.
func resetDir(dir string) error {
	if err := os.RemoveAll(dir); err != nil {
		return fmt.Errorf("clean destination: %w", err)
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return fmt.Errorf("create destination: %w", err)
	}
	return nil
}

// signPrepared codesigns the binaries an earlier run prepared in DestDir with
// APPLE_SIGNING_IDENTITY. It refuses anything but a complete copy of the
// expected version, so it can't sign a stale set that notarization then rejects.
func signPrepared() error {
	if runtime.GOOS != "darwin" {
		return fmt.Errorf("signing is macOS-only")
	}
	identity := os.Getenv("APPLE_SIGNING_IDENTITY")
	if identity == "" {
		return fmt.Errorf("APPLE_SIGNING_IDENTITY is not set")
	}
	names, err := preparedFiles()
	if err != nil {
		return err
	}
	var paths []string
	for _, name := range names {
		paths = append(paths, filepath.Join(DestDir, name))
	}
	return signAll(paths, identity)
}

// preparedFiles lists the runtime's files in DestDir by name, sorted. It refuses anything but a
// complete copy of the expected version.
func preparedFiles() ([]string, error) {
	if !isPrepared(MarkerFile) || isSymlink(DestDir) {
		return nil, fmt.Errorf("%s doesn't hold llama-server %s; run this script without arguments first", DestDir, Version)
	}
	entries, err := os.ReadDir(DestDir)
	if err != nil {
		return nil, fmt.Errorf("list %s: %w", DestDir, err)
	}
	var names []string
	for _, entry := range entries {
		if entry.Type().IsRegular() && isRuntimeFile(entry.Name()) {
			names = append(names, entry.Name())
		}
	}
	if !slices.Contains(names, ServerBinary) {
		return nil, fmt.Errorf("%s holds no %s", DestDir, ServerBinary)
	}
	return names, nil
}

// TeamRequirement is what every published runtime file must satisfy: our Developer ID, like
// `RUNTIME_FILE_REQUIREMENT` in `crates/cmdr-update-trust/src/code_signature.rs`.
const TeamRequirement = `anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6]` +
	` and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "83H6YAQMNP"`

// packagePrepared writes the signed files in DestDir as the archive the app downloads, refusing any
// that our Developer ID didn't sign: an unsigned one would be pinned and then run nowhere.
func packagePrepared(archivePath string) error {
	names, err := preparedFiles()
	if err != nil {
		return err
	}
	for _, name := range names {
		if err := verifyTeamSignature(filepath.Join(DestDir, name)); err != nil {
			return err
		}
	}
	out, err := os.Create(archivePath)
	if err != nil {
		return err
	}
	defer func() { _ = out.Close() }()
	if err := writeRuntimeArchive(out, DestDir, names); err != nil {
		return fmt.Errorf("write %s: %w", archivePath, err)
	}
	return out.Close()
}

// verifyTeamSignature requires an intact signature from our Developer ID with the hardened runtime,
// which is what makes macOS refuse to load anyone else's library into llama-server.
func verifyTeamSignature(path string) error {
	if out, err := exec.Command("codesign", "--verify", "--strict", "-R="+TeamRequirement, path).CombinedOutput(); err != nil {
		return fmt.Errorf("%s isn't signed by our Developer ID: %w: %s", path, err, out)
	}
	hardened, err := hasHardenedRuntime(path)
	if err != nil {
		return err
	}
	if !hardened {
		return fmt.Errorf("%s is signed without the hardened runtime", path)
	}
	return nil
}

// hasHardenedRuntime reads the signature's flags from `codesign -d`'s `CodeDirectory` line.
func hasHardenedRuntime(path string) (bool, error) {
	cmd := exec.Command("codesign", "-d", "--verbose=2", path)
	cmd.Env = append(os.Environ(), "LC_ALL=C")
	out, err := cmd.CombinedOutput()
	if err != nil {
		return false, fmt.Errorf("read the signature of %s: %w: %s", path, err, out)
	}
	return signatureFlagsHardened(string(out)), nil
}

// signatureFlagsHardened finds `CS_RUNTIME` (0x10000) in the `flags=0x…` field.
func signatureFlagsHardened(description string) bool {
	_, rest, found := strings.Cut(description, " flags=0x")
	if !found {
		return false
	}
	var flags uint64
	if _, err := fmt.Sscanf(rest, "%x", &flags); err != nil {
		return false
	}
	return flags&0x10000 != 0
}

// writeRuntimeArchive writes the named files of dir as a flat `.tar.gz`. The same files always give
// the same bytes: no times, owners, or folder entries.
func writeRuntimeArchive(w io.Writer, dir string, names []string) error {
	gz, err := gzip.NewWriterLevel(w, gzip.BestCompression)
	if err != nil {
		return err
	}
	tw := tar.NewWriter(gz)
	for _, name := range names {
		content, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			return err
		}
		header := &tar.Header{Typeflag: tar.TypeReg, Name: name, Mode: 0o755, Size: int64(len(content)), Format: tar.FormatUSTAR}
		if err := tw.WriteHeader(header); err != nil {
			return err
		}
		if _, err := tw.Write(content); err != nil {
			return err
		}
	}
	if err := tw.Close(); err != nil {
		return err
	}
	return gz.Close()
}

// PinFile is the app's pin, compiled in by `src/ai/runtime_pin.rs`. It holds `null` while the app
// carries the runtime itself.
const PinFile = "src-tauri/llama-runtime.json"

// TauriConfig lists what the app carries.
const TauriConfig = "src-tauri/tauri.conf.json"

// BundledResource is TauriConfig's line that carries the runtime in the app.
const BundledResource = "      \"resources/ai/*\": \"resources/ai/\",\n"

// MirrorHost is the only host the app takes a runtime from.
const MirrorHost = "https://download.getcmdr.com/"

// runtimePin mirrors `PinnedRuntime` in `src/ai/runtime_pin.rs`.
type runtimePin struct {
	Release   string       `json:"release"`
	URL       string       `json:"url"`
	SizeBytes int64        `json:"sizeBytes"`
	SHA256    string       `json:"sha256"`
	Files     []pinnedFile `json:"files"`
}

type pinnedFile struct {
	Name      string `json:"name"`
	SizeBytes int64  `json:"sizeBytes"`
	SHA256    string `json:"sha256"`
}

// pinPublished makes the archive at url the app's only runtime, and stops the app carrying one. It
// trusts GitHub's digest of the release asset and the signatures, never the mirror: a mirror alone could
// serve an older runtime of ours.
func pinPublished(url string) error {
	if runtime.GOOS != "darwin" {
		return fmt.Errorf("checking the signatures needs macOS")
	}
	if !strings.HasPrefix(url, MirrorHost) {
		return fmt.Errorf("the app only takes a runtime from %s", MirrorHost)
	}
	dir, err := os.MkdirTemp("", "llama-runtime-pin-*")
	if err != nil {
		return err
	}
	defer func() { _ = os.RemoveAll(dir) }()
	archivePath := filepath.Join(dir, "runtime.tar.gz")
	if err := downloadFile(url, archivePath); err != nil {
		return fmt.Errorf("download: %w", err)
	}
	unpacked := filepath.Join(dir, "unpacked")
	if err := os.Mkdir(unpacked, 0o755); err != nil {
		return err
	}
	pin, err := describeArchive(archivePath, unpacked)
	if err != nil {
		return err
	}
	published, err := githubDigest(strings.TrimPrefix(url, MirrorHost))
	if err != nil {
		return err
	}
	if pin.SHA256 != published {
		return fmt.Errorf("the mirror serves SHA-256 %s, but the release's asset is %s", pin.SHA256, published)
	}
	pin.Release, pin.URL = Version, url
	for _, file := range pin.Files {
		if err := verifyTeamSignature(filepath.Join(unpacked, file.Name)); err != nil {
			return err
		}
	}
	if err := writePin(pin, PinFile, TauriConfig); err != nil {
		return err
	}
	fmt.Printf("Pinned %s (%d files, %d bytes)\n", url, len(pin.Files), pin.SizeBytes)
	return nil
}

// githubDigest answers GitHub's SHA-256 of a mirrored release asset, named `v<version>/<file>`.
func githubDigest(key string) (string, error) {
	tag, name, ok := strings.Cut(key, "/")
	if !ok || strings.Contains(name, "/") {
		return "", fmt.Errorf("%q isn't a mirrored release asset (`v<version>/<file>`)", key)
	}
	out, err := exec.Command("gh", "release", "view", tag, "-R", "getcmdr/cmdr", "--json", "assets").Output()
	if err != nil {
		return "", fmt.Errorf("read release %s: %w", tag, err)
	}
	return assetDigest(out, name)
}

// assetDigest finds name's SHA-256 in `gh release view --json assets`.
func assetDigest(release []byte, name string) (string, error) {
	var parsed struct {
		Assets []struct {
			Name   string `json:"name"`
			Digest string `json:"digest"`
		} `json:"assets"`
	}
	if err := json.Unmarshal(release, &parsed); err != nil {
		return "", err
	}
	for _, asset := range parsed.Assets {
		if digest, ok := strings.CutPrefix(asset.Digest, "sha256:"); ok && asset.Name == name {
			return digest, nil
		}
	}
	return "", fmt.Errorf("the release has no %s with a SHA-256", name)
}

// describeArchive unpacks a runtime archive into dir and measures it. It holds the archive to what
// the app accepts: runtime files only, flat, each once.
func describeArchive(archivePath, dir string) (runtimePin, error) {
	info, err := os.Stat(archivePath)
	if err != nil {
		return runtimePin{}, err
	}
	pin := runtimePin{SizeBytes: info.Size()}
	if pin.SHA256, err = computeSHA256(archivePath); err != nil {
		return runtimePin{}, err
	}
	f, err := os.Open(archivePath)
	if err != nil {
		return runtimePin{}, err
	}
	defer func() { _ = f.Close() }()
	gz, err := gzip.NewReader(f)
	if err != nil {
		return runtimePin{}, err
	}
	tr := tar.NewReader(gz)
	seen := map[string]bool{}
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return runtimePin{}, err
		}
		if hdr.Typeflag != tar.TypeReg || filepath.Base(hdr.Name) != hdr.Name || !isRuntimeFile(hdr.Name) || seen[hdr.Name] {
			return runtimePin{}, fmt.Errorf("the archive holds %q, which isn't a runtime file the app would take", hdr.Name)
		}
		seen[hdr.Name] = true
		path := filepath.Join(dir, hdr.Name)
		if err := writeFile(path, tr, 0o755); err != nil {
			return runtimePin{}, err
		}
		sum, err := computeSHA256(path)
		if err != nil {
			return runtimePin{}, err
		}
		pin.Files = append(pin.Files, pinnedFile{Name: hdr.Name, SizeBytes: hdr.Size, SHA256: sum})
	}
	if !seen[ServerBinary] {
		return runtimePin{}, fmt.Errorf("the archive holds no %s", ServerBinary)
	}
	return pin, nil
}

// writePin writes the pin, then takes the runtime out of the app's resources. A later pin finds it
// gone already. `runtime_pin_test.rs` refuses an app with both or neither.
func writePin(pin runtimePin, pinFile, tauriConfig string) error {
	body, err := json.MarshalIndent(pin, "", "  ")
	if err != nil {
		return err
	}
	if err := os.WriteFile(pinFile, append(body, '\n'), 0o644); err != nil {
		return err
	}
	config, err := os.ReadFile(tauriConfig)
	if err != nil {
		return err
	}
	without := strings.Replace(string(config), BundledResource, "", 1)
	return os.WriteFile(tauriConfig, []byte(without), 0o644)
}

// isRuntimeFile reports whether an archive entry is one the app needs at runtime.
func isRuntimeFile(name string) bool {
	return name == ServerBinary || strings.HasSuffix(name, ".dylib")
}

// signAll codesigns each binary with the given identity.
func signAll(paths []string, identity string) error {
	fmt.Printf("Signing %d files with identity %q...\n", len(paths), identity)
	for _, path := range paths {
		if err := codesign(path, identity); err != nil {
			return fmt.Errorf("sign %s: %w", path, err)
		}
	}
	fmt.Println("All files signed")
	return nil
}

// extractNeededFiles extracts only the llama-server binary and .dylib files from
// the tarball into destDir. Returns the names of the extracted files, and the
// archive's symlinks (link name -> target name), which it doesn't create.
func extractNeededFiles(archivePath, destDir string) ([]string, map[string]string, error) {
	f, err := os.Open(archivePath)
	if err != nil {
		return nil, nil, fmt.Errorf("open archive: %w", err)
	}
	defer func() { _ = f.Close() }()

	gz, err := gzip.NewReader(f)
	if err != nil {
		return nil, nil, fmt.Errorf("gzip reader: %w", err)
	}
	defer func() { _ = gz.Close() }()

	tr := tar.NewReader(gz)
	var extracted []string
	links := make(map[string]string)

	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return nil, nil, fmt.Errorf("read tar entry: %w", err)
		}

		name := filepath.Base(hdr.Name)
		if name == "" || name == "." {
			continue
		}

		if !isRuntimeFile(name) {
			continue
		}

		destPath := filepath.Join(destDir, name)

		switch hdr.Typeflag {
		case tar.TypeReg:
			if err := writeFile(destPath, tr, os.FileMode(hdr.Mode)); err != nil {
				return nil, nil, fmt.Errorf("extract %s: %w", name, err)
			}
			extracted = append(extracted, name)

		case tar.TypeSymlink:
			links[name] = filepath.Base(hdr.Linkname)
		}
	}

	return extracted, links, nil
}

// placeUnderLoadedNames renames each extracted library to the one name the loader asks for.
//
// Upstream ships every library as one real file (`libllama.0.0.7815.dylib`) plus two symlinks
// (`libllama.0.dylib`, `libllama.dylib`), and only the middle name is ever loaded. Tauri's bundler
// copies symlinks as files, so shipping all three put each library in the app three times (11 MB).
func placeUnderLoadedNames(dir string, files []string, links map[string]string) error {
	loads := make(map[string][]string)
	for _, file := range files {
		names, err := rpathLibraries(filepath.Join(dir, file))
		if err != nil {
			return fmt.Errorf("read what %s loads: %w", file, err)
		}
		loads[file] = names
	}
	loadedNames, err := planLoadedNames(loads, links)
	if err != nil {
		return err
	}
	for file, name := range loadedNames {
		if err := os.Rename(filepath.Join(dir, file), filepath.Join(dir, name)); err != nil {
			return err
		}
	}
	return nil
}

// rpathLibraries lists the libraries a Mach-O file loads from beside itself, by file name.
func rpathLibraries(path string) ([]string, error) {
	f, err := macho.Open(path)
	if err != nil {
		return nil, err
	}
	defer func() { _ = f.Close() }()
	imported, err := f.ImportedLibraries()
	if err != nil {
		return nil, err
	}
	var names []string
	for _, library := range imported {
		if name, ok := strings.CutPrefix(library, "@rpath/"); ok {
			names = append(names, name)
		}
	}
	return names, nil
}

// planLoadedNames maps each library file to the name llama-server and its libraries load it by.
//
// `loads` holds what each real file loads, `links` the archive's symlinks. It fails unless every
// library has exactly one such name: with two it would ship twice, and with none nothing links it.
// The second is what a release with backends opened at run time (`GGML_BACKEND_DL`) would look
// like, and quietly dropping those would leave the server without Metal.
func planLoadedNames(loads map[string][]string, links map[string]string) (map[string]string, error) {
	if _, ok := loads[ServerBinary]; !ok {
		return nil, fmt.Errorf("the archive holds no %s", ServerBinary)
	}
	loadedNames := make(map[string]string)
	seen := make(map[string]bool)
	queue := []string{ServerBinary}
	for len(queue) > 0 {
		loader := queue[0]
		queue = queue[1:]
		for _, name := range loads[loader] {
			if seen[name] {
				continue
			}
			seen[name] = true
			file := name
			for range len(links) {
				target, isLink := links[file]
				if !isLink {
					break
				}
				file = target
			}
			if _, ok := loads[file]; !ok {
				return nil, fmt.Errorf("%s loads %s, which the archive doesn't hold", loader, name)
			}
			if other, taken := loadedNames[file]; taken {
				return nil, fmt.Errorf("%s is loaded as both %s and %s, so it would ship twice", file, other, name)
			}
			loadedNames[file] = name
			queue = append(queue, file)
		}
	}
	for file := range loads {
		if file != ServerBinary && loadedNames[file] == "" {
			return nil, fmt.Errorf("nothing links %s: find out whether llama-server opens it at run time, and under which name, before shipping or dropping it", file)
		}
	}
	return loadedNames, nil
}

func writeFile(path string, r io.Reader, mode os.FileMode) error {
	// Ensure at least user-executable for binaries
	if mode == 0 {
		mode = 0o644
	}
	mode |= 0o755 // Make executable

	out, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, mode)
	if err != nil {
		return err
	}
	defer func() { _ = out.Close() }()

	_, err = io.Copy(out, r)
	return err
}

// codesign signs a binary with the given identity, hardened runtime, and secure timestamp.
func codesign(path, identity string) error {
	args := []string{
		"--force",
		"--options", "runtime",
		"--timestamp",
		"--sign", identity,
	}
	// In CI the identity lives in a dedicated keychain (see the "Set up llama-server
	// signing keychain" step in release-pipeline.yml). Target it explicitly so identity
	// resolution can't be ambiguous and doesn't depend on the runner session's
	// login-keychain access (codesign fails with errSecInternalComponent when the
	// runner's launchd security session tries to use the login keychain's private key).
	// The keychain must ALSO be in the search list; --keychain alone isn't enough
	// (verified on the runner), which is why release-pipeline.yml adds it there too.
	if keychain := os.Getenv("LLAMA_SIGN_KEYCHAIN"); keychain != "" {
		args = append(args, "--keychain", keychain)
	}
	args = append(args, path)
	cmd := exec.Command("codesign", args...)
	output, err := cmd.CombinedOutput()
	if err != nil {
		return fmt.Errorf("%w: %s", err, string(output))
	}
	return nil
}

// tryCloneFromMainClone copies the main clone's populated resources/ai/ into
// DestDir when:
//   - we're inside a linked git worktree (not the main clone itself), and
//   - the main clone already has the target version prepared.
//
// The copy uses APFS clonefile (`cp -c`): instant and space-free on the same
// volume, with a plain copy fallback elsewhere. A copy (not a symlink) keeps
// the worktree self-contained — the Linux-E2E Docker container bind-mounts only
// the worktree, so a symlink into the main clone dangles there and breaks the
// in-container tauri build.
//
// Returns true on success. Returns false (without erroring) if we're outside a
// git repo, in the main clone, or the main clone's version doesn't match. The
// caller then falls back to downloading.
func tryCloneFromMainClone() bool {
	currentRoot, err := gitRevParse("--show-toplevel")
	if err != nil {
		return false
	}
	commonDir, err := gitRevParse("--git-common-dir")
	if err != nil {
		return false
	}
	if !filepath.IsAbs(commonDir) {
		commonDir = filepath.Join(currentRoot, commonDir)
	}
	mainRoot := filepath.Dir(commonDir)

	if mainRoot == currentRoot {
		return false
	}

	srcDir := filepath.Join(mainRoot, "apps", "desktop", DestDir)
	srcMarker := filepath.Join(srcDir, ".version")
	if !isPrepared(srcMarker) {
		return false
	}

	// Replace any existing DestDir (empty dir from a prior trap, stale files,
	// or a symlink from the retired share-by-symlink scheme). os.RemoveAll on a
	// symlink removes the link only, not the target: safe for the main clone.
	if err := os.RemoveAll(DestDir); err != nil {
		_, _ = fmt.Fprintf(os.Stderr, "Warning: could not clear %s: %v\n", DestDir, err)
		return false
	}
	if err := os.MkdirAll(filepath.Dir(DestDir), 0o755); err != nil {
		_, _ = fmt.Fprintf(os.Stderr, "Warning: could not create parent dir: %v\n", err)
		return false
	}
	// -c requests clonefile and fails cleanly when unsupported (for example a
	// worktree on a different volume), so retry as a plain copy.
	if err := exec.Command("cp", "-c", "-R", srcDir, DestDir).Run(); err != nil {
		if err := exec.Command("cp", "-R", srcDir, DestDir).Run(); err != nil {
			_, _ = fmt.Fprintf(os.Stderr, "Warning: could not copy from main clone: %v\n", err)
			return false
		}
	}
	fmt.Printf("Cloned %s from %s (version %s, APFS clonefile)\n", DestDir, srcDir, Version)
	return true
}

// isSymlink reports whether path itself is a symlink (without following it).
func isSymlink(path string) bool {
	info, err := os.Lstat(path)
	if err != nil || info == nil {
		return false
	}
	return info.Mode()&os.ModeSymlink != 0
}

func gitRevParse(arg string) (string, error) {
	out, err := exec.Command("git", "rev-parse", arg).Output()
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(string(out)), nil
}

// isPrepared reports whether the marker names this release in this layout.
func isPrepared(markerPath string) bool {
	data, err := os.ReadFile(markerPath)
	if err != nil {
		return false
	}
	return strings.TrimSpace(string(data)) == Marker
}

func createPlaceholder(path string) error {
	if _, err := os.Stat(path); err == nil {
		fmt.Printf("Placeholder %s already exists, skipping\n", path)
		return nil
	}

	// Legacy worktree-in-Docker heal: the retired share-by-symlink scheme left
	// `resources/ai` as a symlink into the main clone's populated dir. Inside
	// Docker that target is a host path the container can't see, so the
	// symlink dangles and the MkdirAll below fails with "file exists". Detect
	// and clean up so the placeholder write lands in a real directory. (New
	// worktrees get a self-contained clonefile copy and never hit this.)
	dir := filepath.Dir(path)
	if info, lerr := os.Lstat(dir); lerr == nil && info.Mode()&os.ModeSymlink != 0 {
		if _, serr := os.Stat(dir); serr != nil {
			if err := os.Remove(dir); err != nil {
				return fmt.Errorf("remove dangling worktree symlink at %s: %w", dir, err)
			}
		}
	}

	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return fmt.Errorf("create directory: %w", err)
	}

	f, err := os.Create(path)
	if err != nil {
		return fmt.Errorf("create file: %w", err)
	}
	if err := f.Close(); err != nil {
		return fmt.Errorf("close file: %w", err)
	}

	// Dated in the past, file and folder, because `build.rs` calls this script and tauri-build has cargo watch
	// `resources/ai`: cargo reads a watched path written while the build script ran as changed since, so the next
	// cargo call in a fresh checkout recompiled the whole app crate (4 min on CI's Windows runner).
	old := time.Unix(1_000_000_000, 0)
	for _, written := range []string{path, dir} {
		if err := os.Chtimes(written, old, old); err != nil {
			return fmt.Errorf("date placeholder: %w", err)
		}
	}

	fmt.Printf("Created placeholder %s (non-macOS build)\n", path)
	return nil
}

func computeSHA256(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer func() { _ = f.Close() }()

	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

func downloadFile(url, destPath string) error {
	out, err := os.Create(destPath)
	if err != nil {
		return fmt.Errorf("create file: %w", err)
	}
	defer func() { _ = out.Close() }()

	resp, err := http.Get(url) //nolint:gosec // URL is a hardcoded constant, not user input
	if err != nil {
		return fmt.Errorf("http get: %w", err)
	}
	if resp == nil {
		return fmt.Errorf("http get: nil response")
	}
	defer func() { _ = resp.Body.Close() }()

	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("http status: %s", resp.Status)
	}

	if err := copyWithProgress(resp.Body, out, resp.ContentLength); err != nil {
		return err
	}

	return out.Close()
}

func copyWithProgress(src io.Reader, dst io.Writer, size int64) error {
	written := int64(0)
	lastPct := -10
	buf := make([]byte, 32*1024)

	for {
		n, err := src.Read(buf)
		if n > 0 {
			if _, writeErr := dst.Write(buf[:n]); writeErr != nil {
				return fmt.Errorf("write: %w", writeErr)
			}
			written += int64(n)
			if size > 0 {
				pct := int(float64(written) / float64(size) * 100)
				if pct >= lastPct+10 {
					fmt.Printf("  %d%% (%d / %d MB)\n", pct, written/(1024*1024), size/(1024*1024))
					lastPct = pct
				}
			}
		}
		if err == io.EOF {
			break
		}
		if err != nil {
			return fmt.Errorf("read: %w", err)
		}
	}
	return nil
}
