const std = @import("std");
const fs_util = @import("fs_util.zig");
const sha = @import("sha256.zig");
const toolchain = @import("toolchain.zig");
const lockfile_mod = @import("lockfile.zig");
const K3Lockfile = lockfile_mod.K3Lockfile;
const LockedPackage = lockfile_mod.LockedPackage;
const manifest_mod = @import("manifest.zig");
const StringMap = manifest_mod.StringMap;

pub const MavenCoord = struct {
    group: []const u8,
    artifact: []const u8,
    version: ?[]const u8,

    pub fn parse(spec: []const u8) !MavenCoord {
        const trimmed = manifest_mod.trimAscii(spec);
        var it = std.mem.splitScalar(u8, trimmed, ':');
        const g = it.next() orelse return error.InvalidMavenCoord;
        const a = it.next() orelse return error.InvalidMavenCoord;
        const v = it.next();
        if (it.next() != null or g.len == 0 or a.len == 0) return error.InvalidMavenCoord;
        if (v) |ver| {
            if (ver.len == 0) return error.InvalidMavenCoord;
        }
        return .{ .group = g, .artifact = a, .version = v };
    }

    pub fn key(self: MavenCoord, alloc: std.mem.Allocator) ![]u8 {
        return std.fmt.allocPrint(alloc, "{s}:{s}", .{ self.group, self.artifact });
    }
};

pub const StringSet = std.StringHashMapUnmanaged(void);
pub const StringHash = std.StringHashMapUnmanaged([]const u8);

pub const PomDependency = struct {
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
    scope: []const u8,
    optional: bool,
    exclusions: StringSet,
};

pub const ParentCoord = struct {
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
};

pub const ParsedPom = struct {
    group: []const u8 = "",
    artifact: []const u8 = "",
    version: []const u8 = "",
    packaging: []const u8 = "jar",
    parent: ?ParentCoord = null,
    properties: StringHash = .empty,
    managed_versions: StringHash = .empty,
    dependencies: std.ArrayList(PomDependency) = .empty,
};

pub fn mavenCacheDir(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map) ![]u8 {
    return try fs_util.joinPath(alloc, &.{ try toolchain.k3HomeDir(alloc, io, env), "cache", "maven" });
}

pub fn artifactRelPath(alloc: std.mem.Allocator, group: []const u8, artifact: []const u8, version: []const u8, ext: []const u8) ![]u8 {
    const gpath = try alloc.dupe(u8, group);
    for (gpath) |*c| {
        if (c.* == '.') c.* = '/';
    }
    return std.fmt.allocPrint(alloc, "{s}/{s}/{s}/{s}-{s}.{s}", .{ gpath, artifact, version, artifact, version, ext });
}

pub fn artifactUrl(alloc: std.mem.Allocator, repo_base: []const u8, group: []const u8, artifact: []const u8, version: []const u8, ext: []const u8) ![]u8 {
    const base = std.mem.trimEnd(u8, repo_base, "/");
    const rel = try artifactRelPath(alloc, group, artifact, version, ext);
    return std.fmt.allocPrint(alloc, "{s}/{s}", .{ base, rel });
}

pub fn metadataUrl(alloc: std.mem.Allocator, repo_base: []const u8, group: []const u8, artifact: []const u8) ![]u8 {
    const base = std.mem.trimEnd(u8, repo_base, "/");
    const gpath = try alloc.dupe(u8, group);
    for (gpath) |*c| {
        if (c.* == '.') c.* = '/';
    }
    return std.fmt.allocPrint(alloc, "{s}/{s}/{s}/maven-metadata.xml", .{ base, gpath, artifact });
}

pub fn cachedJarPathIn(alloc: std.mem.Allocator, cache_dir: []const u8, group: []const u8, artifact: []const u8, version: []const u8) ![]u8 {
    return fs_util.joinPath(alloc, &.{ cache_dir, try artifactRelPath(alloc, group, artifact, version, "jar") });
}

pub fn cachedJarPath(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, group: []const u8, artifact: []const u8, version: []const u8) ![]u8 {
    return cachedJarPathIn(alloc, try mavenCacheDir(alloc, io, env), group, artifact, version);
}

