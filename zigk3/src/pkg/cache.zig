const std = @import("std");
const fs_util = @import("fs_util.zig");
const sha = @import("sha256.zig");
const toolchain = @import("toolchain.zig");

pub fn buildCacheDir(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) ![]const u8 {
    return try fs_util.joinPath(alloc, &.{ try toolchain.k3HomeDir(alloc, io, env), "cache", "builds" });
}

pub fn runtimeCacheDir(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) ![]const u8 {
    return try fs_util.joinPath(alloc, &.{ try toolchain.k3HomeDir(alloc, io, env), "cache", "runtime" });
}

pub fn computeSourcesHash(
    alloc: std.mem.Allocator,
    io: std.Io,
    sources: []const []const u8,
    extra_tags: []const []const u8,
) ![]u8 {
    var hasher = sha.Sha256.init();
    for (extra_tags) |tag| {
        hasher.update(tag);
        hasher.update("\n");
    }

    const sorted = try alloc.dupe([]const u8, sources);
    std.mem.sort([]const u8, sorted, {}, struct {
        fn lessThan(_: void, a: []const u8, b: []const u8) bool {
            return std.mem.order(u8, a, b) == .lt;
        }
    }.lessThan);

    for (sorted) |path| {
        const content = fs_util.readFileAlloc(alloc, io, path) catch return error.CacheSourceReadFailed;
        hasher.update(path);
        hasher.update("\x00");
        hasher.update(content);
        hasher.update("\x00");
    }
    return hasher.finalizeHex(alloc);
}

pub fn cachedJarLookup(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, hash: []const u8) !?[]const u8 {
    const dir = try buildCacheDir(alloc, io, env);
    const fname = try std.fmt.allocPrint(alloc, "{s}.jar", .{hash});
    const p = try fs_util.joinPath(alloc, &.{ dir, fname });
    if (fs_util.pathExists(io, p)) return p;
    return null;
}

pub fn storeCachedJar(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, hash: []const u8, jar_path: []const u8) ![]const u8 {
    const dir = try buildCacheDir(alloc, io, env);
    try fs_util.createDirAll(io, dir);
    const fname = try std.fmt.allocPrint(alloc, "{s}.jar", .{hash});
    const dest = try fs_util.joinPath(alloc, &.{ dir, fname });
    try fs_util.copyFile(io, jar_path, dest);
    return dest;
}

const ServiceLinesMap = std.StringArrayHashMapUnmanaged(std.ArrayList([]const u8));

