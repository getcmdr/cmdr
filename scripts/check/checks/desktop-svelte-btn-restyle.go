package checks

import (
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// btnRestyleBannedProps are the CSS properties that turn a `.btn-*` selector
// into a visual restyle rather than a layout tweak. Layout overrides (flex,
// width, padding, margin, font-size, etc.) stay allowed so feature components
// can size or align `<Button>`.
var btnRestyleBannedProps = map[string]bool{
	"color":            true,
	"background":       true,
	"background-color": true,
}

// btnRestyleClasses are the canonical class names declared by `Button.svelte`.
var btnRestyleClasses = []string{"btn", "btn-primary", "btn-secondary", "btn-danger"}

// btnRestyleSelectorRE matches any canonical button class in a CSS selector
// without false-matching `.btn-mini`, `.btn-regular`, or `.toggle-button`.
var btnRestyleSelectorRE = func() *regexp.Regexp {
	parts := make([]string, len(btnRestyleClasses))
	for i, c := range btnRestyleClasses {
		parts[i] = regexp.QuoteMeta(c)
	}
	return regexp.MustCompile(`\.(` + strings.Join(parts, "|") + `)(?:$|[^a-zA-Z0-9_-])`)
}()

// btnRestyleAllowlistRE matches `/* allowed-btn-restyle: <rationale> */`.
var btnRestyleAllowlistRE = regexp.MustCompile(`/\*\s*allowed-btn-restyle:\s*([^*]+?)\s*\*/`)

// btnRestyleViolation is one banned rule in a scoped `<style>` block.
type btnRestyleViolation struct {
	File     string // repo-relative forward-slashed path
	Line     int    // 1-indexed selector line
	Selector string
	Property string
	Value    string
}

// btnRestyleAllowed is one allowlisted rule recorded for summary counts.
type btnRestyleAllowed struct {
	File      string
	Line      int
	Selector  string
	Rationale string
}

// btnRestyleOrphan is an `allowed-btn-restyle` comment that excused nothing:
// the rule it precedes doesn't set a banned property on a canonical button
// class, its rationale is empty, or it floats unattached.
type btnRestyleOrphan struct {
	File string
	Line int
}

// RunBtnRestyle scans `.svelte` files under `apps/desktop/src` (in-process,
// reading from disk because it runs after `stylelint --fix`) for scoped CSS
// rules that override `color`, `background`, or `background-color` on
// canonical `<Button>` classes (`.btn`, `.btn-primary`, `.btn-secondary`,
// `.btn-danger`).
//
// Opt-out: `/* allowed-btn-restyle: <rationale> */` immediately before the
// rule, with a non-empty rationale. Unused opt-out comments fail as orphans.
func RunBtnRestyle(ctx *CheckContext) (CheckResult, error) {
	violations, allowed, orphans, err := scanBtnRestyleTree(ctx.RootDir)
	if err != nil {
		return CheckResult{}, fmt.Errorf("scanning svelte styles for .btn-* restyles: %w", err)
	}

	if len(violations) == 0 && len(orphans) == 0 {
		if len(allowed) > 0 {
			return Success(fmt.Sprintf("No .btn-* restyles (%d allowlisted)", len(allowed))), nil
		}
		return Success("No .btn-* restyles"), nil
	}

	var report strings.Builder
	if len(violations) > 0 {
		formatBtnRestyleViolations(&report, violations)
	}
	if len(orphans) > 0 {
		if report.Len() > 0 {
			report.WriteByte('\n')
		}
		formatBtnRestyleOrphans(&report, orphans)
	}
	return CheckResult{}, fmt.Errorf("scoped CSS overrides Button styles\n%s", indentOutput(strings.TrimRight(report.String(), "\n")))
}

func scanBtnRestyleTree(rootDir string) ([]btnRestyleViolation, []btnRestyleAllowed, []btnRestyleOrphan, error) {
	srcDir := filepath.Join(rootDir, "apps", "desktop", "src")
	var violations []btnRestyleViolation
	var allowed []btnRestyleAllowed
	var orphans []btnRestyleOrphan

	err := filepath.WalkDir(srcDir, func(path string, d fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			if os.IsNotExist(walkErr) {
				return nil
			}
			return walkErr
		}
		if d.IsDir() || filepath.Ext(path) != ".svelte" || d.Name() == "Button.svelte" {
			return nil
		}
		content, readErr := os.ReadFile(path)
		if readErr != nil {
			if os.IsNotExist(readErr) {
				return nil
			}
			return readErr
		}
		v, a, o := scanBtnRestyleFile(rootDir, path, string(content))
		violations = append(violations, v...)
		allowed = append(allowed, a...)
		orphans = append(orphans, o...)
		return nil
	})

	sort.SliceStable(violations, func(i, j int) bool {
		if violations[i].File != violations[j].File {
			return violations[i].File < violations[j].File
		}
		return violations[i].Line < violations[j].Line
	})
	sort.SliceStable(orphans, func(i, j int) bool {
		if orphans[i].File != orphans[j].File {
			return orphans[i].File < orphans[j].File
		}
		return orphans[i].Line < orphans[j].Line
	})
	return violations, allowed, orphans, err
}

