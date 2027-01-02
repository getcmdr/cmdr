-- Where the comparison of the license ledger with Paddle's refunds stands (`src/licensing/refund-comparison.ts`): one
-- row, so a pass too long for one cron tick goes on at the next. No personal data: Paddle ids and times only.
CREATE TABLE refund_comparison (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    pass_started_at TEXT,    -- RFC 3339 UTC, the pass under way; NULL between passes
    stage TEXT,              -- 'adjustments', then 'purchases'
    after_id TEXT,           -- the last id the stage is done with; NULL at its start
    last_pass_started_at TEXT -- when the last finished pass STARTED, which is how fresh its answer is
);
