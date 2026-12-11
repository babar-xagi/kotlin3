# Official Kotlin Repository (`kotlin/`) — Architecture & Folder-by-Folder Summary

> **Repository Snapshot**: `kotlin/` (JetBrains official Kotlin monorepo clone)  
> **Branch / HEAD**: `master` @ `4d6b8c789063` (`[FIR2IR] Provide type conversion origin in more situations`)  
> **Version / Language**: `defaultSnapshotVersion=2.5.255-SNAPSHOT` · `kotlinLanguageVersion=2.5` · `bootstrap=2.5.20-dev-7612`  
> **Scale**: **35 top-level directories** (29 main folders + 6 hidden tooling folders, excluding `.git`) · **117,821 non-`.git` files**  
> **Build System**: Gradle (`build.gradle.kts`, `settings.gradle.kts`, `gradlew`) with Gradle toolchains & SHA-256 dependency verification (`gradle/verification-metadata.xml`). Note: the IntelliJ IDEA Kotlin plugin lives separately in `JetBrains/intellij-community`.

---

## High-Level Architecture Pipeline

```text
Kotlin Sources (.kt / .kts) & Java Sources (.java)
   │
   ├── Parsing:        compiler/psi/  &  compiler/multiplatform-parsing/  &  compiler/java-direct/
   ├── Shared Core:    core/ (names, metadata, descriptors, language settings, targets)
   │
   ▼
K2 Frontend (FIR):     compiler/fir/ (raw-fir → resolve → cones → checkers → fir2ir)
   │                   └── IDE & tooling semantic facade: analysis/ (Analysis API, LL FIR, Light Classes)
   │
   ▼
Unified IR + Plugins:  compiler/ir/ (ir.tree, ir.actualization, ir.inline, ir.validation)
   │                   └── plugins/ (compose, kotlinx-serialization, kapt, allopen, noarg, parcelize, ...)
   │
   ├──▶ JVM Backend:    compiler/ir/backend.jvm/ (89 lowerings) + compiler/backend/ (ASM bytecode inliner/coroutines)
   ├──▶ JS Backend:     compiler/ir/backend.js/ + js/ (JS AST, translator, sourcemaps, TypeScript export)
   ├──▶ Wasm Backend:   compiler/ir/backend.wasm/ + wasm/ (Wasm IR, frontend, browser debug formatters)
   └──▶ Native Backend: kotlin-native/ (LLVM backend, C++ runtime/GC, cinterop) + native/ (commonizer, ObjC/Swift export)
   │
   ▼
Standard Libraries & Build Integrations:
   ├── libraries/ (stdlib, reflect, kotlin.test, scripting, kotlinx-metadata, Gradle/Maven plugins)
   ├── compiler/build-tools/ + build-tools/ + build-common/ + jps/ (Build Tools API, incremental cache, JPS)
   └── prepare/ (packaged dists, embeddable jars, GraalVM native image)
```

---

## Quick-Reference Directory Inventory (All 35 Top-Level Folders)

### Main Directories (29)

