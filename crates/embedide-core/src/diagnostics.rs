//! Conservative compiler diagnostics, independent of terminal rendering.
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, path::PathBuf};

/// One compiler location. Lines and columns are one based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// error, warning, note or help.
    pub severity: String,
    /// Compiler explanation.
    pub message: String,
    /// May refer outside the workspace.
    pub file: Option<PathBuf>,
    /// One based source line.
    pub line: usize,
    /// One based Unicode scalar column, as emitted by the compiler.
    pub column: usize,
    /// Optional diagnostic identifier.
    pub code: Option<String>,
    /// Producing tool.
    pub source: String,
}

/// Strip ANSI SGR escape sequences (`\x1b[...m`) before parsing diagnostics.
fn strip_ansi(line: &str) -> Cow<'_, str> {
    if !line.contains('\x1b') {
        return Cow::Borrowed(line);
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut last = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || matches!(bytes[j], b';' | b':'))
            {
                j += 1;
            }
            if bytes.get(j) == Some(&b'm') {
                out.push_str(&line[last..i]);
                i = j + 1;
                last = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&line[last..]);
    Cow::Owned(out)
}

/// Split a trailing compiler flag code such as `[-Wunused-variable]` or `[-Werror=format]`.
fn split_flag_code(rest: &str) -> (&str, Option<String>) {
    let trimmed = rest.trim_end();
    if let Some((msg, tail)) = trimmed.rsplit_once(" [") {
        if let Some(code) = tail.strip_suffix(']') {
            if code.starts_with('-') && code.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic)
            {
                return (msg.trim_end(), Some(code.to_string()));
            }
        }
    }
    (trimmed, None)
}

/// Parse Cargo JSON first, then GCC/Clang `path:line:column: severity: text`,
/// CMake, R, Go, linker, and GNU/BSD Make diagnostics.
/// Human output without a reliable location remains in the output console.
pub fn parse(line: &str) -> Option<Diagnostic> {
    let clean = strip_ansi(line);
    parse_clean(&clean)
}

fn parse_clean(line: &str) -> Option<Diagnostic> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
        if value["reason"] != "compiler-message" {
            return None;
        }
        let message = &value["message"];
        let span = message["spans"]
            .as_array()?
            .iter()
            .find(|s| s["is_primary"] == true);
        return Some(Diagnostic {
            severity: message["level"].as_str()?.into(),
            message: message["message"].as_str()?.into(),
            file: span
                .and_then(|s| s["file_name"].as_str())
                .map(PathBuf::from),
            line: span.and_then(|s| s["line_start"].as_u64()).unwrap_or(1) as usize,
            column: span.and_then(|s| s["column_start"].as_u64()).unwrap_or(1) as usize,
            code: message["code"]["code"].as_str().map(str::to_owned),
            source: "rustc".into(),
        });
    }
    // GCC/Clang/llvm-mc: `path:line:column: severity: text`; NASM:
    // `path:line: error: text`; GNU as: `path:line: Error: text`.
    for (marker, severity) in [
        (": fatal error: ", "fatal error"),
        (": error: ", "error"),
        (": Error: ", "error"),
        (": warning: ", "warning"),
        (": Warning: ", "warning"),
        (": note: ", "note"),
    ] {
        let Some((location, message)) = line.split_once(marker) else {
            continue;
        };
        let number = |s: &str| s.trim().parse::<usize>().ok();
        let mut parts = location.rsplitn(3, ':');
        let (last, middle, first) = (parts.next(), parts.next(), parts.next());
        let (file, row, column) = match (first, middle.and_then(number), last.and_then(number)) {
            (Some(file), Some(row), Some(column)) => (file, row, column),
            _ => match (middle, last.and_then(number)) {
                // No column: `path:line`, where the path may itself contain ':'.
                (Some(_), Some(row)) => (
                    location.rsplit_once(':').map_or(location, |(f, _)| f),
                    row,
                    1,
                ),
                _ => continue,
            },
        };
        if file.is_empty() || file.starts_with(' ') {
            continue;
        }
        let (msg, code) = split_flag_code(message);
        return Some(Diagnostic {
            severity: severity.into(),
            message: msg.into(),
            file: Some(file.into()),
            line: row.max(1),
            column: column.max(1),
            code,
            source: "compiler".into(),
        });
    }
    if line.starts_with("CMake Error") {
        return Some(Diagnostic {
            severity: "error".into(),
            message: line.into(),
            file: None,
            line: 1,
            column: 1,
            code: None,
            source: "cmake".into(),
        });
    }
    // R `parse(file=...)` errors: `Error in parse(...) : file.R:3:1: unexpected symbol`
    // or continuation line `  file.R:3:1: unexpected symbol`.
    if let Some(diag) = parse_r_location_message(line) {
        return Some(diag);
    }
    if let Some(diag) = parse_go(line) {
        return Some(diag);
    }
    if let Some(diag) = parse_linker_or_make(line) {
        return Some(diag);
    }
    None
}

