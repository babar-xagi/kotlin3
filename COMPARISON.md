# ⚖️ Compiler & Build Comparison: `k3` (Zig) vs Gradle / Maven / `kotlinc 2.4.21`

All measurements below were executed on Linux x86_64 with **Zig `0.17.1` (`-Ofast`)**, **OpenJDK `25.0.5.1+2-LTS` (Eclipse Temurin)**, and **Kotlin `2.4.21`** using [`scripts/benchmark_compare.py`](scripts/benchmark_compare.py) and [`scripts/benchmark_runner.py`](scripts/benchmark_runner.py). All generated JARs passed strict JVM verification (`java -Xverify:all -jar ...`).

---

## 1. 🛠️ Developer Workflow & Tooling Comparison

| Aspect | Gradle + Kotlin | Maven + Kotlin | Kotlin3 (`k3`, Zig + Kotlin) |
| :--- | :--- | :--- | :--- |
| 📄 **Config Files Required** | `build.gradle.kts`, `settings.gradle.kts`, `gradlew`, `gradle-wrapper.properties`, `.jar` | `pom.xml`, `mvnw` / system Maven | **`k3.toml`** (+ deterministic **`k3.lock`**) |
| ⚡ **Single-File Run** | Needs full Gradle project scaffold | Needs `pom.xml` scaffold | **`k3 run file.kt`** (`~1.1–1.7 ms` `--fast` or cached `kotlinc`) |
| 🔗 **Dependency Add & Lock** | Manual edit + Gradle sync | Manual XML edit | **`k3 add group:artifact`** (POM resolve + SHA-256 lock) |
| 🧰 **Built-In Runtime & Tests** | Manual test/JSON/HTTP dependencies | Manual test/JSON/HTTP dependencies | **Bundled `k3.runtime` + `k3.test`** (`k3 test`) |
| 🪶 **Compiler Binary Footprint** | Multi-hundred MB JVM + Gradle daemon | Multi-MB Maven + JVM | **`1.06 MiB`** static binary with **0 external deps** |

---

## 2. ⚡ Example Suite (`examples/01`–`05`): `kotlinc 2.4.21` vs `k3` (Zig `--fast`)

Measured cleanly via [`scripts/benchmark_compare.py`](scripts/benchmark_compare.py):
- **Baseline (`kotlinc 2.4.21`)**: `kotlinc <file> -include-runtime -d out.jar` (cold invocation bundling ~5.5 MB Kotlin stdlib)
- **Kotlin3 (`k3 --fast`)**: `zigk3/zig-out/bin/k3 build <file> --fast -o out.jar` (direct Zig-to-JVM bytecode compiler targeting Java stdlib)

| Example | `kotlinc` Compile (ms) | `k3` Compile (ms) | Speedup | `kotlinc` Exec (ms) | `k3` Exec (ms) | `kotlinc` JAR (KB) | `k3` JAR (KB) | Output Match |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `01_Hello_World` | `5,350.93` | **`1.27`** | **`4,204.7x`** | `174.96` | `157.78` | `5,546.37` | **`1.00`** | ✅ `true` |
| `02_Control_Flow` | `5,538.71` | **`1.16`** | **`4,769.0x`** | `169.85` | `142.80` | `5,546.91` | **`1.71`** | ✅ `true` |
| `03_Classes_and_OOP` | `5,683.24` | **`1.57`** | **`3,623.1x`** | `242.74` | `150.87` | `5,548.65` | **`2.54`** | ✅ `true` |
| `04_Lambdas_and_Collections` | `5,638.81` | **`1.05`** | **`5,357.0x`** | `218.24` | `155.65` | `5,547.80` | **`2.44`** | ✅ `true` |
| `05_Coroutines` | `5,219.14` | **`1.06`** | **`4,907.5x`** | `174.76` | `162.70` | `5,546.57` | **`1.02`** | ✅ `true` |

> [!NOTE]
> Why is the `--fast` JAR only `1.0–2.5 KB` vs `~5.55 MB`? `kotlinc -include-runtime` bundles `kotlin-stdlib` into the JAR, while `k3 --fast` emits pure-JDK JVM bytecode backed directly by standard JVM classes. When building multi-file projects with Kotlin stdlib, `k3-runtime`, and Maven deps via `k3 build --fat`, `k3` bundles the full runtime (`5,764,945 B` / `5.50 MiB` verified on `examples/06_k3_project_and_runtime`).

---

## 3. 🔥 Compute Kernel Suite (`benches/compute_benchmark.kt`)

5-run median (`BENCH_REPEATS=5`) verified under `java -Xverify:all`:

| Metric | `kotlinc 2.4.21` (`-include-runtime`) | `k3` Zig (`--fast`) |
| :--- | :---: | :---: |
| ⏱️ **Compile Median** | `7,051.0 ms` | **`1.68 ms`** (**`4,197x`** faster) |
| 📦 **Output JAR Size** | `5,555.0 KB` | **`7.4 KB`** |
| 🏃 **Total Kernel Exec Median** | `393.17 ms` | **`332.15 ms`** |

### Per-Workload Breakdown & Verified Checksums

| Workload | Verified Checksum | `kotlinc 2.4.21` (ms) | `k3` Zig (`--fast`) (ms) |
| :--- | :--- | :---: | :---: |
| 🧮 `alu` (20M iters) | `850514577:3659208163` | `92.56` | **`89.84`** ✅ |
| 🧠 `memory` (10M iters, 1M elems) | `3257893589:564826105` | `130.06` | **`118.04`** ✅ |
| 🔢 `sieve` (limit 5,000,000) | `348513:838596693108` | **`37.88`** | `40.81` ✅ |
| 🟦 `matrix` (192x192 int matmul) | `398131200` | **`18.88`** | `19.11` ✅ |
| 🎨 `fractal` (640x360 x 192 iters) | `58365:12353477` | `60.63` | **`57.34`** ✅ |

**Bottom Line:** On supported standalone JVM compute kernels, Zig `k3 --fast` compiles **`~4,197x` faster** than cold `kotlinc 2.4.21` while matching HotSpot JIT execution speed and exact checksums. For multi-file apps, Maven dependencies, and full Kotlin language features, `k3` seamlessly delegates to `kotlinc 2.4.21` with SHA-256 content-addressed caching under `~/.k3/cache`.
