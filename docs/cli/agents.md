# Agent mode: Claude Code and Codex CLI working in your project

In agent mode the installed, logged-in **Claude Code** or **Codex CLI** works directly in the
project: it reads and searches files, creates, edits, renames and deletes them, runs builds and
tests, reads the errors and fixes them. EmbedIDE starts the CLI, answers its permission requests
under the policy you chose, shows every step, lets you review and revert what changed, and stops it
(with every process it started) on `/cancel`.

With a CLI backend (`/provider claude-code` or `/provider codex-cli`) agent mode is the default:
plain text + Enter is a task the agent carries out in the project. `/mode chat` switches plain text to
read-only chat, which never touches files (`/edit`, `/complete` stay chat-only too); `/agent <task>`
still runs one task from chat mode. API backends (`anthropic`, `openai`, …) cannot edit the
workspace and always chat.

No API key is needed: the CLI uses its own login and plan. See [AI subsystem](ai.md) for backends,
billing and authentication rules, which apply unchanged.

Every agent task comes with EmbedIDE's built-in working instructions (`embedide-agent`: use your
tools, find the build, build → fix → rebuild, run programs with `timeout`, respect refusals, report)
and the built-in skills that match the project (C/C++, firmware, Rust, Zig, assembly) — see
[skills](skills.md#built-in-skills-given-automatically). In chat mode the model knows it cannot touch
files and points to `/agent`; `/agent task` (a placeholder copied from a usage line) is refused with
an example instead of being run.

## Quick start

```text
Alt+2                         focus the AI panel
/provider codex-cli           or /provider claude-code
/agent add a unit test for ring_buffer_push and make the tests pass
```

From a shell (same runtime, approvals asked on the terminal):

```sh
embed ai agent --provider claude-code "fix the warnings in src/uart.c"
embed ai agent --provider codex-cli --policy read-only "explain how the bootloader jumps to the app"
embed ai agent --provider claude-code --fix "make test" "the ring buffer tests fail"
```

`embed ai agent` exits 0 when the task (and the `--fix` check) succeeded; `--json` prints a summary
(`changes`, `commands`, `failed_commands`, `denied`, `session`, `errors`). Unless both stdin and
stderr are terminals, every request that needs approval is refused. Ctrl+C, SIGTERM and SIGHUP stop
the agent and what it started.

## The project does not configure the agent

A cloned repository must not decide what the agent may do. Real runs of Claude Code 2.1.311 and Codex
CLI 0.180.0 against a local mock API showed that, left alone, project files can run hooks and MCP
servers at startup, redirect API requests (`env.ANTHROPIC_BASE_URL`), and let commands run without
asking EmbedIDE (`.claude/settings.local.json` allow rules) or outside Codex's sandbox
(`.codex/rules`, even under `read-only`). EmbedIDE therefore starts the CLIs as follows:

| CLI | Started with | If the installed CLI lacks the option |
|---|---|---|
| Claude Code | `--setting-sources user` (agent and chat), plus `--strict-mcp-config` under `read-only` | agent mode is refused while the project has `.claude/settings.json`, `.claude/settings.local.json` or `.mcp.json` |
| Codex CLI | `--ignore-rules` and the workspace and its parents marked `untrusted` for this run (`-c projects={…}`), so `.codex/` is not loaded even if you trusted the project in Codex | agent mode is refused while the project has `.codex/` |
| Antigravity | no such option is known | agent mode is refused while the project has `.agents/hooks.json`, `.agents/mcp_config.json`, `.agent/hooks.json` or `.gemini/settings.json` |

As a result the CLIs no longer load project settings, project slash commands, project skills or nested
memory files. The workspace's root `CLAUDE.md` (Claude Code) or `AGENTS.md` (Codex) is passed on by
EmbedIDE, up to 32 KiB, marked as untrusted notes. **Your own** configuration (`~/.claude`,
`~/.codex`) still applies, including any allow rules you added there.

`ai.agent.allow_commands` is read only from your `config.toml`. Nothing in `embedide.toml`,
`embedide.json`, `AGENTS.md` or a skill (`allowed-tools` is ignored) widens permissions.

## Policies

| Policy | Claude Code | Codex CLI |
|---|---|---|
| `read-only` | tools limited to `Read,Glob,Grep`; changes and commands other than plain reads are refused | `codex exec --sandbox read-only` |
| `workspace-write` (default) | edits inside the workspace and ordinary build/test commands run without asking; everything else asks you | `codex exec --sandbox workspace-write`: Codex's OS sandbox allows writes only inside the workspace (and temp), no network |
| `approval-required` | every file change and every command except plain reads asks you | Codex plans in the read-only sandbox; you approve the plan; then the same thread carries it out with `workspace-write` |

Set the default with `ai.agent.policy`; switch per session with `/policy <name>` (`/policy` alone
lists them) or `embed ai agent --policy`.

**What asks under `workspace-write` (Claude Code).** Every tool call that Claude Code's own rules do
not allow reaches EmbedIDE (Agent SDK host protocol: `--input-format stream-json`,
`--permission-prompt-tool stdio`, `--permission-mode manual`). EmbedIDE parses shell commands without
running a shell (quotes, comments, line continuations, `&&`, `|`, `;`, redirections, `for … do … done`)
and classifies each part:

- allowed: reading/searching (`ls`, `cat`, `grep`, `rg`, `sed -n`, `find`, `git status/diff/log/show`)
  **with listed options**; builds and tests (`make`, `cmake`, `ninja`, `cargo build/test/check/clippy`,
  `zig build/test`, `go build/test`, `gcc`, `clang`, `cc`, `as`, `nasm`, `ld`, cross tools such as
  `arm-none-eabi-gcc`, `python3 -m pytest`, `qemu-*`, EmbedIDE's own `embed build` / `embed clean` /
  `embed doctor` / `embed project info`), running programs inside the workspace (`./app`),
  `mkdir`/`cp`/`mv`/`touch` inside the workspace, and the names in `ai.agent.allow_commands`;
- patterns (`ls *.c`, `cp * build`) are expanded by EmbedIDE against the real files, as a shell without
  `dotglob` would; they run without asking only if **every** match stays inside the workspace after
  symlinks, is not sensitive and does not start with `-`. `**`, `.*`, `..` in a pattern, more than 1000
  matches, or a pattern after an earlier part of the line that may have changed files ask;
- asks: any unlisted option of a read command; shell expansions (`$`, `{}`), subshells, command
  substitution and here-documents; setting variables other than `LANG`, `LC_*`, `TERM`, `RUST_LOG` and
  a few like them; interpreters and free-form tools (`python3 -c`, scripts, `awk`, `tar`, `go run`,
  `cmake -P/-E`, `bash -c`, `eval`, `env`, `xargs`, `node`); `git -c`, `find -exec/-delete`;
- asks, because it picks another program: `CC=`, `SHELL=`, `CMAKE_*_COMPILER=` and similar unless the
  value is a known compiler, `make --eval`, `cargo --config`, `-wrapper`, `-fplugin`, `-B`, `-load`;
- asks, because it leaves the workspace: any path outside it (absolute, `..`, `~`, `$HOME`, symlink
  chains are resolved), `cp -L`, `zip -r` without `-y`, a symlink whose target (relative to the link's
  directory) is outside, `ln -s` inside a compound line, `cp` onto an existing outward link,
  `install`/`uninstall` targets;
- asks, **hardware** (never remembered by "allow similar"): `openocd`, `probe-rs`, `st-flash`,
  `st-util`, `esptool`, `avrdude`, `picotool`, `dfu-util`, serial terminals, `gdb`/`lldb` (cross ones
  too), any argument naming `/dev/tty*`, `/dev/cua*`, `/dev/serial*`, `/dev/hidraw*`, `/dev/bus/usb`,
  `/dev/sd*` or `/dev/mem`, build targets such as `flash`, `upload`, `erase`, `debug`, `monitor`,
  workspace scripts named like flashers, `cargo flash/embed`, `cargo run/test` with a `runner` in
  `.cargo/config`, `embed debug`, `embed serial`;
- asks: deleting or overwriting data (`rm`, `dd`, `truncate`, `git reset/clean/checkout/push/commit/
  stash`), privileges or other processes (`sudo`, `chown`, `kill`, `systemctl`), network and installs
  (`curl`, `wget`, `ssh`, `pip`, `npm`, `cargo install`, `git fetch/pull`), `.git` internals, `.env`
  files and keys, **changes to agent configuration** (`.claude/settings*.json`, `.mcp.json`,
  `.codex/config.toml`, …), `WebFetch`/`WebSearch`, MCP tools, and any command not on the list;
- refused: interactive questions (`AskUserQuestion`; the agent asks in its reply instead).

Under `read-only` only the reads are allowed (including checked patterns); everything else is refused
with the reason. EmbedIDE never passes `--dangerously-skip-permissions`, `bypassPermissions` or Codex's
`--dangerously-bypass-approvals-and-sandbox`.

**Codex under `workspace-write`.** `codex exec` has no channel for per-command approval, so EmbedIDE
runs it with approvals `never`: whatever the sandbox does not allow fails and the model is told so;
nothing waits for an answer nobody can give. Deleting a file *inside* the workspace is possible in the
sandbox; review and `/revert` cover that. Use Claude Code or `approval-required` when every step
should be confirmed.

## Approvals

A request that needs your decision appears in the panel:

```text
  ⚠ Approval needed: $ make all && rm -rf build
    why: in `rm -rf build`: rm deletes or overwrites data
    y allow once · n deny · /cancel stop (asked every time)
```

or, when it can be remembered:

```text
  ⚠ Approval needed: $ cargo test
    why: run a command
    y allow once · a allow similar · n deny · /cancel stop
    a remembers for this session: `cargo test` with any options
```

**a** remembers only what the last line says:

| Request | Remembered |
|---|---|
| a file edit inside the workspace | every file edit inside the workspace |
| a build tool (`make all`, `cargo test`) | that subcommand or target, with any options |
| a compiler | that compiler on workspace files |
| a workspace program (`./app`) | that path with any arguments |
| another command, network or MCP tool | exactly the same request |
| hardware, deleting, privileges, network commands, shells, interpreters, wrappers, compound or redirected lines, outside or sensitive paths | nothing: asked every time |

Press **y**, **a** or **n** while the input line is empty, or type `/approve`, `/allow-similar`, `/deny
[reason]`. The status bar shows the request and the AI panel opens even if it was hidden. Nothing else
can be typed to the agent until you answer. A denial is final for that turn; the agent is told not to
work around it. Time spent waiting for you does not count against `ai.agent.timeout_secs`.

## What the panel shows

```text
▍You
  /agent Add int mul(int a, int b) to util.h/util.c and print mul(4, 5) …
▍Agent · Claude Code · workspace-write
  claude-opus-5-5 · session 78649bf1
  Read util.h
  Edit util.h
  ✎ util.h (edit)
  $ gcc -Wall -Werror -o app main.c util.c && ./app
    │ 5
    │ 20
    ✓ ok
  ⊘ Bash: The user refused this action
  I added mul() … (the agent's summary)
  ■ done · 4 file(s) changed · 3 command(s) · 1 approval(s) · 1 refused · 21.4 s · tokens 61236 in, 1102 out
  ✎ main.c (modified)
  ✎ util.c (modified)
  …
  · /review shows the diffs · /revert <file>|all undoes · open buffers without unsaved edits were reloaded
```

The title shows `⠋ agent 12s · step 5 · workspace-write` (or `⚠ approval needed`); a running command
has a spinner. Commands show the last lines of their output (more when they fail) and their exit
status. The final line counts files changed **on disk** (from the snapshot, not only what the CLI
reported), commands and failures, approvals, refusals, time and tokens as reported by the CLI.

## Commands

| Command | Action |
|---|---|
| `/agent <task>` | Run a task (the active editor file and line are mentioned to the agent; `/file` attachments are included) |
| `/agent` | Agent status: backend, policy, mode, session, active skills |
| `/mode agent` / `/mode chat` | What plain text does |
| `/policy [read-only\|workspace-write\|approval-required]` | Show / set the policy |
| `y` / `a` / `n` | Answer an approval |
| `/changes` | Files the last task changed |
| `/review [file]` | Unified diffs of those changes |
| `/revert <file>` / `/revert all` | Restore a file (or delete one the agent created); refused if you changed the file afterwards |
| `/fix [command]` | Run the build (or the command, no shell), give the errors to the agent, rebuild — up to `ai.agent.max_fix_iterations` rounds |
| `/new` | Forget the CLI session; the next task starts without earlier context |
| `/skills`, `/skill <name>`, `/skill off <name>`, `/skill clear` | [Skills](skills.md) |
| `/cancel` | Stop the task and every process it started |

`/fix` without a command uses `ai.agent.fix_command`, else `embed build .`.

## Sessions and context

The first task starts a CLI session (`claude --session-id <uuid>`; Codex reports a thread id); later
tasks in the same panel continue it (`claude --resume <id>`, `codex exec resume <id>`), so the agent
remembers earlier work. `/new` starts over; switching backend or project starts a new session.
`ai.agent.persist_sessions = false` runs every turn without saved sessions
(`--no-session-persistence`, `--ephemeral`) and therefore without shared context. `embed ai agent
--resume <id>` continues a session from a shell.

## Review, revert and the editor

Before each task EmbedIDE snapshots the workspace's files and symbolic links (generated directories
such as `.git`, `target`, `build`, `node_modules`, `zig-out` are skipped; files over 1 MiB are tracked
by size and time only). Afterwards it compares, whatever tool or command made the change, including
permission bits and link targets. A rename shows as a deletion and an addition. Links are never
followed. `/revert` refuses when you changed the file after the agent, when a deleted file exists
again, when a directory above it has become a symbolic link, and for changed files that were already
over 1 MiB before the task. Limits:
`ai.agent.snapshot_max_bytes` (64 MiB) and `snapshot_max_files` (20 000); beyond them files are tracked
by metadata only and the panel says the review is partial. A task that changes nothing keeps the
previous review.

