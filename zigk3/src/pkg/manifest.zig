const std = @import("std");
const fs_util = @import("fs_util.zig");

pub const DEFAULT_REPO = "https://repo1.maven.org/maven2";

pub const PackageMeta = struct {
    name: []const u8 = "app",
    version: []const u8 = "0.1.0",
    kotlin: []const u8 = "2.4.21",
    entry: []const u8 = "src/Main.kt",
    main_class: ?[]const u8 = null,
};

pub const StringMap = std.StringArrayHashMapUnmanaged([]const u8);

pub const K3Manifest = struct {
    alloc: std.mem.Allocator,
    package: PackageMeta,
    dependencies: StringMap,
    dev_dependencies: StringMap,
    scripts: StringMap,
    repositories: std.ArrayList([]const u8),

    pub fn initDefault(alloc: std.mem.Allocator) !K3Manifest {
        var repos: std.ArrayList([]const u8) = .empty;
        try repos.append(alloc, DEFAULT_REPO);
        return .{
            .alloc = alloc,
            .package = .{},
            .dependencies = .empty,
            .dev_dependencies = .empty,
            .scripts = .empty,
            .repositories = repos,
        };
    }

    pub fn initNew(alloc: std.mem.Allocator, name: []const u8, kotlin_version: []const u8) !K3Manifest {
        var m = try initDefault(alloc);
        m.package.name = name;
        m.package.kotlin = kotlin_version;
        return m;
    }

    pub fn load(alloc: std.mem.Allocator, io: std.Io, path: []const u8) !K3Manifest {
        const content = fs_util.readFileAlloc(alloc, io, path) catch {
            return error.ManifestReadFailed;
        };
        return parse(alloc, content);
    }

    pub fn save(self: *const K3Manifest, io: std.Io, path: []const u8) !void {
        const text = try self.toTomlString(self.alloc);
        try fs_util.writeFile(io, path, text);
    }

    pub fn parse(alloc: std.mem.Allocator, input: []const u8) !K3Manifest {
        var manifest = try initDefault(alloc);
        var custom_repos: std.ArrayList([]const u8) = .empty;
        var section: []const u8 = "";

        var lines = std.mem.splitScalar(u8, input, '\n');
        while (lines.next()) |raw_line| {
            const cleaned = trimAscii(stripComment(raw_line));
            if (cleaned.len == 0) continue;

            if (cleaned.len >= 2 and cleaned[0] == '[' and cleaned[cleaned.len - 1] == ']') {
                section = trimAscii(cleaned[1 .. cleaned.len - 1]);
                continue;
            }

            const eq_pos = std.mem.indexOfScalar(u8, cleaned, '=') orelse return error.InvalidTomlLine;
            const key = try unquote(alloc, trimAscii(cleaned[0..eq_pos]));
            const val = trimAscii(cleaned[eq_pos + 1 ..]);

            if (std.mem.eql(u8, section, "package")) {
                const s = try unquote(alloc, val);
                if (std.mem.eql(u8, key, "name")) {
                    manifest.package.name = s;
                } else if (std.mem.eql(u8, key, "version")) {
                    manifest.package.version = s;
                } else if (std.mem.eql(u8, key, "kotlin")) {
                    manifest.package.kotlin = s;
                } else if (std.mem.eql(u8, key, "entry")) {
                    manifest.package.entry = s;
                } else if (std.mem.eql(u8, key, "main_class") or std.mem.eql(u8, key, "main-class")) {
                    manifest.package.main_class = if (s.len == 0) null else s;
                }
            } else if (std.mem.eql(u8, section, "dependencies")) {
                try manifest.dependencies.put(alloc, key, try unquote(alloc, val));
            } else if (std.mem.eql(u8, section, "dev-dependencies") or std.mem.eql(u8, section, "dev_dependencies")) {
                try manifest.dev_dependencies.put(alloc, key, try unquote(alloc, val));
            } else if (std.mem.eql(u8, section, "scripts")) {
                try manifest.scripts.put(alloc, key, try unquote(alloc, val));
            } else if (std.mem.eql(u8, section, "repositories")) {
                if (std.mem.eql(u8, key, "urls") and val.len >= 2 and val[0] == '[' and val[val.len - 1] == ']') {
                    const items = try parseStringArray(alloc, val);
                    try custom_repos.appendSlice(alloc, items);
                } else {
                    try custom_repos.append(alloc, try unquote(alloc, val));
                }
            }
        }

        if (custom_repos.items.len > 0) {
            manifest.repositories = custom_repos;
        }
        return manifest;
    }

    pub fn toTomlString(self: *const K3Manifest, alloc: std.mem.Allocator) ![]u8 {
        var aw = std.Io.Writer.Allocating.init(alloc);
        const w = &aw.writer;
        try w.writeAll("[package]\n");
        try w.print("name = \"{s}\"\n", .{try escapeToml(alloc, self.package.name)});
        try w.print("version = \"{s}\"\n", .{try escapeToml(alloc, self.package.version)});
        try w.print("kotlin = \"{s}\"\n", .{try escapeToml(alloc, self.package.kotlin)});
        try w.print("entry = \"{s}\"\n", .{try escapeToml(alloc, self.package.entry)});
        if (self.package.main_class) |mc| {
            try w.print("main_class = \"{s}\"\n", .{try escapeToml(alloc, mc)});
        }

        try w.writeAll("\n[dependencies]\n");
        const sorted_deps = try sortedEntries(alloc, self.dependencies);
        for (sorted_deps) |kv| {
            try w.print("\"{s}\" = \"{s}\"\n", .{ try escapeToml(alloc, kv.key), try escapeToml(alloc, kv.val) });
        }

        if (self.dev_dependencies.count() > 0) {
            try w.writeAll("\n[dev-dependencies]\n");
            for (try sortedEntries(alloc, self.dev_dependencies)) |kv| {
                try w.print("\"{s}\" = \"{s}\"\n", .{ try escapeToml(alloc, kv.key), try escapeToml(alloc, kv.val) });
            }
        }

        if (self.scripts.count() > 0) {
            try w.writeAll("\n[scripts]\n");
            for (try sortedEntries(alloc, self.scripts)) |kv| {
                try w.print("{s} = \"{s}\"\n", .{ kv.key, try escapeToml(alloc, kv.val) });
            }
        }

        if (self.repositories.items.len != 1 or !std.mem.eql(u8, self.repositories.items[0], DEFAULT_REPO)) {
            try w.writeAll("\n[repositories]\nurls = [");
            for (self.repositories.items, 0..) |r, i| {
                if (i > 0) try w.writeAll(", ");
                try w.print("\"{s}\"", .{try escapeToml(alloc, r)});
            }
            try w.writeAll("]\n");
        }

        return try aw.toOwnedSlice();
    }

    pub fn addDependency(self: *K3Manifest, coord: []const u8, version: []const u8, dev: bool) !void {
        if (dev) {
            try self.dev_dependencies.put(self.alloc, coord, version);
        } else {
            try self.dependencies.put(self.alloc, coord, version);
        }
    }

    pub fn removeDependency(self: *K3Manifest, coord: []const u8) bool {
        const rm_main = self.dependencies.orderedRemove(coord);
        const rm_dev = self.dev_dependencies.orderedRemove(coord);
        return rm_main or rm_dev;
    }
};

