//! Binary Intelligence Engine: Flash/RAM usage analysis, GNU linker script
//! and `.map` parsing, ELF diffs, ABI/DWARF diagnostics, and startup checks.
use crate::elf::Elf;
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

/// Optional hardware memory limits from a linker script, map file, or board catalog.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MemoryLimits {
    /// Available non-volatile Flash/ROM bytes.
    pub flash_bytes: Option<u64>,
    /// Available volatile RAM bytes.
    pub ram_bytes: Option<u64>,
    /// Origin label (e.g. `linker.ld`, `board:stm32f407vg`).
    pub source: String,
}

/// One symbol's static footprint inside an ELF image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SymbolSize {
    /// Symbol name.
    pub name: String,
    /// Symbol kind (`FUNC`, `OBJECT`, …).
    pub kind: String,
    /// Size in bytes.
    pub size: u64,
    /// Starting virtual address.
    pub addr: u64,
    /// Containing section name.
    pub section: String,
}

/// Breakdown of one allocatable section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SectionContribution {
    /// Section name.
    pub name: String,
    /// ELF section kind (`PROGBITS`, `NOBITS`, …).
    pub kind: String,
    /// Section flags (`A`, `W`, `X`).
    pub flags: String,
    /// Size in bytes.
    pub size: u64,
    /// Virtual address.
    pub addr: u64,
    /// Region bucket (`flash`, `ram`, `flash+ram`, `other`).
    pub bucket: &'static str,
}

/// Static Flash and RAM usage summary computed from ELF section headers.
#[derive(Debug, Clone, Serialize)]
pub struct MemoryReport {
    /// Bytes stored in Flash/ROM (code + `.rodata` + initialized `.data` LMA + vectors).
    pub flash_bytes: u64,
    /// Bytes occupying RAM (`.data` + `.bss` + writable allocated sections).
    pub ram_bytes: u64,
    /// Executable `.text` / X-flagged allocated bytes.
    pub text_bytes: u64,
    /// Read-only allocated data (`.rodata` etc.).
    pub rodata_bytes: u64,
    /// Initialized writable data (`.data`).
    pub data_bytes: u64,
    /// Zero-initialized RAM (`NOBITS` writable sections such as `.bss`).
    pub bss_bytes: u64,
    /// Other allocated sections (e.g. `.isr_vector`, `.init_array`).
    pub other_alloc_bytes: u64,
    /// Configured memory limits, if known.
    pub limits: MemoryLimits,
    /// Flash usage percentage (`0.0..`), when `limits.flash_bytes` is known.
    pub flash_percent: Option<f64>,
    /// RAM usage percentage (`0.0..`), when `limits.ram_bytes` is known.
    pub ram_percent: Option<f64>,
    /// Overflow or high-watermark warnings.
    pub warnings: Vec<String>,
    /// Allocatable section contributions.
    pub sections: Vec<SectionContribution>,
    /// Largest symbols sorted descending by size.
    pub top_symbols: Vec<SymbolSize>,
}

