const std = @import("std");
const embedded = @import("embedded_runtime");
const fs_util = @import("fs_util.zig");
const sha = @import("sha256.zig");
const toolchain = @import("toolchain.zig");

pub const RUNTIME_KT: []const u8 = embedded.runtime_kt;
pub const TEST_KT: []const u8 = embedded.test_kt;

pub fn runtimeSourcesHash(alloc: std.mem.Allocator, kotlin_version: []const u8) ![]u8 {
    var h = sha.Sha256.init();
    h.update(kotlin_version);
    h.update("\x00");
    h.update(RUNTIME_KT);
    h.update("\x00");
    h.update(TEST_KT);
    return h.finalizeHex(alloc);
}

pub fn ensureRuntimeJar(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    kotlinc_exe: []const u8,
    java_exe: ?[]const u8,
    kotlin_version: []const u8,
) ![]const u8 {
    const hash = try runtimeSourcesHash(alloc, kotlin_version);
    const cache_dir = try fs_util.joinPath(alloc, &.{ try toolchain.k3HomeDir(alloc, io, env), "cache", "runtime", hash });
    const jar_path = try fs_util.joinPath(alloc, &.{ cache_dir, "k3-runtime.jar" });

    if (fs_util.isFile(io, jar_path)) return jar_path;
    if (fs_util.isDir(io, jar_path)) fs_util.removeTreeQuiet(io, jar_path);

    const src_dir = try fs_util.joinPath(alloc, &.{ cache_dir, "src" });
    try fs_util.createDirAll(io, src_dir);
    const rt_file = try fs_util.joinPath(alloc, &.{ src_dir, "Runtime.kt" });
    const test_file = try fs_util.joinPath(alloc, &.{ src_dir, "Test.kt" });
    try fs_util.writeFile(io, rt_file, RUNTIME_KT);
    try fs_util.writeFile(io, test_file, TEST_KT);

    const tmp_jar = try fs_util.joinPath(alloc, &.{ cache_dir, "k3-runtime.tmp.jar" });
    var child_env = try env.clone(alloc);
    if (java_exe) |je| {
        if (toolchain.javaHomeFor(alloc, io, je)) |jh| {
            try child_env.put("JAVA_HOME", jh);
        }
    }

    const res = try std.process.run(alloc, io, .{
        .argv = &.{ kotlinc_exe, rt_file, test_file, "-d", tmp_jar },
        .environ_map = &child_env,
    });
    if (!res.term.success()) {
        fs_util.removeFileQuiet(io, tmp_jar);
        return error.RuntimeCompileFailed;
    }

    try fs_util.renameOrCopy(io, tmp_jar, jar_path);
    return jar_path;
}
