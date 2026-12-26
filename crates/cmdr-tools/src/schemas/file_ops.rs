//! File-operation and tag tool schemas.

use serde_json::{Value, json};

/// The pane an Initiate or LightWrite tool acts on, which every one of them requires: focus moves
/// silently (`nav_to_path` and `select` move it), so an unnamed pane can aim at the wrong one.
fn pane_prop(description: &str) -> Value {
    json!({ "type": "string", "enum": ["left", "right"], "description": description })
}

/// `copy` and `move`'s `onConflict`: a preset the dialog opens on, ❌ never a decision.
fn on_conflict_prop() -> Value {
    json!({
        "type": "string",
        "enum": ["stop", "skip_all", "overwrite_all", "rename_all", "overwrite_smaller_all", "overwrite_older_all"],
        "description": "What the dialog's 'files already exist' choice opens on, for clashing FILES. A person still confirms, and can change it. Omit for their saved choice. Folders always merge. 'stop' asks per file. overwrite_smaller_all / overwrite_older_all overwrite only when the destination is strictly smaller / older, and skip otherwise."
    })
}

pub fn copy_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("The pane to copy from; the other pane's folder is the destination."),
            "onConflict": on_conflict_prop()
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn move_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("The pane to move from; the other pane's folder is the destination."),
            "onConflict": on_conflict_prop()
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn compress_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("The pane to compress from; the archive lands in the other pane's folder.")
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn delete_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("The pane to delete from."),
            "mode": {
                "type": "string",
                "enum": ["trash", "delete"],
                "description": "What the dialog opens on: trash = move to Trash; delete = permanent. Omit for the pane's default (a volume without a trash, or the trash turned off in Settings, forces permanent)."
            }
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn change_attributes_schema() -> Value {
    let flag_list = |description: &str| {
        json!({
            "type": "array",
            "items": { "type": "string", "enum": ["locked", "hidden"] },
            "description": description
        })
    };
    let dos_list = |description: &str| {
        json!({
            "type": "array",
            "items": { "type": "string", "enum": ["readOnly", "hidden", "system", "archive"] },
            "description": description
        })
    };
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("The pane whose selection (else cursor item) the dialog opens on."),
            "mode": {
                "type": "string",
                "description": "Octal mode: three digits set the nine rwx bits (644), four also set setuid, setgid, and sticky (4755). Not with symbolic."
            },
            "symbolic": {
                "type": "string",
                "description": "chmod symbolic clauses, comma-separated: u+x,g-w, a=rX, o-rwx. No who means everyone (no umask). X (smart execute) only with + or =. Not with mode."
            },
            "flagsOn": flag_list("macOS flags to turn on."),
            "flagsOff": flag_list("macOS flags to turn off."),
            "dosOn": dos_list("DOS attributes to turn on (Windows, SMB shares). readOnly lands on files only."),
            "dosOff": dos_list("DOS attributes to turn off."),
            "inside": {
                "type": "string",
                "enum": ["files", "folders", "both"],
                "description": "Also change what's inside the selected folders: the files, the folders, or both. Omit to change the selected items alone."
            },
            "smartExecute": {
                "type": "boolean",
                "description": "An execute bit turned on lands on folders, and on files that already have one (chmod X)."
            }
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn rename_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("Which pane to rename in."),
            "name": {
                "type": "string",
                "description": "Current filename to rename. Defaults to the cursor item. Errors if it isn't in the listing."
            },
            "newName": {
                "type": "string",
                "description": "The proposed new name (a name, not a path)."
            }
        },
        "required": ["pane", "newName"],
        "additionalProperties": false
    })
}

pub fn mkdir_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "Folder name: creates it directly. Omit to open the naming dialog for a person."
            },
            "pane": pane_prop("Which pane to create in.")
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn mkfile_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "description": "Filename: creates it directly. Omit to open the naming dialog for a person."
            },
            "pane": pane_prop("Which pane to create in.")
        },
        "required": ["pane"],
        "additionalProperties": false
    })
}

pub fn tag_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pane": pane_prop("Which pane to act in."),
            "action": {
                "type": "string",
                "enum": ["set", "toggle", "clear", "add", "remove", "rename"],
                "description": "set | toggle | clear (colors) | add | remove (named tags) | rename (a tag across files)"
            },
            "names": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Filenames to tag. Defaults to the pane's selection, and refuses with neither. Errors if a name isn't in the listing."
            },
            "colors": {
                "type": "array",
                "items": {
                    "type": "string",
                    "enum": ["red", "orange", "yellow", "green", "blue", "purple", "gray"]
                },
                "description": "Finder color names. Required for set and toggle; ignored for clear. For add, at most one: the color a NEW tag gets (an existing tag keeps its own)."
            },
            "tags": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Tag names, for add and remove. Matched like Finder: case and Unicode form don't matter, so adding \"work\" where \"Work\" exists reuses it."
            },
            "from": {
                "type": "string",
                "description": "rename: the tag's current name (any case)."
            },
            "to": {
                "type": "string",
                "description": "rename: the new name. If it's a tag that already exists, the two merge into it, in its color."
            },
            "scope": {
                "type": "string",
                "enum": ["this_folder", "folder_and_inside", "spotlight"],
                "description": "rename: where to look, from the pane's folder. spotlight: every file on that disk Spotlight finds (local disks only). Default folder_and_inside."
            }
        },
        "required": ["pane", "action"],
        "additionalProperties": false
    })
}
