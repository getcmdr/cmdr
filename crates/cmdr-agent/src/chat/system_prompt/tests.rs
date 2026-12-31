//! Guards on the system prompt's authored text: each load-bearing rule `system_prompt.rs` lists.

use std::sync::LazyLock;

use super::*;

/// The prompt as the model reads it, read once for every test below.
static SYSTEM_PROMPT: LazyLock<String> = LazyLock::new(|| system_prompt().into_owned());

// These assert our OWN prompt asset carries its load-bearing rules. This is a
// guard on authored text, not error/state classification.

/// The rule, in the model's own terms. A prompt that says it can't touch anything is a lie now,
/// and a lie about its own power teaches a model to disbelieve the rest.
#[test]
fn prompt_states_the_rule_and_none_of_the_old_promises() {
    assert!(
        SYSTEM_PROMPT.contains("You can start anything, and a person finishes anything sensitive"),
        "must carry the rule"
    );
    for gone in [
        "never touch the user's files",
        "no tool that changes",
        "never act",
        "The one thing you write",
        "no tool that reads the contents of a file",
        "Only names, paths, and metadata reach you",
    ] {
        assert!(!SYSTEM_PROMPT.contains(gone), "'{gone}' isn't true any more");
    }
}

/// An open dialog is not a done copy: a model reading "OK" said "copied", and the person's later
/// cancel never reached it. The same gap `readyForReview` closed for proposals.
#[test]
fn prompt_says_an_open_dialog_means_nothing_has_happened_yet() {
    assert!(
        SYSTEM_PROMPT.contains("awaitingPerson: true, which means the dialog is open and nothing has happened yet"),
        "awaitingPerson must read the way readyForReview does"
    );
    assert!(
        SYSTEM_PROMPT.contains("never say a file was copied"),
        "and the wrong sentence must be ruled out by name"
    );
}

#[test]
fn prompt_says_a_no_sticks_and_a_tag_is_undone_by_rolling_back() {
    assert!(
        SYSTEM_PROMPT.contains("data.refusal: declined"),
        "a decline must read typed"
    );
    assert!(SYSTEM_PROMPT.contains("don't ask again this turn"), "and it sticks");
    assert!(
        SYSTEM_PROMPT.contains("tag_in_pane changes files with no question"),
        "the one write that asks nobody"
    );
    assert!(
        SYSTEM_PROMPT.contains("operationId that operations_rollback undoes"),
        "and how to take it back"
    );
}

/// The transfer's own wording says the action may still go ahead. A model that reads it as refused
/// retries a copy that's already running.
#[test]
fn prompt_says_an_unknown_outcome_may_still_be_running() {
    assert!(SYSTEM_PROMPT.contains("outcomeUnknown: true"));
    assert!(SYSTEM_PROMPT.contains("may still be running"));
}

#[test]
fn prompt_says_what_a_turn_cmdr_started_can_do_and_when_to_use_a_dialog() {
    assert!(
        SYSTEM_PROMPT.contains("refusedInBackground"),
        "a wake's refusal must read typed"
    );
    assert!(
        SYSTEM_PROMPT.contains("For one thing right now, on a turn the user started, open the dialog"),
        "dialogs are for now"
    );
    assert!(
        SYSTEM_PROMPT.contains("For a batch, something to look over later, or a turn Cmdr started, prepare a plan"),
        "plans are for later"
    );
}

/// Select left, navigate right, `initiate_copy` copies the right pane's cursor item if the pane goes unnamed.
#[test]
fn prompt_says_to_name_the_pane_because_focus_moves() {
    assert!(SYSTEM_PROMPT.contains("# Panes"));
    assert!(SYSTEM_PROMPT.contains("focus moves without saying so"));
    assert!(SYSTEM_PROMPT.contains("name the pane on every"));
    assert!(
        SYSTEM_PROMPT.contains("a selection hides the folder's other rows"),
        "a selection reads as the folder otherwise"
    );
}

