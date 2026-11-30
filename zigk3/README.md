# `zigk3` — Zero-Dependency Zig 0.17.1 Reimplementation of `k3`

`zigk3` is a complete, 1:1 reimplementation of the Rust `k3` Kotlin compiler, package manager, and CLI runtime in **Zig 0.17.1**, compiled by default with highest runtime optimization (`.optimize = .fast` / `-Ofast`, `-fomit-frame-pointer`, and stripped ELF binary output).

The original Rust implementation in [`crates/`](../crates/) and [`Cargo.toml`](../Cargo.toml) remains completely intact side-by-side so both binaries can be built, tested, and benchmarked independently.

## Architecture Mapping (`crates/` -> `zigk3/src/`)

| Rust Crate | Zig Module (`zigk3/src/`) | Responsibility |
| --- | --- | --- |
| `k3_syntax` | `syntax/` (`span`, `token`, `ast`, `lexer`, `parser`) | Hand-written zero-dependency Kotlin lexer (`StaticStringMap`) & Pratt parser with nested string template interpolation |
| `k3_fir` | `fir/` (`cone_types`, `dfa`, `diagnostics`, `symbols`, `resolution`) | K2-inspired FIR semantic analyzer, Cone type subtyping, parent-pointer `Scope`, DFA smart casts, `k3.runtime` / `k3.test` registration |
| `k3_ir` | `ir/` (`ir`, `ir_types`, `fir2ir`, `lowerings`) | Backend IR, `Fir2Ir` translator, coroutine CPS, default-arg stub, inlining, and value-class lowerings |
| `k3_jvm` | `jvm/` (`classfile`, `bytecode`, `jar`, `codegen`) | Direct AST-to-JVM bytecode compiler, packed `u32` constant pool dedup, table-accelerated CRC32 ZIP/JAR writer |
| `k3_pkg` | `pkg/` (`manifest`, `lockfile`, `maven`, `sha256`, `toolchain`, `cache`, `runtime_support`, `fs_util`) | `k3.toml` / `k3.lock`, pure-Zig SHA-256, JDK & kotlinc detection, offline/online Maven POM + parent + `${prop}` resolver, fat JAR packaging |
| `k3_cli` | `main.zig`, `runner.zig` | Full 14-command CLI (`init`, `add`, `remove`, `sync`, `run`, `build`, `test`, `check`, `ir`, `parse`, `lex`, `toolchain`, `cache`, `info`), `--fast` / `--kotlinc` / `--fat` / `--strict` / `--no-cache` |

## Build, Test, and Run

```bash
cd zigk3

# Build optimized release binary (defaults to -Doptimize=fast + stripped + omit_frame_pointer)
zig build

# Run all 6 unit-test modules cleanly
zig build test --summary all

# Execute against workspace examples or projects
./zig-out/bin/k3 --version
./zig-out/bin/k3 run ../examples/01_hello_world/main.kt
./zig-out/bin/k3 build ../benches/compute_benchmark.kt --fast -o /tmp/bench.jar
(cd ../examples/06_k3_project_and_runtime && ../../zigk3/zig-out/bin/k3 test)
(cd ../runtime && ../zigk3/zig-out/bin/k3 test)
```

## Verified Comparison: Rust (`target/release/k3`) vs Zig (`zigk3/zig-out/bin/k3`)

All measurements below were recorded on the same Linux x86_64 machine (`rustc 1.100.0`, `zig 0.17.1`, `OpenJDK 25.0.5.1 LTS`, `kotlinc 2.4.21`), with generated JVM artifacts verified under `java -Xverify:all`.

### 1. Build, Footprint, and Tests

