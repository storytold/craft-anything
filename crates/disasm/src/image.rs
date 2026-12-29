//! An executable image: the parsed container plus its bytes, with address-level reads and
//! instruction decoding.

use crate::DisasmError;
use crate::decode::{Insn, Mode, decode, undecoded};
use craft_anything_formats::{Arch, Binary, Format, SymbolKind};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Image {
    pub bin: Binary,
    pub data: Arc<[u8]>,
    /// Decoding mode; `None` when the architecture isn't supported by the built-in decoder.
    pub mode: Option<Mode>,
    arm_modes: BTreeMap<ArmRegion, ArmModes>,
}

// Equal start and size cover exactly the same addresses. Binary picks the same
// section (or segment) throughout a tie, even when other regions overlap it.
type ArmRegion = (u64, u64);
type ArmSymbols = BTreeMap<u64, (u64, Mode)>;
type RegionSymbols = BTreeMap<ArmRegion, ArmSymbols>;

/// Per-address ARM/Thumb mode hints from ELF mapping symbols (`$a`, `$t`, `$d`) and tagged
/// executable symbols, exports, entry points, and function starts.
#[derive(Debug, Clone, Default)]
struct ArmModes {
    /// ARM mapping symbols: `Some(Mode::A32)` for `$a`, `Some(Mode::T32)` for `$t`, `None` for `$d`.
    mapping: BTreeMap<u64, Option<Mode>>,
    /// At each start or end, the innermost active symbol’s original address and mode.
    symbols: BTreeMap<u64, Option<(u64, Mode)>>,
}

fn mapping_symbol_mode(name: &str) -> Option<Option<Mode>> {
    if name == "$a" || name.starts_with("$a.") {
        Some(Some(Mode::A32))
    } else if name == "$t" || name.starts_with("$t.") {
        Some(Some(Mode::T32))
    } else if name == "$d" || name.starts_with("$d.") {
        Some(None)
    } else {
        None
    }
}

fn arm_region(bin: &Binary, va: u64) -> Option<ArmRegion> {
    if let Some(s) = bin.section_at(va) {
        return s.exec.then_some((s.addr, s.size));
    }
    bin.segment_at(va).filter(|s| s.exec).map(|s| (s.addr, s.size))
}

fn collect_arm_symbols(bin: &Binary) -> RegionSymbols {
    let mut regions = RegionSymbols::new();
    if bin.arch != Arch::Arm {
        return regions;
    }
    let mut record = |addr: u64, size: u64| {
        let clean = addr & !1;
        if let Some(region) = arm_region(bin, clean) {
            let symbols = regions.entry(region).or_default();
            if addr & 1 == 1 {
                symbols
                    .entry(clean)
                    .and_modify(|(sz, mode)| {
                        *sz = (*sz).max(size);
                        *mode = Mode::T32;
                    })
                    .or_insert((size, Mode::T32));
            } else if addr & 3 == 0 && bin.format != Format::MachO {
                symbols.entry(clean).and_modify(|(sz, _)| *sz = (*sz).max(size)).or_insert((size, Mode::A32));
            } else if addr & 3 == 0 && bin.entry.is_none() {
                // A weak Mach-O vote must not extend a tagged alias's range.
                symbols.entry(clean).or_insert((0, Mode::A32));
            }
        }
    };
    // A defined function can start at address zero in an executable section.
    for s in &bin.symbols {
        if s.defined && s.kind == SymbolKind::Function {
            record(s.addr, s.size);
        }
    }
    for addr in bin.entry.into_iter().chain(bin.exports.iter().map(|e| e.addr)).chain(bin.function_starts.iter().copied()) {
        if addr != 0 {
            record(addr, 0);
        }
    }
    regions
}

impl ArmModes {
    fn by_region(bin: &Binary, symbols: RegionSymbols) -> BTreeMap<ArmRegion, Self> {
        let mut regions = BTreeMap::<_, Self>::new();
        if bin.arch != Arch::Arm {
            return regions;
        }
        for s in &bin.symbols {
            if s.defined
                && let Some(mode) = mapping_symbol_mode(&s.name)
                && let Some(region) = arm_region(bin, s.addr)
            {
                regions
                    .entry(region)
                    .or_default()
                    .mapping
                    .entry(s.addr)
                    .and_modify(|cur| {
                        if cur.is_none() {
                            *cur = mode;
                        }
                    })
                    .or_insert(mode);
            }
        }
        let boundary = bin.entry.filter(|e| bin.format == Format::MachO && e & 1 == 0);
        let entry_region = boundary.and_then(|e| arm_region(bin, e));
        for (region, mut starts) in symbols {
            // Untagged Mach-O starts vote on the fallback, but even a Thumb function
            // can be word-aligned. Only tagged starts supply local mode hints.
            if bin.format == Format::MachO {
                starts.retain(|_, (_, mode)| *mode == Mode::T32);
            }
            if !starts.is_empty() {
                let entry = boundary.filter(|_| entry_region == Some(region));
                regions.entry(region).or_default().index_symbols(&starts, entry);
            }
        }
        regions
    }

