//! Explicit hardware operations. Planning never writes to a device.
use crate::{
    config::{SerialConfig, Target},
    BuildPlan, BuildSystem, Error, ProcessSpec, Result,
};
use serialport::{DataBits, FlowControl, Parity, StopBits};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// Validate a probe-rs ELF download with an exact chip and probe selection.
/// probe-rs performs chip matching and verification; mass erase/fuses are unavailable.
pub fn flash_plan(root: &Path, target: &Target, executable: &str) -> Result<BuildPlan> {
    let required = |value: &Option<String>, name: &str| -> Result<String> {
        value
            .as_ref()
            .filter(|s| {
                !s.trim().is_empty() && !s.starts_with('-') && !s.contains(['\n', '\r', '\0'])
            })
            .cloned()
            .ok_or_else(|| Error(format!("Flash requires explicit {name}")))
    };
    let chip = required(&target.chip, "chip")?;
    let probe = required(&target.probe, "probe VID:PID:serial")?;
    let parts: Vec<_> = probe.split(':').collect();
    if parts.len() != 3
        || parts[2].is_empty()
        || u16::from_str_radix(parts[0], 16).is_err()
        || u16::from_str_radix(parts[1], 16).is_err()
    {
        return Err(Error(
            "Probe must be an unambiguous VID:PID:serial selector".into(),
        ));
    }
    let path = root
        .join(required(&target.artifact, "ELF artifact")?)
        .canonicalize()?;
    let mut file = std::fs::File::open(&path)?;
    let mut header = [0; 20];
    file.read_exact(&mut header)?;
    if &header[..4] != b"\x7fELF" {
        return Err(Error(
            "Only ELF artifacts are supported by this flash workflow".into(),
        ));
    }
    if let Some(triple) = &target.compiler_target {
        let machine = if header[5] == 2 {
            u16::from_be_bytes([header[18], header[19]])
        } else {
            u16::from_le_bytes([header[18], header[19]])
        };
        if (triple.starts_with("thumb") || triple.starts_with("arm")) && machine != 40
            || triple.starts_with("riscv") && machine != 243
        {
            return Err(Error(
                "ELF architecture does not match configured compiler target".into(),
            ));
        }
    }
    Ok(BuildPlan {
        directory: root.into(),
        system: BuildSystem::Cargo,
        steps: vec![ProcessSpec {
            program: executable.into(),
            args: vec![
                "download".into(),
                "--chip".into(),
                chip,
                "--probe".into(),
                probe,
                "--verify".into(),
                path.to_str()
                    .ok_or_else(|| Error("Flash artifact path must be UTF-8".into()))?
                    .into(),
            ],
        }],
    })
}

/// Enumerate actual serial devices on demand; errors are never replaced by demo devices.
pub fn serial_ports() -> Result<Vec<String>> {
    match serialport::available_ports() {
        Ok(ports) => Ok(ports
            .into_iter()
            .map(|port| format!("{}  {:?}", port.port_name, port.port_type))
            .collect()),
        Err(e) => {
            if let Some(paths) = fallback_serial_ports(&e) {
                Ok(paths
                    .into_iter()
                    .map(|path| format!("{path}  Unknown"))
                    .collect())
            } else {
                Err(Error(format!("Serial enumeration: {e}")))
            }
        }
    }
}

/// One enumerated serial device with the metadata the OS reports.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SerialPortEntry {
    /// Device path or name (e.g. /dev/ttyACM0, COM3).
    pub name: String,
    /// usb, pci, bluetooth or unknown.
    pub kind: &'static str,
    /// USB vendor id, when known.
    pub vid: Option<u16>,
    /// USB product id, when known.
    pub pid: Option<u16>,
    /// USB serial number, when known.
    pub serial_number: Option<String>,
    /// USB manufacturer string, when known.
    pub manufacturer: Option<String>,
    /// USB product string, when known.
    pub product: Option<String>,
    /// Recognized debug probe / USB-UART bridge hint derived from USB VID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_hint: Option<&'static str>,
}

