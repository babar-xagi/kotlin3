const std = @import("std");
const builtin = @import("builtin");
const fs_util = @import("fs_util.zig");

pub const ToolchainInfo = struct {
    java_exe: ?[]const u8,
    javac_exe: ?[]const u8,
    jar_exe: ?[]const u8,
    kotlinc_exe: ?[]const u8,
    kotlin_exe: ?[]const u8,
    java_version: ?[]const u8,
    kotlin_version: ?[]const u8,
};

pub fn homeDir(env: *const std.process.Environ.Map) ?[]const u8 {
    if (env.get("HOME")) |h| {
        if (h.len > 0) return h;
    }
    if (env.get("USERPROFILE")) |h| {
        if (h.len > 0) return h;
    }
    return null;
}

pub fn k3HomeDir(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) ![]const u8 {
    if (env.get("K3_HOME")) |kh| {
        const trimmed = std.mem.trim(u8, kh, " \t\r\n");
        if (trimmed.len > 0) return trimmed;
    }
    if (homeDir(env)) |home| {
        const candidate = try fs_util.joinPath(alloc, &.{ home, ".k3" });
        const exists_or_ok = blk: {
            if (fs_util.pathExists(io, candidate)) break :blk true;
            fs_util.createDirAll(io, candidate) catch break :blk false;
            break :blk true;
        };
        if (exists_or_ok) {
            const probe = try fs_util.joinPath(alloc, &.{ candidate, ".write_probe" });
            if (fs_util.writeFile(io, probe, "")) |_| {
                fs_util.removeFileQuiet(io, probe);
                return candidate;
            } else |_| {}
        }
    }
    return try fs_util.joinPath(alloc, &.{ fs_util.tempDir(env), "k3_home" });
}

fn exeName(alloc: std.mem.Allocator, base: []const u8) ![]const u8 {
    if (builtin.os.tag == .windows) {
        return std.fmt.allocPrint(alloc, "{s}.exe", .{base});
    }
    return base;
}

fn scriptName(alloc: std.mem.Allocator, base: []const u8) ![]const u8 {
    if (builtin.os.tag == .windows) {
        return std.fmt.allocPrint(alloc, "{s}.bat", .{base});
    }
    return base;
}

fn findBinary(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    name: []const u8,
    extra_candidates: []const []const u8,
) !?[]const u8 {
    for (extra_candidates) |p| {
        if (fs_util.pathExists(io, p)) return p;
    }

    if (env.get("PATH")) |path_var| {
        const sep: u8 = if (builtin.os.tag == .windows) ';' else ':';
        var it = std.mem.splitScalar(u8, path_var, sep);
        while (it.next()) |dir| {
            if (dir.len == 0) continue;
            const candidate = try fs_util.joinPath(alloc, &.{ dir, name });
            if (fs_util.pathExists(io, candidate)) return candidate;
        }
    }

    const check_cmd: []const u8 = if (builtin.os.tag == .windows) "where.exe" else "which";
    if (std.process.run(alloc, io, .{ .argv = &.{ check_cmd, name }, .environ_map = env })) |res| {
        if (res.term.success()) {
            var lines = std.mem.splitScalar(u8, res.stdout, '\n');
            if (lines.next()) |first| {
                const trimmed = std.mem.trim(u8, first, " \t\r\n");
                if (trimmed.len > 0) return trimmed;
            }
        }
    } else |_| {}

    return null;
}

pub fn findJdkTool(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, tool: []const u8) !?[]const u8 {
    const bin = try exeName(alloc, tool);
    var candidates: std.ArrayList([]const u8) = .empty;
    if (env.get("JAVA_HOME")) |jh| {
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ jh, "bin", bin }));
    }
    const k3h = try k3HomeDir(alloc, io, env);
    try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ k3h, "toolchains", "jdk", "bin", bin }));
    if (homeDir(env)) |h| {
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".local", "opt", "jdk", "bin", bin }));
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".local", "bin", bin }));
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".sdkman", "candidates", "java", "current", "bin", bin }));
    }
    if (builtin.os.tag != .windows) {
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ "/usr/lib/jvm/default-java/bin", bin }));
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ "/usr/bin", bin }));
    }
    return findBinary(alloc, io, env, bin, candidates.items);
}

pub fn findKotlinTool(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, tool: []const u8) !?[]const u8 {
    const bin = try scriptName(alloc, tool);
    var candidates: std.ArrayList([]const u8) = .empty;
    if (env.get("KOTLIN_HOME")) |kh| {
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ kh, "bin", bin }));
    }
    const k3h = try k3HomeDir(alloc, io, env);
    try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ k3h, "toolchains", "kotlinc", "bin", bin }));
    if (homeDir(env)) |h| {
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".local", "opt", "kotlinc", "bin", bin }));
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".local", "bin", bin }));
        try candidates.append(alloc, try fs_util.joinPath(alloc, &.{ h, ".sdkman", "candidates", "kotlin", "current", "bin", bin }));
    }
    return findBinary(alloc, io, env, bin, candidates.items);
}

