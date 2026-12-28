//! Disassembly: built-in pure-Rust decoder (`iced-x86`) for x86 / x86-64
//! ELF binaries, with GNU `objdump` / `llvm-objdump` fallback for other
//! architectures or explicit tool overrides. The binary is only read, never
//! executed. Output is parsed into addresses, instruction bytes and text, with
//! symbol and section headers; source mappings are never invented (stripped
//! binaries simply have no symbols).
use crate::{elf::Elf, Error, Result};
use iced_x86::{
    Decoder, DecoderOptions, Formatter, GasFormatter, IntelFormatter, SymbolResolver, SymbolResult,
};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Output accepted from the disassembler.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
/// Lines kept.
const MAX_LINES: usize = 1_000_000;
/// Time allowed.
const TIMEOUT: Duration = Duration::from_secs(120);

/// What a line of the listing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `Disassembly of section .text:`.
    Section,
    /// `0000000000401136 <main>:`.
    Symbol,
    /// An instruction.
    Instruction,
}

/// One listing line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Line kind.
    pub kind: Kind,
    /// Address (instructions and symbols).
    pub addr: Option<u64>,
    /// Instruction bytes as printed (`48 89 e5`).
    pub bytes: String,
    /// Mnemonic and operands, symbol name or section name.
    pub text: String,
}

/// A parsed listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Disassembler command used.
    pub tool: String,
    /// Lines in address order.
    pub lines: Vec<Line>,
    /// The listing was cut at the size limit.
    pub truncated: bool,
}

/// Whether the built-in pure-Rust disassembler supports this ELF machine.
pub fn supports_builtin(elf: &Elf) -> bool {
    matches!(elf.machine_id, 3 | 62)
}

struct ElfSymbols(Vec<(u64, String)>);

impl SymbolResolver for ElfSymbols {
    fn symbol(
        &mut self,
        _instruction: &iced_x86::Instruction,
        _operand: u32,
        _instruction_operand: Option<u32>,
        address: u64,
        _address_size: u32,
    ) -> Option<SymbolResult<'_>> {
        let idx = self.0.binary_search_by_key(&address, |(a, _)| *a).ok()?;
        Some(SymbolResult::with_str(address, &self.0[idx].1))
    }
}

enum SyntaxFormatter {
    Gas(GasFormatter),
    Intel(IntelFormatter),
}

impl SyntaxFormatter {
    fn new(intel: bool, syms: Vec<(u64, String)>) -> Self {
        let resolver = Box::new(ElfSymbols(syms));
        if intel {
            Self::Intel(IntelFormatter::with_options(Some(resolver), None))
        } else {
            Self::Gas(GasFormatter::with_options(Some(resolver), None))
        }
    }

    fn format(&mut self, instr: &iced_x86::Instruction, out: &mut String) {
        match self {
            Self::Gas(f) => f.format(instr, out),
            Self::Intel(f) => f.format(instr, out),
        }
    }
}

fn collect_symbols(elf: &Elf, section_filter: Option<u16>) -> Vec<(u64, String)> {
    let mut syms: Vec<(u64, String, bool, bool)> = elf
        .symbols
        .iter()
        .filter(|s| {
            !s.name.is_empty()
                && s.section != 0
                && s.section < 0xff00
                && s.kind != "FILE"
                && s.kind != "SECTION"
                && section_filter.is_none_or(|idx| s.section == idx)
        })
        .map(|s| (s.value, s.name.clone(), s.dynamic, s.kind != "FUNC"))
        .collect();
    syms.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    syms.dedup_by_key(|a| a.0);
    syms.into_iter().map(|(a, n, _, _)| (a, n)).collect()
}

