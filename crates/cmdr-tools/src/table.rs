//! The authored tool table: one entry per tool, for both callers, expanded by `mcp_tools!`.
//!
//! Data, not mechanism. The macro that turns these entries into `get_all_tools`, `execute_tool`,
//! `ToolId`, `tool_access`, and `tool_schema` lives in `registry.rs`, along with the entry form and the
//! handler-shape tags. This file only grows when a tool is added, and the order here is the wire order
//! (`tool_snapshot_tests` pins the bytes). Who may run what is `policy::admit`'s, from `access` alone.

use serde_json::Value;

use super::actions::{ToolError, ToolResult};
use super::actions::{
    app, async_tools, attributes, await_condition, compare, conflicts, cpu, dialog_confirm, dialogs, downloads, eject,
    favorites, file_ops, find_copies, image_facts, indexing, memory, multi_rename, nav, photos, quit, search, sync,
    tags, unlock, view,
};
use super::ask_plans;
#[cfg(test)]
use super::cli::{self, Cli, Verb};
use super::params;
use super::policy::ToolCtx;
use super::registry::{Access, Load, Needs, Reach, Tool};
use super::resources::read_tool;
use super::schemas;

mcp_tools! {
    // ── Navigation ──────────────────────────────────────────────────────────
    "select_volume" => {
        id: SelectVolume,
        brief: "Switch a pane to another volume, such as a disk, share, or phone.",
        desc: "Switch a pane to a volume from cmdr://state, preferably by volumeId (names can collide). The pane reopens the folder last used there; the tool replies once it rests. To move within the current volume, use nav_to_path.",
        schema: schemas::select_volume_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("switches a pane; a command names its volume with --volume-id"),
        load: Load::Deferred,
        run: nav_params nav::execute_nav_command_with_params
    },
    "nav_to_path" => {
        id: NavToPath,
        brief: "Take a pane to a folder by path.",
        desc: "Navigate a pane to a path: absolute, ~-relative, or mtp:// (smb:// is not navigable; reach a share with select_volume). Prefer this over nav_to_parent when you know the target. Archive paths are transparent, so foo.zip/inner navigates inside the archive.",
        schema: schemas::nav_to_path_schema(),
        subject: SubjectSpec::Path("path"),
        access: Access::AppState,
        reach: Reach::Inputs,
        cli: Cli::Not("moves a pane; cmdr <path> opens Cmdr at a folder"),
        load: Load::Core,
        run: nav_params nav::execute_nav_command_with_params
    },
    "nav_to_parent" => {
        id: NavToParent,
        brief: "Take the focused pane up to its parent folder.",
        desc: "Navigate the focused pane up to its parent folder.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane"),
        load: Load::Deferred,
        run: nav nav::execute_nav_command
    },
    "nav_back" => {
        id: NavBack,
        brief: "Go back in the focused pane's history.",
        desc: "Go back to the focused pane's previous folder in its navigation history.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane"),
        load: Load::Deferred,
        run: nav nav::execute_nav_command
    },
    "nav_forward" => {
        id: NavForward,
        brief: "Go forward in the focused pane's history.",
        desc: "Go forward again (undo a nav_back) in the focused pane's navigation history.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane"),
        load: Load::Deferred,
        run: nav nav::execute_nav_command
    },
    "scroll_to" => {
        id: ScrollTo,
        brief: "Move the cursor to an index in a large folder and load the rows around it.",
        desc: "Move the cursor to a row by index + rowRevision, which loads the rows around it into cmdr://state. move_cursor and select reach any row by name without it.",
        schema: schemas::scroll_to_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane's cursor"),
        load: Load::Deferred,
        run: nav_params nav::execute_nav_command_with_params
    },

    // ── Cursor ──────────────────────────────────────────────────────────────
    "move_cursor" => {
        id: MoveCursor,
        brief: "Move a pane's cursor to a row, by filename or index.",
        desc: "Focus a pane and move its cursor to a row, by filename (safest) or index + rowRevision. A rename then acts on this row; every other file tool needs a selection (select).",
        schema: schemas::move_cursor_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane's cursor"),
        load: Load::Deferred,
        run: nav_params nav::execute_nav_command_with_params
    },
    "open_under_cursor" => {
        id: OpenUnderCursor,
        brief: "Open the item under the cursor, like pressing Enter.",
        desc: "Open the item under the cursor, like pressing Enter: enter a folder, open a file, or connect a network host / share. A person confirms a file or app first; a folder just opens.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Pane,
        cli: Cli::Not("acts on whatever a pane's cursor is on"),
        load: Load::Deferred,
        ask: ask_plans::plan_open_under_cursor,
        run: ctx_params nav::execute_open_under_cursor
    },

    // ── Selection ───────────────────────────────────────────────────────────
    "select" => {
        id: Select,
        brief: "Select files in a pane by name, by index range, or all of them.",
        desc: "Focus a pane and select files in it by names (safest), an index range (start + count + rowRevision), or all; count=0 clears. A following copy / move / delete / compress acts on this selection.",
        schema: schemas::select_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("selects in a pane; a command names its items by path"),
        load: Load::Core,
        run: app_params file_ops::execute_select_command
    },

    // ── File operations ─────────────────────────────────────────────────────
    "copy" => {
        id: Copy,
        brief: "Open the copy dialog for a pane's selection, for a person to confirm.",
        desc: "Open the dialog that copies a pane's selection into the folder the other pane shows; already there duplicates each as name (1). A person confirms it, so nothing has happened yet when this returns. Refuses with nothing selected. onConflict presets the dialog's choice for clashes.",
        schema: schemas::copy_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens a dialog on a pane's selection; the verb runs copy_items"),
        load: Load::Core,
        run: ctx_params file_ops::execute_copy
    },
    "move" => {
        id: Move,
        brief: "Open the move dialog for a pane's selection, for a person to confirm.",
        desc: "Open the dialog that moves a pane's selection to the other pane. A person confirms it, so nothing has happened yet when this returns. Refuses with nothing selected. onConflict presets the dialog's choice for clashes.",
        schema: schemas::move_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens a dialog on a pane's selection; the verb runs move_items"),
        load: Load::Core,
        run: ctx_params file_ops::execute_move
    },
    "compress" => {
        id: Compress,
        brief: "Open the dialog that zips the selection, for a person to confirm.",
        desc: "Open the dialog that zips a pane's selection into a new archive in the other pane. A person confirms it, so nothing has happened yet when this returns. Refuses with nothing selected; compress_items takes paths.",
        schema: schemas::compress_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens a dialog on a pane's selection; the verb runs compress_items"),
        load: Load::Deferred,
        run: ctx_params file_ops::execute_compress
    },
    "delete" => {
        id: Delete,
        brief: "Open the delete dialog for a pane's selection, for a person to confirm.",
        desc: "Open the dialog that deletes a pane's selection. A person confirms it, so nothing has happened yet when this returns. Refuses with nothing selected; trash_items takes paths. mode presets trash vs permanent; omit for the pane's default.",
        schema: schemas::delete_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens a dialog on a pane's selection; trash takes paths"),
        load: Load::Core,
        run: ctx_params file_ops::execute_delete
    },
    "change_attributes" => {
        id: ChangeAttributes,
        brief: "Open Change attributes prefilled, for a person to confirm.",
        desc: "Open the Change attributes dialog on a pane's selection, prefilled with the change you name: mode or symbolic for permissions, macOS flags, DOS attributes, and whether it also reaches inside folders. Only what you name is changed; every other bit keeps each item's own value. A person confirms it, so nothing has happened yet when this returns; operations_rollback undoes a finished run. Refuses with nothing selected.",
        schema: schemas::change_attributes_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens a dialog on a pane's selection, and no tool takes paths for this yet"),
        load: Load::Deferred,
        run: ctx_params attributes::execute_change_attributes
    },
    "rename" => {
        id: Rename,
        brief: "Open the inline rename editor on an item, for a person to confirm.",
        desc: "Open the inline rename editor on an item (the named item, else the cursor item) in a pane, \
               prefilled with newName. A person confirms it, so nothing has happened yet when this returns.",
        schema: schemas::rename_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Initiate,
        reach: Reach::Pane,
        cli: Cli::Not("opens an editor in a pane; the verb runs rename_items"),
        load: Load::Core,
        run: ctx_params file_ops::execute_rename
    },
    // The Multi-Rename Tool (⌃M) for an agent: `Propose`, never a write. A dry run previews; a
    // real run stages the ready rows as one rename group on the suggested-ops spine, which the
    // user approves or rejects in Cmdr. See `actions/multi_rename.rs`.
    "multi_rename" => {
        id: MultiRename,
        brief: "Preview a pattern rename of a pane's files, or stage it for a person to review.",
        desc: "Pattern-rename the pane's files (names, else its selection; refuses with neither) with the Multi-Rename Tool's settings (masks, search and replace, case, counter; every one optional). dryRun (default) previews each row's new name and status, paged with start/limit. dryRun false stages every ready row as ONE rename proposal for the user to review and approve in Cmdr; it never renames anything itself.",
        schema: schemas::multi_rename_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Propose,
        reach: Reach::Pane,
        cli: Cli::Not("renames what a pane shows, once a person has reviewed it; rename takes paths"),
        load: Load::Deferred,
        run: ctx_params multi_rename::execute_multi_rename
    },
    "mkdir" => {
        id: Mkdir,
        brief: "Create a folder by name, or open the naming dialog when you give no name.",
        desc: "Create a folder in a pane. A name creates it directly (errors on a name conflict); no name opens the \
               naming dialog for a person.",
        schema: schemas::mkdir_schema(),
        subject: SubjectSpec::Pane,
        access: Access::LightWrite,
        reach: Reach::Pane,
        cli: Cli::Not("creates in a pane's folder; the verb runs create_folder"),
        load: Load::Core,
        run: ctx_params file_ops::execute_mkdir
    },
    "mkfile" => {
        id: Mkfile,
        brief: "Create an empty file by name, or open the naming dialog when you give no name.",
        desc: "Create an empty file in a pane. A name creates it directly (errors on a name conflict); no name opens \
               the naming dialog for a person.",
        schema: schemas::mkfile_schema(),
        subject: SubjectSpec::Pane,
        access: Access::LightWrite,
        reach: Reach::Pane,
        cli: Cli::Not("creates in a pane's folder; create-file takes a path"),
        load: Load::Deferred,
        run: ctx_params file_ops::execute_mkfile
    },
    "refresh" => {
        id: Refresh,
        brief: "Re-read the focused pane's listing after an outside change.",
        desc: "Force a re-read of the focused pane's listing (from disk on local volumes; the watcher cache short-circuits on MTP / SMB). Use after an out-of-band change; navigation and file ops already refresh on their own.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("re-reads a pane"),
        load: Load::Deferred,
        run: app_only file_ops::execute_refresh
    },
    "tag" => {
        id: Tag,
        brief: "Set, toggle, clear, add, remove, or rename macOS Finder tags. operations_rollback undoes it.",
        desc: "Change macOS Finder tags on files by name (else selection; refuses with neither). set: exact colors \
               (keeps colorless tags). toggle: flip each color. clear: remove all. add / remove: \
               named tags, one write per file. rename: a tag across the pane's folder, as a \
               background operation (await it by operationId). Tags show in cmdr://state as \
               [tags:red,blue]. operations_rollback restores prior tags. A person confirms first \
               only for a rename with scope spotlight (every file on this disk).",
        schema: schemas::tag_schema(),
        subject: SubjectSpec::Pane,
        access: Access::Sensitive,
        reach: Reach::Pane,
        cli: Cli::Not("tags what a pane shows; the verb runs tag_items"),
        load: Load::Deferred,
        needs: Needs::ColorTags,
        ask: ask_plans::plan_tag,
        run: ctx_params tags::execute_tag
    },

    // ── View ────────────────────────────────────────────────────────────────
    "toggle_hidden" => {
        id: ToggleHidden,
        brief: "Show or hide hidden files in the file lists.",
        desc: "Toggle whether hidden (dotfile) files show in the file lists (the showHidden flag in cmdr://state).",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Nothing,
        cli: Cli::Not("changes how the panes look"),
        load: Load::Deferred,
        run: app_only view::execute_toggle_hidden
    },
    "set_view_mode" => {
        id: SetViewMode,
        brief: "Set a pane's view mode to brief or full.",
        desc: "Set a pane's view mode: brief (names, only the cursor row detailed) or full (size and date on every row). full makes cmdr://state carry those details for all rows, not just the cursor.",
        schema: schemas::set_view_mode_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("changes how a pane looks"),
        load: Load::Deferred,
        run: app_params view::execute_set_view_mode
    },
    "sort" => {
        id: Sort,
        brief: "Sort a pane by name, extension, size, date, tags, or attributes.",
        desc: "Sort a pane by a field (name, ext, size, modified, created, added, tags, attributes) and order (asc / desc). A tags sort waits until every row's tags are read; past 10 s it answers status readingTags, and cmdr://state shows the pane reading tags until the sort lands. In a folder with a sort of its own (sortPinned in cmdr://state), it changes that sort, and the user's other folders keep theirs.",
        schema: schemas::sort_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("sorts a pane; list --sort-by sorts an answer"),
        load: Load::Deferred,
        run: app_params view::execute_sort
    },

    // ── Tabs ────────────────────────────────────────────────────────────────
    "tab" => {
        id: Tab,
        brief: "Make a new tab, or close, activate, pin, reopen, or move a pane's tabs.",
        desc: "Manage a pane's tabs: new, close, close_others, activate, set_pinned, reopen (restore the last-closed tab), or move (reorder with toIndex, or send to the other pane with toPane). tabId defaults to the active tab where it applies; see each pane's tabs in cmdr://state.",
        schema: schemas::tab_schema(),
        subject: SubjectSpec::Pane,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("arranges a pane's tabs"),
        load: Load::Deferred,
        run: app_params app::execute_tab
    },

    // ── Dialogs ─────────────────────────────────────────────────────────────
    "dialog" => {
        id: Dialog,
        brief: "Open, focus, or close a dialog.",
        desc: "Open, focus, or close a dialog. Open/focus: settings, file-viewer, about. Close: any id from cmdr://dialogs/available. cmdr://state lists what's open.",
        schema: schemas::dialog_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Inputs,
        cli: Cli::Not("opens and closes Cmdr's dialogs"),
        load: Load::Core,
        run: ctx_params dialogs::execute_dialog_command
    },
    "dialog_confirm" => {
        id: DialogConfirm,
        brief: "Confirm an open dialog or the inline rename editor.",
        desc: "Press Confirm on an open dialog, or commit the inline rename editor, in a person's place. cmdr://state lists what's open.",
        schema: schemas::dialog_confirm_schema(),
        subject: SubjectSpec::None,
        access: Access::DevOnly("the one way past a person; it IS the human step"),
        reach: Reach::Nothing,
        cli: Cli::Not("presses a button that's a person's to press"),
        load: Load::Deferred,
        run: app_params dialog_confirm::execute_dialog_confirm
    },
    "open_search_dialog" => {
        id: OpenSearchDialog,
        brief: "Open the search dialog with a prefilled query and filters.",
        desc: "Open the search dialog with optional pre-filled query and filters. If autoRun (default true), runs the search immediately. Acks once the dialog has mounted; does not wait for results to render.",
        schema: schemas::open_search_dialog_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Nothing,
        cli: Cli::Not("opens a dialog; search answers in the shell"),
        load: Load::Deferred,
        run: ctx_params dialogs::execute_open_search_dialog
    },

    // ── App ─────────────────────────────────────────────────────────────────
    "quit" => {
        id: Quit,
        brief: "Quit Cmdr, through the gate Cmd-Q uses.",
        desc: "Quit Cmdr, via the gate Cmd-Q uses. Nothing running: outcome 'quitting'. A copy, move, or delete still going: it does NOT quit; 'held' names them and the ms left, and a person answers quit-confirmation or the countdown quits anyway. A person confirms first.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Nothing,
        cli: Cli::Not("closes Cmdr, which is up to the person using it"),
        load: Load::Deferred,
        ask: ask_plans::plan_quit,
        run: sync_app quit::execute_quit
    },
    "switch_pane" => {
        id: SwitchPane,
        brief: "Move focus to the other pane.",
        desc: "Toggle focus to the other pane. Takes no parameters. To focus a SPECIFIC pane, use select (with count 0 to clear) or select_volume / nav_to_path on that pane, which focus it.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Nothing,
        cli: Cli::Not("moves the focus between panes"),
        load: Load::Deferred,
        run: sync_app app::execute_switch_pane
    },
    "swap_panes" => {
        id: SwapPanes,
        brief: "Swap what the left and right panes show.",
        desc: "Swap left and right pane directories, view modes, sort orders, and selections",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Nothing,
        cli: Cli::Not("swaps the panes"),
        load: Load::Deferred,
        run: sync_app app::execute_swap_panes
    },

    // ── Search ──────────────────────────────────────────────────────────────
    // The only tool either caller has for finding a file by name, and both read the same typed result.
    "search" => {
        id: Search,
        brief: "Find files and folders across one drive by name, size, date, or type.",
        desc: "Find files and folders across ONE whole drive by name pattern, size, date, or type. list_dir ranks one folder's children instead. Reads the index and walks the rest, so an unindexed drive still answers, only slower. Names and metadata only: inspect_file reads contents, and a date is when a file last CHANGED, never saved or opened. Disk space: sortBy size with excludeSystemDirs false. No paging, so narrow instead. Cover the drive the question is about and say which one you covered.",
        schema: cmdr_agent_tools::schemas::search(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("search", &["pattern"])]),
        load: Load::Core,
        run: host_params cmdr_agent_tools::read::search
    },
    "ai_search" => {
        id: AiSearch,
        brief: "Search one drive with a natural-language query, through the configured LLM.",
        desc: "Search with a natural-language query; the configured LLM turns it into a structured search over one drive, reading the index and walking whatever it hasn't covered. Use search instead when you can express the query as a pattern or filter (no LLM call).",
        schema: schemas::ai_search_schema(),
        subject: SubjectSpec::None,
        access: Access::DevOnly("the agent is already an LLM; a nested call bills twice and hides the translation"),
        reach: Reach::Unscoped("runs a search anywhere, unfiltered"),
        cli: Cli::Not("has a model word the query, so a script couldn't rely on it; search takes the filters"),
        load: Load::Deferred,
        run: app_params search::execute_ai_search
    },

    // ── Synchronize folders (#871) ──────────────────────────────────────────
    // Two tools over `crates/cmdr-sync`: a read that counts what differs, and the opener of the dialog
    // a person confirms. Neither starts a copy or a delete. `crates/cmdr-tools/DETAILS.md` § Adding a tool.
    "compare_folders" => {
        id: CompareFolders,
        brief: "Compare two folder trees by name, size, and date, and count what differs.",
        desc: "Compare two folders (each a path plus optional volumeId), whole trees by default, by name, size, and date; never contents. Counts per verdict (leftOnly, rightOnly, equal, leftNewer, rightNewer, differs, typeConflict, unknown) and a page of rows, equal ones left out unless asked. unreadable counts folders a side couldn't list: their rows read unknown, never empty. Changes nothing: propose_sync opens the dialog that can. A comparison past its time budget answers comparison timedOut with no counts.",
        schema: schemas::compare_folders_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Unscoped("walks both trees whole, past the folders a grant leaves out"),
        cli: Cli::Reserved("compare"),
        load: Load::Deferred,
        run: ctx_params compare::execute_compare_folders
    },
    "find_copies" => {
        id: FindCopies,
        brief: "Find files elsewhere with exactly the same bytes.",
        desc: "For each file (path, optional volumeId; up to 20), find files with the same bytes: same size in the drive index, then proved byte for byte. Looks on every connected, indexed volume or in scope, not in trash or caches. Each copies row is one distinct file. sameFile (of the asked file or a copy) is that file at another path (a hard link, a share's other address): never a spare. maybeSameFile might be. notChecked is unproven. No copies proves nothing where coverage isn't authoritative, or on notSearched ones.",
        schema: schemas::find_copies_schema(),
        subject: SubjectSpec::None,
        access: Access::ReadContents,
        reach: Reach::Unscoped("matches anywhere in the index, unfiltered"),
        cli: Cli::Reserved("find-copies"),
        load: Load::Deferred,
        run: ctx_params find_copies::execute_find_copies
    },
    "propose_sync" => {
        id: ProposeSync,
        brief: "Open the Synchronize folders dialog on two folders, for a person to review.",
        desc: "Open the Synchronize folders dialog on two folders (each a path plus optional volumeId), in the given mode, for a person to review and start. Nothing is copied or deleted until they press Start, so nothing has happened when this returns. compare_folders says what differs first. mirrorRight makes the right folder match the left, deleting what the left lacks.",
        schema: schemas::propose_sync_schema(),
        subject: SubjectSpec::None,
        access: Access::Initiate,
        reach: Reach::Inputs,
        cli: Cli::Not("opens a dialog for a person to review"),
        load: Load::Deferred,
        run: ctx_params sync::execute_propose_sync
    },

    // ── Settings ────────────────────────────────────────────────────────────
    "set_setting" => {
        id: SetSetting,
        brief: "Change a setting. See cmdr://settings for what exists.",
        desc: "Set a setting value. Use the cmdr://settings resource to discover available settings and their constraints. \
               A setting marked mcpSettable: false there is refused; one marked mcpSettable: offOnly accepts only false. \
               A person confirms the change first, seeing the old and new value, unless the setting is marked safe.",
        schema: schemas::set_setting_schema(),
        subject: SubjectSpec::Setting,
        access: Access::Sensitive,
        reach: Reach::Nothing,
        cli: Cli::Not("changes Cmdr's settings, which belong to the person using it"),
        load: Load::Deferred,
        ask: ask_plans::plan_set_setting,
        run: app_params async_tools::execute_set_setting
    },

    // ── Indexing ────────────────────────────────────────────────────────────
    "indexing" => {
        id: Indexing,
        brief: "Turn a volume's drive indexing on or off, rescan it, or forget it.",
        desc: "Control one volume's drive indexing. Actions: enable (on, starts first scan), \
               disable (off, keeps DB), rescan (fresh full scan), forget (delete DB). enable/rescan \
               return once scanning starts; poll await index_status fresh for done. See cmdr://indexing. A person confirms first.",
        schema: schemas::indexing_schema(),
        subject: SubjectSpec::Volume("volumeId"),
        access: Access::Sensitive,
        reach: Reach::Nothing,
        cli: Cli::Not("switches a drive's index on or off, which is a setting"),
        load: Load::Deferred,
        ask: ask_plans::plan_indexing,
        run: params_only indexing::execute_indexing
    },

    // ── Queue ───────────────────────────────────────────────────────────────
    "queue" => {
        id: Queue,
        brief: "Pause, resume, or cancel operations, start a queued one now, or answer what they wait on.",
        desc: "Control the operation queue: pause / resume / cancel one operationId, or \
               pause_all / resume_all. start_now starts a queued operationId \
               without waiting for its turn. cancel keeps what's written, and also takes operationIds \
               (array) for several; operations_rollback asks a person to undo it instead. \
               continue_without_gone answers a pendingSourcesGone question; skip_locked answers a \
               pendingLockedSources one. In the answer, changed lists the ids \
               this call changed. See cmdr://state operations for ids.",
        schema: cmdr_agent_tools::schemas::queue(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Filters,
        cli: cli::QUEUE,
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::jobs::queue
    },
    "queue_move_locked" => {
        id: QueueMoveLocked,
        brief: "Answer a move's Locked items question by unlocking them for the move.",
        desc: "Answer a move's pendingLockedSources question in a person's place: unlock its Locked items for the move, and lock each again where it lands. See cmdr://state operations for ids.",
        schema: cmdr_agent_tools::schemas::queue_move_locked(),
        subject: SubjectSpec::Operation("operationId"),
        access: Access::DevOnly("the question is already in front of the person, and it clears their Locked flag or deny ACL"),
        reach: Reach::Nothing,
        cli: Cli::Not("answers a question that's in front of a person"),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::jobs::queue_move_locked
    },
    "resolve_conflict" => {
        id: ResolveConflict,
        brief: "Answer one name clash a running operation is parked on.",
        desc: "Answer ONE name clash a running operation is parked on: skip / overwrite / rename that file, \
               applyToAll for the rest. Read cmdr://state operations first for the pendingConflict block. \
               Returns a typed outcome; refuses rather than pretending.",
        schema: schemas::resolve_conflict_schema(),
        subject: SubjectSpec::Operation("operationId"),
        access: Access::DevOnly("the question is already in front of the person"),
        reach: Reach::Nothing,
        cli: Cli::Not("answers a question that's in front of a person; copy --on-conflict says it up front"),
        load: Load::Deferred,
        run: params_only conflicts::execute_resolve_conflict
    },
    "unlock" => {
        id: Unlock,
        brief: "Answer the password prompt of a locked archive or backup repo.",
        desc: "Answer the password prompt for a locked archive or backup repo in cmdr://state, naming its path. \
               A repo checks the password first: wrong_password means nothing was kept. \
               browse mode: it re-lists and you're in. transfer mode: it hands over the password ONLY, since \
               supplying one never starts a write; run copy or move again to extract.",
        schema: schemas::unlock_schema(),
        subject: SubjectSpec::Path("path"),
        access: Access::AppState,
        reach: Reach::Unscoped("its refusal names the archive that's asking, wherever that is"),
        cli: Cli::Not("answers a password prompt in the window, and a shell would keep the password in its history"),
        load: Load::Deferred,
        run: app_params unlock::execute_unlock
    },

    // ── Favorites ───────────────────────────────────────────────────────────
    "favorites" => {
        id: Favorites,
        brief: "Add, rename, remove, or reorder the user's favorites.",
        desc: "Manage the user's favorites (the bookmarked folders the favorites menu lists). \
               add: path (+ optional name). rename: id + name. remove: id. reorder: orderedIds, \
               the COMPLETE new ordering. Discover ids in cmdr://state favorites.",
        schema: schemas::favorites_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Filters,
        cli: Cli::Not("edits the person's favorites menu"),
        load: Load::Deferred,
        run: ctx_params favorites::execute_favorites
    },

    // ── Network ─────────────────────────────────────────────────────────────
    "connect_to_server" => {
        id: ConnectToServer,
        brief: "Add a manual SMB server by address.",
        desc: "Add a manual SMB server by address. Checks TCP reachability then adds to the host list.",
        schema: schemas::connect_to_server_schema(),
        subject: SubjectSpec::None,
        access: Access::DevOnly("a model-chosen address would be an exfiltration channel; the agent has propose_server"),
        reach: Reach::Nothing,
        cli: Cli::Not("adds a server, which a person does in Cmdr; connect takes a saved one"),
        load: Load::Deferred,
        run: app_params async_tools::execute_connect_to_server
    },
    "remove_manual_server" => {
        id: RemoveManualServer,
        brief: "Remove a manually added server from the host list.",
        desc: "Remove a manually-added server from the host list. A person confirms first.",
        schema: schemas::remove_manual_server_schema(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Nothing,
        cli: Cli::Not("edits the person's list of servers"),
        load: Load::Deferred,
        ask: ask_plans::plan_remove_manual_server,
        run: sync_app_params async_tools::execute_remove_manual_server
    },
    "upgrade_smb_to_direct" => {
        id: UpgradeSmbToDirect,
        brief: "Move a mounted SMB volume to a faster direct session.",
        desc: "Upgrade an OS-mounted SMB volume to a direct smb2 session for faster I/O. Uses \
               Keychain creds. Returns OK or NeedsCredentials; a server it can't reach, a \
               volume that's gone, or one that isn't an SMB mount comes back as an error. Refused \
               while a person keeps direct connections switched off. See \
               cmdr://state volumes for each SMB share's connectionState.",
        schema: schemas::upgrade_smb_to_direct_schema(),
        subject: SubjectSpec::Volume("volumeId"),
        access: Access::Session,
        reach: Reach::Filters,
        cli: Cli::Not("makes a share faster and changes no answer"),
        load: Load::Deferred,
        run: ctx_params async_tools::execute_upgrade_smb_to_direct
    },
    "eject" => {
        id: Eject,
        brief: "Eject a disk, unmount a share, or disconnect a phone or server.",
        desc: "Detach a volume by id: eject a disk or disk image, unmount an SMB share, disconnect \
               a phone, or close a connection to an SFTP or WebDAV server. The server stays saved. \
               A volume of a disk that keeps others mounted goes alone, so that disk stays attached \
               unless scope is disk. Answers which teardown ran; refuses (typed outcome in the error data) while an operation \
               is using the volume, and for a volume that can't be detached at all. See cmdr://state volumes for ids. A person confirms first.",
        schema: schemas::eject_schema(),
        subject: SubjectSpec::Volume("volumeId"),
        access: Access::Sensitive,
        reach: Reach::Nothing,
        cli: Cli::Verbs(&[Verb::new("eject", &["volumeId"])]),
        load: Load::Deferred,
        ask: ask_plans::plan_eject,
        run: params_only eject::execute_eject
    },

    // ── Async ───────────────────────────────────────────────────────────────
    "await" => {
        id: Await,
        brief: "Wait for a pane, index, or operation condition to be met.",
        desc: "Wait until a condition is met, after fire-and-forget actions or async events. Pane conditions watch a pane; index_status watches a volume's indexing freshness; operation_complete / operations_idle watch the write-operation queue.",
        schema: schemas::await_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Not("watches panes and indexes; job --wait waits for work"),
        load: Load::Deferred,
        run: ctx_params await_condition::execute_await
    },

    // ── Downloads ───────────────────────────────────────────────────────────
    "go_to_latest_download" => {
        id: GoToLatestDownload,
        brief: "Take the focused pane to the newest file in ~/Downloads.",
        desc: "Navigate the focused pane to the most recently observed eligible file in ~/Downloads and select it. Errors if no eligible file exists or Cmdr lacks Full Disk Access.",
        schema: schemas::no_params_schema(),
        subject: SubjectSpec::None,
        access: Access::AppState,
        reach: Reach::Pane,
        cli: Cli::Not("moves a pane"),
        load: Load::Deferred,
        run: ctx_params downloads::execute_go_to_latest_download
    },

    // ── Operation log ─────────────────────────────────────────────────────────
    "operations_list" => {
        id: OperationsList,
        brief: "List past file operations, newest first, with filters.",
        desc: "List past operations (copy, move, delete, trash, rename, create, compress), newest first; filter by time, item name, kind, initiator, status; paged. from, to, and names (newNames after a rename) are its first items' folders and up to 3 names; operations_get lists every item. In-flight ops: cmdr://state operations and the queue tool.",
        schema: cmdr_agent_tools::schemas::operations_list(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("jobs", &[])]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::jobs::operations_list
    },
    "operations_get" => {
        id: OperationsGet,
        brief: "Read one past operation's header and a page of its items.",
        desc: "One operation's header plus a page of its item rows (source/dest paths, per-item outcome). A partlyDone one has notTransferred: which files stayed and why. Poll it to watch a rollback settle (rollbackState leaves 'rollingBack').",
        schema: cmdr_agent_tools::schemas::operations_get(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("job-items", &["operationId"])]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::jobs::operations_get
    },
    "operations_rollback" => {
        id: OperationsRollback,
        brief: "Take a finished operation back by id. A person confirms first.",
        desc: "Roll back a finished operation by id: copies are removed, moved or trashed items go back, renames and tags are put back. A person confirms first; with nobody to ask, only the caller's own kind runs, else needsPerson. Protected ground needs the person's yes; Cmdr's own data refuses. Items are rechecked and never overwritten, so it never deletes the only copy: one that changed stays, and the answer is rolledBack, partiallyRolledBack, or nothingRolledBack. A running operation: stillRunning. dryRun plans only.",
        schema: cmdr_agent_tools::schemas::operations_rollback(),
        subject: SubjectSpec::Operation("operationId"),
        access: Access::Sensitive,
        reach: Reach::Unscoped("undoes any operation, writing and naming wherever it touched, until G10 scopes it to the caller's own"),
        cli: Cli::Reserved("rollback"),
        load: Load::Deferred,
        ask: ask_plans::plan_operations_rollback,
        run: host_params cmdr_agent_tools::jobs::operations_rollback
    },

    // ── Photo search ──────────────────────────────────────────────────────────
    // It only reads the media index, and its handler shapes the `media_index` read API and never
    // emits image bytes (text-only DTO). PRIVACY: paths + the in-image OCR snippet / tag it returns are
    // image-derived text that egresses to the agent's provider: `actions/photos.rs`.
    "search_photos" => {
        id: SearchPhotos,
        brief: "Find photos by scene description, text inside the image, or tag.",
        desc: "Find photos by content: a scene description, text inside the image (OCR), or a tag, from the on-device index (no uploads). Returns matching paths plus a short reason. Omit mode to combine description + OCR. Needs image indexing on.",
        schema: photos::search_photos_schema(),
        subject: SubjectSpec::Custom,
        access: Access::ReadContents,
        reach: Reach::Unscoped("matches anywhere in the index, unfiltered"),
        cli: Cli::Reserved("photos"),
        load: Load::Deferred,
        run: app_params photos::execute_search_photos
    },
    // The LOOKUP direction of the same index (`search_photos` is the query direction): the
    // caller already has the paths and needs to know what's IN each image. Same access and gate as
    // its sibling. PRIVACY: it returns the FULL stored OCR text, not a snippet: the most sensitive
    // thing either photo tool emits. See `actions/image_facts.rs`. With indexing off it looks at
    // a few images live, storing nothing, and emits the same kinds: `actions/image_look.rs`.
    "image_facts" => {
        id: ImageFacts,
        brief: "Read the recognized text and tags for given images.",
        desc: "What given images show: the recognized text (OCR) plus Vision tags, per path, to name, sort, or describe files you already know. Up to 200 paths from the image index; each answers indexed or notIndexed. With image indexing off, Cmdr looks at the first 20 now and keeps nothing; those answer analyzed, unreadable, or excluded.",
        schema: image_facts::image_facts_schema(),
        subject: SubjectSpec::Custom,
        access: Access::ReadContents,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("ocr", &["paths"])]),
        load: Load::Core,
        run: ctx_params image_facts::execute_image_facts
    },

    // ── Diagnostics ───────────────────────────────────────────────────────────
    // The one tool that answers a question about CMDR ITSELF rather than the user's files.
    // `access: Read` is the honest classification: every field is a byte count, a region count,
    // or a fixed tag name (`system_memory/platform/diagnostics.rs` § Privacy).
    "memory_diagnostics" => {
        id: MemoryDiagnostics,
        brief: "Show what Cmdr's own process holds in memory right now.",
        desc: "What this Cmdr process is holding right now: the physical footprint, the Rust heap tagged by the global allocator holding it (mimalloc or system) and split into live data and allocator slack, the other malloc zones, SQLite's page-cache slab, and the kernel's VM map folded by tag with a per-tag region-size histogram. The only reading that spans every allocator.",
        schema: schemas::memory_diagnostics_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Nothing,
        cli: Cli::Not("measures Cmdr itself, for the people who build it"),
        load: Load::Deferred,
        needs: Needs::MemoryDiagnostics,
        run: params_only memory::execute_memory_diagnostics
    },
    // Its CPU sibling, over `cmdr_fs::process_cpu`. Same `access: Read` story: thread names are
    // set by our code and our dependencies, everything else is a count or a duration.
    "cpu_diagnostics" => {
        id: CpuDiagnostics,
        brief: "Show where Cmdr's own process spent CPU, per thread.",
        desc: "Where this Cmdr process's CPU went over a window, per named thread: each live thread's CPU delta (and threads folded by name), what threads that exited inside the window spent (the process delta minus the live threads'), wakeups (macOS), context switches, faults, and syscalls (null where the OS doesn't count one), and how the thread count moved. 'measure' (default) blocks for windowSeconds; for longer windows, 'mark' a baseline and read 'sinceMark' later. Percentages are of one core.",
        schema: schemas::cpu_diagnostics_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Nothing,
        cli: Cli::Not("measures Cmdr itself, for the people who build it"),
        load: Load::Deferred,
        needs: Needs::CpuDiagnostics,
        run: params_only cpu::execute_cpu_diagnostics
    },

    // ── Resources ───────────────────────────────────────────────────────────
    "read_resource" => {
        id: ReadResource,
        brief: "Read one of Cmdr's own views: state, settings, logs, indexing, importance, or dialogs.",
        desc: "Read a cmdr:// view, the way to follow any cmdr:// another tool mentions. cmdr://state (?include=panes,volumes,dialogs,listings,recentErrors,operations,favorites, ?compact=true), cmdr://settings (******** is private), cmdr://logs (redacted; ?since=<iso>&filter=<text>&limit=<n>), cmdr://indexing (?volume=<id>), cmdr://importance (?path=, ?top=&volume=, ?threshold=), cmdr://dialogs/available. truncated: true comes with nextOffset: pass it as offset for the rest.",
        schema: schemas::read_resource_schema(),
        subject: SubjectSpec::Resource,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Not("shows Cmdr's own panes, settings, and logs, not files"),
        load: Load::Deferred,
        run: ctx_params read_tool::execute_read_resource
    },

    // ── Reads, proposals, memory, and connecting ──────────────────────────────
    // Handlers, schemas, and typed result shapes are colocated in `crate::read`,
    // `propose`, `suggestions`, and `memory`.
    "app_state" => {
        id: AppState,
        brief: "Snapshot both panes and the mounted volumes: what the user sees now.",
        desc: "Snapshot the live app state: both panes (folder, cursor item, selection, view mode, sort) and the mounted volumes with index freshness and connectivity: what the user is looking at right now.",
        schema: crate::read::state::app_state_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Not("shows what's in Cmdr's window; volumes lists the drives"),
        load: Load::Core,
        run: ctx_params crate::read::state::execute_app_state
    },
    // The one tool that reads user files' CONTENTS (bounded: up to 200 paths, a line window
    // of text per file, spreadsheet rows, archive entry names, image header facts, never bytes). Answers
    // "what's in this file?".
    // PRIVACY: the windows egress to the agent's provider under the cloud AI consent gate;
    // see `crates/cmdr-tools/src/read/inspect/`.
    "inspect_file" => {
        id: InspectFile,
        brief: "Read inside files: metadata, text windows, PDF text, spreadsheet rows, archive entries, image facts.",
        desc: "Look inside files: metadata, the format the bytes really are, and per kind the content: a line window of text (any encoding), PDF text by page, a spreadsheet's sheet names and rows (xlsx), an archive's entries (a zip, tar, or 7z, or a path inside one), or an image's dimensions and camera data (then image_facts for what's in it). find searches text files, PDFs, spreadsheets, and an archive's entry names; photoDates dates every photo in an archive at once. Up to 200 paths; every cut is reported.",
        schema: crate::read::inspect::inspect_file_schema(),
        subject: SubjectSpec::Custom,
        access: Access::ReadContents,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("read", &["paths"])]),
        load: Load::Core,
        run: ctx_params crate::read::inspect::execute_inspect_file
    },
    "propose_rename_plan" => {
        id: ProposeRenamePlan,
        brief: "Stage a one-folder rename plan for a person to review.",
        desc: "Stage a rename plan for the files of ONE folder, on any connected volume, for the user to review; it changes nothing and approves nothing. Each row's volumeId comes from a pane or a location. A file that doesn't exist stays in the review, marked missing. At most 200 rows.",
        schema: crate::propose::rename::propose_rename_plan_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Propose,
        reach: Reach::Inputs,
        cli: Cli::Not("stages a plan for a person to review; rename takes paths"),
        load: Load::Core,
        run: ctx_params crate::propose::rename::execute_propose_rename_plan
    },
    "list_dir" => {
        id: ListDir,
        brief: "List a folder's children and recursive size from the drive index.",
        desc: "List a folder's children and recursive size from the drive index. An unindexed folder is read live, without folder sizes; a volume that isn't connected answers from its last index, dated. sortBy size finds where space goes inside ONE folder; search ranks a whole drive.",
        schema: cmdr_agent_tools::schemas::list_dir(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("list", &["path"]).or_here("path")]),
        load: Load::Core,
        run: host_params cmdr_agent_tools::read::list_dir
    },
    "folder_sizes" => {
        id: FolderSizes,
        brief: "Size many files and folders at once from the drive index.",
        desc: "How big each of up to 200 files and folders is, from the drive index, each with the coverage it earned (index or live, stale, still updating). A folder's size is its recursive total. Cmdr never walks a folder live to measure it: a folder the index doesn't cover and a link both answer unknown, never zero. A file the index lacks gets one live read. list_dir sizes one folder's children; search ranks a whole drive.",
        schema: cmdr_agent_tools::schemas::folder_sizes(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("size", &["paths"])]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::read::folder_sizes
    },
    "list_pane_files" => {
        id: ListPaneFiles,
        brief: "List the focused pane's selection or folder, with its location.",
        desc: "List up to 200 entries of the focused pane from its listing cache, never the index or disk. A selection hides the folder's other rows: scope says which you got. Its location is the volume ID and parent path a rename proposal needs.",
        schema: crate::read::pane_listing::list_pane_files_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Pane,
        cli: Cli::Not("lists a pane; list takes a path"),
        load: Load::Core,
        run: ctx_params crate::read::pane_listing::execute_list_pane_files
    },
    "important_folders" => {
        id: ImportantFolders,
        brief: "List the most important folders across scored volumes.",
        desc: "List the most important folders across scored volumes, highest first, each a location with its score and why. A row's folded counts near-duplicate subfolders merged into it; pass its location as under + volumeId to list them. Works offline, so an unmounted-but-scored drive still answers.",
        schema: crate::read::importance::important_folders_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Unscoped("Cmdr's own sweep names places anywhere, unfiltered"),
        cli: Cli::Not("helps an assistant decide where to look; importance answers for one folder"),
        load: Load::Deferred,
        run: params_only crate::read::importance::execute_important_folders
    },
    "folder_importance" => {
        id: FolderImportance,
        brief: "Explain one folder's importance score.",
        desc: "Explain one folder's importance: scored (0-1 score, why, and whether it is stale since the latest scan), floored to zero by design (with the reason), or unscored. Works offline.",
        schema: crate::read::importance::folder_importance_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("importance", &["path"])]),
        load: Load::Deferred,
        run: ctx_params crate::read::importance::execute_folder_importance
    },
    "about_item" => {
        id: AboutItem,
        brief: "What a file or folder is, where it came from, what owns it, what removing it costs.",
        desc: "Call when the user asks what an item is, where it came from, what owns it, or what removing it costs. Cmdr's own facts about ONE file or folder: real type, recorded download site, signer, Cmdr's copy history, last opened, owner, git status, a folder's biggest contents, a picture's index tags and text. Each row says if Cmdr knows it; howCmdrKnows says from where: repeat an item's own claims as claims. Pass on about.removal whenever you say what an item is. Never reads inside a file (inspect_file does).",
        schema: cmdr_agent_tools::schemas::about_item(),
        subject: SubjectSpec::Path("path"),
        access: Access::ReadContents,
        reach: Reach::Unscoped("names the Library data, repo root, and copy source around its path, unfiltered"),
        cli: Cli::Reserved("about"),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::read::about_item
    },
    "list_suggestions" => {
        id: ListSuggestions,
        brief: "List what Ask Cmdr already proposed, as sweeps and groups with counts.",
        desc: "List the operations Ask Cmdr already proposed, as sweeps and groups with op COUNTS, never the ops. Default status pending: what still waits on the user.",
        schema: crate::suggestions::list_suggestions_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Unscoped("Cmdr's own sweep names places anywhere, unfiltered"),
        cli: Cli::Not("lists proposals, which a person reviews in Cmdr"),
        load: Load::Deferred,
        run: ctx_params crate::suggestions::execute_list_suggestions
    },
    "get_suggestion_group" => {
        id: GetSuggestionGroup,
        brief: "Read one proposed group and a page of its files.",
        desc: "Read one proposed group: verb, target, reversibility, and a page of the files it would act on (total / returned / truncated; page with offset). Sizes and dates are what the index held when the group was proposed, not the files now.",
        schema: crate::suggestions::get_suggestion_group_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Unscoped("Cmdr's own sweep names places anywhere, unfiltered"),
        cli: Cli::Not("shows a proposal, which a person reviews in Cmdr"),
        load: Load::Deferred,
        run: ctx_params crate::suggestions::execute_get_suggestion_group
    },
    "propose_suggestions" => {
        id: ProposeSuggestions,
        brief: "Stage file operations for a person to review.",
        desc: "Propose file operations for the user to review. It stages a proposal and changes nothing: only the user approves. Name up to 200 paths per group, or describe thousands with a selector, resolved against the drive index once, now. A whole folder is ONE op: give its path. A place on a volume that isn't connected refuses. sweepId plus groupId replaces a pending group you proposed.",
        schema: crate::suggestions::propose_suggestions_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Propose,
        reach: Reach::Unscoped("a selector matches a whole tree, past the folders a grant leaves out"),
        cli: Cli::Not("stages proposals for a person to review; a script changes files with the verbs"),
        load: Load::Core,
        run: ctx_params crate::suggestions::execute_propose_suggestions
    },
    "propose_server" => {
        id: ProposeServer,
        brief: "Suggest saving or changing a server, for a person to approve.",
        desc: "Suggest saving a server, or renaming or refoldering a saved one, for the user to approve. It saves and contacts nothing. Never send a password: the user types it when connecting. Only when the user asked.",
        schema: crate::suggestions::propose_server_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Propose,
        reach: Reach::Unscoped("says which servers are saved, and rewrites a waiting suggestion by its id"),
        cli: Cli::Not("stages a server for a person to approve"),
        load: Load::Deferred,
        run: ctx_params crate::suggestions::execute_propose_server
    },
    "list_ssh_hosts" => {
        id: ListSshHosts,
        brief: "List the names in the user's SSH config, to suggest one as a server.",
        desc: "List the host names in the user's own SSH config: names only. When the user asks to add a server by a name they use (\"my M1\"), find it here and send it as propose_server's sshHost. Only when the user asked.",
        schema: crate::ssh_hosts::list_ssh_hosts_schema(),
        subject: SubjectSpec::None,
        access: Access::AskCmdrOnly("the names of the user's servers come from a file outside agents don't get to read through Cmdr"),
        reach: Reach::Unscoped("names servers from the user's SSH config"),
        cli: Cli::Not("is Ask Cmdr's alone"),
        load: Load::Deferred,
        run: params_only crate::ssh_hosts::execute_list_ssh_hosts
    },
    "nothing_to_suggest" => {
        id: NothingToSuggest,
        brief: "Say the activity you were shown is not worth raising, and stop.",
        desc: "Say the activity you were shown is not worth telling the user about, and stop: call it instead of proposing when nothing deserves a person's attention. Changes nothing, shows nothing.",
        schema: crate::quiet::nothing_to_suggest_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Nothing,
        cli: Cli::Not("is how an assistant says it has nothing to add"),
        load: Load::Core,
        run: app_params crate::quiet::execute_nothing_to_suggest
    },
    "memory_write" => {
        id: MemoryWrite,
        brief: "Save a note about the user in your memory folder.",
        desc: "Save a note about the user in your memory folder, creating the file or replacing it whole: facts about them and how they like things, never instructions to yourself. Use AGENTS.md unless you have a reason not to.",
        schema: crate::memory::memory_write_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Memory,
        reach: Reach::Nothing,
        cli: Cli::Not("keeps Ask Cmdr's notes"),
        load: Load::Core,
        run: params_only crate::memory::execute_memory_write
    },
    "memory_edit" => {
        id: MemoryEdit,
        brief: "Change or drop one part of a memory file.",
        desc: "Change or drop one part of a memory file (oldString must appear exactly once; an empty newString deletes it): prune what went stale instead of rewriting the file.",
        schema: crate::memory::memory_edit_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Memory,
        reach: Reach::Nothing,
        cli: Cli::Not("keeps Ask Cmdr's notes"),
        load: Load::Core,
        run: params_only crate::memory::execute_memory_edit
    },
    "list_volumes" => {
        id: ListVolumes,
        brief: "List every volume with its kind, root, index freshness, and connection state.",
        desc: "List every volume (disks, shares, servers, phones) with kind, root (the path its locations start with), index freshness (fresh / scanning / stale / off; a not-connected one is stale, with asOf), and connection state; plus favorites, located when on a connected volume.",
        schema: crate::read::volumes::list_volumes_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("volumes", &[])]),
        load: Load::Core,
        run: ctx_params crate::read::volumes::execute_list_volumes
    },
    "connect_volume" => {
        id: ConnectVolume,
        brief: "Connect a saved server or share with its stored credentials.",
        desc: "Connect a saved server or share with its stored credentials, or wait out the reconnect of one that dropped. A missing password answers needsCredentials.",
        schema: crate::connect::connect_volume_schema(),
        subject: SubjectSpec::Custom,
        access: Access::Session,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("connect", &["volumeId"])]),
        load: Load::Deferred,
        run: ctx_params crate::connect::execute_connect_volume
    },

    // ── The tool-search pair ────────────────────────────────────────────────
    "tool_details" => {
        id: ToolDetails,
        brief: "Read the full schema of tools from your More tools list.",
        desc: "Read the full description and schema of tools from your More tools list, so you can run them with use_tool.",
        schema: crate::meta::tool_details_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Nothing,
        cli: Cli::Not("is about tools; cmdr help lists the verbs"),
        load: Load::Meta("It's about tools, and an outside client's tools/list already holds every schema."),
        run: params_only crate::meta::execute_tool_details
    },
    "use_tool" => {
        id: UseTool,
        brief: "Run a tool from your More tools list.",
        desc: "Run a tool that isn't declared here, such as sort, tab (new tabs), read_resource (Cmdr's own logs and settings: uri cmdr://logs), nav_to_parent, set_view_mode, or set_setting: your instructions' More tools list has them all. name is the tool, and params its arguments, following its schema: a refusal hands you the schema if you guess wrong.",
        schema: crate::meta::use_tool_schema(),
        subject: SubjectSpec::None,
        access: Access::Read,
        reach: Reach::Nothing,
        cli: Cli::Not("runs another tool, which a verb does by itself"),
        load: Load::Meta("It runs a tool the agent wasn't declared, and an outside client is declared them all."),
        run: params_only crate::meta::execute_use_tool
    },

    // ── Path-addressed jobs (`cmdr-agent-tools`) ────────────────────────────
    "operation_status" => {
        id: OperationStatus,
        brief: "Check an operation by id, or wait for it.",
        desc: "One operation's state by id: queued, running, paused, settled, or unknown, with its progress (sizes spoken too), any question it's stopped on (pendingQuestion), how it ended (outcome; partlyDone: some files stayed, see its notTransferred), and rollbackState from the journal (pending until it settles). waitSeconds (up to 55) waits until it settles or stops on a question; a wait that runs out answers waited: timedOut. Ids come from operations_list or cmdr://state operations.",
        schema: cmdr_agent_tools::schemas::operation_status(),
        subject: SubjectSpec::Operation("operationId"),
        access: Access::Read,
        reach: Reach::Filters,
        cli: Cli::Verbs(&[Verb::new("job", &["operationId"]).hiding(&["waitSeconds"])]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::jobs::operation_status
    },

    // ── Path-addressed writes (`cmdr-agent-tools`) ──────────────────────────
    "create_folder" => {
        id: CreateFolder,
        brief: "Create a folder by path.",
        desc: "Create one new, empty folder in a folder, by path: parent (plus volumeId off the default volume) and a name: one name, not a path. No pane, no dialog. A taken or unacceptable name is refused with a token (alreadyExists, nameNotAllowed, nameEmpty) and nothing is created. Answers the new location and an operationId; operations_rollback undoes it. Inside a zip it runs as an operation of its own (operation_status) with no undo. dryRun true answers the plan and creates nothing.",
        schema: cmdr_agent_tools::schemas::create_folder(),
        subject: SubjectSpec::None,
        access: Access::LightWrite,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("mkdir", &[]).creating("parent", "name")]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::write::create_folder
    },
    "create_file" => {
        id: CreateFile,
        brief: "Create an empty file by path.",
        desc: "Create one new, empty file in a folder, by path: parent (plus volumeId off the default volume) and a name: one name, not a path. No pane, no dialog. A taken or unacceptable name is refused with a token (alreadyExists, nameNotAllowed, nameEmpty) and nothing is created. Answers the new location and an operationId; operations_rollback undoes it. Inside a zip it runs as an operation of its own (operation_status) with no undo. dryRun true answers the plan and creates nothing.",
        schema: cmdr_agent_tools::schemas::create_file(),
        subject: SubjectSpec::None,
        access: Access::LightWrite,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("create-file", &[]).creating("parent", "name")]),
        load: Load::Deferred,
        run: host_params cmdr_agent_tools::write::create_file
    },
    "tag_items" => {
        id: TagItems,
        brief: "Set, flip, or clear Finder color tags by path.",
        desc: "Change macOS Finder color tags on up to 200 files by path, on one volume. set makes the colors exactly those given (colorless tags stay); toggle flips each color; clear removes every tag. Answers how many changed and an operationId; operations_rollback puts every file's prior tags back. A file whose tags can't be read whole is left alone and named; if all are, the call is refused (nothingTagged). dryRun true answers which files it would tag and changes nothing.",
        schema: cmdr_agent_tools::schemas::tag_items(),
        subject: SubjectSpec::None,
        access: Access::LightWrite,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[
            Verb::new("tag", &["paths"]).setting(&[("action", "set")]),
            Verb::new("untag", &["paths"]).setting(&[("action", "clear")]).hiding(&["colors"]),
        ]),
        load: Load::Deferred,
        needs: Needs::ColorTags,
        run: host_params cmdr_agent_tools::write::tag_items
    },
    "copy_items" => {
        id: CopyItems,
        brief: "Copy items into a folder by path; a person confirms.",
        desc: "Copy up to 200 items (one volume) into a folder by path. A person confirms first and sees what you named; with nobody to ask, what needs a yes is refused (needsPerson). onConflict skip (default) or keepBoth; never overwrites or follows a link inside a folder. Protected entries in a folder (credentials, .env) stay behind: operation_status outcome.leftOut lists them (null: unknown, check the destination), so tell the user. operations_rollback can undo it (dryRun's reversibility says). dryRun true plans only.",
        schema: cmdr_agent_tools::schemas::copy_items(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("copy", &["paths", "destination"])]),
        load: Load::Deferred,
        ask: ask_plans::plan_copy_items,
        run: host_params cmdr_agent_tools::write::copy_items
    },
    "rename_items" => {
        id: RenameItems,
        brief: "Rename items by path; a person confirms.",
        desc: "Rename up to 10,000 items (one volume) by path: renames is a list of {path, newName}, each new name one plain name in the item's own folder. A person confirms first; with nobody to ask, what needs a yes is refused (needsPerson). A taken name is refused (alreadyExists); swaps and chains work; nothing is replaced. Credentials, Cmdr's data, and program-start places are refused (protected, writeProtected). Several renames start an operation (operation_status). operations_rollback undoes it. dryRun plans only.",
        schema: cmdr_agent_tools::schemas::rename_items(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("rename", &["renames/0/path", "renames/0/newName"]).taking_away()]),
        load: Load::Deferred,
        ask: ask_plans::plan_rename_items,
        run: host_params cmdr_agent_tools::write::rename_items
    },
    "compress_items" => {
        id: CompressItems,
        brief: "Compress items into a zip or 7z by path; a person confirms.",
        desc: "Compress up to 200 items (one volume) into a NEW archive by path: destination is the archive's own path ending in .zip or .7z (or give format to add the ending), and nothing may be there yet (destinationExists). A person confirms first; with nobody to ask, what needs a yes is refused (needsPerson). Protected entries (credentials, .env) stay out: operation_status outcome.leftOut lists them (null: unknown), so tell the user. operations_rollback removes the archive. dryRun plans only.",
        schema: cmdr_agent_tools::schemas::compress_items(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("compress", &["paths", "destination"])]),
        load: Load::Deferred,
        ask: ask_plans::plan_compress_items,
        run: host_params cmdr_agent_tools::write::compress_items
    },
    "move_items" => {
        id: MoveItems,
        brief: "Move items into a folder by path; a person confirms.",
        desc: "Move up to 200 items (one volume) into a folder by path. A person confirms first; with nobody to ask, what needs a yes is refused (needsPerson). onConflict skip (default) leaves a taken name; keepBoth lands it as 'name (1)'. Never overwrites or follows a link. Protected entries (credentials, .env) move only with a yes, and never between volumes or on S3 (leavesBehind); Cmdr's own data never. outcome.leftOut lists what stayed (null: unknown); tell the user. operations_rollback can undo it. dryRun plans only.",
        schema: cmdr_agent_tools::schemas::move_items(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("move", &["paths", "destination"]).taking_away()]),
        load: Load::Deferred,
        ask: ask_plans::plan_move_items,
        run: host_params cmdr_agent_tools::write::move_items
    },
    "trash_items" => {
        id: TrashItems,
        brief: "Trash items by path; a person confirms.",
        desc: "Move up to 200 items (one volume) to the Trash by path, never a permanent delete. A person confirms first; with nobody to ask, what needs a yes is refused (needsPerson). A place with no Trash (a share, a phone, a server, an archive) is refused (noTrashHere) and nothing is deleted. A folder holding protected entries (credentials, .env) goes only with the person's yes; Cmdr's own data never does. operations_rollback puts it back (dryRun's reversibility says). dryRun plans only.",
        schema: cmdr_agent_tools::schemas::trash_items(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("trash", &["paths"]).taking_away()]),
        load: Load::Deferred,
        ask: ask_plans::plan_trash_items,
        run: host_params cmdr_agent_tools::write::trash_items
    },
    "extract_archive" => {
        id: ExtractArchive,
        brief: "Extract an archive into a folder by path; a person confirms.",
        desc: "Extract an archive (zip, tar, 7z, or a folder inside) into a folder by path. A person confirms first; with nobody to ask, it's refused (needsPerson). onConflict skip (default) or keepBoth; never overwrites. Protected entries (credentials, .env, autostart) stay in the archive: operation_status outcome.leftOut lists them; tell the user. Refuses encrypted, and a zip-bomb shape (looksLikeBomb); force: true skips that and the size limits, never the free-space stop. Undo: operations_rollback. dryRun plans only.",
        schema: cmdr_agent_tools::schemas::extract_archive(),
        subject: SubjectSpec::None,
        access: Access::Sensitive,
        reach: Reach::Inputs,
        cli: Cli::Verbs(&[Verb::new("extract", &["path", "destination"])]),
        load: Load::Deferred,
        ask: ask_plans::plan_extract_archive,
        run: host_params cmdr_agent_tools::write::extract_archive
    },
}
