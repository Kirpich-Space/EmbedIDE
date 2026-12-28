//! Dependency-aware workflow task runner (`[tasks.<name>]` in `embedide.toml`).

use crate::{
    plan_clean, prepare, registry, run, Cancel, CleanAction, Error, Event, Request, Result,
};
use embedide_core::{
    binintel::{analyze_memory, limits_from_linker_script, parse_linker_script},
    elf,
    index::ProjectIndex,
    process::{ProcessEvent, ProcessTask},
    BuildPlan, BuildSystem, ProcessSpec,
};
use embedide_workspace::{Manifest, UserConfig};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

/// Options controlling [`run_task`] execution.
#[derive(Debug, Clone)]
pub struct TaskRunOptions {
    /// Profile used by `builtin = "build"` steps.
    pub profile: String,
    /// Explicit operator confirmation required when any step has `hardware = true`.
    pub confirm_hardware: bool,
    /// Resolve and print execution plan without running processes or modifying files.
    pub dry_run: bool,
    /// Maximum concurrency passed to built-in build steps.
    pub jobs: usize,
}

impl Default for TaskRunOptions {
    fn default() -> Self {
        Self {
            profile: "debug".into(),
            confirm_hardware: false,
            dry_run: false,
            jobs: 2,
        }
    }
}

/// Execution summary of one task step.
#[derive(Debug, Clone, Serialize)]
pub struct TaskStepResult {
    /// Task name from `[tasks.<name>]`.
    pub name: String,
    /// `"program"` or `"builtin:<action>"`.
    pub kind: String,
    /// Command line string when applicable.
    pub command: Option<String>,
    /// True when the step succeeded (always true in `--dry-run` plans).
    pub success: bool,
    /// Process exit code if spawned.
    pub exit_code: Option<i32>,
    /// Elapsed wall-clock time in milliseconds.
    pub elapsed_ms: u128,
    /// Whether this step marks hardware mutation.
    pub hardware: bool,
}

/// Full report of a DAG workflow run.
#[derive(Debug, Clone, Serialize)]
pub struct TaskRunReport {
    /// Requested root task.
    pub target_task: String,
    /// False in `--dry-run`.
    pub executed: bool,
    /// True if dry-run preview was requested.
    pub dry_run: bool,
    /// True when all scheduled steps succeeded.
    pub success: bool,
    /// Topological execution order of task names.
    pub order: Vec<String>,
    /// Per-step execution outcomes.
    pub steps: Vec<TaskStepResult>,
    /// Failure explanation when `success == false`.
    pub error: Option<String>,
    /// Total duration across the run in milliseconds.
    pub total_elapsed_ms: u128,
}

