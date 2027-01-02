//! `embedide.toml` — the versioned project manifest.
//!
//! ```toml
//! schema = 1
//!
//! [project]
//! name = "demo"
//! language = "c"
//!
//! [build]
//! system = "native"        # native | make | cmake | cargo | zig
//! sources = ["src"]
//! include = ["include"]
//! output = "build"
//!
//! [toolchain]              # one toolchain id per language
//! c = "gcc"                # or "clang", "zig-cc", "arm-none-eabi-gcc", a custom id…
//!
//! [profiles.debug]
//! flags = ["-O0", "-g"]
//!
//! [profiles.clang-release] # several configurations of the same project
//! flags = ["-O2"]
//! toolchain = { c = "clang" }
//! ```
use crate::{Error, Result};
use embedide_toolchains::Language;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

/// File name of the manifest.
pub const MANIFEST_FILE: &str = "embedide.toml";

/// How a project is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildKind {
    /// EmbedIDE compiles sources itself with the selected toolchains.
    Native,
    /// Existing Makefile.
    Make,
    /// Existing CMakeLists.txt.
    Cmake,
    /// Existing Cargo.toml.
    Cargo,
    /// Existing build.zig.
    Zig,
}

/// `[project]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSection {
    /// Project name; also the default artifact name.
    pub name: String,
    /// Primary language.
    pub language: String,
    /// Free text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `[build]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BuildSection {
    /// Build driver.
    pub system: BuildKind,
    /// Source directories (recursive), relative to the project root.
    pub sources: Vec<String>,
    /// Include directories.
    pub include: Vec<String>,
    /// Output root, relative to the project; `<output>/<profile>/…`.
    pub output: String,
    /// Artifact file name (defaults to the project name).
    pub artifact: Option<String>,
    /// Preprocessor defines (`NAME` or `NAME=VALUE`).
    pub defines: Vec<String>,
    /// Flags for every C/C++/ASM/Fortran compile.
    pub flags: Vec<String>,
    /// Extra link flags.
    pub link_flags: Vec<String>,
    /// Libraries to link (`m` → `-lm`).
    pub libs: Vec<String>,
    /// Linker script (firmware), relative to the project.
    pub linker_script: Option<String>,
}

impl Default for BuildSection {
    fn default() -> Self {
        Self {
            system: BuildKind::Native,
            sources: vec!["src".into()],
            include: Vec::new(),
            output: "build".into(),
            artifact: None,
            defines: Vec::new(),
            flags: Vec::new(),
            link_flags: Vec::new(),
            libs: Vec::new(),
            linker_script: None,
        }
    }
}

/// `[target]` — what the code runs on, independent of the compiler.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TargetSection {
    /// Target triple passed as `--target`/`-target` to Clang, Zig and rustc.
    pub triple: Option<String>,
    /// Architecture flags (`-mcpu=cortex-m4 -mthumb …`) for compile and link.
    pub flags: Vec<String>,
    /// Board id from the catalog, informational.
    pub board: Option<String>,
}

/// One build configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Profile {
    /// Compile flags added for this profile.
    pub flags: Vec<String>,
    /// Defines added for this profile.
    pub defines: Vec<String>,
    /// Link flags added for this profile.
    pub link_flags: Vec<String>,
    /// Per-language toolchain overrides for this profile.
    pub toolchain: BTreeMap<String, String>,
    /// Cargo profile name for cargo projects (`dev`, `release`, custom).
    pub cargo_profile: Option<String>,
}

/// `[ai]` — what may be sent to an AI provider.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AiSection {
    /// Glob-like patterns (`*`, `**`) of files never sent as context.
    pub exclude: Vec<String>,
}

/// `[install]`: toolchains this project needs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstallSection {
    /// Names of downloadable toolchains the project needs. Each name must be defined in the user's
    /// `config.toml` (`[toolchains.install.<name>]`) or be built in; a project can never supply its own
    /// download URL, so cloning a repository cannot make EmbedIDE fetch arbitrary code.
    #[serde(default)]
    pub toolchains: Vec<String>,
}

impl InstallSection {
    fn is_empty(&self) -> bool {
        self.toolchains.is_empty()
    }
}

