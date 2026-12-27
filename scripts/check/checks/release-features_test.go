package checks

import (
	"slices"
	"testing"
)

func TestTestOnlyFeaturesInReadsCargosFeatureLines(t *testing.T) {
	tree := `cmdr v0.66.0 (/repo/apps/desktop/src-tauri)
cmdr-fs feature "default"
cmdr-smb feature "testing"
cmdr-smb v0.0.0 (/repo/crates/cmdr-smb)
smb2 feature "testing"
smb2 feature "testing" (*)
mtp-rs feature "virtual-device"
serde feature "derive"
`
	want := []string{"`cmdr-smb/testing`", "`mtp-rs/virtual-device`", "`smb2/testing`"}
	if got := testOnlyFeaturesIn(tree); !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestTestOnlyFeaturesInPassesAReleaseTree(t *testing.T) {
	// A crate NAMED like a feature isn't one.
	tree := "cmdr-fs feature \"default\"\ntesting v1.0.0\nsmb2 feature \"serde\"\n"
	if got := testOnlyFeaturesIn(tree); len(got) != 0 {
		t.Errorf("got %v, want none", got)
	}
}
