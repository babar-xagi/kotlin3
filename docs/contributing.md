# 🤝 Contributing to Kotlin3 (`k3`)

Thank you for helping improve Kotlin3 — a fast, zero-Gradle Kotlin CLI, package manager, compiler, and runtime built strictly in **Zig (`0.17.1`)** and **Kotlin**.

---

## 📂 Repository Layout

```text
kotlin3/
├── zigk3/                      # Zig 0.17.1 compiler & CLI workspace (0 external deps)
│   ├── build.zig               # ReleaseFast (-Ofast) build & test configuration
│   ├── build.zig.zon           # Zig package manifest
│   └── src/
│       ├── syntax/             # Hand-written StaticStringMap lexer & Pratt AST parser
│       ├── fir/                # Multi-file K2-style semantic analyzer & DFA
│       ├── ir/                 # Universal IR & lowering passes
│       ├── jvm/                # Direct JVM .class & CRC32 JAR bytecode emitter
│       ├── pkg/                # k3.toml, k3.lock, Maven resolver, cache, toolchains
│       ├── main.zig            # Unified `k3` CLI entry point
│       └── runner.zig          # Fast-path / kotlinc orchestration & test runner
├── runtime/                    # Kotlin runtime (k3.runtime) & test runner (k3.test)
├── examples/                   # Standalone & k3.toml project examples (01..06)
├── benches/                    # JVM compute benchmarks
├── scripts/                    # Benchmark runners & distribution packaging
└── docs/                       # Documentation
```

---

## 🛠️ Development Setup

### Prerequisites
- ⚡ **Zig Toolchain**: `zig` `0.17.1`
- ☕ **JDK**: Java 21+ or 25 LTS (`java`, `javac`, `jar`)
- 🏛️ **Kotlin Compiler**: Kotlin `2.4+` (`kotlinc`, `kotlin`) — or install both into `~/.k3/toolchains` via `k3 toolchain install`

### 🔨 Build, Test & Benchmark Commands

```bash
# 1. Build optimized static Zig binary (.fast default) and run all 6 unit-test suites
cd zigk3 && zig build && zig build test --summary all && cd ..

# 2. (Optional) Build with Zig runtime safety checks restored (-Doptimize=safe)
(cd zigk3 && zig build -Doptimize=safe)

# 3. Run Kotlin runtime test suite (runtime/tests/RuntimeTest.kt)
(cd runtime && ../zigk3/zig-out/bin/k3 test)

# 4. Check, run, test & package project workflow example
(cd examples/06_k3_project_and_runtime && ../../zigk3/zig-out/bin/k3 check --strict && ../../zigk3/zig-out/bin/k3 test)

# 5. Verify examples 01..05 against kotlinc with strict bytecode verification
python3 scripts/benchmark_compare.py

# 6. Run full 5-kernel compute benchmarks
./scripts/run.sh
```

---

## 📏 Coding Guidelines

1. **⚡ Zero-Dependency Zig + Kotlin**: Keep [`zigk3/`](../zigk3) free of third-party Zig packages, Gradle/Maven wrapper scripts, or dynamic C library dependencies so clean builds work offline and emit a self-contained binary.
2. **🧪 Leak-Free Allocators**: Every unit test in `zigk3/` must pass cleanly with zero memory leaks under `std.testing.allocator`.
3. **☕ Strict Bytecode Verification**: Any change to [`zigk3/src/jvm`](../zigk3/src/jvm) must pass `java -Xverify:all -jar ...` on all examples and [`benches/compute_benchmark.kt`](../benches/compute_benchmark.kt) with identical output/checksums to `kotlinc`.
4. **📊 Truthful Docs & Benchmarks**: Keep documentation and benchmark numbers strictly tied to real, freshly reproduced runs.
