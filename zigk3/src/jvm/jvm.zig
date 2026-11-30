const std = @import("std");
const syntax = @import("syntax");
const embedded = @import("embedded_runtime");
pub const classfile = @import("classfile.zig");
pub const bytecode = @import("bytecode.zig");
pub const jar_mod = @import("jar.zig");
pub const codegen_mod = @import("codegen.zig");

pub const ClassFile = classfile.ClassFile;
pub const CodeBuilder = bytecode.CodeBuilder;
pub const JarBuilder = jar_mod.JarBuilder;
pub const Codegen = codegen_mod.Codegen;
pub const CompiledClassBytes = codegen_mod.CompiledClassBytes;

pub const CompiledJar = struct {
    main_class: []const u8,
    bytes: []u8,
};

pub fn compileToClasses(alloc: std.mem.Allocator, file: *const syntax.ast.KtFile, source_name: []const u8) ![]CompiledClassBytes {
    var cg = Codegen.init(alloc);
    return cg.compileFile(file, source_name);
}

pub fn compileToJar(alloc: std.mem.Allocator, file: *const syntax.ast.KtFile, source_name: []const u8) !CompiledJar {
    const classes = try compileToClasses(alloc, file, source_name);
    var jb = JarBuilder.init(alloc);

    var main_class: ?[]const u8 = null;
    for (classes) |cls| {
        if (std.mem.endsWith(u8, cls.name, "Kt")) {
            main_class = cls.name;
        }
        const file_path = try std.fmt.allocPrint(alloc, "{s}.class", .{cls.name});
        try jb.addFile(file_path, cls.bytes);
    }

    const mc_name = main_class orelse "MainKt";
    try jb.setMainClass(mc_name);
    return .{
        .main_class = mc_name,
        .bytes = try jb.build(),
    };
}

test "classfile magic" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    var cf = try ClassFile.init(alloc, "Test", "java/lang/Object");
    const bytes = try cf.toBytes();
    try std.testing.expectEqualSlices(u8, &.{ 0xCA, 0xFE, 0xBA, 0xBE }, bytes[0..4]);
}

test "jar structure" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    var jb = JarBuilder.init(alloc);
    try jb.addFile("Test.txt", "Hello, Kotlin3!");
    try jb.setMainClass("TestKt");
    const bytes = try jb.build();
    try std.testing.expect(bytes.len > 30);
    try std.testing.expectEqualSlices(u8, &.{ 0x50, 0x4b, 0x03, 0x04 }, bytes[0..4]);
}

test "constant pool large integers and doubles" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    var cf = try ClassFile.init(alloc, "MathUtil", "java/lang/Object");
    const i_idx = try cf.cp.addInteger(2_000_000);
    const l_idx = try cf.cp.addLong(10_000_000_000);
    const d_idx = try cf.cp.addDouble(1_000_000.0);
    try std.testing.expect(i_idx >= 1);
    try std.testing.expect(l_idx >= 1);
    try std.testing.expect(d_idx >= 1);

    const bytes = try cf.toBytes();
    try std.testing.expectEqualSlices(u8, &.{ 0xCA, 0xFE, 0xBA, 0xBE }, bytes[0..4]);
}

test "compile data class and long function" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const source =
        \\data class Pair32(val first: Int, val second: Int)
        \\
        \\fun calculate(count: Int): Pair32 {
        \\    var acc = 0L
        \\    var i = 0
        \\    while (i < count) {
        \\        acc += i.toLong()
        \\        i++
        \\    }
        \\    return Pair32(count, acc.toInt())
        \\}
    ;
    var lexer = syntax.Lexer.init(source);
    const tokens = try lexer.tokenize(alloc);
    var parser = syntax.Parser.init(alloc, tokens, @intCast(source.len));
    const file = try parser.parseFile();

    const classes = try compileToClasses(alloc, &file, "Test.kt");
    try std.testing.expectEqual(@as(usize, 2), classes.len);
    for (classes) |c| {
        try std.testing.expectEqualSlices(u8, &.{ 0xCA, 0xFE, 0xBA, 0xBE }, c.bytes[0..4]);
    }
}

test "compile examples when interface lambdas" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const cases = [_]struct { fname: []const u8, src: []const u8 }{
        .{ .fname = "ex2.kt", .src = embedded.ex2_kt },
        .{ .fname = "ex3.kt", .src = embedded.ex3_kt },
        .{ .fname = "ex4.kt", .src = embedded.ex4_kt },
    };
    for (cases) |tc| {
        var lexer = syntax.Lexer.init(tc.src);
        const tokens = try lexer.tokenize(alloc);
        var parser = syntax.Parser.init(alloc, tokens, @intCast(tc.src.len));
        const file = try parser.parseFile();
        const classes = try compileToClasses(alloc, &file, tc.fname);
        try std.testing.expect(classes.len > 0);
    }
}