pub fn m2JarPath(alloc: std.mem.Allocator, env: *const std.process.Environ.Map, group: []const u8, artifact: []const u8, version: []const u8) !?[]u8 {
    const home = toolchain.homeDir(env) orelse return null;
    const rel = try artifactRelPath(alloc, group, artifact, version, "jar");
    return try fs_util.joinPath(alloc, &.{ home, ".m2", "repository", rel });
}

fn fetchTextFromUrl(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, url: []const u8) ![]u8 {
    if (std.mem.startsWith(u8, url, "file://")) {
        return fs_util.readFileAlloc(alloc, io, url["file://".len..]);
    }
    const res = try std.process.run(alloc, io, .{
        .argv = &.{ "curl", "-fsSL", "--retry", "2", "--connect-timeout", "10", url },
        .environ_map = env,
    });
    if (!res.term.success()) return error.HttpFetchFailed;
    return res.stdout;
}

fn downloadFile(alloc: std.mem.Allocator, io: std.Io, env: *const std.process.Environ.Map, url: []const u8, dest: []const u8) !void {
    try fs_util.ensureParentDir(io, dest);
    if (std.mem.startsWith(u8, url, "file://")) {
        try fs_util.copyFile(io, url["file://".len..], dest);
        return;
    }
    const tmp = try std.fmt.allocPrint(alloc, "{s}.part", .{dest});
    const res = try std.process.run(alloc, io, .{
        .argv = &.{ "curl", "-fsSL", "--retry", "2", "--connect-timeout", "15", "-o", tmp, url },
        .environ_map = env,
    });
    if (!res.term.success()) {
        fs_util.removeFileQuiet(io, tmp);
        return error.DownloadFailed;
    }
    try fs_util.renameOrCopy(io, tmp, dest);
}

const XmlNode = struct {
    tag: []const u8,
    text: std.ArrayList(u8),
    children: std.ArrayList(*XmlNode),

    fn init(alloc: std.mem.Allocator, tag: []const u8) !*XmlNode {
        const node = try alloc.create(XmlNode);
        node.* = .{ .tag = tag, .text = .empty, .children = .empty };
        return node;
    }

    fn child(self: *const XmlNode, name: []const u8) ?*XmlNode {
        for (self.children.items) |c| {
            if (std.mem.eql(u8, c.tag, name)) return c;
        }
        return null;
    }

    fn childText(self: *const XmlNode, name: []const u8) ?[]const u8 {
        const c = self.child(name) orelse return null;
        const trimmed = manifest_mod.trimAscii(c.text.items);
        if (trimmed.len == 0) return null;
        return trimmed;
    }
};

fn stripXmlComments(alloc: std.mem.Allocator, input: []const u8) ![]const u8 {
    if (std.mem.indexOf(u8, input, "<!--") == null) return input;
    var out: std.ArrayList(u8) = try .initCapacity(alloc, input.len);
    var rest = input;
    while (rest.len > 0) {
        if (std.mem.indexOf(u8, rest, "<!--")) |start| {
            try out.appendSlice(alloc, rest[0..start]);
            if (std.mem.indexOf(u8, rest[start + 4 ..], "-->")) |end| {
                rest = rest[start + 4 + end + 3 ..];
            } else break;
        } else {
            try out.appendSlice(alloc, rest);
            break;
        }
    }
    return try out.toOwnedSlice(alloc);
}