/// Parse Go compiler diagnostics: `path.go:line:col: message` or `path.go:line: message`.
fn parse_go(line: &str) -> Option<Diagnostic> {
    let (location, message) = line.split_once(": ")?;
    let msg = message.trim();
    if msg.is_empty() {
        return None;
    }
    let number = |s: &str| s.trim().parse::<usize>().ok();
    let mut parts = location.rsplitn(3, ':');
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    let (file, row, column) = match (first, middle.and_then(number), last.and_then(number)) {
        (Some(file), Some(row), Some(column)) => (file, row, column),
        _ => match (middle, last.and_then(number)) {
            (Some(_), Some(row)) => (
                location.rsplit_once(':').map_or(location, |(f, _)| f),
                row,
                1,
            ),
            _ => return None,
        },
    };
    if file.is_empty() || file.starts_with(' ') || !file.ends_with(".go") {
        return None;
    }
    Some(Diagnostic {
        severity: "error".into(),
        message: msg.into(),
        file: Some(PathBuf::from(file)),
        line: row.max(1),
        column: column.max(1),
        code: None,
        source: "go".into(),
    })
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn strip_make_level(prog: &str) -> &str {
    if let Some((head, tail)) = prog.split_once('[') {
        if let Some(num) = tail.strip_suffix(']') {
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                return head;
            }
        }
    }
    prog
}

fn is_make_binary(prog: &str) -> bool {
    let base = base_name(strip_make_level(prog.trim()));
    matches!(
        base,
        "make" | "gmake" | "bmake" | "pmake" | "nmake" | "mingw32-make"
    )
}

fn is_linker_binary(prog: &str) -> bool {
    let base = base_name(prog.trim());
    matches!(
        base,
        "ld" | "ld.lld" | "ld.bfd" | "ld.gold" | "lld" | "collect2"
    ) || base.ends_with("-ld")
        || base.ends_with("-ld.bfd")
        || base.ends_with("-ld.gold")
        || base.ends_with("-ld.lld")
        || base.ends_with("-collect2")
}

fn is_tool_binary_name(path: &str) -> bool {
    is_make_binary(path) || is_linker_binary(path)
}

fn strip_linker_prefix_and_severity(raw: &str) -> (&str, &'static str) {
    let mut s = raw.trim().trim_end_matches(':').trim();
    if is_linker_binary(s) {
        return ("", "error");
    }
    if let Some((head, tail)) = s.split_once(':') {
        if is_linker_binary(head.trim()) {
            s = tail.trim();
        }
    }
    let mut severity = "error";
    for (prefix, sev) in [
        ("fatal error", "error"),
        ("error", "error"),
        ("warning", "warning"),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with(' ') {
                severity = sev;
                s = rest.trim_start_matches(':').trim();
                break;
            }
        }
    }
    if is_linker_binary(s) {
        return ("", severity);
    }
    (s.trim_end_matches(':').trim(), severity)
}

fn split_location(location: &str) -> Option<(PathBuf, usize)> {
    let trimmed = location.trim();
    if let Some((file, rest)) = trimmed.rsplit_once(':') {
        if let Ok(line) = rest.trim().parse::<usize>() {
            if !file.is_empty() && !file.starts_with(' ') {
                return Some((PathBuf::from(file), line.max(1)));
            }
        }
    }
    // `(file.o:(.text+0x12))` or `(file.c:42)`
    if let Some(inner) = trimmed
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('(').map(|(_, r)| r))
    {
        if let Some((file, rest)) = inner.split_once(':') {
            let row = rest.trim().parse::<usize>().unwrap_or(1).max(1);
            if !file.is_empty() {
                return Some((PathBuf::from(file), row));
            }
        }
    }
    if !trimmed.is_empty() && !trimmed.contains(' ') {
        return Some((PathBuf::from(trimmed), 1));
    }
    None
}