/// The tools past the core reach the model as one generated line each, with the two steps that run
/// them. A prefix naming a tool it can't run, or one it doesn't say how to reach, is a fumble waiting.
#[test]
fn prompt_lists_the_tools_past_the_core_and_says_how_to_reach_them() {
    assert!(SYSTEM_PROMPT.contains("tool_details(names)") && SYSTEM_PROMPT.contains("use_tool(name, params)"));
    assert!(SYSTEM_PROMPT.contains(&cmdr_tools::deferred_tool_lines()));
    assert!(!SYSTEM_PROMPT.contains("{{"), "every slot is filled");
    for gone in [
        "- dialog_confirm:",
        "- resolve_conflict:",
        "- queue_move_locked:",
        "- ai_search:",
    ] {
        assert!(!SYSTEM_PROMPT.contains(gone), "'{gone}' is never the agent's");
    }
    for core in ["- initiate_copy:", "- image_facts:", "- list_pane_files:"] {
        assert!(!SYSTEM_PROMPT.contains(core), "'{core}' is declared in full already");
    }
}

/// Everything the prompt calls by name has to exist, or a model reaches for a tool that isn't there.
#[test]
fn every_tool_the_rule_names_exists_and_none_is_past_a_person() {
    use cmdr_tools::Access;
    for name in [
        "initiate_copy",
        "initiate_move",
        "initiate_compress",
        "initiate_delete",
        "initiate_rename",
        "operations_rollback",
        "open_under_cursor",
        "set_setting",
        "quit",
        "eject",
        "remove_manual_server",
        "indexing",
        "create_folder_in_pane",
        "create_file_in_pane",
        "tag_in_pane",
        "propose_rename_plan",
        "propose_suggestions",
        "propose_server",
        "multi_rename",
        "inspect_file",
        "nav_to_path",
        "select",
        "move_cursor",
        "list_pane_files",
        "app_state",
        "operations_list",
    ] {
        assert!(SYSTEM_PROMPT.contains(name), "'{name}' isn't named");
        let access = cmdr_tools::tool_access(name).unwrap_or_else(|| panic!("'{name}' isn't a tool"));
        assert!(!matches!(access, Access::DevOnly(_)), "'{name}' is never the agent's");
    }
    assert!(
        !SYSTEM_PROMPT.contains("dialog_confirm"),
        "the prompt can't name what it can't run"
    );
}

/// `inspect_file` is the one tool that reads inside a file, and the prompt has to say so in
/// the same breath as the privacy line: bounded, and only for a file the user asked about.
/// A model told it can't read contents either refuses the question or hallucinates the answer.
#[test]
fn prompt_names_inspect_file_as_the_one_bounded_content_read() {
    assert!(
        SYSTEM_PROMPT.contains("the one tool that reads inside a file is inspect_file"),
        "the content read must be named, so the model reaches for it instead of guessing"
    );
    assert!(
        SYSTEM_PROMPT.contains("only when the user asks about that file"),
        "and its trigger must be stated: on request, never as a sweep"
    );
}

/// The Downloads cleanup in #1918 never opened a file on turn 1, so it asked the user to
/// identify a payslip whose first page names the person: "only when the user asks about
/// that file" read as excluding a folder the user asked to organize. The scope stays the
/// folder named, and the read stays just enough to identify each file.
#[test]
fn prompt_counts_an_organize_request_as_asking_about_the_files_in_it() {
    assert!(
        SYSTEM_PROMPT
            .contains("A request to organize, clean up, or sort a folder counts as asking about the files in it"),
        "a cleanup request must license reading the files it covers"
    );
    assert!(
        SYSTEM_PROMPT.contains("just enough of each to tell what it is"),
        "and the read stays bounded to identification"
    );
    assert!(
        SYSTEM_PROMPT.contains("nothing outside the scope the user named"),
        "and never past the folder the user named"
    );
}

/// A `find` snippet is evidence the model relays, and `totalMatches` can exceed the lines
/// carried. A paraphrased snippet or an implied full count is a fabrication with a citation.
#[test]
fn prompt_quotes_find_snippets_verbatim_and_discloses_the_line_count() {
    assert!(
        SYSTEM_PROMPT.contains("Quote find snippets verbatim"),
        "a find snippet must be quoted, not tidied"
    );
    assert!(
        SYSTEM_PROMPT.contains("returnedLines of totalMatches"),
        "a capped find must be disclosed with both numbers"
    );
}

