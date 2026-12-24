package main

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"sort"
	"strings"

	"go.yaml.in/yaml/v4"
)

// The lanes share one workflow, so hashing it whole would rerun every lane on an edit to any job
// in it. A lane's definition there is only its own part: the job that calls it and every job that
// one needs, `changes` (it decides whether the lane runs, and with what), `CI OK` (it judges the
// lane), and every top-level key but `jobs` (triggers, permissions, concurrency, env, defaults).
//
// The part is hashed as GitHub reads it: the parsed nodes, so a comment or a reflowed line leaves
// it alone, while anything that reaches the runner moves it. Each node goes in with its kind, tag,
// style, and value, each collection with its length, and an alias as what it points at, so two
// texts that hash alike hold the same keys, the same values, and the same order. Style is there so
// that `'true'` and `true` differ whatever a parser makes of them. A comment inside a block scalar
// (a `run:` script, the `filters:` block) is part of the value and moves it.

// readsWholeWorkflow reports whether a lane reads the lanes' workflow as a file: one of its
// filters covers it with a glob, like the light lane's `**`. A filter that names the file outright
// only asks to run on its edits, and the lane's part decides whether they concern it.
func readsWholeWorkflow(c *config, l lane) bool {
	for _, name := range l.filters {
		f := c.filters[name]
		if !f.matches(c.workflow, c.quant) {
			continue
		}
		named := false
		for _, g := range f.patterns {
			if g.negated {
				continue
			}
			if g.raw == c.workflow {
				named = true
			} else if g.matchesBody(c.workflow) {
				return true
			}
		}
		if !named {
			return true // matched some other way (a negated pattern under another quantifier)
		}
	}
	return false
}

// workflowPart is the lane's part of the workflow as one input, its object ID a hash of the part.
func workflowPart(c *config, l lane) entry {
	jobs := append([]string{c.changesJob, gateJobID}, l.jobs...)
	sort.Strings(jobs)
	wanted := map[string]bool{}
	for _, id := range jobs {
		wanted[id] = true
	}
	h := sha256.New()
	for key, value := range mapPairs(c.doc) {
		if key != "jobs" {
			writeScalar(h, "key", key)
			writeNode(h, value)
			continue
		}
		for id, job := range mapPairs(value) {
			if wanted[id] {
				writeScalar(h, "job", id)
				writeNode(h, job)
			}
		}
	}
	return entry{mode: "part", typ: "yaml", object: hex.EncodeToString(h.Sum(nil)), path: c.workflow + "#" + strings.Join(jobs, ",")}
}

// writeNode writes a node so that no two different ones write the same bytes.
func writeNode(w io.Writer, n *yaml.Node) {
	n = deref(n)
	if n == nil {
		_, _ = fmt.Fprint(w, "null;")
		return
	}
	// The tag is what the value resolves to (`true` is `!!bool`), and Style its quoting.
	_, _ = fmt.Fprintf(w, "%d %d %d ", n.Kind, n.Style, len(n.Content))
	writeScalar(w, n.ShortTag(), n.Value)
	for _, c := range n.Content {
		writeNode(w, c)
	}
}

// writeScalar writes a value with its length, so it can't run into what follows.
func writeScalar(w io.Writer, kind, value string) {
	_, _ = fmt.Fprintf(w, "%s %d:%s;", kind, len(value), value)
}
