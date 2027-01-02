# Architecture

EmbedIDE is a Cargo workspace. Everything that is not drawing characters on a terminal lives in
frontend-independent crates, so another frontend (a future native GUI) can reuse it.

```text
                         embed (embedide-cli)
         subcommands (cmd_binary, cmd_embed, cmd_ai), JSON envelopes,
         KAIC schema:2 context contract, `embed` TUI launcher
                                  │
        ┌─────────────────────────┼───────────────────────────┐
 embedide-terminal           embedide-build                 embedide-ai
 TUI: panels, keys,          prepare → plan → run:          providers, CLI backends,
 theme, PTY terminal,        native / Make / CMake /        agent runtime, policy,
 binview, live SVD/Debug     Cargo / Zig, tasks DAG         skills, completion, context
        │                           │                            │
 embedide-editor             embedide-toolchains          embedide-workspace
 piece table, undo,          discover / select            embedide.toml, config.toml,
 Vim input, syntax,          compilers & rustup targets   templates (Cortex-M/RV32/AVR),
 indent, completion          (installs nothing)           atomic writes
        │
 embedide-core ── processes, LSP client, diagnostics, ELF/HEX/DWARF/disassembly,
                  binintel (Flash/RAM/ABI/diff/vector validation), index (incremental
                  FNV-1a graph), svd (CMSIS-SVD bitfields), explorer, serial, GDB/MI
 embedide-project ── project discovery, legacy embedide.json compatibility
```

## Crates & Key Modules

| Crate | Responsibility | Notable Modules |
|---|---|---|
| `embedide-editor` | UTF-8 piece-table buffer with bounded undo (`begin_group`/`finish_group`/`substitute`/`replace_keep_group`), Vim-style input parser (`Key` → `Action`, `IdeAction::{GotoDefinition, References, Hover, JumpBack}`), executor, pure-Rust incremental syntax lexers (C/C++, Rust, Zig, Fortran, Python, Go, Assembly, Makefile, LinkerScript, R, Shell, TOML), indentation & opt-in `auto_pairs`, completion ranking | no I/O, no terminal types; offsets are bytes on scalar boundaries |
| `embedide-core` | cancellable processes (own process group, no shell), LSP client (`definition`, `hover`, `references`, `rename`, `signature_help`, `cancel_latest`, buffered early diagnostics, `pyright`/`basedpyright`/`pylsp`/`gopls` defaults), diagnostics parsers (GCC/Clang/rustc/Go/Python/gfortran/NASM/GAS/ld/ld.lld/make, ANSI strip), ELF/HEX/disassembly, binary intelligence, incremental index, CMSIS-SVD parser, explorer, serial (`dtyU*`/`cuaU*`/`com*` discovery), GDB/MI, `NativeConfig` | `elf.rs` (`Relocation::kind_name`, `DwarfSummary`, `inspect_dwarf`), `binintel.rs` (`validate_firmware`, `VectorTableCheck`, `LinkerMapInfo.discarded_sections`, `find_project_root_for_binary`), `index.rs` (FNV-1a `content_hash`, 1.5 s same-second re-hash, PID + `AtomicU64` temp saves, BFS impact), `svd.rs` (`SvdDevice::decode_address`, cyclic `derivedFrom` guard), `debug.rs` (`validate_readonly_expr`, `decode_mi_memory_le`/`be`, `classify_openocd_error`, unquoted `-target-select remote`), `hardware.rs` (`probe_hint_for_vid`, `SerialPortEntry.probe_hint`, BSD/Hurd serial discovery) |
| `embedide-workspace` | `embedide.toml` manifest (`ManifestDebug`), user `config.toml` (`[ai]`, `[keys]`, `relative_line_numbers`, `auto_pairs`), project templates, atomic file writes | `templates.rs` (`ENTRY(Reset_Handler)`, `-Wl,-e`, `.weak` startup, `c-cortex-m`, `rust-cortex-m`, `c-riscv`, `c-avr`, `zig-cc` targets); unknown project metadata preserved |
| `embedide-toolchains` | detection, versions, targets and selection of compilers, binutils, debuggers, QEMU, LSPs, `rustup_targets()`, Hurd host triples, and OS package hints (`pacman`, `apt`, `dnf`, `xbps`, `apk`, `pkg`, `pkgin`, `pkg_add`) | installs nothing automatically |
| `embedide-build` | turns project + profile + toolchain choice into a reviewable plan, runs parallel native builds (`--jobs N`), incremental depfiles, POSIX `CC`/`CXX`/`FC =` Makefiles, target-aware NASM formats, and task DAGs | `tasks.rs` (fail-fast dependency execution, `hardware = true` gate) |
| `embedide-ai` | provider wire formats, Claude Code / Codex CLI backends, agent runtime and permission rules, snapshots, skills, inline completion engine, bounded evidence context | `context.rs` (secret redaction & size bounds), `agent/policy.rs` (`embed serial ports` as `CommandClass::Read`, `--confirm-hardware` gated) |
| `embedide-terminal` | full-screen TUI (crossterm, vt100 + portable-pty, DEC Mode 2026 synchronized output, obsidian-amber / Bone theme tokens) and line/batch editor frontends | `tui/workspace.rs` (LSP nav/hover/sig/rename + `ProjectIndex` fallback, fuzzy `Ctrl+K`, recursive `Ctrl+P`, fallback project search, `debug_qemu`, clickable tabs/panels, live SVD/Debug `:svd`, `:periph`, `:reg`, `:eval`, `:debug-restart`), `tui/binview.rs` (`[5] memory`, `[6] relocs`) |
| `embedide-cli` | `embed` binary: clap subcommands, `--json` envelopes, serial bridge | `cmd_binary.rs` (`embed binary inspect --validate --ld --abi --startup`, `size`, `diff`), `cmd_embed.rs` (`svd`, `index`, `task`, `debug`, `serial ports`, `context`) |
| `embedide-project` | non-destructive project discovery and legacy `embedide.json` support | |

