package checks

import (
	"strings"
	"unicode/utf8"
)

// The Rust scanners that read code across lines (rather than one line at a time)
// share this file's lexing: a masked copy of the source with every comment and
// literal body blanked, so brackets, commas, and keywords in prose or in a string
// can't derail a parser, while byte offsets and newlines stay where they were.

// rustLiteral is one string literal in a Rust source. start/end cover the whole
// literal, prefix and quotes included (`r#"…"#`, `b"…"`); the content span is
// what sits between the quotes, still escaped.
type rustLiteral struct {
	start, end               int
	contentStart, contentEnd int
	raw                      bool
}

// maskRustSource blanks every comment and the body of every string and char
// literal, keeping each literal's prefix and quotes, and returns the string
// literals it found in source order. Keeping the quotes lets a parser see that an
// argument IS a literal; blanking the body keeps a `(` or `,` inside it from
// counting as code.
func maskRustSource(source string) (string, []rustLiteral) {
	out := []byte(source)
	var literals []rustLiteral
	for i := 0; i < len(out); i++ {
		switch {
		case hasPairAt(out, i, '/', '/'):
			end := indexOfByteFrom(out, i, '\n')
			if end < 0 {
				end = len(out)
			}
			blankRun(out, i, end)
			i = end - 1
		case hasPairAt(out, i, '/', '*'):
			end := endOfBlockComment(out, i)
			blankRun(out, i, end)
			i = end - 1
		case out[i] == '"' || isRawStringStart(out, i):
			lit := scanRustString(out, i)
			blankRun(out, lit.contentStart, lit.contentEnd)
			literals = append(literals, lit)
			i = lit.end - 1
		case out[i] == '\'':
			if end := endOfCharLiteral(out, i); end > 0 {
				blankRun(out, i+1, end-1)
				i = end - 1
			}
		}
	}
	return string(out), literals
}

// maskRustNonCode replaces every comment and string/char literal with spaces,
// quotes included, keeping byte offsets and newlines intact. Everything
// downstream can then match on real code without re-deriving "is this inside a
// comment".
func maskRustNonCode(source string) string {
	masked, literals := maskRustSource(source)
	out := []byte(masked)
	for _, lit := range literals {
		blankRun(out, lit.start, lit.end)
	}
	return string(out)
}

// isRawStringStart reports whether a raw string (`r"…"`, `r#"…"#`, `br"…"`)
// opens at i. The `r` must start a token, so an identifier ending in `r` followed
// by a string (not valid Rust anyway) isn't read as one.
func isRawStringStart(out []byte, i int) bool {
	if out[i] != 'r' {
		return false
	}
	if i > 0 && isRustIdentByte(out[i-1]) && !(out[i-1] == 'b' && (i < 2 || !isRustIdentByte(out[i-2]))) {
		return false
	}
	j := i + 1
	for j < len(out) && out[j] == '#' {
		j++
	}
	return j < len(out) && out[j] == '"'
}

// scanRustString reads the string literal at i: a plain one at its `"`, or a raw
// one at its `r`. A `b` / `c` prefix glued to the front joins the literal's span.
func scanRustString(out []byte, i int) rustLiteral {
	start := i
	if start > 0 && (out[start-1] == 'b' || out[start-1] == 'c') && (start < 2 || !isRustIdentByte(out[start-2])) {
		start--
	}
	if out[i] == '"' {
		for j := i + 1; j < len(out); j++ {
			switch out[j] {
			case '\\':
				j++
			case '"':
				return rustLiteral{start: start, end: j + 1, contentStart: i + 1, contentEnd: j}
			}
		}
		return rustLiteral{start: start, end: len(out), contentStart: i + 1, contentEnd: len(out)}
	}
	hashes := 0
	j := i + 1
	for out[j] == '#' {
		hashes++
		j++
	}
	closer := "\"" + strings.Repeat("#", hashes)
	contentStart := j + 1
	if at := strings.Index(string(out[contentStart:]), closer); at >= 0 {
		contentEnd := contentStart + at
		return rustLiteral{start: start, end: contentEnd + len(closer), contentStart: contentStart, contentEnd: contentEnd, raw: true}
	}
	return rustLiteral{start: start, end: len(out), contentStart: contentStart, contentEnd: len(out), raw: true}
}

