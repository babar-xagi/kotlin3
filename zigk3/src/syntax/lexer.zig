const std = @import("std");
pub const Span = @import("span.zig").Span;
pub const TokenKind = @import("token.zig").TokenKind;
const token_mod = @import("token.zig");

pub const Token = struct {
    kind: TokenKind,
    text: []const u8,
    span: Span,
};

pub const LexError = struct {
    span: Span,
    text: []const u8,
};

pub const Lexer = struct {
    source: []const u8,
    pos: usize,
    last_error: ?LexError,

    pub fn init(source: []const u8) Lexer {
        return .{
            .source = source,
            .pos = 0,
            .last_error = null,
        };
    }

    pub fn tokenize(self: *Lexer, alloc: std.mem.Allocator) ![]Token {
        // Rough initial capacity estimate: ~1 token per 4 bytes cuts reallocs dramatically
        var tokens: std.ArrayList(Token) = try .initCapacity(alloc, @max(16, self.source.len / 4));
        try self.tokenizeMode(alloc, &tokens, null);
        return try tokens.toOwnedSlice(alloc);
    }

    fn skipTrivia(self: *Lexer) void {
        const src = self.source;
        const n = src.len;
        while (self.pos < n) {
            const c = src[self.pos];
            if (c == ' ' or c == '\t' or c == '\r' or c == '\n' or c == '\x0c') {
                self.pos += 1;
                continue;
            }
            if (c == '/' and self.pos + 1 < n) {
                const next = src[self.pos + 1];
                if (next == '/') {
                    self.pos += 2;
                    while (self.pos < n and src[self.pos] != '\n' and src[self.pos] != '\r') {
                        self.pos += 1;
                    }
                    continue;
                } else if (next == '*') {
                    var i = self.pos + 2;
                    var closed = false;
                    while (i + 1 < n) {
                        if (src[i] == '*' and src[i + 1] == '/') {
                            i += 2;
                            closed = true;
                            break;
                        }
                        i += 1;
                    }
                    if (closed) {
                        self.pos = i;
                        continue;
                    }
                }
            }
            break;
        }
    }

    fn isIdentStart(c: u8) bool {
        return (c >= 'a' and c <= 'z') or (c >= 'A' and c <= 'Z') or c == '_';
    }

    fn isIdentCont(c: u8) bool {
        return isIdentStart(c) or (c >= '0' and c <= '9');
    }

    fn isHexDigit(c: u8) bool {
        return (c >= '0' and c <= '9') or (c >= 'a' and c <= 'f') or (c >= 'A' and c <= 'F');
    }

    fn nextRawToken(self: *Lexer) !?Token {
        self.skipTrivia();
        const src = self.source;
        const n = src.len;
        if (self.pos >= n) return null;

        const start = self.pos;
        const c = src[start];

        // Triple quote or single quote
        if (c == '"') {
            if (start + 2 < n and src[start + 1] == '"' and src[start + 2] == '"') {
                self.pos = start + 3;
                return .{ .kind = .TripleQuote, .text = src[start..self.pos], .span = Span.init(@intCast(start), @intCast(self.pos)) };
            }
            self.pos = start + 1;
            return .{ .kind = .Quote, .text = src[start..self.pos], .span = Span.init(@intCast(start), @intCast(self.pos)) };
        }

        // Identifiers and Keywords
        if (isIdentStart(c)) {
            var end = start + 1;
            while (end < n and isIdentCont(src[end])) : (end += 1) {}
            const word = src[start..end];
            // Check "as?"
            if (std.mem.eql(u8, word, "as") and end < n and src[end] == '?') {
                self.pos = end + 1;
                return .{ .kind = .AsSafe, .text = src[start..self.pos], .span = Span.init(@intCast(start), @intCast(self.pos)) };
            }
            self.pos = end;
            const kind = token_mod.keywords.get(word) orelse .Identifier;
            return .{ .kind = kind, .text = word, .span = Span.init(@intCast(start), @intCast(end)) };
        }

        // Backticked identifier
        if (c == '`') {
            var end = start + 1;
            while (end < n and src[end] != '`' and src[end] != '\r' and src[end] != '\n') : (end += 1) {}
            if (end < n and src[end] == '`') {
                end += 1;
                self.pos = end;
                return .{ .kind = .Identifier, .text = src[start..end], .span = Span.init(@intCast(start), @intCast(end)) };
            }
        }

        // Numeric literals
        if (c >= '0' and c <= '9') {
            return try self.lexNumber(start);
        }

        // Character literal: '(\\.|[^\\'\r\n])'
        if (c == '\'') {
            var i = start + 1;
            if (i < n and src[i] == '\\') {
                i += 1;
                if (i < n) i += 1;
            } else if (i < n and src[i] != '\'' and src[i] != '\r' and src[i] != '\n') {
                i += 1;
            }
            if (i < n and src[i] == '\'' and i > start + 1) {
                self.pos = i + 1;
                return .{ .kind = .CharLiteral, .text = src[start..self.pos], .span = Span.init(@intCast(start), @intCast(self.pos)) };
            }
            self.pos = @min(n, start + 1);
            self.last_error = .{ .span = Span.init(@intCast(start), @intCast(self.pos)), .text = src[start..self.pos] };
            return error.LexError;
        }

        // Multi-character & single-character operators/punctuation
        const kind: TokenKind = switch (c) {
            '(' => blk: {
                self.pos = start + 1;
                break :blk .LParen;
            },
            ')' => blk: {
                self.pos = start + 1;
                break :blk .RParen;
            },
            '{' => blk: {
                self.pos = start + 1;
                break :blk .LBrace;
            },
            '}' => blk: {
                self.pos = start + 1;
                break :blk .RBrace;
            },
            '[' => blk: {
                self.pos = start + 1;
                break :blk .LBracket;
            },
            ']' => blk: {
                self.pos = start + 1;
                break :blk .RBracket;
            },
            ',' => blk: {
                self.pos = start + 1;
                break :blk .Comma;
            },
            ';' => blk: {
                self.pos = start + 1;
                break :blk .Semicolon;
            },
            '@' => blk: {
                self.pos = start + 1;
                break :blk .At;
            },
            '<' => blk: {
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .LessEq;
                }
                self.pos = start + 1;
                break :blk .LAngle;
            },
            '>' => blk: {
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .GreaterEq;
                }
                self.pos = start + 1;
                break :blk .RAngle;
            },
            '.' => blk: {
                if (start + 2 < n and src[start + 1] == '.' and src[start + 2] == '<') {
                    self.pos = start + 3;
                    break :blk .DotDotLess;
                }
                if (start + 1 < n and src[start + 1] == '.') {
                    self.pos = start + 2;
                    break :blk .DotDot;
                }
                self.pos = start + 1;
                break :blk .Dot;
            },
            ':' => blk: {
                if (start + 1 < n and src[start + 1] == ':') {
                    self.pos = start + 2;
                    break :blk .ColonColon;
                }
                self.pos = start + 1;
                break :blk .Colon;
            },
            '?' => blk: {
                if (start + 1 < n and src[start + 1] == '.') {
                    self.pos = start + 2;
                    break :blk .SafeNav;
                }
                if (start + 1 < n and src[start + 1] == ':') {
                    self.pos = start + 2;
                    break :blk .Elvis;
                }
                self.pos = start + 1;
                break :blk .Question;
            },
            '=' => blk: {
                if (start + 2 < n and src[start + 1] == '=' and src[start + 2] == '=') {
                    self.pos = start + 3;
                    break :blk .EqEqEq;
                }
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .EqEq;
                }
                if (start + 1 < n and src[start + 1] == '>') {
                    self.pos = start + 2;
                    break :blk .DoubleArrow;
                }
                self.pos = start + 1;
                break :blk .Assign;
            },
            '!' => blk: {
                if (start + 2 < n and src[start + 1] == '=' and src[start + 2] == '=') {
                    self.pos = start + 3;
                    break :blk .ExclEqEq;
                }
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .ExclEq;
                }
                if (start + 1 < n and src[start + 1] == '!') {
                    self.pos = start + 2;
                    break :blk .BangBang;
                }
                if (start + 2 < n and src[start + 1] == 'i' and src[start + 2] == 'n' and
                    (start + 3 >= n or !isIdentCont(src[start + 3])))
                {
                    self.pos = start + 3;
                    break :blk .NotIn;
                }
                if (start + 2 < n and src[start + 1] == 'i' and src[start + 2] == 's' and
                    (start + 3 >= n or !isIdentCont(src[start + 3])))
                {
                    self.pos = start + 3;
                    break :blk .NotIs;
                }
                self.pos = start + 1;
                break :blk .Excl;
            },
            '+' => blk: {
                if (start + 1 < n and src[start + 1] == '+') {
                    self.pos = start + 2;
                    break :blk .PlusPlus;
                }
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .PlusAssign;
                }
                self.pos = start + 1;
                break :blk .Plus;
            },
            '-' => blk: {
                if (start + 1 < n and src[start + 1] == '-') {
                    self.pos = start + 2;
                    break :blk .MinusMinus;
                }
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .MinusAssign;
                }
                if (start + 1 < n and src[start + 1] == '>') {
                    self.pos = start + 2;
                    break :blk .Arrow;
                }
                self.pos = start + 1;
                break :blk .Minus;
            },
            '*' => blk: {
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .StarAssign;
                }
                self.pos = start + 1;
                break :blk .Star;
            },
            '/' => blk: {
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .SlashAssign;
                }
                self.pos = start + 1;
                break :blk .Slash;
            },
            '%' => blk: {
                if (start + 1 < n and src[start + 1] == '=') {
                    self.pos = start + 2;
                    break :blk .PercentAssign;
                }
                self.pos = start + 1;
                break :blk .Percent;
            },
            '&' => blk: {
                if (start + 1 < n and src[start + 1] == '&') {
                    self.pos = start + 2;
                    break :blk .AndAnd;
                }
                self.pos = start + 1;
                self.last_error = .{ .span = Span.init(@intCast(start), @intCast(self.pos)), .text = src[start..self.pos] };
                return error.LexError;
            },
            '|' => blk: {
                if (start + 1 < n and src[start + 1] == '|') {
                    self.pos = start + 2;
                    break :blk .OrOr;
                }
                self.pos = start + 1;
                self.last_error = .{ .span = Span.init(@intCast(start), @intCast(self.pos)), .text = src[start..self.pos] };
                return error.LexError;
            },
            else => {
                self.pos = start + 1;
                self.last_error = .{ .span = Span.init(@intCast(start), @intCast(self.pos)), .text = src[start..self.pos] };
                return error.LexError;
            },
        };

        return .{
            .kind = kind,
            .text = src[start..self.pos],
            .span = Span.init(@intCast(start), @intCast(self.pos)),
        };
    }

    fn lexNumber(self: *Lexer, start: usize) !Token {
        const src = self.source;
        const n = src.len;

        // Hex literal: 0x...
        if (src[start] == '0' and start + 1 < n and (src[start + 1] == 'x' or src[start + 1] == 'X')) {
            var i = start + 2;
            const dstart = i;
            while (i < n and (isHexDigit(src[i]) or src[i] == '_')) : (i += 1) {}
            if (i > dstart) {
                if (i < n and (src[i] == 'u' or src[i] == 'U')) i += 1;
                if (i < n and (src[i] == 'l' or src[i] == 'L')) i += 1;
                self.pos = i;
                return .{ .kind = .IntegerLiteral, .text = src[start..i], .span = Span.init(@intCast(start), @intCast(i)) };
            }
        }

        // Binary literal: 0b...
        if (src[start] == '0' and start + 1 < n and (src[start + 1] == 'b' or src[start + 1] == 'B')) {
            var i = start + 2;
            const dstart = i;
            while (i < n and (src[i] == '0' or src[i] == '1' or src[i] == '_')) : (i += 1) {}
            if (i > dstart) {
                if (i < n and (src[i] == 'u' or src[i] == 'U')) i += 1;
                if (i < n and (src[i] == 'l' or src[i] == 'L')) i += 1;
                self.pos = i;
                return .{ .kind = .IntegerLiteral, .text = src[start..i], .span = Span.init(@intCast(start), @intCast(i)) };
            }
        }

        // Decimal integer or float
        var i = start;
        while (i < n and ((src[i] >= '0' and src[i] <= '9') or src[i] == '_')) : (i += 1) {}

        var is_float = false;
        // Look ahead for '.' followed by a digit (do NOT consume '..' range operator!)
        if (i + 1 < n and src[i] == '.' and (src[i + 1] >= '0' and src[i + 1] <= '9')) {
            is_float = true;
            i += 1;
            while (i < n and ((src[i] >= '0' and src[i] <= '9') or src[i] == '_')) : (i += 1) {}
        }

        // Optional exponent
        if (i < n and (src[i] == 'e' or src[i] == 'E')) {
            var exp_i = i + 1;
            if (exp_i < n and (src[exp_i] == '+' or src[exp_i] == '-')) exp_i += 1;
            if (exp_i < n and (src[exp_i] >= '0' and src[exp_i] <= '9')) {
                is_float = true;
                i = exp_i;
                while (i < n and (src[i] >= '0' and src[i] <= '9')) : (i += 1) {}
            }
        }

        if (is_float) {
            if (i < n and (src[i] == 'f' or src[i] == 'F')) i += 1;
            self.pos = i;
            return .{ .kind = .FloatLiteral, .text = src[start..i], .span = Span.init(@intCast(start), @intCast(i)) };
        }

        if (i < n and (src[i] == 'u' or src[i] == 'U')) i += 1;
        if (i < n and (src[i] == 'l' or src[i] == 'L')) i += 1;
        self.pos = i;
        return .{ .kind = .IntegerLiteral, .text = src[start..i], .span = Span.init(@intCast(start), @intCast(i)) };
    }

    fn tokenizeMode(
        self: *Lexer,
        alloc: std.mem.Allocator,
        tokens: *std.ArrayList(Token),
        brace_depth: ?*usize,
    ) anyerror!void {
        while (try self.nextRawToken()) |tok| {
            switch (tok.kind) {
                .Quote => {
                    try self.handleString(alloc, tok.span.start, false, tokens);
                },
                .TripleQuote => {
                    try self.handleString(alloc, tok.span.start, true, tokens);
                },
                .LBrace => {
                    if (brace_depth) |d| {
                        d.* += 1;
                    }
                    try tokens.append(alloc, tok);
                },
                .RBrace => {
                    if (brace_depth) |d| {
                        if (d.* == 0) return;
                        d.* -= 1;
                    }
                    try tokens.append(alloc, tok);
                },
                else => {
                    try tokens.append(alloc, tok);
                },
            }
        }
    }

    fn handleString(
        self: *Lexer,
        alloc: std.mem.Allocator,
        quote_start: usize,
        is_triple: bool,
        tokens: *std.ArrayList(Token),
    ) anyerror!void {
        const delim: []const u8 = if (is_triple) "\"\"\"" else "\"";
        const delim_len = delim.len;
        const content_start = quote_start + delim_len;
        const src = self.source;
        const len = src.len;

        var has_interpolation = false;
        var i = content_start;
        var closing_pos: ?usize = null;

        while (i < len) {
            if (std.mem.startsWith(u8, src[i..], delim)) {
                closing_pos = i;
                break;
            }
            if (!is_triple and src[i] == '\\') {
                i += @min(2, len - i);
                continue;
            }
            if (src[i] == '$' and i + 1 < len) {
                if (src[i + 1] == '{' or (src[i + 1] >= 'a' and src[i + 1] <= 'z') or (src[i + 1] >= 'A' and src[i + 1] <= 'Z') or src[i + 1] == '_') {
                    has_interpolation = true;
                    break;
                }
            }
            i += 1;
        }

        if (!has_interpolation) {
            const close = closing_pos orelse blk: {
                var found: ?usize = null;
                while (i < len) {
                    if (std.mem.startsWith(u8, src[i..], delim)) {
                        found = i;
                        break;
                    }
                    if (!is_triple and src[i] == '\\') {
                        i += @min(2, len - i);
                        continue;
                    }
                    i += 1;
                }
                break :blk found orelse len;
            };
            const end_pos = @min(close + delim_len, len);
            const kind: TokenKind = if (is_triple) .MultiLineStringLiteral else .StringLiteral;
            try tokens.append(alloc, .{
                .kind = kind,
                .text = src[quote_start..end_pos],
                .span = Span.init(@intCast(quote_start), @intCast(end_pos)),
            });
            self.pos = end_pos;
            return;
        }

        try tokens.append(alloc, .{
            .kind = .StringStart,
            .text = src[quote_start..content_start],
            .span = Span.init(@intCast(quote_start), @intCast(content_start)),
        });

        var pos = content_start;
        while (pos < len) {
            if (std.mem.startsWith(u8, src[pos..], delim)) {
                const end_pos = pos + delim_len;
                try tokens.append(alloc, .{
                    .kind = .StringEnd,
                    .text = src[pos..end_pos],
                    .span = Span.init(@intCast(pos), @intCast(end_pos)),
                });
                self.pos = end_pos;
                return;
            }

            if (pos + 1 < len and src[pos] == '$' and src[pos + 1] == '{') {
                try tokens.append(alloc, .{
                    .kind = .TemplateExprStart,
                    .text = src[pos .. pos + 2],
                    .span = Span.init(@intCast(pos), @intCast(pos + 2)),
                });
                self.pos = pos + 2;
                var depth: usize = 0;
                try self.tokenizeMode(alloc, tokens, &depth);
                const rbrace_end = self.pos;
                const rbrace_start = if (rbrace_end > 0) rbrace_end - 1 else rbrace_end;
                try tokens.append(alloc, .{
                    .kind = .TemplateExprEnd,
                    .text = src[rbrace_start..rbrace_end],
                    .span = Span.init(@intCast(rbrace_start), @intCast(rbrace_end)),
                });
                pos = rbrace_end;
            } else if (src[pos] == '$' and pos + 1 < len and isIdentStart(src[pos + 1])) {
                const start_id = pos + 1;
                var end_id = start_id;
                while (end_id < len and isIdentCont(src[end_id])) : (end_id += 1) {}
                try tokens.append(alloc, .{
                    .kind = .TemplateExprStart,
                    .text = src[pos .. pos + 1],
                    .span = Span.init(@intCast(pos), @intCast(pos + 1)),
                });
                try tokens.append(alloc, .{
                    .kind = .Identifier,
                    .text = src[start_id..end_id],
                    .span = Span.init(@intCast(start_id), @intCast(end_id)),
                });
                try tokens.append(alloc, .{
                    .kind = .TemplateExprEnd,
                    .text = "",
                    .span = Span.init(@intCast(end_id), @intCast(end_id)),
                });
                pos = end_id;
                self.pos = pos;
            } else {
                const start_lit = pos;
                while (pos < len and !std.mem.startsWith(u8, src[pos..], delim)) {
                    if (pos + 1 < len and src[pos] == '$' and (src[pos + 1] == '{' or isIdentStart(src[pos + 1]))) {
                        break;
                    }
                    if (!is_triple and src[pos] == '\\') {
                        pos += @min(2, len - pos);
                    } else {
                        pos += 1;
                    }
                }
                if (pos > start_lit) {
                    try tokens.append(alloc, .{
                        .kind = .StringContent,
                        .text = src[start_lit..pos],
                        .span = Span.init(@intCast(start_lit), @intCast(pos)),
                    });
                    self.pos = pos;
                }
            }
        }

        try tokens.append(alloc, .{
            .kind = .StringEnd,
            .text = "",
            .span = Span.init(@intCast(quote_start), @intCast(pos)),
        });
        self.pos = pos;
    }
};

