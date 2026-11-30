const std = @import("std");
const syntax = @import("syntax");
const ast = syntax.ast;
const Span = syntax.Span;
const ir_types = @import("ir_types.zig");
const IrFile = ir_types.IrFile;
const IrDeclaration = ir_types.IrDeclaration;
const IrFunction = ir_types.IrFunction;
const IrClass = ir_types.IrClass;
const IrClassKind = ir_types.IrClassKind;
const IrProperty = ir_types.IrProperty;
const IrValueParam = ir_types.IrValueParam;
const IrBody = ir_types.IrBody;
const IrStatement = ir_types.IrStatement;
const IrExpression = ir_types.IrExpression;
const IrBranch = ir_types.IrBranch;
const IrBranchCondition = ir_types.IrBranchCondition;
const ConeKotlinType = ir_types.ConeKotlinType;

pub const Fir2Ir = struct {
    alloc: std.mem.Allocator,
    package_name: []const u8,

    pub fn init(alloc: std.mem.Allocator) Fir2Ir {
        return .{
            .alloc = alloc,
            .package_name = "",
        };
    }

    fn containsModifier(mods: []const ast.Modifier, target: ast.Modifier) bool {
        for (mods) |m| if (m == target) return true;
        return false;
    }

    fn allocExpr(self: *Fir2Ir, e: IrExpression) !*const IrExpression {
        const p = try self.alloc.create(IrExpression);
        p.* = e;
        return p;
    }

    pub fn convertFile(self: *Fir2Ir, file: *const ast.KtFile, file_name: []const u8) !IrFile {
        const pkg_name = if (file.package) |p| try p.name.toString(self.alloc) else "";
        self.package_name = pkg_name;

        var declarations: std.ArrayList(IrDeclaration) = try .initCapacity(self.alloc, file.declarations.len);
        for (file.declarations) |decl| {
            if (try self.convertDeclaration(decl)) |ir_d| {
                try declarations.append(self.alloc, ir_d);
            }
        }

        return .{
            .file_name = file_name,
            .package_name = pkg_name,
            .declarations = declarations,
        };
    }

    pub fn convertDeclaration(self: *Fir2Ir, decl: ast.Declaration) anyerror!?IrDeclaration {
        return switch (decl) {
            .function => |f| .{ .function = try self.convertFunction(f) },
            .class => |c| .{ .class = try self.convertClass(c) },
            .property => |p| .{ .property = try self.convertProperty(p) },
        };
    }

    pub fn convertFunction(self: *Fir2Ir, f: ast.NamedFunction) anyerror!IrFunction {
        const is_suspend = containsModifier(f.modifiers, .Suspend);
        const is_inline = containsModifier(f.modifiers, .Inline);
        const receiver_type: ?ConeKotlinType = if (f.receiver_type) |tr| try self.convertTypeRef(tr) else null;
        const return_type = if (f.return_type) |tr| try self.convertTypeRef(tr) else ConeKotlinType.unitType();

        var value_params: std.ArrayList(IrValueParam) = try .initCapacity(self.alloc, f.value_params.len);
        for (f.value_params, 0..) |p, idx| {
            const ptype = try self.convertTypeRef(p.type_ref);
            const default_val = if (p.default_value) |dv| try self.convertExpression(dv) else null;
            try value_params.append(self.alloc, .{
                .name = p.name.name,
                .param_type = ptype,
                .default_value = default_val,
                .index = @intCast(idx),
                .span = p.span,
            });
        }

        const body: ?IrBody = if (f.body) |b| switch (b) {
            .block => |stmts| blk: {
                var ir_stmts: std.ArrayList(IrStatement) = try .initCapacity(self.alloc, stmts.len);
                for (stmts) |s| try ir_stmts.append(self.alloc, try self.convertStatement(s));
                break :blk .{ .statements = ir_stmts };
            },
            .expression => |expr| blk: {
                var ir_stmts: std.ArrayList(IrStatement) = try .initCapacity(self.alloc, 1);
                const ret_expr = try self.allocExpr(.{ .return_expr = .{
                    .value = try self.convertExpression(expr),
                    .span = expr.span(),
                } });
                try ir_stmts.append(self.alloc, .{ .expression = ret_expr });
                break :blk .{ .statements = ir_stmts };
            },
        } else null;

        return .{
            .name = f.name.name,
            .is_suspend = is_suspend,
            .is_inline = is_inline,
            .is_static = false,
            .visibility = .Public,
            .receiver_type = receiver_type,
            .value_params = value_params,
            .return_type = return_type,
            .body = body,
            .origin = .Defined,
            .span = f.span,
        };
    }

    pub fn convertClass(self: *Fir2Ir, c: ast.ClassDeclaration) anyerror!IrClass {
        const kind: IrClassKind = switch (c.kind) {
            .interface => .Interface,
            .data_class => .DataClass,
            .enum_class => .Enum,
            else => if (containsModifier(c.modifiers, .Inline)) .ValueClass else .Class,
        };

        var super_types: std.ArrayList(ConeKotlinType) = try .initCapacity(self.alloc, c.super_types.len);
        for (c.super_types) |st| {
            try super_types.append(self.alloc, try self.convertTypeRef(st.type_ref));
        }

        const primary_params: ?[]const IrValueParam = if (c.primary_constructor_params) |params| blk: {
            var list: std.ArrayList(IrValueParam) = try .initCapacity(self.alloc, params.len);
            for (params, 0..) |p, idx| {
                const ptype = try self.convertTypeRef(p.type_ref);
                const def = if (p.default_value) |dv| try self.convertExpression(dv) else null;
                try list.append(self.alloc, .{
                    .name = p.name.name,
                    .param_type = ptype,
                    .default_value = def,
                    .index = @intCast(idx),
                    .span = p.span,
                });
            }
            break :blk try list.toOwnedSlice(self.alloc);
        } else null;

        var declarations: std.ArrayList(IrDeclaration) = try .initCapacity(self.alloc, c.declarations.len);
        for (c.declarations) |d| {
            if (try self.convertDeclaration(d)) |ir_d| {
                try declarations.append(self.alloc, ir_d);
            }
        }

        return .{
            .name = c.name.name,
            .kind = kind,
            .super_types = try super_types.toOwnedSlice(self.alloc),
            .primary_constructor_params = primary_params,
            .declarations = declarations,
            .span = c.span,
        };
    }

    pub fn convertProperty(self: *Fir2Ir, p: ast.PropertyDeclaration) anyerror!IrProperty {
        const prop_type = if (p.type_ref) |tr| try self.convertTypeRef(tr) else ConeKotlinType.any(false);
        const initializer = if (p.initializer) |init_e| try self.convertExpression(init_e) else null;
        return .{
            .name = p.name.name,
            .prop_type = prop_type,
            .is_val = !p.is_var,
            .initializer = initializer,
            .span = p.span,
        };
    }

    pub fn convertStatement(self: *Fir2Ir, stmt: ast.Statement) anyerror!IrStatement {
        return switch (stmt) {
            .declaration => |d| blk: {
                if (try self.convertDeclaration(d)) |ir_d| {
                    break :blk .{ .declaration = ir_d };
                }
                break :blk .{ .expression = try self.allocExpr(.{ .const_null = Span.init(0, 0) }) };
            },
            .assignment => |a| .{ .assignment = .{
                .target = try self.convertExpression(a.target),
                .value = try self.convertExpression(a.value),
                .span = a.span,
            } },
            .expression => |e| .{ .expression = try self.convertExpression(e) },
        };
    }

    pub fn convertExpression(self: *Fir2Ir, expr: *const ast.Expression) anyerror!*const IrExpression {
        switch (expr.*) {
            .integer_literal => |v| return self.allocExpr(.{ .const_int = .{ .value = v.value, .ty = ConeKotlinType.intType(), .span = v.span } }),
            .long_literal => |v| return self.allocExpr(.{ .const_int = .{ .value = v.value, .ty = ConeKotlinType.longType(), .span = v.span } }),
            .float_literal => |v| return self.allocExpr(.{ .const_float = .{ .value = v.value, .ty = ConeKotlinType.doubleType(), .span = v.span } }),
            .boolean_literal => |v| return self.allocExpr(.{ .const_boolean = .{ .value = v.value, .span = v.span } }),
            .string_literal => |v| {
                if (std.mem.indexOfScalar(u8, v.value, '$') != null) {
                    return self.convertInterpolatedString(v.value, v.span);
                }
                return self.allocExpr(.{ .const_string = .{ .value = v.value, .span = v.span } });
            },
            .string_template => |st| {
                var ir_parts: std.ArrayList(*const IrExpression) = try .initCapacity(self.alloc, st.parts.len);
                for (st.parts) |p| try ir_parts.append(self.alloc, try self.convertExpression(p));
                return self.allocExpr(.{ .string_template = .{ .parts = try ir_parts.toOwnedSlice(self.alloc), .span = st.span } });
            },
            .null_literal => |s| return self.allocExpr(.{ .const_null = s }),
            .this => |s| return self.allocExpr(.{ .get_local = .{ .name = "this", .ty = ConeKotlinType.any(false), .span = s } }),
            .identifier => |id| return self.allocExpr(.{ .get_local = .{ .name = id.name, .ty = ConeKotlinType.any(true), .span = id.span } }),
            .unary => |u| {
                const inner_ir = try self.convertExpression(u.expr);
                const callee_name: []const u8 = switch (u.op) {
                    .neg => "unaryMinus",
                    .pos => "unaryPlus",
                    .not => "not",
                    .inc => "inc",
                    .dec => "dec",
                };
                return self.allocExpr(.{
                    .call = .{
                        .callee = callee_name,
                        .receiver = inner_ir,
                        .args = &.{},
                        .return_type = ConeKotlinType.any(true),
                        .is_inline = false,
                        .span = u.span,
                    },
                });
            },
            .member_access => |m| {
                const target_ir = try self.convertExpression(m.target);
                return self.allocExpr(.{
                    .get_field = .{
                        .receiver = target_ir,
                        .class_name = "",
                        .field_name = m.member.name,
                        .field_type = ConeKotlinType.any(true),
                        .span = m.span,
                    },
                });
            },
            .index_access => |ix| {
                const target_ir = try self.convertExpression(ix.target);
                var args: std.ArrayList(*const IrExpression) = try .initCapacity(self.alloc, ix.indices.len);
                for (ix.indices) |idx_e| try args.append(self.alloc, try self.convertExpression(idx_e));
                return self.allocExpr(.{
                    .call = .{
                        .callee = "get",
                        .receiver = target_ir,
                        .args = try args.toOwnedSlice(self.alloc),
                        .return_type = ConeKotlinType.any(true),
                        .is_inline = false,
                        .span = ix.span,
                    },
                });
            },
            .lambda => |l| {
                var pnames: std.ArrayList([]const u8) = try .initCapacity(self.alloc, l.params.len);
                for (l.params) |p| try pnames.append(self.alloc, p.name);
                var body: std.ArrayList(IrStatement) = try .initCapacity(self.alloc, l.body.len);
                for (l.body) |s| try body.append(self.alloc, try self.convertStatement(s));
                return self.allocExpr(.{
                    .lambda = .{
                        .params = try pnames.toOwnedSlice(self.alloc),
                        .body = try body.toOwnedSlice(self.alloc),
                        .return_type = ConeKotlinType.any(true),
                        .span = l.span,
                    },
                });
            },
            .binary => |b| {
                const left_ir = try self.convertExpression(b.left);
                const right_ir = try self.convertExpression(b.right);
                const callee_name: []const u8 = switch (b.op) {
                    .add => "plus",
                    .sub => "minus",
                    .mul => "times",
                    .div => "div",
                    .mod => "rem",
                    .range => "rangeTo",
                    .eq => "equals",
                    .not_eq => "notEquals",
                    else => "binaryOp",
                };
                const args = try self.alloc.alloc(*const IrExpression, 1);
                args[0] = right_ir;
                return self.allocExpr(.{
                    .call = .{
                        .callee = callee_name,
                        .receiver = left_ir,
                        .args = args,
                        .return_type = ConeKotlinType.any(true),
                        .is_inline = false,
                        .span = b.span,
                    },
                });
            },
            .call => |c| {
                var ir_args: std.ArrayList(*const IrExpression) = try .initCapacity(self.alloc, c.args.len + 1);
                for (c.args) |arg| try ir_args.append(self.alloc, try self.convertExpression(arg.value));
                if (c.trailing_lambda) |lambda| try ir_args.append(self.alloc, try self.convertExpression(lambda));
                const args_slice = try ir_args.toOwnedSlice(self.alloc);

                switch (c.callee.*) {
                    .member_access => |ma| {
                        const target_ir = try self.convertExpression(ma.target);
                        return self.allocExpr(.{
                            .call = .{
                                .callee = ma.member.name,
                                .receiver = target_ir,
                                .args = args_slice,
                                .return_type = ConeKotlinType.any(true),
                                .is_inline = std.mem.eql(u8, ma.member.name, "map") or std.mem.eql(u8, ma.member.name, "filter"),
                                .span = c.span,
                            },
                        });
                    },
                    .identifier => |id| {
                        return self.allocExpr(.{
                            .call = .{
                                .callee = id.name,
                                .receiver = null,
                                .args = args_slice,
                                .return_type = ConeKotlinType.any(true),
                                .is_inline = false,
                                .span = c.span,
                            },
                        });
                    },
                    else => {
                        const callee_ir = try self.convertExpression(c.callee);
                        return self.allocExpr(.{
                            .call = .{
                                .callee = "invoke",
                                .receiver = callee_ir,
                                .args = args_slice,
                                .return_type = ConeKotlinType.any(true),
                                .is_inline = false,
                                .span = c.span,
                            },
                        });
                    },
                }
            },
            .when_expr => |w| {
                const subject_ir = if (w.subject) |s| try self.convertExpression(s) else null;
                var branches: std.ArrayList(IrBranch) = try .initCapacity(self.alloc, w.entries.len);
                for (w.entries) |entry| {
                    var conds: std.ArrayList(IrBranchCondition) = .empty;
                    if (entry.conditions.len == 0) {
                        try conds.append(self.alloc, .else_branch);
                    } else {
                        for (entry.conditions) |cond| {
                            switch (cond) {
                                .expression => |e| try conds.append(self.alloc, .{ .expression = try self.convertExpression(e) }),
                                .is_type => |it| try conds.append(self.alloc, .{ .type_check = .{
                                    .target_type = try self.convertTypeRef(it.type_ref),
                                    .is_negated = it.is_negated,
                                } }),
                                .in_range => |ir_r| {
                                    const range_ir = try self.convertExpression(ir_r.expr);
                                    const call_e = try self.allocExpr(.{
                                        .call = .{
                                            .callee = if (ir_r.is_negated) "notContains" else "contains",
                                            .receiver = range_ir,
                                            .args = &.{},
                                            .return_type = ConeKotlinType.booleanType(),
                                            .is_inline = false,
                                            .span = ir_r.expr.span(),
                                        },
                                    });
                                    try conds.append(self.alloc, .{ .expression = call_e });
                                },
                            }
                        }
                    }
                    try branches.append(self.alloc, .{
                        .conditions = try conds.toOwnedSlice(self.alloc),
                        .body = try self.convertExpression(entry.body),
                        .span = entry.span,
                    });
                }
                return self.allocExpr(.{
                    .when_expr = .{
                        .subject = subject_ir,
                        .branches = try branches.toOwnedSlice(self.alloc),
                        .span = w.span,
                    },
                });
            },
            .for_expr => |f| return self.allocExpr(.{
                .for_expr = .{
                    .variable = f.variable.name,
                    .iterable = try self.convertExpression(f.iterable),
                    .body = try self.convertExpression(f.body),
                    .span = f.span,
                },
            }),
            .while_expr => |w| return self.allocExpr(.{
                .while_expr = .{
                    .condition = try self.convertExpression(w.condition),
                    .body = try self.convertExpression(w.body),
                    .span = w.span,
                },
            }),
            .if_expr => |if_e| {
                const cond_ir = try self.convertExpression(if_e.condition);
                const then_ir = try self.convertExpression(if_e.then_branch);
                var branches: std.ArrayList(IrBranch) = .empty;
                const c0 = try self.alloc.alloc(IrBranchCondition, 1);
                c0[0] = .{ .expression = cond_ir };
                try branches.append(self.alloc, .{ .conditions = c0, .body = then_ir, .span = if_e.then_branch.span() });
                if (if_e.else_branch) |eb| {
                    const c1 = try self.alloc.alloc(IrBranchCondition, 1);
                    c1[0] = .else_branch;
                    try branches.append(self.alloc, .{ .conditions = c1, .body = try self.convertExpression(eb), .span = eb.span() });
                }
                return self.allocExpr(.{
                    .when_expr = .{ .subject = null, .branches = try branches.toOwnedSlice(self.alloc), .span = if_e.span },
                });
            },
            .block => |b| {
                var ir_stmts: std.ArrayList(IrStatement) = try .initCapacity(self.alloc, b.statements.len);
                for (b.statements) |s| try ir_stmts.append(self.alloc, try self.convertStatement(s));
                return self.allocExpr(.{
                    .block = .{ .statements = try ir_stmts.toOwnedSlice(self.alloc), .result = null, .span = b.span },
                });
            },
            .return_expr => |r| return self.allocExpr(.{
                .return_expr = .{
                    .value = if (r.value) |v| try self.convertExpression(v) else null,
                    .span = r.span,
                },
            }),
            else => return self.allocExpr(.{ .const_null = expr.span() }),
        }
    }

    fn convertInterpolatedString(self: *Fir2Ir, s: []const u8, span: Span) !*const IrExpression {
        var i: usize = 0;
        var parts: std.ArrayList(*const IrExpression) = .empty;
        var lit_buf: std.ArrayList(u8) = .empty;

        while (i < s.len) {
            if (s[i] == '$' and i + 1 < s.len) {
                if (lit_buf.items.len > 0) {
                    try parts.append(self.alloc, try self.allocExpr(.{ .const_string = .{ .value = try lit_buf.toOwnedSlice(self.alloc), .span = span } }));
                }
                i += 1;
                var var_name: []const u8 = "";
                if (s[i] == '{') {
                    i += 1;
                    const start = i;
                    while (i < s.len and s[i] != '}') : (i += 1) {}
                    var_name = s[start..i];
                    if (i < s.len) i += 1;
                } else {
                    const start = i;
                    while (i < s.len and (std.ascii.isAlphanumeric(s[i]) or s[i] == '_')) : (i += 1) {}
                    var_name = s[start..i];
                }
                try parts.append(self.alloc, try self.allocExpr(.{ .get_local = .{ .name = var_name, .ty = ConeKotlinType.any(true), .span = span } }));
            } else {
                try lit_buf.append(self.alloc, s[i]);
                i += 1;
            }
        }
        if (lit_buf.items.len > 0) {
            try parts.append(self.alloc, try self.allocExpr(.{ .const_string = .{ .value = try lit_buf.toOwnedSlice(self.alloc), .span = span } }));
        }
        return self.allocExpr(.{ .string_template = .{ .parts = try parts.toOwnedSlice(self.alloc), .span = span } });
    }

    pub fn convertTypeRef(self: *Fir2Ir, tr: *const ast.TypeRef) anyerror!ConeKotlinType {
        switch (tr.*) {
            .user => |u| {
                const n = try u.name.toString(self.alloc);
                if (std.mem.eql(u8, n, "Int")) return ConeKotlinType.intType();
                if (std.mem.eql(u8, n, "Long")) return ConeKotlinType.longType();
                if (std.mem.eql(u8, n, "Float")) return ConeKotlinType.floatType();
                if (std.mem.eql(u8, n, "Double")) return ConeKotlinType.doubleType();
                if (std.mem.eql(u8, n, "Boolean")) return ConeKotlinType.booleanType();
                if (std.mem.eql(u8, n, "String")) return ConeKotlinType.stringType();
                if (std.mem.eql(u8, n, "Unit")) return ConeKotlinType.unitType();
                if (std.mem.eql(u8, n, "Any")) return ConeKotlinType.any(u.is_nullable);
                if (std.mem.eql(u8, n, "Nothing")) return ConeKotlinType.nothingType();

                const args = try self.alloc.alloc(ConeKotlinType, u.type_args.len);
                for (u.type_args, 0..) |a, idx| args[idx] = try self.convertTypeRef(a);
                return ir_types.makeClassType(self.alloc, n, args, u.is_nullable);
            },
            .function => |f| {
                var all_types = try self.alloc.alloc(ConeKotlinType, f.params.len + 1);
                for (f.params, 0..) |p, idx| all_types[idx] = try self.convertTypeRef(p);
                all_types[f.params.len] = try self.convertTypeRef(f.return_type);
                return ir_types.makeClassType(self.alloc, "kotlin.Function", all_types, false);
            },
            .nullable => |n| {
                return (try self.convertTypeRef(n.inner)).makeNullable();
            },
        }
    }
};
