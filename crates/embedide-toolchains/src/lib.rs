//! Toolchain discovery and selection.
//!
//! EmbedIDE never imposes a compiler: it finds what is installed, reports
//! versions, paths and targets, and lets the user pick per project and per
//! profile. Detection never downloads anything; [`recommend`] only returns
//! suggestions as text. The one exception is [`install`]: a toolchain that the
//! user's own configuration names (with a pinned URL and SHA-256) can be
//! downloaded into a private per-user directory.

pub mod install;
pub use install::InstallSpec;

use serde::Serialize;
use std::{
    collections::BTreeSet,
    env, fmt,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::FromStr,
    thread,
    time::{Duration, Instant},
};

/// Source language a toolchain can compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// C
    C,
    /// C++
    Cpp,
    /// Rust
    Rust,
    /// Zig
    Zig,
    /// Assembly (GNU syntax through a C driver, GNU as, or NASM)
    Asm,
    /// Fortran
    Fortran,
    /// R (Rscript / R)
    R,
}

impl Language {
    /// All supported languages.
    pub const ALL: [Language; 7] = [
        Language::C,
        Language::Cpp,
        Language::Rust,
        Language::Zig,
        Language::Asm,
        Language::Fortran,
        Language::R,
    ];
    /// Stable identifier used in configuration files.
    pub fn id(self) -> &'static str {
        match self {
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Rust => "rust",
            Self::Zig => "zig",
            Self::Asm => "asm",
            Self::Fortran => "fortran",
            Self::R => "r",
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for Language {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "c" => Ok(Self::C),
            "cpp" | "c++" | "cxx" => Ok(Self::Cpp),
            "rust" | "rs" => Ok(Self::Rust),
            "zig" => Ok(Self::Zig),
            "asm" | "assembly" => Ok(Self::Asm),
            "fortran" | "f90" => Ok(Self::Fortran),
            "r" | "rscript" => Ok(Self::R),
            _ => Err(format!(
                "Unknown language '{s}'; expected c, cpp, rust, zig, asm, fortran or r"
            )),
        }
    }
}

/// How a toolchain is driven; decides command-line conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Family {
    /// GCC driver conventions (gcc, g++, gfortran, cross gcc).
    Gcc,
    /// Clang driver conventions (clang, clang++, flang).
    Clang,
    /// `zig cc` / `zig c++` (Clang-compatible, bundled libc for many targets).
    ZigCc,
    /// rustc / cargo.
    Rust,
    /// The Zig compiler itself.
    Zig,
    /// GNU assembler.
    Gas,
    /// NASM.
    Nasm,
    /// LFortran.
    Lfortran,
    /// R / Rscript interpreter.
    R,
}

/// A kind of toolchain EmbedIDE knows how to drive.
#[derive(Debug)]
pub struct Kind {
    /// Kind identifier (`gcc`, `zig-cc`, …).
    pub id: &'static str,
    /// Driver conventions.
    pub family: Family,
    /// Languages this kind compiles.
    pub languages: &'static [Language],
    /// Executable names, in preference order.
    pub programs: &'static [&'static str],
    /// Arguments that always precede user arguments (`zig cc` → `["cc"]`).
    pub prefix_args: &'static [&'static str],
    /// Arguments that print a version.
    pub version_args: &'static [&'static str],
    /// Supports `-dumpmachine` to report its default target.
    pub dump_machine: bool,
    /// Suffix used by triple-prefixed cross tools (`arm-none-eabi-gcc`).
    pub cross_suffix: Option<&'static str>,
}

use Language as L;

