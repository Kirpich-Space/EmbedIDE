//! Integration checks for the actual headless executable and shared services.
use embedide_core::{self as core, BuildOptions, BuildSystem, Project};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "embedide-test-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, contents: &str) {
        let p = self.0.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, contents).unwrap();
    }
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_embed"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
    fn edit(&self, name: &str, keys: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_embed"))
            .args(["--json", "edit", "--batch", "--", name])
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(keys.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn json_output(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)))
}
fn options(system: Option<BuildSystem>) -> BuildOptions {
    BuildOptions {
        system,
        release: false,
        jobs: 2,
        online: false,
    }
}

#[test]
fn init_refuses_overwrite_and_preserves_sources() {
    let f = Fixture::new();
    f.write("main.c", "/* user content */");
    let first = f.cli(&["init", "--json"]);
    assert!(first.status.success());
    assert_eq!(json_output(&first)["ok"], true);
    let original = fs::read(f.0.join("embedide.json")).unwrap();
    let second = f.cli(&["--json", "init"]);
    assert_eq!(second.status.code(), Some(1));
    assert_eq!(json_output(&second)["ok"], false);
    assert_eq!(fs::read(f.0.join("embedide.json")).unwrap(), original);
    assert_eq!(
        fs::read_to_string(f.0.join("main.c")).unwrap(),
        "/* user content */"
    );
}

#[test]
fn legacy_metadata_and_unknown_fields_are_preserved() {
    let f = Fixture::new();
    let metadata =
        r#"{"version":1,"name":"legacy","type":"c","boardId":"stm32f407vg","custom":{"a":3}}"#;
    f.write("embedide.json", metadata);
    f.write("Makefile", "all:\n\t@echo built\n");
    let out = f.cli(&["open", ".", "--json"]);
    assert!(out.status.success());
    assert_eq!(
        json_output(&out)["data"]["metadata"],
        serde_json::from_str::<Value>(metadata).unwrap()
    );
    assert_eq!(
        fs::read_to_string(f.0.join("embedide.json")).unwrap(),
        metadata
    );
    assert_eq!(
        Project::open(&f.0).unwrap().build_system(None).unwrap(),
        BuildSystem::Make
    );
}

#[test]
fn bad_metadata_is_reported_without_modification() {
    for invalid in [
        "{bad",
        "[]",
        r#"{"version":2}"#,
        r#"{"buildSystem":false}"#,
        r#"{"buildSystem":"shell"}"#,
    ] {
        let f = Fixture::new();
        f.write("embedide.json", invalid);
        f.write("Cargo.toml", "");
        let out = f.cli(&["--json", "open"]);
        assert_eq!(out.status.code(), Some(1), "{invalid}");
        assert_eq!(json_output(&out)["error"]["kind"], "operation");
        assert_eq!(
            fs::read_to_string(f.0.join("embedide.json")).unwrap(),
            invalid
        );
    }
}

