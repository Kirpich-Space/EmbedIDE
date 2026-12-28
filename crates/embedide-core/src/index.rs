//! Incremental Project Intelligence Engine: repository index, source/header/build/linker
//! dependency graph, change-impact analysis, and persistent diagnostic history.
use crate::{diagnostics::Diagnostic, Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

const MAX_INDEX_FILES: usize = 20_000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_DIAG_HISTORY: usize = 50;

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".embedide",
    "target",
    "build",
    ".embedide-build",
    "zig-out",
    ".zig-cache",
    "zig-cache",
    "node_modules",
    "dist",
];

/// Engineering role of an indexed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileRole {
    /// Application or library source code.
    Source,
    /// C/C++ header file.
    Header,
    /// Automated test file (`tests/`, `*_test.*`, `#[test]`).
    Test,
    /// Linker script (`.ld`, `memory.x`).
    LinkerScript,
    /// Startup / vector table assembly.
    Startup,
    /// Build or project manifest (`embedide.toml`, `Cargo.toml`, `Makefile`, `CMakeLists.txt`).
    BuildManifest,
    /// CMSIS-SVD peripheral description.
    Svd,
    /// Other text configuration or documentation.
    Config,
}

/// One symbol extracted during fast lexical indexing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedSymbol {
    /// Identifier name.
    pub name: String,
    /// Symbol kind (`fn`, `struct`, `enum`, `macro`, `module`, `label`, `type`).
    pub kind: String,
    /// One-based line number.
    pub line: usize,
}

/// Metadata stored per indexed workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedFile {
    /// Modification time in nanoseconds since UNIX epoch.
    pub mtime_ns: u128,
    /// File length in bytes.
    pub size: u64,
    /// FNV-1a 64-bit content hash for rapid same-second edit invalidation.
    #[serde(default)]
    pub content_hash: u64,
    /// Language id (`c`, `cpp`, `rust`, `zig`, `asm`, `fortran`, `r`, `ld`, `toml`, ...).
    pub language: String,
    /// Engineering role in the project.
    pub role: FileRole,
    /// Referenced headers, modules, scripts, or relative imports.
    pub includes: Vec<String>,
    /// Extracted symbols.
    pub symbols: Vec<IndexedSymbol>,
}

/// One historical diagnostic run stored with the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticRecord {
    /// Unix timestamp in seconds.
    pub timestamp_secs: u64,
    /// Tool or build profile context.
    pub context: String,
    /// Total errors observed.
    pub errors: usize,
    /// Total warnings observed.
    pub warnings: usize,
    /// Sample diagnostic messages (bounded).
    pub highlights: Vec<String>,
}

/// Result summary of an incremental [`ProjectIndex::update`] run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IndexStats {
    /// Total eligible files seen in the workspace.
    pub scanned: usize,
    /// Files parsed during this pass because metadata changed or was new.
    pub reindexed: usize,
    /// Files reused directly from the persisted index cache.
    pub unchanged: usize,
    /// Stale entries removed because files were deleted.
    pub removed: usize,
    /// Wall clock duration in milliseconds.
    pub elapsed_ms: u128,
}

/// Change-impact prediction for a set of modified paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImpactReport {
    /// Normalized changed files.
    pub changed: Vec<String>,
    /// Files directly including or depending on a changed file.
    pub direct_dependents: Vec<String>,
    /// All transitive dependent files (BFS).
    pub transitive_dependents: Vec<String>,
    /// Test files impacted by the changes.
    pub impacted_tests: Vec<String>,
    /// True when a linker script, startup file, or build manifest changed.
    pub requires_relink: bool,
}

/// Persistent incremental index for a project workspace.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectIndex {
    /// Index schema version (currently 1).
    pub version: u32,
    /// Workspace root at last update.
    pub root: PathBuf,
    /// Files keyed by `/`-separated path relative to `root`.
    pub files: BTreeMap<String, IndexedFile>,
    /// Recent diagnostic runs (bounded to [`MAX_DIAG_HISTORY`]).
    #[serde(default)]
    pub diagnostics_history: Vec<DiagnosticRecord>,
}

