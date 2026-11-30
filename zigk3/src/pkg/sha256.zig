const std = @import("std");
const fs_util = @import("fs_util.zig");

pub const Sha256 = struct {
    inner: std.crypto.hash.sha2.Sha256,

    pub fn init() Sha256 {
        return .{ .inner = std.crypto.hash.sha2.Sha256.init(.{}) };
    }

    pub fn update(self: *Sha256, data: []const u8) void {
        self.inner.update(data);
    }

    pub fn finalizeHex(self: *Sha256, alloc: std.mem.Allocator) ![]u8 {
        var digest: [32]u8 = undefined;
        self.inner.final(&digest);
        const hex = std.fmt.bytesToHex(digest, .lower);
        return alloc.dupe(u8, &hex);
    }
};

pub fn sha256Bytes(alloc: std.mem.Allocator, data: []const u8) ![]u8 {
    var digest: [32]u8 = undefined;
    std.crypto.hash.sha2.Sha256.hash(data, &digest, .{});
    const hex = std.fmt.bytesToHex(digest, .lower);
    return alloc.dupe(u8, &hex);
}

pub fn sha256File(alloc: std.mem.Allocator, io: std.Io, path: []const u8) ![]u8 {
    var file = try std.Io.Dir.cwd().openFile(io, path, .{});
    defer file.close(io);
    var h = Sha256.init();
    var buf: [16384]u8 = undefined;
    var r = file.reader(io, &.{});
    while (true) {
        const n = try r.interface.readSliceShort(&buf);
        if (n == 0) break;
        h.update(buf[0..n]);
    }
    return h.finalizeHex(alloc);
}

test "nist vectors" {
    const empty_hex = try sha256Bytes(std.testing.allocator, "");
    defer std.testing.allocator.free(empty_hex);
    try std.testing.expectEqualStrings("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", empty_hex);

    const abc_hex = try sha256Bytes(std.testing.allocator, "abc");
    defer std.testing.allocator.free(abc_hex);
    try std.testing.expectEqualStrings("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", abc_hex);
}
