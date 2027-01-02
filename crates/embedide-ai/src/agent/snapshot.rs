//! Workspace snapshot taken before an agent turn, so the user can review
//! exactly what changed (whatever tool or command changed it) and revert a
//! file. Generated directories are skipped; large files are tracked by size
//! and modification time only (changes are reported, not revertible).
//! Symbolic links are recorded as links and never followed.
use crate::edit::unified_diff;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Files larger than this are tracked by metadata only.
pub const MAX_FILE: u64 = 1024 * 1024;
/// Files tracked at all (beyond this the snapshot is partial and new files
/// are not reported).
const MAX_ENTRIES: usize = 200_000;

/// Directories never snapshotted (build output, caches, VCS internals).
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".zig-cache",
    "zig-cache",
    "zig-out",
    "__pycache__",
    ".venv",
    "build",
    ".cache",
    ".mypy_cache",
    ".pytest_cache",
    ".hg",
    ".svn",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// Content and permission bits.
    Content(Vec<u8>, u32),
    Link(PathBuf),
    Large(u64, Option<SystemTime>),
}

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// Created.
    Added,
    /// Content changed.
    Modified,
    /// Removed.
    Deleted,
}

impl ChangeKind {
    /// Short label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
        }
    }
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path relative to the workspace.
    pub path: PathBuf,
    /// What happened.
    pub kind: ChangeKind,
    /// Whether [`Snapshot::revert`] can restore it.
    pub revertible: bool,
    /// Fingerprint of the file as the agent left it (revert refuses when
    /// the file changed again since).
    after: Option<u64>,
}

/// Files of a workspace at one moment.
#[derive(Debug, Clone)]
pub struct Snapshot {
    root: PathBuf,
    files: BTreeMap<PathBuf, Entry>,
    /// Why some files are tracked by metadata only (limits reached), if so.
    pub incomplete: Option<String>,
    /// The walk stopped early: files it did not reach are not compared.
    partial: bool,
}

/// FNV-1a: only used to notice a later change, not for security.
fn fingerprint(mut data: impl Read) -> Option<u64> {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut len = 0u64;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = match data.read(&mut buf) {
            Ok(0) => return Some(h ^ len),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        len += n as u64;
        for b in &buf[..n] {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
}

/// Fingerprint of what is at `path` now: a file's content or a link's target.
fn state(path: &Path) -> Option<u64> {
    let meta = path.symlink_metadata().ok()?;
    if meta.is_symlink() {
        let target = std::fs::read_link(path).ok()?;
        fingerprint(target.as_os_str().as_encoded_bytes()).map(|h| !h)
    } else if meta.is_file() {
        fingerprint(std::fs::File::open(path).ok()?)
    } else {
        None
    }
}

#[cfg(unix)]
fn mode(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn mode(_: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn make_link(target: &Path, path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(not(unix))]
fn make_link(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name) || name.starts_with("cmake-build-")
}

/// Walk `root` (no symlinks followed), calling `f` for each regular file and symbolic link.
fn walk(root: &Path, mut f: impl FnMut(&Path, &std::fs::Metadata) -> bool) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Ok(meta) = e.path().symlink_metadata() else {
                continue;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                if !skip_dir(&name) {
                    stack.push(e.path());
                }
            } else if (meta.is_file() || meta.is_symlink()) && !f(&e.path(), &meta) {
                return;
            }
        }
    }
}

impl Snapshot {
    /// Record `root`, keeping at most `max_bytes` of content in `max_files` files.
    pub fn take(root: &Path, max_bytes: u64, max_files: usize) -> Self {
        let mut files = BTreeMap::new();
        let mut bytes = 0u64;
        let mut incomplete = None;
        let mut partial = false;
        walk(root, |path, meta| {
            if files.len() >= MAX_ENTRIES {
                partial = true;
                incomplete = Some(format!(
                    "more than {MAX_ENTRIES} files; the rest is not tracked"
                ));
                return false;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                return true;
            };
            let over_count = files.len() >= max_files;
            let entry = if meta.is_symlink() {
                match std::fs::read_link(path) {
                    Ok(target) => Entry::Link(target),
                    Err(_) => return true,
                }
            } else if meta.len() > MAX_FILE || over_count || bytes + meta.len() > max_bytes {
                if over_count {
                    incomplete = Some(format!("more than {max_files} files"));
                } else if meta.len() <= MAX_FILE {
                    incomplete = Some(format!("more than {max_bytes} bytes of files"));
                }
                Entry::Large(meta.len(), meta.modified().ok())
            } else {
                match std::fs::read(path) {
                    Ok(data) => {
                        bytes += data.len() as u64;
                        Entry::Content(data, mode(meta))
                    }
                    Err(_) => return true,
                }
            };
            files.insert(rel.to_path_buf(), entry);
            true
        });
        Self {
            root: root.to_path_buf(),
            files,
            incomplete,
            partial,
        }
    }

