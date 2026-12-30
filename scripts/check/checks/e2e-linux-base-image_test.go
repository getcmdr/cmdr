package checks

import (
	"crypto/sha256"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

const e2eBaseImageScript = "../../../apps/desktop/test/e2e-linux/base-image.sh"

// fakeRegistryCurl stands in for `curl`: it answers the token request with $FAKE_TOKEN and the
// manifest request with $FAKE_STATUS, fails like a timeout on `timeout`, and logs each URL.
const fakeRegistryCurl = `#!/usr/bin/env bash
for arg in "$@"; do [[ "$arg" == https://* ]] && url="$arg"; done
echo "$url" >>"$FAKE_LOG"
answer="$FAKE_STATUS"
[[ "$url" == */token?* ]] && answer="$FAKE_TOKEN"
[[ "$answer" == timeout ]] && exit 28
printf '%s' "$answer"
`

func e2eBaseImageTag(t *testing.T) string {
	t.Helper()
	dockerfile, err := os.ReadFile("../../../apps/desktop/test/e2e-linux/docker/Dockerfile.base")
	if err != nil {
		t.Fatal(err)
	}
	return fmt.Sprintf("%x", sha256.Sum256(dockerfile))[:12]
}

// `ci.yml` skips the base image job only on `present`, so nothing but a plain 200 may say it.
func TestE2EBaseImageLookup(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("the lookup runs in CI on Linux")
	}
	const token = `{"token":"t"}`
	for _, c := range []struct{ name, token, status, want string }{
		{"there", token, "200", "present"},
		{"not there", token, "404", "missing"},
		{"refused", token, "403", "unclear"},
		{"registry down", token, "503", "unclear"},
		{"manifest timeout", token, "timeout", "unclear"},
		{"token timeout", "timeout", "200", "unclear"},
		{"private package", `{"errors":[{"code":"DENIED"}]}`, "200", "unclear"},
		{"not JSON", "<html>", "200", "unclear"},
	} {
		t.Run(c.name, func(t *testing.T) {
			dir := t.TempDir()
			if err := os.WriteFile(filepath.Join(dir, "curl"), []byte(fakeRegistryCurl), 0o755); err != nil {
				t.Fatal(err)
			}
			log := filepath.Join(dir, "urls")
			cmd := exec.Command("bash", e2eBaseImageScript, "lookup", "ghcr.io/Test-Owner")
			cmd.Env = append(os.Environ(), "PATH="+dir+string(os.PathListSeparator)+os.Getenv("PATH"),
				"FAKE_TOKEN="+c.token, "FAKE_STATUS="+c.status, "FAKE_LOG="+log)
			out, err := cmd.Output()
			if err != nil {
				t.Fatalf("a lookup must always answer: %v", err)
			}
			if got := strings.TrimSpace(string(out)); got != c.want {
				t.Errorf("got %q, want %q", got, c.want)
			}
			if c.want != "present" {
				return
			}
			urls, err := os.ReadFile(log)
			if err != nil {
				t.Fatal(err)
			}
			want := "https://ghcr.io/v2/test-owner/cmdr-e2e-base/manifests/" + e2eBaseImageTag(t)
			if !strings.Contains(string(urls), want+"\n") {
				t.Errorf("asked for\n%swant %s", urls, want)
			}
		})
	}
}

func TestE2EBaseImageTagIsTheDockerfilesHash(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("a shell script for CI and Macs")
	}
	out, err := exec.Command("bash", e2eBaseImageScript, "tag").Output()
	if err != nil {
		t.Fatal(err)
	}
	if got, want := strings.TrimSpace(string(out)), "cmdr-e2e-base:"+e2eBaseImageTag(t); got != want {
		t.Errorf("got %s, want %s", got, want)
	}
}
