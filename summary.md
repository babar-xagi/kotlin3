# Official Kotlin Compiler Test Suite Results — `zigk3` vs `rustk3`

> **Test Target**: Cloned official `JetBrains/kotlin` monorepo (`kotlin/`, `master` @ `4d6b8c789063`)  
> **Compilers Tested**:
> - **`zigk3`**: `zigk3/zig-out/bin/k3` (`k3 0.8.0`, Zig `0.17.1` `-Doptimize=fast`)
> - **`rustk3`**: `rustk3/target/release/k3` (`k3 0.8.0`, Rust `1.100.1` `--release` fat-LTO)
>
> **Execution JVM**: OpenJDK `27.0.1.1+4`  
> **Strict Zero-Fallback Mode**: Both compilers were executed with `--fast` and a clean `PATH=/usr/bin:/bin` (no `kotlinc`, no `HOME` lookup), guaranteeing **0% `kotlinc` fallback**. Every passing test was lexed, parsed, compiled directly to JVM `.class`/`.jar` bytecode by our own `zigk3` / `rustk3` compilers, and executed on OpenJDK 27 to produce exact output `"OK"`.  
> **Total Wall-Clock Test Duration**: `125.08 s` (8 parallel workers across **6,979** official test files)

---

## Executive Summary

| Official Test Suite | Eligible Tests | `zigk3` Passed | `zigk3` Failed | `rustk3` Passed | `rustk3` Failed | Winner |
|---|---:|---:|---:|---:|---:|---|
| **`codegen/box/` End-to-End (`java -jar` == `"OK"`)** | **6,208** | **239** (`3.85%`) | **5,969** (`96.15%`) | **483** (`7.78%`) | **5,725** (`92.22%`) | **`rustk3` (2.02× more passes)** |
| **`codegen/box/` Pure-Core Subset (no imports/stdlib)** | **2,621** | **123** (`4.69%`) | **2,498** (`95.31%`) | **195** (`7.44%`) | **2,426** (`92.56%`) | **`rustk3` (1.59× more passes)** |
| **`psi/` Valid Kotlin Syntax Tests (`parse`)** | **460** | **107** (`23.26%`) | **353** (`76.74%`) | **201** (`43.70%`) | **259** (`56.30%`) | **`rustk3` (1.88× more parsed)** |
| **`psi/` Invalid Syntax Rejection (`PsiErrorElement`)** | **311** | **302** (`97.11%`) | **9** (`2.89%`) | **300** (`96.46%`) | **11** (`3.54%`) | **`zigk3` (+2 rejections)** |

### Combined Overlap (`codegen/box/` — 6,208 Eligible Single-File JVM Tests)
- **Passed by BOTH `zigk3` and `rustk3`**: **167** tests
- **Passed ONLY by `rustk3`**: **316** tests
- **Passed ONLY by `zigk3`**: **72** tests
- **Combined Union (`zigk3 ∪ rustk3`)**: **555 / 6,208** (`8.94%`)
- **Failed by BOTH**: **5,653 / 6,208** (`91.06%`)
- **Feature Categories with ≥ 1 Pass** (out of 153 eligible categories): **`rustk3` = 90**, **`zigk3` = 74**, zero-pass in both = 55.

> **Reality Check**: While `zigk3` and `rustk3` compile simple/medium Kotlin 2,300×–6,400× faster than `kotlinc 2.5.0` and pass 100% of `kotlin3`'s own tests/examples/compute benchmarks, running JetBrains' full **6,208-test official `codegen/box/` compliance suite** exposes the true gap between a fast prototype direct-bytecode backend and the full Kotlin 2.5 language specification. In production CLI usage (without `--fast`), `k3` bridges this gap by auto-falling back to host `kotlinc 2.5.0` with SHA-256 caching.

---

## Dataset Scope & Exclusions (`kotlin/compiler/testData/codegen/box/`)

- **Total `.kt` files in `codegen/box/`**: **7,869**
- **Excluded before single-file JVM execution (1,661 files)**:
  - `multi_file` (`// FILE:` multi-file test layout): **901**
  - `multi_module` (`// MODULE:` cross-module compilation): **572**
  - `non_jvm_or_ignored` (`JS`/`WASM`/`NATIVE`-only or `IGNORE_BACKEND: JVM`): **188**
- **Tested single-file JVM `fun box(): String` tests**: **6,208**
  - Of which **2,621** are **pure-core** tests (no `import` lines and no `WITH_STDLIB` / `WITH_COROUTINES` / `WITH_REFLECT` / `FULL_JDK` / `LANGUAGE:` directives).
  - For files without an existing `fun main(`, the harness appended `fun main() { println(box()) }`.

---

## Stage-by-Stage Pipeline Funnel (`6,208` Official Box Tests)

