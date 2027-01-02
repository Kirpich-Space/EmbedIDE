//! A small, bounds-checked ELF reader (ELF32/ELF64, little and big endian):
//! file header, program headers, section headers with names, and symbols
//! from `.symtab` / `.dynsym`. Nothing is executed or mapped; every offset
//! and count from the file is checked, so truncated or malformed files give
//! an error (or partial tables with notes), never a panic.
//!
//! A full library (e.g. `object`) was not needed for this read-only view;
//! the reader is ~300 lines with no dependencies.
use crate::{Error, Result};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    rc::Rc,
};

/// Headers and tables larger than this are not read.
const MAX_TABLE: u64 = 64 * 1024 * 1024;
/// Symbols listed at most.
const MAX_SYMBOLS: usize = 200_000;
/// Relocations listed at most.
const MAX_RELOCS: usize = 100_000;

/// One program header (segment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Segment {
    /// `LOAD`, `DYNAMIC`, `INTERP`, … or the number.
    pub kind: String,
    /// File offset.
    pub offset: u64,
    /// Virtual address (VMA).
    pub vaddr: u64,
    /// Physical / Load address (LMA, used in embedded Flash images).
    pub paddr: u64,
    /// Bytes in the file.
    pub filesz: u64,
    /// Bytes in memory.
    pub memsz: u64,
    /// `R`, `W`, `X` flags.
    pub flags: String,
}

/// One section header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Section {
    /// Name from the section-name string table.
    pub name: String,
    /// `PROGBITS`, `NOBITS`, `SYMTAB`, … or the number.
    pub kind: String,
    /// `A` (alloc), `W` (write), `X` (exec) flags.
    pub flags: String,
    /// Virtual address.
    pub addr: u64,
    /// File offset.
    pub offset: u64,
    /// Size in bytes.
    pub size: u64,
}

impl Section {
    /// Contains executable code.
    pub fn executable(&self) -> bool {
        self.flags.contains('X')
    }
}

/// One symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Symbol {
    /// Name (may be empty).
    pub name: String,
    /// Value (usually an address).
    pub value: u64,
    /// Size in bytes.
    pub size: u64,
    /// `FUNC`, `OBJECT`, `SECTION`, `FILE`, `NOTYPE`, …
    pub kind: String,
    /// `LOCAL`, `GLOBAL`, `WEAK`.
    pub bind: String,
    /// Index of the section it is defined in (0: undefined).
    pub section: u16,
    /// From `.dynsym` (otherwise `.symtab`).
    pub dynamic: bool,
}

/// One relocation entry (`SHT_REL` or `SHT_RELA`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Relocation {
    /// Target relocation section name (e.g. `.rela.text`, `.rela.plt`).
    pub section: String,
    /// Byte offset or virtual address of the relocation site.
    pub offset: u64,
    /// Architecture-specific relocation type code (`r_type`).
    pub kind: u32,
    /// Referenced symbol name (if resolved).
    pub sym_name: String,
    /// Explicit addend for `SHT_RELA`, or `None` for `SHT_REL`.
    pub addend: Option<i64>,
}

impl Relocation {
    /// Architecture-aware symbolic relocation name when known.
    pub fn kind_name(&self, machine_id: u16) -> &'static str {
        relocation_name(machine_id, self.kind)
    }
}

