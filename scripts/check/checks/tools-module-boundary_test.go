package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func runToolsBoundaryOn(t *testing.T, files map[string]string) (CheckResult, error) {
	t.Helper()
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	srcDir := filepath.Join(root, "apps", "desktop", "src-tauri", "src")
	baseline := map[string]string{
		"tools/mod.rs": "pub mod read;\n",
		"mcp/mod.rs":   "mod server;\n",
	}
	for rel, body := range files {
		baseline[rel] = body
	}
	for rel, body := range baseline {
		full := filepath.Join(srcDir, rel)
		if inCrate, ok := strings.CutPrefix(rel, "tools/"); ok {
			full = filepath.Join(root, "crates", "cmdr-tools", "src", inCrate)
		}
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatalf("mkdir: %v", err)
		}
		if err := os.WriteFile(full, []byte(body), 0o644); err != nil {
			t.Fatalf("write: %v", err)
		}
	}
	return RunToolsModuleBoundary(&CheckContext{RootDir: root})
}

func TestToolsBoundary_FlagsAnAgentImportInMcp(t *testing.T) {
	_, err := runToolsBoundaryOn(t, map[string]string{
		"mcp/server.rs": "use crate::agent::types::TurnOrigin;\n",
	})
	if err == nil || !strings.Contains(err.Error(), "mcp/server.rs:1") {
		t.Fatalf("expected a violation at mcp/server.rs:1, got %v", err)
	}
}

func TestToolsBoundary_FlagsAnInlineAgentPathInMcp(t *testing.T) {
	_, err := runToolsBoundaryOn(t, map[string]string{
		"mcp/auth.rs": "fn f() { crate::agent::prompts::followup(); }\n",
	})
	if err == nil {
		t.Fatal("expected a violation: `mcp` may name no `agent` module at all")
	}
}

func TestToolsBoundary_FlagsEveryAgentImportInTools(t *testing.T) {
	for name, source := range map[string]string{
		"path":        "use crate::agent::wake::job;\n",
		"inline path": "fn f() { crate::agent::llm::types::render(); }\n",
		"bare module": "use crate::agent;\n",
		"brace group": "use crate::agent::{types::x, wake::y};\n",
		"multi-line":  "use crate::agent::{\n    types::A,\n    outcomes::B,\n};\n",
		"nested":      "use crate::agent::llm::{types::A, fake::B};\n",
		"root group":  "use crate::{agent, location};\n",
		"relative":    "use super::super::agent::wake::job;\n",
	} {
		t.Run(name, func(t *testing.T) {
			_, err := runToolsBoundaryOn(t, map[string]string{"tools/read/a.rs": source})
			if err == nil {
				t.Fatalf("expected a violation for %q", source)
			}
		})
	}
}

// The modules below both share a prefix with `agent`, and a tool may name them.
func TestToolsBoundary_AcceptsWhatSitsBelowBoth(t *testing.T) {
	for _, source := range []string{
		"use crate::agent_memory::store_for;\n",
		"use cmdr_main_db::proposals::OpSelection;\n",
		"use crate::suggested_ops::source_runs_as;\n",
		"use crate::{agent_memory, suggested_ops};\n",
	} {
		result, err := runToolsBoundaryOn(t, map[string]string{"tools/read/a.rs": source})
		if err != nil {
			t.Fatalf("%q should pass, got %v", source, err)
		}
		if !strings.Contains(result.Message, "boundary holds") {
			t.Fatalf("unexpected message %q", result.Message)
		}
	}
}

func TestToolsBoundary_FlagsATransportImportInTools(t *testing.T) {
	for _, source := range []string{
		"use crate::mcp::config::DEFAULT_PORT;\n",
		"use crate::{location, mcp};\n",
	} {
		if _, err := runToolsBoundaryOn(t, map[string]string{"tools/a.rs": source}); err == nil {
			t.Fatalf("expected a violation for %q", source)
		}
	}
}

func TestToolsBoundary_LetsMcpNameItselfAndIgnoresComments(t *testing.T) {
	_, err := runToolsBoundaryOn(t, map[string]string{
		"mcp/tests/a.rs":   "use crate::mcp::protocol::McpRequest;\n",
		"mcp/server.rs":    "// See `crate::agent::tool_gate`.\nuse crate::tools::get_all_tools;\n",
		"tools/actions.rs": "/// Reached from `crate::agent::wake`, and `crate::mcp::server` carries it.\nfn f() {}\n",
	})
	if err != nil {
		t.Fatalf("expected a pass, got %v", err)
	}
}

func TestToolsBoundary_ReportsTheLineAfterAComment(t *testing.T) {
	_, err := runToolsBoundaryOn(t, map[string]string{
		"mcp/server.rs": "// a comment\n\nuse crate::agent::types::TurnOrigin;\n",
	})
	if err == nil || !strings.Contains(err.Error(), "mcp/server.rs:3") {
		t.Fatalf("expected a violation at line 3, got %v", err)
	}
}

func TestToolsBoundary_FailsWhenAModuleHasMovedAway(t *testing.T) {
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	mustWrite(t, filepath.Join(root, "apps", "desktop", "src-tauri", "src", "mcp", "mod.rs"), "mod server;\n")
	if _, err := RunToolsModuleBoundary(&CheckContext{RootDir: root}); err == nil {
		t.Fatal("expected a failure when `tools/` isn't there to scan")
	}
}
