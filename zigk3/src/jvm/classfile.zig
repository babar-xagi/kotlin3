const std = @import("std");

pub const CpEntry = union(enum) {
    utf8: []const u8,
    integer: i32,
    float: f32,
    long: i64,
    double: f64,
    dummy,
    class: u16,
    string: u16,
    fieldref: struct { class_index: u16, name_and_type_index: u16 },
    methodref: struct { class_index: u16, name_and_type_index: u16 },
    interface_methodref: struct { class_index: u16, name_and_type_index: u16 },
    name_and_type: struct { name_index: u16, descriptor_index: u16 },
};

inline fn packPair(a: u16, b: u16) u32 {
    return (@as(u32, a) << 16) | @as(u32, b);
}

fn appendBe16(alloc: std.mem.Allocator, list: *std.ArrayList(u8), v: u16) !void {
    var buf: [2]u8 = undefined;
    std.mem.writeInt(u16, &buf, v, .big);
    try list.appendSlice(alloc, &buf);
}

fn appendBe32(alloc: std.mem.Allocator, list: *std.ArrayList(u8), v: u32) !void {
    var buf: [4]u8 = undefined;
    std.mem.writeInt(u32, &buf, v, .big);
    try list.appendSlice(alloc, &buf);
}

fn appendBeI32(alloc: std.mem.Allocator, list: *std.ArrayList(u8), v: i32) !void {
    var buf: [4]u8 = undefined;
    std.mem.writeInt(i32, &buf, v, .big);
    try list.appendSlice(alloc, &buf);
}

fn appendBe64(alloc: std.mem.Allocator, list: *std.ArrayList(u8), v: u64) !void {
    var buf: [8]u8 = undefined;
    std.mem.writeInt(u64, &buf, v, .big);
    try list.appendSlice(alloc, &buf);
}

fn appendBeI64(alloc: std.mem.Allocator, list: *std.ArrayList(u8), v: i64) !void {
    var buf: [8]u8 = undefined;
    std.mem.writeInt(i64, &buf, v, .big);
    try list.appendSlice(alloc, &buf);
}

