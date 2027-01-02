# Changelog

## `embed` 0.3.0 — 2027-01-02

### Interface
- New default theme **obsidian-amber**: no bright separators or filled headers, no green or teal; the only
  filled element is the mode badge.
- One status line replaces the top bar and the editor footer. Tabs sit above the editor only.
- The bottom drawer starts collapsed to one row; builds, panel commands and F4 open it, Esc collapses it.
- Explorer: plain `▸`/`▾` tree, dot files hidden until `.`. **Behaviour change:** they were shown before.
- New `[ui]` section in `config.toml` (theme, transparency, ASCII glyphs, dot files, colour overrides);
  older binaries reject a file that contains it.

### Security
- **Projects no longer choose programs to run.** Language server commands, `native.tools`,
  `native.binary.objdump`/`llvm_objdump` and code-selecting `native.environment` variables in
  `embedide.json` / `embedide.local.json` are ignored. **Action needed:** move such settings to `[native]`
  in your `config.toml`.
- `embedide.toml` `[env]` and task `env` follow the same rules: code-selecting variables (`CC`, `RUSTFLAGS`,
  `MAKEFLAGS`, `PYTHON*`, `HOME`, …) are ignored and reported. **Action needed:** set them in your shell, or
  use `[toolchain]` and build flags.
- The R language server starts with `--vanilla`; a GDB remote target starting with `|` is refused.
- Live checks run Python with `-I` outside the project, in a private (`0700`) unique temporary directory;
  `install.sh` uses `mktemp` for everything it downloads.
- Agent approval rules: comments and line continuations are parsed, read commands and variable
  assignments use allowlists, interpreters ask first, and expansions, `>&file` and symlink chains can no
  longer leave the workspace. Expect more approval prompts.
- Control and bidirectional characters in agent text and approval prompts are shown as escapes.
- `embed clean` never claims a directory that existed before the build, and refuses a native output
  directory holding anything but profile outputs (remove such a directory yourself once).
- **Agent mode no longer obeys the project's agent configuration.** `.claude/` settings, `.mcp.json` and
  `.codex/` could run hooks and MCP servers, redirect API requests and skip approval or the sandbox.
  Claude Code now starts with `--setting-sources user`, Codex with `--ignore-rules` and an untrusted
  project; a CLI without these options is refused on such projects. **Behaviour change:** project
  settings, commands and skills of the CLIs are no longer loaded; the root `CLAUDE.md` / `AGENTS.md` is
  passed on as untrusted notes.
- Patterns are checked against the files they match; symlink, compiler/runner override, hardware,
  install and agent-configuration cases now ask. "Allow similar" is much narrower and says what it
  remembers.
- `/cancel` and the end of a turn also stop background processes that left the CLI's process group;
  SIGTERM/SIGHUP stop `embed ai agent` cleanly.
- All provider key variables are removed from agent and `/fix` processes; an API-key login is refused
  before the task is sent.
- `/revert` handles symbolic links and permissions and never writes through a directory that became a
  link.

### Added
- **Full interactive LSP workflow (non-blocking, graceful offline fallback):** added `definition` (`gd` / `F12`, `Location` & `LocationLink`), `jump_back` (`Ctrl+O`), `hover` (`K` floating card), `references` (`gr` / `Shift+F12`), `rename_symbol` (`Shift+F6` / `:rename_symbol`, `changes` & `documentChanges` applied bottom-to-top atomically inside workspace boundaries with undoable open buffers), `signatureHelp` (triggered on `(` / `,`), `cancel_latest` (`$/cancelRequest`), buffered early startup diagnostics during `Initializing`, proper `workspace/applyEdit` reply (`{"applied": false}`), expanded `LSP_LANGUAGES` to `rust`, `c`, `cpp`, `zig`, `python`, `go`, `fortran`, `r`, default servers for Python (`pyright-langserver`/`basedpyright-langserver`/`pylsp`) and Go (`gopls`), auto-start on `open_file`, and `embed doctor` versioned `clangd` discovery.
- **Unified, ranked autocomplete & snippets:** unified `CandidateSource` ranking (`Lsp` > `Project` > `Buffer` > `Snippet` > `Keyword`), scored fuzzy matching (boundary, `HTTPServer` acronyms, gap penalty), overlap-aware `replacement_start()` fixing prefix duplication (`@@import`, `std::std::vector`, `is.is.na`), `expand_snippet()` with `$0`/`$1` cursor positioning inside the same Insert undo group (`Editor::replace_keep_group`), documentation/signature preview pane in the completion popup, colored kind badges, `ProjectIndex` symbol integration, C/Go/Makefile/Assembly/LinkerScript catalogs & snippets, `doc_rev` stale-response guard, and `Ctrl+E` dismiss keeping Insert mode.
- **Richer terminal UI** (look described under *Interface*): stable clickable tab strip (`×`, duplicate
  parent disambiguation, `[BIN]`), line-number gutter with active-line tint and optional relative numbers
  (`:set rnu` / `:set nornu`), matching bracket highlights, inline search match highlights (`[i/N]`),
  `«`/`»` horizontal overflow cues, clickable bottom panel tabs, Visual byte count, DEC Mode 2026
  synchronized output, attribute and cursor-shape deduplication, and terminal restoration on panic.