/// Identify common embedded debug probes and USB-UART bridges by USB Vendor ID.
pub fn probe_hint_for_vid(vid: u16) -> Option<&'static str> {
    match vid {
        0x0483 => Some("ST-Link (STMicroelectronics)"),
        0x1366 => Some("SEGGER J-Link"),
        0x0d28 => Some("CMSIS-DAP / DAPLink"),
        0x2e8a => Some("Raspberry Pi Pico / Picoprobe"),
        0x303a => Some("Espressif USB-Serial/JTAG"),
        0x0403 => Some("FTDI USB-UART/JTAG"),
        0x10c4 => Some("Silicon Labs CP210x"),
        0x1a86 => Some("WCH CH340/CH341"),
        _ => None,
    }
}

fn fallback_serial_prefixes() -> &'static [&'static str] {
    if cfg!(target_os = "netbsd") {
        &["dtyU", "ttyU", "dty0"]
    } else if cfg!(target_os = "openbsd") {
        &["cuaU", "ttyU", "cua0"]
    } else if cfg!(target_os = "hurd") {
        &["com"]
    } else {
        &[]
    }
}

fn is_unsupported_enumeration(error: &serialport::Error) -> bool {
    if matches!(
        error.kind(),
        serialport::ErrorKind::Io(std::io::ErrorKind::Unsupported)
    ) {
        return true;
    }
    let msg = error.to_string().to_ascii_lowercase();
    msg.contains("unimplemented")
        || msg.contains("not implemented")
        || msg.contains("unsupported")
        || msg.contains("not supported")
}

