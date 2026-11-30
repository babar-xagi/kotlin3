const std = @import("std");

pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{});
    const optimize = b.option(std.lang.Optimize, "optimize", "Prioritize performance, safety, or binary size (default: fast)") orelse .fast;
    const strip = b.option(bool, "strip", "Strip debug symbols from binary") orelse (optimize == .fast or optimize == .small);

    // Embed Runtime.kt and Test.kt directly from ../runtime without duplicating files
    const wf = b.addWriteFiles();
    _ = wf.addCopyFile(b.path("../runtime/src/main/kotlin/k3/runtime/Runtime.kt"), "Runtime.kt");
    _ = wf.addCopyFile(b.path("../runtime/src/main/kotlin/k3/test/Test.kt"), "Test.kt");
    _ = wf.addCopyFile(b.path("../examples/02_control_flow/main.kt"), "ex2.kt");
    _ = wf.addCopyFile(b.path("../examples/03_classes_and_interfaces/main.kt"), "ex3.kt");
    _ = wf.addCopyFile(b.path("../examples/04_lambdas_and_collections/main.kt"), "ex4.kt");
    const embedded_zig = wf.add("embedded_runtime.zig",
        \\pub const runtime_kt = @embedFile("Runtime.kt");
        \\pub const test_kt = @embedFile("Test.kt");
        \\pub const ex2_kt = @embedFile("ex2.kt");
        \\pub const ex3_kt = @embedFile("ex3.kt");
        \\pub const ex4_kt = @embedFile("ex4.kt");
    );

    const embedded_mod = b.createModule(.{
        .root_source_file = embedded_zig,
        .target = target,
        .optimize = optimize,
    });

    const syntax_mod = b.addModule("syntax", .{
        .root_source_file = b.path("src/syntax/syntax.zig"),
        .target = target,
        .optimize = optimize,
    });

    const fir_mod = b.addModule("fir", .{
        .root_source_file = b.path("src/fir/fir.zig"),
        .target = target,
        .optimize = optimize,
        .imports = &.{
            .{ .name = "syntax", .module = syntax_mod },
        },
    });

    const ir_mod = b.addModule("ir", .{
        .root_source_file = b.path("src/ir/ir.zig"),
        .target = target,
        .optimize = optimize,
        .imports = &.{
            .{ .name = "syntax", .module = syntax_mod },
            .{ .name = "fir", .module = fir_mod },
        },
    });

    const jvm_mod = b.addModule("jvm", .{
        .root_source_file = b.path("src/jvm/jvm.zig"),
        .target = target,
        .optimize = optimize,
        .imports = &.{
            .{ .name = "syntax", .module = syntax_mod },
            .{ .name = "embedded_runtime", .module = embedded_mod },
        },
    });

    const pkg_mod = b.addModule("pkg", .{
        .root_source_file = b.path("src/pkg/pkg.zig"),
        .target = target,
        .optimize = optimize,
        .imports = &.{
            .{ .name = "embedded_runtime", .module = embedded_mod },
        },
    });

    const exe_mod = b.createModule(.{
        .root_source_file = b.path("src/main.zig"),
        .target = target,
        .optimize = optimize,
        .strip = strip,
        .omit_frame_pointer = if (optimize == .fast) true else null,
        .imports = &.{
            .{ .name = "syntax", .module = syntax_mod },
            .{ .name = "fir", .module = fir_mod },
            .{ .name = "ir", .module = ir_mod },
            .{ .name = "jvm", .module = jvm_mod },
            .{ .name = "pkg", .module = pkg_mod },
        },
    });

    const exe = b.addExecutable(.{
        .name = "k3",
        .root_module = exe_mod,
    });
    b.installArtifact(exe);

    const run_cmd = b.addRunArtifact(exe);
    run_cmd.step.dependOn(b.getInstallStep());
    run_cmd.addPassthruArgs();
    const run_step = b.step("run", "Run k3 CLI");
    run_step.dependOn(&run_cmd.step);

    const test_mod = b.createModule(.{
        .root_source_file = b.path("src/tests.zig"),
        .target = target,
        .optimize = optimize,
        .imports = &.{
            .{ .name = "syntax", .module = syntax_mod },
            .{ .name = "fir", .module = fir_mod },
            .{ .name = "ir", .module = ir_mod },
            .{ .name = "jvm", .module = jvm_mod },
            .{ .name = "pkg", .module = pkg_mod },
            .{ .name = "embedded_runtime", .module = embedded_mod },
        },
    });

    const unit_tests = b.addTest(.{
        .root_module = test_mod,
    });
    const run_unit_tests = b.addRunArtifact(unit_tests);

    const syntax_tests = b.addTest(.{ .root_module = syntax_mod });
    const fir_tests = b.addTest(.{ .root_module = fir_mod });
    const ir_tests = b.addTest(.{ .root_module = ir_mod });
    const jvm_tests = b.addTest(.{ .root_module = jvm_mod });
    const pkg_tests = b.addTest(.{ .root_module = pkg_mod });

    const test_step = b.step("test", "Run all zigk3 unit tests");
    test_step.dependOn(&run_unit_tests.step);
    test_step.dependOn(&b.addRunArtifact(syntax_tests).step);
    test_step.dependOn(&b.addRunArtifact(fir_tests).step);
    test_step.dependOn(&b.addRunArtifact(ir_tests).step);
    test_step.dependOn(&b.addRunArtifact(jvm_tests).step);
    test_step.dependOn(&b.addRunArtifact(pkg_tests).step);
}
