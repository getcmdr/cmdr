# Background mode (frontend): details

## The first close, end to end

1. The person closes the main window with `behavior.keepRunningInBackground` on and the flag unspent.
2. The backend prevents the close and emits `background-close-asked` to the main window.
3. `backgroundCloseSheet.show()` opens the note, spends the flag, and calls `backgroundCloseSheetShown`.
4. "Got it" (or Escape) calls `backgroundCloseSheetAnswered(false)`: the backend destroys the window and Cmdr keeps
   running. "Quit Cmdr" calls it with `true`: the backend quits through the gate, which may still ask about running work
   (the quit prompt is `topmost` and sits after this note in the layout, so it shows over it).

## Why a dialog and not a toast

A toast lives in the window that's about to close. The copy and the choice are David's (#1991 design comment,
2026-12-19): title, body, `Got it` as the default, `Quit Cmdr` beside it.

## Why `topmost`

The close can come while another dialog is up (a progress dialog, say). `topmost` puts the note over it. The quit prompt
is the only dialog above it, by DOM order (`lib/quit/CLAUDE.md`).
