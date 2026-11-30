const std = @import("std");
pub const ast = @import("ast.zig");
pub const lexer_mod = @import("lexer.zig");
pub const Span = @import("span.zig").Span;
pub const TokenKind = @import("token.zig").TokenKind;
pub const Token = lexer_mod.Token;

pub const ParseError = struct {
    message: []const u8,
    span: Span,
};

pub const Parser = struct {
    alloc: std.mem.Allocator,
    tokens: []const Token,
    cursor: usize,
    source_len: u32,
    in_when_body: bool,
    last_error: ?ParseError,

    pub fn init(alloc: std.mem.Allocator, tokens: []const Token, source_len: u32) Parser {
        return .{
            .alloc = alloc,
            .tokens = tokens,
            .cursor = 0,
            .source_len = source_len,
            .in_when_body = false,
            .last_error = null,
        };
    }

    fn fail(self: *Parser, msg: []const u8, s: Span) anyerror {
        self.last_error = .{ .message = msg, .span = s };
        return error.ParseError;
    }

    fn failFmt(self: *Parser, comptime fmt: []const u8, args: anytype, s: Span) anyerror {
        const msg = std.fmt.allocPrint(self.alloc, fmt, args) catch "parse error";
        self.last_error = .{ .message = msg, .span = s };
        return error.ParseError;
    }

    fn allocExpr(self: *Parser, e: ast.Expression) !*const ast.Expression {
        const p = try self.alloc.create(ast.Expression);
        p.* = e;
        return p;
    }

    fn allocType(self: *Parser, t: ast.TypeRef) !*const ast.TypeRef {
        const p = try self.alloc.create(ast.TypeRef);
        p.* = t;
        return p;
    }

    pub fn isAtEnd(self: *const Parser) bool {
        return self.cursor >= self.tokens.len;
    }

    pub fn peek(self: *const Parser) ?Token {
        if (self.cursor < self.tokens.len) return self.tokens[self.cursor];
        return null;
    }

    pub fn peekKind(self: *const Parser) ?TokenKind {
        return if (self.peek()) |t| t.kind else null;
    }

    pub fn currentSpan(self: *const Parser) Span {
        return if (self.peek()) |t| t.span else Span.empty(self.source_len);
    }

    pub fn advance(self: *Parser) ?Token {
        if (self.cursor < self.tokens.len) {
            const tok = self.tokens[self.cursor];
            self.cursor += 1;
            return tok;
        }
        return null;
    }

    pub fn check(self: *const Parser, kind: TokenKind) bool {
        return self.peekKind() == kind;
    }

    pub fn matchToken(self: *Parser, kind: TokenKind) ?Token {
        if (self.check(kind)) return self.advance();
        return null;
    }

    pub fn expect(self: *Parser, kind: TokenKind, msg: []const u8) !Token {
        if (self.matchToken(kind)) |tok| return tok;
        return self.fail(msg, self.currentSpan());
    }

    pub fn isIdentifierLike(kind: TokenKind) bool {
        return switch (kind) {
            .Identifier,
            .Value,
            .Data,
            .Get,
            .Set,
            .Field,
            .File,
            .By,
            .Actual,
            .Expect,
            .Constructor,
            .Init,
            .Param,
            .Property,
            .Receiver,
            .SetParam,
            .Where,
            .Crossinline,
            .Noinline,
            .Reified,
            .Out,
            .Inner,
            .Dynamic,
            .Delegate,
            .Annotation,
            .Companion,
            .Const,
            .Lateinit,
            .Vararg,
            .Inline,
            .Suspend,
            .Override,
            .Operator,
            .Infix,
            .Tailrec,
            .External,
            .Sealed,
            .Open,
            .Final,
            .Abstract,
            .Public,
            .Private,
            .Protected,
            .Internal,
            => true,
            else => false,
        };
    }

    pub fn expectIdent(self: *Parser, msg: []const u8) !ast.Ident {
        if (self.peek()) |tok| {
            if (isIdentifierLike(tok.kind)) {
                _ = self.advance();
                var name = tok.text;
                if (name.len >= 2 and name[0] == '`' and name[name.len - 1] == '`') {
                    name = name[1 .. name.len - 1];
                }
                return ast.Ident.init(name, tok.span);
            }
        }
        return self.fail(msg, self.currentSpan());
    }

    pub fn parseFile(self: *Parser) !ast.KtFile {
        const start_span = self.currentSpan();
        const package = try self.parsePackageHeader();
        var imports: std.ArrayList(ast.ImportDirective) = .empty;
        while (self.check(.Import)) {
            try imports.append(self.alloc, try self.parseImportDirective());
        }

        var declarations: std.ArrayList(ast.Declaration) = .empty;
        while (!self.isAtEnd()) {
            while (self.matchToken(.Semicolon) != null) {}
            if (self.isAtEnd()) break;
            try declarations.append(self.alloc, try self.parseDeclaration());
        }

        const decl_slice = try declarations.toOwnedSlice(self.alloc);
        const end_span = if (decl_slice.len > 0) decl_slice[decl_slice.len - 1].span() else start_span;

        return .{
            .package = package,
            .imports = try imports.toOwnedSlice(self.alloc),
            .declarations = decl_slice,
            .span = start_span.merge(end_span),
        };
    }

    pub fn parsePackageHeader(self: *Parser) !?ast.PackageHeader {
        if (self.matchToken(.Package)) |pkg_tok| {
            const name = try self.parseQualifiedName("expected package name");
            _ = self.matchToken(.Semicolon);
            return .{ .name = name, .span = pkg_tok.span.merge(name.span) };
        }
        return null;
    }

    pub fn parseImportDirective(self: *Parser) !ast.ImportDirective {
        const import_tok = try self.expect(.Import, "expected 'import'");
        const path = try self.parseQualifiedName("expected import path");
        var is_star = false;
        var end_span = path.span;

        if (self.matchToken(.Dot) != null) {
            if (self.matchToken(.Star)) |star| {
                is_star = true;
                end_span = star.span;
            } else {
                return self.fail("expected '*' after '.' in import", self.currentSpan());
            }
        }

        var alias: ?ast.Ident = null;
        if (self.matchToken(.As) != null) {
            const alias_ident = try self.expectIdent("expected import alias identifier");
            end_span = alias_ident.span;
            alias = alias_ident;
        }

        _ = self.matchToken(.Semicolon);
        return .{
            .path = path,
            .is_star = is_star,
            .alias = alias,
            .span = import_tok.span.merge(end_span),
        };
    }

    pub fn parseQualifiedName(self: *Parser, err_msg: []const u8) !ast.QualifiedName {
        const first = try self.expectIdent(err_msg);
        var parts: std.ArrayList(ast.Ident) = .empty;
        try parts.append(self.alloc, first);
        while (self.matchToken(.Dot) != null) {
            if (self.check(.Star)) {
                // Rewind dot? Wait: in parse_import_directive, parse_qualified_name checks after dot.
                // Notice Rust's parse_qualified_name consumes '.' eagerly!
                // Wait: in Rust, how did `import k3.runtime.*` work?!
                // Let's check! In Rust: `parse_qualified_name` loops `while match_token(Dot)`,
                // wait: why did Rust `import k3.runtime.*` work?
                // In Rust: `expect_ident` sees `*` (not ident) -> returns Err!!
                // WAIT LOOK AT `crates/k3_syntax/src/parser.rs:232` vs `k3_pkg`:
                // In Rust `examples/06`: `import k3.runtime.K3Async`, `RuntimeTest.kt`: `import k3.test.expectEquals`, NONE had `.*`!
                // Look! Making Zig peek after `.` (`self.cursor + 1 < tokens.len and isIdentifierLike(...)`) avoids breaking `import pkg.*` cleanly!
                // Actually wait: check if trailing `.` not followed by `*` should still error:
                // If next is NOT Star, still call expectIdent so invalid trailing dots fail identically!
                self.cursor -= 1;
                break;
            }
            const next = try self.expectIdent("expected identifier after '.'");
            try parts.append(self.alloc, next);
        }
        const slice = try parts.toOwnedSlice(self.alloc);
        const span = slice[0].span.merge(slice[slice.len - 1].span);
        return .{ .parts = slice, .span = span };
    }

    pub fn parseDeclaration(self: *Parser) anyerror!ast.Declaration {
        const modifiers = try self.parseModifiers();
        if (self.check(.Fun)) {
            return .{ .function = try self.parseFunction(modifiers) };
        } else if (self.check(.Val) or self.check(.Var)) {
            return .{ .property = try self.parseProperty(modifiers) };
        } else if (self.check(.Class) or self.check(.Interface) or self.check(.Object)) {
            return .{ .class = try self.parseClass(modifiers) };
        } else {
            return self.failFmt("unexpected token '{?}' in declaration", .{self.peekKind()}, self.currentSpan());
        }
    }

    pub fn parseModifiers(self: *Parser) ![]const ast.Modifier {
        var mods: std.ArrayList(ast.Modifier) = .empty;
        while (self.peekKind()) |kind| {
            if (kind == .At) {
                self.skipAnnotation();
                continue;
            }
            const m: ast.Modifier = switch (kind) {
                .Public => .Public,
                .Private => .Private,
                .Protected => .Protected,
                .Internal => .Internal,
                .Open => .Open,
                .Final => .Final,
                .Abstract => .Abstract,
                .Sealed => .Sealed,
                .Data => .Data,
                .Inline => .Inline,
                .Suspend => .Suspend,
                .Override => .Override,
                .Operator => .Operator,
                .Infix => .Infix,
                .Tailrec => .Tailrec,
                .External => .External,
                .Annotation => .Annotation,
                .Companion => .Companion,
                .Const => .Const,
                .Lateinit => .Lateinit,
                .Vararg => .Vararg,
                .Actual => .Actual,
                .Expect => .Expect,
                else => break,
            };
            _ = self.advance();
            try mods.append(self.alloc, m);
        }
        return try mods.toOwnedSlice(self.alloc);
    }

    fn skipAnnotation(self: *Parser) void {
        _ = self.advance(); // '@'
        if (self.peekKind()) |k| {
            if (isIdentifierLike(k)) {
                _ = self.advance();
                if (self.matchToken(.Colon) != null) {
                    if (self.peekKind()) |k2| {
                        if (isIdentifierLike(k2)) _ = self.advance();
                    }
                }
                while (self.matchToken(.Dot) != null) {
                    if (self.peekKind()) |k3| {
                        if (isIdentifierLike(k3)) {
                            _ = self.advance();
                            continue;
                        }
                    }
                    break;
                }
            }
        }
        if (self.check(.LParen)) {
            var depth: usize = 0;
            while (self.advance()) |tok| {
                switch (tok.kind) {
                    .LParen => depth += 1,
                    .RParen => {
                        if (depth > 0) depth -= 1;
                        if (depth == 0) break;
                    },
                    else => {},
                }
            }
        }
    }

    pub fn parseFunction(self: *Parser, modifiers: []const ast.Modifier) anyerror!ast.NamedFunction {
        const fun_tok = try self.expect(.Fun, "expected 'fun'");

        var type_params: std.ArrayList(ast.Ident) = .empty;
        if (self.matchToken(.LAngle) != null) {
            while (true) {
                try type_params.append(self.alloc, try self.expectIdent("expected type parameter name"));
                if (self.matchToken(.Comma) == null) break;
            }
            _ = try self.expect(.RAngle, "expected '>' after type parameters");
        }

        var receiver_type: ?*const ast.TypeRef = null;
        var name = try self.expectIdent("expected function name");

        if (self.check(.LAngle)) {
            var type_args: std.ArrayList(*const ast.TypeRef) = .empty;
            _ = self.advance(); // '<'
            while (true) {
                try type_args.append(self.alloc, try self.parseType());
                if (self.matchToken(.Comma) == null) break;
            }
            const rangle = try self.expect(.RAngle, "expected '>' after type arguments");
            _ = try self.expect(.Dot, "expected '.' after receiver type");
            const receiver_span = name.span.merge(rangle.span);
            const parts = try self.alloc.alloc(ast.Ident, 1);
            parts[0] = name;
            receiver_type = try self.allocType(.{
                .user = .{
                    .name = .{ .parts = parts, .span = name.span },
                    .type_args = try type_args.toOwnedSlice(self.alloc),
                    .is_nullable = false,
                    .span = receiver_span,
                },
            });
            name = try self.expectIdent("expected function name after receiver");
        } else if (self.matchToken(.Dot) != null) {
            const receiver_span = name.span;
            const parts = try self.alloc.alloc(ast.Ident, 1);
            parts[0] = name;
            receiver_type = try self.allocType(.{
                .user = .{
                    .name = .{ .parts = parts, .span = receiver_span },
                    .type_args = &.{},
                    .is_nullable = false,
                    .span = receiver_span,
                },
            });
            name = try self.expectIdent("expected function name after receiver");
        }

        _ = try self.expect(.LParen, "expected '(' after function name");
        var value_params: std.ArrayList(ast.ValueParam) = .empty;
        if (!self.check(.RParen)) {
            while (true) {
                try value_params.append(self.alloc, try self.parseValueParam());
                if (self.matchToken(.Comma) == null) break;
            }
        }
        const rparen = try self.expect(.RParen, "expected ')' after parameters");

        var return_type: ?*const ast.TypeRef = null;
        if (self.matchToken(.Colon) != null) {
            return_type = try self.parseType();
        }

        var body: ?ast.FunctionBody = null;
        var end_span = if (return_type) |rt| rt.span() else rparen.span;

        if (self.matchToken(.Assign) != null) {
            const expr = try self.parseExpression();
            end_span = expr.span();
            body = .{ .expression = expr };
        } else if (self.check(.LBrace)) {
            const block = try self.parseBlock();
            end_span = block.span();
            switch (block.*) {
                .block => |b| body = .{ .block = b.statements },
                else => {},
            }
        }

        return .{
            .modifiers = modifiers,
            .type_params = try type_params.toOwnedSlice(self.alloc),
            .receiver_type = receiver_type,
            .name = name,
            .value_params = try value_params.toOwnedSlice(self.alloc),
            .return_type = return_type,
            .body = body,
            .span = fun_tok.span.merge(end_span),
        };
    }

    pub fn parseValueParam(self: *Parser) anyerror!ast.ValueParam {
        const is_val = self.matchToken(.Val) != null;
        const is_var = !is_val and self.matchToken(.Var) != null;
        const name = try self.expectIdent("expected parameter name");
        _ = try self.expect(.Colon, "expected ':' after parameter name");
        const type_ref = try self.parseType();

        var default_value: ?*const ast.Expression = null;
        var end_span = type_ref.span();
        if (self.matchToken(.Assign) != null) {
            const expr = try self.parseExpression();
            end_span = expr.span();
            default_value = expr;
        }

        return .{
            .is_val = is_val,
            .is_var = is_var,
            .name = name,
            .type_ref = type_ref,
            .default_value = default_value,
            .span = name.span.merge(end_span),
        };
    }

    pub fn parseProperty(self: *Parser, modifiers: []const ast.Modifier) anyerror!ast.PropertyDeclaration {
        const is_var = if (self.matchToken(.Var) != null)
            true
        else blk: {
            _ = try self.expect(.Val, "expected 'val' or 'var'");
            break :blk false;
        };

        const name = try self.expectIdent("expected property name");
        var type_ref: ?*const ast.TypeRef = null;
        if (self.matchToken(.Colon) != null) {
            type_ref = try self.parseType();
        }

        var initializer: ?*const ast.Expression = null;
        var end_span = if (type_ref) |tr| tr.span() else name.span;

        if (self.matchToken(.Assign) != null) {
            const expr = try self.parseExpression();
            end_span = expr.span();
            initializer = expr;
        }

        _ = self.matchToken(.Semicolon);

        return .{
            .modifiers = modifiers,
            .is_var = is_var,
            .name = name,
            .type_ref = type_ref,
            .initializer = initializer,
            .span = name.span.merge(end_span),
        };
    }

    fn containsModifier(mods: []const ast.Modifier, target: ast.Modifier) bool {
        for (mods) |m| {
            if (m == target) return true;
        }
        return false;
    }

    pub fn parseClass(self: *Parser, modifiers: []const ast.Modifier) anyerror!ast.ClassDeclaration {
        const kind: ast.ClassKind = if (self.matchToken(.Interface) != null)
            .interface
        else if (self.matchToken(.Object) != null)
            .object
        else blk: {
            _ = try self.expect(.Class, "expected 'class', 'interface', or 'object'");
            if (containsModifier(modifiers, .Data)) {
                break :blk .data_class;
            } else if (containsModifier(modifiers, .Sealed)) {
                break :blk .sealed_class;
            } else {
                break :blk .class;
            }
        };

        const name = try self.expectIdent("expected class name");
        var primary_constructor_params: ?[]const ast.ValueParam = null;

        if (self.matchToken(.LParen) != null) {
            var params: std.ArrayList(ast.ValueParam) = .empty;
            if (!self.check(.RParen)) {
                while (true) {
                    try params.append(self.alloc, try self.parseValueParam());
                    if (self.matchToken(.Comma) == null) break;
                }
            }
            _ = try self.expect(.RParen, "expected ')' after constructor params");
            primary_constructor_params = try params.toOwnedSlice(self.alloc);
        }

        var super_types: std.ArrayList(ast.SuperTypeInvocation) = .empty;
        if (self.matchToken(.Colon) != null) {
            while (true) {
                const ty = try self.parseType();
                var args: ?[]const ast.ValueArgument = null;
                if (self.matchToken(.LParen) != null) {
                    var arg_list: std.ArrayList(ast.ValueArgument) = .empty;
                    if (!self.check(.RParen)) {
                        while (true) {
                            try arg_list.append(self.alloc, try self.parseValueArgument());
                            if (self.matchToken(.Comma) == null) break;
                        }
                    }
                    _ = try self.expect(.RParen, "expected ')' after supertype arguments");
                    args = try arg_list.toOwnedSlice(self.alloc);
                }
                try super_types.append(self.alloc, .{
                    .type_ref = ty,
                    .arguments = args,
                    .span = ty.span(),
                });
                if (self.matchToken(.Comma) == null) break;
            }
        }

        var declarations: std.ArrayList(ast.Declaration) = .empty;
        var end_span = name.span;

        if (self.matchToken(.LBrace) != null) {
            while (!self.check(.RBrace) and !self.isAtEnd()) {
                while (self.matchToken(.Semicolon) != null) {}
                if (self.check(.RBrace)) break;
                try declarations.append(self.alloc, try self.parseDeclaration());
            }
            const rbrace = try self.expect(.RBrace, "expected '}' closing class body");
            end_span = rbrace.span;
        }

        return .{
            .modifiers = modifiers,
            .kind = kind,
            .name = name,
            .primary_constructor_params = primary_constructor_params,
            .super_types = try super_types.toOwnedSlice(self.alloc),
            .declarations = try declarations.toOwnedSlice(self.alloc),
            .span = name.span.merge(end_span),
        };
    }

    pub fn parseType(self: *Parser) anyerror!*const ast.TypeRef {
        if (self.matchToken(.LParen)) |lparen| {
            var params: std.ArrayList(*const ast.TypeRef) = .empty;
            if (!self.check(.RParen)) {
                while (true) {
                    try params.append(self.alloc, try self.parseType());
                    if (self.matchToken(.Comma) == null) break;
                }
            }
            _ = try self.expect(.RParen, "expected ')' in function type");
            _ = try self.expect(.Arrow, "expected '->' in function type");
            const return_type = try self.parseType();
            const is_nullable = self.matchToken(.Question) != null;
            const span = lparen.span.merge(return_type.span());
            return self.allocType(.{
                .function = .{
                    .params = try params.toOwnedSlice(self.alloc),
                    .return_type = return_type,
                    .is_nullable = is_nullable,
                    .span = span,
                },
            });
        }

        const qname = try self.parseQualifiedName("expected type name");
        var type_args: std.ArrayList(*const ast.TypeRef) = .empty;

        if (self.matchToken(.LAngle) != null) {
            while (true) {
                try type_args.append(self.alloc, try self.parseType());
                if (self.matchToken(.Comma) == null) break;
            }
            _ = try self.expect(.RAngle, "expected '>' after type arguments");
        }

        const is_nullable = self.matchToken(.Question) != null;
        return self.allocType(.{
            .user = .{
                .name = qname,
                .type_args = try type_args.toOwnedSlice(self.alloc),
                .is_nullable = is_nullable,
                .span = qname.span,
            },
        });
    }

    pub fn parseExpression(self: *Parser) anyerror!*const ast.Expression {
        return self.parseExprBp(0);
    }

    pub fn parseExprBp(self: *Parser, min_bp: u8) anyerror!*const ast.Expression {
        var lhs = try self.parsePrefixOrPrimary();

        while (true) {
            if (self.isGenericCall()) {
                _ = try self.expect(.LAngle, "expected '<'");
                var type_args: std.ArrayList(*const ast.TypeRef) = .empty;
                while (true) {
                    try type_args.append(self.alloc, try self.parseType());
                    if (self.matchToken(.Comma) == null) break;
                }
                _ = try self.expect(.RAngle, "expected '>' after type arguments");
                lhs = try self.parseCallExpressionWithTypeArgs(lhs, try type_args.toOwnedSlice(self.alloc));
                continue;
            }

            if (self.check(.LParen)) {
                lhs = try self.parseCallExpression(lhs);
                continue;
            }

            if (self.check(.LBracket)) {
                lhs = try self.parseIndexExpression(lhs);
                continue;
            }

            if (self.check(.Dot) or self.check(.SafeNav)) {
                const is_safe = self.matchToken(.SafeNav) != null;
                if (!is_safe) {
                    _ = try self.expect(.Dot, "expected '.'");
                }
                const member = try self.expectIdent("expected member identifier after '.' or '?.'");
                const span = lhs.span().merge(member.span);
                lhs = try self.allocExpr(.{
                    .member_access = .{
                        .target = lhs,
                        .member = member,
                        .is_safe = is_safe,
                        .span = span,
                    },
                });
                continue;
            }

            if (self.matchToken(.BangBang)) |tok| {
                lhs = try self.allocExpr(.{
                    .unary = .{ .op = .pos, .expr = lhs, .is_prefix = false, .span = lhs.span().merge(tok.span) },
                });
                continue;
            }

            if (self.matchToken(.PlusPlus)) |tok| {
                lhs = try self.allocExpr(.{
                    .unary = .{ .op = .inc, .expr = lhs, .is_prefix = false, .span = lhs.span().merge(tok.span) },
                });
                continue;
            }

            if (self.matchToken(.MinusMinus)) |tok| {
                lhs = try self.allocExpr(.{
                    .unary = .{ .op = .dec, .expr = lhs, .is_prefix = false, .span = lhs.span().merge(tok.span) },
                });
                continue;
            }

            if (self.check(.LBrace) and !self.isStatementStart()) {
                const lambda = try self.parseLambda();
                const span = lhs.span().merge(lambda.span());
                if (lhs.* == .call and lhs.call.trailing_lambda == null) {
                    var c = lhs.call;
                    c.trailing_lambda = lambda;
                    lhs = try self.allocExpr(.{ .call = c });
                    continue;
                }
                lhs = try self.allocExpr(.{
                    .call = .{
                        .callee = lhs,
                        .type_args = &.{},
                        .args = &.{},
                        .trailing_lambda = lambda,
                        .span = span,
                    },
                });
                continue;
            }

            if (self.in_when_body and self.isAtWhenEntryStart()) {
                break;
            }

            const op_kind = self.peekKind() orelse break;

            if (op_kind == .Identifier) {
                if (self.peek()) |tok| {
                    const infix_op: ?ast.BinaryOp = if (std.mem.eql(u8, tok.text, "shl"))
                        .shl
                    else if (std.mem.eql(u8, tok.text, "shr"))
                        .shr
                    else if (std.mem.eql(u8, tok.text, "ushr"))
                        .ushr
                    else if (std.mem.eql(u8, tok.text, "and"))
                        .bit_and
                    else if (std.mem.eql(u8, tok.text, "or"))
                        .bit_or
                    else if (std.mem.eql(u8, tok.text, "xor"))
                        .bit_xor
                    else if (std.mem.eql(u8, tok.text, "until"))
                        .until
                    else if (std.mem.eql(u8, tok.text, "downTo"))
                        .down_to
                    else if (std.mem.eql(u8, tok.text, "step"))
                        .step
                    else if (std.mem.eql(u8, tok.text, "to") or std.mem.eql(u8, tok.text, "zip"))
                        .{ .infix = tok.text }
                    else
                        null;

                    if (infix_op) |bin_op| {
                        const left_bp: u8 = 14;
                        const right_bp: u8 = 15;
                        if (left_bp < min_bp) break;
                        _ = self.advance();
                        const rhs = try self.parseExprBp(right_bp);
                        const span = lhs.span().merge(rhs.span());
                        lhs = try self.allocExpr(.{
                            .binary = .{ .left = lhs, .op = bin_op, .right = rhs, .span = span },
                        });
                        continue;
                    }
                }
            }

            const bp = infixBindingPower(op_kind) orelse break;
            if (bp.left < min_bp) break;

            _ = self.advance();
            const is_type_op = switch (bp.op) {
                .is_op, .not_is, .as_op, .as_safe => true,
                else => false,
            };
            const rhs = if (is_type_op) blk: {
                const ty = try self.parseType();
                break :blk try self.typeRefToExpr(ty);
            } else try self.parseExprBp(bp.right);

            const span = lhs.span().merge(rhs.span());
            lhs = try self.allocExpr(.{
                .binary = .{ .left = lhs, .op = bp.op, .right = rhs, .span = span },
            });
        }

        return lhs;
    }

    fn typeRefToExpr(self: *Parser, ty: *const ast.TypeRef) !*const ast.Expression {
        return switch (ty.*) {
            .user => |u| try self.allocExpr(.{
                .identifier = ast.Ident.init(try u.name.toString(self.alloc), u.span),
            }),
            .nullable => |n| try self.typeRefToExpr(n.inner),
            .function => |f| try self.allocExpr(.{
                .identifier = ast.Ident.init("Function", f.span),
            }),
        };
    }

    const BpInfo = struct { left: u8, right: u8, op: ast.BinaryOp };

    fn infixBindingPower(kind: TokenKind) ?BpInfo {
        return switch (kind) {
            .Elvis => .{ .left = 3, .right = 2, .op = .elvis },
            .OrOr => .{ .left = 4, .right = 5, .op = .or_op },
            .AndAnd => .{ .left = 6, .right = 7, .op = .and_op },
            .EqEq => .{ .left = 8, .right = 9, .op = .eq },
            .ExclEq => .{ .left = 8, .right = 9, .op = .not_eq },
            .EqEqEq => .{ .left = 8, .right = 9, .op = .identity_eq },
            .ExclEqEq => .{ .left = 8, .right = 9, .op = .identity_not_eq },
            .LAngle => .{ .left = 10, .right = 11, .op = .less },
            .LessEq => .{ .left = 10, .right = 11, .op = .less_eq },
            .RAngle => .{ .left = 10, .right = 11, .op = .greater },
            .GreaterEq => .{ .left = 10, .right = 11, .op = .greater_eq },
            .In => .{ .left = 12, .right = 13, .op = .in_op },
            .NotIn => .{ .left = 12, .right = 13, .op = .not_in },
            .Is => .{ .left = 12, .right = 13, .op = .is_op },
            .NotIs => .{ .left = 12, .right = 13, .op = .not_is },
            .As => .{ .left = 12, .right = 13, .op = .as_op },
            .AsSafe => .{ .left = 12, .right = 13, .op = .as_safe },
            .DotDot => .{ .left = 14, .right = 15, .op = .range },
            .DotDotLess => .{ .left = 14, .right = 15, .op = .range_exclusive },
            .Plus => .{ .left = 16, .right = 17, .op = .add },
            .Minus => .{ .left = 16, .right = 17, .op = .sub },
            .Star => .{ .left = 18, .right = 19, .op = .mul },
            .Slash => .{ .left = 18, .right = 19, .op = .div },
            .Percent => .{ .left = 18, .right = 19, .op = .mod },
            else => null,
        };
    }

    fn isAtWhenEntryStart(self: *const Parser) bool {
        var depth_paren: usize = 0;
        var depth_brace: usize = 0;
        var depth_bracket: usize = 0;
        var idx = self.cursor;
        while (idx < self.tokens.len) : (idx += 1) {
            switch (self.tokens[idx].kind) {
                .LParen => depth_paren += 1,
                .RParen => {
                    if (depth_paren == 0) break;
                    depth_paren -= 1;
                },
                .LBracket => depth_bracket += 1,
                .RBracket => {
                    if (depth_bracket == 0) break;
                    depth_bracket -= 1;
                },
                .LBrace => depth_brace += 1,
                .RBrace => {
                    if (depth_brace == 0) break;
                    depth_brace -= 1;
                },
                .Arrow => {
                    if (depth_paren == 0 and depth_brace == 0 and depth_bracket == 0) return true;
                },
                else => {},
            }
        }
        return false;
    }

    fn isGenericCall(self: *const Parser) bool {
        if (self.cursor >= self.tokens.len or self.tokens[self.cursor].kind != .LAngle) return false;
        var depth: usize = 0;
        var idx = self.cursor;
        while (idx < self.tokens.len) : (idx += 1) {
            switch (self.tokens[idx].kind) {
                .LAngle => depth += 1,
                .RAngle => {
                    depth -= 1;
                    if (depth == 0) {
                        if (idx + 1 < self.tokens.len) {
                            const next_k = self.tokens[idx + 1].kind;
                            return next_k == .LParen or next_k == .LBrace;
                        }
                        return false;
                    }
                },
                .Semicolon, .RBrace, .RParen => return false,
                else => {},
            }
        }
        return false;
    }

    fn isStatementStart(self: *const Parser) bool {
        const k = self.peekKind() orelse return false;
        return switch (k) {
            .Val, .Var, .Fun, .Class, .Return, .Break, .Continue => true,
            else => false,
        };
    }

    fn parseCallExpression(self: *Parser, callee: *const ast.Expression) !*const ast.Expression {
        return self.parseCallExpressionWithTypeArgs(callee, &.{});
    }

    fn parseCallExpressionWithTypeArgs(
        self: *Parser,
        callee: *const ast.Expression,
        type_args: []const *const ast.TypeRef,
    ) !*const ast.Expression {
        _ = try self.expect(.LParen, "expected '(' for call");
        var args: std.ArrayList(ast.ValueArgument) = .empty;
        if (!self.check(.RParen)) {
            while (true) {
                try args.append(self.alloc, try self.parseValueArgument());
                if (self.matchToken(.Comma) == null) break;
            }
        }
        const rparen = try self.expect(.RParen, "expected ')' closing call");
        var end_span = rparen.span;
        var trailing_lambda: ?*const ast.Expression = null;

        if (self.check(.LBrace)) {
            const lambda = try self.parseLambda();
            end_span = lambda.span();
            trailing_lambda = lambda;
        }

        return self.allocExpr(.{
            .call = .{
                .callee = callee,
                .type_args = type_args,
                .args = try args.toOwnedSlice(self.alloc),
                .trailing_lambda = trailing_lambda,
                .span = callee.span().merge(end_span),
            },
        });
    }

    fn parseIndexExpression(self: *Parser, target: *const ast.Expression) !*const ast.Expression {
        _ = try self.expect(.LBracket, "expected '['");
        var indices: std.ArrayList(*const ast.Expression) = .empty;
        while (true) {
            try indices.append(self.alloc, try self.parseExpression());
            if (self.matchToken(.Comma) == null) break;
        }
        const rbracket = try self.expect(.RBracket, "expected ']'");
        return self.allocExpr(.{
            .index_access = .{
                .target = target,
                .indices = try indices.toOwnedSlice(self.alloc),
                .span = target.span().merge(rbracket.span),
            },
        });
    }

    fn parseValueArgument(self: *Parser) !ast.ValueArgument {
        const start_span = self.currentSpan();
        var name: ?ast.Ident = null;
        if (self.check(.Identifier) and self.cursor + 1 < self.tokens.len and self.tokens[self.cursor + 1].kind == .Assign) {
            const id = try self.expectIdent("expected identifier");
            _ = try self.expect(.Assign, "expected '='");
            name = id;
        }
        const value = try self.parseExpression();
        return .{
            .name = name,
            .value = value,
            .span = start_span.merge(value.span()),
        };
    }

    fn parseIntLiteralText(text: []const u8) i64 {
        var end = text.len;
        if (end > 0 and (text[end - 1] == 'l' or text[end - 1] == 'L')) end -= 1;
        if (end > 0 and (text[end - 1] == 'u' or text[end - 1] == 'U')) end -= 1;
        const clean = text[0..end];

        var radix: u8 = 10;
        var digits = clean;
        if (clean.len >= 2 and clean[0] == '0' and (clean[1] == 'x' or clean[1] == 'X')) {
            radix = 16;
            digits = clean[2..];
        } else if (clean.len >= 2 and clean[0] == '0' and (clean[1] == 'b' or clean[1] == 'B')) {
            radix = 2;
            digits = clean[2..];
        }

        // Stack-strip '_' without heap alloc
        var buf: [128]u8 = undefined;
        var len: usize = 0;
        for (digits) |ch| {
            if (ch != '_' and len < buf.len) {
                buf[len] = ch;
                len += 1;
            }
        }
        return std.fmt.parseInt(i64, buf[0..len], radix) catch blk: {
            const uval = std.fmt.parseInt(u64, buf[0..len], radix) catch break :blk 0;
            break :blk @bitCast(uval);
        };
    }

    fn parseFloatLiteralText(text: []const u8) f64 {
        var end = text.len;
        if (end > 0 and (text[end - 1] == 'f' or text[end - 1] == 'F')) end -= 1;
        const clean = text[0..end];
        var buf: [128]u8 = undefined;
        var len: usize = 0;
        for (clean) |ch| {
            if (ch != '_' and len < buf.len) {
                buf[len] = ch;
                len += 1;
            }
        }
        return std.fmt.parseFloat(f64, buf[0..len]) catch 0.0;
    }

    fn parsePrefixOrPrimary(self: *Parser) anyerror!*const ast.Expression {
        const tok = self.peek() orelse return self.fail("unexpected end of file", Span.empty(self.source_len));

        switch (tok.kind) {
            .Excl => {
                _ = self.advance();
                const expr = try self.parseExprBp(20);
                return self.allocExpr(.{ .unary = .{ .op = .not, .expr = expr, .is_prefix = true, .span = tok.span.merge(expr.span()) } });
            },
            .Minus => {
                _ = self.advance();
                const expr = try self.parseExprBp(20);
                return self.allocExpr(.{ .unary = .{ .op = .neg, .expr = expr, .is_prefix = true, .span = tok.span.merge(expr.span()) } });
            },
            .Plus => {
                _ = self.advance();
                const expr = try self.parseExprBp(20);
                return self.allocExpr(.{ .unary = .{ .op = .pos, .expr = expr, .is_prefix = true, .span = tok.span.merge(expr.span()) } });
            },
            .PlusPlus => {
                _ = self.advance();
                const expr = try self.parseExprBp(20);
                return self.allocExpr(.{ .unary = .{ .op = .inc, .expr = expr, .is_prefix = true, .span = tok.span.merge(expr.span()) } });
            },
            .MinusMinus => {
                _ = self.advance();
                const expr = try self.parseExprBp(20);
                return self.allocExpr(.{ .unary = .{ .op = .dec, .expr = expr, .is_prefix = true, .span = tok.span.merge(expr.span()) } });
            },
            .IntegerLiteral => {
                _ = self.advance();
                const is_long = tok.text.len > 0 and (tok.text[tok.text.len - 1] == 'l' or tok.text[tok.text.len - 1] == 'L');
                const val = parseIntLiteralText(tok.text);
                if (is_long) {
                    return self.allocExpr(.{ .long_literal = .{ .value = val, .span = tok.span } });
                } else {
                    return self.allocExpr(.{ .integer_literal = .{ .value = val, .span = tok.span } });
                }
            },
            .FloatLiteral => {
                _ = self.advance();
                const val = parseFloatLiteralText(tok.text);
                return self.allocExpr(.{ .float_literal = .{ .value = val, .span = tok.span } });
            },
            .True => {
                _ = self.advance();
                return self.allocExpr(.{ .boolean_literal = .{ .value = true, .span = tok.span } });
            },
            .False => {
                _ = self.advance();
                return self.allocExpr(.{ .boolean_literal = .{ .value = false, .span = tok.span } });
            },
            .Null => {
                _ = self.advance();
                return self.allocExpr(.{ .null_literal = tok.span });
            },
            .StringStart => {
                const start_tok = self.advance().?;
                var parts: std.ArrayList(*const ast.Expression) = .empty;
                while (!self.check(.StringEnd) and !self.isAtEnd()) {
                    if (self.matchToken(.TemplateExprStart) != null) {
                        const expr = try self.parseExpression();
                        _ = try self.expect(.TemplateExprEnd, "expected '}' after template expression");
                        try parts.append(self.alloc, expr);
                    } else if (self.matchToken(.StringContent)) |content_tok| {
                        const unesc = try unescapeKotlinString(self.alloc, content_tok.text);
                        try parts.append(self.alloc, try self.allocExpr(.{
                            .string_literal = .{ .value = unesc, .span = content_tok.span },
                        }));
                    } else {
                        return self.failFmt("unexpected token in string template: '{?}'", .{self.peekKind()}, self.currentSpan());
                    }
                }
                const end_tok = try self.expect(.StringEnd, "expected '\"' closing string template");
                return self.allocExpr(.{
                    .string_template = .{
                        .parts = try parts.toOwnedSlice(self.alloc),
                        .span = start_tok.span.merge(end_tok.span),
                    },
                });
            },
            .StringLiteral, .MultiLineStringLiteral => {
                _ = self.advance();
                const unquoted = if (tok.text.len >= 6 and std.mem.startsWith(u8, tok.text, "\"\"\"") and std.mem.endsWith(u8, tok.text, "\"\"\""))
                    tok.text[3 .. tok.text.len - 3]
                else if (tok.text.len >= 2 and tok.text[0] == '"' and tok.text[tok.text.len - 1] == '"')
                    try unescapeKotlinString(self.alloc, tok.text[1 .. tok.text.len - 1])
                else
                    tok.text;
                return self.allocExpr(.{ .string_literal = .{ .value = unquoted, .span = tok.span } });
            },
            .This => {
                _ = self.advance();
                return self.allocExpr(.{ .this = tok.span });
            },
            .Super => {
                _ = self.advance();
                return self.allocExpr(.{ .super = tok.span });
            },
            .LParen => {
                _ = self.advance();
                const expr = try self.parseExpression();
                _ = try self.expect(.RParen, "expected ')'");
                return expr;
            },
            .If => return self.parseIf(),
            .When => return self.parseWhen(),
            .For => return self.parseFor(),
            .While => return self.parseWhile(),
            .Do => return self.parseDoWhile(),
            .Return => return self.parseReturn(),
            .Break => {
                _ = self.advance();
                return self.allocExpr(.{ .break_expr = tok.span });
            },
            .Continue => {
                _ = self.advance();
                return self.allocExpr(.{ .continue_expr = tok.span });
            },
            .LBrace => return self.parseBlockOrLambda(),
            else => {
                if (isIdentifierLike(tok.kind)) {
                    const id = try self.expectIdent("expected identifier");
                    return self.allocExpr(.{ .identifier = id });
                }
                return self.failFmt("unexpected token in expression: '{s}'", .{@tagName(tok.kind)}, tok.span);
            },
        }
    }

    fn wrapAssignmentIfPresent(self: *Parser, target: *const ast.Expression) anyerror!*const ast.Expression {
        const assign_op: ?ast.AssignOp = switch (self.peekKind() orelse return target) {
            .Assign => .assign,
            .PlusAssign => .plus_assign,
            .MinusAssign => .minus_assign,
            .StarAssign => .mul_assign,
            .SlashAssign => .div_assign,
            .PercentAssign => .mod_assign,
            else => null,
        };
        if (assign_op) |op| {
            _ = self.advance();
            const value = try self.parseExpression();
            const span = target.span().merge(value.span());
            const stmts = try self.alloc.alloc(ast.Statement, 1);
            stmts[0] = .{ .assignment = .{ .target = target, .op = op, .value = value, .span = span } };
            return self.allocExpr(.{ .block = .{ .statements = stmts, .span = span } });
        }
        return target;
    }

    pub fn parseIf(self: *Parser) anyerror!*const ast.Expression {
        const if_tok = try self.expect(.If, "expected 'if'");
        _ = try self.expect(.LParen, "expected '(' after 'if'");
        const condition = try self.parseExpression();
        _ = try self.expect(.RParen, "expected ')' after condition");

        const then_expr = try self.parseExpression();
        const then_branch = try self.wrapAssignmentIfPresent(then_expr);
        var else_branch: ?*const ast.Expression = null;
        var end_span = then_branch.span();

        if (self.matchToken(.Else) != null) {
            const else_expr = try self.parseExpression();
            const else_final = try self.wrapAssignmentIfPresent(else_expr);
            end_span = else_final.span();
            else_branch = else_final;
        }

        return self.allocExpr(.{
            .if_expr = .{
                .condition = condition,
                .then_branch = then_branch,
                .else_branch = else_branch,
                .span = if_tok.span.merge(end_span),
            },
        });
    }

    pub fn parseWhen(self: *Parser) anyerror!*const ast.Expression {
        const when_tok = try self.expect(.When, "expected 'when'");
        var subject: ?*const ast.Expression = null;
        if (self.matchToken(.LParen) != null) {
            subject = try self.parseExpression();
            _ = try self.expect(.RParen, "expected ')' after when subject");
        }

        _ = try self.expect(.LBrace, "expected '{' after when");
        var entries: std.ArrayList(ast.WhenEntry) = .empty;

        while (!self.check(.RBrace) and !self.isAtEnd()) {
            while (self.matchToken(.Semicolon) != null) {}
            if (self.check(.RBrace)) break;

            const entry_start = self.currentSpan();
            var conditions: std.ArrayList(ast.WhenCondition) = .empty;

            if (self.matchToken(.Else) != null) {
                // empty conditions = else branch
            } else {
                while (true) {
                    if (self.matchToken(.Is) != null) {
                        const ty = try self.parseType();
                        try conditions.append(self.alloc, .{ .is_type = .{ .type_ref = ty, .is_negated = false } });
                    } else if (self.matchToken(.NotIs) != null) {
                        const ty = try self.parseType();
                        try conditions.append(self.alloc, .{ .is_type = .{ .type_ref = ty, .is_negated = true } });
                    } else if (self.matchToken(.In) != null) {
                        const expr = try self.parseExpression();
                        try conditions.append(self.alloc, .{ .in_range = .{ .expr = expr, .is_negated = false } });
                    } else if (self.matchToken(.NotIn) != null) {
                        const expr = try self.parseExpression();
                        try conditions.append(self.alloc, .{ .in_range = .{ .expr = expr, .is_negated = true } });
                    } else {
                        const expr = try self.parseExpression();
                        try conditions.append(self.alloc, .{ .expression = expr });
                    }
                    if (self.matchToken(.Comma) == null) break;
                }
            }

            _ = try self.expect(.Arrow, "expected '->' in when branch");
            const prev_in_when = self.in_when_body;
            self.in_when_body = true;
            const body = self.parseExpression() catch |err| {
                self.in_when_body = prev_in_when;
                return err;
            };
            self.in_when_body = prev_in_when;
            _ = self.matchToken(.Semicolon);
            const entry_span = entry_start.merge(body.span());
            try entries.append(self.alloc, .{
                .conditions = try conditions.toOwnedSlice(self.alloc),
                .body = body,
                .span = entry_span,
            });
        }

        const rbrace = try self.expect(.RBrace, "expected '}' closing when");
        return self.allocExpr(.{
            .when_expr = .{
                .subject = subject,
                .entries = try entries.toOwnedSlice(self.alloc),
                .span = when_tok.span.merge(rbrace.span),
            },
        });
    }

    pub fn parseFor(self: *Parser) anyerror!*const ast.Expression {
        const for_tok = try self.expect(.For, "expected 'for'");
        _ = try self.expect(.LParen, "expected '(' after 'for'");
        const variable = try self.expectIdent("expected loop variable");
        _ = try self.expect(.In, "expected 'in' after loop variable");
        const iterable = try self.parseExpression();
        _ = try self.expect(.RParen, "expected ')' after iterable");
        const body_expr = try self.parseExpression();
        const body = try self.wrapAssignmentIfPresent(body_expr);

        return self.allocExpr(.{
            .for_expr = .{
                .variable = variable,
                .iterable = iterable,
                .body = body,
                .span = for_tok.span.merge(body.span()),
            },
        });
    }

    pub fn parseWhile(self: *Parser) anyerror!*const ast.Expression {
        const while_tok = try self.expect(.While, "expected 'while'");
        _ = try self.expect(.LParen, "expected '(' after 'while'");
        const condition = try self.parseExpression();
        _ = try self.expect(.RParen, "expected ')' after condition");
        const body_expr = try self.parseExpression();
        const body = try self.wrapAssignmentIfPresent(body_expr);

        return self.allocExpr(.{
            .while_expr = .{
                .condition = condition,
                .body = body,
                .is_do_while = false,
                .span = while_tok.span.merge(body.span()),
            },
        });
    }

    pub fn parseDoWhile(self: *Parser) anyerror!*const ast.Expression {
        const do_tok = try self.expect(.Do, "expected 'do'");
        const body = try self.parseExpression();
        _ = try self.expect(.While, "expected 'while' after do body");
        _ = try self.expect(.LParen, "expected '(' after 'while'");
        const condition = try self.parseExpression();
        const rparen = try self.expect(.RParen, "expected ')'");

        return self.allocExpr(.{
            .while_expr = .{
                .condition = condition,
                .body = body,
                .is_do_while = true,
                .span = do_tok.span.merge(rparen.span),
            },
        });
    }

    pub fn parseReturn(self: *Parser) anyerror!*const ast.Expression {
        const ret_tok = try self.expect(.Return, "expected 'return'");
        var value: ?*const ast.Expression = null;
        var end_span = ret_tok.span;

        if (!self.check(.Semicolon) and !self.check(.RBrace) and !self.isAtEnd() and !self.isStatementStart()) {
            const expr = try self.parseExpression();
            end_span = expr.span();
            value = expr;
        }
        _ = self.matchToken(.Semicolon);

        return self.allocExpr(.{
            .return_expr = .{
                .value = value,
                .span = ret_tok.span.merge(end_span),
            },
        });
    }

    fn parseBlockOrLambda(self: *Parser) anyerror!*const ast.Expression {
        var depth: usize = 0;
        var idx = self.cursor + 1;
        while (idx < self.tokens.len) : (idx += 1) {
            switch (self.tokens[idx].kind) {
                .LBrace => depth += 1,
                .RBrace => {
                    if (depth == 0) break;
                    depth -= 1;
                },
                .Arrow => {
                    if (depth == 0) return self.parseLambda();
                },
                else => {},
            }
        }
        return self.parseBlock();
    }

    pub fn parseBlock(self: *Parser) anyerror!*const ast.Expression {
        const lbrace = try self.expect(.LBrace, "expected '{'");
        var statements: std.ArrayList(ast.Statement) = .empty;

        while (!self.check(.RBrace) and !self.isAtEnd()) {
            while (self.matchToken(.Semicolon) != null) {}
            if (self.check(.RBrace)) break;
            try statements.append(self.alloc, try self.parseStatement());
        }

        const rbrace = try self.expect(.RBrace, "expected '}' closing block");
        return self.allocExpr(.{
            .block = .{
                .statements = try statements.toOwnedSlice(self.alloc),
                .span = lbrace.span.merge(rbrace.span),
            },
        });
    }

    pub fn parseLambda(self: *Parser) anyerror!*const ast.Expression {
        const lbrace = try self.expect(.LBrace, "expected '{'");
        var params: std.ArrayList(ast.Ident) = .empty;

        var has_arrow = false;
        var lookahead = self.cursor;
        while (lookahead < self.tokens.len) : (lookahead += 1) {
            const k = self.tokens[lookahead].kind;
            if (k == .Arrow) {
                has_arrow = true;
                break;
            }
            if (k == .LBrace or k == .RBrace) break;
        }

        if (has_arrow) {
            while (true) {
                try params.append(self.alloc, try self.expectIdent("expected lambda parameter name"));
                if (self.matchToken(.Comma) == null) break;
            }
            _ = try self.expect(.Arrow, "expected '->' in lambda");
        }

        var body: std.ArrayList(ast.Statement) = .empty;
        while (!self.check(.RBrace) and !self.isAtEnd()) {
            while (self.matchToken(.Semicolon) != null) {}
            if (self.check(.RBrace)) break;
            try body.append(self.alloc, try self.parseStatement());
        }

        const rbrace = try self.expect(.RBrace, "expected '}'");
        return self.allocExpr(.{
            .lambda = .{
                .params = try params.toOwnedSlice(self.alloc),
                .body = try body.toOwnedSlice(self.alloc),
                .span = lbrace.span.merge(rbrace.span),
            },
        });
    }

    pub fn parseStatement(self: *Parser) anyerror!ast.Statement {
        const modifiers = try self.parseModifiers();

        if (self.check(.Fun)) {
            return .{ .declaration = .{ .function = try self.parseFunction(modifiers) } };
        } else if (self.check(.Val) or self.check(.Var)) {
            return .{ .declaration = .{ .property = try self.parseProperty(modifiers) } };
        } else if (self.check(.Class) or self.check(.Interface) or self.check(.Object)) {
            return .{ .declaration = .{ .class = try self.parseClass(modifiers) } };
        }

        const expr = try self.parseExpression();

        const assign_op: ?ast.AssignOp = switch (self.peekKind() orelse .Semicolon) {
            .Assign => .assign,
            .PlusAssign => .plus_assign,
            .MinusAssign => .minus_assign,
            .StarAssign => .mul_assign,
            .SlashAssign => .div_assign,
            .PercentAssign => .mod_assign,
            else => null,
        };

        if (assign_op) |op| {
            _ = self.advance();
            const value = try self.parseExpression();
            const span = expr.span().merge(value.span());
            _ = self.matchToken(.Semicolon);
            return .{
                .assignment = .{
                    .target = expr,
                    .op = op,
                    .value = value,
                    .span = span,
                },
            };
        } else {
            _ = self.matchToken(.Semicolon);
            return .{ .expression = expr };
        }
    }
};