/// Analyze Flash and RAM consumption of an [`Elf`] against optional [`MemoryLimits`].
pub fn analyze_memory(elf: &Elf, limits: MemoryLimits, top_n: usize) -> MemoryReport {
    let mut flash_bytes = 0u64;
    let mut ram_bytes = 0u64;
    let mut text_bytes = 0u64;
    let mut rodata_bytes = 0u64;
    let mut data_bytes = 0u64;
    let mut bss_bytes = 0u64;
    let mut other_alloc_bytes = 0u64;
    let mut sections = Vec::new();

    for s in &elf.sections {
        if !s.flags.contains('A') || s.size == 0 {
            continue;
        }
        let is_nobits = s.kind == "NOBITS";
        let is_write = s.flags.contains('W');
        let is_exec = s.flags.contains('X');

        let takes_flash = !is_nobits;
        let takes_ram = is_write;
        if takes_flash {
            flash_bytes = flash_bytes.saturating_add(s.size);
        }
        if takes_ram {
            ram_bytes = ram_bytes.saturating_add(s.size);
        }
        if is_exec && !is_nobits {
            text_bytes = text_bytes.saturating_add(s.size);
        } else if is_nobits && is_write {
            bss_bytes = bss_bytes.saturating_add(s.size);
        } else if is_write && !is_nobits {
            data_bytes = data_bytes.saturating_add(s.size);
        } else if !is_write && !is_exec && !is_nobits && s.name.contains("rodata") {
            rodata_bytes = rodata_bytes.saturating_add(s.size);
        } else {
            other_alloc_bytes = other_alloc_bytes.saturating_add(s.size);
        }
        let bucket = match (takes_flash, takes_ram) {
            (true, true) => "flash+ram",
            (true, false) => "flash",
            (false, true) => "ram",
            (false, false) => "other",
        };
        sections.push(SectionContribution {
            name: s.name.clone(),
            kind: s.kind.clone(),
            flags: s.flags.clone(),
            size: s.size,
            addr: s.addr,
            bucket,
        });
    }

    let flash_percent = limits
        .flash_bytes
        .filter(|&l| l > 0)
        .map(|l| (flash_bytes as f64 / l as f64) * 100.0);
    let ram_percent = limits
        .ram_bytes
        .filter(|&l| l > 0)
        .map(|l| (ram_bytes as f64 / l as f64) * 100.0);

    let mut warnings = Vec::new();
    if let (Some(limit), Some(pct)) = (limits.flash_bytes, flash_percent) {
        if flash_bytes > limit {
            warnings.push(format!(
                "FLASH overflow: {flash_bytes} bytes exceeds {limit} bytes limit ({pct:.1}%)"
            ));
        } else if pct >= 90.0 {
            warnings.push(format!(
                "FLASH high usage: {pct:.1}% ({flash_bytes}/{limit} B)"
            ));
        }
    }
    if let (Some(limit), Some(pct)) = (limits.ram_bytes, ram_percent) {
        if ram_bytes > limit {
            warnings.push(format!(
                "RAM overflow: {ram_bytes} bytes exceeds {limit} bytes limit ({pct:.1}%)"
            ));
        } else if pct >= 85.0 {
            warnings.push(format!("RAM high usage: {pct:.1}% ({ram_bytes}/{limit} B)"));
        }
    }

    let mut top_symbols: Vec<SymbolSize> = elf
        .symbols
        .iter()
        .filter(|s| s.section != 0 && s.size > 0 && !s.name.is_empty())
        .map(|s| SymbolSize {
            name: s.name.clone(),
            kind: s.kind.clone(),
            size: s.size,
            addr: s.value,
            section: elf
                .sections
                .get(usize::from(s.section))
                .map(|sec| sec.name.clone())
                .unwrap_or_default(),
        })
        .collect();
    top_symbols.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    top_symbols.truncate(top_n);

    MemoryReport {
        flash_bytes,
        ram_bytes,
        text_bytes,
        rodata_bytes,
        data_bytes,
        bss_bytes,
        other_alloc_bytes,
        limits,
        flash_percent,
        ram_percent,
        warnings,
        sections,
        top_symbols,
    }
}

/// Render an ASCII/Unicode progress bar for CLI and TUI memory gauges.
pub fn render_bar(used: u64, limit: Option<u64>, width: usize) -> String {
    let w = width.max(4);
    let Some(limit) = limit.filter(|&l| l > 0) else {
        return format!("[{}]", "·".repeat(w));
    };
    let ratio = (used as f64 / limit as f64).clamp(0.0, 1.0);
    let filled = ((ratio * w as f64).round() as usize).min(w);
    format!("[{}{}]", "█".repeat(filled), "░".repeat(w - filled))
}

/// One memory region from a linker script `MEMORY { ... }` block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryRegion {
    /// Region identifier (e.g. `FLASH`, `RAM`, `ITCM`).
    pub name: String,
    /// Optional attributes (`rx`, `xrw`, ...).
    pub attrs: String,
    /// Start address in bytes.
    pub origin: u64,
    /// Length in bytes.
    pub length: u64,
}

/// Parsed summary of a GNU linker script (`.ld`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkerScriptInfo {
    /// Entry symbol declared by `ENTRY(...)`, if present.
    pub entry: Option<String>,
    /// Memory regions from `MEMORY { ... }`.
    pub regions: Vec<MemoryRegion>,
    /// Output section names seen inside `SECTIONS { ... }`.
    pub sections: Vec<String>,
    /// Linker-provided stack symbol (`_estack` / `__stack`) detected.
    pub defines_stack: bool,
    /// Interrupt vector section (`.isr_vector` / `.vectors`) detected.
    pub has_vectors: bool,
    /// Conservative structural notes.
    pub notes: Vec<String>,
}

/// Parse a size/address literal such as `0x08000000`, `256K`, `1M`, or `1024`.
pub fn parse_size_expr(raw: &str) -> Option<u64> {
    let s = raw.trim().trim_end_matches(',').trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok();
    }
    let upper = s.to_ascii_uppercase();
    if let Some(n) = upper.strip_suffix("KB").or_else(|| upper.strip_suffix('K')) {
        return n.trim().parse::<u64>().ok().map(|v| v.saturating_mul(1024));
    }
    if let Some(n) = upper.strip_suffix("MB").or_else(|| upper.strip_suffix('M')) {
        return n
            .trim()
            .parse::<u64>()
            .ok()
            .map(|v| v.saturating_mul(1024 * 1024));
    }
    upper.parse::<u64>().ok()
}

