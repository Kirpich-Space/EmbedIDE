//! `embed binary …` — Binary Intelligence Engine CLI commands.

use crate::{fail, CliResult, Out};
use clap::Subcommand;
use embedide_core::{
    binintel::{
        analyze_memory, diff_elf, find_project_root_for_binary, inspect_abi, inspect_startup,
        limits_from_linker_script, parse_linker_map, parse_linker_script, render_bar,
        validate_firmware, MemoryLimits,
    },
    disasm, elf,
};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum BinaryCmd {
    /// Inspect an ELF image: header, segments, sections, relocations, DWARF, ABI and startup.
    Inspect {
        file: PathBuf,
        /// Decode ABI flags, float-ABI and DWARF debug section status.
        #[arg(long)]
        abi: bool,
        /// Inspect vector/startup assembly next to the project directory.
        #[arg(long)]
        startup: bool,
        /// Validate entry point, Cortex-M vector table (SP alignment, Thumb bit), and memory limits.
        #[arg(long)]
        validate: bool,
        /// Optional linker script used for memory-limit validation.
        #[arg(long)]
        ld: Option<PathBuf>,
    },
    /// Analyze Flash and RAM footprint against a linker script or explicit memory limits.
    Size {
        file: PathBuf,
        /// Linker script (.ld / memory.x) defining FLASH and RAM regions.
        #[arg(long)]
        ld: Option<PathBuf>,
        /// Explicit Flash capacity in KiB (overrides linker script / board metadata).
        #[arg(long)]
        flash_kb: Option<u64>,
        /// Explicit RAM capacity in KiB (overrides linker script / board metadata).
        #[arg(long)]
        ram_kb: Option<u64>,
        /// Maximum number of largest symbols to list.
        #[arg(long, default_value_t = 10)]
        top: usize,
    },
    /// Compare two ELF images (Flash/RAM deltas, sections, symbols, ABI compatibility).
    Diff { old: PathBuf, new: PathBuf },
    /// Disassemble executable instructions using the built-in decoder or objdump.
    Disasm {
        file: PathBuf,
        /// Filter output around a matching symbol label.
        #[arg(long)]
        symbol: Option<String>,
        /// Maximum instruction lines to print.
        #[arg(long, default_value_t = 64)]
        limit: usize,
    },
    /// Parse a GNU ld .map file into per-object/archive footprint contributions.
    Map {
        file: PathBuf,
        /// Maximum object rows to show in text output.
        #[arg(long, default_value_t = 15)]
        top: usize,
    },
    /// Parse MEMORY regions and SECTIONS from a GNU linker script (.ld / memory.x).
    Ld { file: PathBuf },
}