/// Disassemble executable sections of an x86 / x86-64 ELF file using the
/// built-in pure-Rust `iced-x86` decoder (no external `objdump` process).
pub fn disassemble_builtin(elf: &Elf, path: &Path, intel: bool) -> Result<Listing> {
    let bitness = match elf.machine_id {
        3 => 32,
        62 => 64,
        other => {
            return Err(Error(format!(
                "Built-in disassembler does not support ELF machine {other}"
            )));
        }
    };
    let mut file =
        File::open(path).map_err(|e| Error(format!("Cannot read {}: {e}", path.display())))?;
    let file_len = file
        .metadata()
        .map_err(|e| Error(format!("Cannot stat {}: {e}", path.display())))?
        .len();

    let is_rel = elf.kind.starts_with("REL");
    let global_syms = if is_rel {
        Vec::new()
    } else {
        collect_symbols(elf, None)
    };
    let mut global_formatter = if is_rel {
        None
    } else {
        Some(SyntaxFormatter::new(intel, global_syms.clone()))
    };
    let mut lines = Vec::new();
    let mut total_read = 0usize;
    let mut truncated = false;

    for (sec_idx, sec) in elf.sections.iter().enumerate() {
        if !sec.executable() || sec.kind == "NOBITS" || sec.size == 0 {
            continue;
        }
        if lines.len() >= MAX_LINES || total_read >= MAX_OUTPUT {
            truncated = true;
            break;
        }
        let avail = file_len.saturating_sub(sec.offset);
        let budget = (MAX_OUTPUT - total_read) as u64;
        let want = sec.size.min(avail).min(budget) as usize;
        if (want as u64) < sec.size {
            truncated = true;
        }
        if want == 0 {
            continue;
        }
        file.seek(SeekFrom::Start(sec.offset))
            .map_err(|e| Error(format!("Cannot seek {}: {e}", path.display())))?;
        let mut buf = vec![0u8; want];
        file.read_exact(&mut buf)
            .map_err(|e| Error(format!("Cannot read {}: {e}", path.display())))?;
        total_read += want;

        lines.push(Line {
            kind: Kind::Section,
            addr: None,
            bytes: String::new(),
            text: sec.name.clone(),
        });
        if lines.len() >= MAX_LINES {
            truncated = true;
            break;
        }

        let rel_syms;
        let mut rel_formatter;
        let (syms, formatter): (&[(u64, String)], &mut SyntaxFormatter) = if is_rel {
            rel_syms = u16::try_from(sec_idx)
                .ok()
                .map(|idx| collect_symbols(elf, Some(idx)))
                .unwrap_or_default();
            rel_formatter = SyntaxFormatter::new(intel, rel_syms.clone());
            (&rel_syms, &mut rel_formatter)
        } else {
            (
                &global_syms,
                global_formatter.as_mut().expect("non-rel formatter"),
            )
        };

        let sec_end = sec.addr.saturating_add(want as u64);
        let mut sym_idx = syms.partition_point(|(a, _)| *a < sec.addr);
        let mut decoder = Decoder::with_ip(bitness, &buf, sec.addr, DecoderOptions::NONE);
        let mut bytes_str = String::new();
        let mut text = String::new();

        while decoder.can_decode() {
            let offset = decoder.position();
            let ip = decoder.ip();
            let cur_addr = sec.addr.saturating_add(offset as u64);
            while sym_idx < syms.len() && syms[sym_idx].0 <= cur_addr && syms[sym_idx].0 < sec_end {
                lines.push(Line {
                    kind: Kind::Symbol,
                    addr: Some(syms[sym_idx].0),
                    bytes: String::new(),
                    text: syms[sym_idx].1.clone(),
                });
                sym_idx += 1;
                if lines.len() >= MAX_LINES {
                    truncated = true;
                    break;
                }
            }
            if truncated {
                break;
            }
            let instr = decoder.decode();
            let len = instr.len();
            let slice = buf.get(offset..offset + len).unwrap_or(&[]);
            bytes_str.clear();
            for (i, b) in slice.iter().enumerate() {
                if i > 0 {
                    bytes_str.push(' ');
                }
                let _ = write!(bytes_str, "{b:02x}");
            }
            text.clear();
            formatter.format(&instr, &mut text);
            lines.push(Line {
                kind: Kind::Instruction,
                addr: Some(ip),
                bytes: bytes_str.clone(),
                text: text.clone(),
            });
            if lines.len() >= MAX_LINES {
                truncated = true;
                break;
            }
        }
    }

    Ok(Listing {
        tool: format!(
            "built-in (iced-x86, {})",
            if intel { "intel" } else { "att" }
        ),
        lines,
        truncated,
    })
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// The disassembler and arguments for this binary; `intel` selects Intel
/// syntax on x86. `objdump`/`llvm_objdump` override the programs.
pub fn command(
    elf: &Elf,
    path: &Path,
    intel: bool,
    objdump: Option<&str>,
    llvm: Option<&str>,
) -> Result<(PathBuf, Vec<String>)> {
    let x86 = matches!(elf.machine_id, 3 | 62);
    let gnu = objdump.map(PathBuf::from).or_else(|| on_path("objdump"));
    let llvm = llvm.map(PathBuf::from).or_else(|| on_path("llvm-objdump"));
    let order = if x86 { [gnu, llvm] } else { [llvm, gnu] };
    let program = order.into_iter().flatten().next().ok_or_else(|| {
        Error("No disassembler found: install binutils (objdump) or LLVM (llvm-objdump)".into())
    })?;
    let is_llvm = program
        .file_name()
        .is_some_and(|n| n.to_string_lossy().contains("llvm"));
    let mut args = vec!["-d".to_string()];
    if is_llvm {
        if x86 && intel {
            args.push("--x86-asm-syntax=intel".into());
        }
    } else {
        args.push("-w".into());
        if x86 && intel {
            args.extend(["-M".into(), "intel".into()]);
        }
    }
    args.push(path_argument(path));
    Ok((program, args))
}

/// The file as one command-line argument. There is no `--` separator: LLVM's objdump, which is what
/// `/usr/bin/objdump` is on FreeBSD, rejects it. A path that could be read as an option gets a `./` prefix.
fn path_argument(path: &Path) -> String {
    let shown = path.display().to_string();
    if shown.starts_with('-') {
        format!("./{shown}")
    } else {
        shown
    }
}

/// Run the disassembler (bounded in time and size) and parse its output.
pub fn disassemble(program: &Path, args: &[String]) -> Result<Listing> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| Error(format!("Cannot run {}: {e}", program.display())))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let reader = thread::spawn(move || {
        let mut data = Vec::new();
        let _ = (&mut out)
            .take(MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut data);
        data
    });
    let err_reader = thread::spawn(move || {
        let mut data = Vec::new();
        let _ = (&mut err).take(16 * 1024).read_to_end(&mut data);
        data
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < TIMEOUT => thread::sleep(Duration::from_millis(20)),
            _ => {
                #[cfg(unix)]
                {
                    use nix::{
                        sys::signal::{killpg, Signal},
                        unistd::Pid,
                    };
                    if let Ok(pid) = i32::try_from(child.id()) {
                        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error(format!(
                    "{} took too long; stopped",
                    program.display()
                )));
            }
        }
    };
    let data = reader.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default())
        .trim()
        .to_string();
    let truncated = data.len() > MAX_OUTPUT;
    // If output hit MAX_OUTPUT, dropping stdout closes the pipe and the disassembler
    // may terminate via SIGPIPE (non-zero status with empty stderr); keep the truncated listing.
    if !status.success() && !(truncated && stderr.is_empty()) {
        return Err(Error(format!(
            "{} failed: {}",
            program.display(),
            if stderr.is_empty() {
                "no message".into()
            } else {
                stderr
            }
        )));
    }
    let text = String::from_utf8_lossy(&data[..data.len().min(MAX_OUTPUT)]);
    let mut lines = parse(&text);
    let truncated = truncated || lines.len() > MAX_LINES;
    lines.truncate(MAX_LINES);
    let flags = args[..args.len().saturating_sub(1)].join(" ");
    let tool = if flags.is_empty() {
        program.display().to_string()
    } else {
        format!("{} {flags}", program.display())
    };
    Ok(Listing {
        tool,
        lines,
        truncated,
    })
}