| Directory | Files | Primary File Types | Purpose at a Glance |
|---|---:|---|---|
| `compiler/` | 53,479 | `.kt`, `.txt`, `.java` | Core K2 compiler: PSI/parser, FIR frontend, unified IR, JVM/JS/Wasm backends, CLI, daemon, incremental compiler, Build Tools API |
| `analysis/` | 29,518 | `.txt`, `.kt`, `.java` | Kotlin Analysis API (IDE & standalone semantic engine built over K2 FIR & PSI) |
| `libraries/` | 10,024 | `.kt`, `.kts`, `.txt` | `kotlin-stdlib`, `kotlin-reflect`, `kotlin-test`, scripting, `kotlinx-metadata`, and Gradle/Maven build plugins (`libraries/tools/`) |
| `plugins/` | 5,794 | `.kt`, `.txt`, `.kts` | Official compiler plugins (`compose`, `kotlinx-serialization`, `kapt`, `allopen`, `noarg`, `parcelize`, `lombok`, `power-assert`, `atomicfu`, `kotlin-dataframe`, etc.) |
| `js/` | 5,197 | `.kt`, `.info`, `.ts`, `.js` | JavaScript AST, parser, translator, sourcemaps, TypeScript declaration exporter, and JS tests |
| `native/` | 5,129 | `.kt`, `.h`, `.swift` | Kotlin/Native multiplatform tooling: KLIB Commonizer, ObjC header generator, Swift Export (`sir`), CLI driver, target configs & tests |
| `jps/` | 3,248 | `.kt`, `.log`, `.java` | IntelliJ JPS (JetBrains Project System) incremental build integration (`jps-common`, `jps-plugin`) |
| `kotlin-native/` | 2,599 | `.kt`, `.def`, `.cpp`, `.hpp` | LLVM-based Kotlin/Native compiler backend (`backend.native`), C++ runtime & GC, C/ObjC `Interop`, LLVM/Clang bindings, platform libs |
| `core/` | 896 | `.kt`, `.java`, `.kts` | Shared foundational compiler/runtime modules: names, metadata/protobuf, descriptors, target models, language settings, JVM reflection core |
| `repo/` | 736 | `.kt`, `.pom`, `.kts`, `.module` | Monorepo build conventions, Gradle settings plugins, artifact verification tests, test federation & codebase checks |
| `prepare/` | 134 | `.kts`, `.kt`, `.pro` | Packaging/shading/ProGuard modules assembling `kotlinc` dist, embeddable jars, IDE deps, and GraalVM native-image compiler |
| `wasm/` | 132 | `.kt`, `.mjs`, `.kts` | WebAssembly IR (`wasm.ir`), Wasm frontend/config, browser DevTools debug formatters (`wasm.debug.browsers`), and Wasm tests |
| `generators/` | 109 | `.kt`, `.kts`, `.java` | Code generators for stdlib builtins/primitives, FIR/IR AST trees, protobuf classes, Wasm instructions, and JUnit test suites |
| `build-common/` | 108 | `.kt`, `.java`, `.proto` | Shared incremental compilation caches, classpath/ABI change tracking, expect/actual trackers, and compiler argument utilities |
| `idea/` | 108 | `.kt`, `.java` | Legacy/shared multiplatform IDE highlighting test fixtures (`idea/testData/`) |
| `annotations/` | 103 | `.xml` | External JetBrains nullability/contract XML annotations for ASM and JPS APIs |
| `docs/` | 66 | `.md`, `.jpg` | Internal engineering architecture docs (FIR, backend, inlining, KLIBs, native, Swift export, contributing guides) |
| `third-party/` | 66 | `.java`, `.jar`, `.zip` | Third-party nullability annotation stubs (Lombok, FindBugs, AndroidX, RxJava, JSR-305) & mock JDKs for compiler testing |
| `dependencies/` | 63 | `.java`, `.kts`, `.kt` | Build wrappers & patches for external compiler dependencies (`intellij-core`, `intellij-java-psi-api`, `protobuf`, `android-sdk`, `bootstrap`) |
| `license/` | 56 | `.txt`, `.md` | Apache 2.0 license, copyright headers, notices, and third-party license attributions |
| `benchmarks/` | 55 | `.kt`, `.kts`, `.java` | Performance benchmarks for JVM reflection, KAPT, frontend, and build-tools |
| `spec-docs/` | 16 | `.md`, `.adoc` | Historical Kotlin language design notes (retained temporarily pending merge into official spec/KEEP) |
| `test-instrumenter/` | 12 | `.java`, `.kt`, `.kts` | Java Agent used during Gradle test execution to detect undeclared file/input accesses (`test-inputs-check`) |
| `scripts/` | 10 | `.sh`, `.kts`, `.dockerfile` | CI/maintainer shell scripts: compiler/Maven builds, version bumps, bootstrap updates, lockfiles, verification metadata |
| `gradle/` | 9 | `.kts`, `.properties`, `.toml`, `.xml` | Gradle wrapper, `libs.versions.toml` version catalog, SHA-256 `verification-metadata.xml`, cacheability/artifact checks |
| `tests/` | 5 | `.csv`, `.jfc` | Global test mute lists (`mute-common.csv`), KMM pattern CSVs, and Java Flight Recorder (`.jfc`) profiling profiles |
| `build-tools/` | 3 | `.md` | Build-tool-independent shared libraries sitting on top of the Build Tools API (shared by KGP, Maven, JPS, Bazel) |
| `kotlin-js-store/` | 2 | `.json` | Locked `package-lock.json` manifests for JS and Wasm Node/npm tooling dependencies |
| `resources/` | 1 | `.properties` | Shared JAR manifest attribute definitions (`kotlinManifest.properties`) |

### Hidden Tooling & Configuration Directories (6)

