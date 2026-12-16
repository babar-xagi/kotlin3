use super::*;

pub struct JvmSource<'a> {
    pub name: &'a str,
    pub file: &'a KtFile<'a>,
}

pub struct JvmModule<'a> {
    pub name: &'a str,
    pub dependencies: &'a [String],
    pub friends: &'a [String],
    pub depends_on: &'a [String],
    pub sources: &'a [JvmSource<'a>],
}

#[derive(Default, PartialEq)]
struct FileSymbols {
    functions: FastMap<String, Vec<MethodSig>>,
    properties: FastMap<DeclId, FieldSig>,
    classes: FastMap<String, ClassMeta>,
    aliases: FastMap<String, TypeInfo>,
}

impl FileSymbols {
    fn from_compiler(compiler: &JvmCompiler<'_>) -> Self {
        let owner = &compiler.main_internal;
        let functions = compiler
            .top_fns
            .iter()
            .filter_map(|(name, overloads)| {
                let own: Vec<_> = overloads
                    .iter()
                    .filter(|sig| sig.owner_internal.as_ref() == Some(owner))
                    .cloned()
                    .collect();
                (!own.is_empty()).then(|| (name.clone(), own))
            })
            .collect();
        let properties = compiler
            .declared_props
            .iter()
            .map(|(&id, field)| (id, field.clone()))
            .collect();
        let classes = compiler
            .classes
            .iter()
            .filter(|(name, class)| {
                class.decl_id.is_some()
                    && class.internal_name.strip_prefix(&compiler.pkg_prefix) == Some(name.as_str())
            })
            .map(|(name, class)| (name.clone(), class.clone()))
            .collect();
        let aliases = compiler.type_aliases.iter().map(|(name, &target)| {
            (name.clone(), compiler.type_ref_info(target))
        }).collect();
        Self {
            functions,
            properties,
            classes,
            aliases,
        }
    }
}

struct SourceFile<'a> {
    source: &'a JvmSource<'a>,
    module: usize,
    facade: String,
}

pub fn compile_modules<'a>(
    modules: &'a [JvmModule<'a>],
    entry_source: Option<&str>,
    strict: bool,
) -> Result<Vec<u8>, CodegenError> {
    compile_modules_with_java(modules, entry_source, strict, &[])
}

