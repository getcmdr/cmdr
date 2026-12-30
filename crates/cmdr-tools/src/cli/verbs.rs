//! Every verb, by the tool it runs: what it takes by position, its own words for its help, and the table
//! plain output shows. A flag that says nothing here has the schema's words.

use super::{Cli, Verb, Waits};

/// `queue`'s verbs, one for each of its actions. Here to keep the table short.
pub(crate) const QUEUE: Cli = Cli::Verbs(&[
    Verb::new("pause", &["operationId"])
        .setting(&[("action", "pause")])
        .hiding(&["operationIds"])
        .saying("Pause a running job.")
        .explaining(&[("operationId", "The job's id, as cmdr jobs gives it.")]),
    Verb::new("resume", &["operationId"])
        .setting(&[("action", "resume")])
        .hiding(&["operationIds"])
        .saying("Go on with a paused job.")
        .explaining(&[("operationId", "The job's id, as cmdr jobs gives it.")]),
    Verb::new("cancel", &["operationIds"])
        .waiting(Waits::ForWhatItStops)
        .setting(&[("action", "cancel")])
        .hiding(&["operationId"])
        .saying("Cancel jobs. What they've done so far stays.")
        .explaining(&[("operationIds", "The jobs' ids, as cmdr jobs gives them.")]),
    Verb::new("start-now", &["operationId"])
        .setting(&[("action", "start_now")])
        .hiding(&["operationIds"])
        .saying("Start a queued job without waiting for its turn.")
        .explaining(&[("operationId", "The job's id, as cmdr jobs gives it.")]),
    Verb::new("skip-missing", &["operationId"])
        .setting(&[("action", "continue_without_gone")])
        .hiding(&["operationIds"])
        .saying("Go on without the items that are gone, for a job that asks about them.")
        .explaining(&[("operationId", "The job's id, as cmdr jobs gives it.")]),
    Verb::new("skip-locked", &["operationId"])
        .setting(&[("action", "skip_locked")])
        .hiding(&["operationIds"])
        .saying("Leave the locked items where they are, for a move that asks about them.")
        .explaining(&[("operationId", "The job's id, as cmdr jobs gives it.")]),
    Verb::new("pause-all", &[])
        .setting(&[("action", "pause_all")])
        .hiding(&["operationId", "operationIds"])
        .saying("Pause every running job."),
    Verb::new("resume-all", &[])
        .setting(&[("action", "resume_all")])
        .hiding(&["operationId", "operationIds"])
        .saying("Go on with every paused job."),
]);

/// `tag_items`' verbs. Here to keep the table short.
pub(crate) const TAG: Cli = Cli::Verbs(&[
    Verb::new("tag", &["paths"])
        .setting(&[("action", "set")])
        .saying("Give files exactly these Finder color tags, by path.")
        .explaining(&[("colors", "The Finder colors to set, at least one.")]),
    Verb::new("untag", &["paths"])
        .setting(&[("action", "clear")])
        .hiding(&["colors"])
        .saying("Remove every Finder color tag from files, by path.")
        .explaining(&[(
            "paths",
            "The files to clear: absolute or ~-relative paths, all on one volume.",
        )]),
]);

/// Whatever a verb copies, moves, or packs is on one volume, and the schema's words are for a model.
const DESTINATION: (&str, &str) = ("destination", "The folder they go in.");

/// `copy_items`' verb.
pub(crate) const COPY: Cli = Cli::Verbs(&[Verb::new("copy", &["paths", "destination"])
    .waiting(Waits::ForItsOwn)
    .saying("Copy files and folders into a folder. A person confirms in Cmdr.")
    .explaining(&[
        ("paths", "The files and folders to copy, all on one volume."),
        DESTINATION,
    ])]);

/// `move_items`' verb.
pub(crate) const MOVE: Cli = Cli::Verbs(&[Verb::new("move", &["paths", "destination"])
    .waiting(Waits::ForItsOwn)
    .taking_away()
    .saying("Move files and folders into a folder. A person confirms in Cmdr.")
    .explaining(&[
        ("paths", "The files and folders to move, all on one volume."),
        DESTINATION,
    ])]);

/// `trash_items`' verb.
pub(crate) const TRASH: Cli = Cli::Verbs(&[Verb::new("trash", &["paths"])
    .waiting(Waits::ForItsOwn)
    .taking_away()
    .saying("Move files and folders to the Trash. A person confirms in Cmdr.")
    .explaining(&[("paths", "The files and folders to trash, all on one volume.")])]);

/// `rename_items`' verb: one item, the first row of the tool's list.
pub(crate) const RENAME: Cli = Cli::Verbs(&[Verb::new("rename", &["renames/0/path", "renames/0/newName"])
    .waiting(Waits::ForItsOwn)
    .taking_away()
    .saying("Give a file or folder another name in the same folder. A person confirms in Cmdr.")
    .explaining(&[
        ("renames/0/path", "The file or folder to rename."),
        ("renames/0/newName", "Its new name: a name, not a path."),
    ])]);

/// `compress_items`' verb.
pub(crate) const COMPRESS: Cli = Cli::Verbs(&[Verb::new("compress", &["paths", "destination"])
    .waiting(Waits::ForItsOwn)
    .saying("Pack files and folders into a new zip or 7z archive. A person confirms in Cmdr.")
    .explaining(&[
        ("paths", "The files and folders to pack, all on one volume."),
        (
            "destination",
            "The new archive's path, ending in .zip or .7z. Nothing may be there yet.",
        ),
    ])]);

