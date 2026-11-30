const std = @import("std");
const Io = std.Io;
const Dir = Io.Dir;
const builtin = @import("builtin");

pub fn getPid() u32 {
    if (builtin.os.tag == .linux) {
        return @intCast(std.os.linux.getpid());
    }
    return 1;
}

pub fn tempDir(env: *const std.process.Environ.Map) []const u8 {
    if (env.get("TMPDIR")) |d| {
        if (d.len > 0) return d;
    }
    return "/tmp";
}

pub fn pathExists(io: Io, path: []const u8) bool {
    Dir.cwd().access(io, path, .{}) catch return false;
    return true;
}

pub fn isFile(io: Io, path: []const u8) bool {
    const st = Dir.cwd().statFile(io, path, .{}) catch return false;
    return st.kind == .file;
}

pub fn isDir(io: Io, path: []const u8) bool {
    const st = Dir.cwd().statFile(io, path, .{}) catch return false;
    return st.kind == .directory;
}

pub fn createDirAll(io: Io, path: []const u8) !void {
    if (path.len == 0) return;
    try Dir.cwd().createDirPath(io, path);
}

pub fn ensureParentDir(io: Io, path: []const u8) !void {
    if (std.fs.path.dirname(path)) |parent| {
        if (parent.len > 0) {
            try createDirAll(io, parent);
        }
    }
}

pub fn readFileAlloc(alloc: std.mem.Allocator, io: Io, path: []const u8) ![]u8 {
    return Dir.cwd().readFileAlloc(io, path, alloc, .unlimited);
}

pub fn writeFile(io: Io, path: []const u8, data: []const u8) !void {
    try Dir.cwd().writeFile(io, .{ .sub_path = path, .data = data });
}

pub fn copyFile(io: Io, src: []const u8, dst: []const u8) !void {
    try Dir.copyFile(Dir.cwd(), src, Dir.cwd(), dst, io, .{ .make_path = true, .replace = true });
}

pub fn renameOrCopy(io: Io, src: []const u8, dst: []const u8) !void {
    try ensureParentDir(io, dst);
    Dir.rename(Dir.cwd(), src, Dir.cwd(), dst, io) catch {
        try copyFile(io, src, dst);
        Dir.cwd().deleteFile(io, src) catch {};
    };
}

pub fn removeFileQuiet(io: Io, path: []const u8) void {
    Dir.cwd().deleteFile(io, path) catch {};
}

pub fn removeTreeQuiet(io: Io, path: []const u8) void {
    Dir.cwd().deleteTree(io, path) catch {};
}

pub fn realPathAlloc(alloc: std.mem.Allocator, io: Io, path: []const u8) ![]u8 {
    return try Dir.cwd().realPathFileAlloc(io, path, alloc);
}

pub fn joinPath(alloc: std.mem.Allocator, parts: []const []const u8) ![]u8 {
    return std.fs.path.join(alloc, parts);
}

pub fn currentDirAlloc(alloc: std.mem.Allocator, io: Io) ![]u8 {
    return try std.process.currentPathAlloc(io, alloc);
}