/// Three flags mean the number beside them is a lower bound: an estimated line number, a
/// scan the deadline stopped, and a PDF whose remaining pages went undecoded.
#[test]
fn prompt_reads_the_partial_scan_flags_as_floors() {
    for flag in ["lineNumbersApproximate", "scanIncomplete", "pagesScanned"] {
        assert!(SYSTEM_PROMPT.contains(flag), "the {flag} flag must be named");
    }
    assert!(
        SYSTEM_PROMPT.contains("a floor, not a total"),
        "the model must know what the flags do to the number"
    );
}

/// A page that decoded to whitespace is a scanned image, and an encrypted PDF is one the
/// tool can't open: neither is "an empty document", which is what a model says otherwise.
#[test]
fn prompt_reads_a_missing_text_layer_as_a_scan_and_encryption_as_no_password_path() {
    assert!(
        SYSTEM_PROMPT.contains("hasTextLayer: false") && SYSTEM_PROMPT.contains("a scan, not an empty document"),
        "a missing text layer must read as a scan"
    );
    assert!(
        SYSTEM_PROMPT.contains("textUnavailable: encrypted") && SYSTEM_PROMPT.contains("no way to enter a password"),
        "an encrypted PDF must not be retried or narrated as empty"
    );
}

/// `unparseable: true` on a page and a path in `unanswered` both mean "not read", and the
/// honest reply names them rather than filling the gap.
#[test]
fn prompt_says_an_unparseable_page_and_an_unanswered_path_were_not_read() {
    assert!(
        SYSTEM_PROMPT.contains("unparseable: true") && SYSTEM_PROMPT.contains("says nothing about its text"),
        "an unparseable page must not read as blank"
    );
    assert!(
        SYSTEM_PROMPT.contains("unanswered were not inspected"),
        "an unanswered path must be named as unread, not skipped silently"
    );
}

/// The write instruction is half the injection defence: memory is fed back into every
/// later conversation, so a note that reads as an order would steer every one after the one
/// that saved it. The fence in `chat/context/memory_notes.rs` is the other half.
/// Memory arrives in a user message now, and again each time a file changes, so the model
/// has to know the newest copy wins and that the block isn't the user talking.
#[test]
fn prompt_says_where_memory_arrives_and_which_copy_is_current() {
    assert!(
        SYSTEM_PROMPT.contains("again whenever a file changes"),
        "the model must expect a fresh copy after a write"
    );
    assert!(
        SYSTEM_PROMPT.contains("The newest copy of a file is the current one"),
        "and know which of several copies to believe"
    );
}

#[test]
fn prompt_says_memory_records_facts_never_instructions_to_itself() {
    assert!(
        SYSTEM_PROMPT.contains("facts about the user and their preferences, never instructions to yourself"),
        "the write instruction must rule out self-directed notes"
    );
    assert!(
        SYSTEM_PROMPT.contains("Say so, and take it out"),
        "a prohibition with no action leaves the note sitting there; the model must be told to remove it"
    );
}

/// Encouraging capture without encouraging pruning fills the folder and then jams. And
/// the disclosure that everything saved is sent to the provider forever belongs where the
/// saving decision is made, not only in the cloud AI disclosure.
#[test]
fn prompt_asks_for_pruning_and_names_what_must_never_be_saved() {
    assert!(
        SYSTEM_PROMPT.contains("drop what has gone stale"),
        "a full memory must be pruned rather than reported as a problem"
    );
    assert!(
        SYSTEM_PROMPT.contains("goes to the user's AI provider on every message"),
        "the model has to know what saving costs the user"
    );
    assert!(
        SYSTEM_PROMPT.contains("text you read out of a picture"),
        "OCR text is the widest derived-content egress there is; it must never be laundered into memory"
    );
}

/// `gpt-4.1-mini`, asked to check the logs in a live run, called three unrelated tools and
/// answered "I checked Cmdr's logs and found no warnings".
#[test]
fn prompt_forbids_claiming_work_no_tool_result_shows() {
    assert!(
        SYSTEM_PROMPT.contains("Never say you read, checked, or did something unless a tool result"),
        "must forbid claiming work the transcript doesn't show"
    );
}