| Metric | Rust (`crates/`) | Zig (`zigk3/`) | Comparison |
| --- | ---: | ---: | --- |
| Source files / LOC | 43 files / 13,943 lines | 35 files / 13,467 lines | **3.4% fewer lines** |
| External dependencies | 3 direct / 34 Cargo crates | **0** (pure Zig stdlib) | **Zero third-party deps** |
| Clean release build time | **19.75 s** (`cargo build --release`) | 35.19 s (`zig build`, `.fast`) | Rust clean build **1.78x faster** |
| Binary size on disk | 2,864,704 B (2,291,544 B stripped) | **1,111,272 B** (stripped) | Zig **51.5% smaller** vs stripped Rust |
| ELF linkage | Dynamic (`libc`, `libgcc_s`) | **Static** (0 shared libs) | Zero dynamic runtime deps |
| ELF section sizes (`size`) | `.text` 2,244,954 · `.data` 43,224 · `.bss` 3,660 | `.text` **1,090,717** · `.data` 19,072 · `.bss` 305,708 | Zig `.text` is **2.06x smaller** |
| Unit tests | 27 passed, 0 failed (`cargo test`) | **32 passed, 0 failed** (`14/14` Zig steps) | Both 100% passing |
| `runtime/` Kotlin suite (`k3 test`) | 5 passed, 0 failed (91.41 ms) | 5 passed, 0 failed (84.19 ms) | Identical pass & behavior |
| `examples/06` Kotlin test (`k3 test`) | 1 passed, 0 failed (54.78 ms) | 1 passed, 0 failed (92.44 ms) | Identical pass & behavior |

### 2. CLI & Frontend Throughput (Median Latency)

| Benchmark Command | Samples | Rust (ms) | Zig (ms) | Speedup (Zig/Rust) |
| --- | ---: | ---: | ---: | ---: |
| `k3 --version` | 40 | 1.164 | **0.635** | **1.83x** |
| `k3 toolchain status` | 30 | 1.278 | **0.848** | **1.51x** |
| `k3 info` | 30 | 1.269 | **0.747** | **1.70x** |
| `k3 ir examples/05_coroutines/main.kt` | 30 | 1.964 | **0.661** | **2.97x** |
| `k3 lex benches/compute_benchmark.kt` | 30 | 2.893 | **0.880** | **3.29x** |
| `k3 check benches/compute_benchmark.kt` | 30 | 4.036 | **1.750** | **2.31x** |
| 400-fn / 6,058-line `k3 check` | 20 | 369.628 | **6.444** | **57.36x** |
| 400-fn / 6,058-line `k3 build --fast` | 20 | 9.456 | **6.808** | **1.39x** |

**Why 400-function `k3 check` is 57.36x faster in Zig:** In `crates/k3_fir/src/symbols.rs` + `resolution.rs`, entering each function or block calls `Scope::with_parent(scope.clone())`, deep-cloning the parent `HashMap` symbol tables ($O(N^2)$ heap allocations and string copies). In `zigk3/src/fir/symbols.zig`, `Scope.withParent` links a zero-copy `?*const Scope` parent pointer and borrows `[]const u8` slices directly from the arena.

### 3. Examples `01`–`05` (`build --fast`, 25 repeats + `kotlinc 2.4.21`)

| Example | Rust (ms) | Zig (ms) | Speedup | `kotlinc` (ms) | JAR Bytes (Rust / Zig / `kotlinc`) | `-Xverify:all` Output Match |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| `01_Hello_World` | 1.480 | **0.838** | **1.77x** | 6,022.43 | 1,021 / 1,021 / 5,679,486 | Exact match |
| `02_Control_Flow` | 1.602 | **1.111** | **1.44x** | 6,680.97 | 1,746 / 1,746 / 5,680,040 | Exact match |
| `03_Classes_and_OOP` | 2.024 | **1.016** | **1.99x** | 6,765.61 | 2,604 / 2,604 / 5,681,817 | Exact match |
| `04_Lambdas_and_Collections` | 2.168 | **1.599** | **1.36x** | 6,693.87 | 2,503 / 2,503 / 5,680,948 | Exact match |
| `05_Coroutines` | 1.958 | **1.123** | **1.74x** | 6,368.99 | 1,046 / 1,046 / 5,679,690 | Exact match |

### 4. Compute Benchmark (`benches/compute_benchmark.kt`, `--fast` n=20, JVM n=5)

- **Compile latency:** `kotlinc 2.4.21` `8,903.54 ms` | Rust `k3 --fast` `2.709 ms` | Zig `k3 --fast` **`1.683 ms`** (**1.61x** faster than Rust, **5,290x** faster than cold `kotlinc`).
- **JAR footprint:** `kotlinc` `5,688,293 B` | Rust `7,533 B` | Zig `7,533 B` (byte-identical size).
- **JVM runtime (`java -Xverify:all`, 5-run median):** `kotlinc` `453.17 ms` | Rust `388.35 ms` | Zig `400.34 ms` (parity within JVM run-to-run variance; identical kernel checksums across all three).