| Directory | Files | What Is Inside |
|---|---:|---|
| `.idea/` | 106 | IntelliJ IDEA project settings, code styles, copyright headers, inspection profiles, run configurations, scopes |
| `.claude/` | 8 | Claude Code settings and 7 repo-specific agent skills (repro minimization, Gradle bumps, Analysis API workflows) |
| `.space/` | 6 | JetBrains Space `CODEOWNERS`, `SUPER_CODEOWNERS`, safe-merge rules, and Fleet/IDEA devfile templates |
| `.ai/` | 5 | AI contributor guidelines (`guidelines.md`, `commit-guidelines.md`, `testing.md`, `claude-code.md`, `mcp/`) |
| `.github/` | 1 | GitHub Actions workflow definitions (`workflows/`) |
| `.junie/` | 1 | JetBrains Junie AI coding guidelines (`guidelines.md`) |

---

## Detailed Folder-by-Folder Implementation Guide

### 1. `compiler/` (53,479 files — 50 subdirectories)
The heart of the official Kotlin compiler. Implements the entire K2 compilation pipeline, CLI drivers, compile daemon, incremental engine, and test infrastructure:
- **`psi/`** (`parser`, `psi-api`, `psi-impl`, `psi-frontend-utils`, `psi-utils`) & **`multiplatform-parsing/`** (`.flex` lexers & KMP-ready Kotlin/KDoc lexing): Tokenizes and parses Kotlin source into PSI syntax trees.
- **`java-direct/`**: Lightweight direct Java source parser/facade replacing heavy IntelliJ PSI when resolving mixed Kotlin+Java modules (enabled by default; `-Xjava-direct=false` falls back to PSI).
- **`fir/`** (16 subdirs — **K2 Frontend**):
  - `raw-fir`: Converts PSI / syntax trees into Raw FIR.
  - `tree`: FIR AST node definitions and visitors.
  - `cones`: Cone type system (`ConeKotlinType`, subtyping, type substitution).
  - `resolve`: Multi-phase name resolution, type inference, control-flow/DFA smart casts, overload resolution.
  - `checkers` & `diagnostic-renderers`: Static diagnostics, language feature checks, error/warning formatting.
  - `fir-jvm`, `fir-native`: Platform-specific frontend extensions.
  - `fir-serialization` & `fir-deserialization`: Metadata serialization/loading for `.class` and `.klib` dependencies.
  - `fir2ir`: Lowers resolved FIR trees into unified Kotlin IR.
  - `plugin.api`, `semantics.api`, `entrypoint`, `analysis-tests`, `modularized-tests`: K2 plugin extension hooks and test harnesses.
- **`ir/`** (15 subdirs — **Unified IR & Target Backends**):
  - `ir.tree`, `ir.actualization` (`expect`/`actual` matching), `ir.inline` (IR-level function inlining), `ir.validation` (IR verifier), `ir.objcinterop`.
  - `backend.common`: Shared lowering passes across all backends.
  - `backend.jvm`: **89 JVM lowering passes** (`AddContinuationLowering`, `BridgeLowering`, `IndyLambdaMetafactoryLowering`, `EnumClassLowering`, `JvmDefaultArgumentStubGenerator`, `ValueClass`, etc.) + JVM IR bytecode codegen (`codegen/`).
  - `backend.js`, `backend.wasm`, `backend.native`: IR-to-target lowering bridges (note: the core LLVM Kotlin/Native backend itself lives in `kotlin-native/backend.native`).
  - `serialization.common`, `serialization.js`, `serialization.jvm`, `serialization.native`, `serialization.jklib` (experimental IR-to-KLIB with Java links for J2CL).
