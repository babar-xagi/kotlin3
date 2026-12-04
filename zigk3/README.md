# ⚡ `zigk3` — Zero-Dependency Zig `0.17.1` Implementation of `k3`

`zigk3` is the canonical native implementation of the **Kotlin3 (`k3`)** compiler, CLI, package manager, and build cache in **pure Zig `0.17.1`** with **zero third-party dependencies**, built by default with highest optimization (`.optimize = .fast` / `-Ofast`, `-fomit-frame-pointer`, and stripped static ELF output).

---

## 🏗️ Module Architecture (`zigk3/src/`)

| Module (`zigk3/src/`) | Key Files | Responsibility |
| :--- | :--- | :--- |
| 📝 **`syntax/`** | [`span.zig`](src/syntax/span.zig), [`token.zig`](src/syntax/token.zig), [`ast.zig`](src/syntax/ast.zig), [`lexer.zig`](src/syntax/lexer.zig), [`parser.zig`](src/syntax/parser.zig) | Zero-dependency Kotlin lexer (`StaticStringMap`), nested `${...}` template interpolation, and Pratt AST parser |
| 🧠 **`fir/`** | [`cone_types.zig`](src/fir/cone_types.zig), [`dfa.zig`](src/fir/dfa.zig), [`diagnostics.zig`](src/fir/diagnostics.zig), [`symbols.zig`](src/fir/symbols.zig), [`resolution.zig`](src/fir/resolution.zig) | K2-inspired FIR semantic analyzer, Cone type subtyping, zero-copy `?*const Scope` parent chain, DFA smart casts, `k3.runtime` / `k3.test` registration |
| 🔄 **`ir/`** | [`ir.zig`](src/ir/ir.zig), [`ir_types.zig`](src/ir/ir_types.zig), [`fir2ir.zig`](src/ir/fir2ir.zig), [`lowerings.zig`](src/ir/lowerings.zig) | Backend IR, `Fir2Ir` translator, coroutine CPS, default-arg stubs, single-return inlining, value classes |
| ☕ **`jvm/`** | [`classfile.zig`](src/jvm/classfile.zig), [`bytecode.zig`](src/jvm/bytecode.zig), [`jar.zig`](src/jvm/jar.zig), [`codegen.zig`](src/jvm/codegen.zig) | Direct AST-to-JVM v55 bytecode compiler, packed `u32` constant pool dedup, table-accelerated CRC32 ZIP/JAR writer |
| 📦 **`pkg/`** | [`manifest.zig`](src/pkg/manifest.zig), [`lockfile.zig`](src/pkg/lockfile.zig), [`maven.zig`](src/pkg/maven.zig), [`sha256.zig`](src/pkg/sha256.zig), [`toolchain.zig`](src/pkg/toolchain.zig), [`cache.zig`](src/pkg/cache.zig), [`runtime_support.zig`](src/pkg/runtime_support.zig), [`fs_util.zig`](src/pkg/fs_util.zig) | `k3.toml` / `k3.lock`, pure-Zig SHA-256, fast JDK/Kotlinc detection, Maven POM + parent + `${prop}` resolver, fat-JAR assembly |
| 🖥️ **CLI & Runner** | [`main.zig`](src/main.zig), [`runner.zig`](src/runner.zig), [`tests.zig`](src/tests.zig) | Full 14-command CLI (`init`, `add`, `remove`, `sync`, `run`, `build`, `test`, `check`, `ir`, `parse`, `lex`, `toolchain`, `cache`, `info`) |

---

## 🛠️ Build, Test, and Run

```bash
cd zigk3

# 🔨 Build optimized stripped static binary (defaults to -Doptimize=fast)
zig build

# 🧪 Run all 6 unit-test modules (leak-checked via std.testing.allocator)
zig build test --summary all

# 🛡️ Optional: build with runtime bounds/null/overflow checks restored
zig build -Doptimize=safe

# ⚡ Run against repository examples & projects
./zig-out/bin/k3 --version
./zig-out/bin/k3 run ../examples/01_hello_world/main.kt
./zig-out/bin/k3 build ../benches/compute_benchmark.kt --fast -o /tmp/bench.jar
(cd ../runtime && ../zigk3/zig-out/bin/k3 test)
(cd ../examples/06_k3_project_and_runtime && ../../zigk3/zig-out/bin/k3 check --strict && ../../zigk3/zig-out/bin/k3 test)
```

---

## 📊 Verified Footprint, Tests & Benchmarks

Measured on Linux x86_64 (`zig 0.17.1`, `OpenJDK 25.0.5.1+2-LTS`, `kotlinc 2.4.21`) with `java -Xverify:all`:

### 📦 Binary & Test Health
- **Source Footprint**: `35` files (`build.zig`, `build.zig.zon`, `33` `.zig` files), `13,467` total lines, **`0` external dependencies**.
- **Output Binary (`zig-out/bin/k3`)**: **`1,111,272 B` (`1.06 MiB`)**, stripped, **statically linked** (`0` shared-library deps; `.text = 1,090,717 B`, `.data = 19,072 B`, `.bss = 305,708 B`).
- **Unit Tests**: `14/14` steps succeeded; **`32/32` passed**.
- **Kotlin Tests**: `runtime/` (`5 passed, 0 failed` in `65.00 ms`), `examples/06` (`1 passed, 0 failed` in `55.22 ms`; `5.50 MiB` fat JAR verified cleanly).

### ⚡ Examples `01`–`05` (`scripts/benchmark_compare.py`)

| Example | `kotlinc 2.4.21` | `k3` Zig (`--fast`) | Speedup | JAR Size (`kotlinc` / `k3`) | Output Match |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `01_Hello_World` | `5,350.93 ms` | **`1.27 ms`** | **`4,204.7x`** | `5,546.37 KB` / **`1.00 KB`** | ✅ Exact |
| `02_Control_Flow` | `5,538.71 ms` | **`1.16 ms`** | **`4,769.0x`** | `5,546.91 KB` / **`1.71 KB`** | ✅ Exact |
| `03_Classes_and_OOP` | `5,683.24 ms` | **`1.57 ms`** | **`3,623.1x`** | `5,548.65 KB` / **`2.54 KB`** | ✅ Exact |
| `04_Lambdas_and_Collections` | `5,638.81 ms` | **`1.05 ms`** | **`5,357.0x`** | `5,547.80 KB` / **`2.44 KB`** | ✅ Exact |
| `05_Coroutines` | `5,219.14 ms` | **`1.06 ms`** | **`4,907.5x`** | `5,546.57 KB` / **`1.02 KB`** | ✅ Exact |

### 🔥 Compute Benchmark (`benches/compute_benchmark.kt`, `BENCH_REPEATS=5`)
- ⏱️ **Compile Median**: `kotlinc 2.4.21` `7,051.0 ms` (`5,555.0 KB`) vs `k3` Zig `--fast` **`1.68 ms`** (`7.4 KB`) — **`4,197x` faster**.
- 🏃 **JVM Runtime Median**: `kotlinc 2.4.21` `393.17 ms` vs `k3` Zig `--fast` **`332.15 ms`** (identical checksums across `alu`, `memory`, `sieve`, `matrix`, and `fractal`).