/// Every kind EmbedIDE can configure.
pub const KINDS: &[Kind] = &[
    Kind {
        id: "gcc",
        family: Family::Gcc,
        languages: &[L::C, L::Asm],
        programs: &["gcc"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: Some("gcc"),
    },
    Kind {
        id: "g++",
        family: Family::Gcc,
        languages: &[L::Cpp],
        programs: &["g++"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: Some("g++"),
    },
    Kind {
        id: "clang",
        family: Family::Clang,
        languages: &[L::C, L::Asm],
        programs: &["clang"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: None,
    },
    Kind {
        id: "clang++",
        family: Family::Clang,
        languages: &[L::Cpp],
        programs: &["clang++"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: None,
    },
    Kind {
        id: "zig-cc",
        family: Family::ZigCc,
        languages: &[L::C, L::Asm],
        programs: &["zig"],
        prefix_args: &["cc"],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: None,
    },
    Kind {
        id: "zig-c++",
        family: Family::ZigCc,
        languages: &[L::Cpp],
        programs: &["zig"],
        prefix_args: &["c++"],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: None,
    },
    Kind {
        id: "rustc",
        family: Family::Rust,
        languages: &[L::Rust],
        programs: &["rustc"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "cargo",
        family: Family::Rust,
        languages: &[L::Rust],
        programs: &["cargo"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "zig",
        family: Family::Zig,
        languages: &[L::Zig],
        programs: &["zig"],
        prefix_args: &[],
        version_args: &["version"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "gas",
        family: Family::Gas,
        languages: &[L::Asm],
        programs: &["as"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: Some("as"),
    },
    Kind {
        id: "nasm",
        family: Family::Nasm,
        languages: &[L::Asm],
        programs: &["nasm"],
        prefix_args: &[],
        version_args: &["-v"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "gfortran",
        family: Family::Gcc,
        languages: &[L::Fortran],
        programs: &["gfortran"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: true,
        cross_suffix: Some("gfortran"),
    },
    Kind {
        id: "flang",
        family: Family::Clang,
        languages: &[L::Fortran],
        programs: &["flang-new", "flang"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "lfortran",
        family: Family::Lfortran,
        languages: &[L::Fortran],
        programs: &["lfortran"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: None,
    },
    Kind {
        id: "rscript",
        family: Family::R,
        languages: &[L::R],
        programs: &["Rscript", "R"],
        prefix_args: &[],
        version_args: &["--version"],
        dump_machine: false,
        cross_suffix: None,
    },
];

/// Look up a kind by id.
pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// Where a toolchain entry came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Found on PATH.
    Path,
    /// Found in a user-configured search directory.
    SearchDir,
    /// Explicitly configured by the user with an executable path.
    Configured,
}

/// A user-defined toolchain: any executable of a known kind, any path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomToolchain {
    /// Unique id the user refers to (`gcc-13`, `my-arm-gcc`).
    pub id: String,
    /// Kind id (see [`KINDS`]).
    pub kind: String,
    /// Absolute executable path. Spaces are fine: no shell is involved.
    pub path: PathBuf,
}

/// One usable (or at least present) toolchain.
#[derive(Debug, Clone, Serialize)]
pub struct Toolchain {
    /// Identifier used in configuration (`gcc`, `arm-none-eabi-gcc`, `zig-cc`).
    pub id: String,
    /// Kind id.
    pub kind: &'static str,
    /// Driver conventions.
    pub family: Family,
    /// Languages it compiles.
    pub languages: Vec<Language>,
    /// Executable.
    pub program: PathBuf,
    /// Leading arguments (`["cc"]` for `zig cc`).
    pub prefix_args: Vec<String>,
    /// First line of the version output, when probed.
    pub version: Option<String>,
    /// Default target triple, when the tool reports one.
    pub target: Option<String>,
    /// True when the default target is not the host (a cross compiler).
    pub cross: bool,
    /// Where it was found.
    pub origin: Origin,
    /// Why probing failed, if it did.
    pub problem: Option<String>,
}

impl Toolchain {
    /// A command for this toolchain with its prefix arguments applied.
    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.prefix_args);
        c
    }
    /// Whether this toolchain compiles `language`.
    pub fn supports(&self, language: Language) -> bool {
        self.languages.contains(&language)
    }
}

/// Discovery inputs.
#[derive(Debug, Default, Clone)]
pub struct DetectOptions {
    /// Extra directories searched after PATH (e.g. a vendor toolchain).
    pub search_dirs: Vec<PathBuf>,
    /// Explicit user toolchains; they take precedence over discovered ids.
    pub custom: Vec<CustomToolchain>,
    /// Run version/target queries (each bounded by a timeout).
    pub probe: bool,
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Discover toolchains on PATH, in search directories and from configuration.
pub fn detect(options: &DetectOptions) -> Vec<Toolchain> {
    let path_dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|p| env::split_paths(&p).filter(|d| d.is_absolute()).collect())
        .unwrap_or_default();
    let mut found: Vec<Toolchain> = Vec::new();
    let mut seen_programs: BTreeSet<(String, PathBuf)> = BTreeSet::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();

    for custom in &options.custom {
        if let Some(tc) = from_custom(custom) {
            seen_ids.insert(tc.id.clone());
            found.push(tc);
        }
    }

    let dirs: Vec<(PathBuf, Origin)> = path_dirs
        .iter()
        .map(|d| (d.clone(), Origin::Path))
        .chain(
            options
                .search_dirs
                .iter()
                .map(|d| (d.clone(), Origin::SearchDir)),
        )
        .collect();

    // Plain host tools (first match on PATH wins, like a shell would)
    for k in KINDS {
        for name in k.programs {
            if let Some((program, origin)) = dirs
                .iter()
                .find_map(|(d, o)| executable_in(d, name).map(|p| (p, *o)))
            {
                let key = (k.id.to_string(), canonical(&program));
                if !seen_ids.contains(k.id) && seen_programs.insert(key) {
                    seen_ids.insert(k.id.to_string());
                    found.push(new_toolchain(k.id.to_string(), k, program, origin));
                }
                break;
            }
        }
    }

    // Triple-prefixed tools: arm-none-eabi-gcc, riscv64-unknown-elf-gcc, …
    for (dir, origin) in &dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let stem = name.as_str();
            for k in KINDS.iter().filter(|k| k.cross_suffix.is_some()) {
                let suffix = format!("-{}", k.cross_suffix.unwrap_or_default());
                let Some(triple) = stem.strip_suffix(&suffix) else {
                    continue;
                };
                if !looks_like_triple(triple) || seen_ids.contains(stem) {
                    continue;
                }
                let Some(program) = executable_in(dir, stem) else {
                    continue;
                };
                // Host-prefixed aliases (x86_64-pc-linux-gnu-gcc) duplicate plain gcc
                if seen_programs.iter().any(|(_, p)| *p == canonical(&program))
                    || (is_host_triple(triple) && seen_ids.contains(k.id))
                {
                    continue;
                }
                seen_programs.insert((stem.to_string(), canonical(&program)));
                seen_ids.insert(stem.to_string());
                let mut tc = new_toolchain(stem.to_string(), k, program, *origin);
                tc.target = Some(triple.to_string());
                tc.cross = !is_host_triple(triple);
                found.push(tc);
            }
        }
    }

    if options.probe {
        let handles: Vec<_> = found
            .into_iter()
            .map(|mut tc| {
                thread::spawn(move || {
                    probe(&mut tc);
                    tc
                })
            })
            .collect();
        found = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    }
    found
}

fn new_toolchain(id: String, k: &'static Kind, program: PathBuf, origin: Origin) -> Toolchain {
    Toolchain {
        id,
        kind: k.id,
        family: k.family,
        languages: k.languages.to_vec(),
        program,
        prefix_args: k.prefix_args.iter().map(|s| s.to_string()).collect(),
        version: None,
        target: None,
        cross: false,
        origin,
        problem: None,
    }
}

fn from_custom(c: &CustomToolchain) -> Option<Toolchain> {
    let k = kind(&c.kind)?;
    let mut tc = new_toolchain(c.id.clone(), k, c.path.clone(), Origin::Configured);
    if !c.path.is_file() {
        tc.problem = Some(format!(
            "Configured path does not exist: {}",
            c.path.display()
        ));
    }
    Some(tc)
}

/// Validate a custom toolchain definition before saving it.
pub fn validate_custom(c: &CustomToolchain) -> Result<(), String> {
    if c.id.is_empty()
        || !c
            .id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_.+".contains(ch))
    {
        return Err("Toolchain id must use letters, digits, '-', '_', '.' or '+'".into());
    }
    if kind(&c.kind).is_none() {
        let ids: Vec<_> = KINDS.iter().map(|k| k.id).collect();
        return Err(format!(
            "Unknown toolchain kind '{}'; expected one of {}",
            c.kind,
            ids.join(", ")
        ));
    }
    if !c.path.is_absolute() {
        return Err("Toolchain path must be absolute".into());
    }
    if !c.path.is_file() {
        return Err(format!("No executable at {}", c.path.display()));
    }
    Ok(())
}

/// Query version and default target. Bounded by a timeout; never interactive.
pub fn probe(tc: &mut Toolchain) {
    let Some(k) = kind(tc.kind) else { return };
    match run_capture(&tc.program, &tc.prefix_args, k.version_args, PROBE_TIMEOUT) {
        Ok(out) => {
            tc.version = out
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_owned);
            if tc.version.is_none() {
                tc.problem = Some("Version query printed nothing".into());
            }
        }
        Err(e) => {
            tc.problem = Some(e);
            return;
        }
    }
    if k.dump_machine && tc.target.is_none() {
        if let Ok(out) = run_capture(
            &tc.program,
            &tc.prefix_args,
            &["-dumpmachine"],
            PROBE_TIMEOUT,
        ) {
            let t = out.trim().to_string();
            if !t.is_empty() {
                tc.cross = !is_host_triple(&t);
                tc.target = Some(t);
            }
        }
    }
    if k.family == Family::Rust && k.id == "rustc" {
        if let Ok(out) = run_capture(&tc.program, &[], &["-vV"], PROBE_TIMEOUT) {
            tc.target = out
                .lines()
                .find_map(|l| l.strip_prefix("host: "))
                .map(|s| s.trim().to_string());
        }
    }
}

/// Run a tool with a timeout and return stdout+stderr (some tools print versions on stderr).
pub fn run_capture(
    program: &Path,
    prefix: &[String],
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(prefix)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot run {}: {e}", program.display()))?;
    const MAX_PROBE_BYTES: u64 = 1024 * 1024;
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    let ro = thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.take(MAX_PROBE_BYTES).read_to_end(&mut s);
        s
    });
    let re = thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.take(MAX_PROBE_BYTES).read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} did not answer within {}s",
                    program.display(),
                    timeout.as_secs()
                ));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut text = String::from_utf8_lossy(&ro.join().unwrap_or_default()).into_owned();
    let e = String::from_utf8_lossy(&re.join().unwrap_or_default()).into_owned();
    if text.trim().is_empty() {
        text = e;
    }
    Ok(text)
}

