const std = @import("std");
const ir_types = @import("ir_types.zig");
const IrFile = ir_types.IrFile;
const IrDeclaration = ir_types.IrDeclaration;
const IrFunction = ir_types.IrFunction;
const IrClass = ir_types.IrClass;
const IrField = ir_types.IrField;
const IrValueParam = ir_types.IrValueParam;
const IrBody = ir_types.IrBody;
const IrStatement = ir_types.IrStatement;
const IrExpression = ir_types.IrExpression;
const IrBranch = ir_types.IrBranch;
const IrBranchCondition = ir_types.IrBranchCondition;
const ConeKotlinType = ir_types.ConeKotlinType;

pub const AddContinuationLowering = struct {
    pub fn lowerFile(alloc: std.mem.Allocator, file: *IrFile) !void {
        var new_decls: std.ArrayList(IrDeclaration) = .empty;
        for (file.declarations.items) |*decl| {
            switch (decl.*) {
                .function => |*f| {
                    if (f.is_suspend) {
                        try transformSuspendFunction(alloc, f, &new_decls, file.package_name);
                    }
                    try new_decls.append(alloc, decl.*);
                },
                .class => |*c| {
                    try lowerClass(alloc, c, file.package_name, &new_decls);
                    try new_decls.append(alloc, decl.*);
                },
                else => try new_decls.append(alloc, decl.*),
            }
        }
        file.declarations = new_decls;
    }

    fn lowerClass(alloc: std.mem.Allocator, c: *IrClass, package_name: []const u8, file_decls: *std.ArrayList(IrDeclaration)) !void {
        for (c.declarations.items) |*decl| {
            if (decl.* == .function and decl.function.is_suspend) {
                try transformSuspendFunction(alloc, &decl.function, file_decls, package_name);
            }
        }
    }

    fn transformSuspendFunction(
        alloc: std.mem.Allocator,
        f: *IrFunction,
        generated_decls: *std.ArrayList(IrDeclaration),
        package_prefix: []const u8,
    ) !void {
        const original_return_type = f.return_type;
        const cont_ty = try ir_types.makeClassType(alloc, "kotlin.coroutines.Continuation", &.{original_return_type}, false);
        try f.value_params.append(alloc, .{
            .name = "$completion",
            .param_type = cont_ty,
            .default_value = null,
            .index = @intCast(f.value_params.items.len),
            .span = f.span,
        });
        f.return_type = ConeKotlinType.any(true);

        const cont_class_name = try std.fmt.allocPrint(alloc, "{s}${s}$Continuation", .{ package_prefix, f.name });
        const sups = try alloc.dupe(ConeKotlinType, &.{try ir_types.makeClassType(alloc, "kotlin.coroutines.jvm.internal.ContinuationImpl", &.{}, false)});
        const ctor_params = try alloc.dupe(IrValueParam, &.{.{
            .name = "completion",
            .param_type = ConeKotlinType.any(true),
            .default_value = null,
            .index = 0,
            .span = f.span,
        }});
        var fields: std.ArrayList(IrDeclaration) = .empty;
        try fields.append(alloc, .{ .field = .{ .name = "result", .field_type = ConeKotlinType.any(true), .is_final = false, .is_static = false, .span = f.span } });
        try fields.append(alloc, .{ .field = .{ .name = "label", .field_type = ConeKotlinType.intType(), .is_final = false, .is_static = false, .span = f.span } });

        try generated_decls.append(alloc, .{ .class = .{
            .name = cont_class_name,
            .kind = .Class,
            .super_types = sups,
            .primary_constructor_params = ctor_params,
            .declarations = fields,
            .span = f.span,
        } });

        if (f.body) |*body| {
            const state_0_stmts = try body.statements.toOwnedSlice(alloc);
            const cases = try alloc.alloc(ir_types.IrStateCase, 1);
            cases[0] = .{ .state_id = 0, .statements = state_0_stmts };
            const label_expr = try (IrExpression{ .get_local = .{ .name = "$label", .ty = ConeKotlinType.intType(), .span = f.span } }).boxed(alloc);
            const switch_expr = try (IrExpression{ .state_switch = .{ .label_expr = label_expr, .cases = cases, .span = f.span } }).boxed(alloc);
            body.statements = .empty;
            try body.statements.append(alloc, .{ .expression = switch_expr });
        }

        f.origin = .SyntheticContinuation;
    }
};

