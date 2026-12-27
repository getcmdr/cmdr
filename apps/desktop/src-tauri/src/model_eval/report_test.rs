//! The numbers every report prints.

/// The value `p` of the way through `values`, 0 for none.
pub(crate) fn percentile(values: &mut [u64], p: f64) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let at = ((values.len() - 1) as f64 * p).round() as usize;
    values[at]
}

/// `n` of `of` in whole percent, 0 of nothing.
pub(crate) fn pct(n: u32, of: u32) -> u32 {
    (n * 100 + of / 2).checked_div(of).unwrap_or(0)
}

/// The report's spend, under what the eval calls the things it paid for besides the judge.
pub(crate) fn spend_section(made: &str, made_micros: i64, judge_micros: i64) -> String {
    let dollars = |micros: i64| micros as f64 / 1e6;
    format!(
        "\n## Spend\n\n- {made}: ${:.4}\n- Judge: ${:.4}\n- Total: ${:.4}\n\n",
        dollars(made_micros),
        dollars(judge_micros),
        dollars(made_micros + judge_micros)
    )
}

mod tests {
    use super::*;

    #[test]
    fn nothing_measured_reads_zero_rather_than_dividing_by_it() {
        assert_eq!(percentile(&mut [], 0.5), 0);
        assert_eq!(pct(0, 0), 0);
        assert_eq!(percentile(&mut [30, 10, 20], 0.5), 20);
        assert_eq!(pct(2, 3), 67);
    }
}