fn executable_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidate = dir.join(name);
    if !candidate.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if candidate.metadata().ok()?.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(candidate)
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// `arch-vendor-os[-abi]` with 2–4 components, letters/digits/underscore.
fn looks_like_triple(s: &str) -> bool {
    let parts: Vec<_> = s.split('-').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        && parts[0]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
}

/// Whether a target triple names this host (architecture and OS family).
pub fn is_host_triple(triple: &str) -> bool {
    is_host_triple_for(triple, env::consts::ARCH, env::consts::OS)
}

fn is_host_triple_for(triple: &str, arch: &str, os: &str) -> bool {
    let t = triple.to_ascii_lowercase();
    let arch_ok = match arch {
        "x86_64" => t.starts_with("x86_64") || t.starts_with("amd64"),
        "aarch64" => t.starts_with("aarch64") || t.starts_with("arm64"),
        "x86" => {
            t.starts_with("i386")
                || t.starts_with("i486")
                || t.starts_with("i586")
                || t.starts_with("i686")
        }
        other => t.starts_with(other),
    };
    let os_ok = if os == "hurd" {
        t.contains("hurd") || (t.ends_with("-gnu") && !t.contains("-linux-"))
    } else {
        t.contains(os)
    };
    arch_ok && os_ok
}

/// A suggested installation command. EmbedIDE prints it; it never runs it.
#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    /// Toolchain kind.
    pub kind: &'static str,
    /// Package manager command line for this OS, if known.
    pub command: Option<String>,
    /// Where to read more.
    pub note: &'static str,
}

