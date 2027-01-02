//! Regressions for ARM Thumb (`Mode::T32`) mode selection on entryless shared libraries and
//! low-bit (`addr | 1`) normalization across noreturn symbols, exports, stripped entry points,
//! and data-section function pointers.

use craft_anything_disasm::{Image, Limits, Mode, NoControl, Program, Xref, XrefKind};
use craft_anything_formats::{Arch, Binary, Export, Format, Section, Segment, Symbol, SymbolKind};
use std::sync::Arc;

/// Build a synthetic two-section (`.text` at `0x1000`, `.data` at `0x2000`) image for `arch`.
fn make_code_and_data_binary(arch: Arch, format: Format, entry: Option<u64>, code: &[u8], data: &[u8]) -> (Arc<[u8]>, Binary) {
    let mut raw = vec![0u8; 0x200 + data.len()];
    let code_len = code.len().min(0x100);
    raw[0x100..0x100 + code_len].copy_from_slice(&code[..code_len]);
    raw[0x200..0x200 + data.len()].copy_from_slice(data);

    let mut bin = Binary::raw(arch, 0, 0, 0);
    bin.format = format;
    bin.entry = entry;
    bin.sections = vec![
        Section {
            name: ".text".into(),
            segment: None,
            addr: 0x1000,
            size: code_len as u64,
            file_offset: Some(0x100),
            file_size: code_len as u64,
            read: true,
            write: false,
            exec: true,
            kind: "code",
            entropy: None,
            alloc: true,
        },
        Section {
            name: ".data".into(),
            segment: None,
            addr: 0x2000,
            size: data.len() as u64,
            file_offset: Some(0x200),
            file_size: data.len() as u64,
            read: true,
            write: true,
            exec: false,
            kind: "data",
            entropy: None,
            alloc: true,
        },
    ];
    (Arc::from(raw), bin)
}

/// Construct a defined function symbol at `addr`.
fn func_sym(name: &str, addr: u64, global: bool) -> Symbol {
    Symbol { name: name.into(), demangled: None, addr, size: 0, kind: SymbolKind::Function, global, weak: false, defined: true, dynamic: false }
}

