const std = @import("std");
const builtin = @import("builtin");
const syntax = @import("syntax");
const fir = @import("fir");
const ir = @import("ir");
const jvm = @import("jvm");
const pkg = @import("pkg");
const runner = @import("runner.zig");
const fs_util = pkg.fs_util;

const K3_VERSION = "0.8.0";

fn printHelp(w: *std.Io.Writer) !void {
    try w.writeAll(
        \\Fast, zero-Gradle, zero-Maven Kotlin CLI, package manager, and runtime in Zig & Kotlin
        \\
        \\Usage: k3 <COMMAND>
        \\
        \\Commands:
        \\  init       Initialize a new Kotlin3 project (k3.toml, src/Main.kt, tests/MainTest.kt)
        \\  add        Add a Maven Central dependency (e.g. group:artifact or group:artifact:version)
        \\  remove     Remove a dependency from k3.toml and refresh k3.lock
        \\  sync       Resolve and sync dependencies from k3.toml and k3.lock into global cache
        \\  run        Compile and execute a Kotlin file, project (k3.toml), or named script
        \\  build      Build a runnable JAR (or self-contained --fat uber-JAR)
        \\  test       Discover and run Kotlin tests (tests/**/*.kt) using k3.test
        \\  check      Fast syntax and K2 FIR semantic type-checking (use --strict for kotlinc check)
        \\  ir         Lower Kotlin AST into Universal Backend IR
        \\  parse      Parse Kotlin source file into AST
        \\  lex        Tokenize and inspect Kotlin source file
        \\  toolchain  Inspect or install JDK & latest Kotlin compiler toolchains
        \\  cache      Inspect or clean the global k3 dependency & build cache
        \\  info       Show project manifest, dependencies, and active toolchain summary
        \\  help       Print this message
        \\
        \\Options:
        \\  -h, --help     Print help
        \\  -V, --version  Print version
        \\
    );
}

pub fn main(init: std.process.Init) u8 {
    const alloc = init.arena.allocator();
    const io = init.io;
    const env = init.environ_map;
    const args = init.minimal.args.toSlice(alloc) catch return 1;

    var stdout_buf: [4096]u8 = undefined;
    var stdout_w = std.Io.File.Writer.init(.stdout(), io, &stdout_buf);
    const out = &stdout_w.interface;

    var stderr_buf: [4096]u8 = undefined;
    var stderr_w = std.Io.File.Writer.init(.stderr(), io, &stderr_buf);
    const err_out = &stderr_w.interface;

    var ctx = runner.RunnerContext{
        .alloc = alloc,
        .io = io,
        .env = env,
    };

    const code = dispatch(&ctx, args[1..], out, err_out) catch |err| blk: {
        if (err == error.ChildFailed) {
            break :blk if (ctx.child_exit_code == 0) @as(u8, 1) else ctx.child_exit_code;
        }
        if (ctx.err_msg) |msg| {
            err_out.print("❌ {s}\n", .{msg}) catch {};
        } else {
            err_out.print("❌ {t}\n", .{err}) catch {};
        }
        break :blk @as(u8, 1);
    };

    out.flush() catch {};
    err_out.flush() catch {};
    return code;
}

fn modeFromFlags(fast: bool, kotlinc: bool) runner.CompilerMode {
    if (fast) return .fast;
    if (kotlinc) return .kotlinc;
    return .auto;
}