pub const DefaultArgumentStubLowering = struct {
    pub fn lowerFile(alloc: std.mem.Allocator, file: *IrFile) !void {
        var new_decls: std.ArrayList(IrDeclaration) = .empty;
        for (file.declarations.items) |*decl| {
            switch (decl.*) {
                .function => |*f| {
                    var has_defaults = false;
                    for (f.value_params.items) |p| {
                        if (p.default_value != null) {
                            has_defaults = true;
                            break;
                        }
                    }
                    if (has_defaults) {
                        try new_decls.append(alloc, .{ .function = try createDefaultStubFunction(alloc, f) });
                    }
                    try new_decls.append(alloc, decl.*);
                },
                .class => |*c| {
                    try lowerClass(alloc, c);
                    try new_decls.append(alloc, decl.*);
                },
                else => try new_decls.append(alloc, decl.*),
            }
        }
        file.declarations = new_decls;
    }

    fn lowerClass(alloc: std.mem.Allocator, c: *IrClass) !void {
        var extra: std.ArrayList(IrDeclaration) = .empty;
        if (c.primary_constructor_params) |params| {
            var has_defaults = false;
            for (params) |p| {
                if (p.default_value != null) {
                    has_defaults = true;
                    break;
                }
            }
            if (has_defaults) {
                var stub_params: std.ArrayList(IrValueParam) = .empty;
                try stub_params.appendSlice(alloc, params);
                try stub_params.append(alloc, .{ .name = "$mask0", .param_type = ConeKotlinType.intType(), .default_value = null, .index = @intCast(stub_params.items.len), .span = c.span });
                try stub_params.append(alloc, .{
                    .name = "$marker",
                    .param_type = try ir_types.makeClassType(alloc, "kotlin.jvm.internal.DefaultConstructorMarker", &.{}, true),
                    .default_value = null,
                    .index = @intCast(stub_params.items.len),
                    .span = c.span,
                });
                try extra.append(alloc, .{ .function = .{
                    .name = "<init>$default",
                    .is_suspend = false,
                    .is_inline = false,
                    .is_static = false,
                    .visibility = .Public,
                    .receiver_type = null,
                    .value_params = stub_params,
                    .return_type = ConeKotlinType.unitType(),
                    .body = .{ .statements = .empty },
                    .origin = .SyntheticDefaultStub,
                    .span = c.span,
                } });
            }
        }

        for (c.declarations.items) |*decl| {
            if (decl.* == .function) {
                var has_defaults = false;
                for (decl.function.value_params.items) |p| {
                    if (p.default_value != null) {
                        has_defaults = true;
                        break;
                    }
                }
                if (has_defaults) {
                    try extra.append(alloc, .{ .function = try createDefaultStubFunction(alloc, &decl.function) });
                }
            }
        }
        try c.declarations.appendSlice(alloc, extra.items);
    }

    fn createDefaultStubFunction(alloc: std.mem.Allocator, f: *const IrFunction) !IrFunction {
        const stub_name = try std.fmt.allocPrint(alloc, "{s}$default", .{f.name});
        var stub_params: std.ArrayList(IrValueParam) = .empty;
        try stub_params.appendSlice(alloc, f.value_params.items);
        try stub_params.append(alloc, .{ .name = "$mask0", .param_type = ConeKotlinType.intType(), .default_value = null, .index = @intCast(stub_params.items.len), .span = f.span });
        try stub_params.append(alloc, .{ .name = "$handler", .param_type = ConeKotlinType.any(true), .default_value = null, .index = @intCast(stub_params.items.len), .span = f.span });

        var stmts: std.ArrayList(IrStatement) = .empty;
        var call_args: std.ArrayList(*const IrExpression) = .empty;

        for (f.value_params.items, 0..) |p, i| {
            if (p.default_value) |default_expr| {
                const bit: i64 = @as(i64, 1) << @intCast(i);
                const mask_local = try (IrExpression{ .get_local = .{ .name = "$mask0", .ty = ConeKotlinType.intType(), .span = p.span } }).boxed(alloc);
                const bit_const = try (IrExpression{ .const_int = .{ .value = bit, .ty = ConeKotlinType.intType(), .span = p.span } }).boxed(alloc);
                const and_args = try alloc.dupe(*const IrExpression, &.{bit_const});
                const and_call = try (IrExpression{ .call = .{
                    .callee = "and",
                    .receiver = mask_local,
                    .args = and_args,
                    .return_type = ConeKotlinType.intType(),
                    .is_inline = false,
                    .span = p.span,
                } }).boxed(alloc);
                const zero = try (IrExpression{ .const_int = .{ .value = 0, .ty = ConeKotlinType.intType(), .span = p.span } }).boxed(alloc);
                const neq_args = try alloc.dupe(*const IrExpression, &.{zero});
                const cond = try (IrExpression{ .call = .{
                    .callee = "notEquals",
                    .receiver = and_call,
                    .args = neq_args,
                    .return_type = ConeKotlinType.booleanType(),
                    .is_inline = false,
                    .span = p.span,
                } }).boxed(alloc);

                const target_local = try (IrExpression{ .get_local = .{ .name = p.name, .ty = p.param_type, .span = p.span } }).boxed(alloc);
                const assign_stmts = try alloc.dupe(IrStatement, &.{.{ .assignment = .{
                    .target = target_local,
                    .value = default_expr,
                    .span = p.span,
                } }});
                const blk_e = try (IrExpression{ .block = .{ .statements = assign_stmts, .result = null, .span = p.span } }).boxed(alloc);
                const conds = try alloc.dupe(IrBranchCondition, &.{.{ .expression = cond }});
                const branches = try alloc.dupe(IrBranch, &.{.{ .conditions = conds, .body = blk_e, .span = p.span }});
                const when_e = try (IrExpression{ .when_expr = .{ .subject = null, .branches = branches, .span = p.span } }).boxed(alloc);
                try stmts.append(alloc, .{ .expression = when_e });
            }
            try call_args.append(alloc, try (IrExpression{ .get_local = .{ .name = p.name, .ty = p.param_type, .span = p.span } }).boxed(alloc));
        }

        const delegate_call = try (IrExpression{ .call = .{
            .callee = f.name,
            .receiver = null,
            .args = try call_args.toOwnedSlice(alloc),
            .return_type = f.return_type,
            .is_inline = f.is_inline,
            .span = f.span,
        } }).boxed(alloc);
        const ret_e = try (IrExpression{ .return_expr = .{ .value = delegate_call, .span = f.span } }).boxed(alloc);
        try stmts.append(alloc, .{ .expression = ret_e });

        return .{
            .name = stub_name,
            .is_suspend = f.is_suspend,
            .is_inline = f.is_inline,
            .is_static = true,
            .visibility = .Public,
            .receiver_type = f.receiver_type,
            .value_params = stub_params,
            .return_type = f.return_type,
            .body = .{ .statements = stmts },
            .origin = .SyntheticDefaultStub,
            .span = f.span,
        };
    }
};