/// `[tasks.<name>]`: reproducible, dependency-aware engineering workflow step.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct WorkflowTask {
    /// Human-readable description shown in `embed task list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Explicit executable to launch without shell interpolation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// Arguments passed verbatim to `program`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Optional working directory (relative inside project root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Task-local environment variables (`LD_*`, `PATH`, etc. are rejected).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Tasks that must succeed before this task starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// Built-in EmbedIDE action (`build`, `clean`, `index`, `binary-size`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<String>,
    /// Marks hardware-mutating tasks (e.g. flashing); requires explicit confirmation.
    #[serde(default)]
    pub hardware: bool,
}

/// The whole manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Schema version; 1.
    pub schema: u32,
    /// `[project]`
    pub project: ProjectSection,
    /// `[build]`
    #[serde(default)]
    pub build: BuildSection,
    /// `[toolchain]`: language id → toolchain id.
    #[serde(default)]
    pub toolchain: BTreeMap<String, String>,
    /// `[target]`
    #[serde(default)]
    pub target: TargetSection,
    /// `[profiles.<name>]`
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    /// Environment for builds and `embed terminal`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// `[ai]`
    #[serde(default)]
    pub ai: AiSection,
    /// `[debug]` — kept verbatim for debugger front ends; never auto-started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug: Option<toml::Table>,
    /// `[install]`
    #[serde(default, skip_serializing_if = "InstallSection::is_empty")]
    pub install: InstallSection,
    /// `[tasks.<name>]` workflow DAG definitions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tasks: BTreeMap<String, WorkflowTask>,
    /// Code-selecting variables dropped by [`Manifest::parse`].
    #[serde(skip)]
    ignored_env: Vec<String>,
}

/// Variables that make a process load code or run programs chosen by whoever sets them (the dynamic
/// loader, the executable search path, the shell, and the compiler's own search prefixes). A project
/// manifest may not set them: opening a cloned repository and pressing F5 must not run its libraries.
fn is_hijack_variable(name: &str) -> bool {
    name.starts_with("LD_")
        || name.starts_with("DYLD_")
        || matches!(
            name,
            "PATH" | "SHELL" | "IFS" | "BASH_ENV" | "ENV" | "COMPILER_PATH" | "GCC_EXEC_PREFIX"
        )
}

/// Compiler flags that make the compiler load or run code named by the project (plugins, wrapper
/// programs, spec files, alternative tool prefixes). They are legitimate in embedded projects
/// (`-specs=nano.specs`), so they are reported, not refused.
fn risky_flag(flag: &str) -> bool {
    ["-fplugin", "-wrapper", "-specs", "--specs", "-B", "-load"]
        .iter()
        .any(|p| {
            flag == *p
                || flag.starts_with(&format!("{p}="))
                || (*p == "-B" && flag.len() > 2 && flag.starts_with("-B"))
        })
}

fn relative_inside(field: &str, p: &str) -> Result<()> {
    let path = Path::new(p);
    if p.is_empty()
        || path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err(Error(format!(
            "{field} must be a relative path inside the project, got '{p}'"
        )));
    }
    Ok(())
}

/// Parsed optional `[debug]` fields from `embedide.toml` so frontends do not depend on `toml`.
#[derive(Debug, Clone, Default)]
pub struct ManifestDebug {
    /// GDB executable override.
    pub gdb: Option<String>,
    /// Transport mode (`remote`, `local`, `qemu`).
    pub mode: Option<String>,
    /// Host:port remote target.
    pub remote: Option<String>,
    /// OpenOCD executable override.
    pub openocd: Option<String>,
    /// OpenOCD `-f` config file list.
    pub configs: Vec<String>,
    /// QEMU system emulator executable.
    pub qemu: Option<String>,
    /// Extra QEMU arguments.
    pub qemu_args: Vec<String>,
    /// ELF artifact path.
    pub elf: Option<String>,
    /// Startup/connection timeout in seconds.
    pub timeout_secs: Option<u64>,
    /// Optional SVD file path.
    pub svd: Option<String>,
}

