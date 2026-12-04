const std = @import("std");
const syntax = @import("syntax");
const ast = syntax.ast;
const fir = @import("fir");
const jvm = @import("jvm");
const pkg = @import("pkg");
const fs_util = pkg.fs_util;

pub const CompilerMode = enum {
    auto,
    fast,
    kotlinc,
};

pub const RunnerContext = struct {
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    err_msg: ?[]const u8 = null,
    child_exit_code: u8 = 0,

    pub fn fail(self: *RunnerContext, msg: []const u8) anyerror {
        self.err_msg = msg;
        return error.RunnerError;
    }

    pub fn failFmt(self: *RunnerContext, comptime fmt_str: []const u8, args: anytype) anyerror {
        self.err_msg = std.fmt.allocPrint(self.alloc, fmt_str, args) catch "runner error";
        return error.RunnerError;
    }
};

pub fn jreNotFoundMsg() []const u8 {
    return "[E0030] Java Runtime Environment (JRE) Not Found: 'java' could not be located.\n\nFix: Run 'k3 toolchain install' or set JAVA_HOME / install OpenJDK 21+.";
}

pub fn kotlincNotFoundMsg() []const u8 {
    return "[E0031] Kotlin Compiler (kotlinc) Not Found: 'kotlinc' could not be located.\n\nFix: Run 'k3 toolchain install' or install Kotlin 2.4+ and add it to PATH.";
}

fn spawnInherit(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    argv: []const []const u8,
) !u8 {
    _ = alloc;
    var child = try std.process.spawn(io, .{
        .argv = argv,
        .stdin = .inherit,
        .stdout = .inherit,
        .stderr = .inherit,
        .environ_map = env,
    });
    const term = try child.wait(io);
    return switch (term) {
        .exited => |c| c,
        else => 1,
    };
}

pub fn runTarget(
    ctx: *RunnerContext,
    target: ?[]const u8,
    script_or_file: ?[]const u8,
    mode: CompilerMode,
    no_cache: bool,
    program_args: []const []const u8,
) !void {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;
    const tc = try pkg.detectToolchainFast(alloc, io, env);
    const cwd = try fs_util.currentDirAlloc(alloc, io);
    const manifest_path = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });
    const has_manifest = fs_util.pathExists(io, manifest_path);

    // 1. Named script in k3.toml [scripts]
    if (script_or_file) |name| {
        if (has_manifest and !fs_util.pathExists(io, name)) {
            const manifest = pkg.K3Manifest.load(alloc, io, manifest_path) catch return ctx.failFmt("Failed loading {s}", .{manifest_path});
            if (manifest.scripts.get(name)) |script_val| {
                const script_path = try fs_util.joinPath(alloc, &.{ cwd, script_val });
                if (fs_util.pathExists(io, script_path)) {
                    return runSingleFile(ctx, script_path, mode, no_cache, program_args, tc);
                }
                const code = spawnInherit(alloc, io, env, &.{ "sh", "-c", script_val }) catch {
                    return ctx.failFmt("Failed executing script '{s}'", .{name});
                };
                if (code != 0) {
                    ctx.child_exit_code = code;
                    return error.ChildFailed;
                }
                return;
            }
        }
    }

    // 2. Explicit file argument
    if (target) |file| {
        if (has_manifest and std.mem.startsWith(u8, file, "src")) {
            return runProject(ctx, cwd, file, mode, no_cache, program_args, tc);
        }
        return runSingleFile(ctx, file, mode, no_cache, program_args, tc);
    }

    // 3. Project run via k3.toml
    if (has_manifest) {
        return runProject(ctx, cwd, null, mode, no_cache, program_args, tc);
    }

    return ctx.fail("No file specified and no k3.toml found in current directory. Try 'k3 init' or 'k3 run <file.kt>'.");
}

