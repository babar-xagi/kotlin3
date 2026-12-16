use k3_fir::FirResolver;
use k3_ir::{format_ir_file, Fir2IrConverter, LoweringPipeline};
use k3_jvm::{JvmModule, JvmSource, compile_modules_with_java, compile_to_jar};
use k3_pkg::fs_util::{collect_kt_files, ensure_dir, hash_sources_and_tag};
use k3_pkg::manifest::K3Manifest;
use k3_pkg::maven::{maven_rel_path, resolve_dependencies};
use k3_pkg::{
    add_dependency, build_fat_jar, ensure_runtime_jar, init_project, install_toolchains,
    remove_dependency, sync_project, JarCache, K3Lockfile, ToolchainInfo,
};
use k3_syntax::ast::{ClassKind, Declaration, Expr};
use k3_syntax::{KtFile, Lexer, Parser};
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const K3_VERSION: &str = "0.10.0";

pub struct RunOptions {
    pub strict: bool,
    pub no_cache: bool,
    pub fast: bool,
    pub use_kotlinc: bool,
    pub fat: bool,
    pub output: Option<String>,
    pub args: Vec<String>,
    pub modules: Vec<String>,
    pub jvm_class_dirs: Vec<String>,
    pub entry: Option<String>,
}

pub fn cmd_lex(path: &str) -> Result<(), String> {
    let src = fs::read_to_string(path).map_err(|e| format!("Cannot read '{path}': {e}"))?;
    let mut lexer = Lexer::new(&src);
    let tokens = lexer
        .tokenize()
        .map_err(|e| format!("Lex error at {}..{}: {}", e.span.start, e.span.end, e.text))?;
    let stdout = io::stdout();
    let mut w = BufWriter::new(stdout.lock());
    for tok in &tokens {
        let _ = writeln!(
            w,
            "[{:04}..{:04}] {:<24} {:?}",
            tok.span.start,
            tok.span.end,
            tok.kind.tag_name(),
            tok.text
        );
    }
    let _ = writeln!(w, "Total tokens: {}", tokens.len());
    let _ = w.flush();
    Ok(())
}

pub fn cmd_parse(path: &str) -> Result<(), String> {
    let src = fs::read_to_string(path).map_err(|e| format!("Cannot read '{path}': {e}"))?;
    let file = Parser::from_source(&src)
        .and_then(|p| p.parse_file())
        .map_err(|e| format!("Parse error at {}..{}: {}", e.span.start, e.span.end, e.message))?;
    let stdout = io::stdout();
    let mut w = BufWriter::new(stdout.lock());
    let _ = writeln!(
        w,
        "Parsed {} | package='{}' | imports={} | decls={}",
        path,
        file.str(file.package_name),
        file.imports(file.imports).len(),
        file.decl_ids(file.declarations).len()
    );
    for &did in file.decl_ids(file.declarations) {
        match *file.decl(did) {
            Declaration::Function(f) => {
                let _ = writeln!(w, "  fun {}", file.str(f.name.name));
            }
            Declaration::Class(c) => {
                let _ = writeln!(w, "  {} {}", c.kind.label(), file.str(c.name.name));
            }
            Declaration::Property(p) => {
                let _ = writeln!(
                    w,
                    "  {} {}",
                    if p.is_var { "var" } else { "val" },
                    file.str(p.name.name)
                );
            }
            Declaration::TypeAlias(ta) => {
                let _ = writeln!(w, "  typealias {}", file.str(ta.name.name));
            }
        }
    }
    let _ = w.flush();
    Ok(())
}

pub fn cmd_ir(path: &str) -> Result<(), String> {
    let src = fs::read_to_string(path).map_err(|e| format!("Cannot read '{path}': {e}"))?;
    let file = Parser::from_source(&src)
        .and_then(|p| p.parse_file())
        .map_err(|e| format!("{e}"))?;
    let fir = FirResolver::new(&file, path).resolve();
    let mut ir = Fir2IrConverter::new(&file, &fir).convert();
    LoweringPipeline::run(&mut ir);
    print!("{}", format_ir_file(&ir));
    Ok(())
}

