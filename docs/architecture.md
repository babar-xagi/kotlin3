# 🏗️ Kotlin3 Architecture Overview

Kotlin3 (`k3 0.8.0`) replaces Gradle and Maven with a fast, zero-dependency **Zig (`0.17.1`)** orchestrator, semantic frontend, and direct-to-JVM bytecode compiler paired with an embedded **Kotlin** runtime ([`runtime/`](../runtime)).

---

## ⚡ High-Level Design (`uv` / `bun` Model)

```text
User CLI (`k3` compiled from zigk3/ with Zig 0.17.1 -Ofast)
  │
  ├── 📦 Package & Project Layer (`zigk3/src/pkg`)
  │     ├── k3.toml & k3.lock parser/serializer
  │     ├── Maven Central / custom POM & metadata resolver + pure-Zig SHA-256 verifier
  │     ├── Toolchain discovery (`~/.k3/toolchains`, `~/.local/opt`, `JAVA_HOME`, `KOTLIN_HOME`, `PATH`)
  │     ├── Embedded Kotlin runtime compiler & cache (`k3-runtime.jar`)
  │     └── Content-addressed JAR build cache (`~/.k3/cache/builds`) + Fat-JAR builder
  │
  ├── ⚡ Native Zig Compiler Pipeline (`syntax -> fir -> ir -> jvm`)
  │     ├── Hand-written Lexer (`StaticStringMap`) & Pratt AST Parser (`KtFile`)
  │     ├── Multi-file Semantic Checker (`fir`: pointer-linked `Scope`, smart-cast DFA, checkers)
  │     ├── Universal IR & Lowerings (`ir`: `Fir2Ir`, inlining, default_args, coroutines, value classes)
  │     └── Direct JVM Classfile v55 (Java 11) & CRC32 JAR emitter (~1.05–1.68 ms)
  │
  └── 🏛️ Official Kotlin Integration (`kotlinc 2.4.21`) + Runtime (`runtime/`)
        ├── Automatic fallback for multi-file projects, Maven dependencies, imports, generics & coroutines
        └── `k3.runtime` (Env, Time, Fs, Process, Http, Virtual-Thread Async, Json) & `k3.test`
```

---

## 🧩 Module Breakdown

### 1. 📝 [`zigk3/src/syntax`](../zigk3/src/syntax) (Zig)
- Implements a zero-dependency tokenizer ([`lexer.zig`](../zigk3/src/syntax/lexer.zig), [`token.zig`](../zigk3/src/syntax/token.zig)) using `std.StaticStringMap` for O(1) keyword dispatch, nested `${...}` string templates, triple-quoted strings (`"""..."""`), Kotlin operators (`?.`, `?:`, `!!`, `..`, `..<`, `as?`, `!in`, `!is`), and hex/binary/underscore literals.
- [`parser.zig`](../zigk3/src/syntax/parser.zig) constructs a typed Kotlin AST ([`ast.zig`](../zigk3/src/syntax/ast.zig)) covering packages, imports, classes/interfaces/data classes, primary constructors, extension receivers, `when`, loops, lambdas `{ x -> ... }`, infix `to`/`zip`/`until`/`downTo`/`step`, statement annotations, and `is`/`as` type expressions.

### 2. 🧠 [`zigk3/src/fir`](../zigk3/src/fir) (Zig)
- Resolves single-file (`analyze`) or multi-file project (`analyzeFiles`) ASTs across top-level indexing, body resolution, and post-resolution checkers ([`resolution.zig`](../zigk3/src/fir/resolution.zig)).
- Uses zero-copy pointer-linked scopes (`parent: ?*const Scope` in [`symbols.zig`](../zigk3/src/fir/symbols.zig)), keeping multi-hundred-function type checking to a few milliseconds with zero hash-map parent cloning.
- Tracks collection subtyping (`MutableList` <: `List` <: `Collection` <: `Iterable`, `Set`, `Map`), DFA smart casts ([`dfa.zig`](../zigk3/src/fir/dfa.zig)), duplicate declarations, call argument counts, function return types, `suspend` call context, unimplemented interface methods, and `k3.runtime` / `k3.test` symbols.

