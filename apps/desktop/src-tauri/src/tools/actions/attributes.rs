//! `change_attributes`: opens the Change attributes dialog on a pane's selection (else its cursor
//! item), prefilled with the change the caller named, for a person to confirm.
//!
//! The params become the dialog's own wire request (`AttributeChangeRequest`), so the dialog marks
//! exactly those controls touched and a person sees, and confirms, the same change the Change
//! button would send. Nothing changes here: the dialog's Change starts the operation.

use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::file_ops::{check_operation_has_target, open_dialog};
use super::{ToolError, ToolResult, refuse_while_dialog_blocks, required_pane_param};
use crate::tools::policy::ToolCtx;
use cmdr_operations::{AttributeChangeRequest, AttributeDos, AttributeFlag, AttributesInsideChoice};

const ATTRIBUTES_DIALOG: &str = "change-attributes";

/// Execute `change_attributes`: the prefilled dialog, awaiting a person.
pub async fn execute_change_attributes<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    refuse_while_dialog_blocks(app, "change attributes")?;
    let prefill = request_from_params(params)?;
    check_operation_has_target(app, params, "change attributes").await?;
    let pane = required_pane_param(params)?;
    let prefill =
        serde_json::to_value(prefill).map_err(|e| ToolError::internal(format!("Couldn't encode the change: {e}")))?;
    open_dialog(
        app,
        "change attributes",
        "mcp-change-attributes",
        ctx.stamp(json!({ "pane": pane, "prefill": prefill })),
        ATTRIBUTES_DIALOG,
    )
    .await
}

/// The tool's params as the dialog's request: `mode` OR `symbolic` for the mode, the flag and DOS
/// lists, `inside`, and `smartExecute`. Anything left out stays untouched in the dialog.
pub(crate) fn request_from_params(params: &Value) -> Result<AttributeChangeRequest, ToolError> {
    let mut request = AttributeChangeRequest {
        mode_on: 0,
        mode_off: 0,
        flags_on: names(params, "flagsOn", flag_of)?,
        flags_off: names(params, "flagsOff", flag_of)?,
        dos_on: names(params, "dosOn", dos_of)?,
        dos_off: names(params, "dosOff", dos_of)?,
        smart_execute: params.get("smartExecute").and_then(Value::as_bool).unwrap_or(false),
        inside: match params.get("inside").and_then(Value::as_str) {
            None => None,
            Some("files") => Some(AttributesInsideChoice::Files),
            Some("folders") => Some(AttributesInsideChoice::Folders),
            Some("both") => Some(AttributesInsideChoice::Both),
            Some(other) => {
                return Err(ToolError::invalid_params(format!(
                    "inside must be 'files', 'folders', or 'both' (got '{other}')"
                )));
            }
        },
    };
    if request.flags_on.iter().any(|f| request.flags_off.contains(f))
        || request.dos_on.iter().any(|d| request.dos_off.contains(d))
    {
        return Err(ToolError::invalid_params(
            "A flag or attribute can't be both turned on and turned off",
        ));
    }
    let mode = params.get("mode").and_then(Value::as_str);
    let symbolic = params.get("symbolic").and_then(Value::as_str);
    let bits = match (mode, symbolic) {
        (Some(_), Some(_)) => {
            return Err(ToolError::invalid_params("Give mode or symbolic, not both"));
        }
        (Some(octal), None) => parse_octal(octal).map_err(ToolError::invalid_params)?,
        (None, Some(text)) => parse_symbolic(text).map_err(ToolError::invalid_params)?,
        (None, None) => ModeBits::default(),
    };
    request.mode_on = bits.on;
    request.mode_off = bits.off;
    request.smart_execute |= bits.smart_execute;
    Ok(request)
}

fn names<T>(params: &Value, key: &str, of: fn(&str) -> Option<T>) -> Result<Vec<T>, ToolError> {
    let Some(list) = params.get(key) else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .ok_or_else(|| ToolError::invalid_params(format!("{key} must be a list")))?;
    list.iter()
        .map(|v| {
            v.as_str()
                .and_then(of)
                .ok_or_else(|| ToolError::invalid_params(format!("{key} has an unknown name: {v}")))
        })
        .collect()
}

fn flag_of(name: &str) -> Option<AttributeFlag> {
    match name {
        "locked" => Some(AttributeFlag::Locked),
        "hidden" => Some(AttributeFlag::Hidden),
        _ => None,
    }
}

fn dos_of(name: &str) -> Option<AttributeDos> {
    match name {
        "readOnly" => Some(AttributeDos::ReadOnly),
        "hidden" => Some(AttributeDos::Hidden),
        "system" => Some(AttributeDos::System),
        "archive" => Some(AttributeDos::Archive),
        _ => None,
    }
}

/// Mode bits turned on and off, never both for one bit.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ModeBits {
    pub on: u32,
    pub off: u32,
    /// A `+X` turned execute on the `chmod X` way.
    pub smart_execute: bool,
}