fn parseXml(alloc: std.mem.Allocator, input: []const u8) !?*XmlNode {
    const cleaned = try stripXmlComments(alloc, input);
    var stack: std.ArrayList(*XmlNode) = .empty;
    var root: ?*XmlNode = null;
    var pos: usize = 0;

    while (pos < cleaned.len) {
        if (std.mem.indexOfScalarPos(u8, cleaned, pos, '<')) |lt_abs| {
            const text_chunk = cleaned[pos..lt_abs];
            if (stack.items.len > 0) {
                try stack.items[stack.items.len - 1].text.appendSlice(alloc, text_chunk);
            }
            const tag_start = lt_abs + 1;
            const gt_abs = std.mem.indexOfScalarPos(u8, cleaned, tag_start, '>') orelse break;
            const raw_tag = manifest_mod.trimAscii(cleaned[tag_start..gt_abs]);
            pos = gt_abs + 1;

            if (raw_tag.len == 0 or raw_tag[0] == '?' or raw_tag[0] == '!') continue;
            if (raw_tag[0] == '/') {
                const rest = manifest_mod.trimAscii(raw_tag[1..]);
                var sp = std.mem.tokenizeAny(u8, rest, " \t\r\n");
                const tag_name = sp.next() orelse "";
                while (stack.pop()) |node| {
                    const matched = std.mem.eql(u8, node.tag, tag_name);
                    if (stack.items.len > 0) {
                        try stack.items[stack.items.len - 1].children.append(alloc, node);
                    } else {
                        root = node;
                    }
                    if (matched) break;
                }
            } else {
                const self_closing = raw_tag[raw_tag.len - 1] == '/';
                const trimmed = manifest_mod.trimAscii(std.mem.trimEnd(u8, raw_tag, "/"));
                var sp = std.mem.tokenizeAny(u8, trimmed, " \t\r\n");
                const raw_name = sp.next() orelse "";
                const tag_name = if (std.mem.lastIndexOfScalar(u8, raw_name, ':')) |colon| raw_name[colon + 1 ..] else raw_name;
                const node = try XmlNode.init(alloc, tag_name);
                if (self_closing) {
                    if (stack.items.len > 0) {
                        try stack.items[stack.items.len - 1].children.append(alloc, node);
                    } else {
                        root = node;
                    }
                } else {
                    try stack.append(alloc, node);
                }
            }
        } else {
            if (stack.items.len > 0) {
                try stack.items[stack.items.len - 1].text.appendSlice(alloc, cleaned[pos..]);
            }
            break;
        }
    }

    while (stack.pop()) |node| {
        if (stack.items.len > 0) {
            try stack.items[stack.items.len - 1].children.append(alloc, node);
        } else {
            root = node;
        }
    }
    return root;
}

pub fn parseLatestVersionFromMetadata(alloc: std.mem.Allocator, xml: []const u8) !?[]const u8 {
    const root = (try parseXml(alloc, xml)) orelse return null;
    const versioning = root.child("versioning") orelse return null;
    if (versioning.childText("release")) |rel| return rel;
    if (versioning.childText("latest")) |lat| return lat;
    const versions = versioning.child("versions") orelse return null;
    var last: ?[]const u8 = null;
    for (versions.children.items) |c| {
        if (std.mem.eql(u8, c.tag, "version")) {
            const t = manifest_mod.trimAscii(c.text.items);
            if (t.len > 0) last = t;
        }
    }
    return last;
}

