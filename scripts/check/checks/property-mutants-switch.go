package checks

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
)

// One build for many mutants: every mutant of a kind is compiled into the mirror
// at once, each behind a runtime switch, and an environment variable names the
// one that's on. A mutant's own build recompiles a whole crate, which is where the
// lane's time went. `DETAILS.md` § "One build for many mutants" has the mechanism and why.
//
// The switch covers the whole body of the function the mutant edits, because
// that works for any change inside it, whatever its syntax: a pattern, a match
// arm, half an expression. The function gets a copy of its body per mutant, and
// picks one when it's called.

const (
	// mutantSwitchEnv holds the number of the mutant that's on; empty is none.
	mutantSwitchEnv = "CMDR_MUTANT"
	// mutantMarkEnv names the file a mutant writes its number to as it runs, the
	// evidence that its switch took effect.
	mutantMarkEnv = "CMDR_MUTANT_MARK"
	// mutantSwitchCfg is set by the mutant builds alone. Switched code refuses to
	// compile without it, so it can't end up in any other build.
	mutantSwitchCfg = "cmdr_mutant_switches"
)

// mutantSwitchRustflags lets switched code compile.
const mutantSwitchRustflags = "--cfg " + mutantSwitchCfg + " --check-cfg cfg(" + mutantSwitchCfg + ")"

// mutantSwitchTest is the condition a mutant's copy of the body runs under. The
// environment is read once per process, and the mark written then. It names
// everything from `::std`, so it needs nothing from the crate around it. A mark
// that can't be written panics, which leaves the run without one: that's
// reported, never counted.
const mutantSwitchTest = `{ #[cfg(not(` + mutantSwitchCfg + `))] compile_error!("a mutant's switch belongs in the property-mutants mirror"); ` +
	`static ON: ::std::sync::LazyLock<bool> = ::std::sync::LazyLock::new(|| { ` +
	`let on = ::std::env::var_os("` + mutantSwitchEnv + `").is_some_and(|on| on == "%[1]s"); ` +
	`if on { ::std::fs::write(::std::env::var_os("` + mutantMarkEnv + `").expect("` + mutantMarkEnv + ` is set"), "%[1]s").expect("the mutant's mark"); } ` +
	`on }); *ON }`

// numberedMutant is a record and its number in the run, which is what its switch
// answers to.
type numberedMutant struct {
	mutantRecord
	number int
}

// switchSpot is the function body a mutant's switch goes in: the offsets of its
// braces.
type switchSpot struct {
	open, end int
}

// mutantSwitchSpot finds the body to switch for r in source: the outermost
// function's around the change, so two mutants never nest. It fails for a change a
// runtime switch can't reach, and the mutant then gets a build of its own.
func mutantSwitchSpot(source string, r mutantRecord) (switchSpot, error) {
	at := strings.Index(source, r.Find)
	if at < 0 {
		return switchSpot{}, errors.New("its `find` is gone")
	}
	masked := maskRustNonCode(source)
	spot, header, ok := outermostRustFn(masked, at, at+len(r.Find))
	switch {
	case !ok:
		return switchSpot{}, errors.New("it changes something outside a function's body")
	case header.isConst:
		return switchSpot{}, errors.New("it changes a `const fn`, which can't read a switch")
	case header.returnsImpl:
		return switchSpot{}, errors.New("its function returns an `impl` type, and two bodies would be two types")
	}
	mutated := strings.Replace(source, r.Find, r.Replace, 1)
	if matchBrace(maskRustNonCode(mutated), spot.open) != spot.end+len(r.Replace)-len(r.Find) {
		return switchSpot{}, errors.New("it changes where its function ends")
	}
	return spot, nil
}

// rustFnHeader is what a function's signature says about switching its body.
type rustFnHeader struct {
	isConst, returnsImpl bool
}

// outermostRustFn finds the outermost function whose body holds [from, to).
func outermostRustFn(masked string, from, to int) (switchSpot, rustFnHeader, bool) {
	pastBody := 0
	for keyword := range rustWords(masked, "fn") {
		if keyword >= from {
			break
		}
		name, nameEnd := rustIdentAfter(masked, keyword+len("fn"))
		if keyword < pastBody || name == "" {
			continue // Inside the last one, or a `fn(…)` type.
		}
		open := rustFnBody(masked, nameEnd)
		end := matchBrace(masked, max(open, 0))
		if open < 0 || end < 0 {
			continue // A trait's signature, with no body.
		}
		pastBody = end
		if open < from && to <= end {
			before := masked[strings.LastIndexAny(masked[:keyword], ";{}")+1 : keyword]
			_, returns, _ := strings.Cut(masked[nameEnd:open], "->")
			return switchSpot{open: open, end: end}, rustFnHeader{
				isConst:     hasRustWord(before, "const"),
				returnsImpl: hasRustWord(returns, "impl"),
			}, true
		}
	}
	return switchSpot{}, rustFnHeader{}, false
}

