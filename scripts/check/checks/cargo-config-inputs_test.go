package checks

import "testing"

// Cargo reads the repo's config on every call, whatever the member (flags, linkers, the registry),
// so every lane that compiles counts it.
func TestCargoLanesReadTheCargoConfig(t *testing.T) {
	const config = ".cargo/config.toml"
	for name, set := range map[string][]string{"rustCompileInputs": rustCompileInputs, "desktopAppInputs()": desktopAppInputs()} {
		if !matchesAny(config, set) {
			t.Errorf("%s doesn't list %s", name, config)
		}
	}
}
