const std = @import("std");
const syntax = @import("syntax");
const ast = syntax.ast;
const Span = syntax.Span;
const ct = @import("cone_types.zig");
const ConeKotlinType = ct.ConeKotlinType;
const ConeNullability = ct.ConeNullability;
const ConeProjection = ct.ConeProjection;
const DfaState = @import("dfa.zig").DfaState;
const diag_mod = @import("diagnostics.zig");
const Diagnostic = diag_mod.Diagnostic;
const symbols = @import("symbols.zig");
const Scope = symbols.Scope;
const ClassSymbol = symbols.ClassSymbol;
const FunctionSymbol = symbols.FunctionSymbol;
const PropertySymbol = symbols.PropertySymbol;
const VariableSymbol = symbols.VariableSymbol;

pub const FirResolvePhase = enum {
    raw_fir,
    imports,
    compiler_required_annotations,
    companion_generation,
    super_types,
    sealed_class_inheritors,
    types,
    status,
    expect_actual_matching,
    contracts,
    implicit_types_body_resolve,
    constant_evaluation,
    annotation_arguments,
    body_resolve,
    checkers,
};

pub const IndexedDiagnostic = struct {
    file_index: usize,
    diagnostic: Diagnostic,
};

pub const Resolver = struct {
    alloc: std.mem.Allocator,
    root_scope: Scope,
    diagnostics: std.ArrayList(Diagnostic),
    dfa: DfaState,
    phase: FirResolvePhase,
    current_return_type: ?ConeKotlinType,
    in_suspend_context: bool,
    current_class_type: ?ConeKotlinType,

    pub fn init(alloc: std.mem.Allocator) !Resolver {
        return .{
            .alloc = alloc,
            .root_scope = try Scope.root(alloc),
            .diagnostics = .empty,
            .dfa = DfaState.init(),
            .phase = .raw_fir,
            .current_return_type = null,
            .in_suspend_context = false,
            .current_class_type = null,
        };
    }

    pub fn resolveFile(self: *Resolver, file: *const ast.KtFile) !void {
        _ = try self.resolveFiles(&.{file});
    }

    fn containsModifier(mods: []const ast.Modifier, target: ast.Modifier) bool {
        for (mods) |m| if (m == target) return true;
        return false;
    }

    pub fn resolveFiles(self: *Resolver, files: []const *const ast.KtFile) ![]IndexedDiagnostic {
        var project_scope = Scope.withParent(self.alloc, &self.root_scope);
        var indexed_diags: std.ArrayList(IndexedDiagnostic) = .empty;

        self.phase = .types;
        var seen_classes: std.StringHashMapUnmanaged(void) = .empty;
        var seen_props: std.StringHashMapUnmanaged(void) = .empty;
        var seen_fns: std.StringHashMapUnmanaged(void) = .empty;

        for (files, 0..) |file, file_idx| {
            const start_idx = self.diagnostics.items.len;
            try self.registerKnownImports(file.imports, &project_scope);

            for (file.declarations) |decl| {
                switch (decl) {
                    .function => |f| {
                        const return_type = if (f.return_type) |rt|
                            try self.convertTypeRef(rt, &project_scope)
                        else
                            ConeKotlinType.unitType();

                        var value_params: std.ArrayList(symbols.NamedTypePair) = try .initCapacity(self.alloc, f.value_params.len);
                        var sig_buf = std.Io.Writer.Allocating.init(self.alloc);
                        var required_params: usize = 0;
                        var has_default = false;
                        for (f.value_params, 0..) |p, pi| {
                            const ty = try self.convertTypeRef(p.type_ref, &project_scope);
                            if (pi > 0) try sig_buf.writer.writeByte(',');
                            try ty.format(&sig_buf.writer);
                            try value_params.append(self.alloc, .{ .name = p.name.name, .ty = ty });
                            if (p.default_value != null) {
                                has_default = true;
                            } else if (!has_default) {
                                required_params += 1;
                            }
                        }

                        const receiver_type: ?ConeKotlinType = if (f.receiver_type) |rt|
                            try self.convertTypeRef(rt, &project_scope)
                        else
                            null;

                        const fn_scope_key: usize = if (std.mem.eql(u8, f.name.name, "main")) file_idx else 0;
                        const rec_str = if (receiver_type) |r| try r.display(self.alloc) else "";
                        const fn_key = try std.fmt.allocPrint(self.alloc, "{d}:{s}.{s}({s})", .{ fn_scope_key, rec_str, f.name.name, sig_buf.written() });
                        if ((try seen_fns.fetchPut(self.alloc, fn_key, {})) != null) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .duplicate_declaration = f.name.name }, f.name.span));
                        }

                        var tp_names: std.ArrayList([]const u8) = try .initCapacity(self.alloc, f.type_params.len);
                        for (f.type_params) |tp| try tp_names.append(self.alloc, tp.name);

                        const func_sym = FunctionSymbol{
                            .name = f.name.name,
                            .type_params = try tp_names.toOwnedSlice(self.alloc),
                            .receiver_type = receiver_type,
                            .value_params = try value_params.toOwnedSlice(self.alloc),
                            .required_params = required_params,
                            .is_vararg = false,
                            .is_suspend = containsModifier(f.modifiers, .Suspend),
                            .has_body = f.body != null,
                            .return_type = return_type,
                            .modifiers = f.modifiers,
                        };

                        if (receiver_type) |rec| {
                            if (rec == .class_like) {
                                const rec_name = rec.class_like.name;
                                const short = if (std.mem.lastIndexOfScalar(u8, rec_name, '.')) |d| rec_name[d + 1 ..] else rec_name;
                                if (project_scope.classes.getPtr(short)) |cls| {
                                    try cls.addMethod(self.alloc, func_sym);
                                } else if (self.root_scope.findClass(short)) |parent_cls| {
                                    var cloned = parent_cls;
                                    try cloned.addMethod(self.alloc, func_sym);
                                    try project_scope.insertClass(cloned);
                                }
                            }
                        }

                        try project_scope.insertFunction(func_sym);
                    },
                    .property => |p| {
                        if ((try seen_props.fetchPut(self.alloc, p.name.name, {})) != null) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .duplicate_declaration = p.name.name }, p.name.span));
                        }
                        const prop_type = if (p.type_ref) |tr|
                            try self.convertTypeRef(tr, &project_scope)
                        else
                            ConeKotlinType.unknown;
                        try project_scope.insertVariable(.{
                            .name = p.name.name,
                            .var_type = prop_type,
                            .is_var = p.is_var,
                        });
                    },
                    .class => |c| {
                        if ((try seen_classes.fetchPut(self.alloc, c.name.name, {})) != null) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .duplicate_declaration = c.name.name }, c.name.span));
                        }
                        var super_types: std.ArrayList(ConeKotlinType) = .empty;
                        for (c.super_types) |s| {
                            try super_types.append(self.alloc, try self.convertTypeRef(s.type_ref, &project_scope));
                        }

                        var primary_params: std.ArrayList(symbols.PrimaryParamInfo) = .empty;
                        var props: std.StringHashMapUnmanaged(PropertySymbol) = .empty;
                        if (c.primary_constructor_params) |params| {
                            for (params) |p| {
                                const ty = try self.convertTypeRef(p.type_ref, &project_scope);
                                try primary_params.append(self.alloc, .{
                                    .name = p.name.name,
                                    .ty = ty,
                                    .has_default = p.default_value != null,
                                });
                                try props.put(self.alloc, p.name.name, .{
                                    .name = p.name.name,
                                    .prop_type = ty,
                                    .is_var = p.is_var,
                                    .modifiers = &.{},
                                });
                            }
                        }

                        var cls_sym = ClassSymbol{
                            .name = c.name.name,
                            .kind = c.kind,
                            .super_types = try super_types.toOwnedSlice(self.alloc),
                            .primary_params = try primary_params.toOwnedSlice(self.alloc),
                            .methods = .empty,
                            .properties = props,
                            .modifiers = c.modifiers,
                        };

                        for (c.declarations) |inner| {
                            switch (inner) {
                                .function => |f| {
                                    const ret = if (f.return_type) |rt|
                                        try self.convertTypeRef(rt, &project_scope)
                                    else
                                        ConeKotlinType.unitType();
                                    var params: std.ArrayList(symbols.NamedTypePair) = try .initCapacity(self.alloc, f.value_params.len);
                                    var req: usize = 0;
                                    var seen_def = false;
                                    for (f.value_params) |p| {
                                        try params.append(self.alloc, .{
                                            .name = p.name.name,
                                            .ty = try self.convertTypeRef(p.type_ref, &project_scope),
                                        });
                                        if (p.default_value != null) {
                                            seen_def = true;
                                        } else if (!seen_def) {
                                            req += 1;
                                        }
                                    }
                                    var tps: std.ArrayList([]const u8) = try .initCapacity(self.alloc, f.type_params.len);
                                    for (f.type_params) |tp| try tps.append(self.alloc, tp.name);
                                    try cls_sym.addMethod(self.alloc, .{
                                        .name = f.name.name,
                                        .type_params = try tps.toOwnedSlice(self.alloc),
                                        .receiver_type = null,
                                        .value_params = try params.toOwnedSlice(self.alloc),
                                        .required_params = req,
                                        .is_vararg = false,
                                        .is_suspend = containsModifier(f.modifiers, .Suspend),
                                        .has_body = f.body != null,
                                        .return_type = ret,
                                        .modifiers = f.modifiers,
                                    });
                                },
                                .property => |p| {
                                    const ptype = if (p.type_ref) |tr|
                                        try self.convertTypeRef(tr, &project_scope)
                                    else
                                        ConeKotlinType.unknown;
                                    try cls_sym.properties.put(self.alloc, p.name.name, .{
                                        .name = p.name.name,
                                        .prop_type = ptype,
                                        .is_var = p.is_var,
                                        .modifiers = p.modifiers,
                                    });
                                },
                                .class => {},
                            }
                        }

                        try project_scope.insertClass(cls_sym);
                    },
                }
            }

            for (self.diagnostics.items[start_idx..]) |diag| {
                try indexed_diags.append(self.alloc, .{ .file_index = file_idx, .diagnostic = diag });
            }
        }

        // Phase 2 & 3: BodyResolve + Checkers
        for (files, 0..) |file, file_idx| {
            const start_idx = self.diagnostics.items.len;
            self.phase = .body_resolve;
            for (file.declarations) |decl| {
                try self.resolveDeclaration(decl, &project_scope);
            }

            self.phase = .checkers;
            for (file.declarations) |decl| {
                if (decl == .class) {
                    const c = decl.class;
                    if (c.kind != .interface and !containsModifier(c.modifiers, .Abstract)) {
                        if (project_scope.findClass(c.name.name)) |cls_sym| {
                            for (cls_sym.super_types) |sup| {
                                if (sup == .class_like) {
                                    const sup_name = sup.class_like.name;
                                    const short = if (std.mem.lastIndexOfScalar(u8, sup_name, '.')) |d| sup_name[d + 1 ..] else sup_name;
                                    if (project_scope.findClass(short)) |iface_sym| {
                                        if (iface_sym.kind == .interface) {
                                            var it = iface_sym.methods.iterator();
                                            while (it.next()) |entry| {
                                                var has_abstract = false;
                                                for (entry.value_ptr.items) |m| {
                                                    if (!m.has_body) {
                                                        has_abstract = true;
                                                        break;
                                                    }
                                                }
                                                if (has_abstract and !cls_sym.methods.contains(entry.key_ptr.*)) {
                                                    try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                                        .abstract_member_not_implemented = .{
                                                            .class_name = c.name.name,
                                                            .member = entry.key_ptr.*,
                                                        },
                                                    }, c.name.span));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            for (self.diagnostics.items[start_idx..]) |diag| {
                try indexed_diags.append(self.alloc, .{ .file_index = file_idx, .diagnostic = diag });
            }
        }

        return try indexed_diags.toOwnedSlice(self.alloc);
    }

    fn mkRtFn(self: *Resolver, fname: []const u8, req: usize, total: usize, ret: ConeKotlinType) !FunctionSymbol {
        const params = try self.alloc.alloc(symbols.NamedTypePair, total);
        for (params, 0..) |*slot, i| {
            slot.* = .{ .name = try std.fmt.allocPrint(self.alloc, "p{d}", .{i}), .ty = ConeKotlinType.any(true) };
        }
        return .{
            .name = fname,
            .type_params = &.{},
            .receiver_type = null,
            .value_params = params,
            .required_params = req,
            .is_vararg = false,
            .is_suspend = false,
            .has_body = true,
            .return_type = ret,
            .modifiers = &.{},
        };
    }

    fn insertRtClass(self: *Resolver, scope: *Scope, name: []const u8) !void {
        var cls = ClassSymbol.initEmpty(name, .class);
        cls.super_types = try self.alloc.dupe(ConeKotlinType, &.{ConeKotlinType.any(false)});
        const timed_ty = ConeKotlinType{ .class_like = .{ .name = "k3.runtime.TimedResult", .type_arguments = &.{}, .nullability = .not_null } };
        const list_ty = ConeKotlinType{ .class_like = .{ .name = "kotlin.collections.List", .type_arguments = &.{}, .nullability = .not_null } };
        const resp_ty = ConeKotlinType{ .class_like = .{ .name = "k3.runtime.HttpResponseData", .type_arguments = &.{}, .nullability = .not_null } };
        const cmd_ty = ConeKotlinType{ .class_like = .{ .name = "k3.runtime.CommandOutput", .type_arguments = &.{}, .nullability = .not_null } };

        if (std.mem.eql(u8, name, "K3Env")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("get", 1, 2, ConeKotlinType.stringType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("int", 2, 2, ConeKotlinType.intType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("requirePositiveInt", 2, 2, ConeKotlinType.intType()));
        } else if (std.mem.eql(u8, name, "K3Time")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("measure", 1, 1, timed_ty));
            try cls.addMethod(self.alloc, try self.mkRtFn("formatMs", 1, 1, ConeKotlinType.stringType()));
        } else if (std.mem.eql(u8, name, "K3Fs")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("readText", 1, 1, ConeKotlinType.stringType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("writeText", 2, 2, ConeKotlinType.unitType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("exists", 1, 1, ConeKotlinType.booleanType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("listFiles", 1, 1, list_ty));
        } else if (std.mem.eql(u8, name, "K3Process")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("exec", 1, 2, cmd_ty));
        } else if (std.mem.eql(u8, name, "K3Http")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("get", 1, 1, resp_ty));
            try cls.addMethod(self.alloc, try self.mkRtFn("post", 2, 3, resp_ty));
        } else if (std.mem.eql(u8, name, "K3Async")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("parallel", 1, 1, list_ty));
        } else if (std.mem.eql(u8, name, "K3Json")) {
            try cls.addMethod(self.alloc, try self.mkRtFn("stringify", 1, 1, ConeKotlinType.stringType()));
            try cls.addMethod(self.alloc, try self.mkRtFn("parse", 1, 1, ConeKotlinType.any(true)));
        } else if (std.mem.eql(u8, name, "TimedResult")) {
            try cls.properties.put(self.alloc, "value", .{ .name = "value", .prop_type = ConeKotlinType.any(true), .is_var = false, .modifiers = &.{} });
            try cls.properties.put(self.alloc, "elapsedMs", .{ .name = "elapsedMs", .prop_type = ConeKotlinType.doubleType(), .is_var = false, .modifiers = &.{} });
        } else if (std.mem.eql(u8, name, "CommandOutput")) {
            try cls.properties.put(self.alloc, "exitCode", .{ .name = "exitCode", .prop_type = ConeKotlinType.intType(), .is_var = false, .modifiers = &.{} });
            try cls.properties.put(self.alloc, "stdout", .{ .name = "stdout", .prop_type = ConeKotlinType.stringType(), .is_var = false, .modifiers = &.{} });
            try cls.properties.put(self.alloc, "stderr", .{ .name = "stderr", .prop_type = ConeKotlinType.stringType(), .is_var = false, .modifiers = &.{} });
        } else if (std.mem.eql(u8, name, "HttpResponseData")) {
            try cls.properties.put(self.alloc, "status", .{ .name = "status", .prop_type = ConeKotlinType.intType(), .is_var = false, .modifiers = &.{} });
            try cls.properties.put(self.alloc, "body", .{ .name = "body", .prop_type = ConeKotlinType.stringType(), .is_var = false, .modifiers = &.{} });
        } else {
            return;
        }
        try scope.insertClass(cls);
    }

    fn insertTestFn(self: *Resolver, scope: *Scope, name: []const u8) !void {
        const counts: struct { req: usize, total: usize } = if (std.mem.eql(u8, name, "test"))
            .{ .req = 2, .total = 2 }
        else if (std.mem.eql(u8, name, "runTests"))
            .{ .req = 1, .total = 2 }
        else if (std.mem.eql(u8, name, "expectEquals"))
            .{ .req = 2, .total = 3 }
        else if (std.mem.eql(u8, name, "expectTrue"))
            .{ .req = 1, .total = 2 }
        else if (std.mem.eql(u8, name, "expectThrows"))
            .{ .req = 1, .total = 1 }
        else
            return;
        try scope.insertFunction(try self.mkRtFn(name, counts.req, counts.total, ConeKotlinType.unitType()));
    }

    fn registerKnownImports(self: *Resolver, imports: []const ast.ImportDirective, scope: *Scope) !void {
        const rt_names = [_][]const u8{
            "K3Env", "K3Time", "K3Fs", "K3Process", "K3Http", "K3Async", "K3Json", "TimedResult", "CommandOutput", "HttpResponseData",
        };
        const test_names = [_][]const u8{
            "test", "runTests", "expectEquals", "expectTrue", "expectThrows",
        };
        for (imports) |imp| {
            const fq = try imp.path.toString(self.alloc);
            if (std.mem.eql(u8, fq, "k3.runtime") and imp.is_star) {
                for (rt_names) |n| try self.insertRtClass(scope, n);
            } else if (std.mem.startsWith(u8, fq, "k3.runtime.")) {
                try self.insertRtClass(scope, fq["k3.runtime.".len..]);
            } else if (std.mem.eql(u8, fq, "k3.test") and imp.is_star) {
                for (test_names) |n| try self.insertTestFn(scope, n);
            } else if (std.mem.startsWith(u8, fq, "k3.test.")) {
                try self.insertTestFn(scope, fq["k3.test.".len..]);
            }
        }
    }

    pub fn resolveDeclaration(self: *Resolver, decl: ast.Declaration, scope: *Scope) anyerror!void {
        switch (decl) {
            .function => |f| {
                var fn_scope = Scope.withParent(self.alloc, scope);
                if (f.receiver_type) |rec| {
                    try fn_scope.insertVariable(.{
                        .name = "this",
                        .var_type = try self.convertTypeRef(rec, scope),
                        .is_var = false,
                    });
                } else if (self.current_class_type) |cls_ty| {
                    try fn_scope.insertVariable(.{
                        .name = "this",
                        .var_type = cls_ty,
                        .is_var = false,
                    });
                }

                for (f.value_params) |p| {
                    try fn_scope.insertVariable(.{
                        .name = p.name.name,
                        .var_type = try self.convertTypeRef(p.type_ref, scope),
                        .is_var = false,
                    });
                }

                const expected_return = if (f.return_type) |rt|
                    try self.convertTypeRef(rt, scope)
                else
                    ConeKotlinType.unitType();

                const prev_ret = self.current_return_type;
                self.current_return_type = expected_return;
                const prev_suspend = self.in_suspend_context;
                self.in_suspend_context = containsModifier(f.modifiers, .Suspend);

                if (f.body) |body| {
                    switch (body) {
                        .block => |stmts| {
                            var block_scope = Scope.withParent(self.alloc, &fn_scope);
                            for (stmts) |stmt| {
                                _ = try self.resolveStatement(stmt, &block_scope);
                            }
                        },
                        .expression => |expr| {
                            const expr_type = try self.resolveExpression(expr, &fn_scope);
                            if (f.return_type != null and !expr_type.isSubtypeOf(expected_return)) {
                                try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                    .type_mismatch = .{
                                        .expected = try expected_return.display(self.alloc),
                                        .actual = try expr_type.display(self.alloc),
                                    },
                                }, expr.span()));
                            }
                        },
                    }
                }

                self.current_return_type = prev_ret;
                self.in_suspend_context = prev_suspend;
            },
            .property => |p| {
                const expected_type: ?ConeKotlinType = if (p.type_ref) |tr|
                    try self.convertTypeRef(tr, scope)
                else
                    null;

                if (p.initializer) |init_expr| {
                    const init_type = try self.resolveExpression(init_expr, scope);
                    if (expected_type) |exp| {
                        if (!init_type.isSubtypeOf(exp)) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                .type_mismatch = .{
                                    .expected = try exp.display(self.alloc),
                                    .actual = try init_type.display(self.alloc),
                                },
                            }, init_expr.span()));
                        }
                    }
                }
            },
            .class => |c| {
                var class_scope = Scope.withParent(self.alloc, scope);
                const prev_class = self.current_class_type;
                self.current_class_type = .{ .class_like = .{
                    .name = c.name.name,
                    .type_arguments = &.{},
                    .nullability = .not_null,
                } };

                if (c.primary_constructor_params) |params| {
                    for (params) |p| {
                        try class_scope.insertVariable(.{
                            .name = p.name.name,
                            .var_type = try self.convertTypeRef(p.type_ref, scope),
                            .is_var = p.is_var,
                        });
                    }
                }
                for (c.declarations) |inner| {
                    try self.resolveDeclaration(inner, &class_scope);
                }
                self.current_class_type = prev_class;
            },
        }
    }

    pub fn resolveStatement(self: *Resolver, stmt: ast.Statement, scope: *Scope) anyerror!ConeKotlinType {
        switch (stmt) {
            .declaration => |decl| {
                try self.resolveDeclaration(decl, scope);
                if (decl == .property) {
                    const p = decl.property;
                    if (scope.variables.contains(p.name.name)) {
                        try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .duplicate_declaration = p.name.name }, p.name.span));
                    }
                    const ty = if (p.type_ref) |tr|
                        try self.convertTypeRef(tr, scope)
                    else if (p.initializer) |init_expr|
                        try self.resolveExpression(init_expr, scope)
                    else
                        ConeKotlinType.unknown;

                    try scope.insertVariable(.{
                        .name = p.name.name,
                        .var_type = ty,
                        .is_var = p.is_var,
                    });
                }
                return ConeKotlinType.unitType();
            },
            .assignment => |a| {
                const target_type = try self.resolveExpression(a.target, scope);
                const value_type = try self.resolveExpression(a.value, scope);

                if (a.target.* == .identifier) {
                    const id = a.target.identifier;
                    if (scope.findVariable(id.name)) |var_sym| {
                        if (!var_sym.is_var) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .val_reassignment = id.name }, id.span));
                        }
                    }
                }

                if (!value_type.isSubtypeOf(target_type)) {
                    try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                        .type_mismatch = .{
                            .expected = try target_type.display(self.alloc),
                            .actual = try value_type.display(self.alloc),
                        },
                    }, a.value.span()));
                }
                return ConeKotlinType.unitType();
            },
            .expression => |expr| return self.resolveExpression(expr, scope),
        }
    }

    pub fn resolveExpression(self: *Resolver, expr: *const ast.Expression, scope: *Scope) anyerror!ConeKotlinType {
        switch (expr.*) {
            .integer_literal => return ConeKotlinType.intType(),
            .long_literal => return ConeKotlinType.longType(),
            .float_literal => return ConeKotlinType.doubleType(),
            .boolean_literal => return ConeKotlinType.booleanType(),
            .string_literal => return ConeKotlinType.stringType(),
            .string_template => |st| {
                for (st.parts) |part| _ = try self.resolveExpression(part, scope);
                return ConeKotlinType.stringType();
            },
            .null_literal => return ConeKotlinType.nothingType().makeNullable(),
            .this => {
                if (scope.findVariable("this")) |v| return v.var_type;
                return ConeKotlinType.any(false);
            },
            .super => return ConeKotlinType.any(false),
            .identifier => |id| {
                if (self.dfa.getSmartCast(id.name)) |smart_ty| return smart_ty;
                if (scope.findVariable(id.name)) |v| return v.var_type;
                if (scope.findClass(id.name)) |c| {
                    return .{ .class_like = .{ .name = c.name, .type_arguments = &.{}, .nullability = .not_null } };
                }
                if (scope.findFunction(id.name) != null) return ConeKotlinType.any(false);
                if (std.mem.eql(u8, id.name, "System") or std.mem.eql(u8, id.name, "Math") or
                    std.mem.eql(u8, id.name, "java") or std.mem.eql(u8, id.name, "require") or
                    std.mem.eql(u8, id.name, "error") or std.mem.eql(u8, id.name, "check") or
                    std.mem.eql(u8, id.name, "IntArray") or std.mem.eql(u8, id.name, "ByteArray") or
                    std.mem.eql(u8, id.name, "LongArray"))
                {
                    return .{ .class_like = .{ .name = id.name, .type_arguments = &.{}, .nullability = .not_null } };
                }
                try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .unresolved_reference = id.name }, id.span));
                return ConeKotlinType.unknown;
            },
            .binary => |b| {
                const left_type = try self.resolveExpression(b.left, scope);
                const right_type = try self.resolveExpression(b.right, scope);
                return switch (b.op) {
                    .add, .sub, .mul, .div, .mod => blk: {
                        if (left_type.eql(ConeKotlinType.stringType()) or right_type.eql(ConeKotlinType.stringType()))
                            break :blk ConeKotlinType.stringType()
                        else if (left_type.eql(ConeKotlinType.doubleType()) or right_type.eql(ConeKotlinType.doubleType()))
                            break :blk ConeKotlinType.doubleType()
                        else if (left_type.eql(ConeKotlinType.longType()) or right_type.eql(ConeKotlinType.longType()))
                            break :blk ConeKotlinType.longType()
                        else
                            break :blk ConeKotlinType.intType();
                    },
                    .eq, .not_eq, .identity_eq, .identity_not_eq, .less, .less_eq, .greater, .greater_eq, .and_op, .or_op, .in_op, .not_in, .is_op, .not_is => ConeKotlinType.booleanType(),
                    .elvis => blk: {
                        const non_null_left = left_type.makeNotNull();
                        if (right_type == .nothing) break :blk non_null_left;
                        if (right_type.isSubtypeOf(non_null_left)) break :blk non_null_left;
                        if (non_null_left.isSubtypeOf(right_type)) break :blk right_type;
                        break :blk ConeKotlinType.any(right_type.isNullable());
                    },
                    .range, .range_exclusive, .until, .down_to, .step => .{
                        .class_like = .{ .name = "kotlin.ranges.IntRange", .type_arguments = &.{}, .nullability = .not_null },
                    },
                    .shl, .shr, .ushr, .bit_and, .bit_or, .bit_xor, .infix => left_type,
                    .as_op, .as_safe => right_type,
                };
            },
            .unary => |u| {
                const inner_type = try self.resolveExpression(u.expr, scope);
                switch (u.op) {
                    .not => {
                        if (!inner_type.eql(ConeKotlinType.booleanType()) and inner_type != .unknown) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                .condition_must_be_boolean = try inner_type.display(self.alloc),
                            }, u.expr.span()));
                        }
                        return ConeKotlinType.booleanType();
                    },
                    .neg, .pos, .inc, .dec => return inner_type,
                }
            },
            .call => |c| {
                var arg_types: std.ArrayList(ConeKotlinType) = try .initCapacity(self.alloc, c.args.len);
                for (c.args) |arg| {
                    try arg_types.append(self.alloc, try self.resolveExpression(arg.value, scope));
                }
                if (c.trailing_lambda) |lambda| {
                    _ = try self.resolveExpression(lambda, scope);
                }
                const total_args = c.args.len + @as(usize, if (c.trailing_lambda != null) 1 else 0);

                if (c.callee.* == .identifier) {
                    const id = c.callee.identifier;
                    if (std.mem.eql(u8, id.name, "listOf") or std.mem.eql(u8, id.name, "mutableListOf")) {
                        const elem = if (c.type_args.len > 0)
                            try self.convertTypeRef(c.type_args[0], scope)
                        else if (arg_types.items.len > 0)
                            arg_types.items[0]
                        else
                            ConeKotlinType.any(true);
                        const cname: []const u8 = if (std.mem.eql(u8, id.name, "listOf")) "kotlin.collections.List" else "kotlin.collections.MutableList";
                        const projs = try self.alloc.alloc(ConeProjection, 1);
                        projs[0] = .{ .invariant = try elem.boxed(self.alloc) };
                        return .{ .class_like = .{ .name = cname, .type_arguments = projs, .nullability = .not_null } };
                    }

                    if (scope.findFunction(id.name)) |overloads| {
                        if (selectOverload(overloads, total_args)) |best| {
                            if (best.is_suspend and !self.in_suspend_context) {
                                try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .suspend_call_outside_coroutine = id.name }, c.span));
                            }
                            return best.return_type;
                        } else if (overloads.len > 0) {
                            const first = overloads[0];
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                .wrong_number_of_arguments = .{ .expected = first.value_params.len, .actual = total_args },
                            }, c.span));
                            return first.return_type;
                        }
                    } else if (scope.findClass(id.name)) |class_sym| {
                        var req: usize = 0;
                        for (class_sym.primary_params) |pp| {
                            if (!pp.has_default) req += 1;
                        }
                        const max = class_sym.primary_params.len;
                        if (class_sym.primary_params.len > 0 and (c.args.len < req or c.args.len > max)) {
                            try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                                .wrong_number_of_arguments = .{ .expected = max, .actual = c.args.len },
                            }, c.span));
                        }
                        return .{ .class_like = .{ .name = class_sym.name, .type_arguments = &.{}, .nullability = .not_null } };
                    } else if (std.mem.eql(u8, id.name, "require") or std.mem.eql(u8, id.name, "check")) {
                        return ConeKotlinType.unitType();
                    } else if (std.mem.eql(u8, id.name, "error")) {
                        return ConeKotlinType.nothingType();
                    } else if (std.mem.eql(u8, id.name, "IntArray")) {
                        return .{ .class_like = .{ .name = "kotlin.IntArray", .type_arguments = &.{}, .nullability = .not_null } };
                    } else if (std.mem.eql(u8, id.name, "ByteArray")) {
                        return .{ .class_like = .{ .name = "kotlin.ByteArray", .type_arguments = &.{}, .nullability = .not_null } };
                    } else if (scope.findVariable(id.name)) |var_sym| {
                        if (var_sym.var_type == .class_like) {
                            const cl = var_sym.var_type.class_like;
                            if (std.mem.eql(u8, cl.name, "kotlin.Function")) {
                                if (cl.type_arguments.len > 0 and cl.type_arguments[cl.type_arguments.len - 1] == .invariant) {
                                    return cl.type_arguments[cl.type_arguments.len - 1].invariant.*;
                                }
                                return ConeKotlinType.booleanType();
                            } else if (std.mem.indexOf(u8, cl.name, "Function") != null or std.mem.eql(u8, cl.name, "Boolean")) {
                                return ConeKotlinType.booleanType();
                            }
                        }
                        return var_sym.var_type;
                    } else {
                        try self.diagnostics.append(self.alloc, Diagnostic.err(.{ .unresolved_reference = id.name }, id.span));
                    }
                } else if (c.callee.* == .member_access) {
                    const ma = c.callee.member_access;
                    const target_type = try self.resolveExpression(ma.target, scope);
                    const mname = ma.member.name;
                    if (std.mem.eql(u8, mname, "toLong") or std.mem.eql(u8, mname, "nanoTime") or std.mem.eql(u8, mname, "floorDiv")) {
                        return ConeKotlinType.longType();
                    } else if (std.mem.eql(u8, mname, "toInt")) {
                        return ConeKotlinType.intType();
                    } else if (std.mem.eql(u8, mname, "toIntOrNull")) {
                        return .{ .class_like = .{ .name = "kotlin.Int", .type_arguments = &.{}, .nullability = .nullable } };
                    } else if (std.mem.eql(u8, mname, "toDouble")) {
                        return ConeKotlinType.doubleType();
                    } else if (std.mem.eql(u8, mname, "toString") or std.mem.eql(u8, mname, "format")) {
                        return ConeKotlinType.stringType();
                    } else if (std.mem.eql(u8, mname, "getenv")) {
                        return .{ .class_like = .{ .name = "kotlin.String", .type_arguments = &.{}, .nullability = .nullable } };
                    } else if (std.mem.eql(u8, mname, "toUInt")) {
                        return .{ .class_like = .{ .name = "kotlin.UInt", .type_arguments = &.{}, .nullability = .not_null } };
                    }
                    if (target_type == .class_like) {
                        const cname = target_type.class_like.name;
                        const short_name = if (std.mem.lastIndexOfScalar(u8, cname, '.')) |d| cname[d + 1 ..] else cname;
                        if (scope.findClass(short_name)) |cls_sym| {
                            if (cls_sym.methods.get(mname)) |funcs| {
                                if (funcs.items.len > 0) return funcs.items[0].return_type;
                            }
                        }
                    }
                }
                return ConeKotlinType.any(true);
            },
            .member_access => |ma| {
                const target_type = try self.resolveExpression(ma.target, scope);
                const mname = ma.member.name;
                if (std.mem.eql(u8, mname, "indices")) {
                    return .{ .class_like = .{ .name = "kotlin.ranges.IntRange", .type_arguments = &.{}, .nullability = .not_null } };
                } else if (std.mem.eql(u8, mname, "size") or std.mem.eql(u8, mname, "length") or std.mem.eql(u8, mname, "count") or std.mem.eql(u8, mname, "first") or std.mem.eql(u8, mname, "second")) {
                    return ConeKotlinType.intType();
                }
                if (target_type == .class_like) {
                    const cname = target_type.class_like.name;
                    const short_name = if (std.mem.lastIndexOfScalar(u8, cname, '.')) |d| cname[d + 1 ..] else cname;
                    if (scope.findClass(short_name)) |cls_sym| {
                        if (cls_sym.properties.get(mname)) |p| return p.prop_type;
                    }
                }
                return ConeKotlinType.any(true);
            },
            .index_access => |ix| {
                const target_ty = try self.resolveExpression(ix.target, scope);
                for (ix.indices) |idx_expr| _ = try self.resolveExpression(idx_expr, scope);
                if (target_ty == .class_like) {
                    const cname = target_ty.class_like.name;
                    if (std.mem.eql(u8, cname, "kotlin.IntArray") or std.mem.eql(u8, cname, "kotlin.ByteArray")) return ConeKotlinType.intType();
                    if (std.mem.eql(u8, cname, "kotlin.LongArray")) return ConeKotlinType.longType();
                }
                return ConeKotlinType.any(true);
            },
            .if_expr => |if_e| {
                const cond_type = try self.resolveExpression(if_e.condition, scope);
                if (!cond_type.eql(ConeKotlinType.booleanType()) and cond_type != .unknown) {
                    try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                        .condition_must_be_boolean = try cond_type.display(self.alloc),
                    }, if_e.condition.span()));
                }
                const then_type = try self.resolveExpression(if_e.then_branch, scope);
                if (if_e.else_branch) |eb| {
                    const else_type = try self.resolveExpression(eb, scope);
                    if (then_type.eql(else_type)) return then_type;
                    return ConeKotlinType.any(true);
                }
                return ConeKotlinType.unitType();
            },
            .when_expr => |w| {
                var subject_name: ?[]const u8 = null;
                if (w.subject) |subj| {
                    _ = try self.resolveExpression(subj, scope);
                    if (subj.* == .identifier) subject_name = subj.identifier.name;
                }
                var result_type: ConeKotlinType = .unknown;
                for (w.entries) |entry| {
                    var entry_scope = Scope.withParent(self.alloc, scope);
                    const prev_dfa = try self.dfa.clone(self.alloc);
                    if (subject_name) |vname| {
                        for (entry.conditions) |cond| {
                            if (cond == .is_type and !cond.is_type.is_negated) {
                                const target_type = try self.convertTypeRef(cond.is_type.type_ref, scope);
                                try self.dfa.recordSmartCast(self.alloc, vname, target_type);
                            }
                        }
                    }
                    const branch_type = try self.resolveExpression(entry.body, &entry_scope);
                    self.dfa = prev_dfa;

                    if (result_type == .unknown) {
                        result_type = branch_type;
                    } else if (!result_type.eql(branch_type)) {
                        result_type = ConeKotlinType.any(true);
                    }
                }
                if (result_type == .unknown) return ConeKotlinType.unitType();
                return result_type;
            },
            .block => |b| {
                var block_scope = Scope.withParent(self.alloc, scope);
                var last_type = ConeKotlinType.unitType();
                for (b.statements) |stmt| {
                    last_type = try self.resolveStatement(stmt, &block_scope);
                }
                return last_type;
            },
            .lambda => |l| {
                var lambda_scope = Scope.withParent(self.alloc, scope);
                var param_projs: std.ArrayList(ConeProjection) = .empty;
                if (l.params.len == 0) {
                    try lambda_scope.insertVariable(.{ .name = "it", .var_type = ConeKotlinType.intType(), .is_var = false });
                    try param_projs.append(self.alloc, .{ .invariant = try ConeKotlinType.intType().boxed(self.alloc) });
                } else {
                    for (l.params) |p| {
                        try lambda_scope.insertVariable(.{ .name = p.name, .var_type = ConeKotlinType.any(true), .is_var = false });
                        try param_projs.append(self.alloc, .{ .invariant = try ConeKotlinType.any(true).boxed(self.alloc) });
                    }
                }
                var last_type = ConeKotlinType.unitType();
                for (l.body) |stmt| {
                    last_type = try self.resolveStatement(stmt, &lambda_scope);
                }
                try param_projs.append(self.alloc, .{ .invariant = try last_type.boxed(self.alloc) });
                return .{ .class_like = .{
                    .name = "kotlin.Function",
                    .type_arguments = try param_projs.toOwnedSlice(self.alloc),
                    .nullability = .not_null,
                } };
            },
            .return_expr => |r| {
                const actual = if (r.value) |v| try self.resolveExpression(v, scope) else ConeKotlinType.unitType();
                if (self.current_return_type) |exp| {
                    if (!actual.isSubtypeOf(exp)) {
                        try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                            .type_mismatch = .{
                                .expected = try exp.display(self.alloc),
                                .actual = try actual.display(self.alloc),
                            },
                        }, r.span));
                    }
                }
                return ConeKotlinType.nothingType();
            },
            .break_expr, .continue_expr => return ConeKotlinType.nothingType(),
            .for_expr => |f| {
                const iter_type = try self.resolveExpression(f.iterable, scope);
                var elem_type = ConeKotlinType.any(true);
                if (iter_type == .class_like) {
                    const cl = iter_type.class_like;
                    if (std.mem.indexOf(u8, cl.name, "IntRange") != null or
                        std.mem.eql(u8, cl.name, "kotlin.IntArray") or
                        std.mem.eql(u8, cl.name, "kotlin.ByteArray"))
                    {
                        elem_type = ConeKotlinType.intType();
                    } else if (std.mem.eql(u8, cl.name, "kotlin.LongArray")) {
                        elem_type = ConeKotlinType.longType();
                    } else if (cl.type_arguments.len > 0 and cl.type_arguments[0] == .invariant) {
                        elem_type = cl.type_arguments[0].invariant.*;
                    }
                }
                var for_scope = Scope.withParent(self.alloc, scope);
                try for_scope.insertVariable(.{ .name = f.variable.name, .var_type = elem_type, .is_var = false });
                _ = try self.resolveExpression(f.body, &for_scope);
                return ConeKotlinType.unitType();
            },
            .while_expr => |w| {
                const cond_type = try self.resolveExpression(w.condition, scope);
                if (!cond_type.eql(ConeKotlinType.booleanType()) and cond_type != .unknown) {
                    try self.diagnostics.append(self.alloc, Diagnostic.err(.{
                        .condition_must_be_boolean = try cond_type.display(self.alloc),
                    }, w.condition.span()));
                }
                _ = try self.resolveExpression(w.body, scope);
                return ConeKotlinType.unitType();
            },
        }
    }

    pub fn convertTypeRef(self: *Resolver, type_ref: *const ast.TypeRef, scope: *const Scope) anyerror!ConeKotlinType {
        _ = scope;
        switch (type_ref.*) {
            .user => |u| {
                const raw_name = try u.name.toString(self.alloc);
                const fq_name: []const u8 = if (std.mem.eql(u8, raw_name, "Int"))
                    "kotlin.Int"
                else if (std.mem.eql(u8, raw_name, "Long"))
                    "kotlin.Long"
                else if (std.mem.eql(u8, raw_name, "Float"))
                    "kotlin.Float"
                else if (std.mem.eql(u8, raw_name, "Double"))
                    "kotlin.Double"
                else if (std.mem.eql(u8, raw_name, "Boolean"))
                    "kotlin.Boolean"
                else if (std.mem.eql(u8, raw_name, "String"))
                    "kotlin.String"
                else if (std.mem.eql(u8, raw_name, "Char"))
                    "kotlin.Char"
                else if (std.mem.eql(u8, raw_name, "Unit"))
                    "kotlin.Unit"
                else if (std.mem.eql(u8, raw_name, "Nothing"))
                    "kotlin.Nothing"
                else if (std.mem.eql(u8, raw_name, "Any"))
                    "kotlin.Any"
                else if (std.mem.eql(u8, raw_name, "List"))
                    "kotlin.collections.List"
                else if (std.mem.eql(u8, raw_name, "MutableList"))
                    "kotlin.collections.MutableList"
                else if (std.mem.eql(u8, raw_name, "Array"))
                    "kotlin.Array"
                else
                    raw_name;

                var projs: std.ArrayList(ConeProjection) = try .initCapacity(self.alloc, u.type_args.len);
                for (u.type_args) |t| {
                    const c = try self.convertTypeRef(t, undefined);
                    try projs.append(self.alloc, .{ .invariant = try c.boxed(self.alloc) });
                }
                return .{ .class_like = .{
                    .name = fq_name,
                    .type_arguments = try projs.toOwnedSlice(self.alloc),
                    .nullability = if (u.is_nullable) .nullable else .not_null,
                } };
            },
            .function => |f| {
                var projs: std.ArrayList(ConeProjection) = try .initCapacity(self.alloc, f.params.len + 1);
                for (f.params) |p| {
                    const c = try self.convertTypeRef(p, undefined);
                    try projs.append(self.alloc, .{ .invariant = try c.boxed(self.alloc) });
                }
                const ret = try self.convertTypeRef(f.return_type, undefined);
                try projs.append(self.alloc, .{ .invariant = try ret.boxed(self.alloc) });
                return .{ .class_like = .{
                    .name = "kotlin.Function",
                    .type_arguments = try projs.toOwnedSlice(self.alloc),
                    .nullability = if (f.is_nullable) .nullable else .not_null,
                } };
            },
            .nullable => |n| {
                const inner = try self.convertTypeRef(n.inner, undefined);
                return inner.makeNullable();
            },
        }
    }
};