- **Editor & Vim enhancements:** matching bracket (`%`), `f`/`F`/`t`/`T` character find motions, `dG`/`yG`/`cG`/`dgg`/`ygg`/`cgg`/`d%`/`df`/`dt`, `D`/`C`/`Y`/`J`, Visual `>`/`<`/`o`/`p`/`P`, `:s/find/replace/[g]` & `:%s/find/replace/[g]`, auto-pairs (on by default; `:set noautopairs` turns them off, skip-over closers, smart backspace, Rust lifetime guard), pure-Rust fallback project search when `rg` is absent, fuzzy `Ctrl+K` palette matching command IDs + live shortcut hints + recursive workspace-wide `Ctrl+P` (`file:`) search + paste support in dialogs, Explorer keys (`n`/`N`/`R`/`d`/`Delete`/`.`), and `[keys]` merging from `config.toml`.
- **Embedded & diagnostic upgrades:** wired `embedide.toml [debug]` (`Manifest::debug_settings()`) and added `debug_qemu` with explicit simulation confirmation dialog; ANSI-stripping & `-W...` warning flag extraction, human multi-line `rustc`, Go (`gofmt -e` in `livecheck`), Python tracebacks, GNU/BSD `make` with `Entering`/`Leaving directory` tracking, `ld`/`ld.lld` `referenced by` mapping, separate `[Parser; 2]` for build `stdout`/`stderr`, `"fatal error"` counting, NASM `-f elf32`/`elf64` target awareness, and NetBSD/OpenBSD/Hurd `/dev/` serial fallback enumeration.
- **Language highlighting fixes:** added first-class `Go`, `Makefile`, and `LinkerScript` lexers, case-insensitive extension detection + `.inc`, C++11 multiline raw strings, Rust `r#` raw identifiers & inner strings in attributes, Fortran fixed-form `C`/`c`/`D`/`d` comments, `d-3` exponents & BOZ literals, Zig mid-line `\\` & `@"..."`, Python `""""` & dotted decorators, R dotted identifiers, dialect-aware NASM/GAS highlighting, Shell `"$(cmd)"`, and TOML nested array fixes.

### Changed
- `Cargo.lock`: `serde` 1.0.230 (1.0.229 was yanked), `serde_json` 1.0.158, `url` 2.5.9, `rustix` 1.1.6;
  new dependency `tempfile`.
- The release workflow runs the workspace tests for each target before building the archive.
- `SECURITY.md` describes the current trust model and its limits.

### Fixed
- **Editor & TUI defects:** fixed downward Visual UTF-8 indent crash, `v` on empty line consuming `\n`, `cc` losing leading indentation, `diw` crossing newlines, `b` skipping empty lines, standalone `\r` normalization (preserving literal `\r\n` paste), umask-respecting new-file mode + `hard_link` fallback, `binview::clip` display-cell clipping, `BinaryView` mouse wheel/click, `F6`/`Ctrl+]` focus ring skipping hidden panels and honoring `Focus::Terminal`, `F4`/`Shift+F4` with `Panel::Terminal`, `Ctrl+W` dirty-binary guard on last tab, `ghost_text` ordering after `annotate_diagnostics`, `ActiveLine` padding hiding inline diagnostics, `HISTORY` badge visibility in 80-column Terminal scrollback, `Help`/`Settings`/`Tools` inverted wheel scrolling, editor wheel preserving cursor column, editor click-drag Visual selection, popup click-through, `Problems` click/double-click/wheel, eager `TerminalPane` resize, `guard.rs::set_mouse` state ordering, `unknown_key_commands` false positives, and POSIX/BSD/GNU `Makefile` `CC`/`CXX`/`FC =` overriding GNU `make` built-in `f77`/`g++` defaults.
- **Cross-platform & GNU/Hurd honesty:** expanded `embedide-toolchains` host detection (`x86_64-gnu`/`i686-gnu`) and per-family package hints (`pacman`, `apt`, `dnf`, `xbps`, `apk`, `pkg`, `pkgin`, `pkg_add`). Native GNU/Hurd compilation remains `unsupported` pending upstream `serialport 4.10.1`, `nix 0.26.4`, and `serial2 0.2.39` (via `portable-pty 0.9.0`).
- Agent turns no longer hang when a finished CLI leaves a process holding its output; `/fix` keeps the
  changes reviewable when it is cancelled during a later check; a task that changes nothing keeps the
  previous review.