func formatBtnRestyleViolations(out *strings.Builder, violations []btnRestyleViolation) {
	out.WriteString("=== .btn-* restyle violations ===\n")
	for _, v := range violations {
		fmt.Fprintf(out, "  %s:%d  %s  sets %s: %s\n",
			v.File, v.Line, v.Selector, v.Property, btnRestyleTrimToOneLine(v.Value))
	}
	out.WriteString("\nEach rule above changes `color`, `background`, or `background-color` on a\n")
	out.WriteString("canonical Button class (.btn / .btn-primary / .btn-secondary / .btn-danger)\n")
	out.WriteString("from a scoped `<style>` block. Restyling the shared component breaks the\n")
	out.WriteString("contrast guarantees Button.svelte ships with (notably under runtime macOS\n")
	out.WriteString("accent overrides). Either:\n")
	out.WriteString("  - drop the override and use Button's own variants, or\n")
	out.WriteString("  - add `/* allowed-btn-restyle: <reason> */` on the line above with a\n")
	out.WriteString("    concrete written rationale.\n")
	fmt.Fprintf(out, "%d violation(s) across %d file(s).\n", len(violations), countDistinctBtnRestyleFiles(violations))
}

func formatBtnRestyleOrphans(out *strings.Builder, orphans []btnRestyleOrphan) {
	out.WriteString("=== Unused allowed-btn-restyle comments ===\n")
	for _, o := range orphans {
		fmt.Fprintf(out, "  %s:%d\n", o.File, o.Line)
	}
	out.WriteString("\nEach `/* allowed-btn-restyle: ... */` comment above excuses nothing: the rule\n")
	out.WriteString("it precedes doesn't set a banned property on a canonical button class (or the\n")
	out.WriteString("rationale is empty). Remove the stale comment so it can't silently excuse a\n")
	out.WriteString("future restyle.\n")
	fmt.Fprintf(out, "%d unused allowlist comment(s).\n", len(orphans))
}

func countDistinctBtnRestyleFiles(violations []btnRestyleViolation) int {
	seen := make(map[string]bool, len(violations))
	for _, v := range violations {
		seen[v.File] = true
	}
	return len(seen)
}

func scanBtnRestyleFile(rootDir, absPath, content string) ([]btnRestyleViolation, []btnRestyleAllowed, []btnRestyleOrphan) {
	relPath := btnRestyleRelativeTo(rootDir, absPath)
	var vs []btnRestyleViolation
	var as []btnRestyleAllowed
	var os []btnRestyleOrphan
	for _, sb := range findBtnRestyleStyleBlocks(content) {
		blockVs, blockAs, blockOs := scanBtnRestyleStyleBlock(relPath, sb.body, sb.lineOffset)
		vs = append(vs, blockVs...)
		as = append(as, blockAs...)
		os = append(os, blockOs...)
	}
	return vs, as, os
}