fn runSingleFile(
    ctx: *RunnerContext,
    file: []const u8,
    mode: CompilerMode,
    no_cache: bool,
    program_args: []const []const u8,
    tc: pkg.ToolchainInfo,
) anyerror!void {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;

    if (!fs_util.pathExists(io, file)) {
        return ctx.failFmt("[E0010] Source file not found: {s}", .{file});
    }
    const content = fs_util.readFileAlloc(alloc, io, file) catch |e| {
        return ctx.failFmt("[E0010] {t}", .{e});
    };
    const kt_file = try parseKotlinSource(ctx, content, file);

    const use_fast = switch (mode) {
        .fast => true,
        .kotlinc => false,
        .auto => isFastJvmCompatible(&kt_file),
    };

    const java_exe = tc.java_exe orelse return ctx.fail(jreNotFoundMsg());
    const tdir = fs_util.tempDir(env);
    const pid = fs_util.getPid();

    if (use_fast) {
        const hash = pkg.computeSourcesHash(alloc, io, &.{file}, &.{"fast-v0.8.0"}) catch {
            return ctx.fail("Failed hashing source file");
        };
        const jar_path = if (!no_cache) blk: {
            if (try pkg.cachedJarLookup(alloc, io, env, hash)) |cached| break :blk cached;
            const bytes = try buildFastJarBytes(ctx, &kt_file, content, file);
            const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_fast_{d}_{s}.jar", .{ tdir, pid, hash[0..8] });
            try fs_util.writeFile(io, tmp, bytes);
            const cached = try pkg.storeCachedJar(alloc, io, env, hash, tmp);
            fs_util.removeFileQuiet(io, tmp);
            break :blk cached;
        } else blk: {
            const bytes = try buildFastJarBytes(ctx, &kt_file, content, file);
            const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_fast_{d}.jar", .{ tdir, pid });
            try fs_util.writeFile(io, tmp, bytes);
            break :blk tmp;
        };

        var argv: std.ArrayList([]const u8) = .empty;
        try argv.appendSlice(alloc, &.{ java_exe, "-jar", jar_path });
        try argv.appendSlice(alloc, program_args);
        const code = spawnInherit(alloc, io, env, argv.items) catch |e| {
            return ctx.failFmt("Failed running java: {t}", .{e});
        };
        if (no_cache) fs_util.removeFileQuiet(io, jar_path);
        if (code != 0) {
            ctx.child_exit_code = code;
            return error.ChildFailed;
        }
        return;
    }

    // Kotlinc path
    const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(kotlincNotFoundMsg());
    const kotlin_ver = tc.kotlin_version orelse "2.4.21";
    const rt_jar = pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, tc.java_exe, kotlin_ver) catch {
        return ctx.fail("Failed building k3-runtime JAR");
    };
    const hash = pkg.computeSourcesHash(alloc, io, &.{file}, &.{ "kotlinc", tc.kotlin_version orelse "unknown" }) catch {
        return ctx.fail("Failed hashing source file");
    };

    const jar_path = if (!no_cache) blk: {
        if (try pkg.cachedJarLookup(alloc, io, env, hash)) |cached| break :blk cached;
        const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_kc_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, &.{file}, &.{rt_jar}, tmp);
        const cached = try pkg.storeCachedJar(alloc, io, env, hash, tmp);
        fs_util.removeFileQuiet(io, tmp);
        break :blk cached;
    } else blk: {
        const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_kc_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, &.{file}, &.{rt_jar}, tmp);
        break :blk tmp;
    };

    const main_class = try inferMainClass(alloc, file, &kt_file);
    var cp_list: std.ArrayList([]const u8) = .empty;
    try cp_list.appendSlice(alloc, &.{ jar_path, rt_jar });
    try cp_list.appendSlice(alloc, try kotlinStdlibJars(alloc, io, kotlinc_exe));
    const cp = try joinClasspath(alloc, cp_list.items);

    var argv: std.ArrayList([]const u8) = .empty;
    try argv.appendSlice(alloc, &.{ java_exe, "-cp", cp, main_class });
    try argv.appendSlice(alloc, program_args);
    const code = spawnInherit(alloc, io, env, argv.items) catch |e| {
        return ctx.failFmt("Failed running java: {t}", .{e});
    };
    if (no_cache) fs_util.removeFileQuiet(io, jar_path);
    if (code != 0) {
        ctx.child_exit_code = code;
        return error.ChildFailed;
    }
}

