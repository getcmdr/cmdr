package checks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
)

// `desktop-i18n-source` (`i18n-source`) combines the two fast Go-native checks
// that cross-check `<Trans>` markup between the message catalogs and Svelte
// source files in a single pass:
//
//  1. Tag/param name collisions across every `<locale>/<area>.json`: no message
//     may name a `<tag>` and an ICU `{param}` (or the runtime-injected
//     `platform` argument) alike, because `Trans.svelte` merges params and
//     snippet handlers into one lookup where the tag overwrites the param.
//  2. `<Trans>` snippet parity across tracked `apps/desktop/src/**/*.svelte`:
//     every `<tag>` in the English message for a literal `key="..."` has a
//     matching entry in `snippets={{ ... }}` at the call site, and every
//     snippet matches a tag in the message.

const i18nMessagesDir = "apps/desktop/src/lib/intl/messages"

var (
	// icuArgumentPattern matches an ICU placeholder's argument name: `{name}`
	// or the `name` in `{name, plural, ...}`.
	icuArgumentPattern = regexp.MustCompile(`\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*[,}]`)

	// transTagPattern matches an opening or self-closing tag: `<name>` or `<name/>`.
	transTagPattern = regexp.MustCompile(`<([A-Za-z_][A-Za-z0-9_]*)\s*/?>`)

	// transElementPattern captures one `<Trans .../>` element's attribute text.
	transElementPattern = regexp.MustCompile(`<Trans\b([^>]*?)/>`)

	// transLiteralKeyPattern captures a literal `key="..."` attribute.
	transLiteralKeyPattern = regexp.MustCompile(`\bkey="([^"]+)"`)

	// transDynamicKeyPattern matches a computed `key={...}` attribute.
	transDynamicKeyPattern = regexp.MustCompile(`\bkey=\{`)

	// transSnippetsPattern captures the inside of `snippets={{ ... }}`.
	transSnippetsPattern = regexp.MustCompile(`\bsnippets=\{\{([^}]*)\}\}`)

	// transOpaqueSnippetsPattern matches a snippets prop whose keys cannot be
	// resolved statically (`{snippets}` shorthand or `snippets={expr}`).
	transOpaqueSnippetsPattern = regexp.MustCompile(`\{snippets\}|\bsnippets=\{[^{]`)
)

// injectedArguments are ICU arguments the runtime passes to every format call
// (`platform` selects `{platform, select, ...}` branches).
var injectedArguments = []string{"platform"}

type transUsage struct {
	key      string
	snippets []string
}

type transParityStats struct {
	checked      int
	unresolvable int
	unknownKeys  int
}

// RunDesktopI18nSource checks catalog messages for `<tag>`/`{param}` collisions
// and Svelte `<Trans>` call sites for tag/snippet parity in one pass.
func RunDesktopI18nSource(ctx *CheckContext) (CheckResult, error) {
	collisionFindings, enMessages, messageCount, err := scanCatalogsForI18nSource(ctx.RootDir)
	if err != nil {
		return CheckResult{}, err
	}

	parityFindings, stats, err := scanSvelteTransSnippetParity(ctx.RootDir, enMessages)
	if err != nil {
		return CheckResult{}, err
	}

	if len(collisionFindings) > 0 || len(parityFindings) > 0 {
		return CheckResult{}, formatI18nSourceError(collisionFindings, parityFindings)
	}

	return Success(fmt.Sprintf(
		"no tag/param collisions across %s %s; %d <Trans> %s agree (%d unresolvable, %d unknown-key skipped)",
		FormatThousands(messageCount),
		Pluralize(messageCount, "message", "messages"),
		stats.checked,
		Pluralize(stats.checked, "usage", "usages"),
		stats.unresolvable,
		stats.unknownKeys,
	)), nil
}