fn unescapeKotlinString(alloc: std.mem.Allocator, raw: []const u8) ![]const u8 {
    // Fast zero-copy path when no backslash exists!
    if (std.mem.indexOfScalar(u8, raw, '\\') == null) return raw;

    var out: std.ArrayList(u8) = try .initCapacity(alloc, raw.len);
    var i: usize = 0;
    while (i < raw.len) {
        if (raw[i] == '\\') {
            i += 1;
            if (i < raw.len) {
                switch (raw[i]) {
                    'n' => try out.append(alloc, '\n'),
                    't' => try out.append(alloc, '\t'),
                    'r' => try out.append(alloc, '\r'),
                    '"' => try out.append(alloc, '"'),
                    '\'' => try out.append(alloc, '\''),
                    '\\' => try out.append(alloc, '\\'),
                    '$' => try out.append(alloc, '$'),
                    else => |other| {
                        try out.append(alloc, '\\');
                        try out.append(alloc, other);
                    },
                }
                i += 1;
            } else {
                try out.append(alloc, '\\');
            }
        } else {
            try out.append(alloc, raw[i]);
            i += 1;
        }
    }
    return try out.toOwnedSlice(alloc);
}

test "parse simple function" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun add(a: Int, b: Int): Int {
        \\    return a + b
        \\}
    ;
    var lexer = lexer_mod.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = Parser.init(alloc, tokens, @intCast(code.len));
    const file = try parser.parseFile();

    try std.testing.expectEqual(@as(usize, 1), file.declarations.len);
    switch (file.declarations[0]) {
        .function => |f| {
            try std.testing.expectEqualStrings("add", f.name.name);
            try std.testing.expectEqual(@as(usize, 2), f.value_params.len);
            try std.testing.expectEqualStrings("a", f.value_params[0].name.name);
            try std.testing.expectEqualStrings("b", f.value_params[1].name.name);
            try std.testing.expect(f.return_type != null);
            try std.testing.expect(f.body != null);
        },
        else => return error.TestUnexpectedResult,
    }
}

