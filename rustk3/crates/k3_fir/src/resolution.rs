use crate::cone_types::ConeKotlinType;
use crate::dfa::DfaState;
use crate::diagnostics::DiagnosticBag;
use crate::symbols::*;
use k3_syntax::ast::*;
use k3_syntax::Span;
use k3_syntax::TokenKind;

pub struct FirModule {
    pub file_name: String,
    pub phase: FirResolvePhase,
    pub expr_types: Vec<Option<ConeKotlinType>>,
    pub scopes: Vec<Scope>,
    pub root_scope: ScopeId,
    pub diagnostics: DiagnosticBag,
}

impl FirModule {
    #[inline]
    pub fn get_expr_type(&self, id: ExprId) -> Option<&ConeKotlinType> {
        self.expr_types.get(id.0 as usize).and_then(|o| o.as_ref())
    }

    pub fn find_variable(&self, start: ScopeId, name: &str) -> Option<&VariableSymbol> {
        let mut cur = Some(start);
        while let Some(sid) = cur {
            let scope = &self.scopes[sid.0];
            if let Some(v) = scope.variables.get(name) {
                return Some(v);
            }
            cur = scope.parent;
        }
        None
    }

    pub fn find_functions(&self, start: ScopeId, name: &str) -> Option<&[FunctionSymbol]> {
        let mut cur = Some(start);
        while let Some(sid) = cur {
            let scope = &self.scopes[sid.0];
            if let Some(list) = scope.functions.get(name) {
                return Some(list.as_slice());
            }
            cur = scope.parent;
        }
        None
    }

    pub fn find_class(&self, start: ScopeId, name: &str) -> Option<&ClassSymbol> {
        let mut cur = Some(start);
        while let Some(sid) = cur {
            let scope = &self.scopes[sid.0];
            if let Some(c) = scope.classes.get(name) {
                return Some(c);
            }
            cur = scope.parent;
        }
        None
    }
}

pub struct FirResolver<'a> {
    file: &'a KtFile<'a>,
    module: FirModule,
    in_suspend: bool,
    current_return_type: Option<ConeKotlinType>,
    seen_top_level: k3_syntax::fast_hash::FastMap<String, Span>,
}

impl<'a> FirResolver<'a> {
    pub fn new(file: &'a KtFile<'a>, file_name: impl Into<String>) -> Self {
        let root_scope = Scope::default();
        let expr_len = file.pools.exprs.len();
        let mut resolver = Self {
            file,
            module: FirModule {
                file_name: file_name.into(),
                phase: FirResolvePhase::RawFir,
                expr_types: vec![None; expr_len],
                scopes: vec![root_scope],
                root_scope: ScopeId(0),
                diagnostics: DiagnosticBag::default(),
            },
            in_suspend: false,
            current_return_type: None,
            seen_top_level: k3_syntax::fast_hash::FastMap::default(),
        };
        resolver.register_builtins();
        resolver
    }

    pub fn resolve(mut self) -> FirModule {
        self.module.phase = FirResolvePhase::Imports;
        self.register_known_imports();

        self.module.phase = FirResolvePhase::Types;
        self.collect_top_level_declarations();

        self.module.phase = FirResolvePhase::Status;
        self.check_interface_implementations();

        self.module.phase = FirResolvePhase::BodyResolve;
        self.resolve_all_bodies();

        self.module
    }

    /// Pre-register top-level functions, classes, and properties from another project file.
    pub fn add_external_top_level(&mut self, other: &KtFile<'_>) {
        let saved_file = self.file;
        let saved_seen = std::mem::take(&mut self.seen_top_level);
        // Temporarily build symbols against `other` without mutating `self.seen_top_level`
        let dummy_resolver = FirResolver {
            file: other,
            module: FirModule {
                file_name: String::new(),
                phase: FirResolvePhase::RawFir,
                expr_types: Vec::new(),
                scopes: vec![Scope::default()],
                root_scope: ScopeId(0),
                diagnostics: DiagnosticBag::default(),
            },
            in_suspend: false,
            current_return_type: None,
            seen_top_level: k3_syntax::fast_hash::FastMap::default(),
        };
        let _ = saved_file;
        for &did in other.decl_ids(other.declarations) {
            match *other.decl(did) {
                Declaration::Function(f) => {
                    let sym = dummy_resolver.build_function_symbol(&f);
                    self.module.scopes[0].define_fun(sym);
                }
                Declaration::Class(c) => {
                    let cls = dummy_resolver.build_class_symbol(&c);
                    let ctor_fn = FunctionSymbol {
                        name: cls.name.clone(),
                        receiver_type: None,
                        param_names: cls.primary_ctor_params.iter().map(|p| p.name.clone()).collect(),
                        param_types: cls
                            .primary_ctor_params
                            .iter()
                            .map(|p| p.var_type.clone())
                            .collect(),
                        return_type: ConeKotlinType::from_kotlin_name(&cls.name),
                        is_suspend: false,
                        is_inline: false,
                        is_abstract: false,
                        is_override: false,
                        span: c.name.span,
                    };
                    self.module.scopes[0].define_fun(ctor_fn);
                    self.module.scopes[0].define_class(cls);
                }
                Declaration::Property(p) => {
                    let name = other.str(p.name.name).to_string();
                    let ty = p
                        .type_ref
                        .map(|t| dummy_resolver.resolve_type_ref(t))
                        .unwrap_or(ConeKotlinType::Any);
                    self.module.scopes[0].define_var(VariableSymbol {
                        name,
                        var_type: ty,
                        mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                        span: p.name.span,
                        is_parameter: false,
                    });
                }
                Declaration::TypeAlias(_) => {}
            }
        }
        self.seen_top_level = saved_seen;
    }

    fn push_scope(&mut self, parent: ScopeId) -> ScopeId {
        let id = ScopeId(self.module.scopes.len());
        self.module.scopes.push(Scope::with_parent(parent));
        id
    }

    fn set_expr_type(&mut self, id: ExprId, ty: ConeKotlinType) -> ConeKotlinType {
        let idx = id.0 as usize;
        if idx >= self.module.expr_types.len() {
            self.module.expr_types.resize(idx + 1, None);
        }
        self.module.expr_types[idx] = Some(ty.clone());
        ty
    }

    fn builtin_fn(
        name: &str,
        params: Vec<(&str, ConeKotlinType)>,
        ret: ConeKotlinType,
        is_suspend: bool,
        is_inline: bool,
    ) -> FunctionSymbol {
        FunctionSymbol {
            name: name.to_string(),
            receiver_type: None,
            param_names: params.iter().map(|(n, _)| (*n).to_string()).collect(),
            param_types: params.into_iter().map(|(_, t)| t).collect(),
            return_type: ret,
            is_suspend,
            is_inline,
            is_abstract: false,
            is_override: false,
            span: Span::empty(0),
        }
    }

