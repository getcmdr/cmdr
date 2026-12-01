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

var (
	// cssUnusedVarDefRE matches CSS custom property definitions: `--property-name: value`.
	cssUnusedVarDefRE = regexp.MustCompile(`--([a-zA-Z][a-zA-Z0-9-]*)\s*:`)

	// cssUnusedVarUseRE matches CSS custom property usage: `var(--property-name)`.
	cssUnusedVarUseRE = regexp.MustCompile(`var\(--([a-zA-Z][a-zA-Z0-9-]*)\)`)

	// cssUnusedClassDefRE matches class names in CSS selectors (including compound selectors).
	cssUnusedClassDefRE = regexp.MustCompile(`\.([a-zA-Z_][a-zA-Z0-9_-]*)`)

	// cssUnusedDynamicClassRE matches Svelte conditional class directives: `class:name={...}` or `class:name`.
	cssUnusedDynamicClassRE = regexp.MustCompile(`class:([a-zA-Z_][a-zA-Z0-9_-]*)`)

	// cssUnusedStaticClassRE matches static class attributes: `class="foo bar"`.
	cssUnusedStaticClassRE = regexp.MustCompile(`class\s*=\s*"([^"]+)"`)

	// cssUnusedCommentRE matches CSS block comments `/* ... */`.
	cssUnusedCommentRE = regexp.MustCompile(`/\*[\s\S]*?\*/`)

	// cssUnusedImportRE matches `@import` at-rules up to their terminating `;`.
	cssUnusedImportRE = regexp.MustCompile(`@import[^;]*;`)
)

// cssUnusedReservedNames contains names that must not be treated as class definitions.
var cssUnusedReservedNames = map[string]bool{
	"global": true, // Svelte's `:global()` modifier
}

type cssUnusedScanResult struct {
	VarDefs      map[string][]string
	VarUses      map[string]bool
	ClassDefs    map[string][]string
	ClassUses    map[string]bool
	ClassUseLocs map[string][]string
}

func newCSSUnusedScanResult() cssUnusedScanResult {
	return cssUnusedScanResult{
		VarDefs:      make(map[string][]string),
		VarUses:      make(map[string]bool),
		ClassDefs:    make(map[string][]string),
		ClassUses:    make(map[string]bool),
		ClassUseLocs: make(map[string][]string),
	}
}

type cssUnusedIssues struct {
	UnusedVars       []string
	UnusedClasses    []string
	UndefinedClasses []string
	VarDefs          map[string][]string
	ClassDefs        map[string][]string
	ClassUseLocs     map[string][]string
}

// RunCSSUnused checks `apps/desktop/src` in-process (reading from disk because
// it runs after `stylelint --fix`) for unused CSS variables, unused CSS
// classes, and undefined CSS classes referenced in Svelte templates.
func RunCSSUnused(ctx *CheckContext) (CheckResult, error) {
	srcDir := filepath.Join(ctx.RootDir, "apps", "desktop", "src")
	result, err := scanCSSUnusedDesktopApp(srcDir)
	if err != nil {
		return CheckResult{}, fmt.Errorf("scanning desktop CSS: %w", err)
	}

	issues := analyzeCSSUnusedResults(result)
	if !issues.hasIssues() {
		return Success("No unused or undefined CSS"), nil
	}

	report := issues.formatReport()
	return CheckResult{}, fmt.Errorf("CSS issues found\n%s", indentOutput(report))
}

func scanCSSUnusedDesktopApp(srcDir string) (cssUnusedScanResult, error) {
	result := newCSSUnusedScanResult()

	err := filepath.WalkDir(srcDir, func(path string, d fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			if os.IsNotExist(walkErr) {
				return nil
			}
			return walkErr
		}
		if d.IsDir() {
			return nil
		}

		ext := filepath.Ext(path)
		if ext != ".svelte" && ext != ".ts" && ext != ".css" {
			return nil
		}

		content, readErr := os.ReadFile(path)
		if readErr != nil {
			if os.IsNotExist(readErr) {
				return nil
			}
			return readErr
		}

		relPath, _ := filepath.Rel(srcDir, path)
		relPath = filepath.ToSlash(relPath)
		text := string(content)

		switch ext {
		case ".svelte":
			processCSSUnusedSvelteText(text, relPath, &result)
		case ".ts":
			for _, varName := range findCSSUnusedVarUsages(text) {
				result.VarUses[varName] = true
			}
		case ".css":
			processCSSUnusedStylesheetText(text, relPath, &result)
		}
		return nil
	})

	return result, err
}