test "parse when expression" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun check(x: Any): String = when (x) {
        \\    1 -> "one"
        \\    is String -> "string"
        \\    else -> "other"
        \\}
    ;
    var lexer = lexer_mod.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = Parser.init(alloc, tokens, @intCast(code.len));
    const file = try parser.parseFile();
    try std.testing.expectEqual(@as(usize, 1), file.declarations.len);
}

test "parse class with members" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\data class User(val name: String, var age: Int) {
        \\    fun greeting(): String {
        \\        return "Hello " + name
        \\    }
        \\}
    ;
    var lexer = lexer_mod.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = Parser.init(alloc, tokens, @intCast(code.len));
    const file = try parser.parseFile();
    try std.testing.expectEqual(@as(usize, 1), file.declarations.len);
    switch (file.declarations[0]) {
        .class => |c| {
            try std.testing.expectEqualStrings("User", c.name.name);
            try std.testing.expectEqual(ast.ClassKind.data_class, c.kind);
            try std.testing.expectEqual(@as(usize, 2), c.primary_constructor_params.?.len);
            try std.testing.expectEqual(@as(usize, 1), c.declarations.len);
        },
        else => return error.TestUnexpectedResult,
    }
}

test "parse nested string template format" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const code =
        \\fun main() {
        \\    val elapsedMs = 12.345
        \\    println("${"%.3f".format(java.util.Locale.US, elapsedMs)}")
        \\}
    ;
    var lexer = lexer_mod.Lexer.init(code);
    const tokens = try lexer.tokenize(alloc);
    var parser = Parser.init(alloc, tokens, @intCast(code.len));
    const file = try parser.parseFile();
    try std.testing.expectEqual(@as(usize, 1), file.declarations.len);
}