    fn register_builtins(&mut self) {
        let scope = &mut self.module.scopes[0];
        let any_null = ConeKotlinType::Any.make_nullable();
        let list_any = ConeKotlinType::Class {
            name: "List".to_string(),
            type_args: vec![ConeKotlinType::Any],
        };
        let mlist_any = ConeKotlinType::Class {
            name: "MutableList".to_string(),
            type_args: vec![ConeKotlinType::Any],
        };
        let set_any = ConeKotlinType::Class {
            name: "Set".to_string(),
            type_args: vec![ConeKotlinType::Any],
        };
        let mset_any = ConeKotlinType::Class {
            name: "MutableSet".to_string(),
            type_args: vec![ConeKotlinType::Any],
        };
        let map_any = ConeKotlinType::Class {
            name: "Map".to_string(),
            type_args: vec![ConeKotlinType::Any, ConeKotlinType::Any],
        };
        let mmap_any = ConeKotlinType::Class {
            name: "MutableMap".to_string(),
            type_args: vec![ConeKotlinType::Any, ConeKotlinType::Any],
        };

        for (name, params, ret, susp, inl) in [
            ("println", vec![("message", any_null.clone())], ConeKotlinType::Unit, false, false),
            ("print", vec![("message", any_null.clone())], ConeKotlinType::Unit, false, false),
            ("readln", vec![], ConeKotlinType::String, false, false),
            ("readLine", vec![], ConeKotlinType::String.make_nullable(), false, false),
            ("listOf", vec![("elements", ConeKotlinType::Any)], list_any.clone(), false, false),
            ("mutableListOf", vec![("elements", ConeKotlinType::Any)], mlist_any.clone(), false, false),
            ("emptyList", vec![], list_any.clone(), false, false),
            ("setOf", vec![("elements", ConeKotlinType::Any)], set_any.clone(), false, false),
            ("mutableSetOf", vec![("elements", ConeKotlinType::Any)], mset_any, false, false),
            ("emptySet", vec![], set_any, false, false),
            ("mapOf", vec![("pairs", ConeKotlinType::Any)], map_any.clone(), false, false),
            ("mutableMapOf", vec![("pairs", ConeKotlinType::Any)], mmap_any, false, false),
            ("emptyMap", vec![], map_any, false, false),
            ("arrayOf", vec![("elements", ConeKotlinType::Any)], ConeKotlinType::Array(Box::new(ConeKotlinType::Any)), false, false),
            ("intArrayOf", vec![], ConeKotlinType::from_kotlin_name("IntArray"), false, false),
            ("byteArrayOf", vec![], ConeKotlinType::from_kotlin_name("ByteArray"), false, false),
            ("IntArray", vec![("size", ConeKotlinType::Int)], ConeKotlinType::from_kotlin_name("IntArray"), false, false),
            ("ByteArray", vec![("size", ConeKotlinType::Int)], ConeKotlinType::from_kotlin_name("ByteArray"), false, false),
            ("error", vec![("message", ConeKotlinType::Any)], ConeKotlinType::Nothing, false, false),
            ("TODO", vec![("reason", ConeKotlinType::String)], ConeKotlinType::Nothing, false, false),
            ("require", vec![("value", ConeKotlinType::Boolean)], ConeKotlinType::Unit, false, true),
            ("check", vec![("value", ConeKotlinType::Boolean)], ConeKotlinType::Unit, false, true),
            ("repeat", vec![("times", ConeKotlinType::Int)], ConeKotlinType::Unit, false, true),
            ("delay", vec![("timeMillis", ConeKotlinType::Long)], ConeKotlinType::Unit, true, false),
            ("maxOf", vec![("a", ConeKotlinType::Number), ("b", ConeKotlinType::Number)], ConeKotlinType::Int, false, false),
            ("minOf", vec![("a", ConeKotlinType::Number), ("b", ConeKotlinType::Number)], ConeKotlinType::Int, false, false),
        ] {
            scope.define_fun(Self::builtin_fn(name, params, ret, susp, inl));
        }

        // Core classes
        for cls_name in [
            "Any",
            "Unit",
            "Boolean",
            "Byte",
            "Short",
            "Int",
            "Long",
            "Float",
            "Double",
            "Char",
            "String",
            "Number",
            "Nothing",
            "Array",
            "IntArray",
            "ByteArray",
            "Iterable",
            "Collection",
            "List",
            "MutableList",
            "Set",
            "MutableSet",
            "Map",
            "MutableMap",
            "Throwable",
            "Exception",
            "RuntimeException",
            "IllegalArgumentException",
            "IllegalStateException",
            "Error",
        ] {
            let mut methods = Vec::new();
            let mut props = Vec::new();
            match cls_name {
                "List" | "MutableList" | "Set" | "MutableSet" | "Collection" | "Map" | "MutableMap" => {
                    props.push(VariableSymbol {
                        name: "size".to_string(),
                        var_type: ConeKotlinType::Int,
                        mutability: Mutability::Val,
                        span: Span::empty(0),
                        is_parameter: false,
                    });
                    methods.push(Self::builtin_fn("isEmpty", vec![], ConeKotlinType::Boolean, false, false));
                    methods.push(Self::builtin_fn("contains", vec![("element", ConeKotlinType::Any)], ConeKotlinType::Boolean, false, false));
                    methods.push(Self::builtin_fn("map", vec![("transform", ConeKotlinType::Any)], list_any.clone(), false, true));
                    methods.push(Self::builtin_fn("filter", vec![("predicate", ConeKotlinType::Any)], list_any.clone(), false, true));
                    methods.push(Self::builtin_fn("forEach", vec![("action", ConeKotlinType::Any)], ConeKotlinType::Unit, false, true));
                    methods.push(Self::builtin_fn("joinToString", vec![], ConeKotlinType::String, false, false));
                    if cls_name == "MutableList" || cls_name == "MutableSet" {
                        methods.push(Self::builtin_fn("add", vec![("element", ConeKotlinType::Any)], ConeKotlinType::Boolean, false, false));
                        methods.push(Self::builtin_fn("removeAt", vec![("index", ConeKotlinType::Int)], ConeKotlinType::Any, false, false));
                    }
                    if cls_name == "List" || cls_name == "MutableList" {
                        methods.push(Self::builtin_fn("get", vec![("index", ConeKotlinType::Int)], ConeKotlinType::Any, false, false));
                        methods.push(Self::builtin_fn("first", vec![], ConeKotlinType::Any, false, false));
                        methods.push(Self::builtin_fn("last", vec![], ConeKotlinType::Any, false, false));
                        methods.push(Self::builtin_fn("count", vec![], ConeKotlinType::Int, false, false));
                        methods.push(Self::builtin_fn("sum", vec![], ConeKotlinType::Int, false, false));
                    }
                }
                "String" => {
                    props.push(VariableSymbol {
                        name: "length".to_string(),
                        var_type: ConeKotlinType::Int,
                        mutability: Mutability::Val,
                        span: Span::empty(0),
                        is_parameter: false,
                    });
                    methods.push(Self::builtin_fn("isEmpty", vec![], ConeKotlinType::Boolean, false, false));
                    methods.push(Self::builtin_fn("trim", vec![], ConeKotlinType::String, false, false));
                    methods.push(Self::builtin_fn("uppercase", vec![], ConeKotlinType::String, false, false));
                    methods.push(Self::builtin_fn("lowercase", vec![], ConeKotlinType::String, false, false));
                    methods.push(Self::builtin_fn("toInt", vec![], ConeKotlinType::Int, false, false));
                    methods.push(Self::builtin_fn("toIntOrNull", vec![], ConeKotlinType::Int.make_nullable(), false, false));
                    methods.push(Self::builtin_fn("toLongOrNull", vec![], ConeKotlinType::Long.make_nullable(), false, false));
                    methods.push(Self::builtin_fn("format", vec![], ConeKotlinType::String, false, false));
                    methods.push(Self::builtin_fn("split", vec![("delim", ConeKotlinType::String)], list_any.clone(), false, false));
                    methods.push(Self::builtin_fn("startsWith", vec![("prefix", ConeKotlinType::String)], ConeKotlinType::Boolean, false, false));
                    methods.push(Self::builtin_fn("endsWith", vec![("suffix", ConeKotlinType::String)], ConeKotlinType::Boolean, false, false));
                }
                "Throwable" | "Exception" | "RuntimeException" => {
                    props.push(VariableSymbol {
                        name: "message".to_string(),
                        var_type: ConeKotlinType::String.make_nullable(),
                        mutability: Mutability::Val,
                        span: Span::empty(0),
                        is_parameter: false,
                    });
                }
                _ => {}
            }
            scope.define_class(ClassSymbol {
                name: cls_name.to_string(),
                kind: ClassKind::Class,
                super_types: vec![],
                primary_ctor_params: vec![],
                methods,
                properties: props,
                span: Span::empty(0),
            });
        }
    }

