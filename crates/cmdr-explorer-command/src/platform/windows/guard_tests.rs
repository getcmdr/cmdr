use super::*;

#[test]
fn a_panic_becomes_a_com_failure() {
    let answer: Result<()> = guarded(|| panic!("a bug in the handler"));
    assert_eq!(answer.unwrap_err().code(), E_UNEXPECTED);
    assert_eq!(guarded(|| Ok(7)).unwrap(), 7);
}
