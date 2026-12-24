package checks

import (
	"regexp"
	"strings"
)

// pendingTestGate follows a test-only `cfg` attribute to the one item it gates, for the line
// scanners that skip (or scan only) inline test modules. The gate is used up by the next item,
// whatever that is: after `#[cfg(test)] mod foo_test;`, the next `mod x {` is production code.
type pendingTestGate struct {
	armed bool
	// attrDepth is how many brackets a multi-line attribute has open.
	attrDepth int
}

// inlineModPattern matches an item that opens an inline module's body.
var inlineModPattern = regexp.MustCompile(`^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*\{`)

// opensTestMod takes one line outside a test module, says whether it opens the inline module a
// pending gate covers, and drops the gate once any item has followed it. `isGate` says which
// lines carry a test-only `cfg`.
func (g *pendingTestGate) opensTestMod(line string, isGate func(string) bool) bool {
	rest := strings.TrimSpace(line)
	if rest == "" || strings.HasPrefix(rest, "//") {
		return false
	}
	if isGate(line) {
		g.armed = true
	}
	if !g.armed {
		return false
	}
	for g.attrDepth > 0 || strings.HasPrefix(rest, "#[") {
		rest = g.pastAttribute(rest)
		if rest == "" || strings.HasPrefix(rest, "//") {
			return false
		}
	}
	g.armed = false
	return inlineModPattern.MatchString(rest)
}

// pastAttribute returns what follows the attribute `text` is in or opens, "" when the attribute
// goes on past the line. Brackets inside a string literal don't count.
func (g *pendingTestGate) pastAttribute(text string) string {
	inString := false
	for i := 0; i < len(text); i++ {
		switch c := text[i]; {
		case inString && c == '\\':
			i++
		case c == '"':
			inString = !inString
		case inString:
		case c == '[':
			g.attrDepth++
		case c == ']':
			g.attrDepth--
			if g.attrDepth == 0 {
				return strings.TrimSpace(text[i+1:])
			}
		}
	}
	return ""
}

// isBareTestCfg reports whether a line carries the literal `#[cfg(test)]`, the one form
// lock-poison and mtp-dropping-timeout skip a module for.
func isBareTestCfg(line string) bool {
	return strings.Contains(line, "#[cfg(test)]")
}