fn scan_dev_prefixes(dev_dir: &Path, prefixes: &[&str]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dev_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if prefixes.iter().any(|p| name_str.starts_with(p)) {
            found.push(
                dev_dir
                    .join(name_str.as_ref())
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    found.sort();
    found.dedup();
    found
}

fn fallback_serial_ports(error: &serialport::Error) -> Option<Vec<String>> {
    let prefixes = fallback_serial_prefixes();
    if prefixes.is_empty() || !is_unsupported_enumeration(error) {
        return None;
    }
    Some(scan_dev_prefixes(Path::new("/dev"), prefixes))
}

/// Enumerate serial devices with structured metadata. An empty list stays empty.
pub fn serial_port_entries() -> Result<Vec<SerialPortEntry>> {
    let ports = match serialport::available_ports() {
        Ok(ports) => ports,
        Err(e) => {
            if let Some(paths) = fallback_serial_ports(&e) {
                return Ok(paths
                    .into_iter()
                    .map(|name| SerialPortEntry {
                        name,
                        kind: "unknown",
                        vid: None,
                        pid: None,
                        serial_number: None,
                        manufacturer: None,
                        product: None,
                        probe_hint: None,
                    })
                    .collect());
            }
            return Err(Error(format!("Serial enumeration: {e}")));
        }
    };
    Ok(ports
        .into_iter()
        .map(|p| {
            let mut entry = SerialPortEntry {
                name: p.port_name,
                kind: "unknown",
                vid: None,
                pid: None,
                serial_number: None,
                manufacturer: None,
                product: None,
                probe_hint: None,
            };
            match p.port_type {
                serialport::SerialPortType::UsbPort(info) => {
                    entry.kind = "usb";
                    entry.vid = Some(info.vid);
                    entry.pid = Some(info.pid);
                    entry.probe_hint = probe_hint_for_vid(info.vid);
                    entry.serial_number = info.serial_number;
                    entry.manufacturer = info.manufacturer;
                    entry.product = info.product;
                }
                serialport::SerialPortType::PciPort => entry.kind = "pci",
                serialport::SerialPortType::BluetoothPort => entry.kind = "bluetooth",
                serialport::SerialPortType::Unknown => {}
            }
            entry
        })
        .collect())
}

impl SerialConfig {
    /// Reject unsupported framing before attempting any device access.
    pub fn validate(&self) -> Result<()> {
        if self.port.is_empty()
            || self.baud == 0
            || !(5..=8).contains(&self.data_bits)
            || ![1, 2].contains(&self.stop_bits)
            || !["none", "odd", "even"].contains(&self.parity.as_str())
            || !["none", "software", "hardware"].contains(&self.flow_control.as_str())
            || !["none", "lf", "crlf"].contains(&self.line_ending.as_str())
        {
            return Err(Error("Serial requires port, baud>0, data_bits=5..8, parity=none|odd|even, stop_bits=1|2, flow_control=none|software|hardware, line_ending=none|lf|crlf".into()));
        }
        Ok(())
    }
}
/// Receive events contain raw bytes so invalid UTF-8 and split codepoints remain safe.
#[derive(Debug)]
pub enum SerialEvent {
    /// Received data, capped by a bounded queue.
    Data(Vec<u8>),
    /// Disconnection, read error or write error.
    Error(String),
}
/// Bounded serial worker with a read timeout and explicit outgoing text.
pub struct SerialMonitor {
    events: Receiver<SerialEvent>,
    failure: Receiver<String>,
    outgoing: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    lost: Arc<AtomicU64>,
    config: SerialConfig,
    worker: Option<JoinHandle<()>>,
}
/// Explain a failed open with the next step for the common causes.
fn open_error(port: &str, error: &serialport::Error) -> String {
    let os_perm_hint = if cfg!(target_os = "freebsd") || cfg!(target_os = "openbsd") {
        "typically group `dialer` (devices like `/dev/cuaU0` / `/dev/ttyU0`); on FreeBSD `pw groupmod dialer -m $USER`"
    } else if cfg!(target_os = "netbsd") {
        "typically group `wheel` or `dialer` (callout devices `/dev/dtyU0` / `/dev/dty00`)"
    } else if cfg!(target_os = "hurd") {
        "check device node ownership (devices like `/dev/com0`, `/dev/com1`)"
    } else {
        "often `dialout` or `uucp` (devices `/dev/ttyACM*` / `/dev/ttyUSB*`), add yourself and log in again"
    };
    let os_dev_hint = if cfg!(target_os = "freebsd") || cfg!(target_os = "openbsd") {
        "no such device: check the cable (`usbconfig` / `dmesg`) and pick `/dev/cuaU*` from `ports` (Ctrl+K)"
    } else if cfg!(target_os = "netbsd") {
        "no such device: check the cable (`dmesg`) and pick `/dev/dtyU*` from `ports` (Ctrl+K)"
    } else if cfg!(target_os = "hurd") {
        "no such device: check translator setup and pick `/dev/com*` from `ports` (Ctrl+K)"
    } else {
        "no such device: check the cable and pick a port from `ports` (Ctrl+K)"
    };
    let hint = match error.kind() {
        serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => format!(
            "permission denied: your user needs read/write access to the device; `ls -l {port}` \
             shows its group ({os_perm_hint})"
        ),
        serialport::ErrorKind::NoDevice
        | serialport::ErrorKind::Io(std::io::ErrorKind::NotFound) => os_dev_hint.into(),
        _ => "check device availability and OS permissions".into(),
    };
    format!("Cannot open serial {port}: {error}; {hint}")
}

impl SerialMonitor {
    /// Open a configured port. Does not change OS permissions or reconnect silently.
    pub fn connect(config: &SerialConfig) -> Result<Self> {
        config.validate()?;
        let port = serialport::new(&config.port, config.baud)
            .data_bits(match config.data_bits {
                5 => DataBits::Five,
                6 => DataBits::Six,
                7 => DataBits::Seven,
                _ => DataBits::Eight,
            })
            .parity(match config.parity.as_str() {
                "odd" => Parity::Odd,
                "even" => Parity::Even,
                _ => Parity::None,
            })
            .stop_bits(if config.stop_bits == 2 {
                StopBits::Two
            } else {
                StopBits::One
            })
            .flow_control(match config.flow_control.as_str() {
                "software" => FlowControl::Software,
                "hardware" => FlowControl::Hardware,
                _ => FlowControl::None,
            })
            .timeout(Duration::from_millis(30))
            .open()
            .map_err(|e| Error(open_error(&config.port, &e)))?;
        let (tx, events) = mpsc::sync_channel(128);
        let (failure_tx, failure) = mpsc::sync_channel(1);
        let (outgoing, rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let lost = Arc::new(AtomicU64::new(0));
        let dropped = lost.clone();
        let worker = thread::spawn(move || {
            let mut port = port;
            let mut bytes = [0; 4096];
            while !cancelled.load(Ordering::Acquire) {
                for text in rx.try_iter() {
                    if let Err(e) = port.write_all(&text) {
                        let _ = failure_tx.try_send(format!("Serial write: {e}"));
                        return;
                    }
                }
                match port.read(&mut bytes) {
                    Ok(0) => {
                        let _ = failure_tx.try_send("Serial device returned EOF".into());
                        return;
                    }
                    Ok(n) => {
                        if tx.try_send(SerialEvent::Data(bytes[..n].into())).is_err() {
                            dropped.fetch_add(n as u64, Ordering::Relaxed);
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ) => {}
                    Err(e) => {
                        let _ = failure_tx.try_send(format!("Serial disconnected: {e}"));
                        return;
                    }
                }
            }
        });
        Ok(Self {
            events,
            failure,
            outgoing,
            stop,
            lost,
            config: config.clone(),
            worker: Some(worker),
        })
    }
    /// Nonblocking receive drain.
    pub fn drain(&self) -> Vec<SerialEvent> {
        let mut events: Vec<_> = self.events.try_iter().collect();
        if let Ok(error) = self.failure.try_recv() {
            events.extend(self.events.try_iter());
            events.push(SerialEvent::Error(error));
        }
        events
    }
    /// Bounded transmission; receive-only is enforced in the service.
    pub fn send(&self, text: &str) -> Result<()> {
        if text.len() > 4096 {
            return Err(Error("Serial message exceeds 4 KiB".into()));
        }
        let mut bytes = text.as_bytes().to_vec();
        match self.config.line_ending.as_str() {
            "lf" => bytes.push(b'\n'),
            "crlf" => bytes.extend(b"\r\n"),
            _ => {}
        }
        self.send_bytes(&bytes)
    }
    /// Bounded transmission of raw bytes, exactly as given (binary-safe).
    pub fn send_bytes(&self, bytes: &[u8]) -> Result<()> {
        if self.config.receive_only {
            return Err(Error(
                "Serial receive_only=true; transmission disabled".into(),
            ));
        }
        if bytes.len() > 4098 {
            return Err(Error("Serial message exceeds 4 KiB".into()));
        }
        self.outgoing
            .try_send(bytes.to_vec())
            .map_err(|e| Error(format!("Serial transmission unavailable: {e}")))
    }
    /// Queue overflow is observable; pause in the frontend never stops receiving.
    pub fn dropped_bytes(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
    /// Detect unexpected termination without blocking.
    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.is_finished())
    }
}
impl Drop for SerialMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_dev_scan_filters_sorts_and_handles_missing_dir() {
        let dir = std::env::temp_dir().join(format!("embedide-serial-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "dtyU1", "dtyU0", "ttyU0", "dty00", "cuaU1", "cuaU0", "cua00", "com1", "com0", "null",
            "random",
        ] {
            std::fs::write(dir.join(name), "").unwrap();
        }

        let netbsd = scan_dev_prefixes(&dir, &["dtyU", "ttyU", "dty0"]);
        assert_eq!(
            netbsd,
            ["dty00", "dtyU0", "dtyU1", "ttyU0"]
                .iter()
                .map(|n| dir.join(n).to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        );
        let openbsd = scan_dev_prefixes(&dir, &["cuaU", "ttyU", "cua0"]);
        assert_eq!(
            openbsd,
            ["cua00", "cuaU0", "cuaU1", "ttyU0"]
                .iter()
                .map(|n| dir.join(n).to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        );
        let hurd = scan_dev_prefixes(&dir, &["com"]);
        assert_eq!(
            hurd,
            ["com0", "com1"]
                .iter()
                .map(|n| dir.join(n).to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        );
        assert!(scan_dev_prefixes(&dir.join("missing"), &["com"]).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_enumeration_classifier_matches_expected_errors() {
        let err = serialport::Error::new(
            serialport::ErrorKind::Unknown,
            "available_ports is unimplemented on this OS",
        );
        assert!(is_unsupported_enumeration(&err));
        let io_err = serialport::Error::new(
            serialport::ErrorKind::Io(std::io::ErrorKind::Unsupported),
            "unsupported",
        );
        assert!(is_unsupported_enumeration(&io_err));
        let other = serialport::Error::new(serialport::ErrorKind::NoDevice, "no such device");
        assert!(!is_unsupported_enumeration(&other));
    }
}
