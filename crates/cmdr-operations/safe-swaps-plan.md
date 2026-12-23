# Plan: a mirror keeps the old entry until its replacement is complete (#2350)

**The bar:** however a synchronize run ends, the old entry or its full replacement is there under its name.

## What changes

A type replacement whose removal is permanent becomes one step of its own, run after the plain deletes and copies:

1. **Look at the old entry again, whole.** Anything in it the review didn't name, or that changed since, holds the whole
   replacement back. Nothing is touched.
2. **Set the old entry aside** (`DisplacedDestination`, recorded on disk first).
3. **Copy the replacement**, every batch of it.
4. **Settle.** Complete: remove the reviewed files from the old entry, each checked again. Not complete: put the old
   entry back under its name.

## The five open points

1. **When it settles.** Right after the replacement's last copy, before the next replacement starts. The run holds the
   old entry itself, so no copy call's ledger settles it early, and at most one old entry is out of place at a time.
   Cancel isn't Rollback: finished replacements stay, and only the unfinished one comes back. What was copied of an
   unfinished folder isn't deleted either: it moves to ` (unfinished)` beside the old entry.
2. **No recursive delete.** The set-aside entry goes file by file, each held to the review again, then its folders, each
   only once empty. Whatever is left is kept as ` (recovered)`, and Cmdr says where.
3. **Trash and the dated folder stay as they are.** Both journal where each file came from so History can put it back,
   and a set-aside entry would arrive there under a scratch name. The early space check and the check for something to
   land cover them too.
4. **Space.** Before the first delete, the run walks its own steps in order and finds the moment it needs the most room:
   plain permanent deletes free theirs, and a replaced entry frees nothing until its replacement is complete.
5. **S3.** A file up to 64 MiB sets aside in one call. A folder or a bigger file moves object by object with server-side
   copies, so nothing downloads. A move that stops halfway goes back the same way.

## A crash or a quit

A file a folder replaces gets a record kind of its own (`HeldForFolder`): the next launch moves the unfinished folder to
` (unfinished)` and puts the file back. The record changes kind once the replacement is complete, before anything is
removed, so a crash after that never takes the replacement away. A folder a file replaces needs no new kind: a file
lands whole or not at all, so either its name is free and the folder goes back, or the full replacement is there.
