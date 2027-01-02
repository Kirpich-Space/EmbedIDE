//! Embedded & Engineering Intelligence subcommands:
//! `embed svd …`, `embed index …`, `embed task …`, `embed debug …`, `embed context`.

use crate::{fail, CliResult, Out};
use clap::Subcommand;
use embedide_ai::context::{format_evidence_block, EngineeringEvidence};
use embedide_build::{
    registry,
    tasks::{run_task, TaskRunOptions},
    Cancel, Event,
};
use embedide_core::{
    binintel::{
        analyze_memory, inspect_abi, limits_from_linker_script, parse_linker_map,
        parse_linker_script, validate_firmware,
    },
    config::NativeConfig,
    debug::{run_scripted_local, DebugCommand},
    elf, hardware,
    index::ProjectIndex,
    svd::SvdDevice,
    toolchains,
};
use embedide_workspace::{templates::all_boards, Manifest, UserConfig};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Subcommand)]
pub enum SerialCmd {
    /// Enumerate host serial ports and recognized USB debug probes (read-only).
    Ports,
}

pub fn run_serial_cmd(cmd: SerialCmd, out: &Out) -> CliResult<Value> {
    match cmd {
        SerialCmd::Ports => {
            let ports = hardware::serial_port_entries().map_err(|e| fail(e.0))?;
            if ports.is_empty() {
                out.line("No serial ports detected.");
            } else {
                for p in &ports {
                    let probe = p.probe_hint.map(|h| format!(" [{h}]")).unwrap_or_default();
                    let ids = match (p.vid, p.pid) {
                        (Some(v), Some(pid)) => format!(" vid=0x{v:04x} pid=0x{pid:04x}"),
                        _ => String::new(),
                    };
                    out.line(&format!("{} ({}){ids}{probe}", p.name, p.kind));
                }
            }
            Ok(json!({
                "count": ports.len(),
                "ports": ports,
            }))
        }
    }
}

/// Optional artifact inputs for [`context_cmd`] (`schema: 2`).
#[derive(Debug, Default)]
pub struct ContextOptions {
    /// Optional ELF firmware artifact to analyze and validate.
    pub elf: Option<PathBuf>,
    /// Optional CMSIS-SVD file for peripheral metadata.
    pub svd: Option<PathBuf>,
    /// Optional GNU ld `.map` file for per-object footprint breakdown.
    pub map: Option<PathBuf>,
    /// Optional linker script (`.ld` / `memory.x`) for Flash/RAM limits.
    pub ld: Option<PathBuf>,
    /// Include sample symbols extracted from the project index.
    pub include_symbols: bool,
}

#[derive(Subcommand)]
pub enum SvdCmd {
    /// Inspect CMSIS-SVD peripherals, lookup an address, or decode a register value.
    Inspect {
        file: PathBuf,
        /// Filter by peripheral name (case-insensitive).
        #[arg(long)]
        peripheral: Option<String>,
        /// Search register by `PERIPH.REG` or substring.
        #[arg(long)]
        register: Option<String>,
        /// Physical address (hex `0x...` or decimal) to resolve in the SVD map.
        #[arg(long)]
        addr: Option<String>,
        /// Raw register value (hex `0x...` or decimal) to decode into named bit fields.
        #[arg(long)]
        value: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum IndexCmd {
    /// Build or incrementally refresh `.embedide/index.json`.
    Build {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Compute transitive dependents and impacted tests for a modified file.
    Impact {
        /// Project-relative file path (e.g. `include/board.h`).
        file: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Search symbols recorded in the project index.
    Symbols {
        query: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Subcommand)]
pub enum TaskCmd {
    /// List `[tasks.*]` workflows declared in `embedide.toml`.
    List {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Run a `[tasks.*]` workflow with dependency resolution.
    Run {
        name: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value = "debug")]
        profile: String,
        /// Required when the target task (or any dependency) sets `hardware = true`.
        #[arg(long)]
        confirm_hardware: bool,
        /// Resolve order and commands without running processes.
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u16).range(1..))]
        jobs: u16,
    },
}

