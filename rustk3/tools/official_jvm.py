"""JetBrains CLI worker for comparing JVM box fixtures with the native backend."""

from base64 import b64decode, b64encode
import os
from pathlib import Path
from queue import Empty, Queue
import subprocess
from threading import Thread, local
from zipfile import ZIP_STORED, ZipFile


COMPILER_WORKER = """
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import org.jetbrains.kotlin.cli.jvm.K2JVMCompiler;

public class KotlinReferenceWorker {
    public static void main(String[] unused) throws Exception {
        var protocol = System.out;
        System.setOut(System.err);
        var input = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        for (String line; (line = input.readLine()) != null; ) {
            var args = line.split("\\t");
            for (int i = 0; i < args.length; i++) {
                args[i] = new String(Base64.getDecoder().decode(args[i]), StandardCharsets.UTF_8);
            }
            var buffer = new ByteArrayOutputStream();
            int code;
            try (var output = new PrintStream(buffer, true, StandardCharsets.UTF_8)) {
                try {
                    code = new K2JVMCompiler().exec(output, args).getCode();
                } catch (Throwable error) {
                    error.printStackTrace(output);
                    code = 2;
                }
            }
            protocol.println(code + "\\t" + Base64.getEncoder().encodeToString(buffer.toByteArray()));
            protocol.flush();
        }
    }
}
"""


def runtime_jars(kotlin_home):
    if kotlin_home is None:
        return []
    names = ("kotlin-stdlib", "kotlin-reflect", "kotlin-test", "kotlinx-coroutines-core-jvm")
    library = kotlin_home / "lib"
    return ([library / f"{name}.jar" for name in names if (library / f"{name}.jar").is_file()]
            + sorted(library.glob("annotations-*.jar")))


class Worker:
    def __init__(self, command, label="JetBrains compiler"):
        self.label = label
        self.process = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        self.responses = Queue()
        Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            self.responses.put(line)
        self.responses.put(b"")

    def compile(self, args, timeout):
        try:
            data = b"\t".join(b64encode(os.fsencode(arg)) for arg in args)
            self.process.stdin.write(data + b"\n")
            self.process.stdin.flush()
        except BrokenPipeError:
            raise RuntimeError(f"{self.label} worker exited") from None
        try:
            response = self.responses.get(timeout=timeout)
        except Empty:
            self.close()
            raise subprocess.TimeoutExpired(args, timeout) from None
        if not response:
            raise RuntimeError(f"{self.label} worker exited")
        status, _, detail = response.rstrip(b"\n").partition(b"\t")
        if not status.isdigit():
            self.close()
            raise RuntimeError("JVM worker returned an invalid response")
        return int(status), b64decode(detail).decode("utf-8", "replace")

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.process.stdin.close()
        self.process.stdout.close()


class ReferenceCompiler:
    def __init__(self, java, javac, kotlin_home, work):
        self.javac = javac
        self.home = kotlin_home
        self.runtime = runtime_jars(kotlin_home)
        self.workers = []
        self.thread = local()
        java_source = work / "KotlinReferenceWorker.java"
        java_source.write_text(COMPILER_WORKER, encoding="utf-8")
        compiler_jar = kotlin_home / "lib/kotlin-compiler.jar"
        subprocess.run([javac, "-cp", compiler_jar, "-d", work, java_source], check=True)
        worker_cp = os.pathsep.join((str(work), str(kotlin_home / "lib/*")))
        self.command = [java, "-Xmx768m", "-cp", worker_cp, "KotlinReferenceWorker"]

    def close(self):
        for worker in self.workers:
            worker.close()

    def compile(self, modules, order, paths, jares, entry_class, jar, timeout):
        worker = getattr(self.thread, "worker", None)
        if worker is None or worker.process.poll() is not None:
            worker = Worker(self.command)
            self.thread.worker = worker
            self.workers.append(worker)

        for name in order:
            module = modules[name]
            dependencies = dependency_order(modules, name)[:-1]
            cp = [*self.runtime, *(jares[dependency] for dependency in dependencies)]
            flags = ["-kotlin-home", self.home, "-no-stdlib", "-no-reflect",
                     "-module-name", name, "-d", jares[name]]
            if cp:
                flags.extend(("-classpath", os.pathsep.join(map(str, cp))))
            if module.friends:
                flags.append("-Xfriend-paths=" + ",".join(str(jares[friend]) for friend in module.friends))
            directives = module.directives
            for feature in " ".join(directives.get("LANGUAGE", [])).split():
                if feature.startswith(("+", "-")):
                    flags.append(f"-XXLanguage:{feature}")
            for directive, flag in (("LANGUAGE_VERSION", "-language-version"),
                                    ("API_VERSION", "-api-version"), ("JVM_TARGET", "-jvm-target")):
                if directives.get(directive):
                    flags.extend((flag, directives[directive][-1]))
            if any(path.suffix == ".kt" for path in paths[name]):
                status, detail = worker.compile([*flags, *paths[name]], timeout)
                if status:
                    return detail
            java_sources = [path for path in paths[name] if path.suffix == ".java"]
            if java_sources:
                java_cp = os.pathsep.join(map(str, [jares[name], *cp]))
                result = subprocess.run([self.javac, "-cp", java_cp, "-d", jares[name], *java_sources],
                                        capture_output=True, text=True, timeout=timeout)
                if result.returncode:
                    return result.stderr
        seen = {"META-INF/MANIFEST.MF"}
        with ZipFile(jar, "w", compression=ZIP_STORED) as package:
            package.writestr("META-INF/MANIFEST.MF", f"Manifest-Version: 1.0\r\nMain-Class: {entry_class}\r\n\r\n")
            # As on a JVM classpath, the entry module shadows an earlier
            # dependency when both contain the same binary name.
            for name in reversed(order):
                for path in jares[name].rglob("*"):
                    if not path.is_file():
                        continue
                    relative = path.relative_to(jares[name]).as_posix()
                    if relative in seen:
                        continue
                    seen.add(relative)
                    package.write(path, relative)
        return None


def dependency_order(modules, entry=None):
    ordered = []
    active = set()

    def visit(name):
        if name in ordered:
            return
        if name in active:
            raise ValueError(f"module dependency cycle at {name}")
        if name not in modules:
            raise ValueError(f"unknown module dependency {name}")
        active.add(name)
        for dependency in (*modules[name].dependencies, *modules[name].friends, *modules[name].depends_on):
            visit(dependency)
        active.remove(name)
        ordered.append(name)

    for name in modules if entry is None else [entry]:
        visit(name)
    return ordered