/// Entryless ARM shared libraries (`e_entry == 0`, as in stripped Android `armeabi-v7a` `.so`
/// files) select `Mode::T32` from Thumb-bit executable exports/symbols and retain export names,
/// while odd-address data exports never flip an A32 library to Thumb.
#[test]
fn thumb_shared_library_without_entry_selects_t32_and_names_exports() {
    // 0x1000 <Java_pkg_add>: push {r7, lr}; mov r7, sp; add r0, r1; adds r0, #1; pop {r7, pc}
    // 0x100a <Java_pkg_seven>: movs r0, #7; bx lr
    let thumb_code: &[u8] = &[
        0x80, 0xb5, 0x6f, 0x46, 0x08, 0x44, 0x01, 0x30, 0x80, 0xbd, // 0x1000..0x100a
        0x07, 0x20, 0x70, 0x47, // 0x100a..0x100e
    ];
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, None, thumb_code, &[0u8; 8]);
    bin.exports = vec![
        Export { name: "Java_pkg_add".into(), addr: 0x1001 },
        Export { name: "add_alias".into(), addr: 0x1001 },
        Export { name: "Java_pkg_seven".into(), addr: 0x100b },
        Export { name: "g_odd_byte".into(), addr: 0x2001 },
    ];

    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode, Some(Mode::T32));
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze Thumb .so");

    let add = prog.functions.get(&0x1000).expect("discovered exported Thumb function at 0x1000");
    assert_eq!((add.name.as_str(), add.name_source), ("Java_pkg_add", "export"));
    assert!(add.returns && add.insn_count == 5, "{add:?}");
    assert_eq!(prog.function_by_name("Java_pkg_add").map(|f| f.entry), Some(0x1000));
    assert_eq!(prog.function_by_name("add_alias").map(|f| f.entry), Some(0x1000));

    let seven = prog.functions.get(&0x100a).expect("discovered exported Thumb function at 0x100a");
    assert_eq!((seven.name.as_str(), seven.name_source), ("Java_pkg_seven", "export"));

    // Control 1: an entryless A32 library with odd-address `.data` exports stays `Mode::A32`.
    let a32_code: Vec<u8> = [0xe3a0_0007u32, 0xe12f_ff1e].into_iter().flat_map(u32::to_le_bytes).collect();
    let (a32_bytes, mut a32_bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, None, &a32_code, &[0u8; 8]);
    a32_bin.exports = vec![
        Export { name: "arm_leaf".into(), addr: 0x1000 },
        Export { name: "odd_data_1".into(), addr: 0x2001 },
        Export { name: "odd_data_2".into(), addr: 0x2003 },
    ];
    assert_eq!(Image::from_binary(a32_bytes, a32_bin).mode, Some(Mode::A32));

    // Control 2: duplicate listings across `symbols` and `exports` count once per function entry.
    let (mix_bytes, mut mix_bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, None, &[0u8; 0x40], &[0u8; 4]);
    mix_bin.symbols = vec![
        func_sym("arm_wrap_1", 0x1000, true),
        func_sym("arm_wrap_2", 0x1008, true),
        func_sym("thumb_fn_1", 0x1011, false),
        func_sym("thumb_fn_2", 0x1019, false),
        func_sym("thumb_fn_3", 0x1021, false),
    ];
    mix_bin.exports = vec![Export { name: "arm_wrap_1".into(), addr: 0x1000 }, Export { name: "arm_wrap_2".into(), addr: 0x1008 }];
    assert_eq!(Image::from_binary(mix_bytes, mix_bin).mode, Some(Mode::T32));

    // Control 3: when an untagged symbol and a Thumb-tagged export/start refer to the same code
    // address, the Thumb tag wins regardless of listing order.
    let (up2_bytes, mut up2_bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, None, &[0u8; 0x20], &[0u8; 4]);
    up2_bin.symbols = vec![func_sym("untagged_halfword", 0x1002, true)];
    up2_bin.exports = vec![Export { name: "untagged_halfword".into(), addr: 0x1003 }];
    assert_eq!(Image::from_binary(up2_bytes, up2_bin).mode, Some(Mode::T32));

    let (up4_bytes, mut up4_bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, None, &[0u8; 0x20], &[0u8; 4]);
    up4_bin.symbols = vec![func_sym("untagged_word", 0x1000, true)];
    up4_bin.exports = vec![Export { name: "untagged_word".into(), addr: 0x1001 }];
    assert_eq!(Image::from_binary(up4_bytes, up4_bin).mode, Some(Mode::T32));
}

/// Thumb `noreturn` function symbols carry bit 0 = 1 in `.symtab`/`.dynsym`; `Program::analyze`
/// must match them against even `bl` call targets so unconditional calls stop scanning before
/// trailing bytes.
#[test]
fn thumb_noreturn_symbols_stop_unconditional_fallthrough() {
    // 0x1000 <fatal_caller>: push {r7, lr}; bl 0x1010;
    // 0x1006 (unreachable trailing code): movs r0, #99; pop {r7, pc}
    // 0x1010 <abort>: udf #0
    let mut code = vec![0u8; 0x20];
    code[0x00..0x06].copy_from_slice(&[0x80, 0xb5, 0x00, 0xf0, 0x05, 0xf8]); // push {r7, lr}; bl 0x1010
    code[0x06..0x0a].copy_from_slice(&[0x63, 0x20, 0x80, 0xbd]); // movs r0, #99; pop {r7, pc}
    code[0x10..0x12].copy_from_slice(&[0x00, 0xde]); // udf #0

    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1001), &code, &[]);
    bin.symbols = vec![func_sym("fatal_caller", 0x1001, true), func_sym("abort", 0x1011, true)];

    let img = Image::from_binary(bytes, bin);
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze Thumb noreturn");
    let caller = prog.functions.get(&0x1000).expect("fatal_caller");
    assert_eq!(caller.insn_count, 2, "must stop at bl abort instead of falling through: {caller:?}");
    assert!(!caller.contains(0x1006), "{:?}", caller.blocks);
    assert!(!caller.returns, "{caller:?}");
}