#[derive(Subcommand)]
pub enum DebugCmd {
    /// Run a scripted non-interactive GDB/MI inspection against a local ELF executable.
    Run {
        elf: PathBuf,
        #[arg(long, default_value = "gdb")]
        gdb: String,
        /// Breakpoint locations (`file:line` or symbol name; repeatable).
        #[arg(long = "break")]
        breakpoints: Vec<String>,
        /// Expressions to evaluate while halted (repeatable).
        #[arg(long)]
        expr: Vec<String>,
        /// Read target memory bytes: `0xADDR` or `0xADDR:LEN`.
        #[arg(long)]
        mem: Option<String>,
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
}

fn parse_u64_flex(raw: &str) -> CliResult<u64> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|e| fail(format!("Invalid hex '{raw}': {e}")))
    } else if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        u64::from_str_radix(bin, 2).map_err(|e| fail(format!("Invalid binary '{raw}': {e}")))
    } else {
        s.parse::<u64>()
            .map_err(|e| fail(format!("Invalid integer '{raw}': {e}")))
    }
}

pub fn run_svd(cmd: SvdCmd, out: &Out) -> CliResult<Value> {
    match cmd {
        SvdCmd::Inspect {
            file,
            peripheral,
            register,
            addr,
            value,
        } => {
            let dev = SvdDevice::from_file(&file).map_err(|e| fail(e.0))?;
            let raw_val = match value {
                Some(ref v) => Some(parse_u64_flex(v)?),
                None => None,
            };

            if let Some(addr_str) = addr {
                let target_addr = parse_u64_flex(&addr_str)?;
                let hit = dev.lookup_address(target_addr).ok_or_else(|| {
                    fail(format!(
                        "No register mapped at 0x{target_addr:x} in {}",
                        dev.name
                    ))
                })?;
                let decoded = raw_val.map(|v| {
                    let reg = dev
                        .find_peripheral(&hit.peripheral)
                        .and_then(|p| p.registers.iter().find(|r| r.name == hit.register))
                        .expect("matched register exists");
                    reg.decode(v)
                });
                out.line(&format!(
                    "{}.{}: addr=0x{:x} (offset=0x{:x}, {}b, access={:?}, reset={:?})",
                    hit.peripheral,
                    hit.register,
                    hit.absolute_address,
                    hit.offset,
                    hit.size,
                    hit.access,
                    hit.reset_value
                ));
                if let Some(ref fields) = decoded {
                    for f in fields {
                        out.line(&format!(
                            "  [{:>2}:{:>2}] {:<16} = 0x{:x} ({})",
                            f.bit_offset + f.bit_width.saturating_sub(1),
                            f.bit_offset,
                            f.name,
                            f.value,
                            f.value
                        ));
                    }
                }
                return Ok(json!({
                    "device": dev.name,
                    "address": target_addr,
                    "match": hit,
                    "decoded": decoded,
                }));
            }

            if let Some(reg_q) = register {
                let matches = dev.find_register(&reg_q);
                out.line(&format!(
                    "SVD {}: {} register matches for '{}'",
                    dev.name,
                    matches.len(),
                    reg_q
                ));
                let mut decoded_first = None;
                for (i, m) in matches.iter().enumerate() {
                    out.line(&format!(
                        "  {}.{:<16} @ 0x{:08x} ({}b)",
                        m.peripheral, m.register, m.absolute_address, m.size
                    ));
                    if i == 0 {
                        if let Some(v) = raw_val {
                            if let Some(r) = dev
                                .find_peripheral(&m.peripheral)
                                .and_then(|p| p.registers.iter().find(|r| r.name == m.register))
                            {
                                let df = r.decode(v);
                                for f in &df {
                                    out.line(&format!("    {} = 0x{:x}", f.name, f.value));
                                }
                                decoded_first = Some(df);
                            }
                        }
                    }
                }
                return Ok(json!({
                    "device": dev.name,
                    "matches": matches,
                    "decoded": decoded_first,
                }));
            }

            if let Some(pname) = peripheral {
                let p = dev
                    .find_peripheral(&pname)
                    .ok_or_else(|| fail(format!("Unknown peripheral '{pname}' in {}", dev.name)))?;
                out.line(&format!(
                    "{} @ 0x{:08x} ({} registers)",
                    p.name,
                    p.base_address,
                    p.registers.len()
                ));
                for r in &p.registers {
                    out.line(&format!(
                        "  +0x{:03x} {:<18} {}b",
                        r.address_offset, r.name, r.size
                    ));
                }
                return Ok(json!({"device": dev.name, "peripheral": p}));
            }

            out.line(&format!(
                "SVD {} (width={}b, peripherals={})",
                dev.name,
                dev.width,
                dev.peripherals.len()
            ));
            for p in &dev.peripherals {
                out.line(&format!(
                    "  {:<14} @ 0x{:08x} ({} regs)",
                    p.name,
                    p.base_address,
                    p.registers.len()
                ));
            }
            Ok(json!({
                "device": dev.name,
                "version": dev.version,
                "width": dev.width,
                "peripherals": dev.peripherals,
            }))
        }
    }
}