func processCSSUnusedStylesheetText(text, relPath string, result *cssUnusedScanResult) {
	for _, className := range findCSSUnusedClassDefinitions(text) {
		result.ClassDefs[className] = append(result.ClassDefs[className], relPath)
	}
	for _, varName := range findCSSUnusedVarDefinitions(text) {
		result.VarDefs[varName] = append(result.VarDefs[varName], relPath)
	}
	for _, varName := range findCSSUnusedVarUsages(text) {
		result.VarUses[varName] = true
	}
}

func processCSSUnusedSvelteText(text, relPath string, result *cssUnusedScanResult) {
	styleContent := extractCSSUnusedStyleSection(text)
	for _, className := range findCSSUnusedClassDefinitions(styleContent) {
		result.ClassDefs[className] = append(result.ClassDefs[className], relPath)
	}
	for _, varName := range findCSSUnusedVarDefinitions(styleContent) {
		result.VarDefs[varName] = append(result.VarDefs[varName], relPath)
	}
	for _, varName := range findCSSUnusedVarUsages(text) {
		result.VarUses[varName] = true
	}

	templateContent := extractCSSUnusedTemplateSection(text)
	for _, className := range findCSSUnusedClassUsagesInTemplate(templateContent) {
		result.ClassUses[className] = true
		result.ClassUseLocs[className] = append(result.ClassUseLocs[className], relPath)
	}
}

func analyzeCSSUnusedResults(result cssUnusedScanResult) cssUnusedIssues {
	issues := cssUnusedIssues{
		VarDefs:      result.VarDefs,
		ClassDefs:    result.ClassDefs,
		ClassUseLocs: result.ClassUseLocs,
	}

	for varName := range result.VarDefs {
		if !result.VarUses[varName] && !cssUnusedAllowedVariables[varName] && !isCSSUnusedAllowedVarPrefix(varName) {
			issues.UnusedVars = append(issues.UnusedVars, varName)
		}
	}

	for className := range result.ClassDefs {
		if !result.ClassUses[className] && !cssUnusedAllowedClasses[className] {
			issues.UnusedClasses = append(issues.UnusedClasses, className)
		}
	}

	for className := range result.ClassUses {
		if _, defined := result.ClassDefs[className]; !defined {
			if !cssUnusedAllowedUndefinedClasses[className] && !isLikelyExternalCSSClass(className) {
				issues.UndefinedClasses = append(issues.UndefinedClasses, className)
			}
		}
	}

	sort.Strings(issues.UnusedVars)
	sort.Strings(issues.UnusedClasses)
	sort.Strings(issues.UndefinedClasses)
	return issues
}

func (issues cssUnusedIssues) hasIssues() bool {
	return len(issues.UnusedVars) > 0 || len(issues.UnusedClasses) > 0 || len(issues.UndefinedClasses) > 0
}

func (issues cssUnusedIssues) formatReport() string {
	var out strings.Builder
	writeCSSUnusedSection(&out, "Unused CSS variables", issues.UnusedVars, "--", issues.VarDefs, "defined in")
	writeCSSUnusedSection(&out, "Unused CSS classes", issues.UnusedClasses, ".", issues.ClassDefs, "defined in")
	writeCSSUnusedSection(&out, "Undefined CSS classes (used but not defined)", issues.UndefinedClasses, ".", issues.ClassUseLocs, "used in")
	fmt.Fprintf(&out, "Found %d unused variables, %d unused classes, %d undefined classes\n\n",
		len(issues.UnusedVars), len(issues.UnusedClasses), len(issues.UndefinedClasses))
	out.WriteString("To allowlist items, edit: scripts/check/checks/desktop-svelte-css-unused-allowlist.go")
	return out.String()
}

func writeCSSUnusedSection(out *strings.Builder, title string, items []string, prefix string, locs map[string][]string, locLabel string) {
	if len(items) == 0 {
		return
	}
	fmt.Fprintf(out, "=== %s ===\n", title)
	for _, name := range items {
		if files := locs[name]; len(files) > 0 {
			fmt.Fprintf(out, "  %s%s  (%s: %s)\n", prefix, name, locLabel, strings.Join(files, ", "))
		} else {
			fmt.Fprintf(out, "  %s%s\n", prefix, name)
		}
	}
	out.WriteByte('\n')
}