| Compilation Stage | `zigk3` (All 6,208) | `rustk3` (All 6,208) | `zigk3` (Pure-Core 2,621) | `rustk3` (Pure-Core 2,621) |
|---|---:|---:|---:|---:|
| **1. Lex & Parse (`k3 parse`)** | 1,617 (`26.05%`) | **2,944 (`47.42%`)** | 854 (`32.58%`) | **1,480 (`56.47%`)** |
| **2. K2 FIR Check (`k3 check`, 0 errors)** | 500 (`8.05%`) | **1,158 (`18.65%`)** | 418 (`15.95%`) | **922 (`35.18%`)** |
| **3. Direct JVM JAR Emit (`build --fast`)** | 1,615 (`26.01%`) | **2,939 (`47.34%`)** | 852 (`32.51%`) | **1,479 (`56.43%`)** |
| **4. OpenJDK 27 Run == `"OK"` (PASS)** | 239 (`3.85%`) | **483 (`7.78%`)** | 123 (`4.69%`) | **195 (`7.44%`)** |

---

## Exact Failure Breakdown (All 6,208 Box Tests)

| Outcome Bucket | `zigk3` Count | `zigk3` % | `rustk3` Count | `rustk3` % | Primary Root Cause |
|---|---:|---:|---:|---:|---|
| **`pass_ok` (Full PASS)** | **239** | **3.85%** | **483** | **7.78%** | Native parse + JVM bytecode emit + OpenJDK 27 returned `"OK"` |
| `parse_fail` | 4,591 | 73.95% | 3,264 | 52.58% | Unsupported syntax (`::` refs, `enum` entries, `by` delegation, custom `get()`/`set()`, secondary `constructor`, destructuring `val (a,b)`, labels `@`, `where`, `context(...)`) |
| `jvm_verify_error` | 831 | 13.39% | 1,344 | 21.65% | Bytecode stack-height/type mismatch across branches, `try/catch/finally`, non-`Int` primitives (`Short`/`Byte`/`Float`), or inheritance casts |
| `runtime_npe` | 242 | 3.90% | 366 | 5.90% | Unimplemented expressions/stdlib calls emitting `ACONST_NULL` fallback, then dereferenced/unboxed |
| `wrong_output` | 92 | 1.48% | 326 | 5.25% | Ran to exit 0 without crashing, but printed `Fail...` / `null` instead of `"OK"` (missing default args, named args, inheritance overrides, `toString`/equality semantics) |
| `jvm_linkage_error` | 21 | 0.34% | 271 | 4.37% | Missing stdlib/superclass/companion classes (`kotlin.test.*`, Kotlin stdlib runtime classes) |
| `runtime_class_cast` | 161 | 2.59% | 26 | 0.42% | Missing superclass inheritance (`class B : A()`) or generic unboxing type mismatch |
| `jvm_class_format_error` | 20 | 0.32% | 95 | 1.53% | Duplicate overloaded JVM method signatures or invalid interface dispatch (`IncompatibleClassChangeError`) |
| `runtime_exception` | 4 | 0.06% | 14 | 0.23% | Uncaught runtime exceptions (`AbstractMethodError` on fake overrides / bridges) |
| `runtime_stackoverflow` | 4 | 0.06% | 7 | 0.11% | `tailrec` functions not lowered into iterative loops |
| `runtime_timeout` | 1 | 0.02% | 7 | 0.11% | Infinite loop (> 3s) in miscompiled `break`/`continue`/inlined loop control flow |
| `build_fail` | 2 | 0.03% | 5 | 0.08% | Internal codegen error/panic during bytecode emission (e.g. `rustk3` panic on local delegated property / lambda edge cases at `codegen.rs:2779`/`2790`) |

---

## Performance by Official Feature Category

### Top 25 Categories by Passing Tests (`rustk3` + `zigk3`)

| Category | Total Tests | `zigk3` Pass | `zigk3` % | `rustk3` Pass | `rustk3` % |
|---|---:|---:|---:|---:|---:|
| `ranges` | 811 | 3 | 0.4% | **87** | **10.7%** |
| `controlStructures` | 184 | 17 | 9.2% | **26** | **14.1%** |
| `when` | 102 | 16 | 15.7% | **19** | **18.6%** |
| `function` | 36 | **18** | **50.0%** | 15 | 41.7% |
| `primitiveTypes` | 98 | 14 | 14.3% | **17** | **17.3%** |
| `regressions` | 68 | 10 | 14.7% | **14** | **20.6%** |
| `closures` | 101 | 6 | 5.9% | **15** | **14.9%** |
| `try` | 26 | 0 | 0.0% | **18** | **69.2%** |
| `escapeAnalysis` | 16 | **9** | **56.2%** | 8 | 50.0% |
| `branching` | 12 | 7 | 58.3% | **8** | **66.7%** |
| `initializers` | 16 | 3 | 18.8% | **12** | **75.0%** |
| `classes` | 119 | 6 | 5.0% | **7** | **5.9%** |
| `dataClasses` | 53 | 3 | 5.7% | **8** | **15.1%** |
| `lambda` | 19 | 3 | 15.8% | **8** | **42.1%** |
| `lazyCodegen` | 18 | **7** | **38.9%** | 4 | 22.2% |
| `unsignedTypes` | 43 | 2 | 4.7% | **9** | **20.9%** |
| `basics` | 38 | 3 | 7.9% | **7** | **18.4%** |
| `bce` | 18 | 0 | 0.0% | **10** | **55.6%** |
| `boxingOptimization` | 28 | 4 | 14.3% | **6** | **21.4%** |
| `arithmetic` | 12 | **7** | **58.3%** | 2 | 16.7% |
| `bridges` | 136 | 4 | 2.9% | **5** | **3.7%** |
| `diagnostics` | 59 | **5** | **8.5%** | 4 | 6.8% |
| `jsAstOptimizations` | 14 | **5** | **35.7%** | 4 | 28.6% |
| `reflection` | 41 | 0 | 0.0% | **9** | **22.0%** |
| `strings` | 40 | 2 | 5.0% | **7** | **17.5%** |