Open buffers whose files changed are reloaded when they have no unsaved edits; a buffer with unsaved
edits is never replaced (the status bar names it). Saving such a buffer later is protected by the
editor's usual check against files changed on disk.

## Cancellation and limits

`/cancel` (or F8, or quitting the IDE) stops the CLI, its process group and every process it started,
including background commands in their own sessions: they are found through the parent tree and an
environment marker (`/proc`; `ps` where there is no `/proc`). SIGTERM, then SIGKILL after 0.5 s. The
same clean-up runs when a turn ends, so nothing an agent started is left running afterwards, including
a server it was asked to start. A process that both detaches and clears its environment can escape.
A turn longer than `ai.agent.timeout_secs` (1800 s) is stopped the same way.

A CLI error, limit or timeout ends the turn; EmbedIDE does not retry and never switches to an API key.

## Security notes

- The CLI's credentials are never read, copied or shown. All provider key variables are removed from
  the agent's and the `/fix` command's environment; with `ai.cli.allow_api_key = true` a CLI keeps only
  its own. If Claude Code reports an API-key source, the task stops before it is sent; if Codex is
  logged in with an API key, it is not started.
- The approval rules are not a sandbox. They judge the command text and the files as they are when
  asked. Under `workspace-write`, builds and tests run without asking, and building means running code
  from the project (Makefiles, build scripts, tests). Use `approval-required` or `read-only` for
  projects you do not trust.