/// Symbolic name for common x86-64, ARM, AArch64, and RISC-V relocation types.
pub fn relocation_name(machine_id: u16, kind: u32) -> &'static str {
    match (machine_id, kind) {
        // x86-64 (EM_X86_64 = 62)
        (62, 0) => "R_X86_64_NONE",
        (62, 1) => "R_X86_64_64",
        (62, 2) => "R_X86_64_PC32",
        (62, 3) => "R_X86_64_GOT32",
        (62, 4) => "R_X86_64_PLT32",
        (62, 6) => "R_X86_64_GLOB_DAT",
        (62, 7) => "R_X86_64_JUMP_SLOT",
        (62, 8) => "R_X86_64_RELATIVE",
        (62, 9) => "R_X86_64_GOTPCREL",
        (62, 10) => "R_X86_64_32",
        (62, 11) => "R_X86_64_32S",
        (62, 41) => "R_X86_64_GOTPCRELX",
        (62, 42) => "R_X86_64_REX_GOTPCRELX",
        // ARM (EM_ARM = 40)
        (40, 0) => "R_ARM_NONE",
        (40, 2) => "R_ARM_ABS32",
        (40, 3) => "R_ARM_REL32",
        (40, 10) => "R_ARM_THM_CALL",
        (40, 28) => "R_ARM_CALL",
        (40, 29) => "R_ARM_JUMP24",
        (40, 30) => "R_ARM_THM_JUMP24",
        (40, 38) => "R_ARM_TARGET1",
        (40, 42) => "R_ARM_PREL31",
        (40, 43) => "R_ARM_MOVW_ABS_NC",
        (40, 44) => "R_ARM_MOVT_ABS",
        (40, 47) => "R_ARM_THM_MOVW_ABS_NC",
        (40, 48) => "R_ARM_THM_MOVT_ABS",
        // AArch64 (EM_AARCH64 = 183)
        (183, 0) => "R_AARCH64_NONE",
        (183, 257) => "R_AARCH64_ABS64",
        (183, 275) => "R_AARCH64_ADR_PREL_PG_HI21",
        (183, 277) => "R_AARCH64_ADD_ABS_LO12_NC",
        (183, 282) => "R_AARCH64_JUMP26",
        (183, 283) => "R_AARCH64_CALL26",
        (183, 1027) => "R_AARCH64_RELATIVE",
        // RISC-V (EM_RISCV = 243)
        (243, 0) => "R_RISCV_NONE",
        (243, 1) => "R_RISCV_32",
        (243, 2) => "R_RISCV_64",
        (243, 3) => "R_RISCV_RELATIVE",
        (243, 16) => "R_RISCV_BRANCH",
        (243, 17) => "R_RISCV_JAL",
        (243, 18) => "R_RISCV_CALL",
        (243, 19) => "R_RISCV_CALL_PLT",
        (243, 23) => "R_RISCV_PCREL_HI20",
        (243, 24) => "R_RISCV_PCREL_LO12_I",
        (243, 26) => "R_RISCV_HI20",
        (243, 27) => "R_RISCV_LO12_I",
        (243, 44) => "R_RISCV_RVC_BRANCH",
        (243, 45) => "R_RISCV_RVC_JUMP",
        (243, 51) => "R_RISCV_RELAX",
        _ => "UNKNOWN",
    }
}

/// Summary of DWARF debug sections and compilation-unit versions inside an ELF binary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DwarfSummary {
    /// Names of `.debug_*` sections present.
    pub sections: Vec<String>,
    /// Total byte size across all `.debug_*` sections.
    pub total_bytes: u64,
    /// Distinct DWARF versions parsed from `.debug_info` CU headers.
    pub versions: Vec<u16>,
    /// True when `.debug_line` is present.
    pub has_line_info: bool,
    /// True when `.debug_frame` or `.eh_frame` is present.
    pub has_frames: bool,
}