fn selectOverload(overloads: []const FunctionSymbol, arg_count: usize) ?FunctionSymbol {
    for (overloads) |f| {
        if (f.is_vararg) {
            if (arg_count >= f.required_params) return f;
        } else {
            if (arg_count >= f.required_params and arg_count <= f.value_params.len) return f;
        }
    }
    return null;
}

pub fn analyze(alloc: std.mem.Allocator, file: *const ast.KtFile) !struct { scope: Scope, diagnostics: []const Diagnostic } {
    var resolver = try Resolver.init(alloc);
    try resolver.resolveFile(file);
    return .{ .scope = resolver.root_scope, .diagnostics = resolver.diagnostics.items };
}

pub fn analyzeFiles(alloc: std.mem.Allocator, files: []const *const ast.KtFile) !struct { scope: Scope, diagnostics: []const IndexedDiagnostic } {
    var resolver = try Resolver.init(alloc);
    const indexed = try resolver.resolveFiles(files);
    return .{ .scope = resolver.root_scope, .diagnostics = indexed };
}

fn parseTestCode(alloc: std.mem.Allocator, code: []const u8) !*const ast.KtFile {
    var lexer = syntax.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = syntax.Parser.init(alloc, tokens, @intCast(code.len));
    const f = try alloc.create(ast.KtFile);
    f.* = try parser.parseFile();
    return f;
}

