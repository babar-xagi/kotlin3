const std = @import("std");
const Span = @import("syntax").Span;

pub const DiagnosticSeverity = enum {
    err,
    warning,
    info,
};

pub const DiagnosticCode = union(enum) {
    unresolved_reference: []const u8,
    type_mismatch: struct { expected: []const u8, actual: []const u8 },
    val_reassignment: []const u8,
    condition_must_be_boolean: []const u8,
    wrong_number_of_arguments: struct { expected: usize, actual: usize },
    duplicate_declaration: []const u8,
    cannot_infer_type: []const u8,
    suspend_call_outside_coroutine: []const u8,
    abstract_member_not_implemented: struct { class_name: []const u8, member: []const u8 },

    pub fn format(self: DiagnosticCode, w: *std.Io.Writer) std.Io.Writer.Error!void {
        switch (self) {
            .unresolved_reference => |name| try w.print("Unresolved reference: '{s}'", .{name}),
            .type_mismatch => |tm| try w.print("Type mismatch: inferred type is '{s}' but '{s}' was expected", .{ tm.actual, tm.expected }),
            .val_reassignment => |name| try w.print("Val cannot be reassigned: '{s}'", .{name}),
            .condition_must_be_boolean => |actual| try w.print("Condition must be of type 'Boolean', found '{s}'", .{actual}),
            .wrong_number_of_arguments => |wa| try w.print("Wrong number of arguments: expected {d}, found {d}", .{ wa.expected, wa.actual }),
            .duplicate_declaration => |name| try w.print("Conflicting declaration: '{s}'", .{name}),
            .cannot_infer_type => |name| try w.print("Cannot infer type for '{s}', please specify type explicitly", .{name}),
            .suspend_call_outside_coroutine => |name| try w.print("Suspend function '{s}' should be called only from a coroutine or another suspend function", .{name}),
            .abstract_member_not_implemented => |am| try w.print("Class '{s}' is not abstract and does not implement abstract member '{s}'", .{ am.class_name, am.member }),
        }
    }
};

pub const Diagnostic = struct {
    severity: DiagnosticSeverity,
    code: DiagnosticCode,
    span: Span,

    pub fn err(code: DiagnosticCode, s: Span) Diagnostic {
        return .{ .severity = .err, .code = code, .span = s };
    }

    pub fn warning(code: DiagnosticCode, s: Span) Diagnostic {
        return .{ .severity = .warning, .code = code, .span = s };
    }

    pub fn formatWithSource(self: Diagnostic, alloc: std.mem.Allocator, source: []const u8, file_name: []const u8) ![]const u8 {
        const lc = computeLineCol(source, self.span.start);
        const sev_str: []const u8 = switch (self.severity) {
            .err => "error",
            .warning => "warning",
            .info => "info",
        };
        const snippet = extractLineSnippet(source, lc.line);

        var aw = std.Io.Writer.Allocating.init(alloc);
        const w = &aw.writer;
        try w.print("{s}:{d}:{d}: {s}: {f}\n{s}\n", .{ file_name, lc.line, lc.col, sev_str, self.code, snippet });
        const spaces = if (lc.col > 1) lc.col - 1 else 0;
        for (0..spaces) |_| try w.writeByte(' ');
        try w.writeByte('^');
        return try aw.toOwnedSlice();
    }
};

fn computeLineCol(source: []const u8, offset: usize) struct { line: usize, col: usize } {
    var line: usize = 1;
    var col: usize = 1;
    const limit = @min(offset, source.len);
    var i: usize = 0;
    while (i < limit) {
        if (source[i] == '\n') {
            line += 1;
            col = 1;
            i += 1;
        } else {
            const seq_len = std.unicode.utf8ByteSequenceLength(source[i]) catch 1;
            i += @min(seq_len, limit - i);
            col += 1;
        }
    }
    return .{ .line = line, .col = col };
}

fn extractLineSnippet(source: []const u8, target_line: usize) []const u8 {
    var it = std.mem.splitScalar(u8, source, '\n');
    var current_line: usize = 1;
    while (it.next()) |line_str| : (current_line += 1) {
        if (current_line == target_line) {
            if (line_str.len > 0 and line_str[line_str.len - 1] == '\r') {
                return line_str[0 .. line_str.len - 1];
            }
            return line_str;
        }
    }
    return "";
}
