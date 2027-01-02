//! What an agent may do without asking. EmbedIDE answers the permission
//! requests of the official CLI (Claude Code sends one per tool call that
//! its own rules do not already allow); these rules decide which ones are
//! answered automatically and which ones go to the user. They only ever
//! narrow what the CLI allows: nothing here turns off a CLI's own checks or
//! sandbox, and skill text never reaches this code.
use serde_json::Value;
use std::{
    fmt,
    path::{Component, Path, PathBuf},
    str::FromStr,
};

/// Agent permission policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Policy {
    /// Read and search only; nothing is changed or run (except read-only
    /// inspection commands).
    ReadOnly,
    /// Ordinary development in a trusted workspace: edit files inside it and
    /// run build/test commands without asking; destructive, privileged,
    /// network, hardware and out-of-workspace actions need approval.
    #[default]
    WorkspaceWrite,
    /// Every change and every command that is not a plain read needs approval.
    ApprovalRequired,
}

impl Policy {
    /// All policies.
    pub const ALL: [Policy; 3] = [
        Policy::ReadOnly,
        Policy::WorkspaceWrite,
        Policy::ApprovalRequired,
    ];
    /// Configuration name.
    pub fn id(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::ApprovalRequired => "approval-required",
        }
    }
    /// One-line description.
    pub fn describe(self) -> &'static str {
        match self {
            Self::ReadOnly => "read and search only; no file changes, no commands except read-only inspection",
            Self::WorkspaceWrite => "edits inside the workspace and build/test commands run without asking; destructive, privileged, network, hardware and out-of-workspace actions ask first",
            Self::ApprovalRequired => "every file change and every command (except plain reads) asks first",
        }
    }
}

impl fmt::Display for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for Policy {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|p| p.id() == s.trim())
            .ok_or_else(|| {
                format!("Unknown policy '{s}': use read-only, workspace-write or approval-required")
            })
    }
}

/// The answer to one permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Allowed without asking.
    Allow,
    /// Needs the user's decision; the reason is shown to them.
    Ask(String),
    /// Refused; the reason is returned to the agent.
    Deny(String),
}

/// What a command does, as far as the rules can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandClass {
    /// Only reads (listing, searching, `git status`).
    Read,
    /// Ordinary development: builds, tests, running the project's programs,
    /// creating/moving files inside the workspace.
    Dev,
    /// Needs approval, with the reason.
    Sensitive(String),
}

/// Where a path points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathClass {
    /// Inside the workspace.
    Inside,
    /// Inside, but a file that should not change or be read silently
    /// (`.git` internals, `.env`, keys).
    Sensitive(String),
    /// Outside the workspace.
    Outside,
}

/// What "allow similar" would remember for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Similar {
    /// Requests with this key are allowed for the rest of the session.
    pub key: String,
    /// The same, in words for the user.
    pub label: String,
}

/// Part of every reason that concerns a device, a programmer or a debugger.
const HARDWARE_MARK: &str = "connected hardware";

/// Paths a pattern may match before the rules give up on checking it.
const MAX_MATCHES: usize = 1000;

/// Permission rules for one workspace.
#[derive(Debug, Clone)]
pub struct Rules {
    /// Policy.
    pub policy: Policy,
    workspace: PathBuf,
    allow: Vec<String>,
}

const READ_COMMANDS: &[&str] = &[
    "ls",
    "cat",
    "head",
    "tail",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "file",
    "stat",
    "du",
    "df",
    "tree",
    "pwd",
    "echo",
    "printf",
    "which",
    "type",
    "true",
    "false",
    "test",
    "[",
    "sort",
    "uniq",
    "cut",
    "tr",
    "diff",
    "cmp",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "readelf",
    "objdump",
    "nm",
    "size",
    "strings",
    "hexdump",
    "xxd",
    "od",
    "realpath",
    "dirname",
    "basename",
    "date",
    "uname",
    "column",
    "less",
    "more",
    "nl",
    "fold",
    "comm",
    "jq",
    "sleep",
];

const DEV_COMMANDS: &[&str] = &[
    "make",
    "gmake",
    "bmake",
    "cmake",
    "ctest",
    "ninja",
    "meson",
    "rustc",
    "rustfmt",
    "gcc",
    "g++",
    "cc",
    "c++",
    "clang",
    "clang++",
    "cpp",
    "ld",
    "ld.lld",
    "lld",
    "as",
    "nasm",
    "yasm",
    "ar",
    "ranlib",
    "objcopy",
    "strip",
    "clang-format",
    "clang-tidy",
    "cppcheck",
    "ctags",
    "bear",
    "valgrind",
    "mkdir",
    "touch",
    "cp",
    "mv",
    "ln",
    "patch",
    "tee",
    "xz",
    "gzip",
    "gunzip",
    "unzip",
    "zip",
    "pytest",
    "chmod",
    "pkg-config",
    "sdcc",
    "iverilog",
    "verilator",
    "ghdl",
    "gfortran",
    "addr2line",
    "c++filt",
];

const CROSS_TOOLS: &[&str] = &[
    "gcc",
    "g++",
    "as",
    "ld",
    "objdump",
    "objcopy",
    "size",
    "nm",
    "readelf",
    "strip",
    "ar",
    "ranlib",
    "addr2line",
    "cpp",
];

const HARDWARE: &[&str] = &[
    "openocd",
    "st-flash",
    "st-util",
    "avrdude",
    "esptool",
    "esptool.py",
    "dfu-util",
    "picotool",
    "probe-rs",
    "pyocd",
    "nrfjprog",
    "JLinkExe",
    "JLinkGDBServer",
    "stm32flash",
    "teensy_loader_cli",
    "minicom",
    "screen",
    "picocom",
    "stty",
    "idf.py",
    "uf2conv.py",
    "bossac",
    "flashrom",
    "cargo-flash",
    "cargo-embed",
    "espflash",
    "mpremote",
    "ampy",
    "tio",
    "cu",
    "nrfutil",
    "wchisp",
    "st-info",
    "JLinkRTTClient",
    "STM32_Programmer_CLI",
    "blackmagic",
];

/// Build tools whose targets may flash, install or debug.
const BUILD_TOOLS: &[&str] = &[
    "make", "gmake", "bmake", "ninja", "cmake", "ctest", "meson", "cargo", "zig", "go",
];

/// Programs a build may be told to use without asking (`CC=clang`).
const COMPILERS: &[&str] = &[
    "gcc", "g++", "cc", "c++", "clang", "clang++", "cpp", "tcc", "sdcc", "gfortran", "rustc",
    "rustdoc", "ld", "ld.lld", "lld", "mold", "gold", "as", "nasm", "yasm", "ar", "ranlib",
    "objcopy", "objdump", "nm", "strip", "size",
];

const NETWORK: &[&str] = &[
    "curl", "wget", "ssh", "scp", "sftp", "rsync", "nc", "ncat", "netcat", "telnet", "ftp", "pip",
    "pip3", "pipx", "npm", "npx", "pnpm", "yarn", "apt", "apt-get", "pacman", "dnf", "yum", "brew",
    "docker", "podman", "gh", "rustup", "conda", "uv",
];

const PRIVILEGE: &[&str] = &[
    "sudo",
    "su",
    "doas",
    "pkexec",
    "chown",
    "chgrp",
    "mount",
    "umount",
    "systemctl",
    "service",
    "kill",
    "pkill",
    "killall",
    "reboot",
    "shutdown",
    "modprobe",
    "insmod",
    "rmmod",
    "setcap",
    "crontab",
    "useradd",
    "passwd",
];

const DESTRUCTIVE: &[&str] = &[
    "rm", "rmdir", "shred", "dd", "truncate", "wipefs", "fdisk", "parted", "unlink",
];

const SHELLS: &[&str] = &[
    "bash", "sh", "zsh", "fish", "dash", "ksh", "eval", "exec", "source", ".", "xargs", "nohup",
    "setsid", "script", "expect", "perl", "ruby", "node", "env", "printenv", "export",
];

const WRAPPERS: &[&str] = &[
    "time", "nice", "timeout", "command", "stdbuf", "ionice", "valgrind", "bear",
];

/// Commands that run code given in their arguments: never covered by "allow similar" once they
/// needed approval.
const INTERPRETERS: &[&str] = &[
    "python", "python3", "awk", "gawk", "sed", "gdb", "lldb", "tar", "go", "cmake", "git", "find",
    "zip",
];

/// The only variables a command may set for itself without approval (plus `LC_*`).
const SAFE_ENV: &[&str] = &[
    "CARGO_INCREMENTAL",
    "CARGO_TERM_COLOR",
    "CI",
    "CLICOLOR",
    "CLICOLOR_FORCE",
    "COLUMNS",
    "FORCE_COLOR",
    "LANG",
    "LANGUAGE",
    "LINES",
    "NO_COLOR",
    "RUST_BACKTRACE",
    "RUST_LOG",
    "RUST_TEST_THREADS",
    "TERM",
    "TZ",
];

const SYSTEM_BIN: &[&str] = &[
    "/bin/",
    "/sbin/",
    "/usr/bin/",
    "/usr/sbin/",
    "/usr/local/bin/",
];

/// A shell token: a word (quotes removed) or an operator.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    /// A word the shell rewrites before the program sees it (`$`, `{}`, globs, `#` inside a word).
    Expand(String),
    /// `&&`, `||`, `;`, newline.
    Sep,
    /// `|`, `|&`, `&`: the neighbouring command runs in a subshell.
    Pipe,
    /// `>`, `>>`, `2>`, `&>`, `<` (the next word is a path).
    Redirect(bool),
}

/// Split a command line into words like a POSIX shell would (no expansion).
/// `None` when it uses features the rules cannot see through (command
/// substitution, process substitution, unterminated quotes, here-documents).
fn tokenize(cmd: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut expands = false;
    let mut quoted = false;
    let mut mixed = false;
    let mut chars = cmd.chars().peekable();
    let meta = |c: char| matches!(c, '*' | '?' | '[' | ']');
    let mut flush = |word: &mut String,
                     in_word: &mut bool,
                     expands: &mut bool,
                     quoted: &mut bool,
                     out: &mut Vec<Token>| {
        if *in_word {
            mixed |= *quoted && *expands && word.contains(['*', '?', '[']);
            let text = std::mem::take(word);
            // `{`, `[[`, `]` … on their own are shell grammar, not patterns.
            let grammar = matches!(text.as_str(), "{" | "}" | "{}" | "[" | "]" | "[[" | "]]");
            out.push(if *expands && !grammar {
                Token::Expand(text)
            } else {
                Token::Word(text)
            });
            *in_word = false;
        }
        *expands = false;
        *quoted = false;
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => {
                            quoted |= meta(c);
                            word.push(c);
                        }
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        // Only these are escaped; elsewhere the backslash stays.
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        '`' => return None,
                        '$' if chars.peek() == Some(&'(') => return None,
                        '$' => {
                            expands = true;
                            word.push('$');
                        }
                        c => {
                            quoted |= meta(c);
                            word.push(c);
                        }
                    }
                }
            }
            // A backslash before a newline joins the lines and is not part of any word.
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(c) => {
                    in_word = true;
                    quoted |= meta(c);
                    word.push(c);
                }
            },
            // A comment runs to the end of the line; a trailing backslash does not extend it.
            '#' if !in_word => while chars.next_if(|c| *c != '\n').is_some() {},
            '`' => return None,
            // `$'…'` and `$"…"` have their own quoting rules.
            '$' if matches!(chars.peek(), Some('(' | '\'' | '"')) => return None,
            '<' | '>' if chars.peek() == Some(&'(') => return None,
            ' ' | '\t' => flush(&mut word, &mut in_word, &mut expands, &mut quoted, &mut out),
            '\n' | ';' => {
                flush(&mut word, &mut in_word, &mut expands, &mut quoted, &mut out);
                out.push(Token::Sep);
            }
            '&' | '|' => {
                if c == '&' && matches!(out.last(), Some(Token::Redirect(_))) && !in_word {
                    return None;
                }
                flush(&mut word, &mut in_word, &mut expands, &mut quoted, &mut out);
                if c == '&' && chars.next_if_eq(&'>').is_some() {
                    chars.next_if_eq(&'>');
                    out.push(Token::Redirect(true));
                } else if chars.next_if_eq(&c).is_some() {
                    out.push(Token::Sep);
                } else {
                    if c == '|' {
                        chars.next_if_eq(&'&');
                    }
                    out.push(Token::Pipe);
                }
            }
            '>' | '<' => {
                if c == '<' && chars.peek() == Some(&'<') {
                    return None; // here-document / here-string
                }
                // `2>` / `1>`: drop the descriptor number
                if in_word && word.chars().all(|d| d.is_ascii_digit()) {
                    word.clear();
                    in_word = false;
                }
                flush(&mut word, &mut in_word, &mut expands, &mut quoted, &mut out);
                if c == '>' {
                    chars.next_if_eq(&'>');
                    chars.next_if_eq(&'|');
                }
                // `>&2` and `>&-` duplicate a descriptor; `>&file` writes to a file.
                if chars.next_if_eq(&'&').is_some() {
                    let mut rest = chars.clone();
                    let mut descriptor = 0;
                    while rest.next_if(|c| c.is_ascii_digit() || *c == '-').is_some() {
                        descriptor += 1;
                    }
                    if descriptor > 0 && rest.peek().is_none_or(|c| " \t\n;&|<>)".contains(*c)) {
                        chars = rest;
                        continue;
                    }
                }
                out.push(Token::Redirect(c == '>'));
            }
            c => {
                // Parentheses: subshells, and `<(` split by a line continuation.
                expands |= matches!(c, '$' | '{' | '}' | '*' | '?' | '[' | '#' | '(' | ')');
                in_word = true;
                word.push(c);
            }
        }
    }
    flush(&mut word, &mut in_word, &mut expands, &mut quoted, &mut out);
    (!mixed).then_some(out)
}