// endOfCharLiteral returns the exclusive end of the char literal opening at i, or
// -1 for a lifetime (`&'a str`), which never closes within one character.
func endOfCharLiteral(out []byte, i int) int {
	if i+1 >= len(out) {
		return -1
	}
	if out[i+1] == '\\' {
		// `'\n'`, `'\''`, `'\u{1F600}'`: the escape runs to the next quote.
		for j := i + 3; j < len(out) && j < i+13; j++ {
			if out[j] == '\'' {
				return j + 1
			}
		}
		return -1
	}
	_, size := utf8.DecodeRune(out[i+1:])
	if close := i + 1 + size; close < len(out) && out[close] == '\'' {
		return close + 1
	}
	return -1
}

// blankRun replaces [from, to) with spaces, leaving newlines in place so byte
// offsets and line numbers both survive.
func blankRun(out []byte, from, to int) {
	for i := from; i < to && i < len(out); i++ {
		if out[i] != '\n' {
			out[i] = ' '
		}
	}
}

func hasPairAt(out []byte, i int, first, second byte) bool {
	return out[i] == first && i+1 < len(out) && out[i+1] == second
}

func indexOfByteFrom(out []byte, from int, b byte) int {
	for i := from; i < len(out); i++ {
		if out[i] == b {
			return i
		}
	}
	return -1
}

// endOfBlockComment handles Rust's NESTED `/* /* */ */`, which C-style scanning
// would close one level early.
func endOfBlockComment(out []byte, start int) int {
	depth := 1
	for i := start + 2; i < len(out); {
		switch {
		case hasPairAt(out, i, '/', '*'):
			depth++
			i += 2
		case hasPairAt(out, i, '*', '/'):
			depth--
			i += 2
			if depth == 0 {
				return i
			}
		default:
			i++
		}
	}
	return len(out)
}

func lineStartOffsets(source string) []int {
	starts := []int{0}
	for i := 0; i < len(source); i++ {
		if source[i] == '\n' {
			starts = append(starts, i+1)
		}
	}
	return starts
}

// findRustTestRegions returns the byte ranges of test-gated items (`#[cfg(test)]`,
// `#[test]`, `#[tokio::test]`), from the attribute to the end of whatever it decorates: a
// module or function with its body, an out-of-line `mod tests;`, a `use`, a single field.
func findRustTestRegions(masked string) [][2]int {
	var regions [][2]int
	for _, marker := range []string{"#[cfg(test)]", "#[test]", "#[tokio::test"} {
		for from := 0; ; {
			idx := strings.Index(masked[from:], marker)
			if idx < 0 {
				break
			}
			start := from + idx
			from = start + len(marker)
			if closeAt := matchDelim(masked, start+1, '[', ']'); closeAt >= 0 {
				regions = append(regions, [2]int{start, endOfRustItem(masked, closeAt+1)})
			}
		}
	}
	return regions
}

func inRegions(regions [][2]int, offset int) bool {
	for _, r := range regions {
		if offset >= r[0] && offset <= r[1] {
			return true
		}
	}
	return false
}

func isRustIdentByte(b byte) bool {
	return b == '_' || (b >= 'a' && b <= 'z') || (b >= 'A' && b <= 'Z') || (b >= '0' && b <= '9')
}

func lineForOffset(lineStarts []int, offset int) int {
	lo, hi := 0, len(lineStarts)-1
	for lo < hi {
		mid := (lo + hi + 1) / 2
		if lineStarts[mid] <= offset {
			lo = mid
		} else {
			hi = mid - 1
		}
	}
	return lo + 1
}

func matchBrace(masked string, open int) int {
	return matchDelim(masked, open, '{', '}')
}

func matchDelim(masked string, open int, openCh, closeCh byte) int {
	if open >= len(masked) || masked[open] != openCh {
		return -1
	}
	depth := 0
	for i := open; i < len(masked); i++ {
		switch masked[i] {
		case openCh:
			depth++
		case closeCh:
			depth--
			if depth == 0 {
				return i
			}
		}
	}
	return -1
}

