const std = @import("std");

const ZipEntry = struct {
    name: []const u8,
    data: []const u8,
    crc32: u32,
    offset: u32,
};

fn appendLe16(alloc: std.mem.Allocator, out: *std.ArrayList(u8), v: u16) !void {
    var buf: [2]u8 = undefined;
    std.mem.writeInt(u16, &buf, v, .little);
    try out.appendSlice(alloc, &buf);
}

fn appendLe32(alloc: std.mem.Allocator, out: *std.ArrayList(u8), v: u32) !void {
    var buf: [4]u8 = undefined;
    std.mem.writeInt(u32, &buf, v, .little);
    try out.appendSlice(alloc, &buf);
}

pub const JarBuilder = struct {
    alloc: std.mem.Allocator,
    entries: std.ArrayList(ZipEntry),

    pub fn init(alloc: std.mem.Allocator) JarBuilder {
        return .{
            .alloc = alloc,
            .entries = .empty,
        };
    }

    pub fn addFile(self: *JarBuilder, name: []const u8, data: []const u8) !void {
        const crc = std.hash.Crc32.hash(data);
        try self.entries.append(self.alloc, .{
            .name = name,
            .data = data,
            .crc32 = crc,
            .offset = 0,
        });
    }

    pub fn setMainClass(self: *JarBuilder, main_class: []const u8) !void {
        const dotted = try self.alloc.dupe(u8, main_class);
        for (dotted) |*c| {
            if (c.* == '/') c.* = '.';
        }
        const manifest = try std.fmt.allocPrint(
            self.alloc,
            "Manifest-Version: 1.0\r\nMain-Class: {s}\r\nCreated-By: Kotlin3 (k3)\r\n\r\n",
            .{dotted},
        );
        try self.addFile("META-INF/MANIFEST.MF", manifest);
    }

    pub fn build(self: *JarBuilder) ![]u8 {
        var total_est: usize = 64;
        for (self.entries.items) |e| {
            total_est += 30 + e.name.len + e.data.len + 46 + e.name.len;
        }
        var zip_bytes: std.ArrayList(u8) = try .initCapacity(self.alloc, total_est);

        // 1. Local File Headers + Stored Data
        for (self.entries.items) |*entry| {
            entry.offset = @intCast(zip_bytes.items.len);
            const name_len: u16 = @intCast(entry.name.len);
            const data_len: u32 = @intCast(entry.data.len);

            try appendLe32(self.alloc, &zip_bytes, 0x04034b50);
            try appendLe16(self.alloc, &zip_bytes, 20);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe32(self.alloc, &zip_bytes, entry.crc32);
            try appendLe32(self.alloc, &zip_bytes, data_len);
            try appendLe32(self.alloc, &zip_bytes, data_len);
            try appendLe16(self.alloc, &zip_bytes, name_len);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try zip_bytes.appendSlice(self.alloc, entry.name);
            try zip_bytes.appendSlice(self.alloc, entry.data);
        }

        // 2. Central Directory
        const cd_offset: u32 = @intCast(zip_bytes.items.len);
        for (self.entries.items) |entry| {
            const name_len: u16 = @intCast(entry.name.len);
            const data_len: u32 = @intCast(entry.data.len);

            try appendLe32(self.alloc, &zip_bytes, 0x02014b50);
            try appendLe16(self.alloc, &zip_bytes, 20);
            try appendLe16(self.alloc, &zip_bytes, 20);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe32(self.alloc, &zip_bytes, entry.crc32);
            try appendLe32(self.alloc, &zip_bytes, data_len);
            try appendLe32(self.alloc, &zip_bytes, data_len);
            try appendLe16(self.alloc, &zip_bytes, name_len);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe16(self.alloc, &zip_bytes, 0);
            try appendLe32(self.alloc, &zip_bytes, 0);
            try appendLe32(self.alloc, &zip_bytes, entry.offset);
            try zip_bytes.appendSlice(self.alloc, entry.name);
        }

        const cd_size: u32 = @intCast(zip_bytes.items.len - cd_offset);
        const entries_count: u16 = @intCast(self.entries.items.len);

        // 3. EOCD
        try appendLe32(self.alloc, &zip_bytes, 0x06054b50);
        try appendLe16(self.alloc, &zip_bytes, 0);
        try appendLe16(self.alloc, &zip_bytes, 0);
        try appendLe16(self.alloc, &zip_bytes, entries_count);
        try appendLe16(self.alloc, &zip_bytes, entries_count);
        try appendLe32(self.alloc, &zip_bytes, cd_size);
        try appendLe32(self.alloc, &zip_bytes, cd_offset);
        try appendLe16(self.alloc, &zip_bytes, 0);

        return try zip_bytes.toOwnedSlice(self.alloc);
    }
};