/// `extract_archive`'s verb.
pub(crate) const EXTRACT: Cli = Cli::Verbs(&[Verb::new("extract", &["path", "destination"])
    .waiting(Waits::ForItsOwn)
    .saying("Extract an archive into a folder. A person confirms in Cmdr.")
    .explaining(&[
        (
            "path",
            "The archive (zip, tar, 7z, and the like), or a folder inside one, like photos.zip/2026.",
        ),
        ("destination", "The folder the files land in."),
    ])]);

/// `create_folder`'s verb.
pub(crate) const MKDIR: Cli = Cli::Verbs(&[Verb::new("mkdir", &[])
    .waiting(Waits::ForItsOwn)
    .creating("parent", "name")
    .saying("Create a folder.")
    .explaining(&[(
        "name",
        "The new folder. Its last part is the name, and the folder above it has to be there.",
    )])]);

/// `create_file`'s verb.
pub(crate) const CREATE_FILE: Cli = Cli::Verbs(&[Verb::new("create-file", &[])
    .waiting(Waits::ForItsOwn)
    .creating("parent", "name")
    .saying("Create an empty file.")
    .explaining(&[(
        "name",
        "The new file. Its last part is the name, and the folder it goes in has to be there.",
    )])]);

/// `connect_volume`'s verb.
pub(crate) const CONNECT: Cli = Cli::Verbs(&[Verb::new("connect", &["volumeId"])
    .explaining(&[("volumeId", "The server's or share's id, as cmdr volumes gives it.")])]);

/// `eject`'s verb.
pub(crate) const EJECT: Cli =
    Cli::Verbs(&[Verb::new("eject", &["volumeId"]).explaining(&[("volumeId", "Its id, as cmdr volumes gives it.")])]);

/// `inspect_file`'s verb.
pub(crate) const READ: Cli =
    Cli::Verbs(&[Verb::new("read", &["paths"]).explaining(&[("paths", "The files to read, 200 at most.")])]);

/// `image_facts`' verb.
pub(crate) const OCR: Cli =
    Cli::Verbs(&[Verb::new("ocr", &["paths"]).explaining(&[("paths", "The images, 200 at most.")])]);

/// `folder_importance`'s verb.
pub(crate) const IMPORTANCE: Cli =
    Cli::Verbs(&[Verb::new("importance", &["path"]).explaining(&[("path", "The folder to explain.")])]);

const OFFSET: (&str, &str) = ("offset", "How many to skip. A page that's cut says where to go on.");

/// `list_dir`'s verb. The columns are fields of a row; the first one that's there gets shown.
pub(crate) const LIST: Cli = Cli::Verbs(&[Verb::new("list", &["path"])
    .or_here("path")
    .saying("List a folder.")
    .explaining(&[("path", "The folder to list. Without it, the one you're in."), OFFSET])
    .showing(
        "children",
        &[("NAME", &["name"]), ("SIZE", &["size"]), ("MODIFIED", &["modified"])],
    )]);

/// `search`'s verb.
pub(crate) const SEARCH: Cli = Cli::Verbs(&[Verb::new("search", &["pattern"]).showing(
    "entries",
    &[("PATH", &["path"]), ("SIZE", &["size"]), ("MODIFIED", &["modified"])],
)]);

/// `folder_sizes`' verb. A row that has no size says why where the size goes.
pub(crate) const SIZE: Cli = Cli::Verbs(&[Verb::new("size", &["paths"])
    .saying("Say how big files and folders are, from the drive index.")
    .explaining(&[("paths", "The files and folders to size, 200 at most.")])
    .showing(
        "rows",
        &[
            ("PATH", &["location/path"]),
            ("KIND", &["kind"]),
            ("SIZE", &["size", "sizeUnknown/why", "miss"]),
        ],
    )]);

/// `list_volumes`' verb.
pub(crate) const VOLUMES: Cli = Cli::Verbs(&[Verb::new("volumes", &[]).showing(
    "volumes",
    &[
        ("NAME", &["name"]),
        ("KIND", &["kind"]),
        ("ID", &["id"]),
        ("ROOT", &["root"]),
    ],
)]);

/// `operations_list`'s verb.
pub(crate) const JOBS: Cli = Cli::Verbs(&[Verb::new("jobs", &[])
    .saying("List file jobs, newest first, with filters.")
    .explaining(&[OFFSET])
    .showing(
        "operations",
        &[
            ("ID", &["operationId"]),
            ("KIND", &["kind"]),
            ("STATUS", &["executionStatus"]),
            ("STARTED", &["startedAt"]),
            ("FROM", &["from"]),
            ("TO", &["to"]),
            ("ITEMS", &["names"]),
        ],
    )]);

/// `operations_get`'s verb.
pub(crate) const JOB_ITEMS: Cli = Cli::Verbs(&[Verb::new("job-items", &["operationId"])
    .saying("List what a job did to each item.")
    .explaining(&[("operationId", "The job's id, as cmdr jobs gives it."), OFFSET])
    .showing(
        "items",
        &[
            ("OUTCOME", &["outcome"]),
            ("FROM", &["sourcePath"]),
            ("TO", &["destPath"]),
        ],
    )]);

/// `operation_status`' verb.
pub(crate) const JOB: Cli = Cli::Verbs(&[Verb::new("job", &["operationId"])
    .waiting(Waits::IfAsked)
    .hiding(&["waitSeconds", "untilProgress"])
    .saying("Say how a job is going, or how it ended.")
    .explaining(&[(
        "operationId",
        "The job's id, as cmdr jobs or the command that started it gives it.",
    )])]);