    fn register_known_imports(&mut self) {
        let imports = self.file.imports(self.file.imports);
        for imp in imports {
            let segs = self.file.idents(imp.path);
            let pkg: String = segs
                .iter()
                .map(|id| self.file.str(id.name))
                .collect::<Vec<_>>()
                .join(".");
            if pkg.starts_with("k3.runtime") {
                self.register_k3_runtime_symbols();
            }
            if pkg.starts_with("k3.test") {
                self.register_k3_test_symbols();
            }
        }
    }

    fn register_k3_runtime_symbols(&mut self) {
        let scope = &mut self.module.scopes[0];
        for (cls, props, methods) in [
            (
                "TimedResult",
                vec![
                    ("value", ConeKotlinType::Any),
                    ("elapsedMs", ConeKotlinType::Double),
                ],
                vec![],
            ),
            (
                "CommandOutput",
                vec![
                    ("exitCode", ConeKotlinType::Int),
                    ("stdout", ConeKotlinType::String),
                    ("stderr", ConeKotlinType::String),
                ],
                vec![],
            ),
            (
                "HttpResponseData",
                vec![
                    ("statusCode", ConeKotlinType::Int),
                    ("body", ConeKotlinType::String),
                ],
                vec![],
            ),
            (
                "K3Env",
                vec![],
                vec![Self::builtin_fn(
                    "get",
                    vec![("key", ConeKotlinType::String)],
                    ConeKotlinType::String,
                    false,
                    false,
                )],
            ),
            (
                "K3Json",
                vec![],
                vec![
                    Self::builtin_fn("stringify", vec![("value", ConeKotlinType::Any)], ConeKotlinType::String, false, false),
                    Self::builtin_fn("parse", vec![("raw", ConeKotlinType::String)], ConeKotlinType::Any, false, false),
                ],
            ),
            (
                "K3Http",
                vec![],
                vec![Self::builtin_fn(
                    "get",
                    vec![("url", ConeKotlinType::String)],
                    ConeKotlinType::from_kotlin_name("HttpResponseData"),
                    false,
                    false,
                )],
            ),
            (
                "K3Time",
                vec![],
                vec![Self::builtin_fn(
                    "measure",
                    vec![("block", ConeKotlinType::Any)],
                    ConeKotlinType::from_kotlin_name("TimedResult"),
                    false,
                    true,
                )],
            ),
            (
                "K3Process",
                vec![],
                vec![Self::builtin_fn(
                    "run",
                    vec![("cmd", ConeKotlinType::String)],
                    ConeKotlinType::from_kotlin_name("CommandOutput"),
                    false,
                    false,
                )],
            ),
            (
                "K3Async",
                vec![],
                vec![Self::builtin_fn(
                    "parallel",
                    vec![("tasks", ConeKotlinType::Any)],
                    ConeKotlinType::Class {
                        name: "List".to_string(),
                        type_args: vec![ConeKotlinType::Any],
                    },
                    false,
                    false,
                )],
            ),
        ] {
            let prop_syms = props
                .into_iter()
                .map(|(n, ty)| VariableSymbol {
                    name: n.to_string(),
                    var_type: ty,
                    mutability: Mutability::Val,
                    span: Span::empty(0),
                    is_parameter: false,
                })
                .collect();
            scope.define_class(ClassSymbol {
                name: cls.to_string(),
                kind: ClassKind::Object,
                super_types: vec![],
                primary_ctor_params: vec![],
                methods,
                properties: prop_syms,
                span: Span::empty(0),
            });
            scope.define_var(VariableSymbol {
                name: cls.to_string(),
                var_type: ConeKotlinType::from_kotlin_name(cls),
                mutability: Mutability::Val,
                span: Span::empty(0),
                is_parameter: false,
            });
        }
        scope.define_fun(Self::builtin_fn(
            "measure",
            vec![("block", ConeKotlinType::Any)],
            ConeKotlinType::from_kotlin_name("TimedResult"),
            false,
            true,
        ));
    }

    fn register_k3_test_symbols(&mut self) {
        let scope = &mut self.module.scopes[0];
        let any_null = ConeKotlinType::Any.make_nullable();
        for (name, params, ret) in [
            ("test", vec![("name", ConeKotlinType::String), ("body", ConeKotlinType::Any)], ConeKotlinType::Unit),
            ("runTests", vec![("suite", ConeKotlinType::String)], ConeKotlinType::Unit),
            ("expect", vec![("cond", ConeKotlinType::Boolean)], ConeKotlinType::Unit),
            ("expectEqual", vec![("actual", any_null.clone()), ("expected", any_null.clone())], ConeKotlinType::Unit),
            ("expectEquals", vec![("expected", any_null.clone()), ("actual", any_null.clone())], ConeKotlinType::Unit),
            ("expectTrue", vec![("cond", ConeKotlinType::Boolean)], ConeKotlinType::Unit),
            ("expectFalse", vec![("cond", ConeKotlinType::Boolean)], ConeKotlinType::Unit),
            ("expectThrows", vec![("block", ConeKotlinType::Any)], ConeKotlinType::Unit),
            ("fail", vec![("message", ConeKotlinType::String)], ConeKotlinType::Nothing),
        ] {
            scope.define_fun(Self::builtin_fn(name, params, ret, false, false));
        }
    }

