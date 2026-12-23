use super::*;

const TAG_SYMLINK: u32 = 0xA000_000C;
const TAG_JUNCTION: u32 = 0xA000_0003;
const TAG_CLOUD: u32 = 0x9000_001A;

/// One record as Windows packs it, its `NextEntryOffset` still zero.
fn record(name: &str, attributes: u32, tag: u32, len: i64, node: u128) -> Vec<u8> {
    let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = vec![0u8; FILE_NAME];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(END_OF_FILE, &len.to_le_bytes());
    put(FILE_ATTRIBUTES, &attributes.to_le_bytes());
    put(
        FILE_NAME_LENGTH,
        &u32::try_from(name.len()).expect("a short name").to_le_bytes(),
    );
    put(REPARSE_POINT_TAG, &tag.to_le_bytes());
    put(FILE_ID, &node.to_le_bytes());
    out.extend(name);
    out
}

/// `records` packed one after another, each on an 8-byte boundary, and the rest of the buffer
/// filled with what an earlier, longer answer left behind.
fn packed(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for (at, record) in records.iter().enumerate() {
        let start = out.len();
        out.extend(record);
        if at + 1 < records.len() {
            out.resize(out.len().next_multiple_of(8), 0);
            let next = u32::try_from(out.len() - start).expect("a small buffer");
            out[start..start + 4].copy_from_slice(&next.to_le_bytes());
        }
    }
    out.extend([0xAB; 64]);
    out
}

fn names(records: &[Record]) -> Vec<String> {
    records
        .iter()
        .map(|record| String::from_utf16(&record.name).expect("valid names"))
        .collect()
}

#[test]
fn every_record_reads_with_its_name_size_and_id_and_the_dot_entries_are_left_out() {
    let buffer = packed(&[
        record(".", ATTRIBUTE_DIRECTORY, 0, 0, 5),
        record("..", ATTRIBUTE_DIRECTORY, 0, 0, 6),
        record("árvíz.txt", 0x20, 0, 5_000_000_000, 7),
        record("folder", ATTRIBUTE_DIRECTORY, 0, 0, 8),
    ]);

    let read = records(&buffer).expect("well-formed records");

    assert_eq!(names(&read), ["árvíz.txt", "folder"]);
    assert_eq!(
        (read[0].kind, read[0].len, read[0].node),
        (Kind::File, 5_000_000_000, 7)
    );
    assert_eq!((read[1].kind, read[1].node), (Kind::Dir, 8));
}

/// A ReFS id fills all 128 bits: two files may differ in the high half alone.
#[test]
fn an_id_wider_than_64_bits_is_read_whole() {
    let wide = (0x0701_u128 << 64) | 0x42;
    let read = records(&packed(&[record("a", 0x20, 0, 1, wide)])).expect("well-formed");
    assert_eq!(read[0].node, wide);
}

/// `std`'s rule, so a bulk listing and an ordinary one never disagree on what to walk into.
#[test]
fn only_a_reparse_point_that_names_another_entry_is_a_link() {
    let reparse = ATTRIBUTE_REPARSE_POINT;
    assert_eq!(kind_of(reparse, TAG_SYMLINK), Some(Kind::Symlink));
    assert_eq!(
        kind_of(reparse | ATTRIBUTE_DIRECTORY, TAG_JUNCTION),
        Some(Kind::Symlink)
    );
    assert_eq!(kind_of(reparse, TAG_CLOUD), Some(Kind::File), "a OneDrive placeholder");
    assert_eq!(kind_of(reparse | ATTRIBUTE_DIRECTORY, TAG_CLOUD), Some(Kind::Dir));
    assert_eq!(
        kind_of(0x20, TAG_SYMLINK),
        Some(Kind::File),
        "a tag means nothing without the attribute"
    );
}

/// A folder link whose tag the server left out would read as a plain folder, and the walk would
/// go through it, round and round when it points back up. The ordinary listing reads the tag from
/// another field.
#[test]
fn a_reparse_point_with_no_tag_refuses_the_whole_listing() {
    for attributes in [ATTRIBUTE_REPARSE_POINT, ATTRIBUTE_REPARSE_POINT | ATTRIBUTE_DIRECTORY] {
        let buffer = packed(&[record("a", 0x20, 0, 1, 1), record("link", attributes, 0, 0, 2)]);
        assert_eq!(records(&buffer), None, "{attributes:#x}");
    }
}

/// A call that succeeds and writes nothing must not hand out the last call's records again: the
/// listing would never end.
#[test]
fn a_forgotten_answer_never_reads_as_the_next_one() {
    let mut bytes = packed(&[record("a", 0x20, 0, 1, 1), record("b", 0x20, 0, 2, 2)]);
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let mut buffer: Vec<u64> = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|word| u64::from_ne_bytes(*word))
        .collect();
    let read = |buffer: &[u64]| {
        let bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_ne_bytes()).collect();
        records(&bytes)
    };
    assert_eq!(read(&buffer).map(|found| found.len()), Some(2), "the control");

    forget(&mut buffer);

    assert_eq!(read(&buffer), None);
}

/// A name past the buffer, an odd name length, a next record that overlaps this one or sits
/// past the end, a negative size, an empty name, or no room for a record: no listing at all.
#[test]
fn a_record_that_makes_no_sense_refuses_the_whole_listing() {
    let good = || packed(&[record("a", 0x20, 0, 1, 1), record("b", 0x20, 0, 2, 2)]);
    assert!(records(&good()).is_some(), "the control");
    let broken = |at: usize, bytes: &[u8]| {
        let mut buffer = good();
        buffer[at..at + bytes.len()].copy_from_slice(bytes);
        records(&buffer)
    };

    assert_eq!(broken(FILE_NAME_LENGTH, &60_000u32.to_le_bytes()), None);
    assert_eq!(broken(FILE_NAME_LENGTH, &1u32.to_le_bytes()), None);
    assert_eq!(broken(FILE_NAME_LENGTH, &0u32.to_le_bytes()), None);
    assert_eq!(broken(NEXT_ENTRY_OFFSET, &8u32.to_le_bytes()), None);
    assert_eq!(broken(NEXT_ENTRY_OFFSET, &60_000u32.to_le_bytes()), None);
    assert_eq!(broken(END_OF_FILE, &(-1i64).to_le_bytes()), None);
    assert_eq!(records(&[0; 16]), None);
}