- **`backend/`** & **`backend.common.jvm/`**: Direct ASM-level JVM bytecode inliner, bytecode optimizer, and coroutine state-machine codegen (`coroutines-codegen.md`).
- **`cli/`** (11 subdirs): Compiler entry points and drivers (`cli-base`, `cli-jvm`, `cli-js`, `cli-metadata`, `cli-native-klib`, `cli-jklib`, `cli-arguments`, `cli-arguments-generator`, `cli-runner`, `bin/`).
- **`arguments/`**, **`arguments.common/`**, **`config/`**, **`config.jvm/`**, **`compiler.version/`**: Compiler CLI flag schema, language configuration, and version constants.
- **`daemon/`** (`daemon-client`, `daemon-common`, `daemon-tests`, `src`): Long-lived Kotlin compile daemon avoiding repeated JVM cold startups across builds.
- **`incremental-compilation-impl/`** & **`incremental-compilation-klib/`**: File-level and ABI-level incremental recompilation engine for JVM and KLIB targets.
- **`build-tools/`** (13 subdirs): **Kotlin Build Tools API (BTA)** (`kotlin-build-tools-api`, `kotlin-build-tools-impl`, `kotlin-build-tools-compat`, `kotlin-build-tools-cri-impl`, `kotlin-build-tools-jdk-utils`, `kotlin-build-statistics`, `kotlin-build-tools-generator`) — stable versioned boundary between `kotlinc` and external build systems (Gradle, Maven, JPS, Bazel).
- **`compiler-runner/`**, **`compiler-runner-unshaded/`**, **`preloader/`**, **`plugin-api/`**: In-process/out-of-process compiler launchers, classloader preloading, and compiler plugin registration API.
- **`frontend.common*`**, **`resolution.common*`**, **`serialization.common/`**, **`util*`** (`util`, `util-io`, `util-klib`, `util-klib-abi`, `util-klib-metadata`): Shared utilities, KLIB binary format readers/writers, and ABI signature handling.
- **Test suites & fixtures**: `test-infrastructure*`, `tests*` (`tests`, `tests-common`, `tests-common-new`, `tests-compiler-utils`, `tests-different-jdk`, `tests-integration`, `tests-java8`, `tests-mutes`, `android-tests`, `jvm.tests`, `jklib.tests`, `test-coverage`, `testData`, `testResources`).

---

### 2. `analysis/` (29,518 files — 17 subdirectories)
Implements the **Kotlin Analysis API** — the official semantic query engine powering IntelliJ IDEA K2 mode, Android Studio, Fleet, KSP2, Dokka, and standalone CLI static analyzers:
- **`analysis-api/`**: Public stable API (`KaSession`, symbols, types, scopes, diagnostics, resolve calls).
- **`analysis-api-fir/`** & **`analysis-api-fir-diagnostics/`**: K2 FIR-backed implementation of the Analysis API.
- **`low-level-api-fir/`** & **`low-level-api-fir-scripting/`**: Incremental lazy on-demand FIR resolution engine (`LLFirSession`, lazy body resolution, file modification invalidation).
- **`analysis-api-platform-interface/`**: Host platform SPI (IDE vs standalone project structure, caching, lifecycle).
- **`analysis-api-standalone/`**: Self-contained headless runner allowing CLI tools to analyze Kotlin code outside IntelliJ.
- **`light-classes-base/`**, **`light-classes-surface/`**, **`symbol-light-classes/`**: Synthesizes Java PSI views ("Light Classes") for Kotlin declarations so Java tooling/IDE features understand Kotlin code.
- **`decompiled/`** & **`stubs/`**: Binary `.class`/KLIB decompilers and PSI stub index structures.
- **`analysis-internal-utils/`**, **`analysis-test-framework/`**, **`analysis-tools/`**, **`test-data-manager/`**, **`docs/`**: Internal utilities, test harness, and Analysis API docs.

---

### 3. `libraries/` (10,024 files — 10 subdirectories)
Contains Kotlin's core runtime libraries, scripting engine, metadata library, and Gradle/Maven ecosystem plugins:
- **`stdlib/`** (16 subdirs): The Kotlin Standard Library across all targets (`common`, `jvm`, `jdk7`, `jdk8`, `js`, `wasm`, `common-js-wasmjs`, `common-non-jvm`, `native-wasm`, `unsigned`, plus minimal test stdlibs and samples).
- **`reflect/`**: Full runtime reflection API (`kotlin-reflect` for JVM `KClass`, `KFunction`, `KProperty`, `KType`).
- **`kotlin.test/`**: Multiplatform unit testing library (`common`, `annotations-common`, `jvm`, `junit`, `junit5`, `testng`, `js`, `wasm`).
- **`kotlinx-metadata/`**: Library for reading/writing Kotlin binary metadata (`jvm`, `klib`, `src`).
- **`scripting/`** (12 subdirs): Kotlin scripting host & engine (`common`, `jvm`, `jvm-host`, `jsr223`, `dependencies`, `dependencies-maven`, `intellij`, tests).
- **`kotlin-dom-api-compat/`**: Compatibility wrappers for browser DOM APIs in Kotlin/JS.
- **`tools/`** (68 subdirs): Build-system plugins and developer tooling shipped alongside Kotlin:
  - **Gradle ecosystem**: `kotlin-gradle-plugin` (KGP), `kotlin-gradle-plugin-api`, `kotlin-gradle-plugin-idea*`, `kotlin-gradle-build-metrics`, `kotlin-gradle-statistics`, `kotlin-gradle-plugins-bom`, `kotlin-gradle-plugin-integration-tests`.
  - **Maven ecosystem**: `kotlin-maven-plugin`, `kotlin-maven-allopen`, `kotlin-maven-noarg`, `kotlin-maven-serialization`, `kotlin-maven-lombok`, `kotlin-maven-power-assert`, `kotlin-maven-sam-with-receiver`, `kotlin-maven-dataframe`, `maven-archetypes`.
  - **Compiler plugin Gradle wrappers**: `kotlin-compose-compiler`, `kotlin-allopen`, `kotlin-noarg`, `kotlin-serialization`, `kotlin-lombok`, `kotlin-power-assert`, `kotlin-assignment`, `kotlin-sam-with-receiver`, `kotlin-dataframe`, `atomicfu`, `js-plain-objects`.
  - **Inspection, ABI & tooling**: `kotlinp` (Kotlin metadata pretty-printer), `binary-compatibility-validator`, `abi-validation`, `abi-comparator`, `klib-abi-reader`, `analysis-api-based-klib-reader`, `kotlin-main-kts`, `kotlin-bom`, `kotlin-osgi-bundle`, `kotlin-stdlib-gen`, `kotlin-stdlib-docs`, `kotlin-tooling-core`, `kotlin-tooling-metadata`, `kotlin-annotations-jvm`, `kotlin-privacy-manifests-plugin`, `dukat`, `stats-analyser`.
