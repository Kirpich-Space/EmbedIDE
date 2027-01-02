//! Project workspace adapter. Services and document mutations remain outside widgets.
use super::binview;
use super::chrome;
use super::livecheck;
use super::popup::{self, Popup};
use super::{
    assistant::{osc52, Assistant, EditorContext},
    guard,
    layout::{self, Frame, Row},
    normalize_key,
    screen::{Screen, Theme},
    term::{self, TerminalPane},
    theme::{parse_hex, Look, Paint, Role, Surface},
    TuiEditor,
};
use crate::FrontendError;
use crossterm::{
    event::{
        self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    terminal,
};
use embedide_core::lsp;
use embedide_core::{
    self as core,
    config::NativeConfig,
    debug::{DebugCommand, DebugEvent, DebugSession},
    diagnostics::Diagnostic,
    explorer::{self, Entry},
    hardware::{self, SerialEvent, SerialMonitor},
    process::{ProcessEvent, ProcessTask},
    BuildPlan, BuildSystem, ProcessSpec,
};
use embedide_editor::completion::{self, Candidate};
use embedide_editor::indent::IndentStyle;
use embedide_editor::{
    vim::{IdeAction, Keymap, Mode, SelectionKind},
    Editor,
};
use embedide_workspace::{Manifest, UserConfig};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

const OUTPUT_LINES: usize = 2000;
const COMMANDS: &[(&str, &str)] = &[
    ("focus_explorer", "Explorer Panel (Alt+1)"),
    ("focus_assistant", "AI Assistant Panel (Alt+2)"),
    ("focus_terminal", "Terminal Panel (Alt+3)"),
    ("hide_explorer", "Hide Explorer Panel (Alt+1+Delete)"),
    ("hide_assistant", "Hide AI Assistant Panel (Alt+2+Delete)"),
    (
        "hide_terminal",
        "Hide Terminal Panel, shell keeps running (Alt+3+Delete)",
    ),
    ("assistant", "Show / Hide AI Panel"),
    ("terminal_restart", "Restart Terminal Shell"),
    (
        "complete",
        "AI: Suggest Completion at Cursor (Tab accepts, Esc rejects)",
    ),
    ("explain", "AI: Explain Current File or Selection"),
    (
        "suggest",
        "Suggest Completions at the Cursor (Ctrl+Space, Insert mode)",
    ),
    (
        "ai_suggest",
        "AI Inline Suggestion at the Cursor (Alt+\\, Insert mode; Tab accepts)",
    ),
    ("lsp_restart", "Restart Language Servers (completion)"),
    ("goto_definition", "LSP: Go to Definition (gd / F12)"),
    ("jump_back", "Jump Back to Previous Location (Ctrl+O)"),
    ("hover", "LSP: Hover Documentation (K)"),
    ("references", "LSP: Find References (gr / Shift+F12)"),
    ("rename_symbol", "LSP: Rename Symbol (Shift+F6)"),
    ("find_in_file", "Search in Current File (Ctrl+F / /)"),
    (
        "replace_in_file",
        "Replace in Current File (Ctrl+H / :%s/a/b/g)",
    ),
    ("prev_document", "Previous Open Tab (Shift+F10 / Ctrl+PgUp)"),
    ("next_document", "Next Open Tab (F10 / Ctrl+PgDn)"),
    ("prev_panel", "Previous Bottom Panel (Shift+F4)"),
    ("toggle_hidden", "Explorer: Show / Hide Dotfiles (.)"),
    ("labels", "Go to Label (assembly: labels of this file)"),
    ("hex", "Open in HEX View (current file; :hex <path>)"),
    (
        "elf",
        "Inspect ELF Headers, Sections, Symbols (:elf <path>)",
    ),
    (
        "disasm",
        "Disassemble Binary (built-in x86/x86-64, objdump fallback; :disasm <path>)",
    ),
    ("close_binary", "Close Binary View"),
    ("build", "Build Project"),
    ("makefile", "Generate Portable Makefile (GNU/BSD make)"),
    ("check", "Check Project (Cargo)"),
    ("clean", "Clean Project"),
    ("cancel", "Cancel Current Task"),
    ("find", "Filter Loaded Explorer Entries by Name"),
    ("open", "Open File (relative or absolute path)"),
    ("search", "Search Project (case sensitive)"),
    ("search_ignore_case", "Search Project (ignore case)"),
    ("problems", "Show Problems / Search Results"),
    ("explorer", "Toggle Explorer"),
    ("toggle_panel", "Toggle Output Panel"),
    ("reveal", "Reveal Current File"),
    ("refresh", "Refresh Explorer"),
    ("new_file", "Create File"),
    ("new_directory", "Create Directory"),
    ("rename", "Rename Selected File / Directory"),
    ("delete", "Delete Selected File / Empty Directory"),
    ("target", "Select Target"),
    ("profile", "Select Build Profile"),
    ("tools", "Discover Toolchains (PATH inventory)"),
    ("probes", "Discover Probes (probe-rs list)"),
    ("flash", "Flash Firmware (preview and confirmation)"),
    ("ports", "Discover Serial Ports"),
    ("serial_port", "Select Serial Port / Baud"),
    ("serial", "Connect Serial Monitor"),
    ("serial_disconnect", "Disconnect Serial Monitor"),
    ("serial_send", "Send Serial Text"),
    ("serial_pause", "Pause / Resume Serial Display"),
    ("serial_timestamps", "Toggle Serial Timestamps"),
    ("serial_clear", "Clear Serial View"),
    ("serial_export", "Export Serial Output (new file)"),
    ("debug", "Start Debugging (GDB/MI, optional OpenOCD)"),
    ("debug_local", "Start Local Host Debugging (GDB/MI)"),
    ("debug_qemu", "Start Simulated Debugging (QEMU + GDB/MI)"),
    ("debug_stop", "Stop Debugging"),
    ("continue", "Debug Continue"),
    ("interrupt", "Debug Interrupt"),
    ("step", "Debug Step"),
    ("next", "Debug Next"),
    ("finish", "Debug Finish (Step Out)"),
    ("stepi", "Debug Step Instruction"),
    ("nexti", "Debug Next Instruction"),
    ("breakpoint", "Debug Breakpoint at Current Line"),
    ("break_delete", "Debug Remove Breakpoint (ID)"),
    ("backtrace", "Debug Backtrace"),
    ("vars", "Debug Local Variables"),
    ("threads", "Debug Threads"),
    ("registers", "Debug Registers"),
    ("settings", "Show Settings"),
    ("compilers", "Show Compilers Selected for This Project"),
    ("install_toolchains", "Install Missing Required Toolchains"),
    ("edit_project_config", "Edit Project Config (embedide.toml)"),
    ("edit_user_config", "Edit User Config (config.toml)"),
    ("autosave", "Toggle Auto-Save (persisted in config.toml)"),
    ("livecheck", "Toggle Live Diagnostics While Editing"),
    ("reload", "Reload Settings"),
    ("theme", "Cycle Theme"),
    (
        "mouse",
        "Toggle Mouse (click focus/cursor, wheel scroll; Shift+drag selects text)",
    ),
    ("help", "Keyboard Help"),
    ("close", "Close Document"),
    ("quit", "Quit Workspace"),
];
/// A language server process, or why it is not available this session.
enum LspSlot {
    Running(Box<lsp::Client>),
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LspNavKind {
    Definition,
    Hover,
    References,
    Rename,
    SignatureHelp,
}

/// Language-server language id of a document (`rust`, `c`, `cpp`, `zig`, `python`, `go`, `fortran`, `r`).
fn lsp_language(path: Option<&Path>) -> Option<&'static str> {
    match language_of(path) {
        "rust" => Some("rust"),
        "c" => Some("c"),
        "cpp" => Some("cpp"),
        "zig" => Some("zig"),
        "python" => Some("python"),
        "go" => Some("go"),
        "fortran" => Some("fortran"),
        "r" => Some("r"),
        _ => None,
    }
}

/// Screen rectangle of a panel in the last frame, for mouse hit tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Area {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}
impl Area {
    fn new(x: usize, y: usize, width: usize, height: usize) -> Option<Self> {
        let cell = |v: usize| u16::try_from(v).ok();
        (width > 0 && height > 0).then_some(Self {
            x: cell(x)?,
            y: cell(y)?,
            width: cell(width)?,
            height: cell(height)?,
        })
    }
    fn contains(self, column: u16, row: u16) -> bool {
        (self.x..self.x.saturating_add(self.width)).contains(&column)
            && (self.y..self.y.saturating_add(self.height)).contains(&row)
    }
}
/// Action associated with a clickable tab region in row 1.
#[derive(Debug, Clone, Copy)]
enum TabHit {
    Doc(usize),
    CloseDoc(usize),
    Binary,
}

/// Floating hover documentation card rendered over the editor.
#[derive(Debug, Clone)]
struct HoverCard {
    text: String,
    anchor: (u16, u16),
    doc: usize,
    cursor: usize,
}

/// Where the explorer, editor text, tabs, popups, AI panel and bottom panel were drawn.
#[derive(Debug, Clone, Default)]
struct Hits {
    tree: Option<Area>,
    editor: Option<Area>,
    assistant: Option<Area>,
    bottom: Option<Area>,
    tabs: Vec<(Area, TabHit)>,
    panel_tabs: Vec<(Area, Panel)>,
    popup: Option<(Area, usize, usize)>, // (area, item_rows, first_index)
}

/// Current keyboard destination. Insert-mode text is never interpreted as a command name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Shared Vim engine.
    Editor,
    /// Lazy directory tree.
    Explorer,
    /// Output/problem navigation.
    Panel,
    /// AI assistant input line.
    Assistant,
    /// Interactive shell; every key except the panel keys goes to it.
    Terminal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Problems,
    Build,
    Tasks,
    Serial,
    Debug,
    Tools,
    Settings,
    Help,
    Terminal,
}
impl Panel {
    #[allow(dead_code)]
    fn name(self) -> &'static str {
        match self {
            Self::Problems => "PROBLEMS",
            Self::Build => "BUILD OUTPUT",
            Self::Tasks => "TASK CONSOLE",
            Self::Serial => "SERIAL",
            Self::Debug => "DEBUG",
            Self::Tools => "TOOLS",
            Self::Settings => "SETTINGS",
            Self::Help => "HELP",
            Self::Terminal => "TERMINAL",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::Problems => Self::Build,
            Self::Build => Self::Tasks,
            Self::Tasks => Self::Serial,
            Self::Serial => Self::Debug,
            Self::Debug => Self::Tools,
            Self::Tools => Self::Settings,
            Self::Settings => Self::Help,
            Self::Help | Self::Terminal => Self::Problems,
        }
    }
    fn prev(self) -> Self {
        match self {
            Self::Problems => Self::Help,
            Self::Build => Self::Problems,
            Self::Tasks => Self::Build,
            Self::Serial => Self::Tasks,
            Self::Debug => Self::Serial,
            Self::Tools => Self::Debug,
            Self::Settings => Self::Tools,
            Self::Help | Self::Terminal => Self::Settings,
        }
    }
    fn short_name(self) -> &'static str {
        match self {
            Self::Problems => "Problems",
            Self::Build => "Build",
            Self::Tasks => "Tasks",
            Self::Serial => "Serial",
            Self::Debug => "Debug",
            Self::Tools => "Tools",
            Self::Settings => "Settings",
            Self::Help => "Help",
            Self::Terminal => "Term",
        }
    }
    const ALL: [Self; 9] = [
        Self::Problems,
        Self::Build,
        Self::Tasks,
        Self::Serial,
        Self::Debug,
        Self::Terminal,
        Self::Tools,
        Self::Settings,
        Self::Help,
    ];
}
struct TreeRow {
    entry: Entry,
    depth: usize,
    expanded: bool,
}
#[derive(Default)]
struct Log {
    lines: VecDeque<String>,
    bytes: usize,
}
impl Log {
    fn push(&mut self, text: &str) {
        if self.lines.back().is_some_and(|line| !line.is_empty()) {
            self.chunk("\n");
        }
        self.chunk(text);
        if !text.ends_with('\n') {
            self.chunk("\n");
        }
    }
    fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }
    fn chunk(&mut self, text: &str) {
        for (i, piece) in text.split('\n').enumerate() {
            if i > 0 || self.lines.is_empty() {
                self.lines.push_back(String::new());
            }
            let last = self.lines.back_mut().expect("log line");
            for ch in piece.chars() {
                if last.len() + ch.len_utf8() > 8192 {
                    break;
                }
                last.push(ch);
                self.bytes += ch.len_utf8();
            }
            while self.lines.len() > OUTPUT_LINES || self.bytes > 2 * 1024 * 1024 {
                if let Some(line) = self.lines.pop_front() {
                    self.bytes -= line.len();
                }
            }
        }
    }
}
enum InputKind {
    Open,
    NewFile,
    NewDirectory,
    Rename(PathBuf),
    RenameSymbol,
    Search(bool),
    ReplaceInFile,
    SerialSend,
    SerialPort,
    SerialExport,
    BreakDelete,
    OutputFilter,
}
enum Confirm {
    Delete(PathBuf),
    Close,
    SaveBinary,
    CloseBinary,
    Quit,
    Flash(BuildPlan),
    Debug,
}
enum Dialog {
    Palette {
        query: String,
        selected: usize,
    },
    Input {
        label: String,
        text: String,
        kind: InputKind,
    },
    Confirm {
        text: String,
        action: Confirm,
    },
}
#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Build,
    Task,
    Search,
    Flash,
    Probes,
}
struct Running {
    task: ProcessTask,
    kind: Operation,
    partial: [String; 2],
}

/// Full project session: lazy tree, independent document histories and optional services.
pub struct Workspace {
    root: PathBuf,
    config: NativeConfig,
    documents: Vec<TuiEditor>,
    active: usize,
    tree: Vec<TreeRow>,
    selected: usize,
    tree_top: usize,
    explorer_visible: bool,
    focus: Focus,
    panel: Panel,
    panel_visible: bool,
    panel_scroll: usize,
    problem: usize,
    size: (u16, u16),
    dialog: Option<Dialog>,
    notification: String,
    closed: bool,
    build_status: String,
    profile: String,
    target: Option<usize>,
    operation: Option<Running>,
    problems: Vec<Diagnostic>,
    /// A build being prepared on a background thread (progress and the final plan).
    installer: Option<std::sync::mpsc::Receiver<PrepMsg>>,
    /// Automatic toolchain installer started when the workspace opens.
    startup_installer: Option<std::sync::mpsc::Receiver<StartupInstallMsg>>,
    /// Live animated progress state while a toolchain archive is downloading/verifying/unpacking.
    install_state: Option<InstallState>,
    /// Reads multi-line compiler diagnostics across output lines per stream (`[stdout, stderr]`).
    diag_parsers: [core::diagnostics::Parser; 2],
    /// Separate project search results (kept distinct from build problems).
    search_results: Vec<Diagnostic>,
    /// Background pure-Rust project search receiver (used when `rg` is absent).
    search_rx: Option<Receiver<Vec<Diagnostic>>>,
    /// Show hidden dotfiles in Explorer.
    show_hidden: bool,
    /// The bottom drawer was opened (a build, errors, the terminal, a panel
    /// command); otherwise it is a one-row tab strip until focused.
    drawer_open: bool,
    /// Draw chrome with ASCII only.
    ascii: bool,
    status_news: StatusNews,
    /// Incremental lexical project index (symbols for fallback nav & autocomplete).
    project_index: core::index::ProjectIndex,
    /// Recursive workspace file cache for `Ctrl+P` (capped at 5000 entries).
    workspace_files: Vec<PathBuf>,
    /// Editor mouse drag anchor byte offset for Visual click-drag selection.
    editor_drag_anchor: Option<usize>,
    /// Jump history stack for `gd`/`F12` and `Ctrl+O`.
    jump_stack: Vec<(PathBuf, usize)>,
    /// Floating hover card returned by `K` / `:hover`.
    hover_card: Option<HoverCard>,
    /// Active function signature hint shown in the editor footer.
    signature_hint: Option<String>,
    /// Last clicked problem row for double-click jump in `Panel::Problems`.
    last_problem_click: Option<(usize, Instant)>,
    /// Pending LSP request IDs for non-completion features (so replies correlate cleanly).
    lsp_nav_requests: BTreeMap<u64, LspNavKind>,
    /// Merged key bindings (`user.keys` overridden by project `config.keys`).
    merged_keys: BTreeMap<String, String>,
    build_log: Log,
    task_log: Log,
    serial_log: Log,
    debug_log: Log,
    tools_log: Log,
    output_filter: String,
    serial: Option<SerialMonitor>,
    debug: Option<DebugSession>,
    serial_paused: bool,
    serial_snapshot: Vec<String>,
    serial_timestamps: bool,
    serial_started: Instant,
    inventory: Option<Receiver<Vec<String>>>,
    debug_status: String,
    debug_location: Option<(PathBuf, usize)>,
    debug_breakpoints: String,
    debug_stack: String,
    debug_registers: String,
    debug_variables: String,
    debug_threads: String,
    debug_memory: String,
    debug_watch_eval: String,
    debug_svd_view: String,
    svd: Option<(PathBuf, embedide_core::svd::SvdDevice)>,
    pending_svd_read: Option<u64>,
    last_debug_config: Option<embedide_core::config::DebugConfig>,
    assistant: Assistant,
    assistant_visible: bool,
    terminal: Option<TerminalPane>,
    keyboard_enhanced: bool,
    held_panel: Option<(String, Instant)>,
    /// Mouse capture requested (config `mouse` or `:mouse`).
    pub mouse: bool,
    /// Text to hand to the terminal clipboard (OSC 52) after this event.
    clipboard: Option<String>,
    /// Open completion popup.
    popup: Option<Popup>,
    /// Binary file shown in the editor area (HEX / ELF / disassembly).
    binary: Option<binview::BinaryView>,
    /// True while the editor area displays `binary` instead of `documents[active]`.
    binary_active: bool,
    /// Language servers by command line (clangd serves C and C++).
    lsp: BTreeMap<String, LspSlot>,
    /// Live diagnostics published by language servers, keyed by canonical file path.
    lsp_diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Live syntax/compiler diagnostics for edited buffers, keyed by canonical file path.
    live_diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Debounced background syntax checker for dynamic in-editor diagnostics.
    live_check: livecheck::Runner,
    /// Deadline for automatic saving of modified text documents when `editor.auto_save` is on.
    auto_save_due: Option<Instant>,
    /// Pause retries after an auto-save failure until the next user edit.
    auto_save_blocked: bool,
    hits: Hits,
    user: UserConfig,
    manifest: Option<Manifest>,
    config_notes: Vec<String>,
    compilers: Vec<embedide_build::Selection>,
    prepared: Option<embedide_build::Prepared>,
    edit_mark: (usize, u64, usize),
}
/// Progress and result of preparing a build on a background thread (toolchain probing, downloads of
/// missing required toolchains, build planning).
enum PrepMsg {
    Line(String),
    Done(Result<Box<embedide_build::Prepared>, String>),
}
/// Progress and result of automatic toolchain installation started on workspace open.
enum StartupInstallMsg {
    Progress {
        index: usize,
        total_items: usize,
        progress: embedide_toolchains::install::Progress,
    },
    Done(Result<Vec<String>, String>),
}

/// Live animation state for an in-flight toolchain download/unpack.
struct InstallState {
    index: usize,
    total_items: usize,
    name: String,
    phase: embedide_toolchains::install::Phase,
    downloaded: u64,
    total_bytes: Option<u64>,
    started: Instant,
    frame: usize,
    last_tick: Instant,
}

impl InstallState {
    const SPINNER: [&'static str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

    fn new(name: String, total_items: usize) -> Self {
        let now = Instant::now();
        Self {
            index: 1,
            total_items: total_items.max(1),
            name,
            phase: embedide_toolchains::install::Phase::Connecting,
            downloaded: 0,
            total_bytes: None,
            started: now,
            frame: 0,
            last_tick: now,
        }
    }

    fn update(
        &mut self,
        index: usize,
        total_items: usize,
        p: embedide_toolchains::install::Progress,
    ) {
        if self.name != p.name {
            self.started = Instant::now();
        }
        self.index = index;
        self.total_items = total_items.max(1);
        self.name = p.name;
        self.phase = p.phase;
        self.downloaded = p.downloaded;
        self.total_bytes = p.total;
    }

    fn tick(&mut self) -> bool {
        if self.last_tick.elapsed() >= Duration::from_millis(85) {
            self.frame = self.frame.wrapping_add(1);
            self.last_tick = Instant::now();
            true
        } else {
            false
        }
    }

    fn spinner(&self) -> &'static str {
        Self::SPINNER[self.frame % Self::SPINNER.len()]
    }

    fn phase_label(&self) -> &'static str {
        match self.phase {
            embedide_toolchains::install::Phase::Connecting => "Connecting",
            embedide_toolchains::install::Phase::Downloading => "Downloading",
            embedide_toolchains::install::Phase::Verifying => "Verifying SHA-256",
            embedide_toolchains::install::Phase::Unpacking => "Unpacking",
        }
    }

    /// Build `(prefix_bar, active_bar, suffix_bar, percent)` for a bar of `cells` columns.
    fn bar_parts(&self, cells: usize) -> (String, String, String, Option<u64>) {
        if cells == 0 {
            return (String::new(), String::new(), String::new(), None);
        }
        if self.phase == embedide_toolchains::install::Phase::Downloading {
            if let Some(total) = self.total_bytes.filter(|&t| t > 0) {
                let clamped = self.downloaded.min(total);
                let pct = clamped.saturating_mul(100) / total;
                // Sub-cell 8-step Unicode block fill for silky-smooth progress.
                const PARTIALS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
                let eighths = (clamped.saturating_mul((cells * 8) as u64) / total) as usize;
                let full = (eighths / 8).min(cells);
                let rem = eighths % 8;
                let mut active = "█".repeat(full);
                let mut used = full;
                if full < cells && rem > 0 {
                    active.push(PARTIALS[rem]);
                    used += 1;
                }
                let rest = "░".repeat(cells.saturating_sub(used));
                return (String::new(), active, rest, Some(pct));
            }
        }
        // Smooth bouncing pulse wave for connecting / indeterminate / verifying / unpacking.
        let pulse = cells.min(5);
        let travel = cells.saturating_sub(pulse);
        let pos = if travel == 0 {
            0
        } else {
            let period = travel * 2;
            let step = self.frame % period;
            if step <= travel {
                step
            } else {
                period - step
            }
        };
        let left = "░".repeat(pos);
        let active = match pulse {
            0 => String::new(),
            1 => "█".into(),
            2 => "▓▓".into(),
            n => format!("▓{}▓", "█".repeat(n - 2)),
        };
        let right = "░".repeat(cells.saturating_sub(pos + pulse));
        (left, active, right, None)
    }

    fn transfer_summary(&self) -> String {
        let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
        match (self.phase, self.total_bytes) {
            (embedide_toolchains::install::Phase::Downloading, Some(t)) if t > 0 => {
                let secs = self.started.elapsed().as_secs_f64().max(0.05);
                let speed = mib(self.downloaded) / secs;
                format!(
                    "{:.1}/{:.1} MiB · {:.1} MiB/s",
                    mib(self.downloaded),
                    mib(t),
                    speed
                )
            }
            (embedide_toolchains::install::Phase::Downloading, None) if self.downloaded > 0 => {
                let secs = self.started.elapsed().as_secs_f64().max(0.05);
                let speed = mib(self.downloaded) / secs;
                format!("{:.1} MiB · {:.1} MiB/s", mib(self.downloaded), speed)
            }
            _ => String::new(),
        }
    }

    fn compact_status(&self) -> String {
        let (left, active, right, pct) = self.bar_parts(16);
        let pct_str = pct.map(|p| format!(" {p:>3}%")).unwrap_or_default();
        let xfer = self.transfer_summary();
        let xfer_str = if xfer.is_empty() {
            String::new()
        } else {
            format!(" · {xfer}")
        };
        format!(
            "{} [{}/{}] {} {} [{left}{active}{right}]{pct_str}{xfer_str}",
            self.spinner(),
            self.index,
            self.total_items,
            self.phase_label(),
            self.name
        )
    }

    fn render_row(&self, width: usize) -> Row {
        let mut r = Row::default();
        let bar_cells = if width >= 72 {
            24
        } else if width >= 48 {
            16
        } else {
            10
        };
        let (left, active, right, pct) = self.bar_parts(bar_cells);
        let head = format!(
            " {} [{}/{}] {} {}  ",
            self.spinner(),
            self.index,
            self.total_items,
            self.phase_label(),
            self.name
        );
        let pct_str = pct.map(|p| format!(" {p:>3}%")).unwrap_or_default();
        let xfer = self.transfer_summary();
        let tail = if xfer.is_empty() {
            pct_str
        } else {
            format!("{pct_str}  {xfer}")
        };
        let mut used = 0usize;
        let mut push = |text: &str, style: Option<Paint>| {
            if used >= width {
                return;
            }
            let mut out = String::new();
            for ch in text.chars() {
                if ch.is_control() {
                    continue;
                }
                let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                if used + w > width {
                    break;
                }
                used += w;
                out.push(ch);
            }
            if !out.is_empty() {
                r.push_styled(&out, false, style);
            }
        };
        push(&head, Some(Role::Ai.into()));
        push("[", Some(Role::Muted.into()));
        push(&left, Some(Role::Muted.into()));
        push(&active, Some(Role::Accent.into()));
        push(&right, Some(Role::Muted.into()));
        push("]", Some(Role::Muted.into()));
        push(&tail, Some(Role::Success.into()));
        r
    }
}

/// Which of the two message sources changed last. It leads the status line
/// until the cursor moves, then the diagnostic under the cursor does.
#[derive(Default)]
struct StatusNews {
    notice: String,
    session: String,
    cursor: (usize, usize, usize),
    fresh: Option<News>,
}

#[derive(Clone, Copy, PartialEq)]
enum News {
    Notice,
    Session,
}

impl StatusNews {
    fn observe(&mut self, notice: &str, session: &str, cursor: (usize, usize, usize)) {
        let changed = if notice != self.notice {
            Some(News::Notice)
        } else if session != self.session {
            Some(News::Session)
        } else {
            None
        };
        if changed.is_some() {
            self.fresh = changed;
        } else if cursor != self.cursor {
            self.fresh = None;
        }
        notice.clone_into(&mut self.notice);
        session.clone_into(&mut self.session);
        self.cursor = cursor;
    }
}

fn is_dotfile(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn service_error(error: impl std::fmt::Display) -> FrontendError {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string()).into()
}
impl Workspace {
    /// Open a directory without running project scripts, tool discovery or hardware scans.
    pub fn open(root: &Path, width: u16, height: u16) -> Result<Self, FrontendError> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(service_error("Workspace must be a directory"));
        }
        let (config, ignored) = NativeConfig::load_reporting(&root).map_err(service_error)?;
        let mouse = config.mouse;
        let tree = explorer::read_directory(&root, &root)
            .map_err(service_error)?
            .into_iter()
            // `[ui] show_hidden` is applied by the refresh below once loaded.
            .filter(|entry| !is_dotfile(&entry.path))
            .map(|entry| TreeRow {
                entry,
                depth: 0,
                expanded: false,
            })
            .collect();
        let profile = if config.profiles.contains_key("debug") {
            "debug".into()
        } else {
            config
                .profiles
                .keys()
                .next()
                .expect("validated profile")
                .clone()
        };
        let target = (!config.targets.is_empty()).then_some(0);
        let (user, manifest, mut config_notes) = load_configs(&root);
        let mut config = config;
        apply_manifest_debug(&mut config.debug, manifest.as_ref());
        config_notes.extend(apply_user_native(&mut config, &user));
        config_notes.extend(apply_user_ui(&mut config, &user));
        let mut merged_keys = user.keys.clone();
        merged_keys.extend(config.keys.clone());
        config_notes.extend(unknown_key_commands_map(&merged_keys));
        let workspace_files = collect_workspace_files(&root, 5000);
        let project_index = core::index::ProjectIndex::load_or_new(&root);
        let profile = match &manifest {
            Some(m) if m.profiles.contains_key("debug") || m.profiles.is_empty() => "debug".into(),
            Some(m) => m
                .profiles
                .keys()
                .next()
                .cloned()
                .unwrap_or_else(|| "debug".into()),
            None => profile,
        };
        let assistant = Assistant::new(user.ai.clone());
        let mut workspace = Self {
            root,
            config,
            documents: vec![TuiEditor::new(Editor::new(String::new()), width, height)],
            active: 0,
            tree,
            selected: 0,
            tree_top: 0,
            explorer_visible: true,
            focus: Focus::Explorer,
            panel: Panel::Build,
            panel_visible: true,
            panel_scroll: 0,
            problem: 0,
            size: (width, height),
            dialog: None,
            notification: "F1 help | Ctrl+K commands | F5 build | F6 focus | Ctrl+Q quit".into(),
            closed: false,
            build_status: "Ready".into(),
            profile,
            target,
            operation: None,
            problems: Vec::new(),
            installer: None,
            startup_installer: None,
            install_state: None,
            diag_parsers: [
                core::diagnostics::Parser::default(),
                core::diagnostics::Parser::default(),
            ],
            search_results: Vec::new(),
            search_rx: None,
            show_hidden: user.ui.show_hidden,
            drawer_open: false,
            status_news: StatusNews::default(),
            ascii: chrome::ascii_only(user.ui.glyphs.as_deref(), |name| std::env::var(name).ok()),
            project_index,
            workspace_files,
            editor_drag_anchor: None,
            jump_stack: Vec::new(),
            hover_card: None,
            signature_hint: None,
            last_problem_click: None,
            lsp_nav_requests: BTreeMap::new(),
            merged_keys,
            build_log: Log::default(),
            task_log: Log::default(),
            serial_log: Log::default(),
            debug_log: Log::default(),
            tools_log: Log::default(),
            output_filter: String::new(),
            serial: None,
            debug: None,
            serial_paused: false,
            serial_snapshot: Vec::new(),
            serial_timestamps: false,
            serial_started: Instant::now(),
            inventory: None,
            debug_status: "Disconnected".into(),
            debug_location: None,
            debug_breakpoints: String::new(),
            debug_stack: String::new(),
            debug_registers: String::new(),
            debug_variables: String::new(),
            debug_threads: String::new(),
            debug_memory: String::new(),
            debug_watch_eval: String::new(),
            debug_svd_view: String::new(),
            svd: None,
            pending_svd_read: None,
            last_debug_config: None,
            assistant,
            assistant_visible: true,
            terminal: None,
            keyboard_enhanced: false,
            held_panel: None,
            mouse,
            clipboard: None,
            popup: None,
            binary: None,
            binary_active: false,
            lsp: BTreeMap::new(),
            lsp_diagnostics: BTreeMap::new(),
            live_diagnostics: BTreeMap::new(),
            live_check: livecheck::Runner::default(),
            auto_save_due: None,
            auto_save_blocked: false,
            hits: Hits::default(),
            user,
            manifest,
            config_notes,
            compilers: Vec::new(),
            prepared: None,
            edit_mark: (0, 0, 0),
        };
        workspace.documents[0] = workspace.new_document(Editor::new(String::new()));
        workspace.select_compilers();
        if workspace.show_hidden {
            let _ = workspace.refresh();
        }
        if let Some(note) = workspace.config_notes.first() {
            workspace.notification = format!("Error: {note} (see :settings)");
        } else {
            workspace.start_startup_toolchain_check(false);
        }
        if let Some(note) = ignored_settings_note(&ignored) {
            if workspace.config_notes.is_empty() {
                workspace.notification.clone_from(&note);
            }
            workspace.config_notes.push(note);
        }
        Ok(workspace)
    }
    /// Check for missing required/project toolchains and install pinned archives in the background
    /// when `toolchains.auto_install` is enabled (or `manual` is true). Never blocks the UI and
    /// honours `EMBEDIDE_OFFLINE=1`.
    fn start_startup_toolchain_check(&mut self, manual: bool) {
        if self.startup_installer.is_some() {
            if manual {
                self.notification = "Toolchain installation is already running".into();
            }
            return;
        }
        let offline =
            std::env::var_os("EMBEDIDE_OFFLINE").is_some_and(|v| !v.is_empty() && v != "0");
        let plan = embedide_build::startup_install_plan(&self.user, self.manifest.as_ref());
        if let Some(err) = plan.error {
            self.tools_log
                .push(&format!("Toolchain config note: {err}"));
            if manual {
                self.notification = err;
            }
            return;
        }
        for (lang, hint) in &plan.os_hints {
            let msg = match hint {
                Some(cmd) => format!("No {lang} compiler found; install with: {cmd}"),
                None => format!("No {lang} compiler found; run `embed toolchain recommend {lang}`"),
            };
            self.tools_log.push(&msg);
            if plan.downloadable.is_empty() {
                self.notification = msg;
            }
        }
        if plan.downloadable.is_empty() {
            if manual && plan.os_hints.is_empty() {
                self.notification = "All required toolchains are already installed".into();
            }
            return;
        }
        let names: Vec<String> = plan
            .downloadable
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        if offline {
            let msg = format!(
                "Missing toolchains ({}) skipped: EMBEDIDE_OFFLINE is set",
                names.join(", ")
            );
            self.tools_log.push(&msg);
            if manual {
                self.notification = msg;
            }
            return;
        }
        if !manual && !self.user.toolchains.auto_install {
            let msg = format!(
                "Missing toolchains: {}. Run :install_toolchains or `embed toolchain install` (toolchains.auto_install = false)",
                names.join(", ")
            );
            self.tools_log.push(&msg);
            self.notification = msg;
            return;
        }
        let (tx, rx) = mpsc::channel();
        let todo = plan.downloadable;
        let total_items = todo.len();
        let first_name = names[0].clone();
        self.tools_log.push(&format!(
            "Auto-installing missing toolchains: {}…",
            names.join(", ")
        ));
        let state = InstallState::new(first_name, total_items);
        self.notification = state.compact_status();
        self.install_state = Some(state);
        // Surface the live progress panel without stealing focus from the editor or explorer.
        self.panel = Panel::Tools;
        self.open_drawer();
        thread::spawn(move || {
            let mut installed = Vec::new();
            for (idx, (name, spec)) in todo.into_iter().enumerate() {
                let item_index = idx + 1;
                match embedide_toolchains::install::install_with_progress(
                    &name,
                    &spec,
                    &mut |progress| {
                        let _ = tx.send(StartupInstallMsg::Progress {
                            index: item_index,
                            total_items,
                            progress,
                        });
                    },
                ) {
                    Ok(_) => installed.push(name),
                    Err(err) => {
                        let _ = tx.send(StartupInstallMsg::Done(Err(err)));
                        return;
                    }
                }
            }
            let _ = tx.send(StartupInstallMsg::Done(Ok(installed)));
        });
        self.startup_installer = Some(rx);
    }
    fn new_document(&self, mut editor: Editor) -> TuiEditor {
        let mut keymap = Keymap::default();
        keymap.set_host_commands(true);
        editor.set_keymap(keymap);
        editor.set_indent(
            indent_style(&self.config, editor.state()).with_auto_pairs(self.user.editor.auto_pairs),
        );
        let mut doc = TuiEditor::new(editor, self.size.0, self.size.1);
        doc.viewport.set_tab_width(self.config.tab_width);
        doc.viewport
            .set_dialect(embedide_editor::asm::Dialect::parse(
                &self.config.asm.syntax,
            ));
        doc
    }
    /// Toolchains `embedide.toml` and the user configuration select for this
    /// project (no version probes, no downloads).
    fn select_compilers(&mut self) {
        self.compilers.clear();
        let Some(m) = &self.manifest else { return };
        let tools = embedide_build::registry(&self.user, false);
        let req = embedide_build::Request {
            profile: self.profile.clone(),
            ..Default::default()
        };
        match embedide_build::prepare(&self.root, Some(m), &self.user, &tools, &req) {
            Ok(p) => self.compilers = p.toolchains,
            Err(e) => self
                .config_notes
                .push(format!("Toolchain selection: {}", e.0)),
        }
    }
    /// Compiler chosen for the active document's language, for the status bar.
    #[allow(dead_code)]
    fn compiler_label(&self, language: &str) -> String {
        if self.manifest.is_none() {
            return "no embedide.toml".into();
        }
        self.compilers
            .iter()
            .find(|s| s.language.id() == language)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| "-".into())
    }
    fn editor_context(&self) -> EditorContext {
        let state = self.editor().state();
        let text = state.buffer().contents();
        let offset = state.cursor();
        let (line, column) = state
            .position()
            .map_or((1, 1), |p| (p.line + 1, p.scalar_column + 1));
        let selection = state.selection().and_then(|sel| {
            let (lo, hi) = (sel.anchor.min(sel.head), sel.anchor.max(sel.head));
            let range = match sel.kind {
                SelectionKind::Character => {
                    lo..state
                        .buffer()
                        .next_grapheme(hi)
                        .unwrap_or(hi)
                        .min(text.len())
                }
                SelectionKind::Line => {
                    let start = text[..lo].rfind('\n').map_or(0, |i| i + 1);
                    let end = text[hi.min(text.len())..]
                        .find('\n')
                        .map_or(text.len(), |i| hi + i + 1);
                    start..end
                }
            };
            text.get(range).map(str::to_string)
        });
        EditorContext {
            root: self.root.clone(),
            path: state.path().map(Path::to_path_buf),
            line,
            column,
            offset,
            selection,
            language: language_of(state.path()).to_string(),
            exclude: self
                .manifest
                .as_ref()
                .map(|m| m.ai.exclude.clone())
                .unwrap_or_default(),
            indent_tabs: state.indent().tabs,
            indent_width: state.indent().width,
            project: self
                .manifest
                .as_ref()
                .map(|m| format!("{} ({})", m.project.name, m.project.language)),
            text,
        }
    }
    /// Start the shell on first use (or after it exited).
    fn ensure_terminal(&mut self) -> Result<(), FrontendError> {
        if self.terminal.as_ref().is_some_and(|t| t.exited().is_none()) {
            return Ok(());
        }
        let mut env: BTreeMap<String, String> = self.config.environment.clone();
        if let Some(m) = &self.manifest {
            env.extend(m.env.clone());
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        for s in &self.compilers {
            if let Some(d) = s.program.parent() {
                if !d.as_os_str().is_empty() && !dirs.iter().any(|x| x == d) {
                    dirs.push(d.to_path_buf());
                }
            }
        }
        let (cols, rows) = (self.size.0.saturating_sub(1).max(20), 10);
        self.terminal = Some(TerminalPane::spawn(
            &term::default_shell(),
            &self.root,
            &env,
            &dirs,
            rows,
            cols,
        )?);
        Ok(())
    }
    fn toggle_focus(&mut self, id: &str) -> Result<(), FrontendError> {
        match id {
            "focus_explorer" => {
                if self.focus == Focus::Explorer {
                    self.focus = Focus::Editor;
                } else {
                    self.explorer_visible = true;
                    self.focus = Focus::Explorer;
                }
            }
            "focus_assistant" => {
                if self.focus == Focus::Assistant {
                    self.focus = Focus::Editor;
                } else {
                    self.assistant_visible = true;
                    self.focus = Focus::Assistant;
                }
            }
            _ => {
                if self.focus == Focus::Terminal {
                    self.focus = Focus::Editor;
                } else {
                    self.ensure_terminal()?;
                    self.panel = Panel::Terminal;
                    self.open_drawer();
                    self.focus = Focus::Terminal;
                }
            }
        }
        Ok(())
    }
    /// Remove a panel from the layout. Its state (tree, conversation and unsent
    /// input, the running shell) is kept and returns when the panel is reopened.
    fn hide_panel(&mut self, id: &str) {
        let (focus, name, digit) = match id {
            "hide_explorer" => {
                self.explorer_visible = false;
                (Focus::Explorer, "Explorer hidden", '1')
            }
            "hide_assistant" => {
                self.assistant_visible = false;
                (Focus::Assistant, "AI panel hidden, chat kept", '2')
            }
            _ => {
                self.panel_visible = false;
                (Focus::Terminal, "Terminal hidden, shell running", '3')
            }
        };
        if self.focus == focus || (id == "hide_terminal" && self.focus == Focus::Panel) {
            self.focus = Focus::Editor;
        }
        self.notification = format!("{name} ({} reopens)", self.panel_key(digit));
    }
    /// Tell the workspace whether the terminal reports kitty keyboard events
    /// (press/repeat/release). Without them, Alt+digit+Delete uses a short chord window.
    pub fn set_keyboard_enhanced(&mut self, enhanced: bool) {
        self.keyboard_enhanced = enhanced;
        self.held_panel = None;
    }
    /// Alt+1/2/3 (or Ctrl+Alt+1/2/3) open a panel (again: back to the editor). Pressing Delete
    /// while holding Alt+digit (or immediately after in terminals without key-release events)
    /// hides that panel (Explorer, AI, or Terminal). Returns None when the key is not a chord.
    fn panel_chord(&mut self, key: KeyEvent) -> Option<Result<(), FrontendError>> {
        let chord = key.modifiers == KeyModifiers::ALT
            || key.modifiers == KeyModifiers::CONTROL | KeyModifiers::ALT;
        if chord && matches!(key.code, KeyCode::Char('0'..='9')) {
            let id = self.shortcut(key).filter(|id| id.starts_with("focus_"));
            match key.kind {
                KeyEventKind::Release => {
                    if self
                        .held_panel
                        .as_ref()
                        .is_some_and(|(h, _)| id.as_deref() == Some(h.as_str()))
                    {
                        self.held_panel = None;
                    }
                    return Some(Ok(()));
                }
                KeyEventKind::Repeat if id.is_some() => return Some(Ok(())),
                _ => {}
            }
            if let Some(id) = id {
                if self.dialog.is_some() {
                    return None;
                }
                self.held_panel = Some((id.clone(), Instant::now()));
                return Some(self.command(&id));
            }
        }
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let delete_chord = (chord || self.keyboard_enhanced)
            && key.code == KeyCode::Delete
            && self.dialog.is_none();
        if delete_chord {
            if let Some((held, at)) = self.held_panel.take() {
                if self.keyboard_enhanced || at.elapsed() <= Duration::from_millis(1200) {
                    self.hide_panel(&held.replacen("focus_", "hide_", 1));
                    return Some(Ok(()));
                }
            }
        }
        self.held_panel = None;
        None
    }
    fn apply_proposal(&mut self) -> Result<(), FrontendError> {
        let Some((path, proposal)) = self.assistant.take_proposal_if(true) else {
            return Ok(());
        };
        let index = self
            .documents
            .iter()
            .position(|d| d.editor().state().path() == Some(path.as_path()))
            .ok_or_else(|| service_error("The proposed file is no longer open"))?;
        let doc = &mut self.documents[index];
        let len = doc.editor().state().buffer().byte_len();
        if doc.editor().state().buffer().contents() != proposal.original {
            self.assistant
                .error("The buffer changed after the proposal; ask again with /edit");
            return Ok(());
        }
        doc.session.editor.replace(0..len, &proposal.proposed)?;
        self.active = index;
        self.assistant
            .info("Applied to the editor buffer (undo with u; nothing is written until :w)");
        self.notification = "AI edit applied to the buffer; u undoes, :w saves".into();
        Ok(())
    }
    /// Host side of `:` commands typed in the editor.
    fn host_command(&mut self, line: &str) -> Result<(), FrontendError> {
        let (name, arg) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(n, a)| (n, a.trim()));
        match name {
            "e" | "edit" | "open" if !arg.is_empty() => self.open_file(Path::new(arg)),
            "w" | "write" | "saveas" if !arg.is_empty() => self.save_as(Path::new(arg)),
            "label" | "l" => self.goto_label(arg),
            "hex" | "elf" | "disasm" if !arg.is_empty() => {
                self.open_binary(Path::new(arg))?;
                self.binary_mode(name);
                Ok(())
            }
            "debug-local" => {
                if !arg.is_empty() {
                    self.config.debug.elf = arg.into();
                }
                self.command("debug_local")
            }
            "watch" if !arg.is_empty() => {
                self.debug_command(DebugCommand::Watch(arg.into()))
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "mem" if !arg.is_empty() => {
                let mut parts = arg.split_whitespace();
                let addr_str = parts.next().unwrap_or("0");
                let addr = if let Some(hex) = addr_str
                    .strip_prefix("0x")
                    .or_else(|| addr_str.strip_prefix("0X"))
                {
                    u64::from_str_radix(hex, 16).map_err(service_error)?
                } else {
                    addr_str.parse::<u64>().map_err(service_error)?
                };
                let count = parts
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(64);
                self.debug_command(DebugCommand::ReadMemory { addr, count })
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "svd" if !arg.is_empty() => {
                let p = if Path::new(arg).is_absolute() {
                    PathBuf::from(arg)
                } else {
                    self.root.join(arg)
                };
                let dev = embedide_core::svd::SvdDevice::from_file(&p).map_err(service_error)?;
                let count = dev.peripherals.len();
                self.debug_svd_view = format!("Loaded SVD {} ({count} peripherals)", dev.name);
                self.notification = self.debug_svd_view.clone();
                self.svd = Some((p, dev));
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "periph" if !arg.is_empty() => {
                let Some((_, dev)) = &self.svd else {
                    return Err(service_error("Load an SVD file first with :svd <path>"));
                };
                let p = dev
                    .find_peripheral(arg)
                    .ok_or_else(|| service_error(format!("Unknown peripheral '{arg}'")))?;
                let regs: Vec<String> = p
                    .registers
                    .iter()
                    .take(12)
                    .map(|r| format!("{}(+0x{:x})", r.name, r.address_offset))
                    .collect();
                self.debug_svd_view = format!(
                    "{} @ 0x{:08x} [{} regs]: {}",
                    p.name,
                    p.base_address,
                    p.registers.len(),
                    regs.join(", ")
                );
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "reg" if !arg.is_empty() => {
                let Some((_, dev)) = &self.svd else {
                    return Err(service_error("Load an SVD file first with :svd <path>"));
                };
                let resolved =
                    if let Some(hex) = arg.strip_prefix("0x").or_else(|| arg.strip_prefix("0X")) {
                        let addr = u64::from_str_radix(hex, 16).map_err(service_error)?;
                        dev.lookup_address(addr)
                    } else {
                        dev.find_register(arg).into_iter().next()
                    }
                    .ok_or_else(|| service_error(format!("Register '{arg}' not found in SVD")))?;
                if self.debug.is_some() {
                    let bytes = usize::try_from(resolved.size.max(8).div_ceil(8))
                        .unwrap_or(4)
                        .clamp(1, 8);
                    self.pending_svd_read = Some(resolved.absolute_address);
                    self.debug_svd_view = format!(
                        "Reading {}.{} @ 0x{:08x} ({}b, read-only)...",
                        resolved.peripheral,
                        resolved.register,
                        resolved.absolute_address,
                        resolved.size
                    );
                    self.debug_command(DebugCommand::ReadMemory {
                        addr: resolved.absolute_address,
                        count: bytes,
                    })
                    .map_err(service_error)?;
                } else {
                    let fnames: Vec<String> = resolved
                        .fields
                        .iter()
                        .map(|f| {
                            format!(
                                "{}[{}:{}]",
                                f.name,
                                f.bit_offset + f.bit_width.saturating_sub(1),
                                f.bit_offset
                            )
                        })
                        .collect();
                    self.debug_svd_view = format!(
                        "{}.{} @ 0x{:08x} ({}b, access={:?}, reset={:?}) fields: {}",
                        resolved.peripheral,
                        resolved.register,
                        resolved.absolute_address,
                        resolved.size,
                        resolved.access,
                        resolved.reset_value,
                        fnames.join(", ")
                    );
                }
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "eval" if !arg.is_empty() => {
                embedide_core::debug::validate_readonly_expr(arg).map_err(service_error)?;
                self.debug_command(DebugCommand::Evaluate(arg.into()))
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
                Ok(())
            }
            "debug-restart" => {
                if self.debug.is_some() {
                    return Err(service_error("Stop the active debug session first"));
                }
                let Some(cfg) = self.last_debug_config.clone() else {
                    return Err(service_error("No previous debug session to restart"));
                };
                self.config.debug = cfg;
                self.dialog = Some(Dialog::Confirm {
                    text: format!(
                        "Restart GDB {:?} (mode={}, elf={:?}, remote={:?})? y confirms; Esc cancels.",
                        self.config.debug.gdb,
                        self.config.debug.mode,
                        self.config.debug.elf,
                        self.config.debug.remote
                    ),
                    action: Confirm::Debug,
                });
                Ok(())
            }
            "makefile" | "makefile!" => {
                let output = if arg.is_empty() {
                    PathBuf::from("Makefile")
                } else {
                    PathBuf::from(arg)
                };
                self.generate_makefile(output, name == "makefile!")
            }
            "autosave" => self.configure_auto_save(arg),
            "livecheck" => self.configure_live_check(arg),
            "set" => match arg.trim() {
                "rnu" | "relativenumber" => {
                    self.user.editor.relative_line_numbers = true;
                    self.notification = "Relative line numbers enabled".into();
                    Ok(())
                }
                "nornu" | "norelativenumber" => {
                    self.user.editor.relative_line_numbers = false;
                    self.notification = "Relative line numbers disabled".into();
                    Ok(())
                }
                "autopairs" => {
                    self.user.editor.auto_pairs = true;
                    for doc in &mut self.documents {
                        let st = doc.session.editor.state().indent().with_auto_pairs(true);
                        doc.session.editor.set_indent(st);
                    }
                    self.notification = "Auto-pairs enabled".into();
                    Ok(())
                }
                "noautopairs" => {
                    self.user.editor.auto_pairs = false;
                    for doc in &mut self.documents {
                        let st = doc.session.editor.state().indent().with_auto_pairs(false);
                        doc.session.editor.set_indent(st);
                    }
                    self.notification = "Auto-pairs disabled".into();
                    Ok(())
                }
                other => Err(service_error(format!(
                    "Unknown :set option {other:?} (rnu, nornu, autopairs, noautopairs)"
                ))),
            },
            "rnu" => {
                self.user.editor.relative_line_numbers = !self.user.editor.relative_line_numbers;
                self.notification = if self.user.editor.relative_line_numbers {
                    "Relative line numbers enabled"
                } else {
                    "Relative line numbers disabled"
                }
                .into();
                Ok(())
            }
            sub if sub.starts_with("s/") || sub.starts_with("%s/") => {
                let all_lines = sub.starts_with("%s/");
                let body = if all_lines { &sub[3..] } else { &sub[2..] };
                let parts: Vec<&str> = split_escaped_slash(body);
                if parts.len() < 2 {
                    return Err(service_error(
                        "Usage: :s/find/replace/[g] or :%s/find/replace/[g]",
                    ));
                }
                let global = parts.get(2).is_some_and(|f| f.contains('g'));
                let count = self.documents[self.active]
                    .session
                    .editor
                    .substitute(parts[0], parts[1], global, all_lines)
                    .map_err(service_error)?;
                self.after_editor_input();
                self.notification = format!("Replaced {count} occurrence(s)");
                Ok(())
            }
            line if !line.is_empty()
                && line.bytes().all(|b| b.is_ascii_digit())
                && arg.is_empty() =>
            {
                self.goto_line(line.parse().unwrap_or(usize::MAX))
            }
            "e" | "edit" | "open" => self.command("open"),
            "ai" if !arg.is_empty() => {
                self.assistant_visible = true;
                self.assistant.set_input(arg);
                let ctx = self.editor_context();
                self.assistant.submit(&ctx);
                Ok(())
            }
            id if COMMANDS.iter().any(|(c, _)| *c == id) && arg.is_empty() => self.command(id),
            _ => Err(service_error(format!(
                "Unknown command :{line} (Ctrl+K lists commands; :help shows keys)"
            ))),
        }
    }
    /// Generate a portable Makefile from `embedide.toml` or detected project sources,
    /// refresh the explorer, and open the generated file.
    fn generate_makefile(&mut self, output: PathBuf, force: bool) -> Result<(), FrontendError> {
        let opts = embedide_build::makefile::MakefileOptions {
            profile: self.profile.clone(),
            output: output.clone(),
            force,
        };
        let generated = embedide_build::makefile::write(&self.root, self.manifest.as_ref(), &opts)
            .map_err(|e| service_error(e.0))?;
        let _ = self.refresh();
        self.open_file(&output)?;
        self.notification = format!(
            "{} {} ({}, {} source file(s))",
            if generated.overwritten {
                "Updated"
            } else {
                "Generated"
            },
            output.display(),
            generated.language,
            generated.sources.len()
        );
        Ok(())
    }

    /// `:w <file>` / `:saveas <file>`: write the active document to a new
    /// file (relative to the project) and keep editing it there. An existing
    /// file is never overwritten.
    fn save_as(&mut self, path: &Path) -> Result<(), FrontendError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        self.documents[self.active].session.editor.save_as(&path)?;
        self.notification = format!("Saved as {}", path.display());
        let _ = self.refresh();
        Ok(())
    }
    /// True when the editor pane is currently showing the binary view.
    fn viewing_binary(&self) -> bool {
        self.binary_active && self.binary.is_some()
    }
    /// Show a file in the binary view (read-only until `i`).
    fn open_binary(&mut self, path: &Path) -> Result<(), FrontendError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        let path = path.canonicalize().unwrap_or(path);
        // Re-selecting the currently open modified binary switches straight back to it without losing edits.
        if let Some(existing) = &self.binary {
            let same = existing
                .path()
                .canonicalize()
                .unwrap_or_else(|_| existing.path().to_path_buf())
                == path;
            if same && existing.file.is_modified() {
                self.binary_active = true;
                self.popup = None;
                self.focus = Focus::Editor;
                self.notification = format!(
                    "Switched back to edited binary {} ({} changed bytes): w writes, q closes",
                    path.display(),
                    existing.file.changed()
                );
                return Ok(());
            }
            if !same && existing.file.is_modified() {
                return Err(service_error(
                    "The open binary has unsaved changes: w saves, q closes (asks first)",
                ));
            }
        }
        let b = &self.config.binary;
        let settings = binview::Settings {
            bytes_per_row: b.bytes_per_row,
            allow_edit: b.allow_edit,
            intel: b.disasm_syntax == "intel",
            objdump: b.objdump.clone(),
            llvm_objdump: b.llvm_objdump.clone(),
        };
        let view = binview::BinaryView::open(&path, settings).map_err(service_error)?;
        self.notification = format!(
            "Opened {} as binary ({} bytes): i edits, w saves, Tab/e/d ELF/disasm, Explorer/F10 returns to code",
            path.display(),
            view.file.len()
        );
        self.binary = Some(view);
        self.binary_active = true;
        self.popup = None;
        self.focus = Focus::Editor;
        Ok(())
    }
    /// Switch the open binary view to `hex`, `elf` or `disasm`.
    fn binary_mode(&mut self, id: &str) {
        if let Some(view) = &mut self.binary {
            view.set_mode(match id {
                "elf" => binview::Mode::Elf,
                "disasm" => binview::Mode::Disasm,
                _ => binview::Mode::Hex,
            });
            self.binary_active = true;
            self.focus = Focus::Editor;
        }
    }
    /// Close the binary view, asking first when it has unsaved edits.
    fn close_binary(&mut self) {
        match &self.binary {
            Some(view) if view.file.is_modified() => {
                self.dialog = Some(Dialog::Confirm {
                    text: format!(
                        "Discard {} changed bytes in {}? y discards; Esc cancels (w saves)",
                        view.file.changed(),
                        view.path().display()
                    ),
                    action: Confirm::CloseBinary,
                })
            }
            _ => {
                self.binary = None;
                self.binary_active = false;
            }
        }
    }
    /// Keys for the binary view (after global shortcuts).
    fn binary_key(&mut self, key: KeyEvent) -> Option<Result<(), FrontendError>> {
        let view = self.binary.as_mut()?;
        match view.key(key) {
            binview::Outcome::Done => {}
            binview::Outcome::Ignored => return None,
            binview::Outcome::Close => self.close_binary(),
            binview::Outcome::Save => {
                if view.file.is_modified() {
                    self.dialog = Some(Dialog::Confirm {
                        text: format!(
                            "Write {} changed bytes to {}? Same length; untouched bytes are kept. y writes; Esc cancels",
                            view.file.changed(),
                            view.path().display()
                        ),
                        action: Confirm::SaveBinary,
                    });
                } else {
                    view.message = "No changes to write".into();
                }
            }
        }
        Some(Ok(()))
    }
    /// Assembly dialect of the active document, if it is assembly.
    fn asm_dialect(&self) -> Option<embedide_editor::asm::Dialect> {
        let doc = &self.documents[self.active];
        let state = doc.editor().state();
        if language_of(state.path()) != "asm" {
            return None;
        }
        doc.viewport.dialect().or_else(|| {
            let sample = state
                .buffer()
                .slice(0..state.buffer().byte_len().min(16 * 1024))
                .ok()?;
            Some(embedide_editor::asm::Dialect::detect(state.path(), &sample))
        })
    }
    /// Labels of the active assembly document (empty for other languages).
    fn asm_labels(&self) -> Vec<embedide_editor::asm::Label> {
        let Some(dialect) = self.asm_dialect() else {
            return Vec::new();
        };
        let text = self.editor().state().buffer().contents();
        embedide_editor::asm::labels(&text, dialect)
    }
    /// `:label [name]`: jump to a label of this assembly file (the word under
    /// the cursor without a name).
    fn goto_label(&mut self, name: &str) -> Result<(), FrontendError> {
        let name = if name.is_empty() {
            let state = self.editor().state();
            let cursor = state.cursor();
            let line = state
                .line_range(state.position()?.line)
                .unwrap_or(cursor..cursor);
            let text = state.buffer().slice(line.clone())?;
            let at = cursor - line.start;
            let is_label = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
            let start = text[..at]
                .char_indices()
                .rev()
                .find(|&(_, c)| !is_label(c))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let end = text[at..]
                .find(|c| !is_label(c))
                .map_or(text.len(), |i| at + i);
            text[start..end].to_string()
        } else {
            name.to_string()
        };
        if self.asm_dialect().is_none() {
            return Err(service_error(
                ":label works in assembly files (Ctrl+K: Go to Label)",
            ));
        }
        match self.asm_labels().into_iter().find(|l| l.name == name) {
            Some(label) => {
                self.goto_line(label.line + 1)?;
                self.notification = format!("{name}: line {}", label.line + 1);
                Ok(())
            }
            None => Err(service_error(format!("No label {name:?} in this file"))),
        }
    }
    /// `:<line>`: move to a 1-based line (clamped to the last line), first column.
    fn goto_line(&mut self, line: usize) -> Result<(), FrontendError> {
        let editor = &mut self.documents[self.active].session.editor;
        let count = editor.state().line_count().max(1);
        let index = line.clamp(1, count) - 1;
        let start = editor.state().line_range(index).map_or(0, |r| r.start);
        editor.set_cursor(start)?;
        self.focus = Focus::Editor;
        Ok(())
    }
    /// Active engine, shared with all other frontends.
    pub fn editor(&self) -> &Editor {
        self.documents[self.active].editor()
    }
    /// Number of independently owned documents.
    pub fn document_count(&self) -> usize {
        self.documents.len()
    }
    /// Current focus for headless frontend tests.
    pub fn focus(&self) -> Focus {
        self.focus
    }
    /// Accepted workspace quit, after dirty-buffer protection.
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    /// Text the user selected, to copy to the terminal clipboard.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }
    /// Current status/error text.
    pub fn notification(&self) -> &str {
        &self.notification
    }
    /// Open a file while retaining the previous editor and its undo history.
    pub fn open_file(&mut self, path: &Path) -> Result<(), FrontendError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        if fs::symlink_metadata(&path)?.file_type().is_symlink() {
            return Err(service_error("Symlink files are not opened"));
        }
        let path = path.canonicalize()?;
        // Binary files never go through the text editor (no UTF-8 decoding,
        // no normalisation): they open read-only in the binary view.
        if embedide_core::binary::looks_binary(&path) {
            return self.open_binary(&path);
        }
        if let Some(index) = self
            .documents
            .iter()
            .position(|doc| doc.editor().state().path() == Some(path.as_path()))
        {
            self.active = index;
        } else {
            let doc = self.new_document(crate::open(&path)?);
            if self.documents.len() == 1
                && self.editor().state().path().is_none()
                && !self.editor().state().is_modified()
            {
                self.documents[0] = doc;
            } else {
                self.documents.push(doc);
                self.active = self.documents.len() - 1;
            }
        }
        self.binary_active = false;
        self.focus = Focus::Editor;
        self.hover_card = None;
        self.notification = format!("Opened {}", path.display());
        self.ensure_lsp_for_active(false);
        self.schedule_live_check(true);
        Ok(())
    }
    /// Open the document named on the command line: an existing file, or a new
    /// unsaved buffer bound to a missing path (created only on `:w`, never
    /// replacing a file that appears meanwhile).
    pub fn open_launch_file(
        &mut self,
        file: &embedide_workspace::LaunchFile,
    ) -> Result<(), FrontendError> {
        match file {
            embedide_workspace::LaunchFile::Existing(path) => self.open_file(path),
            embedide_workspace::LaunchFile::New(path) => {
                let doc = self.new_document(Editor::create(path)?);
                if self.documents.len() == 1
                    && self.editor().state().path().is_none()
                    && !self.editor().state().is_modified()
                {
                    self.documents[0] = doc;
                } else {
                    self.documents.push(doc);
                    self.active = self.documents.len() - 1;
                }
                self.focus = Focus::Editor;
                self.notification = format!("New file {} (written on :w)", path.display());
                Ok(())
            }
        }
    }
    /// Re-read the tree, keeping expanded directories open and the selected
    /// path selected. Directories that disappeared or became unreadable stay
    /// collapsed; only a failure to read the workspace root is an error.
    fn refresh(&mut self) -> core::Result<()> {
        fn fill(
            root: &Path,
            dir: &Path,
            depth: usize,
            show_hidden: bool,
            expanded: &std::collections::HashSet<PathBuf>,
            tree: &mut Vec<TreeRow>,
        ) -> core::Result<()> {
            for entry in explorer::read_directory(root, dir)? {
                if is_dotfile(&entry.path) && !show_hidden {
                    continue;
                }
                let open = entry.directory && !entry.symlink && expanded.contains(&entry.path);
                let path = entry.path.clone();
                tree.push(TreeRow {
                    entry,
                    depth,
                    expanded: false,
                });
                if open && tree.len() < 20000 {
                    let at = tree.len() - 1;
                    if fill(root, &path, depth + 1, show_hidden, expanded, tree).is_ok() {
                        tree[at].expanded = true;
                    } else {
                        tree.truncate(at + 1);
                    }
                }
            }
            Ok(())
        }
        let expanded = self
            .tree
            .iter()
            .filter(|row| row.expanded)
            .map(|row| row.entry.path.clone())
            .collect();
        let selected = self
            .tree
            .get(self.selected)
            .map(|row| row.entry.path.clone());
        let mut tree = Vec::new();
        fill(
            &self.root,
            &self.root,
            0,
            self.show_hidden,
            &expanded,
            &mut tree,
        )?;
        self.workspace_files = collect_workspace_files(&self.root, 5000);
        self.tree = tree;
        self.selected = selected
            .and_then(|path| self.tree.iter().position(|row| row.entry.path == path))
            .unwrap_or(self.selected)
            .min(self.tree.len().saturating_sub(1));
        self.tree_top = self.tree_top.min(self.selected);
        Ok(())
    }
    fn toggle_entry(&mut self) -> Result<(), FrontendError> {
        let Some(row) = self.tree.get(self.selected) else {
            return Ok(());
        };
        if row.entry.symlink {
            return Err(service_error("Symlink traversal is disabled"));
        }
        if !row.entry.directory {
            return self.open_file(&row.entry.path.clone());
        }
        let depth = row.depth;
        if row.expanded {
            let end = self.tree[self.selected + 1..]
                .iter()
                .position(|r| r.depth <= depth)
                .map_or(self.tree.len(), |i| self.selected + 1 + i);
            self.tree.drain(self.selected + 1..end);
            self.tree[self.selected].expanded = false;
        } else {
            let mut entries =
                explorer::read_directory(&self.root, &row.entry.path).map_err(service_error)?;
            entries.retain(|entry| self.show_hidden || !is_dotfile(&entry.path));
            if self.tree.len() + entries.len() > 20000 {
                return Err(service_error(
                    "Explorer has 20000 visible rows; collapse directories first",
                ));
            }
            self.tree[self.selected].expanded = true;
            self.tree.splice(
                self.selected + 1..self.selected + 1,
                entries.into_iter().map(|entry| TreeRow {
                    entry,
                    depth: depth + 1,
                    expanded: false,
                }),
            );
        }
        Ok(())
    }
    fn input(&mut self, label: &str, kind: InputKind) {
        self.dialog = Some(Dialog::Input {
            label: label.into(),
            text: String::new(),
            kind,
        });
    }
    /// Nothing runs that would print into the drawer.
    fn drawer_idle(&self) -> bool {
        self.operation.is_none()
            && self.serial.is_none()
            && self.debug.is_none()
            && self.startup_installer.is_none()
            && self.installer.is_none()
    }
    fn open_drawer(&mut self) {
        self.panel_visible = true;
        self.drawer_open = true;
    }
    fn show_panel(&mut self, panel: Panel) {
        self.panel = panel;
        self.open_drawer();
        self.focus = Focus::Panel;
        self.panel_scroll = 0;
    }
    fn start_plan(&mut self, plan: BuildPlan, kind: Operation) -> core::Result<()> {
        let env = self.config.environment.clone();
        self.start_plan_env(plan, kind, env)
    }
    fn start_plan_env(
        &mut self,
        plan: BuildPlan,
        kind: Operation,
        env: BTreeMap<String, String>,
    ) -> core::Result<()> {
        if self.operation.is_some() {
            return Err(core::Error(
                "Another task is running; cancel or wait first".into(),
            ));
        }
        let task = ProcessTask::start(plan, env)?;
        self.operation = Some(Running {
            task,
            kind,
            partial: [String::new(), String::new()],
        });
        if kind == Operation::Build || kind == Operation::Flash {
            let previous_focus = self.focus;
            self.show_panel(Panel::Build);
            self.focus = previous_focus;
            self.build_status = "Running".into();
        } else {
            self.show_panel(if kind == Operation::Search {
                Panel::Problems
            } else {
                Panel::Tasks
            });
        }
        Ok(())
    }
    fn plan(&self, check: bool) -> core::Result<BuildPlan> {
        let project = core::inspect(&self.root)?;
        if check && project.build_system(None)? != BuildSystem::Cargo {
            return Err(core::Error(
                "Check is currently implemented for Cargo only".into(),
            ));
        }
        self.config
            .build_plan(&project, &self.profile, self.target, check)
    }
    /// Build an `embedide.toml` project with the compilers it selects.
    fn build_manifest(&mut self, check: bool) -> Result<(), FrontendError> {
        if check {
            return Err(service_error(
                "Check applies to legacy Cargo projects; F5 builds embedide.toml projects",
            ));
        }
        if self.operation.is_some() {
            return Err(service_error(
                "Another task is running; cancel or wait first",
            ));
        }
        if self.installer.is_some() {
            return Err(service_error(
                "A build is still being prepared; it starts when it is ready",
            ));
        }
        let manifest = self.manifest.clone().expect("manifest");
        let (user, root, profile) = (self.user.clone(), self.root.clone(), self.profile.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        self.build_log.clear();
        self.build_status = "Preparing build".into();
        // Probing every compiler's version (each bounded by a timeout, one after another), downloading
        // toolchains the config requires and planning the build can all take seconds, so none of it runs
        // on the thread that draws the screen.
        std::thread::spawn(move || {
            let log = |line: &str| {
                let _ = tx.send(PrepMsg::Line(line.to_string()));
            };
            let result = (|| -> Result<Box<embedide_build::Prepared>, String> {
                let pending =
                    embedide_build::missing_installs(&user, Some(&manifest)).map_err(|e| e.0)?;
                if !pending.is_empty() {
                    if !user.toolchains.auto_install {
                        return Err(format!(
                            "Toolchains not installed: {}. Run `embed toolchain install` (toolchains.auto_install is off)",
                            pending.join(", ")
                        ));
                    }
                    log(&format!("Downloading toolchains: {}", pending.join(", ")));
                    embedide_build::ensure_required(&user, Some(&manifest), &mut |l| log(l))
                        .map_err(|e| e.0)?;
                }
                let tools = embedide_build::registry(&user, true);
                let req = embedide_build::Request {
                    profile,
                    ..Default::default()
                };
                embedide_build::prepare(&root, Some(&manifest), &user, &tools, &req)
                    .map(Box::new)
                    .map_err(|e| e.0)
            })();
            let _ = tx.send(PrepMsg::Done(result));
        });
        self.installer = Some(rx);
        let previous = self.focus;
        self.show_panel(Panel::Build);
        self.focus = previous;
        Ok(())
    }
    /// Start the build for a plan that was prepared in the background.
    fn start_prepared(&mut self, prepared: embedide_build::Prepared) -> Result<(), FrontendError> {
        if self.operation.is_some() {
            return Err(service_error(
                "Another task started while the build was being prepared; try F5 again",
            ));
        }
        prepared.begin().map_err(|e| service_error(e.0))?;
        self.problems.clear();
        for p in &mut self.diag_parsers {
            p.reset();
        }
        self.build_log.clear();
        self.problem = 0;
        for s in &prepared.toolchains {
            self.build_log.push(&format!(
                "[{}] {} → {} {}",
                s.language.id(),
                s.id,
                s.program.display(),
                s.version.as_deref().unwrap_or("")
            ));
        }
        self.compilers = prepared.toolchains.clone();
        if prepared.steps.is_empty() {
            self.build_log.push("Up to date");
            self.build_status = "Succeeded".into();
            self.notification = "Build up to date".into();
            let previous = self.focus;
            self.show_panel(Panel::Build);
            self.focus = previous;
            return Ok(());
        }
        let mut env = self.config.environment.clone();
        env.extend(prepared.env.clone());
        self.start_plan_env(prepared.plan(), Operation::Build, env)
            .map_err(service_error)?;
        self.prepared = Some(prepared);
        Ok(())
    }
    fn debug_command(&self, command: DebugCommand) -> core::Result<()> {
        self.debug
            .as_ref()
            .ok_or_else(|| core::Error("Start a debugger session first".into()))?
            .command(command)
    }
    fn selected_path(&self) -> core::Result<PathBuf> {
        self.tree
            .get(self.selected)
            .map(|row| row.entry.path.clone())
            .ok_or_else(|| core::Error("Select an explorer entry first".into()))
    }
    fn file_is_open(&self, path: &Path) -> bool {
        self.documents.iter().any(|doc| {
            doc.editor()
                .state()
                .path()
                .is_some_and(|p| p.starts_with(path))
        })
    }
    fn close_document(&mut self) {
        self.dismiss_popup();
        self.hover_card = None;
        if let Some(path) = self.editor().state().path().map(Path::to_path_buf) {
            for slot in self.lsp.values_mut() {
                if let LspSlot::Running(client) = slot {
                    client.close(&path);
                }
            }
        }
        if self.documents.len() == 1 {
            self.closed = true;
        } else {
            self.documents.remove(self.active);
            self.active = self.active.saturating_sub(1);
        }
    }
    /// Execute a named command. Flash/delete/discard/debug commands create explicit dialogs.
    pub fn command(&mut self, id: &str) -> Result<(), FrontendError> {
        let result = self.command_inner(id);
        if let Err(error) = &result {
            self.notification = format!("Error: {error}");
        }
        result
    }
    fn command_inner(&mut self, id: &str) -> Result<(), FrontendError> {
        match id {
            "build" | "check" => {
                if self.user.editor.auto_save_on_build {
                    self.save_modified_text_documents(false)?;
                }
                if self
                    .documents
                    .iter()
                    .any(|doc| doc.editor().state().is_modified())
                {
                    return Err(service_error(
                        "Save modified documents before building; builds use files on disk",
                    ));
                }
                if self.manifest.is_some() {
                    return self.build_manifest(id == "check");
                }
                let plan = self.plan(id == "check").map_err(service_error)?;
                self.start_plan(plan, Operation::Build)
                    .map_err(service_error)?;
                self.problems.clear();
                for p in &mut self.diag_parsers {
                    p.reset();
                }
                self.build_log.clear();
                self.problem = 0;
            }
            "clean" if self.manifest.is_some() => {
                if self.operation.is_some() {
                    return Err(service_error("Wait for the active task before cleaning"));
                }
                match embedide_build::plan_clean(&self.root, self.manifest.as_ref())
                    .map_err(|e| service_error(e.0))?
                {
                    embedide_build::CleanAction::Remove(dir) => {
                        fs::remove_dir_all(&dir)?;
                        self.notification = format!("Removed {}", dir.display());
                        self.refresh().map_err(service_error)?;
                    }
                    embedide_build::CleanAction::Run(spec) => self
                        .start_plan(
                            BuildPlan {
                                directory: self.root.clone(),
                                system: BuildSystem::Make,
                                steps: vec![spec],
                            },
                            Operation::Task,
                        )
                        .map_err(service_error)?,
                    embedide_build::CleanAction::Nothing(why) => {
                        self.notification = format!("Nothing to clean: {why}")
                    }
                }
            }
            "clean" => {
                let plan = self.plan(false).map_err(service_error)?;
                let args = match plan.system {
                    BuildSystem::Cargo => vec!["clean".into(), "--offline".into()],
                    BuildSystem::Cmake => vec![
                        "--build".into(),
                        self.config.build_directory.clone(),
                        "--target".into(),
                        "clean".into(),
                    ],
                    BuildSystem::Make => vec!["clean".into()],
                    BuildSystem::Zig => {
                        return Err(service_error(
                            "Zig clean is project-defined; configure a task",
                        ))
                    }
                };
                let program = plan.steps.last().expect("adapter plan").program.clone();
                self.start_plan(
                    BuildPlan {
                        steps: vec![ProcessSpec { program, args }],
                        ..plan
                    },
                    Operation::Task,
                )
                .map_err(service_error)?;
            }
            "cancel" => {
                if let Some(running) = &self.operation {
                    running.task.cancel();
                    self.notification = "Cancellation requested".into();
                } else if self.assistant.busy() {
                    self.assistant.cancel();
                    self.notification = "AI request cancelled".into();
                }
            }
            "makefile" => self.generate_makefile(PathBuf::from("Makefile"), false)?,
            "autosave" => self.configure_auto_save("")?,
            "livecheck" => self.configure_live_check("")?,
            "focus_explorer" | "focus_assistant" | "focus_terminal" => self.toggle_focus(id)?,
            "suggest" => self.suggest(true, None)?,
            "ai_suggest" => {
                if self.viewing_binary() {
                    self.notification = "AI suggestions work in text files".into();
                } else if self.editor().input().mode() != Mode::Insert {
                    self.notification =
                        "AI suggestions work in Insert mode (press i, then Alt+\\)".into();
                } else {
                    self.focus = Focus::Editor;
                    let ctx = self.editor_context();
                    self.notification = self.assistant.suggest_now(&ctx);
                }
            }
            "hex" | "elf" | "disasm" => {
                if !self.viewing_binary() {
                    let path = self
                        .editor()
                        .state()
                        .path()
                        .map(Path::to_path_buf)
                        .ok_or_else(|| service_error("Open a file first, or :hex <path>"))?;
                    self.open_binary(&path)?;
                }
                self.binary_mode(id);
            }
            "close_binary" => self.close_binary(),
            "labels" => {
                self.dialog = Some(Dialog::Palette {
                    query: "label: ".into(),
                    selected: 0,
                })
            }
            id if id.starts_with("line:") => {
                let line: usize = id[5..].parse().map_err(service_error)?;
                self.goto_line(line)?;
            }
            "lsp_restart" => {
                self.lsp.clear();
                self.lsp_diagnostics.clear();
                self.lsp_nav_requests.clear();
                self.signature_hint = None;
                self.hover_card = None;
                if let Some(popup) = &mut self.popup {
                    popup.request = None;
                }
                self.notification = "Language servers stopped; restarting for active file".into();
                self.ensure_lsp_for_active(false);
            }
            "goto_definition" => self.request_lsp_nav(LspNavKind::Definition),
            "jump_back" => {
                if let Some((path, offset)) = self.jump_stack.pop() {
                    self.open_file(&path)?;
                    let clamped = offset.min(self.editor().state().buffer().byte_len());
                    let _ = self.documents[self.active]
                        .session
                        .editor
                        .set_cursor(clamped);
                    self.notification = format!("Jumped back to {}", path.display());
                } else {
                    self.notification = "Jump stack empty".into();
                }
            }
            "hover" => self.request_lsp_nav(LspNavKind::Hover),
            "references" => self.request_lsp_nav(LspNavKind::References),
            "rename_symbol" => self.input(
                "Rename symbol to: new identifier (Enter renames; Esc cancels)",
                InputKind::RenameSymbol,
            ),
            "find_in_file" => {
                if self.viewing_binary() {
                    self.notification = "Press / inside HEX/DISASM view to search".into();
                } else {
                    self.focus = Focus::Editor;
                    let _ = self.documents[self.active].handle(Event::Key(KeyEvent::new(
                        KeyCode::Char('/'),
                        KeyModifiers::NONE,
                    )));
                }
            }
            "replace_in_file" => self.input(
                "Replace in file: find/replace[/g] (Esc cancels)",
                InputKind::ReplaceInFile,
            ),
            "prev_document" => {
                self.dismiss_popup();
                if self.binary_active {
                    self.binary_active = false;
                    self.active = self.documents.len().saturating_sub(1);
                } else if self.active == 0 && self.binary.is_some() {
                    self.binary_active = true;
                } else {
                    self.active = self
                        .active
                        .checked_sub(1)
                        .unwrap_or(self.documents.len().saturating_sub(1));
                }
                self.focus = Focus::Editor;
            }
            "next_document" => {
                self.dismiss_popup();
                if self.binary_active {
                    self.binary_active = false;
                    self.active = 0;
                } else if self.active + 1 == self.documents.len() && self.binary.is_some() {
                    self.binary_active = true;
                } else {
                    self.active = (self.active + 1) % self.documents.len();
                }
                self.focus = Focus::Editor;
            }
            "prev_panel" => {
                self.panel = self.panel.prev();
                self.open_drawer();
                if self.panel == Panel::Terminal {
                    self.ensure_terminal()?;
                    self.focus = Focus::Terminal;
                } else {
                    self.focus = Focus::Panel;
                }
                self.panel_scroll = 0;
            }
            "toggle_hidden" => {
                self.show_hidden = !self.show_hidden;
                self.refresh().map_err(service_error)?;
                self.notification = if self.show_hidden {
                    "Showing hidden dotfiles"
                } else {
                    "Hiding dotfiles"
                }
                .into();
            }
            "mouse" => {
                self.mouse = !self.mouse;
                self.notification = if self.mouse {
                    "Mouse on: click focuses and places the cursor, wheel scrolls; Shift+drag selects text"
                } else {
                    "Mouse off: the terminal selects and copies text as usual"
                }
                .into();
            }
            "hide_explorer" | "hide_assistant" | "hide_terminal" => self.hide_panel(id),
            "assistant" => {
                self.assistant_visible = !self.assistant_visible;
                if !self.assistant_visible && self.focus == Focus::Assistant {
                    self.focus = Focus::Editor;
                }
            }
            "terminal_restart" => {
                self.terminal = None;
                self.focus = Focus::Editor;
                self.toggle_focus("focus_terminal")?;
            }
            "complete" => {
                self.assistant_visible = true;
                let ctx = self.editor_context();
                self.assistant.start_completion(&ctx);
            }
            "explain" => {
                self.assistant_visible = true;
                self.assistant.set_input("/explain");
                let ctx = self.editor_context();
                self.assistant.submit(&ctx);
            }
            "compilers" => {
                self.tools_log.clear();
                match &self.manifest {
                    None => self.tools_log.push("No embedide.toml: builds use the legacy project adapters (Make/CMake/Cargo/Zig)."),
                    Some(_) => {
                        self.select_compilers();
                        if self.compilers.is_empty() {
                            self.tools_log.push("No toolchain selected; see the notes below and `embed toolchain list`.");
                        }
                        for s in &self.compilers {
                            self.tools_log.push(&format!(
                                "[{}] {} → {} ({})",
                                s.language.id(),
                                s.id,
                                s.program.display(),
                                s.reason
                            ));
                        }
                    }
                }
                for note in &self.config_notes {
                    self.tools_log.push(note);
                }
                self.tools_log.push("Choose compilers in embedide.toml [toolchain] / [profiles.<name>.toolchain] or user config.toml [toolchains.defaults]. Pinned toolchains in [toolchains.install.*] auto-install on startup when toolchains.auto_install = true.");
                self.show_panel(Panel::Tools);
            }
            "install_toolchains" => {
                self.start_startup_toolchain_check(true);
                self.show_panel(Panel::Tools);
            }
            "edit_project_config" => {
                let path = self.root.join("embedide.toml");
                if path.exists() {
                    self.open_file(&path)?;
                } else {
                    return Err(service_error(
                        "This project has no embedide.toml; create one with `embed project init`",
                    ));
                }
            }
            "edit_user_config" => {
                let path = UserConfig::path().map_err(|e| service_error(e.0))?;
                if path.exists() {
                    self.open_file(&path)?;
                } else {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    // A new buffer bound to the path; nothing is written before :w.
                    let doc = self.new_document(crate::open(&path)?);
                    self.documents.push(doc);
                    self.active = self.documents.len() - 1;
                    self.focus = Focus::Editor;
                    self.notification = format!("New file {} (written only on :w)", path.display());
                }
            }
            "find" => {
                self.dialog = Some(Dialog::Palette {
                    query: "file: ".into(),
                    selected: 0,
                })
            }
            "open" => self.input(
                "Open file: path (Enter opens; Esc cancels)",
                InputKind::Open,
            ),
            "search" | "search_ignore_case" => self.input(
                "Project search: literal text (requires rg; Esc cancels)",
                InputKind::Search(id.ends_with("ignore_case")),
            ),
            "problems" => self.show_panel(Panel::Problems),
            "toggle_panel" => {
                let open = self.panel_visible
                    && (self.drawer_open || matches!(self.focus, Focus::Panel | Focus::Terminal));
                if open {
                    self.drawer_open = false;
                    if matches!(self.focus, Focus::Panel | Focus::Terminal) {
                        self.focus = Focus::Editor;
                    }
                } else {
                    self.open_drawer();
                }
            }
            "explorer" => {
                self.explorer_visible = !self.explorer_visible;
                self.focus = if self.explorer_visible {
                    Focus::Explorer
                } else {
                    Focus::Editor
                };
            }
            "refresh" => self.refresh().map_err(service_error)?,
            "reveal" => {
                let path = self
                    .editor()
                    .state()
                    .path()
                    .map(Path::to_path_buf)
                    .ok_or_else(|| service_error("Untitled document"))?;
                self.refresh().map_err(service_error)?;
                let relative = path.strip_prefix(&self.root).map_err(service_error)?;
                let mut current = self.root.clone();
                for component in relative.components() {
                    current.push(component);
                    if let Some(index) = self.tree.iter().position(|row| row.entry.path == current)
                    {
                        self.selected = index;
                        if self.tree[index].entry.directory && !self.tree[index].expanded {
                            self.toggle_entry()?;
                        }
                    }
                }
                self.focus = Focus::Explorer;
                self.explorer_visible = true;
            }
            "new_file" => self.input("Create file: workspace-relative path", InputKind::NewFile),
            "new_directory" => self.input(
                "Create directory: workspace-relative path",
                InputKind::NewDirectory,
            ),
            "rename" | "delete" => {
                let path = self.selected_path().map_err(service_error)?;
                if self.file_is_open(&path) {
                    return Err(service_error(
                        "Close documents under this path before renaming/deleting",
                    ));
                }
                if id == "rename" {
                    self.input(
                        "Rename to: workspace-relative path",
                        InputKind::Rename(path),
                    );
                } else {
                    self.dialog = Some(Dialog::Confirm {
                        text: format!(
                            "Delete {}? Empty directories only. Press y to confirm; Esc cancels.",
                            path.display()
                        ),
                        action: Confirm::Delete(path),
                    });
                }
            }
            "target" => {
                self.dialog = Some(Dialog::Palette {
                    query: "target: ".into(),
                    selected: 0,
                });
            }
            "profile" => {
                self.dialog = Some(Dialog::Palette {
                    query: "profile: ".into(),
                    selected: 0,
                });
            }
            "tools" => {
                self.tools_log.clear();
                for tool in core::toolchains() {
                    self.tools_log.push(&format!(
                        "{}: {}",
                        tool.name,
                        tool.path
                            .map_or("MISSING".into(), |p| p.display().to_string())
                    ));
                }
                self.tools_log.push("PATH inventory only; versions and hardware compatibility not verified. Configure executable overrides in native.tools.");
                self.show_panel(Panel::Tools);
            }
            "probes" => {
                let program = self
                    .config
                    .tools
                    .get("probe-rs")
                    .cloned()
                    .unwrap_or("probe-rs".into());
                self.start_plan(
                    BuildPlan {
                        directory: self.root.clone(),
                        system: BuildSystem::Cargo,
                        steps: vec![ProcessSpec {
                            program,
                            args: vec!["list".into()],
                        }],
                    },
                    Operation::Probes,
                )
                .map_err(service_error)?;
            }
            "flash" => {
                if self.operation.is_some() {
                    return Err(service_error("Wait for the active task before flashing"));
                }
                if self.serial.is_some() || self.debug.is_some() {
                    return Err(service_error(
                        "Disconnect serial and debugger before flashing",
                    ));
                }
                if self
                    .documents
                    .iter()
                    .any(|d| d.editor().state().is_modified())
                {
                    return Err(service_error(
                        "Save documents and build the desired firmware first",
                    ));
                }
                let target = self
                    .target
                    .and_then(|i| self.config.targets.get(i))
                    .ok_or_else(|| {
                        service_error("Configure and select a target with chip, probe and artifact")
                    })?;
                let program = self
                    .config
                    .tools
                    .get("probe-rs")
                    .map(String::as_str)
                    .unwrap_or("probe-rs");
                let plan =
                    hardware::flash_plan(&self.root, target, program).map_err(service_error)?;
                self.dialog = Some(Dialog::Confirm {
                    text: format!(
                        "FLASH {}: {} {:?}. Overwrites device firmware. y confirms; Esc cancels.",
                        target.name, plan.steps[0].program, plan.steps[0].args
                    ),
                    action: Confirm::Flash(plan),
                });
            }
            "ports" => {
                if self.inventory.is_none() {
                    let (tx, rx) = mpsc::channel();
                    self.inventory = Some(rx);
                    thread::spawn(move || {
                        let lines =
                            hardware::serial_ports().unwrap_or_else(|e| vec![e.to_string()]);
                        let _ = tx.send(lines);
                    });
                }
                self.show_panel(Panel::Tools);
                self.notification = "Enumerating actual serial devices...".into();
            }
            "serial_port" => self.input(
                "Serial device and baud, separated by a space (e.g. /dev/ttyACM0 115200)",
                InputKind::SerialPort,
            ),
            "serial" => {
                if self.serial.is_some() {
                    return Err(service_error("Serial monitor is already connected"));
                }
                self.serial =
                    Some(SerialMonitor::connect(&self.config.serial).map_err(service_error)?);
                self.serial_started = Instant::now();
                self.serial_log.push(&format!(
                    "Connected {} at {} baud",
                    self.config.serial.port, self.config.serial.baud
                ));
                self.show_panel(Panel::Serial);
            }
            "serial_disconnect" => {
                self.serial = None;
                self.serial_log.push("Disconnected");
            }
            "serial_send" => self.input(
                "Serial outgoing text (framing/receive_only from settings)",
                InputKind::SerialSend,
            ),
            "serial_pause" => {
                self.serial_paused = !self.serial_paused;
                if self.serial_paused {
                    self.serial_snapshot = self.serial_log.lines.iter().cloned().collect();
                }
                self.show_panel(Panel::Serial);
            }
            "serial_timestamps" => self.serial_timestamps = !self.serial_timestamps,
            "serial_clear" => {
                self.serial_log.clear();
                self.serial_snapshot.clear();
            }
            "serial_export" => self.input(
                "Export serial log: NEW workspace-relative file",
                InputKind::SerialExport,
            ),
            "debug" => {
                if self.debug.is_some() {
                    return Err(service_error("Debugger is already active"));
                }
                if self.operation.is_some() || self.serial.is_some() {
                    return Err(service_error(
                        "Stop tasks/serial before starting hardware debugging",
                    ));
                }
                self.config.debug.mode = "remote".into();
                self.dialog = Some(Dialog::Confirm { text: format!("Start GDB {:?}, ELF {:?}, remote {:?}, OpenOCD {:?}, configs {:?}? Project configs execute code. y confirms; Esc cancels.", self.config.debug.gdb, self.config.debug.elf, self.config.debug.remote, self.config.debug.openocd, self.config.debug.configs), action: Confirm::Debug });
            }
            "debug_local" => {
                if self.debug.is_some() {
                    return Err(service_error("Debugger is already active"));
                }
                if self.operation.is_some() || self.serial.is_some() {
                    return Err(service_error("Stop tasks/serial before starting debugging"));
                }
                self.config.debug.mode = "local".into();
                self.dialog = Some(Dialog::Confirm {
                    text: format!(
                        "Start local GDB {:?} on ELF {:?}? y confirms; Esc cancels.",
                        self.config.debug.gdb, self.config.debug.elf
                    ),
                    action: Confirm::Debug,
                });
            }
            "debug_qemu" => {
                if self.debug.is_some() {
                    return Err(service_error("Debugger is already active"));
                }
                if self.operation.is_some() || self.serial.is_some() {
                    return Err(service_error(
                        "Stop tasks/serial before starting QEMU simulation",
                    ));
                }
                self.config.debug.mode = "qemu".into();
                self.dialog = Some(Dialog::Confirm {
                    text: format!(
                        "Start SIMULATED QEMU {:?} (args {:?}, gdb {:?}, ELF {:?}, remote {:?})? No physical hardware touched. y confirms; Esc cancels.",
                        self.config.debug.qemu,
                        self.config.debug.qemu_args,
                        self.config.debug.gdb,
                        self.config.debug.elf,
                        self.config.debug.remote
                    ),
                    action: Confirm::Debug,
                });
            }
            "debug_stop" => {
                self.debug = None;
                self.debug_status = "Disconnected".into();
                self.debug_log.push("Session stopped");
            }
            "continue" => self
                .debug_command(DebugCommand::Continue)
                .map_err(service_error)?,
            "interrupt" => self
                .debug_command(DebugCommand::Interrupt)
                .map_err(service_error)?,
            "step" => self
                .debug_command(DebugCommand::Step)
                .map_err(service_error)?,
            "next" => self
                .debug_command(DebugCommand::Next)
                .map_err(service_error)?,
            "finish" => self
                .debug_command(DebugCommand::Finish)
                .map_err(service_error)?,
            "stepi" => self
                .debug_command(DebugCommand::StepInstruction)
                .map_err(service_error)?,
            "nexti" => self
                .debug_command(DebugCommand::NextInstruction)
                .map_err(service_error)?,
            "backtrace" => {
                self.debug_command(DebugCommand::Backtrace)
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
            }
            "vars" => {
                self.debug_command(DebugCommand::Variables)
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
            }
            "threads" => {
                self.debug_command(DebugCommand::Threads)
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
            }
            "registers" => {
                self.debug_command(DebugCommand::Registers)
                    .map_err(service_error)?;
                self.show_panel(Panel::Debug);
            }
            "breakpoint" => {
                let path = self
                    .editor()
                    .state()
                    .path()
                    .ok_or_else(|| service_error("Save file before setting a breakpoint"))?
                    .to_string_lossy()
                    .into_owned();
                self.debug_command(DebugCommand::Break(
                    path,
                    self.editor().state().position()?.line + 1,
                ))
                .map_err(service_error)?;
                self.show_panel(Panel::Debug);
            }
            "break_delete" => self.input("Remove breakpoint: numeric ID", InputKind::BreakDelete),
            "settings" => self.show_panel(Panel::Settings),
            "reload" => {
                let (config, ignored) =
                    NativeConfig::load_reporting(&self.root).map_err(service_error)?;
                self.config = config;
                self.mouse = self.config.mouse;
                let (user, manifest, mut notes) = load_configs(&self.root);
                apply_manifest_debug(&mut self.config.debug, manifest.as_ref());
                notes.extend(apply_user_native(&mut self.config, &user));
                notes.extend(apply_user_ui(&mut self.config, &user));
                self.show_hidden = user.ui.show_hidden;
                self.ascii =
                    chrome::ascii_only(user.ui.glyphs.as_deref(), |name| std::env::var(name).ok());
                notes.extend(ignored_settings_note(&ignored));
                self.merged_keys = user.keys.clone();
                self.merged_keys.extend(self.config.keys.clone());
                self.assistant = Assistant::new(user.ai.clone());
                self.user = user;
                self.manifest = manifest;
                self.config_notes = notes;
                self.config_notes
                    .extend(unknown_key_commands_map(&self.merged_keys));
                self.select_compilers();
                self.target = self.target.filter(|i| *i < self.config.targets.len());
                let valid_profile = match &self.manifest {
                    Some(m) => {
                        m.profiles.contains_key(&self.profile)
                            || (m.profiles.is_empty() && self.profile == "debug")
                    }
                    None => self.config.profiles.contains_key(&self.profile),
                };
                if !valid_profile {
                    self.profile = match &self.manifest {
                        Some(m) if m.profiles.contains_key("debug") || m.profiles.is_empty() => {
                            "debug".into()
                        }
                        Some(m) => m
                            .profiles
                            .keys()
                            .next()
                            .cloned()
                            .unwrap_or_else(|| "debug".into()),
                        None => self
                            .config
                            .profiles
                            .keys()
                            .next()
                            .expect("validated profile")
                            .clone(),
                    };
                }
                for doc in &mut self.documents {
                    doc.viewport.set_tab_width(self.config.tab_width);
                    let st = doc
                        .session
                        .editor
                        .state()
                        .indent()
                        .with_auto_pairs(self.user.editor.auto_pairs);
                    doc.session.editor.set_indent(st);
                }
                self.notification = "Settings reloaded; active hardware sessions retain their original configuration".into();
            }
            "theme" => {
                self.config.theme = match self.config.theme.as_str() {
                    "dark" | "obsidian-amber" => "light",
                    "light" => "mono",
                    _ => "obsidian-amber",
                }
                .into();
                self.notification = format!("Theme: {}", self.config.theme);
            }
            "help" => self.show_panel(Panel::Help),
            "close" if self.viewing_binary() => self.close_binary(),
            "close" => {
                let dirty_last_binary = self.documents.len() == 1
                    && self.binary.as_ref().is_some_and(|b| b.file.is_modified());
                if self.editor().state().is_modified() {
                    self.dialog = Some(Dialog::Confirm {
                        text: "Discard unsaved changes in this document? y confirms; Esc cancels."
                            .into(),
                        action: Confirm::Close,
                    });
                } else if dirty_last_binary {
                    self.dialog = Some(Dialog::Confirm {
                        text: "Discard ALL unsaved binary edits and quit? y confirms; Esc cancels."
                            .into(),
                        action: Confirm::Quit,
                    });
                } else {
                    self.close_document();
                }
            }
            "quit" => {
                if self
                    .documents
                    .iter()
                    .any(|doc| doc.editor().state().is_modified())
                    || self.binary.as_ref().is_some_and(|b| b.file.is_modified())
                {
                    self.dialog = Some(Dialog::Confirm {
                        text: "Discard ALL unsaved documents and quit? y confirms; Esc cancels."
                            .into(),
                        action: Confirm::Quit,
                    });
                } else {
                    self.closed = true;
                }
            }
            id if id.starts_with("file:") => self.open_file(Path::new(&id[5..]))?,
            id if id.starts_with("tree:") => {
                self.selected = id[5..].parse().map_err(service_error)?;
                self.toggle_entry()?;
                self.dialog = Some(Dialog::Palette {
                    query: "file: ".into(),
                    selected: 0,
                });
            }
            id if id.starts_with("target:") => {
                let i = id[7..].parse::<usize>().map_err(service_error)?;
                if i >= self.config.targets.len() {
                    return Err(service_error("Unknown target"));
                }
                self.target = Some(i);
                self.notification = format!("Selected {}", self.config.targets[i].name);
            }
            id if id.starts_with("profile:") => {
                let name = &id[8..];
                let known = match &self.manifest {
                    Some(m) => {
                        m.profiles.contains_key(name) || (m.profiles.is_empty() && name == "debug")
                    }
                    None => self.config.profiles.contains_key(name),
                };
                if !known {
                    return Err(service_error("Unknown profile"));
                }
                self.profile = name.into();
                self.select_compilers();
            }
            id if id.starts_with("task:") => {
                let task = self
                    .config
                    .tasks
                    .get(&id[5..])
                    .ok_or_else(|| service_error("Unknown task"))?;
                let plan = BuildPlan {
                    directory: self.root.clone(),
                    system: BuildSystem::Make,
                    steps: vec![ProcessSpec {
                        program: task.program.clone(),
                        args: task.args.clone(),
                    }],
                };
                self.start_plan(plan, Operation::Task)
                    .map_err(service_error)?;
            }
            _ => return Err(service_error(format!("Unknown command: {id}"))),
        }
        Ok(())
    }
    fn choices(&self, query: &str) -> Vec<(String, String)> {
        let binding_for = |cmd_id: &str| -> String {
            if let Some((_, chord)) = self
                .merged_keys
                .iter()
                .find(|(id, _)| id.as_str() == cmd_id)
            {
                return format!(" [{chord}]");
            }
            let def = match cmd_id {
                "help" => "F1",
                "explorer" => "F2",
                "problems" => "F3",
                "panel" => "F4",
                "prev_panel" => "Shift+F4",
                "build" => "F5",
                "focus" => "F6",
                "rename_symbol" => "Shift+F6",
                "check" => "F7",
                "cancel" => "F8",
                "target" => "F9",
                "next_document" => "F10",
                "prev_document" => "Shift+F10",
                "goto_definition" => "F12",
                "references" => "Shift+F12",
                "find" => "Ctrl+P",
                "find_in_file" => "Ctrl+F",
                "replace_in_file" => "Ctrl+H",
                "search" => "Ctrl+Shift+F",
                "suggest" => "Ctrl+Space",
                "close" => "Ctrl+W",
                "quit" => "Ctrl+Q",
                _ => return String::new(),
            };
            format!(" [{def}]")
        };
        let mut choices: Vec<_> = COMMANDS
            .iter()
            .map(|(id, label)| (id.to_string(), format!("{label}{}", binding_for(id))))
            .collect();
        choices.extend(self.asm_labels().into_iter().map(|l| {
            (
                format!("line:{}", l.line + 1),
                format!("label: {} (line {})", l.name, l.line + 1),
            )
        }));
        choices.extend(self.config.targets.iter().enumerate().map(|(i, target)| {
            (
                format!("target:{i}"),
                format!(
                    "target: {} | chip={} | triple={}",
                    target.name,
                    target.chip.as_deref().unwrap_or("unset"),
                    target.compiler_target.as_deref().unwrap_or("host")
                ),
            )
        }));
        let profiles: Vec<String> = match &self.manifest {
            Some(m) => m.profiles.keys().cloned().collect(),
            None => self.config.profiles.keys().cloned().collect(),
        };
        choices.extend(
            profiles
                .iter()
                .map(|name| (format!("profile:{name}"), format!("profile: {name}"))),
        );
        choices.extend(
            self.config
                .tasks
                .keys()
                .map(|name| (format!("task:{name}"), format!("task: {name}"))),
        );
        let mut listed = std::collections::HashSet::new();
        for (i, row) in self.tree.iter().enumerate() {
            if row.entry.symlink {
                continue;
            }
            listed.insert(row.entry.path.clone());
            let relative = row
                .entry
                .path
                .strip_prefix(&self.root)
                .unwrap_or(&row.entry.path)
                .display();
            choices.push((
                if row.entry.directory {
                    format!("tree:{i}")
                } else {
                    format!("file:{}", row.entry.path.display())
                },
                format!(
                    "file: {relative}{}",
                    if row.entry.directory {
                        "/ [expand/collapse]"
                    } else {
                        ""
                    }
                ),
            ));
        }
        for path in &self.workspace_files {
            if listed.contains(path) {
                continue;
            }
            let relative = path.strip_prefix(&self.root).unwrap_or(path).display();
            choices.push((
                format!("file:{}", path.display()),
                format!("file: {relative}"),
            ));
        }
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return choices;
        }
        let mut scored: Vec<(i32, (String, String))> = choices
            .into_iter()
            .filter_map(|(id, label)| {
                let s_label = fuzzy_score(&label, &q);
                let s_id = fuzzy_score(&id, &q);
                let best = s_label.into_iter().chain(s_id).max()?;
                // Exact substring matches beat scattered fuzzy matches.
                let bonus = if label.to_lowercase().contains(&q) || id.to_lowercase().contains(&q) {
                    100
                } else {
                    0
                };
                Some((best + bonus, (id, label)))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1 .1.len().cmp(&b.1 .1.len())));
        scored.into_iter().map(|(_, item)| item).collect()
    }
    fn submit_input(&mut self, kind: InputKind, text: String) -> Result<(), FrontendError> {
        match kind {
            InputKind::Open => self.open_file(Path::new(&text))?,
            InputKind::NewFile | InputKind::NewDirectory => {
                let directory = matches!(kind, InputKind::NewDirectory);
                let path = explorer::create(&self.root, &text, directory).map_err(service_error)?;
                self.refresh().map_err(service_error)?;
                if let Some(index) = self.tree.iter().position(|row| row.entry.path == path) {
                    self.selected = index;
                }
                if !directory {
                    self.open_file(&path)?;
                }
            }
            InputKind::Rename(source) => {
                explorer::rename(&self.root, &source, &text).map_err(service_error)?;
                self.refresh().map_err(service_error)?;
            }
            InputKind::RenameSymbol => {
                let new_name = text.trim();
                if new_name.is_empty() || !new_name.chars().all(|c| c.is_alphanumeric() || c == '_')
                {
                    return Err(service_error("New symbol name must be a valid identifier"));
                }
                self.request_lsp_rename(new_name);
            }
            InputKind::ReplaceInFile => {
                let parts = split_escaped_slash(&text);
                if parts.len() < 2 {
                    return Err(service_error("Usage: find/replace[/g]"));
                }
                let global = parts.get(2).is_some_and(|f| f.contains('g'));
                let count = self.documents[self.active]
                    .session
                    .editor
                    .substitute(parts[0], parts[1], global, true)
                    .map_err(service_error)?;
                self.after_editor_input();
                self.notification = format!("Replaced {count} occurrence(s)");
            }
            InputKind::Search(ignore_case) => {
                if text.is_empty() {
                    return Err(service_error("Search text must not be empty"));
                }
                self.search_results.clear();
                self.problem = 0;
                let program = self.config.tools.get("rg").cloned().unwrap_or("rg".into());
                let has_rg = program != "rg"
                    || core::toolchains()
                        .iter()
                        .any(|tool| tool.name == "rg" && tool.path.is_some());
                if has_rg {
                    let mut args = vec![
                        "--json".into(),
                        "--fixed-strings".into(),
                        "--max-count".into(),
                        "100".into(),
                        "--max-columns".into(),
                        "4096".into(),
                        "--glob".into(),
                        "!target/**".into(),
                        "--glob".into(),
                        "!.embedide-build/**".into(),
                    ];
                    if ignore_case {
                        args.push("--ignore-case".into());
                    }
                    args.extend(["--".into(), text, ".".into()]);
                    self.start_plan(
                        BuildPlan {
                            directory: self.root.clone(),
                            system: BuildSystem::Make,
                            steps: vec![ProcessSpec { program, args }],
                        },
                        Operation::Search,
                    )
                    .map_err(service_error)?;
                } else {
                    // Pure-Rust fallback search when ripgrep is not installed.
                    let root = self.root.clone();
                    let query = text;
                    let (tx, rx) = mpsc::channel();
                    self.search_rx = Some(rx);
                    thread::spawn(move || {
                        let hits = fallback_project_search(&root, &query, ignore_case, 200);
                        let _ = tx.send(hits);
                    });
                    self.show_panel(Panel::Problems);
                    self.notification = "Searching project (built-in Rust fallback)...".into();
                }
            }
            InputKind::SerialSend => self
                .serial
                .as_ref()
                .ok_or_else(|| service_error("Serial monitor is disconnected"))?
                .send(&text)
                .map_err(service_error)?,
            InputKind::SerialPort => {
                if self.serial.is_some() {
                    return Err(service_error(
                        "Disconnect serial before changing its configuration",
                    ));
                }
                let (port, baud) = text
                    .rsplit_once(' ')
                    .ok_or_else(|| service_error("Enter device and baud separated by a space"))?;
                let mut config = self.config.serial.clone();
                config.port = port.into();
                config.baud = baud.parse().map_err(service_error)?;
                config.validate().map_err(service_error)?;
                self.config.serial = config;
                self.notification = "Serial settings selected for this session".into();
            }
            InputKind::SerialExport => {
                let path = explorer::destination(&self.root, &text).map_err(service_error)?;
                use std::io::Write;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)?;
                for line in &self.serial_log.lines {
                    writeln!(file, "{line}")?;
                }
                file.sync_all()?;
                self.notification = format!("Serial log exported to {}", path.display());
            }
            InputKind::BreakDelete => self
                .debug_command(DebugCommand::Delete(text.parse().map_err(service_error)?))
                .map_err(service_error)?,
            InputKind::OutputFilter => {
                self.output_filter = text;
                self.panel_scroll = 0;
            }
        }
        Ok(())
    }
    fn confirm(&mut self, action: Confirm) -> Result<(), FrontendError> {
        match action {
            Confirm::Delete(path) => {
                explorer::delete(&self.root, &path).map_err(service_error)?;
                self.refresh().map_err(service_error)?;
            }
            Confirm::Close => self.close_document(),
            Confirm::SaveBinary => {
                if let Some(view) = &mut self.binary {
                    let n = view.file.changed();
                    view.file.save().map_err(service_error)?;
                    view.invalidate_analysis();
                    view.editing = false;
                    view.message =
                        format!("Wrote {n} changed bytes; untouched bytes were copied unchanged");
                    self.notification = format!("Saved {}", view.path().display());
                }
            }
            Confirm::CloseBinary => {
                self.binary = None;
                self.binary_active = false;
            }
            Confirm::Quit => self.closed = true,
            Confirm::Flash(plan) => {
                // Revalidate the ELF and exact target at the moment of confirmation.
                let target = self
                    .target
                    .and_then(|i| self.config.targets.get(i))
                    .ok_or_else(|| service_error("Target is no longer selected"))?;
                let validated = hardware::flash_plan(&self.root, target, &plan.steps[0].program)
                    .map_err(service_error)?;
                if validated.steps[0].args != plan.steps[0].args {
                    return Err(service_error("Flash plan changed; preview again"));
                }
                self.start_plan(validated, Operation::Flash)
                    .map_err(service_error)?;
            }
            Confirm::Debug => {
                self.last_debug_config = Some(self.config.debug.clone());
                self.debug = Some(
                    DebugSession::start(&self.root, &self.config.debug).map_err(service_error)?,
                );
                self.debug_status = "Connecting".into();
                self.debug_location = None;
                self.show_panel(Panel::Debug);
            }
        }
        Ok(())
    }
    fn handle_dialog(&mut self, key: KeyEvent) -> Result<(), FrontendError> {
        let dialog = self.dialog.take().expect("dialog");
        if key.code == KeyCode::Esc {
            self.notification = "Cancelled".into();
            return Ok(());
        }
        match dialog {
            Dialog::Confirm { text, action } => {
                if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
                    self.confirm(action)?;
                } else if key.code == KeyCode::Char('n') {
                    self.notification = "Cancelled".into();
                } else {
                    self.dialog = Some(Dialog::Confirm { text, action });
                }
            }
            Dialog::Input {
                label,
                mut text,
                kind,
            } => {
                match key.code {
                    KeyCode::Enter => return self.submit_input(kind, text),
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Char(ch)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && !ch.is_control()
                            && text.len() < 4096 =>
                    {
                        text.push(ch)
                    }
                    _ => {}
                }
                self.dialog = Some(Dialog::Input { label, text, kind });
            }
            Dialog::Palette {
                mut query,
                mut selected,
            } => {
                let choices = self.choices(&query);
                match key.code {
                    KeyCode::Enter => {
                        if let Some((id, _)) = choices.get(selected) {
                            return self.command(id);
                        }
                    }
                    KeyCode::Down => selected = (selected + 1).min(choices.len().saturating_sub(1)),
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Backspace => {
                        query.pop();
                        selected = 0;
                    }
                    KeyCode::Char(ch)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            && !ch.is_control()
                            && query.len() < 256 =>
                    {
                        query.push(ch);
                        selected = 0;
                    }
                    _ => {}
                }
                self.dialog = Some(Dialog::Palette { query, selected });
            }
        }
        Ok(())
    }
    fn jump_problem(&mut self) -> Result<(), FrontendError> {
        let diagnostic = self
            .all_problems()
            .get(self.problem)
            .copied()
            .ok_or_else(|| service_error("No diagnostic selected"))?
            .clone();
        let path = diagnostic
            .file
            .ok_or_else(|| service_error("This diagnostic has no source location"))?;
        self.open_file(&path)?;
        let state = self.editor().state();
        let row = diagnostic
            .line
            .saturating_sub(1)
            .min(state.line_count().saturating_sub(1));
        let range = state
            .line_range(row)
            .ok_or_else(|| service_error("Invalid diagnostic line"))?;
        let text = state.buffer().slice(range.clone())?;
        let offset = text
            .char_indices()
            .nth(diagnostic.column.saturating_sub(1))
            .map_or(range.end, |(i, _)| range.start + i);
        self.documents[self.active]
            .session
            .editor
            .set_cursor(offset)?;
        Ok(())
    }
    fn shortcut(&self, key: KeyEvent) -> Option<String> {
        let digit = matches!(key.code, KeyCode::Char(ch) if ch.is_ascii_digit());
        let binding = if key.modifiers == KeyModifiers::CONTROL | KeyModifiers::ALT && digit {
            if let KeyCode::Char(ch) = key.code {
                format!("ctrl+alt+{ch}")
            } else {
                return None;
            }
        } else if key.modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT {
            match key.code {
                KeyCode::Char(ch) => format!("ctrl+shift+{}", ch.to_ascii_lowercase()),
                _ => return None,
            }
        } else if key.modifiers.contains(KeyModifiers::CONTROL) {
            // Ctrl+Alt+<letter> stays Ctrl+<letter>: a legacy terminal turns Esc
            // followed quickly by Ctrl+S (one read, e.g. over SSH) into ESC ^S.
            match key.code {
                // Terminals send NUL for Ctrl+Space (kitty: CSI 32;5u).
                KeyCode::Char(' ') => "ctrl+space".into(),
                KeyCode::PageUp => "ctrl+pageup".into(),
                KeyCode::PageDown => "ctrl+pagedown".into(),
                KeyCode::Char(ch) => format!("ctrl+{}", ch.to_ascii_lowercase()),
                _ => return None,
            }
        } else if key.modifiers == KeyModifiers::ALT {
            if let KeyCode::Char(ch) = key.code {
                format!("alt+{}", ch.to_ascii_lowercase())
            } else {
                return None;
            }
        } else if key.modifiers == KeyModifiers::SHIFT {
            match key.code {
                KeyCode::F(number) => format!("shift+f{number}"),
                _ => return None,
            }
        } else if key.modifiers.is_empty() {
            if let KeyCode::F(number) = key.code {
                format!("f{number}")
            } else {
                return None;
            }
        } else {
            return None;
        };
        let legacy = binding
            .strip_prefix("alt+")
            .filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
            .map(|d| format!("ctrl+alt+{d}"));
        let candidates = [Some(binding.as_str()), legacy.as_deref()];
        let mut candidates = candidates.iter().flatten().copied();
        for binding in candidates.clone() {
            if let Some((id, _)) = self
                .merged_keys
                .iter()
                .find(|(_, chord)| chord.to_lowercase() == binding)
            {
                return Some(id.clone());
            }
        }
        let default = candidates.find_map(|binding| {
            Some(match binding {
                "ctrl+alt+1" => "focus_explorer",
                "ctrl+alt+2" => "focus_assistant",
                "ctrl+alt+3" => "focus_terminal",
                "ctrl+]" | "ctrl+5" => "focus",
                "ctrl+p" => "find",
                "ctrl+f" => "find_in_file",
                "ctrl+h" => "replace_in_file",
                "ctrl+shift+f" => "search",
                "ctrl+pageup" | "shift+f10" => "prev_document",
                "ctrl+pagedown" | "f10" => "next_document",
                "ctrl+space" => "suggest",
                "alt+\\" => "ai_suggest",
                "ctrl+k" => "palette",
                "ctrl+s" => "save",
                "ctrl+w" => "close",
                "ctrl+q" => "quit",
                "f1" => "help",
                "f2" => "explorer",
                "f3" => "problems",
                "f4" => "panel",
                "shift+f4" => "prev_panel",
                "f5" => "build",
                "f6" => "focus",
                "shift+f6" => "rename_symbol",
                "f7" => "check",
                "f8" => "cancel",
                "f9" => "target",
                "f12" => "goto_definition",
                "shift+f12" => "references",
                _ => return None,
            })
        })?;
        if self.merged_keys.contains_key(default) {
            None
        } else {
            Some(default.into())
        }
    }
    /// Mouse (only while `:mouse` is on): handles tabs, panel tabs, completion popup,
    /// explorer click/open, editor click/drag-select/wheel (preserving column),
    /// BinaryView wheel/click, AI drag-copy, Problems click/double-click/wheel, and
    /// clamped scrolling across Help/Settings/Tools/log panels.
    fn mouse_event(&mut self, mouse: MouseEvent) -> Result<bool, FrontendError> {
        let (x, y) = (mouse.column, mouse.row);
        let hits = self.hits.clone();
        let inside = |area: Option<Area>| area.filter(|a| a.contains(x, y));
        if self.assistant.selecting() {
            if let Some(area) = hits.assistant {
                let (width, height) = (usize::from(area.width), usize::from(area.height));
                match mouse.kind {
                    MouseEventKind::Drag(MouseButton::Left) => {
                        self.assistant.mouse_drag(
                            i32::from(x) as isize - i32::from(area.x) as isize,
                            i32::from(y) as isize - i32::from(area.y) as isize,
                            width,
                            height,
                        );
                        return Ok(true);
                    }
                    MouseEventKind::Up(MouseButton::Left) => {
                        if let Some(text) = self.assistant.mouse_up(width) {
                            self.notification =
                                format!("Copied {} chars from AI panel", text.chars().count());
                            self.clipboard = Some(text);
                        }
                        return Ok(true);
                    }
                    _ => {}
                }
            }
        }
        if matches!(mouse.kind, MouseEventKind::Up(MouseButton::Left)) {
            self.editor_drag_anchor = None;
            return Ok(false);
        }
        if matches!(mouse.kind, MouseEventKind::Drag(MouseButton::Left)) {
            if let (Some(anchor), Some(area)) = (self.editor_drag_anchor, inside(hits.editor)) {
                if !self.viewing_binary() {
                    let doc = &mut self.documents[self.active];
                    let state = doc.session.editor.state();
                    let width = usize::from(area.width);
                    let gutter = layout::gutter_width(state, width, 3, true);
                    let column = usize::from(x - area.x).saturating_sub(gutter);
                    let row = usize::from(y - area.y);
                    let byte = doc.viewport.byte_at_cell(state, row, column)?;
                    if doc.session.editor.input().mode() != Mode::Visual && byte != anchor {
                        let _ = doc.session.editor.set_cursor(anchor);
                        let _ = doc
                            .session
                            .editor
                            .feed(embedide_editor::vim::Key::Char('v'));
                    }
                    doc.session.editor.set_cursor(byte)?;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let wheel = match mouse.kind {
            MouseEventKind::ScrollUp => -3isize,
            MouseEventKind::ScrollDown => 3,
            MouseEventKind::Down(MouseButton::Left) => 0,
            _ => return Ok(false),
        };
        // Completion popup intercepts clicks/wheel before the editor beneath it.
        if let Some((area, item_rows, first_index)) = hits.popup {
            if area.contains(x, y) {
                if let Some(popup) = self.popup.as_mut() {
                    if wheel < 0 {
                        popup.previous();
                    } else if wheel > 0 {
                        popup.next();
                    } else {
                        let rel = usize::from(y - area.y);
                        let idx = first_index.saturating_add(rel);
                        if rel < item_rows && idx < popup.shown.len() {
                            popup.selected = Some(idx);
                            return self.accept_completion().map(|()| true);
                        }
                    }
                }
                return Ok(true);
            } else if wheel == 0 {
                self.dismiss_popup();
            }
        }
        // Top tab strip (row 1).
        if wheel == 0 {
            for (area, hit) in &hits.tabs {
                if area.contains(x, y) {
                    match *hit {
                        TabHit::Doc(i) if i < self.documents.len() => {
                            self.dismiss_popup();
                            self.active = i;
                            self.binary_active = false;
                            self.focus = Focus::Editor;
                        }
                        TabHit::CloseDoc(i) if i < self.documents.len() => {
                            self.active = i;
                            self.binary_active = false;
                            self.command("close")?;
                        }
                        TabHit::Binary if self.binary.is_some() => {
                            self.dismiss_popup();
                            self.binary_active = true;
                            self.focus = Focus::Editor;
                        }
                        _ => {}
                    }
                    return Ok(true);
                }
            }
            // Bottom panel tab strip.
            for (area, panel) in &hits.panel_tabs {
                if area.contains(x, y) {
                    self.panel = *panel;
                    self.open_drawer();
                    self.panel_scroll = 0;
                    if *panel == Panel::Terminal {
                        self.ensure_terminal()?;
                        self.focus = Focus::Terminal;
                    } else {
                        self.focus = Focus::Panel;
                    }
                    return Ok(true);
                }
            }
        }
        if let Some(area) = inside(hits.tree) {
            let index = self.tree_top + usize::from(y - area.y).saturating_sub(1);
            if wheel != 0 {
                self.selected = self
                    .selected
                    .saturating_add_signed(wheel)
                    .min(self.tree.len().saturating_sub(1));
            } else if y > area.y && index < self.tree.len() {
                let again = self.focus == Focus::Explorer && index == self.selected;
                self.focus = Focus::Explorer;
                self.selected = index;
                if again {
                    self.toggle_entry()?;
                }
            } else {
                self.focus = Focus::Explorer;
            }
        } else if let Some(area) = inside(hits.editor) {
            self.hover_card = None;
            if self.viewing_binary() {
                if let Some(view) = &mut self.binary {
                    if wheel != 0 {
                        view.scroll_wheel(wheel);
                    } else {
                        view.click_row(usize::from(y - area.y));
                        self.focus = Focus::Editor;
                    }
                }
            } else {
                let doc = &mut self.documents[self.active];
                let state = doc.session.editor.state();
                if wheel != 0 {
                    let count = state.line_count().max(1);
                    let visible = usize::from(area.height).max(1);
                    let max_top = count.saturating_sub(visible);
                    let next_top = doc.viewport.top.saturating_add_signed(wheel).min(max_top);
                    doc.viewport.top = next_top;
                    let pos = state.position()?;
                    let col = pos.scalar_column;
                    let target_line = if pos.line < next_top {
                        Some(next_top)
                    } else if pos.line >= next_top.saturating_add(visible) {
                        Some(next_top.saturating_add(visible.saturating_sub(1)))
                    } else {
                        None
                    };
                    if let Some(line) = target_line {
                        if let Some(lr) = state.line_range(line) {
                            let txt = state.buffer().slice(lr.clone())?;
                            let trimmed = txt.trim_end_matches(['\n', '\r']);
                            let off = trimmed
                                .char_indices()
                                .nth(col)
                                .map_or(lr.start + trimmed.len(), |(i, _)| lr.start + i);
                            doc.session.editor.set_cursor(off)?;
                        }
                    }
                } else {
                    let width = usize::from(area.width);
                    let gutter = layout::gutter_width(state, width, 3, true);
                    let column = usize::from(x - area.x).saturating_sub(gutter);
                    let byte = doc
                        .viewport
                        .byte_at_cell(state, usize::from(y - area.y), column)?;
                    doc.session.editor.set_cursor(byte)?;
                    self.editor_drag_anchor = Some(byte);
                    self.focus = Focus::Editor;
                }
            }
        } else if let Some(area) = inside(hits.assistant) {
            if wheel != 0 {
                self.assistant.scroll(-wheel);
            } else {
                self.assistant_visible = true;
                self.focus = Focus::Assistant;
                self.assistant.mouse_down(
                    usize::from(x - area.x),
                    usize::from(y - area.y),
                    usize::from(area.width),
                    usize::from(area.height),
                );
            }
        } else if let Some(area) = inside(hits.bottom) {
            if self.panel == Panel::Terminal {
                match &mut self.terminal {
                    Some(t) if wheel != 0 => {
                        if !t.alternate_screen() {
                            t.scroll(-wheel);
                        }
                    }
                    _ if wheel == 0 => {
                        self.ensure_terminal()?;
                        self.focus = Focus::Terminal;
                    }
                    _ => {}
                }
            } else if self.panel == Panel::Problems {
                let count = self.all_problems().len();
                let visible = usize::from(area.height).saturating_sub(1).max(1);
                let start = self
                    .problem
                    .saturating_sub(visible.saturating_sub(1))
                    .min(count.saturating_sub(visible));
                if wheel != 0 {
                    self.problem = self
                        .problem
                        .saturating_add_signed(wheel)
                        .min(count.saturating_sub(1));
                } else if y > area.y && count > 0 {
                    let row = start + usize::from(y - area.y - 1);
                    if row < count {
                        let double = self.last_problem_click.is_some_and(|(prev, at)| {
                            prev == row && at.elapsed() < Duration::from_millis(450)
                        });
                        self.problem = row;
                        self.focus = Focus::Panel;
                        self.last_problem_click = Some((row, Instant::now()));
                        if double {
                            self.jump_problem()?;
                        }
                    } else {
                        self.focus = Focus::Panel;
                    }
                } else {
                    self.focus = Focus::Panel;
                }
            } else if wheel != 0 {
                let lines_len = self.panel_lines().len();
                let visible = usize::from(area.height).saturating_sub(1).max(1);
                let max_scroll = lines_len.saturating_sub(visible);
                let delta = if matches!(self.panel, Panel::Help | Panel::Settings | Panel::Tools) {
                    wheel
                } else {
                    -wheel
                };
                self.panel_scroll = self
                    .panel_scroll
                    .saturating_add_signed(delta)
                    .min(max_scroll);
            } else {
                self.focus = Focus::Panel;
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }
    /// `/provider codex-cli` typed in the editor is a Vim search, not an AI
    /// command: say where AI commands go instead of only "not found".
    fn hint_ai_command_typed_in_editor(&mut self) {
        let key = self.panel_key('2');
        let message = &self.documents[self.active].session.message;
        let Some(pattern) = message
            .strip_prefix("Error: literal search not found: ")
            .map(str::to_string)
        else {
            return;
        };
        const AI: [&str; 16] = [
            "provider",
            "providers",
            "status",
            "file",
            "sel",
            "selection",
            "explain",
            "edit",
            "diff",
            "apply",
            "reject",
            "history",
            "cancel",
            "clear",
            "model",
            "auth",
        ];
        if AI.contains(&pattern.split_whitespace().next().unwrap_or("")) {
            self.documents[self.active].session.message = format!(
                "\"/{pattern}\" was a text search here. AI commands go in the AI panel: press {key}, then type /{pattern}"
            );
            self.notification = format!("AI panel: {key}; then type /{pattern} and Enter");
        }
    }
    fn dismiss_popup(&mut self) {
        if let Some(popup) = self.popup.take() {
            if let Some(key) = popup.server {
                if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
                    client.cancel_latest();
                }
            }
        }
    }
    /// Keys a visible completion popup takes: Down/Ctrl+N and Up/Ctrl+P
    /// select, Tab/Enter accept the selected item, Ctrl+E closes the popup
    /// while staying in Insert mode. Esc closes the popup and, as in Vim,
    /// still leaves Insert mode (so `Esc :w` always saves).
    fn popup_key(&mut self, key: KeyEvent) -> Option<Result<(), FrontendError>> {
        if key.code == KeyCode::Esc {
            self.dismiss_popup();
            return None;
        }
        if key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('e' | 'E')) {
            self.dismiss_popup();
            return Some(Ok(()));
        }
        let popup = self.popup.as_mut().filter(|p| !p.is_empty())?;
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        let plain = key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT;
        match key.code {
            KeyCode::Down if plain => popup.next(),
            KeyCode::Char('n') if ctrl => popup.next(),
            KeyCode::Up if plain => popup.previous(),
            KeyCode::Char('p') if ctrl => popup.previous(),
            KeyCode::Tab | KeyCode::Enter
                if key.modifiers.is_empty() && popup.selected.is_some() =>
            {
                return Some(self.accept_completion())
            }
            _ => return None,
        }
        Some(Ok(()))
    }
    /// Replace the typed word (or overlap / LSP range) with the selected candidate;
    /// expands snippet placeholders and positions the cursor at `$0`/`$1`.
    fn accept_completion(&mut self) -> Result<(), FrontendError> {
        let Some(popup) = self.popup.take() else {
            return Ok(());
        };
        if let Some(key) = &popup.server {
            if let Some(LspSlot::Running(client)) = self.lsp.get_mut(key) {
                client.cancel_latest();
            }
        }
        let Some(candidate) = popup.chosen().cloned() else {
            return Ok(());
        };
        let editor = &mut self.documents[popup.doc].session.editor;
        let state = editor.state();
        let cursor = state.cursor();
        let line = state
            .line_range(state.position()?.line)
            .unwrap_or(cursor..cursor);
        let range = if let Some(r) = candidate
            .range
            .as_ref()
            .filter(|r| line.start <= r.start && r.start <= cursor && r.end <= line.end)
        {
            r.start..r.end.max(cursor)
        } else {
            let before = state.buffer().slice(line.start..cursor).unwrap_or_default();
            let word_start_rel = popup.start.saturating_sub(line.start).min(before.len());
            let repl_rel =
                completion::replacement_start(&before, before.len(), word_start_rel, &candidate);
            (line.start + repl_rel).min(cursor)..cursor
        };
        let (text, cursor_offset) = if candidate.is_snippet {
            completion::expand_snippet(&candidate.insert)
        } else {
            let len = candidate.insert.len();
            (candidate.insert.clone(), len)
        };
        let start = range.start;
        if candidate.is_snippet {
            editor.replace_keep_group(range, &text, start + cursor_offset)?;
        } else {
            editor.replace(range, &text)?;
        }
        self.after_editor_input();
        Ok(())
    }
    /// After an Insert-mode key: identifier characters open or update the
    /// popup (from `completion.min_chars` characters), the server's trigger
    /// characters (`.`, `::`, `->`) ask it for members, other keys close it.
    fn after_completion_key(&mut self, key: KeyEvent) -> Result<(), FrontendError> {
        if self.editor().input().mode() != Mode::Insert {
            self.popup = None;
            return Ok(());
        }
        let auto = self.config.completion.auto;
        let typed = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Char(ch) if typed && completion::is_word_char(ch) => {
                if auto || self.popup.is_some() {
                    self.suggest(false, None)?;
                }
            }
            KeyCode::Char(ch) if typed && auto && matches!(ch, '(' | ',') => {
                self.popup = None;
                self.request_signature_help();
            }
            KeyCode::Char(ch) if typed && auto && self.is_trigger(ch) => {
                self.dismiss_popup();
                self.suggest(false, Some(ch))?;
            }
            KeyCode::Backspace if self.popup.is_some() => self.suggest(false, None)?,
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End | KeyCode::Char(_) => {
                self.dismiss_popup();
                if matches!(key.code, KeyCode::Char(')')) {
                    self.signature_hint = None;
                }
            }
            _ => self.validate_popup(),
        }
        Ok(())
    }
    /// Whether `ch` asks the document's language server for members.
    fn is_trigger(&self, ch: char) -> bool {
        let state = self.editor().state();
        let Some(language) = lsp_language(state.path()) else {
            return false;
        };
        let Some(server) = lsp::server_for(language, &self.config.completion) else {
            return false;
        };
        match self.lsp.get(&server_key(&server)) {
            Some(LspSlot::Running(client)) if client.is_ready() => {
                client.trigger_characters().iter().any(|t| t.ends_with(ch))
            }
            Some(_) => false,
            None => match language {
                "fortran" => ch == '%',
                "r" => matches!(ch, '$' | '@' | ':'),
                _ => matches!(ch, '.' | ':' | '>'),
            },
        }
    }
    /// Close the popup when its document, focus, mode or word changed.
    fn validate_popup(&mut self) {
        let Some(popup) = &self.popup else { return };
        let doc = &self.documents[self.active];
        let valid = popup.doc == self.active
            && self.focus == Focus::Editor
            && self.dialog.is_none()
            && doc.editor().input().mode() == Mode::Insert
            && completion::word_before_cursor(doc.editor().state())
                .is_ok_and(|w| w.start == popup.start);
        if !valid {
            self.dismiss_popup();
        }
    }
    /// Open or update completion at the cursor. `manual` (Ctrl+Space) also
    /// works below `min_chars` and preselects the first item; `trigger` is
    /// a member-access character just typed.
    fn suggest(&mut self, manual: bool, trigger: Option<char>) -> Result<(), FrontendError> {
        let doc = self.active;
        let editor = self.documents[doc].editor();
        if editor.input().mode() != Mode::Insert {
            self.popup = None;
            if manual {
                self.notification = "Completion works in Insert mode (press i first)".into();
            }
            return Ok(());
        }
        let state = editor.state();
        let word = completion::word_before_cursor(state)?;
        let query = state.buffer().slice(word.clone())?;
        let same = self
            .popup
            .as_ref()
            .is_some_and(|p| p.doc == doc && p.start == word.start);
        let enough = query.chars().count() >= self.config.completion.min_chars;
        if !manual && trigger.is_none() && (query.is_empty() || (!enough && !same)) {
            self.popup = None;
            return Ok(());
        }
        let mut ask = manual;
        if same {
            let popup = self.popup.as_mut().expect("open popup");
            if manual {
                popup.manual = true;
            }
            popup.refilter(&query);
            if manual && popup.selected.is_none() && !popup.is_empty() {
                popup.selected = Some(0);
            }
            ask |= popup.semantic && popup.incomplete && popup.request.is_none();
        } else {
            // Member completion has no word yet: only the server can answer.
            let (items, source) = if trigger.is_some() {
                (Vec::new(), "words")
            } else if let Some(dialect) = self.asm_dialect() {
                let words = completion::document_words(state)
                    .iter()
                    .map(|w| Candidate::word(w))
                    .collect();
                (asm_candidates(dialect, self.asm_labels(), words), "asm")
            } else {
                self.local_candidates(doc)
            };
            self.popup = Some(Popup::new(doc, word.start, items, source, &query, manual));
            ask = true;
        }
        if ask {
            self.request_completion(trigger);
        }
        let popup = self.popup.as_ref().expect("open popup");
        if popup.is_empty() && popup.request.is_none() && !self.server_starting(popup) {
            self.popup = None;
            if manual {
                self.notification = "No suggestions".into();
            }
        }
        Ok(())
    }
    /// Collect local completion candidates: current document words (`sort="0"`),
    /// symbols from other open tabs & sibling project files (`sort="1"`), and
    /// language keywords/types/builtins (`sort="2"`).
    fn local_candidates(&self, doc: usize) -> (Vec<Candidate>, &'static str) {
        let state = self.documents[doc].editor().state();
        let active_path = state.path().map(Path::to_path_buf);
        let first_line = state
            .line_range(0)
            .and_then(|r| state.buffer().slice(r.start..r.end.min(r.start + 128)).ok())
            .unwrap_or_default();
        let syntax_lang =
            embedide_editor::syntax::Language::detect(active_path.as_deref(), &first_line);
        let current_words: Vec<Candidate> = completion::document_words(state)
            .into_iter()
            .map(|w| Candidate {
                sort: "0".into(),
                ..Candidate::word(&w)
            })
            .collect();
        let mut extra: Vec<Candidate> = Vec::new();
        let mut scanned_paths: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::new();
        if let Some(p) = &active_path {
            scanned_paths.insert(p.clone());
        }
        // 0. Indexed project symbols (fast lexical index across the workspace).
        for (rel, sym) in self.project_index.find_symbols("", 300) {
            let short_file = Path::new(&rel)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&rel);
            extra.push(Candidate {
                detail: format!("{short_file}:{}", sym.line),
                sort: "0".into(),
                ..Candidate::simple(
                    &sym.name,
                    &sym.kind,
                    "",
                    completion::CandidateSource::Project,
                )
            });
        }
        // 1. Other open buffers in the workspace.
        for (idx, other) in self.documents.iter().enumerate() {
            if idx == doc {
                continue;
            }
            let other_state = other.editor().state();
            if let Some(p) = other_state.path() {
                scanned_paths.insert(p.to_path_buf());
            }
            let label_file = other_state
                .path()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                .unwrap_or("open");
            let buf = other_state.buffer();
            let mut end = buf.byte_len().min(64 * 1024);
            while end > 0 && buf.char_at(end).is_err() {
                end -= 1;
            }
            if let Ok(text) = buf.slice(0..end) {
                for w in completion::words_in_text(&text, 400) {
                    extra.push(Candidate {
                        sort: "1".into(),
                        ..Candidate::simple(
                            &w,
                            "workspace",
                            label_file,
                            completion::CandidateSource::Project,
                        )
                    });
                }
            }
        }
        // 2. Bounded scan of sibling project files for the same language family
        // (skip for Plain text so prose notes stay scoped to the current buffer).
        if syntax_lang != embedide_editor::syntax::Language::Plain {
            let mut file_budget = 24usize;
            for row in &self.tree {
                let entry = &row.entry;
                if file_budget == 0 || entry.directory {
                    continue;
                }
                if scanned_paths.contains(&entry.path) {
                    continue;
                }
                let entry_lang = embedide_editor::syntax::Language::detect(Some(&entry.path), "");
                let same_family = entry_lang == syntax_lang
                    || matches!(
                        (syntax_lang, entry_lang),
                        (
                            embedide_editor::syntax::Language::C,
                            embedide_editor::syntax::Language::Cpp
                        ) | (
                            embedide_editor::syntax::Language::Cpp,
                            embedide_editor::syntax::Language::C
                        )
                    );
                if !same_family {
                    continue;
                }
                let Ok(meta) = fs::metadata(&entry.path) else {
                    continue;
                };
                if meta.len() > 64 * 1024 {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&entry.path) else {
                    continue;
                };
                file_budget -= 1;
                scanned_paths.insert(entry.path.clone());
                let detail = entry
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                for w in completion::words_in_text(&text, 250) {
                    extra.push(Candidate {
                        sort: "1".into(),
                        ..Candidate::simple(
                            &w,
                            "workspace",
                            &detail,
                            completion::CandidateSource::Project,
                        )
                    });
                }
            }
        }
        // 3. Language keywords, types and builtins.
        let lang_items = completion::language_candidates(syntax_lang);
        let has_extra = !extra.is_empty() || !lang_items.is_empty();
        extra.extend(lang_items);
        let merged = completion::merge_candidates(current_words, extra);
        let source = if has_extra { "project" } else { "words" };
        (merged, source)
    }
    /// The popup's language server is still initializing (it is asked as
    /// soon as it is ready).
    fn server_starting(&self, popup: &Popup) -> bool {
        popup.server.as_ref().is_some_and(|key| {
            matches!(self.lsp.get(key), Some(LspSlot::Running(c)) if !c.is_ready() && !c.is_stopped())
        })
    }
    /// Ensure the active file's LSP server is started non-blockingly so diagnostics,
    /// definition, hover, references, and rename are ready without waiting for completion.
    fn ensure_lsp_for_active(&mut self, notify_missing: bool) -> Option<String> {
        if !self.config.completion.lsp {
            return None;
        }
        let state = self.documents[self.active].session.editor.state();
        let (Some(path), Some(language)) = (state.path(), lsp_language(state.path())) else {
            return None;
        };
        let server = lsp::server_for(language, &self.config.completion)?;
        let key = server_key(&server);
        if !self.lsp.contains_key(&key) {
            match lsp::Client::start(language, &server, &self.root) {
                Ok(client) => {
                    self.notification = format!(
                        "Starting {} for {language}; local completion/diagnostics until ready",
                        client.name()
                    );
                    self.lsp
                        .insert(key.clone(), LspSlot::Running(Box::new(client)));
                }
                Err(e) => {
                    if notify_missing {
                        self.notification = format!("{e}; using local fallback");
                    }
                    self.lsp.insert(key.clone(), LspSlot::Failed);
                    return None;
                }
            }
        }
        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
            let _ = client.sync_document(path, language, state);
            return Some(key);
        }
        None
    }
    fn request_signature_help(&mut self) {
        let Some(key) = self.ensure_lsp_for_active(false) else {
            return;
        };
        let state = self.documents[self.active].session.editor.state();
        let (Some(path), Some(language)) = (state.path(), lsp_language(state.path())) else {
            return;
        };
        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
            if let Some(id) = client.signature_help(path, language, state) {
                self.lsp_nav_requests.insert(id, LspNavKind::SignatureHelp);
            }
        }
    }
    fn request_lsp_nav(&mut self, kind: LspNavKind) {
        let state = self.documents[self.active].session.editor.state();
        let cursor_word = word_under_cursor(state).unwrap_or_default();
        if let Some(key) = self.ensure_lsp_for_active(false) {
            let state = self.documents[self.active].session.editor.state();
            if let (Some(path), Some(language)) = (
                state.path().map(Path::to_path_buf),
                lsp_language(state.path()),
            ) {
                let cursor = state.cursor();
                if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
                    if client.is_ready() {
                        let req = match kind {
                            LspNavKind::Definition => {
                                self.jump_stack.push((path.clone(), cursor));
                                client.definition(&path, language, state)
                            }
                            LspNavKind::Hover => client.hover(&path, language, state),
                            LspNavKind::References => {
                                client.references(&path, language, state, true)
                            }
                            _ => None,
                        };
                        if let Some(id) = req {
                            self.lsp_nav_requests.insert(id, kind);
                            return;
                        }
                    }
                }
            }
        }
        // Offline / no-LSP fallback using the incremental ProjectIndex.
        if cursor_word.is_empty() {
            self.notification = "No symbol under cursor".into();
            return;
        }
        let _ = self.project_index.update(&self.root);
        let hits = self.project_index.find_symbols(&cursor_word, 20);
        let exact: Vec<_> = hits
            .into_iter()
            .filter(|(_, s)| s.name == cursor_word)
            .collect();
        match kind {
            LspNavKind::Definition => {
                if let Some((rel, sym)) = exact.first() {
                    if let Some(cur) = self.editor().state().path().map(Path::to_path_buf) {
                        self.jump_stack.push((cur, self.editor().state().cursor()));
                    }
                    let target = self.root.join(rel);
                    if self.open_file(&target).is_ok() {
                        let _ = self.goto_line(sym.line);
                        self.notification =
                            format!("{} → {rel}:{} (project index)", sym.name, sym.line);
                    }
                } else {
                    self.notification =
                        format!("Definition for {cursor_word:?} not found (no LSP)");
                }
            }
            LspNavKind::Hover => {
                if let Some((rel, sym)) = exact.first() {
                    let pos = self.documents[self.active]
                        .frame()
                        .ok()
                        .and_then(|f| f.cursor)
                        .unwrap_or((0, 0));
                    self.hover_card = Some(HoverCard {
                        text: format!(
                            "{} {} ({rel}:{}, project index)",
                            sym.kind, sym.name, sym.line
                        ),
                        anchor: pos,
                        doc: self.active,
                        cursor: self.editor().state().cursor(),
                    });
                } else {
                    self.notification = format!("No hover info for {cursor_word:?}");
                }
            }
            LspNavKind::References => {
                let mut results = Vec::new();
                for (rel, sym) in exact {
                    results.push(Diagnostic {
                        severity: "match".into(),
                        message: format!("{} {}", sym.kind, sym.name),
                        file: Some(self.root.join(rel)),
                        line: sym.line,
                        column: 1,
                        code: None,
                        source: "index".into(),
                    });
                }
                if results.is_empty() {
                    self.notification = format!("No indexed references for {cursor_word:?}");
                } else {
                    self.search_results = results;
                    self.problem = 0;
                    self.show_panel(Panel::Problems);
                }
            }
            _ => {}
        }
    }
    fn request_lsp_rename(&mut self, new_name: &str) {
        let Some(key) = self.ensure_lsp_for_active(true) else {
            self.notification = "Rename requires an active language server".into();
            return;
        };
        let state = self.documents[self.active].session.editor.state();
        let (Some(path), Some(language)) = (state.path(), lsp_language(state.path())) else {
            return;
        };
        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
            if let Some(id) = client.rename(path, language, state, new_name) {
                self.lsp_nav_requests.insert(id, LspNavKind::Rename);
                self.notification = format!("Renaming symbol to {new_name}...");
            } else {
                self.notification = "Language server is not ready yet".into();
            }
        }
    }
    fn apply_workspace_edit(&mut self, edit: lsp::WorkspaceEdit) -> Result<usize, FrontendError> {
        let mut applied_edits = 0usize;
        for (raw_path, mut edits) in edit.changes {
            let path = raw_path.canonicalize().unwrap_or(raw_path);
            if !path.starts_with(&self.root) {
                return Err(service_error(format!(
                    "Refused rename outside workspace: {}",
                    path.display()
                )));
            }
            // Sort bottom-to-top so earlier byte offsets stay valid while applying.
            edits.sort_by_key(|a| std::cmp::Reverse(a.range.0));
            if let Some(idx) = self
                .documents
                .iter()
                .position(|d| d.editor().state().path() == Some(path.as_path()))
            {
                let utf8 = self
                    .lsp
                    .values()
                    .any(|s| matches!(s, LspSlot::Running(c) if c.utf8()));
                let editor = &mut self.documents[idx].session.editor;
                editor.begin_group();
                for te in &edits {
                    let st = editor.state();
                    if let (Some(start), Some(end)) = (
                        lsp::offset(st, te.range.0 .0, te.range.0 .1, utf8),
                        lsp::offset(st, te.range.1 .0, te.range.1 .1, utf8),
                    ) {
                        let lo = start.min(end);
                        let hi = start.max(end);
                        let _ = editor.replace(lo..hi, &te.new_text);
                        applied_edits += 1;
                    }
                }
                editor.finish_group();
            } else {
                let mut ed = crate::open(&path)?;
                let utf8 = self
                    .lsp
                    .values()
                    .any(|s| matches!(s, LspSlot::Running(c) if c.utf8()));
                for te in &edits {
                    let st = ed.state();
                    if let (Some(start), Some(end)) = (
                        lsp::offset(st, te.range.0 .0, te.range.0 .1, utf8),
                        lsp::offset(st, te.range.1 .0, te.range.1 .1, utf8),
                    ) {
                        let lo = start.min(end);
                        let hi = start.max(end);
                        let _ = ed.replace(lo..hi, &te.new_text);
                        applied_edits += 1;
                    }
                }
                ed.save()?;
            }
        }
        Ok(applied_edits)
    }
    /// Ask the document's language server (starting it on first use).
    fn request_completion(&mut self, trigger: Option<char>) {
        let Some(popup) = self.popup.as_mut() else {
            return;
        };
        let state = self.documents[popup.doc].session.editor.state();
        let (Some(path), Some(language)) = (state.path(), lsp_language(state.path())) else {
            return;
        };
        let Some(server) = lsp::server_for(language, &self.config.completion) else {
            return;
        };
        let key = server_key(&server);
        if !self.lsp.contains_key(&key) {
            match lsp::Client::start(language, &server, &self.root) {
                Ok(client) => {
                    self.notification = format!(
                        "Starting {} for {language} completion; words from this file until it is ready",
                        client.name()
                    );
                    self.lsp
                        .insert(key.clone(), LspSlot::Running(Box::new(client)));
                }
                Err(e) => {
                    self.notification = format!("{e}; completion uses words from this file");
                    self.lsp.insert(key.clone(), LspSlot::Failed);
                    return;
                }
            }
        }
        popup.server = Some(key.clone());
        popup.doc_rev = state.buffer().revision();
        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
            popup.request = client.complete(path, language, state, trigger);
        }
    }
    /// Notify a running language server that the active document was saved so it refreshes
    /// live diagnostics without waiting for a completion request.
    fn notify_lsp_saved(&mut self) {
        let state = self.documents[self.active].session.editor.state();
        let (Some(path), Some(language)) = (state.path(), lsp_language(state.path())) else {
            return;
        };
        let Some(server) = lsp::server_for(language, &self.config.completion) else {
            return;
        };
        let key = server_key(&server);
        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
            client.notify_saved(path, language, state);
        }
    }
    /// Language-server events: readiness, answers, crashes. Never blocks.
    fn poll_lsp(&mut self) -> bool {
        let mut events = Vec::new();
        for (key, slot) in &mut self.lsp {
            if let LspSlot::Running(client) = slot {
                for event in client.poll() {
                    events.push((key.clone(), client.name().to_string(), client.utf8(), event));
                }
            }
        }
        let mut changed = false;
        for (key, name, utf8, event) in events {
            let ours = self
                .popup
                .as_ref()
                .is_some_and(|p| p.server.as_deref() == Some(&key));
            match event {
                lsp::Event::Ready => {
                    if self.notification.starts_with(&format!("Starting {name} ")) {
                        // The status bar dot already says the server is up.
                        self.notification.clear();
                        changed = true;
                    }
                    // Immediately sync the active document so live diagnostics arrive before completion.
                    let state = self.documents[self.active].session.editor.state();
                    if let (Some(path), Some(lang)) = (state.path(), lsp_language(state.path())) {
                        if let Some(LspSlot::Running(client)) = self.lsp.get_mut(&key) {
                            let _ = client.sync_document(path, lang, state);
                        }
                    }
                    if ours && self.popup.as_ref().is_some_and(|p| p.request.is_none()) {
                        self.request_completion(None);
                        changed = true;
                    }
                }
                lsp::Event::Indexed => {
                    if ours
                        && self
                            .popup
                            .as_ref()
                            .is_some_and(|p| !p.semantic && p.request.is_none())
                    {
                        self.request_completion(None);
                        changed = true;
                    }
                }
                lsp::Event::Diagnostics { path, items } => {
                    let key = path.canonicalize().unwrap_or(path);
                    self.live_diagnostics.remove(&key);
                    if items.is_empty() {
                        self.lsp_diagnostics.remove(&key);
                    } else {
                        self.lsp_diagnostics.insert(key, items);
                    }
                    changed = true;
                }
                lsp::Event::Completion {
                    request,
                    items,
                    incomplete,
                } => {
                    let Some(popup) = self.popup.as_mut() else {
                        continue;
                    };
                    let doc_rev = self.documents[popup.doc]
                        .session
                        .editor
                        .state()
                        .buffer()
                        .revision();
                    if !ours || popup.request != Some(request) {
                        continue; // superseded, or for a closed popup
                    }
                    popup.request = None;
                    if popup.doc_rev != doc_rev {
                        // The user typed on while the server was answering: ask
                        // again for the current text instead of waiting forever.
                        self.request_completion(None);
                        changed = true;
                        continue;
                    }
                    let state = self.documents[popup.doc].session.editor.state();
                    let mut candidates: Vec<Candidate> = items
                        .into_iter()
                        .map(|item| Candidate {
                            range: item.range.and_then(|((sl, sc), (el, ec))| {
                                Some(
                                    lsp::offset(state, sl, sc, utf8)?
                                        ..lsp::offset(state, el, ec, utf8)?,
                                )
                            }),
                            label: item.label,
                            insert: if item.is_snippet {
                                item.raw_insert
                            } else {
                                item.insert
                            },
                            kind: item.kind,
                            signature: (!item.detail.is_empty()).then(|| item.detail.clone()),
                            detail: item.detail,
                            documentation: (!item.documentation.is_empty())
                                .then_some(item.documentation),
                            filter: item.filter,
                            sort: item.sort,
                            source: completion::CandidateSource::Lsp,
                            is_snippet: item.is_snippet,
                            preselect: item.preselect,
                        })
                        .collect();
                    if !candidates.is_empty() {
                        // Keep language snippets accessible alongside LSP results.
                        let lang = embedide_editor::syntax::Language::detect(state.path(), "");
                        let snippets: Vec<Candidate> = completion::language_candidates(lang)
                            .into_iter()
                            .filter(|c| c.is_snippet)
                            .collect();
                        candidates = completion::merge_candidates(candidates, snippets);
                        popup.replace(candidates, &name, true);
                        popup.incomplete = incomplete;
                    }
                    if popup.is_empty() {
                        self.popup = None;
                    }
                    changed = true;
                }
                lsp::Event::Definition { request, locations } => {
                    self.lsp_nav_requests.remove(&request);
                    if let Some(first) = locations.first() {
                        if locations.len() == 1 {
                            if self.open_file(&first.path).is_ok() {
                                let state = self.editor().state();
                                if let Some(off) =
                                    lsp::offset(state, first.range.0 .0, first.range.0 .1, utf8)
                                {
                                    let _ =
                                        self.documents[self.active].session.editor.set_cursor(off);
                                }
                                self.notification = format!(
                                    "Definition: {}:{}",
                                    first.path.display(),
                                    first.range.0 .0 + 1
                                );
                            }
                        } else {
                            self.search_results = locations
                                .into_iter()
                                .map(|loc| Diagnostic {
                                    severity: "match".into(),
                                    message: format!("definition ({name})"),
                                    file: Some(loc.path),
                                    line: loc.range.0 .0 as usize + 1,
                                    column: loc.range.0 .1 as usize + 1,
                                    code: None,
                                    source: name.clone(),
                                })
                                .collect();
                            self.problem = 0;
                            self.show_panel(Panel::Problems);
                        }
                    } else {
                        self.notification = "No definition found".into();
                    }
                    changed = true;
                }
                lsp::Event::Hover { request, contents } => {
                    self.lsp_nav_requests.remove(&request);
                    if !contents.trim().is_empty() {
                        let anchor = self.documents[self.active]
                            .frame()
                            .ok()
                            .and_then(|f| f.cursor)
                            .unwrap_or((0, 0));
                        self.hover_card = Some(HoverCard {
                            text: contents,
                            anchor,
                            doc: self.active,
                            cursor: self.editor().state().cursor(),
                        });
                    } else {
                        self.notification = "No hover information".into();
                    }
                    changed = true;
                }
                lsp::Event::References { request, locations } => {
                    self.lsp_nav_requests.remove(&request);
                    if locations.is_empty() {
                        self.notification = "No references found".into();
                    } else {
                        self.search_results = locations
                            .into_iter()
                            .map(|loc| Diagnostic {
                                severity: "match".into(),
                                message: format!("reference ({name})"),
                                file: Some(loc.path),
                                line: loc.range.0 .0 as usize + 1,
                                column: loc.range.0 .1 as usize + 1,
                                code: None,
                                source: name.clone(),
                            })
                            .collect();
                        self.problem = 0;
                        self.show_panel(Panel::Problems);
                    }
                    changed = true;
                }
                lsp::Event::Rename {
                    request,
                    edit,
                    error,
                } => {
                    self.lsp_nav_requests.remove(&request);
                    if let Some(err) = error {
                        self.notification = format!("Error: rename rejected: {err}");
                    } else if let Some(edit) = edit {
                        match self.apply_workspace_edit(edit) {
                            Ok(n) => self.notification = format!("Renamed ({n} edit(s))"),
                            Err(e) => self.notification = format!("Error: {e}"),
                        }
                    } else {
                        self.notification = "Rename produced no edits".into();
                    }
                    changed = true;
                }
                lsp::Event::SignatureHelp {
                    request,
                    signatures,
                    active_signature,
                } => {
                    self.lsp_nav_requests.remove(&request);
                    self.signature_hint = signatures
                        .get(active_signature)
                        .or_else(|| signatures.first())
                        .map(|s| s.label.clone());
                    changed = true;
                }
                lsp::Event::Stopped(reason) => {
                    self.notification = format!(
                        "{reason}; completion uses words from this file (:lsp_restart retries)"
                    );
                    self.lsp.insert(key.clone(), LspSlot::Failed);
                    if let Some(popup) = self.popup.as_mut().filter(|_| ours) {
                        popup.request = None;
                        if popup.is_empty() {
                            self.popup = None;
                        }
                    }
                    changed = true;
                }
            }
        }
        changed
    }
    /// How the focus chord for panel `digit` is typed in this terminal.
    fn panel_key(&self, digit: char) -> String {
        format!("Alt+{digit}")
    }
    /// Route terminal input with dialogs before global keys, then focused content.
    /// Returns false when an event was ignored (no redraw needed).
    pub fn handle(&mut self, event: Event) -> bool {
        match self.handle_inner(event) {
            Ok(changed) => changed,
            Err(error) => {
                self.notification = format!("Error: {error}");
                true
            }
        }
    }
    fn handle_inner(&mut self, event: Event) -> Result<bool, FrontendError> {
        match event {
            Event::Resize(width, height) => {
                self.size = (width, height);
                if let Some(t) = &mut self.terminal {
                    let panel_h = (usize::from(height.min(256)).saturating_sub(2) / 2)
                        .clamp(6, 24)
                        .saturating_sub(1)
                        .max(1);
                    let w = usize::from(width.min(1024)).saturating_sub(1).max(1);
                    let _ = t.rows(w, panel_h);
                }
            }
            Event::Key(key) => {
                if let Some(result) = self.panel_chord(key) {
                    return result.map(|()| true);
                }
                if key.kind == KeyEventKind::Release {
                    return Ok(false);
                }
                self.hover_card = None;
                // The shell panel gets the key as the terminal sent it; everything else sees Ctrl+H as Backspace.
                let raw = key;
                let key = normalize_key(key);
                if self.dialog.is_some() {
                    return self.handle_dialog(key).map(|()| true);
                }
                if self.focus == Focus::Editor && self.popup.is_some() {
                    if let Some(result) = self.popup_key(key) {
                        return result.map(|()| true);
                    }
                }
                let shortcut = self.shortcut(key);
                if self.focus == Focus::Terminal
                    && !shortcut.as_deref().is_some_and(|id| {
                        id == "focus" || id.starts_with("focus_") || id.starts_with("hide_")
                    })
                {
                    // The shell owns the keyboard: Ctrl+C, Ctrl+D, Tab, Esc, F-keys.
                    if let Some(t) = &mut self.terminal {
                        if !t.alternate_screen() && scrollback_key(t, raw) {
                            return Ok(true);
                        }
                    }
                    match &mut self.terminal {
                        Some(t) if t.exited().is_none() => {
                            // Typing returns to the live screen, like a terminal emulator.
                            t.scroll_to_live();
                            t.key(raw);
                        }
                        _ => {
                            if matches!(key.code, KeyCode::Enter) {
                                self.terminal = None;
                                self.ensure_terminal()?;
                            } else if key.code == KeyCode::Esc {
                                self.focus = Focus::Editor;
                            }
                        }
                    }
                    return Ok(true);
                }
                if let Some(id) = shortcut {
                    match id.as_str() {
                        "palette" => {
                            self.dialog = Some(Dialog::Palette {
                                query: String::new(),
                                selected: 0,
                            })
                        }
                        "save" => {
                            self.documents[self.active].session.editor.save()?;
                            self.auto_save_due = None;
                            self.auto_save_blocked = false;
                            self.notify_lsp_saved();
                            self.schedule_live_check(true);
                            let _ = self.refresh();
                            self.notification = "Saved".into();
                        }
                        "focus" => {
                            let mut ring = Vec::with_capacity(4);
                            ring.push(Focus::Editor);
                            if self.explorer_visible {
                                ring.push(Focus::Explorer);
                            }
                            if self.panel_visible {
                                ring.push(if self.panel == Panel::Terminal {
                                    Focus::Terminal
                                } else {
                                    Focus::Panel
                                });
                            }
                            if self.assistant_visible {
                                ring.push(Focus::Assistant);
                            }
                            let idx = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
                            self.focus = ring[(idx + 1) % ring.len()];
                        }
                        "panel" => {
                            // The first press opens the collapsed drawer.
                            if self.panel_visible
                                && (self.drawer_open
                                    || matches!(self.focus, Focus::Panel | Focus::Terminal))
                            {
                                self.panel = self.panel.next();
                            }
                            self.open_drawer();
                            if self.panel == Panel::Terminal {
                                self.ensure_terminal()?;
                                self.focus = Focus::Terminal;
                            } else {
                                self.focus = Focus::Panel;
                            }
                            self.panel_scroll = 0;
                        }
                        _ => self.command(&id)?,
                    }
                    return Ok(true);
                }
                match self.focus {
                    Focus::Terminal => {}
                    Focus::Assistant => match key.code {
                        KeyCode::Esc => self.focus = Focus::Editor,
                        KeyCode::Enter => match self.assistant.input.trim() {
                            "/apply" => {
                                self.assistant.clear_input();
                                self.apply_proposal()?;
                            }
                            "/reject" => {
                                self.assistant.clear_input();
                                self.assistant.take_proposal_if(false);
                            }
                            _ => {
                                let ctx = self.editor_context();
                                self.assistant.submit(&ctx);
                            }
                        },
                        KeyCode::PageUp => self.assistant.scroll(10),
                        KeyCode::PageDown => self.assistant.scroll(-10),
                        // One key answers an agent approval: y allow, a allow similar, n deny
                        KeyCode::Char(ch @ ('y' | 'a' | 'n'))
                            if self.assistant.approval_pending()
                                && self.assistant.input.is_empty()
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            self.assistant.answer(match ch {
                                'y' => embedide_ai::agent::Decision::Allow,
                                'a' => embedide_ai::agent::Decision::AllowSimilar,
                                _ => embedide_ai::agent::Decision::Deny(String::new()),
                            });
                        }
                        // Arrows, Home/End, Delete, words, history, typing
                        _ => {
                            self.assistant.edit_key(key);
                        }
                    },
                    Focus::Editor if self.viewing_binary() => {
                        if let Some(result) = self.binary_key(key) {
                            return result.map(|()| true);
                        }
                    }
                    Focus::Editor => {
                        let doc = &self.documents[self.active];
                        let cursor = doc.editor().state().cursor();
                        let path = doc.editor().state().path().map(Path::to_path_buf);
                        let pending = self
                            .assistant
                            .suggestion
                            .as_ref()
                            .is_some_and(|s| s.offset == cursor && s.path == path);
                        if pending && key.code == KeyCode::Tab && key.modifiers.is_empty() {
                            let text = self.assistant.suggestion.take().expect("suggestion").text;
                            let editor = &mut self.documents[self.active].session.editor;
                            editor.replace(cursor..cursor, &text)?;
                            editor.set_cursor(cursor + text.len())?;
                            self.notification = "Suggestion inserted; u undoes".into();
                            self.edit_mark = (
                                self.active,
                                self.editor().state().buffer().revision(),
                                cursor + text.len(),
                            );
                            return Ok(true);
                        }
                        if pending && key.code == KeyCode::Esc {
                            self.assistant.dismiss();
                            self.notification = "Suggestion rejected".into();
                        } else if key.code == KeyCode::Esc
                            && self.assistant.inline_status().is_some()
                        {
                            self.assistant.dismiss();
                            self.notification = "AI suggestion cancelled".into();
                        }
                        self.documents[self.active].handle(Event::Key(key));
                        if self.documents[self.active].take_saved() {
                            self.auto_save_due = None;
                            self.auto_save_blocked = false;
                            self.notify_lsp_saved();
                            self.schedule_live_check(true);
                            let _ = self.refresh();
                        }
                        if let Some(command) = self.documents[self.active].take_host_command() {
                            self.host_command(&command)?;
                        }
                        self.after_editor_input();
                        self.after_completion_key(key)?;
                        self.hint_ai_command_typed_in_editor();
                        if let Some(action) = self.documents[self.active].take_ide_action() {
                            self.command(match action {
                                IdeAction::ProjectExplorer => "explorer",
                                IdeAction::Build => "build",
                                IdeAction::Debug => "debug",
                                IdeAction::Terminal => "focus_terminal",
                                IdeAction::SerialMonitor => "serial",
                                IdeAction::FindFile => "find",
                                IdeAction::FocusExplorer => "focus_explorer",
                                IdeAction::FocusAssistant => "focus_assistant",
                                IdeAction::HideExplorer => "hide_explorer",
                                IdeAction::HideAssistant => "hide_assistant",
                                IdeAction::HideTerminal => "hide_terminal",
                                IdeAction::GotoDefinition => "goto_definition",
                                IdeAction::References => "references",
                                IdeAction::Hover => "hover",
                                IdeAction::JumpBack => "jump_back",
                            })?;
                        }
                        if self.editor().state().is_closed() {
                            // `:q!` discards the current document only; unsaved work
                            // anywhere else still needs a confirmation.
                            let other_modified =
                                self.documents.iter().enumerate().any(|(i, d)| {
                                    i != self.active && d.editor().state().is_modified()
                                }) || self.binary.as_ref().is_some_and(|b| b.file.is_modified());
                            if other_modified {
                                self.documents[self.active].session.editor.clear_closed();
                                self.dialog = Some(Dialog::Confirm {
                                    text: "Discard ALL unsaved documents and quit? y confirms; Esc cancels.".into(),
                                    action: Confirm::Quit,
                                });
                            } else {
                                self.closed = true;
                            }
                        }
                    }
                    Focus::Explorer => match key.code {
                        KeyCode::Down | KeyCode::Char('j') => {
                            self.selected =
                                (self.selected + 1).min(self.tree.len().saturating_sub(1))
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            self.selected = self.selected.saturating_sub(1)
                        }
                        KeyCode::Enter | KeyCode::Right => self.toggle_entry()?,
                        KeyCode::Left => {
                            if self.tree.get(self.selected).is_some_and(|r| r.expanded) {
                                self.toggle_entry()?;
                            } else if let Some(row) = self.tree.get(self.selected) {
                                if let Some(i) = self.tree[..self.selected]
                                    .iter()
                                    .rposition(|r| r.depth < row.depth)
                                {
                                    self.selected = i;
                                }
                            }
                        }
                        KeyCode::Char('r') => self.command("refresh")?,
                        KeyCode::Char('n') => self.command("new_file")?,
                        KeyCode::Char('N') => self.command("new_directory")?,
                        KeyCode::Char('R') => self.command("rename")?,
                        KeyCode::Char('d') => self.command("delete")?,
                        KeyCode::Char('.') => self.command("toggle_hidden")?,
                        // Only a plain Delete deletes: a mistimed Ctrl+Alt+<digit>+Delete
                        // hide chord must never open the delete prompt.
                        KeyCode::Delete if key.modifiers.is_empty() => self.command("delete")?,
                        KeyCode::Char('/') => self.command("find")?,
                        KeyCode::Esc => self.focus = Focus::Editor,
                        _ => {}
                    },
                    Focus::Panel => match key.code {
                        KeyCode::Esc => {
                            self.focus = Focus::Editor;
                            if self.drawer_idle() {
                                self.drawer_open = false;
                            }
                        }
                        KeyCode::Tab => {
                            self.panel = self.panel.next();
                            self.panel_scroll = 0;
                        }
                        KeyCode::Up | KeyCode::Char('k') if self.panel == Panel::Problems => {
                            self.problem = self.problem.saturating_sub(1)
                        }
                        KeyCode::Down | KeyCode::Char('j') if self.panel == Panel::Problems => {
                            let count = self.all_problems().len();
                            self.problem = (self.problem + 1).min(count.saturating_sub(1))
                        }
                        KeyCode::Enter if self.panel == Panel::Problems => self.jump_problem()?,
                        KeyCode::Up | KeyCode::Char('k') => {
                            self.panel_scroll = self.panel_scroll.saturating_add(1)
                        }
                        KeyCode::PageUp => self.panel_scroll = self.panel_scroll.saturating_add(10),
                        KeyCode::Down | KeyCode::Char('j') => {
                            self.panel_scroll = self.panel_scroll.saturating_sub(1)
                        }
                        KeyCode::PageDown => {
                            self.panel_scroll = self.panel_scroll.saturating_sub(10)
                        }
                        KeyCode::End => self.panel_scroll = 0,
                        KeyCode::Char('/') => {
                            self.input("Filter output (empty clears)", InputKind::OutputFilter)
                        }
                        _ => {}
                    },
                }
            }
            Event::Mouse(mouse) if self.mouse && self.dialog.is_none() => {
                return self.mouse_event(mouse)
            }
            Event::Paste(text) => {
                self.dismiss_popup();
                if let Some(Dialog::Input { text: input, .. }) = &mut self.dialog {
                    for ch in text.chars().filter(|c| !c.is_control()) {
                        if input.len() >= 4096 {
                            break;
                        }
                        input.push(ch);
                    }
                } else if let Some(Dialog::Palette {
                    query, selected, ..
                }) = &mut self.dialog
                {
                    for ch in text.chars().filter(|c| !c.is_control()) {
                        if query.len() >= 256 {
                            break;
                        }
                        query.push(ch);
                    }
                    *selected = 0;
                } else if self.dialog.is_none() && self.focus == Focus::Assistant {
                    self.assistant.insert_text(&text);
                } else if self.dialog.is_none() && self.focus == Focus::Editor {
                    self.documents[self.active].handle(Event::Paste(text));
                    self.after_editor_input();
                } else if self.dialog.is_none() && self.focus == Focus::Terminal {
                    if let Some(t) = &mut self.terminal {
                        t.scroll_to_live();
                        t.paste(&text);
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// Reload open buffers whose files an agent changed (or reverted). A
    /// buffer with unsaved edits is never replaced; the user is told instead.
    fn reload_changed(&mut self, files: &[PathBuf]) -> Option<String> {
        let wanted: Vec<PathBuf> = files
            .iter()
            .map(|f| f.canonicalize().unwrap_or_else(|_| f.clone()))
            .collect();
        let mut reloaded = 0;
        let mut kept = Vec::new();
        for index in 0..self.documents.len() {
            let Some(path) = self.documents[index]
                .editor()
                .state()
                .path()
                .map(Path::to_path_buf)
            else {
                continue;
            };
            if !wanted.contains(&path) && !files.contains(&path) {
                continue;
            }
            if self.documents[index].editor().state().is_modified() {
                kept.push(path.display().to_string());
                continue;
            }
            if !path.exists() {
                kept.push(format!("{} (deleted)", path.display()));
                continue;
            }
            match crate::open(&path) {
                Ok(editor) => {
                    let doc = self.new_document(editor);
                    self.documents[index] = doc;
                    reloaded += 1;
                }
                Err(e) => kept.push(format!("{} ({e})", path.display())),
            }
        }
        if !kept.is_empty() {
            Some(format!(
                "Changed on disk by the AI agent, not reloaded: {}",
                kept.join(", ")
            ))
        } else if reloaded > 0 {
            Some(format!("Reloaded {reloaded} agent-changed file(s)"))
        } else {
            None
        }
    }
    /// Keep inline suggestions consistent with the cursor and request new ones
    /// while typing (only with `ai.inline = true`).
    fn after_editor_input(&mut self) {
        let state = self.editor().state();
        let mark = (self.active, state.buffer().revision(), state.cursor());
        if mark == self.edit_mark {
            return;
        }
        let edited = mark.0 == self.edit_mark.0 && mark.1 != self.edit_mark.1;
        self.edit_mark = mark;
        if edited {
            self.schedule_live_check(false);
            self.schedule_auto_save();
        }
        if edited && self.assistant.suggestion.is_some() {
            // Typing the start of the suggestion keeps the rest on screen.
            let state = self.editor().state();
            let text = state.buffer().contents();
            let (path, cursor) = (state.path().map(Path::to_path_buf), state.cursor());
            if self.assistant.type_through(path.as_deref(), &text, cursor) {
                return;
            }
        }
        if self.assistant.suggestion.is_some() || self.assistant.inline_status().is_some() {
            self.assistant.dismiss();
        }
        if edited && self.assistant.inline_enabled() && self.editor().input().mode() == Mode::Insert
        {
            let ctx = self.editor_context();
            self.assistant.on_edit(&ctx);
        }
    }
    fn consume_line(&mut self, line: &str, stream: usize, kind: Operation) {
        if kind == Operation::Search {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                if value["type"] == "match" && self.search_results.len() < 1000 {
                    let data = &value["data"];
                    if let (Some(path), Some(row), Some(text)) = (
                        data["path"]["text"].as_str(),
                        data["line_number"].as_u64(),
                        data["lines"]["text"].as_str(),
                    ) {
                        self.search_results.push(Diagnostic {
                            severity: "match".into(),
                            message: text.trim_end().chars().take(512).collect(),
                            file: Some(path.into()),
                            line: row as usize,
                            column: data["submatches"][0]["start"].as_u64().map_or(1, |byte| {
                                let mut end = (byte as usize).min(text.len());
                                while !text.is_char_boundary(end) {
                                    end -= 1;
                                }
                                text[..end].chars().count() + 1
                            }),
                            code: None,
                            source: "rg".into(),
                        });
                    }
                }
            }
            return;
        }
        let slot = stream.min(1);
        if let Some(diagnostic) = self.diag_parsers[slot].feed(line) {
            if self.problems.len() < 1000 {
                self.problems.push(diagnostic);
            }
        }
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            if value["reason"] == "compiler-message" {
                if let Some(rendered) = value["message"]["rendered"].as_str() {
                    self.build_log.chunk(rendered);
                }
            } else if value["reason"] == "compiler-artifact" {
                if let Some(executable) = value["executable"].as_str() {
                    self.build_log.push(&format!("Artifact: {executable}"));
                }
            }
        }
    }
    /// Poll process/serial/debug queues without blocking the terminal input loop.
    /// Returns true only when presentation state changed.
    pub fn tick(&mut self) -> bool {
        let mut changed = self.assistant.tick();
        let mut prep_done = None;
        if let Some(rx) = &self.installer {
            while let Ok(msg) = rx.try_recv() {
                changed = true;
                match msg {
                    PrepMsg::Line(line) => self.build_log.push(&line),
                    PrepMsg::Done(result) => prep_done = Some(result),
                }
            }
        }
        if let Some(result) = prep_done {
            self.installer = None;
            match result {
                Ok(prepared) => {
                    if let Err(e) = self.start_prepared(*prepared) {
                        self.build_status = "Failed / cancelled".into();
                        self.notification = e.to_string();
                    }
                }
                Err(e) => {
                    self.build_log.push(&format!("Cannot start the build: {e}"));
                    self.build_status = "Failed / cancelled".into();
                    self.notification = e;
                }
            }
        }
        let mut startup_done = None;
        if let Some(rx) = &self.startup_installer {
            while let Ok(msg) = rx.try_recv() {
                changed = true;
                match msg {
                    StartupInstallMsg::Progress {
                        index,
                        total_items,
                        progress,
                    } => {
                        let phase_changed = self
                            .install_state
                            .as_ref()
                            .is_none_or(|s| s.name != progress.name || s.phase != progress.phase);
                        if phase_changed {
                            let note = match progress.phase {
                                embedide_toolchains::install::Phase::Connecting => {
                                    format!("Connecting to download {}…", progress.name)
                                }
                                embedide_toolchains::install::Phase::Downloading => {
                                    format!("Downloading {}…", progress.name)
                                }
                                embedide_toolchains::install::Phase::Verifying => {
                                    format!("Verifying SHA-256 of {}…", progress.name)
                                }
                                embedide_toolchains::install::Phase::Unpacking => {
                                    format!("Unpacking {}…", progress.name)
                                }
                            };
                            self.tools_log.push(&note);
                        }
                        match &mut self.install_state {
                            Some(st) => st.update(index, total_items, progress),
                            None => {
                                let mut st = InstallState::new(progress.name.clone(), total_items);
                                st.update(index, total_items, progress);
                                self.install_state = Some(st);
                            }
                        }
                    }
                    StartupInstallMsg::Done(result) => startup_done = Some(result),
                }
            }
        }
        if let Some(st) = &mut self.install_state {
            if st.tick() {
                changed = true;
            }
            if changed {
                self.notification = st.compact_status();
            }
        }
        if let Some(result) = startup_done {
            self.startup_installer = None;
            self.install_state = None;
            match result {
                Ok(installed) if !installed.is_empty() => {
                    self.select_compilers();
                    let msg = format!("✓ Installed toolchains: {} (ready)", installed.join(", "));
                    self.tools_log.push(&msg);
                    self.notification = msg;
                }
                Ok(_) => {}
                Err(err) => {
                    let msg = format!("Toolchain auto-install failed: {err}");
                    self.tools_log.push(&msg);
                    self.notification = msg;
                }
            }
        }
        if self.focus != Focus::Editor {
            // No suggestion requests for an editor the user is not typing in.
            self.assistant.pause_requests();
        }
        let attention = self.assistant.take_attention();
        let files = self.assistant.take_changed_files();
        let reloaded = if files.is_empty() {
            None
        } else {
            changed = true;
            self.reload_changed(&files)
        };
        match (attention, reloaded) {
            (Some(message), _) if self.assistant.approval_pending() => {
                // An approval must be visible wherever the user is working.
                self.assistant_visible = true;
                self.notification = message;
                changed = true;
            }
            (Some(message), Some(r)) => {
                self.notification = format!("{r} · {message}");
                changed = true;
            }
            (Some(message), None) | (None, Some(message)) => {
                self.notification = message;
                changed = true;
            }
            (None, None) => {}
        }
        changed |= self.poll_lsp();
        changed |= self.poll_live_check();
        changed |= self.poll_auto_save();
        if let Some(rx) = &self.search_rx {
            if let Ok(hits) = rx.try_recv() {
                let count = hits.len();
                self.search_results = hits;
                self.problem = 0;
                self.search_rx = None;
                self.notification = format!("Found {count} match(es)");
                changed = true;
            }
        }
        if let Some(view) = &mut self.binary {
            changed |= view.tick();
        }
        if let Some(t) = &mut self.terminal {
            changed |= t.poll();
        }
        if let Some(mut running) = self.operation.take() {
            let mut finished = false;
            for event in running.task.drain() {
                changed = true;
                match event {
                    ProcessEvent::Command(command) => {
                        let log = if matches!(running.kind, Operation::Build | Operation::Flash) {
                            &mut self.build_log
                        } else {
                            &mut self.task_log
                        };
                        log.push(&format!("$ {command}"));
                    }
                    ProcessEvent::Output(text, stderr) => {
                        let log = if matches!(running.kind, Operation::Build | Operation::Flash) {
                            &mut self.build_log
                        } else {
                            &mut self.task_log
                        };
                        // Cargo JSON is rendered separately, stderr and generic output remain raw.
                        if !text.starts_with('{') || stderr {
                            log.chunk(&text);
                        }
                        let stream = usize::from(stderr);
                        let partial = &mut running.partial[stream];
                        partial.push_str(&text);
                        while let Some(end) = partial.find('\n') {
                            let line: String = partial.drain(..=end).collect();
                            self.consume_line(line.trim_end(), stream, running.kind);
                        }
                        if partial.len() > 65536 {
                            partial.clear();
                            self.notification =
                                "Output record exceeded 64 KiB; parsing skipped".into();
                        }
                    }
                    ProcessEvent::Finished(code, elapsed) => {
                        for (stream, partial) in running.partial.iter().enumerate() {
                            if !partial.is_empty() {
                                self.consume_line(partial, stream, running.kind);
                            }
                        }
                        let omitted = running.task.dropped_bytes();
                        let message = format!(
                            "Finished: exit={code:?}, {:.2}s, omitted {omitted} bytes",
                            elapsed.as_secs_f64()
                        );
                        if running.kind == Operation::Build {
                            if let Some(prepared) = self.prepared.take() {
                                if code == Some(0) {
                                    prepared.commit();
                                    if let Some(a) =
                                        prepared.artifact.as_ref().filter(|a| a.exists())
                                    {
                                        self.build_log.push(&format!("Artifact: {}", a.display()));
                                    }
                                }
                            }
                            let _ = self.refresh();
                        }
                        if matches!(running.kind, Operation::Build | Operation::Flash) {
                            self.build_log.push(&message);
                            self.build_status = if code == Some(0) {
                                "Succeeded"
                            } else {
                                "Failed / cancelled"
                            }
                            .into();
                        } else {
                            self.task_log.push(&message);
                        }
                        self.notification = if running.kind == Operation::Flash && code == Some(0) {
                            "Flasher exited successfully with verification requested; firmware behavior is not verified".into()
                        } else {
                            message
                        };
                        finished = true;
                    }
                }
            }
            if !finished {
                self.operation = Some(running);
            }
        }
        if let Some(monitor) = &self.serial {
            let events = monitor.drain();
            changed |= !events.is_empty();
            for event in events {
                match event {
                    SerialEvent::Data(bytes) => {
                        if self.serial_timestamps {
                            self.serial_log.push(&format!(
                                "[{:.3}s] {}",
                                self.serial_started.elapsed().as_secs_f64(),
                                String::from_utf8_lossy(&bytes)
                            ));
                        } else {
                            self.serial_log.chunk(&String::from_utf8_lossy(&bytes));
                        }
                    }
                    SerialEvent::Error(error) => {
                        self.serial_log.push(&error);
                        self.notification = error;
                    }
                }
            }
            if monitor.is_finished() {
                self.serial = None;
                changed = true;
            }
        }
        if let Some(session) = &self.debug {
            let events = session.drain();
            let ended = session.is_finished();
            changed |= !events.is_empty() || ended;
            let mut jump = None;
            for event in events {
                match event {
                    DebugEvent::Output(text) => self.debug_log.chunk(&text),
                    DebugEvent::Connected => {
                        self.debug_status = "Connected".into();
                        self.debug_log
                            .push("GDB acknowledged symbol loading and remote connection");
                    }
                    DebugEvent::Error(error) => {
                        self.debug_status = "Error".into();
                        self.notification = error.clone();
                        self.debug_log.push(&error);
                    }
                    DebugEvent::Stopped => {
                        if self.debug_status != "Error" {
                            self.debug_status = "Disconnected".into();
                        }
                    }
                    DebugEvent::Record(record) => {
                        if record.class == "running" {
                            self.debug_status = "Running".into();
                        }
                        if record.class == "stopped" {
                            self.debug_status = format!(
                                "Stopped: {}",
                                record.data["reason"].as_str().unwrap_or("unknown")
                            );
                            let frame = &record.data["frame"];
                            if let (Some(path), Some(line)) = (
                                frame["fullname"]
                                    .as_str()
                                    .or_else(|| frame["file"].as_str()),
                                frame["line"].as_str().and_then(|s| s.parse::<usize>().ok()),
                            ) {
                                jump = Some((PathBuf::from(path), line));
                            }
                        }
                        if !record.data["bkpt"].is_null() {
                            self.debug_breakpoints = record.data["bkpt"].to_string();
                        }
                        if !record.data["wpt"].is_null() {
                            self.debug_breakpoints = record.data["wpt"].to_string();
                        }
                        if !record.data["stack"].is_null() {
                            self.debug_stack = record.data["stack"].to_string();
                        }
                        if !record.data["register-values"].is_null() {
                            self.debug_registers = record.data["register-values"].to_string();
                        }
                        if !record.data["variables"].is_null() {
                            self.debug_variables = record.data["variables"].to_string();
                        }
                        if !record.data["threads"].is_null() {
                            self.debug_threads = record.data["threads"].to_string();
                        }
                        if !record.data["memory"].is_null() {
                            self.debug_memory = record.data["memory"].to_string();
                            if let (Some(addr), Some((_, dev))) =
                                (self.pending_svd_read.take(), &self.svd)
                            {
                                if let Some(val) =
                                    embedide_core::debug::decode_mi_memory_le(&record)
                                {
                                    if let Some((m, fields)) = dev.decode_address(addr, val) {
                                        let bits: Vec<String> = fields
                                            .iter()
                                            .map(|f| format!("{}=0x{:x}", f.name, f.value))
                                            .collect();
                                        self.debug_svd_view = format!(
                                            "{}.{} @ 0x{:08x} = 0x{:08x} [{}]",
                                            m.peripheral,
                                            m.register,
                                            addr,
                                            val,
                                            bits.join(", ")
                                        );
                                    }
                                }
                            }
                        }
                        if !record.data["value"].is_null() {
                            self.debug_watch_eval = record.data["value"].to_string();
                        }
                        if record.class == "error" {
                            self.notification = format!("GDB: {}", record.data["msg"]);
                        }
                    }
                }
            }
            if ended {
                self.debug = None;
                if self.debug_status != "Error" {
                    self.debug_status = "Disconnected".into();
                }
            }
            if let Some((path, line)) = jump {
                self.debug_location = Some((path.clone(), line));
                if let Err(error) = self.open_file(&path).and_then(|_| {
                    let state = self.editor().state();
                    let row = line
                        .saturating_sub(1)
                        .min(state.line_count().saturating_sub(1));
                    let offset = state.line_range(row).map_or(0, |range| range.start);
                    self.documents[self.active]
                        .session
                        .editor
                        .set_cursor(offset)
                        .map_err(FrontendError::from)
                }) {
                    self.notification = format!("Debug source unavailable: {error}");
                }
            }
        }
        if let Some(rx) = &self.inventory {
            if let Ok(lines) = rx.try_recv() {
                self.tools_log.push("SERIAL DEVICES (actual discovery)");
                if lines.is_empty() {
                    self.tools_log.push("No serial devices discovered");
                }
                for line in lines {
                    self.tools_log.push(&line);
                }
                self.inventory = None;
                self.notification = "Serial discovery complete; select a port explicitly".into();
                changed = true;
            }
        }
        changed
    }
    fn panel_lines(&self) -> Vec<String> {
        match self.panel {
            Panel::Problems => {
                let items = self.all_problems();
                if items.is_empty() {
                    return vec![
                        "No diagnostics / matches. Enter jumps to selected source location.".into(),
                    ];
                }
                items
                    .iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let shown_file = d.file.as_ref().map_or(String::new(), |p| {
                            p.strip_prefix(&self.root)
                                .unwrap_or(p)
                                .display()
                                .to_string()
                        });
                        format!(
                            "{} {} {}:{}:{} {}",
                            if i == self.problem { ">" } else { " " },
                            d.severity,
                            shown_file,
                            d.line,
                            d.column,
                            d.message
                        )
                    })
                    .collect()
            }
            Panel::Build => self.build_log.lines.iter().cloned().collect(),
            Panel::Tasks => self.task_log.lines.iter().cloned().collect(),
            Panel::Serial => {
                let mut lines = vec![format!(
                    "{} {} baud={} {} dropped={} bytes",
                    if self.serial.is_some() {
                        "Connected"
                    } else {
                        "Disconnected"
                    },
                    self.config.serial.port,
                    self.config.serial.baud,
                    if self.serial_paused {
                        "[PAUSED: receive buffer continues, bounded]"
                    } else {
                        ""
                    },
                    self.serial.as_ref().map_or(0, SerialMonitor::dropped_bytes)
                )];
                lines.extend(if self.serial_paused {
                    self.serial_snapshot.clone()
                } else {
                    self.serial_log.lines.iter().cloned().collect()
                });
                lines
            }
            Panel::Debug => {
                let mut lines = vec![
                    format!("{} | location={:?}", self.debug_status, self.debug_location),
                    format!("Breakpoint/Watch response: {}", self.debug_breakpoints),
                    format!("Stack: {}", self.debug_stack),
                    format!("Variables: {}", self.debug_variables),
                    format!("Threads: {}", self.debug_threads),
                    format!("Memory: {}", self.debug_memory),
                    format!("Watch/Eval: {}", self.debug_watch_eval),
                    format!("SVD: {}", self.debug_svd_view),
                    format!("Registers: {}", self.debug_registers),
                ];
                lines.extend(self.debug_log.lines.iter().cloned());
                lines
            }
            Panel::Tools => self.tools_log.lines.iter().cloned().collect(),
            Panel::Settings => {
                let user_path =
                    UserConfig::path().map_or_else(|e| e.0, |p| p.display().to_string());
                let project = self.root.join("embedide.toml");
                let mut lines = vec![
                    "Compilers are chosen in configuration files (pinned [toolchains.install.*] entries auto-install when toolchains.auto_install = true):".into(),
                    format!("  project: {} {}", project.display(), if self.manifest.is_some() { "([toolchain], [profiles.<name>.toolchain])" } else { "(absent: legacy embedide.json adapters are used)" }),
                    format!("  user:    {user_path} ([toolchains] search_dirs, custom, defaults; [ai])"),
                    "  legacy:  embedide.json / embedide.local.json (theme, keys, targets, serial, debug)".into(),
                    format!("Profile: {} | target: {:?} | theme: {} | tab width: {}", self.profile, self.target, self.config.theme, self.config.tab_width),
                ];
                for c in &self.compilers {
                    lines.push(format!(
                        "  [{}] {} → {}",
                        c.language.id(),
                        c.id,
                        c.program.display()
                    ));
                }
                lines.push(format!(
                    "Editor: live_diagnostics={} ({}ms) | auto_save={} ({}ms) | auto_save_on_build={}",
                    if self.user.editor.live_diagnostics { "on" } else { "off" },
                    self.user.editor.live_diagnostics_delay_ms,
                    if self.user.editor.auto_save { "on" } else { "off" },
                    self.user.editor.auto_save_delay_ms,
                    if self.user.editor.auto_save_on_build { "on" } else { "off" },
                ));
                lines.push(format!(
                    "AI: {} | inline suggestions: {} (ai.completion.mode; Alt+\\ asks)",
                    self.assistant.status(),
                    self.assistant.inline_mode()
                ));
                lines.push(format!(
                    "Serial: {} @ {} | receive_only={}",
                    self.config.serial.port,
                    self.config.serial.baud,
                    self.config.serial.receive_only
                ));
                lines.extend(self.config_notes.iter().map(|n| format!("! {n}")));
                lines.push("Commands (Ctrl+K or :name): edit_project_config, edit_user_config, reload, compilers, profile, target, theme".into());
                lines
            }
            Panel::Help => help_lines(&self.config.keys, self.keyboard_enhanced),
            Panel::Terminal => self.terminal.as_ref().map_or_else(
                || vec![format!("{} starts your shell here", self.panel_key('3'))],
                |t| t.contents().lines().map(str::to_string).collect(),
            ),
        }
    }
    fn draw_terminal(&mut self, width: usize, height: usize) -> (Vec<Row>, Option<(u16, u16)>) {
        let focused = self.focus == Focus::Terminal;
        let key = self.panel_key('3');
        let (title, mut body, cursor) = match &mut self.terminal {
            Some(t) => {
                let mut state = match t.exited() {
                    Some(why) => format!("shell ended ({why}); Enter restarts"),
                    None => t.shell().to_string(),
                };
                if t.scrolled() > 0 {
                    let history = t.history();
                    state.push_str(&format!(
                        " | HISTORY {}/{history} Shift+End live",
                        t.scrolled()
                    ));
                }
                let (rows, cursor) = t.rows(width, height.saturating_sub(1));
                (state, rows, cursor)
            }
            None => ("not started".into(), Vec::new(), None),
        };
        let header_y = usize::from(self.hits.bottom.map_or(0, |a| a.y));
        let scrolled = self.terminal.as_ref().is_some_and(|t| t.scrolled() > 0);
        let header = if scrolled {
            let mut r = Row::default();
            let lead = if focused { "▸ Term" } else { " Term" };
            r.push_surface(lead, Surface::Panel, Some(Role::Accent.into()), true, false);
            r.push_surface(
                &popup::fit(
                    &format!(" · {title}"),
                    width.saturating_sub(chrome::cells(lead)),
                ),
                Surface::Panel,
                Some(Role::Warning.into()),
                false,
                false,
            );
            r
        } else {
            let mut h = self.draw_panel_tabs(
                width,
                header_y,
                focused,
                &format!(
                    " · {title} · {}",
                    if focused {
                        format!("{key} editor")
                    } else {
                        format!("{key} focus")
                    }
                ),
            );
            if h.runs.is_empty() {
                h = layout::label("TERMINAL", width, true);
            }
            h
        };
        let mut header = header;
        chrome::asciify(&mut header, self.ascii);
        let mut rows = vec![header];
        rows.append(&mut body);
        rows.resize_with(height, Row::default);
        (rows, cursor.filter(|_| focused).map(|(x, y)| (x, y + 1)))
    }
    fn draw_panel_tabs(
        &mut self,
        width: usize,
        screen_y: usize,
        focused: bool,
        suffix: &str,
    ) -> Row {
        self.hits.panel_tabs.clear();
        let mut row = Row::default();
        let lead = if focused { "▸" } else { " " };
        row.push_surface(lead, Surface::Panel, Some(Role::Accent.into()), true, false);
        let mut x = 1usize;
        let (errors, warnings) = self.problem_counts();
        let count = self.all_problems().len();
        for p in Panel::ALL {
            let name = p.short_name();
            let badge = if p == Panel::Problems && count > 0 {
                format!("({count})")
            } else {
                String::new()
            };
            let w = name.len() + badge.len() + 2;
            if x + w > width {
                break;
            }
            let active = p == self.panel;
            let style = if active { Role::Accent } else { Role::Muted };
            row.push_surface(" ", Surface::Panel, None, false, false);
            row.push_surface(name, Surface::Panel, Some(style.into()), active, active);
            if !badge.is_empty() {
                let colour = if errors > 0 {
                    Role::Error
                } else if warnings > 0 {
                    Role::Warning
                } else {
                    Role::Muted
                };
                row.push_surface(&badge, Surface::Panel, Some(colour.into()), false, false);
            }
            row.push_surface(" ", Surface::Panel, None, false, false);
            if let Some(area) = Area::new(x, screen_y, w, 1) {
                self.hits.panel_tabs.push((area, p));
            }
            x += w;
        }
        let hint = chrome::clip(suffix, width.saturating_sub(x));
        x += chrome::cells(&hint);
        row.push_surface(
            &hint,
            Surface::Panel,
            Some(Role::Muted.into()),
            false,
            false,
        );
        if x < width {
            row.push_surface(&" ".repeat(width - x), Surface::Panel, None, false, false);
        }
        chrome::asciify(&mut row, self.ascii);
        row
    }
    /// Errors and warnings of the current problems list.
    fn problem_counts(&self) -> (usize, usize) {
        let problems = self.all_problems();
        let count = |kind: &str| {
            problems
                .iter()
                .filter(|d| d.severity.contains(kind))
                .count()
        };
        (count("error"), count("warning"))
    }
    fn draw_panel(&mut self, width: usize, height: usize) -> Vec<Row> {
        if height == 0 {
            return Vec::new();
        }
        let header_y = usize::from(self.hits.bottom.map_or(0, |a| a.y));
        if height == 1 {
            // Collapsed: only the tab strip.
            return vec![self.draw_panel_tabs(width, header_y, false, "   F4 open")];
        }
        let suffix = if !self.output_filter.is_empty() {
            format!("  /{}", self.output_filter)
        } else {
            "   F4/Tab · / filter · Esc close".into()
        };
        let mut rows =
            vec![self.draw_panel_tabs(width, header_y, self.focus == Focus::Panel, &suffix)];
        let mut lines = self.panel_lines();
        if !self.output_filter.is_empty() {
            let f = self.output_filter.to_lowercase();
            lines.retain(|line| line.to_lowercase().contains(&f));
        }
        let mut count = height.saturating_sub(1);
        if let Some(st) = &self.install_state {
            if count > 0 && matches!(self.panel, Panel::Tools | Panel::Build) {
                rows.push(st.render_row(width));
                count -= 1;
            }
        }
        let start = if self.panel == Panel::Problems {
            self.problem
                .saturating_sub(count.saturating_sub(1))
                .min(lines.len().saturating_sub(count))
        } else if matches!(self.panel, Panel::Help | Panel::Settings | Panel::Tools) {
            self.panel_scroll.min(lines.len().saturating_sub(count))
        } else {
            lines
                .len()
                .saturating_sub(count)
                .saturating_sub(self.panel_scroll)
        };
        let diagnostics = !matches!(self.panel, Panel::Help | Panel::Settings | Panel::Tools);
        for (idx, line) in lines.iter().skip(start).take(count).enumerate() {
            let mut row = layout::label(line, width, false);
            let is_selected_problem = self.panel == Panel::Problems && start + idx == self.problem;
            if let Some(role) = diagnostics.then(|| panel_role(line)).flatten() {
                for run in row.runs.iter_mut().filter(|r| r.style.is_none()) {
                    run.style = Some(role.into());
                }
            }
            if is_selected_problem {
                for run in &mut row.runs {
                    run.surface = Surface::Selection;
                }
                let used: usize = row
                    .runs
                    .iter()
                    .map(|r| UnicodeWidthStr::width(r.text.as_str()))
                    .sum();
                if used < width {
                    row.push_surface(
                        &" ".repeat(width - used),
                        Surface::Selection,
                        None,
                        false,
                        false,
                    );
                }
            }
            if self.panel == Panel::Help || self.panel == Panel::Settings {
                chrome::asciify(&mut row, self.ascii);
            }
            rows.push(row);
        }
        rows.resize_with(height, Row::default);
        rows
    }
    fn draw_tree(&mut self, width: usize, height: usize) -> Vec<Row> {
        let mut rows = Vec::with_capacity(height);
        if height == 0 {
            return rows;
        }
        let focused = self.focus == Focus::Explorer;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        // Only a narrow terminal's full-screen explorer is wider than 40; it
        // covers the tab row, so it carries the version instead.
        let version = if width > 40 {
            concat!("EmbedIDE ", env!("CARGO_PKG_VERSION"), " ")
        } else {
            ""
        };
        let room = width.saturating_sub(3 + version.len());
        let path = chrome::short_path(&self.root, home.as_deref(), room);
        let mut title = format!("{}{path}", if focused { "▸ " } else { "  " });
        title = popup::fit(&title, width - version.len());
        title.push_str(version);
        let mut header = Row::default();
        header.push_surface(
            &title,
            Surface::Default,
            Some(if focused {
                Role::Accent.into()
            } else {
                Role::Muted.into()
            }),
            focused,
            false,
        );
        rows.push(header);
        let footer_hint = focused && height >= 4;
        let count = height.saturating_sub(if footer_hint { 2 } else { 1 });
        if self.selected < self.tree_top {
            self.tree_top = self.selected;
        }
        if count > 0 && self.selected >= self.tree_top + count {
            self.tree_top = self.selected.saturating_sub(count.saturating_sub(1));
        }
        let active_path = if self.viewing_binary() {
            self.binary.as_ref().map(|b| b.path().to_path_buf())
        } else {
            self.editor().state().path().map(Path::to_path_buf)
        };
        let mut modified_paths: std::collections::HashSet<&Path> = self
            .documents
            .iter()
            .filter(|d| d.editor().state().is_modified())
            .filter_map(|d| d.editor().state().path())
            .collect();
        if let Some(b) = self.binary.as_ref().filter(|b| b.file.is_modified()) {
            modified_paths.insert(b.path());
        }
        for (i, node) in self.tree.iter().enumerate().skip(self.tree_top).take(count) {
            let selected = focused && i == self.selected;
            let file_name = node
                .entry
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let hidden = node
                .entry
                .path
                .strip_prefix(&self.root)
                .unwrap_or(&node.entry.path)
                .components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
            let is_active = active_path
                .as_deref()
                .is_some_and(|p| p == node.entry.path.as_path());
            let is_modified = modified_paths.contains(node.entry.path.as_path());
            let marker = if !node.entry.directory {
                "  "
            } else if node.expanded {
                "▾ "
            } else {
                "▸ "
            };
            let lead = format!(" {}{marker}", "  ".repeat(node.depth.min(16)));
            let mut tail = String::new();
            if node.entry.symlink {
                tail.push_str(" →");
            }
            if is_modified {
                tail.push_str(" ●");
            }
            let room = width
                .saturating_sub(chrome::cells(&lead) + chrome::cells(&tail))
                .max(1);
            let name = chrome::clip_name(&file_name, room);
            let name_role = if hidden {
                Some(Role::Dotfile)
            } else if is_active {
                Some(Role::Accent)
            } else if node.entry.directory {
                Some(Role::Folder)
            } else {
                None
            };
            let mut r = Row::default();
            let mut used = 0usize;
            let mut put = |text: &str, style: Option<Paint>, bold: bool| {
                let text = popup::fit(text, chrome::cells(text).min(width - used));
                used += chrome::cells(&text);
                r.push_full(
                    &text,
                    selected,
                    style,
                    if selected {
                        Surface::Selection
                    } else {
                        Surface::Default
                    },
                    bold,
                    false,
                    None,
                );
            };
            put(&lead, Some(Role::Muted.into()), false);
            put(&name, name_role.map(Paint::from), is_active);
            if node.entry.symlink {
                put(" →", Some(Role::Muted.into()), false);
            }
            if is_modified {
                put(" ●", Some(Role::Warning.into()), false);
            }
            if selected {
                put(&" ".repeat(width), None, false);
            }
            rows.push(r);
        }
        rows.resize_with(if footer_hint { height - 1 } else { height }, Row::default);
        if footer_hint {
            let mut frow = Row::default();
            // Drop whole hints on a narrow panel, never cut one in half.
            let hint = [
                " n new  R rename  d del  . hidden",
                " n new  R ren  d del  . hidden",
                " n new  d del  . hidden",
                " . hidden",
            ]
            .into_iter()
            .find(|h| chrome::cells(h) < width)
            .unwrap_or("");
            frow.push_surface(
                &popup::fit(hint, width),
                Surface::Default,
                Some(Role::Muted.into()),
                false,
                false,
            );
            rows.push(frow);
        }
        for row in &mut rows {
            chrome::asciify(row, self.ascii);
        }
        rows
    }
    fn lsp_status_badge(&self) -> (Role, String) {
        let local = (Role::Muted, "local".to_string());
        let state = self.editor().state();
        let Some(language) = lsp_language(state.path()) else {
            return local;
        };
        let Some(server) = lsp::server_for(language, &self.config.completion) else {
            return local;
        };
        let key = server_key(&server);
        match self.lsp.get(&key) {
            Some(LspSlot::Running(client)) if client.is_ready() => {
                (Role::Success, format!("● {}", client.name()))
            }
            Some(LspSlot::Running(client)) => (Role::Warning, format!("● {}…", client.name())),
            _ => local,
        }
    }
    /// The one line under everything: mode, focus, file and language on the
    /// left, the latest message, then build, target, language server and
    /// position. In command mode it is the command line (returns the cursor
    /// column).
    fn draw_status_bar(&self, width: usize) -> (Row, Option<u16>) {
        let mut row = Row::default();
        let state = self.editor().state();
        if self.focus == Focus::Editor && !self.viewing_binary() {
            if let Some(prompt) = self.editor().input().command_prompt() {
                const BADGE: &str = " CMD ";
                let badge = if width > 2 * BADGE.len() { BADGE } else { "" };
                let text = format!(
                    " {prompt}{}",
                    self.editor().input().command_text().unwrap_or("")
                );
                let text = if badge.is_empty() {
                    &text[1..]
                } else {
                    &text[..]
                };
                let room = width - badge.len();
                let mut start = 0;
                let mut line = layout::label(text, usize::MAX, false);
                let mut used = line.runs.iter().map(|r| chrome::cells(&r.text)).sum();
                // Keep the end of a long command (and the cursor) on screen.
                while used >= room && start < text.len() {
                    start += text[start..].chars().next().map_or(1, char::len_utf8);
                    line = layout::label(&text[start..], usize::MAX, false);
                    used = line.runs.iter().map(|r| chrome::cells(&r.text)).sum();
                }
                if !badge.is_empty() {
                    row.push_surface(badge, Surface::Brand, None, true, false);
                }
                for run in &line.runs {
                    row.push_surface(&run.text, Surface::Panel, None, false, false);
                }
                row.push_surface(
                    &" ".repeat(room.saturating_sub(used)),
                    Surface::Panel,
                    None,
                    false,
                    false,
                );
                return (row, Some((badge.len() + used) as u16));
            }
        }
        type Segment = (String, Option<Paint>);
        let paint = |role: Role| Some(Paint::from(role));
        let binary = self.binary.as_ref().filter(|_| self.viewing_binary());
        let badge = if binary.is_some() {
            " BIN "
        } else {
            match self.editor().input().mode() {
                Mode::Normal => " NORMAL ",
                Mode::Insert => " INSERT ",
                Mode::Visual => " VISUAL ",
                Mode::Command => " CMD ",
            }
        };
        let focus = if self.focus != Focus::Editor {
            format!(" {} ", format!("{:?}", self.focus).to_uppercase())
        } else {
            String::new()
        };
        let (file, modified) = match binary {
            Some(view) => (view.summary(), false),
            None => (
                state.path().map_or_else(
                    || "[untitled]".to_string(),
                    |p| {
                        p.strip_prefix(&self.root)
                            .unwrap_or(p)
                            .display()
                            .to_string()
                    },
                ),
                state.is_modified(),
            ),
        };
        let file_room = if binary.is_some() {
            width / 2
        } else {
            (width / 3).max(16)
        };
        let file = if chrome::cells(&file) <= file_room || binary.is_some() {
            chrome::clip(&file, file_room)
        } else {
            let name = file.rsplit('/').next().unwrap_or(&file);
            format!("…/{}", chrome::clip_name(name, file_room - 2))
        };
        let file = format!(" {file}");
        let position = match binary {
            Some(_) => String::new(),
            None => state.position().map_or(String::new(), |p| {
                format!("Ln {}, Col {}", p.line + 1, p.scalar_column + 1)
            }),
        };

        let mut messages: Vec<Segment> = Vec::new();
        let error = self.notification.starts_with("Error");
        if error {
            messages.push((self.notification.clone(), paint(Role::Error)));
        }
        let session = &self.documents[self.active].session.message;
        // The binary view has its own message; the text editor's is not about it.
        let session = binary.map_or(session.as_str(), |view| view.message());
        let session = (!session.is_empty()).then(|| {
            let role = if session.starts_with("Error") {
                Role::Error
            } else {
                Role::Muted
            };
            (session.to_string(), paint(role))
        });
        let notice = (!error && !self.notification.is_empty())
            .then(|| (self.notification.clone(), paint(Role::Muted)));
        let (first, later) = match self.status_news.fresh {
            _ if binary.is_some() => (session, notice),
            Some(News::Notice) => (notice, session),
            Some(News::Session) => (session, notice),
            None => (None, session.or(notice)),
        };
        messages.extend(first);
        if binary.is_none() {
            if let Some((role, text)) = self.diagnostic_at_cursor() {
                messages.push((text, paint(role)));
            } else if let Some(hint) = self
                .signature_hint
                .as_ref()
                .filter(|_| self.editor().input().mode() == Mode::Insert)
            {
                messages.push((hint.clone(), paint(Role::Ai)));
            }
        }
        messages.extend(later);

        // Optional parts in the order they are shown on the right; the number
        // is the order in which they get room on a narrow terminal.
        let mut right: Vec<(u8, Segment)> = Vec::new();
        if binary.is_some() {
            right.push((6, ("Ctrl+K commands".into(), paint(Role::Muted))));
        }
        if self.build_status != "Ready" {
            let role = if self.build_status.starts_with("Succeeded") {
                Role::Success
            } else if self.build_status.starts_with("Failed") {
                Role::Error
            } else {
                Role::Warning
            };
            right.push((0, (self.build_status.clone(), paint(role))));
        }
        let target = self
            .target
            .and_then(|i| self.config.targets.get(i))
            .map_or("host", |t| t.name.as_str());
        right.push((
            5,
            (format!("{target} · {}", self.profile), paint(Role::Muted)),
        ));
        let (lsp_role, lsp_label) = self.lsp_status_badge();
        if binary.is_none() {
            right.push((1, (lsp_label, paint(lsp_role))));
        }
        let (errors, warnings) = self.problem_counts();
        let live = |kind: &str| {
            self.active_diagnostics()
                .iter()
                .filter(|d| d.severity.contains(kind))
                .count()
        };
        let (errors, warnings) = (errors.max(live("error")), warnings.max(live("warning")));
        if errors > 0 {
            right.push((2, (format!("{errors}E"), paint(Role::Error))));
        }
        if warnings > 0 {
            right.push((2, (format!("{warnings}W"), paint(Role::Warning))));
        }
        if let Some((index, total)) = state.last_search_info() {
            right.push((3, (format!("[{index}/{total}]"), paint(Role::Warning))));
        }
        if self.user.editor.auto_save {
            right.push((4, ("auto-save".into(), paint(Role::Muted))));
        }
        let position_w = chrome::cells(&position);
        if !position.is_empty() {
            right.push((0, (position, None)));
        }
        if binary.is_none() {
            right.push((7, ("UTF-8".into(), paint(Role::Muted))));
        }
        let language = if binary.is_some() {
            String::new()
        } else {
            let indent = state.indent();
            format!(
                "  {} · {} · {}",
                language_of(state.path()),
                if state.line_ending() == "\r\n" {
                    "CRLF"
                } else {
                    "LF"
                },
                if indent.tabs {
                    format!("tab{}", indent.width)
                } else {
                    format!("{}sp", indent.width)
                }
            )
        };
        let selection = state.selection().map_or(String::new(), |s| {
            format!("  {} sel", s.anchor.max(s.head) - s.anchor.min(s.head) + 1)
        });

        // An error must be readable: on a narrow terminal the file name and
        // the optional parts give way to it.
        let error_w = match messages.first() {
            Some((text, _)) if error => chrome::cells(text) + 3,
            _ => 0,
        };
        let crowded = error_w > 0
            && chrome::cells(badge)
                + chrome::cells(&focus)
                + chrome::cells(&file)
                + position_w
                + error_w
                + 3
                > width;
        let (focus, file, modified) = if crowded {
            (String::new(), String::new(), false)
        } else {
            (focus, file, modified)
        };
        let modified_w = if modified { 2 } else { 0 };
        let base = chrome::cells(badge)
            + chrome::cells(&focus)
            + chrome::cells(&file)
            + modified_w
            + chrome::cells(&selection);
        // A message keeps a readable share before optional parts get room.
        let wanted: usize = messages.iter().map(|(t, _)| chrome::cells(t) + 3).sum();
        let reserved = wanted.min(width / 3).max(error_w);
        let mut free = width.saturating_sub(base + reserved + 1);
        let mut order: Vec<usize> = (0..right.len()).collect();
        order.sort_by_key(|&i| right[i].0);
        let mut shown = vec![false; right.len()];
        let mut language_shown = false;
        for i in order {
            // Language details rank between the search counter and the target.
            if right[i].0 >= 5 && !language_shown && chrome::cells(&language) <= free {
                free -= chrome::cells(&language);
                language_shown = true;
            }
            let need = chrome::cells(&right[i].1 .0) + 2;
            if right[i].0 == 0 || need <= free {
                shown[i] = true;
                free = free.saturating_sub(need);
            }
        }
        let right: Vec<Segment> = right
            .into_iter()
            .zip(shown)
            .filter_map(|((_, segment), keep)| keep.then_some(segment))
            .collect();
        let right_w: usize = right.iter().map(|(t, _)| chrome::cells(t) + 2).sum();

        let mut used = 0usize;
        let mut put = |text: &str, surface: Surface, style: Option<Paint>, bold: bool| {
            let text = chrome::clip(text, width.saturating_sub(used));
            used += chrome::cells(&text);
            row.push_surface(&text, surface, style, bold, false);
        };
        put(badge, Surface::Brand, None, true);
        put(&focus, Surface::Panel, paint(Role::Accent), true);
        put(&file, Surface::Panel, None, false);
        if modified {
            put(" ●", Surface::Panel, paint(Role::Warning), false);
        }
        put(&selection, Surface::Panel, paint(Role::Warning), false);
        if language_shown {
            put(&language, Surface::Panel, paint(Role::Muted), false);
        }
        let mut room = width
            .saturating_sub(base + right_w + 1)
            .saturating_sub(if language_shown {
                chrome::cells(&language)
            } else {
                0
            });
        let mut separator = "   ";
        for (text, style) in &messages {
            if room <= chrome::cells(separator) + 4 {
                break;
            }
            put(separator, Surface::Panel, paint(Role::Muted), false);
            room -= chrome::cells(separator);
            let text = chrome::clip(text, room);
            room -= chrome::cells(&text);
            put(&text, Surface::Panel, *style, false);
            separator = " · ";
        }
        let gap = " ".repeat(room + 1);
        put(&gap, Surface::Panel, None, false);
        for (index, (text, style)) in right.iter().enumerate() {
            if index > 0 {
                put("  ", Surface::Panel, None, false);
            }
            put(text, Surface::Panel, *style, false);
        }
        let rest = " ".repeat(width.saturating_sub(used));
        row.push_surface(&rest, Surface::Panel, None, false, false);
        chrome::asciify(&mut row, self.ascii);
        (row, None)
    }
    /// Mode | file | language | compiler | position | focus | message.
    #[allow(dead_code)]
    fn status_line(&self) -> String {
        if self.viewing_binary() && self.focus == Focus::Editor {
            if let Some(view) = &self.binary {
                return format!("{} | Ctrl+K commands", view.status());
            }
        }
        let state = self.editor().state();
        let mode = match self.editor().input().mode() {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::Command => "COMMAND",
        };
        let file = state.path().map_or_else(
            || "[untitled]".to_string(),
            |p| {
                p.strip_prefix(&self.root)
                    .unwrap_or(p)
                    .display()
                    .to_string()
            },
        );
        let language = language_of(state.path());
        let position = state.position().map_or(String::new(), |p| {
            format!("Ln {}, Col {}", p.line + 1, p.scalar_column + 1)
        });
        let hint = if self.operation.is_some() {
            "F8 cancels"
        } else if self.assistant.suggestion.is_some() {
            "Tab accepts, Esc rejects"
        } else if self.assistant.inline_status().is_some() {
            "AI suggestion… Esc cancels"
        } else {
            "Ctrl+K commands"
        };
        let place = match self.focus {
            Focus::Editor => mode.to_string(),
            other => format!("{} · {mode}", format!("{other:?}").to_uppercase()),
        };
        let info = format!(
            "{file}{} | {language} | {} | {position}{}{}",
            if state.is_modified() { " [+]" } else { "" },
            self.compiler_label(language),
            self.diagnostic_badge(),
            if self.user.editor.auto_save {
                " | auto-save"
            } else {
                ""
            },
        );
        // Errors must stay readable on an 80-column terminal.
        if self.notification.starts_with("Error") {
            format!("{place} | {} | {info} | {hint}", self.notification)
        } else {
            format!("{place} | {info} | {hint} | {}", self.notification)
        }
    }
    /// All workspace diagnostics (latest build/search matches plus live LSP and syntax diagnostics).
    fn all_problems(&self) -> Vec<&Diagnostic> {
        let mut out: Vec<&Diagnostic> = self.problems.iter().collect();
        for d in &self.search_results {
            out.push(d);
        }
        for list in self
            .lsp_diagnostics
            .values()
            .chain(self.live_diagnostics.values())
        {
            for d in list {
                let duplicate = out
                    .iter()
                    .any(|e| e.line == d.line && e.message == d.message && e.file == d.file);
                if !duplicate {
                    out.push(d);
                }
            }
        }
        out
    }
    /// Diagnostics (from the latest build, LSP, and live syntax checks) that belong to the active file.
    fn active_diagnostics(&self) -> Vec<&Diagnostic> {
        let Some(active) = self.editor().state().path() else {
            return Vec::new();
        };
        let active_canon = active
            .canonicalize()
            .unwrap_or_else(|_| active.to_path_buf());
        let mut out: Vec<&Diagnostic> = self
            .problems
            .iter()
            .filter(|d| d.severity != "match")
            .filter(|d| {
                d.file.as_ref().is_some_and(|f| {
                    let resolved = if f.is_absolute() {
                        f.clone()
                    } else {
                        self.root.join(f)
                    };
                    resolved == active
                        || resolved == active_canon
                        || resolved.canonicalize().is_ok_and(|c| c == active_canon)
                })
            })
            .collect();
        for source in [
            self.lsp_diagnostics.get(&active_canon),
            self.live_diagnostics.get(&active_canon),
            (active != active_canon.as_path())
                .then(|| self.live_diagnostics.get(active))
                .flatten(),
        ]
        .into_iter()
        .flatten()
        {
            for d in source {
                let duplicate = out
                    .iter()
                    .any(|e| e.line == d.line && e.message == d.message);
                if !duplicate {
                    out.push(d);
                }
            }
        }
        out
    }
    /// Whether a ready LSP server already owns diagnostics for `path`.
    fn lsp_ready_for(&self, path: &Path) -> bool {
        let Some(language) = lsp_language(Some(path)) else {
            return false;
        };
        let Some(server) = lsp::server_for(language, &self.config.completion) else {
            return false;
        };
        matches!(
            self.lsp.get(&server_key(&server)),
            Some(LspSlot::Running(client)) if client.is_ready()
        )
    }
    /// Queue a background syntax check for the active document.
    fn schedule_live_check(&mut self, immediate: bool) {
        if !self.user.editor.live_diagnostics || self.viewing_binary() {
            return;
        }
        let Some(path) = self.editor().state().path().map(Path::to_path_buf) else {
            return;
        };
        let language = language_of(Some(&path));
        if language == "text" {
            return;
        }
        let key = path.canonicalize().unwrap_or(path);
        let delay = if immediate {
            Duration::from_millis(0)
        } else {
            Duration::from_millis(self.user.editor.live_diagnostics_delay_ms)
        };
        self.live_check.schedule(key, language.into(), delay);
    }
    /// Launch any debounced live check whose timer elapsed and apply finished live diagnostics.
    fn poll_live_check(&mut self) -> bool {
        let mut changed = false;
        if let Some(result) = self.live_check.poll_result() {
            // Drop stale build diagnostics for this file now that fresh live diagnostics arrived.
            let target = result.path.clone();
            self.problems.retain(|d| {
                if d.severity == "match" {
                    return true;
                }
                let matches = d.file.as_ref().is_some_and(|f| {
                    let resolved = if f.is_absolute() {
                        f.clone()
                    } else {
                        self.root.join(f)
                    };
                    resolved == target || resolved.canonicalize().is_ok_and(|c| c == target)
                });
                !matches
            });
            if result.items.is_empty() {
                self.live_diagnostics.remove(&result.path);
            } else {
                self.live_diagnostics.insert(result.path, result.items);
            }
            changed = true;
        }
        if !self.user.editor.live_diagnostics {
            return changed;
        }
        if let Some((generation, path, language)) = self.live_check.take_due() {
            if self.lsp_ready_for(&path) {
                return changed;
            }
            let Some(doc) = self.documents.iter().find(|d| {
                d.editor()
                    .state()
                    .path()
                    .is_some_and(|p| p == path || p.canonicalize().is_ok_and(|c| c == path))
            }) else {
                return changed;
            };
            let state = doc.editor().state();
            if state.buffer().byte_len() > livecheck::MAX_BUFFER_BYTES {
                return changed;
            }
            let contents = state.buffer().contents();
            self.live_check.spawn(livecheck::CheckJob {
                generation,
                path,
                root: self.root.clone(),
                language,
                contents,
                compilers: self.compilers.clone(),
            });
        }
        changed
    }
    /// Arm the idle auto-save timer if `editor.auto_save` is enabled.
    fn schedule_auto_save(&mut self) {
        self.auto_save_blocked = false;
        if !self.user.editor.auto_save {
            self.auto_save_due = None;
            return;
        }
        if self.editor().state().path().is_some() && self.editor().state().is_modified() {
            self.auto_save_due =
                Some(Instant::now() + Duration::from_millis(self.user.editor.auto_save_delay_ms));
        }
    }
    /// Save all modified text documents that already have a path (never binaries or `[untitled]`).
    fn save_modified_text_documents(&mut self, quiet: bool) -> Result<usize, FrontendError> {
        let mut saved_names = Vec::new();
        for idx in 0..self.documents.len() {
            let needs_save = {
                let st = self.documents[idx].editor().state();
                st.is_modified() && st.path().is_some()
            };
            if !needs_save {
                continue;
            }
            let path = self.documents[idx]
                .editor()
                .state()
                .path()
                .map(Path::to_path_buf);
            self.documents[idx].session.editor.save()?;
            if let Some(p) = path {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
                    .to_string();
                saved_names.push(name);
            }
        }
        let count = saved_names.len();
        if count > 0 {
            self.notify_lsp_saved();
            let _ = self.refresh();
            if !quiet {
                self.notification = if count == 1 {
                    format!("Auto-saved {}", saved_names[0])
                } else {
                    format!("Auto-saved {count} files")
                };
            }
        }
        Ok(count)
    }
    /// Perform a due idle auto-save if safe to do so.
    fn poll_auto_save(&mut self) -> bool {
        if !self.user.editor.auto_save || self.auto_save_blocked {
            return false;
        }
        let Some(due) = self.auto_save_due else {
            return false;
        };
        if Instant::now() < due
            || self.dialog.is_some()
            || self.editor().input().command_prompt().is_some()
        {
            return false;
        }
        self.auto_save_due = None;
        match self.save_modified_text_documents(false) {
            Ok(saved) => saved > 0,
            Err(error) => {
                self.auto_save_blocked = true;
                self.notification = format!("Auto-save skipped: {error}");
                true
            }
        }
    }
    /// `:autosave [on|off|<delay_ms>]` — toggle or configure idle auto-save and persist to `config.toml`.
    fn configure_auto_save(&mut self, arg: &str) -> Result<(), FrontendError> {
        let trimmed = arg.trim();
        let (enabled, delay) = if trimmed.is_empty() {
            (
                !self.user.editor.auto_save,
                self.user.editor.auto_save_delay_ms,
            )
        } else if matches!(trimmed, "on" | "true" | "1") {
            (true, self.user.editor.auto_save_delay_ms)
        } else if matches!(trimmed, "off" | "false" | "0") {
            (false, self.user.editor.auto_save_delay_ms)
        } else if let Ok(ms) = trimmed.parse::<u64>() {
            if !(200..=60_000).contains(&ms) {
                return Err(service_error("Auto-save delay must be 200..=60000 ms"));
            }
            (true, ms)
        } else {
            return Err(service_error("Usage: :autosave [on|off|<delay_ms>]"));
        };
        self.user.editor.auto_save = enabled;
        self.user.editor.auto_save_delay_ms = delay;
        self.auto_save_blocked = false;
        if enabled {
            self.schedule_auto_save();
        } else {
            self.auto_save_due = None;
        }
        let persisted = UserConfig::path()
            .and_then(|p| {
                let mut f = embedide_workspace::ConfigFile::open(&p)?;
                f.set("editor.auto_save", if enabled { "true" } else { "false" })?;
                f.set("editor.auto_save_delay_ms", &delay.to_string())?;
                f.save(|t| UserConfig::parse(t).map(|_| ()))
            })
            .is_ok();
        self.notification = if enabled {
            format!(
                "Auto-save ON ({delay}ms){}",
                if persisted {
                    " · saved to config.toml"
                } else {
                    ""
                }
            )
        } else {
            format!(
                "Auto-save OFF{}",
                if persisted {
                    " · saved to config.toml"
                } else {
                    ""
                }
            )
        };
        Ok(())
    }
    /// `:livecheck [on|off]` — toggle dynamic syntax/compiler diagnostics and persist to `config.toml`.
    fn configure_live_check(&mut self, arg: &str) -> Result<(), FrontendError> {
        let trimmed = arg.trim();
        let enabled = if trimmed.is_empty() {
            !self.user.editor.live_diagnostics
        } else if matches!(trimmed, "on" | "true" | "1") {
            true
        } else if matches!(trimmed, "off" | "false" | "0") {
            false
        } else {
            return Err(service_error("Usage: :livecheck [on|off]"));
        };
        self.user.editor.live_diagnostics = enabled;
        if enabled {
            self.schedule_live_check(true);
        } else {
            self.live_check.cancel();
            self.live_diagnostics.clear();
        }
        let persisted = UserConfig::path()
            .and_then(|p| {
                let mut f = embedide_workspace::ConfigFile::open(&p)?;
                f.set(
                    "editor.live_diagnostics",
                    if enabled { "true" } else { "false" },
                )?;
                f.save(|t| UserConfig::parse(t).map(|_| ()))
            })
            .is_ok();
        self.notification = if enabled {
            format!(
                "Live diagnostics ON{}",
                if persisted {
                    " · saved to config.toml"
                } else {
                    ""
                }
            )
        } else {
            format!(
                "Live diagnostics OFF{}",
                if persisted {
                    " · saved to config.toml"
                } else {
                    ""
                }
            )
        };
        Ok(())
    }
    #[allow(dead_code)]
    fn diagnostic_badge(&self) -> String {
        let diags = self.active_diagnostics();
        if diags.is_empty() {
            return String::new();
        }
        let errors = diags
            .iter()
            .filter(|d| d.severity.contains("error"))
            .count();
        let warnings = diags
            .iter()
            .filter(|d| d.severity.contains("warning"))
            .count();
        match (errors, warnings) {
            (0, 0) => String::new(),
            (e, 0) => format!(" | {e}E"),
            (0, w) => format!(" | {w}W"),
            (e, w) => format!(" | {e}E {w}W"),
        }
    }
    fn diagnostic_at_cursor(&self) -> Option<(Role, String)> {
        let line = self.editor().state().position().ok()?.line + 1;
        let diags = self.active_diagnostics();
        let best = diags.iter().filter(|d| d.line == line).min_by_key(|d| {
            if d.severity.contains("error") {
                0u8
            } else if d.severity.contains("warning") {
                1
            } else {
                2
            }
        })?;
        let (role, tag) = if best.severity.contains("error") {
            (Role::Error, "E")
        } else if best.severity.contains("warning") {
            (Role::Warning, "W")
        } else {
            (Role::Muted, "I")
        };
        Some((role, format!("{tag}: {}", best.message)))
    }
    /// Annotate visible editor rows with gutter error/warning markers (`E`/`W`) and inline
    /// end-of-line diagnostic text without modifying the document buffer or cursor.
    fn annotate_diagnostics(&self, frame: &mut Frame, width: usize) {
        let diags = self.active_diagnostics();
        if diags.is_empty() || width < 8 {
            return;
        }
        let top = self.documents[self.active].viewport().top;
        let gutter = layout::gutter_width(self.editor().state(), width, 3, true);
        let body = frame.rows.len();
        let mut by_line: BTreeMap<usize, Vec<&Diagnostic>> = BTreeMap::new();
        for d in diags {
            by_line.entry(d.line).or_default().push(d);
        }
        for (screen_y, row) in frame.rows.iter_mut().take(body).enumerate() {
            let line_no = top + screen_y + 1;
            let Some(list) = by_line.get(&line_no) else {
                continue;
            };
            let primary = list
                .iter()
                .copied()
                .min_by_key(|d| {
                    if d.severity.contains("error") {
                        0u8
                    } else if d.severity.contains("warning") {
                        1
                    } else {
                        2
                    }
                })
                .expect("nonempty");
            let is_error = primary.severity.contains("error");
            let is_warning = primary.severity.contains("warning");
            let role = if is_error {
                Role::Error
            } else if is_warning {
                Role::Warning
            } else {
                Role::Muted
            };
            let sign = if is_error {
                'E'
            } else if is_warning {
                'W'
            } else {
                'i'
            };
            // Paint gutter line-number prefix in error/warning colour and replace leading space with E/W.
            if gutter > 0 && !row.runs.is_empty() {
                let first = &row.runs[0];
                let num_part = first.text.trim_end_matches(['│', '«', '|', '<', ' ']);
                if first.text.starts_with(' ')
                    && !num_part.trim().is_empty()
                    && num_part.trim().bytes().all(|b| b.is_ascii_digit())
                {
                    let mut gutter_text = String::with_capacity(first.text.len());
                    gutter_text.push(sign);
                    gutter_text.push_str(&first.text[1..]);
                    row.runs[0].text = gutter_text;
                    row.runs[0].style = Some(role.into());
                    row.runs[0].bold = true;
                }
            }
            // Trim trailing `ActiveLine` padding spaces so inline diagnostics fit even on the cursor line.
            let line_surface = row.runs.last().map_or(Surface::Default, |r| r.surface);
            if line_surface == Surface::ActiveLine {
                while let Some(last) = row.runs.last_mut() {
                    if last.style.is_none() && last.surface == Surface::ActiveLine {
                        let trimmed = last.text.trim_end_matches(' ');
                        if trimmed.is_empty() {
                            row.runs.pop();
                            continue;
                        }
                        if trimmed.len() < last.text.len() {
                            last.text.truncate(trimmed.len());
                        }
                    }
                    break;
                }
            }
            // Append inline virtual diagnostic text after the line content if room remains.
            let used: usize = row
                .runs
                .iter()
                .map(|r| UnicodeWidthStr::width(r.text.as_str()))
                .sum();
            let extra = if list.len() > 1 {
                format!(" (+{})", list.len() - 1)
            } else {
                String::new()
            };
            let msg = chrome::plain(
                &format!("  ← {sign}: {}{extra}", primary.message),
                self.ascii,
            );
            if used + 6 < width {
                let avail = width - used;
                let mut out = String::new();
                let mut w = 0usize;
                let mut truncated = false;
                for ch in msg.chars() {
                    if ch.is_control() {
                        continue;
                    }
                    let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                    if w + cw > avail {
                        truncated = true;
                        break;
                    }
                    w += cw;
                    out.push(ch);
                }
                if truncated && avail >= 2 {
                    while UnicodeWidthStr::width(out.as_str()) + 1 > avail {
                        if out.pop().is_none() {
                            break;
                        }
                    }
                    out.push(if self.ascii { '~' } else { '…' });
                }
                if !out.is_empty() {
                    row.push_surface(&out, line_surface, Some(role.into()), false, false);
                    let filled = used + UnicodeWidthStr::width(out.as_str());
                    if line_surface == Surface::ActiveLine && filled < width {
                        row.push_surface(
                            &" ".repeat(width - filled),
                            line_surface,
                            None,
                            false,
                            false,
                        );
                    }
                }
            } else if line_surface == Surface::ActiveLine && used < width {
                row.push_surface(&" ".repeat(width - used), line_surface, None, false, false);
            }
        }
    }
    /// Show a pending AI completion at the cursor without touching the buffer:
    /// the first line at the cursor, further lines as virtual rows below it
    /// (the code underneath moves down while the suggestion is shown).
    fn ghost_text(&self, frame: &mut Frame, width: usize) {
        let Some(s) = &self.assistant.suggestion else {
            return;
        };
        let state = self.editor().state();
        if s.offset != state.cursor() || s.path.as_deref() != state.path() {
            return;
        }
        let Some((x, y)) = frame.cursor else { return };
        let y = usize::from(y);
        let tab = " ".repeat(self.config.tab_width.max(1));
        let mut lines = s.text.split('\n');
        let first = lines.next().unwrap_or("");
        let rest: Vec<&str> = lines.collect();
        let body = frame.rows.len();
        let Some(row) = frame.rows.get(y).filter(|_| y < body) else {
            return;
        };
        let gutter = gutter_width(row);
        let shown = rest.len().min(body.saturating_sub(y + 1)).min(16);
        let hidden = rest.len() - shown;
        let mut ghost = first.replace('\t', &tab);
        if hidden > 0 && shown == 0 {
            ghost.push_str(&format!(" … (+{hidden} lines)"));
        }
        frame.rows[y] = insert_at(&frame.rows[y], usize::from(x), &sanitize(&ghost), width);
        if shown == 0 {
            return;
        }
        let mut virtual_rows = Vec::with_capacity(shown);
        for (i, line) in rest[..shown].iter().enumerate() {
            let mut text = line.replace('\t', &tab);
            if i + 1 == shown && hidden > 0 {
                text.push_str(&format!(" … (+{hidden} lines)"));
            }
            let blank = Row::default();
            let mut row = insert_at(&blank, gutter, &sanitize(&text), width);
            if text.is_empty() {
                row = insert_at(&blank, gutter, " ", width);
            }
            virtual_rows.push(row);
        }
        let at = y + 1;
        frame.rows.splice(at..at, virtual_rows);
        // Keep the frame height: drop the text rows pushed below the view.
        frame.rows.drain(body..body + shown);
    }
    /// Colours for the screen writer: theme, `[ui.colors]` and transparency.
    pub fn look(&self) -> Look {
        let mut look = Look::new(match self.config.theme.as_str() {
            "dark" | "obsidian-amber" => Theme::Dark,
            "light" => Theme::Light,
            _ => Theme::Mono,
        });
        for (name, colour) in &self.user.ui.colors {
            if let Some(rgb) = parse_hex(colour) {
                look.tokens.set(name, rgb);
            }
        }
        look.transparent = self.user.ui.transparent;
        look
    }
    /// Open files, above the editor only (`x0` is the editor's first column),
    /// with the version at the right edge when there is room.
    fn draw_tabs(&mut self, x0: usize, width: usize) -> Row {
        let mut name_counts: BTreeMap<String, usize> = BTreeMap::new();
        let base_name = |path: Option<&Path>| {
            path.and_then(Path::file_name)
                .map_or("[untitled]".to_string(), |n| {
                    n.to_string_lossy().into_owned()
                })
        };
        for doc in &self.documents {
            *name_counts
                .entry(base_name(doc.editor().state().path()))
                .or_default() += 1;
        }
        let tab_label = |doc: &TuiEditor| -> String {
            let path = doc.editor().state().path();
            let bn = base_name(path);
            if name_counts.get(&bn).copied().unwrap_or(0) > 1 {
                if let Some(parent) = path.and_then(Path::parent).and_then(Path::file_name) {
                    return format!("{}/{bn}", parent.to_string_lossy());
                }
            }
            bn
        };
        let mut row = Row::default();
        let mut x = 0usize;
        self.hits.tabs.clear();
        let total = self.documents.len();
        let max_visible = (width / 18).max(1);
        let mut first = (self.active + 1).saturating_sub(max_visible);
        if first + max_visible > total {
            first = total.saturating_sub(max_visible);
        }
        for (i, doc) in self.documents.iter().enumerate().skip(first) {
            let active = !self.binary_active && i == self.active;
            let modified = doc.editor().state().is_modified();
            let name = chrome::clip_name(&tab_label(doc), 32.min(width.saturating_sub(5).max(4)));
            let mark = if modified { " ●" } else { "" };
            let close = if active { " ×" } else { "" };
            let core = 1 + chrome::cells(&name) + chrome::cells(mark);
            if x + core > width {
                break;
            }
            let style = Some(Paint::from(if active { Role::Accent } else { Role::Muted }));
            row.push_surface(" ", Surface::Default, None, false, false);
            row.push_surface(&name, Surface::Default, style, active, active);
            row.push_surface(
                mark,
                Surface::Default,
                Some(Role::Warning.into()),
                false,
                false,
            );
            if let Some(area) = Area::new(x0 + x, 0, core, 1) {
                self.hits.tabs.push((area, TabHit::Doc(i)));
            }
            x += core;
            let close_w = chrome::cells(close);
            if close_w > 0 && x + close_w <= width {
                row.push_surface(
                    close,
                    Surface::Default,
                    Some(Role::Muted.into()),
                    false,
                    false,
                );
                if let Some(area) = Area::new(x0 + x, 0, close_w, 1) {
                    self.hits.tabs.push((area, TabHit::CloseDoc(i)));
                }
                x += close_w;
            }
            if x + 2 <= width {
                row.push_surface("  ", Surface::Default, None, false, false);
                x += 2;
            }
        }
        if let Some(view) = &self.binary {
            let name = view
                .path()
                .file_name()
                .map_or("binary".into(), |n| n.to_string_lossy());
            let mark = if view.file.is_modified() { " ●" } else { "" };
            let tab = format!(" [BIN] {name}{mark} ");
            let w = chrome::cells(&tab);
            if x + w <= width {
                let active = self.binary_active;
                let style = if active { Role::Accent } else { Role::Ai };
                row.push_surface(&tab, Surface::Default, Some(style.into()), active, false);
                if let Some(area) = Area::new(x0 + x, 0, w, 1) {
                    self.hits.tabs.push((area, TabHit::Binary));
                }
                x += w;
            }
        }
        let version = format!("EmbedIDE {} ", env!("CARGO_PKG_VERSION"));
        let version_w = chrome::cells(&version);
        if x + version_w + 2 <= width {
            row.push_surface(
                &" ".repeat(width - x - version_w),
                Surface::Default,
                None,
                false,
                false,
            );
            row.push_surface(
                &version,
                Surface::Default,
                Some(Role::Muted.into()),
                false,
                false,
            );
        }
        row
    }
    /// Compose an adaptive bounded frame, reusing the editor's cached grapheme layout.
    pub fn frame(&mut self) -> Result<Frame, FrontendError> {
        let width = usize::from(self.size.0.min(1024)).saturating_sub(1);
        let height = usize::from(self.size.1.min(256));
        self.hits = Hits::default();
        self.validate_popup();
        let position = self.editor().state().position();
        let (line, column) = position.map_or((0, 0), |p| (p.line, p.scalar_column));
        self.status_news.observe(
            &self.notification,
            &self.documents[self.active].session.message,
            (self.active, line, column),
        );
        if height < 6 || width < 12 {
            self.documents[self.active].size = self.size;
            let mut frame = self.documents[self.active].frame()?;
            if let Some(dialog) = &self.dialog {
                if let Some(row) = frame.rows.last_mut() {
                    *row = layout::label(
                        &format!(
                            "{} (Esc cancels)",
                            match dialog {
                                Dialog::Confirm { text, .. } => text,
                                Dialog::Input { label, .. } => label,
                                Dialog::Palette { query, .. } => query,
                            }
                        ),
                        width,
                        true,
                    );
                }
                frame.cursor = None;
            }
            return Ok(frame);
        }
        let columns = width + 1;
        // Everything but the tab strip (row 0) and the status line.
        let area = height - 2;
        let bottom_focus = matches!(self.focus, Focus::Panel | Focus::Terminal);
        let open = self.drawer_open || bottom_focus;
        let panel_height = if !self.panel_visible {
            0
        } else if bottom_focus && (height < 16 || width < 60) {
            area
        } else if height < 16 {
            0
        } else if !open {
            1
        } else if self.panel == Panel::Terminal && (self.focus == Focus::Terminal) {
            (area / 2).clamp(6, 24)
        } else {
            (area / 3).clamp(4, 10)
        };
        let editor_height = area - panel_height;
        // Wide: explorer about a fifth, AI about a quarter, the editor the rest.
        let side_width = if !self.explorer_visible || width < 80 {
            0
        } else if columns >= 140 {
            (columns / 5).clamp(28, 40)
        } else {
            (columns / 5).clamp(22, 28)
        };
        let ai_width = if !self.assistant_visible || width < 100 {
            0
        } else if columns >= 140 {
            (columns / 4).clamp(36, 64)
        } else {
            // Medium terminals keep chat replies readable.
            (columns / 3).clamp(30, 38)
        };
        let overlay_tree =
            self.explorer_visible && self.focus == Focus::Explorer && side_width == 0;
        let overlay_ai = self.focus == Focus::Assistant && ai_width == 0;
        let mut cursor = None;
        self.hits.bottom = Area::new(0, 1 + editor_height, width, panel_height);
        // The side panels start next to the tabs and end with the editor.
        let block = editor_height + 1;
        let mut rows = Vec::with_capacity(height);
        if overlay_tree {
            self.hits.tree = Area::new(0, 0, width, block);
            rows.extend(self.draw_tree(width, block));
        } else if overlay_ai {
            self.hits.assistant = Area::new(0, 0, width, block);
            let (mut ai, ai_cursor) = self.assistant.rows(width, block, true);
            for row in &mut ai {
                chrome::asciify(row, self.ascii);
            }
            cursor = ai_cursor;
            rows.extend(ai);
        } else {
            let left = if side_width > 0 { side_width + 1 } else { 0 };
            let right = if ai_width > 0 { ai_width + 1 } else { 0 };
            let editor_width = width.saturating_sub(left + right);
            let mut editor_rows = Vec::new();
            if editor_height > 0 {
                self.hits.tree = Area::new(0, 0, side_width, block);
                self.hits.editor = Area::new(left, 1, editor_width, editor_height);
                self.hits.assistant = Area::new(left + editor_width + 1, 0, ai_width, block);
                self.documents[self.active].size =
                    ((editor_width + 1) as u16, editor_height as u16);
                let (matching_bracket, search_pattern, search_info) = {
                    let st = self.documents[self.active].editor().state();
                    (
                        st.matching_bracket_pair(),
                        st.last_search_pattern().map(str::to_string),
                        st.last_search_info(),
                    )
                };
                let opts = layout::ComposeOptions {
                    compact_footer: true,
                    min_gutter_digits: 3,
                    relative_line_numbers: self.user.editor.relative_line_numbers,
                    active_line_highlight: true,
                    matching_bracket,
                    search_pattern: search_pattern.as_deref(),
                    search_info,
                    gutter_divider: true,
                    no_footer: true,
                    blank_past_end: true,
                    ascii: self.ascii,
                };
                let mut frame = self.documents[self.active].frame_with(&opts)?;
                self.annotate_diagnostics(&mut frame, editor_width);
                self.ghost_text(&mut frame, editor_width);
                if self.binary_active {
                    if let Some(view) = &mut self.binary {
                        frame.rows = view.rows(editor_width, editor_height);
                        frame.cursor = None;
                    }
                }
                if self.focus == Focus::Editor {
                    cursor = frame.cursor.map(|(x, y)| (x + left as u16, y + 1));
                }
                editor_rows = frame.rows;
            }
            let mut tabs = self.draw_tabs(left, editor_width);
            chrome::asciify(&mut tabs, self.ascii);
            let tree = if side_width > 0 {
                self.draw_tree(side_width, block)
            } else {
                Vec::new()
            };
            let (mut ai, ai_cursor) = if ai_width > 0 {
                self.assistant
                    .rows(ai_width, block, self.focus == Focus::Assistant)
            } else {
                (Vec::new(), None)
            };
            for row in &mut ai {
                chrome::asciify(row, self.ascii);
            }
            if let Some((x, y)) = ai_cursor {
                cursor = Some((x + (left + editor_width + 1) as u16, y));
            }
            let mut tree = tree.into_iter();
            let mut ai = ai.into_iter();
            let mut editor_rows = std::iter::once(tabs).chain(editor_rows);
            let divider = if self.ascii { "|" } else { "│" };
            let role = |focused: bool| {
                Some(Paint::from(if focused {
                    Role::Accent
                } else {
                    Role::Border
                }))
            };
            for _ in 0..block {
                let mut row = Row::default();
                if side_width > 0 {
                    let mut t = tree.next().unwrap_or_default();
                    pad(&mut t, side_width);
                    row.runs.extend(t.runs);
                    row.push_styled(divider, false, role(self.focus == Focus::Explorer));
                }
                let mut e = editor_rows.next().unwrap_or_default();
                if ai_width > 0 {
                    pad(&mut e, editor_width);
                }
                row.runs.extend(e.runs);
                if ai_width > 0 {
                    row.push_styled(divider, false, role(self.focus == Focus::Assistant));
                    row.runs.extend(ai.next().unwrap_or_default().runs);
                }
                rows.push(row);
            }
        }
        rows.resize_with(block, Row::default);
        if let (Some(popup), Some(area), Some((x, y))) = (&self.popup, self.hits.editor, cursor) {
            self.hits.popup = draw_popup(popup, area, (x, y), &mut rows, self.ascii);
        }
        if let (Some(card), Some(area)) = (&self.hover_card, self.hits.editor) {
            if card.doc == self.active && card.cursor == self.editor().state().cursor() {
                draw_hover_card(&card.text, area, card.anchor, &mut rows, self.ascii);
            }
        }
        if panel_height > 1 && self.panel == Panel::Terminal {
            let (term_rows, term_cursor) = self.draw_terminal(width, panel_height);
            if let Some((x, y)) = term_cursor {
                cursor = Some((x, y + block as u16));
            }
            rows.extend(term_rows);
        } else if panel_height > 0 {
            let panel_rows = self.draw_panel(width, panel_height);
            rows.extend(panel_rows);
        }
        let (status, command_cursor) = self.draw_status_bar(width);
        if let Some(x) = command_cursor {
            cursor = Some((x, rows.len() as u16));
        }
        rows.push(status);
        if let Some(dialog) = &self.dialog {
            cursor = None;
            let mut overlay = Vec::new();
            match dialog {
                Dialog::Palette { query, selected } => {
                    overlay.push(dialog_row(
                        &format!(" COMMANDS > {query}_  (Enter execute, Esc cancel)"),
                        width,
                        Some(Role::Accent),
                        true,
                    ));
                    let choices = self.choices(query);
                    let available = height.saturating_sub(4);
                    let first = selected.saturating_sub(available.saturating_sub(1));
                    for (i, (_, label)) in choices.iter().enumerate().skip(first).take(available) {
                        overlay.push(dialog_row(
                            &format!(" {} {label}", if i == *selected { "▸" } else { " " }),
                            width,
                            None,
                            i == *selected,
                        ));
                    }
                    if choices.is_empty() {
                        overlay.push(dialog_row(
                            " No matching commands or configured targets",
                            width,
                            Some(Role::Muted),
                            false,
                        ));
                    }
                }
                Dialog::Input { label, text, .. } => {
                    overlay.push(dialog_row(
                        &format!(" {label}"),
                        width,
                        Some(Role::Accent),
                        false,
                    ));
                    overlay.push(dialog_row(&format!(" > {text}_"), width, None, false));
                }
                Dialog::Confirm { text, .. } => {
                    overlay.push(dialog_row(
                        " CONFIRM | y accepts | n / Esc cancels",
                        width,
                        Some(Role::Warning),
                        true,
                    ));
                    let mut line = String::new();
                    for word in text.split_whitespace() {
                        if UnicodeWidthStr::width(line.as_str()) + UnicodeWidthStr::width(word) + 1
                            > width
                            && !line.is_empty()
                        {
                            overlay.push(dialog_row(&line, width, None, false));
                            line.clear();
                        }
                        line.push_str(word);
                        line.push(' ');
                    }
                    if !line.is_empty() {
                        overlay.push(dialog_row(&line, width, None, false));
                    }
                }
            }
            for (i, mut row) in overlay
                .into_iter()
                .take(height.saturating_sub(2))
                .enumerate()
            {
                chrome::asciify(&mut row, self.ascii);
                rows[i + 1] = row;
            }
        }
        Ok(Frame {
            rows,
            cursor,
            size: self.size,
            insert: self.editor().input().mode() == embedide_editor::vim::Mode::Insert,
        })
    }
}
/// Terminal history keys. Shift+PageUp starts scrolling back (when there is
/// history); while scrolled, Shift+PageUp/PageDown move a page, Shift+Up/Down
/// a line, Shift+Home goes to the oldest line and Shift+End back to the live
/// screen. On the live screen every other Shift key still reaches the shell.
/// Returns whether the key was consumed.
fn scrollback_key(t: &mut TerminalPane, key: KeyEvent) -> bool {
    if key.modifiers != KeyModifiers::SHIFT {
        return false;
    }
    let page = t.page().saturating_sub(1).max(1) as isize;
    let scrolled = t.scrolled() > 0;
    match key.code {
        KeyCode::PageUp if scrolled || t.history() > 0 => t.scroll(page),
        KeyCode::PageDown if scrolled => t.scroll(-page),
        KeyCode::Up if scrolled => t.scroll(1),
        KeyCode::Down if scrolled => t.scroll(-1),
        KeyCode::Home if scrolled => t.scroll(isize::MAX),
        KeyCode::End if scrolled => t.scroll_to_live(),
        _ => return false,
    }
    true
}

/// Run a project workspace. Startup performs local metadata and one directory read only.
pub fn run(root: &Path) -> Result<(), FrontendError> {
    run_with(root, None)
}
/// Run a workspace and open `file` (from `embed <file>`) in the editor first.
pub fn run_with(
    root: &Path,
    file: Option<&embedide_workspace::LaunchFile>,
) -> Result<(), FrontendError> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(FrontendError::NeedsTerminal);
    }
    if std::env::var_os("TERM").is_some_and(|term| term == "dumb") {
        return Err(service_error("TERM=dumb cannot run workspace TUI"));
    }
    let (width, height) = terminal::size()?;
    let mut app = Workspace::open(root, width, height)?;
    if let Some(file) = file {
        app.open_launch_file(file)?;
    }
    let mut guard = guard::TerminalGuard::enter(true)?;
    app.set_keyboard_enhanced(guard.keyboard_enhanced());
    let mut screen = Screen::default();
    let mut dirty = true;
    let outcome: Result<(), FrontendError> = (|| {
        while !app.closed {
            if guard.interrupted() {
                return Err(FrontendError::Interrupted);
            }
            if guard.take_resize() {
                let (width, height) = terminal::size()?;
                app.handle(Event::Resize(width, height));
                dirty = true;
            }
            dirty |= app.tick();
            guard.set_mouse(app.mouse)?;
            if dirty {
                screen.set_look(app.look());
                screen.draw(&app.frame()?, &mut io::stdout())?;
                dirty = false;
            }
            let interval = if app.operation.is_some()
                || app.debug.is_some()
                || app.serial.is_some()
                || app.inventory.is_some()
                || app.assistant.busy()
                || app.terminal.is_some()
                || app.live_check.busy()
                || app.auto_save_due.is_some()
            {
                20
            } else {
                // The Unix resize flag may be the only SIGWINCH path. Keep its
                // latency below a visibly sluggish quarter-second idle poll.
                50
            };
            match guard.poll_input(Duration::from_millis(interval))? {
                guard::PollOutcome::Disconnected => return Err(FrontendError::Interrupted),
                guard::PollOutcome::Timeout => {}
                guard::PollOutcome::Ready => {
                    // `crossterm`'s `use-dev-tty` source treats `Duration::ZERO` as an already-expired
                    // timeout without reading `stdin`; 1 ms enters `read()` immediately when bytes are ready
                    // and drains any remaining buffered events from its parser.
                    while !app.closed
                        && !guard.interrupted()
                        && !guard.stdin_hung_up()
                        && event::poll(Duration::from_millis(1))?
                    {
                        dirty |= app.handle(event::read()?);
                        if let Some(text) = app.take_clipboard() {
                            use std::io::Write;
                            // OSC 52 asks the terminal to put the text on the clipboard.
                            let mut out = io::stdout();
                            out.write_all(
                                osc52(&text.chars().take(100_000).collect::<String>()).as_bytes(),
                            )?;
                            out.flush()?;
                        }
                    }
                }
            }
        }
        Ok(())
    })();
    // Always stop every owned service/child process while the terminal guard is still active,
    // including on SIGHUP/SIGTERM/POLLHUP or I/O errors when the terminal window closes.
    app.shutdown_services();
    outcome
}

impl Workspace {
    /// Terminate every background process and service owned by this workspace.
    fn shutdown_services(&mut self) {
        self.live_check.cancel();
        self.lsp.clear();
        self.operation = None;
        self.serial = None;
        self.debug = None;
        self.terminal = None;
        self.assistant.shutdown();
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.shutdown_services();
    }
}

/// Draw the popup under the cursor (above it when there is more room),
/// returning its screen rectangle, item row count, and first shown index for mouse hit-testing.
fn draw_popup(
    popup: &Popup,
    area: Area,
    cursor: (u16, u16),
    rows: &mut [Row],
    ascii: bool,
) -> Option<(Area, usize, usize)> {
    let (x, y) = (usize::from(cursor.0), usize::from(cursor.1));
    let (top, bottom) = (usize::from(area.y), usize::from(area.y + area.height));
    let (left, width) = (usize::from(area.x), usize::from(area.width));
    let below = bottom.saturating_sub(y + 1);
    let above = y.saturating_sub(top);
    let has_doc = popup.chosen().is_some_and(|c| {
        let doc = c.documentation.as_deref().unwrap_or("");
        let sig = c.signature.as_deref().unwrap_or("");
        !doc.trim().is_empty() || (!sig.trim().is_empty() && sig.trim() != c.detail.trim())
    });
    let doc_extra = if has_doc { 3 } else { 0 };
    let wanted = popup.shown.len().min(popup::VISIBLE) + 1 + doc_extra;
    let room = if below >= wanted || below >= above {
        below
    } else {
        above
    };
    let (mut lines, w) = popup.rows(room, width);
    for line in &mut lines {
        chrome::asciify(line, ascii);
    }
    if lines.is_empty() {
        return None;
    }
    let word = UnicodeWidthStr::width(popup.query());
    let column = x
        .saturating_sub(word)
        .max(left)
        .min(left + width.saturating_sub(w));
    let first = if room == below {
        y + 1
    } else {
        y.saturating_sub(lines.len())
    };
    for (i, line) in lines.iter().enumerate() {
        if let Some(row) = rows.get_mut(first + i) {
            *row = popup::overlay(row, column, line, w);
        }
    }
    let item_rows = lines.len().saturating_sub(1);
    let first_index = match popup.selected {
        Some(s) if item_rows > 0 && s >= item_rows => s + 1 - item_rows,
        _ => 0,
    };
    Area::new(column, first, w, lines.len()).map(|a| (a, item_rows, first_index))
}

/// A dialog line over the editor: a popup surface, optionally highlighted.
fn dialog_row(text: &str, width: usize, role: Option<Role>, highlight: bool) -> Row {
    let surface = if highlight && role.is_none() {
        Surface::Selection
    } else {
        Surface::Raised
    };
    // `label` keeps control and bidirectional characters visible as escapes.
    let mut row = layout::label(text, width, highlight);
    for run in &mut row.runs {
        run.surface = surface;
        run.style = role.map(Paint::from);
    }
    let used: usize = row.runs.iter().map(|r| chrome::cells(&r.text)).sum();
    row.push_full(
        &" ".repeat(width.saturating_sub(used)),
        highlight,
        None,
        surface,
        false,
        false,
        None,
    );
    row
}

fn draw_hover_card(text: &str, area: Area, anchor: (u16, u16), rows: &mut [Row], ascii: bool) {
    let max_w = usize::from(area.width).min(72);
    let max_lines = usize::from(area.height).min(10).saturating_sub(2);
    if max_w < 12 || max_lines == 0 {
        return;
    }
    let inner = max_w - 2;
    let mut wrapped: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        let mut cur = String::new();
        let mut used = 0usize;
        for ch in line.chars() {
            if ch.is_control() {
                continue;
            }
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + cw > inner {
                wrapped.push(std::mem::take(&mut cur));
                used = 0;
                if wrapped.len() >= max_lines {
                    break;
                }
            }
            cur.push(ch);
            used += cw;
        }
        if !cur.is_empty() && wrapped.len() < max_lines {
            wrapped.push(cur);
        }
        if wrapped.len() >= max_lines {
            break;
        }
    }
    if wrapped.is_empty() {
        return;
    }
    let box_w = wrapped
        .iter()
        .map(|l| UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(10)
        .min(inner)
        + 2;
    let h = wrapped.len() + 2;
    let col =
        usize::from(area.x + anchor.0).min(usize::from(area.x + area.width).saturating_sub(box_w));
    let below =
        usize::from(area.y + area.height).saturating_sub(usize::from(area.y + anchor.1) + 1);
    let top = if below >= h {
        usize::from(area.y + anchor.1) + 1
    } else {
        usize::from(area.y + anchor.1)
            .saturating_sub(h)
            .max(usize::from(area.y))
    };
    let border_line = "─".repeat(box_w.saturating_sub(2));
    let paint = |mut row: Row| {
        chrome::asciify(&mut row, ascii);
        row
    };
    let mut top_r = Row::default();
    top_r.push_surface(
        &format!("┌{border_line}┐"),
        Surface::Raised,
        Some(Role::Border.into()),
        false,
        false,
    );
    let mut bot_r = Row::default();
    bot_r.push_surface(
        &format!("└{border_line}┘"),
        Surface::Raised,
        Some(Role::Border.into()),
        false,
        false,
    );
    if let Some(row) = rows.get_mut(top) {
        *row = popup::overlay(row, col, &paint(top_r), box_w);
    }
    for (i, line) in wrapped.iter().enumerate() {
        let mut r = Row::default();
        r.push_surface(
            "│",
            Surface::Raised,
            Some(Role::Border.into()),
            false,
            false,
        );
        r.push_surface(
            &popup::fit(line, box_w - 2),
            Surface::Raised,
            None,
            false,
            false,
        );
        r.push_surface(
            "│",
            Surface::Raised,
            Some(Role::Border.into()),
            false,
            false,
        );
        if let Some(row) = rows.get_mut(top + 1 + i) {
            *row = popup::overlay(row, col, &paint(r), box_w);
        }
    }
    if let Some(row) = rows.get_mut(top + 1 + wrapped.len()) {
        *row = popup::overlay(row, col, &paint(bot_r), box_w);
    }
}

fn apply_manifest_debug(
    debug: &mut embedide_core::config::DebugConfig,
    manifest: Option<&Manifest>,
) {
    let Some(md) = manifest.and_then(Manifest::debug_settings) else {
        return;
    };
    if let Some(gdb) = md.gdb {
        debug.gdb = gdb;
    }
    if let Some(mode) = md.mode {
        debug.mode = mode;
    }
    if let Some(remote) = md.remote {
        debug.remote = remote;
    }
    if let Some(openocd) = md.openocd {
        debug.openocd = Some(openocd);
    }
    if !md.configs.is_empty() {
        debug.configs = md.configs;
    }
    if let Some(qemu) = md.qemu {
        debug.qemu = Some(qemu);
    }
    if !md.qemu_args.is_empty() {
        debug.qemu_args = md.qemu_args;
    }
    if let Some(elf) = md.elf {
        debug.elf = elf;
    }
    if let Some(timeout) = md.timeout_secs {
        debug.timeout_secs = timeout.clamp(1, 120);
    }
}

fn collect_workspace_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = entries.filter_map(Result::ok).collect();
        children.sort_by_key(|e| e.file_name());
        for entry in children {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(
                name_str.as_ref(),
                ".git" | "target" | "node_modules" | ".embedide-build"
            ) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                out.push(path);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out
}

fn fallback_project_search(
    root: &Path,
    query: &str,
    ignore_case: bool,
    limit: usize,
) -> Vec<Diagnostic> {
    let needle = if ignore_case {
        query.to_lowercase()
    } else {
        query.to_string()
    };
    let mut out = Vec::new();
    for path in collect_workspace_files(root, 2000) {
        if out.len() >= limit {
            break;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > 512 * 1024 || embedide_core::binary::looks_binary(&path) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            let hay = if ignore_case {
                line.to_lowercase()
            } else {
                line.to_string()
            };
            if let Some(pos) = hay.find(&needle) {
                let col = hay[..pos].chars().count() + 1;
                out.push(Diagnostic {
                    severity: "match".into(),
                    message: line.trim_end().chars().take(240).collect(),
                    file: Some(path.clone()),
                    line: i + 1,
                    column: col,
                    code: None,
                    source: "search".into(),
                });
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out
}

fn fuzzy_score(text: &str, query_lower: &str) -> Option<i32> {
    let t = text.to_lowercase();
    let mut t_chars = t.char_indices().peekable();
    let mut score = 0i32;
    let mut prev_pos: Option<usize> = None;
    for qc in query_lower.chars() {
        let mut found = None;
        for (idx, tc) in t_chars.by_ref() {
            if tc == qc {
                found = Some(idx);
                break;
            }
        }
        let pos = found?;
        if let Some(prev) = prev_pos {
            if pos == prev + 1 {
                score += 8;
            } else {
                score -= 1;
            }
        }
        if pos == 0
            || t.as_bytes()
                .get(pos.saturating_sub(1))
                .is_some_and(|b| matches!(b, b' ' | b'_' | b'-' | b'/' | b':'))
        {
            score += 12;
        }
        prev_pos = Some(pos);
    }
    Some(score)
}

fn split_escaped_slash(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'/' {
            out.push(&input[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    out.push(&input[start..]);
    out
}

fn word_under_cursor(state: &embedide_editor::EditorState) -> Option<String> {
    let cursor = state.cursor();
    let lr = state.line_range(state.position().ok()?.line)?;
    let line = state.buffer().slice(lr.clone()).ok()?;
    let rel = cursor.saturating_sub(lr.start).min(line.len());
    let is_id = |c: char| c.is_alphanumeric() || c == '_';
    let start = line[..rel]
        .char_indices()
        .rev()
        .find(|&(_, c)| !is_id(c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = line[rel..]
        .find(|c| !is_id(c))
        .map_or(line.len(), |i| rel + i);
    (start < end).then(|| line[start..end].to_string())
}

/// Assembly completion: labels of the file, then the dialect's mnemonics
/// (branches marked), directives and registers, then other words.
fn asm_candidates(
    dialect: embedide_editor::asm::Dialect,
    labels: Vec<embedide_editor::asm::Label>,
    words: Vec<Candidate>,
) -> Vec<Candidate> {
    let item = |label: &str, kind: &str, detail: String, sort: &str| Candidate {
        kind: kind.into(),
        detail,
        sort: sort.into(),
        ..Candidate::word(label)
    };
    let mut items: Vec<Candidate> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for l in labels {
        if seen.insert(l.name.clone()) {
            items.push(item(&l.name, "label", format!("line {}", l.line + 1), "0"));
        }
    }
    for m in dialect.mnemonics() {
        let (kind, detail) = if dialect.is_branch(m) {
            ("branch", dialect.name().to_string())
        } else {
            ("instruction", dialect.name().to_string())
        };
        if seen.insert(m.to_string()) {
            items.push(item(m, kind, detail, "1"));
        }
    }
    for d in dialect.directives() {
        if seen.insert(d.to_string()) {
            items.push(item(d, "directive", String::new(), "2"));
        }
    }
    for r in dialect.registers() {
        if seen.insert(r.clone()) {
            items.push(item(&r, "register", String::new(), "3"));
        }
    }
    items.extend(words.into_iter().filter(|w| seen.insert(w.label.clone())));
    items
}

/// Identity of a server process: its command line.
fn server_key(server: &embedide_core::config::LspServerConfig) -> String {
    std::iter::once(server.command.as_str())
        .chain(server.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Indentation for a document: the configured width and auto setting; with
/// style `detect` the file's own tabs-or-spaces convention wins.
fn indent_style(config: &NativeConfig, state: &embedide_editor::EditorState) -> IndentStyle {
    let indent = &config.indent;
    let style = IndentStyle::new(indent.width, indent.style == "tabs", indent.auto);
    if indent.style != "detect" {
        return style;
    }
    let buffer = state.buffer();
    let mut end = buffer.byte_len().min(64 * 1024);
    while end > 0 && buffer.char_at(end).is_err() {
        end -= 1;
    }
    let sample = buffer.slice(0..end).unwrap_or_default();
    style.detect(state.path(), &sample)
}

/// Key bindings whose command id does not exist (a typo would otherwise
/// leave the key silently unbound).
fn unknown_key_commands_map(keys: &BTreeMap<String, String>) -> Vec<String> {
    const BUILTIN_ACTIONS: &[&str] = &[
        "palette",
        "save",
        "focus",
        "panel",
        "prev_panel",
        "next_document",
        "prev_document",
        "find_in_file",
        "replace_in_file",
        "goto_definition",
        "jump_back",
        "hover",
        "references",
        "rename_symbol",
        "debug_qemu",
    ];
    keys.iter()
        .filter(|(id, _)| {
            !COMMANDS.iter().any(|(command, _)| command == id)
                && !BUILTIN_ACTIONS.contains(&id.as_str())
        })
        .map(|(id, chord)| {
            format!("Key binding {chord} names unknown command {id:?}; Ctrl+K lists command ids")
        })
        .collect()
}

/// `[ui]` of the user's `config.toml` wins over the project's theme.
fn apply_user_ui(config: &mut NativeConfig, user: &UserConfig) -> Vec<String> {
    if let Some(theme) = &user.ui.theme {
        config.theme.clone_from(theme);
    }
    let mut probe = Look::default().tokens;
    user.ui
        .colors
        .keys()
        .filter(|name| !probe.set(name, (0, 0, 0)))
        .map(|name| {
            format!(
                "config.toml: ui.colors.{} is not a colour name",
                sanitize(name)
            )
        })
        .collect()
}

/// Add the programs the user's own `config.toml` names; project files cannot set them.
/// A language server the project disabled stays disabled.
fn apply_user_native(config: &mut NativeConfig, user: &UserConfig) -> Vec<String> {
    let mut notes = Vec::new();
    let native = &user.native;
    config.tools.extend(native.tools.clone());
    config.environment.extend(native.environment.clone());
    for (language, server) in &native.completion.servers {
        if !core::config::LSP_LANGUAGES.contains(&language.as_str()) {
            notes.push(format!(
                "config.toml: native.completion.servers.{language} is not a supported language"
            ));
        } else if !config.completion.servers.contains_key(language) {
            config.completion.servers.insert(
                language.clone(),
                core::config::LspServerConfig {
                    command: server.command.clone(),
                    args: server.args.clone(),
                    initialization_options: server.initialization_options.clone(),
                },
            );
        }
    }
    config.binary.objdump = native.binary.objdump.clone();
    config.binary.llvm_objdump = native.binary.llvm_objdump.clone();
    notes
}

fn ignored_settings_note(ignored: &[String]) -> Option<String> {
    (!ignored.is_empty()).then(|| {
        format!(
            "Ignored from embedide.json / embedide.local.json (set under [native] in config.toml): {}",
            sanitize(&ignored.join(", "))
        )
    })
}

/// User configuration, project manifest and any problems loading them.
/// Errors never stop the IDE from opening; they appear in Settings.
fn load_configs(root: &Path) -> (UserConfig, Option<Manifest>, Vec<String>) {
    let mut notes = Vec::new();
    let user = UserConfig::load().unwrap_or_else(|e| {
        notes.push(format!("User config ignored: {}", e.0));
        UserConfig::default()
    });
    let manifest = Manifest::load(root).unwrap_or_else(|e| {
        notes.push(format!("embedide.toml ignored: {}", e.0));
        None
    });
    if let Some(ignored) = manifest.as_ref().map(Manifest::ignored_env) {
        if !ignored.is_empty() {
            notes.push(format!(
                "Ignored from embedide.toml (set in your shell): {}",
                sanitize(&ignored.join(", "))
            ));
        }
    }
    (user, manifest, notes)
}

/// Language id from the file extension (for the status bar, AI and compiler lookup).
fn language_of(path: Option<&Path>) -> &'static str {
    let ext = path
        .and_then(Path::extension)
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" => "cpp",
        "rs" => "rust",
        "zig" => "zig",
        "go" => "go",
        "sh" | "bash" | "zsh" | "fish" => "sh",
        "s" | "sx" | "asm" | "nasm" | "inc" => "asm",
        "f" | "for" | "ftn" | "f90" | "f95" | "f03" | "f08" | "f18" | "fpp" => "fortran",
        "r" | "rmd" | "qmd" => "r",
        "toml" => "toml",
        "json" => "json",
        "md" => "markdown",
        "py" => "python",
        "ld" | "lds" => "linker-script",
        "mk" | "mak" => "make",
        _ if path
            .and_then(Path::file_name)
            .is_some_and(|n| n == "Makefile" || n == "makefile" || n == "GNUmakefile") =>
        {
            "make"
        }
        _ if path
            .and_then(Path::file_name)
            .is_some_and(|n| n == "CMakeLists.txt") =>
        {
            "cmake"
        }
        _ => embedide_editor::syntax::Language::detect(path, "").id(),
    }
}

fn sanitize(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn pad(row: &mut Row, width: usize) {
    let used: usize = row
        .runs
        .iter()
        .map(|r| UnicodeWidthStr::width(r.text.as_str()))
        .sum();
    if used < width {
        row.push(&" ".repeat(width - used), false);
    } else if used > width {
        *row = insert_at(row, width, "", width);
    }
}

/// Insert `text` (shown in inverse video) at display column `col`, truncating at `width`.
/// Display cells of the line-number gutter (`" 12│ "` or `" 12 "`) at the start of an editor row.
fn gutter_width(row: &Row) -> usize {
    let text: String = row.runs.iter().map(|r| r.text.as_str()).collect();
    let mut chars = text.chars().peekable();
    let mut cells = 0usize;
    if matches!(chars.peek(), Some('E' | 'W' | 'i')) {
        chars.next();
        cells += 1;
    }
    while matches!(chars.peek(), Some(' ')) {
        chars.next();
        cells += 1;
    }
    let before_digits = cells;
    while matches!(chars.peek(), Some(c) if c.is_ascii_digit()) {
        chars.next();
        cells += 1;
    }
    if cells > before_digits {
        match chars.next() {
            Some('│' | '«' | '|' | '<') => {
                cells += 1;
                if matches!(chars.next(), Some(' ')) {
                    cells += 1;
                }
                return cells;
            }
            Some(' ') => return cells + 1,
            _ => {}
        }
    }
    0
}

fn insert_at(row: &Row, col: usize, text: &str, width: usize) -> Row {
    use unicode_width::UnicodeWidthChar;
    let ghost = (
        Some(super::theme::Role::Ai.into()),
        Some(layout::CellStyle {
            italic: true,
            ..Default::default()
        }),
    );
    fn put(
        out: &mut Row,
        used: &mut usize,
        text: &str,
        selected: bool,
        style: Option<super::theme::Paint>,
        cell: Option<layout::CellStyle>,
        width: usize,
    ) {
        let mut piece = String::new();
        for ch in text.chars() {
            let w = ch.width().unwrap_or(0);
            if *used + w > width {
                break;
            }
            piece.push(ch);
            *used += w;
        }
        if !piece.is_empty() {
            out.push_attrs(&piece, selected, style, cell);
        }
    }
    let mut out = Row::default();
    let mut used = 0;
    let mut inserted = false;
    'runs: for run in &row.runs {
        let mut piece = String::new();
        for ch in run.text.chars() {
            if !inserted && used >= col {
                if !piece.is_empty() {
                    out.push_full(
                        &std::mem::take(&mut piece),
                        run.selected,
                        run.style,
                        run.surface,
                        run.bold,
                        run.underline,
                        run.cell,
                    );
                }
                // AI suggestions: signal-ai italics, never mistaken for your code.
                put(&mut out, &mut used, text, false, ghost.0, ghost.1, width);
                inserted = true;
            }
            let w = ch.width().unwrap_or(0);
            if used + w > width {
                if !piece.is_empty() {
                    out.push_full(
                        &piece,
                        run.selected,
                        run.style,
                        run.surface,
                        run.bold,
                        run.underline,
                        run.cell,
                    );
                }
                break 'runs;
            }
            piece.push(ch);
            used += w;
        }
        if !piece.is_empty() {
            out.push_full(
                &piece,
                run.selected,
                run.style,
                run.surface,
                run.bold,
                run.underline,
                run.cell,
            );
        }
    }
    if !inserted && !text.is_empty() {
        if used < col {
            let gap = " ".repeat(col - used);
            put(&mut out, &mut used, &gap, false, None, None, width);
        }
        put(&mut out, &mut used, text, false, ghost.0, ghost.1, width);
    }
    out
}

/// Semantic colour of a build-output or problems line: compiler errors red,
/// warnings amber, a finished build green or red. Other lines keep the ink.
fn panel_role(line: &str) -> Option<super::theme::Role> {
    use super::theme::Role;
    let lower = line.to_lowercase();
    if let Some(rest) = lower.strip_prefix("finished: exit=") {
        return Some(if rest.starts_with("some(0)") {
            Role::Success
        } else {
            Role::Error
        });
    }
    let has = |word: &str| {
        lower.match_indices(word).any(|(i, _)| {
            let before = lower[..i].chars().next_back();
            let after = lower[i + word.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric)
                && matches!(after, None | Some(':' | '[' | ' ' | ']'))
        })
    };
    if has("error") || has("fatal error") {
        Some(Role::Error)
    } else if has("warning") {
        Some(Role::Warning)
    } else {
        None
    }
}

fn help_lines(keys: &BTreeMap<String, String>, keyboard_enhanced: bool) -> Vec<String> {
    let mode: &[&str] = if keyboard_enhanced {
        &["        Kitty keyboard protocol active: a held digit is seen, so Alt+digit+Delete hides panels"]
    } else {
        &[
            "        This terminal cannot report a held key, so the Delete chord is unavailable: use",
            "        :hide_explorer :hide_assistant :hide_terminal (or bind them in embedide.json",
            "        \"native\": {\"keys\": {\"hide_terminal\": \"alt+6\"}}) to hide a panel",
        ]
    };
    let mut lines: Vec<String> = [
        "PANELS  Alt+1 explorer | Alt+2 AI assistant | Alt+3 terminal (press again to return to the editor; Ctrl+Alt works too)",
        "        Hold Alt and the digit and press Delete (Alt+1+Delete …) to hide that panel; its state is kept",
        "        No Alt (the FreeBSD console has none)? In Normal mode: Space 1/2/3 open the panels, Space E/A/T hide them;",
        "        Ctrl+] moves focus on from any panel, the shell included",
    ]
    .iter()
    .chain(mode)
    .chain(&[
        "        F2 show/hide explorer | F4 cycle bottom panels | F6 cycle focus | Ctrl+K command palette",
        "EDITOR  Vim modes: Normal (hjkl w b e 0 $ gg G x dd yy p u Ctrl+R / ? n N v V), Insert (i a o O, Esc),",
        "        Command (:w :q :q! :wq, :<line> go to line, :w <file> / :saveas <file> save as a NEW file (never overwrites),",
        "        plus :build :clean :cancel :e <file> :help :settings :complete :ai <question>). Search: / ? n N",
        "        Leader (Space): e explorer | b build | d debug | t terminal | s serial | f find file",
        "INDENT  Enter keeps the indentation and adds a level after { [ ( (Rust, C, C++, Zig, JS/TS, JSON), : (Python),",
        "        then/do/else/{ (shell), a label (assembly); a typed } ] ) on a blank line aligns with its opener",
        "        Insert: Tab indents (in the leading blanks) or inserts spaces/tab to the next stop; Shift+Tab dedents",
        "        Normal/Visual: Tab / Shift+Tab shift the line(s). Paste is never re-indented",
        "COMPLETE While typing (2+ letters) a popup lists words or language-server items; nothing is selected:",
        "        Down/Ctrl+N, Up/Ctrl+P select, then Tab or Enter accept. Without a selection Tab and Enter work as usual",
        "        Ctrl+Space asks explicitly and selects the first item; Ctrl+E closes keeping Insert; Esc closes and leaves Insert",
        "        Servers: rust-analyzer (Rust), clangd (C/C++), zls (Zig), gopls (Go), pyright/pylsp (Python), fortls (Fortran), R",
        "        LSP: gd/F12 definition | Ctrl+O jump back | K hover | gr/Shift+F12 references | Shift+F6 rename symbol",
        "        Ctrl+S save | Ctrl+F search file | Ctrl+H replace | :%s/a/b/g | Ctrl+Shift+F project search | Ctrl+P find file",
        "        Ctrl+W close | F10/Ctrl+PgDn next tab | Shift+F10/Ctrl+PgUp prev tab | Shift+F4 prev panel | Ctrl+Q quit",
        "        :set rnu/nornu relative line numbers | :set autopairs/noautopairs auto-close brackets & quotes",
        "BUILD   F5 build | F7 cargo check | F8 cancel | F3 problems: j/k select, Enter jumps to the source line",
        "        Compilers come from embedide.toml and config.toml (Settings panel); compilers are downloaded only if your config.toml requires them",
        "TERMINAL Alt+3: your shell in a real pseudo-terminal; all keys go to it except the panel keys (Alt+1/2/3)",
        "        History: Shift+PageUp scrolls back; then Shift+PageUp/PageDown page, Shift+Up/Down line,",
        "        Shift+Home oldest, Shift+End (or typing) back to live. Full-screen programs keep these keys",
        "MOUSE   On by default; :mouse toggles it (or \"mouse\": false in embedide.json native). Click focuses a panel,",
        "        places the cursor, selects / opens explorer rows; the wheel scrolls. Drag in the AI panel selects and copies",
        "        only its text; Shift+drag is the terminal's own selection. AI input: arrows, Home/End, Delete, Up/Down history",
        "AI      Alt+2, then /provider claude-code, codex-cli or antigravity (agy); type a message, Enter sends (only then)",
        "        /file /selection /explain /edit what to change /diff /apply /reject /cancel /help",
        "        Alt+\\ (Insert mode), :complete or /complete: AI suggestion at the cursor; Tab accepts, Esc rejects",
        "AGENT   /agent <task>: Claude Code / Codex CLI edit files and run builds in the project under /policy;",
        "        y/a/n answer approvals, /changes /review /revert, /fix, /cancel stops everything; /skills, /skill <name>",
        "        AI is optional: without a provider the IDE works fully offline. EMBEDIDE_AI_OFFLINE=1 blocks requests",
        "EXPLORER j/k move, Enter/Right open or expand, Left collapse, n file, N dir, R rename, d/Delete delete, . hidden, r refresh, Esc editor",
        "PANEL   j/k scroll, PgUp/PgDn, End follow, / filter, Tab next panel, Esc editor",
        "Debugging, flashing and serial run only from explicit commands (Ctrl+K: debug, flash, serial).",
    ])
    .map(|s| s.to_string())
    .collect();
    if !keys.is_empty() {
        lines.push("Custom bindings from embedide.json keys:".into());
        lines.extend(keys.iter().map(|(id, chord)| format!("  {chord} → {id}")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(row: &Row) -> String {
        row.runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn programs_come_from_user_config_and_a_project_may_only_disable_servers() {
        let user = UserConfig::parse(
            "[native.tools]\nrg = \"/opt/rg\"\n[native.environment]\nCC = \"clang\"\n\
             [native.binary]\nobjdump = \"/opt/objdump\"\n\
             [native.completion.servers.c]\ncommand = \"my-clangd\"\n\
             [native.completion.servers.zig]\ncommand = \"my-zls\"\n",
        )
        .unwrap();
        let mut config = NativeConfig::default();
        config
            .completion
            .servers
            .insert("zig".into(), Default::default());
        assert!(apply_user_native(&mut config, &user).is_empty());
        assert_eq!(config.tools["rg"], "/opt/rg");
        assert_eq!(config.environment["CC"], "clang");
        assert_eq!(config.binary.objdump.as_deref(), Some("/opt/objdump"));
        assert_eq!(config.completion.servers["c"].command, "my-clangd");
        assert_eq!(config.completion.servers["zig"].command, "");
    }

    #[test]
    fn multiline_ghost_text_uses_virtual_rows_and_keeps_the_frame_height() {
        let dir = std::env::temp_dir().join(format!("embedide-ghost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.c");
        std::fs::write(&file, "int add(int a, int b) {\n    \n}\nint z;\n").unwrap();
        let mut ws = Workspace::open(&dir, 80, 20).unwrap();
        ws.open_file(&file).unwrap();
        let editor = &mut ws.documents[ws.active].session.editor;
        editor.set_cursor(28).unwrap();
        let cursor = ws.editor().state().cursor();
        ws.assistant.suggestion = Some(crate::tui::assistant::Suggestion {
            path: Some(file.canonicalize().unwrap()),
            offset: cursor,
            text: "int s = a + b;\n    return s;".into(),
            after: String::new(),
        });
        ws.documents[ws.active].size = (60, 12);
        let mut frame = ws.documents[ws.active].frame().unwrap();
        let height = frame.rows.len();
        ws.ghost_text(&mut frame, 60);
        assert_eq!(frame.rows.len(), height, "the frame keeps its height");
        let rows: Vec<String> = frame.rows.iter().map(text).collect();
        assert!(rows[1].contains("    int s = a + b;"), "{rows:?}");
        assert_eq!(
            rows[2].trim_end(),
            "       return s;",
            "a virtual row after the gutter: {rows:?}"
        );
        assert!(
            rows[3].contains("3 }"),
            "the code below moved down: {rows:?}"
        );
        assert!(
            ws.editor().state().buffer().contents().len() < 40,
            "nothing was inserted"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ghost_text_is_inserted_at_the_cursor_column_and_clipped() {
        let mut row = Row::default();
        row.push("int ", false);
        row.push("x;", true);
        let out = insert_at(&row, 4, "y = ", 80);
        assert_eq!(text(&out), "int y = x;");
        // The ghost text is its own run in the AI colour, in italics.
        assert!(out.runs.iter().any(|r| r.text == "y = "
            && !r.selected
            && r.style == Some(super::super::theme::Role::Ai.into())
            && r.cell.is_some_and(|c| c.italic)));
        assert_eq!(text(&insert_at(&row, 10, "z", 80)), "int x;    z");
        assert_eq!(text(&insert_at(&row, 2, "LONGTEXT", 6)), "inLONG");
        let mut wide = Row::default();
        wide.push("猫猫", false);
        assert_eq!(text(&insert_at(&wide, 2, "!", 80)), "猫!猫");
    }

    #[test]
    fn build_and_problem_lines_get_semantic_colours() {
        use super::super::theme::Role;
        assert_eq!(
            panel_role("main.c:3:5: error: expected ';'"),
            Some(Role::Error)
        );
        assert_eq!(
            panel_role("error[E0308]: mismatched types"),
            Some(Role::Error)
        );
        assert_eq!(panel_role("> error src/main.rs:1:1 bad"), Some(Role::Error));
        assert_eq!(
            panel_role("main.c:9:1: warning: unused x"),
            Some(Role::Warning)
        );
        assert_eq!(
            panel_role("Finished: exit=Some(0), 0.20s, omitted 0 bytes"),
            Some(Role::Success)
        );
        assert_eq!(
            panel_role("Finished: exit=Some(2), 0.20s, omitted 0 bytes"),
            Some(Role::Error)
        );
        assert_eq!(
            panel_role("Finished: exit=None, 0.20s, omitted 0 bytes"),
            Some(Role::Error)
        );
        // Words that merely contain "error" stay plain.
        assert_eq!(panel_role("$ gcc -Werror=format -c errors.c"), None);
        assert_eq!(panel_role("Artifact: build/app"), None);
    }

    #[test]
    fn languages_follow_file_extensions() {
        assert_eq!(language_of(Some(Path::new("a/main.c"))), "c");
        assert_eq!(language_of(Some(Path::new("x.hpp"))), "cpp");
        assert_eq!(language_of(Some(Path::new("start.S"))), "asm");
        assert_eq!(language_of(Some(Path::new("m.f90"))), "fortran");
        assert_eq!(language_of(Some(Path::new("Makefile"))), "make");
        assert_eq!(language_of(None), "text");
    }

    fn press(code: KeyCode, kind: KeyEventKind) -> Event {
        Event::Key(KeyEvent::new_with_kind(
            code,
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            kind,
        ))
    }

    #[test]
    fn held_digit_and_delete_hide_a_panel_and_keep_its_state() {
        let dir = std::env::temp_dir().join(format!("embed-ws-hide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.set_keyboard_enhanced(true);
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Press));
        assert_eq!(ws.focus(), Focus::Assistant);
        for ch in "unsent draft".chars() {
            ws.handle(Event::Key(KeyEvent::new(
                KeyCode::Char(ch),
                KeyModifiers::NONE,
            )));
        }
        // Holding 2 (press, auto-repeat) and pressing Delete hides the AI panel.
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Press));
        assert_eq!(
            ws.focus(),
            Focus::Editor,
            "second press returns to the editor"
        );
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Repeat));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(!ws.assistant_visible);
        assert_eq!(ws.focus(), Focus::Editor);
        ws.handle(press(KeyCode::Delete, KeyEventKind::Release));
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Release));
        // Reopening restores the unsent input.
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Press));
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Release));
        assert!(ws.assistant_visible);
        assert_eq!(ws.focus(), Focus::Assistant);
        assert_eq!(ws.assistant.input, "unsent draft");
        // Released digit, then Ctrl+Alt+Delete: separate presses never hide.
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(ws.assistant_visible);
        // Explorer: same chord with 1.
        ws.handle(press(KeyCode::Char('1'), KeyEventKind::Press));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(!ws.explorer_visible);
        ws.handle(press(KeyCode::Char('1'), KeyEventKind::Release));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_terminals_hide_panels_with_alt_digit_delete_and_ignore_intervening_keys() {
        let dir = std::env::temp_dir().join(format!("embed-ws-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.set_keyboard_enhanced(false);
        // Alt+2 followed immediately by Alt+Delete hides AI panel.
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Press));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(!ws.assistant_visible, "Alt+2+Delete must hide AI panel");
        // Alt+1 followed immediately by Alt+Delete hides Explorer.
        ws.handle(press(KeyCode::Char('1'), KeyEventKind::Press));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(!ws.explorer_visible, "Alt+1+Delete must hide Explorer");
        // Alt+3 followed immediately by Alt+Delete hides Terminal / bottom panel.
        ws.handle(press(KeyCode::Char('3'), KeyEventKind::Press));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(!ws.panel_visible, "Alt+3+Delete must hide Terminal panel");
        // Reopen AI, type an intervening key, then Alt+Delete must NOT hide it.
        ws.handle(press(KeyCode::Char('2'), KeyEventKind::Press));
        assert!(ws.assistant_visible);
        ws.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
        )));
        ws.handle(press(KeyCode::Delete, KeyEventKind::Press));
        assert!(ws.assistant_visible, "intervening key clears hide chord");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_progress_animation_renders_spinner_bar_and_phases() {
        let mut st = InstallState::new("zig".into(), 1);
        let conn = st.compact_status();
        assert!(conn.contains("Connecting zig"), "{conn}");
        st.update(
            1,
            1,
            embedide_toolchains::install::Progress {
                name: "zig".into(),
                phase: embedide_toolchains::install::Phase::Downloading,
                downloaded: 25 * 1024 * 1024,
                total: Some(50 * 1024 * 1024),
            },
        );
        let dl = st.compact_status();
        assert!(dl.contains("Downloading zig"), "{dl}");
        assert!(dl.contains("50%"), "{dl}");
        assert!(dl.contains("█") && dl.contains("░"), "{dl}");
        let row = st.render_row(80);
        let rendered: String = row.runs.iter().map(|r| r.text.as_str()).collect();
        assert!(
            rendered.contains("Downloading zig") && rendered.contains("50%"),
            "{rendered}"
        );
    }

    #[test]
    fn explorer_refresh_keeps_open_directories_selection_and_survives_deletions() {
        let dir = std::env::temp_dir().join(format!("embed-ws-tree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/drivers")).unwrap();
        fs::create_dir_all(dir.join("gone")).unwrap();
        fs::write(dir.join("src/main.c"), "").unwrap();
        fs::write(dir.join("src/drivers/uart.c"), "").unwrap();
        fs::write(dir.join("gone/x.c"), "").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        let root = ws.root.clone();
        let select = |ws: &mut Workspace, rel: &str| {
            ws.selected = ws
                .tree
                .iter()
                .position(|r| r.entry.path == root.join(rel))
                .unwrap();
        };
        for rel in ["gone", "src", "src/drivers"] {
            select(&mut ws, rel);
            ws.toggle_entry().unwrap();
        }
        select(&mut ws, "src/drivers/uart.c");
        fs::remove_dir_all(dir.join("gone")).unwrap();
        fs::write(dir.join("src/new.h"), "").unwrap();
        ws.command("refresh").unwrap();
        let paths: Vec<_> = ws
            .tree
            .iter()
            .map(|r| {
                r.entry
                    .path
                    .strip_prefix(&root)
                    .unwrap()
                    .display()
                    .to_string()
            })
            .collect();
        assert_eq!(
            paths,
            [
                "src",
                "src/drivers",
                "src/drivers/uart.c",
                "src/main.c",
                "src/new.h"
            ],
            "expanded directories stay open; the deleted one is gone"
        );
        assert_eq!(
            ws.tree[ws.selected].entry.path,
            root.join("src/drivers/uart.c")
        );
        // The selected file was deleted: the selection stays in range.
        fs::remove_dir_all(dir.join("src")).unwrap();
        ws.command("refresh").unwrap();
        assert!(ws.tree.is_empty() && ws.selected == 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mouse_clicks_focus_panels_place_the_cursor_and_the_wheel_scrolls() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let dir = std::env::temp_dir().join(format!("embed-ws-mouse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let body: String = (1..=80)
            .map(|i| format!("line {i}\tx\u{4e2d}y\n"))
            .collect();
        fs::write(dir.join("a.c"), &body).unwrap();
        fs::write(dir.join("b.c"), "").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        let click = |column, row| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        let wheel = |down: bool, column, row| {
            Event::Mouse(MouseEvent {
                kind: if down {
                    MouseEventKind::ScrollDown
                } else {
                    MouseEventKind::ScrollUp
                },
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        ws.frame().unwrap();
        // With capture off, clicks are ignored.
        assert!(ws.mouse, "on by default");
        ws.command("mouse").unwrap();
        assert!(!ws.mouse);
        ws.handle(click(2, 1));
        assert_eq!(ws.selected, 0);
        ws.command("mouse").unwrap();
        // Explorer: row 0 is the header, row 1 = a.c, row 2 = b.c.
        ws.handle(click(2, 2));
        assert_eq!((ws.focus(), ws.selected), (Focus::Explorer, 1));
        ws.handle(click(2, 1));
        ws.handle(click(2, 1)); // second click on the selected row opens it
        assert_eq!(
            ws.editor().state().path(),
            Some(ws.root.join("a.c").as_path())
        );
        ws.frame().unwrap();
        let editor = ws.hits.editor.unwrap();
        // Gutter is 3 digits + `│ ` = 6 cells. Line 3 "line 3<tab>x中y": column 10 is
        // the 中 (tab stops at 4 → "line 3" 0..6, tab 6..8, x 8, 中 9..11, y 11).
        ws.handle(click(editor.x + 6 + 10, editor.y + 2));
        assert_eq!(ws.focus(), Focus::Editor);
        let state = ws.editor().state();
        let line = state.line_range(2).unwrap();
        assert_eq!(
            state.cursor() - line.start,
            "line 3\tx".len(),
            "click on 中 selects it"
        );
        // Wheel scrolls viewport by 3 lines while keeping column (clamps cursor only if off-screen).
        let before_col = ws.editor().state().position().unwrap().scalar_column;
        ws.handle(wheel(true, editor.x + 6, editor.y));
        assert_eq!(ws.documents[ws.active].viewport().top, 3);
        assert_eq!(
            ws.editor().state().position().unwrap().scalar_column,
            before_col
        );
        ws.handle(wheel(false, editor.x + 6, editor.y));
        assert_eq!(ws.documents[ws.active].viewport().top, 0);
        // Clicking the bottom panel area while it shows the terminal focuses the shell.
        ws.terminal =
            Some(TerminalPane::spawn("/bin/sh", &dir, &BTreeMap::new(), &[], 10, 80).unwrap());
        ws.panel = Panel::Terminal;
        // Collapsed by default: one row of tabs until it is opened or focused.
        ws.frame().unwrap();
        assert_eq!(ws.hits.bottom.unwrap().height, 1);
        ws.drawer_open = true;
        ws.frame().unwrap();
        let bottom = ws.hits.bottom.unwrap();
        ws.handle(click(bottom.x + 3, bottom.y + 2));
        assert_eq!(ws.focus(), Focus::Terminal);
        ws.command("mouse").unwrap();
        assert!(!ws.mouse);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_binding_to_a_misspelled_command_is_reported_at_startup() {
        let dir = std::env::temp_dir().join(format!("embed-ws-badkey-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("embedide.json"),
            r#"{"native": {"keys": {"biuld": "f12"}}}"#,
        )
        .unwrap();
        let ws = Workspace::open(&dir, 120, 40).unwrap();
        assert!(
            ws.notification().contains("unknown command \"biuld\""),
            "{}",
            ws.notification()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn completion_workspace(
        name: &str,
        files: &[(&str, &str)],
        native: &str,
    ) -> (Workspace, PathBuf) {
        let dir = std::env::temp_dir().join(format!("embed-ws-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            fs::write(dir.join(file), text).unwrap();
        }
        fs::write(
            dir.join("embedide.json"),
            format!(r#"{{"native": {native}}}"#),
        )
        .unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        // Projects cannot name programs: install the mock servers as `config.toml` would.
        let native: serde_json::Value = serde_json::from_str(native).unwrap();
        if let Some(servers) = native["completion"]["servers"].as_object() {
            for (language, server) in servers {
                ws.config.completion.servers.insert(
                    language.clone(),
                    serde_json::from_value(server.clone()).unwrap(),
                );
            }
        }
        (ws, dir)
    }

    fn key(ws: &mut Workspace, code: KeyCode, modifiers: KeyModifiers) {
        ws.handle(Event::Key(KeyEvent::new(code, modifiers)));
    }

    fn buffer(ws: &Workspace) -> String {
        ws.editor().state().buffer().contents()
    }

    fn shown(ws: &Workspace) -> Vec<String> {
        ws.popup
            .as_ref()
            .map(|p| p.shown.iter().map(|&i| p.items[i].label.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn word_completion_opens_while_typing_and_enter_tab_need_a_selection() {
        let (mut ws, dir) = completion_workspace(
            "words",
            &[("notes.txt", "compute counter cobalt")],
            r#"{"completion": {"lsp": false}}"#,
        );
        ws.open_file(Path::new("notes.txt")).unwrap();
        type_keys(&mut ws, "Go");
        type_keys(&mut ws, "c");
        assert!(ws.popup.is_none(), "below min_chars");
        type_keys(&mut ws, "o");
        assert_eq!(shown(&ws), ["cobalt", "compute", "counter"]);
        assert_eq!(ws.popup.as_ref().unwrap().selected, None);
        ws.frame().unwrap();
        // Enter without a selection is a newline; the popup closes.
        key(&mut ws, KeyCode::Enter, KeyModifiers::NONE);
        assert!(ws.popup.is_none());
        assert_eq!(buffer(&ws), "compute counter cobalt\nco\n");
        // Typing narrows; Down selects; Tab accepts and replaces the typed prefix.
        type_keys(&mut ws, "cou");
        // Prefix matches first, then in-order matches (c-o-…-u in "compute").
        assert_eq!(shown(&ws), ["counter", "compute"]);
        key(&mut ws, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ws, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(buffer(&ws), "compute counter cobalt\nco\ncounter");
        assert!(ws.popup.is_none());
        // Ctrl+N / Ctrl+P navigate (Ctrl+P does not open the file finder), Enter accepts.
        type_keys(&mut ws, " co");
        key(&mut ws, KeyCode::Char('n'), KeyModifiers::CONTROL);
        key(&mut ws, KeyCode::Char('n'), KeyModifiers::CONTROL);
        key(&mut ws, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(ws.dialog.is_none());
        key(&mut ws, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(buffer(&ws), "compute counter cobalt\nco\ncounter cobalt");
        // Esc closes the popup and leaves Insert mode, so `Esc :w` saves.
        type_keys(&mut ws, " co");
        assert!(ws.popup.is_some());
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);
        assert!(ws.popup.is_none());
        assert_eq!(ws.editor().input().mode(), Mode::Normal);
        type_keys(&mut ws, ":w\r");
        assert_eq!(
            fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "compute counter cobalt\nco\ncounter cobalt co"
        );
        // The whole Insert session (from `o`), completions included, is one undo step.
        type_keys(&mut ws, "u");
        assert_eq!(buffer(&ws), "compute counter cobalt");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_completion_unicode_words_tab_indent_and_normal_mode() {
        let (mut ws, dir) = completion_workspace(
            "manual",
            &[("u.txt", "数据量 значение zeta")],
            r#"{"completion": {"lsp": false, "auto": false}}"#,
        );
        ws.open_file(Path::new("u.txt")).unwrap();
        // Normal mode: letters are commands, no popup.
        type_keys(&mut ws, "jj");
        assert!(ws.popup.is_none());
        type_keys(&mut ws, "Go");
        // auto=false: typing does not open it; Ctrl+Space does, with the first item selected.
        type_keys(&mut ws, "зн");
        assert!(ws.popup.is_none());
        key(&mut ws, KeyCode::Char(' '), KeyModifiers::CONTROL);
        assert_eq!(shown(&ws), ["значение"]);
        assert_eq!(ws.popup.as_ref().unwrap().selected, Some(0));
        key(&mut ws, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(buffer(&ws), "数据量 значение zeta\nзначение");
        // Wide characters: the popup is drawn at the word start, inside the editor.
        type_keys(&mut ws, " 数");
        key(&mut ws, KeyCode::Char(' '), KeyModifiers::CONTROL);
        let frame = ws.frame().unwrap();
        let (cx, cy) = frame.cursor.unwrap();
        let below = frame.rows[usize::from(cy) + 1]
            .runs
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>();
        assert!(below.contains("▸数据量"), "{below}");
        let prefix: String = below.chars().take_while(|&c| c != '▸').collect();
        assert_eq!(
            UnicodeWidthStr::width(prefix.as_str()),
            usize::from(cx) - 2,
            "popup starts at the word (数 is 2 cells)"
        );
        key(&mut ws, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(buffer(&ws), "数据量 значение zeta\nзначение 数据量");
        // No popup: Tab is indentation again (after text: spaces to the next stop).
        key(&mut ws, KeyCode::Tab, KeyModifiers::NONE);
        // "значение 数据量" is 15 cells: one space reaches column 16.
        assert_eq!(buffer(&ws), "数据量 значение zeta\nзначение 数据量 ");
        // Ctrl+Space in Normal mode explains instead of changing anything.
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut ws, KeyCode::Char(' '), KeyModifiers::CONTROL);
        assert!(
            ws.notification().contains("Insert mode"),
            "{}",
            ws.notification()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn mock_lsp(mode: &str, log: &Path) -> String {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../embedide-core/tests/fixtures/mock_lsp.py");
        serde_json::json!({ "completion": { "servers": { "rust": {
            "command": "python3",
            "args": [script, mode, log]
        }}}})
        .to_string()
    }

    fn tick_until(ws: &mut Workspace, mut done: impl FnMut(&Workspace) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done(ws) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out; {}",
                ws.notification()
            );
            ws.tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn language_server_items_replace_their_range_and_a_crash_falls_back_to_words() {
        let log =
            std::env::temp_dir().join(format!("embed-ws-lsp-log-{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&log);
        let (mut ws, dir) = completion_workspace(
            "lsp",
            &[("m.rs", "fn main() {\n    let primary = 1;\n}\n")],
            &mock_lsp("normal", &log),
        );
        ws.open_file(Path::new("m.rs")).unwrap();
        type_keys(&mut ws, "jo");
        type_keys(&mut ws, "pr");
        // Words first (primary), then the server's items when it is ready.
        assert!(
            ws.notification().contains("Starting python3"),
            "{}",
            ws.notification()
        );
        tick_until(&mut ws, |ws| ws.popup.as_ref().is_some_and(|p| p.semantic));
        assert_eq!(shown(&ws), ["println!", "print_ж"]);
        assert_eq!(ws.popup.as_ref().unwrap().source, "python3");
        // Typing more re-filters the server's list without a new popup.
        type_keys(&mut ws, "i");
        tick_until(&mut ws, |ws| {
            ws.popup.as_ref().is_some_and(|p| p.request.is_none())
        });
        key(&mut ws, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ws, KeyCode::Enter, KeyModifiers::NONE);
        // The server's range covered "pr"; the typed "i" after it is replaced too.
        assert_eq!(
            buffer(&ws),
            "fn main() {\n    let primary = 1;\n    println!()\n}\n"
        );
        // Closing the document tells the server.
        ws.command("close").unwrap();
        ws.dialog = None;
        ws.documents[ws.active].session.editor.save().unwrap();
        ws.close_document();
        drop(ws);
        let methods: Vec<String> = fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|l| {
                serde_json::from_str::<serde_json::Value>(l).ok()?["method"]
                    .as_str()
                    .map(String::from)
            })
            .collect();
        assert!(
            methods.iter().any(|m| m == "textDocument/didClose"),
            "{methods:?}"
        );
        let _ = fs::remove_dir_all(&dir);
        // A crashing server: a clear message, and word completion keeps working.
        let (mut ws, dir) = completion_workspace(
            "lsp-crash",
            &[("m.rs", "fn main() {\n    let primary = 1;\n}\n")],
            &mock_lsp("crash", &log),
        );
        ws.open_file(Path::new("m.rs")).unwrap();
        type_keys(&mut ws, "jo");
        type_keys(&mut ws, "pr");
        tick_until(&mut ws, |ws| {
            ws.notification().contains("completion uses words")
        });
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);
        type_keys(&mut ws, "a pri");
        assert_eq!(shown(&ws).first().map(String::as_str), Some("primary"));
        assert!(!ws.popup.as_ref().unwrap().semantic);
        let _ = fs::remove_file(&log);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_past_a_member_completion_request_still_gets_server_items() {
        let log = std::env::temp_dir().join(format!(
            "embed-ws-lsp-late-log-{}.jsonl",
            std::process::id()
        ));
        let (mut ws, dir) = completion_workspace(
            "lsp-late",
            &[("m.rs", "fn main() {\n    let primary = 1;\n}\n")],
            &mock_lsp("normal", &log),
        );
        ws.open_file(Path::new("m.rs")).unwrap();
        type_keys(&mut ws, "jopr");
        tick_until(&mut ws, |ws| ws.popup.as_ref().is_some_and(|p| p.semantic));
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);
        // "." asks the server; "pr" is typed before its answer is read.
        type_keys(&mut ws, "ox.pr");
        tick_until(&mut ws, |ws| ws.popup.as_ref().is_some_and(|p| p.semantic));
        assert_eq!(shown(&ws), ["println!", "print_ж"]);
        drop(ws);
        let _ = fs::remove_file(&log);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgraded_completion_covers_workspace_symbols_language_builtins_boundary_match_and_backspace()
    {
        let (mut ws, dir) = completion_workspace(
            "upgraded-completion",
            &[
                (
                    "math_mod.f90",
                    "module math_mod\ncontains\n  function compute_trajectory(x)\n  end function\nend module\n",
                ),
                ("main.f90", "program main\n  implicit none\n\nend program\n"),
                ("stats.R", "# stats\n"),
            ],
            r#"{"completion": {"lsp": false}}"#,
        );
        ws.open_file(Path::new("main.f90")).unwrap();
        type_keys(&mut ws, "2jo  ");
        // Boundary/initials match (`ct` or `traj`) finds symbol from sibling Fortran file `math_mod.f90`!
        type_keys(&mut ws, "traj");
        let list = shown(&ws);
        assert!(
            list.contains(&"compute_trajectory".to_string()),
            "sibling Fortran module symbol must appear: {list:?}"
        );
        // Backspace back to empty closes the auto-popup instead of dumping every symbol.
        for _ in 0..4 {
            key(&mut ws, KeyCode::Backspace, KeyModifiers::NONE);
        }
        assert!(
            ws.popup.is_none(),
            "deleting word to empty must close auto-popup"
        );
        // Fortran language builtins appear even without LSP.
        type_keys(&mut ws, "matm");
        assert!(
            shown(&ws).contains(&"matmul".to_string()),
            "Fortran builtin matmul expected: {:?}",
            shown(&ws)
        );
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);

        // R language builtins appear in .R files.
        ws.open_file(Path::new("stats.R")).unwrap();
        type_keys(&mut ws, "Go");
        type_keys(&mut ws, "read");
        let r_list = shown(&ws);
        assert!(
            r_list.contains(&"read.csv".to_string()),
            "R builtin read.csv expected: {r_list:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn gcc_program(dir: &Path) -> Option<PathBuf> {
        let src = dir.join("prog.c");
        fs::write(
            &src,
            "int twice(int x) { return 2 * x; }\nint main(void) { return twice(0); }\n",
        )
        .ok()?;
        let out = dir.join("prog");
        std::process::Command::new("gcc")
            .args(["-O0", "-o"])
            .arg(&out)
            .arg(&src)
            .status()
            .ok()?
            .success()
            .then_some(out)
    }

    fn screen_text(ws: &mut Workspace) -> String {
        ws.frame()
            .unwrap()
            .rows
            .iter()
            .map(|r| r.runs.iter().map(|x| x.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn binary_files_open_in_hex_elf_and_disassembly_views_without_changes() {
        let dir = std::env::temp_dir().join(format!("embed-ws-bin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let Some(prog) = gcc_program(&dir) else {
            return;
        };
        let original = fs::read(&prog).unwrap();
        let mut ws = Workspace::open(&dir, 140, 40).unwrap();
        ws.open_file(Path::new("prog")).unwrap();
        assert!(ws.binary.is_some(), "binary files open in the binary view");
        assert_eq!(ws.document_count(), 1, "not as a text document");
        let screen = screen_text(&mut ws);
        assert!(screen.contains("00000000  7F 45 4C 46"), "{screen}");
        assert!(screen.contains(".ELF"));
        assert!(ws.status_line().starts_with("HEX | prog"));
        // Jump to an offset and search for bytes.
        type_keys(&mut ws, "g0x10\r");
        assert_eq!(ws.binary.as_ref().unwrap().cursor, 0x10);
        type_keys(&mut ws, "/\"ELF\"\r");
        assert_eq!(ws.binary.as_ref().unwrap().cursor, 1);
        // ELF inspector: header, sections, symbols → main in the disassembly.
        type_keys(&mut ws, "e");
        let screen = screen_text(&mut ws);
        assert!(
            screen.contains("ELF64 LE") && screen.contains("Entry point"),
            "{screen}"
        );
        type_keys(&mut ws, "3");
        assert!(screen_text(&mut ws).contains(".text"));
        type_keys(&mut ws, "4/main\r\r");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !screen_text(&mut ws).contains("<main>:") {
            assert!(std::time::Instant::now() < deadline, "no disassembly");
            ws.tick();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(ws.binary.as_ref().unwrap().mode, binview::Mode::Disasm);
        let screen = screen_text(&mut ws);
        assert!(screen.contains("<twice>:") || screen.contains("<main>:"));
        // Enter on an instruction goes back to its bytes in the hex view.
        type_keys(&mut ws, "j\r");
        assert_eq!(ws.binary.as_ref().unwrap().mode, binview::Mode::Hex);
        assert!(ws.binary.as_ref().unwrap().cursor > 0);
        // Nothing was written by viewing.
        type_keys(&mut ws, "q");
        assert!(ws.binary.is_none());
        assert_eq!(fs::read(&prog).unwrap(), original);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_editing_is_explicit_undoable_confirmed_and_byte_exact() {
        let dir = std::env::temp_dir().join(format!("embed-ws-hexedit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let path = dir.join("blob.bin");
        fs::write(&path, &data).unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.open_file(Path::new("blob.bin")).unwrap();
        // Navigation mode: hex digits do nothing.
        type_keys(&mut ws, "ab");
        assert!(!ws.binary.as_ref().unwrap().file.is_modified());
        // Edit mode: two digits per byte, the cursor advances.
        type_keys(&mut ws, "g0x10\riaa55");
        let view = ws.binary.as_mut().unwrap();
        assert_eq!(
            (view.file.byte(0x10).unwrap(), view.file.byte(0x11).unwrap()),
            (Some(0xaa), Some(0x55))
        );
        assert_eq!(fs::read(&path).unwrap(), data, "not written yet");
        assert!(
            ws.status_line().contains("[+2 bytes changed]"),
            "{}",
            ws.status_line()
        );
        // Undo / redo (navigation mode).
        type_keys(&mut ws, "\x1bu");
        assert_eq!(
            ws.binary.as_mut().unwrap().file.byte(0x11).unwrap(),
            Some(data[0x11])
        );
        ws.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(
            ws.binary.as_mut().unwrap().file.byte(0x11).unwrap(),
            Some(0x55)
        );
        // Closing with changes asks; Esc keeps them.
        type_keys(&mut ws, "q");
        assert!(ws.dialog.is_some());
        type_keys(&mut ws, "\x1b");
        assert!(ws.binary.is_some());
        // w asks, y writes exactly the two bytes.
        type_keys(&mut ws, "w");
        assert!(matches!(ws.dialog, Some(Dialog::Confirm { .. })));
        type_keys(&mut ws, "y");
        let mut expected = data.clone();
        expected[0x10] = 0xaa;
        expected[0x11] = 0x55;
        assert_eq!(fs::read(&path).unwrap(), expected);
        assert!(!ws.binary.as_ref().unwrap().file.is_modified());
        type_keys(&mut ws, "q");
        assert!(ws.binary.is_none());
        // Read-only configuration: no edit mode.
        fs::write(
            dir.join("embedide.json"),
            r#"{"native": {"binary": {"allow_edit": false}}}"#,
        )
        .unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.open_file(Path::new("blob.bin")).unwrap();
        type_keys(&mut ws, "i00");
        assert!(!ws.binary.as_ref().unwrap().file.is_modified());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_ai_command_typed_in_the_editor_explains_where_it_belongs() {
        let dir = std::env::temp_dir().join(format!("embed-ws-aihint-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.c"), "int main(void) { return 0; }\n").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.open_file(Path::new("main.c")).unwrap();
        type_keys(&mut ws, "/provider <codex-cli>\r");
        let message = &ws.documents[ws.active].session.message;
        assert!(
            message.contains("AI panel") && message.contains("/provider <codex-cli>"),
            "{message}"
        );
        assert!(
            ws.notification().contains("AI panel"),
            "{}",
            ws.notification()
        );
        // An ordinary failed search keeps the ordinary message.
        type_keys(&mut ws, "\x1b/nosuchword\r");
        assert!(ws.documents[ws.active]
            .session
            .message
            .contains("not found: nosuchword"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn type_keys(ws: &mut Workspace, text: &str) {
        for ch in text.chars() {
            let key = match ch {
                '\r' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                '\x1b' => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            };
            ws.handle(Event::Key(key));
        }
    }

    #[test]
    fn force_quit_never_drops_unsaved_work_in_other_documents_silently() {
        let dir = std::env::temp_dir().join(format!("embed-ws-forcequit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "a\n").unwrap();
        fs::write(dir.join("b.txt"), "b\n").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.open_file(Path::new("a.txt")).unwrap();
        type_keys(&mut ws, "ix\x1b");
        ws.open_file(Path::new("b.txt")).unwrap();
        type_keys(&mut ws, "iy\x1b:q!\r");
        assert!(!ws.is_closed());
        assert!(matches!(ws.dialog, Some(Dialog::Confirm { .. })));
        type_keys(&mut ws, "\x1b");
        assert!(!ws.is_closed() && ws.dialog.is_none());
        assert_eq!(
            ws.documents
                .iter()
                .filter(|d| d.editor().state().is_modified())
                .count(),
            2
        );
        type_keys(&mut ws, ":q!\ry");
        assert!(ws.is_closed());
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "a\n");

        // With nothing else to lose, `:q!` still quits at once.
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.open_file(Path::new("a.txt")).unwrap();
        type_keys(&mut ws, "ix\x1b:q!\r");
        assert!(ws.is_closed());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn goto_line_and_save_as_never_overwrite_and_untitled_buffers_get_a_name() {
        let dir = std::env::temp_dir().join(format!("embed-ws-saveas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("taken.c"), "keep me\n").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.focus = Focus::Editor;
        type_keys(&mut ws, "ione\rtwo\rthree\x1b");
        // Untitled :w explains how to name the file; nothing is written.
        type_keys(&mut ws, ":w\r");
        let message = &ws.documents[ws.active].session.message;
        assert!(message.contains(":w <file>"), "{message}");
        type_keys(&mut ws, "\x1b"); // a failed command line stays editable; leave it
                                    // :2 goes to line 2; :99 clamps to the last line.
        type_keys(&mut ws, ":2\r");
        assert_eq!(ws.editor().state().position().unwrap().line, 1);
        type_keys(&mut ws, ":99\r");
        assert_eq!(ws.editor().state().position().unwrap().line, 2);
        // Save As refuses an existing file and leaves it untouched.
        type_keys(&mut ws, ":w taken.c\r");
        assert!(
            ws.notification().starts_with("Error"),
            "{}",
            ws.notification()
        );
        assert_eq!(
            fs::read_to_string(dir.join("taken.c")).unwrap(),
            "keep me\n"
        );
        assert!(ws.editor().state().is_modified());
        type_keys(&mut ws, "\x1b");
        // A new name works; later plain :w saves there, and the language follows.
        type_keys(&mut ws, ":saveas src.c\r");
        assert!(
            ws.notification().starts_with("Saved as"),
            "{}",
            ws.notification()
        );
        assert_eq!(
            fs::read_to_string(dir.join("src.c")).unwrap(),
            "one\ntwo\nthree"
        );
        assert!(!ws.editor().state().is_modified());
        type_keys(&mut ws, "o// more\x1b:w\r");
        assert_eq!(
            fs::read_to_string(dir.join("src.c")).unwrap(),
            "one\ntwo\nthree\n// more"
        );
        assert_eq!(language_of(ws.editor().state().path()), "c");
        let _ = fs::remove_dir_all(&dir);
    }

    fn wait_for(t: &mut TerminalPane, needle: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            t.poll();
            if t.contents().contains(needle) {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "missing {needle:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn terminal_scrollback_keeps_position_colours_and_returns_live_on_typing() {
        let dir = std::env::temp_dir().join(format!("embed-ws-scroll-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        let mut t = TerminalPane::spawn("/bin/sh", &dir, &BTreeMap::new(), &[], 10, 80).unwrap();
        let shift = |code| KeyEvent::new(code, KeyModifiers::SHIFT);
        // No history yet: Shift+PageUp belongs to the shell.
        assert!(!scrollback_key(&mut t, shift(KeyCode::PageUp)));
        t.paste("i=1; while [ $i -le 60 ]; do printf '\\033[32mL%02d\\033[0m\\n' $i; i=$((i+1)); done; echo DO''NE\n");
        wait_for(&mut t, "DONE");
        assert!(t.history() >= 50, "history {}", t.history());
        // Shift+PageUp: one page (rows - 1) back; the cursor is hidden.
        assert!(scrollback_key(&mut t, shift(KeyCode::PageUp)));
        assert_eq!(t.scrolled(), 9);
        let (rows, cursor) = t.rows(80, 10);
        assert!(cursor.is_none());
        let first = rows[0]
            .runs
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>();
        let line: String = first.trim().into();
        assert!(line.starts_with('L'), "{line:?}");
        // Colours survive in history.
        assert!(rows[0].runs[0].cell.is_some_and(|c| c.fg.is_some()));
        // New output does not move a scrolled view: it stays on the same lines.
        let (at, before, grown) = (t.scrolled(), t.rows(80, 10).0, t.history() + 2);
        t.paste("echo AFTER");
        t.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while t.history() < grown {
            assert!(std::time::Instant::now() < deadline, "no new output");
            t.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(t.scrolled() >= at + 2, "the view follows its lines");
        assert_eq!(t.rows(80, 10).0, before, "scrolled view is stable");
        // Line keys, oldest, live.
        let at = t.scrolled();
        assert!(scrollback_key(&mut t, shift(KeyCode::Down)));
        assert_eq!(t.scrolled(), at - 1);
        assert!(scrollback_key(&mut t, shift(KeyCode::Home)));
        assert_eq!(t.scrolled(), t.history());
        assert!(scrollback_key(&mut t, shift(KeyCode::End)));
        assert_eq!(t.scrolled(), 0);
        // Live: Shift+End and Shift+Up go to the shell.
        assert!(!scrollback_key(&mut t, shift(KeyCode::End)));
        assert!(!scrollback_key(&mut t, shift(KeyCode::Up)));
        // Through the workspace: typing while scrolled returns live and types.
        ws.terminal = Some(t);
        ws.focus = Focus::Terminal;
        ws.handle(Event::Key(shift(KeyCode::PageUp)));
        assert!(ws.terminal.as_ref().unwrap().scrolled() > 0);
        let title = ws.draw_terminal(80, 11).0[0]
            .runs
            .iter()
            .map(|r| r.text.clone())
            .collect::<String>();
        assert!(title.contains("HISTORY"), "{title}");
        ws.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        )));
        assert_eq!(ws.terminal.as_ref().unwrap().scrolled(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_terminals_switch_panels_with_alt_digit_and_honour_hide_bindings() {
        // Regression: without the kitty protocol, Ctrl+Alt+<digit> arrives as
        // ESC <digit> (crossterm: Alt+<digit>), and no key switched panels.
        let dir = std::env::temp_dir().join(format!("embed-ws-alt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("embedide.json"),
            r#"{"native": {"keys": {"hide_terminal": "alt+6", "focus_assistant": "ctrl+alt+5"}}}"#,
        )
        .unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        assert!(ws.config_notes.is_empty(), "{:?}", ws.config_notes);
        ws.set_keyboard_enhanced(false);
        let alt = |c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT));
        assert_eq!(ws.focus(), Focus::Explorer, "no document: explorer first");
        ws.handle(alt('1'));
        assert_eq!(ws.focus(), Focus::Editor);
        ws.handle(alt('1'));
        assert_eq!(ws.focus(), Focus::Explorer);
        ws.handle(alt('1'));
        assert_eq!(ws.focus(), Focus::Editor);
        // A rebound Ctrl+Alt chord follows the binding; the old default is free.
        ws.handle(alt('5'));
        assert_eq!(ws.focus(), Focus::Assistant);
        ws.handle(alt('2'));
        assert_eq!(ws.focus(), Focus::Assistant, "default moved to ctrl+alt+5");
        // A hide binding works even while the shell owns the keyboard. The
        // shell is the user's $SHELL; /bin/sh keeps the test hermetic.
        ws.terminal =
            Some(TerminalPane::spawn("/bin/sh", &dir, &BTreeMap::new(), &[], 10, 80).unwrap());
        ws.handle(alt('3'));
        assert_eq!(ws.focus(), Focus::Terminal);
        ws.handle(alt('6'));
        assert_eq!(ws.focus(), Focus::Editor);
        assert!(
            ws.terminal.as_ref().unwrap().exited().is_none(),
            "shell kept"
        );
        assert!(
            ws.notification.contains("Alt+3 reopens"),
            "{}",
            ws.notification
        );
        // Regression: Esc then Ctrl+S in one read arrives as ESC ^S
        // (Ctrl+Alt+S) and must still save, as before the Ctrl+Alt chords.
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let save = KeyEvent::new(KeyCode::Char('s'), ctrl_alt);
        assert_eq!(ws.shortcut(save).as_deref(), Some("save"));
        // With the kitty protocol Alt+digit switches panels too.
        ws.set_keyboard_enhanced(true);
        assert_eq!(ws.shortcut(save).as_deref(), Some("save"));
        ws.handle(alt('1'));
        assert_eq!(ws.focus(), Focus::Explorer);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn panel_keys_toggle_focus_and_ex_commands_reach_the_host() {
        let dir = std::env::temp_dir().join(format!("embed-ws-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.c"), "int a;\n").unwrap();
        let mut ws = Workspace::open(&dir, 120, 40).unwrap();
        ws.set_keyboard_enhanced(true);
        // What crossterm decodes from kitty's `CSI 50;7u` (Ctrl+Alt+2).
        let chord = |c| {
            Event::Key(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ))
        };
        ws.handle(chord('2'));
        assert_eq!(ws.focus(), Focus::Assistant);
        ws.handle(chord('2'));
        assert_eq!(ws.focus(), Focus::Editor);
        ws.handle(chord('1'));
        assert_eq!(ws.focus(), Focus::Explorer);
        ws.handle(chord('1'));
        assert_eq!(ws.focus(), Focus::Editor);
        // Alt+digit is the primary panel key in every terminal.
        let alt = |c| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT));
        ws.handle(alt('2'));
        assert_eq!(ws.focus(), Focus::Assistant);
        ws.handle(alt('2'));
        assert_eq!(ws.focus(), Focus::Editor);
        // Held Alt+1 (kitty press/repeat) and Delete hides the explorer.
        ws.handle(Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('1'),
            KeyModifiers::ALT,
            KeyEventKind::Press,
        )));
        ws.handle(Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('1'),
            KeyModifiers::ALT,
            KeyEventKind::Repeat,
        )));
        ws.handle(Event::Key(KeyEvent::new_with_kind(
            KeyCode::Delete,
            KeyModifiers::ALT,
            KeyEventKind::Press,
        )));
        assert!(!ws.explorer_visible);
        ws.handle(Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('1'),
            KeyModifiers::ALT,
            KeyEventKind::Release,
        )));
        ws.handle(alt('1'));
        assert!(ws.explorer_visible);
        ws.handle(alt('1'));
        assert_eq!(ws.focus(), Focus::Editor);
        for ch in ":e a.c".chars() {
            ws.handle(Event::Key(KeyEvent::new(
                KeyCode::Char(ch),
                KeyModifiers::NONE,
            )));
        }
        ws.handle(Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )));
        assert!(ws
            .editor()
            .state()
            .path()
            .is_some_and(|p| p.ends_with("a.c")));
        assert!(
            ws.status_line().starts_with("NORMAL | a.c | c |"),
            "{}",
            ws.status_line()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn colon_q_exits_workspace_immediately_and_explorer_switches_between_binary_and_code() {
        let dir = std::env::temp_dir().join(format!("embed-ws-qbin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.f90"), "program p\nend program\n").unwrap();
        fs::write(dir.join("b.f90"), "module m\nend module\n").unwrap();
        fs::write(dir.join("prog.bin"), [0x7f, b'E', b'L', b'F', 0, 1, 2, 3]).unwrap();

        let mut ws = Workspace::open(&dir, 120, 32).unwrap();
        ws.open_file(Path::new("a.f90")).unwrap();
        ws.open_file(Path::new("b.f90")).unwrap();
        assert_eq!(ws.document_count(), 2);

        // Open binary via Explorer/open_file, edit a byte, switch back to code, then back to binary.
        ws.open_file(Path::new("prog.bin")).unwrap();
        assert!(ws.viewing_binary());
        key(&mut ws, KeyCode::Char('i'), KeyModifiers::NONE);
        key(&mut ws, KeyCode::Char('f'), KeyModifiers::NONE);
        key(&mut ws, KeyCode::Char('f'), KeyModifiers::NONE);
        assert!(ws.binary.as_ref().unwrap().file.is_modified());

        // Switching to a code file from Explorer immediately returns to text editing.
        ws.open_file(Path::new("a.f90")).unwrap();
        assert!(!ws.viewing_binary());
        assert!(ws.editor().state().path().unwrap().ends_with("a.f90"));

        // Re-selecting the edited binary returns to it with unsaved hex edits preserved.
        ws.open_file(Path::new("prog.bin")).unwrap();
        assert!(ws.viewing_binary());
        assert!(ws.binary.as_ref().unwrap().file.is_modified());

        // `:q` on clean code while binary has unsaved edits asks confirmation; Esc keeps doc open.
        ws.open_file(Path::new("a.f90")).unwrap();
        type_keys(&mut ws, ":q\r");
        assert!(!ws.is_closed());
        assert!(ws.dialog.is_some());
        key(&mut ws, KeyCode::Esc, KeyModifiers::NONE);
        assert!(ws.dialog.is_none());

        // Discard binary edits, then `:q` with 2 open text tabs exits the whole IDE immediately!
        ws.open_file(Path::new("prog.bin")).unwrap();
        ws.command("close_binary").unwrap();
        key(&mut ws, KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(ws.binary.is_none());
        type_keys(&mut ws, ":q\r");
        assert!(
            ws.is_closed(),
            ":q must exit the IDE even with multiple tabs open"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inline_and_gutter_diagnostics_render_on_error_lines_and_status_bar() {
        let dir = std::env::temp_dir().join(format!("embed-ws-diags-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = "program main\n  implicit none\n  real :: x = 20\n  print *, result\nend program main\n";
        fs::write(dir.join("main.f90"), src).unwrap();

        let mut ws = Workspace::open(&dir, 130, 32).unwrap();
        ws.open_file(Path::new("main.f90")).unwrap();
        // Feed real gfortran multi-line error on indented line 4 (where gutter & leading spaces coalesce).
        for line in [
            "main.f90:4:12:",
            "",
            "    4 |   print *, result",
            "      |            1",
            "Error: Symbol 'result' at (1) has no IMPLICIT type",
        ] {
            if let Some(d) = ws.diag_parsers[0].feed(line) {
                ws.problems.push(d);
            }
        }
        // Also add an LSP warning on line 3.
        let canon = dir.join("main.f90").canonicalize().unwrap();
        ws.lsp_diagnostics.insert(
            canon.clone(),
            vec![Diagnostic {
                severity: "warning".into(),
                message: "Unused variable 'x'".into(),
                file: Some(canon),
                line: 3,
                column: 11,
                code: None,
                source: "lsp".into(),
            }],
        );

        let frame = ws.frame().unwrap();
        let rows: Vec<String> = frame
            .rows
            .iter()
            .map(|r| r.runs.iter().map(|run| run.text.as_str()).collect())
            .collect();
        // Line 3 has W gutter marker + inline warning; line 4 has E gutter marker + inline error.
        let line3 = rows.iter().find(|r| r.contains("real :: x = 20")).unwrap();
        assert!(line3.contains("W  3│"), "expected W  3│ gutter: {line3}");
        assert!(
            line3.contains("← W: Unused variable 'x'"),
            "expected inline warning: {line3}"
        );
        let line4 = rows.iter().find(|r| r.contains("print *, result")).unwrap();
        assert!(line4.contains("E  4│"), "expected E  4│ gutter: {line4}");
        assert!(
            line4.contains("← E: Symbol 'result' at (1)"),
            "expected inline error: {line4}"
        );
        assert!(
            line4.contains('…'),
            "clipped inline error should end with ellipsis: {line4}"
        );

        // Status bar shows badge `1E 1W` while keeping workspace notifications intact,
        // and moving cursor to line 4 shows the full error message on the status line.
        ws.goto_line(4).unwrap();
        let status = ws.status_line();
        assert!(status.contains("1E 1W"), "expected badge: {status}");
        let frame2 = ws.frame().unwrap();
        let rows2: Vec<String> = frame2
            .rows
            .iter()
            .map(|r| r.runs.iter().map(|run| run.text.as_str()).collect())
            .collect();
        assert!(
            rows2
                .iter()
                .any(|r| r.contains("E: Symbol 'result' at (1) has no IMPLICIT type")),
            "expected full cursor diagnostic on the status line: {rows2:?}"
        );

        // PROBLEMS panel includes both build and LSP diagnostics.
        ws.panel = Panel::Problems;
        let plines = ws.panel_lines();
        assert_eq!(plines.len(), 2, "{plines:?}");
        assert!(plines.iter().any(|l| l.contains("Symbol 'result'")));
        assert!(plines.iter().any(|l| l.contains("Unused variable 'x'")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_diagnostics_and_auto_save_update_without_manual_build() {
        let dir = std::env::temp_dir().join(format!("embed-ws-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("check.sh");
        fs::write(&script, "if true; then\n  echo hi\n").unwrap();

        let mut ws = Workspace::open(&dir, 140, 32).unwrap();
        ws.user.editor.live_diagnostics = true;
        ws.user.editor.live_diagnostics_delay_ms = 100;
        ws.open_file(Path::new("check.sh")).unwrap();

        // Opening the file immediately schedules live syntax checking without running a build.
        let deadline = Instant::now() + Duration::from_secs(3);
        while ws.active_diagnostics().is_empty() && Instant::now() < deadline {
            ws.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !ws.active_diagnostics().is_empty(),
            "expected live syntax error on incomplete shell script"
        );

        // Enable auto-save (short delay) and fix the missing `fi` in insert mode.
        ws.user.editor.auto_save = true;
        ws.user.editor.auto_save_delay_ms = 200;
        assert!(ws.status_line().contains("auto-save"));
        type_keys(&mut ws, "Gofi\x1b");
        assert!(ws.editor().state().is_modified());

        // Poll until both auto-save writes the fixed file AND live diagnostics clear.
        let deadline = Instant::now() + Duration::from_secs(3);
        while (ws.editor().state().is_modified() || !ws.active_diagnostics().is_empty())
            && Instant::now() < deadline
        {
            ws.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !ws.editor().state().is_modified(),
            "auto-save must write modified text buffer"
        );
        assert!(
            ws.active_diagnostics().is_empty(),
            "live diagnostics must clear once syntax is fixed: {:?}",
            ws.active_diagnostics()
        );
        let on_disk = fs::read_to_string(&script).unwrap();
        assert!(
            on_disk.contains("fi"),
            "saved content missing fix: {on_disk}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn svd_commands_and_readonly_eval_guard_work_in_workspace() {
        let dir = std::env::temp_dir().join(format!("embed-ws-svd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("mcu.svd"),
            r#"<device><name>DEMO</name><width>32</width><peripherals>
            <peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress>
            <addressBlock><offset>0x0</offset><size>0x400</size></addressBlock>
            <registers><register><name>MODER</name><addressOffset>0x0</addressOffset><size>32</size>
            <fields><field><name>MODER0</name><bitRange>[1:0]</bitRange></field></fields>
            </register></registers></peripheral></peripherals></device>"#,
        )
        .unwrap();
        let mut ws = Workspace::open(&dir, 100, 30).unwrap();
        ws.host_command("svd mcu.svd").unwrap();
        assert!(ws.debug_svd_view.contains("DEMO"));
        ws.host_command("periph GPIOA").unwrap();
        assert!(ws.debug_svd_view.contains("MODER"));
        ws.host_command("reg GPIOA.MODER").unwrap();
        assert!(ws.debug_svd_view.contains("MODER0[1:0]"));
        // Read-only guard must block mutating register writes.
        assert!(ws.host_command("eval *(uint32_t*)0x40020000 = 1").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