pub fn parsePom(alloc: std.mem.Allocator, xml: []const u8) !ParsedPom {
    const root = (try parseXml(alloc, xml)) orelse return error.InvalidPomXml;
    var pom = ParsedPom{};

    if (root.child("parent")) |pn| {
        const pg = pn.childText("groupId") orelse "";
        const pa = pn.childText("artifactId") orelse "";
        const pv = pn.childText("version") orelse "";
        if (pg.len > 0 and pa.len > 0 and pv.len > 0) {
            pom.parent = .{ .group = pg, .artifact = pa, .version = pv };
            try pom.properties.put(alloc, "project.parent.groupId", pg);
            try pom.properties.put(alloc, "project.parent.version", pv);
        }
    }

    pom.group = root.childText("groupId") orelse (if (pom.parent) |p| p.group else "");
    pom.artifact = root.childText("artifactId") orelse "";
    pom.version = root.childText("version") orelse (if (pom.parent) |p| p.version else "");
    pom.packaging = root.childText("packaging") orelse "jar";

    try pom.properties.put(alloc, "project.groupId", pom.group);
    try pom.properties.put(alloc, "project.artifactId", pom.artifact);
    try pom.properties.put(alloc, "project.version", pom.version);

    if (root.child("properties")) |props| {
        for (props.children.items) |c| {
            try pom.properties.put(alloc, c.tag, manifest_mod.trimAscii(c.text.items));
        }
    }

    if (root.child("dependencyManagement")) |dm| {
        if (dm.child("dependencies")) |dm_deps| {
            for (dm_deps.children.items) |dep| {
                if (!std.mem.eql(u8, dep.tag, "dependency")) continue;
                const g = try resolveProps(alloc, dep.childText("groupId") orelse "", &pom.properties);
                const a = try resolveProps(alloc, dep.childText("artifactId") orelse "", &pom.properties);
                const v = try resolveProps(alloc, dep.childText("version") orelse "", &pom.properties);
                if (g.len > 0 and a.len > 0 and v.len > 0) {
                    try pom.managed_versions.put(alloc, try std.fmt.allocPrint(alloc, "{s}:{s}", .{ g, a }), v);
                }
            }
        }
    }

    if (root.child("dependencies")) |deps| {
        for (deps.children.items) |dep| {
            if (!std.mem.eql(u8, dep.tag, "dependency")) continue;
            const g = try resolveProps(alloc, dep.childText("groupId") orelse "", &pom.properties);
            const a = try resolveProps(alloc, dep.childText("artifactId") orelse "", &pom.properties);
            var v = try resolveProps(alloc, dep.childText("version") orelse "", &pom.properties);
            if (v.len == 0) {
                if (pom.managed_versions.get(try std.fmt.allocPrint(alloc, "{s}:{s}", .{ g, a }))) |mv| {
                    v = mv;
                }
            }
            const scope = dep.childText("scope") orelse "compile";
            const optional = if (dep.childText("optional")) |opt| std.mem.eql(u8, opt, "true") else false;
            var exclusions: StringSet = .empty;
            if (dep.child("exclusions")) |ex_node| {
                for (ex_node.children.items) |ex| {
                    if (!std.mem.eql(u8, ex.tag, "exclusion")) continue;
                    const eg = ex.childText("groupId") orelse continue;
                    const ea = ex.childText("artifactId") orelse continue;
                    try exclusions.put(alloc, try std.fmt.allocPrint(alloc, "{s}:{s}", .{ eg, ea }), {});
                }
            }
            if (g.len > 0 and a.len > 0) {
                try pom.dependencies.append(alloc, .{
                    .group = g,
                    .artifact = a,
                    .version = v,
                    .scope = scope,
                    .optional = optional,
                    .exclusions = exclusions,
                });
            }
        }
    }

    return pom;
}

fn resolveProps(alloc: std.mem.Allocator, input: []const u8, props: *const StringHash) ![]const u8 {
    var cur = manifest_mod.trimAscii(input);
    for (0..4) |_| {
        var next = cur;
        var search_from: usize = 0;
        var changed = false;
        var out: std.ArrayList(u8) = .empty;
        while (std.mem.indexOfPos(u8, next, search_from, "${")) |start| {
            const end_abs = std.mem.indexOfScalarPos(u8, next, start + 2, '}') orelse break;
            const k = next[start + 2 .. end_abs];
            if (props.get(k)) |val| {
                try out.appendSlice(alloc, next[search_from..start]);
                try out.appendSlice(alloc, val);
                search_from = end_abs + 1;
                changed = true;
            } else {
                break;
            }
        }
        if (!changed) break;
        try out.appendSlice(alloc, next[search_from..]);
        next = try out.toOwnedSlice(alloc);
        if (std.mem.eql(u8, next, cur)) break;
        cur = next;
    }
    return cur;
}

pub fn resolveLatestVersion(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    group: []const u8,
    artifact: []const u8,
    repositories: []const []const u8,
) ![]const u8 {
    for (repositories) |repo| {
        const url = try metadataUrl(alloc, repo, group, artifact);
        if (fetchTextFromUrl(alloc, io, env, url)) |xml| {
            if (try parseLatestVersionFromMetadata(alloc, xml)) |v| return v;
        } else |_| {}
    }
    return error.LatestVersionNotFound;
}

