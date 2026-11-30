const std = @import("std");
pub const fs_util = @import("fs_util.zig");
pub const sha256 = @import("sha256.zig");
pub const manifest = @import("manifest.zig");
pub const lockfile = @import("lockfile.zig");
pub const toolchain = @import("toolchain.zig");
pub const cache = @import("cache.zig");
pub const maven = @import("maven.zig");
pub const runtime_support = @import("runtime_support.zig");

pub const K3Manifest = manifest.K3Manifest;
pub const K3Lockfile = lockfile.K3Lockfile;
pub const LockedPackage = lockfile.LockedPackage;
pub const MavenCoord = maven.MavenCoord;
pub const ToolchainInfo = toolchain.ToolchainInfo;

pub const buildCacheDir = cache.buildCacheDir;
pub const runtimeCacheDir = cache.runtimeCacheDir;
pub const computeSourcesHash = cache.computeSourcesHash;
pub const cachedJarLookup = cache.cachedJarLookup;
pub const storeCachedJar = cache.storeCachedJar;
pub const buildFatJar = cache.buildFatJar;
pub const ensureRuntimeJar = runtime_support.ensureRuntimeJar;
pub const runtimeSourcesHash = runtime_support.runtimeSourcesHash;
pub const detectToolchain = toolchain.detectToolchain;
pub const detectToolchainFast = toolchain.detectToolchainFast;
pub const findJdkTool = toolchain.findJdkTool;
pub const findKotlinTool = toolchain.findKotlinTool;
pub const javaHomeFor = toolchain.javaHomeFor;
pub const k3HomeDir = toolchain.k3HomeDir;

pub fn initProject(
    alloc: std.mem.Allocator,
    io: std.Io,
    dir: []const u8,
    project_name: ?[]const u8,
    kotlin_version: []const u8,
) !K3Manifest {
    const manifest_path = try fs_util.joinPath(alloc, &.{ dir, "k3.toml" });
    if (fs_util.pathExists(io, manifest_path)) return error.ManifestAlreadyExists;

    const inferred_name = if (project_name) |pn|
        pn
    else blk: {
        const base = std.fs.path.basename(dir);
        if (base.len > 0 and !std.mem.eql(u8, base, ".")) break :blk base;
        const abs = fs_util.realPathAlloc(alloc, io, dir) catch dir;
        const abs_base = std.fs.path.basename(abs);
        break :blk if (abs_base.len > 0) abs_base else "kotlin3-app";
    };

    const src_dir = try fs_util.joinPath(alloc, &.{ dir, "src" });
    const tests_dir = try fs_util.joinPath(alloc, &.{ dir, "tests" });
    try fs_util.createDirAll(io, src_dir);
    try fs_util.createDirAll(io, tests_dir);

    var m = try K3Manifest.initNew(alloc, inferred_name, kotlin_version);
    try m.save(io, manifest_path);

    const main_kt = try fs_util.joinPath(alloc, &.{ src_dir, "Main.kt" });
    if (!fs_util.pathExists(io, main_kt)) {
        const body = try std.fmt.allocPrint(alloc,
            \\package app
            \\
            \\fun greet(target: String): String = "Hello from {s}, $target!"
            \\
            \\fun main() {{
            \\    println(greet("Kotlin3"))
            \\}}
            \\
        , .{inferred_name});
        try fs_util.writeFile(io, main_kt, body);
    }

    const test_kt = try fs_util.joinPath(alloc, &.{ tests_dir, "MainTest.kt" });
    if (!fs_util.pathExists(io, test_kt)) {
        const body = try std.fmt.allocPrint(alloc,
            \\package app
            \\
            \\import k3.test.expectEquals
            \\import k3.test.runTests
            \\import k3.test.test
            \\
            \\fun main() {{
            \\    runTests("MainTest") {{
            \\        test("greet formats message") {{
            \\            expectEquals("Hello from {s}, Kotlin3!", greet("Kotlin3"))
            \\        }}
            \\    }}
            \\}}
            \\
        , .{inferred_name});
        try fs_util.writeFile(io, test_kt, body);
    }

    const gitignore = try fs_util.joinPath(alloc, &.{ dir, ".gitignore" });
    if (!fs_util.pathExists(io, gitignore)) {
        try fs_util.writeFile(io, gitignore, ".k3/\n*.jar\n*.class\n");
    }

    return m;
}