    fn resolve_type_ref(&self, id: TypeId) -> ConeKotlinType {
        match *self.file.type_ref(id) {
            TypeRef::Simple {
                name,
                type_args,
                is_nullable,
                ..
            } => {
                let raw = self.file.str(name.name);
                let mut base = if raw == "Array" && !type_args.is_empty() {
                    let arg0 = self.file.type_ids(type_args)[0];
                    ConeKotlinType::Array(Box::new(self.resolve_type_ref(arg0)))
                } else {
                    let resolved_args: Vec<ConeKotlinType> = self
                        .file
                        .type_ids(type_args)
                        .iter()
                        .map(|&a| self.resolve_type_ref(a))
                        .collect();
                    let ty = ConeKotlinType::from_kotlin_name(raw);
                    if !resolved_args.is_empty() {
                        if let ConeKotlinType::Class { name, .. } = ty {
                            ConeKotlinType::Class {
                                name,
                                type_args: resolved_args,
                            }
                        } else {
                            ty
                        }
                    } else {
                        ty
                    }
                };
                if is_nullable {
                    base = base.make_nullable();
                }
                base
            }
            TypeRef::Qualified {
                name, is_nullable, ..
            } => {
                let mut ty = ConeKotlinType::from_kotlin_name(self.file.str(name.name));
                if is_nullable {
                    ty = ty.make_nullable();
                }
                ty
            }
            TypeRef::Function {
                params,
                return_type,
                is_nullable,
                ..
            } => {
                let ps = self
                    .file
                    .type_ids(params)
                    .iter()
                    .map(|&p| self.resolve_type_ref(p))
                    .collect();
                let rt = self.resolve_type_ref(return_type);
                let f = ConeKotlinType::Function {
                    params: ps,
                    return_type: Box::new(rt),
                    is_suspend: false,
                };
                if is_nullable { f.make_nullable() } else { f }
            }
            TypeRef::Nullable { inner, .. } => self.resolve_type_ref(inner).make_nullable(),
            TypeRef::DefinitelyNotNull { inner, .. } => self.resolve_type_ref(inner).unwrap_nullable().clone(),
        }
    }

    fn collect_top_level_declarations(&mut self) {
        let decl_ids = self.file.decl_ids(self.file.declarations);
        for &decl_id in decl_ids {
            match *self.file.decl(decl_id) {
                Declaration::Function(f) => {
                    let name = self.file.str(f.name.name).to_string();
                    let recv = f.receiver_type.map(|t| self.resolve_type_ref(t));
                    let sig_key = match recv.as_ref().and_then(|r| r.class_name()) {
                        Some(r) => format!("fun:{r}.{name}"),
                        None => format!("fun:{name}"),
                    };
                    if let Some(&prev) = self.seen_top_level.get(&sig_key) {
                        if prev != f.span {
                            self.module.diagnostics.error(
                                "E0010",
                                format!("Duplicate top-level function '{name}'"),
                                f.name.span,
                            );
                        }
                    } else {
                        self.seen_top_level.insert(sig_key, f.span);
                    }
                    let sym = self.build_function_symbol(&f);
                    if let Some(cls_name) = sym
                        .receiver_type
                        .as_ref()
                        .and_then(|t| t.class_name())
                        .map(|s| s.to_string())
                    {
                        if let Some(cls) = self.module.scopes[0].classes.get_mut(&cls_name) {
                            cls.methods.push(sym.clone());
                        }
                    }
                    self.module.scopes[0].define_fun(sym);
                }
                Declaration::Property(p) => {
                    let name = self.file.str(p.name.name).to_string();
                    let sig_key = format!("prop:{name}");
                    if self.seen_top_level.contains_key(&sig_key) {
                        self.module.diagnostics.error(
                            "E0010",
                            format!("Duplicate top-level property '{name}'"),
                            p.name.span,
                        );
                    } else {
                        self.seen_top_level.insert(sig_key, p.span);
                    }
                    let ty = p
                        .type_ref
                        .map(|t| self.resolve_type_ref(t))
                        .unwrap_or(ConeKotlinType::Any);
                    self.module.scopes[0].define_var(VariableSymbol {
                        name,
                        var_type: ty,
                        mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                        span: p.name.span,
                        is_parameter: false,
                    });
                }
                Declaration::Class(c) => {
                    let name = self.file.str(c.name.name).to_string();
                    let sig_key = format!("cls:{name}");
                    if self.seen_top_level.contains_key(&sig_key) {
                        self.module.diagnostics.error(
                            "E0010",
                            format!("Duplicate class declaration '{name}'"),
                            c.name.span,
                        );
                    } else {
                        self.seen_top_level.insert(sig_key, c.span);
                    }
                    let cls_sym = self.build_class_symbol(&c);
                    // Register primary constructor callable
                    let ctor_fn = FunctionSymbol {
                        name: name.clone(),
                        receiver_type: None,
                        param_names: cls_sym
                            .primary_ctor_params
                            .iter()
                            .map(|p| p.name.clone())
                            .collect(),
                        param_types: cls_sym
                            .primary_ctor_params
                            .iter()
                            .map(|p| p.var_type.clone())
                            .collect(),
                        return_type: ConeKotlinType::from_kotlin_name(&name),
                        is_suspend: false,
                        is_inline: false,
                        is_abstract: false,
                        is_override: false,
                        span: c.name.span,
                    };
                    self.module.scopes[0].define_fun(ctor_fn);
                    if c.kind == ClassKind::Object {
                        self.module.scopes[0].define_var(VariableSymbol {
                            name: name.clone(),
                            var_type: ConeKotlinType::from_kotlin_name(&name),
                            mutability: Mutability::Val,
                            span: c.name.span,
                            is_parameter: false,
                        });
                    }
                    self.module.scopes[0].define_class(cls_sym);
                }
                Declaration::TypeAlias(ta) => {
                    let name = self.file.str(ta.name.name).to_string();
                    self.module.scopes[0].define_class(ClassSymbol {
                        name,
                        kind: ClassKind::Class,
                        super_types: vec![],
                        primary_ctor_params: vec![],
                        methods: vec![],
                        properties: vec![],
                        span: ta.name.span,
                    });
                }
            }
        }
    }

    fn build_function_symbol(&self, f: &FunctionDecl) -> FunctionSymbol {
        let mut pnames = Vec::new();
        let mut ptypes = Vec::new();
        for p in self.file.params(f.params) {
            pnames.push(self.file.str(p.name.name).to_string());
            ptypes.push(
                p.type_ref
                    .map(|t| self.resolve_type_ref(t))
                    .unwrap_or(ConeKotlinType::Any),
            );
        }
        let has_override = self
            .file
            .modifiers(f.modifiers)
            .iter()
            .any(|m| m.kind == TokenKind::Override);
        let has_abstract_mod = self
            .file
            .modifiers(f.modifiers)
            .iter()
            .any(|m| m.kind == TokenKind::Abstract);
        FunctionSymbol {
            name: self.file.str(f.name.name).to_string(),
            receiver_type: f.receiver_type.map(|t| self.resolve_type_ref(t)),
            param_names: pnames,
            param_types: ptypes,
            return_type: f
                .return_type
                .map(|t| self.resolve_type_ref(t))
                .unwrap_or(ConeKotlinType::Unit),
            is_suspend: f.is_suspend,
            is_inline: f.is_inline,
            is_abstract: has_abstract_mod || f.body.is_none(),
            is_override: has_override,
            span: f.name.span,
        }
    }