fn strip_c_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Inspect a GNU `.ld` linker script for `ENTRY`, `MEMORY` regions, and output sections.
pub fn parse_linker_script(text: &str) -> LinkerScriptInfo {
    let clean = strip_c_comments(text);
    let mut info = LinkerScriptInfo {
        defines_stack: clean.contains("_estack") || clean.contains("__stack"),
        has_vectors: clean.contains(".isr_vector") || clean.contains(".vectors"),
        ..Default::default()
    };

    for line in clean.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("ENTRY(") {
            if let Some(sym) = rest.split(')').next() {
                info.entry = Some(sym.trim().to_string());
            }
        }
    }

    if let Some(idx) = clean.find("MEMORY") {
        if let Some(open) = clean[idx..].find('{') {
            let body = &clean[idx + open + 1..];
            if let Some(close) = body.find('}') {
                for raw_line in body[..close].lines() {
                    let line = raw_line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let Some((lhs, rhs)) = line.split_once(':') else {
                        continue;
                    };
                    let (name, attrs) = if let Some((n, rest)) = lhs.split_once('(') {
                        (
                            n.trim().to_string(),
                            rest.trim_end_matches([')', ' ']).trim().to_string(),
                        )
                    } else {
                        (lhs.trim().to_string(), String::new())
                    };
                    let mut origin = None;
                    let mut length = None;
                    for part in rhs.split(',') {
                        if let Some((k, v)) = part.split_once('=') {
                            let key = k.trim().to_ascii_uppercase();
                            if key == "ORIGIN" || key == "ORG" || key == "O" {
                                origin = parse_size_expr(v);
                            } else if key == "LENGTH" || key == "LEN" || key == "L" {
                                length = parse_size_expr(v);
                            }
                        }
                    }
                    if let (Some(origin), Some(length)) = (origin, length) {
                        info.regions.push(MemoryRegion {
                            name,
                            attrs,
                            origin,
                            length,
                        });
                    }
                }
            }
        }
    }

    if let Some(idx) = clean.find("SECTIONS") {
        if let Some(open) = clean[idx..].find('{') {
            for line in clean[idx + open + 1..].lines() {
                let t = line.trim();
                if t.starts_with('.') && t.contains(':') {
                    if let Some((sec, _)) = t.split_once(':') {
                        let name = sec.trim();
                        if !name.contains(' ') && !info.sections.iter().any(|s| s == name) {
                            info.sections.push(name.to_string());
                        }
                    }
                }
            }
        }
    }

    if !info.regions.is_empty() && !info.defines_stack {
        info.notes
            .push("No _estack or __stack symbol found in linker script".into());
    }
    if info.regions.is_empty() {
        info.notes.push("No MEMORY regions parsed".into());
    }
    info
}

/// Convert parsed [`LinkerScriptInfo`] into [`MemoryLimits`].
pub fn limits_from_linker_script(info: &LinkerScriptInfo, source: &str) -> MemoryLimits {
    let mut flash = 0u64;
    let mut ram = 0u64;
    for r in &info.regions {
        let up = r.name.to_ascii_uppercase();
        if up.contains("FLASH")
            || up.contains("ROM")
            || (r.attrs.contains('x') && !r.attrs.contains('w'))
        {
            flash = flash.saturating_add(r.length);
        } else if up.contains("RAM") || r.attrs.contains('w') {
            ram = ram.saturating_add(r.length);
        }
    }
    MemoryLimits {
        flash_bytes: (flash > 0).then_some(flash),
        ram_bytes: (ram > 0).then_some(ram),
        source: source.to_string(),
    }
}

/// Object-file contribution aggregated from a GNU linker `.map` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MapObjectSummary {
    /// Object or archive path.
    pub object: String,
    /// Bytes placed in executable `.text*` sections.
    pub text_bytes: u64,
    /// Bytes placed in read-only `.rodata*` sections.
    pub rodata_bytes: u64,
    /// Bytes placed in initialized `.data*` sections.
    pub data_bytes: u64,
    /// Bytes placed in zero-initialized `.bss*` / COMMON sections.
    pub bss_bytes: u64,
    /// Total contributed bytes.
    pub total_bytes: u64,
}

/// Parsed summary of a GNU `ld` `.map` file.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkerMapInfo {
    /// Memory regions parsed from `Memory Configuration`.
    pub regions: Vec<MemoryRegion>,
    /// Per-object section contributions sorted descending by `total_bytes`.
    pub objects: Vec<MapObjectSummary>,
    /// Number of input sections recorded under `Discarded input sections`.
    #[serde(default)]
    pub discarded_sections: usize,
}