fn fetchPomWithParent(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
    repositories: []const []const u8,
    cache_dir: []const u8,
    visited_parents: *StringSet,
) anyerror!ParsedPom {
    const rel = try artifactRelPath(alloc, group, artifact, version, "pom");
    const cache_pom = try fs_util.joinPath(alloc, &.{ cache_dir, rel });
    const xml = if (fs_util.pathExists(io, cache_pom))
        try fs_util.readFileAlloc(alloc, io, cache_pom)
    else blk: {
        var fetched: ?[]u8 = null;
        for (repositories) |repo| {
            const url = try artifactUrl(alloc, repo, group, artifact, version, "pom");
            if (fetchTextFromUrl(alloc, io, env, url)) |text| {
                fs_util.ensureParentDir(io, cache_pom) catch {};
                fs_util.writeFile(io, cache_pom, text) catch {};
                fetched = text;
                break;
            } else |_| {}
        }
        break :blk fetched orelse return error.PomNotFound;
    };

    var pom = try parsePom(alloc, xml);
    if (pom.parent) |p| {
        const key = try std.fmt.allocPrint(alloc, "{s}:{s}:{s}", .{ p.group, p.artifact, p.version });
        if ((try visited_parents.fetchPut(alloc, key, {})) == null) {
            if (fetchPomWithParent(alloc, io, env, p.group, p.artifact, p.version, repositories, cache_dir, visited_parents)) |parent_pom| {
                var pit = parent_pom.properties.iterator();
                while (pit.next()) |e| {
                    if (!pom.properties.contains(e.key_ptr.*)) try pom.properties.put(alloc, e.key_ptr.*, e.value_ptr.*);
                }
                var mit = parent_pom.managed_versions.iterator();
                while (mit.next()) |e| {
                    if (!pom.managed_versions.contains(e.key_ptr.*)) try pom.managed_versions.put(alloc, e.key_ptr.*, e.value_ptr.*);
                }
                for (pom.dependencies.items) |*dep| {
                    dep.group = try resolveProps(alloc, dep.group, &pom.properties);
                    dep.artifact = try resolveProps(alloc, dep.artifact, &pom.properties);
                    dep.version = try resolveProps(alloc, dep.version, &pom.properties);
                    if (dep.version.len == 0) {
                        if (pom.managed_versions.get(try std.fmt.allocPrint(alloc, "{s}:{s}", .{ dep.group, dep.artifact }))) |mv| {
                            dep.version = mv;
                        }
                    }
                }
            } else |_| {}
        }
    }
    return pom;
}

pub const CachedJarInfo = struct {
    jar_path: []const u8,
    sha256: []const u8,
    url: []const u8,
};

pub fn ensureJarCached(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
    repositories: []const []const u8,
) !CachedJarInfo {
    return ensureJarCachedIn(alloc, io, env, try mavenCacheDir(alloc, io, env), group, artifact, version, repositories);
}

pub fn ensureJarCachedIn(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    cache_dir: []const u8,
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
    repositories: []const []const u8,
) !CachedJarInfo {
    const dest = try cachedJarPathIn(alloc, cache_dir, group, artifact, version);
    const first_repo = if (repositories.len > 0) repositories[0] else manifest_mod.DEFAULT_REPO;
    const default_url = try artifactUrl(alloc, first_repo, group, artifact, version, "jar");

    if (fs_util.pathExists(io, dest)) {
        const digest = try sha.sha256File(alloc, io, dest);
        return .{ .jar_path = dest, .sha256 = digest, .url = default_url };
    }

    if (try m2JarPath(alloc, env, group, artifact, version)) |m2| {
        if (fs_util.pathExists(io, m2)) {
            try fs_util.copyFile(io, m2, dest);
            const digest = try sha.sha256File(alloc, io, dest);
            return .{ .jar_path = dest, .sha256 = digest, .url = default_url };
        }
    }

    for (repositories) |repo| {
        const url = try artifactUrl(alloc, repo, group, artifact, version, "jar");
        downloadFile(alloc, io, env, url, dest) catch continue;
        const digest = try sha.sha256File(alloc, io, dest);
        return .{ .jar_path = dest, .sha256 = digest, .url = url };
    }

    return error.ArtifactDownloadFailed;
}

const VerPart = struct { is_num: bool, num: u64, str: []const u8 };

