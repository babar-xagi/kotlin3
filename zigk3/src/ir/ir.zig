const std = @import("std");
const syntax = @import("syntax");
pub const ir_types = @import("ir_types.zig");
pub const fir2ir = @import("fir2ir.zig");
pub const lowerings = @import("lowerings.zig");

pub const IrFile = ir_types.IrFile;
pub const IrDeclaration = ir_types.IrDeclaration;
pub const IrFunction = ir_types.IrFunction;
pub const IrClass = ir_types.IrClass;
pub const IrExpression = ir_types.IrExpression;
pub const IrStatement = ir_types.IrStatement;
pub const Fir2Ir = fir2ir.Fir2Ir;
pub const LoweringPipeline = lowerings.LoweringPipeline;

pub fn compileToLoweredIr(alloc: std.mem.Allocator, file: *const syntax.ast.KtFile, file_name: []const u8) !IrFile {
    var conv = Fir2Ir.init(alloc);
    var ir_file = try conv.convertFile(file, file_name);
    try LoweringPipeline.run(alloc, &ir_file);
    return ir_file;
}

pub fn formatIrFile(file: IrFile, w: *std.Io.Writer) std.Io.Writer.Error!void {
    try w.print("IrFile(file_name={s}, package_name={s}, declarations=[\n", .{ file.file_name, file.package_name });
    for (file.declarations.items) |d| {
        switch (d) {
            .function => |f| try w.print("  IrFunction(name={s}, params={d}, suspend={}, inline={}, origin={s})\n", .{
                f.name, f.value_params.items.len, f.is_suspend, f.is_inline, @tagName(f.origin),
            }),
            .class => |c| try w.print("  IrClass(name={s}, kind={s}, members={d})\n", .{
                c.name, @tagName(c.kind), c.declarations.items.len,
            }),
            .property => |p| try w.print("  IrProperty(name={s}, val={})\n", .{ p.name, p.is_val }),
            .field => |fld| try w.print("  IrField(name={s})\n", .{fld.name}),
        }
    }
    try w.writeAll("])");
}

test "coroutine cps lowering" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\package test.coroutine
        \\suspend fun asyncTask(): String {
        \\    return "Done"
        \\}
    ;
    var lexer = syntax.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = syntax.Parser.init(alloc, tokens, @intCast(code.len));
    const ast_file = try parser.parseFile();

    const ir_file = try compileToLoweredIr(alloc, &ast_file, "coroutine.kt");

    var found_fn: ?IrFunction = null;
    var has_cont_class = false;
    for (ir_file.declarations.items) |d| {
        switch (d) {
            .function => |f| if (std.mem.eql(u8, f.name, "asyncTask")) {
                found_fn = f;
            },
            .class => |c| if (std.mem.indexOf(u8, c.name, "asyncTask$Continuation") != null) {
                has_cont_class = true;
            },
            else => {},
        }
    }
    const f = found_fn orelse return error.TestUnexpectedResult;
    try std.testing.expect(f.is_suspend);
    try std.testing.expectEqual(@as(usize, 1), f.value_params.items.len);
    try std.testing.expectEqualStrings("$completion", f.value_params.items[0].name);
    try std.testing.expect(f.return_type.isNullable());
    try std.testing.expect(has_cont_class);
}

test "default argument stub lowering" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\package test.defaults
        \\fun greet(name: String, prefix: String = "Hello"): String {
        \\    return "$prefix $name"
        \\}
    ;
    var lexer = syntax.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = syntax.Parser.init(alloc, tokens, @intCast(code.len));
    const ast_file = try parser.parseFile();

    const ir_file = try compileToLoweredIr(alloc, &ast_file, "defaults.kt");

    var has_orig = false;
    var stub_fn: ?IrFunction = null;
    for (ir_file.declarations.items) |d| {
        if (std.mem.eql(u8, d.name(), "greet")) has_orig = true;
        if (d == .function and std.mem.eql(u8, d.name(), "greet$default")) stub_fn = d.function;
    }
    try std.testing.expect(has_orig);
    const stub = stub_fn orelse return error.TestUnexpectedResult;
    try std.testing.expectEqual(@as(usize, 4), stub.value_params.items.len);
    try std.testing.expectEqualStrings("$mask0", stub.value_params.items[2].name);
}

test "function inlining lowering" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\package test.inlining
        \\inline fun doubleIt(x: Int): Int = x * 2
        \\fun main(): Int = doubleIt(21)
    ;
    var lexer = syntax.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = syntax.Parser.init(alloc, tokens, @intCast(code.len));
    const ast_file = try parser.parseFile();

    const ir_file = try compileToLoweredIr(alloc, &ast_file, "inline.kt");

    var main_fn: ?IrFunction = null;
    for (ir_file.declarations.items) |d| {
        if (d == .function and std.mem.eql(u8, d.name(), "main")) main_fn = d.function;
    }
    const mf = main_fn orelse return error.TestUnexpectedResult;
    const stmt = mf.body.?.statements.items[0];
    try std.testing.expect(ir_types.stmtContainsCallee(stmt, "times"));
}