/// Stripped Thumb entry points keep the `"entry"` name (`"entry_point"`), and 32-bit function
/// pointers stored with the Thumb bit (`target | 1`) in data sections produce `Pointer` xrefs to
/// the function's even entry without disturbing odd-address string pointers.
#[test]
fn thumb_stripped_entry_and_data_function_pointers_normalize_low_bit() {
    // 0x1000: bl 0x1010; bx lr
    // 0x1010: movs r0, #5; bx lr
    let mut code = vec![0u8; 0x20];
    code[0x00..0x06].copy_from_slice(&[0x00, 0xf0, 0x06, 0xf8, 0x70, 0x47]);
    code[0x10..0x14].copy_from_slice(&[0x05, 0x20, 0x70, 0x47]);

    // .data at 0x2000:
    //   0x2000: 0x00001011 (Thumb function pointer to 0x1010)
    //   0x2004: 0x00002009 (pointer to string at odd address 0x2009)
    //   0x2009..: "hello_thumb\0"
    let mut data = vec![0u8; 0x20];
    data[0x00..0x04].copy_from_slice(&0x0000_1011u32.to_le_bytes());
    data[0x04..0x08].copy_from_slice(&0x0000_2009u32.to_le_bytes());
    data[0x09..0x15].copy_from_slice(b"hello_thumb\0");

    let (bytes, bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1001), &code, &data);
    let img = Image::from_binary(bytes, bin);
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze stripped Thumb ELF");

    let entry = prog.functions.get(&0x1000).expect("entry function at 0x1000");
    assert_eq!((entry.name.as_str(), entry.name_source), ("entry", "entry_point"));
    assert_eq!(prog.function_by_name("entry").map(|f| f.entry), Some(0x1000));

    let ptr_xrefs = prog.xrefs_to.get(&0x1010).expect("xrefs to 0x1010");
    assert!(ptr_xrefs.contains(&Xref { from: 0x2000, to: 0x1010, kind: XrefKind::Pointer }), "expected Pointer xref from 0x2000 to 0x1010, got: {ptr_xrefs:?}");

    let str_xrefs = prog.xrefs_to.get(&0x2009).expect("xrefs to odd string 0x2009");
    assert!(str_xrefs.contains(&Xref { from: 0x2004, to: 0x2009, kind: XrefKind::String }), "expected String xref from 0x2004 to 0x2009, got: {str_xrefs:?}");
}

/// On byte-addressed ISAs (`Mode::X64`), a 1-byte function at an even address (`0x1000: ret`)
/// must not steal the symbol name of an adjacent function starting at `0x1001`.
#[test]
fn x86_adjacent_one_byte_functions_do_not_steal_odd_symbol_names() {
    // 0x1000: ret (1 byte)
    // 0x1001 <odd_neighbor>: mov eax, 1; ret
    let code: &[u8] = &[0xc3, 0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3];
    let (bytes, mut bin) = make_code_and_data_binary(Arch::X86_64, Format::Elf, Some(0x1000), code, &[]);
    bin.bits = 64;
    bin.symbols = vec![func_sym("odd_neighbor", 0x1001, true)];

    let img = Image::from_binary(bytes, bin);
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze x86_64");

    let first = prog.functions.get(&0x1000).expect("0x1000");
    let second = prog.functions.get(&0x1001).expect("0x1001");
    assert_eq!((first.name.as_str(), first.name_source), ("entry", "entry_point"));
    assert_eq!((second.name.as_str(), second.name_source), ("odd_neighbor", "symbol"));
}

/// Construct a defined non-function symbol (for example ARM mapping symbols `$a`, `$t`, `$d`).
fn other_sym(name: &str, addr: u64) -> Symbol {
    Symbol { name: name.into(), demangled: None, addr, size: 0, kind: SymbolKind::Other, global: false, weak: false, defined: true, dynamic: false }
}