pub fn compile_modules_with_java<'a>(
    modules: &'a [JvmModule<'a>],
    entry_source: Option<&str>,
    strict: bool,
    java_classes: &[(&str, &[u8])],
) -> Result<Vec<u8>, CodegenError> {
    let (visibility, same_compilation) = module_visibility(modules)?;
    let refine_expect = |module: usize| same_compilation[module].iter().filter(|&&peer| peer).count() > 1;
    let java_classes = java_classes.iter().map(|&(name, data)| {
        let module = modules.iter().position(|module| module.name == name)
            .ok_or_else(|| error(format!("Unknown JVM class module '{name}'")))?;
        let class = super::java_class::read_java_class(data)
            .ok_or_else(|| error(format!("Invalid JVM class file in module '{name}'")))?;
        Ok((module, class, data))
    }).collect::<Result<Vec<_>, CodegenError>>()?;
    let add_java = |compiler: &mut JvmCompiler<'_>, module: usize| {
        for (owner_module, class, _) in &java_classes {
            if visibility[module][*owner_module] {
                link_java_class(compiler, class);
            }
        }
    };
    let mut used_facades = FastMap::default();
    let mut files = Vec::new();
    for (module, input) in modules.iter().enumerate() {
        for source in input.sources {
            let base = source.file.jvm_name
                .map(|name| source.file.str(name).to_owned())
                .unwrap_or_else(|| facade_name(source.name));
            let prefix = package_prefix(source.file);
            let mut facade = base.clone();
            let mut suffix = 1;
            while used_facades
                .insert(format!("{prefix}{facade}"), ())
                .is_some()
            {
                facade = format!("{base}${suffix}");
                suffix += 1;
            }
            files.push(SourceFile {
                source,
                module,
                facade,
            });
        }
    }
    if files.is_empty() {
        return Err(error("No Kotlin files to compile"));
    }

    if strict {
        for (index, file) in files.iter().enumerate() {
            let mut resolver = k3_fir::FirResolver::new(file.source.file, file.source.name);
            for (other_index, other) in files.iter().enumerate() {
                if index != other_index && visibility[file.module][other.module] {
                    resolver.add_external_top_level(other.source.file);
                }
            }
            let fir = resolver.resolve();
            if fir.diagnostics.has_errors() {
                return Err(error(
                    fir.diagnostics
                        .format_all(file.source.file.source, file.source.name),
                ));
            }
        }
    }

    let entry = if let Some(selected) = entry_source {
        Some(
            files
                .iter()
                .find(|file| file.source.name == selected)
                .ok_or_else(|| {
                    error(format!(
                        "Entry file '{selected}' does not belong to this build"
                    ))
                })?,
        )
    } else {
        ["main", "box"].iter().find_map(|name| {
            files
                .iter()
                .rev()
                .find(|file| has_entry(file.source.file, name))
        })
    };
    let main_class = entry.map(|entry| {
        format!("{}{}", package_prefix(entry.source.file), entry.facade).replace('/', ".")
    });

    // Keep each AST in its own file. Exchange JVM signatures between visible
    // sources until expression-bodied declarations have stable descriptors.
    let mut compilers: Vec<_> = files
        .iter()
        .map(|file| {
            let mut compiler = JvmCompiler::new(file.source.file, &file.facade);
            add_java(&mut compiler, file.module);
            compiler.emit_expect = !refine_expect(file.module);
            compiler.collect_declarations();
            compiler
        })
        .collect();
    let mut symbols: Vec<_> = compilers.iter().map(FileSymbols::from_compiler).collect();
    for _ in 0..=files.len() {
        let next: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let mut compiler = JvmCompiler::new(file.source.file, &file.facade);
                add_java(&mut compiler, file.module);
                compiler.emit_expect = !refine_expect(file.module);
                for (other_index, other) in files.iter().enumerate() {
                    if index != other_index && visibility[file.module][other.module] {
                        link_file(
                            &mut compiler,
                            other.source.file,
                            &symbols[other_index],
                            same_compilation[file.module][other.module]
                                || modules[file.module]
                                    .friends
                                    .iter()
                                    .any(|name| name == modules[other.module].name),
                            !refine_expect(other.module),
                        );
                    }
                }
                compiler.collect_declarations();
                compiler
            })
            .collect();
        let next_symbols: Vec<_> = next.iter().map(FileSymbols::from_compiler).collect();
        compilers = next;
        if symbols == next_symbols {
            break;
        }
        symbols = next_symbols;
    }

    let mut entries: Vec<JarEntry> = Vec::new();
    let mut emitted = FastMap::default();
    for (_, class, data) in &java_classes {
        let name = format!("{}.class", class.meta.internal_name);
        if emitted.insert(name.clone(), entries.len()).is_some() {
            return Err(error(format!("Duplicate JVM class '{name}'")));
        }
        entries.push(JarEntry { name, data: data.to_vec() });
    }
    for compiler in compilers {
        for entry in compiler.emit_classes(true)? {
            if let Some(&index) = emitted.get(&entry.name) {
                let previous: &JarEntry = &entries[index];
                let name = entry.name.rsplit('/').next().unwrap_or(&entry.name);
                if matches!(name, "K3IntRange.class" | "K3LongRange.class" | "K3CharRange.class"
                    | "K3IntRangeIterator.class" | "K3LongRangeIterator.class" | "K3CharRangeIterator.class"
                    | "K3FloatingRange.class" | "K3ComparableRange.class")
                    && previous.data == entry.data
                {
                    continue;
                }
                return Err(error(format!("Duplicate JVM class '{}'", entry.name)));
            }
            emitted.insert(entry.name.clone(), entries.len());
            entries.push(entry);
        }
    }
    Ok(build_jar_bytes(&entries, main_class.as_deref()))
}