pub const FunctionInliningLowering = struct {
    pub fn lowerFile(alloc: std.mem.Allocator, file: *IrFile) !void {
        var inline_defs: std.StringHashMapUnmanaged(IrFunction) = .empty;
        for (file.declarations.items) |decl| {
            if (decl == .function and decl.function.is_inline and decl.function.body != null) {
                try inline_defs.put(alloc, decl.function.name, decl.function);
            }
        }
        for (file.declarations.items) |*decl| {
            try lowerDecl(alloc, decl, &inline_defs);
        }
    }

    fn lowerDecl(alloc: std.mem.Allocator, decl: *IrDeclaration, inline_defs: *const std.StringHashMapUnmanaged(IrFunction)) anyerror!void {
        switch (decl.*) {
            .function => |*f| {
                if (f.body) |*b| {
                    for (b.statements.items) |*stmt| {
                        stmt.* = try lowerStmt(alloc, stmt.*, inline_defs);
                    }
                }
            },
            .class => |*c| {
                for (c.declarations.items) |*inner| try lowerDecl(alloc, inner, inline_defs);
            },
            else => {},
        }
    }

    fn lowerStmt(alloc: std.mem.Allocator, stmt: IrStatement, inline_defs: *const std.StringHashMapUnmanaged(IrFunction)) anyerror!IrStatement {
        switch (stmt) {
            .declaration => |d| {
                var copy = d;
                try lowerDecl(alloc, &copy, inline_defs);
                return .{ .declaration = copy };
            },
            .expression => |e| return .{ .expression = try lowerExpr(alloc, e, inline_defs) },
            .assignment => |a| return .{ .assignment = .{
                .target = try lowerExpr(alloc, a.target, inline_defs),
                .value = try lowerExpr(alloc, a.value, inline_defs),
                .span = a.span,
            } },
        }
    }

    fn lowerExpr(alloc: std.mem.Allocator, expr: *const IrExpression, inline_defs: *const std.StringHashMapUnmanaged(IrFunction)) anyerror!*const IrExpression {
        switch (expr.*) {
            .call => |c| {
                const new_recv = if (c.receiver) |r| try lowerExpr(alloc, r, inline_defs) else null;
                var new_args = try alloc.alloc(*const IrExpression, c.args.len);
                for (c.args, 0..) |a, i| new_args[i] = try lowerExpr(alloc, a, inline_defs);

                if (inline_defs.get(c.callee)) |target_fn| {
                    if (try tryInlineCall(alloc, target_fn, new_args, c.span)) |inlined| {
                        return inlined;
                    }
                }
                const is_inline_col = c.is_inline or std.mem.eql(u8, c.callee, "map") or std.mem.eql(u8, c.callee, "customFilter") or std.mem.eql(u8, c.callee, "filter");
                return (IrExpression{ .call = .{
                    .callee = c.callee,
                    .receiver = new_recv,
                    .args = new_args,
                    .return_type = c.return_type,
                    .is_inline = is_inline_col,
                    .span = c.span,
                } }).boxed(alloc);
            },
            .block => |b| {
                const new_stmts = try alloc.alloc(IrStatement, b.statements.len);
                for (b.statements, 0..) |s, i| new_stmts[i] = try lowerStmt(alloc, s, inline_defs);
                const new_res = if (b.result) |r| try lowerExpr(alloc, r, inline_defs) else null;
                return (IrExpression{ .block = .{ .statements = new_stmts, .result = new_res, .span = b.span } }).boxed(alloc);
            },
            .when_expr => |w| {
                const new_subj = if (w.subject) |s| try lowerExpr(alloc, s, inline_defs) else null;
                const new_branches = try alloc.alloc(IrBranch, w.branches.len);
                for (w.branches, 0..) |br, i| {
                    new_branches[i] = .{ .conditions = br.conditions, .body = try lowerExpr(alloc, br.body, inline_defs), .span = br.span };
                }
                return (IrExpression{ .when_expr = .{ .subject = new_subj, .branches = new_branches, .span = w.span } }).boxed(alloc);
            },
            .for_expr => |f| return (IrExpression{ .for_expr = .{
                .variable = f.variable,
                .iterable = try lowerExpr(alloc, f.iterable, inline_defs),
                .body = try lowerExpr(alloc, f.body, inline_defs),
                .span = f.span,
            } }).boxed(alloc),
            .while_expr => |w| return (IrExpression{ .while_expr = .{
                .condition = try lowerExpr(alloc, w.condition, inline_defs),
                .body = try lowerExpr(alloc, w.body, inline_defs),
                .span = w.span,
            } }).boxed(alloc),
            .return_expr => |r| return (IrExpression{ .return_expr = .{
                .value = if (r.value) |v| try lowerExpr(alloc, v, inline_defs) else null,
                .span = r.span,
            } }).boxed(alloc),
            else => return expr,
        }
    }

    fn tryInlineCall(alloc: std.mem.Allocator, target_fn: IrFunction, args: []const *const IrExpression, call_span: ir_types.Span) !?*const IrExpression {
        const body = target_fn.body orelse return null;
        if (target_fn.value_params.items.len != args.len) return null;

        var bindings: std.StringHashMapUnmanaged(*const IrExpression) = .empty;
        for (target_fn.value_params.items, args) |param, arg| {
            try bindings.put(alloc, param.name, arg);
        }

        if (body.statements.items.len == 1) {
            if (body.statements.items[0] == .expression) {
                const e = body.statements.items[0].expression;
                if (e.* == .return_expr) {
                    if (e.return_expr.value) |inner| {
                        return try substituteExpr(alloc, inner, &bindings);
                    }
                }
            }
        }

        var stmts: std.ArrayList(IrStatement) = .empty;
        for (target_fn.value_params.items, args) |param, arg| {
            try stmts.append(alloc, .{ .declaration = .{ .property = .{
                .name = param.name,
                .prop_type = param.param_type,
                .is_val = true,
                .initializer = arg,
                .span = call_span,
            } } });
        }
        try stmts.appendSlice(alloc, body.statements.items);
        return try (IrExpression{ .block = .{
            .statements = try stmts.toOwnedSlice(alloc),
            .result = null,
            .span = call_span,
        } }).boxed(alloc);
    }

    fn substituteExpr(alloc: std.mem.Allocator, expr: *const IrExpression, bindings: *const std.StringHashMapUnmanaged(*const IrExpression)) anyerror!*const IrExpression {
        return switch (expr.*) {
            .get_local => |gl| bindings.get(gl.name) orelse expr,
            .call => |c| blk: {
                const new_recv = if (c.receiver) |r| try substituteExpr(alloc, r, bindings) else null;
                const new_args = try alloc.alloc(*const IrExpression, c.args.len);
                for (c.args, 0..) |a, i| new_args[i] = try substituteExpr(alloc, a, bindings);
                break :blk try (IrExpression{ .call = .{
                    .callee = c.callee,
                    .receiver = new_recv,
                    .args = new_args,
                    .return_type = c.return_type,
                    .is_inline = c.is_inline,
                    .span = c.span,
                } }).boxed(alloc);
            },
            else => expr,
        };
    }
};

