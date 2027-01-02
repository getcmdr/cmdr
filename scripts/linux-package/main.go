// Linux package: refuses an AppImage that carries a library Cmdr, a BSL app, can't hand out in one
// package with itself. The `.deb` and the rpm only name system packages; the AppImage copies them
// in, from whatever the building machine has. Why this matters, and which libraries:
// `scripts/release-assets/DETAILS.md` § "What the AppImage hands out".
//
// # Usage
//
//	./scripts/linux-package.sh vet-appimage <Cmdr_X.Y.Z_aarch64.AppImage or its unpacked folder>...
//
// It reads what's really inside, so an AppImage gets unpacked by its own runtime: on Linux, on the
// architecture it's for, and only for one you built yourself.
package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
)

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintf(os.Stderr, "linux-package: %v\n", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) == 0 || args[0] != "vet-appimage" {
		return errors.New("name a command: vet-appimage")
	}
	paths := args[1:]
	if len(paths) == 0 {
		return errors.New("name the AppImages to vet") // A gate that vets nothing must not pass.
	}
	refused := 0
	for _, path := range paths {
		problems, err := vetAppImage(path)
		if err != nil {
			return fmt.Errorf("%s: %w", path, err)
		}
		if len(problems) == 0 {
			fmt.Printf("    %s: no GPL-only library inside\n", filepath.Base(path))
			continue
		}
		refused++
		fmt.Printf("    %s: REFUSED\n", filepath.Base(path))
		for _, problem := range problems {
			fmt.Printf("      - %s\n", problem)
		}
	}
	if refused > 0 {
		return fmt.Errorf("%d of %d AppImages carry a library Cmdr can't hand out", refused, len(paths))
	}
	return nil
}

// vetAppImage answers what's wrong with an AppImage, or with the folder one was unpacked to.
func vetAppImage(path string) ([]string, error) {
	info, err := os.Stat(path)
	if err != nil {
		return nil, err
	}
	if info.IsDir() {
		return vetContents(path)
	}
	appImage, err := filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	dir, err := os.MkdirTemp("", "vet-appimage")
	if err != nil {
		return nil, err
	}
	defer func() { _ = os.RemoveAll(dir) }()
	unpack := exec.Command(appImage, "--appimage-extract")
	unpack.Dir = dir // It always unpacks to `squashfs-root` in the working directory.
	if out, err := unpack.CombinedOutput(); err != nil {
		return nil, fmt.Errorf("unpacking it: %w\n%s", err, out)
	}
	return vetContents(filepath.Join(dir, "squashfs-root"))
}