    fn build_class_symbol(&self, c: &ClassDecl) -> ClassSymbol {
        let name = self.file.str(c.name.name).to_string();
        let super_types: Vec<String> = self
            .file
            .supers(c.super_types)
            .iter()
            .filter_map(|s| {
                self.resolve_type_ref(s.type_ref)
                    .class_name()
                    .map(|x| x.to_string())
            })
            .collect();
        let mut ctor_params = Vec::new();
        let mut properties = Vec::new();
        let mut methods = Vec::new();

        for p in self.file.params(c.primary_ctor_params) {
            let sym = VariableSymbol {
                name: self.file.str(p.name.name).to_string(),
                var_type: p
                    .type_ref
                    .map(|t| self.resolve_type_ref(t))
                    .unwrap_or(ConeKotlinType::Any),
                mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                span: p.name.span,
                is_parameter: true,
            };
            if p.is_val || p.is_var {
                properties.push(sym.clone());
            }
            ctor_params.push(sym);
        }

        for &m_id in self.file.decl_ids(c.members) {
            match *self.file.decl(m_id) {
                Declaration::Function(f) => {
                    let mut fsym = self.build_function_symbol(&f);
                    if c.kind == ClassKind::Interface && f.body.is_none() {
                        fsym.is_abstract = true;
                    }
                    methods.push(fsym);
                }
                Declaration::Property(p) => {
                    properties.push(VariableSymbol {
                        name: self.file.str(p.name.name).to_string(),
                        var_type: p
                            .type_ref
                            .map(|t| self.resolve_type_ref(t))
                            .unwrap_or(ConeKotlinType::Any),
                        mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                        span: p.name.span,
                        is_parameter: false,
                    });
                }
                _ => {}
            }
        }

        if c.kind == ClassKind::DataClass {
            methods.push(Self::builtin_fn("toString", vec![], ConeKotlinType::String, false, false));
            methods.push(Self::builtin_fn("hashCode", vec![], ConeKotlinType::Int, false, false));
            methods.push(Self::builtin_fn(
                "equals",
                vec![("other", ConeKotlinType::Any.make_nullable())],
                ConeKotlinType::Boolean,
                false,
                false,
            ));
        }

        ClassSymbol {
            name,
            kind: c.kind,
            super_types,
            primary_ctor_params: ctor_params,
            methods,
            properties,
            span: c.name.span,
        }
    }

    fn check_interface_implementations(&mut self) {
        let mut errors = Vec::new();
        for cls in self.module.scopes[0].classes.values() {
            if matches!(cls.kind, ClassKind::Interface | ClassKind::EnumClass | ClassKind::AnnotationClass) {
                continue;
            }
            for sup_name in &cls.super_types {
                if let Some(sup) = self.module.scopes[0].classes.get(sup_name) {
                    if sup.kind == ClassKind::Interface {
                        for m in &sup.methods {
                            if m.is_abstract && !cls.methods.iter().any(|cm| cm.name == m.name) {
                                errors.push((
                                    format!(
                                        "Class '{}' does not implement abstract member '{}' of interface '{}'",
                                        cls.name, m.name, sup_name
                                    ),
                                    cls.span,
                                ));
                            }
                        }
                    }
                }
            }
        }
        for (msg, span) in errors {
            self.module.diagnostics.error("E0112", msg, span);
        }
    }

    fn resolve_all_bodies(&mut self) {
        let root = self.module.root_scope;
        let mut dfa = DfaState::default();
        for &decl_id in self.file.decl_ids(self.file.declarations) {
            self.resolve_decl(decl_id, root, &mut dfa);
        }
    }

    fn resolve_decl(&mut self, decl_id: DeclId, scope: ScopeId, dfa: &mut DfaState) {
        match *self.file.decl(decl_id) {
            Declaration::Function(f) => self.resolve_function(&f, scope),
            Declaration::Property(p) => self.resolve_property(&p, scope, dfa),
            Declaration::Class(c) => {
                let cls_scope = self.push_scope(scope);
                let cls_name = self.file.str(c.name.name).to_string();
                let this_ty = ConeKotlinType::from_kotlin_name(&cls_name);
                self.module.scopes[cls_scope.0].define_var(VariableSymbol {
                    name: "this".to_string(),
                    var_type: this_ty,
                    mutability: Mutability::Val,
                    span: c.name.span,
                    is_parameter: false,
                });
                for p in self.file.params(c.primary_ctor_params) {
                    let ty = p
                        .type_ref
                        .map(|t| self.resolve_type_ref(t))
                        .unwrap_or(ConeKotlinType::Any);
                    self.module.scopes[cls_scope.0].define_var(VariableSymbol {
                        name: self.file.str(p.name.name).to_string(),
                        var_type: ty,
                        mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                        span: p.name.span,
                        is_parameter: true,
                    });
                }
                for &m_id in self.file.decl_ids(c.members) {
                    self.resolve_decl(m_id, cls_scope, &mut DfaState::default());
                }
            }
            Declaration::TypeAlias(_) => {}
        }
    }

    fn resolve_function(&mut self, f: &FunctionDecl, parent_scope: ScopeId) {
        let fn_scope = self.push_scope(parent_scope);
        if let Some(recv) = f.receiver_type {
            let rty = self.resolve_type_ref(recv);
            self.module.scopes[fn_scope.0].define_var(VariableSymbol {
                name: "this".to_string(),
                var_type: rty,
                mutability: Mutability::Val,
                span: f.name.span,
                is_parameter: false,
            });
        }
        for p in self.file.params(f.params) {
            let pty = p
                .type_ref
                .map(|t| self.resolve_type_ref(t))
                .unwrap_or(ConeKotlinType::Any);
            self.module.scopes[fn_scope.0].define_var(VariableSymbol {
                name: self.file.str(p.name.name).to_string(),
                var_type: pty,
                mutability: Mutability::Val,
                span: p.name.span,
                is_parameter: true,
            });
            if let Some(def) = p.default_value {
                let mut tmp = DfaState::default();
                let _ = self.resolve_expr(def, fn_scope, &mut tmp);
            }
        }
        let prev_susp = self.in_suspend;
        let prev_ret = self.current_return_type.take();
        self.in_suspend = f.is_suspend;
        self.current_return_type = f.return_type.map(|t| self.resolve_type_ref(t));

        let mut dfa = DfaState::default();
        match f.body {
            Some(FunctionBody::Block(bid)) => {
                let _ = self.resolve_block(bid, fn_scope, &mut dfa);
            }
            Some(FunctionBody::Expr(eid)) => {
                let ety = self.resolve_expr(eid, fn_scope, &mut dfa);
                if let Some(ref expected) = self.current_return_type {
                    if !ety.is_subtype_of(expected) {
                        self.module.diagnostics.error(
                            "E0040",
                            format!("Return expression type '{ety}' does not match '{expected}'"),
                            self.file.expr(eid).span(self.file),
                        );
                    }
                }
            }
            None => {}
        }

        self.in_suspend = prev_susp;
        self.current_return_type = prev_ret;
    }