- **`examples/`**, **`lib/`**, **`.mvn/`**: Example Gradle/Maven/scripting projects and Maven wrapper config (`pom.xml`, `mvnw`).

---

### 4. `plugins/` (5,794 files — 18 subdirectories)
Official first-party compiler plugins (almost all with K2 FIR + IR backend + CLI + embeddable modules):
- **`compose/`**: Jetpack / Multiplatform Compose compiler plugin (`@Composable` IR transformations, group mapping, stability inference).
- **`kotlinx-serialization/`**: Compile-time serializer generation for `@Serializable` classes.
- **`kapt/`**: Kotlin Annotation Processing Tool (Java annotation processor bridge via stub generation).
- **`allopen/`**: Opens classes/methods marked with configured annotations (e.g. Spring `@Service`).
- **`noarg/`**: Synthesizes zero-argument constructors (e.g. JPA `@Entity`).
- **`parcelize/`**: Android `Parcelable` implementation generator (`parcelize-compiler`, `parcelize-runtime`).
- **`power-assert/`**: Transforms `assert(...)` expressions into rich visual sub-expression failure diagrams.
- **`atomicfu/`**: Transforms `kotlinx.atomicfu` atomic operations into lock-free platform primitives.
- **`lombok/`**: Allows Kotlin code to see Lombok-generated Java getters/setters/builders.
- **`sam-with-receiver/`**: Converts the first parameter of SAM interfaces into a Kotlin receiver (`this`).
- **`assign-plugin/`**: Value-container assignment overloading (`=`) plugin (e.g. Gradle `Property<T>`).
- **`js-plain-objects/`**: Generates lightweight plain JS object factories for Kotlin/JS external interfaces.
- **`kotlin-dataframe/`**: Compile-time schema inference & codegen for Kotlin DataFrame.
- **`jvm-abi-gen/`**: Generates minimal ABI-only JVM jars (stripped method bodies) for faster incremental downstream compilation.
- **`scripting/`**: Compiler plugin implementing `.kts` script compilation.
- **`plugin-sandbox/`**, **`plugins-interactions-testing/`**, **`test-plugins/`**: Reference plugin template and cross-plugin interaction test suites.

---

### 5. `kotlin-native/` (2,599 files — 24 subdirectories)
The LLVM-based **Kotlin/Native** compiler backend, C++ runtime, and native toolchain:
- **`backend.native/`**: Kotlin IR → LLVM IR compiler (`KonanDriver.kt`, `BitcodeCompiler.kt`, `Linker.kt`, `OptimizationPipeline.kt`, `CacheBuilder.kt`, `Boxing.kt`, `CStubsManager.kt`) + native backend tests.
- **`runtime/`**: C++ native runtime & native stdlib (`src/` has 18 subsystems: `alloc/`, `gc/`, `gcScheduler/`, `exceptions_support/`, `objc/`, `objcExport/`, `crashHandler/`, `breakpad/`, `libbacktrace/`, `debug/`, `compiler_interface/`, `launcher/`, `xctest_launcher/`, `utfcpp/`, `main/`).
- **`Interop/`**: `cinterop` tool (`Indexer`, `StubGenerator`, `Runtime`, `StubGeneratorConsistencyCheck`) turning C/Objective-C headers (`.h`/`.def`) into Kotlin bindings (`kotlinx.cinterop`).
- **`llvmInterop/`**, **`libllvmext/`**, **`llvmDebugInfoC/`**, **`libclangInterop/`**, **`libclangext/`**: C/C++ shims and bindings bridging Kotlin to LLVM and libclang.
- **`platformLibs/`**: Over 600 `.def` files defining native OS platform libraries (POSIX, Linux, macOS/iOS Apple frameworks like Foundation/UIKit, Win32).
- **`klib/`**, **`konan/`**, **`common/`**, **`cmd/`**, **`endorsedLibraries/`**, **`tools/`**, **`utilities/`**, **`build-tools/`**, **`dependencies/`**, **`prepare/`**, **`performance/`**, **`samples/`**: KLIB packaging, `konanc` launcher scripts, target configuration, native benchmarks, and build helpers.