pub fn compareVersions(alloc: std.mem.Allocator, a: []const u8, b: []const u8) !std.math.Order {
    var pa: std.ArrayList(VerPart) = .empty;
    var pb: std.ArrayList(VerPart) = .empty;
    var ita = std.mem.tokenizeAny(u8, a, ".-");
    while (ita.next()) |part| {
        if (std.fmt.parseInt(u64, part, 10)) |n| {
            try pa.append(alloc, .{ .is_num = true, .num = n, .str = "" });
        } else |_| {
            try pa.append(alloc, .{ .is_num = false, .num = 0, .str = part });
        }
    }
    var itb = std.mem.tokenizeAny(u8, b, ".-");
    while (itb.next()) |part| {
        if (std.fmt.parseInt(u64, part, 10)) |n| {
            try pb.append(alloc, .{ .is_num = true, .num = n, .str = "" });
        } else |_| {
            try pb.append(alloc, .{ .is_num = false, .num = 0, .str = part });
        }
    }
    const len = @max(pa.items.len, pb.items.len);
    for (0..len) |i| {
        const ea = if (i < pa.items.len) pa.items[i] else VerPart{ .is_num = true, .num = 0, .str = "" };
        const eb = if (i < pb.items.len) pb.items[i] else VerPart{ .is_num = true, .num = 0, .str = "" };
        const ord: std.math.Order = if (ea.is_num and eb.is_num)
            std.math.order(ea.num, eb.num)
        else
            std.mem.order(u8, ea.str, eb.str);
        if (ord != .eq) return ord;
    }
    return .eq;
}

const SelectedEntry = struct {
    version: []const u8,
    scope: []const u8,
    deps: []const []const u8,
};

const QueueItem = struct {
    group: []const u8,
    artifact: []const u8,
    version: []const u8,
    scope: []const u8,
    exclusions: StringSet,
};

pub fn resolveDependenciesToLockfile(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    kotlin_version: []const u8,
    deps: StringMap,
    dev_deps: StringMap,
    repositories: []const []const u8,
) !K3Lockfile {
    return resolveDependenciesToLockfileIn(alloc, io, env, try mavenCacheDir(alloc, io, env), kotlin_version, deps, dev_deps, repositories);
}

pub fn resolveDependenciesToLockfileIn(
    alloc: std.mem.Allocator,
    io: std.Io,
    env: *const std.process.Environ.Map,
    cache_dir: []const u8,
    kotlin_version: []const u8,
    deps: StringMap,
    dev_deps: StringMap,
    repositories: []const []const u8,
) !K3Lockfile {
    var selected: std.StringHashMapUnmanaged(SelectedEntry) = .empty;
    var queue: std.ArrayList(QueueItem) = .empty;

    var dit = deps.iterator();
    while (dit.next()) |e| {
        const coord = try MavenCoord.parse(e.key_ptr.*);
        const ver = manifest_mod.trimAscii(e.value_ptr.*);
        const resolved_ver = if (ver.len == 0 or std.mem.eql(u8, ver, "latest"))
            try resolveLatestVersion(alloc, io, env, coord.group, coord.artifact, repositories)
        else
            e.value_ptr.*;
        try queue.append(alloc, .{ .group = coord.group, .artifact = coord.artifact, .version = resolved_ver, .scope = "compile", .exclusions = .empty });
    }

    var ddit = dev_deps.iterator();
    while (ddit.next()) |e| {
        const coord = try MavenCoord.parse(e.key_ptr.*);
        const ver = manifest_mod.trimAscii(e.value_ptr.*);
        const resolved_ver = if (ver.len == 0 or std.mem.eql(u8, ver, "latest"))
            try resolveLatestVersion(alloc, io, env, coord.group, coord.artifact, repositories)
        else
            e.value_ptr.*;
        try queue.append(alloc, .{ .group = coord.group, .artifact = coord.artifact, .version = resolved_ver, .scope = "test", .exclusions = .empty });
    }

    var visited_coords: StringSet = .empty;
    var head: usize = 0;

    while (head < queue.items.len) : (head += 1) {
        const item = queue.items[head];
        const key = try std.fmt.allocPrint(alloc, "{s}:{s}", .{ item.group, item.artifact });
        const wild = try std.fmt.allocPrint(alloc, "{s}:*", .{item.group});
        if (item.exclusions.contains(key) or item.exclusions.contains(wild) or item.exclusions.contains("*:*")) continue;

        const full = try std.fmt.allocPrint(alloc, "{s}:{s}", .{ key, item.version });
        if ((try visited_coords.fetchPut(alloc, full, {})) != null) continue;

        if (selected.get(key)) |existing| {
            if ((try compareVersions(alloc, item.version, existing.version)) != .gt) continue;
        }

        var parent_guard: StringSet = .empty;
        const pom = fetchPomWithParent(alloc, io, env, item.group, item.artifact, item.version, repositories, cache_dir, &parent_guard) catch ParsedPom{};

        var direct_deps: std.ArrayList([]const u8) = .empty;
        for (pom.dependencies.items) |dep| {
            if (dep.optional) continue;
            if (dep.scope.len > 0 and !std.mem.eql(u8, dep.scope, "compile") and !std.mem.eql(u8, dep.scope, "runtime")) continue;
            if (dep.version.len == 0 or std.mem.indexOf(u8, dep.version, "${") != null) continue;
            const dep_key = try std.fmt.allocPrint(alloc, "{s}:{s}", .{ dep.group, dep.artifact });
            if (item.exclusions.contains(dep_key)) continue;

            try direct_deps.append(alloc, try std.fmt.allocPrint(alloc, "{s}:{s}", .{ dep_key, dep.version }));
            var merged_excl = try item.exclusions.clone(alloc);
            var eit = dep.exclusions.iterator();
            while (eit.next()) |ee| try merged_excl.put(alloc, ee.key_ptr.*, {});
            try queue.append(alloc, .{
                .group = dep.group,
                .artifact = dep.artifact,
                .version = dep.version,
                .scope = item.scope,
                .exclusions = merged_excl,
            });
        }

        try selected.put(alloc, key, .{
            .version = item.version,
            .scope = item.scope,
            .deps = try direct_deps.toOwnedSlice(alloc),
        });
    }

    var packages: std.ArrayList(LockedPackage) = .empty;
    var sit = selected.iterator();
    while (sit.next()) |e| {
        const colon = std.mem.indexOfScalar(u8, e.key_ptr.*, ':').?;
        const group = e.key_ptr.*[0..colon];
        const artifact = e.key_ptr.*[colon + 1 ..];
        const info = try ensureJarCachedIn(alloc, io, env, cache_dir, group, artifact, e.value_ptr.version, repositories);
        try packages.append(alloc, .{
            .group = group,
            .artifact = artifact,
            .version = e.value_ptr.version,
            .sha256 = info.sha256,
            .url = info.url,
            .scope = e.value_ptr.scope,
            .dependencies = e.value_ptr.deps,
        });
    }

    return .{
        .alloc = alloc,
        .version = 1,
        .kotlin_version = kotlin_version,
        .packages = packages,
    };
}

