package checks

import (
	"fmt"
	"maps"
	"slices"
	"strings"
)

// sharedLicenseTexts maps a crate that packages no license file to the sibling
// crate, released from the same repo at the same version, whose file covers it.
//
// cargo-about credits a crate without a license file with the blank SPDX
// template, which names no copyright holder. For a crate whose headers point at
// a file its sibling does package, that's a credit we can give properly.
//
// `mimalloc`: Microsoft publishes it and `libmimalloc-sys` from one repo since
// 3.7, every source file in both is theirs, and only the `-sys` crate packages
// the `LICENSE` those files refer to.
var sharedLicenseTexts = map[string]string{
	"mimalloc": "libmimalloc-sys",
}

// shareLicenseTexts moves each `sharedLicenseTexts` crate from the blank
// template to its sibling's real text, and drops a template nobody uses after.
// It fails when the sharing no longer holds, so a bump can't quietly bring the
// blank credit back or hide a license file the crate starts to package.
func shareLicenseTexts(texts []licenseText) ([]licenseText, error) {
	for _, crate := range slices.Sorted(maps.Keys(sharedLicenseTexts)) {
		sibling := sharedLicenseTexts[crate]
		for from := range texts {
			at := slices.IndexFunc(texts[from].UsedBy, func(user string) bool {
				return strings.HasPrefix(user, crate+" ")
			})
			if at < 0 {
				continue
			}
			user := texts[from].UsedBy[at]
			if texts[from].SourcePath != "" {
				return nil, fmt.Errorf("`%s` packages its own license file now (`%s`): drop it from `sharedLicenseTexts`",
					user, texts[from].SourcePath)
			}
			holder := sibling + strings.TrimPrefix(user, crate)
			to := slices.IndexFunc(texts, func(text licenseText) bool {
				return text.SourcePath != "" && slices.Contains(text.UsedBy, holder)
			})
			if to < 0 {
				return nil, fmt.Errorf("`%s` is credited through `%s`, which contributes no license file: "+
					"check where its license lives now and update `sharedLicenseTexts`", user, holder)
			}
			texts[from].UsedBy = slices.Delete(texts[from].UsedBy, at, at+1)
			texts[to].UsedBy = append(texts[to].UsedBy, user)
			slices.Sort(texts[to].UsedBy)
			// One version per crate: `links` forbids a second copy of the C library.
			break
		}
	}
	return slices.DeleteFunc(texts, func(text licenseText) bool { return len(text.UsedBy) == 0 }), nil
}
