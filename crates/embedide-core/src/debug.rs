//! Minimal structured GDB/MI session with owned optional OpenOCD lifecycle.
use crate::{
    config::DebugConfig,
    process::{capture, OwnedChild, ProcessEvent, ProcessTask},
    BuildPlan, BuildSystem, Error, ProcessSpec, Result,
};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Parsed MI result/async record. Nested tuples and lists remain structured JSON.
#[derive(Debug, Clone)]
pub struct MiRecord {
    /// Numeric request identifier, if present.
    pub token: Option<u64>,
    /// ^ result, * exec async, = notify or + status.
    pub kind: char,
    /// done, error, running, stopped, etc.
    pub class: String,
    /// Named results including frame/stack/register-values/bkpt.
    pub data: Value,
}
struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Parser<'_> {
    fn name(&mut self) -> Option<String> {
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        {
            self.at += 1;
        }
        (self.at > start).then(|| String::from_utf8_lossy(&self.bytes[start..self.at]).into_owned())
    }
    fn string(&mut self) -> Option<String> {
        if self.bytes.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut out = Vec::new();
        while let Some(&b) = self.bytes.get(self.at) {
            self.at += 1;
            match b {
                b'"' => return Some(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let b = *self.bytes.get(self.at)?;
                    self.at += 1;
                    match b {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'0'..=b'7' => {
                            let mut value = (b - b'0') as u16;
                            for _ in 0..2 {
                                if let Some(&next @ b'0'..=b'7') = self.bytes.get(self.at) {
                                    value = value * 8 + (next - b'0') as u16;
                                    self.at += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push(value as u8);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        None
    }
    fn results(&mut self, end: Option<u8>, depth: usize) -> Option<Value> {
        let mut map = Map::new();
        while self.at < self.bytes.len() && self.bytes.get(self.at).copied() != end {
            let key = self.name()?;
            if self.bytes.get(self.at) != Some(&b'=') {
                return None;
            }
            self.at += 1;
            map.insert(key, self.value(depth + 1)?);
            if self.bytes.get(self.at) != Some(&b',') {
                break;
            }
            self.at += 1;
        }
        Some(Value::Object(map))
    }
    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > 32 {
            return None;
        }
        match *self.bytes.get(self.at)? {
            b'"' => self.string().map(Value::String),
            b'{' => {
                self.at += 1;
                let value = self.results(Some(b'}'), depth)?;
                if self.bytes.get(self.at) != Some(&b'}') {
                    return None;
                }
                self.at += 1;
                Some(value)
            }
            b'[' => {
                self.at += 1;
                let mut values = Vec::new();
                while self.bytes.get(self.at) != Some(&b']') {
                    let saved = self.at;
                    if let Some(name) = self.name() {
                        if self.bytes.get(self.at) != Some(&b'=') {
                            return None;
                        }
                        self.at += 1;
                        let mut map = Map::new();
                        map.insert(name, self.value(depth + 1)?);
                        values.push(Value::Object(map));
                    } else {
                        self.at = saved;
                        values.push(self.value(depth + 1)?);
                    }
                    if self.bytes.get(self.at) != Some(&b',') {
                        break;
                    }
                    self.at += 1;
                }
                if self.bytes.get(self.at) != Some(&b']') {
                    return None;
                }
                self.at += 1;
                Some(Value::Array(values))
            }
            _ => None,
        }
    }
}
/// Parse bounded MI result/async records. Stream/console lines stay in the debug log.
pub fn parse_mi(line: &str) -> Option<MiRecord> {
    if line.len() > 65536 {
        return None;
    }
    let mut parser = Parser {
        bytes: line.trim_end().as_bytes(),
        at: 0,
    };
    while parser.bytes.get(parser.at).is_some_and(u8::is_ascii_digit) {
        parser.at += 1;
    }
    let token = line[..parser.at].parse().ok();
    let kind = *parser.bytes.get(parser.at)? as char;
    if !['^', '*', '=', '+'].contains(&kind) {
        return None;
    }
    parser.at += 1;
    let class = parser.name()?;
    let data = if parser.bytes.get(parser.at) == Some(&b',') {
        parser.at += 1;
        parser.results(None, 0)?
    } else {
        Value::Object(Map::new())
    };
    if parser.at != parser.bytes.len() {
        return None;
    }
    Some(MiRecord {
        token,
        kind,
        class,
        data,
    })
}
/// Supported MI operations; no implicit flash/load/reset or arbitrary CLI evaluation.
#[derive(Debug, Clone)]
pub enum DebugCommand {
    /// Start executing a host (`local`) binary under GDB.
    Run,
    /// Resume execution.
    Continue,
    /// Halt execution through async MI.
    Interrupt,
    /// Source-level step.
    Step,
    /// Source-level next.
    Next,
    /// Continue until the current stack frame returns.
    Finish,
    /// Step a single machine instruction into calls.
    StepInstruction,
    /// Step over a single machine instruction.
    NextInstruction,
    /// Insert file:line (or symbol) breakpoint.
    Break(String, usize),
    /// Insert a breakpoint at a function or symbol location.
    BreakLocation(String),
    /// Insert a write watchpoint on an expression/address.
    Watch(String),
    /// Insert a read watchpoint (`-r`) on an expression/address.
    WatchRead(String),
    /// Insert an access read/write watchpoint (`-a`) on an expression/address.
    WatchAccess(String),
    /// Remove numeric breakpoint/watchpoint ID.
    Delete(u64),
    /// Fetch stack frames.
    Backtrace,
    /// Query active threads via `-thread-info`.
    Threads,
    /// Switch active MI thread ID.
    SelectThread(u64),
    /// Fetch local variables and arguments (`--simple-values`).
    Variables,
    /// Evaluate an expression or register value safely via `-data-evaluate-expression`.
    Evaluate(String),
    /// Fetch register names (`-data-list-register-names`).
    RegisterNames,
    /// Fetch register values as hex.
    Registers,
    /// Read target memory bytes via `-data-read-memory-bytes`.
    ReadMemory {
        /// Starting virtual/physical address.
        addr: u64,
        /// Number of bytes to read (clamped to 1..=4096).
        count: usize,
    },
    /// Disassemble target instructions via `-data-disassemble`.
    Disassemble {
        /// Start address.
        start: u64,
        /// Exclusive end address.
        end: u64,
    },
}
impl DebugCommand {
    fn mi(self) -> String {
        match self {
            Self::Run => "-exec-run".into(),
            Self::Continue => "-exec-continue".into(),
            Self::Interrupt => "-exec-interrupt --all".into(),
            Self::Step => "-exec-step".into(),
            Self::Next => "-exec-next".into(),
            Self::Finish => "-exec-finish".into(),
            Self::StepInstruction => "-exec-step-instruction".into(),
            Self::NextInstruction => "-exec-next-instruction".into(),
            Self::Break(file, line) => {
                format!("-break-insert {}", quote(&format!("{file}:{line}")))
            }
            Self::BreakLocation(loc) => format!("-break-insert {}", quote(&loc)),
            Self::Watch(expr) => format!("-break-watch {}", quote(&expr)),
            Self::WatchRead(expr) => format!("-break-watch -r {}", quote(&expr)),
            Self::WatchAccess(expr) => format!("-break-watch -a {}", quote(&expr)),
            Self::Delete(id) => format!("-break-delete {id}"),
            Self::Backtrace => "-stack-list-frames".into(),
            Self::Threads => "-thread-info".into(),
            Self::SelectThread(id) => format!("-thread-select {id}"),
            Self::Variables => "-stack-list-variables --simple-values".into(),
            Self::Evaluate(expr) => format!("-data-evaluate-expression {}", quote(&expr)),
            Self::RegisterNames => "-data-list-register-names".into(),
            Self::Registers => "-data-list-register-values x".into(),
            Self::ReadMemory { addr, count } => {
                format!(
                    "-data-read-memory-bytes 0x{addr:x} {}",
                    count.clamp(1, 4096)
                )
            }
            Self::Disassemble { start, end } => {
                let end = end.max(start.saturating_add(4));
                format!("-data-disassemble -s 0x{start:x} -e 0x{end:x} -- 0")
            }
        }
    }

    fn is_exec(&self) -> bool {
        matches!(
            self,
            Self::Run
                | Self::Continue
                | Self::Finish
                | Self::Step
                | Self::Next
                | Self::StepInstruction
                | Self::NextInstruction
        )
    }
}
fn quote(value: &str) -> String {
    serde_json::to_string(value).expect("string serialization")
}
/// Bounded debug events.
#[derive(Debug)]
pub enum DebugEvent {
    /// Original GDB or server output, sanitized by the frontend on rendering.
    Output(String),
    /// Structured MI state or response.
    Record(MiRecord),
    /// Symbols loaded and remote connection acknowledged by GDB.
    Connected,
    /// Fatal session failure.
    Error(String),
    /// Session ended; process owners have been dropped.
    Stopped,
}
/// Validate that a GDB evaluation expression is read-only (blocks assignments,
/// pre/post-increment/decrement, `set`/`call` commands, and control characters).
pub fn validate_readonly_expr(expr: &str) -> Result<()> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(Error("Expression cannot be empty".into()));
    }
    if trimmed.contains(['\0', '\n', '\r']) {
        return Err(Error("Expression cannot contain control characters".into()));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("set ")
        || lower.starts_with("call ")
        || lower.contains("++")
        || lower.contains("--")
    {
        return Err(Error(format!(
            "Mutating expression rejected in read-only inspection: '{trimmed}'"
        )));
    }
    // Check for single `=` assignment (or compound `+=`, `-=`, etc.) while allowing
    // `==`, `!=`, `<=`, `>=`.
    let bytes = trimmed.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'=' {
            let prev = i.checked_sub(1).map(|p| bytes[p]);
            let next = bytes.get(i + 1).copied();
            let is_cmp = next == Some(b'=') || matches!(prev, Some(b'=' | b'!' | b'<' | b'>'));
            if !is_cmp {
                return Err(Error(format!(
                    "Assignment rejected in read-only inspection: '{trimmed}'"
                )));
            }
        }
    }
    Ok(())
}

/// Decode the first up to 8 bytes of an MI `-data-read-memory-bytes` response as little-endian `u64`.
pub fn decode_mi_memory_le(record: &MiRecord) -> Option<u64> {
    decode_mi_memory(record, true)
}

/// Decode the first up to 8 bytes of an MI `-data-read-memory-bytes` response as big-endian `u64`.
pub fn decode_mi_memory_be(record: &MiRecord) -> Option<u64> {
    decode_mi_memory(record, false)
}

fn decode_mi_memory(record: &MiRecord, little: bool) -> Option<u64> {
    let hex = record.data["memory"]
        .as_array()?
        .first()?
        .get("contents")?
        .as_str()?;
    let clean = hex.trim();
    if clean.len() < 2 || clean.len() % 2 != 0 {
        return None;
    }
    let byte_count = (clean.len() / 2).min(8);
    let mut val = 0u64;
    for i in 0..byte_count {
        let b = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16).ok()?;
        if little {
            val |= u64::from(b) << (i * 8);
        } else {
            val = (val << 8) | u64::from(b);
        }
    }
    Some(val)
}

/// Classify common OpenOCD startup failures into concise actionable diagnostics.
pub fn classify_openocd_error(output: &str) -> Option<&'static str> {
    let lower = output.to_ascii_lowercase();
    if lower.contains("libusb_error_access") || lower.contains("permission denied") {
        Some("USB probe permission denied; check udev rules or OS device group (dialout/dialer)")
    } else if lower.contains("open failed")
        || lower.contains("no device found")
        || lower.contains("unable to find")
        || lower.contains("cmsis-dap") && lower.contains("error")
    {
        Some("Debug probe not found; verify USB cable, probe power, and OpenOCD interface cfg")
    } else if lower.contains("examination failed") || lower.contains("dpidr") {
        Some("SWD/JTAG target not responding; verify target power, SWDIO/SWCLK/GND, and reset line")
    } else if lower.contains("address already in use") {
        Some("GDB/telnet port is already occupied by another process")
    } else if lower.contains("can't find ") || lower.contains("cannot open") {
        Some("OpenOCD config file not found; check `debug.configs` paths")
    } else {
        None
    }
}

/// Queueable stop helper marker kept internal; `-gdb-exit` is sent via [`DebugSession::stop`].
enum SessionMsg {
    Cmd(DebugCommand),
    Exit,
}

/// Owns GDB plus optional OpenOCD. All connection waits run outside the UI thread.
pub struct DebugSession {
    commands: SyncSender<SessionMsg>,
    events: Receiver<DebugEvent>,
    completion: Receiver<std::result::Result<(), String>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl DebugSession {
    /// Start a configured debug session only on explicit request.
    pub fn start(root: &Path, config: &DebugConfig) -> Result<Self> {
        let mode = if config.mode.trim().is_empty() {
            if config.qemu.is_some() {
                "qemu"
            } else {
                "remote"
            }
        } else {
            config.mode.trim()
        };
        if !matches!(mode, "remote" | "local" | "qemu") {
            return Err(Error(format!(
                "Unsupported debug mode '{mode}': expected remote, local, or qemu"
            )));
        }
        let elf = root.join(&config.elf).canonicalize()?;
        if config.elf.is_empty() || !elf.is_file() {
            return Err(Error("Debug requires an existing ELF file".into()));
        }
        if mode != "local"
            && (config.remote.trim().is_empty()
                // GDB runs `target remote |command` through a shell.
                || config.remote.trim().starts_with('|')
                || config
                    .remote
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '\0' | '"' | '\'' | '\\')))
        {
            return Err(Error(
                "Debug remote host:port contains invalid characters".into(),
            ));
        }
        if mode == "remote" && config.openocd.is_some() && config.configs.is_empty() {
            return Err(Error(
                "OpenOCD requires explicit interface/target config files".into(),
            ));
        }
        if mode == "qemu" {
            let has_qemu = config.qemu.as_deref().is_some_and(|q| !q.trim().is_empty());
            if !has_qemu {
                return Err(Error(
                    "QEMU debug mode requires `qemu` executable path".into(),
                ));
            }
            if config
                .qemu_args
                .iter()
                .any(|a| a.contains(['\n', '\r', '\0']))
            {
                return Err(Error(
                    "QEMU args cannot contain newlines or NUL bytes".into(),
                ));
            }
        }
        let mode_owned = mode.to_string();
        let timeout = Duration::from_secs(config.timeout_secs.clamp(1, 120));
        let root = root.to_path_buf();
        let config = config.clone();
        let (tx, events) = mpsc::sync_channel(256);
        let (finished_tx, completion) = mpsc::sync_channel(1);
        let (commands, rx) = mpsc::sync_channel::<SessionMsg>(32);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let worker = thread::spawn(move || {
            let result = (|| -> Result<()> {
                let mut server = None;
                let server_spec = if mode_owned == "remote" {
                    config.openocd.as_ref().map(|program| {
                        let args: Vec<String> = config
                            .configs
                            .iter()
                            .flat_map(|file| ["-f".into(), file.clone()])
                            .collect();
                        ("OpenOCD", program.clone(), args, true)
                    })
                } else if mode_owned == "qemu" {
                    config
                        .qemu
                        .as_ref()
                        .map(|program| ("QEMU", program.clone(), config.qemu_args.clone(), false))
                } else {
                    None
                };

                if let Some((label, program, mut args, is_openocd)) = server_spec {
                    // Own only a fresh server. Refuse an already listening port.
                    let address = config
                        .remote
                        .to_socket_addrs()
                        .map_err(|e| Error(e.to_string()))?
                        .next()
                        .ok_or_else(|| Error("No debug address".into()))?;
                    if !address.ip().is_loopback() {
                        return Err(Error(format!(
                            "Owned {label} requires a loopback remote address"
                        )));
                    }
                    if TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok() {
                        return Err(Error(
                            "GDB port already occupied; refusing to connect to an unrelated server"
                                .into(),
                        ));
                    }
                    if is_openocd {
                        args.extend(["-c".into(), format!("gdb_port {}", address.port())]);
                    } else {
                        args.extend([
                            "-S".into(),
                            "-gdb".into(),
                            format!("tcp:127.0.0.1:{}", address.port()),
                        ]);
                        let _ = tx.try_send(DebugEvent::Output(
                            "SIMULATED target via QEMU (not physical hardware)\n".into(),
                        ));
                    }
                    server = Some(ProcessTask::start(
                        BuildPlan {
                            directory: root.clone(),
                            system: BuildSystem::Cargo,
                            steps: vec![ProcessSpec { program, args }],
                        },
                        BTreeMap::new(),
                    )?);
                    let start = Instant::now();
                    let mut recent_log = String::new();
                    loop {
                        if cancelled.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        for event in server.as_ref().expect("server").drain() {
                            match event {
                                ProcessEvent::Output(text, _) => {
                                    if recent_log.len() < 4096 {
                                        recent_log.push_str(&text);
                                    }
                                    let _ =
                                        tx.try_send(DebugEvent::Output(format!("{label}: {text}")));
                                }
                                ProcessEvent::Finished(code, _) => {
                                    let hint = if is_openocd {
                                        classify_openocd_error(&recent_log)
                                            .map(|h| format!(" ({h})"))
                                            .unwrap_or_default()
                                    } else {
                                        String::new()
                                    };
                                    return Err(Error(format!(
                                        "{label} exited during startup: {code:?}{hint}"
                                    )));
                                }
                                _ => {}
                            }
                        }
                        if TcpStream::connect_timeout(&address, Duration::from_millis(50)).is_ok() {
                            break;
                        }
                        if start.elapsed() > timeout {
                            return Err(Error(format!("{label} connection timeout")));
                        }
                        thread::sleep(Duration::from_millis(30));
                    }
                } else if mode_owned == "local" {
                    let _ = tx.try_send(DebugEvent::Output(
                        "Local GDB/MI session ready (host binary)\n".into(),
                    ));
                }
                let mut gdb = OwnedChild::spawn(
                    Command::new(&config.gdb)
                        .args(["--nx", "--nh", "--quiet", "--interpreter=mi2"])
                        .current_dir(&root)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped()),
                )?;
                let mut input = gdb.0.stdin.take().expect("piped stdin");
                let (output, reads) = mpsc::sync_channel(256);
                let dropped = Arc::new(AtomicU64::new(0));
                let stdout = capture(
                    gdb.0.stdout.take().expect("stdout"),
                    output.clone(),
                    false,
                    dropped.clone(),
                );
                let stderr = capture(
                    gdb.0.stderr.take().expect("stderr"),
                    output,
                    true,
                    dropped.clone(),
                );
                let session = (|| -> Result<()> {
                    let mut startup = std::collections::VecDeque::from([
                        "-gdb-set auto-load off".to_string(),
                        "-gdb-set mi-async on".into(),
                        format!(
                            "-file-exec-and-symbols {}",
                            quote(
                                elf.to_str()
                                    .ok_or_else(|| Error("GDB ELF path must be UTF-8".into()))?
                            )
                        ),
                    ]);
                    if mode_owned != "local" {
                        startup
                            .push_back(format!("-target-select remote {}", config.remote.trim()));
                    }
                    let mut token = 1u64;
                    let mut pending = true;
                    let mut deadline = Instant::now();
                    let mut buffer = String::new();
                    writeln!(input, "{token}{}", startup.pop_front().expect("startup"))?;
                    input.flush()?;
                    loop {
                        if cancelled.load(Ordering::Acquire) {
                            break;
                        }
                        if let Some(status) = gdb.0.try_wait()? {
                            return Err(Error(format!("GDB exited unexpectedly: {status}")));
                        }
                        if pending && deadline.elapsed() > timeout {
                            return Err(Error("GDB startup/remote connection timeout".into()));
                        }
                        if let Some(server) = &server {
                            for event in server.drain() {
                                match event {
                                    ProcessEvent::Output(text, _) => {
                                        let _ = tx.try_send(DebugEvent::Output(format!(
                                            "Server: {text}"
                                        )));
                                    }
                                    ProcessEvent::Finished(code, _) => {
                                        return Err(Error(format!("Debug server exited: {code:?}")))
                                    }
                                    _ => {}
                                }
                            }
                        }
                        for event in reads.try_iter() {
                            if let ProcessEvent::Output(text, err) = event {
                                let _ = tx.try_send(DebugEvent::Output(text.clone()));
                                if err {
                                    continue;
                                }
                                buffer.push_str(&text);
                                while let Some(end) = buffer.find('\n') {
                                    let line: String = buffer.drain(..=end).collect();
                                    if let Some(record) = parse_mi(&line) {
                                        if pending
                                            && record.kind == '^'
                                            && record.token == Some(token)
                                        {
                                            if record.class == "error" {
                                                return Err(Error(format!(
                                                    "GDB startup: {}",
                                                    record.data["msg"]
                                                )));
                                            }
                                            if let Some(command) = startup.pop_front() {
                                                token += 1;
                                                writeln!(input, "{token}{command}")?;
                                                input.flush()?;
                                                deadline = Instant::now();
                                            } else {
                                                pending = false;
                                                let _ = tx.try_send(DebugEvent::Connected);
                                            }
                                        }
                                        tx.try_send(DebugEvent::Record(record)).map_err(|_| Error("Debugger frontend event overflow; stopping session".into()))?;
                                    }
                                }
                                if buffer.len() > 65536 {
                                    return Err(Error("GDB output record exceeds 64 KiB".into()));
                                }
                            }
                        }
                        if dropped.load(Ordering::Relaxed) != 0 {
                            return Err(Error(
                                "GDB output overflow; stopping to avoid inconsistent state".into(),
                            ));
                        }
                        if !pending {
                            let mut exiting = false;
                            for msg in rx.try_iter() {
                                token += 1;
                                match msg {
                                    SessionMsg::Cmd(command) => {
                                        writeln!(input, "{token}{}", command.mi())?;
                                        input.flush()?;
                                    }
                                    SessionMsg::Exit => {
                                        let _ = writeln!(input, "{token}-gdb-exit");
                                        let _ = input.flush();
                                        exiting = true;
                                        break;
                                    }
                                }
                            }
                            if exiting {
                                let wait_end = Instant::now() + Duration::from_millis(250);
                                while Instant::now() < wait_end {
                                    if gdb.0.try_wait().ok().flatten().is_some() {
                                        break;
                                    }
                                    thread::sleep(Duration::from_millis(10));
                                }
                                break;
                            }
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Ok(())
                })();
                gdb.terminate();
                let _ = stdout.join();
                let _ = stderr.join();
                drop(server);
                session
            })();
            let _ = finished_tx.try_send(result.map_err(|error| error.to_string()));
        });
        Ok(Self {
            commands,
            events,
            completion,
            stop,
            worker: Some(worker),
        })
    }
    /// Queue one supported MI operation. Read-only expression checks apply to [`DebugCommand::Evaluate`].
    pub fn command(&self, command: DebugCommand) -> Result<()> {
        if let DebugCommand::Evaluate(ref expr) = command {
            validate_readonly_expr(expr)?;
        }
        self.commands
            .try_send(SessionMsg::Cmd(command))
            .map_err(|e| Error(format!("Debugger command unavailable: {e}")))
    }
    /// Request a graceful `-gdb-exit` before stopping the worker and server processes.
    pub fn stop(&mut self) {
        let _ = self.commands.try_send(SessionMsg::Exit);
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
    /// Nonblocking event drain.
    pub fn drain(&self) -> Vec<DebugEvent> {
        let mut events: Vec<_> = self.events.try_iter().collect();
        if let Ok(result) = self.completion.try_recv() {
            events.extend(self.events.try_iter());
            if let Err(error) = result {
                events.push(DebugEvent::Error(error));
            }
            events.push(DebugEvent::Stopped);
        }
        events
    }
    /// Detect worker termination even if the event queue overflowed.
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.is_finished())
    }
}
impl Drop for DebugSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Execute a sequence of GDB/MI commands against a local ELF binary and return structured records.
pub fn run_scripted_local(
    root: &Path,
    gdb: &str,
    elf: &Path,
    commands: Vec<DebugCommand>,
    timeout: Duration,
) -> Result<Vec<MiRecord>> {
    let config = DebugConfig {
        gdb: gdb.to_string(),
        mode: "local".into(),
        elf: elf.to_string_lossy().into_owned(),
        timeout_secs: timeout.as_secs().clamp(1, 120),
        ..DebugConfig::default()
    };
    let session = DebugSession::start(root, &config)?;
    let start = Instant::now();
    let mut records = Vec::new();
    let mut connected = false;

    while !connected {
        if start.elapsed() > timeout {
            return Err(Error("Timed out waiting for GDB/MI initialization".into()));
        }
        for ev in session.drain() {
            match ev {
                DebugEvent::Connected => connected = true,
                DebugEvent::Record(r) => records.push(r),
                DebugEvent::Error(e) => return Err(Error(e)),
                DebugEvent::Stopped => return Err(Error("GDB stopped before connecting".into())),
                DebugEvent::Output(_) => {}
            }
        }
        if !connected {
            thread::sleep(Duration::from_millis(10));
        }
    }

    for cmd in commands {
        let expect_stop = cmd.is_exec();
        session.command(cmd)?;
        let cmd_start = Instant::now();
        let mut settled = false;
        while !settled {
            if start.elapsed() > timeout || cmd_start.elapsed() > timeout {
                return Err(Error(
                    "Timed out waiting for GDB/MI command response".into(),
                ));
            }
            for ev in session.drain() {
                match ev {
                    DebugEvent::Record(r) => {
                        let done_non_exec = !expect_stop && r.kind == '^';
                        let done_exec = (r.kind == '*' && r.class == "stopped")
                            || (r.kind == '^' && r.class == "error");
                        records.push(r);
                        if (expect_stop && done_exec) || done_non_exec {
                            settled = true;
                        }
                    }
                    DebugEvent::Error(e) => return Err(Error(e)),
                    DebugEvent::Stopped => {
                        settled = true;
                    }
                    DebugEvent::Connected | DebugEvent::Output(_) => {}
                }
            }
            if !settled {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    Ok(records)
}