#[test]
fn arm_hints_resume_after_a_nested_section() {
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1071), &[0; 0x80], &[]);
    bin.sections[1] = Section { name: ".inner".into(), addr: 0x1020, size: 0x20, file_offset: Some(0x120), file_size: 0x20, ..bin.sections[0].clone() };
    let mappings = vec![other_sym("$a", 0x1000), other_sym("$t", 0x1020)];
    let functions = vec![func_sym("outer", 0x1000, true), func_sym("inner", 0x1021, false)];
    let modes = [mappings, functions].map(|hints| {
        bin.symbols = hints;
        let img = Image::from_binary(bytes.clone(), bin.clone());
        [0x1010, 0x1028, 0x1050].map(|va| img.mode_at(va))
    });
    assert_eq!(modes, [[Some(Mode::A32), Some(Mode::T32), Some(Mode::A32)]; 2]);
}

#[test]
fn arm_hints_in_sectionless_images_stop_at_the_segment_boundary() {
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1001), &[0; 0x80], &[0; 8]);
    bin.segments = bin
        .sections
        .drain(..)
        .map(|s| Segment {
            name: s.name,
            addr: s.addr,
            size: s.size,
            file_offset: s.file_offset.unwrap(),
            file_size: s.file_size,
            read: true,
            write: false,
            exec: true,
        })
        .collect();
    bin.symbols = vec![other_sym("$a", 0x1020), func_sym("arm", 0x1040, true)];
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1024), Some(Mode::A32));
    assert_eq!(img.mode_at(0x1044), Some(Mode::A32));
    assert_eq!(img.mode_at(0x2000), Some(Mode::T32));
}

#[test]
fn entryless_macho_counts_aligned_functions_without_forcing_local_arm_mode() {
    // Hand-encoded bx lr instructions, with a sized Thumb helper in the second section.
    let code = 0xe12f_ff1eu32.to_le_bytes().repeat(2);
    let mixed = [0x70, 0x47, 0, 0, 0x1e, 0xff, 0x2f, 0xe1];
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, None, &code, &mixed);
    bin.sections[1].exec = true;
    bin.symbols = vec![
        func_sym("_one", 0x1000, true),
        func_sym("_two", 0x1004, true),
        Symbol { size: 8, ..func_sym("_alias", 0x2000, true) },
        Symbol { size: 2, ..func_sym("_helper", 0x2001, true) },
    ];
    assert_eq!(craft_anything_disasm::image::mode_for(&bin), Some(Mode::A32));
    let img = Image::from_binary(bytes, bin);
    for (addr, width) in [(0x1000, 4), (0x1004, 4), (0x2000, 2), (0x2004, 4)] {
        let insn = img.decode(addr, true).expect("return");
        assert_eq!((insn.mnemonic.as_str(), insn.len), ("bx", width));
    }

    // An untagged start helps the vote but cannot override a Thumb majority.
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, None, &[0x70, 0x47], &[0; 8]);
    bin.sections[1].exec = true;
    bin.function_starts = vec![0x1000, 0x2000, 0x2004];
    bin.symbols = vec![func_sym("_a", 0x2001, true), func_sym("_b", 0x2005, true)];
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1000), Some(Mode::T32));
}

#[test]
fn untagged_macho_starts_bound_unsized_thumb_functions() {
    let mut code = [0; 0x24];
    code[..4].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes()); // A32 bx lr
    code[0x10..0x12].copy_from_slice(&[0x70, 0x47]); // Thumb bx lr
    code[0x20..].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes());
    for entry in [None, Some(0x1000)] {
        let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, entry, &code, &[]);
        bin.symbols = vec![func_sym("_first", 0x1000, true), func_sym("_helper", 0x1011, true), func_sym("_last", 0x1020, true)];
        let img = Image::from_binary(bytes, bin);
        assert_eq!(img.mode, Some(Mode::A32));
        assert_eq!(img.mode_at(0x101e), Some(Mode::T32));
        for (addr, width) in [(0x1000, 4), (0x1010, 2), (0x1020, 4)] {
            let insn = img.decode(addr, true).expect("return");
            assert_eq!((insn.mnemonic.as_str(), insn.len), ("bx", width), "{entry:?} at {addr:#x}");
        }
    }
}