/// Bounds-checked DWARF metadata inspection without external dependencies.
pub fn inspect_dwarf(elf: &Elf, data: &[u8]) -> DwarfSummary {
    let mut summary = DwarfSummary::default();
    let mut debug_info_sec = None;
    for s in &elf.sections {
        if s.name.starts_with(".debug_") {
            summary.sections.push(s.name.clone());
            summary.total_bytes = summary.total_bytes.saturating_add(s.size);
            if s.name == ".debug_line" {
                summary.has_line_info = true;
            }
            if s.name == ".debug_frame" {
                summary.has_frames = true;
            }
            if s.name == ".debug_info" {
                debug_info_sec = Some(s);
            }
        } else if s.name == ".eh_frame" {
            summary.has_frames = true;
        }
    }
    if let Some(sec) = debug_info_sec {
        let start = usize::try_from(sec.offset).ok();
        let len = usize::try_from(sec.size.min(MAX_TABLE)).ok();
        if let (Some(st), Some(ln)) = (start, len) {
            if let Some(end) = st.checked_add(ln) {
                if let Some(buf) = data.get(st..end) {
                    let read_u16 = |off: usize| -> Option<u16> {
                        let b = buf.get(off..off.checked_add(2)?)?;
                        Some(if elf.little {
                            u16::from_le_bytes([b[0], b[1]])
                        } else {
                            u16::from_be_bytes([b[0], b[1]])
                        })
                    };
                    let read_u32 = |off: usize| -> Option<u32> {
                        let b = buf.get(off..off.checked_add(4)?)?;
                        Some(if elf.little {
                            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                        } else {
                            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
                        })
                    };
                    let read_u64 = |off: usize| -> Option<u64> {
                        let b = buf.get(off..off.checked_add(8)?)?;
                        let arr: [u8; 8] = b.try_into().ok()?;
                        Some(if elf.little {
                            u64::from_le_bytes(arr)
                        } else {
                            u64::from_be_bytes(arr)
                        })
                    };
                    let mut off = 0usize;
                    let mut count = 0usize;
                    while count < 64 && off < buf.len() {
                        let Some(first_len) = read_u32(off) else {
                            break;
                        };
                        if first_len == 0 {
                            break;
                        }
                        let (unit_len, ver_off, hdr_len) = if first_len == u32::MAX {
                            let Some(len64) = read_u64(off.saturating_add(4)) else {
                                break;
                            };
                            let Ok(len_us) = usize::try_from(len64) else {
                                break;
                            };
                            (len_us, off.saturating_add(12), 12usize)
                        } else {
                            (first_len as usize, off.saturating_add(4), 4usize)
                        };
                        if let Some(ver) = read_u16(ver_off) {
                            if (1..=6).contains(&ver) && !summary.versions.contains(&ver) {
                                summary.versions.push(ver);
                            }
                        }
                        let Some(next) = off
                            .checked_add(hdr_len)
                            .and_then(|v| v.checked_add(unit_len))
                        else {
                            break;
                        };
                        if next <= off || next > buf.len() {
                            break;
                        }
                        off = next;
                        count += 1;
                    }
                    summary.versions.sort_unstable();
                }
            }
        }
    }
    summary
}

/// What the inspector shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Elf {
    /// 32 or 64.
    pub class: u8,
    /// Little endian.
    pub little: bool,
    /// `EXEC`, `DYN`, `REL`, `CORE` or the number.
    pub kind: String,
    /// Machine name (`x86-64`, `AArch64`, `RISC-V`, `ARM`, …).
    pub machine: String,
    /// Raw `e_machine`.
    pub machine_id: u16,
    /// Architecture-specific processor flags (`e_flags`).
    pub flags: u32,
    /// OS/ABI byte.
    pub osabi: u8,
    /// Entry point address.
    pub entry: u64,
    /// Dynamic linker path from `PT_INTERP`, when present.
    pub interp: Option<String>,
    /// Program headers.
    pub segments: Vec<Segment>,
    /// Section headers.
    pub sections: Vec<Section>,
    /// Symbols (both tables), sorted by address.
    pub symbols: Vec<Symbol>,
    /// Relocation entries from `SHT_REL` / `SHT_RELA` sections.
    pub relocations: Vec<Relocation>,
    /// Names of present DWARF debug sections (`.debug_*`).
    pub dwarf_sections: Vec<String>,
    /// Problems found while reading (truncated tables and the like).
    pub notes: Vec<String>,
}

