const std = @import("std");
const ast = @import("syntax").ast;
const CodeBuilder = @import("bytecode.zig").CodeBuilder;
const classfile = @import("classfile.zig");
const ClassFile = classfile.ClassFile;
const CodeAttr = classfile.CodeAttr;

pub const JvmType = union(enum) {
    int,
    boolean,
    long,
    float,
    double,
    object: []const u8,
    void,

    pub fn eql(a: JvmType, b: JvmType) bool {
        if (@intFromEnum(a) != @intFromEnum(b)) return false;
        return switch (a) {
            .object => |da| std.mem.eql(u8, da, b.object),
            else => true,
        };
    }

    pub fn descriptor(self: JvmType) []const u8 {
        return switch (self) {
            .int => "I",
            .boolean => "Z",
            .long => "J",
            .float => "F",
            .double => "D",
            .object => |d| d,
            .void => "V",
        };
    }

    pub fn slots(self: JvmType) u16 {
        return switch (self) {
            .long, .double => 2,
            .void => 0,
            else => 1,
        };
    }

    pub fn isIntegralOrBool(self: JvmType) bool {
        return self == .int or self == .boolean;
    }

    pub fn emitLoad(self: JvmType, code: *CodeBuilder, slot: u16) !void {
        switch (self) {
            .int, .boolean => try code.iload(slot),
            .long => try code.lload(slot),
            .float => try code.fload(slot),
            .double => try code.dload(slot),
            .object => try code.aload(slot),
            .void => {},
        }
    }

    pub fn emitStore(self: JvmType, code: *CodeBuilder, slot: u16) !void {
        switch (self) {
            .int, .boolean => try code.istore(slot),
            .long => try code.lstore(slot),
            .float => try code.fstore(slot),
            .double => try code.dstore(slot),
            .object => try code.astore(slot),
            .void => {},
        }
    }

    pub fn emitReturn(self: JvmType, code: *CodeBuilder) !void {
        switch (self) {
            .int, .boolean => try code.ireturn(),
            .long => try code.lreturn(),
            .float => try code.freturn(),
            .double => try code.dreturn(),
            .object => try code.areturn(),
            .void => try code.returnVoid(),
        }
    }

    pub fn emitPop(self: JvmType, code: *CodeBuilder) !void {
        switch (self) {
            .long, .double => try code.pop2(),
            .void => {},
            else => try code.pop(),
        }
    }
};

pub const LocalEntry = struct {
    slot: u16,
    ty: JvmType,
};

pub const LocalMap = std.StringHashMapUnmanaged(LocalEntry);

pub const FunctionSignature = struct {
    receiver_type: ?JvmType,
    param_types: []const JvmType,
    param_defaults: []const ?*const ast.Expression,
    return_type: JvmType,
    is_inline: bool,
};

pub const NamedJvmField = struct {
    name: []const u8,
    ty: JvmType,
};

pub const CtorParam = struct {
    name: []const u8,
    ty: JvmType,
    default_val: ?*const ast.Expression,
};

pub const ClassInfo = struct {
    internal_name: []const u8,
    is_interface: bool,
    interfaces: []const []const u8,
    fields: []const NamedJvmField,
    constructor_params: []const CtorParam,
    methods: std.StringHashMapUnmanaged(FunctionSignature),
};

fn trimObjDesc(desc: []const u8) []const u8 {
    var s = desc;
    if (s.len > 0 and s[0] == 'L') s = s[1..];
    if (s.len > 0 and s[s.len - 1] == ';') s = s[0 .. s.len - 1];
    return s;
}

pub fn typeRefToJvm(
    alloc: std.mem.Allocator,
    tr: *const ast.TypeRef,
    package_prefix: []const u8,
    class_infos: *const std.StringHashMapUnmanaged(ClassInfo),
) !JvmType {
    switch (tr.*) {
        .user => |u| {
            const n = try u.name.toString(alloc);
            if (std.mem.eql(u8, n, "Int") or std.mem.eql(u8, n, "Byte") or std.mem.eql(u8, n, "Short") or std.mem.eql(u8, n, "Char")) return .int;
            if (std.mem.eql(u8, n, "Boolean")) return .boolean;
            if (std.mem.eql(u8, n, "Long")) return .long;
            if (std.mem.eql(u8, n, "Float")) return .float;
            if (std.mem.eql(u8, n, "Double")) return .double;
            if (std.mem.eql(u8, n, "String")) return .{ .object = "Ljava/lang/String;" };
            if (std.mem.eql(u8, n, "Unit")) return .void;
            if (std.mem.eql(u8, n, "IntArray")) return .{ .object = "[I" };
            if (std.mem.eql(u8, n, "ByteArray")) return .{ .object = "[B" };
            if (std.mem.eql(u8, n, "LongArray")) return .{ .object = "[J" };
            if (std.mem.eql(u8, n, "DoubleArray")) return .{ .object = "[D" };
            if (std.mem.eql(u8, n, "List") or std.mem.eql(u8, n, "MutableList") or std.mem.eql(u8, n, "Collection") or std.mem.eql(u8, n, "Iterable")) {
                return .{ .object = "Ljava/util/List;" };
            }
            if (std.mem.eql(u8, n, "Any")) return .{ .object = "Ljava/lang/Object;" };
            if (class_infos.get(n)) |ci| {
                return .{ .object = try std.fmt.allocPrint(alloc, "L{s};", .{ci.internal_name}) };
            }
            if (n.len == 1 and n[0] >= 'A' and n[0] <= 'Z') {
                return .{ .object = "Ljava/lang/Object;" };
            }
            return .{ .object = try std.fmt.allocPrint(alloc, "L{s}{s};", .{ package_prefix, n }) };
        },
        .nullable => |nu| {
            const inner_ty = try typeRefToJvm(alloc, nu.inner, package_prefix, class_infos);
            return switch (inner_ty) {
                .int => .{ .object = "Ljava/lang/Integer;" },
                .long => .{ .object = "Ljava/lang/Long;" },
                .double => .{ .object = "Ljava/lang/Double;" },
                .float => .{ .object = "Ljava/lang/Float;" },
                .boolean => .{ .object = "Ljava/lang/Boolean;" },
                else => inner_ty,
            };
        },
        .function => return .{ .object = "Ljava/util/function/Function;" },
    }
}

pub fn typeRefToInternalClass(
    alloc: std.mem.Allocator,
    tr: *const ast.TypeRef,
    package_prefix: []const u8,
    class_infos: *const std.StringHashMapUnmanaged(ClassInfo),
) ![]const u8 {
    switch (tr.*) {
        .user => |u| {
            const n = try u.name.toString(alloc);
            if (std.mem.eql(u8, n, "Int")) return "java/lang/Integer";
            if (std.mem.eql(u8, n, "Long")) return "java/lang/Long";
            if (std.mem.eql(u8, n, "Double")) return "java/lang/Double";
            if (std.mem.eql(u8, n, "Float")) return "java/lang/Float";
            if (std.mem.eql(u8, n, "Boolean")) return "java/lang/Boolean";
            if (std.mem.eql(u8, n, "String")) return "java/lang/String";
            if (std.mem.eql(u8, n, "List") or std.mem.eql(u8, n, "MutableList")) return "java/util/List";
            if (std.mem.eql(u8, n, "Any")) return "java/lang/Object";
            if (class_infos.get(n)) |c| return c.internal_name;
            return try std.fmt.allocPrint(alloc, "{s}{s}", .{ package_prefix, n });
        },
        .nullable => |nu| return typeRefToInternalClass(alloc, nu.inner, package_prefix, class_infos),
        .function => return "java/util/function/Function",
    }
}

fn emitIconst(code: *CodeBuilder, cf: *ClassFile, val: i32) !void {
    if (val >= -32768 and val <= 32767) {
        try code.iconst(val);
    } else {
        const idx = try cf.cp.addInteger(val);
        try code.ldc(idx);
    }
}

fn emitBox(ty: JvmType, code: *CodeBuilder, cf: *ClassFile) !JvmType {
    switch (ty) {
        .int => {
            const m = try cf.cp.addMethodref("java/lang/Integer", "valueOf", "(I)Ljava/lang/Integer;");
            try code.invokestaticRet(m, 1, 1);
            return .{ .object = "Ljava/lang/Integer;" };
        },
        .boolean => {
            const m = try cf.cp.addMethodref("java/lang/Boolean", "valueOf", "(Z)Ljava/lang/Boolean;");
            try code.invokestaticRet(m, 1, 1);
            return .{ .object = "Ljava/lang/Boolean;" };
        },
        .long => {
            const m = try cf.cp.addMethodref("java/lang/Long", "valueOf", "(J)Ljava/lang/Long;");
            try code.invokestaticRet(m, 2, 1);
            return .{ .object = "Ljava/lang/Long;" };
        },
        .double => {
            const m = try cf.cp.addMethodref("java/lang/Double", "valueOf", "(D)Ljava/lang/Double;");
            try code.invokestaticRet(m, 2, 1);
            return .{ .object = "Ljava/lang/Double;" };
        },
        .float => {
            const m = try cf.cp.addMethodref("java/lang/Float", "valueOf", "(F)Ljava/lang/Float;");
            try code.invokestaticRet(m, 1, 1);
            return .{ .object = "Ljava/lang/Float;" };
        },
        .void => {
            try code.aconstNull();
            return .{ .object = "Ljava/lang/Object;" };
        },
        .object => return ty,
    }
}

fn emitUnboxIfNeeded(actual: JvmType, expected: JvmType, code: *CodeBuilder, cf: *ClassFile) !void {
    if (actual == .int and expected == .long) {
        try code.i2l();
        return;
    }
    if (actual == .int and expected == .double) {
        try code.i2d();
        return;
    }
    if (actual == .long and expected == .double) {
        try code.l2d();
        return;
    }
    if (actual != .object and expected == .object) {
        const exp_desc = expected.object;
        const boxed = try emitBox(actual, code, cf);
        if (!std.mem.eql(u8, exp_desc, "Ljava/lang/Object;") and !std.mem.eql(u8, boxed.descriptor(), exp_desc)) {
            const c_idx = try cf.cp.addClass(trimObjDesc(exp_desc));
            try code.checkcast(c_idx);
        }
        return;
    }
    if (actual == .object) {
        const act_desc = actual.object;
        switch (expected) {
            .int => {
                if (!std.mem.eql(u8, act_desc, "Ljava/lang/Integer;")) {
                    const c_idx = try cf.cp.addClass("java/lang/Integer");
                    try code.checkcast(c_idx);
                }
                const m = try cf.cp.addMethodref("java/lang/Integer", "intValue", "()I");
                try code.invokevirtualRet(m, 0, 1);
            },
            .boolean => {
                if (!std.mem.eql(u8, act_desc, "Ljava/lang/Boolean;")) {
                    const c_idx = try cf.cp.addClass("java/lang/Boolean");
                    try code.checkcast(c_idx);
                }
                const m = try cf.cp.addMethodref("java/lang/Boolean", "booleanValue", "()Z");
                try code.invokevirtualRet(m, 0, 1);
            },
            .long => {
                if (!std.mem.eql(u8, act_desc, "Ljava/lang/Long;")) {
                    const c_idx = try cf.cp.addClass("java/lang/Long");
                    try code.checkcast(c_idx);
                }
                const m = try cf.cp.addMethodref("java/lang/Long", "longValue", "()J");
                try code.invokevirtualRet(m, 0, 2);
            },
            .double => {
                if (!std.mem.eql(u8, act_desc, "Ljava/lang/Double;")) {
                    const c_idx = try cf.cp.addClass("java/lang/Double");
                    try code.checkcast(c_idx);
                }
                const m = try cf.cp.addMethodref("java/lang/Double", "doubleValue", "()D");
                try code.invokevirtualRet(m, 0, 2);
            },
            .object => |exp_desc| {
                if (!std.mem.eql(u8, act_desc, exp_desc) and !std.mem.eql(u8, exp_desc, "Ljava/lang/Object;")) {
                    const c_idx = try cf.cp.addClass(trimObjDesc(exp_desc));
                    try code.checkcast(c_idx);
                }
            },
            else => {},
        }
    }
}

pub const CompiledClassBytes = struct {
    name: []const u8,
    bytes: []u8,
};

const CompiledClassEntry = struct {
    name: []const u8,
    cf: ClassFile,
};

const ConstVal = struct {
    val: i64,
    ty: JvmType,
};

