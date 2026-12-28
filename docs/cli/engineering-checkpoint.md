# EmbedIDE Engineering Checkpoint (`v0.3.0`)

## Release Summary (`0.3.0` — Local Build Ready, Push/Publish Pending User Confirmation)

1. **Controls, Editor & Input (`embedide-editor`, `embedide-terminal`)**
   - Fixed downward Visual UTF-8 indent, `v` on empty line, `cc` indent, standalone `\r` normalization (preserving literal `\r\n`), `JoinLines`/`SwapVisualEnds`/`VisualPaste`, and opt-in `auto_pairs` (default `false` programmatically, enabled in TUI via `user.editor.auto_pairs`).
   - Added `Editor::{begin_group, finish_group, substitute, replace_keep_group}`, `:s///[g]` / `:%s///[g]`, `:set rnu/nornu/autopairs/noautopairs`, and expanded valid key chords (`alt+x`, `shift+f1..12`, `ctrl+shift+a..z`, `ctrl+pageup`/`pagedown`, `ctrl+]`, `alt+shift+a..z`).
   - Fixed `draw_status_bar` overflow on 80×24 terminals: secondary metadata (`LF`, `4sp`, `local`, etc.) drops automatically when an error or notification would be clipped.

2. **TUI Interface (`embedide-terminal`)**
   - Canonical **Carbon Max** / **Bone Max** tokens from `Desige/embedide-palette.json` (`#C8562A` / `#B84A20`), DEC Mode 2026 synchronized output, brand `EmbedIDE 0.3.0` bar, non-rotating clickable tabs, clickable bottom panel tabs (`PROBLEMS(N)..HELP`), `F6`/`Ctrl+]` skipping hidden panels, `F4`/`Shift+F4`, `Ctrl+W` dirty-binary guard, `HoverCard` overlay, fuzzy `Ctrl+K` palette, recursive `Ctrl+P`, pure-Rust project search fallback when `rg` is absent, and Explorer `n`/`N`/`R`/`d`/`Delete`/`.`.
   - Verified both themes visually via real `120×36` PTY PNG captures inspected with `read_file` (Bone Max configured via `embedide.json` → `native.theme: "light"`, fixed inaccurate doc wording in `docs/cli/tui.md`).