/// Machine name for `e_machine`.
pub fn machine_name(id: u16) -> String {
    match id {
        3 => "x86 (i386)".into(),
        8 => "MIPS".into(),
        20 => "PowerPC".into(),
        21 => "PowerPC64".into(),
        40 => "ARM".into(),
        50 => "IA-64".into(),
        62 => "x86-64".into(),
        83 => "AVR".into(),
        105 => "MSP430".into(),
        183 => "AArch64".into(),
        243 => "RISC-V".into(),
        258 => "LoongArch".into(),
        n => format!("machine {n}"),
    }
}

/// Random access to the file's bytes.
trait Source {
    /// Total length.
    fn len(&self) -> u64;
    /// Fill `buf` from `at`; false when out of range or unreadable.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> bool;
}

struct Slice<'a>(&'a [u8]);

impl Source for Slice<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> bool {
        let Some(at) = usize::try_from(at).ok() else {
            return false;
        };
        match at
            .checked_add(buf.len())
            .and_then(|end| self.0.get(at..end))
        {
            Some(src) => {
                buf.copy_from_slice(src);
                true
            }
            None => false,
        }
    }
}

/// A file read in 64 KiB pages on demand (at most 1024 pages cached), so
/// inspecting a large binary reads only its headers, tables and strings.
struct FileSource {
    file: RefCell<File>,
    len: u64,
    pages: RefCell<HashMap<u64, Rc<[u8]>>>,
}

impl FileSource {
    const PAGE: u64 = 64 * 1024;
    /// Shared with the cache, so a hit does not copy the page.
    fn page(&self, index: u64) -> Option<Rc<[u8]>> {
        if let Some(p) = self.pages.borrow().get(&index) {
            return Some(Rc::clone(p));
        }
        let start = index * Self::PAGE;
        let size = Self::PAGE.min(self.len.checked_sub(start)?) as usize;
        let mut data = vec![0; size];
        let mut file = self.file.borrow_mut();
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut data).ok()?;
        let data: Rc<[u8]> = data.into();
        let mut pages = self.pages.borrow_mut();
        if pages.len() >= 1024 {
            pages.clear();
        }
        pages.insert(index, Rc::clone(&data));
        Some(data)
    }
}

impl Source for FileSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> bool {
        if at
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return false;
        }
        let mut done = 0;
        while done < buf.len() {
            let pos = at + done as u64;
            let Some(page) = self.page(pos / Self::PAGE) else {
                return false;
            };
            let from = (pos % Self::PAGE) as usize;
            let n = (page.len() - from).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&page[from..from + n]);
            done += n;
        }
        true
    }
}

struct Reader<'a> {
    src: &'a dyn Source,
    little: bool,
}