/// Parse GNU ld / ld.lld / collect2 / GNU & BSD Make failure messages cleanly.
fn parse_linker_or_make(line: &str) -> Option<Diagnostic> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    // BSD make: `make: "Makefile" line 12: Need an operator`
    if let Some((prog, rest)) = trimmed.split_once(": \"") {
        if is_make_binary(prog) {
            if let Some((file_str, after_file)) = rest.split_once("\" line ") {
                if let Some((line_str, msg)) = after_file.split_once(':') {
                    if let Ok(row) = line_str.trim().parse::<usize>() {
                        if !file_str.is_empty() && !is_tool_binary_name(file_str) {
                            let msg = msg.trim();
                            let (severity, code, message) =
                                if let Some(warn_msg) = msg.strip_prefix("warning:") {
                                    ("warning", "make-warning", warn_msg.trim())
                                } else {
                                    ("error", "make-error", msg)
                                };
                            return Some(Diagnostic {
                                severity: severity.into(),
                                message: message.into(),
                                file: Some(PathBuf::from(file_str)),
                                line: row.max(1),
                                column: 1,
                                code: Some(code.into()),
                                source: "make".into(),
                            });
                        }
                    }
                }
            }
        }
    }
    // `make: *** [Makefile:22: all] Error 2` or `Makefile:12: *** missing separator.`
    if let Some((loc, rest)) = trimmed.split_once(": *** ") {
        let rest_trimmed = rest.trim();
        let bracket_loc = rest_trimmed
            .strip_prefix('[')
            .and_then(|s| s.split_once(']'))
            .and_then(|(inside, _)| {
                let target = if let Some((h, _)) = inside.rsplit_once(": ") {
                    h
                } else {
                    match inside.rsplit_once(':') {
                        Some((h, tail)) if tail.trim().parse::<usize>().is_err() => h,
                        _ => inside,
                    }
                };
                split_location(target)
            })
            .filter(|(f, _)| !is_tool_binary_name(&f.to_string_lossy()));
        let chosen = bracket_loc.or_else(|| {
            split_location(loc).filter(|(f, _)| !is_tool_binary_name(&f.to_string_lossy()))
        });
        let (file, row) = chosen.map(|(f, l)| (Some(f), l)).unwrap_or((None, 1));
        return Some(Diagnostic {
            severity: "error".into(),
            message: rest_trimmed.into(),
            file,
            line: row,
            column: 1,
            code: Some("make-error".into()),
            source: "make".into(),
        });
    }
    let patterns = [
        ("undefined reference to ", "undefined-reference"),
        ("undefined symbol: ", "undefined-reference"),
        ("multiple definition of ", "multiple-definition"),
        ("duplicate symbol: ", "multiple-definition"),
        ("will not fit in region ", "region-overflow"),
        ("overflowed by ", "region-overflow"),
        ("unable to find library ", "missing-library"),
        ("cannot find -l", "missing-library"),
        ("relocation truncated to fit", "relocation-overflow"),
    ];
    for (needle, code) in patterns {
        let Some(pos) = trimmed.find(needle) else {
            continue;
        };
        let (loc_part, severity) = strip_linker_prefix_and_severity(&trimmed[..pos]);
        let (file, row) = loc_part
            .rsplit_once(" in function ")
            .map(|(head, _)| head.trim_end_matches(':'))
            .and_then(split_location)
            .or_else(|| split_location(loc_part))
            .filter(|(f, _)| !is_tool_binary_name(&f.to_string_lossy()))
            .map(|(f, l)| (Some(f), l))
            .unwrap_or((None, 1));
        return Some(Diagnostic {
            severity: severity.into(),
            message: trimmed[pos..].trim().into(),
            file,
            line: row,
            column: 1,
            code: Some(code.into()),
            source: "linker".into(),
        });
    }
    None
}

fn parse_make_directory(line: &str) -> Option<(bool, PathBuf)> {
    let trimmed = line.trim();
    for (marker, entering) in [
        (": Entering directory ", true),
        (": Leaving directory ", false),
    ] {
        let Some((prog, raw_dir)) = trimmed.split_once(marker) else {
            continue;
        };
        if !is_make_binary(prog) {
            continue;
        }
        let dir = raw_dir
            .trim()
            .trim_start_matches(['\'', '`', '"'])
            .trim_end_matches(['\'', '"']);
        if !dir.is_empty() {
            return Some((entering, PathBuf::from(dir)));
        }
    }
    None
}

fn parse_lld_referenced_by(line: &str) -> Option<(PathBuf, usize)> {
    let rest = line.trim_start().strip_prefix(">>> referenced by ")?.trim();
    let (file, row) = split_location(rest)?;
    if is_tool_binary_name(&file.to_string_lossy()) {
        return None;
    }
    Some((file, row))
}