test "parse pom and properties" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const xml =
        \\<project>
        \\  <groupId>com.example</groupId>
        \\  <artifactId>demo</artifactId>
        \\  <version>1.2.3</version>
        \\  <properties>
        \\    <dep.ver>2.0.0</dep.ver>
        \\  </properties>
        \\  <dependencies>
        \\    <dependency>
        \\      <groupId>org.jetbrains</groupId>
        \\      <artifactId>annotations</artifactId>
        \\      <version>${dep.ver}</version>
        \\    </dependency>
        \\    <dependency>
        \\      <groupId>junit</groupId>
        \\      <artifactId>junit</artifactId>
        \\      <version>4.13.2</version>
        \\      <scope>test</scope>
        \\    </dependency>
        \\  </dependencies>
        \\</project>
    ;
    const pom = try parsePom(alloc, xml);
    try std.testing.expectEqualStrings("com.example", pom.group);
    try std.testing.expectEqual(@as(usize, 2), pom.dependencies.items.len);
    try std.testing.expectEqualStrings("2.0.0", pom.dependencies.items[0].version);
    try std.testing.expectEqualStrings("test", pom.dependencies.items[1].scope);
}

test "parse maven metadata" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const xml =
        \\<metadata>
        \\  <groupId>org.jetbrains.kotlin</groupId>
        \\  <artifactId>kotlin-stdlib</artifactId>
        \\  <versioning>
        \\    <latest>2.4.21</latest>
        \\    <release>2.4.21</release>
        \\    <versions><version>2.4.20</version><version>2.4.21</version></versions>
        \\  </versioning>
        \\</metadata>
    ;
    const ver = try parseLatestVersionFromMetadata(alloc, xml);
    try std.testing.expectEqualStrings("2.4.21", ver.?);
}