Workspace policy: `unsafe_code = "forbid"`, `missing_docs = "warn"`, Rust 1.85+.

## The TUI & Live SVD / Debugging Integration

`tui/workspace.rs` owns the application state and key routing. One event loop polls terminal events
(20–50 ms), handles input, collects background results in `tick()`, and redraws only changed cells.

Key routing order: panel chords → dialogs → completion popup → global shortcuts → focused panel
(terminal passes keys through; AI panel; explorer; output panels; editor). `Ctrl-Q` exits cleanly
and restores terminal modes (`\x1b[?25h`, `\x1b[?1049l`, `\x1b[?2004l`).

`Panel::Debug` integrates GDB/MI with optional CMSIS-SVD register decoding:
- `:svd <path>` loads and validates a bounded CMSIS-SVD XML file.
- `:periph <name>` lists registers for a peripheral with offsets and addresses.
- `:reg <PERIPH.REG|0xADDR>` issues a read-only `ReadMemory` request and auto-decodes bitfields when GDB is active, or prints the static SVD layout offline.
- `:eval <expr>` enforces `validate_readonly_expr()` before sending `-data-evaluate-expression`.
- `:debug-restart` requires explicit confirmation before restarting a session.

Background services run on threads and report through channels: builds (`ProcessTask`), LSP servers,
terminal PTY, serial monitor, GDB/MI (`DebugSession`), and the AI worker. `Drop`/shutdown stops all
children and process groups; `DebugSession::stop()` sends `-gdb-exit` before fallback termination.

## KAIC Engineering Context Contract (`embed context`, `schema: 2`)

External agents (such as KAIC) consume structured engineering evidence via:
`embed context [--elf PATH] [--svd PATH] [--map PATH] [--ld PATH] [--include-symbols] [--json]`

`schema: 2` retains all v1 fields and adds structured sections:
- `diagnostics` (persistent/recent build diagnostics)
- `symbols_and_deps` (incremental index summary, optional symbol graph)
- `elf_analysis` (header, sections, relocations, DWARF, ABI, startup/vector validation)
- `memory_usage` (Flash/RAM totals and linker map breakdown)
- `debugger_state` (configured debug mode, target, ELF, simulation vs. hardware status)
- `svd_metadata` (loaded device, peripherals, registers)
- `toolchain_capabilities` (detected compilers, binutils, debuggers, QEMU, `rustup_targets`)
- `last_task_result` (most recent task DAG outcome)

EmbedIDE does not duplicate the KAIC agent harness and remains fully usable offline without AI.

## Safety Boundaries

- Processes are launched with explicit argument vectors, never through shell interpolation.
- `DebugSession::start()` validates `config.remote` against empty strings, whitespace, NUL, quotes, and backslashes, and passes it unquoted to `-target-select remote`.
- Read-only debugging inspection enforces `validate_readonly_expr()` to block assignments (`=`, `+=`, etc.), `++`, `--`, `set `, `call `, and control characters so hardware registers are never accidentally modified.
- Physical hardware operations (`flash`, `hardware = true` tasks, `--confirm-hardware`) require explicit authorization and confirmation.
- Files are written atomically (PID + sequence temp file, flush, rename); saves refuse to overwrite files modified on disk; new files use exclusive opens.
- Secrets are never written to configuration, logs, or error messages (`redact`, `sanitize`).
- Output from programs, files, and models is stripped of terminal control sequences before display.
- All parsers (ELF, DWARF, CMSIS-SVD, GDB/MI, LSP headers, index JSON) enforce strict bounds and reject malformed or cyclic inputs without panicking.

## Testing Layers

| Layer | Where |
|---|---|
| unit and integration tests | `crates/*/src` (`#[cfg(test)]`) and `crates/*/tests/` (`434` tests passing) |
| adversarial binary/SVD/index tests | `crates/embedide-core/tests/binary.rs`, `src/svd.rs`, `src/index.rs` |
| live GDB/MI & RSP stub tests | `crates/embedide-core/tests/services.rs` (local GDB + loopback QEMU-mode RSP stub) |
| mock CLIs and servers | `crates/embedide-ai/tests/fixtures/mock_cli.py`, `mock_agent.py`; local HTTP mock |
| real binary through PTY | `scripts/check-embed-pty.py`, `check-workspace-pty.py`, `check-tui-pty.py`, `check-terminal-pty.py` |
| CLI contract & benchmarks | `scripts/check-native-cli.py`, `check-serial-bridge.py`, `scripts/bench-competitive.py` (18 scenarios) |
| real multi-arch builds | `crates/embedide-cli/tests/cli.rs` + offline `rust-cortex-m`/`c-cortex-m`/`c-riscv`/`x86` checks |

See [status.md](status.md), [compatibility-matrix.md](compatibility-matrix.md), and [benchmarks.md](benchmarks.md) for verified results and limitations.
