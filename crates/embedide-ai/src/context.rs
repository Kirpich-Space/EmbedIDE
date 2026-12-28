//! What is sent to a provider. Only files the user names are attached;
//! the workspace is never uploaded wholesale. Exclusions (project `[ai]
//! exclude` plus built-in secret patterns) and a byte budget apply, and the
//! result lists exactly which bytes of which files are included.
use crate::{Error, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Patterns that are never sent, whatever the project says.
pub const ALWAYS_EXCLUDED: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    "credentials*",
    ".git/**",
    "**/.git/**",
    "secrets/**",
    "**/secrets/**",
    ".netrc",
    "*.keystore",
];

/// One attached file.
#[derive(Debug, Clone, Serialize)]
pub struct ContextFile {
    /// Path as shown to the model (project-relative when possible).
    pub path: String,
    /// Bytes included.
    pub bytes: usize,
    /// True when the budget cut the file.
    pub truncated: bool,
}

/// A file that was not attached, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Refused {
    /// Path.
    pub path: String,
    /// Reason.
    pub reason: String,
}

/// The attachment set.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Context {
    /// Included files.
    pub files: Vec<ContextFile>,
    /// Excluded files.
    pub refused: Vec<Refused>,
    /// The text block sent to the model.
    #[serde(skip)]
    pub text: String,
}

/// Simple glob: `*` (no `/`), `**` (anything), `?` (one char).
/// Runs in O(pattern * path) time with no exponential backtracking.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn match_bytes(p: &[u8], s: &[u8]) -> bool {
        #[derive(Clone, Copy)]
        enum Tok {
            StarStar,
            Star,
            Any,
            Lit(u8),
        }
        let mut toks = Vec::with_capacity(p.len());
        let mut i = 0;
        while i < p.len() {
            if p[i] == b'*' && p.get(i + 1) == Some(&b'*') {
                toks.push(Tok::StarStar);
                i += if p.get(i + 2) == Some(&b'/') { 3 } else { 2 };
            } else if p[i] == b'*' {
                toks.push(Tok::Star);
                i += 1;
            } else if p[i] == b'?' {
                toks.push(Tok::Any);
                i += 1;
            } else {
                toks.push(Tok::Lit(p[i]));
                i += 1;
            }
        }
        let mut dp = vec![false; s.len() + 1];
        dp[0] = true;
        for tok in toks {
            let mut next = vec![false; s.len() + 1];
            match tok {
                Tok::StarStar => {
                    let mut seen = false;
                    for j in 0..=s.len() {
                        seen |= dp[j];
                        next[j] = seen;
                    }
                }
                Tok::Star => {
                    let mut seen = false;
                    for j in 0..=s.len() {
                        if j > 0 && s[j - 1] == b'/' {
                            seen = false;
                        }
                        seen |= dp[j];
                        next[j] = seen;
                    }
                }
                Tok::Any => {
                    for j in 0..s.len() {
                        if dp[j] && s[j] != b'/' {
                            next[j + 1] = true;
                        }
                    }
                }
                Tok::Lit(ch) => {
                    for j in 0..s.len() {
                        if dp[j] && s[j] == ch {
                            next[j + 1] = true;
                        }
                    }
                }
            }
            dp = next;
        }
        dp[s.len()]
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    match_bytes(pattern.as_bytes(), path.as_bytes())
        || (!pattern.contains('/') && match_bytes(pattern.as_bytes(), name.as_bytes()))
}

fn shown_path(root: Option<&Path>, p: &Path) -> String {
    let abs = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    root.and_then(|r| r.canonicalize().ok())
        .and_then(|r| {
            abs.strip_prefix(&r)
                .ok()
                .map(|x| x.to_string_lossy().replace('\\', "/"))
        })
        .unwrap_or_else(|| abs.to_string_lossy().replace('\\', "/"))
}

