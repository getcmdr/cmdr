package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"
)

// The shape of a real release: a versioned file, and two symlinks to it per library.
var releaseLinks = map[string]string{
	"libllama.dylib":   "libllama.0.dylib",
	"libllama.0.dylib": "libllama.0.0.7815.dylib",
	"libggml.dylib":    "libggml.0.dylib",
	"libggml.0.dylib":  "libggml.0.9.5.dylib",
}

func TestEachLibraryShipsOnceUnderTheNameTheLoaderAsksFor(t *testing.T) {
	got, err := planLoadedNames(map[string][]string{
		"llama-server":            {"libllama.0.dylib"},
		"libllama.0.0.7815.dylib": {"libllama.0.dylib", "libggml.0.dylib"}, // A library may list itself.
		"libggml.0.9.5.dylib":     nil,
	}, releaseLinks)
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]string{
		"libllama.0.0.7815.dylib": "libllama.0.dylib",
		"libggml.0.9.5.dylib":     "libggml.0.dylib", // Loaded only by another library.
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got %v\nwant %v", got, want)
	}
}

func TestALayoutThatCannotShipEachLibraryOnceIsRefused(t *testing.T) {
	cases := map[string]map[string][]string{
		"loaded under two names": {
			"llama-server":            {"libllama.0.dylib", "libllama.dylib"},
			"libllama.0.0.7815.dylib": nil,
		},
		"a library nothing links, so maybe opened at run time": {
			"llama-server":            {"libllama.0.dylib"},
			"libllama.0.0.7815.dylib": nil,
			"libggml-metal.so.dylib":  nil,
		},
		"a loaded library the archive lacks": {
			"llama-server": {"libllama.0.dylib"},
		},
		"no server": {
			"libllama.0.0.7815.dylib": nil,
		},
	}
	for name, loads := range cases {
		if got, err := planLoadedNames(loads, releaseLinks); err == nil {
			t.Errorf("%s: got %v, want an error", name, got)
		}
	}
}

func writeRuntime(t *testing.T, files map[string]string) (string, []string) {
	t.Helper()
	dir := t.TempDir()
	var names []string
	for name, content := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		names = append(names, name)
	}
	slices.Sort(names)
	return dir, names
}

