const std = @import("std");
const ct = @import("cone_types.zig");
const ast = @import("syntax").ast;

pub const ConeKotlinType = ct.ConeKotlinType;
pub const ConeNullability = ct.ConeNullability;
pub const ConeProjection = ct.ConeProjection;

pub const NamedTypePair = struct {
    name: []const u8,
    ty: ConeKotlinType,
};

pub const PrimaryParamInfo = struct {
    name: []const u8,
    ty: ConeKotlinType,
    has_default: bool,
};

pub const FunctionSymbol = struct {
    name: []const u8,
    type_params: []const []const u8,
    receiver_type: ?ConeKotlinType,
    value_params: []const NamedTypePair,
    required_params: usize,
    is_vararg: bool,
    is_suspend: bool,
    has_body: bool,
    return_type: ConeKotlinType,
    modifiers: []const ast.Modifier,
};

pub const PropertySymbol = struct {
    name: []const u8,
    prop_type: ConeKotlinType,
    is_var: bool,
    modifiers: []const ast.Modifier,
};

pub const ClassSymbol = struct {
    name: []const u8,
    kind: ast.ClassKind,
    super_types: []const ConeKotlinType,
    primary_params: []const PrimaryParamInfo,
    methods: std.StringHashMapUnmanaged(std.ArrayList(FunctionSymbol)),
    properties: std.StringHashMapUnmanaged(PropertySymbol),
    modifiers: []const ast.Modifier,

    pub fn initEmpty(name: []const u8, kind: ast.ClassKind) ClassSymbol {
        return .{
            .name = name,
            .kind = kind,
            .super_types = &.{},
            .primary_params = &.{},
            .methods = .empty,
            .properties = .empty,
            .modifiers = &.{},
        };
    }

    pub fn addMethod(self: *ClassSymbol, alloc: std.mem.Allocator, func: FunctionSymbol) !void {
        const gop = try self.methods.getOrPut(alloc, func.name);
        if (!gop.found_existing) {
            gop.value_ptr.* = .empty;
        }
        try gop.value_ptr.append(alloc, func);
    }
};

pub const VariableSymbol = struct {
    name: []const u8,
    var_type: ConeKotlinType,
    is_var: bool,
};

