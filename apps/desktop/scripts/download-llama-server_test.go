package main

import (
	"reflect"
	"testing"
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
