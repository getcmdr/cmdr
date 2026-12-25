package checks

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// switchedProgram is a real Rust program with a property per kind of code a
// switch has to hold: a method's match arm, a generic body, an `async` one that
// moves its argument, and a function edited by two mutants.
const switchedProgram = `use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

const STEP: u32 = 2;

struct Gate;

impl Gate {
    fn opens(&self, code: u32) -> bool {
        match code {
            0 | 1 => true, // not "fn {"
            _ => false,
        }
    }
}

fn largest<T: PartialOrd + Copy>(items: &[T]) -> Option<T> {
    let mut best = *items.first()?;
    for &item in items {
        if item > best {
            best = item;
        }
    }
    Some(best)
}

async fn shout(text: String) -> String {
    let loud = text.to_uppercase();
    drop(text);
    loud
}

const fn doubled(n: u32) -> u32 {
    n * 2
}

fn never_called() -> u32 {
    7
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("gate") => assert!(Gate.opens(1) && !Gate.opens(2), "the gate is wrong"),
        Some("largest") => assert_eq!(largest(&[3, 9, 4]), Some(9), "not the largest"),
        Some("shout") => {
            let mut shouted = pin!(shout("hey".to_string()));
            let Poll::Ready(loud) = shouted.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
                panic!("never awaits")
            };
            assert_eq!(loud, "HEY", "not loud");
        }
        Some("doubled") => assert_eq!(doubled(STEP), 4, "not doubled"),
        Some("idle") => {
            let _: fn() -> u32 = never_called;
        }
        _ => panic!("no such property"),
    }
}
`

func switchedRecord(property, find, replace, expect string) mutantRecord {
	return mutantRecord{Property: "rust:" + property, Why: "a bug", File: "src/main.rs", Find: find, Replace: replace, Expect: expect}
}

// killSwitchedProgram runs records against switchedProgram with a real compiler.
// It returns the failures, and one line per build saying how it went.
func killSwitchedProgram(t *testing.T, records ...mutantRecord) (failures, builds []string) {
	t.Helper()
	if _, err := exec.LookPath("rustc"); err != nil {
		t.Skip("no rustc on PATH")
	}
	repo := repoRootForTest(t) // where rustup finds the pinned toolchain
	tree := t.TempDir()
	writeTestFile(t, tree, "src/main.rs", switchedProgram)
	program := filepath.Join(tree, "program.exe")
	kind := propertyKind{
		name: "rust",
		build: func(tree string, _ []mutantRecord) error {
			args := append(strings.Fields(mutantSwitchRustflags), "--edition", "2024", "-D", "warnings", "-A", "dead_code",
				"-o", program, filepath.Join(tree, "src", "main.rs"))
			cmd := exec.Command("rustc", args...)
			cmd.Dir = repo
			output, err := RunCommand(cmd, true)
			if err != nil {
				return fmt.Errorf("%s", output)
			}
			return nil
		},
		run: func(_ string, r mutantRecord, env []string) (mutantRun, error) {
			_, name := r.kindAndName()
			cmd := exec.Command(program, name)
			cmd.Env = append(noMutantOn(), env...)
			return runMutantCatcher(cmd)
		},
	}
	failures = killMutants(tree, []propertyKind{kind}, records, func(line string) {
		if strings.Contains(line, "built with") || strings.Contains(line, "didn't build with") {
			fields := strings.Split(strings.TrimSpace(line), ": ") // kind, outcome, time
			builds = append(builds, fields[1])
		}
	})
	if after, err := os.ReadFile(filepath.Join(tree, "src", "main.rs")); err != nil || string(after) != switchedProgram {
		t.Errorf("the tree kept a mutant (%v)", err)
	}
	return failures, builds
}

func wantBuilds(t *testing.T, got []string, want ...string) {
	t.Helper()
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Errorf("builds:\n  got  %q\n  want %q", got, want)
	}
}

func TestSwitchedMutants_ShareOneBuild(t *testing.T) {
	// A switch a shell left on must not reach the runs without a mutant.
	t.Setenv(mutantSwitchEnv, "1")
	failures, builds := killSwitchedProgram(t,
		switchedRecord("gate", "0 | 1 => true", "0 | 1 | 2 => true", "the gate is wrong"),
		switchedRecord("gate", "_ => false", "_ => code == 2", "the gate is wrong"),
		switchedRecord("largest", "if item > best {", "if item < best {", "not the largest"),
		switchedRecord("shout", "let loud = text.to_uppercase();", "let loud = text.clone();", "not loud"),
	)
	if len(failures) > 0 {
		t.Errorf("every mutant should be caught, got:\n%s", strings.Join(failures, "\n"))
	}
	wantBuilds(t, builds, "built with 4 switched mutants")
}

func TestSwitchedMutants_ASurvivorIsReported(t *testing.T) {
	failures, _ := killSwitchedProgram(t,
		switchedRecord("gate", "0 | 1 => true", "1 | 0 => true", "the gate is wrong"),
		switchedRecord("largest", "if item > best {", "if item < best {", "not the largest"),
	)
	if len(failures) != 1 || !strings.Contains(failures[0], "SURVIVED") || !strings.Contains(failures[0], "rust:gate") {
		t.Errorf("want the gate's harmless mutant alone reported as surviving, got %q", failures)
	}
}

