#![forbid(unsafe_code)]

mod runner;

use runner::{
    cmd_add, cmd_build, cmd_cache, cmd_check, cmd_info, cmd_init, cmd_ir, cmd_lex, cmd_parse,
    cmd_remove, cmd_run, cmd_sync, cmd_test, cmd_toolchain, RunOptions, K3_VERSION,
};
use std::process::ExitCode;

fn print_help() {
    print!(
        "k3 {K3_VERSION} — Native Rust Kotlin CLI, K2 FIR Frontend & Zero-Gradle Runtime

Usage: k3 <command> [options] [args...]

Commands:
  init [name] [--name N]       Initialize a new Kotlin3 project (k3.toml + src/Main.kt)
  add <group:artifact> <ver>   Add Maven dependency and update k3.lock
  remove <group:artifact>      Remove dependency from k3.toml
  sync [--refresh]             Sync Maven dependencies and write k3.lock
  run [file|dir] [opts] [--]   Compile (with SHA-256 cache) and execute Kotlin code
  build [file...|dir] [-o out] Compile Kotlin sources to a JVM JAR
  test [filter]                Compile and execute k3.test suites
  check [file|dir] [--strict]  Run K2 FIR semantic & DFA type checking
  ir <file.kt>                 Dump lowered Kotlin IR
  parse <file.kt>              Parse Kotlin file and summarize AST
  lex <file.kt>                Tokenize Kotlin file with zero-copy spans
  toolchain [status|install]   Inspect or install JDK & Kotlin toolchains
  cache [status|clear]         Inspect or clear ~/.k3/cache
  info                         Show CLI, toolchain, and project info
  help                         Show this help message

Options:
  --fast                       Use the native JVM compiler
  --module NAME[:DEPS[:FRIENDS[:COMMON]]]=DIR  Add a source module, with comma-separated names
  --jvm-class-dir MODULE=DIR    Link classes compiled for a named native module
  --entry FILE                 Select the Kotlin entry source for a native build
  --kotlinc                    Force kotlinc compilation path
  --fat                        Package self-contained fat/uber JAR
  --strict                     Treat FIR warnings/errors as fatal
  --no-cache                   Bypass SHA-256 JAR cache
  -o, --output <path>          Output JAR path for `build`
  -h, --help                   Show help
  -V, --version                Print version
"
    );
}

fn parse_opts(args: &[String]) -> Result<(Vec<String>, RunOptions), String> {
    let mut positional = Vec::new();
    let mut opts = RunOptions {
        strict: false,
        no_cache: false,
        fast: false,
        use_kotlinc: false,
        fat: false,
        output: None,
        args: Vec::new(),
        modules: Vec::new(),
        jvm_class_dirs: Vec::new(),
        entry: None,
    };
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            opts.args.extend_from_slice(&args[i + 1..]);
            break;
        }
        match a.as_str() {
            "--strict" => opts.strict = true,
            "--no-cache" => opts.no_cache = true,
            "--fast" => opts.fast = true,
            "--kotlinc" => opts.use_kotlinc = true,
            "--fat" => opts.fat = true,
            "--module" | "--entry" | "--jvm-class-dir" => {
                let value = args.get(i + 1).filter(|arg| !arg.starts_with('-'))
                    .ok_or_else(|| format!("Missing value for {a}"))?;
                match a.as_str() {
                    "--module" => opts.modules.push(value.clone()),
                    "--jvm-class-dir" => opts.jvm_class_dirs.push(value.clone()),
                    _ => opts.entry = Some(value.clone()),
                }
                i += 1;
            }
            "-o" | "--output" => {
                if i + 1 < args.len() {
                    opts.output = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            _ => positional.push(a.clone()),
        }
        i += 1;
    }
    Ok((positional, opts))
}

fn run_cli() -> Result<(), String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() {
        print_help();
        return Ok(());
    }

    let cmd = raw[0].as_str();
    let rest = &raw[1..];
    match cmd {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        "-V" | "--version" => {
            println!("k3 {K3_VERSION}");
            Ok(())
        }
        "info" => cmd_info(),
        "toolchain" => cmd_toolchain(rest.first().map(String::as_str)),
        "cache" => cmd_cache(rest.first().map(String::as_str)),
        "lex" => {
            let p = rest.first().ok_or("Usage: k3 lex <file.kt>")?;
            cmd_lex(p)
        }
        "parse" => {
            let p = rest.first().ok_or("Usage: k3 parse <file.kt>")?;
            cmd_parse(p)
        }
        "ir" => {
            let p = rest.first().ok_or("Usage: k3 ir <file.kt>")?;
            cmd_ir(p)
        }
        "check" => {
            let (pos, opts) = parse_opts(rest)?;
            cmd_check(pos.first().map(String::as_str), opts.strict)
        }
        "init" => {
            let mut name = None;
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--name" && i + 1 < rest.len() {
                    name = Some(rest[i + 1].as_str());
                    i += 1;
                } else if !rest[i].starts_with('-') {
                    name = Some(rest[i].as_str());
                }
                i += 1;
            }
            cmd_init(name)
        }
        "add" => {
            let mut dev = false;
            let mut pos = Vec::new();
            for a in rest {
                if a == "--dev" {
                    dev = true;
                } else {
                    pos.push(a.as_str());
                }
            }
            let coord = pos.first().copied().ok_or("Usage: k3 add <group:artifact> <version>")?;
            let ver = pos.get(1).copied().ok_or("Usage: k3 add <group:artifact> <version>")?;
            cmd_add(coord, ver, dev)
        }
        "remove" => {
            let coord = rest.first().ok_or("Usage: k3 remove <group:artifact>")?;
            cmd_remove(coord)
        }
        "sync" => {
            let refresh = rest.iter().any(|a| a == "--refresh");
            cmd_sync(refresh)
        }
        "run" => {
            let (pos, opts) = parse_opts(rest)?;
            cmd_run(&pos, &opts)
        }
        "build" => {
            let (pos, opts) = parse_opts(rest)?;
            cmd_build(&pos, &opts)
        }
        "test" => {
            let (pos, opts) = parse_opts(rest)?;
            cmd_test(pos.first().map(String::as_str), &opts)
        }
        other => Err(format!("Unknown command '{other}'. Try `k3 help`.")),
    }
}

fn main() -> ExitCode {
    if let Err(err) = run_cli() {
        eprintln!("error: {err}");
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
