use craft_anything_formats::fsread::{Limits, extfs};

const TABLE: usize = 12 * 1024;
const INODE: usize = TABLE + 10 * 256;

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn image(payload: &[u8]) -> Vec<u8> {
    let mut data = craft_anything_testkit::firmware::ext_image(false);
    let inodes = data[5120..7168].to_vec();
    data.resize(TABLE + 16 * 256, 0);
    put32(&mut data, 1028, 16);
    put32(&mut data, 2056, 12);
    data[1112..1114].copy_from_slice(&256u16.to_le_bytes());
    put32(&mut data, 1120, 0x8000); // INLINE_DATA filesystem feature.
    for number in 0..16 {
        data[TABLE + number * 256..TABLE + number * 256 + 128].copy_from_slice(&inodes[number * 128..number * 128 + 128]);
    }
    put32(&mut data, INODE + 4, payload.len() as u32);
    put32(&mut data, INODE + 32, 0x1000_0000);
    data[INODE + 40..INODE + 100].fill(0);
    data[INODE + 40..INODE + 40 + payload.len().min(60)].copy_from_slice(&payload[..payload.len().min(60)]);
    // A valid ibody attribute area with the required zero-length system.data value.
    data[INODE + 128..INODE + 130].copy_from_slice(&32u16.to_le_bytes());
    put32(&mut data, INODE + 160, 0xea02_0000);
    data[INODE + 164] = 4;
    data[INODE + 165] = 7;
    data[INODE + 180..INODE + 184].copy_from_slice(b"data");
    data
}

#[test]
fn small_inline_files_are_bytes_in_the_inode_not_block_numbers() {
    for length in [0, 1, 59, 60] {
        let payload: Vec<_> = (0..length).map(|i| (i * 17 + 1) as u8).collect();
        let result = extfs::read(&image(&payload), &Limits::default());
        assert!(result.complete, "length {length}: {:?}", result.warnings);
        assert_eq!(result.format, "ext4");
        let entry = result.entries.iter().find(|e| e.path == "hello.txt").unwrap();
        assert_eq!(entry.size, length as u64);
        assert_eq!(entry.data.as_deref(), Some(payload.as_slice()));
        assert_eq!(result.entries.iter().find(|e| e.path == "sub/note").unwrap().data.as_deref(), Some(b"nested note".as_slice()));
    }
}

#[test]
fn larger_or_unadvertised_inline_data_remains_unrecovered() {
    for feature in [0, 0x8000] {
        let mut data = image(&[0; 61]);
        put32(&mut data, 1120, feature);
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete);
        assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none());
    }
    let mut data = image(b"content");
    put32(&mut data, 1120, 0);
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none());
}

#[test]
fn inline_files_share_existing_file_and_total_byte_budgets() {
    let data = image(b"inline content");
    let result = extfs::read(&data, &Limits { max_file_bytes: 5, ..Limits::default() });
    assert!(!result.complete);
    assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none());
    let result = extfs::read(&data, &Limits::default());
    assert_eq!(result.bytes, 1024 + 1024 + 14 + 11);
}

#[test]
fn inline_directories_do_not_use_the_block_directory_layout() {
    let mut data = image(b"content");
    let root = TABLE + 256;
    put32(&mut data, root + 32, 0x1000_0000);
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.is_empty());
    assert!(result.warnings.iter().any(|w| w.contains("inline directory")));
}

/// Give an inode a `system.data` attribute with `value`, stored at the end of the inode.
fn set_tail(data: &mut [u8], inode: usize, value: &[u8]) {
    data[inode + 128..inode + 130].copy_from_slice(&32u16.to_le_bytes());
    put32(data, inode + 160, 0xea02_0000);
    data[inode + 164..inode + 180].fill(0);
    data[inode + 164] = 4;
    data[inode + 165] = 7;
    data[inode + 166..inode + 168].copy_from_slice(&((92 - value.len()) as u16).to_le_bytes());
    put32(data, inode + 172, value.len() as u32);
    data[inode + 180..inode + 184].copy_from_slice(b"data");
    data[inode + 256 - value.len()..inode + 256].copy_from_slice(value);
}