- `ls *.c` is allowed under `read-only`.
- Completion: a language-server answer that arrived after you had typed on was dropped and the server was
  never asked again (typical for rust-analyzer right after `.`); it is now asked for the current text.
- Narrow terminals: a long status hint no longer hides which panel has the keyboard.
- `scripts/check-embed-pty.py` matches the 0.3.0 interface again.
- `:q!` no longer quits the IDE and silently drops unsaved changes in other documents; it asks first.
- The ELF reader no longer copies a 64 KiB page on every cached read.

## `embed` 0.2.0-alpha.2 — 2026-11-26

### Fixed
- **Critical 100% CPU spin & leaked child processes on terminal close (`POLLHUP`/`SIGHUP`):** switched `crossterm` to `use-dev-tty` (`tty.rs`, avoiding `crossterm 0.29`'s `mio.rs` infinite loop on `Ok(0)` EOF / `Err(EIO)`), added a `nix::poll` pre-check in `TerminalGuard::poll_input` that immediately detects `POLLHUP`/`POLLERR`/`POLLNVAL` and `SIGHUP`/`SIGTERM`/`SIGINT` before entering `crossterm`, added `impl Drop for Workspace` and `impl Drop for livecheck::Runner` (with `process_group(0)` + `killpg(..., SIGKILL)`) so every child process (`fish`/`sh`, LSP, builds, `livecheck`, AI CLI) terminates promptly on every exit path, eliminated panic on writing to a closed `stderr`, and added a PTY hangup regression test.

## `embed` 0.2.0-alpha.1 — 2026-11-24

### Added
- **R language support:** syntax highlighting (`.R`, `.r`, `.Rmd`, `.qmd`, `.Rprofile`, `Rscript`/`R` shebangs), brace auto-indentation, `rscript` toolchain discovery and Linux/FreeBSD package hints, `embed project init --language r` template, native syntax-checking builds via `Rscript --vanilla`, and default LSP wiring (`R --slave -e "languageserver::run()"`).
- **Extended Fortran support:** Fortran 2008/2018 keywords, intrinsics, `iso_fortran_env`/`iso_c_binding`/`ieee_arithmetic`/`omp_lib` highlighting, block-aware auto-indentation (`Rules::Fortran`), automatic `-cpp` for preprocessed uppercase extensions (`.F`, `.F90`+, `.fpp`, `.f18`), multi-module `fortran` project template, and default `fortls` LSP wiring.
- **Portable `Makefile` generation:** `embed project makefile [--out Makefile] [--profile debug] [--force]` and TUI `:makefile` / `:makefile!` (plus `Ctrl+K` palette) generate POSIX/BSD/GNU-compatible Makefiles from `embedide.toml` or detected sources for C, C++, Assembly, Fortran (with topological `.mod` dependency edges), Rust, Zig, and R, without overwriting existing files unless forced.
- **Antigravity (`agy`) AI provider:** first-class subscription CLI backend (`--provider antigravity` / `--provider agy`, TUI `/provider antigravity` / `/provider agy`) with `stream-json` streaming, `agy models` discovery and auth checks, and agent mode (`read-only`, `workspace-write`, and two-phase `approval-required` with `--conversation` resume).
- **Automatic background toolchain installation on IDE open:** `Workspace::open` checks missing required, configured (`[toolchains.defaults]`, `[toolchain]`, `[profiles.*.toolchain]`), or project-language toolchains in the background when `toolchains.auto_install = true` (respecting `EMBEDIDE_OFFLINE=1` and `auto_install = false`), downloads/verifies SHA-256-pinned archives with a live animated Braille spinner, smooth sub-cell progress bar, MiB, and MiB/s readout in both the status bar and `TOOLS` panel, shows OS package hints when no pinned archive applies, and adds `:install_toolchains`.
- **In-editor diagnostics & dynamic live checking (`livecheck`):** gutter `E`/`W` markers with coloured line numbers, inline end-of-line `← E:` / `← W:` messages, diagnostic count badge (`2E 1W`) in the status bar, full cursor-line diagnostic on the bottom editor row, live LSP `textDocument/publishDiagnostics` & `didSave`, R `parse()` error parsing, and a debounced background syntax checker (`-fsyntax-only` for Fortran/C/C++, `Rscript parse`, `python3` AST, `bash -n`/`sh -n`, `zig ast-check`, standalone `rustc`) that updates errors as you edit without creating project artifacts (`:livecheck [on|off]`).
- **Auto-save & auto-save-on-build:** new `[editor]` section in `config.toml` (`live_diagnostics`, `live_diagnostics_delay_ms`, `auto_save`, `auto_save_delay_ms`, `auto_save_on_build`); `F5` / `:build` automatically saves modified text buffers before building (`auto_save_on_build = true`), and `:autosave [on|off|<delay_ms>]` (or `Ctrl+K`) toggles and persists idle auto-save (never touching binaries or `[untitled]` buffers).
- **Upgraded code completion:** cross-file workspace symbols (other open tabs and sibling project source/header files), built-in language keyword/type/intrinsic catalogs (Rust, C, C++, Zig, Fortran, R, Python, Shell, JS/TS), `snake_case`/`camelCase` boundary and initials ranking, and member triggers for Fortran (`%`) and R (`$`/`@`).

### Changed
- **Syntax highlighting overhaul:** reworked `CARBON` and `BONE` palettes so keywords are cool cobalt/periwinkle, functions are distinct from variables, and **red is strictly reserved for errors (`Role::Error`)** in both truecolor and 16-color TTY consoles (including FreeBSD `vt`).
- **Tree-structured file explorer & auto-refresh:** `EXPLORER` now renders a root header (`EXPLORER · <dir>/`) with full root-level tree branches (`├─`, `└─`, `│ `), `[+]`/`[-]` directory markers, trailing `/`, active-file `*`, modified `[M]`, symlink `->`, and refreshes automatically after `:w`, `Ctrl+S`, auto-save, and builds.
- **Immediate `:q` exit & seamless binary ↔ code switching:** `:q` / `:wq` now exit the workspace directly (prompting only if another tab or binary has unsaved changes), `:q!` force-exits, `Ctrl+W` closes a single tab, and selecting binaries or code files in `EXPLORER` (or cycling with `F10` / `[BIN]` tab) switches cleanly while preserving unsaved hex edits.
- **Universal `Alt+1/2/3+Delete` panel hiding:** works in both kitty-protocol and legacy/standard terminals to hide Explorer, AI panel, and Terminal/output panel.

### Fixed
- **FreeBSD 15.1 (`amd64`) verified support:** full workspace (`clippy -D warnings`, all 9 crates, `check-workspace-pty.py` 7/7, `check-embed-pty.py` 33/33) verified on real FreeBSD 15.1-RELEASE-p3; fixed `/bin/sh` background job cleanup on IDE exit by terminating the full PTY session (`SIGHUP` then `SIGKILL` across process groups and session ID), added versioned Python (`python3.12`, etc.) discovery in `livecheck`, and made PTY tests portable across BSD `make`, `ps -o rss=`, and FreeBSD `termcap`.
- **Code completion bugs:** deleting a word back to empty with Backspace now closes the automatic popup instead of listing every word; manual `Ctrl+Space` selection is preserved across asynchronous LSP responses; clamped completion replacement ranges against cursor bounds.

## `embed` 0.1.0-alpha.1 — update of 2026-11-22 (same version, rebuilt archives)

The `0.1.0-alpha.1` release was updated in place: its archives were rebuilt with the changes below. The
version string is unchanged, so check `SHA256SUMS` to tell the builds apart.

### Security
- **A project manifest can no longer choose what the build loads.** `embedide.toml` `[env]` and `embedide.json`
  `native.environment` refuse `LD_*`, `DYLD_*`, `PATH`, `SHELL`, `IFS`, `BASH_ENV`, `ENV`, `COMPILER_PATH` and
  `GCC_EXEC_PREFIX` (an `LD_PRELOAD` in a cloned project's manifest used to run its library inside the compiler
  on F5 or `embed build`). Compiler flags that load or run project code (`-fplugin`, `-wrapper`, `-specs`,
  `-B…`, `-load`) are reported as warnings by `embed build` and `embed project info`; they stay allowed
  because embedded projects use `-specs=nano.specs`. Build only projects you trust.
- **Additional hardening:** expanded blocked environment variables and sensitive-path / `similar_key` checks in
  the AI agent policy; bounded decompressed xz/tar size (8 GiB) in toolchain downloads; bounded LSP header line
  size (64 KiB) and toolchain probe output (1 MiB); replaced exponential backtracking in `glob_match` with
  `O(pattern * path)` matching; ensured timed-out `objdump` process groups are killed cleanly.

### Added
- **Built-in x86 / x86-64 disassembler (`iced-x86`).** Executable sections of x86 and x86-64 ELF binaries (both
  executables and `.o` objects) are now disassembled directly inside `embed` with AT&T and Intel syntax and
  symbol resolution, requiring no external `objdump`. `objdump` / `llvm-objdump` remains as a fallback for other
  architectures (ARM, AArch64, RISC-V, …) or when explicitly configured.
- **Panel keys that need no Alt.** The FreeBSD console has no Alt prefix (its keymap sends Alt+1 as a plain `1`), so Alt+digit and
  Alt+digit+Delete never reached EmbedIDE there. In Normal mode `Space 1/2/3` open the explorer / AI panel / terminal, `Space E/A/T`
  hide them, and `Ctrl+]` (also `F6`) moves focus on from any panel, the shell included. Documented in `docs/cli/keys.md`.

- **clangd under its package names.** FreeBSD installs `clangd21` and `/usr/local/llvm21/bin/clangd`, Debian `clangd-21`; EmbedIDE
  looked only for `clangd`, so code completion fell back to words from the file. It now finds the newest versioned clangd.

### Fixed
- **Binary view cache invalidation:** saving patched bytes in HEX mode now invalidates cached ELF and
  disassembly data so switching to ELF or DISASM reflects the updated binary.
- **TUI, build and binary edge cases:** UTF-8 boundary handling in `:label` and binary pattern escapes,
  automatic parent directory creation on `:e`, `Drop` shutdown and `/cancel` cleanup in the AI panel, depfile
  resolution relative to the project root, deferred output directory creation on build start, and `checked_add`
  bounds in the ELF reader.
- **Backspace on the FreeBSD console (and any terminal with `stty erase ^H`):** the key arrives as BS (0x08, `^H`), which the
  key parser reports as Ctrl+H; no mode handled it, so nothing was deleted and the status line said "Key not handled by the
  editor". Ctrl+H (and a literal BS or DEL character) now mean Backspace everywhere except the shell panel, which still
  receives the byte your terminal sent.
- **FreeBSD (verified on 15.1 amd64, UFS):** the disassembly view failed because LLVM's `objdump` (the base `/usr/bin/objdump`)
  rejects the `--` argument; a `tools.make` setting in `embedide.json` was ignored because GNU make is `gmake` there; and
  saving twice in quick succession reported "file changed externally" (the change time of a freshly renamed file still moves
  on UFS with soft updates, so it is no longer compared on the BSDs). Three tests that assumed GNU/Linux (`make` name,
  `wc -l` output) were made portable. The full suite (383 tests) and the PTY checks pass on FreeBSD.
- **The screen no longer freezes on F5 when a compiler hangs.** Probing every compiler's version (5 s timeout each, one
  after another), downloading required toolchains and planning the build now run on a background thread; before, a hung
  `gcc` froze the TUI for 5 s (measured).