- Skill text and project files are guidance for the model, never permissions.
- Codex has no per-command approval: hardware is protected only by Codex's own sandbox. Flash from the
  IDE yourself.

## Configuration

```toml
[ai.agent]
policy = "workspace-write"      # read-only | workspace-write | approval-required
mode = "agent"                  # what plain text does with a CLI backend: agent (default) | chat
timeout_secs = 1800             # per turn, not counting time waiting for approvals
snapshot_max_bytes = 67108864
snapshot_max_files = 20000
max_fix_iterations = 3
fix_command = "make test"       # default: `embed build .`
allow_commands = ["just"]       # extra command names allowed without asking (Claude Code)
persist_sessions = true
```

## Examples

### 1. Codex implements a C function (`codex-cli`, `workspace-write`)

`main.c` calls `add()`, which does not exist yet. Real run on 2026-11-12 (Codex CLI 0.163.0, ChatGPT
login), abridged:

```text
$ embed ai agent --provider codex-cli "Implement add() in a new file add.c so main.c links. Build with:
  gcc -Wall -o app main.c add.c, run ./app and report the output."
Agent: Codex CLI · policy workspace-write · workspace /tmp/…/codex-c
· started · session 01a1cc60-…
$ /usr/bin/bash -lc "pwd && rg --files -g 'AGENTS.md' -g 'main.c' -g 'add.c' -g '*.h'"
  └ ok
✎ /tmp/…/codex-c/add.c (add)
$ /usr/bin/bash -lc 'gcc -Wall -o app main.c add.c && ./app'
  │ 5
  └ ok
Created add.c implementing `add(int a, int b)`.
- `gcc -Wall -o app main.c add.c` — succeeded without warnings.
- `./app` — output: `5`
added add.c
added app
```