// rustFnBody returns the offset of the `{` that opens a function's body, from
// anywhere in its signature, or -1 for a signature alone.
func rustFnBody(masked string, at int) int {
	depth := 0
	for i := at; i < len(masked); i++ {
		switch masked[i] {
		case '(', '[':
			depth++
		case ')', ']':
			depth--
		case '{':
			if depth == 0 {
				return i
			}
		case ';':
			if depth == 0 {
				return -1
			}
		}
	}
	return -1
}

func hasRustWord(masked, word string) bool {
	for range rustWords(masked, word) {
		return true
	}
	return false
}

// switchMutants returns source with every record's change compiled in behind its
// switch, and none of them on by default.
func switchMutants(source string, records []numberedMutant) (string, error) {
	bySpot := map[switchSpot][]numberedMutant{}
	var spots []switchSpot
	for _, r := range records {
		spot, err := mutantSwitchSpot(source, r.mutantRecord)
		if err != nil {
			return "", fmt.Errorf("%s: %w", r.label(), err)
		}
		if bySpot[spot] == nil {
			spots = append(spots, spot)
		}
		bySpot[spot] = append(bySpot[spot], r)
	}
	slices.SortFunc(spots, func(a, b switchSpot) int { return a.open - b.open })

	var out strings.Builder
	copied := 0
	for _, spot := range spots {
		body := source[spot.open : spot.end+1]
		out.WriteString(source[copied:spot.open])
		out.WriteString("{ ")
		for _, r := range bySpot[spot] {
			fmt.Fprintf(&out, "if "+mutantSwitchTest+" %s else ", strconv.Itoa(r.number), strings.Replace(body, r.Find, r.Replace, 1))
		}
		out.WriteString(body + " }")
		copied = spot.end + 1
	}
	out.WriteString(source[copied:])
	return out.String(), nil
}

// applySwitches writes every record's change into tree behind its switch, and
// returns the function that puts the files back. A failure leaves the tree clean.
func applySwitches(tree string, records []numberedMutant) (func() error, error) {
	byFile := map[string][]numberedMutant{}
	for _, r := range records {
		byFile[r.File] = append(byFile[r.File], r)
	}
	var restores []func() error
	restore := func() error {
		var errs []error
		for _, one := range restores {
			errs = append(errs, one())
		}
		return errors.Join(errs...)
	}
	for _, file := range sortedKeys(byFile) {
		one, err := editMirrored(filepath.Join(tree, filepath.FromSlash(file)), func(source string) (string, error) {
			return switchMutants(source, byFile[file])
		})
		if err != nil {
			return nil, errors.Join(err, restore())
		}
		restores = append(restores, one)
	}
	return restore, nil
}

// mutantSwitch is one run's setting of the switches.
type mutantSwitch struct {
	number int
	mark   string
}

// noMutantOn is this process's environment with every switch off, whatever a
// shell left set.
func noMutantOn() []string {
	return append(os.Environ(), mutantSwitchEnv+"=")
}

// newMutantSwitch turns r on. cleanup removes the mark.
func newMutantSwitch(r numberedMutant) (on mutantSwitch, cleanup func(), err error) {
	dir, err := os.MkdirTemp("", "cmdr-mutant-mark-*")
	if err != nil {
		return mutantSwitch{}, nil, err
	}
	return mutantSwitch{number: r.number, mark: filepath.Join(dir, "mark")}, func() { _ = os.RemoveAll(dir) }, nil
}

// env is what the catcher's process needs to run with this mutant on.
func (s mutantSwitch) env() []string {
	return []string{mutantSwitchEnv + "=" + strconv.Itoa(s.number), mutantMarkEnv + "=" + s.mark}
}

// tookEffect reports whether the run went through the mutant's copy of the code.
func (s mutantSwitch) tookEffect() bool {
	mark, err := os.ReadFile(s.mark)
	return err == nil && string(mark) == strconv.Itoa(s.number)
}