fn parse_rustc_header(line: &str) -> Option<(String, Option<String>, String)> {
    for (prefix, severity) in [("error", "error"), ("warning", "warning")] {
        let Some(after) = line.strip_prefix(prefix) else {
            continue;
        };
        if let Some(msg) = after.strip_prefix(": ") {
            let msg = msg.trim();
            if !msg.is_empty() {
                return Some((severity.into(), None, msg.into()));
            }
        } else if let Some(rest) = after.strip_prefix('[') {
            let Some((code, msg)) = rest.split_once("]: ") else {
                continue;
            };
            let code = code.trim();
            let msg = msg.trim();
            if !code.is_empty() && !code.chars().any(char::is_whitespace) && !msg.is_empty() {
                return Some((severity.into(), Some(code.into()), msg.into()));
            }
        }
    }
    None
}

fn parse_rustc_location(line: &str) -> Option<(PathBuf, usize, usize)> {
    let location = line.trim_start().strip_prefix("--> ")?.trim();
    let number = |s: &str| s.trim().parse::<usize>().ok();
    let mut parts = location.rsplitn(3, ':');
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    let (file, row, column) = match (first, middle.and_then(number), last.and_then(number)) {
        (Some(file), Some(row), Some(column)) => (file, row, column),
        _ => match (middle, last.and_then(number)) {
            (Some(_), Some(row)) => (
                location.rsplit_once(':').map_or(location, |(f, _)| f),
                row,
                1,
            ),
            _ => return None,
        },
    };
    if file.is_empty() || file.starts_with(' ') {
        return None;
    }
    Some((PathBuf::from(file), row.max(1), column.max(1)))
}

fn parse_python_frame(line: &str) -> Option<(PathBuf, usize)> {
    let rest = line.trim_start().strip_prefix("File \"")?;
    let (path, after) = rest.split_once("\", line ")?;
    if path.is_empty() {
        return None;
    }
    let digit_len = after.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len == 0 {
        return None;
    }
    let tail = &after[digit_len..];
    if !tail.is_empty() && !tail.starts_with(',') && !tail.starts_with(char::is_whitespace) {
        return None;
    }
    let row = after[..digit_len].parse::<usize>().ok()?;
    Some((PathBuf::from(path), row.max(1)))
}

fn is_python_exception_type(name: &str) -> bool {
    let mut last = "";
    for seg in name.split('.') {
        let bytes = seg.as_bytes();
        if bytes.is_empty()
            || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
            || !bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return false;
        }
        last = seg;
    }
    !last.is_empty()
        && (last.ends_with("Error")
            || last.ends_with("Exception")
            || last.ends_with("Warning")
            || last.ends_with("Interrupt")
            || last.ends_with("Exit")
            || matches!(last, "StopIteration" | "StopAsyncIteration"))
}

fn parse_python_exception(line: &str) -> Option<(String, String)> {
    if line.is_empty() || line.starts_with(char::is_whitespace) {
        return None;
    }
    let trimmed = line.trim_end();
    if let Some((exc, _)) = trimmed.split_once(": ") {
        if is_python_exception_type(exc) {
            return Some((exc.to_string(), trimmed.to_string()));
        }
        return None;
    }
    if is_python_exception_type(trimmed) {
        return Some((trimmed.to_string(), trimmed.to_string()));
    }
    None
}

/// Parse R `parse()` diagnostics: `[Error in parse(...) : ]path.R:line:col: message`.
fn parse_r_location_message(line: &str) -> Option<Diagnostic> {
    let trimmed = line.trim();
    let body = if let Some(rest) = trimmed.strip_prefix("Error in ") {
        rest.split_once(" : ").map(|(_, tail)| tail.trim())?
    } else if line.starts_with(' ') {
        trimmed
    } else {
        return None;
    };
    let (loc, message) = body.split_once(": ")?;
    let mut parts = loc.rsplitn(3, ':');
    let col = parts.next()?.trim().parse::<usize>().ok()?;
    let row = parts.next()?.trim().parse::<usize>().ok()?;
    let file = parts.next()?;
    let lower = file.to_ascii_lowercase();
    if file.is_empty()
        || (!lower.ends_with(".r") && !lower.ends_with(".rmd") && !lower.ends_with(".qmd"))
    {
        return None;
    }
    Some(Diagnostic {
        severity: "error".into(),
        message: message.trim().into(),
        file: Some(PathBuf::from(file)),
        line: row.max(1),
        column: col.max(1),
        code: None,
        source: "R".into(),
    })
}