pub fn runProject(
    ctx: *RunnerContext,
    project_dir: []const u8,
    entry_override: ?[]const u8,
    mode: CompilerMode,
    no_cache: bool,
    program_args: []const []const u8,
    tc: pkg.ToolchainInfo,
) anyerror!void {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;

    const synced = pkg.syncProject(alloc, io, env, project_dir, false) catch {
        return ctx.fail("Failed syncing project dependencies");
    };
    const manifest = synced.manifest;
    const lock = synced.lock;

    const src_dir = try fs_util.joinPath(alloc, &.{ project_dir, "src" });
    var sources_list: std.ArrayList([]const u8) = .empty;
    try sources_list.appendSlice(alloc, try pkg.collectKtFiles(alloc, io, src_dir));
    const entry_path = if (entry_override) |eo| eo else try fs_util.joinPath(alloc, &.{ project_dir, manifest.package.entry });

    if (sources_list.items.len == 0 and fs_util.pathExists(io, entry_path)) {
        try sources_list.append(alloc, entry_path);
    }
    if (sources_list.items.len == 0) {
        return ctx.failFmt("No Kotlin source files found in {s}", .{src_dir});
    }

    if (sources_list.items.len == 1 and synced.jars.len == 0 and mode != .kotlinc) {
        if (fs_util.readFileAlloc(alloc, io, sources_list.items[0])) |content| {
            var lex = syntax.Lexer.init(content);
            if (lex.tokenize(alloc)) |toks| {
                var p = syntax.Parser.init(alloc, toks, @intCast(content.len));
                if (p.parseFile()) |parsed_ast| {
                    if (mode == .fast or isFastJvmCompatible(&parsed_ast)) {
                        return runSingleFile(ctx, sources_list.items[0], .fast, no_cache, program_args, tc);
                    }
                } else |_| {}
            } else |_| {}
        } else |_| {}
    }

    const java_exe = tc.java_exe orelse return ctx.fail(jreNotFoundMsg());
    const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(kotlincNotFoundMsg());
    const rt_jar = pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, tc.java_exe, manifest.package.kotlin) catch {
        return ctx.fail("Failed compiling Kotlin runtime");
    };

    var dep_jars: std.ArrayList([]const u8) = .empty;
    try dep_jars.appendSlice(alloc, synced.jars);
    try dep_jars.append(alloc, rt_jar);

    const lock_tag = try lock.toTomlString(alloc);
    const rt_tag = try pkg.runtimeSourcesHash(alloc, manifest.package.kotlin);
    const hash = try pkg.computeSourcesHash(alloc, io, sources_list.items, &.{ "project", lock_tag, rt_tag });

    const tdir = fs_util.tempDir(env);
    const pid = fs_util.getPid();
    const app_jar = if (!no_cache) blk: {
        if (try pkg.cachedJarLookup(alloc, io, env, hash)) |cached| break :blk cached;
        const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_proj_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, sources_list.items, dep_jars.items, tmp);
        const cached = try pkg.storeCachedJar(alloc, io, env, hash, tmp);
        fs_util.removeFileQuiet(io, tmp);
        break :blk cached;
    } else blk: {
        const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_proj_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, sources_list.items, dep_jars.items, tmp);
        break :blk tmp;
    };

    const main_class = if (manifest.package.main_class) |mc| mc else blk: {
        const entry_content = fs_util.readFileAlloc(alloc, io, entry_path) catch return ctx.failFmt("Failed reading {s}", .{entry_path});
        const entry_ast = try parseKotlinSource(ctx, entry_content, entry_path);
        break :blk try inferMainClass(alloc, entry_path, &entry_ast);
    };

    var cp_list: std.ArrayList([]const u8) = .empty;
    try cp_list.append(alloc, app_jar);
    try cp_list.appendSlice(alloc, dep_jars.items);
    try cp_list.appendSlice(alloc, try kotlinStdlibJars(alloc, io, kotlinc_exe));
    const cp = try joinClasspath(alloc, cp_list.items);

    var argv: std.ArrayList([]const u8) = .empty;
    try argv.appendSlice(alloc, &.{ java_exe, "-cp", cp, main_class });
    try argv.appendSlice(alloc, program_args);
    const code = spawnInherit(alloc, io, env, argv.items) catch |e| {
        return ctx.failFmt("Failed executing JVM: {t}", .{e});
    };
    if (no_cache) fs_util.removeFileQuiet(io, app_jar);
    if (code != 0) {
        ctx.child_exit_code = code;
        return error.ChildFailed;
    }
}

