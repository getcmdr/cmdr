//! Saying once what the wake loop would find again every few minutes.

/// A condition that can last, said when it begins and when it ends, ❌ never on every attempt in
/// between: the loop is back every few minutes.
#[derive(Default)]
pub(super) struct Lasting(bool);

impl Lasting {
    /// It holds now. `true` the first time in a row.
    pub(super) fn begins(&mut self) -> bool {
        !std::mem::replace(&mut self.0, true)
    }

    /// It doesn't. `true` when it did until now.
    pub(super) fn ends(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lasting_condition_is_said_once_each_time_it_begins_and_ends() {
        let mut unreadable = Lasting::default();
        assert!(!unreadable.ends(), "it never began");

        assert!(unreadable.begins());
        assert!(!unreadable.begins(), "five minutes later, and still so");
        assert!(!unreadable.begins());

        assert!(unreadable.ends());
        assert!(!unreadable.ends());
        assert!(unreadable.begins(), "a new stretch is said again");
    }
}