    fn resolve_property(&mut self, p: &PropertyDecl, scope: ScopeId, dfa: &mut DfaState) {
        let declared_ty = p.type_ref.map(|t| self.resolve_type_ref(t));
        let init_ty = p.initializer.map(|e| self.resolve_expr(e, scope, dfa));
        if let Some(del) = p.delegate {
            let _ = self.resolve_expr(del, scope, dfa);
        }
        let final_ty = match (declared_ty, init_ty) {
            (Some(decl), Some(init)) => {
                if !init.is_subtype_of(&decl) && !matches!(decl, ConeKotlinType::Any) {
                    self.module.diagnostics.error(
                        "E0040",
                        format!("Initializer type '{init}' cannot be assigned to '{decl}'"),
                        p.span,
                    );
                }
                decl
            }
            (Some(decl), None) => decl,
            (None, Some(init)) => init,
            (None, None) => ConeKotlinType::Any,
        };
        if !p.destructuring_names.is_empty() {
            for &did in self.file.idents(p.destructuring_names) {
                self.module.scopes[scope.0].define_var(VariableSymbol {
                    name: self.file.str(did.name).to_string(),
                    var_type: ConeKotlinType::Any,
                    mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
                    span: did.span,
                    is_parameter: false,
                });
            }
            return;
        }
        self.module.scopes[scope.0].define_var(VariableSymbol {
            name: self.file.str(p.name.name).to_string(),
            var_type: final_ty,
            mutability: if p.is_var { Mutability::Var } else { Mutability::Val },
            span: p.name.span,
            is_parameter: false,
        });
    }

    fn resolve_block(
        &mut self,
        bid: BlockId,
        parent_scope: ScopeId,
        dfa: &mut DfaState,
    ) -> ConeKotlinType {
        let block_scope = self.push_scope(parent_scope);
        let blk = *self.file.block(bid);
        let mut last_ty = ConeKotlinType::Unit;
        for &stmt in self.file.stmts(blk.statements) {
            last_ty = self.resolve_statement(stmt, block_scope, dfa);
        }
        last_ty
    }

    fn resolve_statement(
        &mut self,
        stmt: Statement,
        scope: ScopeId,
        dfa: &mut DfaState,
    ) -> ConeKotlinType {
        match stmt {
            Statement::Declaration(d) => {
                self.resolve_decl(d, scope, dfa);
                ConeKotlinType::Unit
            }
            Statement::Expr(e) => self.resolve_expr(e, scope, dfa),
            Statement::Assignment {
                target, value, span, ..
            } => {
                if let Expr::Ident(id) = *self.file.expr(target) {
                    let name = self.file.str(id.name);
                    if let Some(sym) = self.module.find_variable(scope, name) {
                        if sym.mutability == Mutability::Val {
                            self.module.diagnostics.error(
                                "E0030",
                                format!("Val '{name}' cannot be reassigned"),
                                span,
                            );
                        }
                    }
                }
                let _ = self.resolve_expr(target, scope, dfa);
                let _ = self.resolve_expr(value, scope, dfa);
                ConeKotlinType::Unit
            }
            Statement::For {
                variable,
                iterable,
                body,
                ..
            } => {
                let iter_ty = self.resolve_expr(iterable, scope, dfa);
                let elem_ty = match iter_ty {
                    ConeKotlinType::Class { name, type_args } => {
                        if let Some(a) = type_args.into_iter().next() {
                            a
                        } else if name == "IntRange" {
                            ConeKotlinType::Int
                        } else {
                            ConeKotlinType::Any
                        }
                    }
                    _ => ConeKotlinType::Int,
                };
                let loop_scope = self.push_scope(scope);
                self.module.scopes[loop_scope.0].define_var(VariableSymbol {
                    name: self.file.str(variable.name).to_string(),
                    var_type: elem_ty,
                    mutability: Mutability::Val,
                    span: variable.span,
                    is_parameter: false,
                });
                let mut loop_dfa = dfa.clone();
                let _ = self.resolve_expr(body, loop_scope, &mut loop_dfa);
                ConeKotlinType::Unit
            }
            Statement::While {
                condition, body, ..
            }
            | Statement::DoWhile {
                body, condition, ..
            } => {
                let _ = self.resolve_expr(condition, scope, dfa);
                let mut loop_dfa = dfa.clone();
                let _ = self.resolve_expr(body, scope, &mut loop_dfa);
                ConeKotlinType::Unit
            }
        }
    }