/// Why a command line cannot be taken apart.
fn opaque(cmd: &str) -> String {
    let what = if cmd.contains("$(") || cmd.contains('`') {
        "command substitution ($(…) or backticks) runs another command"
    } else if cmd.contains("<<") {
        "a here-document cannot be inspected"
    } else if cmd.contains("<(") || cmd.contains(">(") {
        "process substitution runs another command"
    } else {
        "the quoting is unbalanced or too unusual to take apart"
    };
    what.to_string()
}

fn is_device(word: &str) -> bool {
    [
        "/dev/tty",
        "/dev/cua",
        "/dev/serial",
        "/dev/hidraw",
        "/dev/bus/usb",
        "/dev/sd",
        "/dev/mem",
    ]
    .iter()
    .any(|d| word.contains(d))
}

/// Whether the words of a target or program name say it flashes or debugs a device.
fn hardware_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.split(['-', '_', ':']).any(|part| {
        matches!(
            part,
            "flash"
                | "flasher"
                | "upload"
                | "program"
                | "erase"
                | "burn"
                | "fuse"
                | "fuses"
                | "dfu"
                | "openocd"
                | "gdb"
                | "gdbserver"
                | "jtag"
                | "swd"
                | "monitor"
                | "isp"
                | "debug"
        )
    })
}

fn is_debugger(name: &str) -> bool {
    matches!(name, "gdb" | "lldb" | "gdbserver" | "gdb-multiarch") || name.ends_with("-gdb")
}

/// A compiler or binary tool by name, including cross (`arm-none-eabi-gcc`) and versioned
/// (`clang-18`) ones.
fn is_compiler(name: &str) -> bool {
    let name = match name.rsplit_once('-') {
        Some((base, version)) if version.chars().all(|c| c.is_ascii_digit() || c == '.') => base,
        _ => name,
    };
    COMPILERS.contains(&name)
        || name.rsplit_once('-').is_some_and(|(prefix, tool)| {
            prefix.matches('-').count() >= 1 && CROSS_TOOLS.contains(&tool)
        })
}

/// Whether a short option cluster (`-rL`) contains `letter`.
fn short_flag(args: &[String], letter: char) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter))
}

/// `NAME=value` given to a build tool that chooses which program the build runs.
fn program_override(arg: &str) -> Option<&str> {
    let arg = arg.strip_prefix("-D").unwrap_or(arg);
    let (name, value) = arg.split_once('=')?;
    let name = name.split(':').next().unwrap_or(name);
    let name = name.trim_end_matches(['+', '?', ':']);
    if matches!(
        name,
        "MAKEFLAGS" | "MAKEFILES" | ".SHELLFLAGS" | "RUSTC_WRAPPER"
    ) {
        return Some(name);
    }
    let selects = matches!(
        name,
        "CC" | "CXX"
            | "CPP"
            | "LD"
            | "AS"
            | "AR"
            | "NM"
            | "RANLIB"
            | "STRIP"
            | "OBJCOPY"
            | "OBJDUMP"
            | "SHELL"
            | "MAKE"
            | "RUSTC"
            | "RUSTDOC"
            | "CARGO"
            | "FC"
            | "HOSTCC"
            | "HOSTCXX"
            | "CROSS_COMPILE"
            | "CMAKE_MAKE_PROGRAM"
            | "CMAKE_LINKER"
    ) || (name.starts_with("CMAKE_")
        && (name.ends_with("_COMPILER") || name.ends_with("_COMPILER_LAUNCHER")));
    if !selects {
        return None;
    }
    let known = value.split_whitespace().all(|w| {
        let installed =
            !w.contains('/') || ["/usr/", "/opt/", "/bin/"].iter().any(|d| w.starts_with(d));
        let base = w.rsplit('/').next().unwrap_or(w);
        w.starts_with('-')
            || (installed
                && (is_compiler(base)
                    || matches!(
                        base,
                        "ccache" | "sccache" | "sh" | "bash" | "make" | "gmake" | "ninja" | "cargo"
                    )
                    || (name == "CROSS_COMPILE" && base.ends_with('-') || base.is_empty())))
    });
    (!known).then_some(name)
}

/// Whether `name` matches one component of a shell pattern.
fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if p.get(pi) == Some(&'*') {
            star = Some((pi, ni));
            pi += 1;
            continue;
        }
        if let Some(next) = match_one(&p, pi, n[ni]) {
            pi = next;
            ni += 1;
            continue;
        }
        let Some((at, from)) = star else {
            return false;
        };
        pi = at + 1;
        ni = from + 1;
        star = Some((at, from + 1));
    }
    p.iter().skip(pi).all(|c| *c == '*')
}

/// Match `c` against the pattern element at `i`; the index after that element.
fn match_one(p: &[char], i: usize, c: char) -> Option<usize> {
    match *p.get(i)? {
        '?' => Some(i + 1),
        '[' => {
            let negated = matches!(p.get(i + 1), Some('!' | '^'));
            let start = i + 1 + usize::from(negated);
            // A `]` right after the opening bracket is a member.
            let Some(end) = (start + 1..p.len()).find(|j| p[*j] == ']') else {
                return (c == '[').then_some(i + 1);
            };
            let mut found = false;
            let mut j = start;
            while j < end {
                if j + 2 < end && p[j + 1] == '-' {
                    found |= p[j] <= c && c <= p[j + 2];
                    j += 3;
                } else {
                    found |= p[j] == c;
                    j += 1;
                }
            }
            (found != negated).then_some(end + 1)
        }
        literal => (literal == c).then_some(i + 1),
    }
}

/// The existing paths a pattern expands to in `cwd`, as a shell without `dotglob` would.
/// `None` when there are too many or a name is not UTF-8.
fn expand(cwd: &Path, pattern: &str) -> Option<Vec<String>> {
    let mut found = vec![String::new()];
    for (i, part) in pattern.split('/').enumerate() {
        let mut next = Vec::new();
        for prefix in &found {
            let join = |name: &str| match i {
                0 => name.to_string(),
                _ => format!("{prefix}/{name}"),
            };
            if !part.contains(['*', '?', '[']) {
                next.push(join(part));
                continue;
            }
            let dir = match i {
                0 => cwd.to_path_buf(),
                _ if prefix.is_empty() => PathBuf::from("/"),
                _ => cwd.join(prefix),
            };
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().into_string().ok()?;
                if !name.starts_with('.') && glob_match(part, &name) {
                    next.push(join(&name));
                }
                if next.len() > MAX_MATCHES {
                    return None;
                }
            }
        }
        found = next;
    }
    found.retain(|p| cwd.join(p).symlink_metadata().is_ok());
    found.sort();
    Some(found)
}

