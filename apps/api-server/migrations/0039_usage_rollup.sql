-- The analytics dashboard's two heavy reads, computed once a night (`src/admin/usage-rollup.ts`) so a dashboard load reads
-- a few rows here in place of hundreds of thousands in `heartbeat` and `analytics_event`. One row per answer
-- (`active-installs`, `feature-usage-30d`, ...), replaced whole by each run, so there's no history to prune and nothing
-- outlives its source rows by more than a run. `body` is the JSON the dashboard gets: counts only, never an install id.
CREATE TABLE usage_rollup (
    name TEXT PRIMARY KEY,
    through TEXT NOT NULL,           -- the last complete UTC day the numbers cover, `YYYY-MM-DD`
    computed_at TEXT NOT NULL,       -- RFC 3339 UTC, when the run started
    body TEXT NOT NULL
);