/// Parse GNU linker `.map` output into regions, discarded count, and per-object totals.
pub fn parse_linker_map(text: &str) -> LinkerMapInfo {
    let mut info = LinkerMapInfo::default();
    let mut in_mem_cfg = false;
    let mut in_discarded = false;
    let mut objs: BTreeMap<String, MapObjectSummary> = BTreeMap::new();
    let mut pending_section: Option<String> = None;

    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed == "Memory Configuration" {
            in_mem_cfg = true;
            in_discarded = false;
            continue;
        }
        if trimmed == "Discarded input sections" {
            in_discarded = true;
            in_mem_cfg = false;
            continue;
        }
        if trimmed == "Linker script and memory map" {
            in_mem_cfg = false;
            in_discarded = false;
            continue;
        }
        if in_discarded {
            if line.starts_with(" .") && !trimmed.is_empty() {
                info.discarded_sections = info.discarded_sections.saturating_add(1);
            }
            continue;
        }
        if in_mem_cfg {
            if trimmed.is_empty() && !info.regions.is_empty() {
                in_mem_cfg = false;
            } else {
                let cols: Vec<&str> = trimmed.split_whitespace().collect();
                if cols.len() >= 3 && cols[0] != "Name" && cols[0] != "*default*" {
                    if let (Some(origin), Some(length)) =
                        (parse_size_expr(cols[1]), parse_size_expr(cols[2]))
                    {
                        info.regions.push(MemoryRegion {
                            name: cols[0].to_string(),
                            attrs: cols.get(3).map(|s| (*s).to_string()).unwrap_or_default(),
                            origin,
                            length,
                        });
                    }
                }
            }
            continue;
        }

        // Input section lines in GNU ld maps:
        // ` .text.foo       0x08000100       0x44 build/main.c.o`
        // or wrapped over 2 lines:
        // ` .text.very_long_name`
        // `                0x08000100       0x44 build/main.c.o`
        if line.starts_with(" .") && !line.contains('=') {
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 4 {
                if let (Some(_addr), Some(size)) =
                    (parse_size_expr(cols[1]), parse_size_expr(cols[2]))
                {
                    record_map_obj(&mut objs, cols[0], cols[3], size);
                    pending_section = None;
                    continue;
                }
            } else if cols.len() == 1 {
                pending_section = Some(cols[0].to_string());
                continue;
            }
        } else if let Some(sec) = pending_section.take() {
            let cols: Vec<&str> = trimmed.split_whitespace().collect();
            if cols.len() >= 3 {
                if let (Some(_addr), Some(size)) =
                    (parse_size_expr(cols[0]), parse_size_expr(cols[1]))
                {
                    record_map_obj(&mut objs, &sec, cols[2], size);
                    continue;
                }
            }
        }
    }

    let mut list: Vec<MapObjectSummary> = objs.into_values().collect();
    list.sort_by(|a, b| {
        b.total_bytes
            .cmp(&a.total_bytes)
            .then_with(|| a.object.cmp(&b.object))
    });
    info.objects = list;
    info
}

fn record_map_obj(
    objs: &mut BTreeMap<String, MapObjectSummary>,
    section: &str,
    object: &str,
    size: u64,
) {
    if size == 0 || object.starts_with('*') || object.starts_with("0x") {
        return;
    }
    let entry = objs
        .entry(object.to_string())
        .or_insert_with(|| MapObjectSummary {
            object: object.to_string(),
            text_bytes: 0,
            rodata_bytes: 0,
            data_bytes: 0,
            bss_bytes: 0,
            total_bytes: 0,
        });
    if section.starts_with(".text") || section.starts_with(".isr_vector") {
        entry.text_bytes = entry.text_bytes.saturating_add(size);
    } else if section.starts_with(".rodata") {
        entry.rodata_bytes = entry.rodata_bytes.saturating_add(size);
    } else if section.starts_with(".data") {
        entry.data_bytes = entry.data_bytes.saturating_add(size);
    } else if section.starts_with(".bss") || section.starts_with("COMMON") {
        entry.bss_bytes = entry.bss_bytes.saturating_add(size);
    }
    entry.total_bytes = entry.total_bytes.saturating_add(size);
}

/// ABI, endianness, float ABI, and DWARF debug coverage report.
#[derive(Debug, Clone, Serialize)]
pub struct AbiReport {
    /// ELF machine name.
    pub machine: String,
    /// `ELF32` or `ELF64`.
    pub bits: u8,
    /// `little` or `big`.
    pub endian: &'static str,
    /// Raw `e_flags`.
    pub e_flags: u32,
    /// Human-readable ISA / float-ABI summary.
    pub abi_notes: Vec<String>,
    /// True when `.symtab` has zero non-dynamic symbols (stripped).
    pub stripped: bool,
    /// DWARF debug section names present (`.debug_info`, `.debug_line`, ...).
    pub dwarf_sections: Vec<String>,
    /// Dynamic linker path (`PT_INTERP`), if dynamically linked.
    pub interp: Option<String>,
}