// A switch nothing reached proves nothing either way, so it's neither a survivor
// nor a catch.
func TestSwitchedMutants_ASwitchThatNeverTookEffectFails(t *testing.T) {
	failures, _ := killSwitchedProgram(t, switchedRecord("idle", "7", "8", "anything"))
	if len(failures) != 1 || !strings.Contains(failures[0], "NEVER TOOK EFFECT") {
		t.Errorf("want the unreached mutant reported as such, got %q", failures)
	}
}

func TestSwitchedMutants_AChangeNoSwitchCanHoldGetsItsOwnBuild(t *testing.T) {
	failures, builds := killSwitchedProgram(t,
		switchedRecord("doubled", "n * 2", "n * 3", "not doubled"),
		switchedRecord("doubled", "STEP: u32 = 2", "STEP: u32 = 5", "not doubled"),
		switchedRecord("gate", "_ => false", "_ => true", "the gate is wrong"),
	)
	if len(failures) > 0 {
		t.Errorf("every mutant should be caught, got:\n%s", strings.Join(failures, "\n"))
	}
	wantBuilds(t, builds, "built with 1 switched mutant", "built with no mutant")
}

// One mutant that doesn't compile takes the shared build down, and must cost the
// others nothing but time.
func TestSwitchedMutants_OneThatDoesNotCompileIsFoundAndReported(t *testing.T) {
	failures, builds := killSwitchedProgram(t,
		switchedRecord("gate", "_ => false", "_ => true", "the gate is wrong"),
		switchedRecord("largest", "if item > best {", "if item > nothing_named_this {", "not the largest"),
		switchedRecord("shout", "let loud = text.to_uppercase();", "let loud = text.clone();", "not loud"),
	)
	if len(failures) != 1 || !strings.Contains(failures[0], "the mutant doesn't run") || !strings.Contains(failures[0], "nothing_named_this") {
		t.Errorf("want the one that doesn't compile alone, with the compiler's words, got %q", failures)
	}
	wantBuilds(t, builds,
		"didn't build with 3 switched mutants", "built with no mutant",
		"built with 1 switched mutant",
		"didn't build with 2 switched mutants", "didn't build with 1 switched mutant", "built with 1 switched mutant",
		"built with no mutant")
}

func TestMutantSwitchSpot_SaysWhyAChangeNeedsItsOwnBuild(t *testing.T) {
	source := `const LIMIT: usize = 3;
fn takes(call: fn(u32) -> u32) -> [u8; 4] where u32: Copy { let brace = "}"; [b'{'; 4] }
trait Named { fn name(&self) -> &str; }
pub(crate) const fn fixed() -> u32 { 1 }
fn items() -> impl Iterator<Item = u32> { (0..3).filter(|n| *n > 1) }
fn outer() -> u32 { fn inner() -> u32 { 41 } inner() + 1 }
`
	for _, tc := range []struct{ name, find, replace, why, body string }{
		{"a constant", "= 3;", "= 4;", "outside a function's body", ""},
		{"a signature", "fn name(&self)", "fn name(&mut self)", "outside a function's body", ""},
		{"a const fn", " 1 ", " 2 ", "`const fn`", ""},
		{"an opaque return type", "*n > 1", "*n > 2", "`impl` type", ""},
		{"a brace too many", "[b'{'; 4]", "[0; 4] }", "where its function ends", ""},
		{"code beside braces in literals", "[b'{'; 4]", "[b'}'; 4]", "", `{ let brace = "}"; [b'{'; 4] }`},
		{"a nested function", "41", "40", "", "{ fn inner() -> u32 { 41 } inner() + 1 }"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			spot, err := mutantSwitchSpot(source, mutantRecord{Find: tc.find, Replace: tc.replace})
			if tc.why != "" {
				if err == nil || !strings.Contains(err.Error(), tc.why) {
					t.Errorf("want a refusal saying %q, got %v", tc.why, err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if body := source[spot.open : spot.end+1]; body != tc.body {
				t.Errorf("switches %q, want %q", body, tc.body)
			}
		})
	}
}

// Switched code that got out of the mirror must not build.
func TestSwitchedCode_RefusesABuildWithoutItsCfg(t *testing.T) {
	if _, err := exec.LookPath("rustc"); err != nil {
		t.Skip("no rustc on PATH")
	}
	switched, err := switchMutants(switchedProgram, []numberedMutant{{number: 1, mutantRecord: switchedRecord("gate", "_ => false", "_ => true", "")}})
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	writeTestFile(t, dir, "main.rs", switched)
	cmd := exec.Command("rustc", "--edition", "2024", "--emit", "metadata", "--out-dir", dir, filepath.Join(dir, "main.rs"))
	cmd.Dir = repoRootForTest(t)
	output, err := RunCommand(cmd, true)
	if err == nil || !strings.Contains(output, "belongs in the property-mutants mirror") {
		t.Errorf("want the build refused by the switch itself, got %v:\n%s", err, output)
	}
}
