package main

import (
	"debug/macho"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// The parts the budget holds, each in bytes.
const (
	partApp         = "app"
	partMachineCode = "machine-code"
	partUnwind      = "unwind-tables"
	partData        = "data"
	partResources   = "resources"
	partDMG         = "dmg"
)

// partOrder is how a report lists them.
var partOrder = []string{partApp, partMachineCode, partUnwind, partData, partResources, partDMG}

// unwindSections say how to get out of a function; rustc fills them for every function.
var unwindSections = map[string]bool{"__eh_frame": true, "__gcc_except_tab": true, "__unwind_info": true}

// measureExecutable splits a thin Mach-O executable into machine code, unwind tables, and data.
func measureExecutable(path string) (map[string]int64, error) {
	file, err := macho.Open(path)
	if err != nil {
		return nil, fmt.Errorf("couldn't read %s as a one-CPU Mac executable: %w", path, err)
	}
	defer func() { _ = file.Close() }()

	// S_ZEROFILL, S_GB_ZEROFILL, and S_THREAD_LOCAL_ZEROFILL take memory, never file.
	const typeMask, zerofill, hugeZerofill, threadZerofill = 0xff, 0x1, 0xc, 0x12
	parts := map[string]int64{partMachineCode: 0, partUnwind: 0, partData: 0}
	for _, section := range file.Sections {
		switch kind := section.Flags & typeMask; {
		case kind == zerofill || kind == hugeZerofill || kind == threadZerofill:
		case section.Name == "__text":
			parts[partMachineCode] += int64(section.Size)
		case unwindSections[section.Name]:
			parts[partUnwind] += int64(section.Size)
		default:
			parts[partData] += int64(section.Size)
		}
	}
	if parts[partMachineCode] == 0 {
		return nil, fmt.Errorf("%s has no machine code, so there's nothing to hold to the budget", path)
	}
	return parts, nil
}

// measureApp totals a bundle's files, whole and for everything but the main executable.
func measureApp(app string) (map[string]int64, error) {
	executable := filepath.Join(app, "Contents", "MacOS", "Cmdr")
	if _, err := os.Stat(executable); err != nil {
		return nil, fmt.Errorf("%s has no main executable: %w", app, err)
	}
	var total, resources int64
	err := filepath.WalkDir(app, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || !entry.Type().IsRegular() {
			return err
		}
		info, err := entry.Info()
		if err != nil {
			return err
		}
		total += info.Size()
		if path != executable {
			resources += info.Size()
		}
		return nil
	})
	if err != nil {
		return nil, fmt.Errorf("couldn't measure %s: %w", app, err)
	}
	return map[string]int64{partApp: total, partResources: resources}, nil
}

// megabytes prints n the way the size notes do: millions of bytes.
func megabytes(n int64) string {
	return fmt.Sprintf("%.1f MB", float64(n)/1e6)
}

func signedMegabytes(n int64) string {
	if n < 0 {
		return "-" + megabytes(-n)
	}
	return "+" + megabytes(n)
}

func join(lines []string) string { return strings.Join(lines, "\n") }
