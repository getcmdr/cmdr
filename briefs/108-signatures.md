Build the first slice of issue #108: every error report says which kind of error it is, and floods stay cheap. David said yes on 2026-12-28: at most three full reports per kind of error and 20 in all, per install and day; count the rest; reports people write by hand are never limited.
- The issue's comment of 2026-10-14 wins over `docs/specs/error-report-triage-plan.md` where they differ; the Discord and daily email parts are gone. First compare both with today's code, and write down what's outdated.
- In this slice: the signature in the app (a hash of the error's template in the source plus where it's raised, ❌ never of the rendered message), the registry and the counts on the server, the limits, and a comment on the existing card where a new one would be filed today.
- Not here: the release step that marks errors fixed, the triage agent's changes.
- ❗ Reports carry nothing new about the person: a signature must not be computable back to a path or a name. Say how you know, and update the privacy texts in the repo if they list what a report holds.
- The migration only adds, works with the old server code before and after it, and has a test for both. Old apps without signatures keep working. ❌ Nothing against the real server or database. The private reports repo isn't named or quoted in public.
- It gets a strict review. Report at most 35 lines.