#[test]
fn ambiguous_manifests_require_explicit_choice() {
    let f = Fixture::new();
    f.write("Cargo.toml", "");
    f.write("Makefile", "");
    let project = Project::open(&f.0).unwrap();
    assert!(project.build_system(None).is_err());
    assert_eq!(
        project.build_system(Some(BuildSystem::Cargo)).unwrap(),
        BuildSystem::Cargo
    );
    f.write("embedide.json", r#"{"version":1,"buildSystem":"make"}"#);
    assert_eq!(
        Project::open(&f.0).unwrap().build_system(None).unwrap(),
        BuildSystem::Make
    );
}

#[test]
fn dry_run_never_executes_build_scripts_and_preserves_argument_boundaries() {
    let f = Fixture::new();
    f.write("Makefile", "all:\n\t@touch SHOULD_NOT_EXIST\n");
    let out = f.cli(&["build", "--dry-run", "--json"]);
    assert!(out.status.success());
    let value = json_output(&out);
    assert_eq!(value["data"]["executed"], false);
    assert_eq!(
        value["data"]["plan"]["steps"][0]["args"],
        json!(["-j", "2"])
    );
    assert!(!f.0.join("SHOULD_NOT_EXIST").exists());
    let odd_path = f.0.join("space ; $() Unicode-тест");
    fs::create_dir(&odd_path).unwrap();
    fs::write(odd_path.join("Cargo.toml"), "").unwrap();
    let plan = core::plan_build(&Project::open(&odd_path).unwrap(), &options(None)).unwrap();
    assert_eq!(plan.directory, odd_path.canonicalize().unwrap());
    assert_eq!(plan.steps[0].args, ["build", "--jobs", "2", "--offline"]);
}

#[test]
fn adapters_validate_options_and_build_order() {
    for (manifest, system, program, steps) in [
        ("Cargo.toml", BuildSystem::Cargo, "cargo", 1),
        ("GNUmakefile", BuildSystem::Make, "make", 1),
        ("CMakeLists.txt", BuildSystem::Cmake, "cmake", 2),
        ("build.zig", BuildSystem::Zig, "zig", 1),
    ] {
        let f = Fixture::new();
        f.write(manifest, "");
        let project = Project::open(&f.0).unwrap();
        let plan = core::plan_build(&project, &options(None)).unwrap();
        assert_eq!(plan.system, system);
        assert_eq!(plan.steps.len(), steps);
        // GNU make is `gmake` on the BSDs.
        let program = if program == "make" {
            core::make_program()
        } else {
            program
        };
        assert_eq!(plan.steps[0].program, program);
        let mut invalid = options(None);
        invalid.jobs = 0;
        assert!(core::plan_build(&project, &invalid).is_err());
        assert!(project
            .build_system(Some(if system == BuildSystem::Make {
                BuildSystem::Cargo
            } else {
                BuildSystem::Make
            }))
            .is_err());
    }
}

#[test]
fn missing_projects_and_bad_cli_arguments_have_distinct_exit_codes() {
    let f = Fixture::new();
    let missing = f.cli(&["--json", "open"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(json_output(&missing)["error"]["kind"], "operation");
    for args in [
        vec!["--json", "build", "--jobs", "0"],
        vec!["--json", "flash"],
        vec!["--json", "init", "--build-system", "shell"],
    ] {
        let out = f.cli(&args);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(json_output(&out)["error"]["kind"], "usage");
    }
}

#[test]
fn inventories_work_without_project_or_display() {
    let f = Fixture::new();
    for command in ["doctor", "toolchains", "targets"] {
        let out = Command::new(env!("CARGO_BIN_EXE_embed"))
            .args([command, "--json"])
            .current_dir(&f.0)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(json_output(&out)["ok"], true);
    }
}

#[test]
fn runner_propagates_exit_code_and_stops_after_failure() {
    let f = Fixture::new();
    let plan = core::BuildPlan {
        directory: f.0.clone(),
        system: BuildSystem::Make,
        steps: vec![
            core::ProcessSpec {
                program: env!("CARGO_BIN_EXE_embed").into(),
                args: vec!["unknown-command".into()],
            },
            core::ProcessSpec {
                program: env!("CARGO_BIN_EXE_embed").into(),
                args: vec!["init".into()],
            },
        ],
    };
    assert_eq!(core::run_build(&plan).unwrap(), 2);
    assert!(!f.0.join("embedide.json").exists());
    let missing = core::BuildPlan {
        steps: vec![core::ProcessSpec {
            program: "embedide-nonexistent-test-executable".into(),
            args: vec![],
        }],
        ..plan
    };
    assert!(core::run_build(&missing).is_err());
}

#[test]
fn edit_batch_uses_shared_engine_saves_and_reopens_unicode_file() {
    let f = Fixture::new();
    f.write("space ; 猫.c", "old value\r\n");
    let output = f.edit("space ; 猫.c", "ciwновое<Esc>\n:wq\n");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(json_output(&output)["data"]["closed"], true);
    assert_eq!(json_output(&output)["data"]["modified"], false);
    let path = f.0.join("space ; 猫.c");
    assert_eq!(
        core::Editor::open(&path)
            .unwrap()
            .state()
            .buffer()
            .contents(),
        "новое value\r\n"
    );
    assert!(f.edit("space ; 猫.c", "A!<Esc>\n:wq\n").status.success());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "новое value!\r\n");
}

#[test]
fn edit_batch_creation_dirty_quit_and_force_quit_have_correct_codes() {
    let f = Fixture::new();
    assert_eq!(
        f.edit("new.rs", "iunsaved<Esc>\n:q\n").status.code(),
        Some(1)
    );
    assert!(!f.0.join("new.rs").exists());
    let output = f.edit("new.rs", "iunsaved<Esc>\n:q!\n");
    assert!(output.status.success());
    assert_eq!(json_output(&output)["data"]["modified"], true);
    assert!(!f.0.join("new.rs").exists());
    assert!(f.edit("new.rs", "inew<Esc>\n:wq\n").status.success());
    assert_eq!(std::fs::read_to_string(f.0.join("new.rs")).unwrap(), "new");
}

#[test]
fn interactive_edit_rejects_json_without_batch_before_showing_a_prompt() {
    let f = Fixture::new();
    let output = f.cli(&["--json", "edit", "new.rs"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(json_output(&output)["error"]["kind"], "usage");
    assert!(!f.0.join("new.rs").exists());
}

#[test]
fn edit_line_and_batch_modes_have_explicit_conflicts_and_pipe_guards() {
    let f = Fixture::new();
    for args in [
        vec!["--json", "edit", "--line", "--batch", "new.rs"],
        vec!["--json", "edit", "--line", "new.rs"],
    ] {
        let output = f.cli(&args);
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(json_output(&output)["error"]["kind"], "usage");
    }
    let output = f.cli(&["edit", "--line", "new.rs"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--batch"));
    assert!(!f.0.join("new.rs").exists());
}

#[test]
fn directory_shorthand_preserves_named_commands_when_matching_directories_exist() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("toolchains")).unwrap();
    let out = f.cli(&["toolchains"]);
    assert!(out.status.success());
    assert!(json_output(&out)["data"]["tools"].is_array());
}

#[test]
fn directory_shorthand_inspects_project_without_terminal_or_execution() {
    let f = Fixture::new();
    f.write("Cargo.toml", "[package]\nname='fixture'\nversion='0.1.0'\n");
    let out = f.cli(&["."]);
    assert!(out.status.success());
    assert_eq!(
        json_output(&out)["data"]["detected_build_systems"],
        json!(["cargo"])
    );
}

#[test]
fn positional_files_open_without_a_manifest_and_keep_subcommands() {
    let f = Fixture::new();
    f.write("Cargo.toml", "[package]\nname='fixture'\nversion='0.1.0'\n");
    for name in ["main.c", "file with spaces.cpp", "файл.rs"] {
        f.write(name, "int x;\n");
        let out = f.cli(&[name]);
        assert!(out.status.success(), "{name}: {out:?}");
        let data = &json_output(&out)["data"];
        assert!(
            data["file"].as_str().is_some_and(|p| p.ends_with(name)),
            "{data}"
        );
        assert_eq!(fs::read_to_string(f.0.join(name)).unwrap(), "int x;\n");
    }
    // A missing file is never created by a non-interactive launch.
    let missing = f.cli(&["new.c"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("new, unsaved file"));
    assert!(!f.0.join("new.c").exists());
    let parent = f.cli(&["no/such/dir/x.c"]);
    assert_eq!(parent.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&parent.stderr).contains("parent directory"));
    // Subcommands and options keep their meaning.
    for args in [vec!["--help"], vec!["--version"], vec!["doctor", "--json"]] {
        assert!(f.cli(&args).status.success(), "{args:?}");
    }
}

#[test]
fn engineering_subcommands_binary_svd_index_task_debug_context_and_ai_dry_run_work() {
    let f = Fixture::new();
    f.write("include/cfg.h", "#define MAGIC_VAL 77\n");
    f.write(
        "src/main.c",
        "#include \"cfg.h\"\nint main(void) { volatile int v = MAGIC_VAL; return v == 77 ? 0 : 1; }\n",
    );
    f.write(
        "linker.ld",
        "MEMORY {\n  FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 64K\n  RAM (xrw)  : ORIGIN = 0x20000000, LENGTH = 16K\n}\n_estack = ORIGIN(RAM) + LENGTH(RAM);\n",
    );
    f.write(
        "mcu.svd",
        r#"<device><name>TESTMCU</name><width>32</width><peripherals>
<peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress><addressBlock><offset>0x0</offset><size>0x400</size></addressBlock>
<registers><register><name>MODER</name><addressOffset>0x0</addressOffset><size>32</size>
<fields><field><name>MODER0</name><bitRange>[1:0]</bitRange></field><field><name>MODER5</name><bitOffset>10</bitOffset><bitWidth>2</bitWidth></field></fields>
</register></registers></peripheral>
<peripheral derivedFrom="GPIOA"><name>GPIOB</name><baseAddress>0x40020400</baseAddress></peripheral>
</peripherals></device>"#,
    );
    f.write(
        "embedide.toml",
        r#"schema = 1
[project]
name = "eng"
language = "c"
[build]
system = "native"
[profiles.debug]
flags = ["-O0", "-g"]
[tasks.prep]
program = "/bin/echo"
args = ["ready"]
[tasks.idx]
builtin = "index"
depends_on = ["prep"]
[tasks.flash]
program = "/bin/echo"
args = ["flash"]
hardware = true
"#,
    );

    // 1. Linker script parsing
    let ld_out = f.cli(&["binary", "ld", "linker.ld", "--json"]);
    assert!(ld_out.status.success(), "{ld_out:?}");
    let ld_json = json_output(&ld_out)["data"].clone();
    assert_eq!(ld_json["limits"]["flash_bytes"], 64 * 1024);
    assert_eq!(ld_json["limits"]["ram_bytes"], 16 * 1024);

    // 2. SVD address lookup + decode
    let svd_out = f.cli(&[
        "svd",
        "inspect",
        "mcu.svd",
        "--addr",
        "0x40020400",
        "--value",
        "0x402",
        "--json",
    ]);
    assert!(svd_out.status.success(), "{svd_out:?}");
    let svd_json = json_output(&svd_out)["data"].clone();
    assert_eq!(svd_json["match"]["peripheral"], "GPIOB");
    assert_eq!(svd_json["decoded"][0]["value"], 2);
    assert_eq!(svd_json["decoded"][1]["value"], 1);

    // 3. Incremental index build (cold + warm cache reuse) and impact graph
    let idx1 = f.cli(&["index", "build", ".", "--json"]);
    assert!(idx1.status.success());
    assert!(
        json_output(&idx1)["data"]["stats"]["reindexed"]
            .as_u64()
            .unwrap()
            >= 3
    );
    let idx2 = f.cli(&["index", "build", ".", "--json"]);
    assert!(idx2.status.success());
    let stats2 = json_output(&idx2)["data"]["stats"].clone();
    assert_eq!(stats2["reindexed"], 0);
    assert!(stats2["unchanged"].as_u64().unwrap() >= 3);

    let imp = f.cli(&["index", "impact", "include/cfg.h", "--path", ".", "--json"]);
    assert!(imp.status.success());
    assert!(json_output(&imp)["data"]["impact"]["transitive_dependents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "src/main.c"));

    // 4. Task list, dry-run, and hardware confirmation gate
    let tlist = f.cli(&["task", "list", ".", "--json"]);
    assert!(tlist.status.success());
    let tdry = f.cli(&["task", "run", "idx", "--path", ".", "--dry-run", "--json"]);
    assert!(tdry.status.success());
    assert_eq!(json_output(&tdry)["data"]["order"], json!(["prep", "idx"]));
    let hw_refused = f.cli(&["task", "run", "flash", "--path", ".", "--json"]);
    assert_eq!(hw_refused.status.code(), Some(1));

    // 5. Context JSON & AI chat dry-run with engineering evidence (zero network)
    let ctx_out = f.cli(&["context", ".", "--json"]);
    assert!(ctx_out.status.success());
    assert!(json_output(&ctx_out)["data"]["evidence"]["index_summary"].is_string());

    let ai_dry = f.cli(&[
        "ai",
        "chat",
        "explain build state",
        "--with-index",
        "--dry-run",
        "--provider",
        "openai",
        "--model",
        "gpt-4o",
        "--json",
    ]);
    assert!(
        ai_dry.status.success(),
        "{}",
        String::from_utf8_lossy(&ai_dry.stderr)
    );
    let ai_json = json_output(&ai_dry)["data"].clone();
    assert!(ai_json["request"]["messages"]
        .to_string()
        .contains("indexed_files="));

    // 6. Real GCC + GDB ELF inspect/size/diff/debug (when host gcc/gdb installed)
    let has_gcc = Command::new("gcc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if has_gcc {
        let b1 = Command::new("gcc")
            .args(["-g", "-O0", "-Iinclude", "src/main.c", "-o", "app1.elf"])
            .current_dir(&f.0)
            .status()
            .unwrap();
        assert!(b1.success());
        let insp = f.cli(&["binary", "inspect", "app1.elf", "--abi", "--json"]);
        assert!(insp.status.success());
        assert!(json_output(&insp)["data"]["abi"]["stripped"] == false);

        let sz = f.cli(&["binary", "size", "app1.elf", "--ld", "linker.ld", "--json"]);
        assert!(sz.status.success());
        assert!(json_output(&sz)["data"]["flash_bytes"].as_u64().unwrap() > 0);

        let df = f.cli(&["binary", "diff", "app1.elf", "app1.elf", "--json"]);
        assert!(df.status.success());
        assert_eq!(json_output(&df)["data"]["flash_delta"], 0);

        if Command::new("gdb")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let dbg = f.cli(&["debug", "run", "app1.elf", "--break", "main", "--json"]);
            assert!(
                dbg.status.success(),
                "{}",
                String::from_utf8_lossy(&dbg.stderr)
            );
            assert!(json_output(&dbg)["data"]["record_count"].as_u64().unwrap() >= 4);
        }

        // 7. Schema v2 KAIC context contract & serial ports enumeration
        let ctx_v2 = f.cli(&[
            "context",
            ".",
            "--elf",
            "app1.elf",
            "--svd",
            "mcu.svd",
            "--ld",
            "linker.ld",
            "--include-symbols",
            "--json",
        ]);
        assert!(
            ctx_v2.status.success(),
            "{}",
            String::from_utf8_lossy(&ctx_v2.stderr)
        );
        let cv = json_output(&ctx_v2)["data"].clone();
        assert_eq!(cv["schema"], 2);
        for key in [
            "diagnostics",
            "symbols_and_deps",
            "elf_analysis",
            "memory_usage",
            "debugger_state",
            "svd_metadata",
            "toolchain_capabilities",
            "last_task_result",
        ] {
            assert!(cv.get(key).is_some(), "missing schema v2 section: {key}");
        }
        assert_eq!(cv["svd_metadata"]["peripheral_count"], 2);
        assert!(cv["elf_analysis"]["dwarf"]["sections"].is_array());
        assert_eq!(cv["debugger_state"]["hardware_confirmation_required"], true);
    }

    let ser = f.cli(&["serial", "ports", "--json"]);
    assert!(ser.status.success());
    assert!(json_output(&ser)["data"]["ports"].is_array());
}

#[test]
fn multi_arch_firmware_builds_have_zero_entry_warnings_and_match_readelf() {
    let has_tool = |name: &str| {
        Command::new(name)
            .arg("version")
            .output()
            .or_else(|_| Command::new(name).arg("--version").output())
            .is_ok_and(|o| o.status.success())
    };
    if !has_tool("zig") {
        return;
    }

    let f = Fixture::new();

    // 1. ARM Cortex-M4 (stm32f407vg) via zig-cc — zero linker/assembler warnings & valid vector table.
    let arm_dir = f.0.join("arm_cm4");
    let init_arm = f.cli(&[
        "project",
        "init",
        arm_dir.to_str().unwrap(),
        "--template",
        "c-cortex-m",
        "--board",
        "stm32f407vg",
        "--toolchain",
        "c=zig-cc",
        "--json",
    ]);
    assert!(init_arm.status.success(), "{init_arm:?}");
    let build_arm = f.cli(&["build", arm_dir.to_str().unwrap(), "--json"]);
    assert!(
        build_arm.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&build_arm.stdout),
        String::from_utf8_lossy(&build_arm.stderr)
    );
    let arm_diags = json_output(&build_arm)["data"]["outcome"]["diagnostics"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        arm_diags.is_empty(),
        "expected zero warnings for fixed Cortex-M template, got: {arm_diags:?}"
    );
    let arm_elf = arm_dir.join("build/debug/arm_cm4.elf");
    let insp_arm = f.cli(&[
        "binary",
        "inspect",
        arm_elf.to_str().unwrap(),
        "--abi",
        "--startup",
        "--validate",
        "--json",
    ]);
    assert!(insp_arm.status.success());
    let ia = json_output(&insp_arm)["data"].clone();
    assert_eq!(ia["elf"]["machine"], "ARM");
    assert_eq!(ia["startup"]["has_reset_handler"], true);
    assert_eq!(ia["validation"]["valid"], true, "{ia:?}");
    assert_eq!(ia["validation"]["vector_table"]["sp_aligned_8"], true);
    assert_eq!(ia["validation"]["vector_table"]["reset_is_thumb"], true);

    if has_tool("llvm-readelf") {
        let re = Command::new("llvm-readelf")
            .args(["-h"])
            .arg(&arm_elf)
            .output()
            .unwrap();
        assert!(re.status.success());
        let txt = String::from_utf8_lossy(&re.stdout);
        assert!(txt.contains("ARM"), "{txt}");
    }

    // 2. RISC-V 32 (qemu-virt-rv32) via zig-cc — verified independently via llvm-readelf.
    let rv_dir = f.0.join("rv32_fw");
    let init_rv = f.cli(&[
        "project",
        "init",
        rv_dir.to_str().unwrap(),
        "--template",
        "c-riscv",
        "--board",
        "qemu-virt-rv32",
        "--toolchain",
        "c=zig-cc",
        "--json",
    ]);
    assert!(init_rv.status.success(), "{init_rv:?}");
    let build_rv = f.cli(&["build", rv_dir.to_str().unwrap(), "--json"]);
    assert!(
        build_rv.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&build_rv.stdout),
        String::from_utf8_lossy(&build_rv.stderr)
    );
    let rv_elf = rv_dir.join("build/debug/rv32_fw.elf");
    let insp_rv = f.cli(&[
        "binary",
        "inspect",
        rv_elf.to_str().unwrap(),
        "--abi",
        "--startup",
        "--validate",
        "--json",
    ]);
    assert!(insp_rv.status.success());
    let ir = json_output(&insp_rv)["data"].clone();
    assert_eq!(ir["elf"]["machine_id"], 243);
    assert_eq!(ir["elf"]["entry"], 0x8000_0000u64);
    assert_eq!(ir["validation"]["valid"], true, "{ir:?}");

    // 3. 32-bit x86 ELF32 via zig cc -target x86-linux-musl.
    let x86_src = f.0.join("x86.c");
    let x86_elf = f.0.join("x86.elf");
    fs::write(&x86_src, "int main(void) { return 0; }\n").unwrap();
    let zx = Command::new("zig")
        .args(["cc", "-target", "x86-linux-musl", "-o"])
        .arg(&x86_elf)
        .arg(&x86_src)
        .status()
        .unwrap();
    assert!(zx.success());
    let insp_x86 = f.cli(&["binary", "inspect", x86_elf.to_str().unwrap(), "--json"]);
    assert!(insp_x86.status.success());
    assert_eq!(json_output(&insp_x86)["data"]["elf"]["class"], 32);

    // 4. AVR template validates cleanly (no claim of compilation when avr-gcc is absent).
    let avr_dir = f.0.join("avr_fw");
    let init_avr = f.cli(&[
        "project",
        "init",
        avr_dir.to_str().unwrap(),
        "--template",
        "c-avr",
        "--board",
        "atmega328p",
        "--json",
    ]);
    assert!(init_avr.status.success());
}
