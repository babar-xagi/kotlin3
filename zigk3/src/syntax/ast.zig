const std = @import("std");
pub const Span = @import("span.zig").Span;

pub const KtFile = struct {
    package: ?PackageHeader,
    imports: []const ImportDirective,
    declarations: []const Declaration,
    span: Span,
};

pub const Ident = struct {
    name: []const u8,
    span: Span,

    pub fn init(name: []const u8, s: Span) Ident {
        return .{ .name = name, .span = s };
    }
};

pub const QualifiedName = struct {
    parts: []const Ident,
    span: Span,

    pub fn toString(self: QualifiedName, alloc: std.mem.Allocator) ![]const u8 {
        if (self.parts.len == 1) return self.parts[0].name;
        var buf: std.ArrayList(u8) = .empty;
        for (self.parts, 0..) |part, i| {
            if (i > 0) try buf.append(alloc, '.');
            try buf.appendSlice(alloc, part.name);
        }
        return try buf.toOwnedSlice(alloc);
    }
};

pub const PackageHeader = struct {
    name: QualifiedName,
    span: Span,
};

pub const ImportDirective = struct {
    path: QualifiedName,
    is_star: bool,
    alias: ?Ident,
    span: Span,
};

pub const Declaration = union(enum) {
    function: NamedFunction,
    property: PropertyDeclaration,
    class: ClassDeclaration,

    pub fn span(self: Declaration) Span {
        return switch (self) {
            .function => |f| f.span,
            .property => |p| p.span,
            .class => |c| c.span,
        };
    }
};

pub const NamedFunction = struct {
    modifiers: []const Modifier,
    type_params: []const Ident,
    receiver_type: ?*const TypeRef,
    name: Ident,
    value_params: []const ValueParam,
    return_type: ?*const TypeRef,
    body: ?FunctionBody,
    span: Span,
};

pub const FunctionBody = union(enum) {
    block: []const Statement,
    expression: *const Expression,
};

pub const ValueParam = struct {
    is_val: bool,
    is_var: bool,
    name: Ident,
    type_ref: *const TypeRef,
    default_value: ?*const Expression,
    span: Span,
};

pub const PropertyDeclaration = struct {
    modifiers: []const Modifier,
    is_var: bool,
    name: Ident,
    type_ref: ?*const TypeRef,
    initializer: ?*const Expression,
    span: Span,
};

pub const ClassKind = enum {
    class,
    interface,
    object,
    data_class,
    enum_class,
    sealed_class,
    annotation_class,
};

pub const SuperTypeInvocation = struct {
    type_ref: *const TypeRef,
    arguments: ?[]const ValueArgument,
    span: Span,
};

pub const ClassDeclaration = struct {
    modifiers: []const Modifier,
    kind: ClassKind,
    name: Ident,
    primary_constructor_params: ?[]const ValueParam,
    super_types: []const SuperTypeInvocation,
    declarations: []const Declaration,
    span: Span,
};

pub const Modifier = enum {
    Public,
    Private,
    Protected,
    Internal,
    Open,
    Final,
    Abstract,
    Sealed,
    Data,
    Inline,
    Suspend,
    Override,
    Operator,
    Infix,
    Tailrec,
    External,
    Annotation,
    Companion,
    Const,
    Lateinit,
    Vararg,
    Actual,
    Expect,
};

pub const TypeRef = union(enum) {
    user: struct {
        name: QualifiedName,
        type_args: []const *const TypeRef,
        is_nullable: bool,
        span: Span,
    },
    function: struct {
        params: []const *const TypeRef,
        return_type: *const TypeRef,
        is_nullable: bool,
        span: Span,
    },
    nullable: struct {
        inner: *const TypeRef,
        span: Span,
    },

    pub fn span(self: TypeRef) Span {
        return switch (self) {
            .user => |u| u.span,
            .function => |f| f.span,
            .nullable => |n| n.span,
        };
    }
};

pub const Statement = union(enum) {
    declaration: Declaration,
    assignment: struct {
        target: *const Expression,
        op: AssignOp,
        value: *const Expression,
        span: Span,
    },
    expression: *const Expression,
};