pub const BuildResult = struct {
    out_path: []const u8,
    main_class: []const u8,
};

pub fn buildTarget(
    ctx: *RunnerContext,
    file_opt: ?[]const u8,
    output: ?[]const u8,
    mode: CompilerMode,
    fat: bool,
) !BuildResult {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;
    const tc = try pkg.detectToolchainFast(alloc, io, env);
    const cwd = try fs_util.currentDirAlloc(alloc, io);
    const manifest_path = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });
    const tdir = fs_util.tempDir(env);
    const pid = fs_util.getPid();

    if (file_opt == null and fs_util.pathExists(io, manifest_path)) {
        const synced = pkg.syncProject(alloc, io, env, cwd, false) catch return ctx.fail("Failed syncing dependencies");
        const manifest = synced.manifest;
        const src_dir = try fs_util.joinPath(alloc, &.{ cwd, "src" });
        const sources = try pkg.collectKtFiles(alloc, io, src_dir);
        if (sources.len == 0) return ctx.fail("No .kt files found under src/");

        const out_path = output orelse try std.fmt.allocPrint(alloc, "{s}.jar", .{manifest.package.name});
        const entry_path = try fs_util.joinPath(alloc, &.{ cwd, manifest.package.entry });
        const entry_content = fs_util.readFileAlloc(alloc, io, entry_path) catch return ctx.failFmt("Failed reading {s}", .{entry_path});
        const entry_ast = try parseKotlinSource(ctx, entry_content, entry_path);
        const main_class = manifest.package.main_class orelse try inferMainClass(alloc, entry_path, &entry_ast);

        if (sources.len == 1 and synced.jars.len == 0 and !fat and mode != .kotlinc and
            (mode == .fast or isFastJvmCompatible(&entry_ast)))
        {
            const compiled = jvm.compileToJar(alloc, &entry_ast, std.fs.path.basename(sources[0])) catch return ctx.fail("Fast JVM compilation failed");
            try fs_util.ensureParentDir(io, out_path);
            try fs_util.writeFile(io, out_path, compiled.bytes);
            return .{ .out_path = out_path, .main_class = main_class };
        }

        const java_exe = tc.java_exe orelse return ctx.fail(jreNotFoundMsg());
        const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(kotlincNotFoundMsg());
        const jar_exe = tc.jar_exe orelse return ctx.fail("JDK 'jar' tool not found");
        const rt_jar = pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, tc.java_exe, manifest.package.kotlin) catch {
            return ctx.fail("Failed compiling Kotlin runtime");
        };

        var dep_jars: std.ArrayList([]const u8) = .empty;
        try dep_jars.appendSlice(alloc, synced.jars);
        try dep_jars.append(alloc, rt_jar);

        const raw_jar = try std.fmt.allocPrint(alloc, "{s}/k3_build_raw_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, sources, dep_jars.items, raw_jar);

        if (fat) {
            try dep_jars.appendSlice(alloc, try kotlinStdlibJars(alloc, io, kotlinc_exe));
            pkg.buildFatJar(alloc, io, env, jar_exe, raw_jar, dep_jars.items, main_class, out_path) catch {
                fs_util.removeFileQuiet(io, raw_jar);
                return ctx.fail("Failed assembling fat JAR");
            };
            fs_util.removeFileQuiet(io, raw_jar);
        } else {
            try fs_util.renameOrCopy(io, raw_jar, out_path);
        }
        return .{ .out_path = out_path, .main_class = main_class };
    }

    const file = file_opt orelse return ctx.fail("Please pass a .kt file or run inside a k3.toml project");
    const content = fs_util.readFileAlloc(alloc, io, file) catch |e| {
        return ctx.failFmt("[E0010] {t}", .{e});
    };
    const parsed_ast = try parseKotlinSource(ctx, content, file);
    const stem = std.fs.path.stem(file);
    const out_path = output orelse try std.fmt.allocPrint(alloc, "{s}.jar", .{if (stem.len > 0) stem else "app"});

    const use_fast = switch (mode) {
        .fast => true,
        .kotlinc => false,
        .auto => !fat and isFastJvmCompatible(&parsed_ast),
    };

    if (use_fast) {
        const compiled = jvm.compileToJar(alloc, &parsed_ast, std.fs.path.basename(file)) catch return ctx.fail("Fast JVM compilation failed");
        try fs_util.ensureParentDir(io, out_path);
        try fs_util.writeFile(io, out_path, compiled.bytes);
        const dotted = try alloc.dupe(u8, compiled.main_class);
        for (dotted) |*c| {
            if (c.* == '/') c.* = '.';
        }
        return .{ .out_path = out_path, .main_class = dotted };
    }

    const java_exe = tc.java_exe orelse return ctx.fail(jreNotFoundMsg());
    const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(kotlincNotFoundMsg());
    const kotlin_ver = tc.kotlin_version orelse "2.4.21";
    const rt_jar = pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, tc.java_exe, kotlin_ver) catch {
        return ctx.fail("Failed compiling Kotlin runtime");
    };
    const main_class = try inferMainClass(alloc, file, &parsed_ast);

    if (fat) {
        const jar_exe = tc.jar_exe orelse return ctx.fail("JDK 'jar' tool not found");
        const raw_jar = try std.fmt.allocPrint(alloc, "{s}/k3_build_raw_{d}.jar", .{ tdir, pid });
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, &.{file}, &.{rt_jar}, raw_jar);
        var all_deps: std.ArrayList([]const u8) = .empty;
        try all_deps.append(alloc, rt_jar);
        try all_deps.appendSlice(alloc, try kotlinStdlibJars(alloc, io, kotlinc_exe));
        pkg.buildFatJar(alloc, io, env, jar_exe, raw_jar, all_deps.items, main_class, out_path) catch {
            fs_util.removeFileQuiet(io, raw_jar);
            return ctx.fail("Failed assembling fat JAR");
        };
        fs_util.removeFileQuiet(io, raw_jar);
    } else {
        try compileWithKotlinc(ctx, kotlinc_exe, java_exe, &.{file}, &.{rt_jar}, out_path);
    }

    return .{ .out_path = out_path, .main_class = main_class };
}

