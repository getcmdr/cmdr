//go:build cmdr_xz_on

package manifest

// The release pipeline dry run's build with xz updates on (`pipeline_xzon_test.go` builds the CLI
// with `-tags cmdr_xz_on`), so the day-one path runs in CI against the v0.61.0 fixture while
// nothing offers xz. ❌ Never build a release tool with this tag; turning xz on is `XzUpdatesSince`
// in `ShippedOSes` (`docs/guides/releasing.md` § Smaller updates (xz)).
func init() {
	ShippedOSes[0].XzUpdatesSince = "0.0.0"
}
