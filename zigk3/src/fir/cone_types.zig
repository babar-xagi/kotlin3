const std = @import("std");

pub const ConeNullability = enum {
    not_null,
    nullable,
    flexible,
};

pub const ConeProjection = union(enum) {
    star,
    invariant: *const ConeKotlinType,
    in_proj: *const ConeKotlinType,
    out_proj: *const ConeKotlinType,

    pub fn eql(a: ConeProjection, b: ConeProjection) bool {
        if (@intFromEnum(a) != @intFromEnum(b)) return false;
        return switch (a) {
            .star => true,
            .invariant => |ta| ta.eql(b.invariant.*),
            .in_proj => |ta| ta.eql(b.in_proj.*),
            .out_proj => |ta| ta.eql(b.out_proj.*),
        };
    }
};

pub const ConeKotlinType = union(enum) {
    class_like: struct {
        name: []const u8,
        type_arguments: []const ConeProjection,
        nullability: ConeNullability,
    },
    type_parameter: struct {
        name: []const u8,
        nullability: ConeNullability,
    },
    flexible: struct {
        lower_bound: *const ConeKotlinType,
        upper_bound: *const ConeKotlinType,
    },
    intersection: struct {
        intersected_types: []const ConeKotlinType,
    },
    unit,
    nothing: ConeNullability,
    unknown,

    pub fn boxed(self: ConeKotlinType, alloc: std.mem.Allocator) !*const ConeKotlinType {
        const p = try alloc.create(ConeKotlinType);
        p.* = self;
        return p;
    }

    pub fn any(nullable: bool) ConeKotlinType {
        return .{ .class_like = .{
            .name = "kotlin.Any",
            .type_arguments = &.{},
            .nullability = if (nullable) .nullable else .not_null,
        } };
    }

    pub fn intType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Int", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn longType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Long", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn floatType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Float", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn doubleType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Double", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn booleanType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Boolean", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn stringType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.String", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn charType() ConeKotlinType {
        return .{ .class_like = .{ .name = "kotlin.Char", .type_arguments = &.{}, .nullability = .not_null } };
    }

    pub fn unitType() ConeKotlinType {
        return .unit;
    }

    pub fn nothingType() ConeKotlinType {
        return .{ .nothing = .not_null };
    }

    pub fn isNullable(self: ConeKotlinType) bool {
        return switch (self) {
            .class_like => |c| c.nullability == .nullable,
            .type_parameter => |tp| tp.nullability == .nullable,
            .nothing => |n| n == .nullable,
            .flexible => |fl| fl.upper_bound.isNullable(),
            .intersection => |isec| blk: {
                for (isec.intersected_types) |t| {
                    if (!t.isNullable()) break :blk false;
                }
                break :blk true;
            },
            .unit, .unknown => false,
        };
    }

    pub fn makeNullable(self: ConeKotlinType) ConeKotlinType {
        return switch (self) {
            .class_like => |c| .{ .class_like = .{ .name = c.name, .type_arguments = c.type_arguments, .nullability = .nullable } },
            .type_parameter => |tp| .{ .type_parameter = .{ .name = tp.name, .nullability = .nullable } },
            .nothing => .{ .nothing = .nullable },
            else => self,
        };
    }

    pub fn makeNotNull(self: ConeKotlinType) ConeKotlinType {
        return switch (self) {
            .class_like => |c| .{ .class_like = .{ .name = c.name, .type_arguments = c.type_arguments, .nullability = .not_null } },
            .type_parameter => |tp| .{ .type_parameter = .{ .name = tp.name, .nullability = .not_null } },
            .nothing => .{ .nothing = .not_null },
            else => self,
        };
    }

    pub fn eql(self: ConeKotlinType, other: ConeKotlinType) bool {
        if (@intFromEnum(self) != @intFromEnum(other)) return false;
        return switch (self) {
            .class_like => |a| blk: {
                const b = other.class_like;
                if (a.nullability != b.nullability) break :blk false;
                if (!std.mem.eql(u8, a.name, b.name)) break :blk false;
                if (a.type_arguments.len != b.type_arguments.len) break :blk false;
                for (a.type_arguments, b.type_arguments) |pa, pb| {
                    if (!pa.eql(pb)) break :blk false;
                }
                break :blk true;
            },
            .type_parameter => |a| a.nullability == other.type_parameter.nullability and std.mem.eql(u8, a.name, other.type_parameter.name),
            .flexible => |a| a.lower_bound.eql(other.flexible.lower_bound.*) and a.upper_bound.eql(other.flexible.upper_bound.*),
            .intersection => |a| blk: {
                const b = other.intersection;
                if (a.intersected_types.len != b.intersected_types.len) break :blk false;
                for (a.intersected_types, b.intersected_types) |ta, tb| {
                    if (!ta.eql(tb)) break :blk false;
                }
                break :blk true;
            },
            .unit, .unknown => true,
            .nothing => |n| n == other.nothing,
        };
    }

    pub fn isSubtypeOf(self: ConeKotlinType, expected: ConeKotlinType) bool {
        if (self.eql(expected) or expected == .unknown or self == .unknown) return true;

        if (self == .nothing) {
            if (self.nothing == .not_null) return true;
            if (self.nothing == .nullable and expected.isNullable()) return true;
        }

        if (expected == .class_like) {
            const exp_c = expected.class_like;
            if (std.mem.eql(u8, exp_c.name, "kotlin.Any") and exp_c.nullability == .nullable) return true;
            if (std.mem.eql(u8, exp_c.name, "kotlin.Any") and exp_c.nullability == .not_null and !self.isNullable()) return true;
        }

        if (self == .class_like and expected == .class_like) {
            const act = self.class_like;
            const exp = expected.class_like;
            if (act.nullability == .nullable and exp.nullability == .not_null) return false;

            const is_collection_subtype =
                (std.mem.eql(u8, act.name, "kotlin.collections.MutableList") and
                    (std.mem.eql(u8, exp.name, "kotlin.collections.List") or
                        std.mem.eql(u8, exp.name, "kotlin.collections.Collection") or
                        std.mem.eql(u8, exp.name, "kotlin.collections.Iterable"))) or
                (std.mem.eql(u8, act.name, "kotlin.collections.List") and
                    (std.mem.eql(u8, exp.name, "kotlin.collections.Collection") or
                        std.mem.eql(u8, exp.name, "kotlin.collections.Iterable"))) or
                (std.mem.eql(u8, act.name, "kotlin.collections.MutableSet") and
                    (std.mem.eql(u8, exp.name, "kotlin.collections.Set") or
                        std.mem.eql(u8, exp.name, "kotlin.collections.Collection") or
                        std.mem.eql(u8, exp.name, "kotlin.collections.Iterable"))) or
                (std.mem.eql(u8, act.name, "kotlin.collections.MutableMap") and
                    std.mem.eql(u8, exp.name, "kotlin.collections.Map"));

            if (std.mem.eql(u8, act.name, exp.name) or is_collection_subtype) {
                if (act.type_arguments.len != exp.type_arguments.len) return true;
                for (act.type_arguments, exp.type_arguments) |a, e| {
                    if (a == .invariant and e == .invariant) {
                        if (!a.invariant.isSubtypeOf(e.invariant.*)) return false;
                    }
                }
                return true;
            }

            if ((std.mem.eql(u8, act.name, "kotlin.Int") and std.mem.eql(u8, exp.name, "kotlin.Long")) or
                (std.mem.eql(u8, act.name, "kotlin.Int") and std.mem.eql(u8, exp.name, "kotlin.Number")) or
                (std.mem.eql(u8, act.name, "kotlin.Long") and std.mem.eql(u8, exp.name, "kotlin.Number")) or
                (std.mem.eql(u8, act.name, "kotlin.Float") and std.mem.eql(u8, exp.name, "kotlin.Double")))
            {
                return true;
            }
        }

        return false;
    }

    pub fn format(self: ConeKotlinType, w: *std.Io.Writer) std.Io.Writer.Error!void {
        switch (self) {
            .class_like => |c| {
                const short_name = if (std.mem.lastIndexOfScalar(u8, c.name, '.')) |dot| c.name[dot + 1 ..] else c.name;
                try w.writeAll(short_name);
                if (c.type_arguments.len > 0) {
                    try w.writeByte('<');
                    for (c.type_arguments, 0..) |arg, i| {
                        if (i > 0) try w.writeAll(", ");
                        switch (arg) {
                            .star => try w.writeByte('*'),
                            .invariant => |t| try t.format(w),
                            .in_proj => |t| {
                                try w.writeAll("in ");
                                try t.format(w);
                            },
                            .out_proj => |t| {
                                try w.writeAll("out ");
                                try t.format(w);
                            },
                        }
                    }
                    try w.writeByte('>');
                }
                if (c.nullability == .nullable) try w.writeByte('?');
            },
            .type_parameter => |tp| {
                try w.writeAll(tp.name);
                if (tp.nullability == .nullable) try w.writeByte('?');
            },
            .flexible => |fl| {
                try fl.lower_bound.format(w);
                try w.writeAll("..");
                try fl.upper_bound.format(w);
            },
            .intersection => |isec| {
                for (isec.intersected_types, 0..) |t, i| {
                    if (i > 0) try w.writeAll(" & ");
                    try t.format(w);
                }
            },
            .unit => try w.writeAll("Unit"),
            .nothing => |n| {
                if (n == .nullable) try w.writeAll("Nothing?") else try w.writeAll("Nothing");
            },
            .unknown => try w.writeAll("<unknown>"),
        }
    }

    pub fn display(self: ConeKotlinType, alloc: std.mem.Allocator) ![]const u8 {
        var aw = std.Io.Writer.Allocating.init(alloc);
        try self.format(&aw.writer);
        return try aw.toOwnedSlice();
    }
};