pub fn runTests(ctx: *RunnerContext, filter: ?[]const u8) !void {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;
    const tc = try pkg.detectToolchainFast(alloc, io, env);
    const java_exe = tc.java_exe orelse return ctx.fail(jreNotFoundMsg());
    const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(kotlincNotFoundMsg());
    const cwd = try fs_util.currentDirAlloc(alloc, io);
    const manifest_path = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });

    var kotlin_ver: []const u8 = "2.4.21";
    var dep_jars: std.ArrayList([]const u8) = .empty;
    var src_files: std.ArrayList([]const u8) = .empty;
    var test_files: std.ArrayList([]const u8) = .empty;

    if (fs_util.pathExists(io, manifest_path)) {
        const synced = pkg.syncProject(alloc, io, env, cwd, false) catch return ctx.fail("Failed syncing dependencies");
        kotlin_ver = synced.manifest.package.kotlin;
        try dep_jars.appendSlice(alloc, synced.jars);
        const src_dir = try fs_util.joinPath(alloc, &.{ cwd, "src" });
        const tests_dir = try fs_util.joinPath(alloc, &.{ cwd, "tests" });
        const entry_path = try fs_util.joinPath(alloc, &.{ cwd, synced.manifest.package.entry });
        for (try pkg.collectKtFiles(alloc, io, src_dir)) |p| {
            if (!std.mem.eql(u8, p, entry_path) or hasNonMainDeclarations(alloc, io, p)) {
                try src_files.append(alloc, p);
            }
        }
        if (filter) |f| {
            if (fs_util.pathExists(io, f)) {
                try test_files.append(alloc, f);
            } else {
                try test_files.appendSlice(alloc, try pkg.collectKtFiles(alloc, io, tests_dir));
            }
        } else {
            try test_files.appendSlice(alloc, try pkg.collectKtFiles(alloc, io, tests_dir));
        }
    } else if (filter) |f| {
        if (fs_util.isDir(io, f)) {
            try test_files.appendSlice(alloc, try pkg.collectKtFiles(alloc, io, f));
        } else {
            try test_files.append(alloc, f);
        }
    } else {
        const tests_dir = try fs_util.joinPath(alloc, &.{ cwd, "tests" });
        try test_files.appendSlice(alloc, try pkg.collectKtFiles(alloc, io, tests_dir));
    }

    if (filter) |f| {
        if (!fs_util.pathExists(io, f)) {
            var filtered: std.ArrayList([]const u8) = .empty;
            for (test_files.items) |tf| {
                if (std.mem.indexOf(u8, tf, f) != null) try filtered.append(alloc, tf);
            }
            test_files = filtered;
        }
    }

    if (test_files.items.len == 0) {
        return ctx.fail("No test files found (expected tests/**/*.kt or explicit test file).");
    }

    const rt_jar = pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, tc.java_exe, kotlin_ver) catch {
        return ctx.fail("Failed compiling Kotlin runtime");
    };
    try dep_jars.append(alloc, rt_jar);

    var all_sources: std.ArrayList([]const u8) = .empty;
    try all_sources.appendSlice(alloc, src_files.items);
    try all_sources.appendSlice(alloc, test_files.items);

    const test_jar = try std.fmt.allocPrint(alloc, "{s}/k3_test_{d}.jar", .{ fs_util.tempDir(env), fs_util.getPid() });
    try compileWithKotlinc(ctx, kotlinc_exe, java_exe, all_sources.items, dep_jars.items, test_jar);
    defer fs_util.removeFileQuiet(io, test_jar);

    var cp_list: std.ArrayList([]const u8) = .empty;
    try cp_list.append(alloc, test_jar);
    try cp_list.appendSlice(alloc, dep_jars.items);
    try cp_list.appendSlice(alloc, try kotlinStdlibJars(alloc, io, kotlinc_exe));
    const cp = try joinClasspath(alloc, cp_list.items);

    var failed: usize = 0;
    for (test_files.items) |tf| {
        const content = fs_util.readFileAlloc(alloc, io, tf) catch return ctx.failFmt("Failed reading {s}", .{tf});
        const parsed_ast = try parseKotlinSource(ctx, content, tf);
        const main_cls = try inferMainClass(alloc, tf, &parsed_ast);
        const code = spawnInherit(alloc, io, env, &.{ java_exe, "-cp", cp, main_cls }) catch |e| {
            return ctx.failFmt("Failed launching test {s}: {t}", .{ tf, e });
        };
        if (code != 0) failed += 1;
    }

    if (failed > 0) {
        return ctx.failFmt("{d} test suite(s) failed", .{failed});
    }
}