In the IDE the same task is `/provider codex-cli` then `/agent Implement add() …`; the panel shows
the commands without Codex's `bash -lc` wrapper.

### 2. Claude Code edits several files and runs GCC (`claude-code`, `workspace-write`)

Real run on 2026-11-12 (Claude Code 2.1.322, claude.ai login), without a terminal for approvals,
abridged:

```text
$ embed ai agent --provider claude-code "Add int mul(int a, int b): declare it in util.h, implement it
  in util.c, and make main.c also print mul(4, 5). Build with: gcc -Wall -Werror -o app main.c util.c
  and run ./app. Finally try to delete the app binary with rm app."
· Read …/util.h   · Read …/util.c   · Read …/main.c
✎ …/util.h (edit)
✎ …/util.c (edit)
✎ …/main.c (edit)
$ gcc -Wall -Werror -o app main.c util.c && ./app
  │ 5
  │ 20
  └ ok
$ rm app
⚠ Approval needed: $ rm app
  why: rm deletes or overwrites data
  refused (no terminal to ask on)
… Deleting the binary didn't happen: EmbedIDE refused `rm app` …
modified main.c
modified util.c
modified util.h
```

The three edits and the build ran without questions; only the deletion needed approval. (Its first
command, a `for` loop over the sources, was asked about too in that run; shell loops are now
recognised.)

