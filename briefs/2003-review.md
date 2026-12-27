Strict review of `holiday/2003-server-window` (issue #2003, server slice). Report in its last commit. It deploys by itself on merge and serves paying customers.
- ❗ Try to break every order of old and new code with the migration before, after, or halfway: a purchase, a webhook sent twice, `/validate`, a hand-mint, the backup job. Nobody may lose a license or an answer, and no row may end up "forever" or shorter than bought by accident.
- Exempt rows: matching "grandfathered" in a free-text note is fragile ("not grandfathered" matches). Make it safer: an explicit list step the owner fills in (a script that prints candidates without personal data, then sets them one by one), or a rule that fails towards the customer and says so.
- Settled by the lead: a new license with a term longer than a year gets updates for its whole term. Build it. And a `--send` mint with another window must not email "one year of updates": fix the email's sentence, test first.
- Every released app still accepts the signed answer. Signing itself is unchanged, byte for byte, for a license without the new field.
- `quoteLateRenewal` stays uncalled. Leave its two open price questions alone, they're with David.
- Write a rehearsal script for the migration against a copy: counts before and after per kind, nothing personal printed, no write to production. Don't run it against anything remote.
- ❌ No license holder's data or license code anywhere, no count of customers, no production key.
- Report at most 35 lines, with the exact steps for the merge day.
