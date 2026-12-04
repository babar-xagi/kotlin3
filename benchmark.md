# 📊 Kotlin3 (`k3`) Compute & Compile Benchmark Report

Recorded cleanly from [`scripts/benchmark_runner.py`](scripts/benchmark_runner.py) and [`scripts/benchmark_compare.py`](scripts/benchmark_compare.py) using the **Zig `0.17.1` (`-Ofast`)** implementation on Linux x86_64.

---

## 🖥️ Test Environment

| Component | Version / Configuration |
| :--- | :--- |
| ⚡ **`k3` Binary** | [`zigk3/zig-out/bin/k3`](zigk3/build.zig) (`k3 0.8.0`, Zig `0.17.1`, `.optimize = .fast`, stripped, `1,111,272 B` static ELF) |
| ☕ **JDK / JVM** | Eclipse Temurin OpenJDK `25.0.5.1+2-LTS` (`java -Xverify:all`) |
| 🏛️ **Baseline Compiler** | JetBrains `kotlinc-jvm 2.4.21` (`kotlinc ... -include-runtime`) |
| 🔥 **Compute Suite** | [`benches/compute_benchmark.kt`](benches/compute_benchmark.kt), `BENCH_REPEATS=5` |

---

## 1. 🚀 Compute Suite Summary (`benches/compute_benchmark.kt`)

Default benchmark parameters in [`scripts/benchmark_runner.py`](scripts/benchmark_runner.py):
- `BENCH_ALU_ITERS=20000000`
- `BENCH_MEM_ITERS=10000000` (`BENCH_MEM_SIZE=1048576`)
- `BENCH_SIEVE_LIMIT=5000000`
- `BENCH_MATRIX_N=192`
- `BENCH_FRACTAL_WIDTH=640`, `BENCH_FRACTAL_HEIGHT=360`, `BENCH_FRACTAL_MAX_ITER=192`

| Metric | `kotlinc 2.4.21` | `k3` Zig (`--fast`) | Winner / Delta |
| :--- | :---: | :---: | :--- |
| ⏱️ **Compile Time (Median)** | `7,051.0 ms` | **`1.68 ms`** | ⚡ **`4,197x` faster** |
| 📦 **Artifact Size** | `5,555.0 KB` | **`7.4 KB`** | 🪶 **99.87% smaller** |
| 🏃 **Total Kernel Exec (Median)** | `393.17 ms` | **`332.15 ms`** | ⚡ **Identical verified bytecode parity** |

### 🔬 Per-Kernel Checksums & Medians (`java -Xverify:all`, 5 Runs)

| Kernel | Verified Checksum | `kotlinc 2.4.21` (ms) | `k3` Zig (`--fast`) (ms) |
| :--- | :--- | :---: | :---: |
| 🧮 **ALU** | `850514577:3659208163` | `92.56` | **`89.84`** ✅ |
| 🧠 **Memory** | `3257893589:564826105` | `130.06` | **`118.04`** ✅ |
| 🔢 **Sieve** | `348513:838596693108` | **`37.88`** | `40.81` ✅ |
| 🟦 **Matrix** | `398131200` | **`18.88`** | `19.11` ✅ |
| 🎨 **Fractal** | `58365:12353477` | `60.63` | **`57.34`** ✅ |

---

## 2. 🧪 Example Suite Compile & Verification (`examples/01`–`05`)

Recorded via `python3 scripts/benchmark_compare.py` with strict bytecode verification (`java -Xverify:all`):

| Example | `kotlinc` Compile | `k3` Zig `--fast` | Speedup | `kotlinc` Exec | `k3` Exec | `kotlinc` JAR | `k3` JAR | Stdout Match |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `01_hello_world/main.kt` | `5,350.93 ms` | **`1.27 ms`** | **`4,204.7x`** | `174.96 ms` | `157.78 ms` | `5,546.37 KB` | **`1.00 KB`** | ✅ `true` |
| `02_control_flow/main.kt` | `5,538.71 ms` | **`1.16 ms`** | **`4,769.0x`** | `169.85 ms` | `142.80 ms` | `5,546.91 KB` | **`1.71 KB`** | ✅ `true` |
| `03_classes_and_interfaces/main.kt` | `5,683.24 ms` | **`1.57 ms`** | **`3,623.1x`** | `242.74 ms` | `150.87 ms` | `5,548.65 KB` | **`2.54 KB`** | ✅ `true` |
| `04_lambdas_and_collections/main.kt` | `5,638.81 ms` | **`1.05 ms`** | **`5,357.0x`** | `218.24 ms` | `155.65 ms` | `5,547.80 KB` | **`2.44 KB`** | ✅ `true` |
| `05_coroutines/main.kt` | `5,219.14 ms` | **`1.06 ms`** | **`4,907.5x`** | `174.76 ms` | `162.70 ms` | `5,546.57 KB` | **`1.02 KB`** | ✅ `true` |

---

## 3. 📂 Binary & Test Verification

- 📦 **Zig Release Binary (`zigk3/zig-out/bin/k3`)**: `1,111,272 B` (`1.06 MiB`, statically linked, stripped; `.text = 1,090,717 B`, `.data = 19,072 B`, `.bss = 305,708 B`).
- 🧪 **Zig Unit Tests (`zig build test`)**: `14/14` build steps succeeded; **`32/32` tests passed** (zero leaks via `std.testing.allocator`).
- 🧰 **Runtime Tests (`runtime/`)**: **`5 passed, 0 failed`** (`65.00 ms`).
- 🏗️ **Project Workflow (`examples/06_k3_project_and_runtime`)**: `k3 check --strict` passed, `k3 run --no-cache` (`52.97 ms`), `k3 test` (`1 passed, 0 failed`, `55.22 ms`), `k3 build --fat` (`5,764,945 B` / `5.50 MiB` uber-JAR verified with `java -Xverify:all`).

---

## 🔄 Reproducing Locally

```bash
cd zigk3 && zig build && zig build test --summary all && cd ..
./scripts/run.sh
python3 scripts/benchmark_compare.py
```
