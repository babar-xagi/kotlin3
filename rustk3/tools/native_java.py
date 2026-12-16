"""Compile the Java sources of mixed JVM fixtures with the JDK compiler."""

import os
from threading import local

from official_jvm import Worker, dependency_order


JAVA_WORKER = r"""
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import javax.tools.ToolProvider;

public class NativeFixtureJavaWorker {
    public static void main(String[] unused) throws Exception {
        var protocol = System.out;
        System.setOut(System.err);
        var input = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        var compiler = ToolProvider.getSystemJavaCompiler();
        for (String line; (line = input.readLine()) != null; ) {
            var args = line.split("\t", -1);
            for (int i = 0; i < args.length; i++) {
                args[i] = new String(Base64.getDecoder().decode(args[i]), StandardCharsets.UTF_8);
            }
            var buffer = new ByteArrayOutputStream();
            int code;
            try {
                code = compiler.run(null, buffer, buffer, args);
            } catch (RuntimeException error) {
                error.printStackTrace(new PrintStream(buffer, true, StandardCharsets.UTF_8));
                code = 2;
            }
            protocol.println(code + "\t" + Base64.getEncoder().encodeToString(buffer.toByteArray()));
            protocol.flush();
        }
    }
}
"""


class JavaCompilerPool:
    def __init__(self, java, work):
        self.source = work / "NativeFixtureJavaWorker.java"
        self.source.write_text(JAVA_WORKER, encoding="utf-8")
        self.workers = []
        self.thread = local()
        self.command = [java, "-Xmx384m", self.source]

    def close(self):
        for worker in self.workers:
            worker.close()

    def compile(self, sources, output, classpath, timeout):
        worker = getattr(self.thread, "worker", None)
        if worker is None or worker.process.poll() is not None:
            worker = Worker(self.command, "JDK Java compiler")
            self.thread.worker = worker
            self.workers.append(worker)
        output.mkdir(parents=True, exist_ok=False)
        options = ["-proc:none", "-encoding", "UTF-8", "-d", output]
        if classpath:
            options.extend(("-classpath", os.pathsep.join(map(str, classpath))))
        return worker.compile([*options, *sources], timeout)


def compile_mixed_case(pool, build_kotlin, modules, order, paths, outputs, jar, libs, timeout):
    completed = {}
    pending = []

    def compile_java(name, output, extra):
        classpath = [*extra, *libs]
        classpath.extend(completed[dependency] for dependency in dependency_order(modules, name)
                         if dependency in completed)
        return pool.compile(java_sources[name], output, classpath, timeout)

    java_sources = {name: [path for path in paths[name] if path.suffix == ".java"] for name in order}
    for name in order:
        if not java_sources[name]:
            continue
        status, detail = compile_java(name, outputs[name], [])
        if status:
            pending.append(name)
        else:
            completed[name] = outputs[name]

    if pending:
        # A Java declaration may reference Kotlin compiled in the same module.
        # Build the available Kotlin declarations before compiling those sources.
        stub = jar.with_name("preliminary.jar")
        detail = build_kotlin(completed, stub)
        if detail is not None:
            return detail
        for name in pending:
            output = outputs[name].with_name(outputs[name].name + "-resolved")
            status, detail = compile_java(name, output, [stub])
            if status:
                return detail
            completed[name] = output

    return build_kotlin(completed, jar)
