# Tool questions: details

The backend half, and why the whole thing is shaped this way: `crates/cmdr-tools/DETAILS.md` § The human gate.

## Flow

1. `tool-ask-requested` reaches `receiveToolAsk`. A modal that opened since the backend's read answers `blocked`, naming
   itself, and the question never goes up.
2. `ToolAskHost` renders `ToolAskDialog` under the arming guard, which registers `tool-ask` in the tracker like any
   `ModalDialog`, so `cmdr://state` shows it.
3. A person's answer goes through `answer_tool_ask`. The backend's wait ends and sends `tool-ask-dismissed`, which is a
   no-op by then. A Stop, a client gone, or the expiry sends the same event with the question still up, which takes it
   down.

## Decisions

- **A path write's question is words over typed facts** (`AskFacts::PathWrite`, `tool-ask-sentence.ts`): a title and
  body per action (copy, move, trash, compress, rename), a list of the first three items each with its folder (the
  backend lists the items a caution is about first) and the count of the rest, the destination, and smaller `notes`
  under it: that the destination folder is new (`destinationIsNew`: a mistyped name reads like any other, and the write
  would make it), then cautions, one per kind of ground (code that runs before private data), each naming its item and,
  where the engine's walk found them, the first entry inside and how many more; what a move that copies leaves where it
  is (`leavesBehind`: the first entry, how many more, and "may" when Cmdr couldn't look everywhere); where the
  destination really is when it differs; its volume; what a clash gets (a copy and a move only; folders merge where
  `foldersMerge` says so, and otherwise a taken folder stays where it is, as an agent's move does on most routes); and
  whether undo can reverse all of it (with a caution showing, that undo can't take back what a synced or shared folder
  already sent, or code that ran). Every path goes through `pathParam`, so Windows shows its own spelling.
- **A create or a tag by an agent working under a grant** (`AskFacts::LightWrite`) says the name and folder as the agent
  wrote them. `leadsTo` adds where the folder really is when links lead elsewhere. `undo: null` means the place is
  outside what the agent was allowed: Cmdr hasn't looked there, so the line says it checks after a yes, and nothing
  hints whether the place exists.
- **No reflex yes from the keyboard** (`ToolAskDialog.keys.svelte.test.ts`): no default button, focus parked on the
  scrim (no button has it, so Return presses nothing), and the first Tab lands on Decline on every desktop, even where
  the row shows Allow first (`ModalDialog` passes `entersInDomOrder` to the focus trap for a dialog an agent started; a
  person's own dialogs keep the reading order). The buttons' look is David's approved one. The backend's whole plan
  (fingerprints, the destination's identity) never reaches this module: the facts carry the words, and the backend holds
  the intent the call runs from.
- **Decision: a yes isn't the end of the check.** The dialog says yes and forgets. The backend re-reads what it asked
  about, so this module holds no copy of what the question promised.
- **Decision: the popup is skipped after a yes.** `open_under_cursor` on an entry set to Ask would otherwise raise the
  Browse | Open popup right after the question, with the first row a stray Enter away. The person already said to open
  it, so `entry-activation.ts::openForTool` opens it. A caller off direct mode with no yes can't launch at all, so it
  never reaches the popup.
- **Decision: a setting question shows its values as rows, friendly name plus raw id.** A sentence like "from system to
  com.apple.TextEdit" hid what changes. The backend decides the name (`SettingValueFact` in
  `crates/cmdr-tools/src/ask.rs`, built by `value_fact` in `crates/cmdr-tools/src/ask_plans.rs`): the registry's option
  label, else an app-picker value's app name, else none. The text editor's `system` comes as a typed `systemDefault` so
  the frontend words it per language. A name that only repeats the raw value is dropped; an empty value reads "nothing"
  with no code chip. The raw id stays visible because it's what actually gets written.
- **Gotcha: a question sent while no listener is up waits out the expiry**: the window between a reload's start and
  `setupToolAsk`. `register_known_dialogs` wakes one sent before the reload, and the expiry bounds the rest.