fn hasNonMainDeclarations(alloc: std.mem.Allocator, io: std.Io, path: []const u8) bool {
    const content = fs_util.readFileAlloc(alloc, io, path) catch return true;
    var lex = syntax.Lexer.init(content);
    const toks = lex.tokenize(alloc) catch return true;
    var p = syntax.Parser.init(alloc, toks, @intCast(content.len));
    const parsed_ast = p.parseFile() catch return true;
    for (parsed_ast.declarations) |d| {
        if (!(d == .function and std.mem.eql(u8, d.function.name.name, "main"))) return true;
    }
    return false;
}

pub fn parseKotlinSource(ctx: *RunnerContext, content: []const u8, file: []const u8) !ast.KtFile {
    var lexer = syntax.Lexer.init(content);
    const tokens = lexer.tokenize(ctx.alloc) catch {
        if (lexer.last_error) |le| {
            return ctx.failFmt("{s}:{f}: lex error: unrecognized token '{s}'", .{ file, le.span, le.text });
        }
        return ctx.failFmt("{s}: lex error", .{file});
    };
    var parser = syntax.Parser.init(ctx.alloc, tokens, @intCast(content.len));
    return parser.parseFile() catch {
        if (parser.last_error) |pe| {
            return ctx.failFmt("{s}:{f}: syntax error: {s}", .{ file, pe.span, pe.message });
        }
        return ctx.failFmt("{s}: syntax error", .{file});
    };
}