type btnRestyleStyleBlock struct {
	body       string
	lineOffset int // 1-indexed line number of body[0]
}

func findBtnRestyleStyleBlocks(content string) []btnRestyleStyleBlock {
	var out []btnRestyleStyleBlock
	i := 0
	for {
		start := strings.Index(content[i:], "<style")
		if start < 0 {
			return out
		}
		start += i
		tagEnd := strings.Index(content[start:], ">")
		if tagEnd < 0 {
			return out
		}
		bodyStart := start + tagEnd + 1
		end := strings.Index(content[bodyStart:], "</style>")
		if end < 0 {
			return out
		}
		bodyEnd := bodyStart + end
		out = append(out, btnRestyleStyleBlock{
			body:       content[bodyStart:bodyEnd],
			lineOffset: 1 + strings.Count(content[:bodyStart], "\n"),
		})
		i = bodyEnd + len("</style>")
	}
}

func scanBtnRestyleStyleBlock(relPath, body string, lineOffset int) ([]btnRestyleViolation, []btnRestyleAllowed, []btnRestyleOrphan) {
	var vs []btnRestyleViolation
	var as []btnRestyleAllowed
	consumed := map[int]bool{}
	depth := 0
	selStart := 0
	for i := 0; i < len(body); i++ {
		switch body[i] {
		case '{':
			if depth > 0 {
				depth++
				continue
			}
			selectorRaw := strings.TrimSpace(body[selStart:i])
			selector := btnRestyleCollapseWhitespace(btnRestyleStripComments(selectorRaw))
			if strings.HasPrefix(selector, "@") {
				selStart = i + 1
				depth++
				continue
			}
			end := btnRestyleMatchingBrace(body, i)
			if end < 0 {
				return vs, as, collectBtnRestyleOrphans(relPath, body, lineOffset, consumed)
			}
			lineNo := lineOffset + strings.Count(body[:i], "\n")
			ruleVs, ruleAs, consumedOffset := evalBtnRestyleRule(relPath, selector, body[selStart:i], body[i+1:end], lineNo)
			vs = append(vs, ruleVs...)
			as = append(as, ruleAs...)
			if consumedOffset >= 0 {
				consumed[selStart+consumedOffset] = true
			}
			i = end
			selStart = i + 1
		case '}':
			if depth > 0 {
				depth--
				if depth == 0 {
					selStart = i + 1
				}
			}
		case ';':
			if depth == 0 {
				selStart = i + 1
			}
		}
	}
	return vs, as, collectBtnRestyleOrphans(relPath, body, lineOffset, consumed)
}

func evalBtnRestyleRule(relPath, selector, prefix, ruleBody string, lineNo int) ([]btnRestyleViolation, []btnRestyleAllowed, int) {
	if !btnRestyleSelectorRE.MatchString(selector) {
		return nil, nil, -1
	}
	rps := bannedBtnRestylePropDecls(ruleBody)
	if len(rps) == 0 {
		return nil, nil, -1
	}
	rationale, matchStart := findPrecedingBtnRestyleAllowlist(prefix)
	if rationale != "" {
		return nil, []btnRestyleAllowed{{
			File:      relPath,
			Line:      lineNo,
			Selector:  selector,
			Rationale: rationale,
		}}, matchStart
	}
	vs := make([]btnRestyleViolation, 0, len(rps))
	for _, rp := range rps {
		vs = append(vs, btnRestyleViolation{
			File:     relPath,
			Line:     lineNo,
			Selector: selector,
			Property: rp.prop,
			Value:    rp.value,
		})
	}
	return vs, nil, -1
}

func collectBtnRestyleOrphans(relPath, body string, lineOffset int, consumed map[int]bool) []btnRestyleOrphan {
	var orphans []btnRestyleOrphan
	for _, m := range btnRestyleAllowlistRE.FindAllStringIndex(body, -1) {
		if consumed[m[0]] {
			continue
		}
		orphans = append(orphans, btnRestyleOrphan{
			File: relPath,
			Line: lineOffset + strings.Count(body[:m[0]], "\n"),
		})
	}
	return orphans
}

