//! Linux and Windows: `std::backtrace` names the frames, or nothing in the process can (a shipped
//! Windows build, whose PDB stays on the release).

pub(crate) fn open_symbol_names() {}

pub(crate) fn frames_std_cannot_name() -> Option<Vec<String>> {
    None
}

pub(crate) fn addresses_std_cannot_name() -> Option<Vec<u64>> {
    None
}

/// Nothing hands over addresses here, so each stays bare.
pub(crate) fn name_stacks(stacks: &[Vec<u64>]) -> Vec<Vec<String>> {
    stacks.iter().map(|stack| bare_frames(stack)).collect()
}

pub(crate) fn bare_frames(addresses: &[u64]) -> Vec<String> {
    addresses.iter().map(|address| format!("0x{address:016x}")).collect()
}

/// There's no symbol file to keep.
pub(crate) fn keep_symbols_in(_data_dir: &std::path::Path) {}
