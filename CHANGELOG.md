# 📜 Changelog

All notable changes to **Kotlin3 (`k3`)** are documented here.

---

## 🚀 [0.9.0] — `rustk3` Official Kotlin 2.5 Compiler Overhaul & Visual Benchmark Suite

### 🔥 Major Compiler Upgrades (`rustk3/`)
- **5.24× Jump on Official `JetBrains/kotlin` `codegen/box/` Suite (6,208 Eligible Single-File JVM Tests)**:
  - Strict `--fast` mode (zero `kotlinc` fallback, OpenJDK 27 `-Xverify:all`): **`483 → 2,532 / 6,208` (`7.78% → 40.79%`)** passing natively.
  - Pure-core Kotlin subset: **`195 → 1,297 / 2,621` (`7.44% → 49.48%`, `6.65×` gain)**; **138 / 153** official feature categories now pass (`+48` categories).
  - Lex & Parse rate surged **`47.42% → 98.26%`** (`6,100 / 6,208`), official `psi/` valid syntax surged **`43.70% → 86.96%`** (`400 / 460`).
  - **100% elimination of compiler crashes (`build_fail`: `5 → 0`)** and **80.4% reduction in JVM `VerifyError`s (`1,344 → 263`)**.
- **Lexer, Parser & Precedence Fixes (`k3_syntax`)**: Fixed official Kotlin operator precedence (`infix_bp`), fixed postfix `++`/`--` ASI newline handling, added full Kotlin 2.5 grammar (annotations, `enum`, `companion`, `init`, secondary constructors, custom `get()`/`set()`, `by`, `::` callable/constructor refs, `fun interface`, `context(...)`, labeled loops, multi-dollar `$$"..."`, `""""` raw strings, Unicode identifiers).
- **JVM Bytecode Engine (`k3_jvm`)**: Added `CodeBuilder` terminator/branch-target tracking, local-aware `MethodGen::guess_expr_type`, full inheritance/`super(...)`, transitive interface defaults, synthetic JVM bridge methods, SAM `fun interface` lambda conversion & `this` capture, `K3IntRange` (`..`/`..<`/`until`/`downTo`/`step`/`reversed`), all 9 primitive arrays, safe reference arithmetic/operators, non-null casts, and compile-time `trimIndent()`/`trimMargin()`.
- **Note**: `zigk3/` was kept untouched in this release per project roadmap focus on `rustk3`.

### 📊 Reports & Benchmarks Added
- [`summary_official.md`](summary_official.md): Complete architectural breakdown of the official `JetBrains/kotlin` monorepo.
- [`summary.md`](summary.md): Baseline official compiler test results for `zigk3` and `rustk3`.
- [`fix_summary.md`](fix_summary.md): Complete before-vs-after & head-to-head report comparing fixed `rustk3` against official `kotlinc 2.5.0` (`5,674 / 6,208`, `849.51 ms` warm median vs `rustk3`'s **`11.28 ms`** cold median — **`75×` faster** than warm `kotlinc`, **`~2,000×` faster** on cold CLI examples).
- [`benchmark_report.html`](benchmark_report.html): Self-contained interactive offline HTML/CSS/SVG visual benchmark dashboard (5 tabs, dark/light theme toggle, latency histograms & percentiles, failure anatomy, and all 153 official categories).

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