    fn resolve_expr(&mut self, eid: ExprId, scope: ScopeId, dfa: &mut DfaState) -> ConeKotlinType {
        let expr = *self.file.expr(eid);
        let ty = match expr {
            Expr::IntLit { .. } => ConeKotlinType::Int,
            Expr::FloatLit { .. } => ConeKotlinType::Double,
            Expr::BoolLit { .. } => ConeKotlinType::Boolean,
            Expr::CharLit { .. } => ConeKotlinType::Char,
            Expr::StringLit { .. } => ConeKotlinType::String,
            Expr::StringTemplate { parts, .. } => {
                for &part in self.file.template_parts(parts) {
                    if let StringTemplatePart::Expr(inner) = part {
                        let _ = self.resolve_expr(inner, scope, dfa);
                    }
                }
                ConeKotlinType::String
            }
            Expr::NullLit { .. } => ConeKotlinType::Nothing.make_nullable(),
            Expr::Ident(id) => {
                let name = self.file.str(id.name);
                if let Some(narrowed) = dfa.get_narrowed(name) {
                    narrowed.clone()
                } else if let Some(var_sym) = self.module.find_variable(scope, name) {
                    let mut base = var_sym.var_type.clone();
                    if dfa.is_definitely_not_null(name) {
                        base = base.unwrap_nullable().clone();
                    }
                    base
                } else if self.module.find_functions(scope, name).is_some()
                    || self.module.find_class(scope, name).is_some()
                {
                    ConeKotlinType::Any
                } else if name == "it" {
                    ConeKotlinType::Any
                } else {
                    self.module.diagnostics.error(
                        "E0020",
                        format!("Unresolved reference '{name}'"),
                        id.span,
                    );
                    ConeKotlinType::Error
                }
            }
            Expr::This { .. } | Expr::Super { .. } => self
                .module
                .find_variable(scope, "this")
                .map(|v| v.var_type.clone())
                .unwrap_or(ConeKotlinType::Any),
            Expr::Binary {
                left, op, right, ..
            } => {
                let lty = self.resolve_expr(left, scope, dfa);
                let rty = self.resolve_expr(right, scope, dfa);
                match op {
                    BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::RefEq
                    | BinaryOp::RefNotEq
                    | BinaryOp::Lt
                    | BinaryOp::Gt
                    | BinaryOp::LtEq
                    | BinaryOp::GtEq
                    | BinaryOp::And
                    | BinaryOp::Or
                    | BinaryOp::In
                    | BinaryOp::NotIn => ConeKotlinType::Boolean,
                    BinaryOp::RangeTo | BinaryOp::RangeUntil => ConeKotlinType::Class {
                        name: "IntRange".to_string(),
                        type_args: vec![ConeKotlinType::Int],
                    },
                    BinaryOp::Elvis => lty.unwrap_nullable().common_supertype(&rty),
                    BinaryOp::Add => {
                        if matches!(lty, ConeKotlinType::String) {
                            ConeKotlinType::String
                        } else if matches!(lty, ConeKotlinType::Double)
                            || matches!(rty, ConeKotlinType::Double)
                        {
                            ConeKotlinType::Double
                        } else if matches!(lty, ConeKotlinType::Long)
                            || matches!(rty, ConeKotlinType::Long)
                        {
                            ConeKotlinType::Long
                        } else {
                            ConeKotlinType::Int
                        }
                    }
                    BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                        if matches!(lty, ConeKotlinType::Double)
                            || matches!(rty, ConeKotlinType::Double)
                        {
                            ConeKotlinType::Double
                        } else if matches!(lty, ConeKotlinType::Long)
                            || matches!(rty, ConeKotlinType::Long)
                        {
                            ConeKotlinType::Long
                        } else {
                            ConeKotlinType::Int
                        }
                    }
                }
            }
            Expr::Unary { op, operand, .. } => {
                let oty = self.resolve_expr(operand, scope, dfa);
                match op {
                    UnaryOp::Not => ConeKotlinType::Boolean,
                    UnaryOp::NotNull => oty.unwrap_nullable().clone(),
                    _ => oty,
                }
            }
            Expr::Call {
                callee,
                args,
                trailing_lambda,
                span,
                ..
            } => {
                for &arg in self.file.args(args) {
                    let _ = self.resolve_expr(arg.value, scope, dfa);
                }
                if let Some(lam) = trailing_lambda {
                    let _ = self.resolve_expr(lam, scope, dfa);
                }
                match *self.file.expr(callee) {
                    Expr::Ident(id) => {
                        let cname = self.file.str(id.name);
                        if let Some(fns) = self.module.find_functions(scope, cname) {
                            let is_susp = fns.iter().any(|f| f.is_suspend);
                            let ret = fns[0].return_type.clone();
                            if is_susp && !self.in_suspend {
                                self.module.diagnostics.error(
                                    "E0031",
                                    format!("Suspend function '{cname}' should be called only from a coroutine or another suspend function"),
                                    span,
                                );
                            }
                            ret
                        } else if self.module.find_class(scope, cname).is_some() {
                            ConeKotlinType::from_kotlin_name(cname)
                        } else {
                            let _ = self.resolve_expr(callee, scope, dfa);
                            ConeKotlinType::Any
                        }
                    }
                    Expr::MemberAccess {
                        receiver, member, ..
                    } => {
                        let rty = self.resolve_expr(receiver, scope, dfa);
                        let mname = self.file.str(member.name);
                        if let Some(cls_name) = rty.class_name() {
                            if let Some(cls) = self.module.find_class(scope, cls_name) {
                                if let Some(m) = cls.methods.iter().find(|m| m.name == mname) {
                                    return self.set_expr_type(eid, m.return_type.clone());
                                }
                            }
                        }
                        ConeKotlinType::Any
                    }
                    _ => {
                        let _ = self.resolve_expr(callee, scope, dfa);
                        ConeKotlinType::Any
                    }
                }
            }
            Expr::MemberAccess {
                receiver,
                member,
                is_safe,
                ..
            } => {
                let rty = self.resolve_expr(receiver, scope, dfa);
                let mname = self.file.str(member.name);
                let base_ret = if let Some(cls_name) = rty.class_name() {
                    self.module
                        .find_class(scope, cls_name)
                        .and_then(|c| c.properties.iter().find(|p| p.name == mname))
                        .map(|p| p.var_type.clone())
                        .unwrap_or(ConeKotlinType::Any)
                } else {
                    ConeKotlinType::Any
                };
                if is_safe { base_ret.make_nullable() } else { base_ret }
            }
            Expr::IndexAccess {
                receiver, indices, ..
            } => {
                let rty = self.resolve_expr(receiver, scope, dfa);
                for &idx in self.file.expr_ids(indices) {
                    let _ = self.resolve_expr(idx, scope, dfa);
                }
                match rty {
                    ConeKotlinType::Array(inner) => *inner,
                    ConeKotlinType::Class { name, type_args } => {
                        if let Some(a) = type_args.into_iter().next() {
                            a
                        } else if name == "IntArray" || name == "ByteArray" {
                            ConeKotlinType::Int
                        } else {
                            ConeKotlinType::Any
                        }
                    }
                    ConeKotlinType::String => ConeKotlinType::Char,
                    _ => ConeKotlinType::Any,
                }
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                let _ = self.resolve_expr(condition, scope, dfa);
                let mut then_dfa = dfa.clone();
                self.apply_condition_narrowing(condition, &mut then_dfa);
                let tty = self.resolve_expr(then_branch, scope, &mut then_dfa);
                if let Some(eb) = else_branch {
                    let mut else_dfa = dfa.clone();
                    let ety = self.resolve_expr(eb, scope, &mut else_dfa);
                    tty.common_supertype(&ety)
                } else {
                    ConeKotlinType::Unit
                }
            }
            Expr::When {
                subject, entries, ..
            } => {
                let subject_name = subject.and_then(|s| {
                    let _ = self.resolve_expr(s, scope, dfa);
                    if let Expr::Ident(id) = *self.file.expr(s) {
                        Some(self.file.str(id.name).to_string())
                    } else {
                        None
                    }
                });
                let mut result_ty: Option<ConeKotlinType> = None;
                for entry in self.file.when_entries(entries) {
                    let mut branch_dfa = dfa.clone();
                    if let Some(ref sname) = subject_name {
                        let conds = self.file.when_conds(entry.conditions);
                        if conds.len() == 1 {
                            match conds[0] {
                                WhenCondition::Is { negated: false, type_ref } => {
                                    branch_dfa.smart_cast(sname, self.resolve_type_ref(type_ref));
                                }
                                WhenCondition::Expr(ce) => {
                                    if matches!(*self.file.expr(ce), Expr::NullLit { .. }) {
                                        branch_dfa.mark_null(sname);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    for &cond in self.file.when_conds(entry.conditions) {
                        match cond {
                            WhenCondition::Expr(e) => {
                                let _ = self.resolve_expr(e, scope, dfa);
                            }
                            WhenCondition::In { range, .. } => {
                                let _ = self.resolve_expr(range, scope, dfa);
                            }
                            WhenCondition::Is { .. } => {}
                        }
                    }
                    let bty = self.resolve_expr(entry.body, scope, &mut branch_dfa);
                    result_ty = Some(match result_ty {
                        Some(prev) => prev.common_supertype(&bty),
                        None => bty,
                    });
                }
                result_ty.unwrap_or(ConeKotlinType::Unit)
            }
            Expr::Lambda { params, body, .. } => {
                let lam_scope = self.push_scope(scope);
                let mut ps = Vec::new();
                for p in self.file.params(params) {
                    let pty = p
                        .type_ref
                        .map(|t| self.resolve_type_ref(t))
                        .unwrap_or(ConeKotlinType::Any);
                    ps.push(pty.clone());
                    self.module.scopes[lam_scope.0].define_var(VariableSymbol {
                        name: self.file.str(p.name.name).to_string(),
                        var_type: pty,
                        mutability: Mutability::Val,
                        span: p.name.span,
                        is_parameter: true,
                    });
                }
                if params.is_empty() {
                    self.module.scopes[lam_scope.0].define_var(VariableSymbol {
                        name: "it".to_string(),
                        var_type: ConeKotlinType::Any,
                        mutability: Mutability::Val,
                        span: expr.span(self.file),
                        is_parameter: true,
                    });
                }
                let mut lam_dfa = dfa.clone();
                let rty = self.resolve_block(body, lam_scope, &mut lam_dfa);
                ConeKotlinType::Function {
                    params: ps,
                    return_type: Box::new(rty),
                    is_suspend: false,
                }
            }
            Expr::Block(bid) => self.resolve_block(bid, scope, dfa),
            Expr::Return { value, .. } => {
                if let Some(v) = value {
                    let _ = self.resolve_expr(v, scope, dfa);
                }
                ConeKotlinType::Nothing
            }
            Expr::Throw { value, .. } => {
                let _ = self.resolve_expr(value, scope, dfa);
                ConeKotlinType::Nothing
            }
            Expr::Break { .. } | Expr::Continue { .. } => ConeKotlinType::Nothing,
            Expr::IsCheck { expr: inner, .. } => {
                let _ = self.resolve_expr(inner, scope, dfa);
                ConeKotlinType::Boolean
            }
            Expr::AsCast {
                expr: inner,
                is_safe,
                type_ref,
                ..
            } => {
                let _ = self.resolve_expr(inner, scope, dfa);
                let target = self.resolve_type_ref(type_ref);
                if is_safe { target.make_nullable() } else { target }
            }
            Expr::Parenthesized { inner, .. } => self.resolve_expr(inner, scope, dfa),
            Expr::TryCatch {
                try_block,
                catch_clauses,
                finally_block,
                ..
            } => {
                let mut ty = self.resolve_block(try_block, scope, &mut dfa.clone());
                for c in self.file.catch_clauses(catch_clauses) {
                    let cs = self.push_scope(scope);
                    let pty = self.resolve_type_ref(c.param_type);
                    self.module.scopes[cs.0].define_var(VariableSymbol {
                        name: self.file.str(c.param_name.name).to_string(),
                        var_type: pty,
                        mutability: Mutability::Val,
                        span: c.param_name.span,
                        is_parameter: true,
                    });
                    let cty = self.resolve_block(c.block, cs, &mut dfa.clone());
                    ty = ty.common_supertype(&cty);
                }
                if let Some(fb) = finally_block {
                    let _ = self.resolve_block(fb, scope, &mut dfa.clone());
                }
                ty
            }
            Expr::AssignmentExpr { target, value, .. } => {
                let _ = self.resolve_expr(target, scope, dfa);
                let _ = self.resolve_expr(value, scope, dfa);
                ConeKotlinType::Unit
            }
            Expr::ObjectLiteral { members, .. } => {
                let obj_scope = self.push_scope(scope);
                for &m in self.file.decl_ids(members) {
                    self.resolve_decl(m, obj_scope, &mut DfaState::default());
                }
                ConeKotlinType::Any
            }
            Expr::CallableRef { receiver_expr, .. } => {
                if let Some(re) = receiver_expr {
                    let _ = self.resolve_expr(re, scope, dfa);
                }
                ConeKotlinType::Any
            }
            Expr::Labeled { expr: inner, .. } => self.resolve_expr(inner, scope, dfa),
            Expr::AnonymousFun {
                params,
                return_type,
                body,
                ..
            } => {
                let fn_scope = self.push_scope(scope);
                for &p in self.file.params(params) {
                    let pt = p
                        .type_ref
                        .map(|t| self.resolve_type_ref(t))
                        .unwrap_or(ConeKotlinType::Any);
                    self.module.scopes[fn_scope.0].define_var(VariableSymbol {
                        name: self.file.str(p.name.name).to_string(),
                        var_type: pt,
                        mutability: Mutability::Val,
                        span: p.name.span,
                        is_parameter: true,
                    });
                }
                let mut fn_dfa = dfa.clone();
                let rty = match body {
                    FunctionBody::Block(b) => self.resolve_block(b, fn_scope, &mut fn_dfa),
                    FunctionBody::Expr(e) => self.resolve_expr(e, fn_scope, &mut fn_dfa),
                };
                let ret = return_type
                    .map(|t| self.resolve_type_ref(t))
                    .unwrap_or(rty);
                ConeKotlinType::Function {
                    params: Vec::new(),
                    return_type: Box::new(ret),
                    is_suspend: false,
                }
            }
        };
        self.set_expr_type(eid, ty)
    }

    fn apply_condition_narrowing(&self, cond: ExprId, dfa: &mut DfaState) {
        match *self.file.expr(cond) {
            Expr::IsCheck {
                expr,
                negated: false,
                type_ref,
                ..
            } => {
                if let Expr::Ident(id) = *self.file.expr(expr) {
                    dfa.smart_cast(self.file.str(id.name), self.resolve_type_ref(type_ref));
                }
            }
            Expr::Binary {
                left,
                op: BinaryOp::NotEq,
                right,
                ..
            } => {
                if matches!(*self.file.expr(right), Expr::NullLit { .. }) {
                    if let Expr::Ident(id) = *self.file.expr(left) {
                        dfa.mark_not_null(self.file.str(id.name));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k3_syntax::Parser;

    #[test]
    fn resolve_valid_program() {
        let src = r#"
            fun add(a: Int, b: Int): Int = a + b
            fun main() {
                val res = add(1, 2)
                println("res=$res")
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        assert!(!fir.diagnostics.has_errors());
    }

    #[test]
    fn reject_val_reassignment_e0030() {
        let src = r#"
            fun main() {
                val x = 10
                x = 20
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        assert!(fir.diagnostics.diagnostics.iter().any(|d| d.code == "E0030"));
    }

    #[test]
    fn reject_duplicate_declaration_e0010() {
        let src = r#"
            fun foo() {}
            fun foo() {}
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        assert!(fir.diagnostics.diagnostics.iter().any(|d| d.code == "E0010"));
    }

    #[test]
    fn reject_suspend_in_nonsuspend_e0031() {
        let src = r#"
            suspend fun fetch(): String = "ok"
            fun main() {
                fetch()
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        assert!(fir.diagnostics.diagnostics.iter().any(|d| d.code == "E0031"));
    }

    #[test]
    fn reject_unimplemented_interface_method_e0112() {
        let src = r#"
            interface Greeter { fun greet(): String }
            class Bot : Greeter {}
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        assert!(fir.diagnostics.diagnostics.iter().any(|d| d.code == "E0112"));
    }
}