func TestThePublishedArchiveIsTheSameForTheSameFilesAndDescribesThem(t *testing.T) {
	dir, names := writeRuntime(t, map[string]string{"llama-server": "server", "libllama.0.dylib": "library"})
	var first, second bytes.Buffer
	if err := writeRuntimeArchive(&first, dir, names); err != nil {
		t.Fatal(err)
	}
	touched := time.Unix(1, 0)
	if err := os.Chtimes(filepath.Join(dir, "llama-server"), touched, touched); err != nil {
		t.Fatal(err)
	}
	if err := writeRuntimeArchive(&second, dir, names); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(first.Bytes(), second.Bytes()) {
		t.Error("the archive's bytes depend on more than the files' content")
	}

	archive := filepath.Join(t.TempDir(), "runtime.tar.gz")
	if err := os.WriteFile(archive, first.Bytes(), 0o644); err != nil {
		t.Fatal(err)
	}
	pin, err := describeArchive(archive, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	sum := sha256.Sum256([]byte("library"))
	want := pinnedFile{Name: "libllama.0.dylib", SizeBytes: 7, SHA256: hex.EncodeToString(sum[:])}
	if len(pin.Files) != 2 || pin.Files[0] != want || pin.SizeBytes != int64(first.Len()) {
		t.Errorf("got %+v", pin)
	}
}

func TestAnArchiveTheAppWouldRefuseIsNeverPinned(t *testing.T) {
	entry := func(name string, kind byte) tar.Header { return tar.Header{Name: name, Typeflag: kind, Mode: 0o755} }
	cases := map[string][]tar.Header{
		"a path out":     {entry("llama-server", tar.TypeReg), entry("../libevil.dylib", tar.TypeReg)},
		"a symlink":      {{Name: "llama-server", Typeflag: tar.TypeSymlink, Linkname: "/bin/sh"}},
		"a file twice":   {entry("llama-server", tar.TypeReg), entry("llama-server", tar.TypeReg)},
		"something else": {entry("llama-server", tar.TypeReg), entry("ai-state.json", tar.TypeReg)},
		"no server":      {entry("libllama.0.dylib", tar.TypeReg)},
	}
	for name, headers := range cases {
		var body bytes.Buffer
		gz := gzip.NewWriter(&body)
		tw := tar.NewWriter(gz)
		for _, header := range headers {
			if err := tw.WriteHeader(&header); err != nil {
				t.Fatal(err)
			}
		}
		if err := errors.Join(tw.Close(), gz.Close()); err != nil {
			t.Fatal(err)
		}
		archive := filepath.Join(t.TempDir(), "runtime.tar.gz")
		if err := os.WriteFile(archive, body.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
		if pin, err := describeArchive(archive, t.TempDir()); err == nil {
			t.Errorf("%s: got %+v, want an error", name, pin)
		}
	}
}

// Against the real config: a reformat that moves the line would leave the app carrying both.
func TestPinningTakesTheRuntimeOutOfTheApp(t *testing.T) {
	config, err := os.ReadFile("../src-tauri/tauri.conf.json")
	if err != nil {
		t.Fatal(err)
	}
	pinned, err := os.ReadFile("../src-tauri/llama-runtime.json")
	if err != nil {
		t.Fatal(err)
	}
	if carried := strings.Contains(string(config), BundledResource); carried != (strings.TrimSpace(string(pinned)) == "null") {
		t.Fatalf("the app carries a runtime: %v, but the pin is %s", carried, pinned)
	}
	dir := t.TempDir()
	pinFile, configFile := filepath.Join(dir, "pin.json"), filepath.Join(dir, "tauri.conf.json")
	if err := os.WriteFile(configFile, config, 0o644); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := writePin(runtimePin{Release: "b1"}, pinFile, configFile); err != nil {
			t.Fatal(err)
		}
	}
	after, err := os.ReadFile(configFile)
	if err != nil {
		t.Fatal(err)
	}
	var parsed struct {
		Bundle struct {
			Resources map[string]string `json:"resources"`
		} `json:"bundle"`
	}
	if err := json.Unmarshal(after, &parsed); err != nil {
		t.Fatal(err)
	}
	if want := map[string]string{"../../../THIRD-PARTY-NOTICES.md": "THIRD-PARTY-NOTICES.md"}; !reflect.DeepEqual(parsed.Bundle.Resources, want) {
		t.Errorf("the app carries %v, want %v", parsed.Bundle.Resources, want)
	}
}

func TestTheHardenedRuntimeIsReadFromTheSignaturesFlags(t *testing.T) {
	line := "CodeDirectory v=20500 size=18968 flags=%s hashes=587+2 location=embedded"
	for flags, want := range map[string]bool{
		"0x10000(runtime)":             true,
		"0x10002(adhoc,runtime)":       true,
		"0x20002(adhoc,linker-signed)": false,
		"0x0(none)":                    false,
	} {
		if got := signatureFlagsHardened(fmt.Sprintf(line, flags)); got != want {
			t.Errorf("%s: got %v", flags, got)
		}
	}
}

func TestTheReleasesOwnDigestIsFoundByName(t *testing.T) {
	release := []byte(`{"assets":[{"name":"a.dmg","digest":"sha256:aa"},{"name":"r.tar.gz","digest":"sha256:bb"},{"name":"old","digest":""}]}`)
	if got, err := assetDigest(release, "r.tar.gz"); err != nil || got != "bb" {
		t.Errorf("got %q, %v", got, err)
	}
	for _, name := range []string{"missing", "old"} {
		if got, err := assetDigest(release, name); err == nil {
			t.Errorf("%s: got %q, want an error", name, got)
		}
	}
}
