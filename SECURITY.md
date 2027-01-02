# Security policy

EmbedIDE runs compilers, shells and AI agents on your machine, so security reports matter.

## Supported versions

| Version | Supported |
|---|---|
| 0.3.0 (latest pre-release, updated 2027-01-02) | yes |
| older development builds | no |

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting
("Security" → "Report a vulnerability") in
[Kirpich-Space/EmbedIDE](https://github.com/Kirpich-Space/EmbedIDE/security/advisories/new).

Include the version (`embed --version`), the platform, steps to reproduce and the impact. You will get
an acknowledgement; fixes are released as a new pre-release with a CHANGELOG entry.

## Trust boundary

Opening a project never runs its scripts. **Building** it does run what the project describes: Make, CMake and Cargo
projects execute their own build files, and a native `embedide.toml` chooses compiler flags. EmbedIDE refuses
loader and search-path variables (`LD_*`, `PATH`, …) in project files, ignores variables that choose which code runs
(`CC`, `RUSTFLAGS`, `PYTHON*`, …), takes tool, language-server and `objdump` paths only from your `config.toml`, and
warns about flags that load project code. It cannot make a hostile project safe to build. Build projects you trust, or
use a throw-away user or container.

### Current model and limitations

- **A project can still name programs that you then start.** `debug.gdb`, `debug.openocd` (and its config
  files), `debug.qemu` and tasks (`native.tasks`, `[tasks.*]`) come from project files. They never start on their
  own, only on your explicit command. Read them before starting a debug session or a task in a project you
  do not know.
- **Agent mode ignores project agent configuration.** Without this, a repository's `.claude/`, `.mcp.json` or
  `.codex/` could run programs at startup, redirect API requests and skip approval (confirmed with Claude Code
  2.1.311 and Codex CLI 0.180.0). EmbedIDE starts Claude Code with `--setting-sources user` and Codex with
  `--ignore-rules` and the project marked untrusted, and refuses agent mode when the installed CLI cannot do
  that and such files exist. Antigravity has no such option: agent mode is refused for known hook and MCP
  files, and this has not been verified against the real CLI. See
  [agent mode](docs/cli/agents.md#the-project-does-not-configure-the-agent).
- **Your own allow lists skip EmbedIDE's question.** Commands in `ai.agent.allow_commands` (your
  `config.toml`) and permissions in your user-level `~/.claude` or `~/.codex` configuration apply. Project
  files cannot add to them.
- **Approval rules are not a sandbox.** They judge the command text and the files as they are when asked.
  Under `workspace-write`, builds, tests and programs inside the workspace run project code without asking,
  and that code can do anything your user can, including touching hardware.
- **Codex has no per-command approval.** Its `exec` mode is limited by Codex's own sandbox;
  `approval-required` approves a plan, not each step.
- **Stopping is thorough, not absolute.** Processes an agent started are found through the parent tree and an
  environment marker; one that detaches and clears its environment can survive.

## Scope

In scope: escaping the workspace through agent mode or its approval rules, credential or API-key
leaks (logs, prompts, child processes), terminal escape-sequence injection from files or program
output, unsafe file writes (lost data, writes outside the project), and actions on hardware without an
explicit user command, and toolchain downloads (anything that makes EmbedIDE fetch or unpack data that is not
pinned by the user's own SHA-256, or write outside its install directory). Bugs in Claude Code, Codex CLI or other third-party tools should go to their
vendors.
