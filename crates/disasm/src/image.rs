//! An executable image: the parsed container plus its bytes, with address-level reads and
//! instruction decoding.

use crate::DisasmError;
use crate::decode::{Insn, Mode, decode, undecoded};
use craft_anything_formats::{Arch, Binary, Format, SymbolKind};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Where symbols without a size start: behind one, its mode is only a guess.
    unsized_starts: BTreeSet<u64>,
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
            } else if bin.format == Format::MachO && (addr & 3 == 0 || bin.entry == Some(addr)) {
                // A weak Mach-O boundary must not extend a tagged alias's range.
                symbols.entry(clean).or_insert((0, Mode::A32));
            } else if addr & 3 == 0 {
                symbols.entry(clean).and_modify(|(sz, _)| *sz = (*sz).max(size)).or_insert((size, Mode::A32));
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
        for (region, mut starts) in symbols {
            let unsized_starts = starts.iter().filter(|(_, (size, _))| *size == 0).map(|(&addr, _)| addr).collect();
            if bin.format == Format::MachO {
                // An unsized Thumb hint stops at the next function. Untagged starts
                // bound it but cannot force A32 or shorten a sized function.
                let mut next = None;
                for (&addr, (size, _)) in starts.iter_mut().rev() {
                    if *size == 0
                        && let Some(end) = next
                    {
                        *size = end - addr;
                    }
                    next = Some(addr);
                }
                starts.retain(|_, (_, mode)| *mode == Mode::T32);
            }
            if !starts.is_empty() {
                let modes = regions.entry(region).or_default();
                modes.unsized_starts = unsized_starts;
                modes.index_symbols(&starts);
            }
        }
        regions
    }

    // Resolve overlaps once. Scanning backwards past expired symbols on every
    // instruction would make a run of gaps between functions quadratic.
    fn index_symbols(&mut self, starts: &ArmSymbols) {
        for (&addr, &(size, _)) in starts {
            self.symbols.insert(addr, None);
            if size != 0 {
                self.symbols.insert(addr.saturating_add(size), None);
            }
        }
        let mut active = Vec::new();
        for (&addr, hint) in &mut self.symbols {
            while active.last().is_some_and(|&(start, size, _)| size != 0 && addr - start >= size) {
                active.pop();
            }
            if let Some(&(size, mode)) = starts.get(&addr) {
                if size == 0 {
                    active.clear();
                }
                active.push((addr, size, mode));
            }
            *hint = active.last().map(|&(start, _, mode)| (start, mode));
        }
    }

    fn mode_at(&self, va: u64, own: Option<Mode>) -> Option<Mode> {
        let mapped = self.mapping.range(..=va).next_back().map(|(&a, &m)| (a, m));
        let sym = self.symbols.range(..=va).next_back().and_then(|(_, &hint)| hint);
        match (mapped, sym) {
            (Some((ma, mm)), Some((sa, _))) if ma >= sa => mm,
            (_, Some((sa, sm))) => own.filter(|_| sa != va && self.unsized_starts.contains(&sa)).or(Some(sm)),
            (Some((_, mm)), None) => mm,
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
        self.mode_in(va, None)
    }

    /// [`Self::mode_at`] for code whose function runs in `own`. That says more about `va` than an
    /// unsized symbol somewhere before it does, and less than a mapping symbol or a sized function.
    pub(crate) fn mode_in(&self, va: u64, own: Option<Mode>) -> Option<Mode> {
        let hint = if self.arm_modes.is_empty() { None } else { arm_region(&self.bin, va).and_then(|r| self.arm_modes.get(&r)) };
        hint.and_then(|m| m.mode_at(va, own)).or(own).or(self.mode)
    }

    /// Decode the instruction at `va`. An ARM instruction the decoder doesn't know is one of
    /// [`crate::Kind::Undecoded`], which keeps its place.
    pub fn decode(&self, va: u64, fmt: bool) -> Option<Insn> {
        self.decode_in(va, None, fmt)
    }

    /// [`Self::decode`] in the mode [`Self::mode_in`] gives.
    pub(crate) fn decode_in(&self, va: u64, own: Option<Mode>, fmt: bool) -> Option<Insn> {
        let mode = self.mode_in(va, own)?;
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
