package checks

import (
	"strings"
	"testing"
)

// A test gate covers the item it decorates and nothing after it. Three scanners skip these regions,
// so a gate on a struct field that ran on to the next `{…}` hid production code from all of them.
func TestFindRustTestRegions_EndWithTheirItem(t *testing.T) {
	for name, source := range map[string]string{
		"a struct field":       "struct S {\n    #[cfg(test)]\n    hook: Map<u8, Fake>,\n    x: u8,\n}\nfn live() { PROD }",
		"a last field":         "struct S {\n    #[cfg(test)]\n    hook: Fake\n}\nfn live() { PROD }",
		"a field value":        "fn f() -> S {\n    S {\n        #[cfg(test)]\n        hook: Fake::new(1, 2),\n        x: { PROD },\n    }\n}",
		"a match arm":          "fn f(x: E) { match x {\n    #[cfg(test)]\n    E::A => Fake,\n    E::B => { PROD }\n} }",
		"an enum variant":      "enum E {\n    #[cfg(test)]\n    Fake(u8),\n    B,\n}\nfn live() { PROD }",
		"a module's body":      "#[cfg(test)]\nmod tests { Fake }\nfn live() { PROD }",
		"a file's module line": "#[cfg(test)]\nmod tests;\nfn live() { PROD }",
		"a test function":      "#[tokio::test(flavor = \"multi_thread\")]\nasync fn t(a: [u8; 4]) { Fake }\nfn live() { PROD }",
		"a grouped import":     "#[cfg(test)]\nuse x::{Fake, Y};\nfn live() { PROD }",
	} {
		t.Run(name, func(t *testing.T) {
			masked, _ := maskRustSource(source)
			regions := findRustTestRegions(masked)
			if inRegions(regions, strings.Index(source, "PROD")) {
				t.Errorf("production code reads as test code: %v", regions)
			}
			if fake := strings.Index(source, "Fake"); fake >= 0 && !inRegions(regions, fake) {
				t.Errorf("test code reads as production code: %v", regions)
			}
		})
	}
}
