const std = @import("std");
const fir = @import("fir");
pub const Span = @import("syntax").Span;

pub const ConeKotlinType = fir.ConeKotlinType;
pub const ConeNullability = fir.ConeNullability;
pub const ConeProjection = fir.ConeProjection;

pub fn makeClassType(alloc: std.mem.Allocator, name: []const u8, type_args: []const ConeKotlinType, is_nullable: bool) !ConeKotlinType {
    const projs = try alloc.alloc(ConeProjection, type_args.len);
    for (type_args, 0..) |t, i| {
        projs[i] = .{ .invariant = try t.boxed(alloc) };
    }
    return .{ .class_like = .{
        .name = name,
        .type_arguments = projs,
        .nullability = if (is_nullable) .nullable else .not_null,
    } };
}

pub const IrVisibility = enum { Public, Private, Protected, Internal };

pub const IrClassKind = enum { Class, Interface, DataClass, ValueClass, Enum, Object };

pub const IrDeclarationOrigin = enum {
    Defined,
    SyntheticContinuation,
    SyntheticDefaultStub,
    Inlined,
    Generated,
};

pub const IrTypeOpKind = enum { Is, NotIs, As, SafeAs, InstanceOf, CheckCast };

pub const IrModule = struct {
    name: []const u8,
    files: []const IrFile,
};

pub const IrFile = struct {
    file_name: []const u8,
    package_name: []const u8,
    declarations: std.ArrayList(IrDeclaration),
};

pub const IrDeclaration = union(enum) {
    function: IrFunction,
    class: IrClass,
    property: IrProperty,
    field: IrField,

    pub fn name(self: IrDeclaration) []const u8 {
        return switch (self) {
            .function => |f| f.name,
            .class => |c| c.name,
            .property => |p| p.name,
            .field => |f| f.name,
        };
    }
};

pub const IrFunction = struct {
    name: []const u8,
    is_suspend: bool,
    is_inline: bool,
    is_static: bool,
    visibility: IrVisibility,
    receiver_type: ?ConeKotlinType,
    value_params: std.ArrayList(IrValueParam),
    return_type: ConeKotlinType,
    body: ?IrBody,
    origin: IrDeclarationOrigin,
    span: Span,
};

pub const IrClass = struct {
    name: []const u8,
    kind: IrClassKind,
    super_types: []const ConeKotlinType,
    primary_constructor_params: ?[]const IrValueParam,
    declarations: std.ArrayList(IrDeclaration),
    span: Span,
};

pub const IrProperty = struct {
    name: []const u8,
    prop_type: ConeKotlinType,
    is_val: bool,
    initializer: ?*const IrExpression,
    span: Span,
};

pub const IrField = struct {
    name: []const u8,
    field_type: ConeKotlinType,
    is_final: bool,
    is_static: bool,
    span: Span,
};

pub const IrValueParam = struct {
    name: []const u8,
    param_type: ConeKotlinType,
    default_value: ?*const IrExpression,
    index: u32,
    span: Span,
};

pub const IrBody = struct {
    statements: std.ArrayList(IrStatement),
};

pub const IrStatement = union(enum) {
    declaration: IrDeclaration,
    assignment: struct {
        target: *const IrExpression,
        value: *const IrExpression,
        span: Span,
    },
    expression: *const IrExpression,
};

pub const IrBranch = struct {
    conditions: []const IrBranchCondition,
    body: *const IrExpression,
    span: Span,
};

pub const IrBranchCondition = union(enum) {
    expression: *const IrExpression,
    type_check: struct {
        target_type: ConeKotlinType,
        is_negated: bool,
    },
    else_branch,
};

pub const IrStateCase = struct {
    state_id: i32,
    statements: []const IrStatement,
};

