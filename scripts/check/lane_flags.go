package main

import "errors"

// validateLaneFlags rejects lane flags that contradict each other: `--fast` and
// `--pre-release` each name a lane of their own, and neither combines with the
// slow lanes or with the other.
func validateLaneFlags(fast, slow, preRelease bool) error {
	if fast && slow {
		return errors.New("--fast is mutually exclusive with --include-slow / --only-slow")
	}
	if preRelease && (fast || slow) {
		return errors.New("--pre-release is a lane of its own: it doesn't combine with --fast / --include-slow / --only-slow")
	}
	return nil
}

// slowIncluded says whether the slow lanes stay in: asked for by flag, or a run
// that names checks or the pre-land preset, which pick their lanes by hand.
func slowIncluded(flags *cliFlags, asked bool) bool {
	return asked || len(flags.checkNames) > 0 || flags.preLand
}

// validatePreLandFlags rejects what doesn't go with the pre-land preset: it's a
// lane of its own, and `--with-fixtures` only means something inside it.
func validatePreLandFlags(flags *cliFlags) error {
	if flags.withFixtures && !flags.preLand {
		return errors.New("--with-fixtures goes with pre-land: pnpm check pre-land --with-fixtures")
	}
	if flags.preLand && (flags.preRelease || flags.onlySlow) {
		return errors.New("pre-land is a lane of its own: it doesn't combine with --pre-release / --only-slow")
	}
	return nil
}