/// Resolve deterministic topological execution order for `task_name` and its transitive `depends_on`.
pub fn resolve_order(manifest: &Manifest, task_name: &str) -> Result<Vec<String>> {
    if !manifest.tasks.contains_key(task_name) {
        return Err(Error(format!(
            "Unknown task '{task_name}'; defined tasks: {}",
            if manifest.tasks.is_empty() {
                "<none>".into()
            } else {
                manifest
                    .tasks
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        )));
    }
    let mut visited = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut order = Vec::new();
    fn dfs(
        name: &str,
        manifest: &Manifest,
        visited: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
        order: &mut Vec<String>,
    ) -> Result<()> {
        if visited.contains(name) {
            return Ok(());
        }
        if !active.insert(name.to_string()) {
            return Err(Error(format!("Cyclic task dependency at '{name}'")));
        }
        let task = manifest
            .tasks
            .get(name)
            .ok_or_else(|| Error(format!("Missing dependency task '{name}'")))?;
        let mut deps = task.depends_on.clone();
        deps.sort();
        for dep in deps {
            dfs(&dep, manifest, visited, active, order)?;
        }
        active.remove(name);
        visited.insert(name.to_string());
        order.push(name.to_string());
        Ok(())
    }
    dfs(task_name, manifest, &mut visited, &mut active, &mut order)?;
    Ok(order)
}

/// Execute `task_name` and its prerequisite tasks in topological order.
pub fn run_task(
    root: &Path,
    manifest: &Manifest,
    user: &UserConfig,
    task_name: &str,
    opts: &TaskRunOptions,
    cancel: &Cancel,
    mut on_event: impl FnMut(Event<'_>),
) -> Result<TaskRunReport> {
    let total_started = Instant::now();
    let root = root
        .canonicalize()
        .map_err(|e| Error(format!("Cannot open {}: {e}", root.display())))?;
    manifest.validate()?;
    let order = resolve_order(manifest, task_name)?;

    for name in &order {
        if manifest.tasks[name].hardware && !opts.confirm_hardware {
            return Err(Error(format!(
                "Task '{name}' touches physical hardware (`hardware = true`); pass --confirm-hardware to execute"
            )));
        }
    }

    let mut steps = Vec::new();
    let mut overall_ok = true;
    let mut failure_msg = None;

    if opts.dry_run {
        for name in &order {
            let task = &manifest.tasks[name];
            let (kind, cmd) = describe_task(task);
            steps.push(TaskStepResult {
                name: name.clone(),
                kind,
                command: cmd,
                success: true,
                exit_code: None,
                elapsed_ms: 0,
                hardware: task.hardware,
            });
        }
        return Ok(TaskRunReport {
            target_task: task_name.to_string(),
            executed: false,
            dry_run: true,
            success: true,
            order,
            steps,
            error: None,
            total_elapsed_ms: total_started.elapsed().as_millis(),
        });
    }

    for name in &order {
        if cancel.is_cancelled() {
            overall_ok = false;
            failure_msg = Some("Cancelled".into());
            break;
        }
        let task = &manifest.tasks[name];
        let step_started = Instant::now();
        let (kind, cmd_desc) = describe_task(task);

        let (step_ok, exit_code, err_text) = if let Some(prog) = &task.program {
            let dir = match &task.cwd {
                Some(rel) => root.join(rel),
                None => root.clone(),
            };
            let mut env: BTreeMap<String, String> = manifest.env.clone();
            env.extend(task.env.clone());
            let spec = ProcessSpec {
                program: prog.clone(),
                args: task.args.clone(),
            };
            let plan = BuildPlan {
                directory: dir,
                system: BuildSystem::Make,
                steps: vec![spec],
            };
            let proc_task = ProcessTask::start(plan, env)?;
            let mut finished = None;
            while finished.is_none() {
                if cancel.is_cancelled() {
                    proc_task.cancel();
                }
                for ev in proc_task.drain() {
                    match ev {
                        ProcessEvent::Command(c) => on_event(Event::Command(&c)),
                        ProcessEvent::Output(text, err) => on_event(Event::Output(&text, err)),
                        ProcessEvent::Finished(code, _) => finished = Some(code),
                    }
                }
                if finished.is_none() {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
            let code = finished.flatten();
            let ok = code == Some(0) && !cancel.is_cancelled();
            let err = if ok {
                None
            } else {
                Some(format!("Task '{name}' failed (exit={code:?})"))
            };
            (ok, code, err)
        } else if let Some(builtin) = &task.builtin {
            run_builtin(builtin, &root, manifest, user, opts, cancel, &mut on_event)?
        } else {
            return Err(Error(format!(
                "Task '{name}' has neither program nor builtin"
            )));
        };

        steps.push(TaskStepResult {
            name: name.clone(),
            kind,
            command: cmd_desc,
            success: step_ok,
            exit_code,
            elapsed_ms: step_started.elapsed().as_millis(),
            hardware: task.hardware,
        });
        if !step_ok {
            overall_ok = false;
            failure_msg = err_text.or_else(|| Some(format!("Task '{name}' failed")));
            break;
        }
    }

    let report = TaskRunReport {
        target_task: task_name.to_string(),
        executed: true,
        dry_run: false,
        success: overall_ok,
        order,
        steps,
        error: failure_msg,
        total_elapsed_ms: total_started.elapsed().as_millis(),
    };
    let _ = write_last_report(&root, &report);
    Ok(report)
}

fn describe_task(task: &embedide_workspace::WorkflowTask) -> (String, Option<String>) {
    if let Some(p) = &task.program {
        let mut s = p.clone();
        for a in &task.args {
            s.push(' ');
            s.push_str(a);
        }
        ("program".into(), Some(s))
    } else {
        let b = task.builtin.as_deref().unwrap_or("unknown");
        (format!("builtin:{b}"), Some(format!("embed {b}")))
    }
}

fn run_builtin(
    builtin: &str,
    root: &Path,
    manifest: &Manifest,
    user: &UserConfig,
    opts: &TaskRunOptions,
    cancel: &Cancel,
    on_event: &mut impl FnMut(Event<'_>),
) -> Result<(bool, Option<i32>, Option<String>)> {
    match builtin {
        "build" => {
            let tools = registry(user, false);
            let req = Request {
                profile: opts.profile.clone(),
                jobs: opts.jobs.max(1),
                ..Request::default()
            };
            let prep = prepare(root, Some(manifest), user, &tools, &req)?;
            let outcome = run(&prep, cancel, on_event)?;
            let err = if outcome.success {
                None
            } else {
                Some(format!(
                    "Build failed ({} diagnostics)",
                    outcome.diagnostics.len()
                ))
            };
            Ok((outcome.success, outcome.exit_code, err))
        }
        "clean" => {
            match plan_clean(root, Some(manifest))? {
                CleanAction::Remove(dir) => {
                    on_event(Event::Output(
                        &format!("Removing {}\n", dir.display()),
                        false,
                    ));
                    std::fs::remove_dir_all(dir)?;
                }
                CleanAction::Run(spec) => {
                    let plan = BuildPlan {
                        directory: root.to_path_buf(),
                        system: BuildSystem::Make,
                        steps: vec![spec],
                    };
                    let task = ProcessTask::start(plan, manifest.env.clone())?;
                    let mut finished = None;
                    while finished.is_none() {
                        for ev in task.drain() {
                            if let ProcessEvent::Finished(code, _) = ev {
                                finished = Some(code);
                            }
                        }
                        if finished.is_none() {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    let code = finished.flatten();
                    return Ok((code == Some(0), code, None));
                }
                CleanAction::Nothing(msg) => {
                    on_event(Event::Output(&format!("{msg}\n"), false));
                }
            }
            Ok((true, Some(0), None))
        }
        "index" => {
            let mut idx = ProjectIndex::load_or_new(root);
            let stats = idx.update(root)?;
            idx.save(root)?;
            on_event(Event::Output(
                &format!(
                    "Indexed {} files ({} cached, {} re-parsed) in {}ms\n",
                    stats.scanned, stats.unchanged, stats.reindexed, stats.elapsed_ms
                ),
                false,
            ));
            Ok((true, Some(0), None))
        }
        "binary-size" => {
            let tools = registry(user, false);
            let prep = prepare(
                root,
                Some(manifest),
                user,
                &tools,
                &Request {
                    profile: opts.profile.clone(),
                    jobs: opts.jobs.max(1),
                    ..Request::default()
                },
            )?;
            let Some(art) = prep.artifact.filter(|p| p.is_file()) else {
                return Ok((
                    false,
                    Some(1),
                    Some("Build artifact not found for binary-size".into()),
                ));
            };
            let elf = elf::read(&art)?;
            let limits = manifest
                .build
                .linker_script
                .as_ref()
                .and_then(|ls| {
                    let ld_path = root.join(ls);
                    let text = std::fs::read_to_string(&ld_path).ok()?;
                    let info = parse_linker_script(&text);
                    Some(limits_from_linker_script(&info, ls))
                })
                .unwrap_or_default();
            let report = analyze_memory(&elf, limits, 10);
            on_event(Event::Output(
                &format!(
                    "Artifact {}: Flash={} B, RAM={} B, entry=0x{:x}\n",
                    art.display(),
                    report.flash_bytes,
                    report.ram_bytes,
                    elf.entry
                ),
                false,
            ));
            Ok((true, Some(0), None))
        }
        other => Err(Error(format!("Unsupported builtin task action '{other}'"))),
    }
}

fn write_last_report(root: &Path, report: &TaskRunReport) -> std::io::Result<()> {
    let dir = root.join(".embedide");
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".last-task-report.{}.tmp", std::process::id()));
    let final_path = dir.join("last-task-report.json");
    let json = serde_json::to_string_pretty(report).unwrap_or_default();
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, final_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedide_toolchains::Language;
    use embedide_workspace::{BuildKind, WorkflowTask};

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("embedide-tasks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn dag_order_failure_isolation_hardware_gate_and_dry_run() {
        let root = tmp("dag");
        let mut m = Manifest::new("demo", Language::C, BuildKind::Native);
        m.tasks.insert(
            "first".into(),
            WorkflowTask {
                program: Some("/bin/sh".into()),
                args: vec!["-c".into(), "printf 'ok' > step1.txt".into()],
                ..Default::default()
            },
        );
        m.tasks.insert(
            "fail_mid".into(),
            WorkflowTask {
                program: Some("/bin/sh".into()),
                args: vec!["-c".into(), "exit 3".into()],
                depends_on: vec!["first".into()],
                ..Default::default()
            },
        );
        m.tasks.insert(
            "downstream".into(),
            WorkflowTask {
                program: Some("/bin/sh".into()),
                args: vec!["-c".into(), "touch MUST_NOT_EXIST".into()],
                depends_on: vec!["fail_mid".into()],
                ..Default::default()
            },
        );
        m.tasks.insert(
            "flash_hw".into(),
            WorkflowTask {
                program: Some("/bin/echo".into()),
                args: vec!["flash".into()],
                hardware: true,
                ..Default::default()
            },
        );

        let order = resolve_order(&m, "downstream").unwrap();
        assert_eq!(order, vec!["first", "fail_mid", "downstream"]);

        // Dry run executes nothing
        let dry = run_task(
            &root,
            &m,
            &UserConfig::default(),
            "downstream",
            &TaskRunOptions {
                dry_run: true,
                ..Default::default()
            },
            &Cancel::default(),
            |_| {},
        )
        .unwrap();
        assert!(!dry.executed && dry.success && !root.join("step1.txt").exists());

        // Hardware task refused without confirm_hardware
        assert!(run_task(
            &root,
            &m,
            &UserConfig::default(),
            "flash_hw",
            &TaskRunOptions::default(),
            &Cancel::default(),
            |_| {},
        )
        .is_err());

        // Failure stops downstream
        let rep = run_task(
            &root,
            &m,
            &UserConfig::default(),
            "downstream",
            &TaskRunOptions::default(),
            &Cancel::default(),
            |_| {},
        )
        .unwrap();
        assert!(!rep.success);
        assert_eq!(rep.steps.len(), 2);
        assert!(root.join("step1.txt").exists());
        assert!(!root.join("MUST_NOT_EXIST").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