fn dir_entry(child: u32, rec_len: usize, name: &str) -> Vec<u8> {
    let mut entry = child.to_le_bytes().to_vec();
    entry.extend((rec_len as u16).to_le_bytes());
    entry.extend([name.len() as u8, 0]);
    entry.extend(name.as_bytes());
    entry.resize(rec_len, 0);
    entry
}

/// Turn the "sub" directory (inode 12) into an inline one: "note" in `i_block`, "late" (the file
/// also named hello.txt) in the attribute.
fn inline_sub(data: &mut [u8]) -> usize {
    let sub = TABLE + 11 * 256;
    put32(data, sub + 4, 60 + 16);
    put32(data, sub + 32, 0x1000_0000);
    put32(data, sub + 40, 2); // The parent's inode.
    data[sub + 44..sub + 100].copy_from_slice(&dir_entry(13, 56, "note"));
    set_tail(data, sub, &dir_entry(11, 16, "late"));
    sub
}

#[test]
fn longer_inline_files_continue_in_the_system_data_attribute() {
    for length in [61, 100, 128] {
        let payload: Vec<_> = (0..length).map(|i| (i * 17 + 1) as u8).collect();
        let mut data = image(&payload);
        set_tail(&mut data, INODE, &payload[60..]);
        let result = extfs::read(&data, &Limits::default());
        assert!(result.complete, "length {length}: {:?}", result.warnings);
        assert_eq!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.as_deref(), Some(payload.as_slice()));
    }
}

#[test]
fn a_damaged_system_data_attribute_leaves_the_file_unrecovered() {
    let payload = [7; 100];
    let mut good = image(&payload);
    set_tail(&mut good, INODE, &payload[60..]);
    // The attribute area's magic, the name, a value in another inode, a value over the entries,
    // a value past the inode, and one too short for the file's size.
    for (at, value) in [(162, 0), (180, 0), (168, 9), (166, 0), (166, 90), (172, 39)] {
        let mut data = good.clone();
        data[INODE + at..INODE + at + 2].copy_from_slice(&(value as u16).to_le_bytes());
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete, "offset {at}");
        assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none(), "offset {at}");
        assert!(result.entries.iter().any(|e| e.path == "sub/note"), "offset {at}: the rest is still read");
    }
}

#[test]
fn a_second_system_data_attribute_leaves_the_file_unrecovered() {
    let mut data = image(&[7; 100]);
    set_tail(&mut data, INODE, &[7; 40]);
    data.copy_within(INODE + 164..INODE + 184, INODE + 184);
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none());
}

#[test]
fn inline_directories_list_both_of_their_parts() {
    let mut data = image(b"content");
    inline_sub(&mut data);
    let result = extfs::read(&data, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/note").unwrap().data.as_deref(), Some(b"nested note".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/late").unwrap().data.as_deref(), Some(b"content".as_slice()));
}

#[test]
fn an_inline_directory_entry_stays_in_its_own_part() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    data[sub + 48..sub + 50].copy_from_slice(&72u16.to_le_bytes()); // Runs on into the attribute.
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().any(|e| e.path == "sub/late"), "the attribute's own list is still read");
}

#[test]
fn short_inline_content_needs_a_sound_attribute_too() {
    let mut file = image(b"content");
    file[INODE + 162] = 0; // The attribute area's magic.
    let mut link = file.clone();
    link[INODE..INODE + 2].copy_from_slice(&0xa1ffu16.to_le_bytes());
    for data in [file, link] {
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete);
        let entry = result.entries.iter().find(|e| e.path == "hello.txt").unwrap();
        assert!(entry.data.is_none() && entry.symlink_target.is_none());
    }
}

#[test]
fn a_name_that_does_not_fit_its_entry_is_left_out_and_reported() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    // The entry has room for 48 bytes; a name of none is no better.
    for length in [49, 0] {
        data[sub + 50] = length;
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete);
        assert!(result.warnings.iter().any(|w| w.contains("not fully read")), "{:?}", result.warnings);
        assert!(result.entries.iter().all(|e| e.path != "sub/" && e.path != "sub/note"));
        assert!(result.entries.iter().any(|e| e.path == "sub/late"));
    }
}