---

### 6. `native/` (5,129 files — 20 subdirectories)
Higher-level Kotlin/Native compiler drivers, multiplatform interop, and Apple-ecosystem export tools:
- **`swift/`** (8 subdirs): **Swift Export** — translates Kotlin declarations directly to Swift via SIR (`sir`, `sir-light-classes`, `sir-printer`, `sir-providers`, `swift-export-standalone`, `swift-export-embeddable`, `swift-export-ide`, integration tests).
- **`objcexport-header-generator/`**: Generates Objective-C `.h` framework headers and stubs for Apple `.framework` targets and IDE cross-language refactoring.
- **`commonizer/`**, **`commonizer-api/`**, **`commonizer-embeddable/`**: KLIB Commonizer merging platform-specific native libraries (e.g. `iosArm64` + `iosX64` Foundation) into shared `expect`/`actual` common KLIBs.
- **`cli-native/`**, **`frontend/`**, **`native.config/`**, **`targets/`**, **`binary-options/`**, **`cinterop.deserialization/`**: K2 native CLI pipeline, target architecture definitions, binary flags, and cinterop metadata deserialization.
- **`analysis-api-based-export-common/`**, **`analysis-api-based-test-utils/`**, **`base/`**, **`executors/`**, **`kotlin-test-native-xctest/`**, **`native.tests/`**, **`external-projects-test-utils/`**, **`unsafe-mem/`**, **`utils/`**: Export infrastructure, test executors (including XCTest), and native integration tests.

---

### 7. `js/` (5,197 files — 11 subdirectories)
JavaScript code generation helpers, AST, and TypeScript interop for Kotlin/JS:
- **`js.ast/`**: JavaScript AST data structures emitted by the JS IR backend.
- **`js.translator/`**: Translates JS AST/IR helpers and runtime bridges into JS output.
- **`js.parser/`**: JavaScript parser used internally for `js("...")` inline blocks and validation.
- **`js.sourcemap/`**: Source Map v3 generator mapping generated `.js` lines back to `.kt` sources.
- **`js.config/`**: JS module kinds (ES modules, CommonJS, UMD), target versions, and compilation options.
- **`typescript-export-model/`**, **`typescript-export-standalone/`**, **`typescript-export-standalone-embeddable/`**, **`typescript-printer/`**: Generates `.d.ts` TypeScript declarations for `@JsExport` Kotlin APIs.
- **`npm/`** & **`js.tests/`**: Node/npm test runner integration and Kotlin/JS backend test suites.

---

### 8. `wasm/` (132 files — 5 subdirectories)
WebAssembly backend support modules (complementing `compiler/ir/backend.wasm/`):
- **`wasm.ir/`**: Low-level WebAssembly IR instruction model, WasmGC types, binary `.wasm` & text `.wat` emitters.
- **`wasm.frontend/`**: Wasm-specific frontend checks and generated helpers.
- **`wasm.config/`**: Wasm target config (`wasmJs`, `wasmWasi`) and optimization switches.
- **`wasm.debug.browsers/`**: JavaScript/ESM custom DevTools formatters (`rollup` bundle) allowing Chrome/browser debuggers to inspect Kotlin/Wasm objects, classes, collections, and primitives cleanly.
- **`wasm.tests/`**: Kotlin/Wasm execution and browser/WASI test suites.

---