test "simple function lexing" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const source =
        \\fun main(args: Array<String>) {
        \\    val message = "Hello, Kotlin3!"
        \\    println(message)
        \\}
    ;
    var lexer = Lexer.init(source);
    const tokens = try lexer.tokenize(alloc);
    const expected = [_]TokenKind{
        .Fun, .Identifier, .LParen, .Identifier, .Colon, .Identifier, .LAngle, .Identifier, .RAngle, .RParen, .LBrace,
        .Val, .Identifier, .Assign, .StringLiteral,
        .Identifier, .LParen, .Identifier, .RParen,
        .RBrace,
    };
    try std.testing.expectEqual(expected.len, tokens.len);
    for (expected, 0..) |ek, i| {
        try std.testing.expectEqual(ek, tokens[i].kind);
    }
}

test "operators and numbers lexing" {
    var arena_state = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena_state.deinit();
    const alloc = arena_state.allocator();

    const source = "1 + 2 * 3.14 == 7.28 && a?.b ?: 0";
    var lexer = Lexer.init(source);
    const tokens = try lexer.tokenize(alloc);
    const expected = [_]TokenKind{
        .IntegerLiteral, .Plus, .IntegerLiteral, .Star, .FloatLiteral,
        .EqEq, .FloatLiteral, .AndAnd, .Identifier, .SafeNav, .Identifier, .Elvis, .IntegerLiteral,
    };
    try std.testing.expectEqual(expected.len, tokens.len);
    for (expected, 0..) |ek, i| {
        try std.testing.expectEqual(ek, tokens[i].kind);
    }
}