pub const ValueClassLowering = struct {
    pub fn lowerFile(alloc: std.mem.Allocator, file: *IrFile) !void {
        var value_class_types: std.StringHashMapUnmanaged(ConeKotlinType) = .empty;
        for (file.declarations.items) |decl| {
            if (decl == .class and decl.class.kind == .ValueClass) {
                if (decl.class.primary_constructor_params) |params| {
                    if (params.len > 0) {
                        try value_class_types.put(alloc, decl.class.name, params[0].param_type);
                    }
                }
            }
        }
        if (value_class_types.count() == 0) return;

        for (file.declarations.items) |*decl| {
            if (decl.* == .function) {
                var needs_mangling = false;
                for (decl.function.value_params.items) |*p| {
                    if (p.param_type == .class_like) {
                        if (value_class_types.get(p.param_type.class_like.name)) |unboxed| {
                            p.param_type = unboxed;
                            needs_mangling = true;
                        }
                    }
                }
                if (needs_mangling) {
                    decl.function.name = try std.fmt.allocPrint(alloc, "{s}-impl", .{decl.function.name});
                }
            }
        }
    }
};

pub const LoweringPipeline = struct {
    pub fn run(alloc: std.mem.Allocator, file: *IrFile) !void {
        try AddContinuationLowering.lowerFile(alloc, file);
        try DefaultArgumentStubLowering.lowerFile(alloc, file);
        try FunctionInliningLowering.lowerFile(alloc, file);
        try ValueClassLowering.lowerFile(alloc, file);
    }
};