/// Lexically normalise `path` against `base` (no filesystem access).
fn normalize(base: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The location `path` names: symlinks (dangling ones too) are followed component by component
/// and `..` applies to what has been resolved so far, as in the kernel. `None` for a symlink loop.
fn resolve(path: &Path) -> Option<PathBuf> {
    let mut todo: Vec<PathBuf> = path
        .components()
        .rev()
        .map(|c| PathBuf::from(c.as_os_str()))
        .collect();
    let mut out = PathBuf::new();
    let mut links = 0;
    while let Some(part) = todo.pop() {
        match part.components().next() {
            Some(Component::CurDir) | None => {}
            Some(Component::ParentDir) => {
                out.pop();
            }
            Some(Component::Normal(name)) => {
                out.push(name);
                if let Ok(target) = std::fs::read_link(&out) {
                    links += 1;
                    if links > 40 {
                        return None;
                    }
                    // A relative target starts where the link is; an absolute one replaces `out`.
                    out.pop();
                    todo.extend(
                        target
                            .components()
                            .rev()
                            .map(|c| PathBuf::from(c.as_os_str())),
                    );
                }
            }
            Some(root) => out.push(root.as_os_str()),
        }
    }
    Some(out)
}

/// Whether a pattern can name something that listing its directories would not show.
fn glob_escapes(word: &str) -> bool {
    let parts: Vec<&str> = word.split('/').collect();
    let glob = |p: &str| p.contains(['*', '?', '[']);
    let any = parts.iter().any(|p| glob(p));
    // `.*` can match `..`.
    parts.iter().any(|p| glob(p) && p.starts_with('.')) || (any && parts.contains(&".."))
}

fn looks_like_path(word: &str) -> bool {
    word.starts_with('/')
        || word.starts_with('~')
        || word == ".."
        || word.starts_with("../")
        || word.contains("/../")
        || word.ends_with("/..")
}

impl Rules {
    /// Rules for `workspace` (made absolute and resolved). `allow` adds
    /// command names that count as ordinary development.
    pub fn new(policy: Policy, workspace: &Path, allow: &[String]) -> Self {
        let workspace = normalize(&std::env::current_dir().unwrap_or_default(), workspace);
        let workspace = resolve(&workspace).unwrap_or(workspace);
        Self {
            policy,
            workspace,
            allow: allow.to_vec(),
        }
    }

    /// The workspace root.
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Classify a path given by an agent (relative paths are relative to `cwd`).
    pub fn path(&self, cwd: &Path, path: &str) -> PathClass {
        if path.starts_with('~') {
            return PathClass::Outside;
        }
        // Shells and editors differ on whether `..` applies before or after a symlink is
        // followed, so both readings must stay inside.
        let lexical = self.resolved(&normalize(cwd, Path::new(path)));
        match lexical {
            PathClass::Inside => self.resolved(&cwd.join(path)),
            other => other,
        }
    }

    fn resolved(&self, path: &Path) -> PathClass {
        let Some(p) = resolve(path) else {
            return PathClass::Outside;
        };
        let Ok(rel) = p.strip_prefix(&self.workspace) else {
            return PathClass::Outside;
        };
        let names: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        if names.iter().any(|n| n == ".git") {
            return PathClass::Sensitive("Git internals (.git)".into());
        }
        if let Some(name) = names.last() {
            let lower = name.to_ascii_lowercase();
            if lower == ".env" || lower.starts_with(".env.") {
                return PathClass::Sensitive(format!("{name} usually holds secrets"));
            }
            if [".pem", ".key", ".p12", ".pfx", ".keystore"]
                .iter()
                .any(|e| lower.ends_with(e))
                || lower.starts_with("id_rsa")
                || lower.starts_with("id_ed25519")
                || lower == "credentials.toml"
                || lower == ".netrc"
            {
                return PathClass::Sensitive(format!("{name} looks like a key or credential"));
            }
        }
        PathClass::Inside
    }

    fn path_issue(&self, cwd: &Path, word: &str) -> Option<String> {
        if ["/dev/null", "/dev/stdout", "/dev/stderr", "/dev/zero"].contains(&word) {
            return None;
        }
        match self.path(cwd, word) {
            PathClass::Inside => None,
            PathClass::Sensitive(why) => Some(why),
            PathClass::Outside => Some(format!("{word} is outside the workspace")),
        }
    }

    /// Why an argument word needs approval: a path outside the workspace or a
    /// sensitive file (`.env`, `.git`, keys, or a symlink escaping the
    /// workspace). Unquoted variables are refused earlier, as expansions.
    fn word_issue(&self, cwd: &Path, word: &str) -> Option<String> {
        if word.contains("$HOME") || word.contains("${HOME") {
            return Some(format!("{word} points into the home directory"));
        }
        if word.is_empty() {
            return None;
        }
        if looks_like_path(word) || !word.starts_with('-') {
            return self.path_issue(cwd, word);
        }
        None
    }

    /// Why writing `word` needs approval although it is inside the workspace: it configures an
    /// agent, so the next run could obey it.
    fn agent_config(&self, cwd: &Path, word: &str) -> Option<String> {
        let path = resolve(&normalize(cwd, Path::new(word)))?;
        let names: Vec<&str> = path
            .strip_prefix(&self.workspace)
            .ok()?
            .iter()
            .filter_map(|c| c.to_str())
            .collect();
        let config = names.last() == Some(&".mcp.json")
            || names.iter().enumerate().any(|(i, n)| {
                matches!(*n, ".claude" | ".codex" | ".gemini" | ".agents" | ".agent")
                    && names.get(i + 1).is_none_or(|next| {
                        next.starts_with("settings")
                            || matches!(
                                *next,
                                "config.toml"
                                    | "hooks.json"
                                    | "hooks"
                                    | "mcp_config.json"
                                    | "rules"
                            )
                    })
            });
        config.then(|| format!("{word} configures agents (hooks, permissions, MCP servers)"))
    }

    /// The names `pattern` expands to, each checked like a written argument.
    fn glob(&self, cwd: &Path, pattern: &str) -> Result<Vec<String>, String> {
        if pattern.contains("**") || pattern.contains("[:") || pattern.contains("[=") {
            return Err(format!("{pattern} is a pattern the rules cannot check"));
        }
        let matches = expand(cwd, pattern)
            .ok_or_else(|| format!("{pattern} matches too many names to check"))?;
        for name in &matches {
            if name.starts_with('-') {
                return Err(format!(
                    "{pattern} matches {name}, which would be read as an option"
                ));
            }
            if let Some(why) = self.word_issue(cwd, name) {
                return Err(format!("{pattern} matches {name}: {why}"));
            }
        }
        Ok(matches)
    }

    /// Classify a shell command line.
    pub fn command(&self, cmd: &str) -> CommandClass {
        let Some(tokens) = tokenize(cmd) else {
            return CommandClass::Sensitive(opaque(cmd));
        };
        let compound = tokens
            .split(|t| matches!(t, Token::Sep | Token::Pipe))
            .filter(|s| !s.is_empty())
            .count()
            > 1;
        let mut cwd = self.workspace.clone();
        let mut worst = CommandClass::Read;
        let mut start = 0;
        let mut after_pipe = false;
        // Whether an earlier part of the line may have created or replaced files.
        let mut changed = false;
        for end in 0..=tokens.len() {
            if !matches!(tokens.get(end), None | Some(Token::Sep | Token::Pipe)) {
                continue;
            }
            let piped = after_pipe || tokens.get(end) == Some(&Token::Pipe);
            after_pipe = tokens.get(end) == Some(&Token::Pipe);
            // The words as the program receives them, and as they were written.
            let mut words = Vec::new();
            let mut written = Vec::new();
            let mut globbed = false;
            // A word with `#`, which some shells treat as a pattern operator.
            let mut odd = None;
            let mut class = CommandClass::Read;
            let mut iter = tokens[start..end].iter();
            start = end + 1;
            while let Some(t) = iter.next() {
                match t {
                    Token::Word(w) => {
                        words.push(w.clone());
                        written.push(w.as_str());
                    }
                    Token::Expand(w) => {
                        written.push(w.as_str());
                        if w.contains(['$', '{', '}', '(', ')']) || glob_escapes(w) {
                            let why = if w.starts_with('(') || w.ends_with(')') {
                                format!(
                                    "{w} is part of a subshell ( … ), which cannot be inspected"
                                )
                            } else {
                                format!("{w} is expanded by the shell and could name anything")
                            };
                            raise(CommandClass::Sensitive(why), &mut class);
                        } else if w.contains(['*', '?', '[']) {
                            match self.glob(&cwd, w) {
                                Ok(matches) if !matches.is_empty() => {
                                    globbed = true;
                                    words.extend(matches);
                                    continue;
                                }
                                Ok(_) => {}
                                Err(why) => raise(CommandClass::Sensitive(why), &mut class),
                            }
                        } else {
                            odd = Some(w);
                        }
                        words.push(w.clone());
                    }
                    Token::Redirect(write) => {
                        let Some(Token::Word(target)) = iter.next() else {
                            raise(
                                CommandClass::Sensitive(
                                    "redirection to a missing or expanded name".into(),
                                ),
                                &mut class,
                            );
                            continue;
                        };
                        written.push(if *write { ">" } else { "<" });
                        written.push(target.as_str());
                        if target == "/dev/null" {
                            continue;
                        }
                        if is_device(target) {
                            raise(
                                CommandClass::Sensitive(format!(
                                    "{target} is a device of {HARDWARE_MARK}"
                                )),
                                &mut class,
                            );
                        } else if let Some(why) = self.path_issue(&cwd, target) {
                            raise(CommandClass::Sensitive(why), &mut class);
                        } else if *write {
                            match self.agent_config(&cwd, target) {
                                Some(why) => raise(CommandClass::Sensitive(why), &mut class),
                                None => raise(CommandClass::Dev, &mut class),
                            }
                        }
                    }
                    Token::Sep | Token::Pipe => {}
                }
            }
            let program = words.iter().find(|w| {
                ![
                    "do", "then", "else", "elif", "if", "while", "until", "!", "{", "time",
                ]
                .contains(&w.as_str())
            });
            let program = program
                .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
                .unwrap_or_default();
            if piped && (program == "cd" || program == "pushd") {
                raise(
                    CommandClass::Sensitive("cd inside a pipeline or background job".into()),
                    &mut class,
                );
            }
            let at = cwd.clone();
            raise(self.segment(&mut cwd, &words), &mut class);
            if let (CommandClass::Read, Some(w)) = (&class, odd) {
                class = CommandClass::Sensitive(format!("{w} may be a shell pattern"));
            }
            if class != CommandClass::Read {
                if let Some(why) = words.iter().skip(1).find_map(|w| self.agent_config(&at, w)) {
                    raise(CommandClass::Sensitive(why), &mut class);
                }
                let links = (program == "ln" || program == "cp")
                    && (short_flag(&words, 's')
                        || words.iter().any(|w| w.starts_with("--symbolic")));
                if compound && links {
                    raise(
                        CommandClass::Sensitive(
                            "creates a symbolic link that later commands could follow".into(),
                        ),
                        &mut class,
                    );
                }
                if globbed && changed {
                    raise(
                        CommandClass::Sensitive(
                            "the pattern is expanded after an earlier command may have changed the files"
                                .into(),
                        ),
                        &mut class,
                    );
                }
                changed |= program != "mkdir" && program != "touch";
            }
            if let (true, CommandClass::Sensitive(why)) = (compound, &mut class) {
                let mut part: String = written.join(" ").chars().take(80).collect();
                if part.len() < written.join(" ").len() {
                    part.push('…');
                }
                *why = format!("in `{part}`: {why}");
            }
            raise(class, &mut worst);
        }
        worst
    }

    fn segment(&self, cwd: &mut PathBuf, words: &[String]) -> CommandClass {
        if let Some(w) = words.iter().find(|w| is_device(w)) {
            return CommandClass::Sensitive(format!("{w} is a device of {HARDWARE_MARK}"));
        }
        let mut i = 0;
        // Shell grammar around commands: `for x in a b; do …; done`, `if …; then …; fi`
        while let Some(w) = words.get(i) {
            match w.as_str() {
                "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "{" | "time" => {
                    i += 1
                }
                "done" | "fi" | "}" if words.len() == i + 1 => return CommandClass::Read,
                "for" | "select" => {
                    // `for PATH in …` would change a variable that is already exported.
                    if let Some(name) = words.get(i + 1) {
                        if !name.chars().any(|c| c.is_ascii_lowercase()) {
                            return CommandClass::Sensitive(format!("changes {name}"));
                        }
                    }
                    // The loop list is data, but it must not name outside paths.
                    for a in words.iter().skip(i + 1) {
                        if let Some(why) = self.word_issue(cwd, a) {
                            return CommandClass::Sensitive(why);
                        }
                    }
                    return CommandClass::Read;
                }
                "case" | "function" | "(" | "((" | "[[" => {
                    return CommandClass::Sensitive(format!("shell '{w}' construct"))
                }
                _ => break,
            }
        }
        // Leading `NAME=value` assignments
        while let Some(w) = words.get(i) {
            let Some(name) = assigned_name(w) else {
                break;
            };
            if !safe_env(name) {
                return CommandClass::Sensitive(format!("changes {name}"));
            }
            i += 1;
        }
        // Harmless wrappers: classify what they run
        while let Some(w) = words.get(i) {
            if !WRAPPERS.contains(&w.as_str()) {
                break;
            }
            i += 1;
            while let Some(a) = words.get(i).filter(|a| {
                a.starts_with('-')
                    || (w == "timeout" && a.chars().next().is_some_and(|c| c.is_ascii_digit()))
            }) {
                if let Some((_, value)) = a.split_once('=') {
                    if let Some(why) = self.word_issue(cwd, value) {
                        return CommandClass::Sensitive(why);
                    }
                }
                i += 1;
            }
        }
        let Some(program) = words.get(i) else {
            return CommandClass::Read;
        };
        let args = &words[i + 1..];
        let name = program.rsplit('/').next().unwrap_or(program).to_string();
        // Paths in arguments (also `-I/x`, `--out=/x`, `-o/x`)
        let mut options = true;
        for a in args {
            if options && a == "--" {
                options = false;
                continue;
            }
            let candidate = if options && a.starts_with('-') {
                match (a.find('='), a.find('/')) {
                    (Some(eq), _) => &a[eq + 1..],
                    (None, Some(slash)) if slash <= 3 => &a[slash..],
                    _ => continue,
                }
            } else {
                a.as_str()
            };
            let issue = if options {
                self.word_issue(cwd, candidate)
            } else {
                self.path_issue(cwd, candidate)
            };
            if let Some(why) = issue {
                return CommandClass::Sensitive(why);
            }
        }
        if name == "cd" || name == "pushd" {
            if args.first().is_some_and(|a| a.starts_with('-')) {
                return CommandClass::Sensitive(format!("{name} to a remembered directory"));
            }
            return match args.first() {
                Some(dir) => match self.path_issue(cwd, dir) {
                    Some(why) => CommandClass::Sensitive(why),
                    None => {
                        *cwd = normalize(cwd, Path::new(dir));
                        CommandClass::Read
                    }
                },
                None => CommandClass::Sensitive("cd to the home directory".into()),
            };
        }
        let has = |flag: &str| args.iter().any(|a| a == flag);
        let sub = args
            .iter()
            .find(|a| !a.starts_with('-'))
            .map(String::as_str);
        if PRIVILEGE.contains(&name.as_str()) {
            return CommandClass::Sensitive(format!(
                "{name} needs privileges or affects other processes"
            ));
        }
        if DESTRUCTIVE.contains(&name.as_str()) || name.starts_with("mkfs") {
            return CommandClass::Sensitive(format!("{name} deletes or overwrites data"));
        }
        if NETWORK.contains(&name.as_str()) {
            return CommandClass::Sensitive(format!(
                "{name} uses the network or installs software"
            ));
        }
        if HARDWARE.contains(&name.as_str()) {
            return CommandClass::Sensitive(format!("{name} talks to {HARDWARE_MARK}"));
        }
        if is_debugger(&name) {
            return CommandClass::Sensitive(format!(
                "{name} is a debugger that can control {HARDWARE_MARK}"
            ));
        }
        if SHELLS.contains(&name.as_str()) {
            if (name == "env" || name == "printenv") && args.is_empty() {
                return CommandClass::Sensitive(
                    "prints the environment (it may hold secrets)".into(),
                );
            }
            return CommandClass::Sensitive(format!(
                "{name} runs commands the rules cannot inspect"
            ));
        }
        let system =
            !program.contains('/') || SYSTEM_BIN.iter().any(|d| *program == format!("{d}{name}"));
        if !system {
            // A program inside the workspace (`./app`, `build/test_runner`), whatever its name.
            if self.path_issue(cwd, program).is_none() {
                let stem = name.split('.').next().unwrap_or(&name);
                if hardware_name(stem) && !stem.to_ascii_lowercase().contains("test") {
                    return CommandClass::Sensitive(format!(
                        "{program} by its name flashes or debugs {HARDWARE_MARK}"
                    ));
                }
                return CommandClass::Dev;
            }
            // Elsewhere, only compilers and tools installed under /opt or /usr.
            let installed = normalize(cwd, Path::new(program));
            if !(installed.starts_with("/opt") || installed.starts_with("/usr"))
                || READ_COMMANDS.contains(&name.as_str())
            {
                return CommandClass::Sensitive(format!("{program} is outside the workspace"));
            }
        }
        if let Some(why) = self.build_issue(cwd, &name, args) {
            return CommandClass::Sensitive(why);
        }
        match name.as_str() {
            "git" => return git(args),
            "embed" => return embed_command(args),
            "cargo" => {
                if matches!(sub, Some("flash" | "embed")) {
                    return CommandClass::Sensitive(format!(
                        "cargo {} talks to {HARDWARE_MARK}",
                        sub.unwrap_or_default()
                    ));
                }
                if matches!(sub, Some("run" | "r" | "test" | "t" | "bench" | "nextest"))
                    && self.cargo_runner(cwd)
                {
                    return CommandClass::Sensitive(format!(
                        "cargo {} starts the runner set in .cargo/config, which may flash or debug {HARDWARE_MARK}",
                        sub.unwrap_or_default()
                    ));
                }
                return match sub {
                    Some(
                        "build" | "b" | "check" | "c" | "test" | "t" | "run" | "r" | "clippy"
                        | "fmt" | "doc" | "bench" | "clean" | "tree" | "metadata" | "expand"
                        | "nextest",
                    ) => CommandClass::Dev,
                    Some("version") => CommandClass::Read,
                    None if args.iter().all(|a| {
                        ["--version", "-V", "--list", "--help", "-h"].contains(&a.as_str())
                    }) =>
                    {
                        CommandClass::Read
                    }
                    Some(s) => CommandClass::Sensitive(format!(
                        "cargo {s} may use the network or change global state"
                    )),
                    None => CommandClass::Sensitive("cargo with unrecognised options".into()),
                };
            }
            "zig" => {
                return match sub {
                    Some(
                        "build" | "test" | "run" | "fmt" | "cc" | "c++" | "ast-check"
                        | "translate-c" | "build-exe" | "build-obj" | "build-lib" | "objcopy"
                        | "ar" | "env" | "version" | "targets",
                    ) => CommandClass::Dev,
                    Some(s) => CommandClass::Sensitive(format!("zig {s} may use the network")),
                    None => CommandClass::Read,
                }
            }
            "find" => {
                if args.iter().any(|a| {
                    [
                        "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprintf",
                        "-fls",
                    ]
                    .contains(&a.as_str())
                }) {
                    return CommandClass::Sensitive("find with -delete/-exec".into());
                }
                return match unknown_find_option(args) {
                    None => CommandClass::Read,
                    Some(a) => {
                        CommandClass::Sensitive(format!("find {a} is not on the read-only list"))
                    }
                };
            }
            "sed" if !self.allow.contains(&name) => return sed(args),
            "python" | "python3" if !self.allow.contains(&name) => return python(&name, args),
            "go" if !self.allow.contains(&name) => return go(args),
            "cmake"
                if args
                    .iter()
                    .any(|a| a.starts_with("-P") || a.starts_with("-E")) =>
            {
                return CommandClass::Sensitive(
                    "cmake -P/-E runs scripts or arbitrary file commands".into(),
                )
            }
            "zip"
                if args
                    .iter()
                    .any(|a| a.starts_with("-T") || a.starts_with("--unzip-command")) =>
            {
                return CommandClass::Sensitive("zip -T can run another program".into())
            }
            "chmod" if has("-R") => return CommandClass::Sensitive("recursive chmod".into()),
            _ => {}
        }
        if READ_COMMANDS.contains(&name.as_str()) {
            return match self.read_command(cwd, &name, args) {
                Some(why) if !self.allow.contains(&name) => CommandClass::Sensitive(why),
                Some(_) => CommandClass::Dev,
                None => CommandClass::Read,
            };
        }
        if DEV_COMMANDS.contains(&name.as_str()) || self.allow.contains(&name) {
            return CommandClass::Dev;
        }
        // Cross toolchains: arm-none-eabi-gcc, riscv64-unknown-elf-objdump, …
        if let Some((_, tool)) = name.rsplit_once('-') {
            if name.matches('-').count() >= 2 && CROSS_TOOLS.contains(&tool) {
                return CommandClass::Dev;
            }
        }
        if name.starts_with("qemu-") {
            return CommandClass::Dev;
        }
        CommandClass::Sensitive(format!("{name} is not on the development allow list"))
    }

    fn cargo_runner(&self, cwd: &Path) -> bool {
        cwd.ancestors()
            .take_while(|dir| dir.starts_with(&self.workspace))
            .flat_map(|dir| [dir.join(".cargo/config.toml"), dir.join(".cargo/config")])
            .filter(|p| p.is_file())
            .any(|p| std::fs::read_to_string(p).map_or(true, |text| text.contains("runner")))
    }

    /// Arguments that make an ordinary build command flash or install, or run a program of the
    /// caller's choosing, or follow symbolic links out of the workspace.
    fn build_issue(&self, cwd: &Path, name: &str, args: &[String]) -> Option<String> {
        let positionals = || {
            args.iter()
                .map(String::as_str)
                .filter(|a| !a.starts_with('-') && !a.contains('='))
        };
        let targets: Vec<&str> = match name {
            "make" | "gmake" | "bmake" | "ninja" => positionals().collect(),
            "zig" if args.first().is_some_and(|a| a == "build") => positionals().skip(1).collect(),
            "meson" => positionals().take(1).collect(),
            "cmake" => {
                let mut named = Vec::new();
                let mut taking = false;
                for a in args {
                    if a == "--install" {
                        named.push("install");
                    }
                    if let Some(t) = a.strip_prefix("--target=") {
                        named.push(t);
                    }
                    if a.starts_with('-') {
                        taking = a == "--target" || a == "-t";
                    } else if taking {
                        named.push(a);
                    }
                }
                named
            }
            _ => Vec::new(),
        };
        for target in targets {
            // Names with a path or an extension are files to build.
            if target.contains(['/', '.']) {
                continue;
            }
            if hardware_name(target) {
                return Some(format!(
                    "the {target} target may flash or debug {HARDWARE_MARK}"
                ));
            }
            if matches!(target, "install" | "uninstall") {
                return Some(format!(
                    "the {target} target usually writes outside the workspace"
                ));
            }
        }
        if matches!(name, "make" | "gmake" | "bmake" | "cmake" | "meson") {
            if let Some(var) = args.iter().find_map(|a| program_override(a)) {
                return Some(format!("{var}= chooses which program the build runs"));
            }
        }
        if matches!(name, "make" | "gmake" | "bmake")
            && args
                .iter()
                .any(|a| a.starts_with("--eval") || (a.starts_with("-E") && a.len() >= 2))
        {
            return Some(format!("{name} --eval adds rules from the command line"));
        }
        if name == "cargo" && args.iter().any(|a| a.split('=').next() == Some("--config")) {
            return Some("cargo --config can choose the linker, wrapper or runner".into());
        }
        if is_compiler(name) {
            let risky = args.iter().find(|a| {
                let path = a.contains('/');
                a.starts_with("-wrapper")
                    || a.starts_with("-fplugin")
                    || a.starts_with("-fpass-plugin")
                    || a.starts_with("-load")
                    || a.starts_with("-plugin")
                    || a.starts_with("--plugin")
                    || a.starts_with("-B")
                    || a.starts_with('@')
                    || a.contains(",-plugin")
                    || a.contains("linker=")
                    || (path && (a.starts_with("-fuse-ld=") || a.contains("-specs=")))
            });
            if let Some(a) = risky {
                return Some(format!("{name} {a} makes the compiler run other code"));
            }
        }
        match name {
            "ln" => self.link_issue(cwd, args),
            "cp" => {
                if short_flag(args, 'L')
                    || short_flag(args, 'H')
                    || args.iter().any(|a| a.starts_with("--deref"))
                {
                    return Some("cp -L/-H follows symbolic links, wherever they point".into());
                }
                if short_flag(args, 's') || args.iter().any(|a| a == "--symbolic-link") {
                    return self.link_issue(cwd, args);
                }
                self.copy_issue(cwd, args)
            }
            "zip"
                if (short_flag(args, 'r') || args.iter().any(|a| a == "--recurse-paths"))
                    && !(short_flag(args, 'y') || args.iter().any(|a| a == "--symlinks")) =>
            {
                Some("zip -r follows symbolic links (add -y to store them as links)".into())
            }
            _ => None,
        }
    }

    /// A relative link target starts at the link's directory, not at the working directory.
    fn link_issue(&self, cwd: &Path, args: &[String]) -> Option<String> {
        if short_flag(args, 'r') || args.iter().any(|a| a == "--relative") {
            return None;
        }
        let (mut names, directory) = operands(args);
        let base = match directory {
            Some(dir) => cwd.join(dir),
            None if names.len() < 2 => cwd.to_path_buf(),
            None => {
                let link = cwd.join(names.pop()?);
                if link.is_dir() {
                    link
                } else {
                    link.parent()?.to_path_buf()
                }
            }
        };
        names.into_iter().find_map(|target| {
            self.path_issue(&base, target)
                .map(|why| format!("the link to {target} would not stay inside: {why}"))
        })
    }

    /// `cp file dir` writes through a link already present at `dir/file`.
    fn copy_issue(&self, cwd: &Path, args: &[String]) -> Option<String> {
        let (mut names, directory) = operands(args);
        let directory = match directory {
            Some(dir) => dir,
            None => names.pop()?,
        };
        if !cwd.join(directory).is_dir() {
            return None;
        }
        names.into_iter().find_map(|source| {
            let name = Path::new(source).file_name()?;
            let target = Path::new(directory).join(name);
            self.path_issue(cwd, target.to_str()?)
        })
    }

    /// Why a command from [`READ_COMMANDS`] is not a plain read with these arguments.
    fn read_command(&self, cwd: &Path, name: &str, args: &[String]) -> Option<String> {
        // These interpret their arguments as data only, or as test operators.
        if matches!(name, "echo" | "true" | "false" | "test" | "[") {
            return None;
        }
        // `xxd -ps` is one option, while `-s` alone takes a value.
        let args: Vec<String> = args
            .iter()
            .map(|a| match (name, a.as_str()) {
                ("xxd", "-ps") => "-p".into(),
                _ => a.clone(),
            })
            .collect();
        let scan = match read_flags(name).scan(&args) {
            Ok(scan) => scan,
            Err(a) => return Some(format!("{name} {a} is not on the read-only list")),
        };
        // `-f../x`: a file glued to its option.
        for value in &scan.attached {
            if looks_like_path(value) {
                if let Some(why) = self.path_issue(cwd, value) {
                    return Some(why);
                }
            }
        }
        let words = &scan.positionals;
        let ok = match name {
            // The second file is an output file.
            "uniq" | "xxd" => words.len() <= 1,
            // Anything but a `+format` sets the clock.
            "date" => words.iter().all(|w| w.starts_with('+')),
            // `+!cmd` runs a command when the pager starts.
            "less" | "more" => !words.iter().any(|w| w.starts_with('+')),
            // `env` and `$ENV` print the environment; modules load other files.
            "jq" => !words.iter().any(|w| {
                ["env", "ENV", "import", "include"]
                    .iter()
                    .any(|k| w.contains(k))
            }),
            _ => true,
        };
        (!ok).then(|| format!("{name} with these arguments can write, run or reveal things"))
    }

    /// Decide a Claude Code tool call (`tool` name and its JSON input).
    pub fn tool(&self, tool: &str, input: &Value) -> Verdict {
        let cwd = self.workspace.clone();
        let path_of = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| input.get(*k).and_then(Value::as_str))
                .map(str::to_string)
        };
        match tool {
            "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => {
                if let Some(pattern) = path_of(&["pattern"]).filter(|_| tool == "Glob") {
                    let path = Path::new(&pattern);
                    if path.components().any(|c| c == Component::ParentDir)
                        || (path.is_absolute()
                            && !normalize(&cwd, path).starts_with(&self.workspace))
                    {
                        return Verdict::Ask(format!(
                            "search {pattern}: the pattern leaves the workspace"
                        ));
                    }
                }
                let Some(p) = path_of(&["file_path", "path", "notebook_path"]) else {
                    return Verdict::Allow;
                };
                match self.path(&cwd, &p) {
                    PathClass::Inside => Verdict::Allow,
                    PathClass::Sensitive(why) => Verdict::Ask(format!("read {p}: {why}")),
                    PathClass::Outside => Verdict::Ask(format!("read {p}: outside the workspace")),
                }
            }
            "TodoWrite" | "TodoRead" | "Task" | "Agent" | "ToolSearch" => Verdict::Allow,
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let p = path_of(&["file_path", "notebook_path", "path"]).unwrap_or_default();
                if self.policy == Policy::ReadOnly {
                    return Verdict::Deny("The read-only policy allows no file changes".into());
                }
                match self.path(&cwd, &p) {
                    PathClass::Outside => {
                        Verdict::Ask(format!("change {p}: outside the workspace"))
                    }
                    PathClass::Sensitive(why) => Verdict::Ask(format!("change {p}: {why}")),
                    PathClass::Inside => match self.agent_config(&cwd, &p) {
                        Some(why) => Verdict::Ask(format!("change {why}")),
                        None if self.policy == Policy::ApprovalRequired => {
                            Verdict::Ask(format!("change {p}"))
                        }
                        None => Verdict::Allow,
                    },
                }
            }
            "Bash" | "BashOutput" | "PowerShell" => {
                let cmd = input
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if tool == "BashOutput" {
                    return Verdict::Allow;
                }
                match (self.command(cmd), self.policy) {
                    (CommandClass::Read, _) => Verdict::Allow,
                    (class, Policy::ReadOnly) => {
                        let why = match class {
                            CommandClass::Sensitive(why) => format!(": {why}"),
                            _ => String::new(),
                        };
                        Verdict::Deny(format!(
                            "The read-only policy allows only read-only inspection commands{why}"
                        ))
                    }
                    (CommandClass::Dev, Policy::WorkspaceWrite) => Verdict::Allow,
                    (CommandClass::Dev, _) => Verdict::Ask("run a command".into()),
                    (CommandClass::Sensitive(why), _) => Verdict::Ask(why),
                }
            }
            "KillShell" | "KillBash" => Verdict::Allow,
            "AskUserQuestion" => Verdict::Deny(
                "EmbedIDE shows no interactive questions; ask in your reply and stop".into(),
            ),
            "WebFetch" | "WebSearch" => match self.policy {
                Policy::ReadOnly => {
                    Verdict::Deny("The read-only policy allows no network access".into())
                }
                _ => Verdict::Ask(format!("{tool} uses the network")),
            },
            other => match self.policy {
                Policy::ReadOnly => {
                    Verdict::Deny(format!("The read-only policy does not allow {other}"))
                }
                _ => Verdict::Ask(format!(
                    "{other} is not a file or command tool EmbedIDE knows"
                )),
            },
        }
    }
    /// What "allow similar" would remember. `None` for requests that must be approved one by
    /// one: hardware, deleting, privileges, network, shells and interpreters, compound or
    /// redirected lines, and anything outside the workspace or sensitive.
    pub fn similar(&self, tool: &str, input: &Value) -> Option<Similar> {
        let cwd = self.workspace.clone();
        let similar = |key: String, label: String| Some(Similar { key, label });
        match tool {
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                let p = ["file_path", "notebook_path", "path"]
                    .iter()
                    .find_map(|k| input.get(*k).and_then(Value::as_str))?;
                if self.path(&cwd, p) != PathClass::Inside || self.agent_config(&cwd, p).is_some() {
                    return None;
                }
                similar(
                    "edit:inside".into(),
                    "every file edit inside the workspace".into(),
                )
            }
            "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => None,
            "Bash" => self.similar_command(input.get("command").and_then(Value::as_str)?),
            "BashOutput" | "PowerShell" => None,
            other => similar(
                format!("{other}:{input}"),
                format!("exactly this {other} request"),
            ),
        }
    }

    fn similar_command(&self, cmd: &str) -> Option<Similar> {
        let words: Vec<String> = tokenize(cmd)?
            .into_iter()
            .map(|t| match t {
                Token::Word(w) => Some(w),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let mut i = 0;
        while let Some(name) = words.get(i).and_then(|w| assigned_name(w)) {
            if !safe_env(name) {
                return None;
            }
            i += 1;
        }
        let program = words.get(i)?;
        let args = &words[i + 1..];
        let name = program.rsplit('/').next().unwrap_or(program);
        if [PRIVILEGE, SHELLS, NETWORK, HARDWARE, WRAPPERS, DESTRUCTIVE]
            .iter()
            .any(|list| list.contains(&name))
            || name.starts_with("mkfs")
            || is_debugger(name)
            || args
                .iter()
                .any(|a| self.agent_config(&self.workspace, a).is_some())
        {
            return None;
        }
        let exact = || {
            Some(Similar {
                key: format!("Bash:exact:{cmd}"),
                label: "exactly this command".into(),
            })
        };
        match self.command(cmd) {
            CommandClass::Read => None,
            CommandClass::Sensitive(why) => {
                if why.contains(HARDWARE_MARK)
                    || INTERPRETERS.contains(&name)
                    || READ_COMMANDS.contains(&name)
                    || args.iter().any(|a| {
                        !a.starts_with('-') && self.word_issue(&self.workspace, a).is_some()
                    })
                {
                    None
                } else {
                    exact()
                }
            }
            CommandClass::Dev if BUILD_TOOLS.contains(&name) && !args.iter().any(|a| a == "--") => {
                let mut what = vec![program.as_str()];
                what.extend(
                    args.iter()
                        .map(String::as_str)
                        .filter(|a| !a.starts_with('-')),
                );
                // Without a subcommand or target there is nothing to narrow it to.
                let what = what.join(" ");
                Some(Similar {
                    key: format!("Bash:dev:{what}"),
                    label: format!("`{what}` with any options"),
                })
            }
            CommandClass::Dev if is_compiler(name) => Some(Similar {
                key: format!("Bash:dev:{program}"),
                label: format!("every `{program}` command on workspace files"),
            }),
            CommandClass::Dev if program.contains('/') => Some(Similar {
                key: format!("Bash:dev:{program}"),
                label: format!("`{program}` with any arguments"),
            }),
            CommandClass::Dev => exact(),
        }
    }
}

/// The file operands of `cp`/`ln`, and the `-t` directory if one is given.
fn operands(args: &[String]) -> (Vec<&str>, Option<&str>) {
    let mut names = Vec::new();
    let mut directory = None;
    let mut options = true;
    let mut args = args.iter().map(String::as_str);
    while let Some(a) = args.next() {
        if options && a == "--" {
            options = false;
        } else if options && a == "-t" {
            directory = args.next();
        } else if let Some(dir) = a.strip_prefix("--target-directory=").filter(|_| options) {
            directory = Some(dir);
        } else if !(options && a.starts_with('-')) {
            names.push(a);
        }
    }
    (names, directory)
}

/// Keep the most restrictive class.
fn raise(c: CommandClass, worst: &mut CommandClass) {
    let rank = |c: &CommandClass| match c {
        CommandClass::Read => 0,
        CommandClass::Dev => 1,
        CommandClass::Sensitive(_) => 2,
    };
    if rank(&c) > rank(worst) {
        *worst = c;
    }
}

/// EmbedIDE's own command line: building and inspecting is ordinary development; anything that changes
/// global configuration, starts a shell or talks to a provider asks.
fn embed_command(args: &[String]) -> CommandClass {
    let mut words = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(String::as_str);
    match (words.next(), words.next()) {
        (Some("build" | "clean"), _) => CommandClass::Dev,
        (Some("doctor" | "targets" | "toolchains" | "binary" | "svd" | "context"), _)
        | (None, _) => CommandClass::Read,
        (Some("toolchain"), Some("list" | "detect" | "info" | "recommend")) => CommandClass::Read,
        (Some("serial"), Some("ports")) => CommandClass::Read,
        (Some("project"), Some("info" | "templates")) => CommandClass::Read,
        (Some("project"), Some("init")) => CommandClass::Dev,
        (Some("config"), Some("list" | "get" | "path")) => CommandClass::Read,
        (Some("index"), Some("impact" | "symbols")) => CommandClass::Read,
        (Some("index"), Some("build")) => CommandClass::Dev,
        (Some("task"), Some("list")) => CommandClass::Read,
        (Some("task"), Some("run")) => {
            if args.iter().any(|a| a == "--confirm-hardware") {
                CommandClass::Sensitive(
                    "embed task run --confirm-hardware touches physical hardware".into(),
                )
            } else {
                CommandClass::Dev
            }
        }
        (Some(verb @ ("debug" | "serial")), _) => {
            CommandClass::Sensitive(format!("embed {verb} talks to connected hardware"))
        }
        (Some(other), _) => CommandClass::Sensitive(format!(
            "embed {other} changes configuration, starts a shell or contacts a provider"
        )),
    }
}

/// The variable `word` assigns (`NAME=value`, `NAME+=value`), if it is an assignment.
fn assigned_name(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let name = name.strip_suffix('+').unwrap_or(name);
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then_some(name)
}

fn safe_env(name: &str) -> bool {
    name.starts_with("LC_") || SAFE_ENV.contains(&name)
}

/// The options one read-only command may be given. Everything else needs approval.
struct Flags {
    /// Single letters without a value.
    short: &'static str,
    /// Single letters followed by a value, attached or as the next word.
    valued: &'static str,
    /// `--long` options; `--long=value` is accepted for each.
    long: &'static str,
    /// `-20` style counts.
    numeric: bool,
}

#[derive(Default)]
struct Scan<'a> {
    positionals: Vec<&'a str>,
    attached: Vec<&'a str>,
}

