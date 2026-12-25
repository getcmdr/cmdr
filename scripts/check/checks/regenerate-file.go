package checks

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
)

// regenerateFile runs a desktop generator script and reports whether the one file it writes
// (repo-relative `output`) changed, along with the fresh content. Outside `--ci` the rewrite is
// kept, so the fix is already in the tree; in `--ci`, and when the generator fails, the committed
// file is put back.
func regenerateFile(ctx *CheckContext, generator, output string) (content []byte, changed bool, err error) {
	path := filepath.Join(ctx.RootDir, filepath.FromSlash(output))
	original, err := os.ReadFile(path)
	if err != nil {
		return nil, false, fmt.Errorf("couldn't read %s: %w", output, err)
	}

	cmd := exec.Command("node", generator)
	cmd.Dir = filepath.Join(ctx.RootDir, "apps", "desktop")
	log, runErr := RunCommand(cmd, true)
	content, readErr := os.ReadFile(path)
	if ctx.CI || runErr != nil || readErr != nil {
		_ = os.WriteFile(path, original, 0o644)
	}
	if runErr != nil {
		return nil, false, fmt.Errorf("`node %s` failed:\n%s", generator, indentOutput(log))
	}
	if readErr != nil {
		return nil, false, fmt.Errorf("couldn't read the regenerated %s: %w", output, readErr)
	}
	return content, !bytes.Equal(content, original), nil
}
