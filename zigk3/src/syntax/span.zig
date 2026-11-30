const std = @import("std");

pub const Span = struct {
    start: u32 = 0,
    end: u32 = 0,

    pub fn init(start: u32, end: u32) Span {
        return .{ .start = start, .end = end };
    }

    pub fn empty(offset: u32) Span {
        return .{ .start = offset, .end = offset };
    }

    pub fn merge(self: Span, other: Span) Span {
        return .{
            .start = @min(self.start, other.start),
            .end = @max(self.end, other.end),
        };
    }

    pub fn len(self: Span) usize {
        if (self.end <= self.start) return 0;
        return @intCast(self.end - self.start);
    }

    pub fn isEmpty(self: Span) bool {
        return self.start >= self.end;
    }

    pub fn format(self: Span, w: *std.Io.Writer) std.Io.Writer.Error!void {
        try w.print("{d}..{d}", .{ self.start, self.end });
    }
};

test "span operations" {
    const a = Span.init(4, 10);
    const b = Span.init(12, 20);
    const merged = a.merge(b);
    try std.testing.expectEqual(@as(u32, 4), merged.start);
    try std.testing.expectEqual(@as(u32, 20), merged.end);
    try std.testing.expectEqual(@as(usize, 16), merged.len());
    try std.testing.expect(Span.empty(5).isEmpty());
}