fn error(message: impl Into<String>) -> CodegenError {
    CodegenError {
        message: message.into(),
    }
}

fn has_entry(file: &KtFile<'_>, name: &str) -> bool {
    file.decl_ids(file.declarations).iter().any(|&id| {
        matches!(file.decl(id), Declaration::Function(function)
            if function.receiver_type.is_none() && file.str(function.name.name) == name
                && (name == "main" || function.params.is_empty()))
    })
}

fn facade_name(name: &str) -> String {
    let stem = std::path::Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Main");
    let mut stem = stem.chars().map(|c| {
        if c.is_alphanumeric() || c == '_' {
            c
        } else {
            '_'
        }
    });
    let first = stem.next().unwrap_or('M');
    let first = first.to_uppercase();
    format!("{}{}Kt", first, stem.collect::<String>())
}

type ModuleVisibility = Vec<Vec<bool>>;

fn transitive_closure(edges: &mut ModuleVisibility) {
    for dependency in 0..edges.len() {
        for index in 0..edges.len() {
            if edges[index][dependency] {
                for transitive in 0..edges.len() {
                    edges[index][transitive] |= edges[dependency][transitive];
                }
            }
        }
    }
}

fn module_visibility(modules: &[JvmModule<'_>]) -> Result<(ModuleVisibility, ModuleVisibility), CodegenError> {
    let mut names = FastMap::default();
    for (index, module) in modules.iter().enumerate() {
        if module.name.is_empty() || names.insert(module.name, index).is_some() {
            return Err(error(format!("Invalid or duplicate module name '{}'", module.name)));
        }
    }
    let mut visible = vec![vec![false; modules.len()]; modules.len()];
    let mut same_compilation = visible.clone();
    for (index, module) in modules.iter().enumerate() {
        for dependency in module.dependencies.iter().chain(module.friends).chain(module.depends_on) {
            let other = *names.get(dependency.as_str()).ok_or_else(|| {
                error(format!("Module '{}' depends on unknown module '{dependency}'", module.name))
            })?;
            visible[index][other] = true;
        }
        for common in module.depends_on {
            let other = names[common.as_str()];
            same_compilation[index][other] = true;
            same_compilation[other][index] = true;
        }
    }
    transitive_closure(&mut visible);
    for (index, module) in modules.iter().enumerate() {
        if visible[index][index] {
            return Err(error(format!("Module '{}' participates in a dependency cycle", module.name)));
        }
        visible[index][index] = true;
        same_compilation[index][index] = true;
    }
    // Refinements are compiled together. Common code can link to the JVM
    // actuals, and internal symbols stay visible within the compilation.
    transitive_closure(&mut same_compilation);
    for (row, refinements) in visible.iter_mut().zip(&same_compilation) {
        for (edge, &refinement) in row.iter_mut().zip(refinements) {
            *edge |= refinement;
        }
    }
    transitive_closure(&mut visible);
    Ok((visible, same_compilation))
}

fn link_java_class(compiler: &mut JvmCompiler<'_>, class: &super::java_class::JavaClass) {
    let internal = &class.meta.internal_name;
    let (package, binary_name) = internal.rsplit_once('/').unwrap_or(("", internal));
    let package = package.replace('/', ".");
    let qualified = internal.replace(['/', '$'], ".");
    let own_package = compiler.file.str(compiler.file.package_name);
    if package == own_package {
        compiler.classes.entry(binary_name.to_owned()).or_insert_with(|| class.meta.clone());
    }
    for import in compiler.file.imports(compiler.file.imports) {
        let parts = compiler.file.idents(import.path);
        let name = parts.iter().map(|id| compiler.file.str(id.name)).collect::<Vec<_>>().join(".");
        if import.is_wildcard && name == package {
            compiler.classes.entry(binary_name.to_owned()).or_insert_with(|| class.meta.clone());
        } else if !import.is_wildcard && name == qualified {
            let alias = import.alias.as_ref().or_else(|| parts.last())
                .map(|id| compiler.file.str(id.name)).unwrap_or(binary_name);
            compiler.classes.entry(alias.to_owned()).or_insert_with(|| class.meta.clone());
        }
    }
    compiler.foreign_classes.insert(internal.clone(), class.meta.clone());
    for field in &class.static_fields {
        compiler.java_static_fields.insert((internal.clone(), field.name.clone()), field.clone());
    }
    for method in &class.static_methods {
        compiler.java_static_methods.entry((internal.clone(), method.name.clone()))
            .or_default().push(method.clone());
    }
}

fn link_file(
    compiler: &mut JvmCompiler<'_>,
    other: &KtFile<'_>,
    symbols: &FileSymbols,
    can_access_internal: bool,
    emit_expect: bool,
) {
    let package = other.str(other.package_name);
    let own_package = compiler.file.str(compiler.file.package_name);
    let mut imports = FastMap::default();
    let mut wildcard = package == own_package;
    for import in compiler.file.imports(compiler.file.imports) {
        let mut segments = compiler
            .file
            .idents(import.path)
            .iter()
            .map(|id| compiler.file.str(id.name))
            .collect::<Vec<_>>();
        if import.is_wildcard {
            wildcard |= segments.join(".") == package;
        } else if let Some(name) = segments.pop() {
            if segments.join(".") == package {
                imports.insert(
                    name,
                    import.alias.map_or(name, |id| compiler.file.str(id.name)),
                );
            }
        }
    }
    let visible_name = |name| imports.get(name).copied().or(wildcard.then_some(name));
    let mut function_indices = FastMap::default();
    for &id in other.decl_ids(other.declarations) {
        if !emit_expect && is_expect_declaration(other, id) {
            continue;
        }
        let (name, modifiers) = match other.decl(id) {
            Declaration::Function(f) => (f.name, f.modifiers),
            Declaration::Property(p) => (p.name, p.modifiers),
            Declaration::Class(c) => (c.name, c.modifiers),
            Declaration::TypeAlias(alias) => (alias.name, alias.modifiers),
        };
        let name = other.str(name.name);
        let function_index = if matches!(other.decl(id), Declaration::Function(_)) {
            let index = function_indices.entry(name).or_insert(0);
            let result = *index;
            *index += 1;
            Some(result)
        } else {
            None
        };
        if other.modifiers(modifiers).iter().any(|modifier| {
            modifier.kind == TokenKind::Private
                || (!can_access_internal && modifier.kind == TokenKind::Internal)
        }) {
            continue;
        }
        match other.decl(id) {
            Declaration::Function(_) => {
                let signature = symbols
                    .functions
                    .get(name)
                    .and_then(|overloads| function_index.and_then(|index| overloads.get(index)));
                if let Some(signature) = signature {
                    let mut signature = signature.clone();
                    signature.linked_defaults = Some(
                        signature
                            .param_defaults
                            .iter()
                            .map(Option::is_some)
                            .collect(),
                    );
                    signature.param_defaults.fill(None);
                    if let Some(alias) = visible_name(name) {
                        compiler
                            .top_fns
                            .entry(alias.to_owned())
                            .or_default()
                            .push(signature.clone());
                    }
                    if !package.is_empty() {
                        compiler
                            .qualified_functions
                            .entry(format!("{package}.{name}"))
                            .or_default()
                            .push(signature);
                    }
                }
            }
            Declaration::Property(_) => {
                if let Some(field) = symbols.properties.get(&id) {
                    if let Some(alias) = visible_name(name) {
                        if field.extension_receiver.is_some() {
                            compiler.extension_props.entry(alias.to_owned())
                                .or_default().push(field.clone());
                        } else {
                            compiler.top_props.entry(alias.to_owned())
                                .or_insert_with(|| field.clone());
                        }
                    }
                    if !package.is_empty() && field.extension_receiver.is_none() {
                        compiler
                            .qualified_properties
                            .entry(format!("{package}.{name}"))
                            .or_insert_with(|| field.clone());
                    }
                }
            }
            Declaration::Class(_) => {
                for (key, class) in &symbols.classes {
                    let suffix = key
                        .strip_prefix(name)
                        .filter(|suffix| suffix.is_empty() || suffix.starts_with('$'));
                    if let Some(suffix) = suffix {
                        let mut class = class.clone();
                        class.decl_id = None;
                        if class.kind != ClassKind::AnnotationClass {
                            class.linked_ctor_defaults = Some(
                                class.ctor_defaults.iter().map(Option::is_some).collect(),
                            );
                        }
                        class.ctor_defaults.fill(None);
                        for (_, _, _, defaults) in &mut class.secondary_ctors {
                            defaults.fill(None);
                        }
                        for method in class.methods.values_mut().flatten() {
                            method.param_defaults.fill(None);
                        }
                        compiler
                            .foreign_classes
                            .insert(class.internal_name.clone(), class.clone());
                        if let Some(alias) = visible_name(name) {
                            compiler
                                .classes
                                .entry(format!("{alias}{suffix}"))
                                .or_insert(class);
                        }
                    }
                }
            }
            Declaration::TypeAlias(_) => {
                if let Some(target) = symbols.aliases.get(name) {
                    if let Some(alias) = visible_name(name) {
                        compiler.linked_type_aliases.entry(alias.to_owned())
                            .or_insert_with(|| target.clone());
                    }
                    if !package.is_empty() {
                        compiler.linked_type_aliases.entry(format!("{package}.{name}"))
                            .or_insert_with(|| target.clone());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k3_syntax::Parser;

    #[test]
    fn compiles_cross_package_default_argument_in_dependency() {
        let library = Parser::from_source(
            "package lib; private val end = \"K\"; fun greet(start: String, last: String = end) = start + last",
        ).unwrap().parse_file().unwrap();
        let application =
            Parser::from_source("package app; import lib.greet as text; fun box() = text(\"O\")")
                .unwrap()
                .parse_file()
                .unwrap();
        let lib_sources = [JvmSource {
            name: "Words.kt",
            file: &library,
        }];
        let app_sources = [JvmSource {
            name: "App.kt",
            file: &application,
        }];
        let dependencies = ["lib".to_owned()];
        let modules = [
            JvmModule {
                name: "app",
                dependencies: &dependencies,
                friends: &[],
                depends_on: &[],
                sources: &app_sources,
            },
            JvmModule {
                name: "lib",
                dependencies: &[],
                friends: &[],
                depends_on: &[],
                sources: &lib_sources,
            },
        ];
        let jar = compile_modules(&modules, Some("App.kt"), false).unwrap();
        assert!(
            jar.windows(b"app/AppKt.class".len())
                .any(|b| b == b"app/AppKt.class")
        );
        assert!(
            jar.windows(b"lib/WordsKt.class".len())
                .any(|b| b == b"lib/WordsKt.class")
        );
        assert!(
            jar.windows(b"greet$k3Default".len())
                .any(|b| b == b"greet$k3Default")
        );
    }

    #[test]
    fn detects_cycles_even_if_modules_have_no_sources() {
        let app = ["lib".to_owned()];
        let lib = ["app".to_owned()];
        let modules = [
            JvmModule {
                name: "app",
                dependencies: &app,
                friends: &[],
                depends_on: &[],
                sources: &[],
            },
            JvmModule {
                name: "lib",
                dependencies: &lib,
                friends: &[],
                depends_on: &[],
                sources: &[],
            },
        ];
        assert!(
            compile_modules(&modules, None, false)
                .unwrap_err()
                .message
                .contains("cycle")
        );
    }
}
