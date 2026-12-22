package main

import (
	"bytes"
	"flag"
	"fmt"
	"os/exec"
	"path"
	"sort"
	"strconv"
	"strings"
)

// The docs-only fast path: a PR whose every change is an inert doc skips the light lane, and the
// `changes` job runs the docs checks itself. `DETAILS.md` § The docs-only fast path has the
// argument; this file decides the class, for `changes` and again for `CI OK`.

// docsOnlyFilter is the `ci.yml` filter that defines the class from the outside: it matches every
// path EXCEPT the docs allowlisted in it, so an unlisted path is never a doc.
const docsOnlyFilter = "beyond-docs"

// lightFilter is the light lane's catch-all gate, the lane the docs step stands in for. A docs
// change matches it like any change does, so it alone doesn't disqualify one.
const lightFilter = "light"

// docsOnlyOutput and docsCheckedOutput are the `changes` outputs carrying the claim and the docs
// step's outcome.
const (
	docsOnlyOutput    = "docs-only"
	docsCheckedOutput = "docs-checked"
)

// change is one path a commit changes against its base. A rename is a deletion plus an addition.
type change struct {
	status byte   // git's status letter: A, M, D, T
	mode   string // the new side's mode, `000000` for a deletion
	object string
	path   string
}

// regular: the new side is a plain, non-executable file, not a deletion, a symlink, or a submodule.
func (c change) regular() bool { return c.mode == "100644" }

// file: the new side is a file at all, executable or not.
func (c change) file() bool { return c.mode == "100644" || c.mode == "100755" }

// delta is everything a PR changes, with the new content of each changed file.
type delta struct {
	changes []change
	heads   map[string]string // path → content, for `file` changes
}

// docsOnly says whether every change is an edited or new doc that nothing but the docs step's
// checks reads, and why not when it isn't. It fails closed: a path has to be allowlisted (absent
// from `docsOnlyFilter`) AND unread by every lane's filter, and a deletion, a rename, or an odd
// mode disqualifies, since other checks do name docs by path (the website's trust source map).
func docsOnly(cfg *config, d delta) (bool, string) {
	class, ok := cfg.filters[docsOnlyFilter]
	if !ok {
		return false, "no `" + docsOnlyFilter + "` filter defines the class"
	}
	if len(d.changes) == 0 {
		return false, "nothing changed"
	}
	var names []string
	for name := range cfg.filters {
		if name != docsOnlyFilter && name != lightFilter {
			names = append(names, name)
		}
	}
	sort.Strings(names)
	for _, c := range d.changes {
		switch {
		case class.matches(c.path, cfg.quant):
			return false, c.path + " isn't an allowlisted doc"
		case (c.status != 'A' && c.status != 'M') || !c.regular():
			return false, fmt.Sprintf("%s isn't a plain edit or a new file (%c, mode %s)", c.path, c.status, c.mode)
		}
		for _, name := range names {
			if cfg.filters[name].matches(c.path, cfg.quant) {
				return false, fmt.Sprintf("the `%s` filter reads %s", name, c.path)
			}
		}
		if why := scorecardReads(c, d.heads[c.path]); why != "" {
			return false, c.path + " has " + why
		}
	}
	return true, fmt.Sprintf("all %d changed files are docs nothing else reads", len(d.changes))
}

// mayRunDocsOnly: the fast path is for this repo's own people's pull requests. A fork's or a
// bot's takes the ordinary lanes, and a push, a dispatch, or a full run never skips on it.
func (c runContext) mayRunDocsOnly() bool {
	return c.event == "pull_request" && !c.runAll &&
		prAuthor{headRepo: c.headRepo, authorType: c.authorType, author: c.author}.trustedIn(c.repo)
}