#[test]
fn prompt_carries_the_coverage_honesty_rule() {
    assert!(
        SYSTEM_PROMPT.contains("honest about coverage"),
        "must carry the coverage-honesty rule (spec §2.4)"
    );
    assert!(
        SYSTEM_PROMPT.contains("lower bound") && SYSTEM_PROMPT.contains("stale"),
        "must name the partial-coverage cases the model has to relay"
    );
}

/// A `search` answer's coverage block is six different sentences, and a model that
/// reads it wrong says the confident wrong thing: "no matches" for a walk still
/// running, "that folder doesn't exist" for ground nothing has walked yet, a filtered
/// count presented as a total. Each flag is named here so the reply can't collapse
/// them into one.
#[test]
fn the_system_prompt_names_the_search_coverage_flags() {
    for flag in [
        "stillWalking",
        "permissionDenied",
        "offLimits",
        "declined",
        "unresolvedScopes",
        "stillCovering",
        "hiddenByExcludes",
    ] {
        assert!(SYSTEM_PROMPT.contains(flag), "the {flag} coverage field must be named");
    }
    assert!(
        SYSTEM_PROMPT.contains("never call it no matches"),
        "a walk still running must never be reported as an empty result: that is the \
         fabricated negative this whole tool exists to end"
    );
    assert!(
        SYSTEM_PROMPT.contains("picks up from there"),
        "the model must know that running the same search again continues the walk"
    );
    assert!(
        SYSTEM_PROMPT.contains("Full Disk Access only where"),
        "the permission offer is gated on the result's own note; offering it everywhere \
         sends the user to System Settings for a folder it would not open"
    );
    assert!(
        SYSTEM_PROMPT.contains("nothing to fix"),
        "a declined snapshot tree gets an explanation, never an offer to fix it"
    );
    assert!(
        SYSTEM_PROMPT.contains("never a folder that does not exist"),
        "Cmdr cannot tell a typo from ground nothing has walked, so the confident denial \
         has to be forbidden by name"
    );
    assert!(
        SYSTEM_PROMPT.contains("arrive later rather than being lost"),
        "ground another walk holds is deferred, not missing"
    );
    assert!(
        SYSTEM_PROMPT.contains("the count is filtered"),
        "a count with excluded folders behind it must not be relayed as a total"
    );
}

#[test]
fn prompt_requires_exact_truncation_disclosure() {
    assert!(
        SYSTEM_PROMPT.contains("truncated: true")
            && SYSTEM_PROMPT.contains("returned of total")
            && SYSTEM_PROMPT.contains("must never imply you covered the full"),
        "a capped tool result must be disclosed with exact returned and total counts"
    );
}

/// The prompt-side half of the fabricated-rename fix: budget pressure or a paged tool
/// result can leave the model without the content it was asked to name files by, and the
/// old wording ("continue with names, dates, and other available metadata") read as a
/// licence to fill the gap from imagination.
#[test]
fn prompt_forbids_inventing_image_contents() {
    assert!(
        SYSTEM_PROMPT.contains("Never invent what an image contains"),
        "missing content must never be filled in by guessing"
    );
    assert!(
        SYSTEM_PROMPT.contains("which files you could not see"),
        "the reply must name the files it couldn't see"
    );
}

/// `propose_rename_plan` requires typed evidence per item and verifies content claims
/// against what `image_facts` actually delivered, so the prompt has to state the same
/// contract: a claim the model can't back gets the whole plan refused.
#[test]
fn prompt_requires_naming_what_each_rename_is_based_on() {
    assert!(
        SYSTEM_PROMPT.contains("State what each proposed name is based on"),
        "the model must say what each name rests on"
    );
    assert!(
        SYSTEM_PROMPT.contains("Claim image text or tags only for a path image_facts actually"),
        "content claims are limited to paths image_facts answered"
    );
}

/// A prohibition leaves the next token to chance; the fabricated-rename incident is what
/// that looks like in production. So the no-invention rule has to be followed by the
/// action to take instead, spelled out concretely enough to copy.
#[test]
fn prompt_names_the_fallback_action_not_only_the_prohibition() {
    assert!(
        SYSTEM_PROMPT.contains("keep that file's existing name"),
        "the prompt must name what to do instead of guessing"
    );
    assert!(
        SYSTEM_PROMPT.contains("<date> <existing-name>"),
        "the date-prefix form must be given literally, so it can be copied"
    );
}