/// Attach files within `max_bytes`, applying exclusions.
pub fn gather(
    root: Option<&Path>,
    files: &[PathBuf],
    exclude: &[String],
    max_bytes: usize,
) -> Result<Context> {
    let mut ctx = Context::default();
    let mut budget = max_bytes;
    for f in files {
        let shown = shown_path(root, f);
        if let Some(pat) = ALWAYS_EXCLUDED
            .iter()
            .map(|s| s.to_string())
            .chain(exclude.iter().cloned())
            .find(|p| glob_match(p, &shown))
        {
            ctx.refused.push(Refused {
                path: shown,
                reason: format!("excluded by '{pat}'"),
            });
            continue;
        }
        let file = std::fs::File::open(f)
            .map_err(|e| Error::Config(format!("Cannot read {}: {e}", f.display())))?;
        let meta = file
            .metadata()
            .map_err(|e| Error::Config(format!("Cannot read {}: {e}", f.display())))?;
        if !meta.is_file() {
            ctx.refused.push(Refused {
                path: shown,
                reason: "not a regular file".into(),
            });
            continue;
        }
        // Bound the read so huge binary files cannot exhaust memory.
        let read_cap = budget.clamp(8192, 16 * 1024 * 1024).saturating_add(1);
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, read_cap as u64), &mut bytes)
            .map_err(|e| Error::Config(format!("Cannot read {}: {e}", f.display())))?;
        if bytes.contains(&0) {
            ctx.refused.push(Refused {
                path: shown,
                reason: "binary file".into(),
            });
            continue;
        }
        if budget == 0 {
            ctx.refused.push(Refused {
                path: shown,
                reason: format!("context budget of {max_bytes} bytes used up"),
            });
            continue;
        }
        let more_on_disk = meta.len() > bytes.len() as u64;
        let text = String::from_utf8_lossy(&bytes);
        let mut take = text.len().min(budget);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        budget -= take;
        ctx.text
            .push_str(&format!("File: {shown}\n```\n{}\n```\n\n", &text[..take]));
        ctx.files.push(ContextFile {
            path: shown,
            bytes: take,
            truncated: more_on_disk || take < text.len(),
        });
    }
    Ok(ctx)
}

/// Structured engineering facts attached on explicit request (`--with-elf`, `--with-index`, `--with-diagnostics`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct EngineeringEvidence {
    /// ELF binary metrics, Flash/RAM footprint, ABI and DWARF summary.
    pub elf_summary: Option<String>,
    /// Incremental project index summary (files, roles, linker scripts, SVDs).
    pub index_summary: Option<String>,
    /// Recent structured compiler/linker diagnostics.
    pub diagnostics_summary: Option<String>,
    /// Target MCU metadata and explicit verification disclaimers.
    pub hardware_summary: Option<String>,
}

/// Redact credential patterns from untrusted engineering output before formatting prompts.
pub fn redact_evidence(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if upper.contains("BEGIN PRIVATE KEY") || upper.contains("BEGIN RSA PRIVATE KEY") {
            out.push("<redacted private key line>".into());
            continue;
        }
        let mut clean_line = line.to_string();
        for prefix in ["sk-", "ghp_", "AIza", "Bearer "] {
            while let Some(pos) = clean_line.find(prefix) {
                let tail = clean_line[pos + prefix.len()..]
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                    .map(|off| pos + prefix.len() + off)
                    .unwrap_or(clean_line.len());
                clean_line.replace_range(pos..tail, "<redacted>");
            }
        }
        let words: Vec<String> = clean_line
            .split(' ')
            .map(|tok| {
                if let Some((lhs, _)) = tok.split_once('=') {
                    let key = lhs
                        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .to_ascii_uppercase();
                    if key.ends_with("_KEY")
                        || key.ends_with("_TOKEN")
                        || key.ends_with("_SECRET")
                        || key.ends_with("_PASSWORD")
                        || matches!(key.as_str(), "TOKEN" | "SECRET" | "API_KEY" | "PASSWORD")
                    {
                        return format!("{lhs}=<redacted>");
                    }
                }
                tok.to_string()
            })
            .collect();
        out.push(words.join(" "));
    }
    out.join("\n")
}