- `embed --help`, the Settings panel and code comments no longer claim that EmbedIDE never installs anything.

## `embed` 0.1.0-alpha.1 — update of 2026-11-16 (same version, rebuilt archives)

The `0.1.0-alpha.1` release was updated in place: its archives were rebuilt with the changes below. The
version string is unchanged, so check `SHA256SUMS` to tell the builds apart.

### Fixed
- **Fortran builds failed with gfortran** (`f951: Fatal Error: To enable preprocessing, use '-cpp'`): EmbedIDE
  asked for a dependency file that needs the preprocessor. Fortran no longer uses one.
- **Fortran modules** are compiled in dependency order (EmbedIDE reads `module`, `submodule`, `use` and
  `include` statements, free and fixed form), a changed module rebuilds the files that use it, and cycles or
  duplicate modules are reported. Before, files were compiled in directory order.
- **gfortran diagnostics** (location, source excerpt and message on separate lines) now reach the problem
  list and jump-to-error; before, Fortran errors produced no entries.

### Added
- **Toolchain downloads from your own config**: `[toolchains.install.<name>]` (HTTPS URL, mandatory SHA-256,
  `strip`, `bin`, `provides`), `toolchains.require`, `toolchains.auto_install`, a built-in checksum-pinned
  `zig` entry, a project-level `[install] toolchains = [...]` that refers to entries by name only, and
  `embed toolchain available | install | uninstall`. Missing required toolchains are downloaded before a
  build (`embed build` and F5; in the TUI on a background thread). Archives are verified before unpacking
  and unpacked with path checks. `EMBEDIDE_OFFLINE=1` forbids downloads. See
  [Toolchain downloads](docs/cli/configuration.md#toolchain-downloads).

### Changed
- The README and docs no longer say that EmbedIDE never downloads anything: it downloads only what your
  `config.toml` (or the built-in pinned `zig` entry) describes and something requires.
- LFortran compiles now pass `-J <module dir>` (from its documented options; not run).

## `embed` 0.1.0-alpha.1 — 2026-11-14 (first public alpha, pre-release)

Version note: development builds were called `0.2.0-dev` and an earlier `0.1.0` release candidate was
never published; `0.1.0-alpha.1` is the first published version of the Rust `embed`. Older
experimental versions (1.0.0 – 2.6.2, Electron) are unrelated and stay in the history.

### Changed
- **Agent mode is the default with a CLI backend**: after `/provider codex-cli` or
  `/provider claude-code`, an ordinary request is a task the agent carries out in the project —
  no `/agent` needed. `ai.agent.mode` defaults to `agent`; `/mode chat` gives read-only answers; API
  backends always chat. The provider note shows the mode and policy.
- Official EmbedIDE theme (`Desige/embedide-palette.json`) in one module,
  `crates/embedide-terminal/src/tui/theme.rs`: Carbon (dark) and Bone (light) tokens, syntax colours
  (`syn-*`: rust keywords, ink code, ceramic jumps) and semantic UI roles — errors red, warnings amber,
  success green, AI cyan, notes muted, rust accent only for prompts and changed files. Bars are bone on
  Carbon `#1C1C20`. Build output and PROBLEMS lines are coloured by severity; AI inline suggestions
  are cyan italics instead of an inverse block. Truecolor terminals get exact tokens, 256-colour
  terminals the nearest ones; tests check WCAG contrast (≥ 4.5:1) of every text colour.

### License
- EmbedIDE is now licensed under the **GNU GPL v3.0 only** (was MIT). All workspace crates, the built-in
  skills and the documentation follow. Earlier published copies (up to `0.1.0-alpha.1`) stay MIT. All
  third-party dependencies are GPL-3.0-compatible (MIT, Apache-2.0, BSD, ISC, Unicode, MPL-2.0, Zlib,
  Unlicense).

### Fixed (agents)
- Claude Code agents were asked for approval to run `embed build .` (EmbedIDE's own command was not on the
  development allow list). `embed build`, `clean`, `doctor`, `targets`, `project info|init`, `toolchain
  list|detect|info|recommend` and `config list|get|path` are now allowed under `workspace-write`;
  `embed ai`, `terminal`, `config set` and `toolchain add` still ask.

### Distribution
- Three official videos (overview, technical demonstration, vertical short) as release assets, produced by the
  reproducible pipeline in `marketing/video/` from recordings of the real binary.
- Static `x86_64-unknown-linux-musl` archive (any Linux distribution, no glibc requirement) next to the
  glibc one; `install.sh` (checksum-verified, user-local); issue templates for bug reports.

### Platforms
- Supported systems are **Linux and FreeBSD**. Windows and macOS are not supported: Windows-specific code
  (`.exe`, `COMSPEC`, `%APPDATA%`, `taskkill`, `winget`, the crossterm `windows` feature) and macOS paths
  were removed, and the crates refuse to compile on non-Unix targets.
- FreeBSD: GNU make is used as `gmake` when present (BSD `make` cannot read GNU Makefiles; also in the
  agent rules and the built-in skill), `pkg install` hints for missing toolchains, `x86_64-unknown-freebsd`
  is type-checked and linted in CI. Not run on FreeBSD yet.

### Documentation
- New guides: documentation index, tutorials (C, Rust, Zig, assembly, Cortex-M, compilers, AI agent,
  skills, inline suggestions, binaries), key and command reference, configuration reference,
  troubleshooting and FAQ, architecture, `CONTRIBUTING.md`.

### Fixed (release preparation)
- Test `cancel_and_timeout_stop_the_whole_process_group` was flaky: `pgrep -f` matched the mock
  directory `…-1` as a prefix of concurrent mocks `…-10`…`…-19`. Pattern anchored.
- Test `terminal_scrollback_…` waited for `DONE`, which the shell echoes with the typed command, before
  any output existed.
- PTY end-to-end checks read files after a stale "Saved" (the status row redraws the previous
  message) and expected English `make` messages under any locale; 4 checks failed before this release.
- UI colours reused syntax categories (errors drawn in the constant colour, diffs in string/constant
  colours); they now have semantic roles.

### Added
- Agent mode (`/agent`, `/mode agent`, `embed ai agent`): Claude Code (Agent SDK host protocol,
  every unapproved tool call answered by EmbedIDE's rules or the user) and Codex CLI (`exec --json`
  in its read-only/workspace-write sandbox) read, search, create, edit and delete files and run builds
  and tests in the project. Policies `read-only`, `workspace-write` (default) and `approval-required`
  (Codex: plan, approve, carry out); one-key approvals (`y`/`a`/`n`) shown in the panel and the status
  bar; step display with commands, output tails, exit codes, file changes and refusals; summary line;
  session continuation (`--resume`, `exec resume`), `/new`; `/changes`, `/review`, `/revert` from a
  workspace snapshot; reload of unmodified open buffers; `/fix` build-and-fix loop without a shell;
  `/cancel` stops the whole process group; `[ai.agent]` settings.
- Inline AI suggestions: `ai.completion.mode` (`off`, `manual` default, `auto`), `Alt+\` (`ai_suggest`),
  multi-line ghost text as virtual rows, re-indentation, type-through, cache, timeout, separate
  backend/model (`ai.completion.provider`), project line and file declarations as context, error
  back-off, `/inline`; `[ai.completion]` settings.
- Built-in skills given to every agent task without `/skill`: `embedide-agent` (detailed working
  instructions: use the tools, build → diagnostics → fix → rebuild, bounded program runs, permissions,
  report) plus `c-cpp`, `c-firmware`, `embedded-bringup`, `rust-crate`, `zig-build`, `asm-review`
  chosen by what the project contains; sent once per CLI session; project/global skills of the same
  name replace them; `ai.skills.auto`, `ai.skills.exclude`, `--no-auto-skills`, `/skill off`.
- Chat mode tells the model it cannot change files and should point to `/agent`; `/agent task`
  (a copied placeholder) is refused with an example.
- Skills: `SKILL.md` discovery in `.embedide/skills`, `ai.skills.dirs` and `~/.config/embedide/skills`
  (in that precedence), frontmatter validation, on-demand loading, `/skills`, `/skill`, `embed ai
  skills`, `--skill`; skill text is quoted as untrusted guidance; `examples/skills` (C firmware, Rust,
  Zig, assembly, embedded bring-up).
- AI backends `claude-code` and `codex-cli`: the installed official CLIs with their own login,
  streaming structured output, cancellation of the whole process group, time and output limits,
  login/limit/error classification, `/providers`, `/status`, `/file <paths>`, `/selection`, `/diff`,
  `/history`; `[ai.cli]` settings. No API keys or parent Claude Code session variables are passed.
- Assembly dialects (NASM, GNU as AT&T/Intel, ARM, AArch64, RISC-V): dialect-aware highlighting with
  branch colour, `:label` / Go to Label, completion of labels/instructions/registers/directives,
  `native.asm.syntax`, `examples/asm`.
- Binary view: paged HEX viewer/editor (search, goto, confirmed atomic save, undo/redo), ELF
  inspector, objdump/llvm-objdump disassembly; `native.binary`.

### Fixed
- Selecting text in the AI panel with the mouse selected the whole IDE row; a drag in the panel now selects
  only its own text and copies it (OSC 52). The mouse is captured by default for this (`:mouse` toggles).
- The AI input line had no cursor: Left/Right, Home/End, Delete, word movement, Ctrl+U, paste at the
  cursor, click to place it and Up/Down input history now work.

### Removed
- The legacy Electron/React desktop application (`electron/`, `src/`, `public/`, `test/`, npm
  and electron-builder configuration, installers, launchers, packaging recipes, Node scripts and the
  Electron CI/release workflows). The repository is pure Rust.

### Changed
- Default theme `dark`: the terminal's own text colours with muted grey bars and selections instead of
  bright inverse video (`mono` keeps inverse video; terminals without 256 colours fall back to it).

### Fixed
- `unified_diff` no longer builds a quadratic table for large files (common head/tail are skipped; very
  large differing regions get a non-minimal diff).
- The inline suggestion engine kept its first backend after `/provider` switched to another one.
- NASM and GNU as error messages (no column) now reach PROBLEMS.
- GNU as `;` (statement separator) and `@function` were highlighted as comments.
- A failed CLI capability probe was cached until restart; the IDE could exit before stopping a running
  CLI request; a backend status check blocked sending a message.

## `embed` 0.1.0 — release candidate (unreleased, not published)

First release of the Rust terminal IDE (`crates/`, binary `embed`). Entries numbered 2.x further
below belong to the deprecated Electron desktop application.

### Added
- Full-screen keyboard IDE: `embed`, `embed <directory>`, `embed <file>` (a missing file in an
  existing directory becomes a buffer written on the first `:w`).
- Editor on the shared `embedide-editor` engine: Vim modes, counts, registers, Visual mode, search,
  undo/redo, Unicode/wide characters/tabs, line numbers, staged saves that never overwrite a file
  changed on disk, `:<line>`, `:w <file>` / `:saveas <file>` (new files only), unsaved-change guards
  on close and quit.
- Automatic indentation: language-aware Enter/`o`/`O` (Rust, C, C++, Zig, JS/TS, JSON, shell, Python,
  assembly), closers that align with their opener, Tab/Shift+Tab in Insert, Normal and Visual mode,
  `native.indent` (`auto`, `width`, `style` = detect/spaces/tabs; Makefiles use tabs).
- Code completion popup while typing (nothing preselected; Down/Ctrl+N, Up/Ctrl+P, Tab/Enter, Esc;
  Ctrl+Space on demand) with semantic items from rust-analyzer, clangd and zls through a small LSP
  client, and words of the current file as a clearly labelled fallback; `native.completion`.
- Syntax highlighting for C, C++, Rust, Zig, assembly (GNU as/NASM, x86/ARM/RISC-V registers),
  Fortran, shell, Python, JavaScript/TypeScript, TOML and JSON; detection by extension, file name and
  shebang.
- Explorer: lazy tree, open/expand/collapse, create file/directory, rename, confirmed delete, refresh
  that keeps expanded directories and the selection, Ctrl+P file finder.
- Integrated terminal: the user's shell in a real PTY (`portable-pty` + `vt100` 0.16), colours and
  text attributes, terminal status-query replies (fish 4), resize, Ctrl+C/Ctrl+D, restart, process-
  group hang-up on exit, **5000-line scrollback** (Shift+PageUp/PageDown/Up/Down/Home/End; the view
  stays put while output arrives), bounded output buffering so flooding programs cannot freeze the UI.
- Builds: Make, CMake, Cargo, Zig and native `embedide.toml` projects with the compilers you select;
  F5/F7/F8, BUILD OUTPUT, PROBLEMS with jump to file:line:column, named tasks.
- Embedded: toolchain inventory (`embed doctor`, `embed toolchain`), Cortex-M templates, serial monitor
  with port/baud selection, probe-rs flashing and GDB/MI (+ OpenOCD) debugging behind explicit
  confirmations that show the exact command.
- Panels: Ctrl+Alt+1/2/3 with the kitty keyboard protocol (held digit + Delete hides a panel),
  Alt+1/2/3 in other terminals, configurable bindings (`native.keys`).
- Opt-in mouse support (`:mouse`, `native.mouse`): click to focus/place the cursor/open explorer rows,
  wheel scrolling.
- Optional AI assistant (Anthropic, OpenAI, Moonshot, xAI); nothing is sent without an explicit action.

### Fixed (during release preparation)
- `vt100` 0.15 panicked when scrolling back more than one screen; upgraded to 0.16.2.
- A flooding program could grow memory without bound and stall the UI (unbounded PTY channel).
- Explorer refresh collapsed every directory and lost the selection.
- Untitled buffers could not be saved; the error now explains `:w <file>`.
- The status bar said "EmbedIDE 2.0" while the binary is 0.1.0.
- Serial open errors now say what to do about missing devices and permissions.
- Key bindings to unknown command ids were silently ignored; they are reported at startup.

### Known limitations
- Verified on Linux x86_64 only; Windows and macOS are untested.
- No real hardware (probes, boards, USB serial) and no real AI provider were used in testing.
- See `docs/cli/status.md` and `docs/cli/getting-started.md`.

---

# Deprecated Electron desktop application

## Earlier versions (1.0.0 – 2.6.2)

These were releases of the Electron desktop application, which has been removed from the repository;
see the git history for its changelog.
