"""Run upstream JVM box fixtures with native rustk3 or JetBrains' Kotlin CLI."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, field
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tempfile

from jvm_runtime import RuntimePool
from native_java import JavaCompilerPool, compile_mixed_case
from official_jvm import ReferenceCompiler, dependency_order, runtime_jars


ROOT = Path(__file__).resolve().parents[2]
SUITES = ("box", "boxJvm")
DIRECTIVE = re.compile(r"^\s*//\s*([A-Z][A-Z0-9_]*)(?::[ \t]*(.*))?$", re.MULTILINE)
DIAGNOSTIC_MARKER = re.compile(r"<![A-Z][^\r\n]*?!>|<!>")
JVM_BACKENDS = {"ANY", "JVM", "JVM_IR"}
BOX = re.compile(r"\bfun\s+box\s*\(\s*\)")

LAUNCHER = """\
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.jar.JarFile;

public class RustK3BoxRunner {
    public static void main(String[] args) throws Exception {
        try (JarFile jar = new JarFile(args[0])) {
            String entry = jar.getManifest().getMainAttributes().getValue("Main-Class");
            Class<?> facade = Class.forName(entry);
            String result = (String) facade.getDeclaredMethod("box").invoke(null);
            if (result == null) {
                throw new AssertionError("box() returned null");
            }
            Files.writeString(Path.of(args[1]), result);
        }
    }
}
"""


@dataclass
class Result:
    path: str
    status: str
    detail: str = ""


def read_fixture(path):
    source = path.read_text(encoding="utf-8-sig")
    return source, read_directives(source)


def skip_reason(source, directives):
    if "DONT_RUN_GENERATED_CODE" in directives:
        return "upstream disables execution"
    targets = set(re.findall(r"\w+", " ".join(directives.get("TARGET_BACKEND", []))))
    if targets and not targets.intersection(JVM_BACKENDS):
        return "target excludes JVM"
    excluded = set(re.findall(r"\w+", " ".join(directives.get("DONT_TARGET_EXACT_BACKEND", []))))
    if excluded.intersection({"JVM", "JVM_IR"}):
        return "upstream excludes the JVM backend"
    ignored = directives.get("IGNORE_BACKEND", []) + directives.get("IGNORE_BACKEND_K2", [])
    if set(re.findall(r"\w+", " ".join(ignored))).intersection(JVM_BACKENDS):
        return "upstream ignores JVM"
    if not BOX.search(source):
        return "no parameterless box() fixture"
    return None


SECTION = re.compile(r"^\s*//\s*(MODULE|FILE):\s*(\S.*?)\s*$")
MODULE = re.compile(r"([\w.-]+)(?:\(([^()]*)\))?(?:\(([^()]*)\))?(?:\(([^()]*)\))?")
PACKAGE = re.compile(r"^\s*package\s+([\w.]+)", re.MULTILINE)
FACADE = re.compile(r'@file:\s*(?:kotlin\.jvm\.)?JvmName\("([^"]+)"\)')


@dataclass
class Module:
    dependencies: list = field(default_factory=list)
    friends: list = field(default_factory=list)
    depends_on: list = field(default_factory=list)
    files: dict = field(default_factory=dict)
    directives: dict = field(default_factory=dict)


def split_fixture(path, source, official_names=False):
    modules = {}
    global_directives = {}
    module = None
    module_name = None
    file_name = None
    part = []

    def save_file():
        if module is None or (file_name is None and not any(
            line.strip() and not line.lstrip().startswith("//") for line in part
        )):
            return
        fallback = f'module_{module_name}_{path.name}' if official_names and module_name else path.name
        name = file_name or fallback
        if name in module.files:
            raise ValueError(f"duplicate file {name}")
        module.files[name] = "".join(part)

    if not ("// FILE:" in source or "// MODULE:" in source):
        return {"main": Module(files={path.name: source}, directives=read_directives(source))}

    for line in source.splitlines(keepends=True):
        section = SECTION.fullmatch(line.rstrip("\r\n"))
        if section is None:
            part.append(line)
            continue
        kind, name = section.groups()
        save_file()
        if module is None and kind == "MODULE":
            global_directives = read_directives("".join(part))
        if kind == "MODULE":
            match = MODULE.fullmatch(name)
            if match is None:
                raise ValueError(f"invalid MODULE directive {name!r}")
            name, dependencies, friends, depends_on = match.groups()
            if depends_on and official_names:
                raise NotImplementedError("reference CLI configuration needs dependsOn modules")
            if name in {".", ".."} or name in modules:
                raise ValueError(f"invalid or duplicate module {name!r}")
            module_name = name
            module = modules[name] = Module(
                dependencies=re.findall(r"[\w.-]+", dependencies or ""),
                friends=re.findall(r"[\w.-]+", friends or ""),
                depends_on=re.findall(r"[\w.-]+", depends_on or ""),
                directives={key: values.copy() for key, values in global_directives.items()},
            )
            file_name = None
        else:
            if module is None:
                module = modules["main"] = Module(directives=read_directives("".join(part)))
            elif file_name is None:
                for key, values in read_directives("".join(part)).items():
                    module.directives.setdefault(key, []).extend(values)
            relative = PurePosixPath(name)
            if relative.is_absolute() or ".." in relative.parts or "\\" in name:
                raise ValueError(f"unsafe fixture file path {name!r}")
            if relative.suffix not in {".kt", ".java"}:
                raise NotImplementedError(f"fixture uses {relative.suffix or 'non-source'} files")
            file_name = relative.as_posix()
        part = []
    save_file()
    for module in modules.values():
        for source in module.files.values():
            for key, values in read_directives(source).items():
                existing = module.directives.setdefault(key, [])
                existing.extend(value for value in values if value not in existing)
    return modules


def read_directives(source):
    directives = {}
    for key, value in DIRECTIVE.findall(source):
        directives.setdefault(key, []).append(value.strip())
    return directives


def add_coroutine_sources(modules, compiler_test_data):
    helpers = [
        module for module in modules.values() if "WITH_COROUTINES" in module.directives
    ]
    if not helpers:
        return False
    # These test-only declarations form a common runtime dependency. Compile
    # them once so several requesting modules can share the same JVM classes.
    name = "rustk3-coroutine-test-helpers"
    while name in modules:
        name += "-extra"
    files = ["CoroutineHelpers.kt"]
    if any("CHECK_STATE_MACHINE" in module.directives for module in helpers):
        files.extend(("CoroutineUtil.kt", "StateMachineChecker.kt"))
    if any("CHECK_TAIL_CALL_OPTIMIZATION" in module.directives for module in helpers):
        files.append("TailCallOptimizationChecker.kt")
    directory = compiler_test_data / "diagnostics/helpers/coroutines"
    modules[name] = Module(files={file: (directory / file).read_text(encoding="utf-8")
                                  for file in files})
    for module in helpers:
        module.dependencies.append(name)
    return True


def facade_name(path, source):
    package = PACKAGE.search(source)
    annotated = FACADE.search(source)
    base = re.sub(r"[^\w]", "_", PurePosixPath(path).stem)
    if base and base[0].isdigit():
        base = "_" + base
    facade = annotated[1] if annotated else base[:1].upper() + base[1:] + "Kt"
    return f"{package[1]}.{facade}" if package else facade


def run_process(command, case_dir, timeout):
    return subprocess.run(command, cwd=case_dir, capture_output=True, text=True,
                          encoding="utf-8", errors="replace", timeout=timeout)


def run_case(path, codegen, compiler, reference, java_compiler, java, libs, work, timeout,
             subset, baseline, runtime):
    name = path.relative_to(codegen).as_posix()
    source, directives = read_fixture(path)
    reason = skip_reason(source, directives)
    if reason:
        return Result(name, "skip", reason)
    split = "FILE" in directives or "MODULE" in directives
    if (subset == "split" and not split) or (subset == "single" and split):
        return Result(name, "skip", "outside selected fixture subset")
    try:
        modules = split_fixture(path, source, official_names=reference is not None)
        helper_sources = add_coroutine_sources(modules, codegen.parent)
        split = split or helper_sources
        order = dependency_order(modules)
    except NotImplementedError as error:
        return Result(name, "unsupported_fixture", str(error))
    except ValueError as error:
        return Result(name, "fixture_error", str(error))
    entry = next(((module, name) for module in reversed(order)
                  for name, text in modules[module].files.items()
                  if name.endswith(".kt") and BOX.search(text)), None)
    if not entry:
        return Result(name, "fixture_error", "no Kotlin box() source")
    entry_module, entry_file = entry
    order = dependency_order(modules, entry_module)
    modules = {module: modules[module] for module in order}
    suffixes = directives.get("RESULT_OUTPUT_EXTENSION", [])
    expected = "OK"
    if suffixes:
        expected_file = path.with_suffix("." + suffixes[0])
        if not expected_file.is_file():
            return Result(name, "fixture_error", f"missing {expected_file.name}")
        expected = expected_file.read_text(encoding="utf-8")

    with tempfile.TemporaryDirectory(dir=work) as directory:
        case_dir = Path(directory)
        jar = case_dir / "fixture.jar"
        output = case_dir / "result.txt"
        paths = {}
        module_paths = {}
        outputs = {}
        for module, data in modules.items():
            inputs = case_dir / "sources" / module
            inputs.mkdir(parents=True, exist_ok=True)
            module_paths[module] = inputs
            outputs[module] = case_dir / "classes" / module
            paths[module] = []
            for file, content in data.files.items():
                fixture = inputs / file
                fixture.parent.mkdir(parents=True, exist_ok=True)
                content = DIAGNOSTIC_MARKER.sub("", content)
                if "WORKS_WHEN_VALUE_CLASS" in data.directives:
                    content = content.replace("OPTIONAL_JVM_INLINE_ANNOTATION", "@JvmInline")
                fixture.write_text(content, encoding="utf-8")
                paths[module].append(fixture)

        try:
            if reference:
                entry_class = facade_name(entry_file, modules[entry_module].files[entry_file])
                detail = reference.compile(modules, order, paths, outputs, entry_class, jar, timeout)
                if detail is not None:
                    return Result(name, "compile_fail", detail.strip()[:2000])
            else:
                if split:
                    args = []
                    for module, data in modules.items():
                        spec = module
                        if data.dependencies or data.friends or data.depends_on:
                            spec += ":" + ",".join(data.dependencies)
                        if data.friends or data.depends_on:
                            spec += ":" + ",".join(data.friends)
                        if data.depends_on:
                            spec += ":" + ",".join(data.depends_on)
                        args.extend(("--module", f"{spec}={module_paths[module]}"))
                    args.extend(("--entry", module_paths[entry_module] / entry_file))
                else:
                    args = [paths[entry_module][0]]
                def build_kotlin(class_dirs, destination):
                    class_args = []
                    for module, directory in class_dirs.items():
                        class_args.extend(("--jvm-class-dir", f"{module}={directory}"))
                    process = run_process([compiler, "build", "--fast", *args, *class_args,
                                           "-o", destination], case_dir, timeout)
                    if process.returncode:
                        return process.stderr or process.stdout
                    return None

                mixed = any(path.suffix == ".java" for files in paths.values() for path in files)
                if mixed:
                    detail = compile_mixed_case(java_compiler, build_kotlin, modules, order, paths,
                                                outputs, jar, libs, timeout)
                else:
                    detail = build_kotlin({}, jar)
                if detail is not None:
                    return Result(name, "compile_fail", detail.strip()[:2000])
                if baseline and not mixed:
                    baseline_jar = case_dir / "baseline.jar"
                    previous = run_process([baseline, "build", "--fast", *args, "-o", baseline_jar],
                                           case_dir, timeout)
                    if (previous.returncode == 0 and baseline_jar.is_file()
                            and baseline_jar.read_bytes() == jar.read_bytes()):
                        return Result(name, "identical_output")

        except subprocess.TimeoutExpired:
            return Result(name, "compile_timeout", f"exceeded {timeout:g}s")
        except RuntimeError as error:
            return Result(name, "compile_fail", str(error))

        actual = None
        if runtime and not any(key in directives for key in (
            "REQUIRES_SEPARATE_PROCESS", "JDK_KIND", "RESULT_OUTPUT_EXTENSION",
        )):
            try:
                status, result = runtime.run(jar, libs, timeout)
                if not status:
                    actual = result
                else:
                    return Result(name, "jvm_fail", result[:2000])
            except (subprocess.TimeoutExpired, RuntimeError):
                # A worker that exits or hangs is rechecked in a separate JVM.
                pass
        if actual is None:
            cp = os.pathsep.join(map(str, [work, jar, *libs]))
            try:
                process = run_process([java, "-Xverify:all", "-cp", cp,
                                       "RustK3BoxRunner", jar, output], case_dir, timeout)
            except subprocess.TimeoutExpired:
                return Result(name, "jvm_timeout", f"exceeded {timeout:g}s")
            if process.returncode:
                detail = (process.stderr or process.stdout).strip()
                if "Caused by: " in detail:
                    detail = detail.split("Caused by: ", 1)[1]
                return Result(name, "jvm_fail", detail[:2000])
            if not output.is_file():
                return Result(name, "jvm_fail", "JVM exited before box() returned")
            actual = output.read_text(encoding="utf-8")
        if actual != expected:
            return Result(name, "wrong_result", f"expected {expected!r}, got {actual!r}")
        return Result(name, "pass")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixtures", nargs="*", help="files or directories relative to compiler/testData/codegen")
    parser.add_argument("--kotlin-root", type=Path, default=ROOT / "kotlin")
    parser.add_argument("--compiler", type=Path, default=ROOT / "rustk3/target/release/k3")
    parser.add_argument("--java", default=shutil.which("java"))
    parser.add_argument("--engine", choices=("rust", "official"), default="rust")
    parser.add_argument("--kotlin-home", type=Path, help="JetBrains distribution for reference and runtime libraries")
    parser.add_argument("--subset", choices=("all", "split", "single"), default="all")
    parser.add_argument("--only-changed-from", type=Path,
                        help="record byte-identical JARs and rerun fixtures whose native output changed")
    parser.add_argument("--reuse-jvm", action="store_true",
                        help="verify in isolated class loaders and use a separate JVM for process-specific fixtures")
    parser.add_argument("--jobs", type=int, default=min(os.cpu_count() or 1, 8))
    parser.add_argument("--timeout", type=float, default=15, help="seconds per compile or JVM invocation")
    parser.add_argument("--report", type=Path, help="write per-fixture results as JSON")
    args = parser.parse_args()
    if args.jobs < 1 or args.timeout <= 0:
        parser.error("--jobs and --timeout must be positive")
    if args.engine == "rust" and not args.compiler.is_file():
        parser.error(f"build rustk3 or supply --compiler ({args.compiler} does not exist)")
    kotlin_home = args.kotlin_home.resolve() if args.kotlin_home else None
    if args.engine == "official" and (kotlin_home is None or not (kotlin_home / "lib/kotlin-compiler.jar").is_file()):
        parser.error("--engine official requires --kotlin-home with the official Kotlin JVM compiler")
    java = shutil.which(args.java) if args.java else None
    if not java:
        parser.error("set --java to a JDK's java executable")
    java = Path(java).resolve()
    javac = java.with_name("javac" + java.suffix)
    if not javac.is_file():
        parser.error(f"{javac} is required to build the box() launcher")

    codegen = (args.kotlin_root / "compiler/testData/codegen").resolve()
    paths = set()
    for selector in args.fixtures or SUITES:
        path = (codegen / selector).resolve()
        if not path.is_relative_to(codegen) or not path.exists():
            parser.error(f"fixture selector does not exist under {codegen}: {selector}")
        paths.update(path.rglob("*.kt") if path.is_dir() else [path])
    if not paths:
        parser.error("no fixtures found")

    compiler = args.compiler.resolve()
    baseline = args.only_changed_from.resolve() if args.only_changed_from else None
    if baseline and (args.engine != "rust" or not baseline.is_file()):
        parser.error("--only-changed-from requires an existing native compiler and --engine rust")
    with tempfile.TemporaryDirectory(prefix="rustk3-box-") as directory:
        work = Path(directory)
        launcher = work / "RustK3BoxRunner.java"
        launcher.write_text(LAUNCHER, encoding="utf-8")
        subprocess.run([javac, "-d", work, launcher], check=True)

        libs = runtime_jars(kotlin_home)
        reference = ReferenceCompiler(java, javac, kotlin_home, work) if args.engine == "official" else None
        java_compiler = None if reference else JavaCompilerPool(java, work)
        runtime = RuntimePool(java, javac, work) if args.reuse_jvm else None

        def check(path):
            return run_case(path, codegen, compiler, reference, java_compiler, java, libs, work,
                            args.timeout, args.subset, baseline, runtime)

        try:
            with ThreadPoolExecutor(max_workers=args.jobs) as executor:
                results = list(executor.map(check, sorted(paths)))
        finally:
            if reference:
                reference.close()
            if java_compiler:
                java_compiler.close()
            if runtime:
                runtime.close()

    totals = Counter(result.status for result in results)
    failures = [result for result in results if result.status not in {"pass", "skip", "identical_output"}]
    displayed = failures if len(results) <= 50 else failures[:10]
    for result in displayed:
        first_line = result.detail.partition("\n")[0]
        print(f"{result.status} {result.path}: {first_line}")
    if len(failures) > len(displayed):
        print(f"{len(failures) - len(displayed)} more failures")
    print(", ".join(f"{status}={count}" for status, count in sorted(totals.items())))
    if args.report:
        args.report.write_text(json.dumps({"totals": totals, "results": [asdict(r) for r in results]}, indent=2)
                               + "\n", encoding="utf-8")
    return 0 if not failures and totals["pass"] + totals["identical_output"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