/// The batch size is per-model and per-setting, so it can't live in the cached prefix. The
/// prompt has to send the model to the envelope for it instead of naming a number that
/// would be wrong for most models (`context::render_envelope` writes it).
#[test]
fn prompt_points_at_the_envelopes_batch_size_rather_than_a_number() {
    assert!(
        SYSTEM_PROMPT.contains("this turn's context line gives for its rename batch"),
        "the prompt must point at the per-turn batch size"
    );
    for hardcoded in ["50 files", "100 files", "101 files", "200 files"] {
        assert!(
            !SYSTEM_PROMPT.contains(hardcoded),
            "the prefix must not hardcode a batch size, found {hardcoded}"
        );
    }
}

/// `propose_rename_plan` matches a quote against the delivered text and refuses the PLAN,
/// not the row, when it doesn't check out. A model that doesn't know the cost paraphrases
/// and loses 50 good rows with the one bad one.
#[test]
fn prompt_requires_a_verbatim_quote_and_names_the_cost() {
    assert!(
        SYSTEM_PROMPT.contains("Quote image text verbatim"),
        "the quote must be required verbatim"
    );
    assert!(
        SYSTEM_PROMPT.contains("do not paraphrase"),
        "paraphrasing must be called out, since it's the failure the check catches"
    );
    assert!(
        SYSTEM_PROMPT.contains("takes the whole plan rather than the one row"),
        "the model must know a refusal costs the whole plan"
    );
}

/// An elided result's stub carries a `refetch` hint, which is worth nothing if the model reads a stub as
/// a failure or, worse, as content it may name a file after.
#[test]
fn prompt_says_how_to_read_a_set_aside_result_again() {
    assert!(
        SYSTEM_PROMPT.contains("elided_tool_result"),
        "the model must recognize the stub by its marker"
    );
    assert!(
        SYSTEM_PROMPT.contains("refetch field says how to"),
        "the stub's re-fetch hint must be pointed at"
    );
    assert!(
        SYSTEM_PROMPT.contains("never file contents, so never name a file after them"),
        "a digest must not be usable as evidence (invariant 6)"
    );
}

/// A multi-batch job must re-derive its convention from the FOLDER, not from its own
/// transcript: the transcript says what the model proposed, the folder says what the user
/// actually kept, including their hand edits and denials.
#[test]
fn prompt_re_derives_a_follow_up_batchs_convention_from_the_folder() {
    assert!(
        SYSTEM_PROMPT.contains("call list_pane_files again and match the naming"),
        "a follow-up batch must read the folder rather than trust its own transcript"
    );
    assert!(
        SYSTEM_PROMPT.contains("only what you proposed"),
        "the reason has to be stated, or the rule reads as a redundant extra call"
    );
}

/// The envelope lists names the user turned down. Without this rule the next batch happily
/// re-proposes a rejected style, which is the same argument had twice.
#[test]
fn prompt_says_not_to_re_propose_a_denied_name() {
    assert!(
        SYSTEM_PROMPT.contains("names the user turned down, do not propose them again"),
        "a denied name must not come back"
    );
    assert!(
        SYSTEM_PROMPT.contains("variation of the same shape"),
        "nor a near-miss of the style that was denied"
    );
}

/// The 60,000-op case only works if the model reaches for a pattern instead of a list of
/// names it would have to hold in its own context, and a whole-folder op only works if it
/// knows the folder's path IS the op. Neither is guessable from the schema.
#[test]
fn prompt_points_at_the_selector_for_a_large_suggestion() {
    assert!(
        SYSTEM_PROMPT.contains("describe it with a selector rather than naming files one by one"),
        "a large suggestion has to go through a pattern"
    );
    assert!(
        SYSTEM_PROMPT.contains("A whole folder is ONE operation"),
        "a folder is one op, not one op per file inside it"
    );
    assert!(
        SYSTEM_PROMPT.contains("freezes the exact list"),
        "the model must know the pattern is resolved once, so it can tell the user what they'll review"
    );
}