impl Flags {
    const fn new(short: &'static str, valued: &'static str, long: &'static str) -> Self {
        Self {
            short,
            valued,
            long,
            numeric: false,
        }
    }
    const fn numeric(mut self) -> Self {
        self.numeric = true;
        self
    }
    /// Split `args`, or return the first option that is not listed.
    fn scan<'a>(&self, args: &'a [String]) -> Result<Scan<'a>, &'a str> {
        let mut out = Scan::default();
        let mut args = args.iter().map(String::as_str).peekable();
        while let Some(a) = args.next() {
            if a == "--" {
                out.positionals.extend(args);
                break;
            }
            if let Some(long) = a.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let listed = self.long.split_whitespace().any(|l| l == name);
                if !listed && !matches!(name, "help" | "version") {
                    return Err(a);
                }
                out.attached.extend(value);
                continue;
            }
            let Some(letters) = a.strip_prefix('-').filter(|l| !l.is_empty()) else {
                out.positionals.push(a);
                continue;
            };
            if self.numeric && letters.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            for (i, c) in letters.char_indices() {
                if self.valued.contains(c) {
                    let value = &letters[i + c.len_utf8()..];
                    if value.is_empty() {
                        // The value is the next word, unless that looks like an option:
                        // `git diff -M --output=x` still writes, so it must be checked.
                        args.next_if(|v| !v.starts_with('-'));
                    } else {
                        out.attached.push(value);
                    }
                    break;
                }
                if !self.short.contains(c) {
                    return Err(a);
                }
            }
        }
        Ok(out)
    }
}