pub const Codegen = struct {
    alloc: std.mem.Allocator,
    classes: std.ArrayList(CompiledClassEntry),
    current_package_prefix: []const u8,
    current_facade_name: []const u8,
    current_ret_type: JvmType,
    current_class_info: ?ClassInfo,
    functions: std.StringHashMapUnmanaged(FunctionSignature),
    class_infos: std.StringHashMapUnmanaged(ClassInfo),
    top_level_constants: std.StringHashMapUnmanaged(ConstVal),
    list_elem_types: std.StringHashMapUnmanaged(JvmType),
    last_elem_type: ?JvmType,
    lambda_counter: usize,
    needs_to_int_or_null: bool,
    needs_to_long_or_null: bool,

    pub fn init(alloc: std.mem.Allocator) Codegen {
        return .{
            .alloc = alloc,
            .classes = .empty,
            .current_package_prefix = "",
            .current_facade_name = "",
            .current_ret_type = .void,
            .current_class_info = null,
            .functions = .empty,
            .class_infos = .empty,
            .top_level_constants = .empty,
            .list_elem_types = .empty,
            .last_elem_type = null,
            .lambda_counter = 0,
            .needs_to_int_or_null = false,
            .needs_to_long_or_null = false,
        };
    }

    fn containsModifier(mods: []const ast.Modifier, target: ast.Modifier) bool {
        for (mods) |m| if (m == target) return true;
        return false;
    }

    fn buildParamDesc(self: *Codegen, types: []const JvmType) ![]const u8 {
        var buf: std.ArrayList(u8) = .empty;
        for (types) |t| try buf.appendSlice(self.alloc, t.descriptor());
        return try buf.toOwnedSlice(self.alloc);
    }

    pub fn compileFile(self: *Codegen, file: *const ast.KtFile, source_file_name: []const u8) ![]CompiledClassBytes {
        var package_prefix: []const u8 = "";
        if (file.package) |p| {
            const pstr = try p.name.toString(self.alloc);
            var buf = try self.alloc.alloc(u8, pstr.len + 1);
            for (pstr, 0..) |ch, i| buf[i] = if (ch == '.') '/' else ch;
            buf[pstr.len] = '/';
            package_prefix = buf;
        }
        self.current_package_prefix = package_prefix;

        var stem = source_file_name;
        if (std.mem.endsWith(u8, stem, ".kts")) {
            stem = stem[0 .. stem.len - 4];
        } else if (std.mem.endsWith(u8, stem, ".kt")) {
            stem = stem[0 .. stem.len - 3];
        }
        const cap_stem = try capitalizeFirst(self.alloc, stem);
        const facade_class_name = try std.fmt.allocPrint(self.alloc, "{s}{s}Kt", .{ package_prefix, cap_stem });
        self.current_facade_name = facade_class_name;

        // Phase 1a
        for (file.declarations) |decl| {
            if (decl == .class) {
                const c = decl.class;
                const internal_name = try std.fmt.allocPrint(self.alloc, "{s}{s}", .{ package_prefix, c.name.name });
                try self.class_infos.put(self.alloc, c.name.name, .{
                    .internal_name = internal_name,
                    .is_interface = c.kind == .interface,
                    .interfaces = &.{},
                    .fields = &.{},
                    .constructor_params = &.{},
                    .methods = .empty,
                });
            }
        }

        // Phase 1b
        for (file.declarations) |decl| {
            switch (decl) {
                .class => |c| {
                    const internal_name = try std.fmt.allocPrint(self.alloc, "{s}{s}", .{ package_prefix, c.name.name });
                    var interfaces: std.ArrayList([]const u8) = .empty;
                    for (c.super_types) |sup| {
                        if (sup.type_ref.* == .user) {
                            const sname = try sup.type_ref.user.name.toString(self.alloc);
                            if (self.class_infos.get(sname)) |ci| {
                                if (ci.is_interface) try interfaces.append(self.alloc, ci.internal_name);
                            }
                        }
                    }

                    var fields: std.ArrayList(NamedJvmField) = .empty;
                    var ctor_params: std.ArrayList(CtorParam) = .empty;
                    if (c.primary_constructor_params) |params| {
                        for (params) |p| {
                            const ty = try typeRefToJvm(self.alloc, p.type_ref, package_prefix, &self.class_infos);
                            try fields.append(self.alloc, .{ .name = p.name.name, .ty = ty });
                            try ctor_params.append(self.alloc, .{ .name = p.name.name, .ty = ty, .default_val = p.default_value });
                        }
                    }

                    var methods: std.StringHashMapUnmanaged(FunctionSignature) = .empty;
                    for (c.declarations) |inner| {
                        if (inner == .function) {
                            const f = inner.function;
                            var pts: std.ArrayList(JvmType) = try .initCapacity(self.alloc, f.value_params.len);
                            var defs: std.ArrayList(?*const ast.Expression) = try .initCapacity(self.alloc, f.value_params.len);
                            for (f.value_params) |p| {
                                try pts.append(self.alloc, try typeRefToJvm(self.alloc, p.type_ref, package_prefix, &self.class_infos));
                                try defs.append(self.alloc, p.default_value);
                            }
                            const rt = if (f.return_type) |tr|
                                try typeRefToJvm(self.alloc, tr, package_prefix, &self.class_infos)
                            else
                                JvmType.void;
                            try methods.put(self.alloc, f.name.name, .{
                                .receiver_type = null,
                                .param_types = try pts.toOwnedSlice(self.alloc),
                                .param_defaults = try defs.toOwnedSlice(self.alloc),
                                .return_type = rt,
                                .is_inline = containsModifier(f.modifiers, .Inline),
                            });
                        }
                    }

                    try self.class_infos.put(self.alloc, c.name.name, .{
                        .internal_name = internal_name,
                        .is_interface = c.kind == .interface,
                        .interfaces = try interfaces.toOwnedSlice(self.alloc),
                        .fields = try fields.toOwnedSlice(self.alloc),
                        .constructor_params = try ctor_params.toOwnedSlice(self.alloc),
                        .methods = methods,
                    });
                },
                .property => |p| {
                    if (p.initializer) |init_e| {
                        if (self.evalConstInt(init_e)) |val| {
                            const ty = if (p.type_ref) |tr|
                                try typeRefToJvm(self.alloc, tr, package_prefix, &self.class_infos)
                            else
                                JvmType.long;
                            try self.top_level_constants.put(self.alloc, p.name.name, .{ .val = val, .ty = ty });
                        }
                    }
                },
                .function => |f| {
                    const sig: FunctionSignature = if (std.mem.eql(u8, f.name.name, "main")) blk: {
                        const pts = try self.alloc.dupe(JvmType, &.{.{ .object = "[Ljava/lang/String;" }});
                        const defs = try self.alloc.dupe(?*const ast.Expression, &.{null});
                        break :blk .{ .receiver_type = null, .param_types = pts, .param_defaults = defs, .return_type = .void, .is_inline = false };
                    } else blk: {
                        const rec_ty: ?JvmType = if (f.receiver_type) |r|
                            try typeRefToJvm(self.alloc, r, package_prefix, &self.class_infos)
                        else
                            null;
                        var pts: std.ArrayList(JvmType) = try .initCapacity(self.alloc, f.value_params.len);
                        var defs: std.ArrayList(?*const ast.Expression) = try .initCapacity(self.alloc, f.value_params.len);
                        for (f.value_params) |p| {
                            try pts.append(self.alloc, try typeRefToJvm(self.alloc, p.type_ref, package_prefix, &self.class_infos));
                            try defs.append(self.alloc, p.default_value);
                        }
                        const rt = if (f.return_type) |tr|
                            try typeRefToJvm(self.alloc, tr, package_prefix, &self.class_infos)
                        else
                            JvmType.void;
                        break :blk .{
                            .receiver_type = rec_ty,
                            .param_types = try pts.toOwnedSlice(self.alloc),
                            .param_defaults = try defs.toOwnedSlice(self.alloc),
                            .return_type = rt,
                            .is_inline = containsModifier(f.modifiers, .Inline),
                        };
                    };
                    try self.functions.put(self.alloc, f.name.name, sig);
                },
            }
        }

        // Phase 2
        for (file.declarations) |decl| {
            if (decl == .class) {
                const c = decl.class;
                const class_info = self.class_infos.get(c.name.name).?;
                var cf = try ClassFile.init(self.alloc, class_info.internal_name, "java/lang/Object");
                cf.source_file = source_file_name;
                try self.compileClassDeclaration(c, class_info, &cf);
                try self.classes.append(self.alloc, .{ .name = class_info.internal_name, .cf = cf });
            }
        }

        // Phase 3
        var facade = try ClassFile.init(self.alloc, facade_class_name, "java/lang/Object");
        facade.source_file = source_file_name;

        var init_code = CodeBuilder.init(self.alloc);
        try init_code.aload(0);
        const super_init = try facade.cp.addMethodref("java/lang/Object", "<init>", "()V");
        try init_code.invokespecial(super_init, 0);
        try init_code.returnVoid();
        try facade.addMethod(0x0001, "<init>", "()V", CodeAttr.init(@max(init_code.max_stack, 1), @max(init_code.max_locals, 1), try init_code.bytes.toOwnedSlice(self.alloc)));

        for (file.declarations) |decl| {
            if (decl == .function) {
                try self.compileFunction(decl.function, &facade);
            }
        }

        if (self.needs_to_int_or_null) {
            try emitSafeParseHelper(self.alloc, &facade, "$k3_toIntOrNull", "java/lang/Integer", "Ljava/lang/Integer;");
        }
        if (self.needs_to_long_or_null) {
            try emitSafeParseHelper(self.alloc, &facade, "$k3_toLongOrNull", "java/lang/Long", "Ljava/lang/Long;");
        }

        try self.classes.append(self.alloc, .{ .name = facade_class_name, .cf = facade });

        var results = try self.alloc.alloc(CompiledClassBytes, self.classes.items.len);
        for (self.classes.items, 0..) |*entry, i| {
            results[i] = .{ .name = entry.name, .bytes = try entry.cf.toBytes() };
        }
        self.classes.clearRetainingCapacity();
        return results;
    }

    fn evalConstInt(self: *const Codegen, expr: *const ast.Expression) ?i64 {
        return switch (expr.*) {
            .integer_literal => |v| v.value,
            .long_literal => |v| v.value,
            .binary => |b| blk: {
                const l = self.evalConstInt(b.left) orelse break :blk null;
                const r = self.evalConstInt(b.right) orelse break :blk null;
                break :blk switch (b.op) {
                    .add => l + r,
                    .sub => l - r,
                    .mul => l * r,
                    .div => if (r != 0) @divTrunc(l, r) else null,
                    .shl => l << @intCast(r & 63),
                    .shr => l >> @intCast(r & 63),
                    .bit_and => l & r,
                    .bit_or => l | r,
                    .bit_xor => l ^ r,
                    else => null,
                };
            },
            .identifier => |id| if (self.top_level_constants.get(id.name)) |cv| cv.val else null,
            else => null,
        };
    }

    fn compileClassDeclaration(self: *Codegen, c: ast.ClassDeclaration, info: ClassInfo, cf: *ClassFile) !void {
        if (info.is_interface) {
            cf.access_flags = 0x0601;
            for (c.declarations) |inner| {
                if (inner == .function) {
                    const f = inner.function;
                    const sig = info.methods.get(f.name.name).?;
                    const pdesc = try self.buildParamDesc(sig.param_types);
                    const mdesc = try std.fmt.allocPrint(self.alloc, "({s}){s}", .{ pdesc, sig.return_type.descriptor() });
                    try cf.addMethod(0x0401, f.name.name, mdesc, null);
                }
            }
            return;
        }

        cf.access_flags = 0x0001 | 0x0020;
        for (info.interfaces) |iface| try cf.addInterface(iface);
        for (info.fields) |fld| try cf.addField(0x0001, fld.name, fld.ty.descriptor());

        var pdesc_buf: std.ArrayList(u8) = .empty;
        for (info.constructor_params) |cp| try pdesc_buf.appendSlice(self.alloc, cp.ty.descriptor());
        const ctor_desc = try std.fmt.allocPrint(self.alloc, "({s})V", .{pdesc_buf.items});
        var init_code = CodeBuilder.init(self.alloc);
        try init_code.aload(0);
        const super_init = try cf.cp.addMethodref("java/lang/Object", "<init>", "()V");
        try init_code.invokespecial(super_init, 0);

        var param_slot: u16 = 1;
        for (info.fields) |fld| {
            try init_code.aload(0);
            try fld.ty.emitLoad(&init_code, param_slot);
            const f_idx = try cf.cp.addFieldref(info.internal_name, fld.name, fld.ty.descriptor());
            try init_code.putfieldSlots(f_idx, fld.ty.slots());
            param_slot += fld.ty.slots();
        }
        try init_code.returnVoid();
        try cf.addMethod(0x0001, "<init>", ctor_desc, CodeAttr.init(@max(init_code.max_stack, 3), @max(param_slot, 1), try init_code.bytes.toOwnedSlice(self.alloc)));

        // Getters
        for (info.fields) |fld| {
            const cap = try capitalizeFirst(self.alloc, fld.name);
            const getter_name = try std.fmt.allocPrint(self.alloc, "get{s}", .{cap});
            const getter_desc = try std.fmt.allocPrint(self.alloc, "(){s}", .{fld.ty.descriptor()});
            var g_code = CodeBuilder.init(self.alloc);
            try g_code.aload(0);
            const f_idx = try cf.cp.addFieldref(info.internal_name, fld.name, fld.ty.descriptor());
            try g_code.getfieldSlots(f_idx, fld.ty.slots());
            try fld.ty.emitReturn(&g_code);
            try cf.addMethod(0x0001, getter_name, getter_desc, CodeAttr.init(1 + fld.ty.slots(), 1, try g_code.bytes.toOwnedSlice(self.alloc)));
        }

        // Data class toString()
        if (c.kind == .data_class) {
            var ts = CodeBuilder.init(self.alloc);
            const sb_cls = try cf.cp.addClass("java/lang/StringBuilder");
            try ts.newInstance(sb_cls);
            try ts.dup();
            const sb_init = try cf.cp.addMethodref("java/lang/StringBuilder", "<init>", "()V");
            try ts.invokespecial(sb_init, 0);
            const head = try cf.cp.addString(try std.fmt.allocPrint(self.alloc, "{s}(", .{c.name.name}));
            try ts.ldc(head);
            const app_s = try cf.cp.addMethodref("java/lang/StringBuilder", "append", "(Ljava/lang/String;)Ljava/lang/StringBuilder;");
            try ts.invokevirtual(app_s, 1, true);
            for (info.fields, 0..) |fld, idx| {
                const prefix = if (idx == 0)
                    try std.fmt.allocPrint(self.alloc, "{s}=", .{fld.name})
                else
                    try std.fmt.allocPrint(self.alloc, ", {s}=", .{fld.name});
                const p_idx = try cf.cp.addString(prefix);
                try ts.ldc(p_idx);
                try ts.invokevirtual(app_s, 1, true);
                try ts.aload(0);
                const f_idx = try cf.cp.addFieldref(info.internal_name, fld.name, fld.ty.descriptor());
                try ts.getfieldSlots(f_idx, fld.ty.slots());
                const sba = sbAppendDesc(fld.ty);
                const app_m = try cf.cp.addMethodref("java/lang/StringBuilder", "append", sba.desc);
                try ts.invokevirtual(app_m, sba.slots, true);
            }
            const tail = try cf.cp.addString(")");
            try ts.ldc(tail);
            try ts.invokevirtual(app_s, 1, true);
            const to_s = try cf.cp.addMethodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
            try ts.invokevirtual(to_s, 0, true);
            try ts.areturn();
            try cf.addMethod(0x0001, "toString", "()Ljava/lang/String;", CodeAttr.init(@max(ts.max_stack, 4), 1, try ts.bytes.toOwnedSlice(self.alloc)));
        }

        // Member functions
        const prev_cls = self.current_class_info;
        self.current_class_info = info;
        for (c.declarations) |inner| {
            if (inner == .function) {
                const f = inner.function;
                var code = CodeBuilder.init(self.alloc);
                var locals: LocalMap = .empty;
                try locals.put(self.alloc, "this", .{ .slot = 0, .ty = .{ .object = try std.fmt.allocPrint(self.alloc, "L{s};", .{info.internal_name}) } });
                var next_slot: u16 = 1;
                var param_descs: std.ArrayList(u8) = .empty;
                for (f.value_params) |p| {
                    const pty = try typeRefToJvm(self.alloc, p.type_ref, self.current_package_prefix, &self.class_infos);
                    try param_descs.appendSlice(self.alloc, pty.descriptor());
                    try locals.put(self.alloc, p.name.name, .{ .slot = next_slot, .ty = pty });
                    next_slot += pty.slots();
                }
                const ret_ty = if (f.return_type) |tr|
                    try typeRefToJvm(self.alloc, tr, self.current_package_prefix, &self.class_infos)
                else
                    JvmType.void;
                self.current_ret_type = ret_ty;

                var breaks: std.ArrayList(usize) = .empty;
                if (f.body) |body| {
                    switch (body) {
                        .block => |stmts| {
                            var has_ret = false;
                            for (stmts) |s| {
                                if (s == .expression and s.expression.* == .return_expr) has_ret = true;
                                try self.compileStatement(s, &code, cf, &locals, &next_slot, &breaks);
                            }
                            if (!has_ret) try ret_ty.emitReturn(&code);
                        },
                        .expression => |e| {
                            const ety = try self.compileExpression(e, &code, cf, &locals, &next_slot, &breaks);
                            try emitUnboxIfNeeded(ety, ret_ty, &code, cf);
                            try ret_ty.emitReturn(&code);
                        },
                    }
                } else {
                    try ret_ty.emitReturn(&code);
                }

                const m_desc = try std.fmt.allocPrint(self.alloc, "({s}){s}", .{ param_descs.items, ret_ty.descriptor() });
                try cf.addMethod(0x0001, f.name.name, m_desc, CodeAttr.init(@max(code.max_stack, 4), @max(@max(code.max_locals, next_slot), 1), try code.bytes.toOwnedSlice(self.alloc)));
            }
        }
        self.current_class_info = prev_cls;
    }

    fn compileFunction(self: *Codegen, f: ast.NamedFunction, cf: *ClassFile) !void {
        const is_main = std.mem.eql(u8, f.name.name, "main");
        const sig = self.functions.get(f.name.name).?;
        self.current_ret_type = sig.return_type;
        self.list_elem_types.clearRetainingCapacity();

        var pdesc_buf: std.ArrayList(u8) = .empty;
        if (sig.receiver_type) |rt| try pdesc_buf.appendSlice(self.alloc, rt.descriptor());
        for (sig.param_types) |pt| try pdesc_buf.appendSlice(self.alloc, pt.descriptor());
        const descriptor = try std.fmt.allocPrint(self.alloc, "({s}){s}", .{ pdesc_buf.items, sig.return_type.descriptor() });

        var code = CodeBuilder.init(self.alloc);
        var locals: LocalMap = .empty;
        var next_slot: u16 = 0;

        if (is_main) {
            try locals.put(self.alloc, "args", .{ .slot = 0, .ty = .{ .object = "[Ljava/lang/String;" } });
            next_slot = 1;
        } else {
            if (sig.receiver_type) |rec_ty| {
                try locals.put(self.alloc, "this", .{ .slot = next_slot, .ty = rec_ty });
                next_slot += rec_ty.slots();
            }
            for (f.value_params, 0..) |p, idx| {
                const pty = sig.param_types[idx];
                const slot = next_slot;
                next_slot += pty.slots();
                try locals.put(self.alloc, p.name.name, .{ .slot = slot, .ty = pty });
            }
        }

        var breaks: std.ArrayList(usize) = .empty;
        if (f.body) |body| {
            switch (body) {
                .block => |stmts| {
                    var has_returned = false;
                    for (stmts) |stmt| {
                        if (stmt == .expression and stmt.expression.* == .return_expr) has_returned = true;
                        try self.compileStatement(stmt, &code, cf, &locals, &next_slot, &breaks);
                    }
                    if (!has_returned) try sig.return_type.emitReturn(&code);
                },
                .expression => |expr| {
                    const ty = try self.compileExpression(expr, &code, cf, &locals, &next_slot, &breaks);
                    try emitUnboxIfNeeded(ty, sig.return_type, &code, cf);
                    try sig.return_type.emitReturn(&code);
                },
            }
        } else {
            try sig.return_type.emitReturn(&code);
        }

        try cf.addMethod(0x0009, f.name.name, descriptor, CodeAttr.init(@max(code.max_stack, 8), @max(@max(code.max_locals, next_slot), 1), try code.bytes.toOwnedSlice(self.alloc)));
    }

    fn compileStatement(
        self: *Codegen,
        stmt: ast.Statement,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!void {
        switch (stmt) {
            .declaration => |decl| {
                if (decl == .property) {
                    const p = decl.property;
                    const slot = next_slot.*;
                    const declared_ty: ?JvmType = if (p.type_ref) |tr|
                        try typeRefToJvm(self.alloc, tr, self.current_package_prefix, &self.class_infos)
                    else
                        null;
                    if (p.initializer) |init_expr| {
                        self.last_elem_type = null;
                        const init_ty = try self.compileExpression(init_expr, code, cf, locals, next_slot, break_targets);
                        if (self.last_elem_type) |elem_ty| {
                            self.last_elem_type = null;
                            try self.list_elem_types.put(self.alloc, p.name.name, elem_ty);
                        }
                        const actual_ty = if (declared_ty) |d| blk: {
                            try emitUnboxIfNeeded(init_ty, d, code, cf);
                            break :blk d;
                        } else init_ty;
                        next_slot.* = @max(next_slot.*, slot + actual_ty.slots());
                        try actual_ty.emitStore(code, slot);
                        try locals.put(self.alloc, p.name.name, .{ .slot = slot, .ty = actual_ty });
                    } else {
                        const ty = declared_ty orelse .int;
                        next_slot.* = @max(next_slot.*, slot + ty.slots());
                        try locals.put(self.alloc, p.name.name, .{ .slot = slot, .ty = ty });
                    }
                }
            },
            .assignment => |a| {
                try self.compileAssignment(a.target, a.op, a.value, code, cf, locals, next_slot, break_targets);
            },
            .expression => |expr| {
                const ty = try self.compileExpression(expr, code, cf, locals, next_slot, break_targets);
                try ty.emitPop(code);
            },
        }
    }

    fn compileAssignment(
        self: *Codegen,
        target: *const ast.Expression,
        op: ast.AssignOp,
        value: *const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!void {
        switch (target.*) {
            .identifier => |id| {
                if (locals.get(id.name)) |entry| {
                    const slot = entry.slot;
                    const var_ty = entry.ty;
                    if (op == .assign) {
                        const val_ty = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(val_ty, var_ty, code, cf);
                        try var_ty.emitStore(code, slot);
                    } else {
                        try var_ty.emitLoad(code, slot);
                        const val_ty = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(val_ty, var_ty, code, cf);
                        if (var_ty == .long) {
                            switch (op) {
                                .plus_assign => try code.ladd(),
                                .minus_assign => try code.lsub(),
                                .mul_assign => try code.lmul(),
                                .div_assign => try code.ldiv(),
                                .mod_assign => try code.lrem(),
                                else => {},
                            }
                        } else {
                            switch (op) {
                                .plus_assign => try code.iadd(),
                                .minus_assign => try code.isub(),
                                .mul_assign => try code.imul(),
                                .div_assign => try code.idiv(),
                                .mod_assign => try code.irem(),
                                else => {},
                            }
                        }
                        try var_ty.emitStore(code, slot);
                    }
                }
            },
            .index_access => |ix| {
                if (ix.indices.len > 0) {
                    const arr_ty = try self.compileExpression(ix.target, code, cf, locals, next_slot, break_targets);
                    _ = try self.compileExpression(ix.indices[0], code, cf, locals, next_slot, break_targets);
                    switch (op) {
                        .assign => {
                            _ = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                            if (arr_ty.eql(.{ .object = "[B" })) {
                                try code.bastore();
                            } else if (arr_ty.eql(.{ .object = "[J" })) {
                                try code.lastore();
                            } else {
                                try code.iastore();
                            }
                        },
                        .plus_assign => {
                            try code.dup2();
                            if (arr_ty.eql(.{ .object = "[B" })) {
                                try code.baload();
                                _ = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                                try code.iadd();
                                try code.bastore();
                            } else if (arr_ty.eql(.{ .object = "[J" })) {
                                try code.laload();
                                _ = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                                try code.ladd();
                                try code.lastore();
                            } else {
                                try code.iaload();
                                _ = try self.compileExpression(value, code, cf, locals, next_slot, break_targets);
                                try code.iadd();
                                try code.iastore();
                            }
                        },
                        else => {},
                    }
                }
            },
            else => {},
        }
    }

    fn compileExpression(
        self: *Codegen,
        expr: *const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        switch (expr.*) {
            .integer_literal => |v| {
                try emitIconst(code, cf, @intCast(v.value));
                return .int;
            },
            .long_literal => |v| {
                try emitLongConst(code, cf, v.value);
                return .long;
            },
            .float_literal => |v| {
                const idx = try cf.cp.addDouble(v.value);
                try code.ldc2W(idx);
                return .double;
            },
            .boolean_literal => |v| {
                try code.iconst(if (v.value) 1 else 0);
                return .boolean;
            },
            .string_literal => |v| {
                const idx = try cf.cp.addString(v.value);
                try code.ldc(idx);
                return .{ .object = "Ljava/lang/String;" };
            },
            .string_template => |st| {
                const sb_cls = try cf.cp.addClass("java/lang/StringBuilder");
                try code.newInstance(sb_cls);
                try code.dup();
                const sb_init = try cf.cp.addMethodref("java/lang/StringBuilder", "<init>", "()V");
                try code.invokespecial(sb_init, 0);

                for (st.parts) |part| {
                    const ty = try self.compileExpression(part, code, cf, locals, next_slot, break_targets);
                    const sba = sbAppendDesc(ty);
                    const app_ref = try cf.cp.addMethodref("java/lang/StringBuilder", "append", sba.desc);
                    try code.invokevirtual(app_ref, sba.slots, true);
                }
                const to_s = try cf.cp.addMethodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
                try code.invokevirtual(to_s, 0, true);
                return .{ .object = "Ljava/lang/String;" };
            },
            .null_literal => {
                try code.aconstNull();
                return .{ .object = "Ljava/lang/Object;" };
            },
            .this => {
                if (locals.get("this")) |e| {
                    try e.ty.emitLoad(code, e.slot);
                    return e.ty;
                }
                try code.aload(0);
                return .{ .object = "Ljava/lang/Object;" };
            },
            .identifier => |id| {
                if (locals.get(id.name)) |e| {
                    try e.ty.emitLoad(code, e.slot);
                    return e.ty;
                }
                if (self.top_level_constants.get(id.name)) |cv| {
                    if (cv.ty == .long) {
                        try emitLongConst(code, cf, cv.val);
                        return .long;
                    }
                    try emitIconst(code, cf, @intCast(cv.val));
                    return .int;
                }
                if (self.current_class_info) |cinfo| {
                    for (cinfo.fields) |fld| {
                        if (std.mem.eql(u8, fld.name, id.name)) {
                            try code.aload(0);
                            const f_idx = try cf.cp.addFieldref(cinfo.internal_name, id.name, fld.ty.descriptor());
                            try code.getfieldSlots(f_idx, fld.ty.slots());
                            return fld.ty;
                        }
                    }
                    try code.aconstNull();
                    return .{ .object = "Ljava/lang/Object;" };
                }
                if (std.mem.eql(u8, id.name, "System")) return .{ .object = "Ljava/lang/System;" };
                if (std.mem.eql(u8, id.name, "Math")) return .{ .object = "Ljava/lang/Math;" };
                try code.aconstNull();
                return .{ .object = "Ljava/lang/Object;" };
            },
            .binary => |b| return self.compileBinary(b.left, b.op, b.right, code, cf, locals, next_slot, break_targets),
            .unary => |u| return self.compileUnary(u.op, u.expr, u.is_prefix, code, cf, locals, next_slot, break_targets),
            .call => |c| return self.compileCall(c.callee, c.args, c.trailing_lambda, code, cf, locals, next_slot, break_targets),
            .member_access => |ma| {
                if (try qualifiedChain(self.alloc, expr)) |qname| {
                    if (std.mem.eql(u8, qname, "java.util.Locale.US")) {
                        const f_ref = try cf.cp.addFieldref("java/util/Locale", "US", "Ljava/util/Locale;");
                        try code.getstatic(f_ref);
                        return .{ .object = "Ljava/util/Locale;" };
                    }
                }
                const target_ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                if (target_ty == .object) {
                    const internal = trimObjDesc(target_ty.object);
                    const simple = if (std.mem.lastIndexOfScalar(u8, internal, '/')) |s| internal[s + 1 ..] else internal;
                    if (self.class_infos.get(simple)) |cinfo| {
                        for (cinfo.fields) |fld| {
                            if (std.mem.eql(u8, fld.name, ma.member.name)) {
                                const f_idx = try cf.cp.addFieldref(cinfo.internal_name, ma.member.name, fld.ty.descriptor());
                                try code.getfieldSlots(f_idx, fld.ty.slots());
                                return fld.ty;
                            }
                        }
                    }
                }
                if (std.mem.eql(u8, ma.member.name, "indices")) return target_ty;
                if (std.mem.eql(u8, ma.member.name, "size") and target_ty.eql(.{ .object = "Ljava/util/List;" })) {
                    const m_ref = try cf.cp.addInterfaceMethodref("java/util/List", "size", "()I");
                    try code.invokeinterfaceRet(m_ref, 0, 1);
                    return .int;
                }
                if (std.mem.eql(u8, ma.member.name, "length") and target_ty.eql(.{ .object = "Ljava/lang/String;" })) {
                    const m_ref = try cf.cp.addMethodref("java/lang/String", "length", "()I");
                    try code.invokevirtualRet(m_ref, 0, 1);
                    return .int;
                }
                return .{ .object = "Ljava/lang/Object;" };
            },
            .index_access => |ix| {
                const arr_ty = try self.compileExpression(ix.target, code, cf, locals, next_slot, break_targets);
                if (ix.indices.len > 0) {
                    _ = try self.compileExpression(ix.indices[0], code, cf, locals, next_slot, break_targets);
                }
                if (arr_ty.eql(.{ .object = "[B" })) {
                    try code.baload();
                    return .int;
                } else if (arr_ty.eql(.{ .object = "[J" })) {
                    try code.laload();
                    return .long;
                } else if (arr_ty.eql(.{ .object = "[D" })) {
                    try code.pop2();
                    try code.dconst0();
                    return .double;
                } else if (arr_ty.eql(.{ .object = "Ljava/util/List;" })) {
                    const m_ref = try cf.cp.addInterfaceMethodref("java/util/List", "get", "(I)Ljava/lang/Object;");
                    try code.invokeinterfaceRet(m_ref, 1, 1);
                    return .{ .object = "Ljava/lang/Object;" };
                } else {
                    try code.iaload();
                    return .int;
                }
            },
            .for_expr => |f| return self.compileFor(f.variable.name, f.iterable, f.body, code, cf, locals, next_slot),
            .while_expr => |w| {
                const loop_start = code.bytes.items.len;
                var while_breaks: std.ArrayList(usize) = .empty;
                if (w.is_do_while) {
                    const body_ty = try self.compileExpression(w.body, code, cf, locals, next_slot, &while_breaks);
                    try body_ty.emitPop(code);
                    _ = try self.compileExpression(w.condition, code, cf, locals, next_slot, break_targets);
                    const exit_jump = try code.emitIfeq();
                    try code.emitGotoTarget(loop_start);
                    code.patchJump(exit_jump);
                } else {
                    _ = try self.compileExpression(w.condition, code, cf, locals, next_slot, break_targets);
                    const exit_jump = try code.emitIfeq();
                    const body_ty = try self.compileExpression(w.body, code, cf, locals, next_slot, &while_breaks);
                    try body_ty.emitPop(code);
                    try code.emitGotoTarget(loop_start);
                    code.patchJump(exit_jump);
                }
                for (while_breaks.items) |b| code.patchJump(b);
                return .void;
            },
            .break_expr => {
                try break_targets.append(self.alloc, try code.emitGoto());
                return .void;
            },
            .if_expr => |if_e| {
                _ = try self.compileExpression(if_e.condition, code, cf, locals, next_slot, break_targets);
                const else_jump = try code.emitIfeq();
                const stack_before = code.stackDepth();
                const then_ty = try self.compileExpression(if_e.then_branch, code, cf, locals, next_slot, break_targets);
                if (if_e.else_branch) |eb| {
                    const end_jump = try code.emitGoto();
                    code.setStackDepth(stack_before);
                    code.patchJump(else_jump);
                    const else_ty = try self.compileExpression(eb, code, cf, locals, next_slot, break_targets);
                    code.patchJump(end_jump);
                    return if (then_ty == .void) else_ty else then_ty;
                } else {
                    try then_ty.emitPop(code);
                    code.patchJump(else_jump);
                    return .void;
                }
            },
            .when_expr => |w| return self.compileWhen(w.subject, w.entries, code, cf, locals, next_slot, break_targets),
            .block => |b| {
                var last_ty: JvmType = .void;
                for (b.statements, 0..) |stmt, idx| {
                    const is_last = idx + 1 == b.statements.len;
                    switch (stmt) {
                        .declaration, .assignment => {
                            try self.compileStatement(stmt, code, cf, locals, next_slot, break_targets);
                            last_ty = .void;
                        },
                        .expression => |e| {
                            if (is_last) {
                                last_ty = try self.compileExpression(e, code, cf, locals, next_slot, break_targets);
                            } else {
                                const ty = try self.compileExpression(e, code, cf, locals, next_slot, break_targets);
                                try ty.emitPop(code);
                                last_ty = .void;
                            }
                        },
                    }
                }
                return last_ty;
            },
            .lambda => |l| {
                var last_ty: JvmType = .void;
                for (l.body, 0..) |stmt, idx| {
                    const is_last = idx + 1 == l.body.len;
                    if (is_last and stmt == .expression) {
                        last_ty = try self.compileExpression(stmt.expression, code, cf, locals, next_slot, break_targets);
                    } else {
                        try self.compileStatement(stmt, code, cf, locals, next_slot, break_targets);
                    }
                }
                return last_ty;
            },
            .return_expr => |r| {
                if (r.value) |val| {
                    const ty = try self.compileExpression(val, code, cf, locals, next_slot, break_targets);
                    try emitUnboxIfNeeded(ty, self.current_ret_type, code, cf);
                    try self.current_ret_type.emitReturn(code);
                } else {
                    try code.returnVoid();
                }
                return .void;
            },
            else => {
                try code.aconstNull();
                return .{ .object = "Ljava/lang/Object;" };
            },
        }
    }

    fn compileBinary(
        self: *Codegen,
        left: *const ast.Expression,
        op: ast.BinaryOp,
        right: *const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        if (op == .elvis) {
            const left_ty = try self.compileExpression(left, code, cf, locals, next_slot, break_targets);
            try code.dup();
            const not_null_jump = try code.emitIfnonnull();
            try code.pop();
            const right_div = exprAlwaysDiverges(right);
            const right_ty = try self.compileExpression(right, code, cf, locals, next_slot, break_targets);
            const end_jump: ?usize = if (!right_div) try code.emitGoto() else null;
            code.patchJump(not_null_jump);
            var res_ty: JvmType = right_ty;
            if (left_ty.eql(.{ .object = "Ljava/lang/Integer;" })) {
                const m = try cf.cp.addMethodref("java/lang/Integer", "intValue", "()I");
                try code.invokevirtualRet(m, 0, 1);
                res_ty = .int;
            } else if (left_ty.eql(.{ .object = "Ljava/lang/Long;" })) {
                const m = try cf.cp.addMethodref("java/lang/Long", "longValue", "()J");
                try code.invokevirtualRet(m, 0, 2);
                res_ty = .long;
            } else if (left_ty != .void) {
                res_ty = left_ty;
            }
            if (end_jump) |ej| code.patchJump(ej);
            return res_ty;
        }

        if (op == .and_op) {
            _ = try self.compileExpression(left, code, cf, locals, next_slot, break_targets);
            const false_j = try code.emitIfeq();
            _ = try self.compileExpression(right, code, cf, locals, next_slot, break_targets);
            const end_j = try code.emitGoto();
            code.patchJump(false_j);
            try code.iconst(0);
            code.patchJump(end_j);
            return .boolean;
        }

        if (op == .or_op) {
            _ = try self.compileExpression(left, code, cf, locals, next_slot, break_targets);
            const true_j = try code.emitIfne();
            _ = try self.compileExpression(right, code, cf, locals, next_slot, break_targets);
            const end_j = try code.emitGoto();
            code.patchJump(true_j);
            try code.iconst(1);
            code.patchJump(end_j);
            return .boolean;
        }

        const left_ty = try self.compileExpression(left, code, cf, locals, next_slot, break_targets);
        const is_shift = op == .shl or op == .shr or op == .ushr;
        const right_ty = try self.compileExpression(right, code, cf, locals, next_slot, break_targets);

        if (op == .add and (left_ty.eql(.{ .object = "Ljava/lang/String;" }) or right_ty.eql(.{ .object = "Ljava/lang/String;" }))) {
            const r_slot = next_slot.*;
            next_slot.* += right_ty.slots();
            try right_ty.emitStore(code, r_slot);

            const l_slot = next_slot.*;
            next_slot.* += left_ty.slots();
            try left_ty.emitStore(code, l_slot);

            const sb_cls = try cf.cp.addClass("java/lang/StringBuilder");
            try code.newInstance(sb_cls);
            try code.dup();
            const sb_init = try cf.cp.addMethodref("java/lang/StringBuilder", "<init>", "()V");
            try code.invokespecial(sb_init, 0);

            try left_ty.emitLoad(code, l_slot);
            const lsba = sbAppendDesc(left_ty);
            const app_l = try cf.cp.addMethodref("java/lang/StringBuilder", "append", lsba.desc);
            try code.invokevirtual(app_l, lsba.slots, true);

            try right_ty.emitLoad(code, r_slot);
            const rsba = sbAppendDesc(right_ty);
            const app_r = try cf.cp.addMethodref("java/lang/StringBuilder", "append", rsba.desc);
            try code.invokevirtual(app_r, rsba.slots, true);

            const to_s = try cf.cp.addMethodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
            try code.invokevirtual(to_s, 0, true);
            return .{ .object = "Ljava/lang/String;" };
        }

        if (is_shift) {
            if (right_ty == .long) try code.l2i() else if (right_ty == .double) try code.d2i();
            if (left_ty == .long) {
                switch (op) {
                    .shl => try code.lshl(),
                    .shr => try code.lshr(),
                    .ushr => try code.lushr(),
                    else => unreachable,
                }
                return .long;
            } else {
                switch (op) {
                    .shl => try code.ishl(),
                    .shr => try code.ishr(),
                    .ushr => try code.iushr(),
                    else => unreachable,
                }
                return .int;
            }
        }

        const target_ty: JvmType = if (left_ty == .double or right_ty == .double)
            .double
        else if (left_ty == .long or right_ty == .long)
            .long
        else
            .int;

        if (!left_ty.eql(target_ty) and !(left_ty.isIntegralOrBool() and target_ty == .int)) {
            const temp_slot = next_slot.*;
            next_slot.* += right_ty.slots();
            try right_ty.emitStore(code, temp_slot);
            try emitUnboxIfNeeded(left_ty, target_ty, code, cf);
            try right_ty.emitLoad(code, temp_slot);
            try emitUnboxIfNeeded(right_ty, target_ty, code, cf);
        } else if (!right_ty.eql(target_ty) and !(right_ty.isIntegralOrBool() and target_ty == .int)) {
            try emitUnboxIfNeeded(right_ty, target_ty, code, cf);
        }

        switch (target_ty) {
            .double => switch (op) {
                .add => {
                    try code.dadd();
                    return .double;
                },
                .sub => {
                    try code.dsub();
                    return .double;
                },
                .mul => {
                    try code.dmul();
                    return .double;
                },
                .div => {
                    try code.ddiv();
                    return .double;
                },
                .mod => {
                    try code.drem();
                    return .double;
                },
                .eq, .not_eq, .less, .less_eq, .greater, .greater_eq => {
                    try code.dcmpg();
                    const jump = switch (op) {
                        .eq => try code.emitIfeq(),
                        .not_eq => try code.emitIfne(),
                        .less => try code.emitIflt(),
                        .less_eq => try code.emitIfle(),
                        .greater => try code.emitIfgt(),
                        .greater_eq => try code.emitIfge(),
                        else => unreachable,
                    };
                    try emitBoolResult(code, jump);
                    return .boolean;
                },
                else => return .double,
            },
            .long => switch (op) {
                .add => {
                    try code.ladd();
                    return .long;
                },
                .sub => {
                    try code.lsub();
                    return .long;
                },
                .mul => {
                    try code.lmul();
                    return .long;
                },
                .div => {
                    try code.ldiv();
                    return .long;
                },
                .mod => {
                    try code.lrem();
                    return .long;
                },
                .bit_and => {
                    try code.land();
                    return .long;
                },
                .bit_or => {
                    try code.lor();
                    return .long;
                },
                .bit_xor => {
                    try code.lxor();
                    return .long;
                },
                .eq, .not_eq, .less, .less_eq, .greater, .greater_eq => {
                    try code.lcmp();
                    const jump = switch (op) {
                        .eq => try code.emitIfeq(),
                        .not_eq => try code.emitIfne(),
                        .less => try code.emitIflt(),
                        .less_eq => try code.emitIfle(),
                        .greater => try code.emitIfgt(),
                        .greater_eq => try code.emitIfge(),
                        else => unreachable,
                    };
                    try emitBoolResult(code, jump);
                    return .boolean;
                },
                else => return .long,
            },
            else => switch (op) {
                .add => {
                    try code.iadd();
                    return .int;
                },
                .sub => {
                    try code.isub();
                    return .int;
                },
                .mul => {
                    try code.imul();
                    return .int;
                },
                .div => {
                    try code.idiv();
                    return .int;
                },
                .mod => {
                    try code.irem();
                    return .int;
                },
                .bit_and => {
                    try code.iand();
                    return .int;
                },
                .bit_or => {
                    try code.ior();
                    return .int;
                },
                .bit_xor => {
                    try code.ixor();
                    return .int;
                },
                .eq, .not_eq, .less, .less_eq, .greater, .greater_eq => {
                    const jump = switch (op) {
                        .eq => try code.emitIfIcmpeq(),
                        .not_eq => try code.emitIfIcmpne(),
                        .less => try code.emitIfIcmplt(),
                        .less_eq => try code.emitIfIcmple(),
                        .greater => try code.emitIfIcmpgt(),
                        .greater_eq => try code.emitIfIcmpge(),
                        else => unreachable,
                    };
                    try emitBoolResult(code, jump);
                    return .boolean;
                },
                else => return .int,
            },
        }
    }

    fn compileUnary(
        self: *Codegen,
        op: ast.UnaryOp,
        expr: *const ast.Expression,
        is_prefix: bool,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        if (op == .inc or op == .dec) {
            const delta: i8 = if (op == .inc) 1 else -1;
            if (expr.* == .identifier) {
                if (locals.get(expr.identifier.name)) |entry| {
                    if (entry.ty == .int) {
                        if (is_prefix) {
                            try code.iinc(entry.slot, delta);
                            try code.iload(entry.slot);
                        } else {
                            try code.iload(entry.slot);
                            try code.iinc(entry.slot, delta);
                        }
                        return .int;
                    } else if (entry.ty == .long) {
                        if (is_prefix) {
                            try code.lload(entry.slot);
                            try code.lconst1();
                            if (delta > 0) try code.ladd() else try code.lsub();
                            try code.dup2();
                            try code.lstore(entry.slot);
                        } else {
                            try code.lload(entry.slot);
                            try code.lload(entry.slot);
                            try code.lconst1();
                            if (delta > 0) try code.ladd() else try code.lsub();
                            try code.lstore(entry.slot);
                        }
                        return .long;
                    }
                }
            }
        }
        const ty = try self.compileExpression(expr, code, cf, locals, next_slot, break_targets);
        return switch (op) {
            .neg => blk: {
                if (ty == .long) {
                    try code.lneg();
                    break :blk .long;
                } else if (ty == .double) {
                    try code.dneg();
                    break :blk .double;
                }
                try code.ineg();
                break :blk .int;
            },
            .not => blk: {
                const jump = try code.emitIfeq();
                try emitBoolResult(code, jump);
                break :blk .boolean;
            },
            else => ty,
        };
    }

    fn compileWhen(
        self: *Codegen,
        subject: ?*const ast.Expression,
        entries: []const ast.WhenEntry,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        var subj_slot: ?u16 = null;
        var subj_ty: JvmType = .void;
        var subj_ident: ?[]const u8 = null;
        if (subject) |subj| {
            if (subj.* == .identifier) subj_ident = subj.identifier.name;
            const ty = try self.compileExpression(subj, code, cf, locals, next_slot, break_targets);
            const slot = next_slot.*;
            next_slot.* += ty.slots();
            try ty.emitStore(code, slot);
            subj_slot = slot;
            subj_ty = ty;
        }

        const entry_stack = code.stackDepth();
        var end_jumps: std.ArrayList(usize) = .empty;
        var result_ty: JvmType = .void;

        for (entries) |entry| {
            code.setStackDepth(entry_stack);
            var branch_locals = try locals.clone(self.alloc);
            var branch_next_slot = next_slot.*;
            var skip_jumps: std.ArrayList(usize) = .empty;

            if (entry.conditions.len > 0) {
                var hit_jumps: std.ArrayList(usize) = .empty;
                const PendingCast = struct { name: []const u8, tr: *const ast.TypeRef };
                var pending_casts: std.ArrayList(PendingCast) = .empty;

                for (entry.conditions) |cond| {
                    switch (cond) {
                        .expression => |cond_expr| {
                            if (subj_slot) |sslot| {
                                if (subj_ty == .object) {
                                    try subj_ty.emitLoad(code, sslot);
                                    const cty = try self.compileExpression(cond_expr, code, cf, locals, &branch_next_slot, break_targets);
                                    _ = try emitBox(cty, code, cf);
                                    const eq_ref = try cf.cp.addMethodref("java/util/Objects", "equals", "(Ljava/lang/Object;Ljava/lang/Object;)Z");
                                    try code.invokestaticRet(eq_ref, 2, 1);
                                    try hit_jumps.append(self.alloc, try code.emitIfne());
                                } else if (subj_ty == .long) {
                                    try subj_ty.emitLoad(code, sslot);
                                    const cty = try self.compileExpression(cond_expr, code, cf, locals, &branch_next_slot, break_targets);
                                    try emitUnboxIfNeeded(cty, .long, code, cf);
                                    try code.lcmp();
                                    try hit_jumps.append(self.alloc, try code.emitIfeq());
                                } else {
                                    try subj_ty.emitLoad(code, sslot);
                                    _ = try self.compileExpression(cond_expr, code, cf, locals, &branch_next_slot, break_targets);
                                    try hit_jumps.append(self.alloc, try code.emitIfIcmpeq());
                                }
                            } else {
                                _ = try self.compileExpression(cond_expr, code, cf, locals, &branch_next_slot, break_targets);
                                try hit_jumps.append(self.alloc, try code.emitIfne());
                            }
                        },
                        .is_type => |it| {
                            if (subj_slot) |sslot| {
                                const target_cls = try typeRefToInternalClass(self.alloc, it.type_ref, self.current_package_prefix, &self.class_infos);
                                const cls_idx = try cf.cp.addClass(target_cls);
                                if (subj_ty == .object) {
                                    try subj_ty.emitLoad(code, sslot);
                                    try code.instanceof(cls_idx);
                                    const j = if (it.is_negated) try code.emitIfeq() else try code.emitIfne();
                                    try hit_jumps.append(self.alloc, j);
                                    if (!it.is_negated and entry.conditions.len == 1) {
                                        if (subj_ident) |vname| {
                                            try pending_casts.append(self.alloc, .{ .name = vname, .tr = it.type_ref });
                                        }
                                    }
                                } else {
                                    try code.iconst(if (it.is_negated) 0 else 1);
                                    try hit_jumps.append(self.alloc, try code.emitIfne());
                                }
                            }
                        },
                        .in_range => |ir_r| {
                            if (subj_slot != null and ir_r.expr.* == .binary) {
                                const sslot = subj_slot.?;
                                const b = ir_r.expr.binary;
                                if (b.op == .range or b.op == .range_exclusive or b.op == .until) {
                                    try subj_ty.emitLoad(code, sslot);
                                    _ = try self.compileExpression(b.left, code, cf, locals, &branch_next_slot, break_targets);
                                    const fail_low = try code.emitIfIcmplt();
                                    try subj_ty.emitLoad(code, sslot);
                                    _ = try self.compileExpression(b.right, code, cf, locals, &branch_next_slot, break_targets);
                                    const fail_high = if (b.op == .range) try code.emitIfIcmpgt() else try code.emitIfIcmpge();
                                    if (ir_r.is_negated) {
                                        const skip_hit = try code.emitGoto();
                                        code.patchJump(fail_low);
                                        code.patchJump(fail_high);
                                        try hit_jumps.append(self.alloc, try code.emitGoto());
                                        code.patchJump(skip_hit);
                                    } else {
                                        try hit_jumps.append(self.alloc, try code.emitGoto());
                                        code.patchJump(fail_low);
                                        code.patchJump(fail_high);
                                    }
                                }
                            }
                        },
                    }
                }

                try skip_jumps.append(self.alloc, try code.emitGoto());
                for (hit_jumps.items) |h| code.patchJump(h);
                if (subj_slot) |sslot| {
                    for (pending_casts.items) |pc| {
                        const cast_ty = try typeRefToJvm(self.alloc, pc.tr, self.current_package_prefix, &self.class_infos);
                        const cast_slot = branch_next_slot;
                        branch_next_slot += cast_ty.slots();
                        try subj_ty.emitLoad(code, sslot);
                        try emitUnboxIfNeeded(subj_ty, cast_ty, code, cf);
                        try cast_ty.emitStore(code, cast_slot);
                        try branch_locals.put(self.alloc, pc.name, .{ .slot = cast_slot, .ty = cast_ty });
                    }
                }
            }

            const bty = try self.compileExpression(entry.body, code, cf, &branch_locals, &branch_next_slot, break_targets);
            next_slot.* = @max(next_slot.*, branch_next_slot);
            if (result_ty == .void and bty != .void) result_ty = bty;
            try end_jumps.append(self.alloc, try code.emitGoto());
            for (skip_jumps.items) |sj| code.patchJump(sj);
        }

        if (result_ty != .void) {
            code.setStackDepth(entry_stack + result_ty.slots());
        } else {
            code.setStackDepth(entry_stack);
        }
        for (end_jumps.items) |ej| code.patchJump(ej);
        return result_ty;
    }

    fn compileFor(
        self: *Codegen,
        var_name: []const u8,
        iterable: *const ast.Expression,
        body: *const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
    ) anyerror!JvmType {
        if (iterable.* == .binary) {
            const b = iterable.binary;
            if (b.op == .until or b.op == .range_exclusive or b.op == .range) {
                const is_until = b.op == .until or b.op == .range_exclusive;
                const var_slot = next_slot.*;
                next_slot.* += 1;
                try locals.put(self.alloc, var_name, .{ .slot = var_slot, .ty = .int });

                var dummy_breaks: std.ArrayList(usize) = .empty;
                _ = try self.compileExpression(b.left, code, cf, locals, next_slot, &dummy_breaks);
                try code.istore(var_slot);

                const max_slot = next_slot.*;
                next_slot.* += 1;
                _ = try self.compileExpression(b.right, code, cf, locals, next_slot, &dummy_breaks);
                try code.istore(max_slot);

                const loop_start = code.bytes.items.len;
                try code.iload(var_slot);
                try code.iload(max_slot);
                const exit_jump = if (is_until) try code.emitIfIcmpge() else try code.emitIfIcmpgt();

                var loop_breaks: std.ArrayList(usize) = .empty;
                const body_ty = try self.compileExpression(body, code, cf, locals, next_slot, &loop_breaks);
                try body_ty.emitPop(code);
                try code.iinc(var_slot, 1);
                try code.emitGotoTarget(loop_start);
                code.patchJump(exit_jump);
                for (loop_breaks.items) |br| code.patchJump(br);
                return .void;
            }
        }

        if (iterable.* == .member_access and std.mem.eql(u8, iterable.member_access.member.name, "indices")) {
            const ma = iterable.member_access;
            const var_slot = next_slot.*;
            next_slot.* += 1;
            try locals.put(self.alloc, var_name, .{ .slot = var_slot, .ty = .int });
            try code.iconst(0);
            try code.istore(var_slot);

            const max_slot = next_slot.*;
            next_slot.* += 1;
            var dummy_breaks: std.ArrayList(usize) = .empty;
            _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, &dummy_breaks);
            try code.arraylength();
            try code.istore(max_slot);

            const loop_start = code.bytes.items.len;
            try code.iload(var_slot);
            try code.iload(max_slot);
            const exit_jump = try code.emitIfIcmpge();

            var loop_breaks: std.ArrayList(usize) = .empty;
            const body_ty = try self.compileExpression(body, code, cf, locals, next_slot, &loop_breaks);
            try body_ty.emitPop(code);
            try code.iinc(var_slot, 1);
            try code.emitGotoTarget(loop_start);
            code.patchJump(exit_jump);
            for (loop_breaks.items) |br| code.patchJump(br);
            return .void;
        }

        const elem_hint: ?JvmType = if (iterable.* == .identifier) self.list_elem_types.get(iterable.identifier.name) else null;
        var dummy_breaks: std.ArrayList(usize) = .empty;
        const iter_ty = try self.compileExpression(iterable, code, cf, locals, next_slot, &dummy_breaks);

        if (iter_ty == .object and iter_ty.object.len > 0 and iter_ty.object[0] == '[') {
            const arr_slot = next_slot.*;
            next_slot.* += 1;
            try code.dup();
            try code.astore(arr_slot);
            try code.arraylength();
            const len_slot = next_slot.*;
            next_slot.* += 1;
            try code.istore(len_slot);

            const idx_slot = next_slot.*;
            next_slot.* += 1;
            try code.iconst(0);
            try code.istore(idx_slot);

            const elem_ty: JvmType = if (std.mem.eql(u8, iter_ty.object, "[J"))
                .long
            else if (std.mem.eql(u8, iter_ty.object, "[I") or std.mem.eql(u8, iter_ty.object, "[B"))
                .int
            else
                .{ .object = "Ljava/lang/Object;" };

            const val_slot = next_slot.*;
            next_slot.* += elem_ty.slots();
            try locals.put(self.alloc, var_name, .{ .slot = val_slot, .ty = elem_ty });

            const loop_start = code.bytes.items.len;
            try code.iload(idx_slot);
            try code.iload(len_slot);
            const exit_jump = try code.emitIfIcmpge();

            try code.aload(arr_slot);
            try code.iload(idx_slot);
            if (elem_ty == .long) {
                try code.laload();
                try code.lstore(val_slot);
            } else if (std.mem.eql(u8, iter_ty.object, "[B")) {
                try code.baload();
                try code.istore(val_slot);
            } else {
                try code.iaload();
                try code.istore(val_slot);
            }

            var loop_breaks: std.ArrayList(usize) = .empty;
            const body_ty = try self.compileExpression(body, code, cf, locals, next_slot, &loop_breaks);
            try body_ty.emitPop(code);
            try code.iinc(idx_slot, 1);
            try code.emitGotoTarget(loop_start);
            code.patchJump(exit_jump);
            for (loop_breaks.items) |br| code.patchJump(br);
            return .void;
        }

        const iter_cls = try cf.cp.addClass("java/lang/Iterable");
        try code.checkcast(iter_cls);
        const iter_m = try cf.cp.addInterfaceMethodref("java/lang/Iterable", "iterator", "()Ljava/util/Iterator;");
        try code.invokeinterfaceRet(iter_m, 0, 1);
        const iter_slot = next_slot.*;
        next_slot.* += 1;
        try code.astore(iter_slot);

        const item_ty = elem_hint orelse JvmType{ .object = "Ljava/lang/Object;" };
        const var_slot = next_slot.*;
        next_slot.* += item_ty.slots();
        try locals.put(self.alloc, var_name, .{ .slot = var_slot, .ty = item_ty });

        const loop_start = code.bytes.items.len;
        try code.aload(iter_slot);
        const has_next_m = try cf.cp.addInterfaceMethodref("java/util/Iterator", "hasNext", "()Z");
        try code.invokeinterfaceRet(has_next_m, 0, 1);
        const exit_jump = try code.emitIfeq();

        try code.aload(iter_slot);
        const next_m = try cf.cp.addInterfaceMethodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
        try code.invokeinterfaceRet(next_m, 0, 1);
        try emitUnboxIfNeeded(.{ .object = "Ljava/lang/Object;" }, item_ty, code, cf);
        try item_ty.emitStore(code, var_slot);

        var loop_breaks: std.ArrayList(usize) = .empty;
        const body_ty = try self.compileExpression(body, code, cf, locals, next_slot, &loop_breaks);
        try body_ty.emitPop(code);
        try code.emitGotoTarget(loop_start);
        code.patchJump(exit_jump);
        for (loop_breaks.items) |br| code.patchJump(br);
        return .void;
    }

    fn compileCall(
        self: *Codegen,
        callee: *const ast.Expression,
        args: []const ast.ValueArgument,
        trailing_lambda: ?*const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        if (callee.* == .identifier) {
            const id = callee.identifier;
            if (self.class_infos.get(id.name)) |cinfo| {
                const c_idx = try cf.cp.addClass(cinfo.internal_name);
                try code.newInstance(c_idx);
                try code.dup();

                var total_slots: u16 = 0;
                for (cinfo.constructor_params, 0..) |cp, idx| {
                    if (idx < args.len) {
                        const aty = try self.compileExpression(args[idx].value, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(aty, cp.ty, code, cf);
                    } else if (cp.default_val) |def_expr| {
                        const dty = try self.compileExpression(def_expr, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(dty, cp.ty, code, cf);
                    } else {
                        try code.aconstNull();
                    }
                    total_slots += cp.ty.slots();
                }

                var p_desc: std.ArrayList(u8) = .empty;
                for (cinfo.constructor_params) |cp| try p_desc.appendSlice(self.alloc, cp.ty.descriptor());
                const ctor_desc = try std.fmt.allocPrint(self.alloc, "({s})V", .{p_desc.items});
                const init_ref = try cf.cp.addMethodref(cinfo.internal_name, "<init>", ctor_desc);
                try code.invokespecial(init_ref, total_slots);
                return .{ .object = try std.fmt.allocPrint(self.alloc, "L{s};", .{cinfo.internal_name}) };
            } else if (std.mem.eql(u8, id.name, "IntArray") and args.len > 0) {
                _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                try code.newarray(10);
                return .{ .object = "[I" };
            } else if (std.mem.eql(u8, id.name, "ByteArray") and args.len > 0) {
                _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                if (trailing_lambda) |lambda_expr| {
                    const size_slot = next_slot.*;
                    next_slot.* += 1;
                    try code.dup();
                    try code.istore(size_slot);
                    try code.newarray(8);
                    const arr_slot = next_slot.*;
                    next_slot.* += 1;
                    try code.astore(arr_slot);

                    const idx_slot = next_slot.*;
                    next_slot.* += 1;
                    try code.iconst(0);
                    try code.istore(idx_slot);

                    const loop_start = code.bytes.items.len;
                    try code.iload(idx_slot);
                    try code.iload(size_slot);
                    const exit_j = try code.emitIfIcmpge();

                    try code.aload(arr_slot);
                    try code.iload(idx_slot);
                    var lambda_locals = try locals.clone(self.alloc);
                    try lambda_locals.put(self.alloc, "it", .{ .slot = idx_slot, .ty = .int });
                    var lambda_next = next_slot.*;
                    const val_ty = try self.compileExpression(lambda_expr, code, cf, &lambda_locals, &lambda_next, break_targets);
                    next_slot.* = @max(next_slot.*, lambda_next);
                    if (val_ty == .long) try code.l2i();
                    try code.i2b();
                    try code.bastore();

                    try code.iinc(idx_slot, 1);
                    try code.emitGotoTarget(loop_start);
                    code.patchJump(exit_j);
                    try code.aload(arr_slot);
                } else {
                    try code.newarray(8);
                }
                return .{ .object = "[B" };
            } else if (std.mem.eql(u8, id.name, "listOf") or std.mem.eql(u8, id.name, "mutableListOf")) {
                const al_cls = try cf.cp.addClass("java/util/ArrayList");
                try code.newInstance(al_cls);
                try code.dup();
                const al_init = try cf.cp.addMethodref("java/util/ArrayList", "<init>", "()V");
                try code.invokespecial(al_init, 0);
                const add_m = try cf.cp.addMethodref("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z");
                var inferred_elem: ?JvmType = null;
                for (args) |arg| {
                    try code.dup();
                    const aty = try self.compileExpression(arg.value, code, cf, locals, next_slot, break_targets);
                    if (inferred_elem == null) inferred_elem = aty;
                    _ = try emitBox(aty, code, cf);
                    try code.invokevirtualRet(add_m, 1, 1);
                    try code.pop();
                }
                self.last_elem_type = inferred_elem;
                return .{ .object = "Ljava/util/List;" };
            } else if (std.mem.eql(u8, id.name, "require") and args.len > 0) {
                _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                const ok_jump = try code.emitIfne();
                const ex_cls = try cf.cp.addClass("java/lang/IllegalArgumentException");
                try code.newInstance(ex_cls);
                try code.dup();
                const ex_init = try cf.cp.addMethodref("java/lang/IllegalArgumentException", "<init>", "()V");
                try code.invokespecial(ex_init, 0);
                try code.athrow();
                code.patchJump(ok_jump);
                return .void;
            } else if (std.mem.eql(u8, id.name, "error")) {
                const ex_cls = try cf.cp.addClass("java/lang/IllegalStateException");
                try code.newInstance(ex_cls);
                try code.dup();
                if (args.len > 0) {
                    _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    const ex_init = try cf.cp.addMethodref("java/lang/IllegalStateException", "<init>", "(Ljava/lang/String;)V");
                    try code.invokespecial(ex_init, 1);
                } else {
                    const ex_init = try cf.cp.addMethodref("java/lang/IllegalStateException", "<init>", "()V");
                    try code.invokespecial(ex_init, 0);
                }
                try code.athrow();
                return .void;
            } else if (std.mem.eql(u8, id.name, "println") or std.mem.eql(u8, id.name, "print")) {
                const sys_out = try cf.cp.addFieldref("java/lang/System", "out", "Ljava/io/PrintStream;");
                try code.getstatic(sys_out);
                if (args.len > 0) {
                    const arg_ty = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    const desc_slots: struct { desc: []const u8, slots: u16 } = switch (arg_ty) {
                        .int => .{ .desc = "(I)V", .slots = 1 },
                        .boolean => .{ .desc = "(Z)V", .slots = 1 },
                        .long => .{ .desc = "(J)V", .slots = 2 },
                        .double => .{ .desc = "(D)V", .slots = 2 },
                        .float => .{ .desc = "(F)V", .slots = 1 },
                        .object => |d| if (std.mem.eql(u8, d, "Ljava/lang/String;")) .{ .desc = "(Ljava/lang/String;)V", .slots = 1 } else .{ .desc = "(Ljava/lang/Object;)V", .slots = 1 },
                        .void => .{ .desc = "(Ljava/lang/Object;)V", .slots = 1 },
                    };
                    const print_m = try cf.cp.addMethodref("java/io/PrintStream", id.name, desc_slots.desc);
                    try code.invokevirtual(print_m, desc_slots.slots, false);
                } else {
                    const print_m = try cf.cp.addMethodref("java/io/PrintStream", id.name, "()V");
                    try code.invokevirtual(print_m, 0, false);
                }
                return .void;
            } else if (std.mem.eql(u8, id.name, "measure") and trailing_lambda != null) {
                const nano_ref = try cf.cp.addMethodref("java/lang/System", "nanoTime", "()J");
                try code.invokestaticRet(nano_ref, 0, 2);
                const start_slot = next_slot.*;
                next_slot.* += 2;
                try code.lstore(start_slot);

                const checksum_ty = try self.compileExpression(trailing_lambda.?, code, cf, locals, next_slot, break_targets);
                const checksum_slot = next_slot.*;
                next_slot.* += 1;
                if (checksum_ty == .int) {
                    const to_s = try cf.cp.addMethodref("java/lang/Integer", "toString", "(I)Ljava/lang/String;");
                    try code.invokestaticRet(to_s, 1, 1);
                } else if (checksum_ty == .long) {
                    const to_s = try cf.cp.addMethodref("java/lang/Long", "toString", "(J)Ljava/lang/String;");
                    try code.invokestaticRet(to_s, 2, 1);
                }
                try code.astore(checksum_slot);

                try code.invokestaticRet(nano_ref, 0, 2);
                try code.lload(start_slot);
                try code.lsub();
                try code.l2d();
                const cp_1m = try cf.cp.addDouble(1_000_000.0);
                try code.ldc2W(cp_1m);
                try code.ddiv();
                const elapsed_slot = next_slot.*;
                next_slot.* += 2;
                try code.dstore(elapsed_slot);

                const sys_out = try cf.cp.addFieldref("java/lang/System", "out", "Ljava/io/PrintStream;");
                try code.getstatic(sys_out);
                const sb_cls = try cf.cp.addClass("java/lang/StringBuilder");
                try code.newInstance(sb_cls);
                try code.dup();
                const sb_init = try cf.cp.addMethodref("java/lang/StringBuilder", "<init>", "()V");
                try code.invokespecial(sb_init, 0);

                const app_str = try cf.cp.addMethodref("java/lang/StringBuilder", "append", "(Ljava/lang/String;)Ljava/lang/StringBuilder;");
                const app_dbl = try cf.cp.addMethodref("java/lang/StringBuilder", "append", "(D)Ljava/lang/StringBuilder;");

                try code.ldc(try cf.cp.addString("RESULT|"));
                try code.invokevirtual(app_str, 1, true);
                if (args.len > 0) {
                    _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    try code.invokevirtual(app_str, 1, true);
                }
                const pipe = try cf.cp.addString("|");
                try code.ldc(pipe);
                try code.invokevirtual(app_str, 1, true);
                try code.aload(checksum_slot);
                try code.invokevirtual(app_str, 1, true);
                try code.ldc(pipe);
                try code.invokevirtual(app_str, 1, true);
                try code.dload(elapsed_slot);
                try code.invokevirtual(app_dbl, 2, true);
                const to_s = try cf.cp.addMethodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
                try code.invokevirtual(to_s, 0, true);
                const print_m = try cf.cp.addMethodref("java/io/PrintStream", "println", "(Ljava/lang/String;)V");
                try code.invokevirtual(print_m, 1, false);
                try code.dload(elapsed_slot);
                return .double;
            } else if (self.functions.get(id.name)) |sig| {
                var total_slots: u16 = 0;
                for (sig.param_types, 0..) |pty, idx| {
                    if (idx < args.len) {
                        const aty = try self.compileExpression(args[idx].value, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(aty, pty, code, cf);
                    } else if (sig.param_types.len > 0 and idx == sig.param_types.len - 1 and trailing_lambda != null) {
                        try self.compileLambdaObject(trailing_lambda.?, null, code, cf);
                    } else if (idx < sig.param_defaults.len and sig.param_defaults[idx] != null) {
                        const dty = try self.compileExpression(sig.param_defaults[idx].?, code, cf, locals, next_slot, break_targets);
                        try emitUnboxIfNeeded(dty, pty, code, cf);
                    } else {
                        try code.aconstNull();
                    }
                    total_slots += pty.slots();
                }
                const p_desc = try self.buildParamDesc(sig.param_types);
                const m_desc = try std.fmt.allocPrint(self.alloc, "({s}){s}", .{ p_desc, sig.return_type.descriptor() });
                const m_ref = try cf.cp.addMethodref(self.current_facade_name, id.name, m_desc);
                try code.invokestaticRet(m_ref, total_slots, sig.return_type.slots());
                return sig.return_type;
            } else if (locals.get(id.name)) |lentry| {
                if (lentry.ty.eql(.{ .object = "Ljava/util/function/Function;" })) {
                    try code.aload(lentry.slot);
                    if (args.len > 0) {
                        const aty = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                        _ = try emitBox(aty, code, cf);
                    } else {
                        try code.aconstNull();
                    }
                    const apply_m = try cf.cp.addInterfaceMethodref("java/util/function/Function", "apply", "(Ljava/lang/Object;)Ljava/lang/Object;");
                    try code.invokeinterfaceRet(apply_m, 1, 1);
                    const bool_cls = try cf.cp.addClass("java/lang/Boolean");
                    try code.checkcast(bool_cls);
                    const bv = try cf.cp.addMethodref("java/lang/Boolean", "booleanValue", "()Z");
                    try code.invokevirtualRet(bv, 0, 1);
                    return .boolean;
                }
            }
        }

        if (callee.* == .member_access) {
            const ma = callee.member_access;
            if (ma.target.* == .identifier) {
                const tid = ma.target.identifier.name;
                if (std.mem.eql(u8, tid, "System") and std.mem.eql(u8, ma.member.name, "getenv") and args.len > 0) {
                    _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    const m_ref = try cf.cp.addMethodref("java/lang/System", "getenv", "(Ljava/lang/String;)Ljava/lang/String;");
                    try code.invokestaticRet(m_ref, 1, 1);
                    return .{ .object = "Ljava/lang/String;" };
                } else if (std.mem.eql(u8, tid, "System") and std.mem.eql(u8, ma.member.name, "nanoTime")) {
                    const m_ref = try cf.cp.addMethodref("java/lang/System", "nanoTime", "()J");
                    try code.invokestaticRet(m_ref, 0, 2);
                    return .long;
                } else if (std.mem.eql(u8, tid, "Math") and std.mem.eql(u8, ma.member.name, "floorDiv") and args.len >= 2) {
                    const a0 = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    try emitUnboxIfNeeded(a0, .long, code, cf);
                    const a1 = try self.compileExpression(args[1].value, code, cf, locals, next_slot, break_targets);
                    try emitUnboxIfNeeded(a1, .long, code, cf);
                    const m_ref = try cf.cp.addMethodref("java/lang/Math", "floorDiv", "(JJ)J");
                    try code.invokestaticRet(m_ref, 4, 2);
                    return .long;
                }
            }

            if (std.mem.eql(u8, ma.member.name, "let")) {
                const target_ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                const it_slot = next_slot.*;
                next_slot.* += target_ty.slots();
                try target_ty.emitStore(code, it_slot);
                const prev_it = try locals.fetchPut(self.alloc, "it", .{ .slot = it_slot, .ty = target_ty });
                const res = if (trailing_lambda) |lambda|
                    try self.compileExpression(lambda, code, cf, locals, next_slot, break_targets)
                else if (args.len > 0)
                    try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets)
                else
                    JvmType.void;
                if (prev_it) |old| {
                    try locals.put(self.alloc, "it", old.value);
                } else {
                    _ = locals.remove("it");
                }
                return res;
            }

            if (std.mem.eql(u8, ma.member.name, "format")) {
                if (args.len >= 2) {
                    _ = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                    const fmt_args = args[1..];
                    try emitIconst(code, cf, @intCast(fmt_args.len));
                    const obj_cls = try cf.cp.addClass("java/lang/Object");
                    try code.anewarray(obj_cls);
                    for (fmt_args, 0..) |a, i| {
                        try code.dup();
                        try emitIconst(code, cf, @intCast(i));
                        const aty = try self.compileExpression(a.value, code, cf, locals, next_slot, break_targets);
                        _ = try emitBox(aty, code, cf);
                        try code.aastore();
                    }
                    const m_ref = try cf.cp.addMethodref("java/lang/String", "format", "(Ljava/util/Locale;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;");
                    try code.invokestaticRet(m_ref, 3, 1);
                    return .{ .object = "Ljava/lang/String;" };
                } else {
                    _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                    try emitIconst(code, cf, @intCast(args.len));
                    const obj_cls = try cf.cp.addClass("java/lang/Object");
                    try code.anewarray(obj_cls);
                    for (args, 0..) |a, i| {
                        try code.dup();
                        try emitIconst(code, cf, @intCast(i));
                        const aty = try self.compileExpression(a.value, code, cf, locals, next_slot, break_targets);
                        _ = try emitBox(aty, code, cf);
                        try code.aastore();
                    }
                    const m_ref = try cf.cp.addMethodref("java/lang/String", "format", "(Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;");
                    try code.invokestaticRet(m_ref, 2, 1);
                    return .{ .object = "Ljava/lang/String;" };
                }
            }

            if (std.mem.eql(u8, ma.member.name, "toUInt")) {
                _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                const to_u = try cf.cp.addMethodref("java/lang/Integer", "toUnsignedString", "(I)Ljava/lang/String;");
                try code.invokestaticRet(to_u, 1, 1);
                return .{ .object = "Ljava/lang/String;" };
            } else if (std.mem.eql(u8, ma.member.name, "toInt")) {
                const ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                if (ty == .long) try code.l2i() else if (ty == .double) try code.d2i();
                return .int;
            } else if (std.mem.eql(u8, ma.member.name, "toLong")) {
                const ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                if (ty.isIntegralOrBool()) try code.i2l() else if (ty == .double) try code.d2l();
                return .long;
            } else if (std.mem.eql(u8, ma.member.name, "toIntOrNull")) {
                self.needs_to_int_or_null = true;
                _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                const m = try cf.cp.addMethodref(self.current_facade_name, "$k3_toIntOrNull", "(Ljava/lang/String;)Ljava/lang/Integer;");
                try code.invokestaticRet(m, 1, 1);
                return .{ .object = "Ljava/lang/Integer;" };
            } else if (std.mem.eql(u8, ma.member.name, "toLongOrNull")) {
                self.needs_to_long_or_null = true;
                _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                const m = try cf.cp.addMethodref(self.current_facade_name, "$k3_toLongOrNull", "(Ljava/lang/String;)Ljava/lang/Long;");
                try code.invokestaticRet(m, 1, 1);
                return .{ .object = "Ljava/lang/Long;" };
            } else if (std.mem.eql(u8, ma.member.name, "toString")) {
                const ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                switch (ty) {
                    .long => try code.invokestaticRet(try cf.cp.addMethodref("java/lang/Long", "toString", "(J)Ljava/lang/String;"), 2, 1),
                    .int => try code.invokestaticRet(try cf.cp.addMethodref("java/lang/Integer", "toString", "(I)Ljava/lang/String;"), 1, 1),
                    .double => try code.invokestaticRet(try cf.cp.addMethodref("java/lang/Double", "toString", "(D)Ljava/lang/String;"), 2, 1),
                    .boolean => try code.invokestaticRet(try cf.cp.addMethodref("java/lang/Boolean", "toString", "(Z)Ljava/lang/String;"), 1, 1),
                    else => try code.invokevirtualRet(try cf.cp.addMethodref("java/lang/Object", "toString", "()Ljava/lang/String;"), 0, 1),
                }
                return .{ .object = "Ljava/lang/String;" };
            } else if (std.mem.eql(u8, ma.member.name, "add")) {
                _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                if (args.len > 0) {
                    const aty = try self.compileExpression(args[0].value, code, cf, locals, next_slot, break_targets);
                    _ = try emitBox(aty, code, cf);
                } else {
                    try code.aconstNull();
                }
                const add_m = try cf.cp.addInterfaceMethodref("java/util/List", "add", "(Ljava/lang/Object;)Z");
                try code.invokeinterfaceRet(add_m, 1, 1);
                return .boolean;
            } else if ((std.mem.eql(u8, ma.member.name, "map") or std.mem.eql(u8, ma.member.name, "filter")) and trailing_lambda != null) {
                const elem_hint: ?JvmType = if (ma.target.* == .identifier) self.list_elem_types.get(ma.target.identifier.name) else null;
                _ = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                return self.compileInlineCollectionOp(ma.member.name, elem_hint, trailing_lambda.?, code, cf, locals, next_slot, break_targets);
            }

            // Extension function call
            if (self.functions.get(ma.member.name)) |sig| {
                if (sig.receiver_type) |rec_ty| {
                    const elem_hint: ?JvmType = if (ma.target.* == .identifier) self.list_elem_types.get(ma.target.identifier.name) else null;
                    const target_ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
                    try emitUnboxIfNeeded(target_ty, rec_ty, code, cf);
                    var total_slots = rec_ty.slots();

                    for (sig.param_types, 0..) |pty, idx| {
                        if (idx < args.len) {
                            const aty = try self.compileExpression(args[idx].value, code, cf, locals, next_slot, break_targets);
                            try emitUnboxIfNeeded(aty, pty, code, cf);
                        } else if (sig.param_types.len > 0 and idx == sig.param_types.len - 1 and trailing_lambda != null) {
                            try self.compileLambdaObject(trailing_lambda.?, elem_hint, code, cf);
                        } else if (idx < sig.param_defaults.len and sig.param_defaults[idx] != null) {
                            const dty = try self.compileExpression(sig.param_defaults[idx].?, code, cf, locals, next_slot, break_targets);
                            try emitUnboxIfNeeded(dty, pty, code, cf);
                        } else {
                            try code.aconstNull();
                        }
                        total_slots += pty.slots();
                    }

                    const p_desc = try self.buildParamDesc(sig.param_types);
                    const m_desc = try std.fmt.allocPrint(self.alloc, "({s}{s}){s}", .{ rec_ty.descriptor(), p_desc, sig.return_type.descriptor() });
                    const m_ref = try cf.cp.addMethodref(self.current_facade_name, ma.member.name, m_desc);
                    try code.invokestaticRet(m_ref, total_slots, sig.return_type.slots());
                    self.last_elem_type = elem_hint;
                    return sig.return_type;
                }
            }

            // Class or interface instance method call
            const target_ty = try self.compileExpression(ma.target, code, cf, locals, next_slot, break_targets);
            if (target_ty == .object) {
                const internal = trimObjDesc(target_ty.object);
                const simple = if (std.mem.lastIndexOfScalar(u8, internal, '/')) |s| internal[s + 1 ..] else internal;
                if (self.class_infos.get(simple)) |cinfo| {
                    if (cinfo.methods.get(ma.member.name)) |sig| {
                        var arg_slots: u16 = 0;
                        for (sig.param_types, 0..) |pty, idx| {
                            if (idx < args.len) {
                                const aty = try self.compileExpression(args[idx].value, code, cf, locals, next_slot, break_targets);
                                try emitUnboxIfNeeded(aty, pty, code, cf);
                            } else if (idx < sig.param_defaults.len and sig.param_defaults[idx] != null) {
                                const dty = try self.compileExpression(sig.param_defaults[idx].?, code, cf, locals, next_slot, break_targets);
                                try emitUnboxIfNeeded(dty, pty, code, cf);
                            }
                            arg_slots += pty.slots();
                        }
                        const p_desc = try self.buildParamDesc(sig.param_types);
                        const m_desc = try std.fmt.allocPrint(self.alloc, "({s}){s}", .{ p_desc, sig.return_type.descriptor() });
                        if (cinfo.is_interface) {
                            const m_ref = try cf.cp.addInterfaceMethodref(cinfo.internal_name, ma.member.name, m_desc);
                            try code.invokeinterfaceRet(m_ref, arg_slots, sig.return_type.slots());
                        } else {
                            const m_ref = try cf.cp.addMethodref(cinfo.internal_name, ma.member.name, m_desc);
                            try code.invokevirtualRet(m_ref, arg_slots, sig.return_type.slots());
                        }
                        return sig.return_type;
                    }
                }
            }
        }

        try code.aconstNull();
        return .{ .object = "Ljava/lang/Object;" };
    }

    fn compileInlineCollectionOp(
        self: *Codegen,
        op_name: []const u8,
        elem_hint: ?JvmType,
        lambda_expr: *const ast.Expression,
        code: *CodeBuilder,
        cf: *ClassFile,
        locals: *LocalMap,
        next_slot: *u16,
        break_targets: *std.ArrayList(usize),
    ) anyerror!JvmType {
        const iter_cls = try cf.cp.addClass("java/lang/Iterable");
        try code.checkcast(iter_cls);
        const iter_m = try cf.cp.addInterfaceMethodref("java/lang/Iterable", "iterator", "()Ljava/util/Iterator;");
        try code.invokeinterfaceRet(iter_m, 0, 1);
        const iter_slot = next_slot.*;
        next_slot.* += 1;
        try code.astore(iter_slot);

        const al_cls = try cf.cp.addClass("java/util/ArrayList");
        try code.newInstance(al_cls);
        try code.dup();
        const al_init = try cf.cp.addMethodref("java/util/ArrayList", "<init>", "()V");
        try code.invokespecial(al_init, 0);
        const res_slot = next_slot.*;
        next_slot.* += 1;
        try code.astore(res_slot);

        const item_ty = elem_hint orelse JvmType{ .object = "Ljava/lang/Object;" };
        const param_name = if (lambda_expr.* == .lambda and lambda_expr.lambda.params.len > 0)
            lambda_expr.lambda.params[0].name
        else
            "it";

        const loop_start = code.bytes.items.len;
        try code.aload(iter_slot);
        const has_next_m = try cf.cp.addInterfaceMethodref("java/util/Iterator", "hasNext", "()Z");
        try code.invokeinterfaceRet(has_next_m, 0, 1);
        const exit_jump = try code.emitIfeq();

        try code.aload(iter_slot);
        const next_m = try cf.cp.addInterfaceMethodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
        try code.invokeinterfaceRet(next_m, 0, 1);
        try emitUnboxIfNeeded(.{ .object = "Ljava/lang/Object;" }, item_ty, code, cf);
        const item_slot = next_slot.*;
        next_slot.* += item_ty.slots();
        try item_ty.emitStore(code, item_slot);

        var lambda_locals = try locals.clone(self.alloc);
        try lambda_locals.put(self.alloc, param_name, .{ .slot = item_slot, .ty = item_ty });
        var lambda_next = next_slot.*;

        if (std.mem.eql(u8, op_name, "map")) {
            try code.aload(res_slot);
            const mapped_ty = try self.compileExpression(lambda_expr, code, cf, &lambda_locals, &lambda_next, break_targets);
            _ = try emitBox(mapped_ty, code, cf);
            const add_m = try cf.cp.addMethodref("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z");
            try code.invokevirtualRet(add_m, 1, 1);
            try code.pop();
            self.last_elem_type = mapped_ty;
        } else {
            _ = try self.compileExpression(lambda_expr, code, cf, &lambda_locals, &lambda_next, break_targets);
            const skip_add = try code.emitIfeq();
            try code.aload(res_slot);
            try item_ty.emitLoad(code, item_slot);
            _ = try emitBox(item_ty, code, cf);
            const add_m = try cf.cp.addMethodref("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z");
            try code.invokevirtualRet(add_m, 1, 1);
            try code.pop();
            code.patchJump(skip_add);
            self.last_elem_type = elem_hint;
        }
        next_slot.* = @max(next_slot.*, lambda_next);

        try code.emitGotoTarget(loop_start);
        code.patchJump(exit_jump);
        try code.aload(res_slot);
        return .{ .object = "Ljava/util/List;" };
    }

    fn compileLambdaObject(self: *Codegen, lambda_expr: *const ast.Expression, elem_hint: ?JvmType, code: *CodeBuilder, cf: *ClassFile) !void {
        const lambda_class_name = try std.fmt.allocPrint(self.alloc, "{s}$lambda${d}", .{ self.current_facade_name, self.lambda_counter });
        self.lambda_counter += 1;

        var lcf = try ClassFile.init(self.alloc, lambda_class_name, "java/lang/Object");
        try lcf.addInterface("java/util/function/Function");

        var init_code = CodeBuilder.init(self.alloc);
        try init_code.aload(0);
        const obj_init = try lcf.cp.addMethodref("java/lang/Object", "<init>", "()V");
        try init_code.invokespecial(obj_init, 0);
        try init_code.returnVoid();
        try lcf.addMethod(0x0001, "<init>", "()V", CodeAttr.init(1, 1, try init_code.bytes.toOwnedSlice(self.alloc)));

        var apply_code = CodeBuilder.init(self.alloc);
        var l_locals: LocalMap = .empty;
        var l_next_slot: u16 = 2;

        const param_name = if (lambda_expr.* == .lambda and lambda_expr.lambda.params.len > 0)
            lambda_expr.lambda.params[0].name
        else
            "it";

        if (elem_hint) |hint| {
            try apply_code.aload(1);
            try emitUnboxIfNeeded(.{ .object = "Ljava/lang/Object;" }, hint, &apply_code, &lcf);
            const typed_slot = l_next_slot;
            l_next_slot += hint.slots();
            try hint.emitStore(&apply_code, typed_slot);
            try l_locals.put(self.alloc, param_name, .{ .slot = typed_slot, .ty = hint });
        } else {
            try l_locals.put(self.alloc, param_name, .{ .slot = 1, .ty = .{ .object = "Ljava/lang/Object;" } });
        }

        var dummy_breaks: std.ArrayList(usize) = .empty;
        const prev_cls = self.current_class_info;
        self.current_class_info = null;
        const ret_ty = try self.compileExpression(lambda_expr, &apply_code, &lcf, &l_locals, &l_next_slot, &dummy_breaks);
        self.current_class_info = prev_cls;
        _ = try emitBox(ret_ty, &apply_code, &lcf);
        try apply_code.areturn();

        try lcf.addMethod(0x0001, "apply", "(Ljava/lang/Object;)Ljava/lang/Object;", CodeAttr.init(@max(apply_code.max_stack, 4), @max(@max(apply_code.max_locals, l_next_slot), 2), try apply_code.bytes.toOwnedSlice(self.alloc)));
        try self.classes.append(self.alloc, .{ .name = lambda_class_name, .cf = lcf });

        const c_idx = try cf.cp.addClass(lambda_class_name);
        try code.newInstance(c_idx);
        try code.dup();
        const ctor = try cf.cp.addMethodref(lambda_class_name, "<init>", "()V");
        try code.invokespecial(ctor, 0);
    }
};

fn emitLongConst(code: *CodeBuilder, cf: *ClassFile, val: i64) !void {
    if (val == 0) {
        try code.lconst0();
    } else if (val == 1) {
        try code.lconst1();
    } else {
        const idx = try cf.cp.addLong(val);
        try code.ldc2W(idx);
    }
}

fn emitBoolResult(code: *CodeBuilder, true_jump: usize) !void {
    try code.iconst(0);
    const end_j = try code.emitGoto();
    code.patchJump(true_jump);
    try code.iconst(1);
    code.patchJump(end_j);
}

fn exprAlwaysDiverges(expr: *const ast.Expression) bool {
    return switch (expr.*) {
        .return_expr => true,
        .call => |c| c.callee.* == .identifier and std.mem.eql(u8, c.callee.identifier.name, "error"),
        else => false,
    };
}

fn qualifiedChain(alloc: std.mem.Allocator, expr: *const ast.Expression) !?[]const u8 {
    return switch (expr.*) {
        .identifier => |id| id.name,
        .member_access => |ma| blk: {
            const left = (try qualifiedChain(alloc, ma.target)) orelse break :blk null;
            break :blk try std.fmt.allocPrint(alloc, "{s}.{s}", .{ left, ma.member.name });
        },
        else => null,
    };
}

fn sbAppendDesc(ty: JvmType) struct { desc: []const u8, slots: u16 } {
    return switch (ty) {
        .int => .{ .desc = "(I)Ljava/lang/StringBuilder;", .slots = 1 },
        .boolean => .{ .desc = "(Z)Ljava/lang/StringBuilder;", .slots = 1 },
        .long => .{ .desc = "(J)Ljava/lang/StringBuilder;", .slots = 2 },
        .double => .{ .desc = "(D)Ljava/lang/StringBuilder;", .slots = 2 },
        .float => .{ .desc = "(F)Ljava/lang/StringBuilder;", .slots = 1 },
        .object => |d| if (std.mem.eql(u8, d, "Ljava/lang/String;"))
            .{ .desc = "(Ljava/lang/String;)Ljava/lang/StringBuilder;", .slots = 1 }
        else
            .{ .desc = "(Ljava/lang/Object;)Ljava/lang/StringBuilder;", .slots = 1 },
        .void => .{ .desc = "(Ljava/lang/Object;)Ljava/lang/StringBuilder;", .slots = 1 },
    };
}

fn emitSafeParseHelper(alloc: std.mem.Allocator, cf: *ClassFile, fn_name: []const u8, wrapper_cls: []const u8, wrapper_desc: []const u8) !void {
    var code = CodeBuilder.init(alloc);
    const start_pc: u16 = @intCast(code.bytes.items.len);
    try code.aload(0);
    const val_desc = try std.fmt.allocPrint(alloc, "(Ljava/lang/String;){s}", .{wrapper_desc});
    const value_of = try cf.cp.addMethodref(wrapper_cls, "valueOf", val_desc);
    try code.invokestaticRet(value_of, 1, 1);
    try code.areturn();
    const end_pc: u16 = @intCast(code.bytes.items.len);
    const handler_pc: u16 = @intCast(code.bytes.items.len);
    try code.astore(1);
    try code.aconstNull();
    try code.areturn();

    const nfe_idx = try cf.cp.addClass("java/lang/NumberFormatException");
    var attr = CodeAttr.init(2, 2, try code.bytes.toOwnedSlice(alloc));
    try attr.exception_table.append(alloc, .{
        .start_pc = start_pc,
        .end_pc = end_pc,
        .handler_pc = handler_pc,
        .catch_type = nfe_idx,
    });
    try cf.addMethod(0x000A, fn_name, val_desc, attr);
}

fn capitalizeFirst(alloc: std.mem.Allocator, s: []const u8) ![]const u8 {
    if (s.len == 0) return "";
    if (s[0] >= 'a' and s[0] <= 'z') {
        var buf = try alloc.dupe(u8, s);
        buf[0] = s[0] - 32;
        return buf;
    }
    return s;
}