    /// Workspace root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Number of files recorded.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether nothing was recorded.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Files that differ from the snapshot now.
    pub fn changes(&self) -> Vec<Change> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        walk(&self.root, |path, meta| {
            let Ok(rel) = path.strip_prefix(&self.root) else {
                return true;
            };
            let rel = rel.to_path_buf();
            seen.insert(rel.clone());
            let kind = match self.files.get(&rel) {
                None if self.partial => return true,
                None => ChangeKind::Added,
                Some(Entry::Content(before, bits)) => {
                    let same = meta.is_file()
                        && meta.len() == before.len() as u64
                        && mode(meta) == *bits
                        && std::fs::read(path).ok().as_deref() == Some(before);
                    if same {
                        return true;
                    }
                    ChangeKind::Modified
                }
                Some(Entry::Link(target)) => {
                    if meta.is_symlink() && std::fs::read_link(path).ok().as_ref() == Some(target) {
                        return true;
                    }
                    ChangeKind::Modified
                }
                Some(Entry::Large(len, modified)) => {
                    if meta.len() != *len || meta.modified().ok() != *modified {
                        out.push(Change {
                            path: rel,
                            kind: ChangeKind::Modified,
                            revertible: false,
                            after: None,
                        });
                    }
                    return true;
                }
            };
            let after = state(path);
            out.push(Change {
                path: rel,
                kind,
                revertible: after.is_some(),
                after,
            });
            true
        });
        for (rel, entry) in &self.files {
            if !seen.contains(rel) {
                out.push(Change {
                    path: rel.clone(),
                    kind: ChangeKind::Deleted,
                    revertible: !matches!(entry, Entry::Large(..)),
                    after: None,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// A unified diff of one change (text files), or a one-line note.
    pub fn diff(&self, change: &Change) -> String {
        let name = change.path.to_string_lossy().replace('\\', "/");
        let path = self.root.join(&change.path);
        let now = path.symlink_metadata().ok();
        let link_now = now
            .as_ref()
            .filter(|m| m.is_symlink())
            .and_then(|_| std::fs::read_link(&path).ok());
        let before = match self.files.get(&change.path) {
            Some(Entry::Content(b, bits)) => {
                let restored_mode = now
                    .as_ref()
                    .is_some_and(|m| m.is_file() && mode(m) != *bits);
                if restored_mode && std::fs::read(&path).ok().as_ref() == Some(b) {
                    return format!(
                        "{name}: permissions changed from {bits:o} to {:o}\n",
                        now.as_ref().map_or(0, mode)
                    );
                }
                Some(b.clone())
            }
            Some(Entry::Large(..)) => return format!("{name}: large file changed (no diff)\n"),
            Some(Entry::Link(target)) => {
                let after = match &link_now {
                    Some(t) => format!("is now a link to {}", t.display()),
                    None if now.is_some() => "was replaced by a file".into(),
                    None => "was deleted".into(),
                };
                return format!("{name}: link to {} {after}\n", target.display());
            }
            None => None,
        };
        if let Some(target) = link_now {
            return format!(
                "{name}: {} as a symbolic link to {}\n",
                change.kind.label(),
                target.display()
            );
        }
        if now.as_ref().is_some_and(|m| m.len() > MAX_FILE) {
            return format!("{name}: large file {} (no diff)\n", change.kind.label());
        }
        let after = std::fs::read(path).ok();
        let text = |b: &Option<Vec<u8>>| match b {
            None => Some(String::new()),
            Some(b) if b.contains(&0) => None,
            Some(b) => String::from_utf8(b.clone()).ok(),
        };
        match (text(&before), text(&after)) {
            (Some(a), Some(b)) => unified_diff(&name, &a, &b),
            _ => format!("{name}: binary file {}\n", change.kind.label()),
        }
    }

    /// Restore one changed file to its snapshot state (delete it if it was
    /// added). Refused when the file changed again after the agent's turn, or
    /// when a directory above it has become a symbolic link.
    pub fn revert(&self, change: &Change) -> Result<(), String> {
        let path = self.root.join(&change.path);
        let shown = change.path.display();
        if !change.revertible {
            return Err(format!(
                "{shown} cannot be reverted (large or unreadable file)"
            ));
        }
        let linked_parent = change
            .path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
            .find(|p| {
                self.root
                    .join(p)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_symlink())
            });
        if let Some(parent) = linked_parent {
            return Err(format!(
                "{shown} not reverted: {} is now a symbolic link",
                parent.display()
            ));
        }
        let exists = path.symlink_metadata().is_ok();
        if change.kind == ChangeKind::Deleted {
            if exists {
                return Err(format!("{shown} exists again; not overwritten"));
            }
        } else if state(&path) != change.after {
            return Err(format!(
                "{shown} changed again after the agent's turn; not reverted"
            ));
        }
        let remove =
            || std::fs::remove_file(&path).map_err(|e| format!("Cannot remove {shown}: {e}"));
        let entry = self.files.get(&change.path);
        if change.kind == ChangeKind::Added {
            return remove();
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        // A link in place of the file must be replaced, not written through.
        let link_now = path.symlink_metadata().is_ok_and(|m| m.is_symlink());
        match entry {
            Some(Entry::Content(data, bits)) => {
                if link_now {
                    remove()?;
                }
                embedide_workspace::write_atomic(&path, data, false).map_err(|e| e.0)?;
                set_mode(&path, *bits)
                    .map_err(|e| format!("Cannot set permissions of {shown}: {e}"))
            }
            Some(Entry::Link(target)) => {
                if path.symlink_metadata().is_ok() {
                    remove()?;
                }
                make_link(target, &path).map_err(|e| format!("Cannot restore {shown}: {e}"))
            }
            _ => Err(format!("{shown} is not in the snapshot")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_found_diffed_and_reverted() {
        let dir = std::env::temp_dir().join(format!("embedide-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("build")).unwrap();
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
        std::fs::write(dir.join("old.txt"), "old\n").unwrap();
        std::fs::write(dir.join("keep.txt"), "same\n").unwrap();
        let snap = Snapshot::take(&dir, 1 << 20, 100);
        assert_eq!(snap.len(), 3);
        // The agent edits, adds, deletes; build output is ignored.
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 1; }\n").unwrap();
        std::fs::write(
            dir.join("src/add.c"),
            "int add(int a, int b) { return a + b; }\n",
        )
        .unwrap();
        std::fs::remove_file(dir.join("old.txt")).unwrap();
        std::fs::write(dir.join("build/app.o"), [0u8, 1, 2]).unwrap();
        let changes = snap.changes();
        let summary: Vec<(String, ChangeKind)> = changes
            .iter()
            .map(|c| (c.path.display().to_string(), c.kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("old.txt".into(), ChangeKind::Deleted),
                ("src/add.c".into(), ChangeKind::Added),
                ("src/main.c".into(), ChangeKind::Modified),
            ]
        );
        let diff = snap.diff(&changes[2]);
        assert!(diff.contains("-int main(void) { return 0; }"), "{diff}");
        assert!(diff.contains("+int main(void) { return 1; }"), "{diff}");
        assert!(snap.diff(&changes[1]).contains("+int add"));
        // The user edits a file afterwards: revert refuses to clobber it.
        std::fs::write(dir.join("src/main.c"), "user edit\n").unwrap();
        assert!(snap
            .revert(&changes[2])
            .unwrap_err()
            .contains("changed again"));
        for c in &changes[..2] {
            snap.revert(c).unwrap();
        }
        assert!(!dir.join("src/add.c").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("old.txt")).unwrap(),
            "old\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("embedide-snap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn links_modes_and_replaced_files_are_reported_and_restored() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = scratch("links");
        let ws = dir.join("ws");
        std::fs::write(dir.join("outside"), "keep\n").unwrap();
        std::fs::write(ws.join("run.sh"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(ws.join("run.sh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::write(ws.join("a.c"), "a\n").unwrap();
        std::fs::write(ws.join("m.c"), "m\n").unwrap();
        std::fs::write(ws.join("r.c"), "r\n").unwrap();
        symlink("a.c", ws.join("link")).unwrap();
        let snap = Snapshot::take(&ws, 1 << 20, 100);
        std::fs::remove_file(ws.join("run.sh")).unwrap();
        std::fs::remove_file(ws.join("link")).unwrap();
        symlink("../outside", ws.join("link")).unwrap();
        symlink("../outside", ws.join("new")).unwrap();
        // A file replaced by a link must not be written through.
        std::fs::remove_file(ws.join("a.c")).unwrap();
        symlink("../outside", ws.join("a.c")).unwrap();
        std::fs::set_permissions(ws.join("m.c"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::rename(ws.join("r.c"), ws.join("s.c")).unwrap();
        let changes = snap.changes();
        let names: Vec<String> = changes
            .iter()
            .map(|c| c.path.display().to_string())
            .collect();
        assert_eq!(names, ["a.c", "link", "m.c", "new", "r.c", "run.sh", "s.c"]);
        assert!(snap
            .diff(&changes[3])
            .contains("symbolic link to ../outside"));
        assert!(snap.diff(&changes[2]).contains("permissions changed"));
        for change in &changes {
            snap.revert(change).unwrap();
        }
        assert!(snap.changes().is_empty(), "{:?}", snap.changes());
        assert_eq!(
            std::fs::read_to_string(dir.join("outside")).unwrap(),
            "keep\n"
        );
        let bits = std::fs::metadata(ws.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(bits & 0o777, 0o755);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn revert_never_writes_through_a_directory_turned_into_a_link() {
        let dir = scratch("parent");
        let ws = dir.join("ws");
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join("victim")).unwrap();
        std::fs::write(ws.join("sub/file"), "mine\n").unwrap();
        let snap = Snapshot::take(&ws, 1 << 20, 100);
        std::fs::remove_dir_all(ws.join("sub")).unwrap();
        std::os::unix::fs::symlink(dir.join("victim"), ws.join("sub")).unwrap();
        let changes = snap.changes();
        let deleted = changes
            .iter()
            .find(|c| c.kind == ChangeKind::Deleted)
            .unwrap();
        assert!(snap.revert(deleted).unwrap_err().contains("symbolic link"));
        assert!(!dir.join("victim/file").exists());
        // Reverting in order removes the link first.
        for change in &changes {
            snap.revert(change).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(ws.join("sub/file")).unwrap(),
            "mine\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_grown_or_created_beyond_the_limit_can_be_reverted_unless_edited() {
        let dir = scratch("grown");
        let ws = dir.join("ws");
        std::fs::write(ws.join("grows"), "small\n").unwrap();
        let snap = Snapshot::take(&ws, 1 << 20, 100);
        let big = vec![b'x'; MAX_FILE as usize + 1];
        std::fs::write(ws.join("grows"), &big).unwrap();
        std::fs::write(ws.join("made"), &big).unwrap();
        let changes = snap.changes();
        assert!(snap.diff(&changes[0]).contains("no diff"));
        std::fs::write(ws.join("made"), "user edit\n").unwrap();
        assert!(snap
            .revert(&changes[1])
            .unwrap_err()
            .contains("changed again"));
        snap.revert(&changes[0]).unwrap();
        assert_eq!(
            std::fs::read_to_string(ws.join("grows")).unwrap(),
            "small\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limits_make_the_snapshot_incomplete() {
        let dir = std::env::temp_dir().join(format!("embedide-snap-lim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            std::fs::write(dir.join(format!("f{i}.c")), "x".repeat(100)).unwrap();
        }
        let snap = Snapshot::take(&dir, 250, 100);
        assert!(snap.incomplete.is_some());
        let snap = Snapshot::take(&dir, 1 << 20, 3);
        assert!(snap.incomplete.is_some());
        assert_eq!(
            snap.len(),
            5,
            "files over the limit are tracked by metadata"
        );
        assert!(snap.changes().is_empty(), "nothing is reported as added");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
