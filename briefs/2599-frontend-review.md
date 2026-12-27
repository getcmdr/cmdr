Review the frontend's dead-code sweep (issue #2599), branch `holiday/2599-frontend-sweep`, report in its last commit. Nothing a person sees, hears through VoiceOver, or can press may change: check each removed prop, parameter, and merged helper for a case where two copies differed.

Then finish its list, one commit each, test first for the two bugs:
- Fix: the git chip follows live changes (first check with `git log -S` whether it did once, and what broke it).
- Fix: the drag overlay shows a dragged folder's real icon, if the needed facts are at hand. Otherwise remove the dead half.
- Remove as it recommends: `noteCachedCredentials` with its command, `requiresRestart` with its text, `SettingCheckbox`, `SettingPasswordInput`'s unused modes, `closeWizard`, `StatusCorner`'s `children`. Correct the docs that offer them.
- Leave everything it says to keep or leave.
Edit `bindings.ts` by hand and say so. Report at most 25 lines, with what to click.
