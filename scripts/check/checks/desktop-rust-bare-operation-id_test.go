package checks

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// runBareOperationIDOn writes the files (under the app's `src/`) and a budget into a temp repo
// and runs the check, as a local run. It answers the allowlist as the run left it, too.
func runBareOperationIDOn(t *testing.T, files map[string]string, budget map[string]int) (CheckResult, string, error) {
	t.Helper()
	root := t.TempDir()
	seedAppFixtureWorkspace(t, root)
	for rel, body := range files {
		mustWrite(t, filepath.Join(root, "apps", "desktop", "src-tauri", "src", rel), body)
	}
	allowlistPath := filepath.Join(root, bareOperationIDAllowlistRelPath)
	if budget != nil {
		if err := os.MkdirAll(filepath.Dir(allowlistPath), 0o755); err != nil {
			t.Fatalf("mkdir: %v", err)
		}
		if err := writeJSONAllowlist(allowlistPath, bareOperationIDAllowlist{Comment: "test", Files: budget}); err != nil {
			t.Fatalf("write allowlist: %v", err)
		}
	}
	res, err := RunBareOperationID(&CheckContext{RootDir: root})
	written, _ := os.ReadFile(allowlistPath)
	return res, string(written), err
}

func TestBareOperationID_FlagsAnIDDeclaredAsText(t *testing.T) {
	for name, body := range map[string]string{
		"param":         "fn f(op_id: &str) {}\n",
		"long_name":     "fn f(operation_id: String) {}\n",
		"listing":       "fn f(listing_id: &str) {}\n",
		"lifetime":      "struct S<'a> {\n    op_id: &'a str,\n}\n",
		"optional":      "struct S {\n    operation_id: Option<String>,\n}\n",
		"prefixed":      "struct S {\n    inverse_op_id: String,\n}\n",
		"plain_derive":  "#[derive(Debug, Clone)]\nstruct S {\n    op_id: String,\n}\n",
		"after_wire":    "#[derive(Serialize)]\nstruct W {\n    op_id: String,\n}\nstruct S {\n    op_id: String,\n}\n",
		"command_body":  "#[tauri::command]\nfn f(op_id: OperationId) {\n    let op_id: String = op_id.to_string();\n}\n",
		"after_a_test":  "#[cfg(test)]\nfn t() {}\nfn f(op_id: &str) {}\n",
		"wrapped_param": "fn f(\n    a: u8,\n    op_id: &str,\n) {}\n",
	} {
		t.Run(name, func(t *testing.T) {
			_, _, err := runBareOperationIDOn(t, map[string]string{"x.rs": body}, nil)
			if err == nil || !strings.Contains(err.Error(), "found 1 bare id") {
				t.Fatalf("expected one site flagged, got %v", err)
			}
		})
	}
}

func TestBareOperationID_LetsTheWireTestsAndTypedIDsPass(t *testing.T) {
	for name, files := range map[string]map[string]string{
		"typed":        {"x.rs": "fn f(op_id: &OperationId, listing_id: ListingId) {}\n"},
		"serde_struct": {"x.rs": "#[derive(Debug, Serialize, specta::Type)]\n#[serde(rename_all = \"camelCase\")]\npub struct S {\n    /// It's text.\n    pub op_id: String,\n}\n"},
		"wire_variant": {"x.rs": "#[derive(Deserialize)]\nenum E {\n    A,\n    Gone { listing_id: String },\n}\n"},
		"command":      {"x.rs": "#[tauri::command]\n#[specta::specta]\npub async fn f(\n    operation_id: String,\n) -> bool {\n    true\n}\n"},
		"test_mod":     {"x.rs": "#[cfg(test)]\nmod tests {\n    fn f(op_id: &str) {}\n}\n"},
		"test_file":    {"x_tests.rs": "fn f(op_id: &str) {}\n"},
		"comment":      {"x.rs": "// fn f(op_id: &str) {}\n"},
		"other_id":     {"x.rs": "fn f(drop_id: &str, volume_id: String) {}\n"},
		"literal":      {"x.rs": "fn f() -> W {\n    W { op_id: String::new() }\n}\n"},
	} {
		t.Run(name, func(t *testing.T) {
			res, _, err := runBareOperationIDOn(t, files, nil)
			if err != nil || res.Code != ResultSuccess {
				t.Fatalf("expected success, got %v / %+v", err, res)
			}
		})
	}
}

func TestBareOperationID_TheBudgetHoldsAndOnlyShrinks(t *testing.T) {
	const file = "apps/desktop/src-tauri/src/x.rs"
	two := map[string]string{"x.rs": "fn f(op_id: &str) {}\nfn g(op_id: &str) {}\n"}
	if _, _, err := runBareOperationIDOn(t, two, map[string]int{file: 2}); err != nil {
		t.Fatalf("a file within its budget passes, got %v", err)
	}
	if _, _, err := runBareOperationIDOn(t, two, map[string]int{file: 1}); err == nil {
		t.Fatal("a file over its budget fails")
	}
	_, written, err := runBareOperationIDOn(t, two, map[string]int{file: 5, "gone.rs": 1})
	if err != nil || !strings.Contains(written, "x.rs\": 2") || strings.Contains(written, "gone.rs") {
		t.Fatalf("expected the budget ratcheted to 2 and the dead entry gone, got %v:\n%s", err, written)
	}
}