pub fn run_index(cmd: IndexCmd, out: &Out) -> CliResult<Value> {
    match cmd {
        IndexCmd::Build { path } => {
            let root = path
                .canonicalize()
                .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
            let mut idx = ProjectIndex::load_or_new(&root);
            let stats = idx.update(&root).map_err(|e| fail(e.0))?;
            idx.save(&root).map_err(|e| fail(e.0))?;
            out.line(&format!(
                "Index updated: scanned={}, reindexed={}, unchanged={}, removed={}, elapsed={}ms",
                stats.scanned, stats.reindexed, stats.unchanged, stats.removed, stats.elapsed_ms
            ));
            Ok(json!({"root": root, "stats": stats, "index_file": ProjectIndex::index_path(&root)}))
        }
        IndexCmd::Impact { file, path } => {
            let root = path
                .canonicalize()
                .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
            let mut idx = ProjectIndex::load_or_new(&root);
            let stats = idx.update(&root).map_err(|e| fail(e.0))?;
            idx.save(&root).map_err(|e| fail(e.0))?;
            let impact = idx.impact(std::slice::from_ref(&file));
            out.line(&format!(
                "Impact for '{}': {} direct, {} transitive, {} tests, requires_relink={}",
                file,
                impact.direct_dependents.len(),
                impact.transitive_dependents.len(),
                impact.impacted_tests.len(),
                impact.requires_relink
            ));
            for d in &impact.transitive_dependents {
                out.line(&format!("  -> {d}"));
            }
            Ok(json!({"impact": impact, "index_stats": stats}))
        }
        IndexCmd::Symbols { query, path, limit } => {
            let root = path
                .canonicalize()
                .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
            let mut idx = ProjectIndex::load_or_new(&root);
            if idx.files.is_empty() {
                idx.update(&root).map_err(|e| fail(e.0))?;
            }
            let hits = idx.find_symbols(&query, limit);
            out.line(&format!("{} symbols matching '{}'", hits.len(), query));
            for (file, sym) in &hits {
                out.line(&format!(
                    "  {}:{}: {} {}",
                    file, sym.line, sym.kind, sym.name
                ));
            }
            let rows: Vec<Value> = hits
                .into_iter()
                .map(|(file, sym)| json!({"file": file, "symbol": sym}))
                .collect();
            Ok(json!({"query": query, "matches": rows}))
        }
    }
}