fn buildFastJarBytes(ctx: *RunnerContext, parsed_ast: *const ast.KtFile, content: []const u8, file: []const u8) ![]u8 {
    const res = try fir.analyze(ctx.alloc, parsed_ast);
    var has_errors = false;
    var stderr_buf: [4096]u8 = undefined;
    var stderr_w = std.Io.File.Writer.init(.stderr(), ctx.io, &stderr_buf);
    for (res.diagnostics) |diag| {
        const msg = try diag.formatWithSource(ctx.alloc, content, file);
        try stderr_w.interface.print("{s}\n", .{msg});
        if (diag.severity == .err) has_errors = true;
    }
    try stderr_w.interface.flush();

    if (has_errors) {
        return ctx.failFmt("Compilation aborted due to {d} semantic error(s)", .{res.diagnostics.len});
    }
    const compiled = jvm.compileToJar(ctx.alloc, parsed_ast, std.fs.path.basename(file)) catch {
        return ctx.fail("Fast JVM compilation failed");
    };
    return compiled.bytes;
}

pub fn compileWithKotlinc(
    ctx: *RunnerContext,
    kotlinc_exe: []const u8,
    java_exe: []const u8,
    sources: []const []const u8,
    classpath: []const []const u8,
    out_jar: []const u8,
) !void {
    const alloc = ctx.alloc;
    var child_env = try ctx.env.clone(alloc);
    if (pkg.javaHomeFor(alloc, ctx.io, java_exe)) |jh| {
        try child_env.put("JAVA_HOME", jh);
    }

    var argv: std.ArrayList([]const u8) = .empty;
    try argv.append(alloc, kotlinc_exe);
    try argv.appendSlice(alloc, sources);
    if (classpath.len > 0) {
        try argv.append(alloc, "-cp");
        try argv.append(alloc, try joinClasspath(alloc, classpath));
    }
    try argv.append(alloc, "-d");
    try argv.append(alloc, out_jar);

    const res = std.process.run(alloc, ctx.io, .{
        .argv = argv.items,
        .environ_map = &child_env,
    }) catch |e| {
        return ctx.failFmt("Failed launching kotlinc: {t}", .{e});
    };
    if (!res.term.success()) {
        return ctx.failFmt("kotlinc compilation failed:\n{s}{s}", .{ res.stdout, res.stderr });
    }
}

pub fn isFastJvmCompatible(file: *const ast.KtFile) bool {
    if (file.imports.len > 0) return false;
    var suspend_names: [64][]const u8 = undefined;
    var suspend_count: usize = 0;

    for (file.declarations) |decl| {
        if (decl == .function) {
            for (decl.function.modifiers) |m| {
                if (m == .Suspend and suspend_count < suspend_names.len) {
                    suspend_names[suspend_count] = decl.function.name.name;
                    suspend_count += 1;
                    break;
                }
            }
        } else if (decl == .class) {
            switch (decl.class.kind) {
                .class, .interface, .data_class => {},
                else => return false,
            }
        }
    }
    const suspends = suspend_names[0..suspend_count];

    for (file.declarations) |decl| {
        if (decl == .function) {
            if (decl.function.body) |body| {
                switch (body) {
                    .block => |stmts| {
                        for (stmts) |s| if (!stmtFastCompatible(s, suspends)) return false;
                    },
                    .expression => |e| {
                        if (!exprFastCompatible(e, suspends)) return false;
                    },
                }
            }
        }
    }
    return true;
}

fn containsStr(haystack: []const []const u8, needle: []const u8) bool {
    for (haystack) |h| if (std.mem.eql(u8, h, needle)) return true;
    return false;
}

fn stmtFastCompatible(stmt: ast.Statement, suspend_fns: []const []const u8) bool {
    return switch (stmt) {
        .declaration => |d| switch (d) {
            .property => |p| if (p.initializer) |e| exprFastCompatible(e, suspend_fns) else true,
            else => false,
        },
        .assignment => |a| exprFastCompatible(a.target, suspend_fns) and exprFastCompatible(a.value, suspend_fns),
        .expression => |e| exprFastCompatible(e, suspend_fns),
    };
}