pub const ConstantPool = struct {
    alloc: std.mem.Allocator,
    entries: std.ArrayList(CpEntry),
    utf8_map: std.StringHashMapUnmanaged(u16),
    int_map: std.AutoHashMapUnmanaged(i32, u16),
    class_map: std.AutoHashMapUnmanaged(u16, u16),
    string_map: std.AutoHashMapUnmanaged(u16, u16),
    nat_map: std.AutoHashMapUnmanaged(u32, u16),
    method_map: std.AutoHashMapUnmanaged(u32, u16),
    field_map: std.AutoHashMapUnmanaged(u32, u16),
    long_map: std.AutoHashMapUnmanaged(i64, u16),
    double_map: std.AutoHashMapUnmanaged(u64, u16),

    pub fn init(alloc: std.mem.Allocator) ConstantPool {
        return .{
            .alloc = alloc,
            .entries = .empty,
            .utf8_map = .empty,
            .int_map = .empty,
            .class_map = .empty,
            .string_map = .empty,
            .nat_map = .empty,
            .method_map = .empty,
            .field_map = .empty,
            .long_map = .empty,
            .double_map = .empty,
        };
    }

    pub fn addUtf8(self: *ConstantPool, s: []const u8) !u16 {
        if (self.utf8_map.get(s)) |idx| return idx;
        const owned = try self.alloc.dupe(u8, s);
        try self.entries.append(self.alloc, .{ .utf8 = owned });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.utf8_map.put(self.alloc, owned, idx);
        return idx;
    }

    pub fn addClass(self: *ConstantPool, internal_name: []const u8) !u16 {
        const name_idx = try self.addUtf8(internal_name);
        if (self.class_map.get(name_idx)) |idx| return idx;
        try self.entries.append(self.alloc, .{ .class = name_idx });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.class_map.put(self.alloc, name_idx, idx);
        return idx;
    }

    pub fn addString(self: *ConstantPool, s: []const u8) !u16 {
        const str_idx = try self.addUtf8(s);
        if (self.string_map.get(str_idx)) |idx| return idx;
        try self.entries.append(self.alloc, .{ .string = str_idx });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.string_map.put(self.alloc, str_idx, idx);
        return idx;
    }

    pub fn addNameAndType(self: *ConstantPool, name: []const u8, descriptor: []const u8) !u16 {
        const n_idx = try self.addUtf8(name);
        const d_idx = try self.addUtf8(descriptor);
        const key = packPair(n_idx, d_idx);
        if (self.nat_map.get(key)) |idx| return idx;
        try self.entries.append(self.alloc, .{ .name_and_type = .{ .name_index = n_idx, .descriptor_index = d_idx } });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.nat_map.put(self.alloc, key, idx);
        return idx;
    }

    pub fn addMethodref(self: *ConstantPool, class_name: []const u8, name: []const u8, descriptor: []const u8) !u16 {
        const c_idx = try self.addClass(class_name);
        const nat_idx = try self.addNameAndType(name, descriptor);
        const key = packPair(c_idx, nat_idx);
        if (self.method_map.get(key)) |idx| return idx;
        try self.entries.append(self.alloc, .{ .methodref = .{ .class_index = c_idx, .name_and_type_index = nat_idx } });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.method_map.put(self.alloc, key, idx);
        return idx;
    }

    pub fn addFieldref(self: *ConstantPool, class_name: []const u8, name: []const u8, descriptor: []const u8) !u16 {
        const c_idx = try self.addClass(class_name);
        const nat_idx = try self.addNameAndType(name, descriptor);
        const key = packPair(c_idx, nat_idx);
        if (self.field_map.get(key)) |idx| return idx;
        try self.entries.append(self.alloc, .{ .fieldref = .{ .class_index = c_idx, .name_and_type_index = nat_idx } });
        const idx: u16 = @intCast(self.entries.items.len);
        try self.field_map.put(self.alloc, key, idx);
        return idx;
    }

    pub fn addInterfaceMethodref(self: *ConstantPool, class_name: []const u8, name: []const u8, descriptor: []const u8) !u16 {
        const c_idx = try self.addClass(class_name);
        const nat_idx = try self.addNameAndType(name, descriptor);
        try self.entries.append(self.alloc, .{ .interface_methodref = .{ .class_index = c_idx, .name_and_type_index = nat_idx } });
        return @intCast(self.entries.items.len);
    }

    pub fn addInteger(self: *ConstantPool, val: i32) !u16 {
        if (self.int_map.get(val)) |idx| return idx;
        const idx: u16 = @intCast(self.entries.items.len + 1);
        try self.entries.append(self.alloc, .{ .integer = val });
        try self.int_map.put(self.alloc, val, idx);
        return idx;
    }

    pub fn addLong(self: *ConstantPool, val: i64) !u16 {
        if (self.long_map.get(val)) |idx| return idx;
        const idx: u16 = @intCast(self.entries.items.len + 1);
        try self.entries.append(self.alloc, .{ .long = val });
        try self.entries.append(self.alloc, .dummy);
        try self.long_map.put(self.alloc, val, idx);
        return idx;
    }

    pub fn addDouble(self: *ConstantPool, val: f64) !u16 {
        const bits: u64 = @bitCast(val);
        if (self.double_map.get(bits)) |idx| return idx;
        const idx: u16 = @intCast(self.entries.items.len + 1);
        try self.entries.append(self.alloc, .{ .double = val });
        try self.entries.append(self.alloc, .dummy);
        try self.double_map.put(self.alloc, bits, idx);
        return idx;
    }

    pub fn writeTo(self: *const ConstantPool, alloc: std.mem.Allocator, out: *std.ArrayList(u8)) !void {
        const count: u16 = @intCast(self.entries.items.len + 1);
        try appendBe16(alloc, out, count);

        for (self.entries.items) |entry| {
            switch (entry) {
                .utf8 => |s| {
                    try out.append(alloc, 1);
                    try appendBe16(alloc, out, @intCast(s.len));
                    try out.appendSlice(alloc, s);
                },
                .integer => |v| {
                    try out.append(alloc, 3);
                    try appendBeI32(alloc, out, v);
                },
                .float => |v| {
                    try out.append(alloc, 4);
                    try appendBe32(alloc, out, @bitCast(v));
                },
                .long => |v| {
                    try out.append(alloc, 5);
                    try appendBeI64(alloc, out, v);
                },
                .double => |v| {
                    try out.append(alloc, 6);
                    try appendBe64(alloc, out, @bitCast(v));
                },
                .dummy => {},
                .class => |name_idx| {
                    try out.append(alloc, 7);
                    try appendBe16(alloc, out, name_idx);
                },
                .string => |str_idx| {
                    try out.append(alloc, 8);
                    try appendBe16(alloc, out, str_idx);
                },
                .fieldref => |fr| {
                    try out.append(alloc, 9);
                    try appendBe16(alloc, out, fr.class_index);
                    try appendBe16(alloc, out, fr.name_and_type_index);
                },
                .methodref => |mr| {
                    try out.append(alloc, 10);
                    try appendBe16(alloc, out, mr.class_index);
                    try appendBe16(alloc, out, mr.name_and_type_index);
                },
                .interface_methodref => |imr| {
                    try out.append(alloc, 11);
                    try appendBe16(alloc, out, imr.class_index);
                    try appendBe16(alloc, out, imr.name_and_type_index);
                },
                .name_and_type => |nat| {
                    try out.append(alloc, 12);
                    try appendBe16(alloc, out, nat.name_index);
                    try appendBe16(alloc, out, nat.descriptor_index);
                },
            }
        }
    }
};