pub fn run_task_cmd(cmd: TaskCmd, out: &Out) -> CliResult<(Value, u8)> {
    match cmd {
        TaskCmd::List { path } => {
            let root = path
                .canonicalize()
                .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
            let m = Manifest::load(&root)
                .map_err(|e| fail(e.0))?
                .ok_or_else(|| fail(format!("No embedide.toml in {}", root.display())))?;
            out.line(&format!("Tasks in {} ({}):", root.display(), m.tasks.len()));
            for (name, t) in &m.tasks {
                out.line(&format!(
                    "  {:<16} deps={:?} hardware={} {}",
                    name,
                    t.depends_on,
                    t.hardware,
                    t.description.as_deref().unwrap_or("")
                ));
            }
            Ok((json!({"root": root, "tasks": m.tasks}), 0))
        }
        TaskCmd::Run {
            name,
            path,
            profile,
            confirm_hardware,
            dry_run,
            jobs,
        } => {
            let root = path
                .canonicalize()
                .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
            let m = Manifest::load(&root)
                .map_err(|e| fail(e.0))?
                .ok_or_else(|| fail(format!("No embedide.toml in {}", root.display())))?;
            for name in m.ignored_env() {
                out.err(&format!("warning: {name} is ignored; set it in your shell"));
            }
            let user = UserConfig::load().unwrap_or_default();
            let cancel = Cancel::default();
            let report = run_task(
                &root,
                &m,
                &user,
                &name,
                &TaskRunOptions {
                    profile,
                    confirm_hardware,
                    dry_run,
                    jobs: jobs as usize,
                },
                &cancel,
                |ev| match ev {
                    Event::Command(c) => out.err(&format!("+ {c}")),
                    Event::Output(t, _) => out.err(t.trim_end()),
                },
            )
            .map_err(|e| fail(e.0))?;
            out.line(&format!(
                "Task '{}' order={:?} executed={} success={}",
                report.target_task, report.order, report.executed, report.success
            ));
            let code = if report.success { 0 } else { 1 };
            Ok((json!(report), code))
        }
    }
}

pub fn run_debug_cmd(cmd: DebugCmd, out: &Out) -> CliResult<Value> {
    match cmd {
        DebugCmd::Run {
            elf: elf_path,
            gdb,
            breakpoints,
            expr,
            mem,
            timeout,
        } => {
            let anchor = elf_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .canonicalize()
                .map_err(|e| fail(format!("Cannot locate ELF parent: {e}")))?;

            let mut cmds = Vec::new();
            if breakpoints.is_empty() {
                cmds.push(DebugCommand::BreakLocation("main".into()));
            } else {
                for bp in &breakpoints {
                    if let Some((f, line_str)) = bp.rsplit_once(':') {
                        if let Ok(line) = line_str.parse::<usize>() {
                            cmds.push(DebugCommand::Break(f.to_string(), line));
                            continue;
                        }
                    }
                    cmds.push(DebugCommand::BreakLocation(bp.clone()));
                }
            }
            cmds.push(DebugCommand::Run);
            cmds.push(DebugCommand::Variables);
            cmds.push(DebugCommand::Backtrace);
            cmds.push(DebugCommand::Threads);
            cmds.push(DebugCommand::Registers);
            for e in &expr {
                cmds.push(DebugCommand::Evaluate(e.clone()));
            }
            if let Some(ref m_spec) = mem {
                let (addr_s, len) = match m_spec.split_once(':') {
                    Some((a, l)) => (
                        a,
                        l.parse::<usize>()
                            .map_err(|e| fail(format!("Invalid memory length '{l}': {e}")))?,
                    ),
                    None => (m_spec.as_str(), 64),
                };
                let addr = parse_u64_flex(addr_s)?;
                cmds.push(DebugCommand::ReadMemory { addr, count: len });
            }
            cmds.push(DebugCommand::Continue);

            let records = run_scripted_local(
                &anchor,
                &gdb,
                &elf_path,
                cmds,
                Duration::from_secs(timeout.clamp(1, 120)),
            )
            .map_err(|e| fail(e.0))?;

            let vars = records.iter().find_map(|r| {
                (!r.data["variables"].is_null()).then(|| r.data["variables"].clone())
            });
            let stack = records
                .iter()
                .find_map(|r| (!r.data["stack"].is_null()).then(|| r.data["stack"].clone()));
            let threads = records
                .iter()
                .find_map(|r| (!r.data["threads"].is_null()).then(|| r.data["threads"].clone()));
            let registers = records.iter().find_map(|r| {
                (!r.data["register-values"].is_null()).then(|| r.data["register-values"].clone())
            });
            let memory = records
                .iter()
                .find_map(|r| (!r.data["memory"].is_null()).then(|| r.data["memory"].clone()));
            let evaluations: Vec<Value> = records
                .iter()
                .filter(|r| !r.data["value"].is_null())
                .map(|r| r.data["value"].clone())
                .collect();

            out.line(&format!(
                "GDB/MI {}: {} MI records captured (vars={}, stack={}, threads={})",
                elf_path.display(),
                records.len(),
                vars.is_some(),
                stack.is_some(),
                threads.is_some()
            ));

            Ok(json!({
                "elf": elf_path,
                "record_count": records.len(),
                "variables": vars,
                "stack": stack,
                "threads": threads,
                "registers": registers,
                "memory": memory,
                "evaluations": evaluations,
            }))
        }
    }
}