pub fn buildFatJar(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    jar_exe: []const u8,
    app_jar: []const u8,
    classpath_jars: []const []const u8,
    main_class: ?[]const u8,
    out_jar: []const u8,
) !void {
    const staging = try std.fmt.allocPrint(alloc, "{s}/k3_fat_{d}", .{ fs_util.tempDir(env), fs_util.getPid() });
    fs_util.removeTreeQuiet(io, staging);
    try fs_util.createDirAll(io, staging);
    defer fs_util.removeTreeQuiet(io, staging);

    var services: ServiceLinesMap = .empty;
    var all_jars: std.ArrayList([]const u8) = .empty;
    try all_jars.appendSlice(alloc, classpath_jars);
    try all_jars.append(alloc, app_jar);

    const merged_root = try fs_util.joinPath(alloc, &.{ staging, "merged" });
    for (all_jars.items) |jar| {
        if (!fs_util.pathExists(io, jar)) continue;
        const unpack = try fs_util.joinPath(alloc, &.{ staging, "unpack" });
        fs_util.removeTreeQuiet(io, unpack);
        try fs_util.createDirAll(io, unpack);

        const res = try std.process.run(alloc, io, .{
            .argv = &.{ jar_exe, "xf", jar },
            .cwd = .{ .path = unpack },
            .environ_map = env,
        });
        if (!res.term.success()) return error.JarExtractFailed;

        try mergeDir(alloc, io, unpack, merged_root, &services);
    }

    try fs_util.createDirAll(io, try fs_util.joinPath(alloc, &.{ merged_root, "META-INF" }));

    if (services.count() > 0) {
        const svc_dir = try fs_util.joinPath(alloc, &.{ merged_root, "META-INF", "services" });
        try fs_util.createDirAll(io, svc_dir);
        var it = services.iterator();
        while (it.next()) |entry| {
            const lines = entry.value_ptr.items;
            std.mem.sort([]const u8, lines, {}, struct {
                fn lessThan(_: void, a: []const u8, b: []const u8) bool {
                    return std.mem.order(u8, a, b) == .lt;
                }
            }.lessThan);
            var out_buf: std.ArrayList(u8) = .empty;
            var prev: ?[]const u8 = null;
            for (lines) |l| {
                if (prev) |p| {
                    if (std.mem.eql(u8, p, l)) continue;
                }
                prev = l;
                try out_buf.appendSlice(alloc, l);
                try out_buf.append(alloc, '\n');
            }
            try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ svc_dir, entry.key_ptr.* }), out_buf.items);
        }
    }

    const manifest_path = try fs_util.joinPath(alloc, &.{ staging, "MANIFEST.MF" });
    var m_buf: std.ArrayList(u8) = .empty;
    try m_buf.appendSlice(alloc, "Manifest-Version: 1.0\nCreated-By: Kotlin3 (k3)\n");
    if (main_class) |mc| {
        const dotted = try alloc.dupe(u8, mc);
        for (dotted) |*c| {
            if (c.* == '/') c.* = '.';
        }
        try m_buf.appendSlice(alloc, "Main-Class: ");
        try m_buf.appendSlice(alloc, dotted);
        try m_buf.append(alloc, '\n');
    }
    try fs_util.writeFile(io, manifest_path, m_buf.items);

    try fs_util.ensureParentDir(io, out_jar);
    const abs_out = if (std.fs.path.isAbsolute(out_jar))
        out_jar
    else blk: {
        const cwd = try fs_util.currentDirAlloc(alloc, io);
        break :blk try fs_util.joinPath(alloc, &.{ cwd, out_jar });
    };

    const res = try std.process.run(alloc, io, .{
        .argv = &.{ jar_exe, "cfm", abs_out, manifest_path, "." },
        .cwd = .{ .path = merged_root },
        .environ_map = env,
    });
    if (!res.term.success()) return error.JarAssembleFailed;
}

fn mergeDir(
    alloc: std.mem.Allocator,
    io: std.Io,
    src: []const u8,
    dst: []const u8,
    services: *ServiceLinesMap,
) !void {
    var dir = try std.Io.Dir.cwd().openDir(io, src, .{ .iterate = true });
    defer dir.close(io);
    var it = dir.iterate();
    while (try it.next(io)) |entry| {
        const path = try fs_util.joinPath(alloc, &.{ src, entry.name });
        const dst_path = try fs_util.joinPath(alloc, &.{ dst, entry.name });

        if (entry.kind == .directory) {
            try fs_util.createDirAll(io, dst_path);
            try mergeDir(alloc, io, path, dst_path, services);
        } else {
            if (std.mem.indexOf(u8, dst_path, "META-INF/services/") != null or
                std.mem.indexOf(u8, dst_path, "META-INF\\services\\") != null)
            {
                if (fs_util.readFileAlloc(alloc, io, path)) |content| {
                    const gop = try services.getOrPut(alloc, try alloc.dupe(u8, entry.name));
                    if (!gop.found_existing) gop.value_ptr.* = .empty;
                    var lines = std.mem.splitScalar(u8, content, '\n');
                    while (lines.next()) |l| {
                        const t = std.mem.trim(u8, l, " \t\r\n");
                        if (t.len > 0 and t[0] != '#') {
                            try gop.value_ptr.append(alloc, t);
                        }
                    }
                } else |_| {}
                continue;
            }
            if ((std.mem.indexOf(u8, dst_path, "META-INF/") != null or std.mem.indexOf(u8, dst_path, "META-INF\\") != null) and
                (std.mem.endsWith(u8, entry.name, ".SF") or
                    std.mem.endsWith(u8, entry.name, ".DSA") or
                    std.mem.endsWith(u8, entry.name, ".RSA") or
                    std.mem.eql(u8, entry.name, "MANIFEST.MF")))
            {
                continue;
            }
            try fs_util.copyFile(io, path, dst_path);
        }
    }
}