### 3. 🔄 [`zigk3/src/ir`](../zigk3/src/ir) (Zig)
- Translates validated AST declarations into Universal Backend IR ([`ir.zig`](../zigk3/src/ir/ir.zig), [`ir_types.zig`](../zigk3/src/ir/ir_types.zig), [`fir2ir.zig`](../zigk3/src/ir/fir2ir.zig)).
- Runs structured lowering passes ([`lowerings.zig`](../zigk3/src/ir/lowerings.zig)):
  - **Inlining (`FunctionInliningLowering`)**: call-site substitution for single-expression/single-return functions.
  - **Default Arguments (`DefaultArgumentStubLowering`)**: `$default` bitmask stub synthesis.
  - **Coroutines (`AddContinuationLowering`)**: `suspend` continuation parameter/state metadata lowering.
  - **Value Classes (`ValueClassLowering`)**: wrapper lowering markers.

### 4. ☕ [`zigk3/src/jvm`](../zigk3/src/jvm) (Zig)
- Directly emits JVM `.class` bytecode ([`classfile.zig`](../zigk3/src/jvm/classfile.zig), [`bytecode.zig`](../zigk3/src/jvm/bytecode.zig), v55 / Java 11) and packages compressed runnable `.jar` archives ([`jar.zig`](../zigk3/src/jvm/jar.zig) using lookup-table `std.hash.Crc32`) with zero external build tools.
- [`codegen.zig`](../zigk3/src/jvm/codegen.zig) generates real JVM interfaces (`0x0601`), concrete classes, `data class` `toString()`, synthetic `MainKt$lambda$N` classes implementing `java/util/function/Function`, inline `.map`/`.filter` loops, `ByteArray` init loops, `ArrayList` / `Iterable.iterator()` loops, `when` type/range dispatch, `Locale.US`, and exception-table handlers (`toIntOrNull` / `toLongOrNull`).

### 5. 📦 [`zigk3/src/pkg`](../zigk3/src/pkg) (Zig `std`-only)
- **Zero third-party dependencies**: compiles cleanly offline and invokes `curl` / `jar` / `kotlinc` / `java` directly via `std.process` argv arrays (no shell wrapping).
- **[`manifest.zig`](../zigk3/src/pkg/manifest.zig) & [`lockfile.zig`](../zigk3/src/pkg/lockfile.zig)**: `k3.toml` and deterministic `k3.lock` with SHA-256 verification ([`sha256.zig`](../zigk3/src/pkg/sha256.zig)).
- **[`maven.zig`](../zigk3/src/pkg/maven.zig)**: Fetches `maven-metadata.xml` and `.pom` XML from configured repositories (defaulting to Maven Central), resolves `<parent>` chains, `${property}` interpolation, `<dependencyManagement>`, transitive BFS dependencies, exclusions, and checks `~/.k3/cache/maven` and `~/.m2/repository`.
- **[`toolchain.zig`](../zigk3/src/pkg/toolchain.zig)**: Discovers JDK and Kotlin binaries across `JAVA_HOME`, `KOTLIN_HOME`, `~/.k3/toolchains`, `~/.local/opt`, `~/.local/bin`, `~/.sdkman`, and `PATH`. Reads JDK `release` and Kotlin `build.txt` directly to avoid JVM startup latency on fast paths.
- **[`cache.zig`](../zigk3/src/pkg/cache.zig) & [`runtime_support.zig`](../zigk3/src/pkg/runtime_support.zig)**: Content-addressed JAR caching (`~/.k3/cache/builds`), embedded `Runtime.kt` / `Test.kt` (`@embedFile`) caching into `k3-runtime.jar` (`~/.k3/cache/runtime`), and uber-JAR assembly (`buildFatJar`).

### 6. 🖥️ [`zigk3/src/main.zig`](../zigk3/src/main.zig) & [`runner.zig`](../zigk3/src/runner.zig) (Zig)
- Routes `k3 run` and `k3 build`:
  - Uses `--fast` (`syntax -> fir -> jvm`) automatically for compatible standalone `.kt` files without external imports/dependencies.
  - Uses `kotlinc` + `k3-runtime.jar` + locked Maven JARs automatically for projects (`k3.toml`), external imports, or `--kotlinc` / `--fat` builds, caching compiled JARs by source + lockfile + runtime hash.

### 7. 🧰 [`runtime/`](../runtime) (Kotlin)
- Pure Kotlin standard utilities packaged automatically as `k3-runtime.jar`:
  - `k3.runtime`: `K3Env`, `K3Time`, `K3Fs`, `K3Process`, `K3Http`, `K3Async` (Java virtual threads), `K3Json`.
  - `k3.test`: `runTests`, `test`, `expectEquals`, `expectTrue`, `expectThrows`.