/// Decode ABI flags and DWARF/debug status from an [`Elf`].
pub fn inspect_abi(elf: &Elf) -> AbiReport {
    let mut abi_notes = Vec::new();
    match elf.machine_id {
        40 => {
            // ARM ELF e_flags
            let eabi = (elf.flags >> 24) & 0xff;
            if eabi != 0 {
                abi_notes.push(format!("ARM EABI v{eabi}"));
            }
            if elf.flags & 0x0000_0400 != 0 {
                abi_notes.push("hard-float ABI".into());
            } else if elf.flags & 0x0000_0200 != 0 {
                abi_notes.push("soft-float ABI".into());
            }
        }
        243 => {
            // RISC-V ELF e_flags
            if elf.flags & 0x1 != 0 {
                abi_notes.push("RVC compressed instructions".into());
            }
            match (elf.flags >> 1) & 0x3 {
                0 => abi_notes.push("soft-float ABI".into()),
                1 => abi_notes.push("single-float ABI (F)".into()),
                2 => abi_notes.push("double-float ABI (D)".into()),
                3 => abi_notes.push("quad-float ABI (Q)".into()),
                _ => {}
            }
            if elf.flags & 0x10 != 0 {
                abi_notes.push("RV32E embedded ABI".into());
            }
        }
        62 => abi_notes.push("System V AMD64 ABI".into()),
        183 => abi_notes.push("AAPCS64".into()),
        _ => {}
    }
    let stripped = !elf.symbols.iter().any(|s| !s.dynamic && s.section != 0);
    AbiReport {
        machine: elf.machine.clone(),
        bits: elf.class,
        endian: if elf.little { "little" } else { "big" },
        e_flags: elf.flags,
        abi_notes,
        stripped,
        dwarf_sections: elf.dwarf_sections.clone(),
        interp: elf.interp.clone(),
    }
}

/// One changed item (section or symbol) between two ELF binaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeltaEntry {
    /// Section or symbol name.
    pub name: String,
    /// Size in the baseline binary (`0` if added).
    pub before: u64,
    /// Size in the new binary (`0` if removed).
    pub after: u64,
    /// Signed difference (`after - before`).
    pub delta: i64,
}

/// Section, symbol, memory, and ABI comparison between two ELF binaries.
#[derive(Debug, Clone, Serialize)]
pub struct BinaryDiff {
    /// Change in Flash bytes.
    pub flash_delta: i64,
    /// Change in RAM bytes.
    pub ram_delta: i64,
    /// Flash before/after.
    pub flash: (u64, u64),
    /// RAM before/after.
    pub ram: (u64, u64),
    /// True when class, endianness, machine_id, and e_flags match.
    pub abi_compatible: bool,
    /// Reason when `abi_compatible` is false.
    pub abi_mismatch: Option<String>,
    /// Changed sections sorted by `|delta|` descending.
    pub sections: Vec<DeltaEntry>,
    /// Changed sized symbols sorted by `|delta|` descending.
    pub symbols: Vec<DeltaEntry>,
}

/// Compare two [`Elf`] images across Flash/RAM, sections, symbols, and ABI compatibility.
pub fn diff_elf(before: &Elf, after: &Elf) -> BinaryDiff {
    let mb = analyze_memory(before, MemoryLimits::default(), 0);
    let ma = analyze_memory(after, MemoryLimits::default(), 0);
    let flash_delta = ma.flash_bytes as i64 - mb.flash_bytes as i64;
    let ram_delta = ma.ram_bytes as i64 - mb.ram_bytes as i64;

    let mut mismatches = Vec::new();
    if before.class != after.class {
        mismatches.push(format!("class ELF{} != ELF{}", before.class, after.class));
    }
    if before.little != after.little {
        mismatches.push("endianness mismatch".into());
    }
    if before.machine_id != after.machine_id {
        mismatches.push(format!("machine {} != {}", before.machine, after.machine));
    }
    if before.flags != after.flags {
        mismatches.push(format!(
            "e_flags 0x{:x} != 0x{:x}",
            before.flags, after.flags
        ));
    }

    let delta_map = |a: BTreeMap<String, u64>, b: BTreeMap<String, u64>| -> Vec<DeltaEntry> {
        let mut names = BTreeMap::new();
        for (k, v) in a {
            names.entry(k).or_insert((0u64, 0u64)).0 = v;
        }
        for (k, v) in b {
            names.entry(k).or_insert((0u64, 0u64)).1 = v;
        }
        let mut out: Vec<DeltaEntry> = names
            .into_iter()
            .filter_map(|(name, (bef, aft))| {
                if bef == aft {
                    None
                } else {
                    Some(DeltaEntry {
                        name,
                        before: bef,
                        after: aft,
                        delta: aft as i64 - bef as i64,
                    })
                }
            })
            .collect();
        out.sort_by(|x, y| {
            y.delta
                .abs()
                .cmp(&x.delta.abs())
                .then_with(|| x.name.cmp(&y.name))
        });
        out
    };

    let sec_a = before
        .sections
        .iter()
        .filter(|s| s.flags.contains('A') && !s.name.is_empty())
        .map(|s| (s.name.clone(), s.size))
        .collect();
    let sec_b = after
        .sections
        .iter()
        .filter(|s| s.flags.contains('A') && !s.name.is_empty())
        .map(|s| (s.name.clone(), s.size))
        .collect();

    let sym_map = |e: &Elf| -> BTreeMap<String, u64> {
        let mut m = BTreeMap::new();
        for s in &e.symbols {
            if s.section != 0 && s.size > 0 && !s.name.is_empty() {
                *m.entry(s.name.clone()).or_insert(0) += s.size;
            }
        }
        m
    };

    BinaryDiff {
        flash_delta,
        ram_delta,
        flash: (mb.flash_bytes, ma.flash_bytes),
        ram: (mb.ram_bytes, ma.ram_bytes),
        abi_compatible: mismatches.is_empty(),
        abi_mismatch: (!mismatches.is_empty()).then(|| mismatches.join("; ")),
        sections: delta_map(sec_a, sec_b),
        symbols: delta_map(sym_map(before), sym_map(after)),
    }
}