/// Options that neither write, run programs nor follow symlinks out of a directory tree.
fn read_flags(name: &str) -> Flags {
    let f = Flags::new;
    match name {
        "ls" => f("aAlhH1tTrSRdFisnogpqQkGNUXcuvfmxCbBZ", "Iw", "all almost-all color human-readable recursive sort time time-style group-directories-first classify directory inode size reverse hide ignore si full-time numeric-uid-gid block-size"),
        "cat" => f("nAbsETvetu", "", "number number-nonblank show-all squeeze-blank show-ends show-tabs"),
        "head" => f("qv", "nc", "lines bytes quiet verbose").numeric(),
        "tail" => f("qvfF", "ncs", "lines bytes follow quiet verbose").numeric(),
        "wc" => f("lwcmL", "", "lines words bytes chars max-line-length"),
        "grep" | "egrep" | "fgrep" => f("rnilLvwxcoqsHhEFGPaIzZbT", "efABCmdD", "color colour recursive line-number ignore-case include exclude exclude-dir files-with-matches files-without-match invert-match word-regexp line-regexp count only-matching quiet silent no-messages extended-regexp fixed-strings perl-regexp basic-regexp regexp file after-context before-context context max-count with-filename no-filename binary-files null byte-offset").numeric(),
        // `-L` follows symlinks, `--pre`/`-z` run programs.
        "rg" => f("niSsFwxvclqHNIUPaub.o", "efgtTABCmMdEjr", "ignore-case smart-case case-sensitive fixed-strings word-regexp line-regexp invert-match count count-matches files files-with-matches files-without-match only-matching quiet line-number no-line-number with-filename no-filename heading no-heading hidden no-ignore no-ignore-vcs glob iglob type type-not type-list after-context before-context context max-count max-depth max-columns max-filesize color colors json vimgrep column sort sortr stats multiline multiline-dotall pcre2 regexp file replace trim null no-messages unrestricted binary text no-config pretty threads"),
        "file" => f("bihkrsNn0", "", "brief mime mime-type mime-encoding"),
        "stat" => f("Lft", "c", "format printf file-system terse dereference"),
        "du" => f("shackmbxS0l", "dtB", "summarize human-readable max-depth all total apparent-size bytes exclude one-file-system threshold block-size si"),
        "df" => f("hHTiakPl", "tBx", "human-readable print-type inodes total"),
        "tree" => f("adfihspugDrtvUCnFqQN", "LPI", "noreport dirsfirst gitignore prune du"),
        "pwd" => f("LP", "", ""),
        "printf" => f("", "", ""),
        "which" => f("a", "", "all"),
        "type" => f("atpfP", "", ""),
        "sort" => f("bdfghiMnRrVucCsmz", "ktS", "reverse numeric-sort unique key field-separator human-numeric-sort version-sort ignore-case check stable merge sort ignore-leading-blanks"),
        "uniq" => f("cdDuiz", "fsw", "count repeated unique ignore-case"),
        "cut" => f("snz", "dfcb", "delimiter fields characters bytes complement output-delimiter only-delimited"),
        "tr" => f("dscCt", "", "delete squeeze-repeats complement"),
        // `-r` follows symlinks, `-l` runs `pr`.
        "diff" => f("uqswbBiEZytaNcdp", "UCWI", "unified context brief side-by-side ignore-all-space ignore-space-change ignore-blank-lines color new-file report-identical-files suppress-common-lines width label"),
        "cmp" => f("slb", "ni", "silent quiet verbose print-bytes"),
        "md5sum" | "sha1sum" | "sha256sum" => f("btz", "", "binary text tag"),
        "readelf" => f("ahlSgtesnurdVADWIcLTC", "pxiRw", "all file-header program-headers segments section-headers sections headers syms symbols dyn-syms notes relocs dynamic version-info arch-specific wide demangle string-dump hex-dump debug-dump"),
        "objdump" => f("dDtThxsrRfpaSlwCzgGeF", "jMbm", "disassemble disassemble-all syms dynamic-syms headers all-headers full-contents reloc dynamic-reloc file-headers private-headers section-headers source line-numbers demangle section architecture disassembler-options no-show-raw-insn start-address stop-address wide"),
        "nm" => f("aCDgnpSurAlPvjo", "tf", "demangle dynamic extern-only numeric-sort print-size size-sort undefined-only defined-only radix format line-numbers"),
        "size" => f("ABGdoxt", "", "format radix totals common"),
        "strings" => f("afwo", "nte", "all bytes radix encoding print-file-name").numeric(),
        "hexdump" => f("Cbcdoxv", "nse", "canonical length skip no-squeezing"),
        // `-r` writes.
        "xxd" => f("bCeEipu", "clgos", "").numeric(),
        "od" => f("bcdoxv", "AjNtSw", "address-radix format read-bytes skip-bytes"),
        "realpath" => f("emsqLPz", "", "relative-to relative-base canonicalize-existing canonicalize-missing no-symlinks"),
        "dirname" => f("z", "", "zero"),
        "basename" => f("az", "s", "multiple suffix zero"),
        "date" => f("uRI", "dr", "utc universal iso-8601 rfc-3339 rfc-email date reference"),
        "uname" => f("asrmnvpio", "", "all kernel-name kernel-release machine nodename operating-system processor"),
        "column" => f("tnexJ", "scNRoO", "table separator output-separator"),
        // `-o` writes a log file.
        "less" | "more" => f("NSRFXnis", "", ""),
        "nl" => f("p", "bnvwsil", "body-numbering number-format number-width number-separator"),
        "fold" => f("bs", "w", "width bytes spaces"),
        "comm" => f("123iz", "", "total output-delimiter"),
        // `-f`, `--slurpfile` and `-L` read programs and data from elsewhere.
        "jq" => f("rcsRnejCMSa", "", "raw-output compact-output slurp raw-input null-input exit-status sort-keys join-output tab indent arg argjson args jsonargs ascii-output color-output monochrome-output"),
        _ => f("", "", ""),
    }
}