pub const Scope = struct {
    alloc: std.mem.Allocator,
    parent: ?*const Scope,
    variables: std.StringHashMapUnmanaged(VariableSymbol),
    functions: std.StringHashMapUnmanaged(std.ArrayList(FunctionSymbol)),
    classes: std.StringHashMapUnmanaged(ClassSymbol),

    pub fn init(alloc: std.mem.Allocator) Scope {
        return .{
            .alloc = alloc,
            .parent = null,
            .variables = .empty,
            .functions = .empty,
            .classes = .empty,
        };
    }

    pub fn withParent(alloc: std.mem.Allocator, parent: *const Scope) Scope {
        return .{
            .alloc = alloc,
            .parent = parent,
            .variables = .empty,
            .functions = .empty,
            .classes = .empty,
        };
    }

    pub fn insertVariable(self: *Scope, var_sym: VariableSymbol) !void {
        try self.variables.put(self.alloc, var_sym.name, var_sym);
    }

    pub fn insertFunction(self: *Scope, func: FunctionSymbol) !void {
        const gop = try self.functions.getOrPut(self.alloc, func.name);
        if (!gop.found_existing) {
            gop.value_ptr.* = .empty;
        }
        try gop.value_ptr.append(self.alloc, func);
    }

    pub fn insertClass(self: *Scope, cls: ClassSymbol) !void {
        try self.classes.put(self.alloc, cls.name, cls);
    }

    pub fn findVariable(self: *const Scope, name: []const u8) ?VariableSymbol {
        if (self.variables.get(name)) |v| return v;
        if (self.parent) |p| return p.findVariable(name);
        return null;
    }

    pub fn findFunction(self: *const Scope, name: []const u8) ?[]const FunctionSymbol {
        if (self.functions.getPtr(name)) |list| return list.items;
        if (self.parent) |p| return p.findFunction(name);
        return null;
    }

    pub fn findClass(self: *const Scope, name: []const u8) ?ClassSymbol {
        if (self.classes.get(name)) |c| return c;
        if (self.parent) |p| return p.findClass(name);
        return null;
    }

    pub fn root(alloc: std.mem.Allocator) !Scope {
        var scope = Scope.init(alloc);

        const builtins = [_]struct { name: []const u8, kind: ast.ClassKind }{
            .{ .name = "Any", .kind = .class },
            .{ .name = "Int", .kind = .class },
            .{ .name = "Long", .kind = .class },
            .{ .name = "Float", .kind = .class },
            .{ .name = "Double", .kind = .class },
            .{ .name = "Boolean", .kind = .class },
            .{ .name = "String", .kind = .class },
            .{ .name = "Char", .kind = .class },
            .{ .name = "Unit", .kind = .class },
            .{ .name = "Nothing", .kind = .class },
            .{ .name = "Array", .kind = .class },
            .{ .name = "List", .kind = .interface },
            .{ .name = "MutableList", .kind = .interface },
            .{ .name = "Map", .kind = .interface },
            .{ .name = "Set", .kind = .interface },
        };

        const any_sups = try alloc.dupe(ConeKotlinType, &.{ConeKotlinType.any(false)});
        const star_projs = try alloc.dupe(ConeProjection, &.{.star});
        const list_ret = ConeKotlinType{ .class_like = .{ .name = "kotlin.collections.List", .type_arguments = star_projs, .nullability = .not_null } };

        for (builtins) |b| {
            var cls = ClassSymbol.initEmpty(b.name, b.kind);
            cls.super_types = any_sups;

            if (std.mem.eql(u8, b.name, "String") or std.mem.eql(u8, b.name, "Int") or std.mem.eql(u8, b.name, "Long")) {
                try cls.addMethod(alloc, .{
                    .name = "toString",
                    .type_params = &.{},
                    .receiver_type = null,
                    .value_params = &.{},
                    .required_params = 0,
                    .is_vararg = false,
                    .is_suspend = false,
                    .has_body = true,
                    .return_type = ConeKotlinType.stringType(),
                    .modifiers = &.{},
                });
            } else if (std.mem.eql(u8, b.name, "List") or std.mem.eql(u8, b.name, "MutableList")) {
                const add_p = try alloc.dupe(NamedTypePair, &.{.{ .name = "element", .ty = ConeKotlinType.any(true) }});
                try cls.addMethod(alloc, .{
                    .name = "add",
                    .type_params = &.{},
                    .receiver_type = null,
                    .value_params = add_p,
                    .required_params = 1,
                    .is_vararg = false,
                    .is_suspend = false,
                    .has_body = true,
                    .return_type = ConeKotlinType.booleanType(),
                    .modifiers = &.{},
                });
                const map_tp = try alloc.dupe([]const u8, &.{"R"});
                const map_p = try alloc.dupe(NamedTypePair, &.{.{ .name = "transform", .ty = ConeKotlinType.any(false) }});
                try cls.addMethod(alloc, .{
                    .name = "map",
                    .type_params = map_tp,
                    .receiver_type = null,
                    .value_params = map_p,
                    .required_params = 0,
                    .is_vararg = false,
                    .is_suspend = false,
                    .has_body = true,
                    .return_type = list_ret,
                    .modifiers = &.{},
                });
                const filt_p = try alloc.dupe(NamedTypePair, &.{.{ .name = "predicate", .ty = ConeKotlinType.any(false) }});
                try cls.addMethod(alloc, .{
                    .name = "filter",
                    .type_params = &.{},
                    .receiver_type = null,
                    .value_params = filt_p,
                    .required_params = 0,
                    .is_vararg = false,
                    .is_suspend = false,
                    .has_body = true,
                    .return_type = list_ret,
                    .modifiers = &.{},
                });
            }

            try scope.insertClass(cls);
        }

        const msg_param = try alloc.dupe(NamedTypePair, &.{.{ .name = "message", .ty = ConeKotlinType.any(true) }});
        try scope.insertFunction(.{
            .name = "println",
            .type_params = &.{},
            .receiver_type = null,
            .value_params = msg_param,
            .required_params = 0,
            .is_vararg = false,
            .is_suspend = false,
            .has_body = true,
            .return_type = ConeKotlinType.unitType(),
            .modifiers = &.{},
        });
        try scope.insertFunction(.{
            .name = "println",
            .type_params = &.{},
            .receiver_type = null,
            .value_params = &.{},
            .required_params = 0,
            .is_vararg = false,
            .is_suspend = false,
            .has_body = true,
            .return_type = ConeKotlinType.unitType(),
            .modifiers = &.{},
        });
        try scope.insertFunction(.{
            .name = "print",
            .type_params = &.{},
            .receiver_type = null,
            .value_params = msg_param,
            .required_params = 1,
            .is_vararg = false,
            .is_suspend = false,
            .has_body = true,
            .return_type = ConeKotlinType.unitType(),
            .modifiers = &.{},
        });

        const t_tp = try alloc.dupe([]const u8, &.{"T"});
        const elem_param = try alloc.dupe(NamedTypePair, &.{.{ .name = "elements", .ty = ConeKotlinType.any(true) }});
        const cols = [_]struct { fn_name: []const u8, col_type: []const u8 }{
            .{ .fn_name = "listOf", .col_type = "kotlin.collections.List" },
            .{ .fn_name = "mutableListOf", .col_type = "kotlin.collections.MutableList" },
            .{ .fn_name = "emptyList", .col_type = "kotlin.collections.List" },
            .{ .fn_name = "setOf", .col_type = "kotlin.collections.Set" },
            .{ .fn_name = "mutableSetOf", .col_type = "kotlin.collections.MutableSet" },
            .{ .fn_name = "emptySet", .col_type = "kotlin.collections.Set" },
            .{ .fn_name = "mapOf", .col_type = "kotlin.collections.Map" },
            .{ .fn_name = "mutableMapOf", .col_type = "kotlin.collections.MutableMap" },
            .{ .fn_name = "emptyMap", .col_type = "kotlin.collections.Map" },
        };
        for (cols) |c| {
            try scope.insertFunction(.{
                .name = c.fn_name,
                .type_params = t_tp,
                .receiver_type = null,
                .value_params = elem_param,
                .required_params = 0,
                .is_vararg = true,
                .is_suspend = false,
                .has_body = true,
                .return_type = .{ .class_like = .{ .name = c.col_type, .type_arguments = star_projs, .nullability = .not_null } },
                .modifiers = &.{},
            });
        }

        return scope;
    }
};