pub fn cmd_check(target: Option<&str>, strict: bool) -> Result<(), String> {
    let paths = resolve_check_targets(target)?;
    if paths.is_empty() {
        return Err("No Kotlin (.kt) files found to check".to_string());
    }
    let mut parsed_files = Vec::with_capacity(paths.len());
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    for p in &paths {
        let p_str = p.to_string_lossy().into_owned();
        let src = fs::read_to_string(p)
            .map_err(|e| format!("Cannot read '{}': {e}", p.display()))?;
        parsed_files.push((p_str, src));
    }
    let asts: Vec<Option<KtFile<'_>>> = parsed_files
        .iter()
        .map(|(p_str, src)| match Parser::from_source(src).and_then(|pr| pr.parse_file()) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("{p_str}: parse error: {}", e.message);
                total_errors += 1;
                None
            }
        })
        .collect();
    for (idx, file_opt) in asts.iter().enumerate() {
        let Some(file) = file_opt else {
            continue;
        };
        let (ref p_str, ref src) = parsed_files[idx];
        let mut resolver = FirResolver::new(file, p_str.as_str());
        for (o_idx, other_opt) in asts.iter().enumerate() {
            if o_idx != idx {
                if let Some(other) = other_opt {
                    resolver.add_external_top_level(other);
                }
            }
        }
        let fir = resolver.resolve();
        let formatted = fir.diagnostics.format_all(src, p_str);
        if !formatted.is_empty() {
            eprint!("{formatted}");
        }
        total_errors += fir.diagnostics.error_count();
        total_warnings += fir.diagnostics.warning_count();
    }
    if total_errors > 0 || (strict && total_warnings > 0) {
        return Err(format!(
            "FIR check failed with {total_errors} error(s) and {total_warnings} warning(s)"
        ));
    }
    println!(
        "FIR K2 check passed: {} file(s) clean (0 errors).",
        paths.len()
    );
    Ok(())
}

fn resolve_check_targets(target: Option<&str>) -> Result<Vec<PathBuf>, String> {
    if let Some(t) = target {
        let p = PathBuf::from(t);
        if p.is_file() {
            return Ok(vec![p]);
        }
        if p.is_dir() {
            return collect_kt_files(&p).map_err(|e| format!("{e}"));
        }
        return Err(format!("Path not found: {t}"));
    }
    if Path::new("k3.toml").is_file() {
        let mut all = collect_kt_files(Path::new("src")).map_err(|e| format!("{e}"))?;
        let tests = collect_kt_files(Path::new("tests")).map_err(|e| format!("{e}"))?;
        all.extend(tests);
        if all.is_empty() {
            all = collect_kt_files(Path::new(".")).map_err(|e| format!("{e}"))?;
        }
        return Ok(all);
    }
    if Path::new("Main.kt").is_file() {
        return Ok(vec![PathBuf::from("Main.kt")]);
    }
    if Path::new("main.kt").is_file() {
        return Ok(vec![PathBuf::from("main.kt")]);
    }
    collect_kt_files(Path::new(".")).map_err(|e| format!("{e}"))
}

pub fn is_fast_jvm_compatible(file: &KtFile<'_>, fir: &k3_fir::FirModule) -> bool {
    if fir.diagnostics.has_errors() {
        return false;
    }
    if !file.imports(file.imports).is_empty() {
        return false;
    }
    for &did in file.decl_ids(file.declarations) {
        match *file.decl(did) {
            Declaration::Class(c) => {
                if !matches!(
                    c.kind,
                    ClassKind::Class | ClassKind::Interface | ClassKind::DataClass
                ) {
                    return false;
                }
            }
            Declaration::Function(f) => {
                if f.is_suspend {
                    return false;
                }
            }
            _ => {}
        }
    }
    for e in &file.pools.exprs {
        if matches!(e, Expr::Super { .. } | Expr::ObjectLiteral { .. }) {
            return false;
        }
    }
    true
}

pub fn cmd_run(targets: &[String], opts: &RunOptions) -> Result<(), String> {
    if let Some(build) = native_build_input(targets, opts)? {
        let tc = ToolchainInfo::detect();
        let java = tc.java_bin.as_deref().ok_or("java not found")?;
        let bytes = compile_native_inputs(&build, opts.strict)?;
        // Run the exact native artifact. The file name includes the current
        // process so concurrent runs cannot read a partially written JAR.
        let path = std::env::temp_dir().join(format!("rustk3-{}.jar", std::process::id()));
        use std::io::Write;
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)
            .map_err(|e| format!("Cannot create {}: {e}", path.display()))?;
        let written = file.write_all(&bytes);
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(format!("Cannot write temporary JAR: {error}"));
        }
        let result = Command::new(java).arg("-jar").arg(&path).args(&opts.args).status();
        let _ = fs::remove_file(&path);
        let status = result.map_err(|e| format!("Failed spawning java: {e}"))?;
        return if status.success() { Ok(()) } else { Err(format!("Program exited with {status}")) };
    }
    let target = targets.first().map(String::as_str);
    if let Some(t) = target {
        let p = Path::new(t);
        if p.is_file() {
            return run_single_file(p, opts);
        }
        if p.is_dir() && p.join("k3.toml").is_file() {
            return run_project(p, opts);
        }
        return Err(format!("Target not found: {t}"));
    }
    if Path::new("k3.toml").is_file() {
        return run_project(Path::new("."), opts);
    }
    if Path::new("Main.kt").is_file() {
        return run_single_file(Path::new("Main.kt"), opts);
    }
    if Path::new("main.kt").is_file() {
        return run_single_file(Path::new("main.kt"), opts);
    }
    Err("No k3.toml, Main.kt, or target .kt file specified".to_string())
}