pub fn run(cmd: BinaryCmd, out: &Out) -> CliResult<Value> {
    match cmd {
        BinaryCmd::Inspect {
            file,
            abi,
            startup,
            validate,
            ld,
        } => {
            let parsed = elf::read(&file).map_err(|e| fail(e.0))?;
            let raw_bytes = match std::fs::metadata(&file).ok().map(|m| m.len()) {
                Some(len) if len <= 64 * 1024 * 1024 => std::fs::read(&file).ok(),
                _ => None,
            };
            let dwarf = raw_bytes.as_deref().map(|b| elf::inspect_dwarf(&parsed, b));
            let abi_report = abi.then(|| inspect_abi(&parsed));
            let project_root = find_project_root_for_binary(&file);
            let startup_info = startup.then(|| inspect_startup(&project_root));
            let validation = if validate {
                let limits = ld
                    .as_ref()
                    .and_then(|p| {
                        let t = std::fs::read_to_string(p).ok()?;
                        Some(limits_from_linker_script(
                            &parse_linker_script(&t),
                            &p.display().to_string(),
                        ))
                    })
                    .or_else(|| {
                        for name in ["linker.ld", "memory.x"] {
                            let cand = project_root.join(name);
                            if let Ok(t) = std::fs::read_to_string(&cand) {
                                return Some(limits_from_linker_script(
                                    &parse_linker_script(&t),
                                    name,
                                ));
                            }
                        }
                        None
                    });
                Some(validate_firmware(
                    &parsed,
                    raw_bytes.as_deref().unwrap_or(&[]),
                    limits.as_ref(),
                ))
            } else {
                None
            };

            out.line(&format!(
                "{}: ELF{} {} {} ({}), entry=0x{:x}, sections={}, segments={}, symbols={}, relocs={}, dwarf=[{}]",
                file.display(),
                parsed.class,
                parsed.machine,
                parsed.kind,
                if parsed.little { "LE" } else { "BE" },
                parsed.entry,
                parsed.sections.len(),
                parsed.segments.len(),
                parsed.symbols.len(),
                parsed.relocations.len(),
                parsed.dwarf_sections.join(", ")
            ));
            if let Some(a) = &abi_report {
                out.line(&format!(
                    "  ABI: e_flags=0x{:x}, stripped={}, notes=[{}]{}",
                    a.e_flags,
                    a.stripped,
                    a.abi_notes.join(", "),
                    a.interp
                        .as_deref()
                        .map(|i| format!(", interp={i}"))
                        .unwrap_or_default()
                ));
            }
            if let Some(s) = &startup_info {
                out.line(&format!(
                    "  Startup: files={:?}, reset_handler={}, vector_table={}, init_ram={}",
                    s.files, s.has_reset_handler, s.has_vector_table, s.initializes_ram
                ));
            }
            if let Some(v) = &validation {
                out.line(&format!(
                    "  Validation: valid={}, entry=0x{:x}, errors={}, warnings={}",
                    v.valid,
                    v.entry,
                    v.errors.len(),
                    v.warnings.len()
                ));
            }

            Ok(json!({
                "file": file,
                "elf": parsed,
                "abi": abi_report,
                "dwarf": dwarf,
                "startup": startup_info,
                "validation": validation,
            }))
        }
        BinaryCmd::Size {
            file,
            ld,
            flash_kb,
            ram_kb,
            top,
        } => {
            let parsed = elf::read(&file).map_err(|e| fail(e.0))?;
            let mut limits = if let Some(ld_path) = &ld {
                let text = std::fs::read_to_string(ld_path)
                    .map_err(|e| fail(format!("Cannot read {}: {e}", ld_path.display())))?;
                let info = parse_linker_script(&text);
                limits_from_linker_script(&info, &ld_path.display().to_string())
            } else {
                MemoryLimits::default()
            };
            if let Some(fk) = flash_kb {
                limits.flash_bytes = Some(fk.saturating_mul(1024));
                limits.source = "cli:--flash-kb".into();
            }
            if let Some(rk) = ram_kb {
                limits.ram_bytes = Some(rk.saturating_mul(1024));
                if limits.source.is_empty() {
                    limits.source = "cli:--ram-kb".into();
                }
            }
            let report = analyze_memory(&parsed, limits, top);
            let flash_bar = render_bar(report.flash_bytes, report.limits.flash_bytes, 24);
            let ram_bar = render_bar(report.ram_bytes, report.limits.ram_bytes, 24);
            out.line(&format!(
                "Flash: {:>8} B {}  (.text={} .rodata={} .data={})",
                report.flash_bytes,
                flash_bar,
                report.text_bytes,
                report.rodata_bytes,
                report.data_bytes
            ));
            out.line(&format!(
                "RAM:   {:>8} B {}  (.data={} .bss={})",
                report.ram_bytes, ram_bar, report.data_bytes, report.bss_bytes
            ));
            for w in &report.warnings {
                out.line(&format!("  warning: {w}"));
            }
            for sym in &report.top_symbols {
                out.line(&format!(
                    "  {:>7} B  {:<12} {}",
                    sym.size, sym.section, sym.name
                ));
            }
            Ok(json!(report))
        }
        BinaryCmd::Diff { old, new } => {
            let a = elf::read(&old).map_err(|e| fail(e.0))?;
            let b = elf::read(&new).map_err(|e| fail(e.0))?;
            let diff = diff_elf(&a, &b);
            out.line(&format!(
                "Diff {} -> {}: Flash {:+} B ({} -> {}), RAM {:+} B ({} -> {}), abi_compatible={}",
                old.display(),
                new.display(),
                diff.flash_delta,
                diff.flash.0,
                diff.flash.1,
                diff.ram_delta,
                diff.ram.0,
                diff.ram.1,
                diff.abi_compatible
            ));
            for sec in diff.sections.iter().take(12) {
                out.line(&format!(
                    "  section {:<18} {:>7} -> {:>7} ({:+})",
                    sec.name, sec.before, sec.after, sec.delta
                ));
            }
            for sym in diff.symbols.iter().take(12) {
                out.line(&format!(
                    "  symbol  {:<28} {:>7} -> {:>7} ({:+})",
                    sym.name, sym.before, sym.after, sym.delta
                ));
            }
            Ok(json!(diff))
        }
        BinaryCmd::Disasm {
            file,
            symbol,
            limit,
        } => {
            let parsed = elf::read(&file).map_err(|e| fail(e.0))?;
            let listing = if disasm::supports_builtin(&parsed) {
                disasm::disassemble_builtin(&parsed, &file, true).map_err(|e| fail(e.0))?
            } else {
                let (prog, args) =
                    disasm::command(&parsed, &file, false, None, None).map_err(|e| fail(e.0))?;
                disasm::disassemble(&prog, &args).map_err(|e| fail(e.0))?
            };

            let filtered: Vec<&disasm::Line> = if let Some(sym) = &symbol {
                let mut active = false;
                let mut out_lines = Vec::new();
                for line in &listing.lines {
                    if line.kind == disasm::Kind::Symbol {
                        active = line.text.contains(sym.as_str());
                    }
                    if active {
                        out_lines.push(line);
                        if out_lines.len() >= limit {
                            break;
                        }
                    }
                }
                out_lines
            } else {
                listing.lines.iter().take(limit).collect()
            };

            out.line(&format!(
                "Disassembly ({}, tool={}): {} shown / {} total",
                file.display(),
                listing.tool,
                filtered.len(),
                listing.lines.len()
            ));
            for line in &filtered {
                let addr = line.addr.map(|a| format!("{a:08x}: ")).unwrap_or_default();
                out.line(&format!("  {addr}{:<18} {}", line.bytes, line.text));
            }

            let rows: Vec<Value> = filtered
                .into_iter()
                .map(|l| json!({"addr": l.addr, "bytes": l.bytes, "text": l.text}))
                .collect();
            Ok(json!({
                "file": file,
                "tool": listing.tool,
                "total_lines": listing.lines.len(),
                "lines": rows,
            }))
        }
        BinaryCmd::Map { file, top } => {
            let text = std::fs::read_to_string(&file)
                .map_err(|e| fail(format!("Cannot read {}: {e}", file.display())))?;
            let info = parse_linker_map(&text);
            out.line(&format!(
                "Linker map {}: {} objects",
                file.display(),
                info.objects.len()
            ));
            for obj in info.objects.iter().take(top) {
                out.line(&format!(
                    "  {:>8} B  (.text={} .rodata={} .data={} .bss={})  {}",
                    obj.total_bytes,
                    obj.text_bytes,
                    obj.rodata_bytes,
                    obj.data_bytes,
                    obj.bss_bytes,
                    obj.object
                ));
            }
            Ok(json!(info))
        }
        BinaryCmd::Ld { file } => {
            let text = std::fs::read_to_string(&file)
                .map_err(|e| fail(format!("Cannot read {}: {e}", file.display())))?;
            let info = parse_linker_script(&text);
            let limits = limits_from_linker_script(&info, &file.display().to_string());
            out.line(&format!(
                "Linker script {}: {} regions, entry={:?}, stack={}",
                file.display(),
                info.regions.len(),
                info.entry,
                info.defines_stack
            ));
            for r in &info.regions {
                out.line(&format!(
                    "  {:<10} ({}) ORIGIN=0x{:x} LENGTH={} B",
                    r.name, r.attrs, r.origin, r.length
                ));
            }
            Ok(json!({"script": info, "limits": limits}))
        }
    }
}