pub fn javaHomeFor(alloc: std.mem.Allocator, io: std.Io, java_exe: []const u8) ?[]const u8 {
    const canonical = fs_util.realPathAlloc(alloc, io, java_exe) catch java_exe;
    const bin_dir = std.fs.path.dirname(canonical) orelse return null;
    return std.fs.path.dirname(bin_dir);
}

fn readJavaReleaseFile(alloc: std.mem.Allocator, io: std.Io, java_exe: []const u8) ?[]const u8 {
    const jh = javaHomeFor(alloc, io, java_exe) orelse return null;
    const rel_path = fs_util.joinPath(alloc, &.{ jh, "release" }) catch return null;
    const content = fs_util.readFileAlloc(alloc, io, rel_path) catch return null;
    var lines = std.mem.splitScalar(u8, content, '\n');
    while (lines.next()) |line| {
        const trimmed = std.mem.trim(u8, line, " \t\r\n");
        if (std.mem.startsWith(u8, trimmed, "JAVA_RUNTIME_VERSION=")) {
            const v = std.mem.trim(u8, trimmed["JAVA_RUNTIME_VERSION=".len..], " \t\r\n\"");
            if (v.len > 0) {
                return std.fmt.allocPrint(alloc, "Temurin {s}", .{v}) catch null;
            }
        }
    }
    return null;
}

fn readKotlinBuildFile(alloc: std.mem.Allocator, io: std.Io, kotlinc_exe: []const u8) ?[]const u8 {
    const canonical = fs_util.realPathAlloc(alloc, io, kotlinc_exe) catch kotlinc_exe;
    const bin_dir = std.fs.path.dirname(canonical) orelse return null;
    const kh = std.fs.path.dirname(bin_dir) orelse return null;
    const build_txt = fs_util.joinPath(alloc, &.{ kh, "build.txt" }) catch return null;
    const ver = fs_util.readFileAlloc(alloc, io, build_txt) catch return null;
    const trimmed = std.mem.trim(u8, ver, " \t\r\n");
    if (trimmed.len == 0) return null;
    return trimmed;
}

pub fn detectToolchainFast(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) !ToolchainInfo {
    const java_exe = try findJdkTool(alloc, io, env, "java");
    const javac_exe = try findJdkTool(alloc, io, env, "javac");
    const jar_exe = try findJdkTool(alloc, io, env, "jar");
    const kotlinc_exe = try findKotlinTool(alloc, io, env, "kotlinc");
    const kotlin_exe = try findKotlinTool(alloc, io, env, "kotlin");

    const java_version = if (java_exe) |je| readJavaReleaseFile(alloc, io, je) else null;
    const kotlin_version = if (kotlinc_exe) |ke| readKotlinBuildFile(alloc, io, ke) else null;

    return .{
        .java_exe = java_exe,
        .javac_exe = javac_exe,
        .jar_exe = jar_exe,
        .kotlinc_exe = kotlinc_exe,
        .kotlin_exe = kotlin_exe,
        .java_version = java_version,
        .kotlin_version = kotlin_version,
    };
}

pub fn detectToolchain(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) !ToolchainInfo {
    var info = try detectToolchainFast(alloc, io, env);

    if (info.java_version == null) {
        if (info.java_exe) |j| {
            if (std.process.run(alloc, io, .{ .argv = &.{ j, "-version" }, .environ_map = env })) |res| {
                const combined = try std.fmt.allocPrint(alloc, "{s}\n{s}", .{ res.stdout, res.stderr });
                var lines = std.mem.splitScalar(u8, combined, '\n');
                while (lines.next()) |line| {
                    const t = std.mem.trim(u8, line, " \t\r\n");
                    if (t.len > 0) {
                        info.java_version = t;
                        break;
                    }
                }
            } else |_| {}
        }
    }

    if (info.kotlin_version == null) {
        if (info.kotlinc_exe) |k| {
            var child_env = try env.clone(alloc);
            if (info.java_exe) |j| {
                if (javaHomeFor(alloc, io, j)) |jh| {
                    try child_env.put("JAVA_HOME", jh);
                }
            }
            if (std.process.run(alloc, io, .{ .argv = &.{ k, "-version" }, .environ_map = &child_env })) |res| {
                const combined = try std.fmt.allocPrint(alloc, "{s}\n{s}", .{ res.stdout, res.stderr });
                var lines = std.mem.splitScalar(u8, combined, '\n');
                while (lines.next()) |line| {
                    const t = std.mem.trim(u8, line, " \t\r\n");
                    if (t.len > 0) {
                        var toks = std.mem.tokenizeAny(u8, t, " \t");
                        var ver: []const u8 = t;
                        while (toks.next()) |tok| {
                            if (tok.len > 0 and std.ascii.isDigit(tok[0]) and std.mem.indexOfScalar(u8, tok, '.') != null) {
                                ver = tok;
                                break;
                            }
                        }
                        info.kotlin_version = ver;
                        break;
                    }
                }
            } else |_| {}
        }
    }

    return info;
}