/// Stateful line parser. It understands everything [`parse`] does and also multi-line
/// layouts from gfortran (including pre-GCC-10 bare excerpts and dual-caret errors),
/// human `rustc`, Python tracebacks, `ld.lld` `>>> referenced by` locations, and
/// recursive GNU make directory changes.
///
/// Feed output lines in order; a diagnostic is returned when its message or location arrives.
/// For `ld.lld` errors without a file path, the unlocated linker error is emitted immediately
/// (so callers using [`Parser::feed`] never lose the final line without a flush step), and a
/// subsequent `>>> referenced by` line re-emits the diagnostic with the referenced location.
#[derive(Debug, Default, Clone)]
pub struct Parser {
    pending: Option<(PathBuf, usize, usize)>,
    pending_rustc: Option<(String, Option<String>, String)>,
    pending_python: Option<(PathBuf, usize)>,
    pending_linker: Option<Diagnostic>,
    make_dirs: Vec<PathBuf>,
}

/// `path:line:col:`, `path:line:col-col:` or the older `path:line.col:` with nothing after the colon.
fn location_only(line: &str) -> Option<(PathBuf, usize, usize)> {
    let body = line.trim_end().strip_suffix(':')?;
    if body.is_empty() || body.starts_with(' ') {
        return None;
    }
    // Older gfortran: `file.f90:12.5`
    if let Some((file, rest)) = body.rsplit_once(':') {
        if let Some((row, col)) = rest.split_once('.') {
            if let (Ok(row), Ok(col)) = (row.parse::<usize>(), col.parse::<usize>()) {
                return Some((PathBuf::from(file), row.max(1), col.max(1)));
            }
        }
    }
    let mut parts = body.rsplitn(3, ':');
    let col = parts.next()?;
    let row = parts.next()?;
    let file = parts.next()?;
    // A column range (`27-29`) keeps its first column.
    let col = col.split('-').next()?;
    let (Ok(row), Ok(col)) = (row.trim().parse::<usize>(), col.trim().parse::<usize>()) else {
        return None;
    };
    (!file.is_empty()).then(|| (PathBuf::from(file), row.max(1), col.max(1)))
}

impl Parser {
    /// Forget any half-read diagnostic and tracked make directories (call at the start of a new build).
    pub fn reset(&mut self) {
        self.pending = None;
        self.pending_rustc = None;
        self.pending_python = None;
        self.pending_linker = None;
        self.make_dirs.clear();
    }

    fn resolve_dir(&self, diag: &mut Diagnostic) {
        if let Some(dir) = self.make_dirs.last() {
            if let Some(file) = diag.file.as_mut() {
                if file.is_relative() {
                    *file = dir.join(&*file);
                }
            }
        }
    }

