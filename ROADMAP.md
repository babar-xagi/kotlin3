# 🗺️ Kotlin3 (`k3`) Project Roadmap

Kotlin3 is standardized on a **pure Zig (`0.17.1`) + Kotlin (`2.4.21`)** architecture: delivering a `uv`/`bun`-style unified Kotlin CLI, dependency manager, cache, fast direct-to-JVM subset compiler, and Kotlin runtime in a single **1.06 MiB zero-dependency static binary** with zero Gradle or Maven.

---

## ✅ Completed Milestones

- [x] **⚡ Zero-Dep Lexer & Pratt Parser ([`zigk3/src/syntax`](zigk3/src/syntax))**: `StaticStringMap` tokenizer (string interpolation, triple-quoted strings, Kotlin operators) and Pratt/recursive-descent parser covering packages, imports, classes, data classes, interfaces, `when`, loops, lambdas, infix calls, and `as`/`is` casts.
- [x] **🧠 K2-Style Semantic Frontend ([`zigk3/src/fir`](zigk3/src/fir))**: Multi-file project symbol indexing, pointer-linked `Scope` lookup (`?*const Scope`), subtyping (`MutableList` <: `List` <: `Iterable`), dataflow smart casts (`is`/`!is`), duplicate/arity/return/suspend/abstract-member diagnostics, and built-in recognition for `k3.runtime` & `k3.test`.
- [x] **🔄 Universal IR & Lowerings ([`zigk3/src/ir`](zigk3/src/ir))**: `Fir2Ir` lowering with expression/single-return function inlining, default-argument stub generation, value-class lowering, and coroutine CPS continuation metadata.
- [x] **☕ Direct JVM Bytecode Backend ([`zigk3/src/jvm`](zigk3/src/jvm))**: Classfile v55 (Java 11) writer, lookup-table CRC32 runnable JAR builder, `data class` synthesis, real `interface` bytecode & `invokeinterface`, `when` type/range dispatch, `ArrayList` collections, synthetic `MainKt$lambda$N` classes, and exception-table handlers (`toIntOrNull`).
- [x] **📦 Zero-Gradle Package & Cache Manager ([`zigk3/src/pkg`](zigk3/src/pkg))**:
  - `k3.toml` manifest & `k3.lock` SHA-256 lockfile parser/serializer
  - Zero-dep POM / parent-POM / `${property}` / `<dependencyManagement>` & `maven-metadata.xml` resolver for Maven Central & custom repositories
  - Content-addressed build cache (`~/.k3/cache/builds`) and fat-JAR builder (`k3 build --fat`)
  - JDK + Kotlin toolchain discovery (`release` / `build.txt` inspection + `k3 toolchain install`)
- [x] **🧰 Kotlin Runtime & Test Framework ([`runtime/`](runtime))**: `K3Env`, `K3Time`, `K3Fs`, `K3Process`, `K3Http`, virtual-thread `K3Async`, `K3Json`, and `k3.test`, compiled and cached cleanly as `k3-runtime.jar`.
- [x] **🪶 Pure Zig Rewrite & Consolidation**: Reimplemented the full toolchain in Zig `0.17.1` (`.fast`, stripped static binary) and removed the Rust/Cargo workspace cleanly.

---

## 🎯 Near-Term Roadmap (v0.9.x)

- [ ] **🔥 Compiler Daemon / Incremental `kotlinc` Worker**: Keep a warm Kotlin compiler daemon alive across `k3 run --kotlinc` / multi-file project builds to eliminate cold `kotlinc` JVM startup latency (`~5.2–7.1 s`) when delegating full projects to `kotlinc`.
- [ ] **🛡️ Optional PIE / Safe-Mode Distribution Profiles**: Provide official `-Doptimize=safe` hardened builds alongside `-Doptimize=fast` and investigate native Zig TLS/HTTP clients to reduce `curl` subprocess overhead.
- [ ] **🧬 Generics, Try/Catch & Native Map/Set in `--fast`**: Expand `fir` and `jvm/codegen.zig` to compile user generics, `mapOf`/`setOf`, `try/catch/finally`, and `when` exhaustiveness natively without falling back to `kotlinc`.
- [ ] **📥 Parallel Maven Downloads, Classifiers & BOMs**: Support `<classifier>`, `<relocation>`, BOM imports (`<scope>import</scope>`), and concurrent JAR/POM fetching in `zigk3/src/pkg/maven.zig`.
- [ ] **📝 Script Files (`*.main.kts`) & Inline Dependencies**: Support `// @file:DependsOn("group:artifact:version")` in standalone scripts so `k3 run script.kt` resolves dependencies on the fly.

---

## 🌟 Long-Term Goals (v1.0+)

- [ ] **🧩 IDE Language Server (`k3 lsp`)**: Expose `zigk3/src/syntax` and `zigk3/src/fir` sub-millisecond diagnostics, hover types, and `k3.toml` indexing over JSON-RPC LSP.
- [ ] **🗂️ Multi-Module Workspaces**: Add `[workspace]` support in `k3.toml` for multi-package Kotlin monorepos without Gradle subprojects.
- [ ] **📦 `jlink` / `jpackage` App Bundling**: Add `k3 bundle` to emit minimal self-contained custom JRE app distributions.