func formatI18nSourceError(collisionFindings, parityFindings []string) error {
	var sections []string
	if len(collisionFindings) > 0 {
		sections = append(sections, fmt.Sprintf(
			"%d %s where a <tag> and a {param} share a name; `Trans` lets the tag win, so the param renders "+
				"as a stringified function in the UI. Rename the TAG (the param name is usually the meaningful "+
				"one), in every locale, and refresh each `@key.sourceHash`.\n%s",
			len(collisionFindings),
			Pluralize(len(collisionFindings), "message", "messages"),
			indentOutput(strings.Join(collisionFindings, "\n")),
		))
	}
	if len(parityFindings) > 0 {
		sections = append(sections, fmt.Sprintf(
			"%d <Trans> %s whose tags and snippets disagree. A tag with no snippet drops its inner text "+
				"silently at runtime, so nothing else catches this. Usually a rename finished on one side only: "+
				"make the catalog tag and the `snippets={{ ... }}` key match.\n%s",
			len(parityFindings),
			Pluralize(len(parityFindings), "usage", "usages"),
			indentOutput(strings.Join(parityFindings, "\n")),
		))
	}
	return fmt.Errorf("%s", strings.Join(sections, "\n\n"))
}

func scanCatalogsForI18nSource(rootDir string) (findings []string, enMessages map[string]string, messageCount int, err error) {
	messagesDir := filepath.Join(rootDir, i18nMessagesDir)
	locales, err := os.ReadDir(messagesDir)
	if err != nil {
		return nil, nil, 0, fmt.Errorf("couldn't read the message catalog at %s: %w", i18nMessagesDir, err)
	}

	enMessages = make(map[string]string)
	for _, locale := range locales {
		if !locale.IsDir() || locale.Name() == "screenshots" {
			continue
		}
		localeFindings, count, err := scanLocaleCatalogDir(messagesDir, locale.Name(), enMessages)
		if err != nil {
			return nil, nil, 0, err
		}
		findings = append(findings, localeFindings...)
		messageCount += count
	}
	return findings, enMessages, messageCount, nil
}

func scanLocaleCatalogDir(messagesDir, localeName string, enMessages map[string]string) ([]string, int, error) {
	localeDir := filepath.Join(messagesDir, localeName)
	areas, err := os.ReadDir(localeDir)
	if err != nil {
		return nil, 0, fmt.Errorf("couldn't read locale %s: %w", localeName, err)
	}

	var findings []string
	messageCount := 0
	var collectInto map[string]string
	if localeName == "en" {
		collectInto = enMessages
	}

	for _, area := range areas {
		if area.IsDir() || !strings.HasSuffix(area.Name(), ".json") {
			continue
		}
		rel := filepath.ToSlash(filepath.Join(i18nMessagesDir, localeName, area.Name()))
		fileFindings, count, err := scanCatalogFile(filepath.Join(localeDir, area.Name()), rel, collectInto)
		if err != nil {
			return nil, 0, err
		}
		findings = append(findings, fileFindings...)
		messageCount += count
	}
	return findings, messageCount, nil
}

func scanCatalogFile(path, rel string, collectMessages map[string]string) (findings []string, messageCount int, err error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, 0, fmt.Errorf("couldn't read %s: %w", rel, err)
	}
	var entries map[string]any
	if err := json.Unmarshal(raw, &entries); err != nil {
		return nil, 0, fmt.Errorf("couldn't parse %s: %w", rel, err)
	}

	keys := make([]string, 0, len(entries))
	for key := range entries {
		keys = append(keys, key)
	}
	sort.Strings(keys)

	for _, key := range keys {
		message, ok := entries[key].(string)
		if !ok || strings.HasPrefix(key, "@") {
			continue
		}
		if collectMessages != nil {
			collectMessages[key] = message
		}
		messageCount++
		if collisions := collidingNames(message); len(collisions) > 0 {
			findings = append(findings, fmt.Sprintf(
				"%s: %s names %s as both a tag and a param\n    %s",
				rel, key, strings.Join(quoteEach(collisions), " and "), message,
			))
		}
	}
	return findings, messageCount, nil
}

func collidingNames(message string) []string {
	args := make(map[string]bool)
	for _, name := range injectedArguments {
		args[name] = true
	}
	for _, m := range icuArgumentPattern.FindAllStringSubmatch(message, -1) {
		args[m[1]] = true
	}

	seen := make(map[string]bool)
	var collisions []string
	for _, m := range transTagPattern.FindAllStringSubmatch(message, -1) {
		tag := m[1]
		if args[tag] && !seen[tag] {
			seen[tag] = true
			collisions = append(collisions, tag)
		}
	}
	sort.Strings(collisions)
	return collisions
}

