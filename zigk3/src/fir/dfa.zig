const std = @import("std");
const ConeKotlinType = @import("cone_types.zig").ConeKotlinType;

pub const DfaState = struct {
    smart_casts: std.StringHashMapUnmanaged(ConeKotlinType),

    pub fn init() DfaState {
        return .{ .smart_casts = .empty };
    }

    pub fn clone(self: DfaState, alloc: std.mem.Allocator) !DfaState {
        return .{ .smart_casts = try self.smart_casts.clone(alloc) };
    }

    pub fn recordSmartCast(self: *DfaState, alloc: std.mem.Allocator, var_name: []const u8, cast_type: ConeKotlinType) !void {
        try self.smart_casts.put(alloc, var_name, cast_type);
    }

    pub fn getSmartCast(self: *const DfaState, var_name: []const u8) ?ConeKotlinType {
        return self.smart_casts.get(var_name);
    }

    pub fn merge(alloc: std.mem.Allocator, a: DfaState, b: DfaState) !DfaState {
        var merged: std.StringHashMapUnmanaged(ConeKotlinType) = .empty;
        var it = a.smart_casts.iterator();
        while (it.next()) |entry| {
            if (b.smart_casts.get(entry.key_ptr.*)) |ty_b| {
                if (entry.value_ptr.*.eql(ty_b)) {
                    try merged.put(alloc, entry.key_ptr.*, ty_b);
                }
            }
        }
        return .{ .smart_casts = merged };
    }
};