pub const IrExpression = union(enum) {
    const_int: struct { value: i64, ty: ConeKotlinType, span: Span },
    const_float: struct { value: f64, ty: ConeKotlinType, span: Span },
    const_string: struct { value: []const u8, span: Span },
    const_boolean: struct { value: bool, span: Span },
    const_null: Span,
    get_local: struct { name: []const u8, ty: ConeKotlinType, span: Span },
    set_local: struct { name: []const u8, value: *const IrExpression, span: Span },
    get_field: struct {
        receiver: ?*const IrExpression,
        class_name: []const u8,
        field_name: []const u8,
        field_type: ConeKotlinType,
        span: Span,
    },
    set_field: struct {
        receiver: ?*const IrExpression,
        class_name: []const u8,
        field_name: []const u8,
        value: *const IrExpression,
        span: Span,
    },
    call: struct {
        callee: []const u8,
        receiver: ?*const IrExpression,
        args: []const *const IrExpression,
        return_type: ConeKotlinType,
        is_inline: bool,
        span: Span,
    },
    constructor_call: struct {
        class_name: []const u8,
        args: []const *const IrExpression,
        return_type: ConeKotlinType,
        span: Span,
    },
    block: struct {
        statements: []const IrStatement,
        result: ?*const IrExpression,
        span: Span,
    },
    when_expr: struct {
        subject: ?*const IrExpression,
        branches: []const IrBranch,
        span: Span,
    },
    for_expr: struct {
        variable: []const u8,
        iterable: *const IrExpression,
        body: *const IrExpression,
        span: Span,
    },
    while_expr: struct {
        condition: *const IrExpression,
        body: *const IrExpression,
        span: Span,
    },
    return_expr: struct {
        value: ?*const IrExpression,
        span: Span,
    },
    type_op: struct {
        op: IrTypeOpKind,
        expr: *const IrExpression,
        target_type: ConeKotlinType,
        span: Span,
    },
    string_template: struct {
        parts: []const *const IrExpression,
        span: Span,
    },
    lambda: struct {
        params: []const []const u8,
        body: []const IrStatement,
        return_type: ConeKotlinType,
        span: Span,
    },
    suspend_call: struct {
        callee: []const u8,
        args: []const *const IrExpression,
        return_type: ConeKotlinType,
        suspension_point: u32,
        span: Span,
    },
    state_switch: struct {
        label_expr: *const IrExpression,
        cases: []const IrStateCase,
        span: Span,
    },

    pub fn span(self: IrExpression) Span {
        return switch (self) {
            .const_int => |v| v.span,
            .const_float => |v| v.span,
            .const_string => |v| v.span,
            .const_boolean => |v| v.span,
            .const_null => |s| s,
            .get_local => |v| v.span,
            .set_local => |v| v.span,
            .get_field => |v| v.span,
            .set_field => |v| v.span,
            .call => |v| v.span,
            .constructor_call => |v| v.span,
            .block => |v| v.span,
            .when_expr => |v| v.span,
            .for_expr => |v| v.span,
            .while_expr => |v| v.span,
            .return_expr => |v| v.span,
            .type_op => |v| v.span,
            .string_template => |v| v.span,
            .lambda => |v| v.span,
            .suspend_call => |v| v.span,
            .state_switch => |v| v.span,
        };
    }

    pub fn boxed(self: IrExpression, alloc: std.mem.Allocator) !*const IrExpression {
        const p = try alloc.create(IrExpression);
        p.* = self;
        return p;
    }
};

pub fn exprContainsCallee(expr: *const IrExpression, target: []const u8) bool {
    return switch (expr.*) {
        .call => |c| blk: {
            if (std.mem.eql(u8, c.callee, target)) break :blk true;
            if (c.receiver) |r| if (exprContainsCallee(r, target)) break :blk true;
            for (c.args) |a| if (exprContainsCallee(a, target)) break :blk true;
            break :blk false;
        },
        .return_expr => |r| if (r.value) |v| exprContainsCallee(v, target) else false,
        .block => |b| blk: {
            for (b.statements) |s| {
                if (stmtContainsCallee(s, target)) break :blk true;
            }
            if (b.result) |res| if (exprContainsCallee(res, target)) break :blk true;
            break :blk false;
        },
        else => false,
    };
}

pub fn stmtContainsCallee(stmt: IrStatement, target: []const u8) bool {
    return switch (stmt) {
        .expression => |e| exprContainsCallee(e, target),
        .assignment => |a| exprContainsCallee(a.target, target) or exprContainsCallee(a.value, target),
        .declaration => |d| switch (d) {
            .property => |p| if (p.initializer) |init_e| exprContainsCallee(init_e, target) else false,
            else => false,
        },
    };
}