#[test]
fn an_entry_whose_inode_is_out_of_reach_is_reported() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    put32(&mut data, sub + 44, 9999);
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.warnings.iter().any(|w| w.contains("sub/note: inode 9999")), "{:?}", result.warnings);
    assert!(result.entries.iter().any(|e| e.path == "sub/late"));
}

#[test]
fn an_inline_directory_shorter_than_its_attribute_is_reported() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    put32(&mut data, sub + 4, 60);
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().any(|e| e.path == "sub/note"));
}

#[test]
fn a_directory_listed_twice_is_read_once_and_reported() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    put32(&mut data, sub + 44, 12); // "note" is "sub" itself.
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.warnings.iter().any(|w| w.contains("sub/note: directory not read")), "{:?}", result.warnings);
    assert!(result.entries.iter().any(|e| e.path == "sub/late"));
}

#[test]
fn an_unused_entry_after_the_last_allowed_one_is_not_missing() {
    let mut data = image(b"content");
    let sub = inline_sub(&mut data);
    let count = extfs::read(&data, &Limits::default()).entries.len();
    let limits = Limits { max_entries: count - 1, ..Limits::default() };
    assert!(!extfs::read(&data, &limits).complete);
    set_tail(&mut data, sub, &dir_entry(0, 16, ""));
    let result = extfs::read(&data, &limits);
    assert_eq!(result.entries.len(), count - 1);
    assert!(result.complete, "{:?}", result.warnings);
}

#[test]
fn the_name_limit_does_not_count_dot_entries() {
    let mut data = image(b"content");
    let name = data.windows(9).position(|w| w == b"hello.txt").unwrap();
    data[name - 2] = 1;
    let sub = data.windows(3).position(|w| w == b"sub").unwrap();
    data[sub - 2] = 1;
    let note = data.windows(4).position(|w| w == b"note").unwrap();
    data[note - 2] = 1;
    let result = extfs::read(&data, &Limits { max_name: 1, ..Limits::default() });
    assert!(result.complete, "{:?}", result.warnings);
    assert!(result.entries.iter().any(|e| e.path == "s/n") && result.entries.iter().any(|e| e.path == "h"));
}

#[test]
fn limits_that_leave_out_directory_entries_are_reported() {
    let mut data = image(b"content");
    inline_sub(&mut data);
    let result = extfs::read(&data, &Limits { max_name: 3, ..Limits::default() });
    assert!(!result.complete && !result.warnings.is_empty());
    let result = extfs::read(&data, &Limits { max_depth: 0, ..Limits::default() });
    assert!(!result.complete);
    assert!(result.entries.iter().any(|e| e.path == "hello.txt"));
    assert!(result.warnings.iter().any(|w| w.contains("sub: directory not read")), "{:?}", result.warnings);
}

#[test]
fn a_broken_block_directory_marks_the_image_incomplete() {
    let mut data = image(b"content");
    let name = data.windows(4).position(|w| w == b"note").unwrap();
    data[name - 4..name - 2].copy_from_slice(&4u16.to_le_bytes()); // Shorter than an entry's header.
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.warnings.iter().any(|w| w.contains("sub: directory not fully read")), "{:?}", result.warnings);
}

#[test]
fn inline_symlinks_continue_in_the_system_data_attribute() {
    let target = "t/".repeat(40);
    let mut data = image(target.as_bytes());
    set_tail(&mut data, INODE, &target.as_bytes()[60..]);
    data[INODE..INODE + 2].copy_from_slice(&0xa1ffu16.to_le_bytes());
    let result = extfs::read(&data, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().symlink_target.as_deref(), Some(target.as_str()));
}

#[test]
fn hostile_inline_images_never_panic() {
    let mut base = image(&[7; 100]);
    set_tail(&mut base, INODE, &[7; 40]);
    inline_sub(&mut base);
    for mutated in craft_anything_testkit::mutations(&base) {
        let _ = extfs::read(&mutated, &Limits::default());
    }
}