### 9. `core/` (896 files — 30 subdirectories)
Foundational low-level libraries shared across compiler frontends, backends, reflection, and tools:
- **`names/`**, **`names.jvm/`**: `Name`, `FqName`, `ClassId`, `CallableId`, JVM internal class names.
- **`language.model/`**, **`language.syntax/`**, **`language.version-settings/`**: Language feature flags (`LanguageFeature`, `ApiVersion`, `LanguageVersionSettings`), modifier/visibility/modality enums, and shared syntax tokens.
- **`language.targets*`** (`common`, `jvm`, `js`, `native`, `wasm`): Target platform descriptors.
- **`compiler.common*`** (`common`, `jvm`, `js`, `native`, `wasm`, `web`): Platform-neutral compiler data types (`SourceElement`, annotations, visibility, contracts).
- **`metadata/`**, **`metadata.jvm/`**, **`deserialization*`**: Protobuf schemas and binary deserializers for `.kotlin_metadata` and JVM `@Metadata` annotations.
- **`descriptors/`**, **`descriptors.jvm/`**, **`descriptors.runtime/`**: Legacy K1 descriptor model (still used by reflection and select interop layers).
- **`reflection.common.jvm/`**, **`reflection.jvm/`**: Core runtime implementation backing `kotlin-reflect`.
- **`error.handling/`**, **`script.runtime/`**, **`util.runtime/`**: Exception utilities, script runtime base classes, and core collection/math helpers.

---

### 10. Build Infrastructure, Packaging, Testing & Docs Directories
- **`build-common/` (108 files)**: Core incremental compilation infrastructure (`AbstractIncrementalCache`, `ClasspathChanges`, `ChangesCollector`, `CompilationTransaction`, `ExpectActualTrackerImpl`, `EnumWhenTrackerImpl`, `java_descriptors.proto`) shared between Gradle, JPS, and Maven.
- **`build-tools/` (3 files)**: Houses `build-tools/libraries/` — build-tool-agnostic libraries layered on top of the Build Tools API (`compiler/build-tools/`) shared by KGP, Maven, JPS, and Bazel without pulling third-party deps onto buildscript classpaths.
- **`jps/` (3,248 files)**: IntelliJ IDEA's JPS build system integration (`jps-common`, `jps-plugin`) enabling incremental Kotlin compilation inside IDEA without Gradle.
- **`prepare/` (134 files)**: Distribution assembly, dependency shading (Shadow/ProGuard `.pro`), and packaging modules:
  - `compiler` (standard `kotlinc` distribution), `compiler-embeddable` (relocated jar for Gradle/Maven), `compiler-client-embeddable`, `kotlin-daemon-embeddable`, `compiler-plugin-api`, `analysis-api`, `ide-plugin-dependencies`, `kotlin-jps-plugin`, `jklib-compiler`, `parcelize-compiler-gradle`, `kotlin-compiler-internal-test-framework`, `build.version`.
  - **`compiler-native-image/`**: Builds an experimental **GraalVM native-image** standalone binary (`kotlinc-native-image`) of `kotlin-compiler-embeddable`.
- **`repo/` (736 files)**: Internal monorepo engineering infrastructure:
  - `gradle-build-conventions/` & `gradle-settings-conventions/` (shared convention plugins replacing `buildSrc`).
  - `artifacts-tests/` (verifies published `.pom`, `.module`, and `dist/kotlinc` layouts against snapshots).
  - `codebase-tests/`, `auto-code-review/`, `kotlin-build-helpers/`, `test-runtime/`, `test-timings/`, `scripts/`, plus `TEST-FEDERATION.md` and `domains.yaml` (ownership & CI test routing).