type btnRestylePropDecl struct {
	prop  string
	value string
}

func bannedBtnRestylePropDecls(body string) []btnRestylePropDecl {
	var out []btnRestylePropDecl
	for _, decl := range splitBtnRestyleDeclarations(body) {
		prop, val := splitBtnRestyleDecl(decl)
		if prop != "" && btnRestyleBannedProps[prop] {
			out = append(out, btnRestylePropDecl{prop: prop, value: val})
		}
	}
	return out
}

func findPrecedingBtnRestyleAllowlist(prefix string) (string, int) {
	matches := btnRestyleAllowlistRE.FindAllStringSubmatchIndex(prefix, -1)
	if len(matches) == 0 {
		return "", -1
	}
	last := matches[len(matches)-1]
	after := btnRestyleStripComments(prefix[last[1]:])
	for _, c := range after {
		if c == '{' || c == '}' || c == ';' {
			return "", -1
		}
	}
	rationale := strings.TrimSpace(prefix[last[2]:last[3]])
	if rationale == "" {
		return "", -1
	}
	return rationale, last[0]
}

func splitBtnRestyleDeclarations(body string) []string {
	var out []string
	depth := 0
	start := 0
	for i := 0; i < len(body); i++ {
		switch body[i] {
		case '(':
			depth++
		case ')':
			if depth > 0 {
				depth--
			}
		case ';':
			if depth == 0 {
				out = append(out, body[start:i])
				start = i + 1
			}
		}
	}
	if start < len(body) {
		out = append(out, body[start:])
	}
	return out
}

func splitBtnRestyleDecl(d string) (string, string) {
	d = strings.TrimSpace(btnRestyleStripComments(d))
	if d == "" {
		return "", ""
	}
	colon := strings.IndexByte(d, ':')
	if colon < 0 {
		return "", ""
	}
	prop := strings.ToLower(strings.TrimSpace(d[:colon]))
	val := strings.TrimSpace(d[colon+1:])
	if idx := strings.LastIndex(strings.ToLower(val), "!important"); idx >= 0 {
		val = strings.TrimSpace(val[:idx])
	}
	return prop, val
}

func btnRestyleStripComments(s string) string {
	var b strings.Builder
	b.Grow(len(s))
	i := 0
	for i < len(s) {
		if i+1 < len(s) && s[i] == '/' && s[i+1] == '*' {
			end := strings.Index(s[i+2:], "*/")
			if end < 0 {
				break
			}
			i += end + 4
			continue
		}
		b.WriteByte(s[i])
		i++
	}
	return b.String()
}

func btnRestyleMatchingBrace(s string, openIdx int) int {
	if openIdx >= len(s) || s[openIdx] != '{' {
		return -1
	}
	depth := 1
	for i := openIdx + 1; i < len(s); i++ {
		switch s[i] {
		case '{':
			depth++
		case '}':
			depth--
			if depth == 0 {
				return i
			}
		}
	}
	return -1
}

func btnRestyleCollapseWhitespace(s string) string {
	var b strings.Builder
	prevSpace := false
	for i := 0; i < len(s); i++ {
		c := s[i]
		if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
			if !prevSpace {
				b.WriteByte(' ')
			}
			prevSpace = true
		} else {
			b.WriteByte(c)
			prevSpace = false
		}
	}
	return strings.TrimSpace(b.String())
}

func btnRestyleTrimToOneLine(s string) string {
	s = btnRestyleCollapseWhitespace(s)
	if len(s) > 80 {
		s = s[:77] + "..."
	}
	return s
}

func btnRestyleRelativeTo(root, abs string) string {
	rel, err := filepath.Rel(root, abs)
	if err != nil {
		return filepath.ToSlash(abs)
	}
	return filepath.ToSlash(rel)
}