// rustWords yields the offset of each whole-word occurrence of word.
func rustWords(masked, word string) func(yield func(int) bool) {
	return func(yield func(int) bool) {
		for from := 0; ; {
			idx := strings.Index(masked[from:], word)
			if idx < 0 {
				return
			}
			at := from + idx
			from = at + len(word)
			if at > 0 && isRustIdentByte(masked[at-1]) || from < len(masked) && isRustIdentByte(masked[from]) {
				continue
			}
			if !yield(at) {
				return
			}
		}
	}
}

// rustIdentAfter reads the identifier at or after the offset, whitespace aside, and where it
// ends. The name is "" when something else comes first.
func rustIdentAfter(masked string, at int) (name string, end int) {
	start := skipRustSpace(masked, at)
	end = start
	for end < len(masked) && isRustIdentByte(masked[end]) {
		end++
	}
	return masked[start:end], end
}

// skipRustPathSep returns the offset after a `::` and the whitespace around it, or -1 when
// there's none.
func skipRustPathSep(masked string, at int) int {
	at = skipRustSpace(masked, at)
	if !strings.HasPrefix(masked[at:], "::") {
		return -1
	}
	return skipRustSpace(masked, at+2)
}

// skipPast returns the offset after the next occurrence of b, or the end of the source.
func skipPast(masked string, at int, b byte) int {
	if idx := strings.IndexByte(masked[at:], b); idx >= 0 {
		return at + idx + 1
	}
	return len(masked)
}

// endOfRustItem returns the offset where the thing an outer attribute decorates ends, given the
// offset after that attribute. Three shapes:
//
//   - `use`, `let`, `const`, `static`, and `type` run to their `;`, braces and all.
//   - A function, module, type, or impl runs to the end of its body, or to its `;`.
//   - Anything else is a field, a match arm, or a statement: it ends at its body, `;`, or `,`, or
//     where the block around it closes.
func endOfRustItem(masked string, at int) int {
	at = skipRustAttributes(masked, at)
	toSemicolon, commaEnds := rustItemShape(masked, at)
	depth, angles := 0, 0
	for i := at; i < len(masked); i++ {
		switch c := masked[i]; c {
		case '(', '[', '{':
			depth++
		case ')', ']', '}':
			depth--
			bodyEnds := c == '}' && depth == 0 && !toSemicolon && !elseFollows(masked, i+1)
			if depth < 0 || bodyEnds {
				return i
			}
		case '<', '>':
			angles = max(0, angles+angleStep(masked, i))
		case ';', ',':
			if depth == 0 && (c == ';' || commaEnds && angles == 0) {
				return i
			}
		}
	}
	return len(masked)
}

// skipRustAttributes returns the offset of the item after any further outer attributes.
func skipRustAttributes(masked string, at int) int {
	at = skipRustSpace(masked, at)
	for strings.HasPrefix(masked[at:], "#[") {
		closeAt := matchDelim(masked, at+1, '[', ']')
		if closeAt < 0 {
			return len(masked)
		}
		at = skipRustSpace(masked, closeAt+1)
	}
	return at
}

func elseFollows(masked string, at int) bool {
	next, _ := rustIdentAfter(masked, at)
	return next == "else"
}

// angleStep is how the `<` or `>` at the offset moves the generics depth: the `>` of `->` and
// `=>` closes nothing.
func angleStep(masked string, at int) int {
	switch {
	case masked[at] == '<':
		return 1
	case at > 0 && (masked[at-1] == '-' || masked[at-1] == '='):
		return 0
	}
	return -1
}

// rustItemShape says how the item at the offset ends, from its leading keywords.
func rustItemShape(masked string, at int) (toSemicolon, commaEnds bool) {
	for {
		word, end := rustIdentAfter(masked, at)
		switch word {
		case "pub":
			at = skipRustSpace(masked, end)
			if at < len(masked) && masked[at] == '(' {
				at = skipPast(masked, at, ')')
			}
			continue
		case "const", "static":
			// `const fn` and friends are functions.
			next, _ := rustIdentAfter(masked, end)
			if next != "fn" && next != "async" && next != "unsafe" && next != "extern" {
				return true, false
			}
			return false, false
		case "use", "let", "type":
			return true, false
		case "async", "unsafe", "extern", "fn", "mod", "struct", "enum", "union", "impl", "trait", "macro_rules":
			return false, false
		}
		return false, true
	}
}