const KvPair = struct { key: []const u8, val: []const u8 };

fn sortedEntries(alloc: std.mem.Allocator, map: StringMap) ![]KvPair {
    var list: std.ArrayList(KvPair) = try .initCapacity(alloc, map.count());
    var it = map.iterator();
    while (it.next()) |e| {
        try list.append(alloc, .{ .key = e.key_ptr.*, .val = e.value_ptr.* });
    }
    const items = try list.toOwnedSlice(alloc);
    std.mem.sort(KvPair, items, {}, struct {
        fn lessThan(_: void, a: KvPair, b: KvPair) bool {
            return std.mem.order(u8, a.key, b.key) == .lt;
        }
    }.lessThan);
    return items;
}

pub fn trimAscii(s: []const u8) []const u8 {
    return std.mem.trim(u8, s, " \t\r\n");
}

pub fn stripComment(line: []const u8) []const u8 {
    var in_quotes = false;
    var escaped = false;
    for (line, 0..) |ch, idx| {
        if (escaped) {
            escaped = false;
            continue;
        }
        if (ch == '\\' and in_quotes) {
            escaped = true;
        } else if (ch == '"') {
            in_quotes = !in_quotes;
        } else if (ch == '#' and !in_quotes) {
            return line[0..idx];
        }
    }
    return line;
}