    /// Consume one output line.
    pub fn feed(&mut self, line: &str) -> Option<Diagnostic> {
        let clean = strip_ansi(line);
        let line = clean.trim_end();

        if let Some((entering, dir)) = parse_make_directory(line) {
            if entering {
                self.make_dirs.push(dir);
            } else if let Some(pos) = self.make_dirs.iter().rposition(|p| p == &dir) {
                self.make_dirs.truncate(pos);
            } else {
                self.make_dirs.pop();
            }
            return None;
        }
        if let Some((file, row)) = parse_lld_referenced_by(line) {
            if let Some(mut diag) = self.pending_linker.take() {
                diag.file = Some(file);
                diag.line = row;
                diag.column = 1;
                self.resolve_dir(&mut diag);
                return Some(diag);
            }
            return None;
        }
        if let Some((file, row, column)) = parse_rustc_location(line) {
            if let Some((severity, code, message)) = self.pending_rustc.take() {
                let mut diag = Diagnostic {
                    severity,
                    message,
                    file: Some(file),
                    line: row,
                    column,
                    code,
                    source: "rustc".into(),
                };
                self.resolve_dir(&mut diag);
                return Some(diag);
            }
        }
        if let Some(hdr) = parse_rustc_header(line) {
            self.pending = None;
            self.pending_python = None;
            self.pending_linker = None;
            self.pending_rustc = Some(hdr);
            return None;
        }
        if let Some(frame) = parse_python_frame(line) {
            self.pending = None;
            self.pending_rustc = None;
            self.pending_linker = None;
            self.pending_python = Some(frame);
            return None;
        }
        if let Some((file, row)) = self.pending_python.clone() {
            if let Some((code, message)) = parse_python_exception(line) {
                self.pending_python = None;
                let mut diag = Diagnostic {
                    severity: "error".into(),
                    message,
                    file: Some(file),
                    line: row,
                    column: 1,
                    code: Some(code),
                    source: "python".into(),
                };
                self.resolve_dir(&mut diag);
                return Some(diag);
            }
            if !line.is_empty() && !line.starts_with(char::is_whitespace) {
                self.pending_python = None;
            }
        }
        if self.pending_rustc.is_some() && !line.is_empty() {
            self.pending_rustc = None;
        }
        if let Some(loc) = location_only(line) {
            // Preserve the first caret location on gfortran dual-caret diagnostics.
            if self.pending.is_none() {
                self.pending = Some(loc);
            }
            self.pending_linker = None;
            return None;
        }
        if let Some((file, row, column)) = self.pending.clone() {
            for (marker, severity) in [
                ("Fatal Error: ", "fatal error"),
                ("Internal Error: ", "error"),
                ("Error: ", "error"),
                ("Warning: ", "warning"),
                ("Note: ", "note"),
            ] {
                if let Some(rest) = line.strip_prefix(marker) {
                    self.pending = None;
                    let (message, code) = split_flag_code(rest);
                    let mut diag = Diagnostic {
                        severity: severity.into(),
                        message: message.into(),
                        file: Some(file),
                        line: row,
                        column,
                        code,
                        source: "compiler".into(),
                    };
                    self.resolve_dir(&mut diag);
                    return Some(diag);
                }
            }
            // Source excerpt (including indented pre-GCC-10 bare excerpts), caret line, or blank line.
            let t = line.trim_start();
            let excerpt = line.is_empty()
                || line.starts_with(char::is_whitespace)
                || t.starts_with('|')
                || t.chars().next().is_some_and(|c| c.is_ascii_digit());
            if !excerpt {
                self.pending = None;
            }
        }
        if !line.trim_start().starts_with(">>>") {
            self.pending_linker = None;
        }
        if let Some(mut diag) = parse_clean(line) {
            self.pending = None;
            if diag.source == "linker" && diag.file.is_none() {
                self.pending_linker = Some(diag.clone());
            }
            self.resolve_dir(&mut diag);
            return Some(diag);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(lines: &[&str]) -> Vec<Diagnostic> {
        let mut p = Parser::default();
        lines.iter().filter_map(|l| p.feed(l)).collect()
    }

    #[test]
    fn gfortran_multi_line_errors_and_warnings() {
        let d = feed_all(&[
            "src/physics.f90:11:27:",
            "",
            "   11 |       u(i) = t(i) + 0.25 +*(t(i-1))",
            "      |                           1",
            "Error: Syntax error in expression at (1)",
            "a_main.f90:12:31:",
            "",
            "   12 |   print '(a,f8.3)', 'mid=', t(n/2)",
            "      |                               1",
            "Warning: Integer division truncated to constant '5' at (1) [-Winteger-division]",
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].severity, "error");
        assert_eq!(
            (
                d[0].file.as_deref().unwrap().to_str().unwrap(),
                d[0].line,
                d[0].column
            ),
            ("src/physics.f90", 11, 27)
        );
        assert_eq!(d[0].message, "Syntax error in expression at (1)");
        assert_eq!(d[1].severity, "warning");
        assert_eq!(d[1].code.as_deref(), Some("-Winteger-division"));
        assert_eq!((d[1].line, d[1].column), (12, 31));
    }

    #[test]
    fn gfortran_column_ranges_and_old_dot_style() {
        let d = feed_all(&[
            "x.f90:3:5-9:",
            "",
            "Error: bad",
            "y.f:7.2:",
            "Fatal Error: Cannot open module file 'm.mod'",
        ]);
        assert_eq!((d[0].line, d[0].column), (3, 5));
        assert_eq!(
            (d[1].line, d[1].column, d[1].severity.as_str()),
            (7, 2, "fatal error")
        );
    }

    #[test]
    fn gfortran_pre10_bare_excerpt_and_dual_caret_preserve_first_location() {
        let d = feed_all(&[
            "src/legacy.f90:11.27:",
            "",
            "      u(i) = t(i) + 0.25 +*(t(i-1))",
            "                          1",
            "Error: Syntax error in expression at (1)",
            "src/dual.f90:10:5:",
            "",
            "   10 |   x = a + b",
            "      |       1",
            "src/dual.f90:12:9:",
            "",
            "   12 |   y = c + d",
            "      |           2",
            "Error: Type mismatch at (1) and (2)",
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(
            (d[0].file.as_deref(), d[0].line, d[0].column),
            (Some(std::path::Path::new("src/legacy.f90")), 11, 27)
        );
        assert_eq!(
            (d[1].file.as_deref(), d[1].line, d[1].column),
            (Some(std::path::Path::new("src/dual.f90")), 10, 5)
        );
    }

    #[test]
    fn ansi_escape_sequences_and_warning_flags_are_parsed() {
        let d = parse("\x1b[1;37msrc/main.c:8:5:\x1b[0m \x1b[1;35mwarning:\x1b[0m unused variable 'x' [-Wunused-variable]\x1b[0m")
            .unwrap();
        assert_eq!(d.severity, "warning");
        assert_eq!(d.file.as_deref(), Some(std::path::Path::new("src/main.c")));
        assert_eq!((d.line, d.column), (8, 5));
        assert_eq!(d.message, "unused variable 'x'");
        assert_eq!(d.code.as_deref(), Some("-Wunused-variable"));

        let err = parse(
            "src/main.c:9:1: error: implicit declaration [-Werror=implicit-function-declaration]",
        )
        .unwrap();
        assert_eq!(err.severity, "error");
        assert_eq!(err.message, "implicit declaration");
        assert_eq!(
            err.code.as_deref(),
            Some("-Werror=implicit-function-declaration")
        );
    }

    #[test]
    fn rustc_human_multiline_diagnostics_are_parsed() {
        let d = feed_all(&[
            "\x1b[1;31merror[E0425]\x1b[0m: cannot find value `x` in this scope",
            " \x1b[1;34m--> \x1b[0msrc/main.rs:4:5",
            "error: missing main function",
            " --> src/bin.rs:1:1",
            "warning: unused variable: `y`",
            " --> src/lib.rs:9:9",
            "warning[unused_variables]: unused variable: `z`",
            " --> src/lib.rs:10:9",
        ]);
        assert_eq!(d.len(), 4);
        assert_eq!(
            (
                d[0].severity.as_str(),
                d[0].code.as_deref(),
                d[0].file.as_deref(),
                d[0].line,
                d[0].column,
                d[0].source.as_str()
            ),
            (
                "error",
                Some("E0425"),
                Some(std::path::Path::new("src/main.rs")),
                4,
                5,
                "rustc"
            )
        );
        assert_eq!(d[0].message, "cannot find value `x` in this scope");
        assert_eq!(
            (d[1].severity.as_str(), d[1].code.as_deref()),
            ("error", None)
        );
        assert_eq!(
            (d[2].severity.as_str(), d[2].code.as_deref()),
            ("warning", None)
        );
        assert_eq!(
            (d[3].severity.as_str(), d[3].code.as_deref(), d[3].line),
            ("warning", Some("unused_variables"), 10)
        );
    }

    #[test]
    fn go_compiler_diagnostics_are_parsed() {
        let d = feed_all(&[
            "./main.go:12:5: undefined: missingHelper",
            "pkg/util.go:7: syntax error: unexpected }, expected expression",
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(
            (
                d[0].source.as_str(),
                d[0].severity.as_str(),
                d[0].file.as_deref(),
                d[0].line,
                d[0].column,
                d[0].message.as_str()
            ),
            (
                "go",
                "error",
                Some(std::path::Path::new("./main.go")),
                12,
                5,
                "undefined: missingHelper"
            )
        );
        assert_eq!(
            (
                d[1].file.as_deref(),
                d[1].line,
                d[1].column,
                d[1].message.as_str()
            ),
            (
                Some(std::path::Path::new("pkg/util.go")),
                7,
                1,
                "syntax error: unexpected }, expected expression"
            )
        );
    }

    #[test]
    fn python_traceback_diagnostics_pair_innermost_frame_with_exception() {
        let d = feed_all(&[
            "Traceback (most recent call last):",
            "  File \"main.py\", line 10, in <module>",
            "    run()",
            "  File \"pkg/helper.py\", line 4, in run",
            "    return unknown_var + 1",
            "NameError: name 'unknown_var' is not defined",
            "  File \"bad.py\", line 3",
            "    def broken(",
            "               ^",
            "SyntaxError: '(' was never closed",
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(
            (
                d[0].source.as_str(),
                d[0].severity.as_str(),
                d[0].code.as_deref(),
                d[0].file.as_deref(),
                d[0].line
            ),
            (
                "python",
                "error",
                Some("NameError"),
                Some(std::path::Path::new("pkg/helper.py")),
                4
            )
        );
        assert_eq!(d[0].message, "NameError: name 'unknown_var' is not defined");
        assert_eq!(
            (
                d[1].code.as_deref(),
                d[1].file.as_deref(),
                d[1].line,
                d[1].message.as_str()
            ),
            (
                Some("SyntaxError"),
                Some(std::path::Path::new("bad.py")),
                3,
                "SyntaxError: '(' was never closed"
            )
        );
    }

    #[test]
    fn single_line_formats_still_work_and_stale_locations_are_dropped() {
        let d = feed_all(&[
            "a.c:1:2: error: boom",
            "b.f90:4:1:",
            "unrelated text",
            "Error: not attached",
        ]);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].file.as_deref().unwrap().to_str().unwrap(), "a.c");
    }

    #[test]
    fn r_parse_errors_single_and_multiline() {
        let d = feed_all(&[
            "Error in parse(file = commandArgs(trailingOnly = TRUE)[1]) : ",
            "  main.R:4:7: unexpected symbol",
            "Error in parse(file = \"a.R\") : a.R:2:1: unexpected ')'",
        ]);
        assert_eq!(d.len(), 2);
        assert_eq!(
            (
                d[0].file.as_deref().unwrap().to_str().unwrap(),
                d[0].line,
                d[0].column,
                d[0].message.as_str()
            ),
            ("main.R", 4, 7, "unexpected symbol")
        );
        assert_eq!(
            (
                d[1].file.as_deref().unwrap().to_str().unwrap(),
                d[1].line,
                d[1].column,
                d[1].message.as_str()
            ),
            ("a.R", 2, 1, "unexpected ')'")
        );
    }

    #[test]
    fn linker_and_make_errors_are_structured() {
        let d = feed_all(&[
            "src/main.c:14: undefined reference to `pid_step'",
            "ld.lld: error: undefined symbol: missing_fn",
            "build/a.o:(.text+0x0): multiple definition of `foo'",
            "arm-none-eabi-ld: region `FLASH' overflowed by 4096 bytes",
            "/usr/bin/ld: cannot find -lfoo: No such file or directory",
            "make: *** [Makefile:22: all] Error 2",
        ]);
        assert_eq!(d.len(), 6);
        assert_eq!(d[0].source, "linker");
        assert_eq!(d[0].code.as_deref(), Some("undefined-reference"));
        assert_eq!(
            d[0].file.as_deref().unwrap().to_str().unwrap(),
            "src/main.c"
        );
        assert_eq!(d[0].line, 14);
        assert_eq!(d[1].code.as_deref(), Some("undefined-reference"));
        assert_eq!(d[1].file, None);
        assert_eq!(d[2].code.as_deref(), Some("multiple-definition"));
        assert_eq!(d[3].code.as_deref(), Some("region-overflow"));
        assert_eq!(d[3].file, None);
        assert_eq!(d[4].code.as_deref(), Some("missing-library"));
        assert_eq!(d[4].file, None);
        assert_eq!(d[5].source, "make");
        assert_eq!(d[5].code.as_deref(), Some("make-error"));
        assert_eq!(d[5].file.as_deref(), Some(std::path::Path::new("Makefile")));
        assert_eq!(d[5].line, 22);
    }

    #[test]
    fn lld_missing_lib_referenced_by_bsd_make_and_make_directories() {
        let d = feed_all(&[
            "ld: cannot find -lbar",
            "ld.lld: error: unable to find library -lfoo",
            ">>> referenced by main.c:12",
            "make: \"Makefile\" line 12: Need an operator",
            "make[1]: Entering directory '/abs/sub'",
            "src/app.c:5:3: error: broken",
            "make[1]: *** [GNUmakefile:18: all] Error 2",
            "make[1]: Leaving directory '/abs/sub'",
            "other.c:2:1: warning: outside [-Wunused]",
        ]);
        assert_eq!(d.len(), 7);
        assert_eq!(
            (d[0].file.as_deref(), d[0].code.as_deref()),
            (None, Some("missing-library"))
        );
        assert_eq!(
            (d[1].file.as_deref(), d[1].code.as_deref()),
            (None, Some("missing-library"))
        );
        assert_eq!(
            (d[2].file.as_deref(), d[2].line, d[2].code.as_deref()),
            (
                Some(std::path::Path::new("main.c")),
                12,
                Some("missing-library")
            )
        );
        assert_eq!(
            (d[3].source.as_str(), d[3].file.as_deref(), d[3].line),
            ("make", Some(std::path::Path::new("Makefile")), 12)
        );
        assert_eq!(
            (d[4].file.as_deref(), d[4].line),
            (Some(std::path::Path::new("/abs/sub/src/app.c")), 5)
        );
        assert_eq!(
            (d[5].source.as_str(), d[5].file.as_deref(), d[5].line),
            (
                "make",
                Some(std::path::Path::new("/abs/sub/GNUmakefile")),
                18
            )
        );
        assert_eq!(
            (d[6].file.as_deref(), d[6].code.as_deref()),
            (Some(std::path::Path::new("other.c")), Some("-Wunused"))
        );
    }
}
