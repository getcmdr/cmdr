use super::symbolicate::{Fault, MainImage, render_own_fault};

const IMAGE: MainImage<'static> = MainImage {
    name: "Cmdr",
    base: 0x1_0000_0000,
    size: 0x10_0000,
};

fn segv(pc: u64) -> Fault<'static> {
    Fault {
        signal: "SIGSEGV",
        address: 0x10,
        pc,
        si_code: 2,
        on_main_thread: Some(false),
    }
}

/// The walk CRASH-XVVCA shipped (0.62.0, macOS 10.15, x86_64): the handler, `_sigtramp`, then the
/// interrupted stack, system frames and ours mixed. Ours become offsets (`atos` against the
/// release binary named them: tao's `send_event`, the event loop, `cmdr_lib::run`, `main`); the
/// system ones stay bare, since nothing PII-free says whose they are.
#[test]
fn a_real_catalina_walk_renders_our_frames_as_offsets() {
    let image = MainImage {
        name: "Cmdr",
        base: 0x1_05a4_d000,
        size: 127_389_696,
    };
    let walk = [
        0x0000_0001_0856_30b3, // our signal handler
        0x0000_7fff_72e4_a5fd, // _sigtramp
        0x0000_7fff_71aa_1f9d,
        0x0000_0001_0b1e_c4da, // tao send_event
        0x0000_0001_05a4_ec3c, // main
        0x0000_7fff_72c4_dcc9,
    ];
    let (_, frames) = render_own_fault(segv(0x7fff_71aa_1f00), &walk, image);
    assert_eq!(
        frames,
        vec![
            "0x00007fff71aa1f00",
            "0x00007fff71aa1f9d",
            "Cmdr+0x579f4da",
            "Cmdr+0x1c3c",
            "0x00007fff72c4dcc9",
        ]
    );
}

#[test]
fn the_exception_line_names_the_code_the_address_the_instruction_and_the_thread() {
    let (line, _) = render_own_fault(segv(0x1_0000_0f00), &[], IMAGE);
    assert_eq!(
        line,
        "Captured by Cmdr's signal handler: SIGSEGV (SEGV_ACCERR) at 0x0000000000000010, pc Cmdr+0xf00, on a background thread"
    );
}

/// `si_addr` means nothing for an abort, and an unknown pc or thread claims nothing.
#[test]
fn an_abort_leaves_out_the_address_and_unknowns_stay_out() {
    let abort = Fault {
        signal: "SIGABRT",
        address: 0,
        pc: 0,
        si_code: 0,
        on_main_thread: None,
    };
    let (line, frames) = render_own_fault(abort, &[0x1_0000_0100, 0x7fff_0000_1000, 0x1_0000_2000], IMAGE);
    assert_eq!(line, "Captured by Cmdr's signal handler: SIGABRT");
    assert_eq!(frames, vec!["Cmdr+0x2000"]);
}

/// Without the image's extent (a non-macOS Unix build) the handler's prefix can't be recognized,
/// so nothing is dropped rather than a real frame.
#[test]
fn an_unknown_extent_drops_nothing() {
    let unknown = MainImage {
        name: "Cmdr",
        base: 0,
        size: 0,
    };
    let (_, frames) = render_own_fault(segv(0x4000), &[0x1000, 0x2000], unknown);
    assert_eq!(
        frames,
        vec!["0x0000000000004000", "0x0000000000001000", "0x0000000000002000"]
    );
}

/// glibc's unwinder walks through the signal frame, so the faulting instruction comes right after
/// the restorer; it's listed once.
#[test]
fn a_walk_that_repeats_the_faulting_instruction_lists_it_once() {
    let walk = [0x1_0000_0100, 0x7fff_0000_1000, 0x1_0000_0f00, 0x1_0000_2000];
    let (_, frames) = render_own_fault(segv(0x1_0000_0f00), &walk, IMAGE);
    assert_eq!(frames, vec!["Cmdr+0xf00", "Cmdr+0x2000"]);
}
