Strict review of `holiday/462-license-key` (IT rolls out a license through a managed preference). The builder's brief is `briefs/462-license-key.md`, its report the branch's last commit.
- ❗ Three rules to break: the organization's key never reaches a log, an error or crash report, an AI tool, a window, or `license.json` in readable form; a person's own license is never written, lost, or replaced for good; no managed value makes Cmdr accept a license the signature check would refuse.
- Attack the timing: the key changes, goes, or comes back while an answer is on its way, at a start without a network, and beside a person entering their own.
- One whole error report and one crash report built with a managed key set, searched for the key: no test does that yet.
- The website goes live at the merge: texts about this in `trust.astro` and `trust-mdm.ts` have to say that it's in versions after the current release.
- `bindings.ts` was merged by hand: compare it with an export. Say what a Mac still has to show.
- Open questions: both recommendations are fine. Report at most 30 lines.