/// Render redacted engineering evidence inside `<engineering-evidence>` tags bounded to `max_bytes`.
pub fn format_evidence_block(ev: &EngineeringEvidence, max_bytes: usize) -> String {
    let mut body = String::from("<engineering-evidence>\n");
    for (tag, val) in [
        ("hardware", ev.hardware_summary.as_deref()),
        ("elf", ev.elf_summary.as_deref()),
        ("index", ev.index_summary.as_deref()),
        ("diagnostics", ev.diagnostics_summary.as_deref()),
    ] {
        if let Some(raw) = val {
            let clean = redact_evidence(raw);
            if !clean.trim().is_empty() {
                body.push_str(&format!("[{tag}]\n{}\n", clean.trim()));
            }
        }
    }
    body.push_str("</engineering-evidence>\n");
    if body.len() <= max_bytes {
        return body;
    }
    let footer = "\n...(truncated)\n</engineering-evidence>\n";
    let cap = max_bytes.saturating_sub(footer.len());
    let mut take = body.len().min(cap);
    while take > 0 && !body.is_char_boundary(take) {
        take -= 1;
    }
    let mut clipped = body[..take].to_string();
    clipped.push_str(footer);
    clipped
}

/// Append a preformatted evidence block to a prompt [`Context`].
pub fn append_evidence(ctx: &mut Context, label: &str, block: &str) {
    if block.trim().is_empty() {
        return;
    }
    ctx.text.push_str(block);
    if !ctx.text.ends_with('\n') {
        ctx.text.push('\n');
    }
    ctx.files.push(ContextFile {
        path: label.to_string(),
        bytes: block.len(),
        truncated: false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("*.pem", "certs/server.pem"));
        assert!(glob_match(".env", "app/.env"));
        assert!(glob_match("secrets/**", "secrets/a/b.txt"));
        assert!(glob_match("**/secrets/**", "x/secrets/b.txt"));
        assert!(glob_match("src/*.c", "src/main.c"));
        assert!(!glob_match("src/*.c", "src/sub/main.c"));
        assert!(glob_match("src/**/*.c", "src/sub/main.c"));
        assert!(!glob_match("*.pem", "notes.txt"));
        // Pathological pattern must complete instantly (no exponential backtracking).
        assert!(!glob_match(
            "**/**/**/**/**/**/**/**/**/x",
            "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r/s/t/u/v/w/y"
        ));
    }

    #[test]
    fn exclusions_budget_and_binary() {
        let d = std::env::temp_dir().join(format!("embedide-ctx-{}", std::process::id()));
        std::fs::create_dir_all(d.join("secrets")).unwrap();
        std::fs::write(d.join("main.c"), "int main(void){return 0;}\n").unwrap();
        std::fs::write(d.join(".env"), "TOKEN=x").unwrap();
        std::fs::write(d.join("secrets/a.txt"), "x").unwrap();
        std::fs::write(d.join("blob.bin"), [0u8, 1, 2]).unwrap();
        std::fs::write(d.join("big.c"), "x".repeat(100)).unwrap();
        std::fs::write(d.join("private.h"), "secret").unwrap();
        let files: Vec<_> = [
            "main.c",
            ".env",
            "secrets/a.txt",
            "blob.bin",
            "big.c",
            "private.h",
        ]
        .iter()
        .map(|f| d.join(f))
        .collect();
        let c = gather(Some(&d), &files, &["private.h".into()], 60).unwrap();
        assert_eq!(
            c.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["main.c", "big.c"]
        );
        assert!(c.files[1].truncated);
        assert_eq!(c.files.iter().map(|f| f.bytes).sum::<usize>(), 60);
        assert_eq!(c.refused.len(), 4);
        assert!(!c.text.contains("TOKEN"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn evidence_formats_bounds_and_redacts_secrets() {
        let ev = EngineeringEvidence {
            hardware_summary: Some("board=stm32f407vg hardware_verified=false".into()),
            elf_summary: Some("entry=0x8000000 API_KEY=supersecret123 sk-ant-xyz999".into()),
            index_summary: Some("scanned=42".into()),
            diagnostics_summary: Some("main.c:3:1: error: missing semicolon".into()),
        };
        let block = format_evidence_block(&ev, 8192);
        assert!(block.contains("<engineering-evidence>"));
        assert!(block.contains("board=stm32f407vg"));
        assert!(!block.contains("supersecret123"));
        assert!(!block.contains("sk-ant-xyz999"));
        assert!(block.contains("<redacted>"));

        let small = format_evidence_block(&ev, 80);
        assert!(small.len() <= 90);
        assert!(small.contains("</engineering-evidence>"));

        let mut ctx = Context::default();
        append_evidence(&mut ctx, "embed://evidence", &block);
        assert_eq!(ctx.files.len(), 1);
        assert!(ctx.text.contains("scanned=42"));
    }
}