/// Vector-table check results for bare-metal firmware ELF images.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VectorTableCheck {
    /// Section name inspected (`.isr_vector` or `.vector_table`).
    pub section: String,
    /// Section virtual address.
    pub addr: u64,
    /// First word of the vector table (initial stack pointer on Cortex-M).
    pub initial_sp: u32,
    /// Second word of the vector table (reset vector address).
    pub reset_vector: u32,
    /// True when `initial_sp` is non-zero and 8-byte aligned (AAPCS requirement).
    pub sp_aligned_8: bool,
    /// True when `reset_vector` has Thumb bit 0 set (`reset_vector & 1 == 1`).
    pub reset_is_thumb: bool,
}

/// Structural firmware validation report combining entry point, vector table, and memory bounds.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FirmwareValidation {
    /// True when zero validation errors were reported.
    pub valid: bool,
    /// ELF entry point address (`e_entry`).
    pub entry: u64,
    /// Decoded vector table metadata when `.isr_vector` or `.vector_table` exists.
    pub vector_table: Option<VectorTableCheck>,
    /// Blocking defects discovered.
    pub errors: Vec<String>,
    /// Non-blocking advisories.
    pub warnings: Vec<String>,
}

/// Validate a parsed firmware ELF image against vector-table, entry-point, and memory-limit rules.
pub fn validate_firmware(
    elf: &Elf,
    raw_bytes: &[u8],
    limits: Option<&MemoryLimits>,
) -> FirmwareValidation {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut vector_table = None;

    if elf.entry == 0 {
        errors.push("ELF entry point (e_entry) is 0x0".into());
    }

    if let Some(vec_sec) = elf
        .sections
        .iter()
        .find(|s| s.name == ".isr_vector" || s.name == ".vector_table")
    {
        if vec_sec.size < 8 {
            errors.push(format!(
                "Vector table '{}' is smaller than 8 bytes ({} B)",
                vec_sec.name, vec_sec.size
            ));
        } else if let (Some(off), Some(end)) = (
            usize::try_from(vec_sec.offset).ok(),
            usize::try_from(vec_sec.offset.saturating_add(8)).ok(),
        ) {
            if let Some(slice) = raw_bytes.get(off..end) {
                let read_u32 = |b: &[u8]| {
                    let arr: [u8; 4] = [b[0], b[1], b[2], b[3]];
                    if elf.little {
                        u32::from_le_bytes(arr)
                    } else {
                        u32::from_be_bytes(arr)
                    }
                };
                let initial_sp = read_u32(&slice[0..4]);
                let reset_vector = read_u32(&slice[4..8]);
                let sp_aligned_8 = initial_sp != 0 && initial_sp % 8 == 0;
                let reset_is_thumb = reset_vector != 0 && (reset_vector & 1 == 1);

                if initial_sp == 0 {
                    errors.push("Vector table initial SP is 0x0".into());
                } else if !sp_aligned_8 {
                    errors.push(format!(
                        "Vector table initial SP 0x{initial_sp:08x} is not 8-byte aligned"
                    ));
                }
                if elf.machine_id == 40 {
                    if reset_vector == 0 {
                        errors.push("Cortex-M reset vector is 0x0".into());
                    } else if !reset_is_thumb {
                        errors.push(format!(
                            "Cortex-M reset vector 0x{reset_vector:08x} lacks Thumb bit (bit 0 must be 1)"
                        ));
                    }
                    if elf.entry != 0 && (elf.entry & 1 == 0) {
                        errors.push(format!(
                            "ARM Cortex-M entry point 0x{:x} lacks Thumb bit (bit 0 must be 1)",
                            elf.entry
                        ));
                    }
                }
                vector_table = Some(VectorTableCheck {
                    section: vec_sec.name.clone(),
                    addr: vec_sec.addr,
                    initial_sp,
                    reset_vector,
                    sp_aligned_8,
                    reset_is_thumb,
                });
            } else {
                warnings.push(format!(
                    "Vector table '{}' offset 0x{:x} lies outside file bounds",
                    vec_sec.name, vec_sec.offset
                ));
            }
        }
    }

    if let Some(lim) = limits {
        let rep = analyze_memory(elf, lim.clone(), 0);
        if let Some(flash_cap) = lim.flash_bytes {
            if rep.flash_bytes > flash_cap {
                errors.push(format!(
                    "Flash overflow: {} B used > {} B limit ({})",
                    rep.flash_bytes, flash_cap, lim.source
                ));
            }
        }
        if let Some(ram_cap) = lim.ram_bytes {
            if rep.ram_bytes > ram_cap {
                errors.push(format!(
                    "RAM overflow: {} B used > {} B limit ({})",
                    rep.ram_bytes, ram_cap, lim.source
                ));
            }
        }
    }

    if elf.sections.is_empty() {
        warnings.push("ELF contains no section headers".into());
    }

    FirmwareValidation {
        valid: errors.is_empty(),
        entry: elf.entry,
        vector_table,
        errors,
        warnings,
    }
}

