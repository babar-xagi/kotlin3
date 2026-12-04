# ⚡ Kotlin3 (`k3`) — Zero-Gradle Zig Compiler, CLI & Runtime for Kotlin

[![Zig 0.17.1](https://img.shields.io/badge/Zig-0.17.1-f7a41d?logo=zig)](#workspace-architecture)
[![Kotlin 2.4.21](https://img.shields.io/badge/Kotlin-2.4.21-7f52ff?logo=kotlin)](#verification--benchmarks)
[![Zero Dependencies](https://img.shields.io/badge/Dependencies-0-10b981)](#workspace-architecture)
[![Java -Xverify:all](https://img.shields.io/badge/JVM-OpenJDK%2025%20LTS-007396)](#verification--benchmarks)

A fast, **zero-Gradle, zero-Maven** Kotlin CLI, package manager, compiler frontend/bytecode engine, and runtime written in **pure Zig (`0.17.1`) and Kotlin** (inspired by `uv` and `bun`).

`k3` eliminates Gradle/Maven daemon bloat and multi-file build scripts with a single **1.06 MiB** statically linked native binary (`-Ofast`, zero external dependencies), declarative `k3.toml` + `k3.lock` dependency management, content-addressed JAR caching, a sub-2 ms Zig direct-to-JVM bytecode path, seamless `kotlinc 2.4.21` orchestration, and a batteries-included Kotlin runtime (`k3.runtime` & `k3.test`).

---

## 🚀 Why Kotlin3 (`k3`)?

- **🧹 Zero Gradle / Zero Maven**: Replace `build.gradle.kts`, `settings.gradle.kts`, `gradle-wrapper.properties`, and XML `pom.xml` files with a clean 10-line `k3.toml` and deterministic SHA-256 `k3.lock`.
- **⚡ Single-Binary Workflow (`uv` / `bun` Style)**:
  - `k3 init`, `k3 add <group:artifact[:version]>`, `k3 remove`, `k3 sync`
  - `k3 run` (cached builds, `--fast` or `--kotlinc`, named `[scripts]`)
  - `k3 build` (thin JARs or self-contained `--fat` uber-JARs with merged `META-INF/services`)
  - `k3 test` (discovers `tests/**/*.kt` and runs `k3.test`)
  - `k3 check` (fast Zig K2-style FIR semantic checker, or `--strict` for `kotlinc`)
  - `k3 toolchain` / `k3 cache` / `k3 info`
- **🔀 Dual Compilation Engine**:
  - **⚡ Direct Zig-to-JVM Compiler (`--fast` / auto fast-path)**: `syntax -> fir -> jvm` compiles supported standalone Kotlin files in **1.05–1.68 ms** (`~3,623x–5,357x` faster than cold `kotlinc`) into `java -Xverify:all`-verified Java 11 classfiles.
  - **🏛️ Full Kotlin `2.4.21` Engine (`--kotlinc` / auto project mode)**: Automatically delegates multi-file projects, full Kotlin stdlib/generics/coroutines, `k3-runtime`, and Maven Central dependencies to `kotlinc` with SHA-256 content-addressed caching under `~/.k3/cache`.
- **📦 Zero-Dependency Implementation**: [`zigk3/`](zigk3) compiles with **0 third-party packages** (pure Zig `0.17.1` stdlib: `StaticStringMap`, `Sha256`, `Crc32`, `std.Io`, `std.process`) into a `1,111,272`-byte static ELF binary.
- **🧰 Batteries-Included Kotlin Runtime ([`runtime/`](runtime))**:
  - `k3.runtime`: `K3Env`, `K3Time`, `K3Fs`, `K3Process`, `K3Http`, `K3Async` (Java virtual threads), `K3Json`
  - `k3.test`: `runTests`, `test`, `expectEquals`, `expectTrue`, `expectThrows`

---

## 🛠️ Quick Start

### 1. Build & Install `k3`

Prerequisites: **Zig `0.17.1`**, OpenJDK (Temurin 25 LTS tested), Kotlin `2.4.21` (or auto-install JDK/Kotlin via `k3 toolchain install`), and `curl`.

```bash
# 🔨 Build static stripped Zig binary (-Doptimize=fast is default)
cd zigk3
zig build

# 📥 Install k3 onto PATH (optional)
mkdir -p ~/.local/bin
cp zig-out/bin/k3 ~/.local/bin/k3
cd ..

# 🔍 Inspect or install JDK & Kotlin toolchains into ~/.k3/toolchains
k3 toolchain status
k3 toolchain install
```

### 2. Run a Single Kotlin File Instantly ⚡

```bash
k3 run examples/01_hello_world/main.kt
k3 build --fast examples/02_control_flow/main.kt -o /tmp/control_flow.jar
java -Xverify:all -jar /tmp/control_flow.jar
```

### 3. Create & Run a Zero-Gradle Project 📦

```bash
k3 init my-app
cd my-app
k3 check
k3 run
k3 test

# 🔗 Add a Maven Central dependency (locks SHA-256 into k3.lock)
k3 add org.json:json

# 📦 Build a standalone runnable uber-JAR
k3 build --fat -o dist/my-app.jar
java -Xverify:all -jar dist/my-app.jar
```

Example [`examples/06_k3_project_and_runtime/k3.toml`](examples/06_k3_project_and_runtime/k3.toml):

```toml
[package]
name = "k3-demo"
version = "0.7.0"
kotlin = "2.4.21"
entry = "src/Main.kt"

[dependencies]

[scripts]
demo = "src/Main.kt"
```

---

## 🏗️ Workspace Architecture

`kotlin3` is organized cleanly in **Zig (`0.17.1`)** and **Kotlin**:

| Component | Language | Purpose |
| :--- | :--- | :--- |
| [`zigk3/src/syntax`](zigk3/src/syntax) | Zig | Zero-dependency lexer (`StaticStringMap`), nested `${...}` template scanner, and Pratt/recursive-descent parser |
| [`zigk3/src/fir`](zigk3/src/fir) | Zig | K2-style Frontend IR resolver, Cone subtyping, pointer-linked `Scope`, smart-cast DFA, suspend/return/abstract checkers |
| [`zigk3/src/ir`](zigk3/src/ir) | Zig | Universal Backend IR (`Fir2Ir`) and lowering passes (inlining, default-arg stubs, coroutine CPS, value classes) |
| [`zigk3/src/jvm`](zigk3/src/jvm) | Zig | Direct JVM `.class` bytecode (v55 / Java 11), `ConstantPool`, lookup-table CRC32 JAR builder |
| [`zigk3/src/pkg`](zigk3/src/pkg) | Zig | `k3.toml`, `k3.lock`, Maven Central POM/metadata resolver, SHA-256 verifier, fat-JAR packager, toolchain/cache manager |
| [`zigk3/src/main.zig`](zigk3/src/main.zig) / [`runner.zig`](zigk3/src/runner.zig) | Zig | Unified `k3` CLI orchestrating `--fast`, `--kotlinc`, caching, `test`, and dependency workflows |
| [`runtime/`](runtime) | Kotlin | `k3.runtime` and `k3.test` standard utilities compiled and cached into `k3-runtime.jar` |

---

## ✅ Verification & Benchmarks

Verified on Linux x86_64 with **Zig `0.17.1` (`.fast`)**, **OpenJDK `25.0.5.1+2-LTS` (Temurin)**, and **Kotlin `2.4.21`**:

- 🧪 **Zig unit tests** (`cd zigk3 && zig build test --summary all`): **14/14 steps succeeded; 32/32 tests passed** (zero leaks under `std.testing.allocator`).
- 🧪 **Kotlin runtime tests** (`cd runtime && ../zigk3/zig-out/bin/k3 test`): **5 passed, 0 failed (`65.00 ms`)**.
- 📦 **Project workflow** ([`examples/06_k3_project_and_runtime`](examples/06_k3_project_and_runtime)): `k3 check --strict` passed, `k3 run --no-cache` (`52.97 ms`), `k3 test` (`1 passed, 0 failed`, `55.22 ms`), and `k3 build --fat` (`5,764,945 B` / `5.50 MiB` uber-JAR verified with `java -Xverify:all`).
- ⚡ **Examples `01`–`05` parity (`scripts/benchmark_compare.py`)**: All 5 examples pass `java -Xverify:all` with identical stdout to `kotlinc 2.4.21`, compiling in **1.05–1.57 ms** via `k3 --fast` vs **5,219–5,683 ms** via cold `kotlinc -include-runtime` (**`3,623x–5,357x` speedup**).
- 📊 **Compute benchmark (`benches/compute_benchmark.kt`)**: Median compile **1.68 ms** (`k3 --fast`, `7.4 KB` pure-JDK JAR) vs **7,051.0 ms** (`kotlinc 2.4.21`, `5,555.0 KB` runtime-bundled JAR — **`4,197x` faster**); median JVM runtime **332.15 ms** (`k3 --fast`) vs **393.17 ms** (`kotlinc 2.4.21`) with identical kernel checksums across ALU, memory, sieve, matrix, and fractal workloads.
- 🪶 **Binary footprint**: **`1,111,272 B` (`1.06 MiB`)** statically linked stripped ELF executable with 0 shared-library dependencies (`.text` `1,090,717 B`, `.data` `19,072 B`).

---

## 📚 Documentation

- 📘 [User Guide](docs/user_guide.md)
- 🏗️ [Architecture Overview](docs/architecture.md)
- 🛠️ [CLI & Toolchain Reference](docs/toolchain.md)
- 🎯 [Compatibility Matrix](docs/compatibility.md)
- 🚨 [Error Codes Reference](docs/errors.md)
- 📊 [Benchmarks (`benchmark.md`)](benchmark.md) · [Compiler Comparison (`COMPARISON.md`)](COMPARISON.md) · [Zig Implementation Guide (`zigk3/README.md`)](zigk3/README.md)
- 🤝 [Contributing](docs/contributing.md) · [Changelog](CHANGELOG.md) · [Roadmap](ROADMAP.md)