    // Resolve overlaps once. Scanning backwards past expired symbols on every
    // instruction would make a run of gaps between functions quadratic.
    fn index_symbols(&mut self, starts: &ArmSymbols, entry: Option<u64>) {
        if let Some(addr) = entry {
            self.symbols.insert(addr, None);
        }
        for (&addr, &(size, _)) in starts {
            self.symbols.insert(addr, None);
            if size != 0 {
                self.symbols.insert(addr.saturating_add(size), None);
            }
        }
        let mut active = Vec::new();
        for (&addr, hint) in &mut self.symbols {
            // A preceding helper of unknown size cannot set the mode of a Mach-O
            // entry. A sized function covering it or an explicit tag there can.
            if entry == Some(addr) {
                active.retain(|&(_, size, _)| size != 0);
            }
            while active.last().is_some_and(|&(start, size, _)| size != 0 && addr - start >= size) {
                active.pop();
            }
            if let Some(&(size, mode)) = starts.get(&addr) {
                if size == 0 && entry.is_none_or(|e| addr >= e) {
                    active.clear();
                }
                active.push((addr, size, mode));
            }
            *hint = active.last().map(|&(start, _, mode)| (start, mode));
        }
    }

    fn mode_at(&self, va: u64) -> Option<Mode> {
        let mapped = self.mapping.range(..=va).next_back().map(|(&a, &m)| (a, m));
        let sym = self.symbols.range(..=va).next_back().and_then(|(_, &hint)| hint);
        match (mapped, sym) {
            (Some((ma, mm)), Some((sa, _))) if ma >= sa => mm,
            (Some(_), Some((_, sm))) => Some(sm),
            (Some((_, mm)), None) => mm,
            (None, Some((_, sm))) => Some(sm),
            (None, None) => None,
        }
    }
}

/// Select the built-in decoding mode for `bin`. Only entryless ARM images vote
/// across functions. Local hints at the entry take precedence in [`Image::mode_at`].
pub fn mode_for(bin: &Binary) -> Option<Mode> {
    select_mode(bin, || arm_vote(&collect_arm_symbols(bin)))
}

fn arm_vote(symbols: &RegionSymbols) -> Mode {
    let (mut thumb, mut arm) = (0usize, 0usize);
    for (&addr, &(_, mode)) in symbols.values().flatten() {
        // Raw zero is only a local hint. An odd address of one is a valid Thumb vote.
        if mode == Mode::T32 {
            thumb += 1;
        } else if addr != 0 {
            arm += 1;
        }
    }
    if thumb > arm { Mode::T32 } else { Mode::A32 }
}

fn select_mode(bin: &Binary, entryless_arm: impl FnOnce() -> Mode) -> Option<Mode> {
    match bin.arch {
        Arch::X86_16 => Some(Mode::X16),
        Arch::X86 => Some(Mode::X32),
        Arch::X86_64 => Some(Mode::X64),
        Arch::Aarch64 => Some(Mode::A64),
        Arch::Arm => match bin.entry {
            Some(e) if e & 1 == 1 => Some(Mode::T32),
            Some(_) => Some(Mode::A32),
            None => Some(entryless_arm()),
        },
        Arch::Other => None,
    }
}

impl Image {
    /// Parse any supported container.
    pub fn parse(data: Arc<[u8]>) -> Result<Image, DisasmError> {
        let bin = craft_anything_formats::parse_binary(&data).map_err(DisasmError::Format)?;
        Ok(Image::from_binary(data, bin))
    }

    pub fn from_binary(data: Arc<[u8]>, bin: Binary) -> Image {
        let symbols = collect_arm_symbols(&bin);
        let mode = select_mode(&bin, || arm_vote(&symbols));
        let arm_modes = ArmModes::by_region(&bin, symbols);
        Image { bin, data, mode, arm_modes }
    }

    /// A DOS .COM program (16-bit, loaded at 0x100).
    pub fn dos_com(data: Arc<[u8]>) -> Result<Image, DisasmError> {
        let bin = craft_anything_formats::dos::com_binary(&data).map_err(DisasmError::Format)?;
        Ok(Image::from_binary(data, bin))
    }

    /// Raw machine code for `arch`, loaded at `base`.
    pub fn raw(data: Arc<[u8]>, arch: Arch, base: u64) -> Image {
        let bin = Binary::raw(arch, base, data.len() as u64, 0);
        Image::from_binary(data, bin)
    }

    pub fn format(&self) -> Format {
        self.bin.format
    }

    /// File-backed bytes at `va` (never crossing the end of the section).
    pub fn read(&self, va: u64, len: usize) -> Option<&[u8]> {
        self.bin.read(&self.data, va, len)
    }

    pub fn is_exec(&self, va: u64) -> bool {
        self.bin.is_exec(va)
    }

    pub fn is_mapped(&self, va: u64) -> bool {
        self.bin.is_mapped(va)
    }

    /// Decoding mode for the instruction at `va`. ARM images select A32 or T32 from mapping
    /// symbols (`$a`/`$t`/`$d`) and tagged executable symbols/exports/entry/function starts,
    /// falling back to [`Self::mode`].
    pub fn mode_at(&self, va: u64) -> Option<Mode> {
        if self.arm_modes.is_empty() {
            return self.mode;
        }
        arm_region(&self.bin, va).and_then(|r| self.arm_modes.get(&r)).and_then(|m| m.mode_at(va)).or(self.mode)
    }

    /// Decode the instruction at `va`. An ARM instruction the decoder doesn't know is one of
    /// [`crate::Kind::Undecoded`], which keeps its place.
    pub fn decode(&self, va: u64, fmt: bool) -> Option<Insn> {
        let mode = self.mode_at(va)?;
        let bytes = self.read(va, mode.max_insn_len())?;
        decode(mode, bytes, va, fmt).or_else(|| undecoded(mode, bytes, va))
    }

    pub fn pointer_size(&self) -> u64 {
        if self.bin.bits == 64 {
            8
        } else if self.bin.bits == 16 {
            2
        } else {
            4
        }
    }
}