impl ModeBits {
    fn set(&mut self, bits: u32) {
        self.on |= bits;
        self.off &= !bits;
    }

    fn clear(&mut self, bits: u32) {
        self.off |= bits;
        self.on &= !bits;
    }
}

const SETUID: u32 = 0o4000;
const SETGID: u32 = 0o2000;
const STICKY: u32 = 0o1000;

/// Three octal digits set the nine `rwx` bits and leave the specials alone; four set all twelve.
/// The dialog's octal field reads the same way.
pub(crate) fn parse_octal(text: &str) -> Result<ModeBits, String> {
    let text = text.trim();
    let refused = || format!("mode must be three or four octal digits, like 644 or 4755 (got '{text}')");
    let covered = match text.len() {
        3 => 0o777,
        4 => 0o7777,
        _ => return Err(refused()),
    };
    // Digits only: `from_str_radix` also takes a leading `+`, which would read `+64` as 064.
    if !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return Err(refused());
    }
    let value = u32::from_str_radix(text, 8).map_err(|_| refused())?;
    Ok(ModeBits {
        on: value & covered,
        off: !value & covered,
        smart_execute: false,
    })
}

/// `chmod`'s symbolic syntax: comma-separated clauses of `[ugoa]*` then one or more `[+-=][rwxXst]*`
/// (`u+x,g-w`, `a=rX`, `o-rwx`). Later clauses win over earlier ones. Two differences from `chmod`:
/// no `who` means everyone, never masked by a umask; and `X` only turns execute on (`+X`, `=X`),
/// which sets the dialog's smart execute, so it can't be mixed with a plain `+x`.
pub(crate) fn parse_symbolic(text: &str) -> Result<ModeBits, String> {
    let mut bits = ModeBits::default();
    let mut plain_execute_on = false;
    for clause in text.split(',') {
        let clause = clause.trim();
        let bad = || format!("'{clause}' isn't a chmod clause like u+x, g-w, or a=rX");
        let who_end = clause.find(['+', '-', '=']).ok_or_else(bad)?;
        let (who, mut rest) = clause.split_at(who_end);
        let classes = who_classes(who).ok_or_else(bad)?;
        while let Some(op) = rest.chars().next() {
            let perms_end = rest[1..].find(['+', '-', '=']).map_or(rest.len(), |i| i + 1);
            let perms = &rest[1..perms_end];
            rest = &rest[perms_end..];
            let mut wanted = 0;
            let mut smart = false;
            for p in perms.chars() {
                wanted |= match p {
                    'r' => spread(0o4, classes),
                    'w' => spread(0o2, classes),
                    'x' => spread(0o1, classes),
                    'X' => {
                        smart = true;
                        spread(0o1, classes)
                    }
                    's' => special_bits(classes, SETUID, SETGID, 0),
                    't' => special_bits(classes, 0, 0, STICKY),
                    _ => return Err(bad()),
                };
            }
            if smart && op == '-' {
                return Err(format!("'{clause}': X only turns execute on (+X or =X)"));
            }
            if perms.contains('x') && op != '-' {
                plain_execute_on = true;
            }
            bits.smart_execute |= smart;
            match op {
                '+' => bits.set(wanted),
                '-' => bits.clear(wanted),
                _ => {
                    let reach = spread(0o7, classes) | special_bits(classes, SETUID, SETGID, STICKY);
                    bits.clear(reach & !wanted);
                    bits.set(wanted);
                }
            }
        }
    }
    if bits.smart_execute && plain_execute_on {
        return Err("Use x or X, not both: X makes every execute bit turned on smart".to_string());
    }
    Ok(bits)
}

/// Who a clause names, as a `ugo` mask (`0b100` owner, `0b010` group, `0b001` others); none or `a`
/// is all three.
fn who_classes(who: &str) -> Option<u32> {
    if who.is_empty() {
        return Some(0b111);
    }
    who.chars().try_fold(0, |all, c| {
        Some(
            all | match c {
                'u' => 0b100,
                'g' => 0b010,
                'o' => 0b001,
                'a' => 0b111,
                _ => return None,
            },
        )
    })
}

/// A three-bit `rwx` value placed in each named class's digit.
fn spread(rwx: u32, classes: u32) -> u32 {
    let mut bits = 0;
    if classes & 0b100 != 0 {
        bits |= rwx << 6;
    }
    if classes & 0b010 != 0 {
        bits |= rwx << 3;
    }
    if classes & 0b001 != 0 {
        bits |= rwx;
    }
    bits
}

/// The special bits each named class carries: setuid with the owner, setgid with the group, sticky
/// with others.
fn special_bits(classes: u32, owner: u32, group: u32, others: u32) -> u32 {
    let mut bits = 0;
    if classes & 0b100 != 0 {
        bits |= owner;
    }
    if classes & 0b010 != 0 {
        bits |= group;
    }
    if classes & 0b001 != 0 {
        bits |= others;
    }
    bits
}

#[cfg(test)]
#[path = "attributes_test.rs"]
mod attributes_test;