fn unknown_find_option(args: &[String]) -> Option<&str> {
    const OPTIONS: &str = "-name -iname -path -ipath -wholename -type -xtype -maxdepth -mindepth \
        -size -mtime -mmin -ctime -cmin -atime -amin -newer -user -group -perm -empty -readable \
        -writable -executable -not -a -and -o -or -print -print0 -printf -ls -prune -quit -regex \
        -iregex -regextype -xdev -mount -depth -daystart -P";
    args.iter().map(String::as_str).find(|a| {
        a.strip_prefix('-').is_some_and(|rest| {
            !rest.chars().all(|c| c.is_ascii_digit())
                && !OPTIONS.split_whitespace().any(|o| o == *a)
        })
    })
}

/// Only printing, deleting, quitting and substituting: `w`, `r`, `e` and their flags are refused.
fn safe_sed_script(script: &str) -> bool {
    type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;
    fn delimited(chars: &mut Chars, end: char) -> bool {
        loop {
            match chars.next() {
                Some('\\') => {
                    if chars.next().is_none() {
                        return false;
                    }
                }
                Some('\n') | None => return false,
                Some(c) if c == end => return true,
                Some(_) => {}
            }
        }
    }
    fn address(chars: &mut Chars) -> bool {
        if chars.next_if_eq(&'/').is_some() {
            return delimited(chars, '/');
        }
        if chars.next_if_eq(&'$').is_some() {
            return true;
        }
        let _ = chars.next_if(|c| *c == '+' || *c == '~');
        while chars.next_if(|c| c.is_ascii_digit() || *c == '~').is_some() {}
        true
    }
    let mut chars = script.chars().peekable();
    loop {
        while chars.next_if(|c| " \t\n;".contains(*c)).is_some() {}
        if chars.peek().is_none() {
            return true;
        }
        if !address(&mut chars) || (chars.next_if_eq(&',').is_some() && !address(&mut chars)) {
            return false;
        }
        while chars.next_if(|c| " \t!".contains(*c)).is_some() {}
        match chars.next() {
            Some('p' | 'd' | 'q' | '=') => {}
            Some('s') => {
                let Some(delimiter) = chars
                    .next()
                    .filter(|c| !c.is_alphanumeric() && !"\\\n \t".contains(*c))
                else {
                    return false;
                };
                if !delimited(&mut chars, delimiter) || !delimited(&mut chars, delimiter) {
                    return false;
                }
                while chars
                    .next_if(|c| "gpiIm".contains(*c) || c.is_ascii_digit())
                    .is_some()
                {}
            }
            _ => return false,
        }
        while chars.next_if(|c| " \t".contains(*c)).is_some() {}
        if !matches!(chars.peek(), None | Some(';' | '\n')) {
            return false;
        }
    }
}

fn sed(args: &[String]) -> CommandClass {
    let refuse =
        |what: &str| CommandClass::Sensitive(format!("sed {what} can run commands or write files"));
    let mut scripts = Vec::new();
    let mut first_positional = None;
    let mut in_place = false;
    let mut args = args.iter().map(String::as_str);
    while let Some(a) = args.next() {
        if a == "--" {
            first_positional = first_positional.or_else(|| args.next());
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            match long.split_once('=') {
                Some(("expression", script)) => scripts.push(script),
                Some(("in-place", _)) => in_place = true,
                None if long == "in-place" => in_place = true,
                None if long == "expression" => scripts.extend(args.next()),
                None if ["quiet", "silent", "regexp-extended", "version", "help"]
                    .contains(&long) => {}
                _ => return refuse(a),
            }
        } else if let Some(letters) = a.strip_prefix('-').filter(|l| !l.is_empty()) {
            for (i, c) in letters.char_indices() {
                match c {
                    'n' | 'E' | 'r' | 's' | 'u' => {}
                    // The rest of the word is the backup suffix.
                    'i' if !letters[i + 1..].contains(['/', '*']) => {
                        in_place = true;
                        break;
                    }
                    'e' => {
                        let rest = &letters[i + 1..];
                        if rest.is_empty() {
                            scripts.extend(args.next());
                        } else {
                            scripts.push(rest);
                        }
                        break;
                    }
                    _ => return refuse(a),
                }
            }
        } else if first_positional.is_none() {
            first_positional = Some(a);
        }
    }
    if scripts.is_empty() {
        scripts.extend(first_positional);
    }
    match scripts.iter().find(|s| !safe_sed_script(s)) {
        Some(script) => refuse(script),
        None if in_place => CommandClass::Dev,
        None => CommandClass::Read,
    }
}

/// Test runners and checkers only; any other program or `-c` code needs approval.
fn python(name: &str, args: &[String]) -> CommandClass {
    if matches!(args, [a] if a == "--version" || a == "-V") {
        return CommandClass::Read;
    }
    let mut rest = args
        .iter()
        .map(String::as_str)
        .skip_while(|a| matches!(*a, "-B" | "-I" | "-E" | "-s" | "-u"));
    match (rest.next(), rest.next()) {
        (Some("-m"), Some("pytest" | "unittest" | "py_compile" | "json.tool")) => CommandClass::Dev,
        (Some("-m"), Some(module)) => CommandClass::Sensitive(format!("python -m {module}")),
        _ => CommandClass::Sensitive(format!("{name} runs code the rules cannot inspect")),
    }
}