pub const SyncResult = struct {
    manifest: K3Manifest,
    lock: K3Lockfile,
    jars: []const []const u8,
};

pub fn syncProject(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    project_dir: []const u8,
    refresh: bool,
) !SyncResult {
    return syncProjectWithCache(alloc, io, env, project_dir, refresh, try maven.mavenCacheDir(alloc, io, env));
}

pub fn syncProjectWithCache(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    project_dir: []const u8,
    refresh: bool,
    cache_dir: []const u8,
) !SyncResult {
    const manifest_path = try fs_util.joinPath(alloc, &.{ project_dir, "k3.toml" });
    const m = try K3Manifest.load(alloc, io, manifest_path);
    const lock_path = try fs_util.joinPath(alloc, &.{ project_dir, "k3.lock" });

    const lock: K3Lockfile = if (fs_util.pathExists(io, lock_path) and !refresh) blk: {
        const existing = try K3Lockfile.load(alloc, io, lock_path);
        if (lockMatchesManifest(existing, m)) {
            for (existing.packages.items) |pkg| {
                const info = try maven.ensureJarCachedIn(alloc, io, env, cache_dir, pkg.group, pkg.artifact, pkg.version, m.repositories.items);
                if (pkg.sha256.len > 0 and !std.mem.eql(u8, pkg.sha256, info.sha256)) {
                    return error.ChecksumMismatch;
                }
            }
            break :blk existing;
        }
        const updated = try maven.resolveDependenciesToLockfileIn(alloc, io, env, cache_dir, m.package.kotlin, m.dependencies, m.dev_dependencies, m.repositories.items);
        try updated.save(io, lock_path);
        break :blk updated;
    } else blk: {
        const fresh = try maven.resolveDependenciesToLockfileIn(alloc, io, env, cache_dir, m.package.kotlin, m.dependencies, m.dev_dependencies, m.repositories.items);
        try fresh.save(io, lock_path);
        break :blk fresh;
    };

    var jars: std.ArrayList([]const u8) = try .initCapacity(alloc, lock.packages.items.len);
    for (lock.packages.items) |p| {
        try jars.append(alloc, try maven.cachedJarPathIn(alloc, cache_dir, p.group, p.artifact, p.version));
    }
    return .{
        .manifest = m,
        .lock = lock,
        .jars = try jars.toOwnedSlice(alloc),
    };
}

fn lockMatchesManifest(lock: K3Lockfile, m: K3Manifest) bool {
    const maps = [_]manifest.StringMap{ m.dependencies, m.dev_dependencies };
    for (maps) |mp| {
        var it = mp.iterator();
        while (it.next()) |e| {
            const parsed = MavenCoord.parse(e.key_ptr.*) catch return false;
            var found: ?LockedPackage = null;
            for (lock.packages.items) |p| {
                if (std.mem.eql(u8, p.group, parsed.group) and std.mem.eql(u8, p.artifact, parsed.artifact)) {
                    found = p;
                    break;
                }
            }
            const pkg = found orelse return false;
            const ver = e.value_ptr.*;
            if (ver.len > 0 and !std.mem.eql(u8, ver, "latest") and !std.mem.eql(u8, pkg.version, ver)) {
                return false;
            }
        }
    }
    return true;
}

pub fn lockfileJars(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    lock: K3Lockfile,
    include_dev: bool,
) ![]const []const u8 {
    var list: std.ArrayList([]const u8) = .empty;
    for (lock.packages.items) |p| {
        if (include_dev or !std.mem.eql(u8, p.scope, "test")) {
            try list.append(alloc, try maven.cachedJarPath(alloc, io, env, p.group, p.artifact, p.version));
        }
    }
    return try list.toOwnedSlice(alloc);
}

pub fn collectKtFiles(alloc: std.mem.Allocator, io: std.Io, dir: []const u8) ![]const []const u8 {
    var files: std.ArrayList([]const u8) = .empty;
    try collectKtRecursive(alloc, io, dir, &files);
    const slice = try files.toOwnedSlice(alloc);
    std.mem.sort([]const u8, slice, {}, struct {
        fn lessThan(_: void, a: []const u8, b: []const u8) bool {
            return std.mem.order(u8, a, b) == .lt;
        }
    }.lessThan);
    return slice;
}