pub fn cmd_build(targets: &[String], opts: &RunOptions) -> Result<(), String> {
    if let Some(build) = native_build_input(targets, opts)? {
        let bytes = compile_native_inputs(&build, opts.strict)?;
        let output = opts.output.as_ref().map(PathBuf::from).unwrap_or(build.output);
        write_jar(&output, bytes)?;
        println!("Built {}", output.display());
        return Ok(());
    }
    let target = targets.first().map(String::as_str);
    if let Some(t) = target {
        let p = Path::new(t);
        if p.is_file() {
            let out = opts
                .output
                .clone()
                .unwrap_or_else(|| {
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
                    format!("{stem}.jar")
                });
            compile_single_file_to_jar(p, Path::new(&out), opts)?;
            println!("Built {out}");
            return Ok(());
        }
    }
    let dir = target.map(Path::new).unwrap_or_else(|| Path::new("."));
    build_project(dir, opts)?;
    Ok(())
}

struct NativeModuleInput {
    name: String,
    dependencies: Vec<String>,
    friends: Vec<String>,
    depends_on: Vec<String>,
    paths: Vec<PathBuf>,
}

struct NativeBuildInput {
    modules: Vec<NativeModuleInput>,
    jvm_class_dirs: Vec<(String, PathBuf)>,
    entry: Option<PathBuf>,
    output: PathBuf,
}

