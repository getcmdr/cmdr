Build #2621 (deletes on a server overlap) on `holiday/2621-overlapping-deletes`. The issue is the brief: everything under "Decided", "Suggested scope", "What must stay true", and "Done when" holds.
- This deletes files for good. Nothing may go that a one-by-one delete at the same moment would have left alone.
- Reuse `removal/side_by_side.rs`, widened if needed, rather than a second window of its own. N = 1 takes the same code and gives today's order.
- Tests on the fake volume for each "must stay true" line with several deletes in flight, plus a property test: any mix of answers, a cancel at any point, and what's journaled equals what went.
- SFTP first. SMB and WebDAV only where their own ceiling is known; say in the report what each one does now.
- The benchmark needs Docker: prepare the script and the note, run it if this machine can, otherwise leave the numbers open and say so. Never against a real server.
- The setting's text in all languages.
- A strict review follows. Report at most 40 lines.