pub const ExceptionHandler = struct {
    start_pc: u16,
    end_pc: u16,
    handler_pc: u16,
    catch_type: u16,
};

pub const CodeAttr = struct {
    max_stack: u16,
    max_locals: u16,
    bytecode: []const u8,
    exception_table: std.ArrayList(ExceptionHandler),

    pub fn init(max_stack: u16, max_locals: u16, bytecode: []const u8) CodeAttr {
        return .{
            .max_stack = max_stack,
            .max_locals = max_locals,
            .bytecode = bytecode,
            .exception_table = .empty,
        };
    }
};

pub const MethodInfo = struct {
    access_flags: u16,
    name_index: u16,
    descriptor_index: u16,
    code: ?CodeAttr,
};

pub const FieldInfo = struct {
    access_flags: u16,
    name_index: u16,
    descriptor_index: u16,
};

pub const ClassFile = struct {
    alloc: std.mem.Allocator,
    minor_version: u16,
    major_version: u16,
    cp: ConstantPool,
    access_flags: u16,
    this_class_name: []const u8,
    super_class_name: []const u8,
    interfaces: std.ArrayList([]const u8),
    fields: std.ArrayList(FieldInfo),
    methods: std.ArrayList(MethodInfo),
    source_file: ?[]const u8,

    pub fn init(alloc: std.mem.Allocator, this_class: []const u8, super_class: []const u8) !ClassFile {
        var cp = ConstantPool.init(alloc);
        _ = try cp.addClass(this_class);
        _ = try cp.addClass(super_class);
        return .{
            .alloc = alloc,
            .minor_version = 0,
            .major_version = 49,
            .cp = cp,
            .access_flags = 0x0001 | 0x0020,
            .this_class_name = this_class,
            .super_class_name = super_class,
            .interfaces = .empty,
            .fields = .empty,
            .methods = .empty,
            .source_file = null,
        };
    }

    pub fn addInterface(self: *ClassFile, interface_name: []const u8) !void {
        try self.interfaces.append(self.alloc, interface_name);
    }

    pub fn addField(self: *ClassFile, access_flags: u16, name: []const u8, descriptor: []const u8) !void {
        const name_idx = try self.cp.addUtf8(name);
        const desc_idx = try self.cp.addUtf8(descriptor);
        try self.fields.append(self.alloc, .{
            .access_flags = access_flags,
            .name_index = name_idx,
            .descriptor_index = desc_idx,
        });
    }

    pub fn addMethod(self: *ClassFile, access_flags: u16, name: []const u8, descriptor: []const u8, code: ?CodeAttr) !void {
        const name_idx = try self.cp.addUtf8(name);
        const desc_idx = try self.cp.addUtf8(descriptor);
        try self.methods.append(self.alloc, .{
            .access_flags = access_flags,
            .name_index = name_idx,
            .descriptor_index = desc_idx,
            .code = code,
        });
    }

    pub fn toBytes(self: *ClassFile) ![]u8 {
        const this_class_idx = try self.cp.addClass(self.this_class_name);
        const super_class_idx = try self.cp.addClass(self.super_class_name);
        const code_utf8_idx = try self.cp.addUtf8("Code");
        const source_utf8_idx: ?u16 = if (self.source_file != null) try self.cp.addUtf8("SourceFile") else null;
        const source_val_idx: ?u16 = if (self.source_file) |sf| try self.cp.addUtf8(sf) else null;

        var body_bytes: std.ArrayList(u8) = .empty;
        try appendBe16(self.alloc, &body_bytes, self.access_flags);
        try appendBe16(self.alloc, &body_bytes, this_class_idx);
        try appendBe16(self.alloc, &body_bytes, super_class_idx);

        try appendBe16(self.alloc, &body_bytes, @intCast(self.interfaces.items.len));
        for (self.interfaces.items) |iface| {
            const iface_idx = try self.cp.addClass(iface);
            try appendBe16(self.alloc, &body_bytes, iface_idx);
        }

        try appendBe16(self.alloc, &body_bytes, @intCast(self.fields.items.len));
        for (self.fields.items) |field| {
            try appendBe16(self.alloc, &body_bytes, field.access_flags);
            try appendBe16(self.alloc, &body_bytes, field.name_index);
            try appendBe16(self.alloc, &body_bytes, field.descriptor_index);
            try appendBe16(self.alloc, &body_bytes, 0);
        }

        try appendBe16(self.alloc, &body_bytes, @intCast(self.methods.items.len));
        for (self.methods.items) |method| {
            try appendBe16(self.alloc, &body_bytes, method.access_flags);
            try appendBe16(self.alloc, &body_bytes, method.name_index);
            try appendBe16(self.alloc, &body_bytes, method.descriptor_index);

            if (method.code) |code| {
                try appendBe16(self.alloc, &body_bytes, 1);
                try appendBe16(self.alloc, &body_bytes, code_utf8_idx);
                const exc_bytes = code.exception_table.items.len * 8;
                const attr_len: u32 = @intCast(2 + 2 + 4 + code.bytecode.len + 2 + exc_bytes + 2);
                try appendBe32(self.alloc, &body_bytes, attr_len);
                try appendBe16(self.alloc, &body_bytes, code.max_stack);
                try appendBe16(self.alloc, &body_bytes, code.max_locals);
                try appendBe32(self.alloc, &body_bytes, @intCast(code.bytecode.len));
                try body_bytes.appendSlice(self.alloc, code.bytecode);
                try appendBe16(self.alloc, &body_bytes, @intCast(code.exception_table.items.len));
                for (code.exception_table.items) |handler| {
                    try appendBe16(self.alloc, &body_bytes, handler.start_pc);
                    try appendBe16(self.alloc, &body_bytes, handler.end_pc);
                    try appendBe16(self.alloc, &body_bytes, handler.handler_pc);
                    try appendBe16(self.alloc, &body_bytes, handler.catch_type);
                }
                try appendBe16(self.alloc, &body_bytes, 0);
            } else {
                try appendBe16(self.alloc, &body_bytes, 0);
            }
        }

        if (source_utf8_idx != null and source_val_idx != null) {
            try appendBe16(self.alloc, &body_bytes, 1);
            try appendBe16(self.alloc, &body_bytes, source_utf8_idx.?);
            try appendBe32(self.alloc, &body_bytes, 2);
            try appendBe16(self.alloc, &body_bytes, source_val_idx.?);
        } else {
            try appendBe16(self.alloc, &body_bytes, 0);
        }

        var class_bytes: std.ArrayList(u8) = try .initCapacity(self.alloc, 64 + body_bytes.items.len);
        try appendBe32(self.alloc, &class_bytes, 0xCAFEBABE);
        try appendBe16(self.alloc, &class_bytes, self.minor_version);
        try appendBe16(self.alloc, &class_bytes, self.major_version);
        try self.cp.writeTo(self.alloc, &class_bytes);
        try class_bytes.appendSlice(self.alloc, body_bytes.items);
        return try class_bytes.toOwnedSlice(self.alloc);
    }
};