pub const Expression = union(enum) {
    integer_literal: struct { value: i64, span: Span },
    long_literal: struct { value: i64, span: Span },
    float_literal: struct { value: f64, span: Span },
    boolean_literal: struct { value: bool, span: Span },
    string_literal: struct { value: []const u8, span: Span },
    string_template: struct { parts: []const *const Expression, span: Span },
    null_literal: Span,
    identifier: Ident,
    this: Span,
    super: Span,
    binary: struct {
        left: *const Expression,
        op: BinaryOp,
        right: *const Expression,
        span: Span,
    },
    unary: struct {
        op: UnaryOp,
        expr: *const Expression,
        is_prefix: bool,
        span: Span,
    },
    call: struct {
        callee: *const Expression,
        type_args: []const *const TypeRef,
        args: []const ValueArgument,
        trailing_lambda: ?*const Expression,
        span: Span,
    },
    member_access: struct {
        target: *const Expression,
        member: Ident,
        is_safe: bool,
        span: Span,
    },
    index_access: struct {
        target: *const Expression,
        indices: []const *const Expression,
        span: Span,
    },
    if_expr: struct {
        condition: *const Expression,
        then_branch: *const Expression,
        else_branch: ?*const Expression,
        span: Span,
    },
    when_expr: struct {
        subject: ?*const Expression,
        entries: []const WhenEntry,
        span: Span,
    },
    block: struct {
        statements: []const Statement,
        span: Span,
    },
    lambda: struct {
        params: []const Ident,
        body: []const Statement,
        span: Span,
    },
    return_expr: struct {
        value: ?*const Expression,
        span: Span,
    },
    break_expr: Span,
    continue_expr: Span,
    for_expr: struct {
        variable: Ident,
        iterable: *const Expression,
        body: *const Expression,
        span: Span,
    },
    while_expr: struct {
        condition: *const Expression,
        body: *const Expression,
        is_do_while: bool,
        span: Span,
    },

    pub fn span(self: Expression) Span {
        return switch (self) {
            .integer_literal => |v| v.span,
            .long_literal => |v| v.span,
            .float_literal => |v| v.span,
            .boolean_literal => |v| v.span,
            .string_literal => |v| v.span,
            .string_template => |v| v.span,
            .null_literal => |s| s,
            .identifier => |id| id.span,
            .this => |s| s,
            .super => |s| s,
            .binary => |b| b.span,
            .unary => |u| u.span,
            .call => |c| c.span,
            .member_access => |m| m.span,
            .index_access => |ix| ix.span,
            .if_expr => |i| i.span,
            .when_expr => |w| w.span,
            .block => |b| b.span,
            .lambda => |l| l.span,
            .return_expr => |r| r.span,
            .break_expr => |s| s,
            .continue_expr => |s| s,
            .for_expr => |f| f.span,
            .while_expr => |w| w.span,
        };
    }
};

pub const ValueArgument = struct {
    name: ?Ident,
    value: *const Expression,
    span: Span,
};

pub const WhenEntry = struct {
    conditions: []const WhenCondition,
    body: *const Expression,
    span: Span,
};

pub const WhenCondition = union(enum) {
    expression: *const Expression,
    is_type: struct { type_ref: *const TypeRef, is_negated: bool },
    in_range: struct { expr: *const Expression, is_negated: bool },
};

pub const BinaryOp = union(enum) {
    add,
    sub,
    mul,
    div,
    mod,
    eq,
    not_eq,
    identity_eq,
    identity_not_eq,
    less,
    less_eq,
    greater,
    greater_eq,
    and_op,
    or_op,
    elvis,
    range,
    range_exclusive,
    in_op,
    not_in,
    is_op,
    not_is,
    as_op,
    as_safe,
    shl,
    shr,
    ushr,
    bit_and,
    bit_or,
    bit_xor,
    until,
    down_to,
    step,
    infix: []const u8,
};

pub const UnaryOp = enum {
    neg,
    pos,
    not,
    inc,
    dec,
};

pub const AssignOp = enum {
    assign,
    plus_assign,
    minus_assign,
    mul_assign,
    div_assign,
    mod_assign,
};