test "valid types and functions" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun add(a: Int, b: Int): Int {
        \\    val sum: Int = a + b
        \\    return sum
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    try std.testing.expectEqual(@as(usize, 0), res.diagnostics.len);
}

test "val reassignment error" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun test() {
        \\    val x = 10
        \\    x = 20
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    try std.testing.expectEqual(@as(usize, 1), res.diagnostics.len);
    try std.testing.expect(res.diagnostics[0].code == .val_reassignment);
    try std.testing.expectEqualStrings("x", res.diagnostics[0].code.val_reassignment);
}

test "type mismatch error" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun test(): Int {
        \\    val s: String = 42
        \\    return 0
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    try std.testing.expectEqual(@as(usize, 1), res.diagnostics.len);
    try std.testing.expect(res.diagnostics[0].code == .type_mismatch);
}

test "unresolved reference error" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun test() {
        \\    println(unknownVariable)
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    try std.testing.expectEqual(@as(usize, 1), res.diagnostics.len);
    try std.testing.expect(res.diagnostics[0].code == .unresolved_reference);
    try std.testing.expectEqualStrings("unknownVariable", res.diagnostics[0].code.unresolved_reference);
}

test "dfa when smart cast" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun describe(x: Any): String = when (x) {
        \\    is String -> x
        \\    else -> "unknown"
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    try std.testing.expectEqual(@as(usize, 0), res.diagnostics.len);
}

test "wrong arg count and duplicate decl" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun add(a: Int, b: Int): Int = a + b
        \\fun dup() {}
        \\fun dup() {}
        \\fun main() {
        \\    add(1)
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    var saw_dup = false;
    var saw_args = false;
    for (res.diagnostics) |d| {
        if (d.code == .duplicate_declaration) saw_dup = true;
        if (d.code == .wrong_number_of_arguments and d.code.wrong_number_of_arguments.expected == 2 and d.code.wrong_number_of_arguments.actual == 1) saw_args = true;
    }
    try std.testing.expect(saw_dup);
    try std.testing.expect(saw_args);
}

test "block return type and suspend check" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\suspend fun work(): Int = 1
        \\fun bad(): String {
        \\    work()
        \\    return 42
        \\}
    ;
    const file = try parseTestCode(alloc, code);
    const res = try analyze(alloc, file);
    var saw_suspend = false;
    var saw_mismatch = false;
    for (res.diagnostics) |d| {
        if (d.code == .suspend_call_outside_coroutine) saw_suspend = true;
        if (d.code == .type_mismatch) saw_mismatch = true;
    }
    try std.testing.expect(saw_suspend);
    try std.testing.expect(saw_mismatch);
}