// verifyDocsOnly is `CI OK`'s side: a docs-only claim passes only when `changes` succeeded, its
// docs step ran, the run may take the fast path, and this job's own reading of the commit agrees.
// It returns whether the claim is proven, and what's wrong with a claim that isn't.
func verifyDocsOnly(cfg *config, needs map[string]jobNeed, ctx runContext, read func() (delta, error)) (proven bool, problem string) {
	changes := needs[changesJobID]
	if changes.Outputs[docsOnlyOutput] != "true" {
		return false, ""
	}
	switch {
	case changes.Result != "success":
		return false, "`changes` claims a docs-only change but didn't succeed"
	case changes.Outputs[docsCheckedOutput] != "success":
		return false, fmt.Sprintf("`changes` claims a docs-only change, but its docs checks ended %q", changes.Outputs[docsCheckedOutput])
	case !ctx.mayRunDocsOnly():
		return false, "`changes` claims a docs-only change in a run that can't take the fast path"
	}
	d, err := read()
	if err != nil {
		return false, fmt.Sprintf("`changes` claims a docs-only change, and this job couldn't read the change: %v", err)
	}
	if ok, why := docsOnly(cfg, d); !ok {
		return false, "`changes` claims a docs-only change, but " + why
	}
	return true, ""
}

// Scorecard's binary extensions and the shells it parses (scorecard v5.5.0,
// `checks/raw/binary_artifact.go` and `shell_download_validate.go`), matched lowercased.
var scorecardExts = extSet(
	"crx deb dex dey elf o a so macho iso class jar bundle dylib lib msi dll drv efi exe ocx pyc pyo par rpm wasm whl",
	"sh bash mksh ksh zsh ash dash",
)

func extSet(lists ...string) map[string]bool {
	set := map[string]bool{}
	for _, l := range lists {
		for _, e := range strings.Fields(l) {
			set["."+e] = true
		}
	}
	return set
}

// scorecardWindow is how much of a file Scorecard's binary detection reads.
const scorecardWindow = 1024

// scorecardReads says why Scorecard's content-based checks read a changed file, or "". No path
// filter can: Binary-Artifacts and Pinned-Dependencies look at EVERY file, a binary by magic bytes
// or extension and a shell script by extension or shebang. A deleted or renamed-away one counts by
// name, since it can make an accepted finding stale. The path-based half is `ci.yml`'s `scorecard`
// filter.
func scorecardReads(c change, content string) string {
	lower := strings.ToLower(c.path)
	switch {
	case scorecardExts[path.Ext(lower)]:
		return "a binary or shell extension"
	case strings.Contains(lower, "dockerfile"), strings.HasPrefix(lower, ".github/"):
		return "a Dockerfile or workflow path"
	case !c.file():
		return ""
	case strings.HasPrefix(content, "#!"):
		return "a shebang"
	case strings.Contains(content[:min(len(content), scorecardWindow)], "\x00"):
		return "binary content"
	}
	return ""
}

// readDelta reads what head changes against base, content included. In CI the checkout is a
// blobless one holding the merge commit and its parents, so the base's tree is there and the
// changed blobs come from origin, in one batch.
func readDelta(dir, base, head string) (delta, error) {
	raw, err := gitOutput(dir, nil, "diff-tree", "-r", "-z", "--raw", "--no-renames", "--no-abbrev", base, head)
	if err != nil {
		return delta{}, err
	}
	changes, err := parseRawDiff(raw)
	if err != nil {
		return delta{}, err
	}
	// `git diff` fetches every blob it lacks at once; `cat-file` would fetch them one by one.
	if _, err := gitOutput(dir, nil, "diff", "--numstat", "--no-renames", base, head); err != nil {
		return delta{}, err
	}
	heads, err := readBlobs(dir, changes)
	return delta{changes: changes, heads: heads}, err
}

// parseRawDiff reads `git diff-tree --raw -z`: `:<old mode> <new mode> <old id> <new id> <status>`
// NUL `<path>` NUL.
func parseRawDiff(raw []byte) ([]change, error) {
	fields := strings.Split(strings.TrimSuffix(string(raw), "\x00"), "\x00")
	if len(fields) == 1 && fields[0] == "" {
		return nil, nil
	}
	if len(fields)%2 != 0 {
		return nil, fmt.Errorf("unexpected git diff-tree output: %d fields", len(fields))
	}
	var out []change
	for i := 0; i < len(fields); i += 2 {
		meta := strings.Fields(strings.TrimPrefix(fields[i], ":"))
		if len(meta) != 5 || meta[4] == "" || fields[i+1] == "" {
			return nil, fmt.Errorf("unexpected git diff-tree record %q", fields[i])
		}
		out = append(out, change{status: meta[4][0], mode: meta[1], object: meta[3], path: fields[i+1]})
	}
	return out, nil
}