#[test]
fn arm_macho_aligned_addresses_preserve_the_thumb_entry_mode() {
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, Some(0x1001), &[0; 0x40], &[]);
    bin.symbols = vec![func_sym("_helper", 0x1010, true)];
    bin.function_starts = vec![0x1020];
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1010), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1020), Some(Mode::T32));
}

#[test]
fn arm_macho_thumb_helper_does_not_change_an_a32_entry() {
    let mut code = [0; 0x40];
    code[..4].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes()); // A32 bx lr
    code[0x20..0x22].copy_from_slice(&[0x70, 0x47]); // Thumb bx lr
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, Some(0x1000), &code, &[]);
    bin.symbols = vec![func_sym("_helper", 0x1021, true)];
    let img = Image::from_binary(bytes, bin);
    let helper = img.decode(0x1020, true).expect("Thumb helper");
    assert_eq!(helper.len, 2);
    assert_eq!(helper.mnemonic, "bx");
    let entry = img.decode(0x1000, true).expect("A32 entry");
    assert_eq!(entry.len, 4);
    assert_eq!(entry.mnemonic, "bx");
}

#[test]
fn arm_macho_untagged_entry_uses_explicit_thumb_evidence() {
    let mut code = [0; 0x40];
    code[..2].copy_from_slice(&[0x70, 0x47]); // Thumb bx lr
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, Some(0x1000), &code, &[]);
    bin.symbols = vec![func_sym("_start", 0x1001, true), func_sym("_helper", 0x1021, true)];
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1020), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1000), Some(Mode::T32));
    let entry = img.decode(0x1000, true).expect("Thumb entry");
    assert_eq!(entry.len, 2);
    assert_eq!(entry.mnemonic, "bx");
}

#[test]
fn macho_thumb_hints_end_at_an_untagged_entry_unless_a_symbol_covers_it() {
    let mut code = [0; 0x30];
    code[..2].copy_from_slice(&[0x70, 0x47]); // Thumb bx lr
    code[0x20..0x24].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes()); // A32 bx lr
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::MachO, Some(0x1020), &code, &[]);
    bin.symbols = vec![func_sym("_helper", 0x1001, true)];
    let img = Image::from_binary(Arc::clone(&bytes), bin.clone());
    assert_eq!(img.mode_at(0x101e), Some(Mode::T32));
    let entry = img.decode(0x1020, true).expect("A32 entry");
    assert_eq!((entry.mnemonic.as_str(), entry.len), ("bx", 4));
    assert_eq!(img.mode_at(0x1024), Some(Mode::A32));

    // An unsized nested label must not hide the covering function, or revive
    // one which ended before the entry.
    bin.symbols.push(func_sym("_nested", 0x1011, false));
    bin.symbols[0].size = 0x18;
    let img = Image::from_binary(Arc::clone(&bytes), bin.clone());
    assert_eq!(img.mode_at(0x1020), Some(Mode::A32));
    bin.symbols[0].size = 0x24;
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1020), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1024), Some(Mode::A32));
}

#[test]
fn only_a_tagged_function_at_zero_votes_on_the_arm_fallback() {
    let mut bin = Binary::raw(Arch::Arm, 0, 0x40, 0);
    bin.entry = None;
    bin.format = Format::MachO;
    bin.symbols = vec![func_sym("_zero", 0, true), func_sym("_thumb", 0x11, true)];
    assert_eq!(craft_anything_disasm::image::mode_for(&bin), Some(Mode::T32));

    bin.format = Format::Elf;
    bin.symbols[0].size = 4;
    let img = Image::from_binary(Arc::from([0; 0x40]), bin.clone());
    assert_eq!(img.mode_at(0), Some(Mode::A32));
    assert_eq!(img.mode_at(4), Some(Mode::T32));
    // A zero in the start table is a placeholder, unlike a defined symbol at zero.
    bin.symbols.remove(0);
    bin.function_starts = vec![0];
    assert_eq!(Image::from_binary(Arc::from([0; 0x40]), bin.clone()).mode_at(0), Some(Mode::T32));
    bin.symbols = vec![func_sym("tagged_zero", 1, true)];
    assert_eq!(craft_anything_disasm::image::mode_for(&bin), Some(Mode::T32));
}