pub fn unquote(alloc: std.mem.Allocator, s: []const u8) ![]const u8 {
    const t = trimAscii(s);
    if (t.len >= 2 and ((t[0] == '"' and t[t.len - 1] == '"') or (t[0] == '\'' and t[t.len - 1] == '\''))) {
        const inner = t[1 .. t.len - 1];
        if (std.mem.indexOfScalar(u8, inner, '\\') == null) return inner;
        var out: std.ArrayList(u8) = try .initCapacity(alloc, inner.len);
        var i: usize = 0;
        while (i < inner.len) {
            if (inner[i] == '\\' and i + 1 < inner.len and (inner[i + 1] == '"' or inner[i + 1] == '\\')) {
                try out.append(alloc, inner[i + 1]);
                i += 2;
            } else {
                try out.append(alloc, inner[i]);
                i += 1;
            }
        }
        return try out.toOwnedSlice(alloc);
    }
    return t;
}

fn escapeToml(alloc: std.mem.Allocator, s: []const u8) ![]const u8 {
    if (std.mem.indexOfAny(u8, s, "\\\"") == null) return s;
    var out: std.ArrayList(u8) = try .initCapacity(alloc, s.len + 4);
    for (s) |ch| {
        if (ch == '\\') {
            try out.appendSlice(alloc, "\\\\");
        } else if (ch == '"') {
            try out.appendSlice(alloc, "\\\"");
        } else {
            try out.append(alloc, ch);
        }
    }
    return try out.toOwnedSlice(alloc);
}

pub fn parseStringArray(alloc: std.mem.Allocator, s: []const u8) ![]const []const u8 {
    var inner = trimAscii(s);
    if (inner.len > 0 and inner[0] == '[') inner = inner[1..];
    if (inner.len > 0 and inner[inner.len - 1] == ']') inner = inner[0 .. inner.len - 1];
    var list: std.ArrayList([]const u8) = .empty;
    var it = std.mem.splitScalar(u8, inner, ',');
    while (it.next()) |part| {
        const uq = try unquote(alloc, part);
        if (uq.len > 0) try list.append(alloc, uq);
    }
    return try list.toOwnedSlice(alloc);
}

test "manifest roundtrip" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    var m = try K3Manifest.initNew(alloc, "hello-k3", "2.4.21");
    try m.addDependency("org.jetbrains.kotlinx:kotlinx-coroutines-core", "1.10.2", false);
    try m.scripts.put(alloc, "greet", "src/Main.kt");

    const toml = try m.toTomlString(alloc);
    const parsed = try K3Manifest.parse(alloc, toml);
    try std.testing.expectEqualStrings("hello-k3", parsed.package.name);
    try std.testing.expectEqualStrings("2.4.21", parsed.package.kotlin);
    try std.testing.expectEqualStrings("1.10.2", parsed.dependencies.get("org.jetbrains.kotlinx:kotlinx-coroutines-core").?);
    try std.testing.expectEqualStrings("src/Main.kt", parsed.scripts.get("greet").?);
}
