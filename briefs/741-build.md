Build #741, the drive status button, on `holiday/741-status-button` (it starts from batch 43, which has the colors per volume it builds on). Size M, all frontend, four pieces, one or more commits each: the rules, the bar, the switcher, the palette.
- The design: `git fetch origin holiday/741-status-design`, then `design/741/index.html` (its script holds every state, text, and menu) and the last commit's report. Read the issue's last comment first: David's decision.
- His two changes win over the page:
  - "Indexing is off" (for the drive or in Settings) shows its own gray icon, such as a magnifier with a slash: no words, no color, a tooltip that says it. It differs clearly from the "all fine" glyph.
  - An outdated index shows an amber clock at once: icon only, no pill, a tooltip with the last scan's age, "Rescan now" first in the menu. After seven days since the last full scan the words "Index outdated" join it. A phone nothing can watch gets the icon too.
- The order of states stays as designed, one state at a time, decided by one pure function with a table test over every state and every pair.
- The old dots go completely: component, texts, tooltips, docs, and tests. Nothing they said may get lost: list each old state and where it's told now in the report.
- Keyboard and VoiceOver as designed: words carry the state, never color alone. Contrast in light and dark, and with Increase contrast. Every text in all languages.
- Report: at most 40 lines, with what to click on a Mac and which animations David should judge.