fn collectKtRecursive(alloc: std.mem.Allocator, io: std.Io, dir_path: []const u8, out: *std.ArrayList([]const u8)) !void {
    var dir = std.Io.Dir.cwd().openDir(io, dir_path, .{ .iterate = true }) catch return;
    defer dir.close(io);
    var it = dir.iterate();
    while (try it.next(io)) |entry| {
        const sub = try fs_util.joinPath(alloc, &.{ dir_path, entry.name });
        if (entry.kind == .directory) {
            if (entry.name.len > 0 and entry.name[0] == '.') continue;
            if (std.mem.eql(u8, entry.name, "target") or std.mem.eql(u8, entry.name, "build") or std.mem.eql(u8, entry.name, "dist")) continue;
            try collectKtRecursive(alloc, io, sub, out);
        } else if (std.mem.endsWith(u8, entry.name, ".kt")) {
            try out.append(alloc, sub);
        }
    }
}

test "init and offline maven sync" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();
    const io = std.testing.io;
    var empty_env = std.process.Environ.Map.init(alloc);

    const root = try std.fmt.allocPrint(alloc, "/tmp/zigk3_pkg_test_{d}", .{fs_util.getPid()});
    fs_util.removeTreeQuiet(io, root);
    defer fs_util.removeTreeQuiet(io, root);

    const proj = try fs_util.joinPath(alloc, &.{ root, "proj" });
    const repo = try fs_util.joinPath(alloc, &.{ root, "repo" });
    try fs_util.createDirAll(io, proj);

    const parent_dir = try fs_util.joinPath(alloc, &.{ repo, "com/acme/parent/1.0.0" });
    const app_lib_dir = try fs_util.joinPath(alloc, &.{ repo, "com/acme/lib-a/1.2.0" });
    const trans_dir = try fs_util.joinPath(alloc, &.{ repo, "com/acme/lib-b/2.0.0" });
    try fs_util.createDirAll(io, parent_dir);
    try fs_util.createDirAll(io, app_lib_dir);
    try fs_util.createDirAll(io, trans_dir);

    try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ parent_dir, "parent-1.0.0.pom" }),
        \\<project>
        \\  <groupId>com.acme</groupId><artifactId>parent</artifactId><version>1.0.0</version>
        \\  <properties><b.ver>2.0.0</b.ver></properties>
        \\</project>
    );
    try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ app_lib_dir, "lib-a-1.2.0.pom" }),
        \\<project>
        \\  <parent><groupId>com.acme</groupId><artifactId>parent</artifactId><version>1.0.0</version></parent>
        \\  <artifactId>lib-a</artifactId><version>1.2.0</version>
        \\  <dependencies>
        \\    <dependency><groupId>com.acme</groupId><artifactId>lib-b</artifactId><version>${b.ver}</version></dependency>
        \\  </dependencies>
        \\</project>
    );
    try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ trans_dir, "lib-b-2.0.0.pom" }),
        \\<project><groupId>com.acme</groupId><artifactId>lib-b</artifactId><version>2.0.0</version></project>
    );
    try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ app_lib_dir, "lib-a-1.2.0.jar" }), "JAR_A");
    try fs_util.writeFile(io, try fs_util.joinPath(alloc, &.{ trans_dir, "lib-b-2.0.0.jar" }), "JAR_B");

    var m = try initProject(alloc, io, proj, "demo-app", "2.4.21");
    try std.testing.expect(fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ proj, "k3.toml" })));
    try std.testing.expect(fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ proj, "src/Main.kt" })));
    try std.testing.expect(fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ proj, "tests/MainTest.kt" })));

    m.repositories.clearRetainingCapacity();
    try m.repositories.append(alloc, try std.fmt.allocPrint(alloc, "file://{s}", .{repo}));
    try m.addDependency("com.acme:lib-a", "1.2.0", false);
    try m.save(io, try fs_util.joinPath(alloc, &.{ proj, "k3.toml" }));

    const cache_dir = try fs_util.joinPath(alloc, &.{ root, "cache" });
    const synced = try syncProjectWithCache(alloc, io, &empty_env, proj, true, cache_dir);
    try std.testing.expectEqual(@as(usize, 2), synced.lock.packages.items.len);
    try std.testing.expectEqual(@as(usize, 2), synced.jars.len);
    try std.testing.expect(fs_util.pathExists(io, try fs_util.joinPath(alloc, &.{ proj, "k3.lock" })));
}

test {
    _ = sha256;
    _ = manifest;
    _ = lockfile;
    _ = maven;
}
