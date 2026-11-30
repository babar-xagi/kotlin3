const std = @import("std");

pub const CodeBuilder = struct {
    alloc: std.mem.Allocator,
    bytes: std.ArrayList(u8),
    max_stack: u16,
    max_locals: u16,
    current_stack: u16,

    pub fn init(alloc: std.mem.Allocator) CodeBuilder {
        return .{
            .alloc = alloc,
            .bytes = .empty,
            .max_stack = 0,
            .max_locals = 0,
            .current_stack = 0,
        };
    }

    pub fn stackDepth(self: *const CodeBuilder) u16 {
        return self.current_stack;
    }

    pub fn setStackDepth(self: *CodeBuilder, depth: u16) void {
        self.current_stack = depth;
        if (self.current_stack > self.max_stack) {
            self.max_stack = self.current_stack;
        }
    }

    fn pushStack(self: *CodeBuilder, n: u16) void {
        self.current_stack += n;
        if (self.current_stack > self.max_stack) {
            self.max_stack = self.current_stack;
        }
    }

    fn popStack(self: *CodeBuilder, n: u16) void {
        self.current_stack -|= n;
    }

    inline fn op1(self: *CodeBuilder, opcode: u8) !void {
        try self.bytes.append(self.alloc, opcode);
    }

    inline fn opU16(self: *CodeBuilder, opcode: u8, val: u16) !void {
        var buf: [3]u8 = undefined;
        buf[0] = opcode;
        std.mem.writeInt(u16, buf[1..3], val, .big);
        try self.bytes.appendSlice(self.alloc, &buf);
    }

    inline fn opI16(self: *CodeBuilder, opcode: u8, val: i16) !void {
        var buf: [3]u8 = undefined;
        buf[0] = opcode;
        std.mem.writeInt(i16, buf[1..3], val, .big);
        try self.bytes.appendSlice(self.alloc, &buf);
    }

    pub fn aconstNull(self: *CodeBuilder) !void {
        try self.op1(0x01);
        self.pushStack(1);
    }

    pub fn iconst(self: *CodeBuilder, val: i32) !void {
        switch (val) {
            -1 => try self.op1(0x02),
            0 => try self.op1(0x03),
            1 => try self.op1(0x04),
            2 => try self.op1(0x05),
            3 => try self.op1(0x06),
            4 => try self.op1(0x07),
            5 => try self.op1(0x08),
            -128...-2, 6...127 => {
                const signed: i8 = @intCast(val);
                try self.bytes.appendSlice(self.alloc, &.{ 0x10, @bitCast(signed) });
            },
            -32768...-129, 128...32767 => {
                try self.opI16(0x11, @intCast(val));
            },
            else => {
                try self.bytes.appendSlice(self.alloc, &.{ 0x10, 0 });
            },
        }
        self.pushStack(1);
    }

    pub fn ldc(self: *CodeBuilder, cp_index: u16) !void {
        if (cp_index <= 255) {
            try self.bytes.appendSlice(self.alloc, &.{ 0x12, @intCast(cp_index) });
        } else {
            try self.opU16(0x13, cp_index);
        }
        self.pushStack(1);
    }

    pub fn ldc2W(self: *CodeBuilder, cp_index: u16) !void {
        try self.opU16(0x14, cp_index);
        self.pushStack(2);
    }

    pub fn lconst0(self: *CodeBuilder) !void {
        try self.op1(0x09);
        self.pushStack(2);
    }

    pub fn lconst1(self: *CodeBuilder) !void {
        try self.op1(0x0a);
        self.pushStack(2);
    }

    pub fn dconst0(self: *CodeBuilder) !void {
        try self.op1(0x0e);
        self.pushStack(2);
    }

    pub fn dconst1(self: *CodeBuilder) !void {
        try self.op1(0x0f);
        self.pushStack(2);
    }

    pub fn iload(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x1a),
            1 => try self.op1(0x1b),
            2 => try self.op1(0x1c),
            3 => try self.op1(0x1d),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x15, @intCast(slot) }),
        }
        self.pushStack(1);
    }

    pub fn aload(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x2a),
            1 => try self.op1(0x2b),
            2 => try self.op1(0x2c),
            3 => try self.op1(0x2d),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x19, @intCast(slot) }),
        }
        self.pushStack(1);
    }

    pub fn lload(self: *CodeBuilder, slot: u16) !void {
        if (slot + 1 >= self.max_locals) self.max_locals = slot + 2;
        switch (slot) {
            0 => try self.op1(0x1e),
            1 => try self.op1(0x1f),
            2 => try self.op1(0x20),
            3 => try self.op1(0x21),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x16, @intCast(slot) }),
        }
        self.pushStack(2);
    }

    pub fn dload(self: *CodeBuilder, slot: u16) !void {
        if (slot + 1 >= self.max_locals) self.max_locals = slot + 2;
        switch (slot) {
            0 => try self.op1(0x26),
            1 => try self.op1(0x27),
            2 => try self.op1(0x28),
            3 => try self.op1(0x29),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x18, @intCast(slot) }),
        }
        self.pushStack(2);
    }

    pub fn fload(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x22),
            1 => try self.op1(0x23),
            2 => try self.op1(0x24),
            3 => try self.op1(0x25),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x17, @intCast(slot) }),
        }
        self.pushStack(1);
    }

    pub fn istore(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x3b),
            1 => try self.op1(0x3c),
            2 => try self.op1(0x3d),
            3 => try self.op1(0x3e),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x36, @intCast(slot) }),
        }
        self.popStack(1);
    }

    pub fn astore(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x4b),
            1 => try self.op1(0x4c),
            2 => try self.op1(0x4d),
            3 => try self.op1(0x4e),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x3a, @intCast(slot) }),
        }
        self.popStack(1);
    }

    pub fn lstore(self: *CodeBuilder, slot: u16) !void {
        if (slot + 1 >= self.max_locals) self.max_locals = slot + 2;
        switch (slot) {
            0 => try self.op1(0x3f),
            1 => try self.op1(0x40),
            2 => try self.op1(0x41),
            3 => try self.op1(0x42),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x37, @intCast(slot) }),
        }
        self.popStack(2);
    }

    pub fn dstore(self: *CodeBuilder, slot: u16) !void {
        if (slot + 1 >= self.max_locals) self.max_locals = slot + 2;
        switch (slot) {
            0 => try self.op1(0x47),
            1 => try self.op1(0x48),
            2 => try self.op1(0x49),
            3 => try self.op1(0x4a),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x39, @intCast(slot) }),
        }
        self.popStack(2);
    }

    pub fn fstore(self: *CodeBuilder, slot: u16) !void {
        if (slot >= self.max_locals) self.max_locals = slot + 1;
        switch (slot) {
            0 => try self.op1(0x43),
            1 => try self.op1(0x44),
            2 => try self.op1(0x45),
            3 => try self.op1(0x46),
            else => try self.bytes.appendSlice(self.alloc, &.{ 0x38, @intCast(slot) }),
        }
        self.popStack(1);
    }

    pub fn dup(self: *CodeBuilder) !void {
        try self.op1(0x59);
        self.pushStack(1);
    }
    pub fn dup2(self: *CodeBuilder) !void {
        try self.op1(0x5c);
        self.pushStack(2);
    }
    pub fn iadd(self: *CodeBuilder) !void {
        try self.op1(0x60);
        self.popStack(1);
    }
    pub fn isub(self: *CodeBuilder) !void {
        try self.op1(0x64);
        self.popStack(1);
    }
    pub fn imul(self: *CodeBuilder) !void {
        try self.op1(0x68);
        self.popStack(1);
    }
    pub fn idiv(self: *CodeBuilder) !void {
        try self.op1(0x6c);
        self.popStack(1);
    }
    pub fn irem(self: *CodeBuilder) !void {
        try self.op1(0x70);
        self.popStack(1);
    }
    pub fn ishl(self: *CodeBuilder) !void {
        try self.op1(0x78);
        self.popStack(1);
    }
    pub fn ishr(self: *CodeBuilder) !void {
        try self.op1(0x7a);
        self.popStack(1);
    }
    pub fn iushr(self: *CodeBuilder) !void {
        try self.op1(0x7c);
        self.popStack(1);
    }
    pub fn iand(self: *CodeBuilder) !void {
        try self.op1(0x7e);
        self.popStack(1);
    }
    pub fn ior(self: *CodeBuilder) !void {
        try self.op1(0x80);
        self.popStack(1);
    }
    pub fn ixor(self: *CodeBuilder) !void {
        try self.op1(0x82);
        self.popStack(1);
    }
    pub fn lshl(self: *CodeBuilder) !void {
        try self.op1(0x79);
        self.popStack(1);
    }
    pub fn lshr(self: *CodeBuilder) !void {
        try self.op1(0x7b);
        self.popStack(1);
    }
    pub fn lushr(self: *CodeBuilder) !void {
        try self.op1(0x7d);
        self.popStack(1);
    }
    pub fn land(self: *CodeBuilder) !void {
        try self.op1(0x7f);
        self.popStack(2);
    }
    pub fn lor(self: *CodeBuilder) !void {
        try self.op1(0x81);
        self.popStack(2);
    }
    pub fn lxor(self: *CodeBuilder) !void {
        try self.op1(0x83);
        self.popStack(2);
    }
    pub fn ineg(self: *CodeBuilder) !void {
        try self.op1(0x74);
    }
    pub fn lneg(self: *CodeBuilder) !void {
        try self.op1(0x75);
    }
    pub fn fneg(self: *CodeBuilder) !void {
        try self.op1(0x76);
    }
    pub fn dneg(self: *CodeBuilder) !void {
        try self.op1(0x77);
    }
    pub fn iaload(self: *CodeBuilder) !void {
        try self.op1(0x2e);
        self.popStack(1);
    }
    pub fn iastore(self: *CodeBuilder) !void {
        try self.op1(0x4f);
        self.popStack(3);
    }
    pub fn baload(self: *CodeBuilder) !void {
        try self.op1(0x33);
        self.popStack(1);
    }
    pub fn bastore(self: *CodeBuilder) !void {
        try self.op1(0x54);
        self.popStack(3);
    }
    pub fn arraylength(self: *CodeBuilder) !void {
        try self.op1(0xbe);
    }
    pub fn newarray(self: *CodeBuilder, atype: u8) !void {
        try self.bytes.appendSlice(self.alloc, &.{ 0xbc, atype });
    }
    pub fn getstatic(self: *CodeBuilder, cp_index: u16) !void {
        try self.opU16(0xb2, cp_index);
        self.pushStack(1);
    }
    pub fn putstatic(self: *CodeBuilder, cp_index: u16) !void {
        try self.opU16(0xb3, cp_index);
        self.popStack(1);
    }
    pub fn newInstance(self: *CodeBuilder, cp_class_index: u16) !void {
        try self.opU16(0xbb, cp_class_index);
        self.pushStack(1);
    }
    pub fn invokespecial(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16) !void {
        try self.opU16(0xb7, cp_method_index);
        self.popStack(1 + arg_slots);
    }
    pub fn invokevirtual(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16, has_return: bool) !void {
        try self.opU16(0xb6, cp_method_index);
        self.popStack(1 + arg_slots);
        if (has_return) self.pushStack(1);
    }
    pub fn invokestatic(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16, has_return: bool) !void {
        try self.opU16(0xb8, cp_method_index);
        self.popStack(arg_slots);
        if (has_return) self.pushStack(1);
    }
    pub fn returnVoid(self: *CodeBuilder) !void {
        try self.op1(0xb1);
    }
    pub fn ireturn(self: *CodeBuilder) !void {
        try self.op1(0xac);
        self.popStack(1);
    }
    pub fn lreturn(self: *CodeBuilder) !void {
        try self.op1(0xad);
        self.popStack(2);
    }
    pub fn areturn(self: *CodeBuilder) !void {
        try self.op1(0xb0);
        self.popStack(1);
    }
    pub fn i2l(self: *CodeBuilder) !void {
        try self.op1(0x85);
        self.pushStack(1);
    }
    pub fn l2i(self: *CodeBuilder) !void {
        try self.op1(0x88);
        self.popStack(1);
    }
    pub fn i2d(self: *CodeBuilder) !void {
        try self.op1(0x87);
        self.pushStack(1);
    }
    pub fn d2i(self: *CodeBuilder) !void {
        try self.op1(0x8e);
        self.popStack(1);
    }
    pub fn l2d(self: *CodeBuilder) !void {
        try self.op1(0x8a);
    }
    pub fn d2l(self: *CodeBuilder) !void {
        try self.op1(0x8f);
    }
    pub fn i2b(self: *CodeBuilder) !void {
        try self.op1(0x91);
    }
    pub fn i2s(self: *CodeBuilder) !void {
        try self.op1(0x93);
    }
    pub fn i2c(self: *CodeBuilder) !void {
        try self.op1(0x92);
    }
    pub fn ladd(self: *CodeBuilder) !void {
        try self.op1(0x61);
        self.popStack(2);
    }
    pub fn lsub(self: *CodeBuilder) !void {
        try self.op1(0x65);
        self.popStack(2);
    }
    pub fn lmul(self: *CodeBuilder) !void {
        try self.op1(0x69);
        self.popStack(2);
    }
    pub fn ldiv(self: *CodeBuilder) !void {
        try self.op1(0x6d);
        self.popStack(2);
    }
    pub fn lrem(self: *CodeBuilder) !void {
        try self.op1(0x71);
        self.popStack(2);
    }
    pub fn lcmp(self: *CodeBuilder) !void {
        try self.op1(0x94);
        self.popStack(3);
    }
    pub fn dadd(self: *CodeBuilder) !void {
        try self.op1(0x63);
        self.popStack(2);
    }
    pub fn dsub(self: *CodeBuilder) !void {
        try self.op1(0x67);
        self.popStack(2);
    }
    pub fn dmul(self: *CodeBuilder) !void {
        try self.op1(0x6b);
        self.popStack(2);
    }
    pub fn ddiv(self: *CodeBuilder) !void {
        try self.op1(0x6f);
        self.popStack(2);
    }
    pub fn drem(self: *CodeBuilder) !void {
        try self.op1(0x73);
        self.popStack(2);
    }
    pub fn dcmpg(self: *CodeBuilder) !void {
        try self.op1(0x98);
        self.popStack(3);
    }
    pub fn dcmpl(self: *CodeBuilder) !void {
        try self.op1(0x97);
        self.popStack(3);
    }
    pub fn dreturn(self: *CodeBuilder) !void {
        try self.op1(0xaf);
        self.popStack(2);
    }
    pub fn laload(self: *CodeBuilder) !void {
        try self.op1(0x2f);
    }
    pub fn lastore(self: *CodeBuilder) !void {
        try self.op1(0x50);
        self.popStack(4);
    }
    pub fn getfield(self: *CodeBuilder, cp_field_index: u16) !void {
        try self.opU16(0xb4, cp_field_index);
    }
    pub fn putfield(self: *CodeBuilder, cp_field_index: u16) !void {
        try self.opU16(0xb5, cp_field_index);
        self.popStack(2);
    }
    pub fn instanceof(self: *CodeBuilder, cp_class_index: u16) !void {
        try self.opU16(0xc1, cp_class_index);
    }
    pub fn checkcast(self: *CodeBuilder, cp_class_index: u16) !void {
        try self.opU16(0xc0, cp_class_index);
    }
    pub fn anewarray(self: *CodeBuilder, cp_class_index: u16) !void {
        try self.opU16(0xbd, cp_class_index);
    }
    pub fn aastore(self: *CodeBuilder) !void {
        try self.op1(0x53);
        self.popStack(3);
    }
    pub fn aaload(self: *CodeBuilder) !void {
        try self.op1(0x32);
        self.popStack(2);
        self.pushStack(1);
    }
    pub fn iinc(self: *CodeBuilder, slot: u16, delta: i8) !void {
        try self.bytes.appendSlice(self.alloc, &.{ 0x84, @intCast(slot), @bitCast(delta) });
    }
    pub fn invokevirtualRet(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16, ret_slots: u16) !void {
        try self.opU16(0xb6, cp_method_index);
        self.popStack(1 + arg_slots);
        if (ret_slots > 0) self.pushStack(ret_slots);
    }
    pub fn invokestaticRet(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16, ret_slots: u16) !void {
        try self.opU16(0xb8, cp_method_index);
        self.popStack(arg_slots);
        if (ret_slots > 0) self.pushStack(ret_slots);
    }
    pub fn invokeinterfaceRet(self: *CodeBuilder, cp_method_index: u16, arg_slots: u16, ret_slots: u16) !void {
        var buf: [5]u8 = undefined;
        buf[0] = 0xb9;
        std.mem.writeInt(u16, buf[1..3], cp_method_index, .big);
        buf[3] = @intCast(arg_slots + 1);
        buf[4] = 0;
        try self.bytes.appendSlice(self.alloc, &buf);
        self.popStack(1 + arg_slots);
        if (ret_slots > 0) self.pushStack(ret_slots);
    }
    pub fn getfieldSlots(self: *CodeBuilder, cp_field_index: u16, field_slots: u16) !void {
        try self.opU16(0xb4, cp_field_index);
        self.popStack(1);
        self.pushStack(field_slots);
    }
    pub fn putfieldSlots(self: *CodeBuilder, cp_field_index: u16, field_slots: u16) !void {
        try self.opU16(0xb5, cp_field_index);
        self.popStack(1 + field_slots);
    }
    pub fn freturn(self: *CodeBuilder) !void {
        try self.op1(0xae);
        self.popStack(1);
    }
    pub fn fconst0(self: *CodeBuilder) !void {
        try self.op1(0x0b);
        self.pushStack(1);
    }
    pub fn swap(self: *CodeBuilder) !void {
        try self.op1(0x5f);
    }
    pub fn pop(self: *CodeBuilder) !void {
        try self.op1(0x57);
        self.popStack(1);
    }
    pub fn pop2(self: *CodeBuilder) !void {
        try self.op1(0x58);
        self.popStack(2);
    }
    pub fn athrow(self: *CodeBuilder) !void {
        try self.op1(0xbf);
        self.popStack(1);
    }

    fn emitBranch1(self: *CodeBuilder, opcode: u8) !usize {
        try self.op1(opcode);
        const placeholder = self.bytes.items.len;
        try self.bytes.appendSlice(self.alloc, &.{ 0, 0 });
        self.popStack(1);
        return placeholder;
    }

    fn emitBranch2(self: *CodeBuilder, opcode: u8) !usize {
        try self.op1(opcode);
        const placeholder = self.bytes.items.len;
        try self.bytes.appendSlice(self.alloc, &.{ 0, 0 });
        self.popStack(2);
        return placeholder;
    }

    pub fn emitIfeq(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x99);
    }
    pub fn emitIfne(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x9a);
    }
    pub fn emitIflt(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x9b);
    }
    pub fn emitIfge(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x9c);
    }
    pub fn emitIfgt(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x9d);
    }
    pub fn emitIfle(self: *CodeBuilder) !usize {
        return self.emitBranch1(0x9e);
    }
    pub fn emitIfnull(self: *CodeBuilder) !usize {
        return self.emitBranch1(0xc6);
    }
    pub fn emitIfnonnull(self: *CodeBuilder) !usize {
        return self.emitBranch1(0xc7);
    }
    pub fn emitIfIcmpeq(self: *CodeBuilder) !usize {
        return self.emitBranch2(0x9f);
    }
    pub fn emitIfIcmpne(self: *CodeBuilder) !usize {
        return self.emitBranch2(0xa0);
    }
    pub fn emitIfIcmplt(self: *CodeBuilder) !usize {
        return self.emitBranch2(0xa1);
    }
    pub fn emitIfIcmpge(self: *CodeBuilder) !usize {
        return self.emitBranch2(0xa2);
    }
    pub fn emitIfIcmpgt(self: *CodeBuilder) !usize {
        return self.emitBranch2(0xa3);
    }
    pub fn emitIfIcmple(self: *CodeBuilder) !usize {
        return self.emitBranch2(0xa4);
    }

    pub fn emitGoto(self: *CodeBuilder) !usize {
        try self.op1(0xa7);
        const placeholder = self.bytes.items.len;
        try self.bytes.appendSlice(self.alloc, &.{ 0, 0 });
        return placeholder;
    }

    pub fn emitGotoTarget(self: *CodeBuilder, target_pos: usize) !void {
        const opcode_pos = self.bytes.items.len;
        const offset: i16 = @intCast(@as(isize, @intCast(target_pos)) - @as(isize, @intCast(opcode_pos)));
        try self.opI16(0xa7, offset);
    }

    pub fn patchJump(self: *CodeBuilder, placeholder_pos: usize) void {
        const opcode_pos = placeholder_pos - 1;
        const target_pos = self.bytes.items.len;
        const offset: i16 = @intCast(@as(isize, @intCast(target_pos)) - @as(isize, @intCast(opcode_pos)));
        std.mem.writeInt(i16, self.bytes.items[placeholder_pos..][0..2], offset, .big);
    }
};