### Largest Official Categories Still Mostly Failing (Major Missing Features)

| Category | Total Tests | `zigk3` Parse / OK | `rustk3` Parse / OK | Why Failing |
|---|---:|---:|---:|---|
| `inlineClasses` | 715 | 14 / 1 | 42 / 3 | Inline/value class unboxing, mangled JVM signatures, `Result<T>` |
| `coroutines` | 450 | 14 / 2 | 21 / 4 | `suspend` state-machine bytecode codegen & `kotlin.coroutines` runtime |
| `callableReference` | 276 | 1 / 0 | 3 / 1 | `::` callable & `KClass` reference parsing and codegen |
| `inference` | 214 | 7 / 1 | 37 / 3 | Generic constraint solver & smart-cast type inference |
| `delegatedProperty` | 135 | 4 / 0 | 19 / 0 | `by` property delegation syntax & `KProperty` lowering |
| `enum` | 99 | 0 / 0 | 1 / 0 | `enum class` entry list parsing & synthetic `values()`/`entries` |
| `objects` | 99 | 17 / 1 | 39 / 2 | `object` singletons (`INSTANCE`), `companion object`, anonymous `object : ...` |
| `contextParameters` | 97 | 0 / 0 | 0 / 0 | Kotlin 2.2+ `context(...)` parameters grammar & dispatch |
| `defaultArguments` | 75 | 40 / 4 | 57 / 0 | `$default` bitmask stub generation in `k3_jvm` (notice `zigk3` passed 4 vs `rustk3` 0) |
| `companionBlocksAndExtensions` | 71 | 0 / 0 | 3 / 0 | Kotlin 2.4+ companion blocks syntax |
| `multiDecl` | 69 | 1 / 1 | 1 / 1 | Destructuring declarations (`val (a, b) = pair`) |

---

## Why `rustk3` Beat `zigk3` 2× on Official Tests (and Where `zigk3` Won)

### Advantages of `rustk3` (+316 exclusive passes)
1. **Broader Kotlin parser coverage** (**47.4% vs 26.1%** on box tests; **43.7% vs 23.3%** on PSI valid syntax): handles `try/catch/finally` (18 passes vs 0), `until`/`..`/`..<` ranges & `for` loops (`87` vs `3`), `throw`/`return` inside Elvis `?:`, captured lambda variables (`closures`: 15 vs 6; `lambda`: 8 vs 3), extension function receiver disambiguation, soft-keyword identifiers (`value`, `data`, etc.), and single-statement braceless `if`/`else`/`for` assignments.
2. **Cleaner `ClassCastException` handling**: only **26** `ClassCastException` failures vs **161** in `zigk3`.

### Advantages of `zigk3` (+72 exclusive passes)
1. **Better `arithmetic` & `defaultArguments` support**: passed **7/12** in `arithmetic` (vs `rustk3`'s 2/12, e.g., `Float` / `Char` / `Short` conversions) and **4/75** in `defaultArguments` (vs `rustk3`'s 0/75).
2. **Fewer `build_fail` panics**: only **2** build failures (vs **5** panics in `rustk3`).

---

## Highest-ROI Roadmap to Raise Official Pass Rate Fast

If we want `rustk3` / `zigk3` to jump from **7.8% (`483`)** toward **40–60%+** on official `codegen/box/`:
1. **Parser upgrades** (unlocks ~3,200 blocked tests immediately): `enum class` entries, `::` callable/class references, `get()`/`set()` property accessors, secondary `constructor`, `by` delegation, destructuring `val (a, b)`, labels `@`, and `where` clauses.
2. **JVM Codegen fundamentals** (fixes ~2,000 `VerifyError` / `NPE` / `wrong_output` failures):
   - Emit real superclass `extends` + `super(...)` constructor calls (not hardcoded `java/lang/Object`).
   - Emit `object` singletons (`public static final INSTANCE`) & `companion object` fields.
   - Implement `$default` bitmask stubs & named-argument reordering in `k3_jvm`.
   - Full `Byte`/`Short`/`Char`/`Float` primitive ops & proper stack-height balancing on `if`/`when`/`try-catch-finally`.
   - Link host `kotlin-stdlib.jar` + `kotlin-test.jar` on the `--fast` runtime classpath so `kotlin.test.assertEquals` and stdlib helpers execute natively.
3. **Fix the 5 `rustk3` codegen panics** at `crates/k3_jvm/src/codegen.rs:2779` & `2790` so `build --fast` returns clean `CodegenError` instead of panicking.