func scanSvelteTransSnippetParity(rootDir string, enMessages map[string]string) ([]string, transParityStats, error) {
	files, err := listTrackedFiles(rootDir, "apps/desktop/src/**/*.svelte")
	if err != nil {
		return nil, transParityStats{}, fmt.Errorf("couldn't list tracked .svelte files: %w", err)
	}

	var findings []string
	var stats transParityStats

	for _, rel := range files {
		source, present, err := readTrackedFile(rootDir, rel)
		if err != nil {
			return nil, transParityStats{}, err
		}
		if !present {
			continue
		}
		usages, dynamic := parseTransUsages(source)
		stats.unresolvable += dynamic
		fileFindings := checkFileTransUsages(rel, usages, enMessages, &stats)
		findings = append(findings, fileFindings...)
	}
	return findings, stats, nil
}

func checkFileTransUsages(rel string, usages []transUsage, enMessages map[string]string, stats *transParityStats) []string {
	var findings []string
	for _, usage := range usages {
		message, ok := enMessages[usage.key]
		if !ok {
			stats.unknownKeys++
			continue
		}
		stats.checked++
		missing, extra := diffNames(messageTags(message), usage.snippets)
		if len(missing) == 0 && len(extra) == 0 {
			continue
		}
		var problems []string
		if len(missing) > 0 {
			problems = append(problems, fmt.Sprintf("%s has no snippet, so its content renders as NOTHING", tagList(missing)))
		}
		if len(extra) > 0 {
			problems = append(problems, fmt.Sprintf("%s passed but the message has no such tag", tagList(extra)))
		}
		findings = append(findings, fmt.Sprintf("%s: %s\n    %s", rel, usage.key, strings.Join(problems, "; ")))
	}
	return findings
}

func parseTransUsages(source string) (usages []transUsage, unresolvable int) {
	for _, m := range transElementPattern.FindAllStringSubmatch(source, -1) {
		attrs := m[1]
		keyMatch := transLiteralKeyPattern.FindStringSubmatch(attrs)
		if keyMatch == nil {
			if transDynamicKeyPattern.MatchString(attrs) {
				unresolvable++
			}
			continue
		}
		if transOpaqueSnippetsPattern.MatchString(attrs) {
			unresolvable++
			continue
		}
		usages = append(usages, transUsage{key: keyMatch[1], snippets: parseSnippetNames(attrs)})
	}
	return usages, unresolvable
}

func parseSnippetNames(attrs string) []string {
	m := transSnippetsPattern.FindStringSubmatch(attrs)
	if m == nil {
		return nil
	}
	var names []string
	for entry := range strings.SplitSeq(m[1], ",") {
		name := strings.TrimSpace(entry)
		if colon := strings.Index(name, ":"); colon >= 0 {
			name = strings.TrimSpace(name[:colon])
		}
		if name != "" {
			names = append(names, name)
		}
	}
	sort.Strings(names)
	return names
}

func messageTags(message string) []string {
	seen := make(map[string]bool)
	var tags []string
	for _, m := range transTagPattern.FindAllStringSubmatch(message, -1) {
		if !seen[m[1]] {
			seen[m[1]] = true
			tags = append(tags, m[1])
		}
	}
	sort.Strings(tags)
	return tags
}

func diffNames(tags, snippets []string) (missing, extra []string) {
	for _, tag := range tags {
		if !slices.Contains(snippets, tag) {
			missing = append(missing, tag)
		}
	}
	for _, snippet := range snippets {
		if !slices.Contains(tags, snippet) {
			extra = append(extra, snippet)
		}
	}
	return missing, extra
}

func quoteEach(names []string) []string {
	quoted := make([]string, len(names))
	for i, name := range names {
		quoted[i] = fmt.Sprintf("`%s`", name)
	}
	return quoted
}

func tagList(names []string) string {
	quoted := make([]string, len(names))
	for i, name := range names {
		quoted[i] = fmt.Sprintf("`<%s>`", name)
	}
	return strings.Join(quoted, ", ")
}