/// Assemble structured engineering evidence from workspace metadata, index, diagnostics, and ELF.
pub fn collect_evidence(
    root: &Path,
    elf_opt: Option<&Path>,
    include_index: bool,
    include_diagnostics: bool,
) -> EngineeringEvidence {
    let mut ev = EngineeringEvidence::default();
    let manifest = Manifest::load(root).ok().flatten();

    if let Some(m) = &manifest {
        if let Some(bid) = &m.target.board {
            if let Some(b) = all_boards().into_iter().find(|b| b.id == *bid) {
                ev.hardware_summary = Some(format!(
                    "board={} mcu={} cpu={} flash={}KiB@{} ram={}KiB@{} hardware_verified={}",
                    b.id,
                    b.name,
                    b.cpu,
                    b.flash_kb,
                    b.flash_origin,
                    b.ram_kb,
                    b.ram_origin,
                    b.hardware_verified
                ));
            } else {
                ev.hardware_summary = Some(format!("board={} hardware_verified=false", bid));
            }
        }
    }

    if include_index || include_diagnostics {
        let mut idx = ProjectIndex::load_or_new(root);
        if idx.files.is_empty() {
            let _ = idx.update(root);
        }
        if include_index {
            let total = idx.files.len();
            let linker_scripts: Vec<_> = idx
                .files
                .iter()
                .filter(|(p, _)| p.ends_with(".ld") || p.ends_with("memory.x"))
                .map(|(p, _)| p.as_str())
                .take(5)
                .collect();
            let svds: Vec<_> = idx
                .files
                .iter()
                .filter(|(p, _)| p.to_ascii_lowercase().ends_with(".svd"))
                .map(|(p, _)| p.as_str())
                .take(5)
                .collect();
            ev.index_summary = Some(format!(
                "indexed_files={} linker_scripts={:?} svd_files={:?}",
                total, linker_scripts, svds
            ));
        }
        if include_diagnostics {
            if let Some(last) = idx.diagnostics_history.last() {
                ev.diagnostics_summary = Some(format!(
                    "context={} errors={} warnings={} highlights={:?}",
                    last.context, last.errors, last.warnings, last.highlights
                ));
            } else {
                ev.diagnostics_summary =
                    Some("no recorded build diagnostics in .embedide/index.json".into());
            }
        }
    }

    if let Some(elf_path) = elf_opt {
        if let Ok(parsed) = elf::read(elf_path) {
            let limits = manifest
                .as_ref()
                .and_then(|m| m.build.linker_script.as_ref())
                .and_then(|ls| {
                    let t = std::fs::read_to_string(root.join(ls)).ok()?;
                    Some(limits_from_linker_script(&parse_linker_script(&t), ls))
                })
                .unwrap_or_default();
            let mem = analyze_memory(&parsed, limits, 5);
            let abi = inspect_abi(&parsed);
            ev.elf_summary = Some(format!(
                "file={} ELF{} {} entry=0x{:x} flash={}B ram={}B (.text={} .rodata={} .data={} .bss={}) stripped={} dwarf={:?} abi={:?}",
                elf_path.display(),
                parsed.class,
                parsed.machine,
                parsed.entry,
                mem.flash_bytes,
                mem.ram_bytes,
                mem.text_bytes,
                mem.rodata_bytes,
                mem.data_bytes,
                mem.bss_bytes,
                abi.stripped,
                abi.dwarf_sections,
                abi.abi_notes
            ));
        }
    }

    ev
}