- **`generators/` (109 files)**: Offline/build-time code generators (`builtins`, `evaluate`, `tree-generator-common` for FIR/IR ASTs, `protobuf`, `protobufCompare`, `nativeInteropRuntime`, `wasm`, `test-generator` for JUnit test classes from `testData`).
- **`dependencies/` (63 files)**: Republished/patched third-party compiler dependencies (`intellij-core`, `intellij-core-implementation`, `intellij-java-psi-api`, `protobuf`, `android-sdk`, `tools-jar-api`, `bootstrap`).
- **`gradle/` (9 files)**: Gradle wrapper (`wrapper/`), central dependency catalog (`libs.versions.toml`), SHA-256 lockfile (`verification-metadata.xml`), version config (`versions.gradle.kts`, `versions.properties`), cacheability & artifact verification scripts.
- **`docs/` (66 files)**: Up-to-date internal architecture & contributor documentation (`fir/`, `backend/`, `compiler/`, `compiler-plugins/`, `inlining/`, `klibs/`, `native/`, `swift-export/`, `build-tools/`, `building/`, `changelogs/`, `transitions/`, `diagnostic_message_style_guide.md`, `updating_test_data.md`).
- **`spec-docs/` (16 files)**: Legacy Kotlin design notes (`NameResolution.adoc`, `dynamic-types.md`, `flexible-java-types.md`, `javascript-interop.md`, etc.) kept temporarily for reference.
- **`benchmarks/` (55 files)**: JMH/custom benchmarks for JVM reflection hierarchy lookup, KAPT (`jvm/kapt/METHODOLOGY.md`), frontend, and build-tools.
- **`test-instrumenter/` (12 files)**: Java Agent (`bootClasspath`, `jmh`, `src`, `tests`) that instruments Gradle test runs to catch undeclared file reads/inputs (`test-inputs-check`).
- **`tests/` (5 files)**: Global test mute lists (`mute-common.csv`), multiplatform pattern CSVs (`mpp/kmm-patterns.csv`), and JFR profiler configs (`jfr/local.jfc`, `jfr/teamcity.jfc`).
- **`third-party/` (66 files)**: Stub Java sources for external nullability annotations (Lombok, FindBugs, AndroidX, RxJava, JSR-305) and lightweight `mockJDKs/` used in compiler unit tests.
- **`annotations/` (103 files)**: External IntelliJ XML nullability annotations for relocated ASM and JPS packages.
- **`idea/` (108 files)**: Shared multiplatform highlighting test fixtures (`idea/testData/multiModuleHighlighting/multiplatform/...`).
- **`kotlin-js-store/` (2 files)**: Lockfiles (`package-lock.json`, `wasm/package-lock.json`) pinning npm/Node packages used by JS/Wasm tests.
- **`license/` (56 files)**: Apache-2.0 `LICENSE.txt`, `NOTICE.txt`, copyright header templates, and `third_party/` notices.
- **`resources/` (1 file)**: `kotlinManifest.properties` defining JAR `META-INF/MANIFEST.MF` implementation title/vendor/version keys.
- **`scripts/` (10 files)**: Maintainer & CI shell scripts (`build-kotlin-compiler.sh`, `build-kotlin-maven.sh`, `teamcity-run.sh`, `update-bootstrap`, `update-kotlin-version.sh`, `update-verification-metadata.sh`, `upgrade-lock-files.sh`, `kotlin-build-env.dockerfile`).

---

## Root Files Overview
- **`build.gradle.kts` / `settings.gradle.kts` / `gradle.properties` / `init_v2.gradle`**: Master multi-project Gradle build definition orchestrating hundreds of subprojects, JDK toolchains (JDK 8 through JDK 25), and Develocity/TeamCity integration.
- **`ReadMe.md` / `ChangeLog.md` / `SECURITY.md` / `CODE_OF_CONDUCT.md` / `code-rules.md` / `AGENTS.md`**: Contributor onboarding, release changelog, security policy, coding rules, and AI workflow entry point.
- **`intellij.yaml` / `.editorconfig` / `.gitattributes` / `.gitignore`**: IDE sync metadata and repository formatting config.

---

## How Official `kotlin/` Maps to `kotlin3` (`zigk3/` & `rustk3/`)

| Concern | Official `kotlin/` Monorepo | `kotlin3` (`zigk3/` & `rustk3/`) |
|---|---|---|
| **Lexer & Parser** | `compiler/psi/` + `compiler/multiplatform-parsing/` (IntelliJ PSI) | `k3_syntax` (zero-copy native lexer + Pratt AST parser) |
| **K2 Semantic Frontend** | `compiler/fir/` (16 modules: `raw-fir`, `cones`, `resolve`, `checkers`) | `k3_fir` (K2 phases, `ConeKotlinType`, DFA smart casts, diagnostics) |
| **IR & Lowerings** | `compiler/ir/` (`ir.tree`, `fir2ir`, 89 JVM lowerings) | `k3_ir` (`fir2ir` + coroutine, default-arg, inline, value-class lowerings) |
| **JVM Bytecode Emitter** | `compiler/ir/backend.jvm/` + `compiler/backend/` (ASM) | `k3_jvm` (native direct `.class` v49 + stored JAR emitter) |
| **Build & Package Tooling** | `libraries/tools/` (Gradle/Maven) + `compiler/build-tools/` + `build-common/` | `k3_pkg` + `k3_cli` (single native CLI, `k3.toml`, `k3.lock`, SHA-256 JAR cache, Maven resolver) |
| **Native / JS / Wasm / IDE** | `kotlin-native/`, `native/`, `js/`, `wasm/`, `analysis/`, `plugins/` | Out of scope for fast JVM CLI (delegates full Kotlin features/runtime to host `kotlinc`) |
