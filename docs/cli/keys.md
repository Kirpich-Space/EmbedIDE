# Key and command reference

Quick lookup. Explanations and context are in the [terminal IDE guide](tui.md); `F1` or `:help` shows
the same keys inside the IDE and `Ctrl+K` opens the command palette with every command below.

## Panels

| Key | Action |
|---|---|
| `Alt+1` / `Alt+2` / `Alt+3` | explorer / AI panel / terminal; again returns to the editor (`Ctrl+Alt+1/2/3` works too) |
| hold `Alt+<n>`, press `Delete` | hide that panel (needs the kitty keyboard protocol); use `:hide_explorer`, `:hide_assistant`, `:hide_terminal` otherwise |
| `Space` `1` / `2` / `3` (Normal mode) | explorer / AI panel / terminal, like Alt+1/2/3 — for terminals that cannot send Alt (the FreeBSD console sends Alt+1 as a plain `1`); `Space` `a` also opens the AI panel |
| `Space` `E` / `A` / `T` (Normal mode) | hide the explorer / AI panel / terminal, like Alt+digit+Delete |
| `Ctrl+]` (`F6`) | move focus on, from any panel including the shell; in a legacy terminal it arrives as Ctrl+5 and is handled the same |
| `F2` | show / hide the explorer |
| `F3` | problems (diagnostics, search results); `Enter` jumps to the location |
| `F4` / `Shift+F4` | open the collapsed bottom drawer; when open, cycle panels forward / backward (Problems, Build, Tasks, Serial, Debug, Term, Tools, Settings, Help) |
| `F6` | cycle focus across visible panels: editor → explorer → bottom panel → AI → editor |
| `Esc` | leave a panel and return to the editor; an idle bottom drawer collapses |

## Global