#[test]
fn arm_defined_function_at_zero_has_its_own_mode() {
    let mut code = [0; 0x20];
    code[..4].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes()); // A32 bx lr
    code[0x10..0x12].copy_from_slice(&0x4770u16.to_le_bytes()); // Thumb bx lr
    let mut bin = Binary::raw(Arch::Arm, 0, code.len() as u64, 0);
    bin.format = Format::Elf;
    bin.entry = Some(0x11);
    bin.symbols = vec![Symbol { size: 4, ..func_sym("zero", 0, true) }];
    let img = Image::from_binary(Arc::from(code), bin);
    assert_eq!(img.mode_at(0x10), Some(Mode::T32));
    assert_eq!(img.mode_at(0), Some(Mode::A32));
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).unwrap();
    let zero = prog.function_by_name("zero").unwrap();
    assert_eq!((zero.entry, zero.insn_count), (0, 1));
}

#[test]
fn arm_enclosing_symbol_resumes_after_a_shorter_symbol() {
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1000), &[0; 0x80], &[]);
    bin.symbols = vec![Symbol { size: 0x40, ..func_sym("outer", 0x1011, true) }, Symbol { size: 0x10, ..func_sym("inner", 0x1020, false) }];
    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode_at(0x1010), Some(Mode::T32));
    assert_eq!(img.mode_at(0x102c), Some(Mode::A32));
    assert_eq!(img.mode_at(0x1030), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1050), Some(Mode::A32));
}

/// An ARM program whose Thumb start-up code (`_start` at an odd entry) makes `Image::mode`
/// `Mode::T32` must still decode even-address A32 functions (such as `bits`) as 4-byte A32 code
/// in disassembly and pseudo-C.
#[test]
fn arm_a32_function_decodes_as_a32_when_entry_is_thumb() {
    // 0x1000 <_start> (Thumb): movs r0, #0; bx lr
    // 0x1020 <bits> (A32): ubfx r0, r0, #5, #6; mul r0, r0, r1; add r0, r0, #9; bx lr
    let mut code = vec![0u8; 0x30];
    code[0x00..0x04].copy_from_slice(&[0x00, 0x20, 0x70, 0x47]);
    let bits_words: [u32; 4] = [0xe7e5_02d0, 0xe000_0190, 0xe280_0009, 0xe12f_ff1e];
    for (i, w) in bits_words.iter().enumerate() {
        code[0x20 + i * 4..0x24 + i * 4].copy_from_slice(&w.to_le_bytes());
    }

    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1001), &code, &[]);
    let mut start = func_sym("_start", 0x1001, true);
    start.size = 4;
    let mut bits = func_sym("bits", 0x1020, true);
    bits.size = 16;
    bin.symbols = vec![start, bits];

    let img = Image::from_binary(bytes, bin);
    assert_eq!(img.mode, Some(Mode::T32));
    assert_eq!(img.mode_at(0x1000), Some(Mode::T32));
    for off in [0x20u64, 0x24, 0x28, 0x2c] {
        assert_eq!(img.mode_at(0x1000 + off), Some(Mode::A32), "at {:#x}", 0x1000 + off);
    }
    assert_eq!(img.mode_at(0x1030), Some(Mode::T32));

    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze mixed ARM/Thumb");
    let f_start = prog.function_by_name("_start").expect("_start");
    assert_eq!(f_start.entry, 0x1000);
    assert_eq!(f_start.insn_count, 2);

    let f_bits = prog.function_by_name("bits").expect("bits");
    assert_eq!(f_bits.entry, 0x1020);
    assert_eq!(f_bits.insn_count, 4, "{f_bits:?}");
    assert!(f_bits.returns, "{f_bits:?}");
    let insns = prog.instructions(&img, f_bits, true);
    assert_eq!(insns.len(), 4);
    assert!(insns.iter().all(|i| i.len == 4), "{insns:?}");
    assert_eq!(insns.last().map(|i| i.mnemonic.as_str()), Some("bx"));

    let pseudo = craft_anything_disasm::pseudo::lift(&img, &prog, f_bits, &|_| None);
    let cc = pseudo.limitations.iter().find(|(c, _)| c == "calling_convention_assumed").map(|(_, m)| m.as_str()).unwrap_or("");
    assert!(cc.contains("usual arm convention"), "expected arm convention note, got: {cc}");
}

