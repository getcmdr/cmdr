//! Cells against a virtual MTP device, one gate for them all (`../mod.rs`).

/// "A copy keeps the source's date" onto and off a virtual MTP device.
mod mtp_dates_test;
/// Originals with dates that change on the phone while a move or a compress takes them off it.
mod mtp_last_look_test;
/// Each item under its own name, onto and within a virtual MTP device, then undone.
mod mtp_named_leaves_test;
/// A phone's items copied and moved into the folder they're already in.
mod mtp_same_folder_test;
/// A phone's file edited in the person's own app, saved back over MTP, cable pulled at every step.
mod mtp_save_back_test;
/// Two same-named items in a device folder, copied off: both land.
mod mtp_twins_test;
/// A move off a phone that dates nothing, and the delete of its originals a person asks for.
mod mtp_undated_test;
/// A phone's items copied to another folder of the same phone, and next to themselves.
mod mtp_within_phone_test;