fn dispatch(
    ctx: *runner.RunnerContext,
    args: []const []const u8,
    out: *std.Io.Writer,
    err_out: *std.Io.Writer,
) !u8 {
    const alloc = ctx.alloc;
    const io = ctx.io;
    const env = ctx.env;

    if (args.len == 0 or std.mem.eql(u8, args[0], "-h") or std.mem.eql(u8, args[0], "--help") or std.mem.eql(u8, args[0], "help")) {
        try printHelp(out);
        return 0;
    }
    if (std.mem.eql(u8, args[0], "-V") or std.mem.eql(u8, args[0], "--version")) {
        try out.print("k3 {s}\n", .{K3_VERSION});
        return 0;
    }

    const sub = args[0];
    const rest = args[1..];

    if (std.mem.eql(u8, sub, "init")) {
        var dir: ?[]const u8 = null;
        var name: ?[]const u8 = null;
        var i: usize = 0;
        while (i < rest.len) : (i += 1) {
            if (std.mem.eql(u8, rest[i], "--name") and i + 1 < rest.len) {
                i += 1;
                name = rest[i];
            } else if (!std.mem.startsWith(u8, rest[i], "-")) {
                dir = rest[i];
            }
        }
        const target_dir = dir orelse ".";
        if (!fs_util.pathExists(io, target_dir)) {
            fs_util.createDirAll(io, target_dir) catch |e| return ctx.failFmt("[E0010] {t}", .{e});
        }
        const tc = try pkg.detectToolchain(alloc, io, env);
        const kotlin_ver = if (tc.kotlin_version) |kv| (if (kv.len > 0) kv else "2.4.21") else "2.4.21";
        const manifest = pkg.initProject(alloc, io, target_dir, name, kotlin_ver) catch |e| {
            return ctx.failFmt("Failed initializing project: {t}", .{e});
        };
        try out.print("✓ Initialized Kotlin3 project '{s}' in {s}\n", .{ manifest.package.name, target_dir });
        try out.print("  Manifest: k3.toml (Kotlin {s})\n", .{manifest.package.kotlin});
        try out.print("  Entry:    {s}\n", .{manifest.package.entry});
        try out.writeAll("  Next:     k3 run   |   k3 test   |   k3 add <group:artifact>\n");
        return 0;
    }

    if (std.mem.eql(u8, sub, "add")) {
        var coord_opt: ?[]const u8 = null;
        var dev = false;
        for (rest) |a| {
            if (std.mem.eql(u8, a, "--dev")) dev = true else if (!std.mem.startsWith(u8, a, "-")) coord_opt = a;
        }
        const coordinate = coord_opt orelse return ctx.fail("Missing dependency coordinate (group:artifact[:version])");
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        const manifest_path = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });
        if (!fs_util.pathExists(io, manifest_path)) return ctx.fail("No k3.toml found in current directory. Run 'k3 init' first.");

        var manifest = try pkg.K3Manifest.load(alloc, io, manifest_path);
        const coord = pkg.MavenCoord.parse(coordinate) catch return ctx.failFmt("Invalid Maven coordinate '{s}'", .{coordinate});
        const key_str = try coord.key(alloc);
        const version = if (coord.version) |v| v else blk: {
            try out.print("Resolving latest version for {s}...\n", .{key_str});
            try out.flush();
            break :blk pkg.maven.resolveLatestVersion(alloc, io, env, coord.group, coord.artifact, manifest.repositories.items) catch {
                return ctx.failFmt("Could not resolve latest version for {s}", .{key_str});
            };
        };
        try manifest.addDependency(key_str, version, dev);
        try manifest.save(io, manifest_path);
        const synced = try pkg.syncProject(alloc, io, env, cwd, true);
        try out.print("✓ Added {s}:{s} ({d} package(s) locked in k3.lock)\n", .{ key_str, version, synced.lock.packages.items.len });
        return 0;
    }

    if (std.mem.eql(u8, sub, "remove")) {
        const coordinate = if (rest.len > 0) rest[0] else return ctx.fail("Missing dependency coordinate (group:artifact)");
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        const manifest_path = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });
        var manifest = try pkg.K3Manifest.load(alloc, io, manifest_path);
        const coord = pkg.MavenCoord.parse(coordinate) catch return ctx.failFmt("Invalid Maven coordinate '{s}'", .{coordinate});
        const key_str = try coord.key(alloc);
        if (!manifest.removeDependency(key_str)) return ctx.failFmt("Dependency '{s}' is not present in k3.toml", .{key_str});
        try manifest.save(io, manifest_path);
        const synced = try pkg.syncProject(alloc, io, env, cwd, true);
        try out.print("✓ Removed {s} ({d} package(s) remaining in k3.lock)\n", .{ key_str, synced.lock.packages.items.len });
        return 0;
    }

    if (std.mem.eql(u8, sub, "sync")) {
        var refresh = false;
        for (rest) |a| if (std.mem.eql(u8, a, "--refresh")) {
            refresh = true;
        };
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        const synced = try pkg.syncProject(alloc, io, env, cwd, refresh);
        try out.print("✓ Synced {d} package(s) into {s}\n", .{ synced.lock.packages.items.len, try pkg.maven.mavenCacheDir(alloc, io, env) });
        return 0;
    }

    if (std.mem.eql(u8, sub, "run")) {
        var target: ?[]const u8 = null;
        var fast = false;
        var kotlinc = false;
        var no_cache = false;
        var prog_args: []const []const u8 = &.{};
        var i: usize = 0;
        while (i < rest.len) : (i += 1) {
            const a = rest[i];
            if (std.mem.eql(u8, a, "--")) {
                prog_args = rest[i + 1 ..];
                break;
            } else if (std.mem.eql(u8, a, "--fast")) {
                fast = true;
            } else if (std.mem.eql(u8, a, "--kotlinc")) {
                kotlinc = true;
            } else if (std.mem.eql(u8, a, "--no-cache")) {
                no_cache = true;
            } else if (!std.mem.startsWith(u8, a, "-") and target == null) {
                target = a;
            }
        }
        const path_opt: ?[]const u8 = if (target) |t|
            (if (fs_util.pathExists(io, t) or std.mem.endsWith(u8, t, ".kt") or std.mem.endsWith(u8, t, ".kts")) t else null)
        else
            null;
        try runner.runTarget(ctx, path_opt, target, modeFromFlags(fast, kotlinc), no_cache, prog_args);
        return 0;
    }

    if (std.mem.eql(u8, sub, "build")) {
        var file: ?[]const u8 = null;
        var output: ?[]const u8 = null;
        var fast = false;
        var kotlinc = false;
        var fat = false;
        var i: usize = 0;
        while (i < rest.len) : (i += 1) {
            const a = rest[i];
            if ((std.mem.eql(u8, a, "-o") or std.mem.eql(u8, a, "--output")) and i + 1 < rest.len) {
                i += 1;
                output = rest[i];
            } else if (std.mem.eql(u8, a, "--fast")) {
                fast = true;
            } else if (std.mem.eql(u8, a, "--kotlinc")) {
                kotlinc = true;
            } else if (std.mem.eql(u8, a, "--fat")) {
                fat = true;
            } else if (!std.mem.startsWith(u8, a, "-") and file == null) {
                file = a;
            }
        }
        const res = try runner.buildTarget(ctx, file, output, modeFromFlags(fast, kotlinc), fat);
        try out.print("✓ Built runnable JAR: {s}\n", .{res.out_path});
        try out.print("  Main Class: {s}\n", .{res.main_class});
        try out.print("  Run with:   java -jar {s}\n", .{res.out_path});
        return 0;
    }

    if (std.mem.eql(u8, sub, "test")) {
        const filter: ?[]const u8 = if (rest.len > 0) rest[0] else null;
        try runner.runTests(ctx, filter);
        return 0;
    }

    if (std.mem.eql(u8, sub, "check")) {
        var target_opt: ?[]const u8 = null;
        var strict = false;
        for (rest) |a| {
            if (std.mem.eql(u8, a, "--strict")) strict = true else if (!std.mem.startsWith(u8, a, "-")) target_opt = a;
        }
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        const project_root: ?[]const u8 = if (target_opt) |p| blk: {
            if (fs_util.isDir(io, p) and fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ p, "k3.toml" }))) break :blk p;
            if (std.fs.path.dirname(p)) |d| {
                if (fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ d, "k3.toml" }))) break :blk d;
                if (std.fs.path.dirname(d)) |gp| {
                    if (fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ gp, "k3.toml" }))) break :blk gp;
                }
            }
            break :blk null;
        } else if (fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" }))) cwd else null;

        const files: []const []const u8 = if (target_opt) |p| blk: {
            if (fs_util.isFile(io, p)) {
                break :blk try alloc.dupe([]const u8, &.{p});
            } else if (fs_util.isDir(io, p)) {
                break :blk try pkg.collectKtFiles(alloc, io, p);
            } else {
                return ctx.failFmt("[E0010] Path not found: {s}", .{p});
            }
        } else if (fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ cwd, "src" }))) blk: {
            break :blk try pkg.collectKtFiles(alloc, io, try fs_util.joinPath(alloc, &.{ cwd, "src" }));
        } else {
            return ctx.fail("Specify a .kt file or run inside a project with src/");
        };

        if (files.len == 0) return ctx.fail("No .kt files found to check");

        var analysis_files: std.ArrayList([]const u8) = .empty;
        try analysis_files.appendSlice(alloc, files);
        if (project_root) |root| {
            for (try pkg.collectKtFiles(alloc, io, try fs_util.joinPath(alloc, &.{ root, "src" }))) |src_f| {
                var exists = false;
                for (analysis_files.items) |af| {
                    if (std.mem.eql(u8, af, src_f)) {
                        exists = true;
                        break;
                    }
                }
                if (!exists) try analysis_files.append(alloc, src_f);
            }
        }

        const ParsedItem = struct { path: []const u8, content: []const u8, kt_ptr: *const syntax.ast.KtFile };
        var parsed: std.ArrayList(ParsedItem) = .empty;
        var ast_refs: std.ArrayList(*const syntax.ast.KtFile) = .empty;
        for (analysis_files.items) |f| {
            const content = fs_util.readFileAlloc(alloc, io, f) catch |e| return ctx.failFmt("[E0010] {t}", .{e});
            const parsed_file = try runner.parseKotlinSource(ctx, content, f);
            const ptr = try alloc.create(syntax.ast.KtFile);
            ptr.* = parsed_file;
            try parsed.append(alloc, .{ .path = f, .content = content, .kt_ptr = ptr });
            try ast_refs.append(alloc, ptr);
        }

        const res = try fir.analyzeFiles(alloc, ast_refs.items);
        const target_count = files.len;
        var total_errors: usize = 0;
        const per_file_has_diags = try alloc.alloc(bool, target_count);
        @memset(per_file_has_diags, false);

        for (res.diagnostics) |id_diag| {
            if (id_diag.file_index >= target_count) continue;
            per_file_has_diags[id_diag.file_index] = true;
            const item = parsed.items[id_diag.file_index];
            try err_out.print("{s}\n", .{try id_diag.diagnostic.formatWithSource(alloc, item.content, item.path)});
            if (id_diag.diagnostic.severity == .err) total_errors += 1;
        }
        for (files, 0..) |f, idx| {
            if (!per_file_has_diags[idx]) {
                try out.print("✓ Type check passed for {s} ({d} top-level declaration(s) verified)\n", .{ f, parsed.items[idx].kt_ptr.declarations.len });
            }
        }
        if (total_errors > 0) return ctx.failFmt("Check failed with {d} error(s)", .{total_errors});

        if (strict) {
            const tc = try pkg.detectToolchain(alloc, io, env);
            const java_exe = tc.java_exe orelse return ctx.fail(runner.jreNotFoundMsg());
            const kotlinc_exe = tc.kotlinc_exe orelse return ctx.fail(runner.kotlincNotFoundMsg());
            var cp: std.ArrayList([]const u8) = .empty;
            var kotlin_ver = tc.kotlin_version orelse "2.4.21";
            if (project_root) |root| {
                const synced = pkg.syncProject(alloc, io, env, root, false) catch return ctx.fail("Failed syncing dependencies");
                kotlin_ver = synced.manifest.package.kotlin;
                try cp.appendSlice(alloc, synced.jars);
            }
            try cp.append(alloc, pkg.ensureRuntimeJar(alloc, io, env, kotlinc_exe, java_exe, kotlin_ver) catch return ctx.fail("Failed building k3-runtime JAR"));
            const tmp = try std.fmt.allocPrint(alloc, "{s}/k3_strict_{d}.jar", .{ fs_util.tempDir(env), fs_util.getPid() });
            try runner.compileWithKotlinc(ctx, kotlinc_exe, java_exe, analysis_files.items, cp.items, tmp);
            fs_util.removeFileQuiet(io, tmp);
            try out.print("✓ Strict kotlinc verification passed ({d} file(s))\n", .{files.len});
        }
        return 0;
    }

    if (std.mem.eql(u8, sub, "ir")) {
        const file = if (rest.len > 0) rest[0] else return ctx.fail("Missing file path");
        const content = fs_util.readFileAlloc(alloc, io, file) catch |e| return ctx.failFmt("[E0010] {t}", .{e});
        const kt_file = try runner.parseKotlinSource(ctx, content, file);
        const ir_file = try ir.compileToLoweredIr(alloc, &kt_file, std.fs.path.basename(file));
        try out.print("✓ Lowered {s} into Universal Backend IR:\n", .{file});
        try out.print("  Package:      {s}\n", .{if (ir_file.package_name.len == 0) "<root>" else ir_file.package_name});
        try out.print("  Declarations: {d}\n", .{ir_file.declarations.items.len});
        try ir.formatIrFile(ir_file, out);
        try out.writeByte('\n');
        return 0;
    }

    if (std.mem.eql(u8, sub, "parse")) {
        const file = if (rest.len > 0) rest[0] else return ctx.fail("Missing file path");
        const content = fs_util.readFileAlloc(alloc, io, file) catch |e| return ctx.failFmt("[E0010] {t}", .{e});
        const kt_file = try runner.parseKotlinSource(ctx, content, file);
        try out.print("Successfully parsed {s}:\n", .{file});
        try out.print("KtFile(declarations={d}, imports={d})\n", .{ kt_file.declarations.len, kt_file.imports.len });
        for (kt_file.declarations) |d| {
            switch (d) {
                .function => |f| try out.print("  fun {s} (params={d})\n", .{ f.name.name, f.value_params.len }),
                .class => |c| try out.print("  class {s} ({s}, members={d})\n", .{ c.name.name, @tagName(c.kind), c.declarations.len }),
                .property => |p| try out.print("  {s} {s}\n", .{ if (p.is_var) "var" else "val", p.name.name }),
            }
        }
        return 0;
    }

    if (std.mem.eql(u8, sub, "lex")) {
        const file = if (rest.len > 0) rest[0] else return ctx.fail("Missing file path");
        const content = fs_util.readFileAlloc(alloc, io, file) catch |e| return ctx.failFmt("[E0010] {t}", .{e});
        var lex = syntax.Lexer.init(content);
        const tokens = lex.tokenize(alloc) catch return ctx.fail("Lexing failed");
        try out.print("Lexed {d} tokens successfully from {s}:\n", .{ tokens.len, file });
        for (tokens) |t| {
            try out.print("  [{d:>4}..{d:<4}] {s:<24} \"{s}\"\n", .{ t.span.start, t.span.end, @tagName(t.kind), t.text });
        }
        return 0;
    }

    if (std.mem.eql(u8, sub, "toolchain")) {
        const action = if (rest.len > 0) rest[0] else "status";
        if (std.mem.eql(u8, action, "status") or std.mem.eql(u8, action, "list")) {
            const tc = try pkg.detectToolchain(alloc, io, env);
            try out.print("Kotlin3 Toolchain Status (k3 {s})\n", .{K3_VERSION});
            try out.print("  k3 home: {s}\n", .{try pkg.k3HomeDir(alloc, io, env)});
            try out.print("  java:    {s} ({s})\n", .{ tc.java_exe orelse "not found", tc.java_version orelse "unknown" });
            try out.print("  javac:   {s}\n", .{tc.javac_exe orelse "not found"});
            try out.print("  kotlinc: {s} ({s})\n", .{ tc.kotlinc_exe orelse "not found", tc.kotlin_version orelse "unknown" });
            return 0;
        } else if (std.mem.eql(u8, action, "install")) {
            try installToolchains(ctx, out);
            return 0;
        } else {
            return ctx.failFmt("Unknown toolchain action '{s}'. Use 'status' or 'install'.", .{action});
        }
    }

    if (std.mem.eql(u8, sub, "cache")) {
        const action = if (rest.len > 0) rest[0] else "status";
        const cache_root = try fs_util.joinPath(alloc, &.{ try pkg.k3HomeDir(alloc, io, env), "cache" });
        if (std.mem.eql(u8, action, "dir")) {
            try out.print("{s}\n", .{cache_root});
            return 0;
        } else if (std.mem.eql(u8, action, "status")) {
            const maven_sz = dirSize(alloc, io, try pkg.maven.mavenCacheDir(alloc, io, env));
            const build_sz = dirSize(alloc, io, try pkg.buildCacheDir(alloc, io, env));
            const rt_sz = dirSize(alloc, io, try pkg.runtimeCacheDir(alloc, io, env));
            try out.print("Kotlin3 Cache ({s})\n", .{cache_root});
            try out.print("  Maven JARs:   {d} KB\n", .{maven_sz / 1024});
            try out.print("  Build cache:  {d} KB\n", .{build_sz / 1024});
            try out.print("  Runtime JARs: {d} KB\n", .{rt_sz / 1024});
            return 0;
        } else if (std.mem.eql(u8, action, "clean")) {
            if (fs_util.pathExists(io, cache_root)) {
                fs_util.removeTreeQuiet(io, cache_root);
            }
            try out.print("✓ Cleared {s}\n", .{cache_root});
            return 0;
        } else {
            return ctx.failFmt("Unknown cache action '{s}'. Use 'dir', 'status', or 'clean'.", .{action});
        }
    }

    if (std.mem.eql(u8, sub, "info")) {
        const tc = try pkg.detectToolchain(alloc, io, env);
        try out.print("Kotlin3 (k3 {s})\n", .{K3_VERSION});
        try out.print("  JDK:     {s}\n", .{tc.java_version orelse "not installed"});
        try out.print("  Kotlin:  {s}\n", .{tc.kotlin_version orelse "not installed"});
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        const mpath = try fs_util.joinPath(alloc, &.{ cwd, "k3.toml" });
        if (fs_util.pathExists(io, mpath)) {
            const manifest = try pkg.K3Manifest.load(alloc, io, mpath);
            try out.print("  Project: {s} v{s} (entry: {s})\n", .{ manifest.package.name, manifest.package.version, manifest.package.entry });
            try out.print("  Deps:    {d} direct\n", .{manifest.dependencies.count() + manifest.dev_dependencies.count()});
            if (pkg.K3Lockfile.load(alloc, io, try fs_util.joinPath(alloc, &.{ cwd, "k3.lock" }))) |lock| {
                try out.print("  Locked:  {d} package(s)\n", .{lock.packages.items.len});
            } else |_| {}
        } else {
            try out.writeAll("  Project: none (no k3.toml in current directory)\n");
        }
        return 0;
    }

    return ctx.failFmt("Unknown subcommand '{s}'. Run 'k3 --help' for usage.", .{sub});
}

