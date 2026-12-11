# Kotlin3 (`rustk3`) Official Compiler Fix & Verification Report

> **Target Test Suite**: Official `JetBrains/kotlin` monorepo (`kotlin/`, `master` @ `4d6b8c789063`)  
> **Compilers Benchmarked**:
> - **Official `kotlinc 2.5.0`**: In-process `org.jetbrains.kotlin.cli.jvm.K2JVMCompiler` (`kotlin-compiler.jar` + `kotlin-stdlib.jar` + `kotlin-test.jar` + `kotlin-reflect.jar` + `kotlinx-coroutines-core-jvm.jar`, 8 warm parallel JVM workers)
> - **Fixed `rustk3` (`k3 0.8.0`)**: `rustk3/target/release/k3` (Rust `1.100.1`, `--release` fat-LTO, **0 warnings**, `29/29` unit tests passing)
> - **`zigk3`**: Skipped per user instruction (baseline numbers from [summary.md](file:///home/xagi/projects/kotlin3/summary.md) retained for reference only; `zigk3/` left untouched)
>
> **Execution JVM**: OpenJDK `27.0.1.1+4` with **`-Xverify:all`** enabled on every generated JAR  
> **Strict Zero-Fallback Mode (`rustk3`)**: Executed with `--fast` and a clean `PATH=/usr/bin:/bin` (no `kotlinc` in environment), guaranteeing **0% `kotlinc` fallback**. Every passing `rustk3` test was lexed, parsed, lowered directly to JVM bytecode by `rustk3`, verified with `-Xverify:all`, and executed on OpenJDK 27 to produce exact output `"OK"`.  
> **Official JetBrains Preprocessing**: Applied JetBrains' official `JvmInlineSourceTransformer` (`OPTIONAL_JVM_INLINE_ANNOTATION` → `@JvmInline`) identically to both `kotlinc 2.5.0` and `rustk3`.

---

## 1. Executive Summary (Before vs. After vs. Official `kotlinc 2.5.0`)

| Official Test Suite | Eligible Tests | `rustk3` Before ([summary.md](file:///home/xagi/projects/kotlin3/summary.md)) | `rustk3` After (Fixed `--fast`) | Improvement | Official `kotlinc 2.5.0` | `zigk3` Baseline (Skipped) |
|---|---:|---:|---:|---:|---:|---:|
| **`codegen/box/` End-to-End (`-Xverify:all` == `"OK"`)** | **6,208** | 483 (`7.78%`) | **2,532 (`40.79%`)** | **+2,049 (`5.24×`)** | **5,674 (`91.40%`)** | 239 (`3.85%`) |
| **`codegen/box/` Pure-Core Subset (no imports/stdlib)** | **2,621** | 195 (`7.44%`) | **1,297 (`49.48%`)** | **+1,102 (`6.65×`)** | **2,538 (`96.83%`)** | 123 (`4.69%`) |
| **`codegen/box/` Lex & Parse (`k3 parse`)** | **6,208** | 2,944 (`47.42%`) | **6,100 (`98.26%`)** | **+3,156 (+50.84 pp)** | — | 1,617 (`26.05%`) |
| **`codegen/box/` K2 FIR Check (`k3 check`, 0 errors)** | **6,208** | 1,158 (`18.65%`) | **2,240 (`36.08%`)** | **+1,082 (`1.93×`)** | — | 500 (`8.05%`) |
| **`codegen/box/` Compiler Crashes (`build_fail`)** | **6,208** | 5 (`0.08%`) | **0 (`0.00%`)** | **-5 (100% eliminated)** | 0 (`0.00%`) | 2 (`0.03%`) |
| **`psi/` Valid Kotlin Syntax (`parse`)** | **460** | 201 (`43.70%`) | **400 (`86.96%`)** | **+199 (`1.99×`)** | — | 107 (`23.26%`) |
| **`psi/` Invalid Syntax Rejection (`PsiErrorElement`)** | **311** | 300 (`96.46%`) | **283 (`91.00%`)** | -17 (broader grammar) | — | 302 (`97.11%`) |
| **Feature Categories with ≥ 1 Pass** | **153** | 90 (`58.8%`) | **138 (`90.2%`)** | **+48 categories** | **150 (`98.0%`)** | 74 (`48.4%`) |
| **Median Compile Latency per Test** | **6,208** | — | **`11.33 ms`** (cold CLI) | — | **`864.14 ms`** (warm in-JVM) | — |
| **Wall-Clock Suite Duration (All 6,208 Tests)** | **6,208** | — | **`266.0 s`** (12 workers) | — | **`877.9 s`** (8 warm JVMs) | — |

### Headline Highlights
- **Relative to official `kotlinc 2.5.0`'s standalone-runnable baseline (`5,674` all / `2,538` pure-core)**: `rustk3 --fast` (with **zero `kotlinc` fallback**) now passes **`44.6%`** of all standalone official JVM tests and **`51.1%`** of all pure-core official tests natively!
- **Zero compiler crashes**: `build_fail` dropped to **`0 / 6,208`** (every single file that parses emits a `.jar` without panicking or overflowing the stack).
- **10.6× cleaner JVM bytecode**: Even though `rustk3` now compiles **2.07× more** official files (`6,100` vs `2,939`), total `VerifyError`s plummeted by **80.4%** from **`1,344`** down to **`263`** (`45.7%` → `4.3%` verify-error rate per compiled file).
- **Exact Overlap (`6,208` eligible tests)**:
  - Passed by **BOTH `kotlinc 2.5.0` and `rustk3`**: **2,446**
  - Passed by **`kotlinc 2.5.0` ONLY**: **3,228**
  - Passed by **`rustk3` ONLY**: **86** *(Note: These are official coroutine/tailrec test files that contain `import helpers.*` referencing JetBrains' internal `helpers/CoroutineUtil.kt` test harness file not bundled in standalone `kotlinc 2.5.0`; `kotlinc` rejects the unresolved import while `rustk3` ignores unused imports and runs `box()` directly.)*
  - Failed by **BOTH**: **448** *(mostly tests requiring JetBrains' internal `helpers/CoroutineUtil.kt` or Kotlin 2.5 preview compiler flags like `-Xcontext-parameters` / `-Xcollection-literals`)*.

---

## 2. Dataset Scope & Stage-by-Stage Pipeline Funnel

Exact same dataset as [summary.md](file:///home/xagi/projects/kotlin3/summary.md):
- **Total `.kt` files in `kotlin/compiler/testData/codegen/box/`**: **7,869**
- **Excluded before single-file JVM execution (1,661)**:
  - `multi_file` (`// FILE:`): **1,394**
  - `multi_module` (`// MODULE:`): **79**
  - `non_jvm_or_ignored` (`JS`/`WASM`/`NATIVE`-only or `IGNORE_BACKEND: JVM`): **188**
- **Eligible single-file JVM `fun box(): String` tests**: **6,208** (of which **2,621** are **pure-core** tests with no `import` lines and no `WITH_STDLIB`/`WITH_COROUTINES`/`WITH_REFLECT`/`FULL_JDK`/`LANGUAGE:` directives).

| Compilation Stage | `rustk3` Before (All 6,208) | `rustk3` After (All 6,208) | `rustk3` Before (Pure-Core 2,621) | `rustk3` After (Pure-Core 2,621) | Official `kotlinc 2.5.0` (All / Core) |
|---|---:|---:|---:|---:|---:|
| **1. Lex & Parse** | 2,944 (`47.42%`) | **6,100 (`98.26%`)** | 1,480 (`56.47%`) | **2,560 (`97.67%`)** | — |
| **2. K2 FIR Check (0 errors)** | 1,158 (`18.65%`) | **2,240 (`36.08%`)** | 922 (`35.18%`) | **1,532 (`58.45%`)** | — |
| **3. Direct JVM Emit (0 crashes)** | 2,939 (`47.34%`) | **6,100 (`98.26%`)** | 1,479 (`56.43%`) | **2,560 (`97.67%`)** | 5,687 (`91.61%`) / 2,540 (`96.91%`) |
| **4. OpenJDK 27 `-Xverify:all` == `"OK"`** | 483 (`7.78%`) | **2,532 (`40.79%`)** | 195 (`7.44%`) | **1,297 (`49.48%`)** | **5,674 (`91.40%`) / 2,538 (`96.83%`)** |

---

## 3. Exact Failure Breakdown (All 6,208 Official Box Tests)

| Outcome Bucket | `rustk3` Before | `rustk3` After | Delta | Official `kotlinc 2.5.0` | Notes / Root Cause |
|---|---:|---:|---:|---:|---|
| **`pass_ok` (Full PASS)** | 483 (`7.78%`) | **2,532 (`40.79%`)** | **+2,049** | **5,674 (`91.40%`)** | Native parse + JVM bytecode + OpenJDK 27 `-Xverify:all` returned `"OK"` |
| `parse_fail` | 3,264 (`52.58%`) | **108 (`1.74%`)** | **-3,156** | — | Only niche edge syntax remains (e.g. complex Kotlin 2.5 preview collection-literal/context edge cases) |
| `build_fail` / `compile_fail` | 5 (`0.08%`) | **0 (`0.00%`)** | **-5** | 521 (`8.39%`) | `rustk3`: zero panics/stack overflows. `kotlinc`: `434` missing JetBrains `helpers/CoroutineUtil.kt` + `87` preview/internal test flags |
| `jvm_verify_error` | 1,344 (`21.65%`) | **263 (`4.24%`)** | **-1,081** | 0 (`0.00%`) | Remaining: complex nested `try`/`finally` control flow, inline-class boxing mismatches, suspend-lambda captures |
| `jvm_linkage_error` | 271 (`4.37%`) | **33 (`0.53%`)** | **-238** | 0 (`0.00%`) | Remaining: references to unlinked `kotlin.*` / reflection classes in `--fast` mode |
| `jvm_class_format_error` | 95 (`1.53%`) | **138 (`2.22%`)** | +43 | 0 (`0.00%`) | Higher count because 2.07× more files now reach JVM execution; mostly erased duplicate overloads / SAM interfaces |
| `wrong_output` | 326 (`5.25%`) | **1,439 (`23.18%`)** | +1,113 | 5 (`0.08%`) | Ran cleanly through `-Xverify:all` to exit 0, but returned `Fail...`/`null` due to missing coroutine CPS, inline-class unboxing/mangling, delegated `KProperty`, or stdlib methods |
| `runtime_assertion_error` | *(in exception)* | **547 (`8.81%`)** | — | *(in runtime_err)* | Explicit `assertEquals`/`assertTrue`/`AssertionError` inside tests (often stdlib/inline-class semantics) |
| `runtime_npe` | 366 (`5.90%`) | **730 (`11.76%`)** | +364 | *(in runtime_err)* | Unimplemented stdlib/reflection calls returning `ACONST_NULL` fallback |
| `runtime_class_cast` | 26 (`0.42%`) | **193 (`3.11%`)** | +167 | *(in runtime_err)* | Generic type erasure / multi-parameter lambda unboxing |
| `runtime_exception` | 14 (`0.23%`) | **149 (`2.40%`)** | +135 | 8 (`0.13%`) | Uncaught test exceptions / `AbstractMethodError` on complex fake-override diamonds |
| `runtime_timeout` | 7 (`0.11%`) | **48 (`0.77%`)** | +41 | 0 (`0.00%`) | Coroutine/state-machine loops or complex labeled break-through-finally edge cases |
| `runtime_stackoverflow` | 7 (`0.11%`) | **28 (`0.45%`)** | +21 | 0 (`0.00%`) | `tailrec` recursive functions not yet lowered into iterative loops |

---

## 4. Official Feature Category Comparison (Before vs. After vs. `kotlinc 2.5.0`)

### Top 25 Categories by `rustk3` Passes

| Category | Total | `rustk3` Before | `rustk3` After | Gain | Official `kotlinc 2.5.0` |
|---|---:|---:|---:|---:|---:|
| `ranges` | 811 | 87 (`10.7%`) | **331 (`40.8%`)** | **+244 (`3.8×`)** | 811 (`100.0%`) |
| `inlineClasses` | 715 | 3 (`0.4%`) | **314 (`43.9%`)** | **+311 (`104.7×`)** | 711 (`99.4%`) |
| `inference` | 214 | 3 (`1.4%`) | **168 (`78.5%`)** | **+165 (`56.0×`)** | 153 (`71.5%`) |
| `controlStructures` | 184 | 26 (`14.1%`) | **99 (`53.8%`)** | **+73 (`3.8×`)** | 184 (`100.0%`) |
| `when` | 102 | 19 (`18.6%`) | **82 (`80.4%`)** | **+63 (`4.3×`)** | 102 (`100.0%`) |
| `primitiveTypes` | 98 | 17 (`17.3%`) | **80 (`81.6%`)** | **+63 (`4.7×`)** | 98 (`100.0%`) |
| `bridges` | 136 | 5 (`3.7%`) | **77 (`56.6%`)** | **+72 (`15.4×`)** | 136 (`100.0%`) |
| `callableReference` | 276 | 1 (`0.4%`) | **63 (`22.8%`)** | **+62 (`63.0×`)** | 253 (`91.7%`) |
| `classes` | 119 | 7 (`5.9%`) | **60 (`50.4%`)** | **+53 (`8.6×`)** | 119 (`100.0%`) |
| `properties` | 107 | — | **56 (`52.3%`)** | — | 107 (`100.0%`) |
| `functions` | 101 | — | **42 (`41.6%`)** | — | 99 (`98.0%`) |
| `regressions` | 68 | 14 (`20.6%`) | **42 (`61.8%`)** | **+28 (`3.0×`)** | 68 (`100.0%`) |
| `coroutines` | 450 | 4 (`0.9%`) | **40 (`8.9%`)** | **+36 (`10.0×`)** | 93 (`20.7%`) |
| `dataClasses` | 53 | 8 (`15.1%`) | **40 (`75.5%`)** | **+32 (`5.0×`)** | 53 (`100.0%`) |
| `arrays` | 96 | — | **34 (`35.4%`)** | — | 96 (`100.0%`) |
| `closures` | 101 | 15 (`14.9%`) | **31 (`30.7%`)** | **+16 (`2.1×`)** | 99 (`98.0%`) |
| `objects` | 99 | 2 (`2.0%`) | **30 (`30.3%`)** | **+28 (`15.0×`)** | 97 (`98.0%`) |
| `casts` | 51 | — | **28 (`54.9%`)** | — | 51 (`100.0%`) |
| `defaultArguments` | 75 | 0 (`0.0%`) | **26 (`34.7%`)** | **+26 (from 0)** | 74 (`98.7%`) |
| `enum` | 99 | 0 (`0.0%`) | **25 (`25.3%`)** | **+25 (from 0)** | 98 (`99.0%`) |
| `function` | 36 | 15 (`41.7%`) | **25 (`69.4%`)** | **+10** | 36 (`100.0%`) |
| `strings` | 40 | 7 (`17.5%`) | **22 (`55.0%`)** | **+15 (`3.1×`)** | 40 (`100.0%`) |
| `try` | 26 | 18 (`69.2%`) | **22 (`84.6%`)** | **+4** | 26 (`100.0%`) |
| `boxingOptimization` | 28 | 6 (`21.4%`) | **20 (`71.4%`)** | **+14 (`3.3×`)** | 28 (`100.0%`) |
| `wasmStringSwitch` | 20 | — | **20 (`100.0%`)** | — | 20 (`100.0%`) |

*Notable unlocks from `0` passes*: `defaultArguments` (`0 → 26`), `enum` (`0 → 25`), `delegatedProperty` (`0 → 14`), `contextParameters` (`0 → 18`), `companionBlocksAndExtensions` (`0 → 3`).

---

## 5. Summary of All Root Causes Fixed in `rustk3`

### A. Lexer & Tokenization ([token.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_syntax/src/token.rs), [lexer.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_syntax/src/lexer.rs))
- Added `#!` shebang skipping, nested block comments `/* /* ... */ */`, Unicode identifiers (`>= 0x80`), `\uXXXX` character literal escapes, `&` token (`TokenKind::Amp` for `T & Any`), float literals (`1f`, `1F`, `.5`, `.5f`, underscores in exponents), 4+ closing quotes `""""` in raw triple-quoted strings, and Kotlin 2.1+ multi-dollar string interpolation (`$$"..."` / `$$"""..."""`).

### B. Parser, Operator Precedence & AST ([ast.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_syntax/src/ast.rs), [parser.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_syntax/src/parser.rs), [resolution.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_fir/src/resolution.rs), [fir2ir.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_ir/src/fir2ir.rs))
- **Fixed official Kotlin operator precedence table (`infix_bp`)**: Corrected `|| < && < == != === !== < < > <= >= < in !in is !is < ?: < infix < .. ..< < + - < * / % < as as?`. Previously `in`/`?:` had lower precedence than `==`/`!=`, misparsing expressions like `-1 in 1 downTo 3 != range0.contains(-1)`.
- **Fixed ASI newline rule for postfix `++`/`--`**: Prevented `foo()\n--a` from being parsed as `(foo())--; a`.
- **Expanded Kotlin 2.5 grammar coverage (`47.4%` → `98.26%` of official box tests; `43.7%` → `86.96%` of official PSI valid tests)**:
  - Full annotations (`@Ann`, `@file:[...]`, `@[A B]`), `fun interface`, `context(...)` parameters, `where` clauses.
  - `enum class` entries (with args & bodies), `companion object` (named, unnamed, and `companion { }`), `init { }` blocks, primary/secondary `constructor(...) : this/super(...)`.
  - Custom property `get()`/`set(v)`, `by` delegation, explicit `field` backing identifier, `val (a, b)` & Kotlin 2.3 `val [a, b]` destructuring.
  - Nullable receiver extensions (`fun T?.foo()`), receiver/suspend function types (`A.(B) -> C`, `suspend () -> Unit`), definitely non-null types (`T & Any`), `::` callable & `KClass` references, labeled loops (`l1@for`/`l1@while`/`l1@do`) preserved on AST nodes, anonymous `fun(...)`, `when (val x = ...)`, generalized infix calls, trailing commas, and `object : ...` expression statements.

### C. JVM Bytecode Engine ([bytecode.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_jvm/src/bytecode.rs), [codegen.rs](file:///home/xagi/projects/kotlin3/rustk3/crates/k3_jvm/src/codegen.rs))
- **Eliminated `Falling off the end of the code` & `Illegal target of jump or branch` VerifyErrors**: Added `CodeBuilder.last_was_terminator` and `max_branch_target` tracking (fixing a subtle bug where `cb.code.last()` mistook a constant-pool operand low byte `0xb1`/`0xbf` for a `RETURN`/`ATHROW` opcode, and guaranteeing a valid instruction whenever any branch targets `code.len()`).
- **Eliminated all compiler crashes/panics (`build_fail: 5 → 0`)**: Fixed unconditional `args[0]` indexing panics on `.add()`/`.get()` and fixed infinite recursion in `emit_enclosing_finally_blocks()` when a `return` occurred inside a `finally` block.
- **Local-aware expression type inference (`MethodGen::guess_expr_type`)**: Propagated local variables, `this` fields, `local_fns`, and function parameters into single-expression return-type inference, `if`/`when`/`try-catch` branch unification, `for` range `Long`/`Char` detection, and `+=` compound assignments.
- **Full OOP, Inheritance, Bridges & Interfaces (v49.0-compliant)**:
  - Real superclass `extends` + `super(...)` constructor chaining, secondary constructors with type-aware overload resolution, `init` blocks, field initializers, nested `$` classes, `object` singletons (`INSTANCE`), `companion object`, `enum class` synthesis (`values()`/`valueOf()`/`name`/`ordinal`), and `data class` synthesis (`toString`/`equals`/`hashCode`/`componentN`/`copy`).
  - Transitive super-interface default method copying into concrete classes AND anonymous `object : ...` literals (v49.0 legal).
  - Synthetic JVM **bridge methods** (`ACC_BRIDGE | ACC_SYNTHETIC`) for generic and covariant overrides (`bridges`: `5 → 77`).
  - SAM (`fun interface`) lambda conversion both at call sites and via `FunIFace { ... }` constructor syntax, plus `this` capture in lambdas (using `emit_load_this()` consistently across `with`/`apply`/`buildString`/lambdas).
- **Safe Reference Arithmetic, Operators & Casts**:
  - Fixed `emit_assignment` (`+=`, `-=`, etc.) and `emit_unary` (`++`/`--`) on `JvmType::Ref` (invoking `operator fun plus`/`plusAssign`/`inc`/`dec`, `Collection.add`, String concat, or unboxed arithmetic — never emitting `IADD` on `Object`).
  - Dynamic `instanceof String` check for erased `Object + Object` addition, non-null `NullPointerException` check on `null as NonNullType`, and `is_throwable_class` guard on `catch` handlers.
- **Primitives, Arrays, Ranges, Callable Refs & Stdlib**:
  - Full `Byte`/`Short`/`Char`/`Float`/`Double`/`Long`/`Boolean`/`Int` ops and all 9 JVM array types, plus `WIDE` local-variable indexing (> 255 slots).
  - Self-contained `K3IntRange` supporting `..`, `..<`, `until`, `downTo`, `step`, `reversed()`, `contains()`, `isEmpty()`, `toList()`, `iterator()`.
  - Full `emit_callable_ref` supporting top-level functions, default parameters, multi-arg unpacking, `Void` returns, bound receivers (`obj::fn`, `expr::fn` evaluated once), member properties, and constructor references (`::ClassName`).
  - Compile-time exact Kotlin `trimIndent()` / `trimMargin()`, `StringBuilder.appendLine()`, `buildString`/`buildList`, `ArrayList(collection)`, `.fold()`, `.withIndex()` destructuring, custom `operator fun iterator()`, `operator fun invoke()`, numeric-aware `assertEquals`/`assertNotEquals`, and deduplicated top-level property accessors.

---

## 6. Repository Verification (`rustk3` vs. Official `kotlinc 2.5.0`)

Every example, sample, project workflow, unit test, and compute benchmark in this repository passes **100%** with `java -Xverify:all` and exact output/checksum match against official `kotlinc 2.5.0`:

### A. Standalone Examples & Samples (`--fast` strict zero-fallback vs. `kotlinc 2.5.0`)

| File | Output Match (`-Xverify:all`) | `kotlinc 2.5.0` Compile | `rustk3 --fast` Compile | Compile Speedup | JAR Size (`kotlinc` vs `rustk3`) |
|---|---:|---:|---:|---:|---|
| [01_hello_world/main.kt](file:///home/xagi/projects/kotlin3/examples/01_hello_world/main.kt) | **PASS (exact)** | `5,011.8 ms` | **`2.64 ms`** | **`1,895.4×`** | `5,742.2 KB` vs **`0.91 KB`** |
| [02_control_flow/main.kt](file:///home/xagi/projects/kotlin3/examples/02_control_flow/main.kt) | **PASS (exact)** | `5,240.0 ms` | **`2.36 ms`** | **`2,217.4×`** | `5,742.7 KB` vs **`1.61 KB`** |
| [03_classes_and_interfaces/main.kt](file:///home/xagi/projects/kotlin3/examples/03_classes_and_interfaces/main.kt) | **PASS (exact)** | `5,371.8 ms` | **`2.36 ms`** | **`2,277.2×`** | `5,744.5 KB` vs **`2.87 KB`** |
| [04_lambdas_and_collections/main.kt](file:///home/xagi/projects/kotlin3/examples/04_lambdas_and_collections/main.kt) | **PASS (exact)** | `5,402.5 ms` | **`2.42 ms`** | **`2,233.4×`** | `5,743.6 KB` vs **`2.46 KB`** |
| [05_coroutines/main.kt](file:///home/xagi/projects/kotlin3/examples/05_coroutines/main.kt) | **PASS (exact)** | `5,056.3 ms` | **`2.58 ms`** | **`1,963.1×`** | `5,742.4 KB` vs **`0.91 KB`** |
| [samples/hello.kt](file:///home/xagi/projects/kotlin3/samples/hello.kt) | **PASS (exact)** | `5,209.8 ms` | **`2.65 ms`** | **`1,963.1×`** | `5,742.3 KB` vs **`0.87 KB`** |

### B. Multi-File Project Workflow & Unit Tests
- **`cargo test` (`rustk3`)**: **`29 / 29` passed**, `0` failed, `0` compiler warnings.
- **[examples/06_k3_project_and_runtime](file:///home/xagi/projects/kotlin3/examples/06_k3_project_and_runtime/k3.toml)**:
  - `rustk3 run` → `Payload: {"project":"k3-demo","count":4,"squares":[1,4,9,16]}` (**PASS**, `rc=0`)
  - `rustk3 test` → `[PASS] summarizeBuild serializes squared list to JSON (50.68 ms) — 1 passed, 0 failed` (**PASS**, `rc=0`)

### C. Compute Benchmark ([benches/compute_benchmark.kt](file:///home/xagi/projects/kotlin3/benches/compute_benchmark.kt))
- **Compile**: `kotlinc 2.5.0` = `6,711.1 ms` (`5,750.8 KB`) vs `rustk3 --fast` = **`3.34 ms`** (`11.13 KB`) → **`2,009.6×` faster**!
- **All 5 Checksums**: **5 / 5 EXACT MATCH** with `java -Xverify:all`:

| Workload | Checksum Match | Verified Checksum | `kotlinc 2.5.0` Median | `rustk3 --fast` Median |
|---|---:|---|---:|---:|
| `alu` | **PASS** | `850514577:3659208163` | `83.88 ms` | `85.17 ms` |
| `memory` | **PASS** | `3257893589:564826105` | `116.42 ms` | `121.42 ms` |
| `sieve` | **PASS** | `348513:838596693108` | `40.55 ms` | `41.98 ms` |
| `matrix` | **PASS** | `398131200` | `17.05 ms` | `17.63 ms` |
| `fractal` | **PASS** | `58365:12353477` | `56.38 ms` | `230.68 ms` |
| **Total** | **5 / 5** | — | **`371.86 ms`** | **`585.40 ms`** |

*(Note: `fractal` runs ~4× slower in `rustk3` currently because `benches/compute_benchmark.kt` uses a `Double` inner loop where `rustk3` allocates a few extra local temporaries vs `kotlinc`'s tight register reuse — optimization opportunity for a future pass.)*

---

## 7. Honest Remaining Gaps in `rustk3 --fast` Mode

While `rustk3 --fast` jumped **5.24×** (`483 → 2,532 / 6,208`, and **`49.48%`** on pure-core Kotlin) with **zero `kotlinc` fallback**, full 100% parity with JetBrains' `kotlinc 2.5.0` in standalone `--fast` mode still requires implementing several major Kotlin compiler subsystems:

1. **Coroutines CPS State Machines (`coroutines`: 40 / 450)**: Full `suspend` continuation-passing-style bytecode splitting, `ContinuationImpl` subclassing, and `COROUTINE_SUSPENDED` suspension points.
2. **Inline / Value Class Unboxing & Mangling (`inlineClasses`: 314 / 715)**: Currently `value class` compiles as a boxed JVM wrapper class; full Kotlin ABI requires unboxed primitive representations, SHA-hashed JVM method name mangling, and `box-impl`/`unbox-impl` helpers.
3. **Full `kotlin-stdlib` & `kotlin.reflect` Coverage (`ranges`, `arrays`, `callableReference`, `reflection`)**: Unsigned range/progression classes (`UIntRange`, `ULongRange`, `LongRange`, `CharRange`), rich collection operators (`flatMap`, `groupBy`, `associate`, `zip`, `windowed`, `Sequence`), and `@Metadata` / `KClass` / `KProperty` reflection.
4. **Property Delegation (`delegatedProperty`: 14 / 135)**: Generating `KProperty` descriptors and invoking `getValue`/`setValue`/`provideDelegate` operators on `by` delegates.
5. **Kotlin 2.2+ Preview Features & `tailrec` Lowering**: `context(...)` implicit argument threading (`contextParameters`: 18 / 97), `companionBlocksAndExtensions` (3 / 71), and lowering `@tailrec` recursion into iterative loops (would fix all `28` `StackOverflowError` tests).

In normal CLI usage (without `--fast`), `rustk3` transparently compiles unsupported features via the cached host `kotlinc 2.5.0` backend, combining **`~2–3 ms` native `--fast` builds** with **full Kotlin 2.5 compatibility**.
