# 📜 Changelog

All notable changes to **Kotlin3 (`k3`)** are documented here.

---

## ⚡ [0.8.0] — Pure Zig (`0.17.1`) + Kotlin Zero-Dependency Release

### 🏗️ Architecture & Language Consolidation
- **Selected Zig as the sole native implementation**: Standardized the entire `k3` compiler, CLI, and package manager on [`zigk3/`](zigk3) built with **Zig `0.17.1`** (`-Doptimize=fast`, `-fomit-frame-pointer`, stripped static binary) paired with the Kotlin runtime in [`runtime/`](runtime).
- **Removed legacy Rust workspace**: Deleted `crates/`, `Cargo.toml`, `Cargo.lock`, and `target/`, removing all Cargo/crate dependencies so `zigk3/` builds cleanly with **0 external third-party packages**.
- **Pointer-linked K2 FIR scope architecture**: Replaced deep-cloned scope symbol maps with borrowed `?*const Scope` parent pointers in [`zigk3/src/fir/symbols.zig`](zigk3/src/fir/symbols.zig), keeping multi-hundred-function type checking at single-digit millisecond latency.
- **Updated automation & documentation**: Updated [`scripts/run.sh`](scripts/run.sh), [`scripts/build_dist.sh`](scripts/build_dist.sh), [`scripts/benchmark_compare.py`](scripts/benchmark_compare.py), [`scripts/benchmark_runner.py`](scripts/benchmark_runner.py), [`installer/windows/k3.wxs`](installer/windows/k3.wxs), and all Markdown documentation for the Zig + Kotlin stack.

### ✅ Verified Results
- 🧪 `cd zigk3 && zig build test --summary all`: **14/14 steps succeeded; 32/32 unit tests passed** (zero leaks via `std.testing.allocator`).
- 🧰 `cd runtime && ../zigk3/zig-out/bin/k3 test`: **5 passed, 0 failed (`65.00 ms`)**.
- 📦 [`examples/06_k3_project_and_runtime`](examples/06_k3_project_and_runtime): `k3 check --strict` ✅, `k3 run --no-cache` (`52.97 ms`) ✅, `k3 test` (`1 passed, 0 failed`, `55.22 ms`) ✅, `k3 build --fat` (`5,764,945 B` / `5.50 MiB` uber-JAR verified under `java -Xverify:all`) ✅.
- 📊 `python3 scripts/benchmark_compare.py` & `./scripts/run.sh`: All Examples `01`–`05` compile in **`1.05–1.57 ms`** (**`3,623x–5,357x` faster** than cold `kotlinc 2.4.21`) and `compute_benchmark.kt` compiles in **`1.68 ms`** (**`4,197x` faster**) with identical JVM checksums.

---

## 📦 [0.7.0] — Zero-Gradle `uv`/`bun` CLI, Package Manager & Runtime Baseline

### ✨ Added (`pkg`, `cli`, `runtime/`)
- **`k3.toml` manifest & `k3.lock` SHA-256 lockfile** with zero-dependency POM / `<parent>` / `${property}` / `<dependencyManagement>` / exclusion Maven resolution and `~/.k3/cache/maven` + `~/.m2/repository` caching.
- **SHA-256 content-addressed JAR cache & fat-JAR packager** (`META-INF/services` merge + signature stripping).
- **Instant toolchain detector & installer** reading JDK `release` and Kotlin `build.txt` directly (verified against OpenJDK `25.0.5.1+2-LTS` and Kotlin `2.4.21`).
- **Kotlin runtime & test framework** in [`runtime/`](runtime/src/main/kotlin/k3): `K3Env`, `K3Time`, `K3Fs`, `K3Process`, `K3Http`, `K3Async` (virtual threads), `K3Json`, and `k3.test`.
- **Full `uv`/`bun`-style CLI**: `init`, `add`, `remove`, `sync`, `run`, `build`, `test`, `check`, `ir`, `parse`, `lex`, `toolchain`, `cache`, `info`.

### 🔧 Compiler & JVM Fixes
- Full support for triple-quoted strings, nested `${...}` template expressions, `when` `is`/`!is` smart casts, real `interface` (`0x0601`) bytecode, `data class` `toString()`, default argument stubs, synthetic lambda `Function` classes, `.map`/`.filter` collection loops, `ArrayList` / `ByteArray` init, and JVM exception-table handlers (`toIntOrNull` / `toLongOrNull`).