fn native_build_input(
    targets: &[String],
    opts: &RunOptions,
) -> Result<Option<NativeBuildInput>, String> {
    if !opts.jvm_class_dirs.is_empty() && opts.modules.is_empty() {
        return Err("--jvm-class-dir requires named --module sources".into());
    }
    let explicit_native_input =
        !opts.modules.is_empty() || targets.len() > 1 || opts.entry.is_some();
    if opts.use_kotlinc && (opts.fast || explicit_native_input) {
        return Err("Native compilation options cannot be combined with --kotlinc".into());
    }
    if !opts.fast && !explicit_native_input {
        return Ok(None);
    }
    let entry = opts.entry.as_ref().map(PathBuf::from);
    if !opts.modules.is_empty() {
        if !targets.is_empty() {
            return Err(
                "Provide module source paths through --module, or use positional source files"
                    .into(),
            );
        }
        let modules = opts
            .modules
            .iter()
            .map(|value| {
                let (spec, path) = value.split_once('=').ok_or_else(|| {
                    format!("Invalid --module '{value}', expected NAME[:DEP,...[:FRIEND,...[:COMMON,...]]]=PATH")
                })?;
                let mut fields = spec.splitn(4, ':');
                let name = fields.next().unwrap_or_default();
                let module_names = |names: &str| {
                    names
                        .split(',')
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .collect()
                };
                Ok(NativeModuleInput {
                    name: name.to_owned(),
                    dependencies: module_names(fields.next().unwrap_or_default()),
                    friends: module_names(fields.next().unwrap_or_default()),
                    depends_on: module_names(fields.next().unwrap_or_default()),
                    paths: if Path::new(path).is_dir() {
                        collect_kt_files(Path::new(path)).map_err(|e| format!("Cannot read {path}: {e}"))?
                    } else {
                        native_sources(Path::new(path))?
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let jvm_class_dirs = opts.jvm_class_dirs.iter().map(|value| {
            let (name, directory) = value.split_once('=').ok_or_else(|| {
                format!("Invalid --jvm-class-dir '{value}', expected MODULE=DIR")
            })?;
            if !modules.iter().any(|module| module.name == name) {
                return Err(format!("Unknown JVM class module '{name}'"));
            }
            let directory = PathBuf::from(directory);
            if !directory.is_dir() {
                return Err(format!("Expected a JVM class directory: {}", directory.display()));
            }
            Ok((name.to_owned(), directory))
        }).collect::<Result<Vec<_>, String>>()?;
        return Ok(Some(NativeBuildInput {
            modules,
            jvm_class_dirs,
            entry,
            output: "app.jar".into(),
        }));
    }

    let target = targets.first().map_or(Path::new("."), Path::new);
    if targets.len() <= 1 && target.is_dir() {
        let manifest_path = target.join("k3.toml");
        let (src_dir, manifest_entry, output) = if manifest_path.is_file() {
            let manifest = K3Manifest::from_file(&manifest_path)
                .map_err(|e| format!("Cannot read {}: {e}", manifest_path.display()))?;
            if !manifest.dependencies.is_empty() {
                return Err(
                    "Native compilation does not yet resolve JVM classes from Maven dependencies"
                        .into(),
                );
            }
            let manifest_entry = target.join(manifest.package.main);
            (
                target.join("src"),
                manifest_entry.is_file().then_some(manifest_entry),
                target
                    .join("build")
                    .join(format!("{}.jar", manifest.package.name)),
            )
        } else {
            (target.to_path_buf(), None, PathBuf::from("app.jar"))
        };
        let paths = native_sources(&src_dir)?;
        return Ok(Some(NativeBuildInput {
            modules: vec![NativeModuleInput {
                name: "main".into(),
                dependencies: vec![],
                friends: vec![],
                depends_on: vec![],
                paths,
            }],
            jvm_class_dirs: Vec::new(),
            entry: entry.or(manifest_entry),
            output,
        }));
    }
    if !explicit_native_input {
        // Preserve the existing single-file facade and cache behavior.
        return Ok(None);
    }
    let paths = targets
        .iter()
        .map(|target| native_sources(Path::new(target)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(Some(NativeBuildInput {
        modules: vec![NativeModuleInput {
            name: "main".into(),
            dependencies: vec![],
            friends: vec![],
                depends_on: vec![],
            paths,
        }],
        jvm_class_dirs: Vec::new(),
        entry,
        output: "app.jar".into(),
    }))
}

fn native_sources(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = if path.is_dir() {
        collect_kt_files(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?
    } else if path.is_file() && path.extension().is_some_and(|ext| ext == "kt") {
        vec![path.to_path_buf()]
    } else {
        return Err(format!(
            "Expected a Kotlin file or source directory: {}",
            path.display()
        ));
    };
    paths.sort();
    if paths.is_empty() {
        return Err(format!("No Kotlin files in {}", path.display()));
    }
    Ok(paths)
}

fn compile_native_inputs(build: &NativeBuildInput, strict: bool) -> Result<Vec<u8>, String> {
    let mut seen = std::collections::HashSet::new();
    let sources = build
        .modules
        .iter()
        .map(|module| {
            module
                .paths
                .iter()
                .map(|path| {
                    let path = path
                        .canonicalize()
                        .map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
                    if !seen.insert(path.clone()) {
                        return Err(format!(
                            "Kotlin source {} is listed more than once",
                            path.display()
                        ));
                    }
                    let source = fs::read_to_string(&path)
                        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
                    Ok((path.to_string_lossy().into_owned(), source))
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let parsed = sources
        .iter()
        .map(|module| {
            module
                .iter()
                .map(|(name, source)| {
                    let file = Parser::from_source(source)
                        .and_then(|parser| parser.parse_file())
                        .map_err(|e| format!("{name}: {e}"))?;
                    Ok((name, file))
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let jvm_sources: Vec<Vec<_>> = parsed
        .iter()
        .map(|module| {
            module
                .iter()
                .map(|(name, file)| JvmSource { name, file })
                .collect()
        })
        .collect();
    let modules: Vec<_> = build
        .modules
        .iter()
        .zip(&jvm_sources)
        .map(|(module, sources)| JvmModule {
            name: &module.name,
            dependencies: &module.dependencies,
            friends: &module.friends,
            depends_on: &module.depends_on,
            sources,
        })
        .collect();
    let entry = build
        .entry
        .as_ref()
        .map(|entry| {
            entry
                .canonicalize()
                .map(|path| path.to_string_lossy().into_owned())
                .map_err(|e| format!("Cannot open entry {}: {e}", entry.display()))
        })
        .transpose()?;
    let mut class_inputs = Vec::new();
    for (module, root) in &build.jvm_class_dirs {
        let mut directories = vec![root.clone()];
        let mut class_files = Vec::new();
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(&directory)
                .map_err(|error| format!("Cannot read {}: {error}", directory.display()))?
            {
                let entry = entry.map_err(|error| error.to_string())?;
                let kind = entry.file_type().map_err(|error| error.to_string())?;
                let path = entry.path();
                if kind.is_dir() {
                    directories.push(path);
                } else if kind.is_file() && path.extension().is_some_and(|extension| extension == "class")
                    && path.file_name().is_none_or(|name| name != "module-info.class" && name != "package-info.class")
                {
                    class_files.push(path);
                }
            }
        }
        class_files.sort();
        for path in class_files {
            let bytes = fs::read(&path).map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
            class_inputs.push((module.as_str(), bytes));
        }
    }
    let classes: Vec<_> = class_inputs.iter().map(|(module, bytes)| (*module, bytes.as_slice())).collect();
    compile_modules_with_java(&modules, entry.as_deref(), strict, &classes)
        .map_err(|error| error.to_string())
}

fn write_jar(path: &Path, bytes: Vec<u8>) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        ensure_dir(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

fn run_single_file(file_path: &Path, opts: &RunOptions) -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    let java_bin = tc
        .java_bin
        .as_deref()
        .ok_or_else(|| "java not found (run `k3 toolchain install`)".to_string())?;

    let src = fs::read_to_string(file_path)
        .map_err(|e| format!("Cannot read '{}': {e}", file_path.display()))?;
    let file = Parser::from_source(&src)
        .and_then(|p| p.parse_file())
        .map_err(|e| format!("Parse error: {e}"))?;
    let path_str = file_path.to_string_lossy();
    let fir = FirResolver::new(&file, path_str.as_ref()).resolve();

    let use_fast = !opts.use_kotlinc && (opts.fast || is_fast_jvm_compatible(&file, &fir));
    if use_fast {
        if fir.diagnostics.has_errors() {
            let diag = fir.diagnostics.format_all(&src, &path_str);
            eprint!("{diag}");
            if opts.strict {
                return Err("Compilation aborted due to FIR errors (--strict)".to_string());
            }
        }
        let hash = hash_sources_and_tag(&[file_path.to_path_buf()], "fast-v0.10.0")
            .map_err(|e| format!("{e}"))?;
        let cache = JarCache::new(tc.k3_home.clone());
        ensure_dir(&tc.k3_home.join("cache")).map_err(|e| format!("{e}"))?;
        let cached_jar = cache.jar_path(&hash);
        if opts.no_cache || !cached_jar.is_file() {
            let jar_bytes = compile_to_jar(&file, &fir, None).map_err(|e| format!("{e}"))?;
            fs::write(&cached_jar, jar_bytes)
                .map_err(|e| format!("Failed writing {}: {e}", cached_jar.display()))?;
        }
        let mut cmd = Command::new(java_bin);
        cmd.arg("-jar").arg(&cached_jar);
        cmd.args(&opts.args);
        let status = cmd
            .status()
            .map_err(|e| format!("Failed spawning java: {e}"))?;
        if !status.success() {
            return Err(format!("Program exited with status {:?}", status.code()));
        }
        return Ok(());
    }

    // Fallback to kotlinc + K3 runtime JAR
    let cache = JarCache::new(tc.k3_home.clone());
    let hash = hash_sources_and_tag(
        &[file_path.to_path_buf()],
        &format!("kotlinc-{}", tc.kotlin_version),
    )
    .map_err(|e| format!("{e}"))?;
    let cached_jar = cache.jar_path(&hash);
    let rt_jar = ensure_runtime_jar(&tc.k3_home, &tc, false)?;

    if opts.no_cache || !cached_jar.is_file() {
        let mut cmd = tc.kotlinc_command()?;
        let out = cmd
            .arg("-cp")
            .arg(&rt_jar)
            .arg(file_path)
            .arg("-include-runtime")
            .arg("-d")
            .arg(&cached_jar)
            .output()
            .map_err(|e| format!("Failed spawning kotlinc: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "kotlinc error:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }

    let cp = format!("{}:{}", cached_jar.display(), rt_jar.display());
    let main_cls = derive_kotlinc_main_class(file_path, file.str(file.package_name));
    let status = Command::new(java_bin)
        .arg("-cp")
        .arg(cp)
        .arg(&main_cls)
        .args(&opts.args)
        .status()
        .map_err(|e| format!("Failed spawning java: {e}"))?;
    if !status.success() {
        return Err(format!("Program exited with status {:?}", status.code()));
    }
    Ok(())
}

fn compile_single_file_to_jar(
    file_path: &Path,
    out_jar: &Path,
    opts: &RunOptions,
) -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    let src = fs::read_to_string(file_path)
        .map_err(|e| format!("Cannot read '{}': {e}", file_path.display()))?;
    let file = Parser::from_source(&src)
        .and_then(|p| p.parse_file())
        .map_err(|e| format!("Parse error: {e}"))?;
    let path_str = file_path.to_string_lossy();
    let fir = FirResolver::new(&file, path_str.as_ref()).resolve();

    let use_fast = !opts.use_kotlinc && (opts.fast || is_fast_jvm_compatible(&file, &fir));
    if use_fast {
        let jar_bytes = compile_to_jar(&file, &fir, None).map_err(|e| format!("{e}"))?;
        if let Some(parent) = out_jar.parent() {
            if !parent.as_os_str().is_empty() {
                ensure_dir(parent).map_err(|e| format!("{e}"))?;
            }
        }
        fs::write(out_jar, jar_bytes).map_err(|e| format!("Cannot write jar: {e}"))?;
        return Ok(());
    }

    let rt_jar = ensure_runtime_jar(&tc.k3_home, &tc, false)?;
    let mut cmd = tc.kotlinc_command()?;
    cmd.arg("-cp").arg(&rt_jar).arg(file_path);
    if opts.fat {
        cmd.arg("-include-runtime");
    }
    cmd.arg("-d").arg(out_jar);
    let out = cmd.output().map_err(|e| format!("kotlinc error: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(())
}

fn derive_kotlinc_main_class(file_path: &Path, pkg: &str) -> String {
    let stem = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Main");
    let mut chars = stem.chars();
    let cap = match chars.next() {
        Some(first) => format!("{}{}Kt", first.to_uppercase(), chars.as_str()),
        None => "MainKt".to_string(),
    };
    if pkg.is_empty() {
        cap
    } else {
        format!("{pkg}.{cap}")
    }
}

fn run_project(dir: &Path, opts: &RunOptions) -> Result<(), String> {
    let (jar_path, rt_jar, dep_jars, main_cls) = compile_project_cached(dir, opts)?;
    let tc = ToolchainInfo::detect();
    let java_bin = tc
        .java_bin
        .as_deref()
        .ok_or_else(|| "java not found".to_string())?;
    let mut cp_parts = vec![jar_path.display().to_string(), rt_jar.display().to_string()];
    if let Some(stdlib) = tc.kotlin_stdlib_jar() {
        cp_parts.push(stdlib.display().to_string());
    }
    for d in &dep_jars {
        cp_parts.push(d.display().to_string());
    }
    let cp = cp_parts.join(":");
    let status = Command::new(java_bin)
        .arg("-cp")
        .arg(cp)
        .arg(&main_cls)
        .args(&opts.args)
        .status()
        .map_err(|e| format!("Failed spawning java: {e}"))?;
    if !status.success() {
        return Err(format!("Program exited with status {:?}", status.code()));
    }
    Ok(())
}

fn build_project(dir: &Path, opts: &RunOptions) -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    let (jar_path, rt_jar, dep_jars, main_cls) = compile_project_cached(dir, opts)?;
    let manifest = K3Manifest::from_file(&dir.join("k3.toml"))
        .map_err(|e| format!("Cannot read k3.toml: {e}"))?;
    let build_dir = dir.join("build");
    ensure_dir(&build_dir).map_err(|e| format!("{e}"))?;
    let out_path = opts
        .output
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| build_dir.join(format!("{}.jar", manifest.package.name)));

    if opts.fat {
        let jar_bin = tc
            .jar_bin
            .as_deref()
            .ok_or_else(|| "jar tool not found".to_string())?;
        let mut all_jars = vec![jar_path, rt_jar];
        if let Some(stdlib) = tc.kotlin_stdlib_jar() {
            all_jars.push(stdlib);
        }
        all_jars.extend(dep_jars);
        build_fat_jar(jar_bin, &out_path, &all_jars, Some(&main_cls))?;
    } else {
        fs::copy(&jar_path, &out_path).map_err(|e| format!("Failed copying output JAR: {e}"))?;
    }
    println!("Built {}", out_path.display());
    Ok(())
}

fn compile_project_cached(
    dir: &Path,
    opts: &RunOptions,
) -> Result<(PathBuf, PathBuf, Vec<PathBuf>, String), String> {
    let tc = ToolchainInfo::detect();
    let manifest = K3Manifest::from_file(&dir.join("k3.toml"))
        .map_err(|e| format!("Cannot read k3.toml: {e}"))?;

    let src_dir = dir.join("src");
    let sources = collect_kt_files(&src_dir).map_err(|e| format!("{e}"))?;
    if sources.is_empty() {
        return Err("No .kt source files found under src/".to_string());
    }

    // Check FIR if strict or verify parse
    let mut main_cls = String::new();
    for s in &sources {
        let content = fs::read_to_string(s).map_err(|e| format!("{e}"))?;
        let file = Parser::from_source(&content)
            .and_then(|p| p.parse_file())
            .map_err(|e| format!("{e}"))?;
        if opts.strict {
            let fir = FirResolver::new(&file, s.to_string_lossy().as_ref()).resolve();
            if fir.diagnostics.has_errors() {
                let d = fir.diagnostics.format_all(&content, &s.to_string_lossy());
                eprint!("{d}");
                return Err("Strict FIR check failed".to_string());
            }
        }
        let s_rel = s.strip_prefix(dir).unwrap_or(s);
        if s_rel.to_string_lossy() == manifest.package.main || main_cls.is_empty() {
            main_cls = derive_kotlinc_main_class(s, file.str(file.package_name));
        }
    }

    let rt_jar = ensure_runtime_jar(&tc.k3_home, &tc, false)?;
    let dep_jars = resolve_project_dep_jars(dir, &tc, &manifest)?;

    let hash_tag = format!("proj-{}-{}", manifest.package.name, tc.kotlin_version);
    let hash = hash_sources_and_tag(&sources, &hash_tag).map_err(|e| format!("{e}"))?;
    let cache = JarCache::new(tc.k3_home.clone());
    let cached_jar = cache.jar_path(&hash);

    if opts.no_cache || !cached_jar.is_file() {
        let mut cp_parts = vec![rt_jar.display().to_string()];
        for d in &dep_jars {
            cp_parts.push(d.display().to_string());
        }
        let mut cmd = tc.kotlinc_command()?;
        cmd.arg("-cp").arg(cp_parts.join(":"));
        for s in &sources {
            cmd.arg(s);
        }
        cmd.arg("-d").arg(&cached_jar);
        let out = cmd.output().map_err(|e| format!("Failed kotlinc: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "kotlinc compilation failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }

    Ok((cached_jar, rt_jar, dep_jars, main_cls))
}

fn resolve_project_dep_jars(
    dir: &Path,
    tc: &ToolchainInfo,
    manifest: &K3Manifest,
) -> Result<Vec<PathBuf>, String> {
    let lock_path = dir.join("k3.lock");
    if lock_path.is_file() {
        let lock = K3Lockfile::from_file(&lock_path).map_err(|e| format!("{e}"))?;
        let mut out = Vec::new();
        let mut all_present = true;
        for pkg in &lock.packages {
            if let Some((g, a)) = pkg.coordinate.split_once(':') {
                let p = tc
                    .k3_home
                    .join("maven")
                    .join(maven_rel_path(g, a, &pkg.version, "jar"));
                if p.is_file() {
                    out.push(p);
                } else {
                    all_present = false;
                    break;
                }
            }
        }
        if all_present && (!lock.packages.is_empty() || manifest.dependencies.is_empty()) {
            return Ok(out);
        }
    }
    let roots: Vec<(String, String)> = manifest
        .dependencies
        .values()
        .chain(manifest.dev_dependencies.values())
        .map(|d| (d.coordinate.clone(), d.version.clone()))
        .collect();
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let arts = resolve_dependencies(&tc.k3_home, &roots, &manifest.repositories)?;
    Ok(arts.into_iter().map(|a| a.jar_path).collect())
}

pub fn cmd_test(pattern: Option<&str>, opts: &RunOptions) -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    let java_bin = tc
        .java_bin
        .as_deref()
        .ok_or_else(|| "java not found".to_string())?;

    let src_files = collect_kt_files(Path::new("src")).map_err(|e| format!("{e}"))?;
    let mut test_files = Vec::new();
    for dir_name in ["tests", "src/test"] {
        let d = Path::new(dir_name);
        if d.is_dir() {
            test_files.extend(collect_kt_files(d).map_err(|e| format!("{e}"))?);
        }
    }
    if test_files.is_empty() {
        return Err("No test files found in tests/ or src/test/".to_string());
    }

    if let Some(pat) = pattern {
        test_files.retain(|p| p.to_string_lossy().contains(pat));
    }

    let rt_jar = ensure_runtime_jar(&tc.k3_home, &tc, false)?;
    let main_src_files: Vec<PathBuf> = src_files
        .into_iter()
        .filter(|p| !p.to_string_lossy().contains("src/test"))
        .collect();
    let manifest = if Path::new("k3.toml").is_file() {
        Some(K3Manifest::from_file(Path::new("k3.toml")).map_err(|e| format!("{e}"))?)
    } else {
        None
    };
    let dep_jars = if let Some(ref m) = manifest {
        resolve_project_dep_jars(Path::new("."), &tc, m)?
    } else {
        Vec::new()
    };

    for tf in &test_files {
        let mut all_compile = Vec::with_capacity(main_src_files.len() + 1);
        all_compile.append(&mut main_src_files.clone());
        all_compile.push(tf.clone());

        let tf_txt = fs::read_to_string(tf).map_err(|e| format!("{e}"))?;
        let kt = Parser::from_source(&tf_txt)
            .and_then(|p| p.parse_file())
            .map_err(|e| format!("{e}"))?;

        let hash = hash_sources_and_tag(&all_compile, &format!("test-{}", tc.kotlin_version))
            .map_err(|e| format!("{e}"))?;
        let cache = JarCache::new(tc.k3_home.clone());
        let cached_jar = cache.jar_path(&hash);
        if opts.no_cache || !cached_jar.is_file() {
            let mut cp_parts = vec![rt_jar.display().to_string()];
            for d in &dep_jars {
                cp_parts.push(d.display().to_string());
            }
            let mut cmd = tc.kotlinc_command()?;
            cmd.arg("-cp").arg(cp_parts.join(":"));
            for s in &all_compile {
                cmd.arg(s);
            }
            cmd.arg("-d").arg(&cached_jar);
            let out = cmd.output().map_err(|e| format!("kotlinc error: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "Test compilation failed for {}:\n{}",
                    tf.display(),
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
        }

        let mut cp_parts = vec![cached_jar.display().to_string(), rt_jar.display().to_string()];
        if let Some(stdlib) = tc.kotlin_stdlib_jar() {
            cp_parts.push(stdlib.display().to_string());
        }
        for d in &dep_jars {
            cp_parts.push(d.display().to_string());
        }
        let main_cls = derive_kotlinc_main_class(tf, kt.str(kt.package_name));
        let status = Command::new(java_bin)
            .arg("-cp")
            .arg(cp_parts.join(":"))
            .arg(&main_cls)
            .status()
            .map_err(|e| format!("java error: {e}"))?;
        if !status.success() {
            return Err(format!("Tests failed in {}", tf.display()));
        }
    }
    Ok(())
}

pub fn cmd_toolchain(sub: Option<&str>) -> Result<(), String> {
    match sub {
        Some("install") => install_toolchains(),
        _ => {
            let tc = ToolchainInfo::detect();
            println!("Kotlin3 Toolchain Status (k3 {K3_VERSION})");
            println!("  k3 home: {}", tc.k3_home.display());
            println!(
                "  java:    {} ({})",
                tc.java_bin.as_deref().unwrap_or("not found"),
                tc.java_version
            );
            println!(
                "  javac:   {}",
                tc.javac_bin.as_deref().unwrap_or("not found")
            );
            println!(
                "  kotlinc: {} ({})",
                tc.kotlinc_bin.as_deref().unwrap_or("not found"),
                tc.kotlin_version
            );
            Ok(())
        }
    }
}

pub fn cmd_cache(sub: Option<&str>) -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    let cache = JarCache::new(tc.k3_home);
    match sub {
        Some("clear") => {
            let count = cache.clear().map_err(|e| format!("{e}"))?;
            println!("Cleared {count} cached JAR artifact(s).");
        }
        _ => {
            let dir = cache.k3_home.join("cache");
            let mut count = 0usize;
            let mut bytes = 0u64;
            if let Ok(rd) = fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if let Ok(meta) = e.metadata() {
                        if meta.is_file() {
                            count += 1;
                            bytes += meta.len();
                        }
                    }
                }
            }
            println!(
                "Kotlin3 JAR cache ({}): {count} file(s), {:.2} KB",
                dir.display(),
                bytes as f64 / 1024.0
            );
        }
    }
    Ok(())
}

pub fn cmd_info() -> Result<(), String> {
    let tc = ToolchainInfo::detect();
    println!("k3 {K3_VERSION} — Native Rust Kotlin CLI, K2 FIR Frontend & JVM Toolchain");
    println!("  k3 home: {}", tc.k3_home.display());
    println!("  java:    {}", tc.java_version);
    println!("  kotlin:  {}", tc.kotlin_version);
    if Path::new("k3.toml").is_file() {
        let m = K3Manifest::from_file(Path::new("k3.toml")).map_err(|e| format!("{e}"))?;
        println!(
            "  project: {} {} (main: {})",
            m.package.name, m.package.version, m.package.main
        );
    }
    Ok(())
}

pub fn cmd_init(name: Option<&str>) -> Result<(), String> {
    let project_name = match name {
        Some(n) => n.to_string(),
        None => std::env::current_dir()
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "app".to_string()),
    };
    init_project(Path::new("."), &project_name)?;
    println!("Initialized Kotlin3 project '{project_name}' (k3.toml, k3.lock, src/Main.kt, tests/MainTest.kt)");
    Ok(())
}

pub fn cmd_add(coord: &str, version: &str, dev: bool) -> Result<(), String> {
    add_dependency(Path::new("."), coord, version, dev)?;
    println!("Added {coord}:{version} to k3.toml and synced k3.lock");
    Ok(())
}

pub fn cmd_remove(coord: &str) -> Result<(), String> {
    remove_dependency(Path::new("."), coord)?;
    println!("Removed {coord} from k3.toml");
    Ok(())
}

pub fn cmd_sync(refresh: bool) -> Result<(), String> {
    let pkgs = sync_project(Path::new("."), refresh)?;
    println!("Synced {} package(s) into k3.lock", pkgs.len());
    Ok(())
}
