Two small follow-ups to issue #1180 ("Tell me about this" says what a folder mostly holds), on its reviewed branch.
1. Everything inside an app counts as the app: a folder of `.app` folders says "Mostly apps or programs", not images and code. Same for other bundles macOS shows as one file, if the index can tell them by the folder's extension (photo libraries count as images); take the list Cmdr already has, don't make a new one. The 20,000-file cap stays.
2. Ask Cmdr's lookups run the same read and drop its result: they shouldn't run it at all.
Tests first, docs beside the code, no new texts. Report at most 15 lines.