/// ARM ELF mapping symbols (`$a`, `$t`, `$d` and numbered variants like `$a.0`) select per-region
/// decoding mode, do not bleed across executable sections, and lose only to a closer function
/// symbol in the same section.
#[test]
fn arm_mapping_symbols_and_mixed_thumb_in_a32_entry_image() {
    let mut raw = vec![0u8; 0x300];
    // .text at 0x1000:
    //   0x1000: A32 `mov r0, #7; bx lr`
    //   0x1020: Thumb `movs r0, #5; bx lr`
    raw[0x100..0x104].copy_from_slice(&0xe3a0_0007u32.to_le_bytes());
    raw[0x104..0x108].copy_from_slice(&0xe12f_ff1eu32.to_le_bytes());
    raw[0x120..0x124].copy_from_slice(&[0x05, 0x20, 0x70, 0x47]);

    let mut bin = Binary::raw(Arch::Arm, 0, 0, 0);
    bin.format = Format::Elf;
    bin.entry = Some(0x1000);
    bin.sections = vec![
        Section {
            name: ".text".into(),
            segment: None,
            addr: 0x1000,
            size: 0x40,
            file_offset: Some(0x100),
            file_size: 0x40,
            read: true,
            write: false,
            exec: true,
            kind: "code",
            entropy: None,
            alloc: true,
        },
        Section {
            name: ".text.other".into(),
            segment: None,
            addr: 0x2000,
            size: 0x20,
            file_offset: Some(0x200),
            file_size: 0x20,
            read: true,
            write: false,
            exec: true,
            kind: "code",
            entropy: None,
            alloc: true,
        },
    ];
    bin.symbols = vec![
        other_sym("$a.0", 0x1000),
        // A code marker wins over a data marker at the same address in either order.
        other_sym("$d.1", 0x1008),
        other_sym("$t", 0x1008),
        other_sym("$d.0", 0x1010),
        other_sym("$t.0", 0x1020),
        func_sym("arm_entry", 0x1000, true),
        func_sym("thumb_helper", 0x1021, true),
        // A closer untagged A32 symbol at 0x1030 beats `$t.0` at 0x1020.
        func_sym("late_arm", 0x1030, true),
        // Last marker in `.text` is `$t.1`; it must not bleed into `.text.other` at 0x2000.
        other_sym("$t.1", 0x1038),
        other_sym("$d.2", 0x1038),
    ];

    let img = Image::from_binary(Arc::from(raw), bin);
    assert_eq!(img.mode, Some(Mode::A32));
    assert_eq!(img.mode_at(0x1000), Some(Mode::A32));
    assert_eq!(img.mode_at(0x1008), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1010), Some(Mode::A32));
    assert_eq!(img.mode_at(0x1020), Some(Mode::T32));
    assert_eq!(img.mode_at(0x1030), Some(Mode::A32));
    assert_eq!(img.mode_at(0x1038), Some(Mode::T32));
    assert_eq!(img.mode_at(0x2000), Some(Mode::A32));

    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze A32 entry with Thumb helper");
    let helper = prog.function_by_name("thumb_helper").expect("thumb_helper normalized from 0x1021");
    assert_eq!(helper.entry, 0x1020);
    assert_eq!(helper.insn_count, 2);
    let insns = prog.instructions(&img, helper, true);
    assert!(insns.iter().all(|i| i.len == 2), "{insns:?}");
}