/// `embed context [path] [--elf FILE] [--svd FILE] [--map FILE] [--ld FILE] [--include-symbols]`
/// — emits a versioned (`schema: 2`) JSON engineering snapshot for KAIC and external tools.
pub fn context_cmd(path: &Path, opts: &ContextOptions, out: &Out) -> CliResult<Value> {
    let root = path
        .canonicalize()
        .map_err(|e| fail(format!("Cannot open {}: {e}", path.display())))?;
    let user = UserConfig::load().unwrap_or_default();
    let manifest = Manifest::load(&root).map_err(|e| fail(e.0))?;
    let mut idx = ProjectIndex::load_or_new(&root);
    let idx_stats = idx.update(&root).map_err(|e| fail(e.0))?;
    let _ = idx.save(&root);

    let ev = collect_evidence(&root, opts.elf.as_deref(), true, true);
    let evidence_text = format_evidence_block(&ev, 8192);
    let tools = registry(&user, false);
    let inventory = toolchains();
    let present_tools: Vec<_> = inventory
        .iter()
        .filter_map(|t| t.path.as_ref().map(|p| json!({"name": t.name, "path": p})))
        .collect();

    // Roles breakdown & linked metadata files
    let mut roles_breakdown: BTreeMap<String, usize> = BTreeMap::new();
    let mut linker_scripts = Vec::new();
    let mut svd_files = Vec::new();
    for (p, f) in &idx.files {
        let rk = serde_json::to_value(f.role)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "other".into());
        *roles_breakdown.entry(rk).or_default() += 1;
        if p.ends_with(".ld") || p.ends_with("memory.x") {
            linker_scripts.push(p.clone());
        }
        if p.to_ascii_lowercase().ends_with(".svd") {
            svd_files.push(p.clone());
        }
    }
    let sample_symbols: Vec<Value> = if opts.include_symbols {
        idx.find_symbols("", 64)
            .into_iter()
            .map(|(file, sym)| json!({"file": file, "name": sym.name, "kind": sym.kind, "line": sym.line}))
            .collect()
    } else {
        Vec::new()
    };

    // Resolve memory limits from explicit --ld, manifest linker_script, or board metadata.
    let limits = opts
        .ld
        .as_ref()
        .and_then(|p| {
            let t = std::fs::read_to_string(p).ok()?;
            Some(limits_from_linker_script(
                &parse_linker_script(&t),
                &p.display().to_string(),
            ))
        })
        .or_else(|| {
            manifest
                .as_ref()
                .and_then(|m| m.build.linker_script.as_ref())
                .and_then(|ls| {
                    let t = std::fs::read_to_string(root.join(ls)).ok()?;
                    Some(limits_from_linker_script(&parse_linker_script(&t), ls))
                })
        })
        .unwrap_or_default();

    let (elf_analysis, mut memory_usage) = if let Some(elf_path) = opts.elf.as_deref() {
        match elf::read(elf_path) {
            Ok(parsed) => {
                let raw_bytes = match std::fs::metadata(elf_path).ok().map(|m| m.len()) {
                    Some(len) if len <= 64 * 1024 * 1024 => std::fs::read(elf_path).ok(),
                    _ => None,
                };
                let dwarf = raw_bytes.as_deref().map(|b| elf::inspect_dwarf(&parsed, b));
                let abi = inspect_abi(&parsed);
                let validation = validate_firmware(
                    &parsed,
                    raw_bytes.as_deref().unwrap_or(&[]),
                    (limits.flash_bytes.is_some() || limits.ram_bytes.is_some()).then_some(&limits),
                );
                let mem = analyze_memory(&parsed, limits.clone(), 10);
                (
                    Some(json!({
                        "file": elf_path,
                        "class": parsed.class,
                        "machine": parsed.machine,
                        "machine_id": parsed.machine_id,
                        "kind": parsed.kind,
                        "entry": parsed.entry,
                        "sections": parsed.sections.len(),
                        "segments": parsed.segments.len(),
                        "symbols": parsed.symbols.len(),
                        "relocations": parsed.relocations.len(),
                        "abi": abi,
                        "dwarf": dwarf,
                        "validation": validation,
                    })),
                    Some(json!({
                        "report": mem,
                        "linker_map": Value::Null,
                    })),
                )
            }
            Err(e) => (Some(json!({"file": elf_path, "error": e.0})), None),
        }
    } else {
        (None, None)
    };

    if let Some(map_path) = opts.map.as_deref() {
        if let Ok(text) = std::fs::read_to_string(map_path) {
            let map_info = parse_linker_map(&text);
            let slot = memory_usage.get_or_insert_with(|| json!({"report": Value::Null}));
            if let Some(obj) = slot.as_object_mut() {
                obj.insert("linker_map".into(), json!(map_info));
            }
        }
    }

    let svd_candidate = opts.svd.clone().or_else(|| {
        if svd_files.len() == 1 {
            Some(root.join(&svd_files[0]))
        } else {
            None
        }
    });
    let svd_metadata = svd_candidate.and_then(|p| {
        SvdDevice::from_file(&p).ok().map(|dev| {
            let periphs: Vec<Value> = dev
                .peripherals
                .iter()
                .map(|per| {
                    json!({
                        "name": per.name,
                        "base_address": per.base_address,
                        "size": per.size,
                        "register_count": per.registers.len(),
                    })
                })
                .collect();
            json!({
                "file": p,
                "device": dev.name,
                "version": dev.version,
                "width": dev.width,
                "peripheral_count": periphs.len(),
                "peripherals": periphs,
            })
        })
    });

    let dbg_cfg = NativeConfig::load(&root).ok().map(|c| c.debug);
    let debugger_state = dbg_cfg.as_ref().map(|d| {
        json!({
            "gdb": d.gdb,
            "mode": d.mode,
            "remote": d.remote,
            "elf": d.elf,
            "simulated": d.is_simulated(),
            "openocd_configured": d.openocd.is_some(),
            "qemu_configured": d.qemu.is_some(),
            "hardware_confirmation_required": true,
        })
    });

    let present_names = |names: &[&str]| -> Vec<String> {
        inventory
            .iter()
            .filter(|t| t.path.is_some() && names.contains(&t.name))
            .map(|t| t.name.to_string())
            .collect()
    };
    let compilers: Vec<String> = tools
        .iter()
        .filter(|t| t.problem.is_none())
        .map(|t| t.id.clone())
        .collect();
    let toolchain_capabilities = json!({
        "package_family": embedide_toolchains::package_family(),
        "rust_targets": embedide_toolchains::rustup_targets(),
        "compilers": compilers,
        "binutils": present_names(&["objdump", "llvm-objdump", "readelf", "llvm-readelf", "nm", "size", "llvm-size", "ld.lld"]),
        "debuggers": present_names(&["gdb", "gdb-multiarch", "arm-none-eabi-gdb", "openocd", "probe-rs"]),
        "emulators": present_names(&["qemu-system-arm", "qemu-system-riscv32", "qemu-arm", "qemu-x86_64"]),
    });

    let last_task_result: Option<Value> =
        std::fs::read_to_string(root.join(".embedide/last-task-report.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());

    out.line(&format!(
        "Engineering context (schema 2) for {} (files={}, has_manifest={}, elf={}, svd={})",
        root.display(),
        idx_stats.scanned,
        manifest.is_some(),
        opts.elf
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "none".into()),
        svd_metadata.is_some()
    ));

    Ok(json!({
        "schema": 2,
        "root": root,
        "project": manifest.as_ref().map(|m| json!({
            "name": m.project.name,
            "language": m.project.language,
            "build_system": m.build.system,
            "board": m.target.board,
            "triple": m.target.triple,
            "tasks": m.tasks.keys().collect::<Vec<_>>(),
        })),
        "index_stats": idx_stats,
        "diagnostics_history": idx.diagnostics_history.last(),
        "evidence": ev,
        "evidence_prompt_block": evidence_text,
        "detected_toolchains_count": tools.iter().filter(|t| t.problem.is_none()).count(),
        "host_tools": present_tools,
        // Schema 2 structured KAIC interoperability contracts
        "diagnostics": {
            "latest": idx.diagnostics_history.last(),
            "history_count": idx.diagnostics_history.len(),
        },
        "symbols_and_deps": {
            "total_files": idx.files.len(),
            "roles_breakdown": roles_breakdown,
            "linker_scripts": linker_scripts,
            "svd_files": svd_files,
            "sample_symbols": sample_symbols,
        },
        "elf_analysis": elf_analysis,
        "memory_usage": memory_usage,
        "debugger_state": debugger_state,
        "svd_metadata": svd_metadata,
        "toolchain_capabilities": toolchain_capabilities,
        "last_task_result": last_task_result,
    }))
}