// readBlobs reads the new content of every changed file through one `git cat-file --batch`.
func readBlobs(dir string, changes []change) (map[string]string, error) {
	var ids bytes.Buffer
	var paths []string
	for _, c := range changes {
		if c.file() {
			fmt.Fprintln(&ids, c.object)
			paths = append(paths, c.path)
		}
	}
	heads := map[string]string{}
	if len(paths) == 0 {
		return heads, nil
	}
	out, err := gitOutput(dir, &ids, "cat-file", "--batch")
	if err != nil {
		return nil, err
	}
	for _, p := range paths {
		header, rest, ok := bytes.Cut(out, []byte{'\n'})
		f := strings.Fields(string(header))
		if !ok || len(f) != 3 || f[1] != "blob" {
			return nil, fmt.Errorf("unexpected git cat-file header %q for %s", header, p)
		}
		size, err := strconv.Atoi(f[2])
		if err != nil || size < 0 || len(rest) < size+1 {
			return nil, fmt.Errorf("git cat-file cut %s short", p)
		}
		heads[p] = string(rest[:size])
		out = rest[size+1:]
	}
	return heads, nil
}

func gitOutput(dir string, stdin *bytes.Buffer, command string, args ...string) ([]byte, error) {
	cmd := exec.Command("git", append([]string{command}, args...)...)
	cmd.Dir = dir
	if stdin != nil {
		cmd.Stdin = stdin
	}
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		return nil, fmt.Errorf("git %s: %v: %s", command, err, strings.TrimSpace(stderr.String()))
	}
	return out, nil
}

// runDelta is `changes`' look at the PR's own files: `docs-only` and `scorecard` (whether
// Scorecard's content checks read a changed file). Any trouble reading the change means the
// ordinary lanes, Scorecard included.
func runDelta(args []string) error {
	fs := flag.NewFlagSet("delta", flag.ExitOnError)
	c := addCommon(fs, true)
	base := fs.String("base", "HEAD^1", "what the change is measured against (a PR's merge commit: its first parent)")
	_ = fs.Parse(args)
	docs, scorecard := false, true
	d, err := readDelta(c.dir, *base, c.rev)
	if err != nil {
		fmt.Printf("::warning::Couldn't read what this PR changes, so the ordinary lanes run, Scorecard included: %v\n", err)
	} else {
		scorecard = false
		for _, ch := range d.changes {
			if why := scorecardReads(ch, d.heads[ch.path]); why != "" {
				fmt.Printf("%s has %s, which Scorecard's file checks read; running Scorecard.\n", ch.path, why)
				scorecard = true
				break
			}
		}
		if docs, err = c.docsOnlyHere(d); err != nil {
			return err
		}
	}
	if err := writeOutput(docsOnlyOutput, strconv.FormatBool(docs)); err != nil {
		return err
	}
	return writeOutput("scorecard", strconv.FormatBool(scorecard))
}

func (c *commonFlags) docsOnlyHere(d delta) (bool, error) {
	if !c.ctx.mayRunDocsOnly() {
		fmt.Println("Not a person's pull request from a branch of this repo, so the ordinary lanes run.")
		return false, nil
	}
	t, err := loadGitTree(c.dir, c.rev)
	if err != nil {
		return false, err
	}
	cfg, err := loadConfig(t)
	if err != nil {
		return false, err
	}
	docs, why := docsOnly(cfg, d)
	if docs {
		fmt.Printf("A docs-only change (%s): this job checks the docs, and every lane skips.\n", why)
	} else {
		fmt.Printf("Not a docs-only change: %s.\n", why)
	}
	return docs, nil
}

// runDocsOnly answers the same question off CI, for `pnpm land`: it prints `true` or `false`, then
// why. A guess for speed only; CI decides again from its own checkout.
func runDocsOnly(args []string) error {
	fs := flag.NewFlagSet("docs-only", flag.ExitOnError)
	c := addCommon(fs, false)
	base := fs.String("base", "origin/main", "what the change is measured against")
	_ = fs.Parse(args)
	t, err := loadGitTree(c.dir, c.rev)
	if err != nil {
		return err
	}
	cfg, err := loadConfig(t)
	if err != nil {
		return err
	}
	d, err := readDelta(c.dir, *base, c.rev)
	if err != nil {
		return err
	}
	docs, why := docsOnly(cfg, d)
	fmt.Printf("%v\n%s\n", docs, why)
	return nil
}