impl ProjectIndex {
    /// Default on-disk path inside the project: `<root>/.embedide/index.json`.
    pub fn index_path(root: &Path) -> PathBuf {
        root.join(".embedide").join("index.json")
    }

    /// Load an existing index from disk, or return an empty index when absent/corrupt.
    pub fn load_or_new(root: &Path) -> Self {
        let p = Self::index_path(root);
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(mut idx) = serde_json::from_str::<Self>(&text) {
                if idx.version == 1 {
                    idx.root = root.to_path_buf();
                    return idx;
                }
            }
        }
        Self {
            version: 1,
            root: root.to_path_buf(),
            files: BTreeMap::new(),
            diagnostics_history: Vec::new(),
        }
    }

    /// Persist the index atomically inside `.embedide/index.json`.
    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::index_path(root);
        let dir = path
            .parent()
            .ok_or_else(|| Error("Invalid index path".into()))?;
        fs::create_dir_all(dir)?;
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("index.{}.{seq}.tmp", std::process::id()));
        let json = serde_json::to_vec_pretty(self)?;
        let write_res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        write_res?;
        Ok(())
    }

    /// Incrementally update the index by only re-parsing files with changed `(mtime, size)`,
    /// additionally verifying content hashes for files touched within the last 1.5 seconds.
    pub fn update(&mut self, root: &Path) -> Result<IndexStats> {
        self.update_with_options(root, false)
    }

    /// Incrementally update the index with optional forced content-hash verification.
    pub fn update_with_options(&mut self, root: &Path, verify_hashes: bool) -> Result<IndexStats> {
        let started = Instant::now();
        self.root = root.to_path_buf();
        self.version = 1;
        let canon_root = root.canonicalize()?;

        let mut seen = BTreeSet::new();
        let mut stats = IndexStats::default();
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        collect_files(
            &canon_root,
            &canon_root,
            &mut seen,
            &mut stats,
            self,
            verify_hashes,
            now_ns,
        )?;

        let before = self.files.len();
        self.files.retain(|k, _| seen.contains(k));
        stats.removed = before.saturating_sub(self.files.len());
        stats.elapsed_ms = started.elapsed().as_millis();
        Ok(stats)
    }

    /// Record a diagnostic run into persistent history.
    pub fn record_diagnostics(&mut self, context: &str, diags: &[Diagnostic]) {
        let errors = diags
            .iter()
            .filter(|d| d.severity.contains("error"))
            .count();
        let warnings = diags.iter().filter(|d| d.severity == "warning").count();
        let highlights = diags
            .iter()
            .take(5)
            .map(|d| {
                format!(
                    "{}:{}: {}",
                    d.file.as_deref().and_then(|p| p.to_str()).unwrap_or("-"),
                    d.line,
                    d.message
                )
            })
            .collect();
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.diagnostics_history.push(DiagnosticRecord {
            timestamp_secs: ts,
            context: context.to_string(),
            errors,
            warnings,
            highlights,
        });
        if self.diagnostics_history.len() > MAX_DIAG_HISTORY {
            let drain = self.diagnostics_history.len() - MAX_DIAG_HISTORY;
            self.diagnostics_history.drain(..drain);
        }
    }

    /// Search indexed symbols by case-insensitive substring match.
    pub fn find_symbols(&self, query: &str, limit: usize) -> Vec<(String, IndexedSymbol)> {
        let needle = query.to_ascii_lowercase();
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for sym in &file.symbols {
                if needle.is_empty() || sym.name.to_ascii_lowercase().contains(&needle) {
                    out.push((path.clone(), sym.clone()));
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// Compute direct and transitive dependents plus affected tests for changed workspace paths.
    pub fn impact(&self, changed_paths: &[String]) -> ImpactReport {
        // Build reverse graph: normalized target -> set of files referencing it.
        let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (importer, meta) in &self.files {
            for inc in &meta.includes {
                for cand in resolve_candidates(importer, inc, &self.files) {
                    reverse.entry(cand).or_default().insert(importer.clone());
                }
            }
        }

        let mut normalized_changed = Vec::new();
        let mut requires_relink = false;
        let mut queue = VecDeque::new();
        let mut visited = BTreeSet::new();

        for raw in changed_paths {
            let norm = raw.trim_start_matches("./").replace('\\', "/");
            if let Some(f) = self.files.get(&norm) {
                if matches!(
                    f.role,
                    FileRole::LinkerScript | FileRole::Startup | FileRole::BuildManifest
                ) {
                    requires_relink = true;
                }
            } else if norm.ends_with(".ld") || norm == "embedide.toml" || norm == "Makefile" {
                requires_relink = true;
            }
            if visited.insert(norm.clone()) {
                normalized_changed.push(norm.clone());
                queue.push_back((norm, 0usize));
            }
        }

        let mut direct = BTreeSet::new();
        let mut transitive = BTreeSet::new();
        while let Some((node, depth)) = queue.pop_front() {
            if let Some(deps) = reverse.get(&node) {
                for dep in deps {
                    if depth == 0 {
                        direct.insert(dep.clone());
                    }
                    if visited.insert(dep.clone()) {
                        transitive.insert(dep.clone());
                        queue.push_back((dep.clone(), depth + 1));
                    }
                }
            }
        }

        let impacted_tests = visited
            .iter()
            .filter(|p| self.files.get(*p).is_some_and(|f| f.role == FileRole::Test))
            .cloned()
            .collect();

        ImpactReport {
            changed: normalized_changed,
            direct_dependents: direct.into_iter().collect(),
            transitive_dependents: transitive.into_iter().collect(),
            impacted_tests,
            requires_relink,
        }
    }
}

fn normalize_rel(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn resolve_candidates(
    importer: &str,
    include: &str,
    files: &BTreeMap<String, IndexedFile>,
) -> Vec<String> {
    let mut out = Vec::new();
    let clean = include
        .trim_matches(['"', '<', '>', '\''])
        .replace('\\', "/");
    if clean.is_empty() {
        return out;
    }
    if files.contains_key(&clean) {
        out.push(clean.clone());
    }
    if let Some((dir, _)) = importer.rsplit_once('/') {
        if let Some(norm) = normalize_rel(dir, &clean) {
            if files.contains_key(&norm) && !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    if let Some(norm_root) = normalize_rel("", &clean) {
        if files.contains_key(&norm_root) && !out.contains(&norm_root) {
            out.push(norm_root);
        }
    }
    let clean_tail = clean.trim_start_matches("./").trim_start_matches("../");
    for path in files.keys() {
        if (path == clean_tail || path.ends_with(&format!("/{clean_tail}"))) && !out.contains(path)
        {
            out.push(path.clone());
        }
    }
    out
}

fn collect_files(
    canon_root: &Path,
    dir: &Path,
    seen: &mut BTreeSet<String>,
    stats: &mut IndexStats,
    idx: &mut ProjectIndex,
    verify_hashes: bool,
    now_ns: u128,
) -> Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut list: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    list.sort_by_key(|e| e.file_name());
    for entry in list {
        if stats.scanned >= MAX_INDEX_FILES {
            return Ok(());
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if ft.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_files(canon_root, &path, seen, stats, idx, verify_hashes, now_ns)?;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let Some((lang, role)) = classify_file(&path, canon_root) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(rel) = path.strip_prefix(canon_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        stats.scanned += 1;
        seen.insert(rel_str.clone());

        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let size = meta.len();

        let same_second_risk = mtime_ns > 0 && now_ns.saturating_sub(mtime_ns) < 1_500_000_000;
        let cached_hash = idx.files.get(&rel_str).and_then(|existing| {
            (existing.mtime_ns == mtime_ns && existing.size == size)
                .then_some(existing.content_hash)
        });
        if let Some(prev_hash) = cached_hash {
            if !verify_hashes && !same_second_risk {
                stats.unchanged += 1;
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            if prev_hash != 0 && fnv1a_64(&bytes) == prev_hash {
                stats.unchanged += 1;
                continue;
            }
            if bytes.contains(&0) {
                continue;
            }
            let content_hash = fnv1a_64(&bytes);
            let text = String::from_utf8_lossy(&bytes);
            let (includes, symbols, detected_test) = extract_metadata(&text, &lang);
            let final_role = if detected_test && role == FileRole::Source {
                FileRole::Test
            } else {
                role
            };
            idx.files.insert(
                rel_str,
                IndexedFile {
                    mtime_ns,
                    size,
                    content_hash,
                    language: lang,
                    role: final_role,
                    includes,
                    symbols,
                },
            );
            stats.reindexed += 1;
            continue;
        }

        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let content_hash = fnv1a_64(&bytes);
        let text = String::from_utf8_lossy(&bytes);
        let (includes, symbols, detected_test) = extract_metadata(&text, &lang);
        let final_role = if detected_test && role == FileRole::Source {
            FileRole::Test
        } else {
            role
        };
        idx.files.insert(
            rel_str,
            IndexedFile {
                mtime_ns,
                size,
                content_hash,
                language: lang,
                role: final_role,
                includes,
                symbols,
            },
        );
        stats.reindexed += 1;
    }
    Ok(())
}

fn classify_file(path: &Path, root: &Path) -> Option<(String, FileRole)> {
    let fname = path.file_name()?.to_str()?;
    let rel = path
        .strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(
        fname,
        "embedide.toml"
            | "Cargo.toml"
            | "CMakeLists.txt"
            | "build.zig"
            | "Makefile"
            | "makefile"
            | "GNUmakefile"
    ) {
        return Some(("manifest".into(), FileRole::BuildManifest));
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let in_tests = rel.starts_with("tests/")
        || rel.contains("/tests/")
        || fname.contains("_test.")
        || fname.starts_with("test_");
    let role_for_code = if in_tests {
        FileRole::Test
    } else {
        FileRole::Source
    };
    Some(match ext.as_str() {
        "c" => ("c".into(), role_for_code),
        "cpp" | "cc" | "cxx" => ("cpp".into(), role_for_code),
        "h" | "hpp" | "hh" | "hxx" => ("c".into(), FileRole::Header),
        "rs" => ("rust".into(), role_for_code),
        "zig" => ("zig".into(), role_for_code),
        "s" | "asm" | "nasm" | "sx" => (
            "asm".into(),
            if fname.to_ascii_lowercase().contains("startup") {
                FileRole::Startup
            } else {
                role_for_code
            },
        ),
        "f" | "for" | "ftn" | "f90" | "f95" | "f03" | "f08" | "f18" => {
            ("fortran".into(), role_for_code)
        }
        "r" => ("r".into(), role_for_code),
        "ld" | "x" if fname == "memory.x" || ext == "ld" => ("ld".into(), FileRole::LinkerScript),
        "svd" => ("svd".into(), FileRole::Svd),
        "toml" | "json" | "yaml" | "yml" => ("config".into(), FileRole::Config),
        _ => return None,
    })
}

fn extract_metadata(text: &str, lang: &str) -> (Vec<String>, Vec<IndexedSymbol>, bool) {
    let mut includes = Vec::new();
    let mut symbols = Vec::new();
    let mut has_test = false;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with("//") || t.starts_with("--") {
            continue;
        }
        if t.contains("#[test]") || t.contains("TEST(") {
            has_test = true;
        }
        match lang {
            "c" | "cpp" => {
                if let Some(rest) = t.strip_prefix("#include") {
                    let arg = rest.trim();
                    if let Some(inner) = arg
                        .strip_prefix('"')
                        .and_then(|s| s.split('"').next())
                        .or_else(|| arg.strip_prefix('<').and_then(|s| s.split('>').next()))
                    {
                        includes.push(inner.to_string());
                    }
                } else if let Some(rest) = t.strip_prefix("#define ") {
                    if let Some(name) = rest
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .next()
                    {
                        if !name.is_empty() {
                            symbols.push(IndexedSymbol {
                                name: name.into(),
                                kind: "macro".into(),
                                line: line_no,
                            });
                        }
                    }
                } else if !raw.starts_with(' ')
                    && !raw.starts_with('\t')
                    && t.contains('(')
                    && !t.starts_with('#')
                    && !t.ends_with(';')
                {
                    if let Some((head, _)) = t.split_once('(') {
                        if let Some(name) = head.split_whitespace().last() {
                            let clean = name.trim_start_matches('*');
                            if !clean.is_empty()
                                && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            {
                                symbols.push(IndexedSymbol {
                                    name: clean.into(),
                                    kind: "fn".into(),
                                    line: line_no,
                                });
                            }
                        }
                    }
                }
            }
            "rust" => {
                if let Some(rest) = t
                    .strip_prefix("pub mod ")
                    .or_else(|| t.strip_prefix("mod "))
                {
                    if let Some(name) = rest.split(';').next() {
                        let n = name.trim();
                        if !n.is_empty() && !n.contains('{') {
                            includes.push(format!("{n}.rs"));
                            includes.push(format!("{n}/mod.rs"));
                        }
                    }
                }
                for (kw, kind) in [
                    ("pub fn ", "fn"),
                    ("fn ", "fn"),
                    ("pub async fn ", "fn"),
                    ("pub struct ", "struct"),
                    ("struct ", "struct"),
                    ("pub enum ", "enum"),
                    ("enum ", "enum"),
                    ("pub trait ", "trait"),
                ] {
                    if let Some(rest) = t.strip_prefix(kw) {
                        if let Some(name) = rest
                            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .next()
                        {
                            if !name.is_empty() {
                                symbols.push(IndexedSymbol {
                                    name: name.into(),
                                    kind: kind.into(),
                                    line: line_no,
                                });
                            }
                        }
                        break;
                    }
                }
            }
            "zig" => {
                if let Some(p) = t.find("@import(\"") {
                    if let Some(end) = t[p + 9..].find('"') {
                        includes.push(t[p + 9..p + 9 + end].to_string());
                    }
                }
                if let Some(rest) = t.strip_prefix("pub fn ").or_else(|| t.strip_prefix("fn ")) {
                    if let Some(name) = rest.split('(').next() {
                        let n = name.trim();
                        if !n.is_empty() {
                            symbols.push(IndexedSymbol {
                                name: n.into(),
                                kind: "fn".into(),
                                line: line_no,
                            });
                        }
                    }
                }
            }
            "fortran" => {
                let low = t.to_ascii_lowercase();
                if let Some(rest) = low.strip_prefix("use ") {
                    if let Some(m) = rest.split([',', ':', ' ']).find(|s| !s.is_empty()) {
                        includes.push(m.to_string());
                    }
                }
                for (kw, kind) in [
                    ("module ", "module"),
                    ("program ", "program"),
                    ("subroutine ", "subroutine"),
                    ("function ", "fn"),
                ] {
                    if let Some(rest) = low.strip_prefix(kw) {
                        if let Some(n) = rest.split(['(', ' ', '!']).find(|s| !s.is_empty()) {
                            symbols.push(IndexedSymbol {
                                name: n.into(),
                                kind: kind.into(),
                                line: line_no,
                            });
                        }
                        break;
                    }
                }
            }
            "asm" => {
                if let Some(rest) = t.strip_prefix(".include") {
                    let arg = rest.trim().trim_matches('"');
                    if !arg.is_empty() {
                        includes.push(arg.into());
                    }
                } else if let Some(lbl) = t.strip_suffix(':') {
                    let n = lbl.trim();
                    if !n.is_empty() && !n.contains(' ') {
                        symbols.push(IndexedSymbol {
                            name: n.into(),
                            kind: "label".into(),
                            line: line_no,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    includes.sort();
    includes.dedup();
    (includes, symbols, has_test)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_index_and_impact_graph_work() {
        let dir = std::env::temp_dir().join(format!("embedide-idx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("include")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::write(dir.join("include/pid.h"), "#define PID_MAX 100\n").unwrap();
        fs::write(
            dir.join("src/pid.c"),
            "#include \"pid.h\"\nint pid_step(int x) { return x; }\n",
        )
        .unwrap();
        fs::write(
            dir.join("tests/test_pid.c"),
            "#include \"pid.h\"\nint main(void) { return 0; }\n",
        )
        .unwrap();
        fs::write(
            dir.join("linker.ld"),
            "MEMORY { FLASH (rx) : ORIGIN = 0, LENGTH = 64K }\n",
        )
        .unwrap();

        let mut idx = ProjectIndex::load_or_new(&dir);
        let first = idx.update(&dir).unwrap();
        assert_eq!(first.scanned, 4);
        assert_eq!(first.reindexed, 4);
        idx.save(&dir).unwrap();

        // Reload and verify unchanged files are skipped on second pass.
        let mut reloaded = ProjectIndex::load_or_new(&dir);
        let second = reloaded.update(&dir).unwrap();
        assert_eq!(second.scanned, 4);
        assert_eq!(second.reindexed, 0);
        assert_eq!(second.unchanged, 4);

        let syms = reloaded.find_symbols("pid_step", 10);
        assert_eq!(syms.len(), 1);
        assert_eq!(syms[0].0, "src/pid.c");

        let impact = reloaded.impact(&["include/pid.h".into()]);
        assert!(impact.direct_dependents.contains(&"src/pid.c".to_string()));
        assert!(impact
            .impacted_tests
            .contains(&"tests/test_pid.c".to_string()));
        assert!(!impact.requires_relink);

        let ld_impact = reloaded.impact(&["linker.ld".into()]);
        assert!(ld_impact.requires_relink);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rapid_same_second_edit_relative_deps_and_concurrent_saves_are_safe() {
        use std::thread;

        let dir = std::env::temp_dir().join(format!("embedide-idx-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("include")).unwrap();
        fs::create_dir_all(dir.join("src/drivers")).unwrap();
        fs::write(dir.join("include/hal.h"), "#define A 1\n").unwrap();
        fs::write(
            dir.join("src/drivers/uart.c"),
            "#include \"../../include/hal.h\"\nint uart_a(void) { return A; }\n",
        )
        .unwrap();
        fs::write(dir.join("src/lib.rs"), "pub mod drv;\n").unwrap();
        fs::write(dir.join("src/drv.rs"), "pub fn init() {}\n").unwrap();

        let mut idx = ProjectIndex::load_or_new(&dir);
        idx.update(&dir).unwrap();
        idx.save(&dir).unwrap();

        // Same-size edit within the same second MUST be detected via content_hash.
        fs::write(
            dir.join("src/drivers/uart.c"),
            "#include \"../../include/hal.h\"\nint uart_b(void) { return A; }\n",
        )
        .unwrap();
        let mut reloaded = ProjectIndex::load_or_new(&dir);
        let st = reloaded.update(&dir).unwrap();
        assert!(st.reindexed >= 1, "same-second edit must invalidate cache");
        assert!(!reloaded.find_symbols("uart_b", 5).is_empty());

        let c_imp = reloaded.impact(&["include/hal.h".into()]);
        assert!(c_imp
            .direct_dependents
            .contains(&"src/drivers/uart.c".to_string()));
        let rs_imp = reloaded.impact(&["src/drv.rs".into()]);
        assert!(rs_imp.direct_dependents.contains(&"src/lib.rs".to_string()));

        // Multi-threaded stress: 4 threads x 10 concurrent update + save + reload cycles.
        let mut handles = Vec::new();
        for _ in 0..4 {
            let root = dir.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..10 {
                    let mut local = ProjectIndex::load_or_new(&root);
                    local.update(&root).unwrap();
                    local.save(&root).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let final_idx = ProjectIndex::load_or_new(&dir);
        assert_eq!(final_idx.files.len(), 4);
        let leftovers: Vec<_> = fs::read_dir(dir.join(".embedide"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");

        let _ = fs::remove_dir_all(&dir);
    }
}