3. **Languages, Syntax, Diagnostics & LSP (`embedide-editor`, `embedide-core`, `embedide-build`)**
   - Pure-Rust incremental lexers audited/extended for C, C++, Rust, Zig, Fortran, Python, Go, Assembly, Makefile, LinkerScript, R, Shell, TOML (no `tree-sitter`, preserving `unsafe_code = "forbid"` and zero new external dependencies).
   - `LSP_LANGUAGES` expanded to 8 (`rust`, `c`, `cpp`, `zig`, `python`, `go`, `fortran`, `r`), adding `pyright`/`basedpyright`/`pylsp` and `gopls` defaults, `resolve_program`, `definition`/`hover`/`references`/`rename`/`signature_help`, `cancel_latest`, buffered early diagnostics, and offline `ProjectIndex` fallback (`gd`/`F12`, `Ctrl+O`, `K`, `gr`/`Shift+F12`, `Shift+F6`).
   - Diagnostics parser (`diagnostics.rs`) extended with ANSI stripping, `-W...`, human `rustc`, Go, Python tracebacks, GNU/BSD `make`, `ld`/`ld.lld` `referenced by`, and gfortran `<10`.
   - `Makefile` generator uses POSIX `CC =`/`CXX =`/`FC =` (avoiding GNU make's built-in `f77`/`g++` trap) and target-aware `nasm_format`.

4. **Autocomplete**
   - Unified LSP + project symbols + keywords + snippets with fuzzy ranking, doc/signature preview, snippet expansion via `replace_keep_group`, `Ctrl+E` dismiss keeping Insert mode, and stale cancellation.

5. **Embedded Workflows & Portability (`embedide-core`, `embedide-toolchains`, `embedide-workspace`)**
   - Added `ManifestDebug` / `debug_qemu` palette command, NetBSD/OpenBSD/Hurd serial discovery (`dtyU*`/`cuaU*`/`com*`), Hurd host triples (`x86_64-gnu`/`i686-gnu`), and per-OS package hints (`pacman`, `apt`, `dnf`, `xbps`, `apk`, `pkg`, `pkgin`, `pkg_add`).
   - `Cargo.lock` diff contains **only** the 9 `embedide-*` version bumps (`0.2.0-alpha.2` → `0.3.0`); zero external crate changes.

## Verified Evidence (`0.3.0`)
- `cargo fmt --all -- --check`: **clean**.
- `cargo clippy --workspace --all-targets --locked -j 4 -- -D warnings`: **0 warnings**.
- `cargo test --workspace --locked -j 4 -- --test-threads=2`: **`453` passed, `0` failed, `0` ignored** (`42` suites).
- `target/release/embed` (`glibc`, stripped): **`11,179,216` B**, `SHA-256: 542ce4988106af5a8c1608b5d5130f5b33ee302cc647ad373eaa541426605166`.
- `target/x86_64-unknown-linux-musl/release/embed` (`musl` static-pie, stripped, no `PT_INTERP`): **`11,225,688` B**, `SHA-256: 516dd185c63b010aaace160994d045e7bed50bdad4873a157115b07a489b3c9d`.
- `check-native-cli.py`: **`10/10`** (`glibc`, `0.176 s`) and **`10/10`** (`musl`, `0.190 s`).
- `check-workspace-pty.py --measure`: **`7/7`** (`15.850 s`, live RSS `9,152 KiB`, resize-to-redraw `0.207 ms`, `0` idle ticks / 500 ms).
- `check-terminal-pty.py --measure` (`embedide-terminal`): **`4/4`** (`0.412 s`, `0 B` median `1.30 ms`, empty RSS `3,752 KiB`).
- Focused v0.3.0 PTY smoke (`v030_pty_smoke.py`): **`V030_PTY_SMOKE_OK`** (panels `Alt+1/2/3`, PTY shell, `Ctrl+C`, `HISTORY` scrollback, live `clangd ready`, `F5 → F3 → Enter`, `:%s///g`, `:w`, rebuild exit 0, `:mouse` off, clean `Ctrl+Q` restore, zero leaked processes).
- Multi-language build/run: **9/9** (C/gcc, C++/g++, Rust/cargo, Zig, Fortran/gfortran, Python, Go, NASM, GNU as) + `embed build` Makefile C, native Fortran, and generated Fortran `Makefile` (`make run → MKF_OK`).
- Live LSP via real PTY: `clangd` (`strlen`), `rust-analyzer` (`rust-analyzer`), `zls` (`mem`); graceful offline fallback: Fortran (`alpha_sensor`), Python (`calibrate_gyro`), Go (`measureTemp`).
- `bench-competitive.py`: **`18/18` (`100.0%`)**, cold CLI startup `1.31 ms` median, `--version` RSS `20,116 KiB`.
- Cross-checks: `cargo check --workspace --locked` passed for `x86_64-unknown-freebsd` and `x86_64-unknown-netbsd`.

## Current Blockers & Known Limitations
- Legacy `scripts/check-embed-pty.py` (`38` pre-`0.3.0` tests) reports `2` passed / `36` failed strictly due to legacy ASCII format expectations (`NORMAL | ...`, `> EXPLORER`, `ASSISTANT · NORMAL`, `> TERMINAL |`, `|`); needs a dedicated follow-up update to `0.3.0` pill/box-drawing markers.
- GNU/Hurd is **unsupported** due to 3 upstream `Cargo.lock` blockers: `serialport 4.10.1`, `nix 0.26.4`, and `portable-pty 0.9.0` → `serial2 0.2.39`.
- FreeBSD remote SSH host `kirpich@100.105.250.77:22` timed out (`exit 255`); Void/Alpine/Chimera/NetBSD/OpenBSD live hosts unavailable in this session.
- `qemu-system-arm`, `qemu-system-riscv32`, `openocd`, `arm-none-eabi-gcc`, `riscv64-elf-gcc`, `avr-gcc`, `gopls`, `pylsp`, `pyright`, `fortls`, and physical MCU boards are not installed/attached (`hardwareVerified: false`).
- TUI PTY first-frame startup remains `2,014.93 ms`.
- Git push and GitHub release publication are intentionally held pending user confirmation.