/// Walk up to 4 ancestor directories from a binary path to locate the owning project root.
pub fn find_project_root_for_binary(binary_path: &Path) -> std::path::PathBuf {
    let start = if binary_path.is_dir() {
        binary_path
    } else {
        binary_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    };
    let mut cur = start;
    for _ in 0..=4 {
        if cur.join("embedide.toml").is_file()
            || cur.join("Cargo.toml").is_file()
            || cur.join("memory.x").is_file()
            || cur.join("src/startup.S").is_file()
            || cur.join("src/startup.s").is_file()
        {
            return cur.to_path_buf();
        }
        match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => cur = p,
            _ => break,
        }
    }
    start.to_path_buf()
}

/// Summary of startup / vector-table readiness in an embedded workspace.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StartupInfo {
    /// Files inspected (`startup.s`, `startup.S`, `src/main.rs`, ...).
    pub files: Vec<String>,
    /// True when a `Reset_Handler` or `_start` / reset vector was found.
    pub has_reset_handler: bool,
    /// True when a vector table section (`.isr_vector` / `.vector_table` / `g_pfnVectors`) was found.
    pub has_vector_table: bool,
    /// True when `.data` initialization or `.bss` zeroing symbols/loops appear.
    pub initializes_ram: bool,
}

/// Inspect startup assembly/Rust files under `root` without running external tools.
pub fn inspect_startup(root: &Path) -> StartupInfo {
    let mut out = StartupInfo::default();
    let candidates = [
        "src/startup.s",
        "src/startup.S",
        "startup.s",
        "startup.S",
        "src/main.rs",
    ];
    for rel in candidates {
        let p = root.join(rel);
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        if rel == "src/main.rs" && !text.contains(".vector_table") && !text.contains("Reset") {
            continue;
        }
        out.files.push(rel.to_string());
        if text.contains("Reset_Handler") || text.contains("_start") || text.contains("Reset()") {
            out.has_reset_handler = true;
        }
        if text.contains(".isr_vector")
            || text.contains(".vector_table")
            || text.contains("g_pfnVectors")
        {
            out.has_vector_table = true;
        }
        if text.contains("_sdata") || text.contains("_sbss") || text.contains("_estack") {
            out.initializes_ram = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::{Section, Segment, Symbol};

    fn sample_elf(text_size: u64, data_size: u64, bss_size: u64, e_flags: u32) -> Elf {
        Elf {
            class: 32,
            little: true,
            kind: "EXEC (executable)".into(),
            machine: "ARM".into(),
            machine_id: 40,
            flags: e_flags,
            osabi: 0,
            entry: 0x0800_0001,
            interp: None,
            segments: vec![Segment {
                kind: "LOAD".into(),
                offset: 0x100,
                vaddr: 0x0800_0000,
                paddr: 0x0800_0000,
                filesz: text_size + data_size,
                memsz: text_size + data_size,
                flags: "R-X".into(),
            }],
            sections: vec![
                Section {
                    name: String::new(),
                    kind: "NULL".into(),
                    flags: String::new(),
                    addr: 0,
                    offset: 0,
                    size: 0,
                },
                Section {
                    name: ".text".into(),
                    kind: "PROGBITS".into(),
                    flags: "AX".into(),
                    addr: 0x0800_0000,
                    offset: 0x100,
                    size: text_size,
                },
                Section {
                    name: ".rodata".into(),
                    kind: "PROGBITS".into(),
                    flags: "A".into(),
                    addr: 0x0800_1000,
                    offset: 0x1100,
                    size: 128,
                },
                Section {
                    name: ".data".into(),
                    kind: "PROGBITS".into(),
                    flags: "AW".into(),
                    addr: 0x2000_0000,
                    offset: 0x1200,
                    size: data_size,
                },
                Section {
                    name: ".bss".into(),
                    kind: "NOBITS".into(),
                    flags: "AW".into(),
                    addr: 0x2000_0100,
                    offset: 0x1300,
                    size: bss_size,
                },
                Section {
                    name: ".debug_info".into(),
                    kind: "PROGBITS".into(),
                    flags: String::new(),
                    addr: 0,
                    offset: 0x2000,
                    size: 512,
                },
            ],
            symbols: vec![Symbol {
                name: "pid_step".into(),
                value: 0x0800_0040,
                size: 256,
                kind: "FUNC".into(),
                bind: "GLOBAL".into(),
                section: 1,
                dynamic: false,
            }],
            relocations: Vec::new(),
            dwarf_sections: vec![".debug_info".into()],
            notes: Vec::new(),
        }
    }

    #[test]
    fn memory_report_and_overflow_checks_are_exact() {
        let e = sample_elf(4096, 512, 1024, 0x0500_0400);
        let rep = analyze_memory(
            &e,
            MemoryLimits {
                flash_bytes: Some(4096),
                ram_bytes: Some(8192),
                source: "board:demo".into(),
            },
            5,
        );
        // Flash = .text(4096) + .rodata(128) + .data LMA(512) = 4736
        assert_eq!(rep.flash_bytes, 4736);
        // RAM = .data(512) + .bss(1024) = 1536
        assert_eq!(rep.ram_bytes, 1536);
        assert_eq!(rep.text_bytes, 4096);
        assert_eq!(rep.rodata_bytes, 128);
        assert_eq!(rep.data_bytes, 512);
        assert_eq!(rep.bss_bytes, 1024);
        assert_eq!(rep.warnings.len(), 1);
        assert!(rep.warnings[0].contains("FLASH overflow"));
        assert_eq!(rep.top_symbols[0].name, "pid_step");
        assert!(render_bar(rep.ram_bytes, rep.limits.ram_bytes, 10).starts_with('['));

        let abi = inspect_abi(&e);
        assert!(!abi.stripped);
        assert!(abi.abi_notes.iter().any(|n| n.contains("hard-float")));
        assert!(abi.dwarf_sections.contains(&".debug_info".to_string()));
    }

    #[test]
    fn linker_script_map_and_binary_diff_work() {
        let ld = r#"
/* Board memory */
ENTRY(Reset_Handler)
MEMORY
{
    FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 256K
    RAM (xrw)   : ORIGIN = 0x20000000, LENGTH = 64K
}
_estack = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS
{
    .isr_vector : { KEEP(*(.isr_vector)) } > FLASH
    .text : { *(.text*) } > FLASH
}
"#;
        let info = parse_linker_script(ld);
        assert_eq!(info.entry.as_deref(), Some("Reset_Handler"));
        assert_eq!(info.regions.len(), 2);
        assert_eq!(info.regions[0].length, 256 * 1024);
        assert_eq!(info.regions[1].length, 64 * 1024);
        assert!(info.defines_stack && info.has_vectors);
        let lim = limits_from_linker_script(&info, "linker.ld");
        assert_eq!(lim.flash_bytes, Some(256 * 1024));
        assert_eq!(lim.ram_bytes, Some(64 * 1024));

        let map = r#"
Memory Configuration

Name             Origin             Length             Attributes
FLASH            0x08000000         0x00040000         xr
RAM              0x20000000         0x00010000         xrw

Linker script and memory map
 .text.main      0x08000100         0x120 build/main.o
 .rodata.banner  0x08000220          0x20 build/main.o
 .bss.rx_buf     0x20000000         0x400 build/uart.o
"#;
        let parsed_map = parse_linker_map(map);
        assert_eq!(parsed_map.regions.len(), 2);
        assert_eq!(parsed_map.objects.len(), 2);
        assert_eq!(parsed_map.objects[0].object, "build/uart.o");
        assert_eq!(parsed_map.objects[0].bss_bytes, 0x400);

        let a = sample_elf(4096, 512, 1024, 0x0500_0400);
        let b = sample_elf(4608, 512, 1024, 0x0500_0200);
        let diff = diff_elf(&a, &b);
        assert_eq!(diff.flash_delta, 512);
        assert_eq!(diff.ram_delta, 0);
        assert!(!diff.abi_compatible);
    }
}
