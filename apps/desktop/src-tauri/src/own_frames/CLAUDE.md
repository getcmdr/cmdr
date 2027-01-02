# Own frames

Names this app's own stack frames when `std::backtrace` can't. `std` reads names from the executable FILE, which is
stripped in a shipped Mac app, and which an update can replace under a running process. The panic hook and `log_error!`
ask here first and fall back to `std`.

## Module map

- **`mod.rs`**: `MainImage` (our image's extent, and how an unnamed frame renders) and the exports.
- **`platform/macos.rs`**: the stack walk and naming. **`platform/symbol_names.rs`**: the symbol file in the bundle.
  **`platform/elsewhere.rs`**: Linux and Windows, where nothing here applies.

## Must-knows

- ❌ **Nothing here may panic**: the panic hook calls it.
- **Open the symbol file at launch, keep the handle** (`install_panic_hook` does it first). After an update the path holds
  another build's file.
- **`frames_std_cannot_name` and `name_stacks` take about 0.1 s.** Fine in the hook, ❌ not on a thread someone waits for:
  an error captures addresses only, and `../logging/call_stack.rs` names them in the background.
- ❌ **Never look addresses up in a stripped image's own symbol table**: every frame gets the one name left in it.
- ❌ **Never leave this module's own frames on a stack**: the server would group every panic under them.
- ❌ **Never report `dli_fname`**: it's a path. `dli_sname`, the function's name, is fine.

Which source names what, and why: `DETAILS.md`.
