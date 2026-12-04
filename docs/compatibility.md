# 🎯 Kotlin3 Compatibility Matrix

Kotlin3 (`k3 0.8.0`) combines a **fast Zig direct-to-JVM subset compiler** (`--fast`) with **official JetBrains `kotlinc` (`2.4.21`) orchestration** (`--kotlinc` / project mode).

---

## 🔀 Execution Routing Overview

| Workload | Auto Mode Behavior | `--fast` Flag | `--kotlinc` Flag |
| :--- | :--- | :--- | :--- |
| 📄 Standalone `.kt` file without external `import`s (`examples/01`–`05`, `benches/compute_benchmark.kt`) | Uses Zig `jvm/codegen.zig` fast path (`~1.05–1.68 ms`) | Forces direct Zig JVM emitter | Forces `kotlinc` + `k3-runtime` |
| 🧩 Files with `import`s, `suspend` bodies using coroutine stdlib, generics, or multi-file `k3.toml` projects | Uses `kotlinc 2.4.21` + content cache | Attempts Zig JVM subset compilation | Forces `kotlinc` + `k3-runtime` |
| 📦 Projects with Maven dependencies (`k3.toml`) or `--fat` builds | Uses `kotlinc` + locked JARs + `k3-runtime` | Single-file zero-dep non-fat JARs only | Uses `kotlinc` + `jar cfm` fat JAR |

---

## 🧩 Language & Frontend Support (`zigk3/src/{syntax,fir,jvm}`)

| Feature | `syntax` / `fir` | `--fast` (`jvm`) | Project / `--kotlinc` (`2.4.21`) |
| :--- | :---: | :---: | :---: |
| ⚡ **Top-level functions, default args, recursion** | ✅ Supported | ✅ Supported (`-Xverify:all` clean) | ✅ Full Kotlin 2.4 |
| 🔢 **`val`/`var`, primitives (`Int`, `Long`, `Float`, `Double`, `Boolean`, `String`)** | ✅ Supported | ✅ Supported | ✅ Full support |
| 🔀 **Control flow (`if`/`else`, `when`, ranges `1..5`, `until`, `downTo`, `step`, `while`)** | ✅ Supported | ✅ Supported (`is`/`!is` smart casts) | ✅ Full support |
| 🏛️ **Classes, `data class`, constructors, `interface` & `override`** | ✅ Supported | ✅ Supported (`0x0601` interfaces + `toString`) | ✅ Full support |
| 🐑 **Lambdas, `listOf`, `mutableListOf`, `.map`, `.filter`, `.forEach`** | ✅ Supported | ✅ Supported (`ArrayList` + synthetic `Function`) | ✅ Full support |
| 🔌 **Extension functions** | ✅ Supported | ✅ Supported for known receivers/types | ✅ Full support |
| 🛡️ **Null-safety (`?`, `?:`, `?.`, `toIntOrNull`, `toLongOrNull`)** | ✅ Supported | ✅ Supported (boxed nulls & exception tables) | ✅ Full support |
| 🔤 **String interpolation (`$x`, `${expr}`, `"""raw"""`)** | ✅ Supported | ✅ Supported | ✅ Full support |
| 🧬 **User generics (`class Box<T>`), `try`/`catch`, `sealed`, `enum`, `object`** | 🟡 Partial | 🔁 Routes via Auto mode to `kotlinc` | ✅ Full Kotlin 2.4 |
| 🚀 **Full `kotlinx.coroutines` & reflection** | ✅ `suspend` FIR check | 🔁 Routes via Auto mode to `kotlinc` | ✅ Full Kotlin 2.4 + Maven deps |

---

## 💻 Platform, JVM & Package Manager Support (`zigk3/src/pkg`)

| Component | Status | Notes |
| :--- | :---: | :--- |
| 🖥️ **Host OS (CLI)** | ✅ Verified on Linux x86_64 | Statically linked Zig ELF binary (`0` shared-lib deps); Windows cross-compile supported via `zig build -Dtarget=x86_64-windows-gnu` ([`installer/windows/`](../installer/windows)) |
| ☕ **JDK Target** | ✅ OpenJDK `25.0.5.1+2-LTS` (Temurin) | Emits Classfile v55 (Java 11+) passing `java -Xverify:all` |
| 🏛️ **Kotlin Version** | ✅ Kotlin `2.4.21` | `k3 toolchain install` fetches latest Adoptium JDK + JetBrains Kotlin release |
| 📦 **Maven Repositories** | ✅ Maven Central (`repo1.maven.org`) & `file://` | Supports `maven-metadata.xml`, `<parent>` POMs, `${properties}`, `<dependencyManagement>`, exclusions, SHA-256 `k3.lock` |
| 🔧 **Maven Edge Features** | 🟡 Partial | Gradle `.module` metadata, BOM `import` scope, and custom `<classifier>` artifacts are planned for v0.9.x |