/// Detect the host package manager family: `pkg` on FreeBSD, `pkgin` on NetBSD,
/// `pkg_add` on OpenBSD, otherwise from `/etc/os-release` (Linux).
pub fn package_family() -> &'static str {
    match env::consts::OS {
        "freebsd" => "pkg",
        "netbsd" => "pkgin",
        "openbsd" => "pkg_add",
        _ => {
            let osr = std::fs::read_to_string("/etc/os-release")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let ids: String = osr
                .lines()
                .filter(|l| l.starts_with("id=") || l.starts_with("id_like="))
                .collect::<Vec<_>>()
                .join(" ");
            if ids.contains("arch") || ids.contains("artix") || ids.contains("manjaro") {
                "pacman"
            } else if ids.contains("debian") || ids.contains("ubuntu") {
                "apt"
            } else if ids.contains("fedora") || ids.contains("rhel") {
                "dnf"
            } else if ids.contains("void") {
                "xbps"
            } else if ids.contains("chimera") || ids.contains("alpine") {
                "apk"
            } else {
                "unknown"
            }
        }
    }
}

/// Query installed `rustup` targets (returns an empty list if `rustup` is absent).
pub fn rustup_targets() -> Vec<String> {
    let Ok(out) = run_capture(
        Path::new("rustup"),
        &[],
        &["target", "list", "--installed"],
        Duration::from_secs(2),
    ) else {
        return Vec::new();
    };
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Installation suggestions for a language (text only, never executed).
pub fn recommend(language: Language, family: &str) -> Vec<Recommendation> {
    struct Pkgs {
        kind: &'static str,
        pacman: &'static str,
        apt: &'static str,
        dnf: &'static str,
        xbps: &'static str,
        apk: &'static str,
        pkg: &'static str,
        pkgin: &'static str,
        pkg_add: &'static str,
        note: &'static str,
    }
    let rec = |p: Pkgs| {
        let command = match family {
            "pacman" if !p.pacman.is_empty() => Some(format!("sudo pacman -S {}", p.pacman)),
            "apt" if !p.apt.is_empty() => Some(format!("sudo apt install {}", p.apt)),
            "dnf" if !p.dnf.is_empty() => Some(format!("sudo dnf install {}", p.dnf)),
            "xbps" if !p.xbps.is_empty() => Some(format!("sudo xbps-install -S {}", p.xbps)),
            "apk" if !p.apk.is_empty() => Some(format!("doas apk add {}", p.apk)),
            "pkg" if !p.pkg.is_empty() => Some(format!("sudo pkg install {}", p.pkg)),
            "pkgin" if !p.pkgin.is_empty() => Some(format!("sudo pkgin install {}", p.pkgin)),
            "pkg_add" if !p.pkg_add.is_empty() => Some(format!("doas pkg_add {}", p.pkg_add)),
            _ => None,
        };
        Recommendation {
            kind: p.kind,
            command,
            note: p.note,
        }
    };
    match language {
        Language::C | Language::Asm => vec![
            rec(Pkgs {
                kind: "gcc",
                pacman: "gcc",
                apt: "gcc",
                dnf: "gcc",
                xbps: "gcc",
                apk: "gcc",
                pkg: "gcc",
                pkgin: "",
                pkg_add: "",
                note: "GNU C compiler",
            }),
            rec(Pkgs {
                kind: "clang",
                pacman: "clang",
                apt: "clang",
                dnf: "clang",
                xbps: "clang",
                apk: "clang",
                pkg: "llvm",
                pkgin: "clang",
                pkg_add: "",
                note: "LLVM C compiler",
            }),
            rec(Pkgs {
                kind: "zig-cc",
                pacman: "zig",
                apt: "",
                dnf: "zig",
                xbps: "zig",
                apk: "zig",
                pkg: "zig",
                pkgin: "zig",
                pkg_add: "zig",
                note: "Zig's bundled Clang (zig cc); see ziglang.org/download",
            }),
            rec(Pkgs {
                kind: "arm-none-eabi-gcc",
                pacman: "arm-none-eabi-gcc arm-none-eabi-newlib",
                apt: "gcc-arm-none-eabi",
                dnf: "arm-none-eabi-gcc-cs",
                xbps: "cross-arm-none-eabi-gcc",
                apk: "gcc-arm-none-eabi",
                pkg: "arm-none-eabi-gcc",
                pkgin: "cross-arm-none-eabi-gcc",
                pkg_add: "arm-none-eabi-gcc",
                note: "Arm Cortex-M cross compiler",
            }),
            rec(Pkgs {
                kind: "nasm",
                pacman: "nasm",
                apt: "nasm",
                dnf: "nasm",
                xbps: "nasm",
                apk: "nasm",
                pkg: "nasm",
                pkgin: "nasm",
                pkg_add: "nasm",
                note: "Netwide Assembler (x86)",
            }),
        ],
        Language::Cpp => vec![
            rec(Pkgs {
                kind: "g++",
                pacman: "gcc",
                apt: "g++",
                dnf: "gcc-c++",
                xbps: "gcc",
                apk: "g++",
                pkg: "gcc",
                pkgin: "",
                pkg_add: "",
                note: "GNU C++ compiler",
            }),
            rec(Pkgs {
                kind: "clang++",
                pacman: "clang",
                apt: "clang",
                dnf: "clang",
                xbps: "clang",
                apk: "clang",
                pkg: "llvm",
                pkgin: "clang",
                pkg_add: "",
                note: "LLVM C++ compiler",
            }),
            rec(Pkgs {
                kind: "zig-c++",
                pacman: "zig",
                apt: "",
                dnf: "zig",
                xbps: "zig",
                apk: "zig",
                pkg: "zig",
                pkgin: "zig",
                pkg_add: "zig",
                note: "zig c++",
            }),
        ],
        Language::Rust => vec![rec(Pkgs {
            kind: "rustc",
            pacman: "rustup",
            apt: "",
            dnf: "rustup",
            xbps: "rustup",
            apk: "rustup",
            pkg: "rustup",
            pkgin: "rust",
            pkg_add: "rust",
            note: "Rust via rustup (rustup.rs); add embedded targets with `rustup target add`",
        })],
        Language::Zig => vec![rec(Pkgs {
            kind: "zig",
            pacman: "zig",
            apt: "",
            dnf: "zig",
            xbps: "zig",
            apk: "zig",
            pkg: "zig",
            pkgin: "zig",
            pkg_add: "zig",
            note: "ziglang.org/download",
        })],
        Language::Fortran => vec![
            rec(Pkgs {
                kind: "gfortran",
                pacman: "gcc-fortran",
                apt: "gfortran",
                dnf: "gcc-gfortran",
                xbps: "gcc-fortran",
                apk: "gfortran",
                pkg: "gcc",
                pkgin: "",
                pkg_add: "",
                note: "GNU Fortran",
            }),
            rec(Pkgs {
                kind: "flang",
                pacman: "flang",
                apt: "flang",
                dnf: "flang",
                xbps: "",
                apk: "",
                pkg: "",
                pkgin: "",
                pkg_add: "",
                note: "LLVM Flang",
            }),
            rec(Pkgs {
                kind: "lfortran",
                pacman: "",
                apt: "",
                dnf: "",
                xbps: "",
                apk: "",
                pkg: "lfortran",
                pkgin: "",
                pkg_add: "",
                note: "LFortran (lfortran.org)",
            }),
        ],
        Language::R => vec![rec(Pkgs {
            kind: "rscript",
            pacman: "r",
            apt: "r-base",
            dnf: "R-core",
            xbps: "R",
            apk: "R",
            pkg: "R",
            pkgin: "R",
            pkg_add: "R",
            note: "R statistical computing environment (Rscript / R); install.packages('languageserver') for LSP",
        })],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_round_trip() {
        for l in Language::ALL {
            assert_eq!(l.id().parse::<Language>().unwrap(), l);
        }
        assert_eq!("C++".parse::<Language>().unwrap(), Language::Cpp);
        assert!("cobol".parse::<Language>().is_err());
    }

    #[test]
    fn zig_cc_and_cpp_are_distinct_kinds_with_prefix_args() {
        let cc = kind("zig-cc").unwrap();
        let cxx = kind("zig-c++").unwrap();
        assert_eq!(cc.prefix_args, ["cc"]);
        assert_eq!(cxx.prefix_args, ["c++"]);
        assert!(cc.languages.contains(&Language::C));
        assert!(cxx.languages.contains(&Language::Cpp));
    }

    #[test]
    fn triples_are_recognised() {
        assert!(looks_like_triple("arm-none-eabi"));
        assert!(looks_like_triple("riscv64-unknown-elf"));
        assert!(looks_like_triple("x86_64-w64-mingw32"));
        assert!(!looks_like_triple("gcc"));
        assert!(!looks_like_triple("c89"));
        assert!(!looks_like_triple("-a"));
    }

    #[test]
    fn cross_triples_are_not_host() {
        assert!(!is_host_triple("arm-none-eabi"));
        assert!(!is_host_triple("riscv64-unknown-elf"));
        if env::consts::ARCH == "x86_64" && env::consts::OS == "linux" {
            assert!(is_host_triple("x86_64-pc-linux-gnu"));
            assert!(is_host_triple("x86_64-linux-gnu"));
        }
        assert!(is_host_triple_for("x86_64-gnu", "x86_64", "hurd"));
        assert!(is_host_triple_for("x86_64-pc-gnu", "x86_64", "hurd"));
        assert!(is_host_triple_for(
            "x86_64-unknown-hurd-gnu",
            "x86_64",
            "hurd"
        ));
        assert!(is_host_triple_for("i686-gnu", "x86", "hurd"));
        assert!(is_host_triple_for("i586-gnu", "x86", "hurd"));
        assert!(!is_host_triple_for("x86_64-linux-gnu", "x86_64", "hurd"));
        assert!(!is_host_triple_for("i686-linux-gnu", "x86", "hurd"));
        assert!(!is_host_triple_for("i686-gnu", "x86_64", "hurd"));
        assert!(!is_host_triple_for("arm-none-eabi", "x86_64", "hurd"));
    }

    #[test]
    fn per_family_recommendations_avoid_freebsd_only_names() {
        let find = |lang, fam, kind| {
            recommend(lang, fam)
                .into_iter()
                .find(|r| r.kind == kind)
                .and_then(|r| r.command)
        };
        assert_eq!(
            find(Language::C, "xbps", "arm-none-eabi-gcc").as_deref(),
            Some("sudo xbps-install -S cross-arm-none-eabi-gcc")
        );
        assert_eq!(
            find(Language::C, "xbps", "clang").as_deref(),
            Some("sudo xbps-install -S clang")
        );
        assert_eq!(
            find(Language::Fortran, "xbps", "gfortran").as_deref(),
            Some("sudo xbps-install -S gcc-fortran")
        );
        assert_eq!(
            find(Language::C, "apk", "arm-none-eabi-gcc").as_deref(),
            Some("doas apk add gcc-arm-none-eabi")
        );
        assert_eq!(
            find(Language::C, "apk", "clang").as_deref(),
            Some("doas apk add clang")
        );
        assert_eq!(
            find(Language::Fortran, "apk", "gfortran").as_deref(),
            Some("doas apk add gfortran")
        );
        assert_eq!(
            find(Language::C, "pkgin", "arm-none-eabi-gcc").as_deref(),
            Some("sudo pkgin install cross-arm-none-eabi-gcc")
        );
        assert_eq!(
            find(Language::C, "pkgin", "clang").as_deref(),
            Some("sudo pkgin install clang")
        );
        assert_eq!(find(Language::C, "pkgin", "gcc"), None);
        assert_eq!(find(Language::C, "pkg_add", "clang"), None);
        assert_eq!(
            find(Language::C, "pkg_add", "arm-none-eabi-gcc").as_deref(),
            Some("doas pkg_add arm-none-eabi-gcc")
        );
    }

    #[test]
    fn custom_toolchains_are_validated() {
        let bad = CustomToolchain {
            id: "x y".into(),
            kind: "gcc".into(),
            path: "/bin/sh".into(),
        };
        assert!(validate_custom(&bad).is_err());
        let bad = CustomToolchain {
            id: "x".into(),
            kind: "msvc".into(),
            path: "/bin/sh".into(),
        };
        assert!(validate_custom(&bad)
            .unwrap_err()
            .contains("Unknown toolchain kind"));
        let bad = CustomToolchain {
            id: "x".into(),
            kind: "gcc".into(),
            path: "relative/gcc".into(),
        };
        assert!(validate_custom(&bad).is_err());
    }

    #[test]
    fn freebsd_gets_pkg_install_suggestions_for_common_tools() {
        let cmds: Vec<String> = recommend(Language::C, "pkg")
            .into_iter()
            .filter_map(|r| r.command)
            .collect();
        assert!(
            cmds.contains(&"sudo pkg install gcc".to_string()),
            "{cmds:?}"
        );
        assert!(cmds.contains(&"sudo pkg install arm-none-eabi-gcc".to_string()));
        assert!(cmds
            .iter()
            .all(|c| !c.contains("brew") && !c.contains("winget")));
    }

    #[test]
    fn recommendations_are_text_only() {
        let r = recommend(Language::Fortran, "pacman");
        assert!(r
            .iter()
            .any(|x| x.command.as_deref() == Some("sudo pacman -S gcc-fortran")));
        assert!(recommend(Language::C, "unknown")
            .iter()
            .all(|x| x.command.is_none()));
    }
}