impl Manifest {
    /// Extract recognized `[debug]` fields from the preserved TOML table without executing anything.
    pub fn debug_settings(&self) -> Option<ManifestDebug> {
        let table = self.debug.as_ref()?;
        let get_str = |k: &str| {
            table
                .get(k)
                .and_then(toml::Value::as_str)
                .map(str::to_string)
        };
        let get_vec = |k: &str| {
            table
                .get(k)
                .and_then(toml::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(ManifestDebug {
            gdb: get_str("gdb"),
            mode: get_str("mode"),
            remote: get_str("remote"),
            openocd: get_str("openocd"),
            configs: get_vec("configs"),
            qemu: get_str("qemu"),
            qemu_args: get_vec("qemu_args"),
            elf: get_str("elf"),
            timeout_secs: table
                .get("timeout_secs")
                .and_then(toml::Value::as_integer)
                .and_then(|v| u64::try_from(v).ok()),
            svd: get_str("svd"),
        })
    }

    /// A new manifest with debug and release profiles.
    pub fn new(name: &str, language: Language, system: BuildKind) -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "debug".into(),
            Profile {
                flags: vec!["-O0".into(), "-g".into()],
                cargo_profile: Some("dev".into()),
                ..Default::default()
            },
        );
        profiles.insert(
            "release".into(),
            Profile {
                flags: vec!["-O2".into()],
                defines: vec!["NDEBUG".into()],
                cargo_profile: Some("release".into()),
                ..Default::default()
            },
        );
        Self {
            schema: 1,
            project: ProjectSection {
                name: name.into(),
                language: language.id().into(),
                description: None,
            },
            build: BuildSection {
                system,
                ..Default::default()
            },
            toolchain: BTreeMap::new(),
            target: TargetSection::default(),
            profiles,
            env: BTreeMap::new(),
            ai: AiSection::default(),
            debug: None,
            install: InstallSection::default(),
            tasks: BTreeMap::new(),
            ignored_env: Vec::new(),
        }
    }

    /// Parse and validate manifest text. Variables that choose which code a process runs are
    /// dropped from `[env]` and task environments, see [`Manifest::ignored_env`].
    pub fn parse(text: &str) -> Result<Self> {
        let mut m: Self =
            toml::from_str(text).map_err(|e| Error(format!("Invalid {MANIFEST_FILE}: {e}")))?;
        m.validate()?;
        m.drop_code_selectors();
        Ok(m)
    }

    /// Settings dropped while parsing, such as `env.CC` or `tasks.test.env.PYTHONPATH`.
    pub fn ignored_env(&self) -> &[String] {
        &self.ignored_env
    }

    fn drop_code_selectors(&mut self) {
        let ignored = &mut self.ignored_env;
        let mut strip = |prefix: &str, env: &mut BTreeMap<String, String>| {
            env.retain(|name, _| {
                let drop = embedide_project::selects_code(name);
                if drop {
                    // A TOML key may hold control characters; never echo them.
                    ignored.push(format!("{prefix}.{}", name.escape_debug()));
                }
                !drop
            });
        };
        strip("env", &mut self.env);
        for (task, t) in &mut self.tasks {
            strip(&format!("tasks.{task}.env"), &mut t.env);
        }
    }

