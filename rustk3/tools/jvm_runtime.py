"""Run JVM box fixtures in separate class loaders within reusable workers."""

import subprocess
from threading import local

from official_jvm import Worker

SOURCE = r"""
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.jar.JarFile;

public class ReusableBoxRunner {
    public static void main(String[] unused) throws Exception {
        PrintStream protocol = System.out;
        PrintStream errors = System.err;
        System.setOut(errors);
        InputStream requests = System.in;
        System.setIn(InputStream.nullInputStream());
        var reader = new BufferedReader(new InputStreamReader(requests, StandardCharsets.UTF_8));
        for (String line; (line = reader.readLine()) != null; ) {
            var encoded = line.split("\t");
            URL[] classpath = new URL[encoded.length];
            Path jar = null;
            for (int i = 0; i < encoded.length; i++) {
                Path path = Path.of(new String(Base64.getDecoder().decode(encoded[i]), StandardCharsets.UTF_8));
                classpath[i] = path.toUri().toURL();
                if (i == 0) jar = path;
            }
            String result;
            int status;
            var properties = (Properties) System.getProperties().clone();
            var thread = Thread.currentThread();
            var contextLoader = thread.getContextClassLoader();
            Locale locale = Locale.getDefault();
            TimeZone timeZone = TimeZone.getDefault();
            try (var output = new PrintStream(OutputStream.nullOutputStream(), true, StandardCharsets.UTF_8);
                 var classes = new URLClassLoader(classpath, ClassLoader.getPlatformClassLoader());
                 var archive = new JarFile(jar.toFile())) {
                System.setOut(output);
                System.setErr(output);
                thread.setContextClassLoader(classes);
                String entry = archive.getManifest().getMainAttributes().getValue("Main-Class");
                var facade = Class.forName(entry, true, classes);
                result = (String) facade.getDeclaredMethod("box").invoke(null);
                if (result == null) throw new AssertionError("box() returned null");
                status = 0;
            } catch (Throwable error) {
                var stack = new StringWriter();
                var cause = error.getCause();
                (cause == null ? error : cause).printStackTrace(new PrintWriter(stack));
                result = stack.toString();
                status = 1;
            } finally {
                System.setOut(errors);
                System.setErr(errors);
                System.setIn(InputStream.nullInputStream());
                System.setProperties(properties);
                thread.setContextClassLoader(contextLoader);
                Locale.setDefault(locale);
                TimeZone.setDefault(timeZone);
            }
            protocol.println(status + "\t" + Base64.getEncoder().encodeToString(result.getBytes(StandardCharsets.UTF_8)));
            protocol.flush();
        }
    }
}
"""

class RuntimePool:
    def __init__(self, java, javac, work):
        main = work / "ReusableBoxRunner.java"
        main.write_text(SOURCE, encoding="utf-8")
        subprocess.run([javac, "-d", work, main], check=True)
        self.command = [java, "-Xverify:all", "-XX:ActiveProcessorCount=2", "-Xmx384m",
                        "-cp", work, "ReusableBoxRunner"]
        self.thread = local()
        self.workers = []

    def run(self, jar, libs, timeout):
        worker = getattr(self.thread, "worker", None)
        if worker is None or worker.process.poll() is not None:
            worker = Worker(self.command)
            self.workers.append(worker)
            self.thread.worker = worker
        return worker.compile([jar, *libs], timeout)

    def close(self):
        for worker in self.workers:
            worker.close()