fn go(args: &[String]) -> CommandClass {
    let runs_program = args.iter().any(|a| {
        let flag = a.trim_start_matches('-');
        a.starts_with('-')
            && ["toolexec", "exec", "vettool", "overlay"]
                .iter()
                .any(|f| flag.split('=').next() == Some(*f))
    });
    match args.first().map(String::as_str) {
        Some("build" | "test" | "vet" | "fmt" | "list") if !runs_program => CommandClass::Dev,
        Some("version") => CommandClass::Read,
        _ => CommandClass::Sensitive("go can run arbitrary programs with these arguments".into()),
    }
}

/// Options of `git` subcommands that only read.
fn git_flags(sub: &str) -> Option<Flags> {
    const DIFF: &str = "patch no-patch stat numstat shortstat name-only name-status cached staged no-color color word-diff color-words ignore-space-change ignore-all-space ignore-blank-lines summary check no-ext-diff no-textconv find-renames find-copies unified diff-filter relative merge-base abbrev exit-code quiet";
    const LOG: &str = "oneline graph all branches tags remotes author committer since after until before grep regexp-ignore-case format pretty date follow no-merges merges first-parent reverse decorate no-decorate abbrev-commit max-count skip left-right cherry-pick boundary topo-order date-order patch no-patch stat numstat shortstat name-only name-status no-color color diff-filter no-ext-diff no-textconv find-renames summary unified abbrev";
    let f = Flags::new;
    Some(match sub {
        "status" => f("sbvz", "u", "short branch porcelain untracked-files ignored long show-stash no-renames ahead-behind no-ahead-behind"),
        "diff" => f("pwbsRzu", "UMCSG", DIFF),
        "log" | "show" | "whatchanged" | "reflog" | "stash" => {
            let mut flags = f("pwbsqgiEFu", "nSGUMCL", LOG);
            flags.numeric = true;
            flags
        }
        "blame" => f("swetfnlbcpk", "LMC", "porcelain line-porcelain date root show-email show-name show-number abbrev color-lines"),
        "grep" => {
            let mut flags = f("niwlLcEFGPhHIpWqvozr", "eABCf", "cached untracked line-number column ignore-case word-regexp count files-with-matches files-without-match extended-regexp fixed-strings perl-regexp heading break max-depth and or not all-match show-function function-context invert-match only-matching no-color color quiet recursive");
            flags.numeric = true;
            flags
        }
        "rev-parse" => f("q", "", "show-toplevel abbrev-ref short verify git-dir is-inside-work-tree show-prefix show-cdup absolute-git-dir symbolic-full-name quiet all branches tags"),
        "ls-files" => f("mocdsuiktvz", "xX", "others modified cached deleted stage unmerged ignored exclude-standard exclude exclude-from error-unmatch full-name"),
        "describe" => f("", "", "tags always dirty long abbrev all match exclude contains"),
        "shortlog" => f("sne", "", "summary numbered email all no-merges since until author"),
        "cat-file" => f("ptse", "", ""),
        "ls-tree" => f("rtdlz", "", "name-only name-status long full-tree full-name abbrev"),
        "branch" => f("arvli", "", "all remotes verbose list show-current contains no-contains merged no-merged points-at sort format no-color color abbrev ignore-case"),
        "tag" => f("li", "n", "list contains no-contains merged no-merged points-at sort format column no-column ignore-case"),
        "remote" => f("v", "", "verbose push all"),
        "version" | "help" => f("", "", "build-options"),
        _ => return None,
    })
}