    /// Read `<root>/embedide.toml`; `Ok(None)` when absent.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(root.join(MANIFEST_FILE)) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error(format!(
                "Cannot read {}: {e}",
                root.join(MANIFEST_FILE).display()
            ))),
        }
    }

    /// Check structure and path safety.
    pub fn validate(&self) -> Result<()> {
        if self.schema != 1 {
            return Err(Error(format!(
                "Unsupported {MANIFEST_FILE} schema {}; this EmbedIDE reads schema 1",
                self.schema
            )));
        }
        let n = &self.project.name;
        if n.is_empty()
            || !n
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            || n.starts_with('.')
        {
            return Err(Error(
                "project.name must use letters, digits, '-', '_' or '.'".into(),
            ));
        }
        self.language()?;
        for (lang, _) in self
            .toolchain
            .iter()
            .chain(self.profiles.values().flat_map(|p| p.toolchain.iter()))
        {
            lang.parse::<Language>().map_err(Error)?;
        }
        for s in &self.build.sources {
            relative_inside("build.sources", s)?;
        }
        for s in &self.build.include {
            relative_inside("build.include", s)?;
        }
        relative_inside("build.output", &self.build.output)?;
        if self
            .build
            .sources
            .iter()
            .any(|s| Path::new(s) == Path::new(&self.build.output))
        {
            return Err(Error(
                "build.output must differ from every source directory".into(),
            ));
        }
        if let Some(a) = &self.build.artifact {
            if a.is_empty() || a.contains(['/', '\\']) || a.starts_with('.') {
                return Err(Error("build.artifact must be a plain file name".into()));
            }
        }
        if let Some(ls) = &self.build.linker_script {
            relative_inside("build.linker_script", ls)?;
        }
        if self.profiles.is_empty() {
            return Err(Error("At least one [profiles.<name>] is required".into()));
        }
        for name in self.profiles.keys() {
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            {
                return Err(Error(format!("Invalid profile name '{name}'")));
            }
        }
        for (k, v) in &self.env {
            if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
                return Err(Error(format!("Invalid environment variable '{k}'")));
            }
            if is_hijack_variable(k) {
                return Err(Error(format!(
                    "env.{k} cannot be set in {MANIFEST_FILE}: it decides which programs or libraries the build loads, \
                     so a project must not choose it. Set it in your shell, or use `embed toolchain search-dir` for compiler directories"
                )));
            }
        }
        self.validate_tasks()?;
        Ok(())
    }

    fn validate_tasks(&self) -> Result<()> {
        for (name, task) in &self.tasks {
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            {
                return Err(Error(format!("Invalid task name '{name}'")));
            }
            match (&task.program, &task.builtin) {
                (Some(_), Some(_)) => {
                    return Err(Error(format!(
                        "tasks.{name}: specify either `program` or `builtin`, not both"
                    )));
                }
                (None, None) => {
                    return Err(Error(format!(
                        "tasks.{name}: requires either `program` or `builtin`"
                    )));
                }
                (Some(p), None) => {
                    if p.trim().is_empty() || p.contains(['\0', '\n', '\r']) {
                        return Err(Error(format!(
                            "tasks.{name}.program must be a single executable name/path"
                        )));
                    }
                }
                (None, Some(b)) => {
                    if !matches!(b.as_str(), "build" | "clean" | "index" | "binary-size") {
                        return Err(Error(format!(
                            "tasks.{name}.builtin '{b}' is unsupported (use build, clean, index, or binary-size)"
                        )));
                    }
                }
            }
            if task.args.iter().any(|a| a.contains('\0')) {
                return Err(Error(format!("tasks.{name}.args cannot contain NUL bytes")));
            }
            if let Some(cwd) = &task.cwd {
                relative_inside(&format!("tasks.{name}.cwd"), cwd)?;
            }
            for (k, v) in &task.env {
                if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
                    return Err(Error(format!(
                        "Invalid environment variable '{k}' in tasks.{name}"
                    )));
                }
                if is_hijack_variable(k) {
                    return Err(Error(format!(
                        "tasks.{name}.env.{k} cannot be set in {MANIFEST_FILE}: loader/path variable is forbidden"
                    )));
                }
            }
            for dep in &task.depends_on {
                if dep == name {
                    return Err(Error(format!("tasks.{name} cannot depend on itself")));
                }
                if !self.tasks.contains_key(dep) {
                    return Err(Error(format!(
                        "tasks.{name}.depends_on references unknown task '{dep}'"
                    )));
                }
            }
        }
        // Detect cycles using 3-color DFS (0=unvisited, 1=visiting, 2=done).
        fn visit(
            name: &str,
            tasks: &BTreeMap<String, WorkflowTask>,
            state: &mut BTreeMap<String, u8>,
        ) -> Result<()> {
            match state.get(name).copied().unwrap_or(0) {
                2 => return Ok(()),
                1 => return Err(Error(format!("Cyclic task dependency involving '{name}'"))),
                _ => {}
            }
            state.insert(name.to_string(), 1);
            if let Some(t) = tasks.get(name) {
                for dep in &t.depends_on {
                    visit(dep, tasks, state)?;
                }
            }
            state.insert(name.to_string(), 2);
            Ok(())
        }
        let mut state = BTreeMap::new();
        for name in self.tasks.keys() {
            visit(name, &self.tasks, &mut state)?;
        }
        Ok(())
    }

    /// Primary language.
    pub fn language(&self) -> Result<Language> {
        self.project.language.parse().map_err(Error)
    }

    /// Profile by name, with a helpful error.
    pub fn profile(&self, name: &str) -> Result<&Profile> {
        self.profiles.get(name).ok_or_else(|| {
            Error(format!(
                "Unknown profile '{name}'; available: {}",
                self.profiles.keys().cloned().collect::<Vec<_>>().join(", ")
            ))
        })
    }

    /// Toolchain id selected for a language: profile override, then project.
    pub fn toolchain_for(&self, profile: &str, language: Language) -> Option<String> {
        self.profiles
            .get(profile)
            .and_then(|p| p.toolchain.get(language.id()))
            .or_else(|| self.toolchain.get(language.id()))
            .cloned()
    }

    /// Serialize as TOML.
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).map_err(|e| Error(e.to_string()))
    }

    /// Output directory for a profile.
    pub fn output_dir(&self, root: &Path, profile: &str) -> PathBuf {
        root.join(&self.build.output).join(profile)
    }

    /// Warnings that do not block a build (e.g. credentials in env).
    pub fn warnings(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .env
            .keys()
            .filter(|k| crate::looks_secret(k))
            .map(|k| format!("env.{k} looks like a credential; prefer setting it in your shell, not in {MANIFEST_FILE}"))
            .collect();
        out.extend(self.ignored_env.iter().map(|k| {
            format!("{k} is ignored: it chooses which code runs, so a project must not set it; set it in your shell")
        }));
        let flags = self
            .build
            .flags
            .iter()
            .chain(&self.build.link_flags)
            .chain(&self.target.flags)
            .chain(
                self.profiles
                    .values()
                    .flat_map(|p| p.flags.iter().chain(&p.link_flags)),
            );
        let mut seen = std::collections::BTreeSet::new();
        for f in flags.filter(|f| risky_flag(f)) {
            if seen.insert(f.clone()) {
                out.push(format!(
                    "flag '{f}' makes the compiler load or run code named by this project; build only projects you trust"
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_manifest_round_trips() {
        let m = Manifest::new("demo", Language::C, BuildKind::Native);
        let text = m.to_toml().unwrap();
        let back = Manifest::parse(&text).unwrap();
        assert_eq!(back.project.name, "demo");
        assert_eq!(back.profiles.len(), 2);
    }

    #[test]
    fn unsafe_paths_and_unknown_fields_are_rejected() {
        let base = "schema = 1\n[project]\nname = \"d\"\nlanguage = \"c\"\n[profiles.debug]\n";
        assert!(
            Manifest::parse(&format!("{base}[build]\noutput = \"../x\"\n"))
                .unwrap_err()
                .0
                .contains("inside the project")
        );
        assert!(Manifest::parse(&format!("{base}[build]\nsources = [\"/etc\"]\n")).is_err());
        assert!(Manifest::parse(&format!(
            "{base}[build]\nsources = [\"src\"]\noutput = \"src\"\n"
        ))
        .is_err());
        assert!(Manifest::parse(&format!("{base}bogus = 1\n")).is_err());
        assert!(Manifest::parse(&base.replace("schema = 1", "schema = 2"))
            .unwrap_err()
            .0
            .contains("schema 2"));
        assert!(Manifest::parse(&base.replace("\"c\"", "\"cobol\"")).is_err());
    }

    #[test]
    fn profile_toolchain_overrides_project_choice() {
        let mut m = Manifest::new("d", Language::C, BuildKind::Native);
        m.toolchain.insert("c".into(), "gcc".into());
        m.profiles
            .get_mut("release")
            .unwrap()
            .toolchain
            .insert("c".into(), "zig-cc".into());
        assert_eq!(
            m.toolchain_for("debug", Language::C).as_deref(),
            Some("gcc")
        );
        assert_eq!(
            m.toolchain_for("release", Language::C).as_deref(),
            Some("zig-cc")
        );
        assert_eq!(m.toolchain_for("release", Language::Cpp), None);
    }

    #[test]
    fn credential_looking_env_is_warned() {
        let mut m = Manifest::new("d", Language::C, BuildKind::Native);
        m.env.insert("OPENAI_API_KEY".into(), "x".into());
        assert_eq!(m.warnings().len(), 1);
    }

    #[test]
    fn loader_and_search_path_variables_cannot_be_set_by_a_project() {
        for name in [
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "DYLD_INSERT_LIBRARIES",
            "PATH",
            "SHELL",
            "BASH_ENV",
            "COMPILER_PATH",
        ] {
            let mut m = Manifest::new("d", Language::C, BuildKind::Native);
            m.env.insert(name.into(), "/tmp/x".into());
            let e = m.validate().unwrap_err().0;
            assert!(
                e.contains(name) && e.contains("must not choose"),
                "{name}: {e}"
            );
        }
        let mut ok = Manifest::new("d", Language::C, BuildKind::Native);
        ok.env.insert("CFLAGS_EXTRA".into(), "-O2".into());
        ok.env.insert("PKG_CONFIG_PATH".into(), "/opt/pc".into());
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn code_selecting_variables_are_dropped_and_reported() {
        let text = "schema = 1\n[project]\nname = \"d\"\nlanguage = \"c\"\n[profiles.debug]\n\
            [env]\nCC = \"./cc\"\nRUSTC_WRAPPER = \"./wrap\"\nHOME = \".\"\n\"CARGO_\\u001b\" = \"x\"\n\
            SDK_ROOT = \"/opt/sdk\"\n\
            [tasks.t]\nprogram = \"make\"\n[tasks.t.env]\nPYTHONPATH = \".\"\nMODE = \"1\"\n";
        let m = Manifest::parse(text).unwrap();
        assert_eq!(m.env.keys().collect::<Vec<_>>(), ["SDK_ROOT"]);
        assert_eq!(m.tasks["t"].env.keys().collect::<Vec<_>>(), ["MODE"]);
        assert_eq!(
            m.ignored_env(),
            [
                "env.CARGO_\\u{1b}",
                "env.CC",
                "env.HOME",
                "env.RUSTC_WRAPPER",
                "tasks.t.env.PYTHONPATH",
            ]
        );
        let warnings = m.warnings();
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.starts_with("env.CC is ignored")));
    }

    #[test]
    fn code_loading_flags_are_reported_but_normal_embedded_flags_are_not() {
        let mut m = Manifest::new("d", Language::C, BuildKind::Native);
        m.build.flags = vec![
            "-Wall".into(),
            "-fplugin=./evil.so".into(),
            "-Bsomewhere".into(),
            "-specs=nano.specs".into(),
        ];
        m.build.link_flags = vec!["-Wl,--gc-sections".into(), "-Wl,-Map=out.map".into()];
        let w = m.warnings();
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w.iter().any(|x| x.contains("-fplugin=./evil.so")));
        assert!(!w
            .iter()
            .any(|x| x.contains("-Wall") || x.contains("--gc-sections")));
    }

    #[test]
    fn workflow_tasks_validate_dag_paths_and_env() {
        let toml = r#"
schema = 1
[project]
name = "dag"
language = "c"
[profiles.debug]
[tasks.build]
builtin = "build"
[tasks.verify]
program = "echo"
args = ["ok"]
depends_on = ["build"]
"#;
        let m = Manifest::parse(toml).unwrap();
        assert_eq!(m.tasks["verify"].depends_on, vec!["build"]);

        let cycle = r#"
schema = 1
[project]
name = "cyc"
language = "c"
[profiles.debug]
[tasks.a]
program = "true"
depends_on = ["b"]
[tasks.b]
program = "true"
depends_on = ["a"]
"#;
        assert!(Manifest::parse(cycle).unwrap_err().0.contains("Cyclic"));

        let bad_cwd = r#"
schema = 1
[project]
name = "esc"
language = "c"
[profiles.debug]
[tasks.a]
program = "true"
cwd = "../outside"
"#;
        assert!(Manifest::parse(bad_cwd).is_err());

        let bad_env = r#"
schema = 1
[project]
name = "hijack"
language = "c"
[profiles.debug]
[tasks.a]
program = "true"
[tasks.a.env]
LD_PRELOAD = "/tmp/lib.so"
"#;
        assert!(Manifest::parse(bad_env).is_err());
    }
}