fn dirSize(alloc: std.mem.Allocator, io: std.Io, path: []const u8) u64 {
    var dir = std.Io.Dir.cwd().openDir(io, path, .{ .iterate = true }) catch return 0;
    defer dir.close(io);
    var total: u64 = 0;
    var it = dir.iterate();
    while (it.next(io) catch null) |entry| {
        const sub = fs_util.joinPath(alloc, &.{ path, entry.name }) catch continue;
        if (entry.kind == .directory) {
            total += dirSize(alloc, io, sub);
        } else if (entry.kind == .file) {
            const st = std.Io.Dir.cwd().statFile(io, sub, .{}) catch continue;
            total += st.size;
        }
    }
    return total;
}

fn installToolchains(ctx: *runner.RunnerContext, out: *std.Io.Writer) !void {
    if (builtin.os.tag == .windows) {
        return ctx.fail("Automatic toolchain install is currently implemented for Linux/macOS shells; install JDK 25 & Kotlin 2.4+ and add to PATH.");
    }
    const tool_dir = try fs_util.joinPath(ctx.alloc, &.{ try pkg.k3HomeDir(ctx.alloc, ctx.io, ctx.env), "toolchains" });
    const jdk_dir = try fs_util.joinPath(ctx.alloc, &.{ tool_dir, "jdk" });
    const kc_dir = try fs_util.joinPath(ctx.alloc, &.{ tool_dir, "kotlinc" });
    try fs_util.createDirAll(ctx.io, tool_dir);

    try out.print("--> Installing OpenJDK 25 & latest Kotlin into {s}...\n", .{tool_dir});
    try out.flush();

    const script = try std.fmt.allocPrint(ctx.alloc,
        \\set -euo pipefail
        \\mkdir -p "{s}"
        \\KOTLIN_URL=$(curl -fsSL https://api.github.com/repos/JetBrains/kotlin/releases/latest | python3 -c 'import sys,json; d=json.load(sys.stdin); print(next(a["browser_download_url"] for a in d["assets"] if a["name"].startswith("kotlin-compiler-") and a["name"].endswith(".zip")))')
        \\JDK_URL=$(curl -fsSL "https://api.adoptium.net/v3/assets/latest/25/hotspot?architecture=x64&image_type=jdk&os=linux" | python3 -c 'import sys,json; d=json.load(sys.stdin); print(d[0]["binary"]["package"]["link"])')
        \\curl -fL -o /tmp/k3_jdk.tar.gz "$JDK_URL"
        \\rm -rf "{s}" && mkdir -p "{s}"
        \\tar -xzf /tmp/k3_jdk.tar.gz -C "{s}" --strip-components=1
        \\curl -fL -o /tmp/k3_kotlin.zip "$KOTLIN_URL"
        \\rm -rf /tmp/k3_kc_ext && unzip -q /tmp/k3_kotlin.zip -d /tmp/k3_kc_ext
        \\rm -rf "{s}" && mv /tmp/k3_kc_ext/kotlinc "{s}"
        \\rm -rf /tmp/k3_kc_ext /tmp/k3_jdk.tar.gz /tmp/k3_kotlin.zip
    , .{ tool_dir, jdk_dir, jdk_dir, jdk_dir, kc_dir, kc_dir });

    var child = try std.process.spawn(ctx.io, .{
        .argv = &.{ "bash", "-c", script },
        .stdin = .inherit,
        .stdout = .inherit,
        .stderr = .inherit,
        .environ_map = ctx.env,
    });
    const term = try child.wait(ctx.io);
    if (!term.success()) return ctx.fail("Toolchain installer script returned non-zero exit code");
    try out.print("✓ Installed JDK and Kotlin into {s}\n", .{tool_dir});
}
