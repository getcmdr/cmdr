Build the server slice of issue #2003 (read it with ALL comments; David's decisions of 2026-12-23 win): every license stores until when its updates run, and `/validate`'s signed answer carries it.
- `updates_until` per license in the ledger: an additive migration, a UTC date, NULL means forever. New purchases get issue date plus one year. Existing rows: hand-issued ones that are exempt by the issue's rules get NULL, set per license by a rule the migration can check without naming anyone; purchases get issue date plus a year unless something longer is already recorded.
- `/validate`'s signed answer gets an optional `updatesUntil` (UTC date, `null` = forever, missing = issue date plus a year). Every released app must go on accepting the answer: test with the oldest reader in the repo.
- Hand-minting takes a window: a year by default, a date, or forever. The admin page shows the date.
- One pure function for a late renewal, tested, called by nothing yet: $39 for each started year from the day the old window ended, at most two years of gap, and the new end date. Where the issue leaves a case open, pick the reading that's better for the customer and list it.
- ❗ This API deploys by itself on every merge to `main`, and it serves real customers. The code must work both before and after the migration runs, whatever the order. Read how migrations reach production here, and write into the report exactly what happens at the merge.
- Not here: Paddle prices, checkout, the renewal webhook, emails, the website, the app.
- ❌ No license holder's name, email, key, or transaction id in code, tests, or docs, and no count of customers. Never make, look for, or change a production signing key; test keys only from the repo's fixtures.
- It gets a strict review. Report at most 35 lines.