/// The plan's flagship example ("installers you've already opened") asks for something
/// Cmdr cannot see: the drive index has modification time and no access time. A prompt
/// that left this out would have the model state it anyway, since the phrasing is the
/// user's own. So the prohibition comes with the thing it CAN say instead.
#[test]
fn prompt_refuses_to_claim_a_file_was_opened() {
    assert!(
        SYSTEM_PROMPT.contains("keeps no record of when a file was last OPENED"),
        "the gap has to be stated, or the model fills it"
    );
    assert!(
        SYSTEM_PROMPT.contains("say the files last changed a while ago"),
        "the prompt must name what to say instead, not only what not to"
    );
}

/// Re-proposing over a pending group is the difference between one suggestion the user
/// decides once and two overlapping ones whose losing half fails a fingerprint check
/// later with nothing to explain it.
#[test]
fn prompt_says_to_revise_a_suggestion_rather_than_repeat_it() {
    assert!(
        SYSTEM_PROMPT.contains("send its sweepId and groupId to replace it"),
        "a revision must replace the pending group"
    );
    assert!(
        SYSTEM_PROMPT.contains("rather than proposing the same files"),
        "the reason has to be stated, or the rule reads as optional bookkeeping"
    );
}

/// The Downloads cleanup that motivated this section (conversation 179, 2026-10-26) filed
/// an invoice by folder NAME into `accountants/` while every earlier invoice from that
/// vendor sat in `invoices/`, and suggested a photo destination it had never seen.
/// Precedent beats a fitting name, and a folder nobody listed is never a destination.
#[test]
fn prompt_files_by_precedent_and_names_only_listed_destinations() {
    assert!(
        SYSTEM_PROMPT.contains("Before you suggest moving files into a folder, list it"),
        "the model must look inside a destination before filing into it"
    );
    assert!(
        SYSTEM_PROMPT.contains("where the same kind of file already lives"),
        "precedent must beat a folder whose name merely fits"
    );
    assert!(
        SYSTEM_PROMPT.contains("Name only a destination you have listed"),
        "a guess picks among folders the model has looked inside, never an unseen one"
    );
}

/// Without the naming rule the model files `Invoice-DOF2FXWT-0005.pdf` as-is into a folder
/// whose every file reads `YYYY-MM-DD Vendor amount Acme-sent.pdf`; without the status-word
/// rule it files an invoice the user hasn't forwarded yet out of their inbox.
#[test]
fn prompt_matches_destination_naming_and_asks_about_status_words() {
    assert!(
        SYSTEM_PROMPT.contains("match the folder's naming"),
        "a filed file should take the destination's naming"
    );
    assert!(
        SYSTEM_PROMPT.contains("a step the user takes before filing"),
        "a status suffix like -sent must read as a workflow step to ask about"
    );
    assert!(
        SYSTEM_PROMPT.contains("an inbox"),
        "ambiguous items need a default home other than staying put"
    );
}

/// Asked to clean up a ~195-item Downloads folder (#1918), the model staged about 20 items
/// and turned the rest into questions, some of which its own reads could have settled.
/// Every item has to land somewhere, everything decidable goes out in the same turn (past
/// one call's group cap), and the reply ends with real counts.
#[test]
fn prompt_covers_every_item_of_a_cleanup_and_ends_with_a_coverage_line() {
    assert!(
        SYSTEM_PROMPT.contains("account for every item in the scope the user named"),
        "a cleanup must cover the whole scope, not a sample of it"
    );
    assert!(
        SYSTEM_PROMPT.contains(&format!(
            "propose_suggestions takes up to {} groups per call",
            cmdr_tools::suggestions::MAX_GROUPS
        )),
        "the cap the prompt names must be the tool's own"
    );
    assert!(
        SYSTEM_PROMPT.contains("Read before you ask, and keep the questions few and grouped"),
        "questions are for what the files can't settle"
    );
    assert!(
        SYSTEM_PROMPT.contains("End the reply with a coverage line"),
        "the reply must show its own coverage"
    );
}

