Strict review of the app part of #2003: branch `holiday/2003-app-window`, only its commits after `878a88796a` (the ones before belong to other cards, reviewed elsewhere). Its report is in the body of its last commit. The build's brief is `briefs/2003-app.md`; David's decisions are in the issue's comments.

Two promises, and both have to hold:
1. **Nobody loses what they paid for.** Look for every way a paying person ends up as Personal, or without updates they're entitled to: a missing, malformed, or old answer, offline for weeks, a wrong clock, a date line (UTC against local), a restored backup, a second computer, a renewal that arrives late, a downgrade, an update handed over at exit or by the Windows and Linux installers, a manifest without `pub_date`, two windows open at once. Unknown never takes anything away.
2. **Nobody gets asked who shouldn't be**: Personal, trial, an active subscription, "forever" licenses, versions inside the window.

Also:
- The stored window can't be forged into more than the license gives, as far as the license check itself can't. It needn't be stronger than that.
- "The running version's date" from the changelog minus a day: attack that rule, above all around a release day and for a build someone compiles.
- The dialog can open while someone works: it never takes a key press meant for the app, and never opens over another dialog or during a transfer's question.
- The server change (`licensing.ts`: a running subscription answers `null`, an ended one its last paid day): it goes live at the merge. What do released app versions, which ignore the field, do? It must change nothing for them.
- Read every English text as the person who gets it on a bad day. Friendly, short, no pressure. "for good" and "for personal use only" have to be true in every state they show in.
- `pnpm check --fast -m` may fail only on `changelog-links`.

Fix what you find, red test first. Report at most 40 lines: verdict, what you fixed, the final English texts, what a Mac still has to show. No license code, holder, or number of customers anywhere.