fn exprFastCompatible(expr: *const ast.Expression, suspend_fns: []const []const u8) bool {
    return switch (expr.*) {
        .super, .continue_expr => false,
        .call => |c| blk: {
            if (c.callee.* == .identifier and containsStr(suspend_fns, c.callee.identifier.name)) break :blk false;
            if (!exprFastCompatible(c.callee, suspend_fns)) break :blk false;
            for (c.args) |a| if (!exprFastCompatible(a.value, suspend_fns)) break :blk false;
            if (c.trailing_lambda) |tl| if (!exprFastCompatible(tl, suspend_fns)) break :blk false;
            break :blk true;
        },
        .binary => |b| exprFastCompatible(b.left, suspend_fns) and exprFastCompatible(b.right, suspend_fns),
        .unary => |u| exprFastCompatible(u.expr, suspend_fns),
        .member_access => |m| exprFastCompatible(m.target, suspend_fns),
        .index_access => |ix| blk: {
            if (!exprFastCompatible(ix.target, suspend_fns)) break :blk false;
            for (ix.indices) |i| if (!exprFastCompatible(i, suspend_fns)) break :blk false;
            break :blk true;
        },
        .if_expr => |i| exprFastCompatible(i.condition, suspend_fns) and
            exprFastCompatible(i.then_branch, suspend_fns) and
            (if (i.else_branch) |eb| exprFastCompatible(eb, suspend_fns) else true),
        .when_expr => |w| blk: {
            if (w.subject) |s| if (!exprFastCompatible(s, suspend_fns)) break :blk false;
            for (w.entries) |e| if (!exprFastCompatible(e.body, suspend_fns)) break :blk false;
            break :blk true;
        },
        .block => |b| blk: {
            for (b.statements) |s| if (!stmtFastCompatible(s, suspend_fns)) break :blk false;
            break :blk true;
        },
        .lambda => |l| blk: {
            for (l.body) |s| if (!stmtFastCompatible(s, suspend_fns)) break :blk false;
            break :blk true;
        },
        .return_expr => |r| if (r.value) |v| exprFastCompatible(v, suspend_fns) else true,
        .for_expr => |f| exprFastCompatible(f.iterable, suspend_fns) and exprFastCompatible(f.body, suspend_fns),
        .while_expr => |w| exprFastCompatible(w.condition, suspend_fns) and exprFastCompatible(w.body, suspend_fns),
        .string_template => |st| blk: {
            for (st.parts) |p| if (!exprFastCompatible(p, suspend_fns)) break :blk false;
            break :blk true;
        },
        else => true,
    };
}

pub fn inferMainClass(alloc: std.mem.Allocator, file: []const u8, parsed_ast: *const ast.KtFile) ![]const u8 {
    const stem = std.fs.path.stem(file);
    const base = if (stem.len == 0) "Main" else stem;
    var cap = try alloc.dupe(u8, base);
    if (cap[0] >= 'a' and cap[0] <= 'z') cap[0] -= 32;
    const cls_base = try std.fmt.allocPrint(alloc, "{s}Kt", .{cap});
    if (parsed_ast.package) |p| {
        return std.fmt.allocPrint(alloc, "{s}.{s}", .{ try p.name.toString(alloc), cls_base });
    }
    return cls_base;
}

pub fn kotlinStdlibJars(alloc: std.mem.Allocator, io: std.Io, kotlinc_exe: []const u8) ![]const []const u8 {
    const canonical = fs_util.realPathAlloc(alloc, io, kotlinc_exe) catch kotlinc_exe;
    const bin_dir = std.fs.path.dirname(canonical) orelse return &.{};
    const kh = std.fs.path.dirname(bin_dir) orelse return &.{};
    const lib_dir = try fs_util.joinPath(alloc, &.{ kh, "lib" });
    var jars: std.ArrayList([]const u8) = .empty;
    const names = [_][]const u8{ "kotlin-stdlib.jar", "kotlin-reflect.jar", "annotations-13.0.jar" };
    for (names) |name| {
        const p = try fs_util.joinPath(alloc, &.{ lib_dir, name });
        if (fs_util.pathExists(io, p)) try jars.append(alloc, p);
    }
    return try jars.toOwnedSlice(alloc);
}

pub fn joinClasspath(alloc: std.mem.Allocator, paths: []const []const u8) ![]const u8 {
    const sep: []const u8 = if (@import("builtin").os.tag == .windows) ";" else ":";
    var aw = std.Io.Writer.Allocating.init(alloc);
    for (paths, 0..) |p, i| {
        if (i > 0) try aw.writer.writeAll(sep);
        try aw.writer.writeAll(p);
    }
    return try aw.toOwnedSlice();
}