/// Parse GNU objdump / llvm-objdump `-d` output.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if let Some(name) = line
            .strip_prefix("Disassembly of section ")
            .and_then(|l| l.strip_suffix(':'))
        {
            lines.push(Line {
                kind: Kind::Section,
                addr: None,
                bytes: String::new(),
                text: name.to_string(),
            });
            continue;
        }
        // `0000000000401136 <main>:`
        if let Some((addr, rest)) = line.split_once(" <") {
            if let (Ok(addr), Some(name)) = (
                u64::from_str_radix(addr.trim(), 16),
                rest.strip_suffix(">:"),
            ) {
                lines.push(Line {
                    kind: Kind::Symbol,
                    addr: Some(addr),
                    bytes: String::new(),
                    text: name.to_string(),
                });
                continue;
            }
        }
        // `  401136:\t55                   \tpush   %rbp`
        let trimmed = line.trim_start();
        let Some((addr, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let Ok(addr) = u64::from_str_radix(addr, 16) else {
            continue;
        };
        let mut fields = rest.split('\t').map(str::trim).filter(|f| !f.is_empty());
        let Some(first) = fields.next() else { continue };
        let is_bytes = |f: &str| {
            f.split(' ')
                .filter(|w| !w.is_empty())
                .all(|w| w.len() == 2 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        let (bytes, text) = if is_bytes(first) {
            (
                first.split_whitespace().collect::<Vec<_>>().join(" "),
                fields.collect::<Vec<_>>().join(" "),
            )
        } else {
            (
                String::new(),
                std::iter::once(first)
                    .chain(fields)
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        };
        lines.push(Line {
            kind: Kind::Instruction,
            addr: Some(addr),
            bytes,
            text,
        });
    }
    lines
}

#[cfg(test)]
mod path_argument_tests {
    use super::path_argument;
    use std::path::Path;

    #[test]
    fn paths_are_passed_without_a_separator_and_options_are_neutralised() {
        assert_eq!(path_argument(Path::new("/tmp/a b/prog")), "/tmp/a b/prog");
        assert_eq!(path_argument(Path::new("-d")), "./-d");
        assert_eq!(path_argument(Path::new("build/-x.elf")), "build/-x.elf");
    }
}