| Key | Action |
|---|---|
| `Ctrl+K` | command palette (fuzzy match) |
| `Ctrl+P` | find a file recursively across the project |
| `Ctrl+F` / `Ctrl+H` / `Ctrl+Shift+F` | find in file / replace in file / project search (pure-Rust fallback when `rg` is absent) |
| `Ctrl+S` | save |
| `Ctrl+W` / `Ctrl+Q` | close document / quit (unsaved changes ask first, including dirty binary edits) |
| `Ctrl+Space` / `Ctrl+E` | LSP / project / keyword / snippet completion popup (Insert mode); `Ctrl+E` cancels popup staying in Insert mode |
| `gd` / `F12` · `Ctrl+O` | go to definition (LSP with `ProjectIndex` offline fallback) · jump back |
| `K` · `gr` / `Shift+F12` · `Shift+F6` | hover card · find references · rename symbol (LSP) |
| `Alt+\` | AI inline suggestion (Insert mode); `Tab` accepts, `Esc` dismisses |
| `F1` | help |
| `F5` | build |
| `F7` | `cargo check` (Cargo projects) |
| `F8` | cancel the running build, task or AI request |
| `F9` / `F10` / `Shift+F10` | select target / next document / previous document (`Ctrl+PageUp`/`Ctrl+PageDown` also switch tabs) |

## Editor (Vim-style)

Modes: Normal, Insert, Visual (`v` characters, `V` lines), Command (`:`), Search (`/`, `?`).

| Keys | Action |
|---|---|
| `h j k l`, arrows | move |
| `w b e`, `0 ^ $` | word and line motions |
| `gg`, `G`, `12G`, `:12` | first line, last line, line 12 |
| `i a I A o O` | enter Insert (before, after, line start, line end, new line below / above) |
| `x`, `dd`, `dw`, `d$`, `cc`, `cw`, `ciw`, `yy`, `yw`, `yiw` | delete, change, yank with counts (`3dd`, `2d3w`) |
| `p` / `P` | paste after / before |
| `u` / `Ctrl+R` | undo / redo |
| `/text`, `?text`, `n`, `N` | search forward / backward, repeat |
| `v`, `V` + motion + `y d c` | Visual selection operators |
| `Tab` / `Shift+Tab` | Insert: indent / dedent; Normal and Visual: shift the line(s) |
| `Esc` | leave Insert / Visual / prompt |

Pasted text is inserted literally; it is never run as commands.

## `:` commands

| Command | Action |
|---|---|
| `:w`, `:w <file>`, `:saveas <file>` | save (to a new file; an existing file is never overwritten by `:w <file>`) |
| `:q`, `:q!`, `:wq` | close, close without saving, save and close (if other documents have unsaved changes, the IDE asks before quitting) |
| `:<n>` | go to line *n* |
| `:e <path>` | open a file (`:e` alone opens a prompt) |
| `:label [name]` | go to an assembly label |
| `:hex [path]`, `:elf [path]`, `:disasm [path]` | open the binary view |
| `:complete` | AI suggestion at the cursor |
| `:explain` | ask the AI panel to explain the file or selection |
| `:ai <text>` | send a message to the AI panel |
| `:s/pat/rep/[g]`, `:%s/pat/rep/[g]` | substitute on the current line / whole buffer (one undo group) |
| `:set rnu` / `nornu` / `autopairs` / `noautopairs` | toggle relative line numbers / bracket & quote auto-closing |
| `:mouse` | toggle mouse capture |
| `:reload`, `:settings`, `:compilers`, `:theme`, `:help` | reload / show configuration, show chosen compilers, cycle theme, help |
| `:assistant`, `:terminal_restart`, `:hide_*` | any command ID below can be typed after `:` |

`/` in the editor searches the file; AI commands go in the AI panel.

## Explorer, panels, terminal

| Where | Keys |
|---|---|
| Explorer | `j`/`k` move, `Enter`/`Right` open or expand, `Left` collapse, `n` new file, `N` new directory, `R` rename, `d`/`Delete` delete, `.` toggle dotfiles, `r` refresh, `Esc` editor; dot files are hidden until `.` |
| Output panels | `j`/`k` scroll, `PgUp`/`PgDn`, `End` follow, `/` filter, `Tab` next panel |
| Terminal | everything goes to the shell; `Shift+PgUp`/`PgDn`/`Home`/`End` scroll history |
| Binary view | HEX: arrows / `h j k l` move, `g` goto offset, `/` + `n` search, `+`/`-` bytes per row, `i` edit mode (hex digits replace bytes), `u` / `Ctrl+R` undo / redo, `w` save (asks first), `q` close; `Tab`, `x`, `e`, `d` switch HEX / ELF / disassembly — see [binary files](tui.md#binary-files-hex-elf-and-disassembly) |

## AI panel (`Alt+2`)

Typing: `←/→`, `Home/End`, `Delete`, `Backspace`, `Ctrl+←/→` words, `Ctrl+A/E/U`; `↑/↓` recall earlier
inputs; `PgUp/PgDn`, `Shift+↑/↓` and the wheel scroll the transcript; dragging with the mouse selects
and copies the panel's text. Approvals: `y` allow, `a` allow similar, `n` deny.

| Command | Action |
|---|---|
| `/providers`, `/provider <id>`, `/status`, `/model <id>`, `/auth <mode>` | choose and inspect the backend |
| `/mode agent\|chat`, `/policy [name]`, `/agent <task>`, `/new`, `/cancel` | agent mode and its policy |
| `/changes`, `/review [file]`, `/revert <file>\|all`, `/fix [command]` | review, undo and fix loop |
| `/skills`, `/skill <name>`, `/skill off <name>`, `/skill clear` | skills |
| `/file [paths]`, `/selection`, `/explain`, `/edit <instruction>`, `/diff`, `/apply`, `/reject` | chat context and edit proposals |
| `/complete`, `/inline [off\|manual\|auto]` | inline suggestions |
| `/history`, `/clear`, `/help` | conversation |

## Command IDs

Usable after `:`, in the palette, and as keys in `native.keys` (for example
`"keys": {"build": "F12"}`):

| Area | IDs |
|---|---|
| Panels | `focus_explorer`, `focus_assistant`, `focus_terminal`, `hide_explorer`, `hide_assistant`, `hide_terminal`, `assistant`, `explorer`, `toggle_panel`, `panel`, `prev_panel`, `terminal_restart` |
| Files | `open`, `find`, `reveal`, `refresh`, `new_file`, `new_directory`, `rename`, `delete`, `save`, `close`, `next_document`, `prev_document`, `quit` |
| Build | `build`, `check`, `clean`, `cancel`, `target`, `profile`, `problems`, `search`, `search_ignore_case`, `find_in_file`, `replace_in_file`, `compilers`, `tools` |
| Editing | `suggest` (completion), `ai_suggest` (AI suggestion), `goto_definition`, `jump_back`, `hover`, `references`, `rename_symbol`, `lsp_restart`, `labels`, `hex`, `elf`, `disasm`, `close_binary` |
| AI | `assistant`, `explain` |
| Hardware (explicit only) | `probes`, `flash`, `ports`, `serial_port`, `serial`, `serial_disconnect`, `serial_send`, `serial_pause`, `serial_timestamps`, `serial_clear`, `serial_export`, `debug`, `debug_qemu`, `debug_stop`, `continue`, `interrupt`, `step`, `next`, `breakpoint`, `break_delete`, `backtrace`, `registers` |
| Settings | `settings`, `edit_project_config`, `edit_user_config`, `reload`, `theme`, `mouse`, `help`, `palette` |

Keys can be set in `config.toml` (`[keys]`) or per project in `embedide.json` (`native.keys`). Allowed chords: `F1`–`F12`, `shift+f1`–`shift+f12`, `ctrl+<letter>`, `ctrl+shift+<letter>`, `ctrl+space`, `ctrl+]`, `ctrl+pageup`/`ctrl+pagedown`, ``alt+\``, `alt+<digit>`, `alt+<letter>`, `alt+shift+<letter>`, `ctrl+alt+<digit>`. Each chord can be bound once.
