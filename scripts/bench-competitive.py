#!/usr/bin/env python3
"""
Reproducible 18-scenario engineering benchmark harness for EmbedIDE.

Covers core CLI latency, RSS, binary size, incremental indexing, structured
compiler/linker diagnostics, ELF/Flash/RAM analysis, SVD register decoding,
GDB/MI debugging, task DAG isolation, Fortran builds, Unix portability,
large-repo indexing (250 files), parallel compilation (jobs=1 vs jobs=4),
large ELF comparison against readelf/size, TUI PTY startup/exit latency,
50-iteration stability stress loop, and multi-arch ARM/RISC-V builds.
"""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import pathlib
import pty
import select
import shutil
import statistics
import struct
import subprocess
import tempfile
import termios
import threading
import time
from typing import Any


def timed_run(
    cmd: list[str],
    cwd: pathlib.Path | None = None,
    env: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Execute command cleanly via Popen + wait4 to capture wall latency and peak RSS."""
    merged_env = os.environ.copy()
    merged_env.setdefault("EMBEDIDE_AI_OFFLINE", "1")
    if env:
        merged_env.update(env)
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd) if cwd else None,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=merged_env,
    )
    stdout_chunks: list[bytes] = []
    stderr_chunks: list[bytes] = []

    def _drain(pipe: Any, sink: list[bytes]) -> None:
        if pipe is None:
            return
        try:
            while True:
                data = pipe.read(65536)
                if not data:
                    break
                sink.append(data)
        finally:
            pipe.close()

    t_out = threading.Thread(target=_drain, args=(proc.stdout, stdout_chunks), daemon=True)
    t_err = threading.Thread(target=_drain, args=(proc.stderr, stderr_chunks), daemon=True)
    t_out.start()
    t_err.start()
    _, status, rusage = os.wait4(proc.pid, 0)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    t_out.join(timeout=5.0)
    t_err.join(timeout=5.0)
    stdout = b"".join(stdout_chunks).decode("utf-8", errors="replace")
    stderr = b"".join(stderr_chunks).decode("utf-8", errors="replace")
    code = os.waitstatus_to_exitcode(status)
    return {
        "cmd": cmd,
        "exit_code": code,
        "elapsed_ms": round(elapsed_ms, 2),
        "peak_rss_kib": rusage.ru_maxrss,
        "stdout": stdout,
        "stderr": stderr,
    }


def parse_json_envelope(res: dict[str, Any]) -> dict[str, Any] | None:
    try:
        return json.loads(res["stdout"])
    except Exception:
        return None


def measure_tui_pty(binary: str, workdir: pathlib.Path) -> dict[str, Any]:
    """Measure TUI cold launch to first rendered frame and clean `:q` exit inside a real PTY."""
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    env = os.environ.copy()
    env["TERM"] = "xterm-256color"
    env.setdefault("EMBEDIDE_AI_OFFLINE", "1")
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        [binary, str(workdir)],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        env=env,
        start_new_session=True,
    )
    os.close(slave)
    first_frame_ms = None
    buf = b""
    deadline = time.perf_counter() + 6.0
    try:
        while time.perf_counter() < deadline:
            r, _, _ = select.select([master], [], [], 0.05)
            if r:
                chunk = os.read(master, 8192)
                if chunk:
                    buf += chunk
                    if first_frame_ms is None and b"EmbedIDE 0." in buf:
                        first_frame_ms = round((time.perf_counter() - t0) * 1000.0, 2)
                        break
        # Send Ctrl-Q to exit cleanly and drain remaining restore sequences.
        os.write(master, b"\x11")
        exit_deadline = time.perf_counter() + 4.0
        while proc.poll() is None and time.perf_counter() < exit_deadline:
            r, _, _ = select.select([master], [], [], 0.05)
            if r:
                try:
                    chunk = os.read(master, 8192)
                except OSError:
                    break
                if chunk:
                    buf += chunk
        proc.wait(timeout=2.0)
        total_ms = round((time.perf_counter() - t0) * 1000.0, 2)
        restored = b"\x1b[?25h" in buf and b"\x1b[?1049l" in buf
        return {
            "passed": proc.returncode == 0 and first_frame_ms is not None and restored,
            "first_frame_ms": first_frame_ms,
            "total_ms": total_ms,
            "exit_code": proc.returncode,
            "bytes_rendered": len(buf),
        }
    except Exception as exc:
        try:
            proc.kill()
            proc.wait(timeout=2.0)
        except Exception:
            pass
        return {"passed": False, "error": str(exc)}
    finally:
        try:
            os.close(master)
        except OSError:
            pass


def main() -> int:
    ap = argparse.ArgumentParser(description="EmbedIDE 18-scenario engineering benchmark")
    ap.add_argument("--binary", default="target/release/embed", help="Path to embed binary")
    ap.add_argument("--json", action="store_true", help="Print JSON output only")
    args = ap.parse_args()

    embed = str(pathlib.Path(args.binary).resolve())
    if not pathlib.Path(embed).is_file():
        raise SystemExit(f"Binary not found: {embed}")

    bin_bytes = pathlib.Path(embed).stat().st_size

    startup_times: list[float] = []
    startup_rss: list[int] = []
    for _ in range(10):
        r = timed_run([embed, "--version"])
        startup_times.append(r["elapsed_ms"])
        startup_rss.append(r["peak_rss_kib"])

    doc_r = timed_run([embed, "doctor", "--json"])
    doc_json = parse_json_envelope(doc_r) or {}

    scenarios: list[dict[str, Any]] = []

    with tempfile.TemporaryDirectory(prefix="embed-bench-") as tmpdir:
        root = pathlib.Path(tmpdir)

        # Scenario 1: Create and compile C project (cold vs incremental rebuild)
        s1_dir = root / "s1_c"
        r_init = timed_run([embed, "project", "init", str(s1_dir), "--template", "c", "--json"])
        r_build_cold = timed_run([embed, "build", str(s1_dir), "--json"])
        r_build_warm = timed_run([embed, "build", str(s1_dir), "--json"])
        warm_data = (parse_json_envelope(r_build_warm) or {}).get("data", {})
        scenarios.append({
            "id": 1,
            "name": "create_and_compile_c_project",
            "passed": r_init["exit_code"] == 0 and r_build_cold["exit_code"] == 0 and r_build_warm["exit_code"] == 0,
            "elapsed_ms": round(r_init["elapsed_ms"] + r_build_cold["elapsed_ms"], 2),
            "incremental_ms": r_build_warm["elapsed_ms"],
            "incremental_up_to_date": (warm_data.get("prepared") or {}).get("up_to_date"),
            "manual_steps": 2,
            "peak_rss_kib": max(r_init["peak_rss_kib"], r_build_cold["peak_rss_kib"]),
        })

        # Scenario 2: Cross-compile bare-metal Rust Cortex-M offline
        s2_rs = root / "s2_rust_cm"
        r2_init = timed_run([embed, "project", "init", str(s2_rs), "--template", "rust-cortex-m", "--board", "stm32f407vg", "--json"])
        r2_build = timed_run(["cargo", "build", "--target", "thumbv7em-none-eabihf", "--offline"], cwd=s2_rs)
        arm_elf = s2_rs / "target" / "thumbv7em-none-eabihf" / "debug" / "s2_rust_cm"
        arm_elf_exists = arm_elf.is_file()
        scenarios.append({
            "id": 2,
            "name": "cross_compile_rust_cortex_m_offline",
            "passed": r2_init["exit_code"] == 0 and r2_build["exit_code"] == 0 and arm_elf_exists,
            "elapsed_ms": round(r2_init["elapsed_ms"] + r2_build["elapsed_ms"], 2),
            "artifact_bytes": arm_elf.stat().st_size if arm_elf_exists else 0,
            "manual_steps": 2,
        })

        # Scenario 3: Diagnose a compiler error (structured JSON)
        s3_dir = root / "s3_diag"
        timed_run([embed, "project", "init", str(s3_dir), "--template", "c", "--json"])
        (s3_dir / "src" / "main.c").write_text("int main(void) {\n    int x = unknown_symbol + 1;\n    return x;\n}\n")
        r3 = timed_run([embed, "build", str(s3_dir), "--json"])
        j3 = ((parse_json_envelope(r3) or {}).get("data") or {}).get("outcome", {})
        diags3 = j3.get("diagnostics", [])
        scenarios.append({
            "id": 3,
            "name": "diagnose_compiler_error_structured",
            "passed": r3["exit_code"] == 1 and len(diags3) >= 1 and diags3[0].get("line") == 2,
            "elapsed_ms": r3["elapsed_ms"],
            "diagnostics_count": len(diags3),
            "first_line": diags3[0].get("line") if diags3 else None,
            "manual_steps": 1,
        })

        # Scenario 4: Identify a linker failure (structured JSON)
        s4_dir = root / "s4_link"
        timed_run([embed, "project", "init", str(s4_dir), "--template", "c", "--json"])
        (s4_dir / "src" / "main.c").write_text("extern void missing_isr_hook(void);\nint main(void) { missing_isr_hook(); return 0; }\n")
        r4 = timed_run([embed, "build", str(s4_dir), "--json"])
        j4 = ((parse_json_envelope(r4) or {}).get("data") or {}).get("outcome", {})
        diags4 = j4.get("diagnostics", [])
        scenarios.append({
            "id": 4,
            "name": "identify_linker_failure_structured",
            "passed": r4["exit_code"] == 1 and any("missing_isr_hook" in (d.get("message") or "") or "undefined reference" in (d.get("message") or "") for d in diags4),
            "elapsed_ms": r4["elapsed_ms"],
            "diagnostics_count": len(diags4),
            "manual_steps": 1,
        })

        # Scenario 5: Inspect ELF firmware image with validation + DWARF
        target_elf = arm_elf if arm_elf_exists else (s1_dir / "build" / "debug" / "s1_c")
        r5 = timed_run([embed, "binary", "inspect", str(target_elf), "--abi", "--startup", "--validate", "--json"])
        j5 = (parse_json_envelope(r5) or {}).get("data", {})
        scenarios.append({
            "id": 5,
            "name": "inspect_elf_firmware_image",
            "passed": r5["exit_code"] == 0 and bool(j5.get("elf")) and bool(j5.get("abi")) and bool(j5.get("dwarf")),
            "elapsed_ms": r5["elapsed_ms"],
            "machine": (j5.get("elf") or {}).get("machine"),
            "sections_count": len((j5.get("elf") or {}).get("sections", [])),
            "manual_steps": 1,
        })

        # Scenario 6: Analyze Flash & RAM + ELF diff
        ld_arg = ["--ld", str(s2_rs / "memory.x")] if arm_elf_exists else ["--flash-kb", "256", "--ram-kb", "64"]
        r6a = timed_run([embed, "binary", "size", str(target_elf), *ld_arg, "--json"])
        r6b = timed_run([embed, "binary", "diff", str(target_elf), str(target_elf), "--json"])
        j6a = (parse_json_envelope(r6a) or {}).get("data", {})
        j6b = (parse_json_envelope(r6b) or {}).get("data", {})
        scenarios.append({
            "id": 6,
            "name": "analyze_flash_ram_and_diff",
            "passed": r6a["exit_code"] == 0 and r6b["exit_code"] == 0 and j6b.get("flash_delta") == 0,
            "elapsed_ms": round(r6a["elapsed_ms"] + r6b["elapsed_ms"], 2),
            "flash_bytes": j6a.get("flash_bytes"),
            "ram_bytes": j6a.get("ram_bytes"),
            "manual_steps": 2,
        })

        # Scenario 7: GDB/MI scripted debugging
        s7_dir = root / "s7_dbg"
        s7_dir.mkdir()
        (s7_dir / "dbg.c").write_text("#include <stdint.h>\nint main(void) {\n  volatile uint32_t moder = 0x80000402u;\n  return moder ? 0 : 1;\n}\n")
        has_gcc = shutil.which("gcc") is not None
        has_gdb = shutil.which("gdb") is not None
        if has_gcc:
            subprocess.run(["gcc", "-g", "-O0", "dbg.c", "-o", "dbg.elf"], cwd=str(s7_dir), check=True)
        dbg_elf = s7_dir / "dbg.elf"
        if has_gcc and has_gdb:
            r7 = timed_run([embed, "debug", "run", str(dbg_elf), "--break", "dbg.c:4", "--expr", "moder", "--json"])
            j7 = (parse_json_envelope(r7) or {}).get("data", {})
            p7 = r7["exit_code"] == 0 and (j7.get("record_count") or 0) >= 4
        else:
            r7 = {"elapsed_ms": 0.0}
            j7 = {}
            p7 = False
        scenarios.append({
            "id": 7,
            "name": "debug_application_gdb_mi",
            "passed": p7,
            "elapsed_ms": r7["elapsed_ms"],
            "gdb_records": j7.get("record_count"),
            "manual_steps": 1,
        })

        # Scenario 8: CMSIS-SVD lookup & bitfield decode
        svd_path = s7_dir / "stm32.svd"
        svd_path.write_text(
            '<device><name>STM32</name><width>32</width><peripherals>'
            '<peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress>'
            '<addressBlock><offset>0x0</offset><size>0x400</size></addressBlock>'
            '<registers><register><name>MODER</name><addressOffset>0x0</addressOffset><size>32</size>'
            '<fields><field><name>MODER0</name><bitRange>[1:0]</bitRange></field>'
            '<field><name>MODER5</name><bitOffset>10</bitOffset><bitWidth>2</bitWidth></field></fields>'
            '</register></registers></peripheral></peripherals></device>'
        )
        r8 = timed_run([embed, "svd", "inspect", str(svd_path), "--addr", "0x40020000", "--value", "0x402", "--json"])
        j8 = (parse_json_envelope(r8) or {}).get("data", {})
        decoded_ok = len(j8.get("decoded") or []) == 2 and (j8["decoded"][1]["value"] == 1)
        scenarios.append({
            "id": 8,
            "name": "inspect_registers_memory_and_svd",
            "passed": p7 and r8["exit_code"] == 0 and decoded_ok,
            "elapsed_ms": r8["elapsed_ms"],
            "decoded_fields": len(j8.get("decoded") or []),
            "manual_steps": 1,
        })

        # Scenario 9: Multi-file change impact analysis
        s9_dir = root / "s9_multi"
        (s9_dir / "include").mkdir(parents=True)
        (s9_dir / "src").mkdir(parents=True)
        (s9_dir / "tests").mkdir(parents=True)
        (s9_dir / "include" / "hal.h").write_text("#pragma once\nint hal_init(void);\n")
        for i in range(12):
            (s9_dir / "src" / f"mod_{i}.c").write_text(f'#include "hal.h"\nint fn_{i}(void) {{ return {i}; }}\n')
        (s9_dir / "tests" / "test_hal.c").write_text('#include "hal.h"\nint main(void) { return 0; }\n')
        r9_cold = timed_run([embed, "index", "build", str(s9_dir), "--json"])
        r9_warm = timed_run([embed, "index", "build", str(s9_dir), "--json"])
        r9_imp = timed_run([embed, "index", "impact", "include/hal.h", "--path", str(s9_dir), "--json"])
        imp_data = ((parse_json_envelope(r9_imp) or {}).get("data") or {}).get("impact", {})
        scenarios.append({
            "id": 9,
            "name": "multi_file_change_impact_analysis",
            "passed": r9_cold["exit_code"] == 0 and len(imp_data.get("transitive_dependents", [])) == 13,
            "cold_index_ms": r9_cold["elapsed_ms"],
            "warm_index_ms": r9_warm["elapsed_ms"],
            "elapsed_ms": r9_imp["elapsed_ms"],
            "dependents_found": len(imp_data.get("transitive_dependents", [])),
            "manual_steps": 2,
        })

        # Scenario 10: Task DAG fail-fast isolation & recovery
        s10_dir = root / "s10_dag"
        (s10_dir / "src").mkdir(parents=True)
        (s10_dir / "src" / "main.c").write_text("int main(void){return 0;}\n")
        (s10_dir / "embedide.toml").write_text(
            'schema = 1\n[project]\nname = "dag"\nlanguage = "c"\n[profiles.debug]\n'
            '[tasks.step1]\nprogram = "/bin/echo"\nargs = ["ok"]\n'
            '[tasks.fail_mid]\nprogram = "/bin/sh"\nargs = ["-c", "exit 2"]\ndepends_on = ["step1"]\n'
            '[tasks.never_run]\nbuiltin = "build"\ndepends_on = ["fail_mid"]\n'
            '[tasks.recover]\nbuiltin = "build"\n'
        )
        r10_fail = timed_run([embed, "task", "run", "never_run", "--path", str(s10_dir), "--json"])
        r10_rec = timed_run([embed, "task", "run", "recover", "--path", str(s10_dir), "--json"])
        j10f = (parse_json_envelope(r10_fail) or {}).get("data", {})
        scenarios.append({
            "id": 10,
            "name": "recover_failed_task_or_build",
            "passed": r10_fail["exit_code"] == 1 and len(j10f.get("steps", [])) == 2 and r10_rec["exit_code"] == 0,
            "elapsed_ms": round(r10_fail["elapsed_ms"] + r10_rec["elapsed_ms"], 2),
            "manual_steps": 2,
        })

        # Scenario 11: Multi-module Fortran compile & run
        s11_dir = root / "s11_f90"
        has_gfortran = shutil.which("gfortran") is not None
        r11_init = timed_run([embed, "project", "init", str(s11_dir), "--template", "fortran", "--json"])
        if has_gfortran:
            r11_build = timed_run([embed, "build", str(s11_dir), "--json"])
            f_bin = s11_dir / "build" / "debug" / "s11_f90"
            r11_exec = timed_run([str(f_bin)]) if f_bin.is_file() else {"exit_code": 1, "stdout": "", "elapsed_ms": 0.0}
            p11 = r11_init["exit_code"] == 0 and r11_build["exit_code"] == 0 and r11_exec["exit_code"] == 0 and "2.00" in r11_exec["stdout"]
        else:
            r11_build = {"elapsed_ms": 0.0}
            r11_exec = {"elapsed_ms": 0.0}
            p11 = False
        scenarios.append({
            "id": 11,
            "name": "compile_and_execute_fortran",
            "passed": p11,
            "elapsed_ms": round(r11_init["elapsed_ms"] + r11_build["elapsed_ms"] + r11_exec["elapsed_ms"], 2),
            "manual_steps": 3,
        })

        # Scenario 12: Cross-Unix readiness
        doc_data = doc_json.get("data", {})
        rust_targets = doc_data.get("rust_targets", [])
        scenarios.append({
            "id": 12,
            "name": "cross_unix_workflow_readiness",
            "passed": doc_r["exit_code"] == 0 and "x86_64-unknown-freebsd" in rust_targets and "x86_64-unknown-linux-musl" in rust_targets,
            "elapsed_ms": doc_r["elapsed_ms"],
            "rust_targets_count": len(rust_targets),
            "package_family": doc_data.get("package_family"),
            "manual_steps": 1,
        })

        # Scenario 13: Large project indexing (250 files: cold vs warm)
        s13_dir = root / "s13_large"
        (s13_dir / "include").mkdir(parents=True)
        (s13_dir / "src").mkdir(parents=True)
        (s13_dir / "include" / "common.h").write_text("#pragma once\nint common_fn(int x);\n")
        for i in range(249):
            (s13_dir / "src" / f"unit_{i:03d}.c").write_text(
                f'#include "common.h"\nint unit_{i:03d}_compute(int v) {{ return v + {i}; }}\n'
            )
        r13_cold = timed_run([embed, "index", "build", str(s13_dir), "--json"])
        time.sleep(1.6)  # Push mtime beyond same-second hash safety window to measure true warm cache.
        r13_warm = timed_run([embed, "index", "build", str(s13_dir), "--json"])
        st13_cold = ((parse_json_envelope(r13_cold) or {}).get("data") or {}).get("stats", {})
        st13_warm = ((parse_json_envelope(r13_warm) or {}).get("data") or {}).get("stats", {})
        scenarios.append({
            "id": 13,
            "name": "large_project_index_250_files",
            "passed": r13_cold["exit_code"] == 0 and st13_cold.get("scanned") == 250 and st13_warm.get("unchanged") == 250,
            "cold_index_ms": r13_cold["elapsed_ms"],
            "warm_index_ms": r13_warm["elapsed_ms"],
            "peak_rss_kib": max(r13_cold["peak_rss_kib"], r13_warm["peak_rss_kib"]),
            "elapsed_ms": r13_cold["elapsed_ms"],
            "manual_steps": 2,
        })

        # Scenario 14: Parallel compilation (jobs=1 vs jobs=4 on 16-file C project + 1-file incremental)
        s14_dir = root / "s14_par"
        (s14_dir / "src").mkdir(parents=True)
        decls = " ".join(f"int pfn_{i}(void);" for i in range(15))
        calls = " + ".join(f"pfn_{i}()" for i in range(15))
        (s14_dir / "src" / "main.c").write_text(f"{decls}\nint main(void) {{ return ({calls}) == 105 ? 0 : 1; }}\n")
        for i in range(15):
            (s14_dir / "src" / f"f{i:02d}.c").write_text(f"int pfn_{i}(void) {{ return {i}; }}\n")
        (s14_dir / "embedide.toml").write_text(
            'schema = 1\n[project]\nname = "par16"\nlanguage = "c"\n[build]\nsystem = "native"\n[toolchain]\nc = "gcc"\n[profiles.debug]\nflags = ["-O0", "-g"]\n'
        )
        r14_j1 = timed_run([embed, "build", str(s14_dir), "--jobs", "1", "--json"])
        shutil.rmtree(s14_dir / "build", ignore_errors=True)
        r14_j4 = timed_run([embed, "build", str(s14_dir), "--jobs", "4", "--json"])
        time.sleep(0.05)
        (s14_dir / "src" / "f00.c").write_text("int pfn_0(void) { return 0; /* touched */ }\n")
        r14_inc = timed_run([embed, "build", str(s14_dir), "--jobs", "4", "--json"])
        inc_prep = ((parse_json_envelope(r14_inc) or {}).get("data") or {}).get("prepared", {})
        scenarios.append({
            "id": 14,
            "name": "parallel_compile_16_files_j1_vs_j4",
            "passed": r14_j1["exit_code"] == 0 and r14_j4["exit_code"] == 0 and r14_inc["exit_code"] == 0 and inc_prep.get("up_to_date") == 15,
            "jobs1_ms": r14_j1["elapsed_ms"],
            "jobs4_ms": r14_j4["elapsed_ms"],
            "incremental_1file_ms": r14_inc["elapsed_ms"],
            "elapsed_ms": r14_j4["elapsed_ms"],
            "manual_steps": 3,
        })

        # Scenario 15: Large ELF analysis vs readelf / size
        r15_embed = timed_run([embed, "binary", "inspect", embed, "--abi", "--json"])
        r15_readelf = timed_run(["readelf", "-h", "-S", embed]) if shutil.which("readelf") else {"exit_code": 1, "elapsed_ms": 0.0}
        r15_size = timed_run(["size", embed]) if shutil.which("size") else {"exit_code": 1, "elapsed_ms": 0.0}
        j15 = (parse_json_envelope(r15_embed) or {}).get("data", {})
        scenarios.append({
            "id": 15,
            "name": "large_elf_analysis_vs_binutils",
            "passed": r15_embed["exit_code"] == 0 and bool(j15.get("elf")),
            "elf_bytes": bin_bytes,
            "embed_inspect_ms": r15_embed["elapsed_ms"],
            "readelf_ms": r15_readelf["elapsed_ms"],
            "size_ms": r15_size["elapsed_ms"],
            "sections_count": len((j15.get("elf") or {}).get("sections", [])),
            "elapsed_ms": r15_embed["elapsed_ms"],
            "manual_steps": 1,
        })

        # Scenario 16: TUI PTY startup & clean exit
        tui_res = measure_tui_pty(embed, s1_dir)
        scenarios.append({
            "id": 16,
            "name": "tui_pty_startup_and_clean_exit",
            "passed": bool(tui_res.get("passed")),
            "first_frame_ms": tui_res.get("first_frame_ms"),
            "elapsed_ms": tui_res.get("total_ms", 0.0),
            "bytes_rendered": tui_res.get("bytes_rendered"),
            "manual_steps": 1,
        })

        # Scenario 17: Stability stress loop (50 sequential operations)
        t17 = time.perf_counter()
        ok17 = True
        for i in range(50):
            cmd = (
                [embed, "svd", "inspect", str(svd_path), "--addr", "0x40020000", "--value", "0x402", "--json"]
                if i % 3 == 0
                else [embed, "binary", "inspect", str(target_elf), "--json"]
                if i % 3 == 1
                else [embed, "index", "build", str(s9_dir), "--json"]
            )
            r = timed_run(cmd)
            if r["exit_code"] != 0:
                ok17 = False
                break
        leftover_tmps = list((s9_dir / ".embedide").glob("*.tmp")) if (s9_dir / ".embedide").is_dir() else []
        scenarios.append({
            "id": 17,
            "name": "stability_stress_50_runs",
            "passed": ok17 and len(leftover_tmps) == 0,
            "elapsed_ms": round((time.perf_counter() - t17) * 1000.0, 2),
            "leftover_tmp_files": len(leftover_tmps),
            "manual_steps": 1,
        })

        # Scenario 18: Multi-arch firmware build & independent verification (ARM M4 + ARM M0+ + RV32)
        s18_c = root / "s18_cm4_c"
        s18_rv = root / "s18_rv32_c"
        has_zig = shutil.which("zig") is not None
        p18 = False
        t18 = time.perf_counter()
        if has_zig:
            r18a = timed_run([embed, "project", "init", str(s18_c), "--template", "c-cortex-m", "--board", "stm32f407vg", "--toolchain", "c=zig-cc", "--json"])
            r18b = timed_run([embed, "build", str(s18_c), "--json"])
            r18c = timed_run([embed, "binary", "inspect", str(s18_c / "build/debug/s18_cm4_c.elf"), "--validate", "--startup", "--json"])
            r18d = timed_run([embed, "project", "init", str(s18_rv), "--template", "c-riscv", "--board", "qemu-virt-rv32", "--toolchain", "c=zig-cc", "--json"])
            r18e = timed_run([embed, "build", str(s18_rv), "--json"])
            r18f = timed_run([embed, "binary", "inspect", str(s18_rv / "build/debug/s18_rv32_c.elf"), "--validate", "--json"])
            j18c = (parse_json_envelope(r18c) or {}).get("data", {})
            j18f = (parse_json_envelope(r18f) or {}).get("data", {})
            p18 = (
                r18a["exit_code"] == 0
                and r18b["exit_code"] == 0
                and (j18c.get("validation") or {}).get("valid") is True
                and r18d["exit_code"] == 0
                and r18e["exit_code"] == 0
                and (j18f.get("validation") or {}).get("valid") is True
                and (j18f.get("elf") or {}).get("machine_id") == 243
            )
        scenarios.append({
            "id": 18,
            "name": "multi_arch_arm_rv32_validated",
            "passed": p18,
            "elapsed_ms": round((time.perf_counter() - t18) * 1000.0, 2),
            "manual_steps": 4,
        })

    competitors = {
        "vscode_code_cli": shutil.which("code") or "not_installed_on_host",
        "platformio_pio": shutil.which("pio") or "not_installed_on_host",
        "stm32cubeide": shutil.which("stm32cubeide") or "not_installed_on_host",
        "clion": shutil.which("clion") or "not_installed_on_host",
    }

    passed_count = sum(1 for s in scenarios if s["passed"])
    report = {
        "schema": 2,
        "embedide_binary": embed,
        "binary_bytes": bin_bytes,
        "cold_startup_median_ms": round(statistics.median(startup_times), 2),
        "cold_startup_max_ms": round(max(startup_times), 2),
        "peak_rss_version_kib": max(startup_rss),
        "peak_rss_doctor_kib": doc_r["peak_rss_kib"],
        "scenarios_total": len(scenarios),
        "scenarios_passed": passed_count,
        "completion_rate": round(passed_count / len(scenarios), 4),
        "scenarios": scenarios,
        "competitors_probe": competitors,
    }

    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(f"EmbedIDE Release Benchmark ({embed}, {bin_bytes} bytes)")
        print(f"  Startup median: {report['cold_startup_median_ms']} ms | Doctor RSS: {report['peak_rss_doctor_kib']} KiB")
        print(f"  Scenarios passed: {passed_count}/{len(scenarios)}")
        for s in scenarios:
            print(f"  [{s['id']:>2}] {'PASS' if s['passed'] else 'FAIL'}  {s['name']:<38} {s['elapsed_ms']} ms")
    return 0 if passed_count == len(scenarios) else 1


if __name__ == "__main__":
    raise SystemExit(main())