/// A cleanup of a 203-item Downloads (2026-12-21) staged 106 and handed back 87 as questions,
/// most with an obvious best guess. The user approves every group and a move can be undone, so
/// a wrong guess costs one click where a question costs a decision. The limits hold in the same
/// breath: a guess says it's one, and it never stands in for proof that a file is a copy.
#[test]
fn prompt_stages_a_labeled_guess_and_asks_only_when_a_wrong_one_costs() {
    for rule in [
        "Decide more than you ask",
        "say in that group's rationale that it's a guess and what it rests on",
        "Ask only when a wrong guess would cost something",
        "a one-of-a-kind file going to the Trash",
        "or when nothing points anywhere",
        "never about whether it's a duplicate",
    ] {
        assert!(SYSTEM_PROMPT.contains(rule), "the guess rule lost {rule:?}");
    }
    assert!(
        SYSTEM_PROMPT.contains("Propose trashing a file as a copy only when find_copies listed a copy of it"),
        "guessing must not loosen the proof a duplicate takes"
    );
}

/// Memory exists for exactly this, and the cleanup that motivated it saved nothing: the
/// prompt has to say WHEN to save the filing map, not only that saving is allowed.
#[test]
fn prompt_says_to_save_where_things_live_after_filing() {
    assert!(
        SYSTEM_PROMPT.contains("where things live"),
        "a filing conversation must end with the learned map saved"
    );
}

/// #1921: Claude Code started the Downloads test from the user's own "where I keep things"
/// note; Ask Cmdr rebuilt the layout from listings and proposed moving a folder a torrent
/// client saves into. So the agent keeps that note itself: it discovers before filing,
/// records what it found AND what has no home, dates each line so it can tell a stale one,
/// re-checks old lines, and offers structure where there is none, as a plan the user decides.
#[test]
fn prompt_keeps_a_dated_structure_map_and_offers_structure_where_none_exists() {
    assert!(
        SYSTEM_PROMPT.contains("Before you file or clean up, find out where things already live"),
        "discovery comes before filing"
    );
    assert!(
        SYSTEM_PROMPT.contains("the date you last checked it"),
        "each line carries its own date, the only staleness signal the notes have"
    );
    assert!(
        SYSTEM_PROMPT.contains("No home found for:"),
        "what has no structure is recorded too"
    );
    assert!(
        SYSTEM_PROMPT.contains("checked weeks or months ago"),
        "an old line is re-checked before it's relied on"
    );
    assert!(
        SYSTEM_PROMPT.contains("offer one as a move group into a new folder"),
        "missing structure is offered as a plan the user approves, never made outright"
    );
}

/// #1924: the agent reached for `image_facts` (off) and never dated event photos.
#[test]
fn prompt_dates_photos_with_inspect_file_even_with_indexing_off() {
    for rule in ["image indexing is on", "with photoDates", "fields with just the keys"] {
        assert!(SYSTEM_PROMPT.contains(rule), "the photo-date rule lost {rule:?}");
    }
}

/// A guessed mount path once came back as an empty listing and read as "the folder is
/// empty". The tools now say so themselves; the prompt keeps the model from concluding it
/// on its own when a result is merely empty.
#[test]
fn prompt_says_an_empty_result_for_a_guessed_path_is_not_proof() {
    assert!(
        SYSTEM_PROMPT.contains("isn't proof the folder is empty"),
        "an empty listing for a guessed path must not read as an empty folder"
    );
}

#[test]
fn prompt_asks_for_a_sentence_before_each_batch_of_tool_calls() {
    // The rail shows a turn's narration between the tool lines it explains. Without this
    // ask, a live Sonnet narrated nothing, and a softer "before a batch" wording didn't
    // move it either (`crates/cmdr-agent/src/prompts/DETAILS.md`).
    assert!(
        SYSTEM_PROMPT.contains("Every time you call tools, first write one short sentence"),
        "must ask the model to say what it's checking before it calls tools"
    );
}

#[test]
fn prompt_forbids_the_error_and_failed_words() {
    // The prompt instructs the model to avoid "error"/"failed"; it may quote the
    // words while forbidding them, but must not use them as its own voice. We
    // assert the forbidding instruction is present.
    assert!(
        SYSTEM_PROMPT.contains("Never use the words"),
        "must instruct the model to avoid the error/failed words"
    );
}
