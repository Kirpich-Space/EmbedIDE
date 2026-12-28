# EmbedIDE Engineering Benchmark Report (`v0.3.0`)

Measurement host: Artix Linux `x86_64` (`glibc`), offline (`EMBEDIDE_AI_OFFLINE=1`), `nice -n 19`.
Release artifacts:
- `target/release/embed` (`glibc`, stripped): **`11,179,216` B** (~10.7 MiB), `SHA-256: 542ce4988106af5a8c1608b5d5130f5b33ee302cc647ad373eaa541426605166`
- `target/x86_64-unknown-linux-musl/release/embed` (`musl`, static-pie, stripped, no `PT_INTERP`): **`11,225,688` B** (~10.7 MiB), `SHA-256: 516dd185c63b010aaace160994d045e7bed50bdad4873a157115b07a489b3c9d`

Reproducible harness: `python3 scripts/bench-competitive.py --binary target/release/embed --json`.

## `0.3.0` vs `0.2.0-alpha.2` Comparison

| Metric | `0.2.0-alpha.2` | `0.3.0` | Delta |
|---|---:|---:|---:|
| Binary size (`glibc`, release) | `10,817,496` B (unstripped) | **`11,179,216` B** (stripped) | `+361,720` B (`+3.3%`) |
| Binary size (`musl`, static-pie, stripped) | `10,865,240` B | **`11,225,688` B** | `+360,448` B (`+3.3%`) |
| Cold CLI startup (`--version`, median / max) | `1.36` / `1.95` ms | **`1.31` / `1.82` ms** | `-0.05` / `-0.13` ms |
| Peak RSS (`embed --version`) | `20,336` KiB | **`20,116` KiB** | `-220` KiB |
| Peak RSS (`embed doctor --json`) | `62,444` KiB | **`62,920` KiB** | `+476` KiB |
| Peak RSS (`embed index build`, 250 files) | `20,336` KiB | **`20,116` KiB** | `-220` KiB |
| Peak RSS (C project build) | `62,156` KiB | **`60,080` KiB** | `-2,076` KiB |
| Warm 250-file index | `17.03` ms | **`12.83` ms** | `-4.20` ms |
| Large ELF inspect (`~11 MiB`, `--abi --json`) | `118.73` ms | **`110.67` ms** | `-8.06` ms |
| TUI PTY first frame (`EmbedIDE 0.`) | `2,015.64` ms (`1,311` B) | **`2,014.93` ms** (`1,967` B) | `-0.71` ms |
| Workspace PTY live RSS / resize-to-redraw | — | **`9,152` KiB** / **`0.207` ms** | `0` idle ticks / 500 ms |
| Workspace automated tests (`cargo test --workspace`) | `434` passed | **`453` passed** (`42` suites) | `+19` tests |

`check-terminal-pty.py --measure` (`target/debug/embedide-terminal`): `0 B` startup median `1.30 ms`, `1 MiB` `25.59 ms`, `10 MiB` `239.90 ms`, empty RSS `3,752 KiB`, `0` idle CPU ticks / 500 ms.

## 18-Scenario Engineering Suite (`18 / 18` Passed — `100.0%`)

| # | Scenario | Status | Time (ms) | Manual Steps | Measured Evidence |
|---|---|---|---|---|---|
| 1 | `create_and_compile_c_project` | PASS | 124.16 (warm 75.79) | 2 | `incremental_up_to_date: 1`, peak RSS `60,080` KiB |
| 2 | `cross_compile_rust_cortex_m_offline` | PASS | 129.87 | 2 | `thumbv7em-none-eabihf` ELF (`70,076` B) via `rust-lld` |
| 3 | `diagnose_compiler_error_structured` | PASS | 106.42 | 1 | `diagnostics_count: 2`, `first_line: 2` |
| 4 | `identify_linker_failure_structured` | PASS | 121.85 | 1 | `diagnostics_count: 1` (undefined reference) |
| 5 | `inspect_elf_firmware_image` | PASS | 1.68 | 1 | `machine: ARM`, `16` sections |
| 6 | `analyze_flash_ram_and_diff` | PASS | 3.35 | 2 | `flash_bytes: 50`, `ram_bytes: 0` |
| 7 | `debug_application_gdb_mi` | PASS | 287.56 | 1 | Live `/usr/bin/gdb` MI2 (`24` records) |
| 8 | `inspect_registers_memory_and_svd` | PASS | 1.53 | 1 | `decoded_fields: 2` (`GPIOA.MODER`) |
| 9 | `multi_file_change_impact_analysis` | PASS | 2.92 (cold 11.89, warm 2.86) | 2 | `dependents_found: 13` (transitive BFS) |
| 10 | `recover_failed_task_or_build` | PASS | 111.60 | 2 | DAG fail-fast isolation & clean recovery |
| 11 | `compile_and_execute_fortran` | PASS | 169.29 | 3 | Multi-module `gfortran` compile + verified stdout |
| 12 | `cross_unix_workflow_readiness` | PASS | 97.66 | 1 | `10` rustup targets, `package_family: pacman` |
| 13 | `large_project_index_250_files` | PASS | 14.69 (warm 12.83) | 2 | `250` files, RSS `20,116` KiB |
| 14 | `parallel_compile_16_files_j1_vs_j4` | PASS | 227.55 (`-j1`: 453.19) | 3 | ~2.0× parallel speedup; 1-file incremental `122.42` ms |
| 15 | `large_elf_analysis_vs_binutils` | PASS | 110.67 | 1 | `11,179,216` B ELF, `33` sections; `readelf -h -S`: `14.35` ms, `size`: `1.55` ms |
| 16 | `tui_pty_startup_and_clean_exit` | PASS | 2,015.51 (first frame 2,014.93) | 1 | `1,967` B rendered, `Ctrl-Q` exit `0`, terminal restored |
| 17 | `stability_stress_50_runs` | PASS | 111.44 | 1 | `50/50` exit `0`, `leftover_tmp_files: 0` |
| 18 | `multi_arch_arm_rv32_validated` | PASS | 453.40 | 4 | `c-cortex-m` (`stm32f407vg`) + `c-riscv` (`qemu-virt-rv32`), both `valid: true` |

## Competitor Probe (`PATH`)

- `code` (VS Code): **`not_installed_on_host`**
- `pio` (PlatformIO Core CLI): **`not_installed_on_host`**
- `stm32cubeide`: **`not_installed_on_host`**
- `clion`: `/usr/bin/clion` (installed on host; headless GUI/JVM timing not automated in this session)

No competitor timing or RAM figures are fabricated.