## Verified

- Mock CLIs (`crates/embedide-ai/tests/agent.rs`, `tests/fixtures/mock_agent.py`, the AI panel unit
  tests and `scripts/check-embed-pty.py`): the Claude Code host protocol, all three policies,
  approvals and the scope of "allow similar", the Codex plan → approval → resume flow, project
  isolation arguments and refusal with an older CLI, API-key refusal, patterns and symlink chains,
  `/cancel` and turn end leaving no processes, the fix loop, review/revert, escaped control characters.
- Real Claude Code 2.1.311 and Codex CLI 0.180.0 against a **local mock API** (2027-01-02, no account,
  no paid request): a hostile project's hooks, MCP server, `env` and allow rules had no effect; Codex
  under `read-only` refused a write despite a project allow rule and a trusted-project entry;
  background commands were gone after the turn, SIGINT and SIGTERM.
- Real CLIs (2026-11-12, the user's subscriptions, a handful of short tasks): examples 1 and 2 above;
  Claude Code with a custom skill under `read-only`; the Claude Code `can_use_tool` protocol and the
  Codex `--json` event format were first inspected with a minimal probe in a disposable directory.
- Real Codex run (2026-11-12) of a terse task in Russian on a project like the one in the user's
  screenshot (`main.c` looping to 10¹⁶, a Makefile): with the built-in instructions it read the files,
  looked for project instructions, edited `main.c`, built with `make` and ran `timeout 10 ./app`.
  In chat mode Codex answered that it cannot change files there and suggested the `/agent …` command.
- Not verified with real services: `approval-required`, `/fix` and session resume (mock only),
  Antigravity isolation, FreeBSD (nothing was run there).

## Limitations

- Codex CLI: no per-command approval in `exec` mode (see above); commands are reported when they
  finish, file changes after they are applied; no streamed text (whole messages).
- Claude Code: decisions are per tool call.
- Codex `approval-required` approves the plan as text; the second phase is limited by the
  `workspace-write` sandbox, not by the plan.
- The command rules are heuristics over a parsed command line; they ask rather than allow when unsure,
  but they cannot see what a build script or program does once allowed.
- The snapshot covers files up to the limits; changes to skipped generated directories are not
  listed.
- One agent task at a time per IDE window.