var cssUnusedExternalUtilityPrefixes = []string{
	"flex", "grid", "block", "inline", "hidden",
	"w-", "h-", "m-", "p-", "mx-", "my-", "px-", "py-",
	"text-", "font-", "bg-", "border-", "rounded-",
	"absolute", "relative", "fixed", "sticky",
	"top-", "right-", "bottom-", "left-",
	"z-", "opacity-", "overflow-",
	"cursor-", "pointer-events-",
	"transition-", "duration-", "ease-",
	"animate-", "transform", "scale-", "rotate-", "translate-",
	"shadow-", "ring-",
	"sr-only", "not-sr-only",
}

func isLikelyExternalCSSClass(className string) bool {
	for _, prefix := range cssUnusedExternalUtilityPrefixes {
		if strings.HasPrefix(className, prefix) || className == strings.TrimSuffix(prefix, "-") {
			return true
		}
	}
	return false
}

func extractCSSUnusedStyleSection(svelteContent string) string {
	startIdx := strings.Index(svelteContent, "<style")
	if startIdx == -1 {
		return ""
	}
	tagEndIdx := strings.Index(svelteContent[startIdx:], ">")
	if tagEndIdx == -1 {
		return ""
	}
	contentStart := startIdx + tagEndIdx + 1
	endIdx := strings.Index(svelteContent[contentStart:], "</style>")
	if endIdx == -1 {
		return ""
	}
	return svelteContent[contentStart : contentStart+endIdx]
}

func extractCSSUnusedTemplateSection(svelteContent string) string {
	result := stripHTMLSectionTag(svelteContent, "<script", "</script>")
	return stripHTMLSectionTag(result, "<style", "</style>")
}

func stripHTMLSectionTag(content, openPrefix, closeTag string) string {
	for {
		startIdx := strings.Index(content, openPrefix)
		if startIdx == -1 {
			return content
		}
		endIdx := strings.Index(content[startIdx:], closeTag)
		if endIdx == -1 {
			return content
		}
		content = content[:startIdx] + content[startIdx+endIdx+len(closeTag):]
	}
}

func findCSSUnusedVarDefinitions(cssContent string) []string {
	var vars []string
	for _, match := range cssUnusedVarDefRE.FindAllStringSubmatch(cssContent, -1) {
		vars = append(vars, match[1])
	}
	return vars
}

func findCSSUnusedVarUsages(content string) []string {
	var vars []string
	for _, match := range cssUnusedVarUseRE.FindAllStringSubmatch(content, -1) {
		vars = append(vars, match[1])
	}
	return vars
}

func stripCSSUnusedComments(cssContent string) string {
	return cssUnusedCommentRE.ReplaceAllString(cssContent, "")
}

func stripCSSUnusedImports(cssContent string) string {
	return cssUnusedImportRE.ReplaceAllString(cssContent, "")
}

func findCSSUnusedClassDefinitions(cssContent string) []string {
	cleanContent := stripCSSUnusedImports(stripCSSUnusedComments(cssContent))
	var classes []string
	for _, match := range cssUnusedClassDefRE.FindAllStringSubmatch(cleanContent, -1) {
		className := match[1]
		if !cssUnusedReservedNames[className] {
			classes = append(classes, className)
		}
	}
	return classes
}

func findCSSUnusedClassUsagesInTemplate(templateContent string) []string {
	classSet := make(map[string]bool)
	for _, match := range cssUnusedStaticClassRE.FindAllStringSubmatch(templateContent, -1) {
		for cls := range strings.FieldsSeq(match[1]) {
			if isValidCSSUnusedClassName(cls) {
				classSet[cls] = true
			}
		}
	}
	for _, match := range cssUnusedDynamicClassRE.FindAllStringSubmatch(templateContent, -1) {
		cls := match[1]
		if isValidCSSUnusedClassName(cls) {
			classSet[cls] = true
		}
	}

	classes := make([]string, 0, len(classSet))
	for cls := range classSet {
		classes = append(classes, cls)
	}
	return classes
}

const cssUnusedInvalidClassChars = "=&|!?(){}[],.;"

func isValidCSSUnusedClassName(s string) bool {
	if s == "" {
		return false
	}
	first := s[0]
	if !((first >= 'a' && first <= 'z') || (first >= 'A' && first <= 'Z') || first == '_') {
		return false
	}
	return !strings.ContainsAny(s, cssUnusedInvalidClassChars)
}