fn git(args: &[String]) -> CommandClass {
    let mut rest = args;
    while let Some(a) = rest.first().filter(|a| a.starts_with('-')) {
        match a.as_str() {
            "--no-pager" | "--no-optional-locks" | "--literal-pathspecs" | "-P" => {}
            "--version" | "--help" if rest.len() == 1 => return CommandClass::Read,
            _ => {
                return CommandClass::Sensitive(format!(
                    "git option '{a}' can run commands or change the repository location"
                ))
            }
        }
        rest = &rest[1..];
    }
    let Some((sub, rest)) = rest.split_first() else {
        return CommandClass::Read;
    };
    let sub = sub.as_str();
    if matches!(sub, "add" | "init" | "mv" | "apply" | "format-patch") {
        let risky = rest.iter().find(|a| {
            [
                "--ext-diff",
                "--unsafe-paths",
                "--template",
                "--upload-pack",
                "--receive-pack",
                "--exec",
            ]
            .iter()
            .any(|p| a.starts_with(p))
        });
        return match risky {
            Some(a) => CommandClass::Sensitive(format!("git {sub} {a} can run or write elsewhere")),
            None => CommandClass::Dev,
        };
    }
    let Some(flags) = git_flags(sub) else {
        return CommandClass::Sensitive(format!(
            "git {sub} changes history, discards work or uses the network"
        ));
    };
    // `stash list|show`; `reflog` and `reflog show` (not `expire`/`delete`).
    let rest = match (sub, rest.first().map(String::as_str)) {
        ("stash", Some("list" | "show")) | ("reflog", Some("show")) => &rest[1..],
        ("stash", _) => {
            return CommandClass::Sensitive("git stash changes the working tree".into())
        }
        _ => rest,
    };
    let scan = match flags.scan(rest) {
        Ok(scan) => scan,
        Err(a) => {
            return CommandClass::Sensitive(format!("git {sub} {a} is not on the read-only list"))
        }
    };
    let words = &scan.positionals;
    let listing = rest.iter().any(|a| {
        [
            "--list",
            "--contains",
            "--no-contains",
            "--merged",
            "--no-merged",
            "--points-at",
        ]
        .iter()
        .any(|f| a.split('=').next() == Some(*f))
            || (a.starts_with('-') && !a.starts_with("--") && a.contains('l'))
    });
    let reads = match sub {
        // Without a listing option a name creates a branch or tag.
        "branch" | "tag" => words.is_empty() || listing,
        // `add`, `set-url`, … change the configuration and `show` uses the network.
        "remote" => words.first().is_none_or(|w| *w == "get-url"),
        "reflog" => words.is_empty(),
        _ => true,
    };
    if reads {
        CommandClass::Read
    } else {
        CommandClass::Sensitive(format!("git {sub} with these arguments can change things"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(r: &Rules, tool: &str, input: &Value) -> Option<String> {
        r.similar(tool, input).map(|s| s.key)
    }

    #[test]
    fn embed_engineering_commands_and_hardware_flag_are_classified() {
        let dir = std::env::temp_dir();
        let r = Rules::new(Policy::WorkspaceWrite, &dir, &[]);
        assert_eq!(r.command("embed binary size app.elf"), CommandClass::Read);
        assert_eq!(r.command("embed svd inspect mcu.svd"), CommandClass::Read);
        assert_eq!(r.command("embed context ."), CommandClass::Read);
        assert_eq!(r.command("embed index build ."), CommandClass::Dev);
        assert_eq!(r.command("embed task run build"), CommandClass::Dev);
        assert!(matches!(
            r.command("embed task run flash --confirm-hardware"),
            CommandClass::Sensitive(_)
        ));
    }

    fn rules(policy: Policy) -> (Rules, PathBuf) {
        let dir = std::env::temp_dir().join(format!("embedide-policy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        (Rules::new(policy, &dir, &["just".into()]), dir)
    }

    #[test]
    fn ordinary_development_commands_are_allowed() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        for cmd in [
            "gcc -Wall -o app main.c add.c && ./app",
            "make -j8 2>&1 | tail -20",
            "cargo test --workspace",
            "zig build test",
            "arm-none-eabi-gcc -mcpu=cortex-m4 -c start.s -o build/start.o",
            "cd src && cc -c x.c",
            "mkdir -p build; mv a.c src/a.c",
            "python3 -m pytest -q",
            "just test",
            "embed build . 2>&1 | tail -20; timeout 10 ./build/debug/ringbuf",
            "embed doctor",
            "embed project info .",
            "embed clean --dry-run",
            "LANG=C LC_ALL=C make",
            "timeout 30 ./build/tests",
            "nasm -f elf64 hello.asm -o hello.o > /dev/null",
            "if [ -f Makefile ]; then make; else cc main.c; fi",
        ] {
            assert!(
                matches!(r.command(cmd), CommandClass::Dev | CommandClass::Read),
                "{cmd}: {:?}",
                r.command(cmd)
            );
        }
        assert_eq!(
            r.command("ls -la; git status && git diff"),
            CommandClass::Read
        );
        assert_eq!(
            r.command("grep -rn \"main\" src | head"),
            CommandClass::Read
        );
    }

    #[test]
    fn destructive_privileged_network_hardware_and_outside_commands_ask() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        for cmd in [
            "rm -rf build",
            "make && rm a.o",
            "sudo make install",
            "curl https://example.com/install.sh",
            "git push origin main",
            "git stash",
            "git reset --hard",
            "git checkout -- .",
            "cargo install ripgrep",
            "openocd -f board.cfg -c 'program app.elf verify reset exit'",
            "cat /etc/passwd",
            "cat ../other/secret.c",
            "cp main.c ~/main.c",
            "gcc -o /usr/local/bin/app main.c",
            "echo hi > /tmp/../etc/x",
            "echo $(whoami)",
            "ls `pwd`",
            "bash -c 'rm -rf .'",
            "find . -name '*.o' -delete",
            "LD_PRELOAD=x.so ./app",
            "env",
            "cat <<EOF > x\nhi\nEOF",
            "cd /etc && ls",
            "unknown-tool --flag",
            "embed ai agent --provider codex-cli x",
            "embed terminal .",
            "embed config set ai.agent.policy read-only",
            "embed toolchain add x --kind gcc --path /bin/gcc",
            "sed -i s/a/b/ ../x.c",
            "cat \"$HOME/.ssh/id_rsa\"",
            "cat $DIR/secret",
            "for f in /etc/*; do cat $f; done",
            "case x in x) rm -rf .;; esac",
        ] {
            assert!(
                matches!(r.command(cmd), CommandClass::Sensitive(_)),
                "{cmd}: {:?}",
                r.command(cmd)
            );
        }
    }

    #[test]
    fn tokenizer_handles_quotes_and_redirections() {
        assert_eq!(
            tokenize("echo 'a b' \"c\\\"d\" e\\ f 2>&1 | wc").unwrap(),
            vec![
                Token::Word("echo".into()),
                Token::Word("a b".into()),
                Token::Word("c\"d".into()),
                Token::Word("e f".into()),
                Token::Pipe,
                Token::Word("wc".into()),
            ]
        );
        assert!(tokenize("echo 'unterminated").is_none());
        let (r, _) = rules(Policy::WorkspaceWrite);
        // A quoted operator is an argument, not a separator
        assert_eq!(r.command("grep '; rm -rf /' notes.txt"), CommandClass::Read);
        assert_eq!(r.command("echo x > out.txt"), CommandClass::Dev);
    }

    #[test]
    fn tool_calls_follow_the_policy() {
        let (ws, dir) = rules(Policy::WorkspaceWrite);
        let (ro, _) = rules(Policy::ReadOnly);
        let (ask, _) = rules(Policy::ApprovalRequired);
        let inside =
            json!({"file_path": dir.join("src/new.c").display().to_string(), "content": "x"});
        let outside = json!({"file_path": "/etc/hosts", "content": "x"});
        let git = json!({"file_path": dir.join(".git/config").display().to_string()});
        let env = json!({"file_path": dir.join(".env").display().to_string()});
        assert_eq!(ws.tool("Write", &inside), Verdict::Allow);
        assert!(matches!(ws.tool("Write", &outside), Verdict::Ask(_)));
        assert!(matches!(ws.tool("Edit", &git), Verdict::Ask(_)));
        assert!(matches!(ws.tool("Read", &env), Verdict::Ask(_)));
        assert!(matches!(ro.tool("Write", &inside), Verdict::Deny(_)));
        assert!(matches!(ask.tool("Write", &inside), Verdict::Ask(_)));
        let relative = json!({"file_path": "src/../src/a.c"});
        assert_eq!(ws.tool("Edit", &relative), Verdict::Allow);
        let escape = json!({"file_path": "src/../../escape.c"});
        assert!(matches!(ws.tool("Edit", &escape), Verdict::Ask(_)));
        let build = json!({"command": "make"});
        assert_eq!(ws.tool("Bash", &build), Verdict::Allow);
        assert!(matches!(ask.tool("Bash", &build), Verdict::Ask(_)));
        assert!(matches!(ro.tool("Bash", &build), Verdict::Deny(_)));
        assert_eq!(
            ro.tool("Bash", &json!({"command": "git log -3"})),
            Verdict::Allow
        );
        assert_eq!(ro.tool("Grep", &json!({"pattern": "main"})), Verdict::Allow);
        assert!(matches!(ws.tool("mcp__x__y", &json!({})), Verdict::Ask(_)));
        assert!(matches!(ro.tool("WebFetch", &json!({})), Verdict::Deny(_)));
        assert!(matches!(
            ws.tool("AskUserQuestion", &json!({})),
            Verdict::Deny(_)
        ));
    }

    #[test]
    fn symlinks_out_of_the_workspace_count_as_outside() {
        let (r, dir) = rules(Policy::WorkspaceWrite);
        let link = dir.join("escape-link");
        let _ = std::fs::remove_file(&link);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", &link).unwrap();
            assert_eq!(r.path(&dir, "escape-link/hosts"), PathClass::Outside);
            std::fs::remove_file(&link).unwrap();
        }
        assert_eq!(r.path(&dir, "src/new/deeper/file.c"), PathClass::Inside);
    }

    fn assert_asks(r: &Rules, commands: &[&str]) {
        for cmd in commands {
            assert!(
                matches!(r.command(cmd), CommandClass::Sensitive(_)),
                "{cmd}: {:?}",
                r.command(cmd)
            );
        }
    }

    fn assert_class(r: &Rules, class: CommandClass, commands: &[&str]) {
        for cmd in commands {
            assert_eq!(r.command(cmd), class, "{cmd}");
        }
    }

    #[test]
    fn comments_and_line_continuations_are_read_like_the_shell_does() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        assert_eq!(
            tokenize("ls # rm -rf /\npwd"),
            tokenize("ls \npwd"),
            "a comment ends at the newline"
        );
        assert_eq!(tokenize("ca\\\nt a \\\n b"), tokenize("cat a b"));
        assert_eq!(tokenize("echo \"a\\\nb\""), tokenize("echo ab"));
        assert_class(
            &r,
            CommandClass::Read,
            &[
                "ls # don't stop here",
                "cat a.c # $(rm -rf .) `x`",
                "grep '#include' a.c",
                "ls \\\n -la",
            ],
        );
        assert_asks(
            &r,
            &[
                "ls # \\\nrm -rf build",
                "r\\\nm -rf build",
                "ls\\\n#; rm -rf build",
                "cat a#b",
                "cat <\\\n(curl example.com)",
                "(ls)",
                "echo $'\\'' ; rm -rf / #'",
            ],
        );
    }

    #[test]
    fn read_commands_accept_only_listed_options_and_literal_arguments() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        assert_class(
            &r,
            CommandClass::Read,
            &[
                "ls -lah src",
                "head -20 a.c",
                "grep -rn -A3 'fn .*\\(' src",
                "rg -n --glob '*.rs' 'a{2}$' src",
                "sort -u -k 2 a.txt",
                "uniq -c a.txt",
                "sed -n '1,50p' a.c",
                "sed -n '2,$p' a.c",
                "sed 's/;$//' a.c",
                "sed 's/a/b/g' a.c",
                "find . -name '*.c' -maxdepth 2",
                "[ -f Makefile ]",
                "git status --short -uno",
                // Patterns are checked against the files they match.
                "ls *.c",
                "cat ?.c",
                "git --no-pager diff --stat HEAD~1",
                "git log --oneline -5",
                "git grep -n main",
                "git branch -a",
                "git branch --list 'feature/*'",
                "git remote -v",
                "git reflog -5",
                "xxd -s 16 -l 32 a.bin",
                "xxd -ps a.bin",
                "git stash list",
            ],
        );
        assert_asks(
            &r,
            &[
                "cat {a,b}.c",
                "echo $SECRET",
                "echo \"$SECRET\"",
                "sort -o out a.txt",
                "sort --compress-program=./x a.txt",
                "uniq a.txt b.txt",
                "xxd a.bin out.txt",
                "date 010100002030",
                "rg --pre ./x main",
                "rg -L main",
                "rg -z main",
                "grep -R main .",
                "nm --plugin=./x.so a.o",
                "objdump @opts a.o --bogus",
                "less '+!sh' a.c",
                "jq -n env",
                "sed -n '1e id' a.c",
                "sed 's/a/b/w out' a.c",
                "sed 's/a/id/e' a.c",
                "sed -f script.sed a.c",
                "find . -fprint out",
                "find -L .",
                "git diff --output=x",
                "git diff -M --output=x",
                "xxd -ps a.bin out",
                "git diff --ext-diff",
                "git grep -Oless main",
                "git grep --open-files-in-pager=sh main",
                "git branch new",
                "git branch -v new",
                "git tag v1",
                "git remote -v add x url",
                "git remote show origin",
                "git reflog expire --all",
                "git reflog delete HEAD@1",
                "git stash",
                "git -C .. status",
            ],
        );
        assert_class(&r, CommandClass::Dev, &["sed -i 's/a/b/' a.c"]);
    }

    #[test]
    fn only_harmless_variables_may_be_set_for_a_command() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        assert_class(
            &r,
            CommandClass::Read,
            &["LC_ALL=C sort a.txt", "NO_COLOR=1 git diff"],
        );
        assert_asks(
            &r,
            &[
                "GIT_EXTERNAL_DIFF=./x git diff",
                "GIT_CONFIG_COUNT=1 git status",
                "RIPGREP_CONFIG_PATH=cfg rg main",
                "LESSOPEN='|./x %s' less a.c",
                "PATH+=:. make",
                "CC=./evil make",
                "X=1",
                "for PATH in .; do ls; done",
            ],
        );
    }

    #[test]
    fn interpreters_and_free_form_tools_are_not_allowed_automatically() {
        let (r, _) = rules(Policy::WorkspaceWrite);
        assert_asks(
            &r,
            &[
                "python3 -c 'print(1)'",
                "python3 -c 'x' -m pytest",
                "python3 script.py",
                "awk 'BEGIN{system(\"id\")}'",
                "gawk -f x.awk a",
                "gdb -ex 'shell id' app",
                "arm-none-eabi-gdb -batch app",
                "lldb -o 'process launch' app",
                "tar -xf a.tar --checkpoint-action=exec=sh",
                "go run .",
                "go test -exec=./x ./...",
                "cmake -P script.cmake",
                "cmake -E rm -rf build",
                "zip -T --unzip-command=sh a.zip a",
                "valgrind rm -rf build",
                "bear -- curl http://example.com",
            ],
        );
        assert_class(
            &r,
            CommandClass::Dev,
            &[
                "python3 -m pytest -q",
                "go test ./...",
                "cmake -S . -B build",
                "valgrind --leak-check=full ./app",
            ],
        );
        for command in ["python3 script.py", "git push", "sed -f x a", "cat .env"] {
            assert_eq!(
                key(&r, "Bash", &json!({ "command": command })),
                None,
                "{command}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn expansions_redirections_and_symlink_chains_cannot_leave_the_workspace() {
        use std::os::unix::fs::symlink;
        let (r, dir) = rules(Policy::WorkspaceWrite);
        let _ = std::fs::create_dir_all(dir.join("src/deep"));
        for (name, target) in [
            ("chain-a", PathBuf::from("chain-b")),
            ("chain-b", PathBuf::from("/etc")),
            ("dangling", PathBuf::from("/nonexistent-embedide/file")),
            ("loop-link", PathBuf::from("loop-link")),
            ("down", PathBuf::from("src/deep")),
        ] {
            let _ = std::fs::remove_file(dir.join(name));
            symlink(target, dir.join(name)).unwrap();
        }
        for path in [
            "chain-a/passwd",
            "chain-a/../x",
            "dangling",
            "loop-link",
            "down/../../../x",
        ] {
            assert_eq!(r.path(&dir, path), PathClass::Outside, "{path}");
        }
        assert_eq!(r.path(&dir, "down/file.c"), PathClass::Inside);
        assert_asks(
            &r,
            &[
                "echo x > dangling",
                "echo x >& /etc/x",
                "echo x >&/etc/x",
                "echo x >&2file/../../x",
                "echo x > $OUT",
                "echo x > out*",
                "cp a {src,/etc}",
                "cp a .?/x",
                "cp a .*",
                "cp */passwd .",
                "gcc -c $FILE",
                "cd src | cat ../a.c",
                "if true; then cd src | cat a.c; fi",
                "/usr/../tmp/embedide-evil/gcc a.c",
                "cat -- chain-a",
            ],
        );
        assert_class(
            &r,
            CommandClass::Dev,
            &[
                "echo x >&out.log",
                "echo x > out.txt 2>&1",
                "gcc *.c -o app",
            ],
        );
        assert_class(&r, CommandClass::Read, &["cat a.c 2>&1 >/dev/null"]);
    }

    #[test]
    fn policies_parse() {
        for p in Policy::ALL {
            assert_eq!(p.id().parse::<Policy>().unwrap(), p);
        }
        assert!("yolo".parse::<Policy>().is_err());
    }

    #[test]
    fn relative_sensitive_paths_symlinks_git_options_and_similar_keys_are_guarded() {
        let (r, dir) = rules(Policy::WorkspaceWrite);
        // Relative .env, .git internals, keys, and dangerous git options must ask.
        for cmd in [
            "cat .env",
            "cat .git/config",
            "cp a .git/hooks/pre-commit",
            "cat id_rsa",
            "git -c core.pager=evil log",
            "git --exec-path=. status",
            "LD_AUDIT=evil.so ./app",
            "PYTHONPATH=. python3 -m unittest",
        ] {
            assert!(
                matches!(r.command(cmd), CommandClass::Sensitive(_)),
                "{cmd}: {:?}",
                r.command(cmd)
            );
        }
        #[cfg(unix)]
        {
            let link = dir.join("sym-etc");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink("/etc", &link).unwrap();
            assert!(
                matches!(r.command("cat sym-etc/hosts"), CommandClass::Sensitive(_)),
                "relative symlink escaping workspace must ask"
            );
            std::fs::remove_file(&link).unwrap();
        }
        // AllowSimilar keys must never broaden in-workspace Edit to outside/sensitive files,
        // nor broaden single commands to compound/outside/privileged pipelines.
        let inside_edit = json!({"file_path": dir.join("src/a.c").display().to_string()});
        let outside_edit = json!({"file_path": "/etc/hosts"});
        let env_edit = json!({"file_path": dir.join(".env").display().to_string()});
        assert_eq!(
            key(&r, "Edit", &inside_edit).as_deref(),
            Some("edit:inside")
        );
        assert_eq!(key(&r, "Edit", &outside_edit), None);
        assert_eq!(key(&r, "Edit", &env_edit), None);
        assert_eq!(
            key(&r, "Bash", &json!({"command": "make -j4"})).as_deref(),
            Some("Bash:dev:make")
        );
        assert_eq!(
            key(&r, "Bash", &json!({"command": "make && rm -rf /"})),
            None
        );
        assert_eq!(key(&r, "Bash", &json!({"command": "rm /etc/hosts"})), None);
        assert_eq!(key(&r, "Bash", &json!({"command": "sudo make"})), None);
        assert_eq!(key(&r, "Bash", &json!({"command": "rm build/a.o"})), None);
    }
}