/// A direct branch keeps the caller's mode and `blx` switches it. Both are better evidence of what
/// stands at the target than an unsized symbol somewhere before it.
#[test]
fn arm_branch_targets_keep_their_mode_behind_an_unsized_symbol() {
    let thumb_leaf: &[u8] = &[0x05, 0x20, 0x70, 0x47]; // movs r0, #5; bx lr
    let a32_leaf: &[u8] = &[0x05, 0x00, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1]; // mov r0, #5; bx lr
    let (thumb_ret, a32_ret) = (&thumb_leaf[2..], &a32_leaf[4..]);
    // (name, entry, its branch to 0x1020, its return, the unsized symbol, the target's code, the target's function)
    let cases = [
        ("Thumb bl", 0x1001, [0x00, 0xf0, 0x0e, 0xf8], thumb_ret, 0x1018, thumb_leaf, 0x1020),
        ("Thumb blx", 0x1001, [0x00, 0xf0, 0x0e, 0xe8], thumb_ret, 0x1019, a32_leaf, 0x1020),
        ("Thumb b.w", 0x1001, [0x00, 0xf0, 0x0e, 0xb8], thumb_ret, 0x1018, thumb_leaf, 0x1000),
        ("A32 bl", 0x1000, [0x06, 0x00, 0x00, 0xeb], a32_ret, 0x1019, a32_leaf, 0x1020),
        ("A32 blx", 0x1000, [0x06, 0x00, 0x00, 0xfa], a32_ret, 0x1018, thumb_leaf, 0x1020),
    ];
    for (name, entry, branch, ret, unsized_symbol, target, function) in cases {
        for format in [Format::Elf, Format::MachO] {
            let mut code = [0; 0x40];
            code[..4].copy_from_slice(&branch);
            code[4..4 + ret.len()].copy_from_slice(ret);
            code[0x20..0x20 + target.len()].copy_from_slice(target);
            let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, format, Some(entry), &code, &[]);
            bin.symbols = vec![func_sym("unsized", unsized_symbol, true)];
            let img = Image::from_binary(bytes, bin);
            let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze");
            let f = prog.function_containing(0x1020).unwrap_or_else(|| panic!("{name} {format:?}: nothing at the target"));
            let want = vec![0x1020, 0x1020 + target.len() as u64 / 2];
            let listed: Vec<u64> = prog.instructions(&img, f, false).iter().map(|i| i.addr).filter(|&a| a >= 0x1020).collect();
            assert_eq!((f.entry, listed), (function, want.clone()), "{name} {format:?}: {f:?}");
            let graph = craft_anything_disasm::dataflow::def_use(&img, &prog, f, 100, 100);
            let nodes: Vec<u64> = graph.nodes.iter().filter_map(|n| n.addr).filter(|&a| a >= 0x1020).collect();
            assert_eq!(nodes, want, "{name} {format:?}: {:?}", graph.nodes);
            let pseudo = craft_anything_disasm::pseudo::lift(&img, &prog, f, &|_| None);
            assert!(pseudo.text.contains("r0 = 5;"), "{name} {format:?}: {}", pseudo.text);
        }
    }
}

/// An A32 function that nothing calls is found by its `push {..., lr}`, which an unsized Thumb symbol
/// before it doesn't turn into Thumb code.
#[test]
fn a32_prologue_is_read_as_a32_behind_an_unsized_thumb_symbol() {
    let mut code = [0; 0x40];
    // 0x1000: bx lr; 0x1010: Thumb bx lr; 0x1014: bx lr; 0x1020: push {r4, lr}; mov r0, #5; pop {r4, pc}
    for (at, word) in [(0, 0xe12f_ff1eu32), (0x10, 0x4770), (0x14, 0xe12f_ff1e), (0x20, 0xe92d_4010), (0x24, 0xe3a0_0005), (0x28, 0xe8bd_8010)] {
        code[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    let (bytes, mut bin) = make_code_and_data_binary(Arch::Arm, Format::Elf, Some(0x1000), &code, &[]);
    bin.symbols = vec![func_sym("unsized", 0x1011, true)];
    let img = Image::from_binary(bytes, bin);
    let prog = Program::analyze(&img, &Limits::default(), &NoControl).expect("analyze");
    let f = prog.functions.get(&0x1020).expect("found by its first instruction");
    let insns = prog.instructions(&img, f, true);
    assert_eq!((f.discovered_by, insns.len(), insns[0].mnemonic.as_str()), ("prologue", 3, "push"), "{insns:?}");
    assert!(f.returns && insns.iter().all(|i| i.len == 4), "{insns:?}");
}