impl Reader<'_> {
    fn array<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let mut buf = [0; N];
        self.src.read_at(at, &mut buf).then_some(buf)
    }
    fn u8(&self, at: u64) -> Option<u8> {
        self.array::<1>(at).map(|b| b[0])
    }
    fn u16(&self, at: u64) -> Option<u16> {
        let b = self.array::<2>(at)?;
        Some(if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }
    fn u32(&self, at: u64) -> Option<u32> {
        let b = self.array::<4>(at)?;
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    fn u64(&self, at: u64) -> Option<u64> {
        let b = self.array::<8>(at)?;
        Some(if self.little {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    }
    /// A 32-bit field in ELF32, 64-bit in ELF64.
    fn word(&self, at: u64, wide: bool) -> Option<u64> {
        if wide {
            self.u64(at)
        } else {
            self.u32(at).map(u64::from)
        }
    }
    /// A NUL-terminated string (at most 4096 bytes).
    fn cstr(&self, at: u64) -> String {
        let mut out = Vec::new();
        let mut pos = at;
        while out.len() < 4096 {
            match self.u8(pos) {
                Some(0) | None => break,
                Some(b) => out.push(b),
            }
            let Some(next) = pos.checked_add(1) else {
                break;
            };
            pos = next;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

fn flags_rwx(r: bool, w: bool, x: bool) -> String {
    [(r, 'R'), (w, 'W'), (x, 'X')]
        .iter()
        .map(|&(on, c)| if on { c } else { '-' })
        .collect()
}

/// Read and parse an ELF file; only headers, tables and strings are read.
pub fn read(path: &Path) -> Result<Elf> {
    let file =
        File::open(path).map_err(|e| Error(format!("Cannot read {}: {e}", path.display())))?;
    let len = file
        .metadata()
        .map_err(|e| Error(format!("Cannot read {}: {e}", path.display())))?
        .len();
    parse_source(&FileSource {
        file: RefCell::new(file),
        len,
        pages: RefCell::new(HashMap::new()),
    })
}

/// Parse ELF bytes held in memory.
pub fn parse(data: &[u8]) -> Result<Elf> {
    parse_source(&Slice(data))
}

fn parse_source(data: &dyn Source) -> Result<Elf> {
    let mut ident = [0u8; 16];
    if !data.read_at(0, &mut ident) || &ident[..4] != b"\x7fELF" {
        return Err(Error("Not an ELF file (no \\x7fELF magic)".into()));
    }
    let wide = match ident[4] {
        1 => false,
        2 => true,
        c => return Err(Error(format!("Unknown ELF class {c}"))),
    };
    let little = match ident[5] {
        1 => true,
        2 => false,
        e => return Err(Error(format!("Unknown ELF data encoding {e}"))),
    };
    let r = Reader { src: data, little };
    let truncated = || Error("Truncated ELF header".into());
    let kind = match r.u16(16).ok_or_else(truncated)? {
        1 => "REL (relocatable)".to_string(),
        2 => "EXEC (executable)".to_string(),
        3 => "DYN (shared object / PIE)".to_string(),
        4 => "CORE".to_string(),
        n => format!("type {n}"),
    };
    let machine_id = r.u16(18).ok_or_else(truncated)?;
    let (entry, phoff, shoff, flags_at) = if wide {
        (r.u64(24), r.u64(32), r.u64(40), 48)
    } else {
        (
            r.u32(24).map(u64::from),
            r.u32(28).map(u64::from),
            r.u32(32).map(u64::from),
            36,
        )
    };
    let (entry, phoff, shoff) = (
        entry.ok_or_else(truncated)?,
        phoff.ok_or_else(truncated)?,
        shoff.ok_or_else(truncated)?,
    );
    let e_flags = r.u32(flags_at).ok_or_else(truncated)?;
    let field = |n: u64| r.u16(flags_at + 4 + 2 * n).ok_or_else(truncated);
    let (phentsize, phnum, shentsize, shnum, shstrndx) =
        (field(1)?, field(2)?, field(3)?, field(4)?, field(5)?);
    let mut notes = Vec::new();
    let mut table = |what: &str, off: u64, entsize: u16, num: u16, min: u16| -> Vec<u64> {
        if num == 0 {
            return Vec::new();
        }
        if entsize < min {
            notes.push(format!("{what}: entry size {entsize} is too small"));
            return Vec::new();
        }
        let total = u64::from(entsize) * u64::from(num);
        if total > MAX_TABLE || off.checked_add(total).is_none_or(|end| end > data.len()) {
            notes.push(format!("{what} table is truncated or out of range"));
            return Vec::new();
        }
        (0..u64::from(num))
            .map(|i| off + i * u64::from(entsize))
            .collect()
    };
    let ph = table(
        "Program header",
        phoff,
        phentsize,
        phnum,
        if wide { 56 } else { 32 },
    );
    let sh = table(
        "Section header",
        shoff,
        shentsize,
        shnum,
        if wide { 64 } else { 40 },
    );
    let mut interp: Option<String> = None;
    let segments = ph
        .iter()
        .filter_map(|&at| {
            let p_type = r.u32(at)?;
            let (offset, vaddr, paddr, filesz, memsz, flags) = if wide {
                (
                    r.u64(at + 8)?,
                    r.u64(at + 16)?,
                    r.u64(at + 24)?,
                    r.u64(at + 32)?,
                    r.u64(at + 40)?,
                    r.u32(at + 4)?,
                )
            } else {
                (
                    u64::from(r.u32(at + 4)?),
                    u64::from(r.u32(at + 8)?),
                    u64::from(r.u32(at + 12)?),
                    u64::from(r.u32(at + 16)?),
                    u64::from(r.u32(at + 20)?),
                    r.u32(at + 24)?,
                )
            };
            if p_type == 3 && filesz > 0 && filesz <= 4096 && interp.is_none() {
                let s = r.cstr(offset);
                if !s.is_empty() {
                    interp = Some(s);
                }
            }
            let kind = match p_type {
                0 => "NULL".into(),
                1 => "LOAD".into(),
                2 => "DYNAMIC".into(),
                3 => "INTERP".into(),
                4 => "NOTE".into(),
                6 => "PHDR".into(),
                7 => "TLS".into(),
                0x6474_e550 => "GNU_EH_FRAME".into(),
                0x6474_e551 => "GNU_STACK".into(),
                0x6474_e552 => "GNU_RELRO".into(),
                0x6474_e553 => "GNU_PROPERTY".into(),
                0x7000_0001 => "ARM_EXIDX".into(),
                n => format!("0x{n:x}"),
            };
            Some(Segment {
                kind,
                offset,
                vaddr,
                paddr,
                filesz,
                memsz,
                flags: flags_rwx(flags & 4 != 0, flags & 2 != 0, flags & 1 != 0),
            })
        })
        .collect();
    struct Raw {
        name: u32,
        kind: u32,
        flags: u64,
        addr: u64,
        offset: u64,
        size: u64,
        link: u32,
        entsize: u64,
    }
    let raws: Vec<Raw> = sh
        .iter()
        .filter_map(|&at| {
            Some(Raw {
                name: r.u32(at)?,
                kind: r.u32(at + 4)?,
                flags: r.word(at + 8, wide)?,
                addr: r.word(at + if wide { 16 } else { 12 }, wide)?,
                offset: r.word(at + if wide { 24 } else { 16 }, wide)?,
                size: r.word(at + if wide { 32 } else { 20 }, wide)?,
                link: r.u32(at + if wide { 40 } else { 24 })?,
                entsize: r.word(at + if wide { 56 } else { 36 }, wide)?,
            })
        })
        .collect();
    let names = raws.get(usize::from(shstrndx)).map(|s| s.offset);
    if names.is_none() && !raws.is_empty() {
        notes.push("No section-name string table".into());
    }
    let sections: Vec<Section> = raws
        .iter()
        .map(|s| Section {
            name: names
                .and_then(|base| base.checked_add(u64::from(s.name)))
                .map(|off| r.cstr(off))
                .unwrap_or_default(),
            kind: match s.kind {
                0 => "NULL".into(),
                1 => "PROGBITS".into(),
                2 => "SYMTAB".into(),
                3 => "STRTAB".into(),
                4 => "RELA".into(),
                5 => "HASH".into(),
                6 => "DYNAMIC".into(),
                7 => "NOTE".into(),
                8 => "NOBITS".into(),
                9 => "REL".into(),
                11 => "DYNSYM".into(),
                14 => "INIT_ARRAY".into(),
                15 => "FINI_ARRAY".into(),
                0x6fff_fff6 => "GNU_HASH".into(),
                0x6fff_fffe => "VERNEED".into(),
                0x6fff_ffff => "VERSYM".into(),
                n => format!("0x{n:x}"),
            },
            flags: [
                (s.flags & 2 != 0, 'A'),
                (s.flags & 1 != 0, 'W'),
                (s.flags & 4 != 0, 'X'),
            ]
            .iter()
            .filter(|(on, _)| *on)
            .map(|&(_, c)| c)
            .collect(),
            addr: s.addr,
            offset: s.offset,
            size: s.size,
        })
        .collect();
    let mut symbols = Vec::new();
    for s in raws.iter().filter(|s| s.kind == 2 || s.kind == 11) {
        let entsize = if wide { 24 } else { 16 };
        if s.entsize != 0 && s.entsize < entsize {
            notes.push("Symbol table with a bad entry size skipped".into());
            continue;
        }
        let Some(strtab) = raws.get(s.link as usize).map(|t| t.offset) else {
            notes.push("Symbol table without a string table skipped".into());
            continue;
        };
        if s.size > MAX_TABLE
            || s.offset
                .checked_add(s.size)
                .is_none_or(|end| end > data.len())
        {
            notes.push("Symbol table is truncated".into());
            continue;
        }
        let count = s.size / entsize;
        for i in 1..count {
            if symbols.len() >= MAX_SYMBOLS {
                notes.push(format!("Only the first {MAX_SYMBOLS} symbols are listed"));
                break;
            }
            let at = s.offset + i * entsize;
            let parsed = if wide {
                (|| {
                    Some((
                        r.u32(at)?,
                        r.u8(at + 4)?,
                        r.u16(at + 6)?,
                        r.u64(at + 8)?,
                        r.u64(at + 16)?,
                    ))
                })()
            } else {
                (|| {
                    Some((
                        r.u32(at)?,
                        r.u8(at + 12)?,
                        r.u16(at + 14)?,
                        u64::from(r.u32(at + 4)?),
                        u64::from(r.u32(at + 8)?),
                    ))
                })()
            };
            let Some((name, info, shndx, value, size)) = parsed else {
                break;
            };
            symbols.push(Symbol {
                name: strtab
                    .checked_add(u64::from(name))
                    .map(|off| r.cstr(off))
                    .unwrap_or_default(),
                value,
                size,
                kind: match info & 0xf {
                    0 => "NOTYPE",
                    1 => "OBJECT",
                    2 => "FUNC",
                    3 => "SECTION",
                    4 => "FILE",
                    6 => "TLS",
                    10 => "IFUNC",
                    _ => "OTHER",
                }
                .into(),
                bind: match info >> 4 {
                    0 => "LOCAL",
                    1 => "GLOBAL",
                    2 => "WEAK",
                    _ => "OTHER",
                }
                .into(),
                section: shndx,
                dynamic: s.kind == 11,
            });
        }
    }
    symbols.sort_by(|a, b| a.value.cmp(&b.value).then_with(|| a.name.cmp(&b.name)));

    // Parse relocation tables (`SHT_RELA=4`, `SHT_REL=9`) linked to a symtab.
    let mut relocations = Vec::new();
    for (sec_idx, s) in raws.iter().enumerate() {
        if s.kind != 4 && s.kind != 9 {
            continue;
        }
        let is_rela = s.kind == 4;
        let entsize = match (wide, is_rela) {
            (true, true) => 24,
            (true, false) => 16,
            (false, true) => 12,
            (false, false) => 8,
        };
        if s.entsize != 0 && s.entsize < entsize {
            continue;
        }
        if s.size > MAX_TABLE
            || s.offset
                .checked_add(s.size)
                .is_none_or(|end| end > data.len())
        {
            notes.push("Relocation table is truncated".into());
            continue;
        }
        let sec_name = sections
            .get(sec_idx)
            .map(|sec| sec.name.clone())
            .unwrap_or_default();
        let sym_sec = raws.get(s.link as usize);
        let sym_strtab = sym_sec.and_then(|st| raws.get(st.link as usize).map(|t| t.offset));
        let sym_entsize = if wide { 24u64 } else { 16u64 };
        let sym_name_of = |sym_idx: u64| -> String {
            let (Some(ss), Some(strtab)) = (sym_sec, sym_strtab) else {
                return String::new();
            };
            if ss.kind != 2 && ss.kind != 11 {
                return String::new();
            }
            let sym_off = ss
                .offset
                .saturating_add(sym_idx.saturating_mul(sym_entsize));
            if sym_off + sym_entsize > ss.offset.saturating_add(ss.size) {
                return String::new();
            }
            r.u32(sym_off)
                .and_then(|n| strtab.checked_add(u64::from(n)))
                .map(|o| r.cstr(o))
                .unwrap_or_default()
        };
        let count = s.size / entsize;
        for i in 0..count {
            if relocations.len() >= MAX_RELOCS {
                notes.push(format!(
                    "Only the first {MAX_RELOCS} relocations are listed"
                ));
                break;
            }
            let at = s.offset + i * entsize;
            let parsed = if wide {
                let Some(offset) = r.u64(at) else { break };
                let Some(info) = r.u64(at + 8) else { break };
                let addend = if is_rela {
                    let Some(a) = r.u64(at + 16) else { break };
                    Some(a as i64)
                } else {
                    None
                };
                (offset, info >> 32, (info & 0xffff_ffff) as u32, addend)
            } else {
                let Some(offset) = r.u32(at).map(u64::from) else {
                    break;
                };
                let Some(info) = r.u32(at + 4) else { break };
                let addend = if is_rela {
                    let Some(a) = r.u32(at + 8) else { break };
                    Some(i64::from(a as i32))
                } else {
                    None
                };
                (
                    offset,
                    u64::from(info >> 8),
                    u32::from((info & 0xff) as u8),
                    addend,
                )
            };
            relocations.push(Relocation {
                section: sec_name.clone(),
                offset: parsed.0,
                sym_name: sym_name_of(parsed.1),
                kind: parsed.2,
                addend: parsed.3,
            });
        }
    }

    let dwarf_sections = sections
        .iter()
        .filter(|s| s.name.starts_with(".debug_"))
        .map(|s| s.name.clone())
        .collect();

    Ok(Elf {
        class: if wide { 64 } else { 32 },
        little,
        kind,
        machine: machine_name(machine_id),
        machine_id,
        flags: e_flags,
        osabi: ident[7],
        entry,
        interp,
        segments,
        sections,
        symbols,
        relocations,
        dwarf_sections,
        notes,
    })
}

impl Elf {
    /// The section containing virtual address `addr`.
    pub fn section_at(&self, addr: u64) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| s.addr != 0 && addr >= s.addr && addr < s.addr.saturating_add(s.size.max(1)))
    }
    /// File offset of a virtual address, through the program headers.
    pub fn file_offset(&self, addr: u64) -> Option<u64> {
        self.segments
            .iter()
            .find(|s| {
                s.kind == "LOAD" && addr >= s.vaddr && addr < s.vaddr.saturating_add(s.filesz)
            })
            .and_then(|s| s.offset.checked_add(addr - s.vaddr))
    }
    /// A function or object symbol by name.
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols
            .iter()
            .find(|s| s.name == name && s.section != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_pages_are_shared_with_the_cache_and_reads_cross_page_borders() {
        let path = std::env::temp_dir().join(format!("embedide-elf-pages-{}", std::process::id()));
        let data: Vec<u8> = (0..FileSource::PAGE as usize + 16)
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(&path, &data).unwrap();
        let source = FileSource {
            file: RefCell::new(File::open(&path).unwrap()),
            len: data.len() as u64,
            pages: RefCell::new(HashMap::new()),
        };
        let mut buf = [0; 8];
        let at = FileSource::PAGE as usize - 4;
        assert!(source.read_at(at as u64, &mut buf));
        assert_eq!(buf, data[at..at + 8]);
        assert!(Rc::ptr_eq(
            &source.page(0).unwrap(),
            &source.page(0).unwrap()
        ));
        assert_eq!(source.page(1).unwrap().len(), 16);
        assert!(!source.read_at(data.len() as u64 - 4, &mut buf));
        std::fs::remove_file(&path).unwrap();
    }
}
