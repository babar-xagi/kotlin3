use crate::bytecode::{op, CodeBuilder, JvmType};
use crate::classfile::*;
use crate::jar::{build_jar_bytes, JarEntry};
use k3_fir::FirModule;
use k3_syntax::ast::*;
use k3_syntax::fast_hash::FastMap;
use k3_syntax::TokenKind;
use std::fmt;

#[path = "program.rs"]
mod program;
#[path = "coroutines.rs"]
mod coroutines;
#[path = "reflection.rs"]
mod reflection;
#[path = "java_class.rs"]
mod java_class;
#[path = "range_runtime.rs"]
mod range_runtime;
pub use program::{JvmModule, JvmSource, compile_modules, compile_modules_with_java};

#[derive(Clone, Debug)]
pub struct CodegenError {
    pub message: String,
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JVM codegen error: {}", self.message)
    }
}

impl std::error::Error for CodegenError {}

#[derive(Clone, Debug, PartialEq)]
struct TypeInfo {
    jvm: JvmType,
    desc: String,
    internal_class: Option<String>,
    array_elem: Option<JvmType>,
    nullable_prim: Option<JvmType>,
    is_never: bool,
}

impl TypeInfo {
    fn void() -> Self {
        Self {
            jvm: JvmType::Void,
            desc: "V".to_string(),
            internal_class: None,
            array_elem: None,
            nullable_prim: None,
            is_never: false,
        }
    }

    fn never() -> Self {
        Self {
            jvm: JvmType::Void,
            desc: "V".to_string(),
            internal_class: None,
            array_elem: None,
            nullable_prim: None,
            is_never: true,
        }
    }

    fn primitive(jvm: JvmType, desc: &str) -> Self {
        Self {
            jvm,
            desc: desc.to_string(),
            internal_class: None,
            array_elem: None,
            nullable_prim: None,
            is_never: false,
        }
    }

    fn reference(internal: &str) -> Self {
        Self {
            jvm: JvmType::Ref,
            desc: format!("L{internal};"),
            internal_class: Some(internal.to_string()),
            array_elem: None,
            nullable_prim: None,
            is_never: false,
        }
    }

    fn array_of(elem: JvmType) -> Self {
        let desc = match elem {
            JvmType::Int => "[I",
            JvmType::Long => "[J",
            JvmType::Double => "[D",
            JvmType::Float => "[F",
            JvmType::Boolean => "[Z",
            JvmType::Byte => "[B",
            JvmType::Short => "[S",
            JvmType::Char => "[C",
            _ => "[Ljava/lang/Object;",
        };
        Self {
            jvm: JvmType::Ref,
            desc: desc.to_string(),
            internal_class: None,
            array_elem: Some(elem),
            nullable_prim: None,
            is_never: false,
        }
    }

    #[allow(dead_code)]
    fn int_array() -> Self {
        Self::array_of(JvmType::Int)
    }

    #[allow(dead_code)]
    fn byte_array() -> Self {
        Self::array_of(JvmType::Byte)
    }

    fn is_primitive(&self) -> bool {
        !matches!(self.jvm, JvmType::Void | JvmType::Ref)
    }
}

#[derive(Clone, Debug)]
struct LocalVar {
    slot: u16,
    info: TypeInfo,
    cell: bool,
}

impl LocalVar {
    fn storage_jvm(&self) -> JvmType {
        if self.cell { JvmType::Ref } else { self.info.jvm }
    }

    fn storage_desc(&self) -> &str {
        if self.cell { "[Ljava/lang/Object;" } else { &self.info.desc }
    }

    fn storage_type(&self) -> TypeInfo {
        if self.cell { TypeInfo::array_of(JvmType::Ref) } else { self.info.clone() }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MethodSig {
    name: String,
    desc: String,
    params: Vec<TypeInfo>,
    param_names: Vec<String>,
    param_defaults: Vec<Option<ExprId>>,
    linked_defaults: Option<Vec<bool>>,
    reflected_parameters: Vec<Option<String>>,
    vararg_idx: Option<usize>,
    ret: TypeInfo,
    has_receiver: bool,
    #[allow(dead_code)]
    is_static: bool,
    is_abstract: bool,
    owner_internal: Option<String>,
}

impl MethodSig {
    fn reified_signature(&self) -> Option<Self> {
        if self.reflected_parameters.iter().all(Option::is_none) {
            return None;
        }
        let mut specialized = self.clone();
        specialized.name.push_str("$k3Reified");
        for name in self.reflected_parameters.iter().flatten() {
            specialized.params.push(TypeInfo::reference("kotlin/reflect/KType"));
            specialized.param_names.push(format!("$k3type${name}"));
        }
        specialized.reflected_parameters.clear();
        specialized.desc = JvmCompiler::build_desc(&specialized.params, &specialized.ret);
        Some(specialized)
    }

    fn default_name(&self) -> String {
        if self.name == "<init>" { "$k3NewDefault".to_owned() }
        else { format!("{}$k3Default", self.name) }
    }

    fn default_desc(&self) -> String {
        let mut params = self.params.clone();
        params.extend((0..self.param_names.len().div_ceil(32))
            .map(|_| TypeInfo::primitive(JvmType::Int, "I")));
        JvmCompiler::build_desc(&params, &self.ret)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct FieldSig {
    owner_internal: Option<String>,
    extension_receiver: Option<TypeInfo>,
    name: String,
    info: TypeInfo,
    has_getter: bool,
    has_setter: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct ClassMeta {
    name: String,
    internal_name: String,
    kind: ClassKind,
    is_interface: bool,
    is_data: bool,
    is_abstract: bool,
    super_internal: String,
    #[allow(dead_code)]
    super_name: Option<String>,
    interfaces: Vec<String>,
    ctor_desc: String,
    ctor_params: Vec<FieldSig>,
    ctor_defaults: Vec<Option<ExprId>>,
    linked_ctor_defaults: Option<Vec<bool>>,
    ctor_vararg_idx: Option<usize>,
    secondary_ctors: Vec<(String, Vec<TypeInfo>, Vec<String>, Vec<Option<ExprId>>)>,
    fields: Vec<FieldSig>,
    methods: FastMap<String, Vec<MethodSig>>,
    enum_entries: Vec<String>,
    companion_internal: Option<String>,
    companion_name: Option<String>,
    decl_id: Option<DeclId>,
}

impl ClassMeta {
    fn constructor_signature(&self) -> MethodSig {
        MethodSig {
            name: "<init>".to_owned(),
            desc: self.ctor_desc.clone(),
            params: self.ctor_params.iter().map(|parameter| parameter.info.clone()).collect(),
            param_names: self.ctor_params.iter().map(|parameter| parameter.name.clone()).collect(),
            param_defaults: self.ctor_defaults.clone(),
            linked_defaults: self.linked_ctor_defaults.clone(),
            reflected_parameters: Vec::new(),
            vararg_idx: self.ctor_vararg_idx,
            ret: TypeInfo::reference(&self.internal_name),
            has_receiver: false,
            is_static: false,
            is_abstract: false,
            owner_internal: Some(self.internal_name.clone()),
        }
    }
}

struct LoopTarget {
    label: Option<String>,
    continue_pc: Option<usize>,
    continue_patches: Vec<usize>,
    break_patches: Vec<usize>,
}

pub fn compile_to_jar(
    file: &KtFile<'_>,
    _fir: &FirModule,
    main_class_base: Option<&str>,
) -> Result<Vec<u8>, CodegenError> {
    let name = main_class_base.or_else(|| file.jvm_name.map(|name| file.str(name)));
    let mut compiler = JvmCompiler::new(file, name.unwrap_or("MainKt"));
    compiler.collect_declarations();
    let main_class = compiler.main_internal.replace('/', ".");
    let entries = compiler.emit_classes(false)?;
    Ok(build_jar_bytes(&entries, Some(&main_class)))
}

fn is_expect_declaration(file: &KtFile<'_>, id: DeclId) -> bool {
    let modifiers = match file.decl(id) {
        Declaration::Function(function) => function.modifiers,
        Declaration::Property(property) => property.modifiers,
        Declaration::Class(class) => class.modifiers,
        Declaration::TypeAlias(alias) => alias.modifiers,
    };
    file.modifiers(modifiers).iter().any(|modifier| modifier.kind == TokenKind::Expect)
}

fn package_prefix(file: &KtFile<'_>) -> String {
    let package = file.str(file.package_name);
    if package.is_empty() {
        String::new()
    } else {
        format!("{}/", package.replace('.', "/"))
    }
}

struct JvmCompiler<'a> {
    file: &'a KtFile<'a>,
    pkg_prefix: String,
    main_internal: String,
    type_aliases: FastMap<String, TypeId>,
    linked_type_aliases: FastMap<String, TypeInfo>,
    type_params_stack: Vec<FastMap<String, (TypeInfo, bool)>>,
    classes: FastMap<String, ClassMeta>,
    classes_by_internal: FastMap<String, String>,
    foreign_classes: FastMap<String, ClassMeta>,
    java_static_fields: FastMap<(String, String), FieldSig>,
    java_static_methods: FastMap<(String, String), Vec<MethodSig>>,
    top_fns: FastMap<String, Vec<MethodSig>>,
    top_props: FastMap<String, FieldSig>,
    extension_props: FastMap<String, Vec<FieldSig>>,
    declared_props: FastMap<DeclId, FieldSig>,
    qualified_functions: FastMap<String, Vec<MethodSig>>,
    qualified_properties: FastMap<String, FieldSig>,
    extra_main_methods: Vec<(u16, String, String, CodeAttr)>,
    entries: Vec<JarEntry>,
    emitted_classes: FastMap<String, ()>,
    lambda_counter: usize,
    anon_counter: usize,
    anonymous_captures: FastMap<String, Vec<(String, LocalVar)>>,
    needs_coroutine_adapters: bool,
    needs_int_range_cls: bool,
    needs_long_range_cls: bool,
    needs_char_range_cls: bool,
    needs_floating_range_cls: bool,
    needs_comparable_range_cls: bool,
    emit_linkage: bool,
    emit_expect: bool,
}

impl<'a> JvmCompiler<'a> {
    fn new(file: &'a KtFile<'a>, base: &str) -> Self {
        let pkg_prefix = package_prefix(file);
        let main_internal = format!("{pkg_prefix}{base}");
        Self {
            file,
            pkg_prefix,
            main_internal,
            type_aliases: FastMap::default(),
            linked_type_aliases: FastMap::default(),
            type_params_stack: Vec::new(),
            classes: FastMap::default(),
            classes_by_internal: FastMap::default(),
            foreign_classes: FastMap::default(),
            java_static_fields: FastMap::default(),
            java_static_methods: FastMap::default(),
            top_fns: FastMap::default(),
            top_props: FastMap::default(),
            extension_props: FastMap::default(),
            declared_props: FastMap::default(),
            qualified_functions: FastMap::default(),
            qualified_properties: FastMap::default(),
            extra_main_methods: Vec::new(),
            entries: Vec::new(),
            emitted_classes: FastMap::default(),
            lambda_counter: 0,
            anon_counter: 0,
            anonymous_captures: FastMap::default(),
            needs_coroutine_adapters: false,
            needs_int_range_cls: false,
            needs_long_range_cls: false,
            needs_char_range_cls: false,
            needs_floating_range_cls: false,
            needs_comparable_range_cls: false,
            emit_linkage: false,
            emit_expect: true,
        }
    }

    fn emit_classes(mut self, emit_linkage: bool) -> Result<Vec<JarEntry>, CodegenError> {
        self.emit_linkage = emit_linkage;
        self.compile_user_classes()?;
        let data = self.compile_main_class(emit_linkage)?;
        if self.needs_coroutine_adapters {
            self.emit_coroutine_adapters();
        }
        if self.needs_int_range_cls {
            self.emit_progression_class(JvmType::Int);
        }
        if self.needs_long_range_cls {
            self.emit_progression_class(JvmType::Long);
        }
        if self.needs_char_range_cls {
            self.emit_progression_class(JvmType::Char);
        }
        if self.needs_floating_range_cls {
            self.emit_closed_range_class("K3FloatingRange", JvmType::Double);
        }
        if self.needs_comparable_range_cls {
            self.emit_closed_range_class("K3ComparableRange", JvmType::Ref);
        }
        self.entries.push(JarEntry { name: format!("{}.class", self.main_internal), data });
        Ok(self.entries)
    }

    fn push_type_params(&mut self, tps: TypeParamSlice) {
        let mut map = FastMap::default();
        for tp in self.file.type_params(tps) {
            let name = self.file.str(tp.name.name).to_string();
            let bound = tp
                .upper_bound
                .map(|b| self.type_ref_info(b))
                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
            let nullable = tp.upper_bound.is_none_or(|bound| self.type_can_be_null(bound));
            map.insert(name, (bound, nullable));
        }
        self.type_params_stack.push(map);
    }

    fn pop_type_params(&mut self) {
        self.type_params_stack.pop();
    }

    fn lookup_type_param(&self, name: &str) -> Option<TypeInfo> {
        for frame in self.type_params_stack.iter().rev() {
            if let Some((info, _)) = frame.get(name) {
                return Some(info.clone());
            }
        }
        None
    }

    fn type_can_be_null(&self, id: TypeId) -> bool {
        match *self.file.type_ref(id) {
            TypeRef::Nullable { .. } => true,
            TypeRef::Simple { name, is_nullable, .. } => is_nullable || self.type_params_stack
                .iter().rev().find_map(|frame| frame.get(self.file.str(name.name)))
                .is_some_and(|(_, nullable)| *nullable),
            TypeRef::Qualified { is_nullable, .. } => is_nullable,
            _ => false,
        }
    }

    fn resolve_class_meta(&self, internal: &str) -> Option<&ClassMeta> {
        if let Some(key) = self.classes_by_internal.get(internal) {
            return self.classes.get(key);
        }
        self.classes.values().find(|m| m.internal_name == internal)
            .or_else(|| self.foreign_classes.get(internal))
    }

    fn find_class_field(&self, internal: &str, field_name: &str) -> Option<(String, FieldSig)> {
        let mut cur = internal.to_string();
        let mut depth = 0;
        while depth < 16 {
            depth += 1;
            let Some(meta) = self.resolve_class_meta(&cur) else {
                break;
            };
            if let Some(f) = meta.fields.iter().find(|f| f.name == field_name) {
                return Some((meta.internal_name.clone(), f.clone()));
            }
            if meta.super_internal == "java/lang/Object" || meta.super_internal == cur {
                break;
            }
            cur = meta.super_internal.clone();
        }
        None
    }

    fn has_unambiguous_method(&self, owner: &str, name: &str) -> bool {
        self.resolve_class_meta(owner)
            .and_then(|class| class.methods.get(name))
            .is_some_and(|methods| methods.len() == 1)
    }

    fn find_class_method(
        &self,
        internal: &str,
        method_name: &str,
        arg_count: usize,
    ) -> Option<(String, bool, MethodSig)> {
        self.find_selected_method(internal, method_name,
            |methods| Self::pick_overload(methods, arg_count, false))
    }

    fn find_selected_method(
        &self,
        internal: &str,
        method_name: &str,
        select: impl for<'b> Fn(&'b [MethodSig]) -> Option<&'b MethodSig>,
    ) -> Option<(String, bool, MethodSig)> {
        let mut cur = internal.to_string();
        let mut depth = 0;
        while depth < 16 {
            depth += 1;
            let Some(meta) = self.resolve_class_meta(&cur) else {
                break;
            };
            if let Some(list) = meta.methods.get(method_name) {
                if let Some(sig) = select(list) {
                    return Some((meta.internal_name.clone(), meta.is_interface, sig.clone()));
                }
            }
            // Check implemented interfaces for inherited abstract/default methods
            for iface in &meta.interfaces {
                if let Some(imeta) = self.resolve_class_meta(iface) {
                    if let Some(list) = imeta.methods.get(method_name) {
                        if let Some(sig) = select(list) {
                            return Some((meta.internal_name.clone(), meta.is_interface, sig.clone()));
                        }
                    }
                }
            }
            if meta.super_internal == "java/lang/Object" || meta.super_internal == cur {
                break;
            }
            cur = meta.super_internal.clone();
        }
        None
    }

    fn pick_overload(list: &[MethodSig], arg_count: usize, expect_receiver: bool) -> Option<&MethodSig> {
        let filtered: Vec<&MethodSig> = list
            .iter()
            .filter(|s| s.has_receiver == expect_receiver)
            .collect();
        let pool = if filtered.is_empty() {
            list.iter().collect::<Vec<_>>()
        } else {
            filtered
        };
        // Exact param count match first
        let recv_off = if expect_receiver { 1 } else { 0 };
        if let Some(s) = pool
            .iter()
            .find(|s| s.params.len().saturating_sub(recv_off) == arg_count)
        {
            return Some(*s);
        }
        // Match considering defaults or varargs
        if let Some(s) = pool.iter().find(|s| Self::accepts_arity(s, arg_count, recv_off)) {
            return Some(*s);
        }
        pool.first().copied()
    }

    fn pick_typed_overload<'b>(
        list: &'b [MethodSig],
        args: &[ValueArgument],
        total_args: usize,
        extension: bool,
        guess: impl Fn(ExprId) -> TypeInfo,
    ) -> Option<&'b MethodSig> {
        let fallback = Self::pick_overload(list, total_args, extension);
        if list.len() < 2 || args.len() != total_args || args.is_empty()
            || args.iter().any(|argument| argument.name.is_some() || argument.is_spread)
        {
            return fallback;
        }
        let hints: Vec<_> = args.iter().map(|argument| guess(argument.value)).collect();
        if hints.iter().any(|hint| hint.desc == "Ljava/lang/Object;" || hint.is_never) {
            return fallback;
        }
        let offset = usize::from(extension);
        let mut compatible = list.iter().filter_map(|signature| {
            if signature.has_receiver != extension || signature.vararg_idx.is_some()
                || signature.params.len() != offset + total_args
            {
                return None;
            }
            let mut conversions = 0;
            for (value, parameter) in hints.iter().zip(&signature.params[offset..]) {
                if value.desc != parameter.desc {
                    if parameter.desc != "Ljava/lang/Object;" {
                        return None;
                    }
                    conversions += 1;
                }
            }
            Some((conversions, signature))
        });
        let Some((mut score, mut chosen)) = compatible.next() else {
            return fallback;
        };
        let mut tied = false;
        for (conversions, signature) in compatible {
            if conversions < score {
                score = conversions;
                chosen = signature;
                tied = false;
            } else if conversions == score {
                tied = true;
            }
        }
        if tied { fallback } else { Some(chosen) }
    }

    fn accepts_arity(sig: &MethodSig, arg_count: usize, receiver_offset: usize) -> bool {
        let total = sig.params.len().saturating_sub(receiver_offset);
        let required = sig.param_defaults.iter().enumerate()
            .filter(|(index, default)| default.is_none() && sig.vararg_idx != Some(*index)
                && !sig.linked_defaults.as_ref().is_some_and(|defaults| defaults[*index]))
            .count();
        arg_count >= required && (arg_count <= total || sig.vararg_idx.is_some())
    }

    fn qualified_name(&self, expression: ExprId, locals: &[FastMap<String, LocalVar>]) -> Option<String> {
        match *self.file.expr(expression) {
            Expr::Ident(identifier) => {
                let name = self.file.str(identifier.name);
                (!locals.iter().any(|scope| scope.contains_key(name))
                    && !self.top_props.contains_key(name) && !self.classes.contains_key(name))
                    .then(|| name.to_owned())
            }
            Expr::MemberAccess { receiver, member, is_safe: false, .. } => {
                let namespace = self.qualified_name(receiver, locals)?;
                Some(format!("{namespace}.{}", self.file.str(member.name)))
            }
            _ => None,
        }
    }

    fn namespace_member(&self, receiver: ExprId, member: &str, locals: &[FastMap<String, LocalVar>]) -> Option<String> {
        self.qualified_name(receiver, locals).map(|prefix| format!("{prefix}.{member}"))
    }

    fn qualified_class(&self, name: &str) -> Option<&ClassMeta> {
        self.resolve_class_meta(&name.replace('.', "/"))
    }

    fn java_class_qualifier(
        &self, expression: ExprId, locals: &[FastMap<String, LocalVar>],
    ) -> Option<&ClassMeta> {
        match *self.file.expr(expression) {
            Expr::Ident(id) => {
                let name = self.file.str(id.name);
                if locals.iter().any(|scope| scope.contains_key(name)) || self.top_props.contains_key(name) {
                    return None;
                }
                self.classes.get(name)
            }
            Expr::MemberAccess { receiver, member, is_safe: false, .. } => {
                let name = self.file.str(member.name);
                if let Some(outer) = self.java_class_qualifier(receiver, locals) {
                    return self.resolve_class_meta(&format!("{}${name}", outer.internal_name));
                }
                let name = self.qualified_name(expression, locals)?;
                self.qualified_class(&name)
            }
            _ => None,
        }
    }

    fn java_static_member<'b, T>(
        &'b self, receiver: ExprId, name: &str, locals: &[FastMap<String, LocalVar>],
        members: &'b FastMap<(String, String), T>,
    ) -> Option<(&'b ClassMeta, &'b T)> {
        if members.is_empty() {
            return None;
        }
        let mut class = self.java_class_qualifier(receiver, locals)?;
        for _ in 0..32 {
            if let Some(member) = members.get(&(class.internal_name.clone(), name.to_owned())) {
                return Some((class, member));
            }
            class = self.resolve_class_meta(&class.super_internal)?;
        }
        None
    }

    fn nullable_alias_type(&self, target: &TypeInfo, nullable: bool) -> TypeInfo {
        if nullable && target.is_primitive() {
            let name = match target.jvm {
                JvmType::Boolean => "Boolean",
                JvmType::Byte => "Byte",
                JvmType::Short => "Short",
                JvmType::Char => "Char",
                JvmType::Int => "Int",
                JvmType::Long => "Long",
                JvmType::Float => "Float",
                JvmType::Double => "Double",
                _ => return target.clone(),
            };
            self.name_to_type_info(name, true)
        } else {
            target.clone()
        }
    }

    fn class_for_name(&self, name: &str) -> Option<&ClassMeta> {
        if let Some(class) = self.classes.get(name) {
            return Some(class);
        }
        let alias = self.type_aliases.get(name).map(|&target| self.type_ref_info(target))
            .or_else(|| self.linked_type_aliases.get(name).cloned())?;
        self.resolve_class_meta(alias.internal_class.as_deref()?)
    }

    fn type_ref_info(&self, tid: TypeId) -> TypeInfo {
        self.type_ref_info_depth(tid, 0)
    }

    fn qualified_type_name(&self, tid: TypeId) -> Option<String> {
        match *self.file.type_ref(tid) {
            TypeRef::Simple { name, .. } => Some(self.file.str(name.name).to_owned()),
            TypeRef::Qualified { qualifier, name, .. } => {
                Some(format!("{}.{}", self.qualified_type_name(qualifier)?, self.file.str(name.name)))
            }
            _ => None,
        }
    }

    fn type_ref_info_depth(&self, tid: TypeId, depth: usize) -> TypeInfo {
        if depth > 8 {
            return TypeInfo::reference("java/lang/Object");
        }
        match *self.file.type_ref(tid) {
            TypeRef::Simple {
                name,
                type_args,
                is_nullable,
                ..
            } => {
                let raw = self.file.str(name.name);
                if raw == "Array" {
                    let _ = type_args;
                    return TypeInfo::array_of(JvmType::Ref);
                }
                if let Some(&alias_target) = self.type_aliases.get(raw) {
                    let target = self.type_ref_info_depth(alias_target, depth + 1);
                    return self.nullable_alias_type(&target, is_nullable);
                }
                if let Some(info) = self.linked_type_aliases.get(raw) {
                    return self.nullable_alias_type(info, is_nullable);
                }
                self.name_to_type_info(raw, is_nullable)
            }
            TypeRef::Qualified {
                qualifier,
                name,
                is_nullable,
                ..
            } => {
                let seg = self.file.str(name.name);
                if let Some(name) = self.qualified_type_name(tid) {
                    if let Some(found) = self.qualified_class(&name) {
                        return TypeInfo::reference(&found.internal_name);
                    }
                    if let Some(info) = self.linked_type_aliases.get(&name) {
                        return self.nullable_alias_type(info, is_nullable);
                    }
                }
                // Check nested class `Outer.Inner` -> `Outer$Inner`
                if let TypeRef::Simple { name: qname, .. } = *self.file.type_ref(qualifier) {
                    let qraw = self.file.str(qname.name);
                    let nested_key = format!("{qraw}${seg}");
                    if let Some(cm) = self.classes.get(&nested_key) {
                        return TypeInfo::reference(&cm.internal_name);
                    }
                    // Well-known Java/Kotlin qualified types
                    match (qraw, seg) {
                        ("Map", "Entry") => return TypeInfo::reference("java/util/Map$Entry"),
                        ("kotlin", _) | ("lang", _) | ("util", _) => {
                            return self.name_to_type_info(seg, is_nullable);
                        }
                        _ => {}
                    }
                }
                self.name_to_type_info(seg, is_nullable)
            }
            TypeRef::Function { .. } => TypeInfo::reference("java/util/function/Function"),
            TypeRef::DefinitelyNotNull { inner, .. } => self.type_ref_info_depth(inner, depth + 1),
            TypeRef::Nullable { inner, .. } => {
                let t = self.type_ref_info_depth(inner, depth + 1);
                if t.jvm == JvmType::Void {
                    return TypeInfo::reference("kotlin/Unit");
                }
                if t.is_primitive() {
                    let boxed = MethodGen::boxed_internal_name(&t);
                    TypeInfo {
                        jvm: JvmType::Ref,
                        desc: format!("L{boxed};"),
                        internal_class: Some(boxed),
                        array_elem: None,
                        nullable_prim: Some(t.jvm),
                        is_never: false,
                    }
                } else {
                    t
                }
            }
        }
    }

    fn name_to_type_info(&self, name: &str, nullable: bool) -> TypeInfo {
        if let Some(tp) = self.lookup_type_param(name) {
            return tp;
        }
        if matches!(name, "Result" | "Continuation" | "CoroutineContext" | "KClass" | "KType" | "KTypeParameter" | "KTypeProjection")
            && let Some(class) = self.classes.get(name)
        {
            return TypeInfo::reference(&class.internal_name);
        }
        if nullable {
            return match name {
                "Int" | "UInt" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Integer;".to_string(),
                    internal_class: Some("java/lang/Integer".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Int),
                    is_never: false,
                },
                "Byte" | "UByte" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Byte;".to_string(),
                    internal_class: Some("java/lang/Byte".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Byte),
                    is_never: false,
                },
                "Short" | "UShort" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Short;".to_string(),
                    internal_class: Some("java/lang/Short".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Short),
                    is_never: false,
                },
                "Char" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Character;".to_string(),
                    internal_class: Some("java/lang/Character".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Char),
                    is_never: false,
                },
                "Long" | "ULong" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Long;".to_string(),
                    internal_class: Some("java/lang/Long".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Long),
                    is_never: false,
                },
                "Float" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Float;".to_string(),
                    internal_class: Some("java/lang/Float".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Float),
                    is_never: false,
                },
                "Double" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Double;".to_string(),
                    internal_class: Some("java/lang/Double".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Double),
                    is_never: false,
                },
                "Boolean" => TypeInfo {
                    jvm: JvmType::Ref,
                    desc: "Ljava/lang/Boolean;".to_string(),
                    internal_class: Some("java/lang/Boolean".to_string()),
                    array_elem: None,
                    nullable_prim: Some(JvmType::Boolean),
                    is_never: false,
                },
                "Unit" => TypeInfo::reference("kotlin/Unit"),
                "Nothing" => TypeInfo::reference("java/lang/Object"),
                _ => self.name_to_type_info(name, false),
            };
        }
        match name {
            "Unit" | "Void" => TypeInfo::void(),
            "Nothing" => TypeInfo::reference("java/lang/Object"),
            "Int" | "UInt" => TypeInfo::primitive(JvmType::Int, "I"),
            "Short" | "UShort" => TypeInfo::primitive(JvmType::Short, "S"),
            "Byte" | "UByte" => TypeInfo::primitive(JvmType::Byte, "B"),
            "Boolean" => TypeInfo::primitive(JvmType::Boolean, "Z"),
            "Char" => TypeInfo::primitive(JvmType::Char, "C"),
            "Long" | "ULong" => TypeInfo::primitive(JvmType::Long, "J"),
            "Double" => TypeInfo::primitive(JvmType::Double, "D"),
            "Float" => TypeInfo::primitive(JvmType::Float, "F"),
            "String" => TypeInfo::reference("java/lang/String"),
            "CharSequence" => TypeInfo::reference("java/lang/CharSequence"),
            "Comparable" => TypeInfo::reference("java/lang/Comparable"),
            "Runnable" => TypeInfo::reference("java/lang/Runnable"),
            "AutoCloseable" => TypeInfo::reference("java/lang/AutoCloseable"),
            "Closeable" => TypeInfo::reference("java/io/Closeable"),
            "Cloneable" => TypeInfo::reference("java/lang/Cloneable"),
            "Serializable" => TypeInfo::reference("java/io/Serializable"),
            "Appendable" => TypeInfo::reference("java/lang/Appendable"),
            "Comparator" => TypeInfo::reference("java/util/Comparator"),
            "Supplier" => TypeInfo::reference("java/util/function/Supplier"),
            "Consumer" => TypeInfo::reference("java/util/function/Consumer"),
            "Predicate" => TypeInfo::reference("java/util/function/Predicate"),
            "Function" | "Function0" | "Function1" | "Function2" => {
                TypeInfo::reference("java/util/function/Function")
            }
            "Enum" => TypeInfo::reference("java/lang/Enum"),
            "Number" => TypeInfo::reference("java/lang/Number"),
            "Any" | "Object" | "*" => TypeInfo::reference("java/lang/Object"),
            "StringBuilder" => TypeInfo::reference("java/lang/StringBuilder"),
            "Array" => TypeInfo::array_of(JvmType::Ref),
            "IntArray" | "UIntArray" => TypeInfo::array_of(JvmType::Int),
            "LongArray" | "ULongArray" => TypeInfo::array_of(JvmType::Long),
            "DoubleArray" => TypeInfo::array_of(JvmType::Double),
            "FloatArray" => TypeInfo::array_of(JvmType::Float),
            "BooleanArray" => TypeInfo::array_of(JvmType::Boolean),
            "ByteArray" | "UByteArray" => TypeInfo::array_of(JvmType::Byte),
            "ShortArray" | "UShortArray" => TypeInfo::array_of(JvmType::Short),
            "CharArray" => TypeInfo::array_of(JvmType::Char),
            "List" | "MutableList" | "Collection" | "MutableCollection" => {
                TypeInfo::reference("java/util/List")
            }
            "Iterable" | "MutableIterable" => TypeInfo::reference("java/lang/Iterable"),
            "Iterator" | "MutableIterator" => TypeInfo::reference("java/util/Iterator"),
            "ArrayList" => TypeInfo::reference("java/util/ArrayList"),
            "Set" | "MutableSet" => TypeInfo::reference("java/util/Set"),
            "HashSet" | "LinkedHashSet" => TypeInfo::reference("java/util/LinkedHashSet"),
            "Map" | "MutableMap" => TypeInfo::reference("java/util/Map"),
            "HashMap" | "LinkedHashMap" => TypeInfo::reference("java/util/LinkedHashMap"),
            "Entry" => TypeInfo::reference("java/util/Map$Entry"),
            "Throwable" => TypeInfo::reference("java/lang/Throwable"),
            "Exception" => TypeInfo::reference("java/lang/Exception"),
            "RuntimeException" => TypeInfo::reference("java/lang/RuntimeException"),
            "Error" => TypeInfo::reference("java/lang/Error"),
            "AssertionError" => TypeInfo::reference("java/lang/AssertionError"),
            "IllegalArgumentException" => TypeInfo::reference("java/lang/IllegalArgumentException"),
            "IllegalStateException" => TypeInfo::reference("java/lang/IllegalStateException"),
            "NullPointerException" => TypeInfo::reference("java/lang/NullPointerException"),
            "ClassCastException" => TypeInfo::reference("java/lang/ClassCastException"),
            "IndexOutOfBoundsException" => TypeInfo::reference("java/lang/IndexOutOfBoundsException"),
            "ArrayIndexOutOfBoundsException" => {
                TypeInfo::reference("java/lang/ArrayIndexOutOfBoundsException")
            }
            "UnsupportedOperationException" => {
                TypeInfo::reference("java/lang/UnsupportedOperationException")
            }
            "NoSuchElementException" => TypeInfo::reference("java/util/NoSuchElementException"),
            "ArithmeticException" => TypeInfo::reference("java/lang/ArithmeticException"),
            "NumberFormatException" => TypeInfo::reference("java/lang/NumberFormatException"),
            "Class" => TypeInfo::reference("java/lang/Class"),
            "KCallable" | "KFunction" | "KProperty" | "KProperty0" | "KProperty1"
            | "KMutableProperty0" | "KMutableProperty1" | "KParameter" =>
                TypeInfo::reference(&format!("kotlin/reflect/{name}")),
            "KClass" => TypeInfo::reference("kotlin/reflect/KClass"),
            "Continuation" => TypeInfo::reference(coroutines::CONTINUATION),
            "CoroutineContext" => TypeInfo::reference(coroutines::CONTEXT),
            "EmptyCoroutineContext" => TypeInfo::reference("kotlin/coroutines/EmptyCoroutineContext"),
            "Result" => TypeInfo::reference("java/lang/Object"),
            "CoroutineStackFrame" => TypeInfo::reference("kotlin/coroutines/jvm/internal/CoroutineStackFrame"),
            "KType" => TypeInfo::reference("kotlin/reflect/KType"),
            "KClassifier" => TypeInfo::reference("kotlin/reflect/KClassifier"),
            "KTypeProjection" => TypeInfo::reference("kotlin/reflect/KTypeProjection"),
            "KTypeParameter" => TypeInfo::reference("kotlin/reflect/KTypeParameter"),
            "KVariance" => TypeInfo::reference("kotlin/reflect/KVariance"),
            "IntRange" | "IntProgression" => self.progression_type(JvmType::Int),
            "LongRange" | "LongProgression" => self.progression_type(JvmType::Long),
            "CharRange" | "CharProgression" => self.progression_type(JvmType::Char),
            other => {
                if let Some(cm) = self.classes.get(other) {
                    TypeInfo::reference(&cm.internal_name)
                } else {
                    // Erase unknown/external/type-parameter names cleanly to java/lang/Object
                    // to prevent NoClassDefFoundError on unlinked Kotlin stdlib/generic types!
                    TypeInfo::reference("java/lang/Object")
                }
            }
        }
    }

    fn build_desc(params: &[TypeInfo], ret: &TypeInfo) -> String {
        let mut s = String::from("(");
        for p in params {
            // Method parameters can NEVER be Void ("V") on JVM!
            if p.jvm == JvmType::Void {
                s.push_str("Ljava/lang/Object;");
            } else {
                s.push_str(&p.desc);
            }
        }
        s.push(')');
        s.push_str(&ret.desc);
        s
    }

    fn has_mod(&self, mods: ModSlice, kind: TokenKind) -> bool {
        self.file.modifiers(mods).iter().any(|m| m.kind == kind)
    }

    fn register_class_skeleton(&mut self, did: DeclId, c: ClassDecl, parent_prefix: Option<&str>) {
        let short_name = self.file.str(c.name.name).to_string();
        let key_name = match parent_prefix {
            Some(p) => format!("{p}${short_name}"),
            None => short_name.clone(),
        };
        let internal_name = format!("{}{key_name}", self.pkg_prefix);
        let meta = ClassMeta {
            name: key_name.clone(),
            internal_name: internal_name.clone(),
            kind: c.kind,
            is_interface: c.kind == ClassKind::Interface,
            is_data: c.kind == ClassKind::DataClass,
            is_abstract: c.kind == ClassKind::Interface || self.has_mod(c.modifiers, TokenKind::Abstract),
            super_internal: if c.kind == ClassKind::EnumClass {
                "java/lang/Enum".to_string()
            } else {
                "java/lang/Object".to_string()
            },
            super_name: None,
            interfaces: Vec::new(),
            ctor_desc: "()V".to_string(),
            ctor_params: Vec::new(),
            ctor_defaults: Vec::new(),
            linked_ctor_defaults: None,
            ctor_vararg_idx: None,
            secondary_ctors: Vec::new(),
            fields: Vec::new(),
            methods: FastMap::default(),
            enum_entries: Vec::new(),
            companion_internal: None,
            companion_name: None,
            decl_id: Some(did),
        };
        self.classes_by_internal.insert(internal_name, key_name.clone());
        self.classes.insert(key_name.clone(), meta);
        // Also register short name alias if top-level doesn't conflict
        if parent_prefix.is_some() && !self.classes.contains_key(&short_name) {
            let m = self.classes.get(&key_name).unwrap().clone();
            self.classes.insert(short_name, m);
        }
        // Recurse into nested classes / companion objects
        for &mid in self.file.decl_ids(c.members) {
            if let Declaration::Class(nested) = *self.file.decl(mid) {
                self.register_class_skeleton(mid, nested, Some(&key_name));
            }
        }
    }

    fn populate_class_members(&mut self, did: DeclId, c: ClassDecl, parent_prefix: Option<&str>) {
        let short_name = self.file.str(c.name.name).to_string();
        let key_name = match parent_prefix {
            Some(p) => format!("{p}${short_name}"),
            None => short_name.clone(),
        };
        let internal_name = format!("{}{key_name}", self.pkg_prefix);

        self.push_type_params(c.type_params);

        let mut super_internal = if c.kind == ClassKind::EnumClass {
            "java/lang/Enum".to_string()
        } else {
            "java/lang/Object".to_string()
        };
        let mut super_name = None;
        let mut interfaces = Vec::new();
        for sup in self.file.supers(c.super_types) {
            let ti = self.type_ref_info(sup.type_ref);
            if let Some(ref sup_int) = ti.internal_class {
                if let Some(sm) = self.resolve_class_meta(sup_int) {
                    if sm.is_interface {
                        interfaces.push(sup_int.clone());
                    } else if !matches!(c.kind, ClassKind::Interface | ClassKind::EnumClass) {
                        super_internal = sup_int.clone();
                        super_name = Some(sm.name.clone());
                    }
                } else if matches!(
                    sup_int.as_str(),
                    "java/lang/Exception"
                        | "java/lang/RuntimeException"
                        | "java/lang/Throwable"
                        | "java/lang/Error"
                        | "java/lang/IllegalArgumentException"
                        | "java/lang/IllegalStateException"
                ) && !matches!(c.kind, ClassKind::Interface | ClassKind::EnumClass)
                {
                    super_internal = sup_int.clone();
                } else if matches!(
                    sup_int.as_str(),
                    "java/lang/Comparable" | "java/lang/Iterable" | "java/util/Iterator"
                        | coroutines::CONTINUATION | "kotlin/coroutines/jvm/internal/CoroutineStackFrame"
                ) {
                    interfaces.push(sup_int.clone());
                }
            }
        }

        let mut fields = Vec::new();
        let mut ctor_params = Vec::new();
        let mut ctor_param_types = Vec::new();
        let mut ctor_defaults = Vec::new();
        let mut ctor_vararg_idx = None;

        if c.kind == ClassKind::EnumClass {
            ctor_param_types.push(TypeInfo::reference("java/lang/String"));
            ctor_param_types.push(TypeInfo::primitive(JvmType::Int, "I"));
        }

        for (i, p) in self.file.params(c.primary_ctor_params).iter().enumerate() {
            let mut info = p
                .type_ref
                .map(|t| self.type_ref_info(t))
                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
            if p.is_vararg {
                ctor_vararg_idx = Some(i);
                info = TypeInfo::array_of(if info.is_primitive() { info.jvm } else { JvmType::Ref });
            }
            let fname = self.file.str(p.name.name).to_string();
            let fs = FieldSig {
                owner_internal: None,
                extension_receiver: None,
                name: fname,
                info: info.clone(),
                has_getter: false,
                has_setter: false,
            };
            fields.push(fs.clone());
            ctor_params.push(fs);
            ctor_param_types.push(info);
            ctor_defaults.push(p.default_value);
        }

        let mut companion_internal = None;
        let mut companion_name = None;
        for &mid in self.file.decl_ids(c.members) {
            match *self.file.decl(mid) {
                Declaration::Property(p) => {
                    let pname = self.file.str(p.name.name).to_string();
                    let info = p
                        .type_ref
                        .map(|t| self.type_ref_info(t))
                        .or_else(|| p.initializer.map(|e| self.guess_expr_type(e)))
                        .or_else(|| {
                            p.getter.and_then(|gb| match gb {
                                FunctionBody::Expr(e) => Some(self.guess_expr_type(e)),
                                _ => None,
                            })
                        })
                        .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                    if !fields.iter().any(|f| f.name == pname) {
                        fields.push(FieldSig {
                            owner_internal: None,
                            extension_receiver: None,
                            name: pname,
                            info,
                            has_getter: p.getter.is_some(),
                            has_setter: p.setter.is_some(),
                        });
                    }
                }
                Declaration::Class(nested) => {
                    if nested.kind == ClassKind::Object
                        && self.has_mod(nested.modifiers, TokenKind::Companion)
                    {
                        let nname = self.file.str(nested.name.name).to_string();
                        let ckey = format!("{key_name}${nname}");
                        companion_internal = Some(format!("{}{ckey}", self.pkg_prefix));
                        companion_name = Some(nname);
                    }
                }
                _ => {}
            }
        }

        let ctor_desc = Self::build_desc(&ctor_param_types, &TypeInfo::void());
        let mut secondary_ctors = Vec::new();
        for sc in self.file.secondary_ctors(c.secondary_ctors) {
            let mut s_types = Vec::new();
            let mut s_names = Vec::new();
            let mut s_defs = Vec::new();
            for p in self.file.params(sc.params) {
                let info = p
                    .type_ref
                    .map(|t| self.type_ref_info(t))
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                s_types.push(info);
                s_names.push(self.file.str(p.name.name).to_string());
                s_defs.push(p.default_value);
            }
            let sdesc = Self::build_desc(&s_types, &TypeInfo::void());
            secondary_ctors.push((sdesc, s_types, s_names, s_defs));
        }

        let mut methods: FastMap<String, Vec<MethodSig>> = FastMap::default();
        for &mid in self.file.decl_ids(c.members) {
            if let Declaration::Function(f) = *self.file.decl(mid) {
                self.push_type_params(f.type_params);
                let mname = self.file.str(f.name.name).to_string();
                let mut params = Vec::new();
                let mut param_names = Vec::new();
                let mut param_defaults = Vec::new();
                let mut vararg_idx = None;
                if let Some(recv) = f.receiver_type {
                    params.push(self.type_ref_info(recv));
                }
                for (i, p) in self.file.params(f.params).iter().enumerate() {
                    let mut ti = p
                        .type_ref
                        .map(|t| self.type_ref_info(t))
                        .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                    if p.is_vararg {
                        vararg_idx = Some(i);
                        ti = TypeInfo::array_of(if ti.is_primitive() { ti.jvm } else { JvmType::Ref });
                    }
                    params.push(ti);
                    param_names.push(self.file.str(p.name.name).to_string());
                    param_defaults.push(p.default_value);
                }
                let ret = f
                    .return_type
                    .map(|t| self.type_ref_info(t))
                    .or_else(|| match f.body {
                        Some(FunctionBody::Expr(e)) => Some(self.guess_expr_type(e)),
                        _ => None,
                    })
                    .unwrap_or_else(TypeInfo::void);
                let desc = Self::build_desc(&params, &ret);
                let sig = MethodSig {
                    name: mname.clone(),
                    desc,
                    params,
                    param_names,
                    param_defaults,
                    linked_defaults: None,
                    reflected_parameters: Vec::new(),
                    vararg_idx,
                    ret,
                    has_receiver: f.receiver_type.is_some(),
                    is_static: false,
                    is_abstract: f.body.is_none(),
                    owner_internal: Some(internal_name.clone()),
                };
                methods.entry(mname).or_default().push(sig);
                self.pop_type_params();
            }
        }

        // Data class synthetic component1..N and copy methods
        if c.kind == ClassKind::DataClass {
            for (idx, cp) in ctor_params.iter().enumerate() {
                let comp_name = format!("component{}", idx + 1);
                let desc = Self::build_desc(&[], &cp.info);
                methods.entry(comp_name.clone()).or_default().push(MethodSig {
                    name: comp_name,
                    desc,
                    params: Vec::new(),
                    param_names: Vec::new(),
                    param_defaults: Vec::new(),
                    linked_defaults: None,
                    reflected_parameters: Vec::new(),
                    vararg_idx: None,
                    ret: cp.info.clone(),
                    has_receiver: false,
                    is_static: false,
                    is_abstract: false,
                    owner_internal: Some(internal_name.clone()),
                });
            }
            let copy_params: Vec<TypeInfo> = ctor_params.iter().map(|f| f.info.clone()).collect();
            let copy_names: Vec<String> = ctor_params.iter().map(|f| f.name.clone()).collect();
            let copy_defs: Vec<Option<ExprId>> = vec![None; ctor_params.len()];
            let copy_ret = TypeInfo::reference(&internal_name);
            let copy_desc = Self::build_desc(&copy_params, &copy_ret);
            methods.entry("copy".to_string()).or_default().push(MethodSig {
                name: "copy".to_string(),
                desc: copy_desc,
                params: copy_params,
                param_names: copy_names,
                param_defaults: copy_defs,
                linked_defaults: None,
                reflected_parameters: Vec::new(),
                vararg_idx: None,
                ret: copy_ret,
                has_receiver: false,
                is_static: false,
                is_abstract: false,
                owner_internal: Some(internal_name.clone()),
            });
        }

        let enum_entries: Vec<String> = self
            .file
            .enum_entries(c.enum_entries)
            .iter()
            .map(|e| self.file.str(e.name.name).to_string())
            .collect();

        let is_abstract = c.kind == ClassKind::Interface
            || self.has_mod(c.modifiers, TokenKind::Abstract)
            || methods.values().any(|v| v.iter().any(|m| m.is_abstract));

        let updated = ClassMeta {
            name: key_name.clone(),
            internal_name: internal_name.clone(),
            kind: c.kind,
            is_interface: c.kind == ClassKind::Interface,
            is_data: c.kind == ClassKind::DataClass,
            is_abstract,
            super_internal,
            super_name,
            interfaces,
            ctor_desc,
            ctor_params,
            ctor_defaults,
            linked_ctor_defaults: None,
            ctor_vararg_idx,
            secondary_ctors,
            fields,
            methods,
            enum_entries,
            companion_internal,
            companion_name,
            decl_id: Some(did),
        };
        self.classes.insert(key_name.clone(), updated.clone());
        if parent_prefix.is_some() {
            if let Some(existing) = self.classes.get(&short_name) {
                if existing.internal_name == internal_name {
                    self.classes.insert(short_name, updated);
                }
            }
        }

        // Populate nested classes
        for &mid in self.file.decl_ids(c.members) {
            if let Declaration::Class(nested) = *self.file.decl(mid) {
                self.populate_class_members(mid, nested, Some(&key_name));
            }
        }
        self.pop_type_params();
    }

    fn extension_property(&self, name: &str, receiver: &TypeInfo) -> Option<&FieldSig> {
        let properties = self.extension_props.get(name)?;
        let mut compatible = None;
        for property in properties.iter().rev() {
            let expected = property.extension_receiver.as_ref()?;
            if expected.desc == receiver.desc {
                return Some(property);
            }
            if compatible.is_none() && (Some(expected.jvm) == receiver.nullable_prim
                || (expected.jvm == JvmType::Ref && receiver.jvm == JvmType::Ref))
            {
                compatible = Some(property);
            }
        }
        compatible
    }

    fn property_value_type(&self, property: &PropertyDecl, receiver: Option<&TypeInfo>) -> TypeInfo {
        property.type_ref.map(|typ| self.type_ref_info(typ))
            .or_else(|| property.initializer.map(|expr| self.guess_expr_type(expr)))
            .or_else(|| {
                let Some(FunctionBody::Expr(expr)) = property.getter else { return None };
                let mut locals = FastMap::default();
                if let Some(info) = receiver {
                    locals.insert("this".to_owned(), LocalVar { slot: 0, info: info.clone(), cell: false });
                }
                Some(self.guess_expr_type_with_ctx(expr, &[locals], None, 0))
            })
            .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"))
    }

    fn record_property(&mut self, id: DeclId, name: String, property: FieldSig) {
        if let Some(receiver) = property.extension_receiver.as_ref() {
            let list = self.extension_props.entry(name).or_default();
            if let Some(existing) = list.iter_mut().find(|candidate| {
                candidate.owner_internal == property.owner_internal
                    && candidate.extension_receiver.as_ref() == Some(receiver)
            }) {
                *existing = property.clone();
            } else {
                list.push(property.clone());
            }
        } else {
            self.top_props.insert(name, property.clone());
        }
        self.declared_props.insert(id, property);
    }

    fn emitted_declarations(&self) -> Vec<DeclId> {
        self.file.decl_ids(self.file.declarations).iter().copied()
            .filter(|&id| self.emit_expect || !is_expect_declaration(self.file, id))
            .collect()
    }

    fn collect_declarations(&mut self) {
        let decls = self.emitted_declarations();

        // Pass 0: typealiases & class skeletons (including nested classes & companion objects)
        for &did in &decls {
            match *self.file.decl(did) {
                Declaration::TypeAlias(ta) => {
                    let name = self.file.str(ta.name.name).to_string();
                    self.type_aliases.insert(name, ta.target);
                }
                Declaration::Class(c) => {
                    self.register_class_skeleton(did, c, None);
                }
                _ => {}
            }
        }

        // Pass 1: top-level properties (first pass with explicit types / simple literals)
        for &did in &decls {
            if let Declaration::Property(p) = *self.file.decl(did) {
                let pname = self.file.str(p.name.name).to_string();
                self.push_type_params(p.type_params);
                // Initialized companion extensions have a static backing field.
                let receiver = p.receiver_type
                    .filter(|_| p.initializer.is_none())
                    .map(|receiver| self.type_ref_info(receiver));
                let info = self.property_value_type(&p, receiver.as_ref());
                self.record_property(did, pname.clone(), FieldSig {
                    owner_internal: Some(self.main_internal.clone()),
                    extension_receiver: receiver,
                    name: pname,
                    info,
                    has_getter: p.getter.is_some(),
                    has_setter: p.setter.is_some(),
                });
                self.pop_type_params();
            }
        }

        // Pass 2: populate all class fields, superclasses, interfaces, and methods
        for &did in &decls {
            if let Declaration::Class(c) = *self.file.decl(did) {
                self.populate_class_members(did, c, None);
            }
        }

        // Pass 3: register top-level functions (2 passes so single-expr functions calling each other infer return types!)
        let linked_functions = self.top_fns.clone();
        for pass in 0..2 {
            if pass == 1 {
                self.top_fns.clone_from(&linked_functions);
            }
            for &did in &decls {
                if let Declaration::Function(f) = *self.file.decl(did) {
                    self.push_type_params(f.type_params);
                    let fname = self.file.str(f.name.name).to_string();
                    let mut params = Vec::new();
                    let mut param_names = Vec::new();
                    let mut param_defaults = Vec::new();
                    let mut vararg_idx = None;
                    if let Some(recv) = f.receiver_type {
                        params.push(self.type_ref_info(recv));
                    }
                    for (i, p) in self.file.params(f.params).iter().enumerate() {
                        let mut ti = p
                            .type_ref
                            .map(|t| self.type_ref_info(t))
                            .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                        if p.is_vararg {
                            vararg_idx = Some(i);
                            ti = TypeInfo::array_of(if ti.is_primitive() {
                                ti.jvm
                            } else {
                                JvmType::Ref
                            });
                        }
                        params.push(ti);
                        param_names.push(self.file.str(p.name.name).to_string());
                        param_defaults.push(p.default_value);
                    }
                    let mut param_locals: FastMap<String, LocalVar> = FastMap::default();
                    let recv_off = usize::from(f.receiver_type.is_some());
                    if f.receiver_type.is_some() {
                        if let Some(rp) = params.first() {
                            param_locals.insert("this".to_string(), LocalVar { slot: 0, info: rp.clone(), cell: false });
                        }
                    }
                    for (pi, pn) in param_names.iter().enumerate() {
                        if let Some(pt) = params.get(pi + recv_off) {
                            param_locals.insert(pn.clone(), LocalVar { slot: 0, info: pt.clone(), cell: false });
                        }
                    }
                    let ret = f
                        .return_type
                        .map(|t| self.type_ref_info(t))
                        .or_else(|| match f.body {
                            Some(FunctionBody::Expr(e)) => {
                                Some(self.guess_expr_type_with_ctx(e, &[param_locals], None, 0))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(TypeInfo::void);
                    let desc = Self::build_desc(&params, &ret);
                    let sig = MethodSig {
                        name: fname.clone(),
                        desc,
                        params,
                        param_names,
                        param_defaults,
                        linked_defaults: None,
                        reflected_parameters: if f.is_inline {
                            self.file.type_params(f.type_params).iter().map(|param| {
                                param.is_reified.then(|| self.file.str(param.name.name).to_owned())
                            }).collect()
                        } else {
                            Vec::new()
                        },
                        vararg_idx,
                        ret,
                        has_receiver: f.receiver_type.is_some(),
                        is_static: true,
                        is_abstract: false,
                        owner_internal: Some(self.main_internal.clone()),
                    };
                    self.top_fns.entry(fname).or_default().push(sig);
                    self.pop_type_params();
                }
            }
            // Also refresh top-level property types after pass 0 knows function return types!
            if pass == 0 {
                for &did in &decls {
                    if let Declaration::Property(p) = *self.file.decl(did) {
                        if p.type_ref.is_none() {
                            if let Some(mut property) = self.declared_props.get(&did).cloned() {
                                self.push_type_params(p.type_params);
                                property.info = self.property_value_type(&p, property.extension_receiver.as_ref());
                                self.pop_type_params();
                                self.record_property(did, property.name.clone(), property);
                            }
                        }
                    }
                }
            }
        }
    }

    fn guess_expr_type(&self, eid: ExprId) -> TypeInfo {
        self.guess_expr_type_with_ctx(eid, &[], None, 0)
    }

    fn guess_expr_type_with_ctx(
        &self,
        eid: ExprId,
        locals: &[FastMap<String, LocalVar>],
        this_internal: Option<&str>,
        depth: usize,
    ) -> TypeInfo {
        if depth > 12 {
            return TypeInfo::reference("java/lang/Object");
        }
        match *self.file.expr(eid) {
            Expr::IntLit { raw, value, .. } => {
                let rs = self.file.str(raw);
                if rs.ends_with('L') || rs.ends_with('l') || value > i32::MAX as i64 || value < i32::MIN as i64 {
                    TypeInfo::primitive(JvmType::Long, "J")
                } else {
                    TypeInfo::primitive(JvmType::Int, "I")
                }
            }
            Expr::FloatLit { raw, .. } => {
                let rs = self.file.str(raw);
                if rs.ends_with('f') || rs.ends_with('F') {
                    TypeInfo::primitive(JvmType::Float, "F")
                } else {
                    TypeInfo::primitive(JvmType::Double, "D")
                }
            }
            Expr::BoolLit { .. } => TypeInfo::primitive(JvmType::Boolean, "Z"),
            Expr::CharLit { .. } => TypeInfo::primitive(JvmType::Char, "C"),
            Expr::StringLit { .. } | Expr::StringTemplate { .. } => {
                TypeInfo::reference("java/lang/String")
            }
            Expr::NullLit { .. } => TypeInfo::reference("java/lang/Object"),
            Expr::Return { .. } | Expr::Throw { .. } | Expr::Break { .. } | Expr::Continue { .. } => {
                TypeInfo::never()
            }
            Expr::This { .. } => {
                for scope in locals.iter().rev() {
                    if let Some(lv) = scope.get("this") {
                        return lv.info.clone();
                    }
                }
                if let Some(ti) = this_internal {
                    return TypeInfo::reference(ti);
                }
                TypeInfo::reference("java/lang/Object")
            }
            Expr::Ident(id) => {
                let name = self.file.str(id.name);
                for scope in locals.iter().rev() {
                    if let Some(lv) = scope.get(name) {
                        return lv.info.clone();
                    }
                }
                if let Some(ti) = this_internal {
                    if let Some((_, fs)) = self.find_class_field(ti, name) {
                        return fs.info;
                    }
                }
                if let Some(tp) = self.top_props.get(name) {
                    return tp.info.clone();
                }
                if let Some(cm) = self.classes.get(name) {
                    return TypeInfo::reference(&cm.internal_name);
                }
                TypeInfo::reference("java/lang/Object")
            }
            Expr::If {
                then_branch,
                else_branch,
                ..
            } => {
                let tt = self.guess_expr_type_with_ctx(then_branch, locals, this_internal, depth + 1);
                let Some(eb) = else_branch else {
                    return TypeInfo::void();
                };
                let et = self.guess_expr_type_with_ctx(eb, locals, this_internal, depth + 1);
                Self::unify_types(&tt, &et)
            }
            Expr::When { entries, .. } => {
                let mut acc: Option<TypeInfo> = None;
                for ent in self.file.when_entries(entries) {
                    let bt = self.guess_expr_type_with_ctx(ent.body, locals, this_internal, depth + 1);
                    if bt.is_never {
                        continue;
                    }
                    acc = Some(match acc {
                        None => bt,
                        Some(prev) => Self::unify_types(&prev, &bt),
                    });
                }
                acc.unwrap_or_else(TypeInfo::void)
            }
            Expr::TryCatch { try_block, .. } => {
                let stmts = self.file.stmts(self.file.block(try_block).statements);
                if let Some(Statement::Expr(last_e)) = stmts.last() {
                    self.guess_expr_type_with_ctx(*last_e, locals, this_internal, depth + 1)
                } else {
                    TypeInfo::void()
                }
            }
            Expr::Block(bid) => {
                let stmts = self.file.stmts(self.file.block(bid).statements);
                if let Some(Statement::Expr(last_e)) = stmts.last() {
                    self.guess_expr_type_with_ctx(*last_e, locals, this_internal, depth + 1)
                } else {
                    TypeInfo::void()
                }
            }
            Expr::Labeled { expr: inner, .. } | Expr::Parenthesized { inner, .. } => {
                self.guess_expr_type_with_ctx(inner, locals, this_internal, depth + 1)
            }
            Expr::Call { callee, args, .. } => match *self.file.expr(callee) {
                Expr::Ident(id) => match self.file.str(id.name) {
                    "IntArray" | "intArrayOf" => TypeInfo::array_of(JvmType::Int),
                    "LongArray" | "longArrayOf" => TypeInfo::array_of(JvmType::Long),
                    "DoubleArray" | "doubleArrayOf" => TypeInfo::array_of(JvmType::Double),
                    "FloatArray" | "floatArrayOf" => TypeInfo::array_of(JvmType::Float),
                    "BooleanArray" | "booleanArrayOf" => TypeInfo::array_of(JvmType::Boolean),
                    "ByteArray" | "byteArrayOf" => TypeInfo::array_of(JvmType::Byte),
                    "ShortArray" | "shortArrayOf" => TypeInfo::array_of(JvmType::Short),
                    "CharArray" | "charArrayOf" => TypeInfo::array_of(JvmType::Char),
                    "Array" | "arrayOf" | "emptyArray" | "arrayOfNulls" => {
                        TypeInfo::array_of(JvmType::Ref)
                    }
                    "listOf" | "mutableListOf" | "emptyList" | "arrayListOf" | "ArrayList" | "buildList" => {
                        TypeInfo::reference("java/util/List")
                    }
                    "mapOf" | "mutableMapOf" | "emptyMap" | "hashMapOf" | "linkedMapOf" | "HashMap" => {
                        TypeInfo::reference("java/util/Map")
                    }
                    "setOf" | "mutableSetOf" | "emptySet" | "hashSetOf" | "linkedSetOf" | "HashSet" => {
                        TypeInfo::reference("java/util/Set")
                    }
                    "StringBuilder" => TypeInfo::reference("java/lang/StringBuilder"),
                    "Continuation" if !self.top_fns.contains_key("Continuation") =>
                        TypeInfo::reference(coroutines::CONTINUATION),
                    "typeOf" if !self.top_fns.contains_key("typeOf") => TypeInfo::reference("kotlin/reflect/KType"),
                    "buildString" => TypeInfo::reference("java/lang/String"),
                    "println" | "print" | "repeat" | "assertEquals" | "assertNotEquals"
                    | "assertTrue" | "assertFalse" | "assertNull" | "assertNotNull"
                    | "require" | "check" | "assert" => TypeInfo::void(),
                    "error" | "TODO" | "fail" => TypeInfo::never(),
                    name => {
                        if let Some(cls) = self.class_for_name(name) {
                            TypeInfo::reference(&cls.internal_name)
                        } else if let Some(ti) = this_internal {
                            if let Some((_, _, msig)) = self.find_selected_method(ti, name, |methods| {
                            Self::pick_typed_overload(methods, self.file.args(args), args.len(), false,
                                |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1))
                        }) {
                                msig.ret
                            } else if let Some(list) = self.top_fns.get(name) {
                                Self::pick_typed_overload(list, self.file.args(args), args.len(), false,
                                    |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1))
                                    .map(|s| s.ret.clone())
                                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"))
                            } else {
                                TypeInfo::reference("java/lang/Object")
                            }
                        } else if let Some(list) = self.top_fns.get(name) {
                            Self::pick_typed_overload(list, self.file.args(args), args.len(), false,
                                    |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1))
                                .map(|s| s.ret.clone())
                                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"))
                        } else {
                            TypeInfo::reference("java/lang/Object")
                        }
                    }
                },
                Expr::MemberAccess {
                    receiver, member, ..
                } => {
                    let mname = self.file.str(member.name);
                    if mname == "forName" && matches!(*self.file.expr(receiver), Expr::Ident(id)
                        if self.file.str(id.name) == "Class") && !self.classes.contains_key("Class")
                    {
                        return TypeInfo::reference("java/lang/Class");
                    }
                    if let Some((_, methods)) = self.java_static_member(receiver, mname, locals, &self.java_static_methods) {
                        if let Some(signature) = Self::pick_typed_overload(methods, self.file.args(args), args.len(), false,
                            |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1)) {
                            return signature.ret.clone();
                        }
                    }
                    if let Some(qualified) = self.namespace_member(receiver, mname, locals) {
                        if let Some(overloads) = self.qualified_functions.get(&qualified) {
                            if let Some(signature) = Self::pick_typed_overload(overloads, self.file.args(args), args.len(), false,
                                |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1)) {
                                return signature.ret.clone();
                            }
                        }
                        if let Some(class) = self.qualified_class(&qualified) {
                            return TypeInfo::reference(&class.internal_name);
                        }
                    }
                    let recv_t = self.guess_expr_type_with_ctx(receiver, locals, this_internal, depth + 1);
                    if let Some(ref cls_int) = recv_t.internal_class {
                        if let Some((_, _, msig)) = self.find_selected_method(cls_int, mname, |methods| {
                            Self::pick_typed_overload(methods, self.file.args(args), args.len(), false,
                                |expr| self.guess_expr_type_with_ctx(expr, locals, this_internal, depth + 1))
                        }) {
                            return msig.ret;
                        }
                    }
                    if matches!(mname, "first" | "single") && args.is_empty()
                        && matches!(recv_t.internal_class.as_deref(), Some("java/util/Collection" | "java/util/List"))
                        && let Some(element) = reflection::reflected_element(self.file, receiver)
                    {
                        return element;
                    }
                    match mname {
                        "createCoroutine" => TypeInfo::reference(coroutines::CONTINUATION),
                        "startCoroutine" | "resume" | "resumeWithException" | "resumeWith" => TypeInfo::void(),
                        "exceptionOrNull" => TypeInfo::reference("java/lang/Throwable"),
                        "toIntOrNull" => self.name_to_type_info("Int", true),
                        "toLongOrNull" => self.name_to_type_info("Long", true),
                        "toInt" | "length" | "size" | "floorDiv" | "indexOf" | "lastIndexOf"
                        | "hashCode" | "compareTo" | "ordinal" | "count" => {
                            TypeInfo::primitive(JvmType::Int, "I")
                        }
                        "toByte" => TypeInfo::primitive(JvmType::Byte, "B"),
                        "toShort" => TypeInfo::primitive(JvmType::Short, "S"),
                        "toChar" => TypeInfo::primitive(JvmType::Char, "C"),
                        "toLong" | "nanoTime" | "currentTimeMillis" | "toUInt" => {
                            TypeInfo::primitive(JvmType::Long, "J")
                        }
                        "toFloat" => TypeInfo::primitive(JvmType::Float, "F"),
                        "toDouble" => TypeInfo::primitive(JvmType::Double, "D"),
                        "toBoolean" | "isEmpty" | "isNotEmpty" | "isBlank" | "isNotBlank"
                        | "startsWith" | "endsWith" | "contains" | "equals" | "isNaN"
                        | "isInfinite" | "isFinite" | "any" | "all" | "none" => {
                            TypeInfo::primitive(JvmType::Boolean, "Z")
                        }
                        "toString" | "format" | "trim" | "trimIndent" | "trimMargin"
                        | "uppercase" | "lowercase" | "toUpperCase" | "toLowerCase"
                        | "substring" | "replace" | "getenv" | "joinToString"
                        | "contentToString" | "name" => TypeInfo::reference("java/lang/String"),
                        "append" | "appendLine" if recv_t.desc == "Ljava/lang/StringBuilder;" => {
                            TypeInfo::reference("java/lang/StringBuilder")
                        }
                        "map" | "filter" | "toList" | "toMutableList" | "split" | "sortedBy" | "sortedByDescending" => {
                            TypeInfo::reference("java/util/List")
                        }
                        "downTo" | "until" if args.len() == 1 => {
                            let bound = self.guess_expr_type_with_ctx(
                                self.file.args(args)[0].value, locals, this_internal, depth + 1);
                            self.progression_type(Self::progression_kind(recv_t.jvm, bound.jvm))
                        }
                        "reversed" | "step" if Self::progression_element(&recv_t).is_some() => recv_t,
                        "fold" if !args.is_empty() => {
                            self.guess_expr_type_with_ctx(self.file.args(args)[0].value, locals, this_internal, depth + 1)
                        }
                        other => {
                            if let Some(list) = self.top_fns.get(other) {
                                if let Some(tf) = Self::pick_overload(list, args.len(), true) {
                                    if tf.has_receiver {
                                        return tf.ret.clone();
                                    }
                                }
                            }
                            TypeInfo::reference("java/lang/Object")
                        }
                    }
                }
                _ => TypeInfo::reference("java/lang/Object"),
            },
            Expr::MemberAccess {
                receiver, member, ..
            } => {
                let mname = self.file.str(member.name);
                if let Some((_, field)) = self.java_static_member(receiver, mname, locals, &self.java_static_fields) {
                    return field.info.clone();
                }
                if let Some(qualified) = self.namespace_member(receiver, mname, locals) {
                    if let Some(property) = self.qualified_properties.get(&qualified) {
                        return property.info.clone();
                    }
                }
                let reflected_receiver = self.guess_expr_type_with_ctx(receiver, locals, this_internal, depth + 1);
                if let Some(property) = reflection::property(&reflected_receiver, mname) {
                    return property.result_type();
                }
                if mname == "context" && self.is_continuation(&reflected_receiver) {
                    return TypeInfo::reference(coroutines::CONTEXT);
                }
                if mname == "javaClass" {
                    return TypeInfo::reference("java/lang/Class");
                }
                match mname {
                    "length" | "size" | "lastIndex" | "code" | "ordinal" => {
                        TypeInfo::primitive(JvmType::Int, "I")
                    }
                    "indices" => self.progression_type(JvmType::Int),
                    "name" => TypeInfo::reference("java/lang/String"),
                    _ => {
                        if let Expr::Ident(rid) = *self.file.expr(receiver) {
                            let rname = self.file.str(rid.name);
                            if let Some(cm) = self.classes.get(rname) {
                                if cm.kind == ClassKind::EnumClass {
                                    return TypeInfo::reference(&cm.internal_name);
                                }
                            }
                            match (rname, mname) {
                                ("Int" | "UInt", "MAX_VALUE" | "MIN_VALUE") => {
                                    return TypeInfo::primitive(JvmType::Int, "I");
                                }
                                ("Byte" | "UByte", "MAX_VALUE" | "MIN_VALUE") => {
                                    return TypeInfo::primitive(JvmType::Byte, "B");
                                }
                                ("Short" | "UShort", "MAX_VALUE" | "MIN_VALUE") => {
                                    return TypeInfo::primitive(JvmType::Short, "S");
                                }
                                ("Long" | "ULong", "MAX_VALUE" | "MIN_VALUE") => {
                                    return TypeInfo::primitive(JvmType::Long, "J");
                                }
                                ("Char", "MAX_VALUE" | "MIN_VALUE") => {
                                    return TypeInfo::primitive(JvmType::Char, "C");
                                }
                                ("Double", "MAX_VALUE" | "MIN_VALUE" | "NaN" | "POSITIVE_INFINITY" | "NEGATIVE_INFINITY") => {
                                    return TypeInfo::primitive(JvmType::Double, "D");
                                }
                                ("Float", "MAX_VALUE" | "MIN_VALUE" | "NaN" | "POSITIVE_INFINITY" | "NEGATIVE_INFINITY") => {
                                    return TypeInfo::primitive(JvmType::Float, "F");
                                }
                                _ => {}
                            }
                        }
                        let rt = reflected_receiver;
                        if let Some(ref cls_int) = rt.internal_class {
                            if let Some((_, fs)) = self.find_class_field(cls_int, mname) {
                                return fs.info;
                            }
                        }
                        if let Some(property) = self.extension_property(mname, &rt) {
                            return property.info.clone();
                        }
                        TypeInfo::reference("java/lang/Object")
                    }
                }
            }
            Expr::IndexAccess { receiver, .. } => {
                let rt = self.guess_expr_type_with_ctx(receiver, locals, this_internal, depth + 1);
                if let Some(elem) = rt.array_elem {
                    MethodGen::elem_type_info(elem)
                } else if rt.desc == "Ljava/lang/String;" {
                    TypeInfo::primitive(JvmType::Char, "C")
                } else {
                    TypeInfo::reference("java/lang/Object")
                }
            }
            Expr::Binary {
                left, op, right, ..
            } => match op {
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
                | BinaryOp::NotIn => TypeInfo::primitive(JvmType::Boolean, "Z"),
                BinaryOp::RangeTo | BinaryOp::RangeUntil => {
                    let lt = self.guess_expr_type_with_ctx(left, locals, this_internal, depth + 1);
                    let rt = self.guess_expr_type_with_ctx(right, locals, this_internal, depth + 1);
                    self.range_value_type(&lt, &rt)
                }
                BinaryOp::Elvis => {
                    let lt = self.guess_expr_type_with_ctx(left, locals, this_internal, depth + 1);
                    let rt = self.guess_expr_type_with_ctx(right, locals, this_internal, depth + 1);
                    if rt.is_never {
                        lt
                    } else {
                        Self::unify_types(&lt, &rt)
                    }
                }
                _ => {
                    let lt = self.guess_expr_type_with_ctx(left, locals, this_internal, depth + 1);
                    let rt = self.guess_expr_type_with_ctx(right, locals, this_internal, depth + 1);
                    if op == BinaryOp::Add
                        && (lt.desc == "Ljava/lang/String;"
                            || (lt.desc == "Ljava/lang/Object;" && rt.desc == "Ljava/lang/String;"))
                    {
                        TypeInfo::reference("java/lang/String")
                    } else if lt.jvm == JvmType::Double || rt.jvm == JvmType::Double {
                        TypeInfo::primitive(JvmType::Double, "D")
                    } else if lt.jvm == JvmType::Float || rt.jvm == JvmType::Float {
                        TypeInfo::primitive(JvmType::Float, "F")
                    } else if lt.jvm == JvmType::Long || rt.jvm == JvmType::Long {
                        TypeInfo::primitive(JvmType::Long, "J")
                    } else if lt.jvm == JvmType::Char && matches!(op, BinaryOp::Add | BinaryOp::Sub) && rt.jvm != JvmType::Char {
                        TypeInfo::primitive(JvmType::Char, "C")
                    } else if lt.jvm == JvmType::Ref {
                        if let Some(ref ci) = lt.internal_class {
                            if let Some((_, _, msig)) = self.find_class_method(ci, op.name(), 1) {
                                return msig.ret;
                            }
                        }
                        if op == BinaryOp::Add && lt.desc == "Ljava/lang/Object;" && rt.desc == "Ljava/lang/Object;" {
                            TypeInfo::reference("java/lang/Object")
                        } else {
                            TypeInfo::primitive(JvmType::Int, "I")
                        }
                    } else {
                        TypeInfo::primitive(JvmType::Int, "I")
                    }
                }
            },
            Expr::IsCheck { .. } => TypeInfo::primitive(JvmType::Boolean, "Z"),
            Expr::AsCast {
                type_ref, is_safe, ..
            } => {
                let t = self.type_ref_info(type_ref);
                if is_safe && t.is_primitive() {
                    let b = MethodGen::boxed_internal_name(&t);
                    TypeInfo {
                        jvm: JvmType::Ref,
                        desc: format!("L{b};"),
                        internal_class: Some(b),
                        array_elem: None,
                        nullable_prim: Some(t.jvm),
                        is_never: false,
                    }
                } else {
                    t
                }
            }
            Expr::Unary { op, operand, .. } => {
                if op == UnaryOp::Not {
                    TypeInfo::primitive(JvmType::Boolean, "Z")
                } else {
                    self.guess_expr_type_with_ctx(operand, locals, this_internal, depth + 1)
                }
            }
            Expr::CallableRef { is_class_ref: true, .. } => TypeInfo::reference("kotlin/reflect/KClass"),
            Expr::Lambda { .. } | Expr::AnonymousFun { .. } | Expr::CallableRef { .. } => {
                TypeInfo::reference("java/util/function/Function")
            }
            _ => TypeInfo::reference("java/lang/Object"),
        }
    }

    fn collect_all_super_interfaces(&self, start_ifaces: &[String], start_super: Option<&str>) -> Vec<String> {
        let mut out = Vec::new();
        let mut visited: FastMap<String, ()> = FastMap::default();
        let mut stack: Vec<String> = start_ifaces.to_vec();
        // Also walk superclasses to pick up interfaces implemented via abstract superclasses!
        let mut cur_sup = start_super.map(str::to_string);
        let mut sup_hops = 0usize;
        while let Some(s) = cur_sup {
            if s == "java/lang/Object" || sup_hops > 16 {
                break;
            }
            sup_hops += 1;
            if let Some(sm) = self.resolve_class_meta(&s) {
                for i in &sm.interfaces {
                    stack.push(i.clone());
                }
                cur_sup = Some(sm.super_internal.clone());
            } else {
                break;
            }
        }
        while let Some(cur) = stack.pop() {
            if visited.contains_key(&cur) {
                continue;
            }
            visited.insert(cur.clone(), ());
            out.push(cur.clone());
            if let Some(im) = self.resolve_class_meta(&cur) {
                for parent_if in &im.interfaces {
                    stack.push(parent_if.clone());
                }
            }
        }
        out
    }

    fn find_sam_method(&self, iface_internal: &str) -> Option<MethodSig> {
        let im = self.resolve_class_meta(iface_internal)?;
        if !im.is_interface {
            return None;
        }
        let mut found: Option<MethodSig> = None;
        for sigs in im.methods.values() {
            for s in sigs {
                if s.is_abstract {
                    if found.is_some() {
                        return None; // Not a single-abstract-method interface
                    }
                    found = Some(s.clone());
                }
            }
        }
        found
    }

    fn is_throwable_class(&self, cls: &str) -> bool {
        if matches!(
            cls,
            "java/lang/Throwable"
                | "java/lang/Exception"
                | "java/lang/RuntimeException"
                | "java/lang/Error"
                | "java/lang/AssertionError"
                | "java/lang/IllegalArgumentException"
                | "java/lang/IllegalStateException"
                | "java/lang/NullPointerException"
                | "java/lang/ClassCastException"
                | "java/lang/IndexOutOfBoundsException"
                | "java/lang/ArrayIndexOutOfBoundsException"
                | "java/lang/UnsupportedOperationException"
                | "java/util/NoSuchElementException"
                | "java/lang/ArithmeticException"
                | "java/lang/NumberFormatException"
                | "java/lang/StackOverflowError"
                | "java/lang/OutOfMemoryError"
        ) {
            return true;
        }
        let mut cur = cls.to_string();
        for _ in 0..16 {
            if let Some(cm) = self.resolve_class_meta(&cur) {
                cur = cm.super_internal.clone();
                if matches!(
                    cur.as_str(),
                    "java/lang/Throwable"
                        | "java/lang/Exception"
                        | "java/lang/RuntimeException"
                        | "java/lang/Error"
                        | "java/lang/AssertionError"
                        | "java/lang/IllegalArgumentException"
                        | "java/lang/IllegalStateException"
                        | "java/lang/NullPointerException"
                ) {
                    return true;
                }
                if cur == "java/lang/Object" {
                    return false;
                }
            } else {
                return false;
            }
        }
        false
    }

    fn unify_types(a: &TypeInfo, b: &TypeInfo) -> TypeInfo {
        if a.is_never {
            return b.clone();
        }
        if b.is_never {
            return a.clone();
        }
        if a.jvm == JvmType::Void || b.jvm == JvmType::Void {
            return TypeInfo::void();
        }
        if a.jvm == b.jvm {
            if a.jvm == JvmType::Ref {
                if a.desc == b.desc {
                    return a.clone();
                }
                return TypeInfo::reference("java/lang/Object");
            }
            return a.clone();
        }
        if a.is_primitive() && b.is_primitive() {
            if a.jvm == JvmType::Double || b.jvm == JvmType::Double {
                return TypeInfo::primitive(JvmType::Double, "D");
            }
            if a.jvm == JvmType::Float || b.jvm == JvmType::Float {
                return TypeInfo::primitive(JvmType::Float, "F");
            }
            if a.jvm == JvmType::Long || b.jvm == JvmType::Long {
                return TypeInfo::primitive(JvmType::Long, "J");
            }
            return TypeInfo::primitive(JvmType::Int, "I");
        }
        TypeInfo::reference("java/lang/Object")
    }

    fn compile_user_classes(&mut self) -> Result<(), CodegenError> {
        let decl_ids = self.emitted_declarations();
        for did in decl_ids {
            if let Declaration::Class(c) = *self.file.decl(did) {
                self.compile_class_recursive(did, c, None)?;
            }
        }
        Ok(())
    }

    fn inner_class_access(&self, class: &ClassDecl) -> u16 {
        let access = if self.has_mod(class.modifiers, TokenKind::Private) {
            ACC_PRIVATE
        } else if self.has_mod(class.modifiers, TokenKind::Protected) {
            ACC_PROTECTED
        } else {
            ACC_PUBLIC
        };
        let kind = match class.kind {
            ClassKind::Interface => ACC_INTERFACE | ACC_ABSTRACT,
            ClassKind::AnnotationClass => ACC_INTERFACE | ACC_ABSTRACT | 0x2000,
            ClassKind::EnumClass => ACC_FINAL | 0x4000,
            _ if self.has_mod(class.modifiers, TokenKind::Abstract) => ACC_ABSTRACT,
            _ if self.has_mod(class.modifiers, TokenKind::Open) => 0,
            _ => ACC_FINAL,
        };
        let static_flag = if self.has_mod(class.modifiers, TokenKind::Inner) { 0 } else { ACC_STATIC };
        access | kind | static_flag
    }

    fn compile_class_recursive(
        &mut self,
        did: DeclId,
        c: ClassDecl,
        parent_prefix: Option<&str>,
    ) -> Result<(), CodegenError> {
        let _ = did;
        let short_name = self.file.str(c.name.name).to_string();
        let key_name = match parent_prefix {
            Some(p) => format!("{p}${short_name}"),
            None => short_name.clone(),
        };
        let Some(meta) = self.classes.get(&key_name).cloned() else {
            return Ok(());
        };
        if self.emitted_classes.contains_key(&meta.internal_name) {
            return Ok(());
        }
        self.emitted_classes.insert(meta.internal_name.clone(), ());
        self.push_type_params(c.type_params);

        let flags = if meta.is_interface {
            ACC_PUBLIC | ACC_INTERFACE | ACC_ABSTRACT
        } else if meta.is_abstract {
            ACC_PUBLIC | ACC_SUPER | ACC_ABSTRACT
        } else {
            ACC_PUBLIC | ACC_SUPER
        };
        let mut cf = ClassFileBuilder::new(&meta.internal_name, &meta.super_internal, flags);
        for iface in &meta.interfaces {
            cf.add_interface(iface);
        }

        self.emit_class_signature(&mut cf, &c, &meta);
        if let Some(outer) = parent_prefix.and_then(|parent| self.classes.get(parent)) {
            cf.add_inner_class(&meta.internal_name, &outer.internal_name, &short_name, self.inner_class_access(&c));
        }
        for &member in self.file.decl_ids(c.members) {
            if let Declaration::Class(child) = self.file.decl(member) {
                let name = self.file.str(child.name.name);
                let key = format!("{key_name}${name}");
                if let Some(nested) = self.classes.get(&key) {
                    cf.add_inner_class(&nested.internal_name, &meta.internal_name, name, self.inner_class_access(child));
                }
            }
        }

        // Static field for `companion object` on outer class
        if let (Some(comp_int), Some(comp_name)) = (&meta.companion_internal, &meta.companion_name)
        {
            cf.add_field(
                ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
                comp_name,
                &format!("L{comp_int};"),
            );
            let mut cl = CodeBuilder::new();
            let c_idx = cf.cp.add_class(comp_int);
            let c_init = cf.cp.add_methodref(comp_int, "<init>", "()V");
            cl.emit_op_u16(op::NEW, c_idx);
            cl.emit_u8(op::DUP);
            cl.emit_op_u16(op::INVOKESPECIAL, c_init);
            let fref = cf
                .cp
                .add_fieldref(&meta.internal_name, comp_name, &format!("L{comp_int};"));
            cl.emit_op_u16(op::PUTSTATIC, fref);
            cl.emit_u8(op::RETURN);
            cf.add_method(ACC_STATIC, "<clinit>", "()V", Some(cl.finish(8, 2)));
        }

        if !meta.is_interface {
            // Emit instance fields
            for f in &meta.fields {
                cf.add_field(ACC_PUBLIC, &f.name, &f.info.desc);
            }

            // Emit `object` singleton `public static final INSTANCE` + `<clinit>`
            if meta.kind == ClassKind::Object {
                cf.add_field(
                    ACC_PUBLIC | ACC_STATIC | ACC_FINAL,
                    "INSTANCE",
                    &format!("L{};", meta.internal_name),
                );
                let mut cl = CodeBuilder::new();
                let c_idx = cf.cp.add_class(&meta.internal_name);
                let c_init = cf.cp.add_methodref(&meta.internal_name, "<init>", &meta.ctor_desc);
                cl.emit_op_u16(op::NEW, c_idx);
                cl.emit_u8(op::DUP);
                cl.emit_op_u16(op::INVOKESPECIAL, c_init);
                let fref = cf.cp.add_fieldref(
                    &meta.internal_name,
                    "INSTANCE",
                    &format!("L{};", meta.internal_name),
                );
                cl.emit_op_u16(op::PUTSTATIC, fref);
                cl.emit_u8(op::RETURN);
                cf.add_method(ACC_STATIC, "<clinit>", "()V", Some(cl.finish(8, 2)));
            }

            // Emit `enum class` constants + `$VALUES` + `values()` + `valueOf(String)` + `<clinit>`
            if meta.kind == ClassKind::EnumClass {
                let entries = self.file.enum_entries(c.enum_entries).to_vec();
                let self_desc = format!("L{};", meta.internal_name);
                let arr_desc = format!("[{self_desc}");
                for ent in &entries {
                    let ename = self.file.str(ent.name.name);
                    cf.add_field(ACC_PUBLIC | ACC_STATIC | ACC_FINAL, ename, &self_desc);
                }
                cf.add_field(ACC_PRIVATE | ACC_STATIC | ACC_FINAL, "$VALUES", &arr_desc);

                let mut cl = CodeBuilder::new();
                let mut cl_locals = vec![FastMap::default()];
                let mut cl_next = 0u16;
                let mut cl_max = 2u16;
                let mut cl_loops = Vec::new();
                let mut cl_fin = Vec::new();
                for (ord, ent) in entries.iter().enumerate() {
                    let ename = self.file.str(ent.name.name).to_string();
                    let c_idx = cf.cp.add_class(&meta.internal_name);
                    cl.emit_op_u16(op::NEW, c_idx);
                    cl.emit_u8(op::DUP);
                    cl.emit_push_string(&mut cf.cp, &ename);
                    cl.emit_push_int(&mut cf.cp, ord as i64);
                    // Emit enum entry constructor arguments if any
                    let eargs = self.file.args(ent.args).to_vec();
                    let void_ret = TypeInfo::void();
                    {
                        let mut mg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut cl,
                            locals: &mut cl_locals,
                            next_slot: &mut cl_next,
                            max_locals: &mut cl_max,
                            loop_stack: &mut cl_loops,
                            finally_stack: &mut cl_fin,
                            local_fns: FastMap::default(),
                            this_internal: None,
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        for (ai, arg) in eargs.iter().enumerate() {
                            let got = mg.emit_expr(arg.value)?;
                            if let Some(cp) = meta.ctor_params.get(ai) {
                                mg.coerce_to(&got, &cp.info);
                            }
                        }
                        // Default values for omitted enum ctor args
                        for ai in eargs.len()..meta.ctor_params.len() {
                            if let Some(def_e) = meta.ctor_defaults.get(ai).copied().flatten() {
                                let got = mg.emit_expr(def_e)?;
                                mg.coerce_to(&got, &meta.ctor_params[ai].info);
                            } else {
                                mg.emit_default_zero(&meta.ctor_params[ai].info);
                            }
                        }
                    }
                    let init = cf.cp.add_methodref(&meta.internal_name, "<init>", &meta.ctor_desc);
                    cl.emit_op_u16(op::INVOKESPECIAL, init);
                    let fref = cf.cp.add_fieldref(&meta.internal_name, &ename, &self_desc);
                    cl.emit_op_u16(op::PUTSTATIC, fref);
                }
                // Populate `$VALUES`
                cl.emit_push_int(&mut cf.cp, entries.len() as i64);
                let c_idx = cf.cp.add_class(&meta.internal_name);
                cl.emit_op_u16(op::ANEWARRAY, c_idx);
                for (ord, ent) in entries.iter().enumerate() {
                    let ename = self.file.str(ent.name.name);
                    cl.emit_u8(op::DUP);
                    cl.emit_push_int(&mut cf.cp, ord as i64);
                    let fref = cf.cp.add_fieldref(&meta.internal_name, ename, &self_desc);
                    cl.emit_op_u16(op::GETSTATIC, fref);
                    cl.emit_u8(op::AASTORE);
                }
                let vf = cf.cp.add_fieldref(&meta.internal_name, "$VALUES", &arr_desc);
                cl.emit_op_u16(op::PUTSTATIC, vf);
                cl.emit_u8(op::RETURN);
                cf.add_method(ACC_STATIC, "<clinit>", "()V", Some(cl.finish(32, cl_max.max(4))));

                // `public static E[] values()`
                let mut vals_cb = CodeBuilder::new();
                let vf2 = cf.cp.add_fieldref(&meta.internal_name, "$VALUES", &arr_desc);
                vals_cb.emit_op_u16(op::GETSTATIC, vf2);
                vals_cb.emit_u8(op::ARETURN);
                cf.add_method(
                    ACC_PUBLIC | ACC_STATIC,
                    "values",
                    &format!("(){arr_desc}"),
                    Some(vals_cb.finish(4, 1)),
                );

                // `public static E valueOf(String)`
                let mut vof_cb = CodeBuilder::new();
                let cls_idx = cf.cp.add_class(&meta.internal_name);
                vof_cb.emit_ldc(cls_idx);
                vof_cb.emit_load(JvmType::Ref, 0);
                let e_vof = cf.cp.add_methodref(
                    "java/lang/Enum",
                    "valueOf",
                    "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Enum;",
                );
                vof_cb.emit_op_u16(op::INVOKESTATIC, e_vof);
                vof_cb.emit_op_u16(op::CHECKCAST, cls_idx);
                vof_cb.emit_u8(op::ARETURN);
                cf.add_method(
                    ACC_PUBLIC | ACC_STATIC,
                    "valueOf",
                    &format!("(Ljava/lang/String;){self_desc}"),
                    Some(vof_cb.finish(4, 2)),
                );
            }

            // Primary constructor `<init>`
            {
                let mut ctor_cb = CodeBuilder::new();
                let mut locals = vec![FastMap::default()];
                locals[0].insert(
                    "this".to_string(),
                    LocalVar {
                        slot: 0,
                        info: TypeInfo::reference(&meta.internal_name), cell: false
                    },
                );
                let mut next_slot = 1u16;
                if meta.kind == ClassKind::EnumClass {
                    locals[0].insert(
                        "$enum$name".to_string(),
                        LocalVar {
                            slot: 1,
                            info: TypeInfo::reference("java/lang/String"), cell: false
                        },
                    );
                    locals[0].insert(
                        "$enum$ordinal".to_string(),
                        LocalVar {
                            slot: 2,
                            info: TypeInfo::primitive(JvmType::Int, "I"), cell: false
                        },
                    );
                    next_slot = 3;
                }
                let mut param_slots = Vec::new();
                for cp in &meta.ctor_params {
                    let s = next_slot;
                    next_slot += cp.info.jvm.slots().max(1);
                    locals[0].insert(
                        cp.name.clone(),
                        LocalVar {
                            slot: s,
                            info: cp.info.clone(), cell: false
                        },
                    );
                    param_slots.push((s, cp.clone()));
                }
                let mut max_locals = next_slot.max(4);
                let mut loop_stack = Vec::new();
                let mut fin_stack = Vec::new();
                let void_ret = TypeInfo::void();

                // Call real `super(...)` constructor!
                ctor_cb.emit_load(JvmType::Ref, 0);
                if meta.kind == ClassKind::EnumClass {
                    ctor_cb.emit_load(JvmType::Ref, 1);
                    ctor_cb.emit_load(JvmType::Int, 2);
                    let e_init = cf.cp.add_methodref(
                        "java/lang/Enum",
                        "<init>",
                        "(Ljava/lang/String;I)V",
                    );
                    ctor_cb.emit_op_u16(op::INVOKESPECIAL, e_init);
                } else {
                    // Find matching superclass invocation args
                    let mut super_args: Vec<ValueArgument> = Vec::new();
                    for sup in self.file.supers(c.super_types) {
                        let ti = self.type_ref_info(sup.type_ref);
                        if ti.internal_class.as_deref() == Some(meta.super_internal.as_str()) {
                            if let Some(a) = sup.args {
                                super_args = self.file.args(a).to_vec();
                            }
                            break;
                        }
                    }
                    let super_meta_opt = self.resolve_class_meta(&meta.super_internal).cloned();
                    if let Some(sm) = super_meta_opt {
                        let mut mg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut ctor_cb,
                            locals: &mut locals,
                            next_slot: &mut next_slot,
                            max_locals: &mut max_locals,
                            loop_stack: &mut loop_stack,
                            finally_stack: &mut fin_stack,
                            local_fns: FastMap::default(),
                            this_internal: Some(meta.internal_name.clone()),
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        let param_types: Vec<TypeInfo> =
                            sm.ctor_params.iter().map(|f| f.info.clone()).collect();
                        let param_names: Vec<String> =
                            sm.ctor_params.iter().map(|f| f.name.clone()).collect();
                        mg.emit_ordered_args(
                            &super_args,
                            None,
                            &param_types,
                            &param_names,
                            &sm.ctor_defaults,
                            sm.ctor_vararg_idx,
                            0,
                        )?;
                        let s_init = mg.cf.cp.add_methodref(&sm.internal_name, "<init>", &sm.ctor_desc);
                        mg.cb.emit_op_u16(op::INVOKESPECIAL, s_init);
                    } else if meta.super_internal != "java/lang/Object" && !super_args.is_empty() {
                        // Standard Java Exception(String) etc.
                        let mut mg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut ctor_cb,
                            locals: &mut locals,
                            next_slot: &mut next_slot,
                            max_locals: &mut max_locals,
                            loop_stack: &mut loop_stack,
                            finally_stack: &mut fin_stack,
                            local_fns: FastMap::default(),
                            this_internal: Some(meta.internal_name.clone()),
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        let mut desc = String::from("(");
                        for a in &super_args {
                            let ti = mg.emit_expr(a.value)?;
                            if ti.desc == "Ljava/lang/String;" {
                                desc.push_str("Ljava/lang/String;");
                            } else {
                                let _ = mg.emit_box(&ti);
                                desc.push_str("Ljava/lang/Object;");
                            }
                        }
                        desc.push_str(")V");
                        let s_init = mg.cf.cp.add_methodref(&meta.super_internal, "<init>", &desc);
                        mg.cb.emit_op_u16(op::INVOKESPECIAL, s_init);
                    } else {
                        let s_init = cf.cp.add_methodref(&meta.super_internal, "<init>", "()V");
                        ctor_cb.emit_op_u16(op::INVOKESPECIAL, s_init);
                    }
                }

                // Store primary constructor fields
                for (slot, cp) in &param_slots {
                    ctor_cb.emit_load(JvmType::Ref, 0);
                    ctor_cb.emit_load(cp.info.jvm, *slot);
                    let fref = cf.cp.add_fieldref(&meta.internal_name, &cp.name, &cp.info.desc);
                    ctor_cb.emit_op_u16(op::PUTFIELD, fref);
                }

                // Initialize body properties with initializers!
                let member_ids = self.file.decl_ids(c.members).to_vec();
                for &mid in &member_ids {
                    if let Declaration::Property(p) = *self.file.decl(mid) {
                        if let Some(init_e) = p.initializer {
                            let pname = self.file.str(p.name.name).to_string();
                            if let Some(fs) = meta.fields.iter().find(|f| f.name == pname) {
                                let mut mg = MethodGen {
                                    compiler: self,
                                    cf: &mut cf,
                                    cb: &mut ctor_cb,
                                    locals: &mut locals,
                                    next_slot: &mut next_slot,
                                    max_locals: &mut max_locals,
                                    loop_stack: &mut loop_stack,
                                    finally_stack: &mut fin_stack,
                                    local_fns: FastMap::default(),
                                    this_internal: Some(meta.internal_name.clone()),
                                    ret_info: &void_ret,
                                    tail_call: None,
                                };
                                mg.cb.emit_load(JvmType::Ref, 0);
                                let got = mg.emit_expr(init_e)?;
                                mg.coerce_to(&got, &fs.info);
                                let fref =
                                    mg.cf.cp.add_fieldref(&meta.internal_name, &pname, &fs.info.desc);
                                mg.cb.emit_op_u16(op::PUTFIELD, fref);
                            }
                        }
                    }
                }

                // Execute all `init { ... }` blocks!
                let inits = self.file.block_ids(c.init_blocks).to_vec();
                for ib in inits {
                    let mut mg = MethodGen {
                        compiler: self,
                        cf: &mut cf,
                        cb: &mut ctor_cb,
                        locals: &mut locals,
                        next_slot: &mut next_slot,
                        max_locals: &mut max_locals,
                        loop_stack: &mut loop_stack,
                        finally_stack: &mut fin_stack,
                        local_fns: FastMap::default(),
                        this_internal: Some(meta.internal_name.clone()),
                        ret_info: &void_ret,
                        tail_call: None,
                    };
                    let _ = mg.emit_block(ib, false)?;
                }

                ctor_cb.emit_u8(op::RETURN);
                cf.add_method(
                    ACC_PUBLIC,
                    "<init>",
                    &meta.ctor_desc,
                    Some(ctor_cb.finish(32, max_locals.max(4))),
                );
            }

            // Secondary constructors
            let sctors = self.file.secondary_ctors(c.secondary_ctors).to_vec();
            for (sidx, sc) in sctors.iter().enumerate() {
                if let Some((sdesc, stypes, snames, _)) = meta.secondary_ctors.get(sidx).cloned() {
                    // Avoid duplicate descriptor colliding with primary `<init>`
                    if sdesc == meta.ctor_desc {
                        continue;
                    }
                    let mut sc_cb = CodeBuilder::new();
                    let mut locals = vec![FastMap::default()];
                    locals[0].insert(
                        "this".to_string(),
                        LocalVar {
                            slot: 0,
                            info: TypeInfo::reference(&meta.internal_name), cell: false
                        },
                    );
                    let mut next_slot = 1u16;
                    for (pn, pt) in snames.iter().zip(stypes.iter()) {
                        let s = next_slot;
                        next_slot += pt.jvm.slots().max(1);
                        locals[0].insert(pn.clone(), LocalVar { slot: s, info: pt.clone(), cell: false });
                    }
                    let mut max_locals = next_slot.max(4);
                    let mut loop_stack = Vec::new();
                    let mut fin_stack = Vec::new();
                    let void_ret = TypeInfo::void();
                    {
                        let mut mg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut sc_cb,
                            locals: &mut locals,
                            next_slot: &mut next_slot,
                            max_locals: &mut max_locals,
                            loop_stack: &mut loop_stack,
                            finally_stack: &mut fin_stack,
                            local_fns: FastMap::default(),
                            this_internal: Some(meta.internal_name.clone()),
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        mg.cb.emit_load(JvmType::Ref, 0);
                        let dargs = sc
                            .delegate_args
                            .map(|a| mg.compiler.file.args(a).to_vec())
                            .unwrap_or_default();
                        if sc.delegate_is_super {
                            if let Some(sm) = mg.compiler.resolve_class_meta(&meta.super_internal).cloned() {
                                let ptypes: Vec<TypeInfo> =
                                    sm.ctor_params.iter().map(|f| f.info.clone()).collect();
                                let pnames: Vec<String> =
                                    sm.ctor_params.iter().map(|f| f.name.clone()).collect();
                                mg.emit_ordered_args(
                                    &dargs,
                                    None,
                                    &ptypes,
                                    &pnames,
                                    &sm.ctor_defaults,
                                    sm.ctor_vararg_idx,
                                    0,
                                )?;
                                let m = mg.cf.cp.add_methodref(&sm.internal_name, "<init>", &sm.ctor_desc);
                                mg.cb.emit_op_u16(op::INVOKESPECIAL, m);
                            } else {
                                let m = mg.cf.cp.add_methodref(&meta.super_internal, "<init>", "()V");
                                mg.cb.emit_op_u16(op::INVOKESPECIAL, m);
                            }
                        } else {
                            let ptypes: Vec<TypeInfo> =
                                meta.ctor_params.iter().map(|f| f.info.clone()).collect();
                            let pnames: Vec<String> =
                                meta.ctor_params.iter().map(|f| f.name.clone()).collect();
                            mg.emit_ordered_args(
                                &dargs,
                                None,
                                &ptypes,
                                &pnames,
                                &meta.ctor_defaults,
                                meta.ctor_vararg_idx,
                                0,
                            )?;
                            let m = mg.cf.cp.add_methodref(&meta.internal_name, "<init>", &meta.ctor_desc);
                            mg.cb.emit_op_u16(op::INVOKESPECIAL, m);
                        }
                        if let Some(body) = sc.body {
                            let _ = mg.emit_block(body, false)?;
                        }
                    }
                    sc_cb.emit_u8(op::RETURN);
                    cf.add_method(
                        ACC_PUBLIC,
                        "<init>",
                        &sdesc,
                        Some(sc_cb.finish(32, max_locals.max(4))),
                    );
                }
            }

            // Custom property getters & setters on class
            for &mid in self.file.decl_ids(c.members).to_vec().iter() {
                if let Declaration::Property(p) = *self.file.decl(mid) {
                    let pname = self.file.str(p.name.name).to_string();
                    let fs = meta
                        .fields
                        .iter()
                        .find(|f| f.name == pname)
                        .cloned()
                        .unwrap_or(FieldSig {
                            owner_internal: None,
                            extension_receiver: None,
                            name: pname.clone(),
                            info: TypeInfo::reference("java/lang/Object"),
                            has_getter: p.getter.is_some(),
                            has_setter: p.setter.is_some(),
                        });
                    if let Some(gb) = p.getter {
                        let gsig = MethodSig {
                            name: format!("get${pname}"),
                            desc: Self::build_desc(&[], &fs.info),
                            params: Vec::new(),
                            param_names: Vec::new(),
                            param_defaults: Vec::new(),
                            linked_defaults: None,
                            reflected_parameters: Vec::new(),
                            vararg_idx: None,
                            ret: fs.info.clone(),
                            has_receiver: false,
                            is_static: false,
                            is_abstract: false,
                            owner_internal: Some(meta.internal_name.clone()),
                        };
                        let synth_fn = FunctionDecl {
                            modifiers: ModSlice::EMPTY,
                            is_suspend: false,
                            is_inline: false,
                            type_params: TypeParamSlice::EMPTY,
                            receiver_type: None,
                            name: p.name,
                            params: ParamSlice::EMPTY,
                            return_type: p.type_ref,
                            body: Some(gb),
                            span: p.span,
                        };
                        let code_attr = self.compile_function_body(
                            &mut cf,
                            &synth_fn,
                            Some(&meta.internal_name),
                            &gsig,
                            Some(&pname),
                        )?;
                        cf.add_method(ACC_PUBLIC, &gsig.name, &gsig.desc, Some(code_attr));
                    }
                    if let Some(sb) = p.setter {
                        let ssig = MethodSig {
                            name: format!("set${pname}"),
                            desc: Self::build_desc(&[fs.info.clone()], &TypeInfo::void()),
                            params: vec![fs.info.clone()],
                            param_names: vec![p
                                .setter_param
                                .map(|id| self.file.str(id.name).to_string())
                                .unwrap_or_else(|| "value".to_string())],
                            param_defaults: vec![None],
                            linked_defaults: None,
                            reflected_parameters: Vec::new(),
                            vararg_idx: None,
                            ret: TypeInfo::void(),
                            has_receiver: false,
                            is_static: false,
                            is_abstract: false,
                            owner_internal: Some(meta.internal_name.clone()),
                        };
                        let synth_fn = FunctionDecl {
                            modifiers: ModSlice::EMPTY,
                            is_suspend: false,
                            is_inline: false,
                            type_params: TypeParamSlice::EMPTY,
                            receiver_type: None,
                            name: p.name,
                            params: ParamSlice::EMPTY,
                            return_type: None,
                            body: Some(sb),
                            span: p.span,
                        };
                        let code_attr = self.compile_function_body(
                            &mut cf,
                            &synth_fn,
                            Some(&meta.internal_name),
                            &ssig,
                            Some(&pname),
                        )?;
                        cf.add_method(ACC_PUBLIC, &ssig.name, &ssig.desc, Some(code_attr));
                    }
                }
            }

            // Boxed value classes share the object-level contracts of data classes.
            if meta.is_data || meta.kind == ClassKind::ValueClass {
                // toString()
                if !meta.methods.contains_key("toString") {
                    let mut ts = CodeBuilder::new();
                    let sb_cls = "java/lang/StringBuilder";
                    let sb_init = cf.cp.add_methodref(sb_cls, "<init>", "()V");
                    let sb_app_str = cf
                        .cp
                        .add_methodref(sb_cls, "append", "(Ljava/lang/String;)Ljava/lang/StringBuilder;");
                    let sb_tostr = cf.cp.add_methodref(sb_cls, "toString", "()Ljava/lang/String;");
                    let sb_idx = cf.cp.add_class(sb_cls);
                    ts.emit_op_u16(op::NEW, sb_idx);
                    ts.emit_u8(op::DUP);
                    ts.emit_op_u16(op::INVOKESPECIAL, sb_init);
                    ts.emit_push_string(&mut cf.cp, &format!("{short_name}("));
                    ts.emit_op_u16(op::INVOKEVIRTUAL, sb_app_str);

                    for (idx, f) in meta.ctor_params.iter().enumerate() {
                        let prefix = if idx == 0 {
                            format!("{}=", f.name)
                        } else {
                            format!(", {}=", f.name)
                        };
                        ts.emit_push_string(&mut cf.cp, &prefix);
                        ts.emit_op_u16(op::INVOKEVIRTUAL, sb_app_str);
                        ts.emit_load(JvmType::Ref, 0);
                        let fref = cf.cp.add_fieldref(&meta.internal_name, &f.name, &f.info.desc);
                        ts.emit_op_u16(op::GETFIELD, fref);
                        let app_desc = match f.info.jvm {
                            JvmType::Int | JvmType::Byte | JvmType::Short => "(I)Ljava/lang/StringBuilder;",
                            JvmType::Long => "(J)Ljava/lang/StringBuilder;",
                            JvmType::Float => "(F)Ljava/lang/StringBuilder;",
                            JvmType::Double => "(D)Ljava/lang/StringBuilder;",
                            JvmType::Boolean => "(Z)Ljava/lang/StringBuilder;",
                            JvmType::Char => "(C)Ljava/lang/StringBuilder;",
                            _ if f.info.desc == "Ljava/lang/String;" => {
                                "(Ljava/lang/String;)Ljava/lang/StringBuilder;"
                            }
                            _ => "(Ljava/lang/Object;)Ljava/lang/StringBuilder;",
                        };
                        let app = cf.cp.add_methodref(sb_cls, "append", app_desc);
                        ts.emit_op_u16(op::INVOKEVIRTUAL, app);
                    }
                    ts.emit_push_string(&mut cf.cp, ")");
                    ts.emit_op_u16(op::INVOKEVIRTUAL, sb_app_str);
                    ts.emit_op_u16(op::INVOKEVIRTUAL, sb_tostr);
                    ts.emit_u8(op::ARETURN);
                    cf.add_method(ACC_PUBLIC, "toString", "()Ljava/lang/String;", Some(ts.finish(16, 4)));
                }

                // equals(Object)
                if !meta.methods.contains_key("equals") {
                    let mut eq = CodeBuilder::new();
                    let cls_idx = cf.cp.add_class(&meta.internal_name);
                    eq.emit_load(JvmType::Ref, 0);
                    eq.emit_load(JvmType::Ref, 1);
                    let same_br = eq.emit_branch(op::IF_ACMPEQ);
                    eq.emit_load(JvmType::Ref, 1);
                    eq.emit_op_u16(op::INSTANCEOF, cls_idx);
                    let mut false_patches = vec![eq.emit_branch(op::IFEQ)];
                    eq.emit_load(JvmType::Ref, 1);
                    eq.emit_op_u16(op::CHECKCAST, cls_idx);
                    eq.emit_store(JvmType::Ref, 2);
                    for f in &meta.ctor_params {
                        let fref = cf.cp.add_fieldref(&meta.internal_name, &f.name, &f.info.desc);
                        eq.emit_load(JvmType::Ref, 0);
                        eq.emit_op_u16(op::GETFIELD, fref);
                        eq.emit_load(JvmType::Ref, 2);
                        eq.emit_op_u16(op::GETFIELD, fref);
                        match f.info.jvm {
                            JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                                false_patches.push(eq.emit_branch(op::IF_ICMPNE));
                            }
                            JvmType::Long => {
                                eq.emit_u8(op::LCMP);
                                false_patches.push(eq.emit_branch(op::IFNE));
                            }
                            JvmType::Float => {
                                let compare = cf.cp.add_methodref("java/lang/Float", "compare", "(FF)I");
                                eq.emit_op_u16(op::INVOKESTATIC, compare);
                                false_patches.push(eq.emit_branch(op::IFNE));
                            }
                            JvmType::Double => {
                                let compare = cf.cp.add_methodref("java/lang/Double", "compare", "(DD)I");
                                eq.emit_op_u16(op::INVOKESTATIC, compare);
                                false_patches.push(eq.emit_branch(op::IFNE));
                            }
                            _ => {
                                let m = cf.cp.add_methodref(
                                    "java/util/Objects",
                                    "equals",
                                    "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                                );
                                eq.emit_op_u16(op::INVOKESTATIC, m);
                                false_patches.push(eq.emit_branch(op::IFEQ));
                            }
                        }
                    }
                    eq.patch_branch(same_br);
                    eq.emit_u8(op::ICONST_1);
                    eq.emit_u8(op::IRETURN);
                    for fp in false_patches {
                        eq.patch_branch(fp);
                    }
                    eq.emit_u8(op::ICONST_0);
                    eq.emit_u8(op::IRETURN);
                    cf.add_method(ACC_PUBLIC, "equals", "(Ljava/lang/Object;)Z", Some(eq.finish(16, 4)));
                }

                // hashCode()
                if !meta.methods.contains_key("hashCode") {
                    let mut hc = CodeBuilder::new();
                    hc.emit_u8(op::ICONST_0);
                    for f in &meta.ctor_params {
                        hc.emit_push_int(&mut cf.cp, 31);
                        hc.emit_u8(op::IMUL);
                        hc.emit_load(JvmType::Ref, 0);
                        let fref = cf.cp.add_fieldref(&meta.internal_name, &f.name, &f.info.desc);
                        hc.emit_op_u16(op::GETFIELD, fref);
                        match f.info.jvm {
                            JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char => {}
                            JvmType::Boolean => {
                                let m = cf.cp.add_methodref("java/lang/Boolean", "hashCode", "(Z)I");
                                hc.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Long => {
                                let m = cf.cp.add_methodref("java/lang/Long", "hashCode", "(J)I");
                                hc.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Float => {
                                let m = cf.cp.add_methodref("java/lang/Float", "hashCode", "(F)I");
                                hc.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Double => {
                                let m = cf.cp.add_methodref("java/lang/Double", "hashCode", "(D)I");
                                hc.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            _ => {
                                let m = cf.cp.add_methodref("java/util/Objects", "hashCode", "(Ljava/lang/Object;)I");
                                hc.emit_op_u16(op::INVOKESTATIC, m);
                            }
                        }
                        hc.emit_u8(op::IADD);
                    }
                    hc.emit_u8(op::IRETURN);
                    cf.add_method(ACC_PUBLIC, "hashCode", "()I", Some(hc.finish(16, 2)));
                }

            }
            if meta.is_data {
                // component1()..componentN()
                for (idx, f) in meta.ctor_params.iter().enumerate() {
                    let mut cb = CodeBuilder::new();
                    cb.emit_load(JvmType::Ref, 0);
                    let fref = cf.cp.add_fieldref(&meta.internal_name, &f.name, &f.info.desc);
                    cb.emit_op_u16(op::GETFIELD, fref);
                    cb.emit_return(f.info.jvm);
                    cf.add_method(
                        ACC_PUBLIC,
                        &format!("component{}", idx + 1),
                        &format!("(){}", f.info.desc),
                        Some(cb.finish(8, 2)),
                    );
                }

                // copy(...)
                if let Some(copy_sig) = meta.methods.get("copy").and_then(|v| v.first()).cloned() {
                    let mut cb = CodeBuilder::new();
                    let cls_idx = cf.cp.add_class(&meta.internal_name);
                    cb.emit_op_u16(op::NEW, cls_idx);
                    cb.emit_u8(op::DUP);
                    let mut slot = 1u16;
                    for p in &copy_sig.params {
                        cb.emit_load(p.jvm, slot);
                        slot += p.jvm.slots().max(1);
                    }
                    let init = cf.cp.add_methodref(&meta.internal_name, "<init>", &meta.ctor_desc);
                    cb.emit_op_u16(op::INVOKESPECIAL, init);
                    cb.emit_u8(op::ARETURN);
                    cf.add_method(ACC_PUBLIC, "copy", &copy_sig.desc, Some(cb.finish(32, slot.max(2))));
                }
            }
        }

        // Track emitted (name, desc) so duplicate overloads never corrupt the classfile!
        let mut emitted_methods: FastMap<(String, String), ()> = FastMap::default();
        let member_ids = self.file.decl_ids(c.members).to_vec();
        let mut method_idx_map: FastMap<String, usize> = FastMap::default();
        for &mid in &member_ids {
            if let Declaration::Function(f) = *self.file.decl(mid) {
                let mname = self.file.str(f.name.name).to_string();
                let idx = method_idx_map.entry(mname.clone()).or_insert(0);
                let cur_idx = *idx;
                *idx += 1;
                let Some(sig) = meta.methods.get(&mname).and_then(|v| v.get(cur_idx)).cloned() else {
                    continue;
                };
                if emitted_methods.contains_key(&(mname.clone(), sig.desc.clone())) {
                    continue;
                }
                emitted_methods.insert((mname.clone(), sig.desc.clone()), ());

                // JVM v49.0 rule: ALL methods inside an interface MUST be ACC_PUBLIC | ACC_ABSTRACT with NO Code!
                // Concrete classes implementing the interface inherit default method bodies below!
                if meta.is_interface || f.body.is_none() {
                    cf.add_method(ACC_PUBLIC | ACC_ABSTRACT, &mname, &sig.desc, None);
                } else {
                    self.push_type_params(f.type_params);
                    let code_attr = self.compile_function_body(
                        &mut cf,
                        &f,
                        Some(&meta.internal_name),
                        &sig,
                        None,
                    )?;
                    self.pop_type_params();
                    cf.add_method(ACC_PUBLIC, &mname, &sig.desc, Some(code_attr));
                }
            }
        }

        self.emit_continuation_context_bridge(&mut cf, &meta);
        // Copy default method implementations from ALL transitive super-interfaces into concrete classes!
        if !meta.is_interface {
            let all_ifaces = self.collect_all_super_interfaces(&meta.interfaces, Some(&meta.super_internal));
            for iface_int in &all_ifaces {
                if let Some(imeta) = self.resolve_class_meta(iface_int).cloned() {
                    if let Some(Declaration::Class(ic)) = imeta.decl_id.map(|id| *self.file.decl(id)) {
                        let imembers = self.file.decl_ids(ic.members).to_vec();
                        let mut im_idx: FastMap<String, usize> = FastMap::default();
                        for &imid in &imembers {
                            match *self.file.decl(imid) {
                                Declaration::Function(ifn) => {
                                    let mname = self.file.str(ifn.name.name).to_string();
                                    let idx = im_idx.entry(mname.clone()).or_insert(0);
                                    let cur_idx = *idx;
                                    *idx += 1;
                                    if ifn.body.is_none() {
                                        continue;
                                    }
                                    let Some(sig) = imeta.methods.get(&mname).and_then(|v| v.get(cur_idx)).cloned() else {
                                        continue;
                                    };
                                    if emitted_methods.contains_key(&(mname.clone(), sig.desc.clone())) {
                                        continue;
                                    }
                                    // Skip if concrete superclass already implements it!
                                    let sup_has = self
                                        .find_class_method(&meta.super_internal, &mname, sig.params.len())
                                        .is_some_and(|(_, is_if, ss)| !is_if && !ss.is_abstract && ss.desc == sig.desc);
                                    if sup_has {
                                        continue;
                                    }
                                    emitted_methods.insert((mname.clone(), sig.desc.clone()), ());
                                    self.push_type_params(ifn.type_params);
                                    let code_attr = self.compile_function_body(
                                        &mut cf,
                                        &ifn,
                                        Some(&meta.internal_name),
                                        &sig,
                                        None,
                                    )?;
                                    self.pop_type_params();
                                    cf.add_method(ACC_PUBLIC, &mname, &sig.desc, Some(code_attr));
                                }
                                Declaration::Property(ip) if ip.getter.is_some() => {
                                    let pname = self.file.str(ip.name.name).to_string();
                                    let gname = format!("get${pname}");
                                    let pinfo = imeta
                                        .fields
                                        .iter()
                                        .find(|f| f.name == pname)
                                        .map(|f| f.info.clone())
                                        .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                                    let gdesc = format!("(){}", pinfo.desc);
                                    if emitted_methods.contains_key(&(gname.clone(), gdesc.clone())) {
                                        continue;
                                    }
                                    emitted_methods.insert((gname.clone(), gdesc.clone()), ());
                                    let gsig = MethodSig {
                                        name: gname.clone(),
                                        desc: gdesc.clone(),
                                        params: Vec::new(),
                                        param_names: Vec::new(),
                                        param_defaults: Vec::new(),
                                        linked_defaults: None,
                                        reflected_parameters: Vec::new(),
                                        vararg_idx: None,
                                        ret: pinfo,
                                        has_receiver: false,
                                        is_static: false,
                                        is_abstract: false,
                                        owner_internal: Some(meta.internal_name.clone()),
                                    };
                                    let gf = FunctionDecl {
                                        modifiers: ModSlice::EMPTY,
                                        type_params: TypeParamSlice::EMPTY,
                                        receiver_type: None,
                                        name: ip.name,
                                        params: ParamSlice::EMPTY,
                                        return_type: ip.type_ref,
                                        body: ip.getter,
                                        is_inline: false,
                                        is_suspend: false,
                                        span: ip.span,
                                    };
                                    let code_attr = self.compile_function_body(
                                        &mut cf,
                                        &gf,
                                        Some(&meta.internal_name),
                                        &gsig,
                                        None,
                                    )?;
                                    cf.add_method(ACC_PUBLIC, &gname, &gdesc, Some(code_attr));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            // Emit synthetic JVM bridge methods for covariant/generic overrides across superclasses & super-interfaces!
            let mut ancestor_sigs: Vec<MethodSig> = Vec::new();
            let mut cur_sup = meta.super_internal.clone();
            for _ in 0..16 {
                if cur_sup == "java/lang/Object" {
                    break;
                }
                if let Some(sm) = self.resolve_class_meta(&cur_sup).cloned() {
                    for sigs in sm.methods.values() {
                        ancestor_sigs.extend(sigs.iter().cloned());
                    }
                    cur_sup = sm.super_internal.clone();
                } else {
                    break;
                }
            }
            for iface_int in &all_ifaces {
                if let Some(im) = self.resolve_class_meta(iface_int) {
                    for sigs in im.methods.values() {
                        ancestor_sigs.extend(sigs.iter().cloned());
                    }
                }
            }
            if all_ifaces.iter().any(|name| name == "java/lang/Comparable") {
                ancestor_sigs.push(MethodSig {
                    name: "compareTo".into(),
                    desc: "(Ljava/lang/Object;)I".into(),
                    params: vec![TypeInfo::reference("java/lang/Object")],
                    param_names: Vec::new(),
                    param_defaults: Vec::new(),
                    linked_defaults: None,
                    reflected_parameters: Vec::new(),
                    vararg_idx: None,
                    ret: TypeInfo::primitive(JvmType::Int, "I"),
                    has_receiver: false,
                    is_static: false,
                    is_abstract: true,
                    owner_internal: Some("java/lang/Comparable".into()),
                });
            }
            for asig in ancestor_sigs {
                if emitted_methods.contains_key(&(asig.name.clone(), asig.desc.clone())) {
                    continue;
                }
                // Find concrete overriding method in `meta` (or its concrete superclass) with same name & arity but different descriptor!
                let target_sig = meta
                    .methods
                    .get(&asig.name)
                    .and_then(|v| {
                        v.iter()
                            .find(|s| !s.is_abstract && s.params.len() == asig.params.len() && s.desc != asig.desc)
                    })
                    .cloned();
                if let Some(tsig) = target_sig {
                    emitted_methods.insert((asig.name.clone(), asig.desc.clone()), ());
                    let mut bcb = CodeBuilder::new();
                    let mut blocals = vec![FastMap::default()];
                    let mut bnext = 1u16;
                    for p in &asig.params {
                        bnext += p.jvm.slots().max(1);
                    }
                    let mut bmax = bnext.max(4);
                    let mut blp = Vec::new();
                    let mut bfn = Vec::new();
                    {
                        let mut bmg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut bcb,
                            locals: &mut blocals,
                            next_slot: &mut bnext,
                            max_locals: &mut bmax,
                            loop_stack: &mut blp,
                            finally_stack: &mut bfn,
                            local_fns: FastMap::default(),
                            this_internal: Some(meta.internal_name.clone()),
                            ret_info: &asig.ret,
                            tail_call: None,
                        };
                        bmg.cb.emit_load(JvmType::Ref, 0);
                        let mut pslot = 1u16;
                        for (ap, tp) in asig.params.iter().zip(tsig.params.iter()) {
                            bmg.cb.emit_load(ap.jvm, pslot);
                            bmg.coerce_to(ap, tp);
                            pslot += ap.jvm.slots().max(1);
                        }
                        let m = bmg
                            .cf
                            .cp
                            .add_methodref(&meta.internal_name, &tsig.name, &tsig.desc);
                        bmg.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        if asig.ret.jvm == JvmType::Void {
                            bmg.emit_pop(&tsig.ret);
                            bmg.cb.emit_u8(op::RETURN);
                        } else {
                            bmg.coerce_to(&tsig.ret, &asig.ret);
                            bmg.cb.emit_return(asig.ret.jvm);
                        }
                    }
                    cf.add_method(ACC_PUBLIC | 0x0040 | 0x1000, &asig.name, &asig.desc, Some(bcb.finish(32, bmax.max(4))));
                }
            }
        }

        if self.emit_linkage && !meta.is_interface && !meta.is_abstract
            && !matches!(meta.kind, ClassKind::EnumClass | ClassKind::Object | ClassKind::AnnotationClass)
            && meta.ctor_vararg_idx.is_none() && meta.ctor_defaults.iter().any(Option::is_some)
        {
            let signature = meta.constructor_signature();
            let code = self.compile_default_stub(&mut cf, &signature)?;
            cf.add_method(ACC_PUBLIC | ACC_STATIC | ACC_SYNTHETIC, &signature.default_name(),
                &signature.default_desc(), Some(code));
        }
        self.entries.push(JarEntry {
            name: format!("{}.class", meta.internal_name),
            data: cf.to_bytes(),
        });

        // Compile nested classes & companion objects!
        for &mid in &member_ids {
            if let Declaration::Class(nested) = *self.file.decl(mid) {
                self.compile_class_recursive(mid, nested, Some(&key_name))?;
            }
        }
        self.pop_type_params();
        Ok(())
    }

    fn progression_type(&self, element: JvmType) -> TypeInfo {
        let name = match element {
            JvmType::Char => "K3CharRange",
            JvmType::Long => "K3LongRange",
            _ => "K3IntRange",
        };
        TypeInfo::reference(&format!("{}{name}", self.pkg_prefix))
    }

    fn progression_element(range: &TypeInfo) -> Option<JvmType> {
        let name = range.internal_class.as_deref()?.rsplit('/').next()?;
        match name {
            "K3IntRange" => Some(JvmType::Int),
            "K3LongRange" => Some(JvmType::Long),
            "K3CharRange" => Some(JvmType::Char),
            _ => None,
        }
    }

    fn progression_kind(left: JvmType, right: JvmType) -> JvmType {
        if [left, right].contains(&JvmType::Long) {
            JvmType::Long
        } else if [left, right].contains(&JvmType::Char) {
            JvmType::Char
        } else {
            JvmType::Int
        }
    }

    fn require_progression(&mut self, element: JvmType) {
        match element {
            JvmType::Long => self.needs_long_range_cls = true,
            JvmType::Char => self.needs_char_range_cls = true,
            _ => self.needs_int_range_cls = true,
        }
    }

    fn range_value_type(&self, first: &TypeInfo, last: &TypeInfo) -> TypeInfo {
        let kinds = [first.jvm, last.jvm];
        let name = if kinds.iter().all(|jvm| matches!(jvm, JvmType::Double | JvmType::Float)) {
            "K3FloatingRange"
        } else if [first, last].iter().any(|hint| {
            hint.internal_class.as_deref().is_some_and(|class| {
                matches!(class, "java/lang/Comparable" | "java/lang/String")
                    || self.resolve_class_meta(class).is_some_and(|meta| {
                        meta.interfaces.iter().any(|name| name == "java/lang/Comparable")
                    })
            })
        }) {
            "K3ComparableRange"
        } else {
            return self.progression_type(Self::progression_kind(first.jvm, last.jvm));
        };
        TypeInfo::reference(&format!("{}{name}", self.pkg_prefix))
    }

    fn compile_main_class(&mut self, emit_linkage: bool) -> Result<Vec<u8>, CodegenError> {
        let main_int = self.main_internal.clone();
        let mut cf = ClassFileBuilder::new(&main_int, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);

        // Static fields for top-level properties
        let prop_sigs: Vec<FieldSig> = self.top_props.values()
            .filter(|field| field.owner_internal.as_ref() == Some(&main_int))
            .cloned().collect();
        for p in prop_sigs.iter().filter(|property| property.extension_receiver.is_none()) {
            cf.add_field(ACC_PUBLIC | ACC_STATIC, &p.name, &p.info.desc);
        }

        // Compile top-level `<clinit>` if any property has an initializer
        let decl_ids = self.emitted_declarations();
        let mut clinit_ops = CodeBuilder::new();
        let mut has_clinit = false;
        let mut clinit_locals = vec![FastMap::default()];
        let mut clinit_next_slot = 0u16;
        let mut clinit_max_locals = 1u16;
        let mut loop_stack = Vec::new();
        let mut fin_stack = Vec::new();
        let void_ret = TypeInfo::void();
        for &did in &decl_ids {
            if let Declaration::Property(p) = *self.file.decl(did) {
                if let Some(init_e) = p.initializer {
                    has_clinit = true;
                    let pname = self.file.str(p.name.name);
                    if let Some(fdesc) = self.top_props.get(pname).map(|x| x.info.clone()) {
                        let mut mg = MethodGen {
                            compiler: self,
                            cf: &mut cf,
                            cb: &mut clinit_ops,
                            locals: &mut clinit_locals,
                            next_slot: &mut clinit_next_slot,
                            max_locals: &mut clinit_max_locals,
                            loop_stack: &mut loop_stack,
                            finally_stack: &mut fin_stack,
                            local_fns: FastMap::default(),
                            this_internal: None,
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        let got = mg.emit_expr(init_e)?;
                        mg.coerce_to(&got, &fdesc);
                        let fref = mg.cf.cp.add_fieldref(&main_int, pname, &fdesc.desc);
                        mg.cb.emit_op_u16(op::PUTSTATIC, fref);
                    }
                }
            }
        }
        if has_clinit {
            clinit_ops.emit_u8(op::RETURN);
            cf.add_method(
                ACC_STATIC,
                "<clinit>",
                "()V",
                Some(clinit_ops.finish(32, clinit_max_locals.max(4))),
            );
        }

        // Top-level custom property getters & setters (deduplicated so extension properties never trigger LinkageError)
        let mut emitted_prop_methods: FastMap<(String, String), ()> = FastMap::default();
        for &did in &decl_ids {
            if let Declaration::Property(p) = *self.file.decl(did) {
                let pname = self.file.str(p.name.name).to_string();
                let Some(fs) = self.declared_props.get(&did).cloned() else {
                    continue;
                };
                self.push_type_params(p.type_params);
                let getter_params: Vec<_> = fs.extension_receiver.iter().cloned().collect();
                let has_receiver = fs.extension_receiver.is_some();
                let backing = (!has_receiver).then_some(pname.as_str());
                if let Some(gb) = p.getter {
                    let gname = format!("get${pname}");
                    let gdesc = Self::build_desc(&getter_params, &fs.info);
                    if !emitted_prop_methods.contains_key(&(gname.clone(), gdesc.clone())) {
                        emitted_prop_methods.insert((gname.clone(), gdesc.clone()), ());
                        let gsig = MethodSig {
                            name: gname,
                            desc: gdesc,
                            params: getter_params.clone(),
                            param_names: Vec::new(),
                            param_defaults: Vec::new(),
                            linked_defaults: None,
                            reflected_parameters: Vec::new(),
                            vararg_idx: None,
                            ret: fs.info.clone(),
                            has_receiver,
                            is_static: true,
                            is_abstract: false,
                            owner_internal: Some(main_int.clone()),
                        };
                        let synth_fn = FunctionDecl {
                            modifiers: ModSlice::EMPTY,
                            is_suspend: false,
                            is_inline: false,
                            type_params: TypeParamSlice::EMPTY,
                            receiver_type: if has_receiver { p.receiver_type } else { None },
                            name: p.name,
                            params: ParamSlice::EMPTY,
                            return_type: p.type_ref,
                            body: Some(gb),
                            span: p.span,
                        };
                        let code_attr =
                            self.compile_function_body(&mut cf, &synth_fn, None, &gsig, backing)?;
                        cf.add_method(
                            ACC_PUBLIC | ACC_STATIC,
                            &gsig.name,
                            &gsig.desc,
                            Some(code_attr),
                        );
                    }
                }
                if let Some(sb) = p.setter {
                    let sname = format!("set${pname}");
                    let mut setter_params = getter_params.clone();
                    setter_params.push(fs.info.clone());
                    let sdesc = Self::build_desc(&setter_params, &TypeInfo::void());
                    if !emitted_prop_methods.contains_key(&(sname.clone(), sdesc.clone())) {
                        emitted_prop_methods.insert((sname.clone(), sdesc.clone()), ());
                        let ssig = MethodSig {
                            name: sname,
                            desc: sdesc,
                            params: setter_params,
                            param_names: vec![p
                                .setter_param
                                .map(|id| self.file.str(id.name).to_string())
                                .unwrap_or_else(|| "value".to_string())],
                            param_defaults: vec![None],
                            linked_defaults: None,
                            reflected_parameters: Vec::new(),
                            vararg_idx: None,
                            ret: TypeInfo::void(),
                            has_receiver,
                            is_static: true,
                            is_abstract: false,
                            owner_internal: Some(main_int.clone()),
                        };
                        let synth_fn = FunctionDecl {
                            modifiers: ModSlice::EMPTY,
                            is_suspend: false,
                            is_inline: false,
                            type_params: TypeParamSlice::EMPTY,
                            receiver_type: if has_receiver { p.receiver_type } else { None },
                            name: p.name,
                            params: ParamSlice::EMPTY,
                            return_type: None,
                            body: Some(sb),
                            span: p.span,
                        };
                        let code_attr =
                            self.compile_function_body(&mut cf, &synth_fn, None, &ssig, backing)?;
                        cf.add_method(
                            ACC_PUBLIC | ACC_STATIC,
                            &ssig.name,
                            &ssig.desc,
                            Some(code_attr),
                        );
                    }
                }
                self.pop_type_params();
            }
        }

        // Compile top-level functions (supporting overloads & deduplicating identical descriptors!)
        let mut fn_idx_map: FastMap<String, usize> = FastMap::default();
        let mut emitted_top: FastMap<(String, String), ()> = FastMap::default();
        for &did in &decl_ids {
            if let Declaration::Function(f) = *self.file.decl(did) {
                let fname = self.file.str(f.name.name).to_string();
                let idx = fn_idx_map.entry(fname.clone()).or_insert(0);
                let cur_idx = *idx;
                *idx += 1;
                let Some(mut sig) = self.top_fns.get(&fname).and_then(|overloads| {
                    overloads.iter().filter(|sig| sig.owner_internal.as_ref() == Some(&main_int)).nth(cur_idx)
                }).cloned()
                else {
                    continue;
                };
                if fname == "main" {
                    sig.desc = "([Ljava/lang/String;)V".to_string();
                }
                if emitted_top.contains_key(&(sig.name.clone(), sig.desc.clone())) {
                    continue;
                }
                emitted_top.insert((sig.name.clone(), sig.desc.clone()), ());
                self.push_type_params(f.type_params);
                let code_attr = self.compile_function_body(&mut cf, &f, None, &sig, None)?;
                self.pop_type_params();
                cf.add_method(
                    ACC_PUBLIC | ACC_STATIC,
                    &sig.name,
                    &sig.desc,
                    Some(code_attr),
                );
                if let Some(reified) = sig.reified_signature() {
                    if emitted_top.insert((reified.name.clone(), reified.desc.clone()), ()).is_none() {
                        self.push_type_params(f.type_params);
                        let code = self.compile_function_body(&mut cf, &f, None, &reified, None)?;
                        self.pop_type_params();
                        cf.add_method(ACC_PUBLIC | ACC_STATIC | ACC_SYNTHETIC,
                            &reified.name, &reified.desc, Some(code));
                        if emit_linkage && sig.vararg_idx.is_none() && sig.param_defaults.iter().any(Option::is_some) {
                            let default = self.compile_default_stub(&mut cf, &reified)?;
                            cf.add_method(ACC_PUBLIC | ACC_STATIC | ACC_SYNTHETIC,
                                &reified.default_name(), &reified.default_desc(), Some(default));
                        }
                    }
                }
                if emit_linkage && fname != "main" && sig.vararg_idx.is_none()
                    && sig.param_defaults.iter().any(Option::is_some)
                {
                    let code = self.compile_default_stub(&mut cf, &sig)?;
                    cf.add_method(ACC_PUBLIC | ACC_STATIC | ACC_SYNTHETIC,
                        &sig.default_name(), &sig.default_desc(), Some(code));
                }
            }
        }

        // Add any synthetic helper methods generated for local functions
        for (flags, name, desc, code) in std::mem::take(&mut self.extra_main_methods) {
            if !emitted_top.contains_key(&(name.clone(), desc.clone())) {
                emitted_top.insert((name.clone(), desc.clone()), ());
                cf.add_method(flags, &name, &desc, Some(code));
            }
        }

        Ok(cf.to_bytes())
    }

    fn compile_default_stub(
        &mut self,
        cf: &mut ClassFileBuilder,
        sig: &MethodSig,
    ) -> Result<CodeAttr, CodegenError> {
        let receiver_offset = usize::from(sig.has_receiver);
        let mut cb = CodeBuilder::new();
        let mut bindings = FastMap::default();
        let mut parameter_slots = Vec::new();
        let mut next_slot = 0;
        for (index, info) in sig.params.iter().enumerate() {
            let name = if index < receiver_offset {
                "this"
            } else {
                &sig.param_names[index - receiver_offset]
            };
            bindings.insert(
                name.to_owned(),
                LocalVar {
                    slot: next_slot,
                    info: info.clone(), cell: false
                },
            );
            parameter_slots.push(next_slot);
            next_slot += info.jvm.slots();
        }
        let mask_base = next_slot;
        next_slot += sig.param_names.len().div_ceil(32) as u16;
        let mut max_locals = next_slot;
        let mut locals = vec![bindings];
        let mut loop_stack = Vec::new();
        let mut finally_stack = Vec::new();
        let mut mg = MethodGen {
            compiler: self,
            cf,
            cb: &mut cb,
            locals: &mut locals,
            next_slot: &mut next_slot,
            max_locals: &mut max_locals,
            loop_stack: &mut loop_stack,
            finally_stack: &mut finally_stack,
            local_fns: FastMap::default(),
            this_internal: None,
            ret_info: &sig.ret,
            tail_call: None,
        };
        for (index, &default) in sig.param_defaults.iter().enumerate() {
            let Some(default) = default else { continue };
            let parameter = index + receiver_offset;
            let want = &sig.params[parameter];
            mg.cb
                .emit_load(JvmType::Int, mask_base + (index / 32) as u16);
            mg.cb
                .emit_push_int(&mut mg.cf.cp, (1i32 << (index % 32)) as i64);
            mg.cb.emit_u8(op::IAND);
            let supplied = mg.cb.emit_branch(op::IFEQ);
            let got = mg.emit_arg_with_expected(default, want)?;
            if !got.is_never {
                mg.coerce_to(&got, want);
                mg.cb.emit_store(want.jvm, parameter_slots[parameter]);
            }
            mg.cb.patch_branch(supplied);
        }
        let owner = sig.owner_internal.as_deref().unwrap_or(&mg.compiler.main_internal);
        let constructor = sig.name == "<init>";
        if constructor {
            let class = mg.cf.cp.add_class(owner);
            mg.cb.emit_op_u16(op::NEW, class);
            mg.cb.emit_u8(op::DUP);
        }
        for (info, slot) in sig.params.iter().zip(parameter_slots) {
            mg.cb.emit_load(info.jvm, slot);
        }
        let method = mg.cf.cp.add_methodref(owner, &sig.name, &sig.desc);
        mg.cb.emit_op_u16(if constructor { op::INVOKESPECIAL } else { op::INVOKESTATIC }, method);
        mg.cb.emit_return(sig.ret.jvm);
        Ok(cb.finish(64, max_locals.max(4)))
    }

    fn compile_function_body(
        &mut self,
        cf: &mut ClassFileBuilder,
        f: &FunctionDecl,
        this_internal: Option<&str>,
        sig: &MethodSig,
        backing_field_name: Option<&str>,
    ) -> Result<CodeAttr, CodegenError> {
        let mut cb = CodeBuilder::new();
        let mut locals = vec![FastMap::default()];
        let mut next_slot = 0u16;
        if let Some(ti) = this_internal {
            locals[0].insert(
                "this".to_string(),
                LocalVar {
                    slot: 0,
                    info: TypeInfo::reference(ti), cell: false
                },
            );
            next_slot = 1;
        }
        let fname = self.file.str(f.name.name);
        let param_offset = if this_internal.is_none() && sig.has_receiver {
            let recv_info = sig
                .params
                .first()
                .cloned()
                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
            let slots = recv_info.jvm.slots().max(1);
            locals[0].insert(
                "this".to_string(),
                LocalVar {
                    slot: 0,
                    info: recv_info, cell: false
                },
            );
            next_slot = slots;
            1usize
        } else {
            if this_internal.is_none() && fname == "main" && f.params.is_empty() {
                locals[0].insert(
                    "$args".to_string(),
                    LocalVar {
                        slot: 0,
                        info: TypeInfo::array_of(JvmType::Ref), cell: false
                    },
                );
                next_slot = 1;
            }
            0usize
        };
        let fparams = self.file.params(f.params);
        if !fparams.is_empty() {
            for (i, p) in fparams.iter().enumerate() {
                let pinfo = sig
                    .params
                    .get(i + param_offset)
                    .cloned()
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                let slot = next_slot;
                next_slot += pinfo.jvm.slots().max(1);
                locals[0].insert(
                    self.file.str(p.name.name).to_string(),
                    LocalVar { slot, info: pinfo, cell: false },
                );
            }
        } else {
            // Synthetic setter parameters when `f.params` is empty but `sig.param_names` has params
            for (i, pname) in sig.param_names.iter().enumerate() {
                let pinfo = sig
                    .params
                    .get(i + param_offset)
                    .cloned()
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                let slot = next_slot;
                next_slot += pinfo.jvm.slots().max(1);
                locals[0].insert(pname.clone(), LocalVar { slot, info: pinfo, cell: false });
            }
        }

        if !fparams.is_empty() {
            for (index, name) in sig.param_names.iter().enumerate().skip(fparams.len()) {
                if let Some(info) = sig.params.get(index + param_offset) {
                    locals[0].insert(name.clone(), LocalVar { slot: next_slot, info: info.clone(), cell: false });
                    next_slot += info.jvm.slots();
                }
            }
        }

        if let Some(captures) = this_internal.and_then(|owner| self.anonymous_captures.get(owner)) {
            let owner = this_internal.unwrap();
            for (index, (name, captured)) in captures.iter().enumerate() {
                if locals[0].contains_key(name) {
                    continue;
                }
                let slot = next_slot;
                next_slot += captured.storage_jvm().slots();
                cb.emit_load(JvmType::Ref, 0);
                let field = cf.cp.add_fieldref(owner, &format!("cap${index}"), captured.storage_desc());
                cb.emit_op_u16(op::GETFIELD, field);
                cb.emit_store(captured.storage_jvm(), slot);
                locals[0].insert(name.clone(), LocalVar { slot, info: captured.info.clone(), cell: captured.cell });
            }
        }

        // Bind Kotlin `field` backing identifier inside custom property getter/setter
        if let Some(bf_name) = backing_field_name {
            let bf_info = if let Some(ti) = this_internal {
                self.find_class_field(ti, bf_name)
                    .map(|(_, fs)| fs.info)
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"))
            } else {
                self.top_props
                    .get(bf_name)
                    .map(|fs| fs.info.clone())
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"))
            };
            // Load backing field into local `field` (for getter/setter reads; writes handled cleanly too)
            let slot = next_slot;
            next_slot += bf_info.jvm.slots().max(1);
            if let Some(ti) = this_internal {
                cb.emit_load(JvmType::Ref, 0);
                let fr = cf.cp.add_fieldref(ti, bf_name, &bf_info.desc);
                cb.emit_op_u16(op::GETFIELD, fr);
            } else {
                let fr = cf.cp.add_fieldref(&self.main_internal, bf_name, &bf_info.desc);
                cb.emit_op_u16(op::GETSTATIC, fr);
            }
            cb.emit_store(bf_info.jvm, slot);
            locals[0].insert("field".to_string(), LocalVar { slot, info: bf_info, cell: false });
        }

        let tail_call = if fname != "main"
            && is_tailrec_function(self.file, f)
            && (this_internal.is_none() || f.receiver_type.is_none())
        {
            Some(TailCallTarget {
                signature: sig,
                entry: cb.pc(),
                first_parameter_slot: u16::from(this_internal.is_some())
                    + sig.params[..param_offset].iter().map(|param| param.jvm.slots()).sum::<u16>(),
                parameter_count: fparams.len(),
            })
        } else {
            None
        };
        let mut max_locals = next_slot.max(4);
        let mut loop_stack = Vec::new();
        let mut finally_stack = Vec::new();
        let mut mg = MethodGen {
            compiler: self,
            cf,
            cb: &mut cb,
            locals: &mut locals,
            next_slot: &mut next_slot,
            max_locals: &mut max_locals,
            loop_stack: &mut loop_stack,
            finally_stack: &mut finally_stack,
            local_fns: FastMap::default(),
            this_internal: this_internal.map(str::to_string),
            ret_info: &sig.ret,
            tail_call,
        };

        match f.body {
            Some(FunctionBody::Block(bid)) => {
                // In Kotlin, block-bodied functions always use explicit `return`, EXCEPT when returning Unit!
                let _ = mg.emit_block_in_position(bid, false, sig.ret.jvm == JvmType::Void)?;
            }
            Some(FunctionBody::Expr(eid)) => {
                let got = mg.emit_expr_in_position(eid, true, true)?;
                if !got.is_never {
                    if sig.ret.jvm == JvmType::Void {
                        mg.emit_pop(&got);
                        mg.cb.emit_u8(op::RETURN);
                    } else {
                        mg.coerce_to(&got, &sig.ret);
                        mg.cb.emit_return(sig.ret.jvm);
                    }
                }
            }
            None => {
                mg.cb.emit_u8(op::RETURN);
            }
        }

        // Write back `field` if this was a custom setter
        if let Some(bf_name) = backing_field_name {
            if sig.ret.jvm == JvmType::Void {
                if let Some(lv) = locals[0].get("field").cloned() {
                    if let Some(ti) = this_internal {
                        cb.emit_load(JvmType::Ref, 0);
                        cb.emit_load(lv.info.jvm, lv.slot);
                        let fr = cf.cp.add_fieldref(ti, bf_name, &lv.info.desc);
                        cb.emit_op_u16(op::PUTFIELD, fr);
                    } else {
                        cb.emit_load(lv.info.jvm, lv.slot);
                        let fr = cf.cp.add_fieldref(&self.main_internal, bf_name, &lv.info.desc);
                        cb.emit_op_u16(op::PUTSTATIC, fr);
                    }
                }
            }
        }

        // Ensure valid return instruction at end of reachable code AND after any branch target pointing to code.len()!
        let needs_tail_ret = cb.code.is_empty()
            || !cb.last_was_terminator
            || cb.max_branch_target >= cb.pc();
        if needs_tail_ret {
            if sig.ret.jvm == JvmType::Void {
                cb.emit_u8(op::RETURN);
            } else {
                match sig.ret.jvm {
                    JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                        cb.emit_u8(op::ICONST_0);
                        cb.emit_u8(op::IRETURN);
                    }
                    JvmType::Long => {
                        cb.emit_u8(op::LCONST_0);
                        cb.emit_u8(op::LRETURN);
                    }
                    JvmType::Float => {
                        cb.emit_u8(op::FCONST_0);
                        cb.emit_u8(op::FRETURN);
                    }
                    JvmType::Double => {
                        cb.emit_u8(op::DCONST_0);
                        cb.emit_u8(op::DRETURN);
                    }
                    _ => {
                        cb.emit_u8(op::ACONST_NULL);
                        cb.emit_u8(op::ARETURN);
                    }
                }
            }
        }

        Ok(cb.finish(64, max_locals.max(4)))
    }
}

#[derive(Clone, Copy)]
struct TailCallTarget<'a> {
    signature: &'a MethodSig,
    entry: usize,
    first_parameter_slot: u16,
    parameter_count: usize,
}

#[derive(Clone, Copy)]
enum TailReceiver {
    Implicit,
    DispatchOnStack,
    ExtensionOnStack,
}

fn is_tailrec_function(file: &KtFile<'_>, function: &FunctionDecl) -> bool {
    let modifiers = file.modifiers(function.modifiers);
    modifiers.iter().any(|modifier| modifier.kind == TokenKind::Tailrec)
        && !modifiers.iter().any(|modifier| {
            matches!(modifier.kind, TokenKind::Open | TokenKind::Abstract | TokenKind::Override)
        })
}

struct MethodGen<'c, 'a, 'm> {
    compiler: &'c mut JvmCompiler<'a>,
    cf: &'m mut ClassFileBuilder,
    cb: &'m mut CodeBuilder,
    locals: &'m mut Vec<FastMap<String, LocalVar>>,
    next_slot: &'m mut u16,
    max_locals: &'m mut u16,
    loop_stack: &'m mut Vec<LoopTarget>,
    finally_stack: &'m mut Vec<BlockId>,
    local_fns: FastMap<String, (MethodSig, Vec<(String, LocalVar)>)>,
    this_internal: Option<String>,
    ret_info: &'m TypeInfo,
    tail_call: Option<TailCallTarget<'m>>,
}

impl<'c, 'a, 'm> MethodGen<'c, 'a, 'm> {
    fn alloc_local(&mut self, name: &str, info: TypeInfo) -> u16 {
        let slot = *self.next_slot;
        *self.next_slot += info.jvm.slots().max(1);
        *self.max_locals = (*self.max_locals).max(*self.next_slot);
        if let Some(scope) = self.locals.last_mut() {
            scope.insert(
                name.to_string(),
                LocalVar {
                    slot,
                    info: info.clone(), cell: false
                },
            );
        }
        slot
    }

    fn load_local(&mut self, local: &LocalVar) {
        self.cb.emit_load(local.storage_jvm(), local.slot);
        if local.cell {
            self.cb.emit_u8(op::ICONST_0);
            self.cb.emit_u8(op::AALOAD);
            if local.info.jvm == JvmType::Ref && local.info.desc != "Ljava/lang/Object;" {
                let name = local.info.internal_class.as_deref().unwrap_or(&local.info.desc);
                let class = self.cf.cp.add_class(name);
                self.cb.emit_op_u16(op::CHECKCAST, class);
            } else {
                self.coerce_to(&TypeInfo::reference("java/lang/Object"), &local.info);
            }
        }
    }

    fn store_local(&mut self, local: &LocalVar) {
        if local.cell {
            let _ = self.emit_box(&local.info);
            self.cb.emit_load(JvmType::Ref, local.slot);
            self.cb.emit_u8(op::SWAP);
            self.cb.emit_u8(op::ICONST_0);
            self.cb.emit_u8(op::SWAP);
            self.cb.emit_u8(op::AASTORE);
        } else {
            self.cb.emit_store(local.info.jvm, local.slot);
        }
    }

    fn needs_shared_local(&self, property: &PropertyDecl, name: &str) -> bool {
        if !property.is_var {
            return false;
        }
        let file = self.compiler.file;
        let uses: Vec<_> = file.pools.exprs.iter().filter_map(|expr| match expr {
            Expr::Ident(id) if id.span.start >= property.span.end && file.str(id.name) == name => Some(id.span),
            _ => None,
        }).collect();
        file.pools.exprs.iter().any(|expr| match expr {
            Expr::Lambda { span, .. } | Expr::AnonymousFun { span, .. } | Expr::ObjectLiteral { span, .. }
                if span.start >= property.span.end =>
            {
                uses.iter().any(|usage| usage.start >= span.start && usage.end <= span.end)
            }
            _ => false,
        })
    }

    fn store_property_local(&mut self, property: &PropertyDecl, name: &str, info: TypeInfo) {
        if !self.needs_shared_local(property, name) {
            let slot = self.alloc_local(name, info.clone());
            self.cb.emit_store(info.jvm, slot);
            return;
        }
        let slot = self.alloc_temp(TypeInfo::array_of(JvmType::Ref));
        let object = self.cf.cp.add_class("java/lang/Object");
        self.cb.emit_u8(op::ICONST_1);
        self.cb.emit_op_u16(op::ANEWARRAY, object);
        self.cb.emit_store(JvmType::Ref, slot);
        let local = LocalVar { slot, info, cell: true };
        self.store_local(&local);
        if let Some(scope) = self.locals.last_mut() {
            scope.insert(name.to_owned(), local);
        }
    }

    fn alloc_temp(&mut self, info: TypeInfo) -> u16 {
        let slot = *self.next_slot;
        *self.next_slot += info.jvm.slots().max(1);
        *self.max_locals = (*self.max_locals).max(*self.next_slot);
        slot
    }

    fn find_local(&self, name: &str) -> Option<LocalVar> {
        for scope in self.locals.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn emit_load_this(&mut self) {
        if let Some(lv) = self.find_local("this") {
            self.load_local(&lv);
        } else {
            self.cb.emit_load(JvmType::Ref, 0);
        }
    }

    fn guess_expr_type(&self, eid: ExprId) -> TypeInfo {
        if let Expr::Call { callee, .. } = *self.compiler.file.expr(eid) {
            if let Expr::Ident(id) = *self.compiler.file.expr(callee) {
                let name = self.compiler.file.str(id.name);
                if let Some((lsig, _)) = self.local_fns.get(name) {
                    return lsig.ret.clone();
                }
            }
        }
        self.compiler
            .guess_expr_type_with_ctx(eid, self.locals, self.this_internal.as_deref(), 0)
    }

    fn emit_arg_with_expected(&mut self, arg_e: ExprId, want: &TypeInfo) -> Result<TypeInfo, CodegenError> {
        if let Some(ref iface_int) = want.internal_class {
            if let Some(sam) = self.compiler.find_sam_method(iface_int) {
                match *self.compiler.file.expr(arg_e) {
                    Expr::Lambda { params, body, .. } => {
                        return self.emit_lambda_object_sam(params, body, Some((iface_int.clone(), sam)));
                    }
                    Expr::Labeled { expr: inner, .. } => {
                        if let Expr::Lambda { params, body, .. } = *self.compiler.file.expr(inner) {
                            return self.emit_lambda_object_sam(params, body, Some((iface_int.clone(), sam)));
                        }
                    }
                    _ => {}
                }
            }
        }
        self.emit_expr(arg_e)
    }

    fn emit_pop(&mut self, ti: &TypeInfo) {
        if ti.is_never {
            return;
        }
        match ti.jvm.slots() {
            0 => {}
            1 => self.cb.emit_u8(op::POP),
            2 => self.cb.emit_u8(op::POP2),
            _ => {}
        }
    }

    fn emit_default_zero(&mut self, ti: &TypeInfo) {
        match ti.jvm {
            JvmType::Void => {}
            JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                self.cb.emit_u8(op::ICONST_0);
            }
            JvmType::Long => self.cb.emit_u8(op::LCONST_0),
            JvmType::Float => self.cb.emit_u8(op::FCONST_0),
            JvmType::Double => self.cb.emit_u8(op::DCONST_0),
            JvmType::Ref => self.cb.emit_u8(op::ACONST_NULL),
        }
    }

    fn emit_box(&mut self, ti: &TypeInfo) -> TypeInfo {
        if ti.is_never {
            return ti.clone();
        }
        match ti.jvm {
            JvmType::Int => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Integer", "valueOf", "(I)Ljava/lang/Integer;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Integer")
            }
            JvmType::Byte => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Byte", "valueOf", "(B)Ljava/lang/Byte;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Byte")
            }
            JvmType::Short => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Short", "valueOf", "(S)Ljava/lang/Short;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Short")
            }
            JvmType::Char => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Character", "valueOf", "(C)Ljava/lang/Character;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Character")
            }
            JvmType::Long => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Long", "valueOf", "(J)Ljava/lang/Long;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Long")
            }
            JvmType::Float => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Float", "valueOf", "(F)Ljava/lang/Float;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Float")
            }
            JvmType::Double => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Double", "valueOf", "(D)Ljava/lang/Double;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Double")
            }
            JvmType::Boolean => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Boolean", "valueOf", "(Z)Ljava/lang/Boolean;");
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                TypeInfo::reference("java/lang/Boolean")
            }
            JvmType::Void => {
                let field = self.cf.cp.add_fieldref("kotlin/Unit", "INSTANCE", "Lkotlin/Unit;");
                self.cb.emit_op_u16(op::GETSTATIC, field);
                TypeInfo::reference("kotlin/Unit")
            }
            JvmType::Ref => ti.clone(),
        }
    }

    fn coerce_to(&mut self, got: &TypeInfo, want: &TypeInfo) {
        if got.is_never {
            return;
        }
        if got.jvm == want.jvm && got.nullable_prim == want.nullable_prim {
            if got.jvm == JvmType::Ref && got.desc != want.desc {
                if let Some(ref want_cls) = want.internal_class {
                    if want_cls != "java/lang/Object"
                        && got.internal_class.as_deref() == Some("java/lang/Object")
                    {
                        let c = self.cf.cp.add_class(want_cls);
                        self.cb.emit_op_u16(op::CHECKCAST, c);
                    }
                } else if want.array_elem.is_some() && got.array_elem.is_none() {
                    let c = self.cf.cp.add_class(&want.desc);
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                }
            }
            return;
        }
        if want.jvm == JvmType::Void {
            self.emit_pop(got);
            return;
        }
        if got.jvm == JvmType::Void {
            if matches!(want.internal_class.as_deref(), Some("java/lang/Object" | "kotlin/Unit")) {
                let _ = self.emit_box(got);
            } else {
                self.emit_default_zero(want);
            }
            return;
        }
        if want.jvm == JvmType::Ref && got.jvm != JvmType::Ref {
            let boxed = self.emit_box(got);
            if let Some(ref want_cls) = want.internal_class {
                if want_cls != "java/lang/Object"
                    && want_cls != "java/lang/Number"
                    && want_cls != "java/lang/Comparable"
                    && boxed.internal_class.as_deref() != Some(want_cls.as_str())
                {
                    // e.g. Int -> Long? (box to Long instead of Integer)
                    if want_cls == "java/lang/Long" && got.jvm != JvmType::Long {
                        let m = self.cf.cp.add_methodref("java/lang/Number", "longValue", "()J");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        let m2 = self.cf.cp.add_methodref("java/lang/Long", "valueOf", "(J)Ljava/lang/Long;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m2);
                    } else if want_cls == "java/lang/Double" && got.jvm != JvmType::Double {
                        let m = self.cf.cp.add_methodref("java/lang/Number", "doubleValue", "()D");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        let m2 = self.cf.cp.add_methodref("java/lang/Double", "valueOf", "(D)Ljava/lang/Double;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m2);
                    } else if want_cls == "java/lang/Float" && got.jvm != JvmType::Float {
                        let m = self.cf.cp.add_methodref("java/lang/Number", "floatValue", "()F");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        let m2 = self.cf.cp.add_methodref("java/lang/Float", "valueOf", "(F)Ljava/lang/Float;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m2);
                    } else if want_cls == "java/lang/String" {
                        let m = self.cf.cp.add_methodref(
                            "java/lang/String",
                            "valueOf",
                            "(Ljava/lang/Object;)Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                    }
                }
            }
            return;
        }
        if got.jvm == JvmType::Ref && want.jvm != JvmType::Ref {
            match want.jvm {
                JvmType::Int => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "intValue", "()I");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Byte => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "byteValue", "()B");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Short => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "shortValue", "()S");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Char => {
                    let c = self.cf.cp.add_class("java/lang/Character");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Character", "charValue", "()C");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Long => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "longValue", "()J");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Float => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "floatValue", "()F");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Double => {
                    let c = self.cf.cp.add_class("java/lang/Number");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Number", "doubleValue", "()D");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                JvmType::Boolean => {
                    let c = self.cf.cp.add_class("java/lang/Boolean");
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    let m = self.cf.cp.add_methodref("java/lang/Boolean", "booleanValue", "()Z");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                _ => {}
            }
            return;
        }
        match (got.jvm, want.jvm) {
            (JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char, JvmType::Long) => {
                self.cb.emit_u8(op::I2L)
            }
            (JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char, JvmType::Float) => {
                self.cb.emit_u8(op::I2F)
            }
            (JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char, JvmType::Double) => {
                self.cb.emit_u8(op::I2D)
            }
            (JvmType::Long, JvmType::Int) => self.cb.emit_u8(op::L2I),
            (JvmType::Long, JvmType::Byte) => {
                self.cb.emit_u8(op::L2I);
                self.cb.emit_u8(op::I2B);
            }
            (JvmType::Long, JvmType::Short) => {
                self.cb.emit_u8(op::L2I);
                self.cb.emit_u8(op::I2S);
            }
            (JvmType::Long, JvmType::Char) => {
                self.cb.emit_u8(op::L2I);
                self.cb.emit_u8(op::I2C);
            }
            (JvmType::Long, JvmType::Float) => self.cb.emit_u8(op::L2F),
            (JvmType::Long, JvmType::Double) => self.cb.emit_u8(op::L2D),
            (JvmType::Float, JvmType::Int) => self.cb.emit_u8(op::F2I),
            (JvmType::Float, JvmType::Long) => self.cb.emit_u8(op::F2L),
            (JvmType::Float, JvmType::Double) => self.cb.emit_u8(op::F2D),
            (JvmType::Float, JvmType::Byte) => {
                self.cb.emit_u8(op::F2I);
                self.cb.emit_u8(op::I2B);
            }
            (JvmType::Float, JvmType::Short) => {
                self.cb.emit_u8(op::F2I);
                self.cb.emit_u8(op::I2S);
            }
            (JvmType::Double, JvmType::Int) => self.cb.emit_u8(op::D2I),
            (JvmType::Double, JvmType::Long) => self.cb.emit_u8(op::D2L),
            (JvmType::Double, JvmType::Float) => self.cb.emit_u8(op::D2F),
            (JvmType::Double, JvmType::Byte) => {
                self.cb.emit_u8(op::D2I);
                self.cb.emit_u8(op::I2B);
            }
            (JvmType::Double, JvmType::Short) => {
                self.cb.emit_u8(op::D2I);
                self.cb.emit_u8(op::I2S);
            }
            (JvmType::Int | JvmType::Short | JvmType::Char, JvmType::Byte) => {
                self.cb.emit_u8(op::I2B)
            }
            (JvmType::Int | JvmType::Byte | JvmType::Char, JvmType::Short) => {
                self.cb.emit_u8(op::I2S)
            }
            (JvmType::Int | JvmType::Byte | JvmType::Short, JvmType::Char) => {
                self.cb.emit_u8(op::I2C)
            }
            _ => {}
        }
    }

    fn emit_tail_call(
        &mut self,
        signature: &MethodSig,
        args: &[ValueArgument],
        trailing_lambda: Option<ExprId>,
        receiver: TailReceiver,
    ) -> Result<bool, CodegenError> {
        let Some(target) = self.tail_call else {
            return Ok(false);
        };
        if signature.name != target.signature.name
            || signature.desc != target.signature.desc
            || signature.owner_internal != target.signature.owner_internal
        {
            return Ok(false);
        }
        if matches!(receiver, TailReceiver::ExtensionOnStack)
            && args.len() + usize::from(trailing_lambda.is_some()) < target.parameter_count
            && signature.param_defaults.iter().any(Option::is_some)
        {
            // Default expressions can use the new receiver. The ordinary call
            // path still owns evaluation until receiver-aware defaults are lowered.
            return Ok(false);
        }

        let receiver_offset = usize::from(signature.has_receiver);
        let params = &signature.params[..receiver_offset + target.parameter_count];
        if matches!(receiver, TailReceiver::DispatchOnStack) {
            self.cb.emit_u8(op::POP);
        }
        self.emit_ordered_args(
            args,
            trailing_lambda,
            params,
            &signature.param_names[..target.parameter_count],
            &signature.param_defaults[..target.parameter_count],
            signature.vararg_idx,
            receiver_offset,
        )?;
        // All arguments use the previous iteration's parameters. Only overwrite
        // the parameter slots after all argument values are on the stack.
        let params = &params[receiver_offset..];
        let mut slot = target.first_parameter_slot
            + params.iter().map(|param| param.jvm.slots()).sum::<u16>();
        for param in params.iter().rev() {
            slot -= param.jvm.slots();
            self.cb.emit_store(param.jvm, slot);
        }
        if matches!(receiver, TailReceiver::ExtensionOnStack) {
            self.cb.emit_store(signature.params[0].jvm, 0);
        }
        self.cb.emit_goto_w(target.entry);
        Ok(true)
    }

    fn is_current_dispatch_receiver(&self, receiver: ExprId) -> bool {
        let Some(owner) = self.this_internal.as_deref() else {
            return false;
        };
        match *self.compiler.file.expr(self.unwrap_parens(receiver)) {
            Expr::This { label, .. } => label.is_none_or(|label| {
                owner.rsplit(['/', '$']).next() == Some(self.compiler.file.str(label.name))
            }),
            Expr::Ident(ident) => {
                let name = self.compiler.file.str(ident.name);
                self.find_local(name).is_none()
                    && self.compiler.classes.get(name).is_some_and(|class| {
                        class.kind == ClassKind::Object && class.internal_name == owner
                    })
            }
            _ => false,
        }
    }

    fn linked_argument_masks(
        &self,
        signature: &MethodSig,
        args: &[ValueArgument],
        trailing_lambda: Option<ExprId>,
    ) -> Result<Vec<i32>, CodegenError> {
        let mut masks = vec![0i32; signature.param_names.len().div_ceil(32)];
        if let Some(defaults) = &signature.linked_defaults {
            let mut supplied = vec![false; defaults.len()];
            let mut positional = 0;
            for arg in args {
                let index = if let Some(name) = arg.name {
                    let name = self.compiler.file.str(name.name);
                    signature
                        .param_names
                        .iter()
                        .position(|parameter| parameter == name)
                } else {
                    while positional < supplied.len() && supplied[positional] {
                        positional += 1;
                    }
                    Some(positional)
                };
                if let Some(index) = index.filter(|&index| index < supplied.len()) {
                    supplied[index] = true;
                    if signature.vararg_idx != Some(index) {
                        positional = index + 1;
                    }
                }
            }
            if trailing_lambda.is_some() {
                if let Some(last) = supplied.last_mut() {
                    *last = true;
                }
            }
            for (index, (&supplied, &has_default)) in supplied.iter().zip(defaults).enumerate() {
                if supplied || signature.vararg_idx == Some(index) {
                    continue;
                }
                if !has_default || signature.vararg_idx.is_some() {
                    return Err(CodegenError {
                        message: format!(
                            "Cannot bind argument '{}' for {}",
                            signature.param_names[index], signature.name
                        ),
                    });
                }
                masks[index / 32] |= 1 << (index % 32);
            }
        }
        Ok(masks)
    }

    fn emit_primary_constructor(
        &mut self,
        class: &ClassMeta,
        args: &[ValueArgument],
        trailing_lambda: Option<ExprId>,
    ) -> Result<TypeInfo, CodegenError> {
        let signature = class.constructor_signature();
        let masks = self.linked_argument_masks(&signature, args, trailing_lambda)?;
        let use_defaults = masks.iter().any(|&mask| mask != 0);
        if !use_defaults {
            let index = self.cf.cp.add_class(&class.internal_name);
            self.cb.emit_op_u16(op::NEW, index);
            self.cb.emit_u8(op::DUP);
        }
        self.emit_ordered_args(args, trailing_lambda, &signature.params, &signature.param_names,
            &signature.param_defaults, signature.vararg_idx, 0)?;
        if use_defaults {
            for mask in masks {
                self.cb.emit_push_int(&mut self.cf.cp, i64::from(mask));
            }
            let factory = self.cf.cp.add_methodref(&class.internal_name, &signature.default_name(),
                &signature.default_desc());
            self.cb.emit_op_u16(op::INVOKESTATIC, factory);
        } else {
            let init = self.cf.cp.add_methodref(&class.internal_name, "<init>", &class.ctor_desc);
            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        }
        Ok(signature.ret)
    }

    fn emit_top_level_invocation(
        &mut self,
        signature: &MethodSig,
        args: &[ValueArgument],
        trailing_lambda: Option<ExprId>,
        type_args: TypeSlice,
    ) -> Result<(), CodegenError> {
        let receiver_offset = usize::from(signature.has_receiver);
        let masks = self.linked_argument_masks(signature, args, trailing_lambda)?;
        self.emit_ordered_args(
            args,
            trailing_lambda,
            &signature.params,
            &signature.param_names,
            &signature.param_defaults,
            signature.vararg_idx,
            receiver_offset,
        )?;
        let owner = signature
            .owner_internal
            .as_deref()
            .unwrap_or(&self.compiler.main_internal).to_owned();
        let reflected_args = self.compiler.file.type_ids(type_args);
        let infer = reflected_args.is_empty()
            && signature.reflected_parameters.len() == 1
            && signature.reflected_parameters[0].is_some()
            && signature.param_names.len() == 1
            && args.len() == 1 && trailing_lambda.is_none();
        let specialized = signature.reified_signature().filter(|_| {
            reflected_args.len() == signature.reflected_parameters.len() || infer
        });
        if specialized.is_some() {
            if infer {
                let typ = self.guess_expr_type(args[0].value);
                self.emit_inferred_reflected_type(&typ);
            } else {
                let arguments: Vec<_> = reflected_args.iter().zip(&signature.reflected_parameters)
                    .filter_map(|(&arg, name)| name.as_ref().map(|_| arg)).collect();
                for argument in arguments {
                    self.emit_reflected_type(argument, false, 0)?;
                }
            }
        }
        let method_signature = specialized.as_ref().unwrap_or(signature);
        let method = if masks.iter().any(|&mask| mask != 0) {
            for &mask in &masks {
                self.cb.emit_push_int(&mut self.cf.cp, i64::from(mask));
            }
            for _ in masks.len()..method_signature.param_names.len().div_ceil(32) {
                self.cb.emit_u8(op::ICONST_0);
            }
            self.cf.cp.add_methodref(&owner, &method_signature.default_name(), &method_signature.default_desc())
        } else {
            self.cf.cp.add_methodref(&owner, &method_signature.name, &method_signature.desc)
        };
        self.cb.emit_op_u16(op::INVOKESTATIC, method);
        Ok(())
    }

    fn emit_ordered_args(
        &mut self,
        args: &[ValueArgument],
        trailing_lambda: Option<ExprId>,
        param_types: &[TypeInfo],
        param_names: &[String],
        param_defaults: &[Option<ExprId>],
        vararg_idx: Option<usize>,
        recv_offset: usize,
    ) -> Result<(), CodegenError> {
        let num_params = param_types.len().saturating_sub(recv_offset);
        // Handle vararg packing if present
        if let Some(vidx) = vararg_idx {
            let mut arg_pos = 0usize;
            for pi in 0..num_params {
                let want = &param_types[pi + recv_offset];
                if pi == vidx {
                    // Check if single spread arg `*arr`
                    let remaining = args.len().saturating_sub(arg_pos);
                    if remaining == 1 && args[arg_pos].is_spread {
                        let got = self.emit_expr(args[arg_pos].value)?;
                        self.coerce_to(&got, want);
                        arg_pos += 1;
                    } else {
                        let elem = want.array_elem.unwrap_or(JvmType::Ref);
                        self.emit_new_array_with_elems(elem, &args[arg_pos..])?;
                        arg_pos = args.len();
                    }
                } else if arg_pos < args.len() {
                    let got = self.emit_arg_with_expected(args[arg_pos].value, want)?;
                    self.coerce_to(&got, want);
                    arg_pos += 1;
                } else if pi + 1 == num_params && trailing_lambda.is_some() {
                    let li = self.emit_arg_with_expected(trailing_lambda.unwrap(), want)?;
                    self.coerce_to(&li, want);
                } else if let Some(def_e) = param_defaults.get(pi).copied().flatten() {
                    let got = self.emit_expr(def_e)?;
                    self.coerce_to(&got, want);
                } else {
                    self.emit_default_zero(want);
                }
            }
            return Ok(());
        }

        if trailing_lambda.is_none()
            && args.len() == num_params
            && args.iter().all(|arg| arg.name.is_none())
        {
            for (arg, want) in args.iter().zip(&param_types[recv_offset..]) {
                let got = self.emit_arg_with_expected(arg.value, want)?;
                self.coerce_to(&got, want);
            }
            return Ok(());
        }

        // Kotlin evaluates supplied arguments in source order, even for named
        // arguments. Defaults then evaluate in parameter order using those values.
        let mut slots = vec![None; num_params];
        let mut positional = 0;
        for arg in args {
            let index = if let Some(name) = arg.name {
                let name = self.compiler.file.str(name.name);
                param_names.iter().position(|param| param == name)
            } else {
                while positional < num_params && slots[positional].is_some() {
                    positional += 1;
                }
                let index = positional;
                positional += 1;
                Some(index)
            };
            if let Some(index) = index.filter(|&index| index < num_params) {
                let want = &param_types[index + recv_offset];
                slots[index] = Some(self.store_argument(arg.value, want)?);
            }
        }
        if let Some(lambda) = trailing_lambda {
            if let Some(last) = slots.last_mut().filter(|slot| slot.is_none()) {
                let want = &param_types[recv_offset + num_params - 1];
                *last = Some(self.store_argument(lambda, want)?);
            }
        }

        self.locals.push(FastMap::default());
        for (index, slot) in slots.iter_mut().enumerate() {
            let want = &param_types[index + recv_offset];
            let value_slot = if let Some(slot) = *slot {
                slot
            } else if let Some(default) = param_defaults.get(index).copied().flatten() {
                self.store_argument(default, want)?
            } else {
                let slot = self.alloc_temp(want.clone());
                self.emit_default_zero(want);
                self.cb.emit_store(want.jvm, slot);
                slot
            };
            *slot = Some(value_slot);
            if let Some(name) = param_names.get(index) {
                self.locals.last_mut().unwrap().insert(name.clone(), LocalVar {
                    slot: value_slot,
                    info: want.clone(), cell: false
                });
            }
        }
        self.locals.pop();
        for (slot, want) in slots.iter().zip(&param_types[recv_offset..]) {
            self.cb.emit_load(want.jvm, slot.unwrap());
        }
        Ok(())
    }

    fn store_argument(&mut self, expr: ExprId, want: &TypeInfo) -> Result<u16, CodegenError> {
        let got = self.emit_arg_with_expected(expr, want)?;
        self.coerce_to(&got, want);
        let slot = self.alloc_temp(want.clone());
        self.cb.emit_store(want.jvm, slot);
        Ok(slot)
    }

    fn emit_new_array_with_elems(
        &mut self,
        elem: JvmType,
        args: &[ValueArgument],
    ) -> Result<TypeInfo, CodegenError> {
        self.cb.emit_push_int(&mut self.cf.cp, args.len() as i64);
        match elem {
            JvmType::Boolean => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(4);
            }
            JvmType::Char => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(5);
            }
            JvmType::Float => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(6);
            }
            JvmType::Double => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(7);
            }
            JvmType::Byte => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(8);
            }
            JvmType::Short => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(9);
            }
            JvmType::Int => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(10);
            }
            JvmType::Long => {
                self.cb.emit_u8(op::NEWARRAY);
                self.cb.emit_u8(11);
            }
            _ => {
                let c = self.cf.cp.add_class("java/lang/Object");
                self.cb.emit_op_u16(op::ANEWARRAY, c);
            }
        }
        let elem_ti = match elem {
            JvmType::Boolean => TypeInfo::primitive(JvmType::Boolean, "Z"),
            JvmType::Char => TypeInfo::primitive(JvmType::Char, "C"),
            JvmType::Float => TypeInfo::primitive(JvmType::Float, "F"),
            JvmType::Double => TypeInfo::primitive(JvmType::Double, "D"),
            JvmType::Byte => TypeInfo::primitive(JvmType::Byte, "B"),
            JvmType::Short => TypeInfo::primitive(JvmType::Short, "S"),
            JvmType::Int => TypeInfo::primitive(JvmType::Int, "I"),
            JvmType::Long => TypeInfo::primitive(JvmType::Long, "J"),
            _ => TypeInfo::reference("java/lang/Object"),
        };
        let store_op = match elem {
            JvmType::Boolean | JvmType::Byte => op::BASTORE,
            JvmType::Char => op::CASTORE,
            JvmType::Short => op::SASTORE,
            JvmType::Int => op::IASTORE,
            JvmType::Long => op::LASTORE,
            JvmType::Float => op::FASTORE,
            JvmType::Double => op::DASTORE,
            _ => op::AASTORE,
        };
        for (i, a) in args.iter().enumerate() {
            self.cb.emit_u8(op::DUP);
            self.cb.emit_push_int(&mut self.cf.cp, i as i64);
            let ai = self.emit_expr(a.value)?;
            self.coerce_to(&ai, &elem_ti);
            self.cb.emit_u8(store_op);
        }
        Ok(TypeInfo::array_of(elem))
    }

    fn emit_block(&mut self, bid: BlockId, as_value: bool) -> Result<TypeInfo, CodegenError> {
        self.emit_block_in_position(bid, as_value, false)
    }

    fn emit_block_in_position(
        &mut self,
        bid: BlockId,
        as_value: bool,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        self.locals.push(FastMap::default());
        let stmts = self
            .compiler
            .file
            .stmts(self.compiler.file.block(bid).statements)
            .to_vec();
        let mut last_ty = TypeInfo::void();
        for (i, &stmt) in stmts.iter().enumerate() {
            let next = stmts.get(i + 1);
            let tail_before_return = self.tail_call.is_some()
                && self.ret_info.jvm == JvmType::Void
                && matches!(next, Some(Statement::Expr(eid)) if matches!(
                    self.compiler.file.expr(*eid), Expr::Return { value: None, label: None, .. }
                ));
            last_ty = self.emit_statement(
                stmt,
                as_value && next.is_none(),
                (tail_position && next.is_none()) || tail_before_return,
            )?;
            if last_ty.is_never {
                break;
            }
        }
        self.locals.pop();
        Ok(last_ty)
    }

    fn emit_statement(
        &mut self,
        stmt: Statement,
        keep_value: bool,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        match stmt {
            Statement::Declaration(did) => {
                match *self.compiler.file.decl(did) {
                    Declaration::Property(p) => {
                        if !p.destructuring_names.is_empty() {
                            // Destructuring `val (a, b) = expr` -> call `component1()`, `component2()`, ...
                            if let Some(init) = p.initializer {
                                let obj_ti = self.emit_expr(init)?;
                                let obj_slot = self.alloc_temp(obj_ti.clone());
                                self.cb.emit_store(obj_ti.jvm, obj_slot);
                                let names = self.compiler.file.idents(p.destructuring_names).to_vec();
                                for (idx, nm) in names.iter().enumerate() {
                                    let vname = self.compiler.file.str(nm.name).to_string();
                                    if vname == "_" {
                                        continue;
                                    }
                                    let comp_name = format!("component{}", idx + 1);
                                    self.cb.emit_load(obj_ti.jvm, obj_slot);
                                    let comp_ti = if let Some(ref cls_int) = obj_ti.internal_class {
                                        if let Some((owner, is_if, msig)) =
                                            self.compiler.find_class_method(cls_int, &comp_name, 0)
                                        {
                                            if is_if {
                                                let m = self.cf.cp.add_interface_methodref(
                                                    &owner,
                                                    &msig.name,
                                                    &msig.desc,
                                                );
                                                self.cb.emit_invoke_interface(m, 1);
                                            } else {
                                                let m = self.cf.cp.add_methodref(
                                                    &owner,
                                                    &msig.name,
                                                    &msig.desc,
                                                );
                                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                            }
                                            msig.ret
                                        } else if cls_int == "java/util/List" {
                                            self.cb.emit_push_int(&mut self.cf.cp, idx as i64);
                                            let m = self.cf.cp.add_interface_methodref(
                                                "java/util/List",
                                                "get",
                                                "(I)Ljava/lang/Object;",
                                            );
                                            self.cb.emit_invoke_interface(m, 2);
                                            TypeInfo::reference("java/lang/Object")
                                        } else if cls_int == "java/util/Map$Entry" {
                                            let mname = if idx == 0 { "getKey" } else { "getValue" };
                                            let m = self.cf.cp.add_interface_methodref(
                                                "java/util/Map$Entry",
                                                mname,
                                                "()Ljava/lang/Object;",
                                            );
                                            self.cb.emit_invoke_interface(m, 1);
                                            TypeInfo::reference("java/lang/Object")
                                        } else {
                                            self.cb.emit_u8(op::POP);
                                            self.cb.emit_u8(op::ACONST_NULL);
                                            TypeInfo::reference("java/lang/Object")
                                        }
                                    } else if let Some(elem_jvm) = obj_ti.array_elem {
                                        self.cb.emit_push_int(&mut self.cf.cp, idx as i64);
                                        self.emit_array_load(elem_jvm)
                                    } else {
                                        self.emit_pop(&obj_ti);
                                        self.cb.emit_u8(op::ACONST_NULL);
                                        TypeInfo::reference("java/lang/Object")
                                    };
                                    let sl = self.alloc_local(&vname, comp_ti.clone());
                                    self.cb.emit_store(comp_ti.jvm, sl);
                                }
                            }
                            return Ok(TypeInfo::void());
                        }
                        let pname = self.compiler.file.str(p.name.name).to_string();
                        let val_info = if let Some(init) = p.initializer {
                            self.emit_expr(init)?
                        } else if let Some(del) = p.delegate {
                            self.emit_expr(del)?
                        } else {
                            let decl_ti = p
                                .type_ref
                                .map(|t| self.compiler.type_ref_info(t))
                                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                            self.emit_default_zero(&decl_ti);
                            decl_ti
                        };
                        if val_info.is_never {
                            return Ok(TypeInfo::never());
                        }
                        let var_info = p
                            .type_ref
                            .map(|t| {
                                let mut ti = self.compiler.type_ref_info(t);
                                if val_info.array_elem.is_some() && ti.array_elem.is_none() {
                                    ti.array_elem = val_info.array_elem;
                                }
                                ti
                            })
                            .unwrap_or_else(|| {
                                if val_info.jvm == JvmType::Void {
                                    TypeInfo::reference("java/lang/Object")
                                } else {
                                    val_info.clone()
                                }
                            });
                        self.coerce_to(&val_info, &var_info);
                        self.store_property_local(&p, &pname, var_info);
                    }
                    Declaration::Function(f) => {
                        // Local function inside block! Compile into private static helper on MainKt!
                        self.compile_local_function(&f)?;
                    }
                    Declaration::Class(c) => {
                        // Local class inside block! Register & compile!
                        let cname = self.compiler.file.str(c.name.name).to_string();
                        self.compiler.register_class_skeleton(did, c, None);
                        self.compiler.populate_class_members(did, c, None);
                        self.compiler.compile_class_recursive(did, c, None)?;
                        let _ = cname;
                    }
                    Declaration::TypeAlias(ta) => {
                        let name = self.compiler.file.str(ta.name.name).to_string();
                        self.compiler.type_aliases.insert(name, ta.target);
                    }
                }
                Ok(TypeInfo::void())
            }
            Statement::Expr(eid) => {
                let got = self.emit_expr_in_position(eid, keep_value, tail_position)?;
                if got.is_never {
                    return Ok(TypeInfo::never());
                }
                if !keep_value {
                    self.emit_pop(&got);
                    Ok(TypeInfo::void())
                } else {
                    Ok(got)
                }
            }
            Statement::Assignment {
                target,
                op: tok_op,
                value,
                ..
            } => {
                self.emit_assignment(target, tok_op, value)?;
                Ok(TypeInfo::void())
            }
            Statement::For {
                label,
                variable,
                destructuring_names,
                iterable,
                body,
                ..
            } => {
                let lbl = label.map(|l| self.compiler.file.str(l.name).to_string());
                self.emit_for_loop(lbl, variable, destructuring_names, iterable, body)?;
                Ok(TypeInfo::void())
            }
            Statement::While {
                label,
                condition,
                body,
                ..
            } => {
                let lbl = label.map(|l| self.compiler.file.str(l.name).to_string());
                self.emit_while_loop(lbl, condition, body)?;
                Ok(TypeInfo::void())
            }
            Statement::DoWhile {
                label,
                body,
                condition,
                ..
            } => {
                let lbl = label.map(|l| self.compiler.file.str(l.name).to_string());
                let start_pc = self.cb.pc();
                self.loop_stack.push(LoopTarget {
                    label: lbl,
                    continue_pc: None,
                    continue_patches: Vec::new(),
                    break_patches: Vec::new(),
                });
                let bt = self.emit_expr_ctx(body, false)?;
                self.emit_pop(&bt);
                if let Some(l) = self.loop_stack.last_mut() {
                    let cpatches = std::mem::take(&mut l.continue_patches);
                    for p in cpatches {
                        self.cb.patch_branch(p);
                    }
                }
                let ct = self.emit_expr(condition)?;
                self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                self.cb.emit_branch_to(op::IFNE, start_pc);
                let l = self.loop_stack.pop().unwrap();
                for bp in l.break_patches {
                    self.cb.patch_branch(bp);
                }
                Ok(TypeInfo::void())
            }
        }
    }

    fn compile_local_function(&mut self, f: &FunctionDecl) -> Result<(), CodegenError> {
        let orig_name = self.compiler.file.str(f.name.name).to_string();
        let synth_id = self.compiler.lambda_counter;
        self.compiler.lambda_counter += 1;
        let synth_name = format!("local${synth_id}${orig_name}");

        self.compiler.push_type_params(f.type_params);
        let mut pnames = Vec::new();
        let mut ptypes = Vec::new();
        let mut pdefs = Vec::new();
        let mut vararg_idx = None;
        for (i, p) in self.compiler.file.params(f.params).iter().enumerate() {
            let mut ti = p
                .type_ref
                .map(|t| self.compiler.type_ref_info(t))
                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
            if p.is_vararg {
                vararg_idx = Some(i);
                ti = TypeInfo::array_of(if ti.is_primitive() { ti.jvm } else { JvmType::Ref });
            }
            pnames.push(self.compiler.file.str(p.name.name).to_string());
            ptypes.push(ti);
            pdefs.push(p.default_value);
        }

        // Collect captured outer locals referenced inside the local function body
        let mut captured: Vec<(String, LocalVar)> = Vec::new();
        let mut seen: FastMap<String, ()> = FastMap::default();
        for pn in &pnames {
            seen.insert(pn.clone(), ());
        }
        match f.body {
            Some(FunctionBody::Block(bid)) => self.walk_block_idents(bid, &mut seen, &mut captured),
            Some(FunctionBody::Expr(eid)) => self.walk_expr_idents(eid, &mut seen, &mut captured),
            None => {}
        }

        let mut all_params = ptypes.clone();
        let mut all_names = pnames.clone();
        let mut all_defs = pdefs.clone();
        for (cn, lv) in &captured {
            all_params.push(lv.storage_type());
            all_names.push(cn.clone());
            all_defs.push(None);
        }

        let ret = f
            .return_type
            .map(|t| self.compiler.type_ref_info(t))
            .or_else(|| match f.body {
                Some(FunctionBody::Expr(eid)) => Some(self.guess_expr_type(eid)),
                _ => None,
            })
            .unwrap_or_else(TypeInfo::void);
        let desc = JvmCompiler::build_desc(&all_params, &ret);
        let sig = MethodSig {
            name: synth_name.clone(),
            desc: desc.clone(),
            params: all_params.clone(),
            param_names: all_names.clone(),
            param_defaults: all_defs,
            linked_defaults: None,
            reflected_parameters: Vec::new(),
            vararg_idx,
            ret: ret.clone(),
            has_receiver: false,
            is_static: true,
            is_abstract: false,
            owner_internal: Some(self.compiler.main_internal.clone()),
        };

        // Register BEFORE compiling body so self-recursive local functions work!
        self.local_fns
            .insert(orig_name.clone(), (sig.clone(), captured.clone()));

        // Compile body into a helper ClassFileBuilder? No, compile directly using a temporary CodeBuilder on `self.cf` if we are in MainKt, or store in `extra_main_methods`!
        let mut helper_cb = CodeBuilder::new();
        let mut helper_locals = vec![FastMap::default()];
        let mut hslot = 0u16;
        for (index, (pn, pt)) in all_names.iter().zip(all_params.iter()).enumerate() {
            let mut local = LocalVar { slot: hslot, info: pt.clone(), cell: false };
            if let Some((_, captured)) = index.checked_sub(ptypes.len()).and_then(|index| captured.get(index)) {
                local.info = captured.info.clone();
                local.cell = captured.cell;
            }
            helper_locals[0].insert(pn.clone(), local);
            hslot += pt.jvm.slots().max(1);
        }
        let mut hmax = hslot.max(4);
        let mut hloops = Vec::new();
        let mut hfin = Vec::new();
        let mut hcf = ClassFileBuilder::new(&self.compiler.main_internal, "java/lang/Object", ACC_PUBLIC);
        // NOTE: Use self.cf directly when compiling inside MainKt so constant pool indices match!
        let is_in_main = self.this_internal.is_none();
        let target_cf: &mut ClassFileBuilder = if is_in_main { self.cf } else { &mut hcf };
        {
            let tail_call = (is_in_main && f.receiver_type.is_none()
                && is_tailrec_function(self.compiler.file, f)).then_some(TailCallTarget {
                signature: &sig,
                entry: helper_cb.pc(),
                first_parameter_slot: 0,
                parameter_count: ptypes.len(),
            });
            let mut hmg = MethodGen {
                compiler: self.compiler,
                cf: target_cf,
                cb: &mut helper_cb,
                locals: &mut helper_locals,
                next_slot: &mut hslot,
                max_locals: &mut hmax,
                loop_stack: &mut hloops,
                finally_stack: &mut hfin,
                local_fns: self.local_fns.clone(),
                this_internal: None,
                ret_info: &ret,
                tail_call,
            };
            match f.body {
                Some(FunctionBody::Block(bid)) => {
                    let _ = hmg.emit_block_in_position(bid, false, ret.jvm == JvmType::Void)?;
                }
                Some(FunctionBody::Expr(eid)) => {
                    let got = hmg.emit_expr_in_position(eid, true, true)?;
                    if !got.is_never {
                        if ret.jvm == JvmType::Void {
                            hmg.emit_pop(&got);
                            hmg.cb.emit_u8(op::RETURN);
                        } else {
                            hmg.coerce_to(&got, &ret);
                            hmg.cb.emit_return(ret.jvm);
                        }
                    }
                }
                None => hmg.cb.emit_u8(op::RETURN),
            }
        }
        if ret.jvm == JvmType::Void {
            if !matches!(helper_cb.code.last().copied(), Some(op::RETURN | op::ATHROW)) {
                helper_cb.emit_u8(op::RETURN);
            }
        } else if !matches!(
            helper_cb.code.last().copied(),
            Some(op::IRETURN | op::LRETURN | op::FRETURN | op::DRETURN | op::ARETURN | op::ATHROW)
        ) {
            match ret.jvm {
                JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                    helper_cb.emit_u8(op::ICONST_0);
                    helper_cb.emit_u8(op::IRETURN);
                }
                JvmType::Long => {
                    helper_cb.emit_u8(op::LCONST_0);
                    helper_cb.emit_u8(op::LRETURN);
                }
                JvmType::Float => {
                    helper_cb.emit_u8(op::FCONST_0);
                    helper_cb.emit_u8(op::FRETURN);
                }
                JvmType::Double => {
                    helper_cb.emit_u8(op::DCONST_0);
                    helper_cb.emit_u8(op::DRETURN);
                }
                _ => {
                    helper_cb.emit_u8(op::ACONST_NULL);
                    helper_cb.emit_u8(op::ARETURN);
                }
            }
        }
        let code_attr = helper_cb.finish(64, hmax.max(4));
        if is_in_main {
            self.compiler
                .extra_main_methods
                .push((ACC_PUBLIC | ACC_STATIC, synth_name, desc, code_attr));
        } else {
            // Inside a user class: emit as private static helper on the user class itself!
            let owner = self.this_internal.clone().unwrap();
            let mut hcb2 = CodeBuilder::new();
            let mut hl2 = vec![FastMap::default()];
            let mut hs2 = 0u16;
            for (pn, pt) in all_names.iter().zip(all_params.iter()) {
                hl2[0].insert(pn.clone(), LocalVar { slot: hs2, info: pt.clone(), cell: false });
                hs2 += pt.jvm.slots().max(1);
            }
            let mut hm2 = hs2.max(4);
            let mut hlp2 = Vec::new();
            let mut hfn2 = Vec::new();
            {
                let mut hmg2 = MethodGen {
                    compiler: self.compiler,
                    cf: self.cf,
                    cb: &mut hcb2,
                    locals: &mut hl2,
                    next_slot: &mut hs2,
                    max_locals: &mut hm2,
                    loop_stack: &mut hlp2,
                    finally_stack: &mut hfn2,
                    local_fns: self.local_fns.clone(),
                    this_internal: None,
                    ret_info: &ret,
                    tail_call: None,
                };
                match f.body {
                    Some(FunctionBody::Block(bid)) => {
                        let _ = hmg2.emit_block(bid, false)?;
                    }
                    Some(FunctionBody::Expr(eid)) => {
                        let got = hmg2.emit_expr(eid)?;
                        if !got.is_never {
                            if ret.jvm == JvmType::Void {
                                hmg2.emit_pop(&got);
                                hmg2.cb.emit_u8(op::RETURN);
                            } else {
                                hmg2.coerce_to(&got, &ret);
                                hmg2.cb.emit_return(ret.jvm);
                            }
                        }
                    }
                    None => hmg2.cb.emit_u8(op::RETURN),
                }
            }
            if ret.jvm == JvmType::Void {
                if !matches!(hcb2.code.last().copied(), Some(op::RETURN | op::ATHROW)) {
                    hcb2.emit_u8(op::RETURN);
                }
            } else if !matches!(
                hcb2.code.last().copied(),
                Some(op::IRETURN | op::LRETURN | op::FRETURN | op::DRETURN | op::ARETURN | op::ATHROW)
            ) {
                hcb2.emit_u8(op::ACONST_NULL);
                hcb2.emit_u8(op::ARETURN);
            }
            let mut sig2 = sig;
            sig2.owner_internal = Some(owner);
            self.local_fns.insert(orig_name, (sig2, captured));
            self.cf.add_method(
                ACC_PUBLIC | ACC_STATIC,
                &synth_name,
                &desc,
                Some(hcb2.finish(64, hm2.max(4))),
            );
        }
        self.compiler.pop_type_params();
        Ok(())
    }

    fn emit_string_concat_pair(&mut self, lhs_ti: &TypeInfo, rhs_ti: &TypeInfo) {
        // Stack has [lhs, rhs] -> store rhs, store lhs, StringBuilder.append(lhs).append(rhs).toString()
        let r_slot = self.alloc_temp(rhs_ti.clone());
        self.cb.emit_store(rhs_ti.jvm, r_slot);
        let l_slot = self.alloc_temp(lhs_ti.clone());
        self.cb.emit_store(lhs_ti.jvm, l_slot);
        let sb_cls = "java/lang/StringBuilder";
        let sb_idx = self.cf.cp.add_class(sb_cls);
        let sb_init = self.cf.cp.add_methodref(sb_cls, "<init>", "()V");
        let sb_tostr = self
            .cf
            .cp
            .add_methodref(sb_cls, "toString", "()Ljava/lang/String;");
        self.cb.emit_op_u16(op::NEW, sb_idx);
        self.cb.emit_u8(op::DUP);
        self.cb.emit_op_u16(op::INVOKESPECIAL, sb_init);
        self.cb.emit_load(lhs_ti.jvm, l_slot);
        let app1 = self
            .cf
            .cp
            .add_methodref(sb_cls, "append", Self::sb_append_desc(lhs_ti));
        self.cb.emit_op_u16(op::INVOKEVIRTUAL, app1);
        self.cb.emit_load(rhs_ti.jvm, r_slot);
        let app2 = self
            .cf
            .cp
            .add_methodref(sb_cls, "append", Self::sb_append_desc(rhs_ti));
        self.cb.emit_op_u16(op::INVOKEVIRTUAL, app2);
        self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_tostr);
    }

    fn sb_append_desc(ti: &TypeInfo) -> &'static str {
        match ti.jvm {
            JvmType::Int | JvmType::Byte | JvmType::Short => "(I)Ljava/lang/StringBuilder;",
            JvmType::Long => "(J)Ljava/lang/StringBuilder;",
            JvmType::Float => "(F)Ljava/lang/StringBuilder;",
            JvmType::Double => "(D)Ljava/lang/StringBuilder;",
            JvmType::Boolean => "(Z)Ljava/lang/StringBuilder;",
            JvmType::Char => "(C)Ljava/lang/StringBuilder;",
            _ if ti.desc == "Ljava/lang/String;" => "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
            _ => "(Ljava/lang/Object;)Ljava/lang/StringBuilder;",
        }
    }

    fn emit_array_load(&mut self, elem: JvmType) -> TypeInfo {
        match elem {
            JvmType::Int => {
                self.cb.emit_u8(op::IALOAD);
                TypeInfo::primitive(JvmType::Int, "I")
            }
            JvmType::Long => {
                self.cb.emit_u8(op::LALOAD);
                TypeInfo::primitive(JvmType::Long, "J")
            }
            JvmType::Float => {
                self.cb.emit_u8(op::FALOAD);
                TypeInfo::primitive(JvmType::Float, "F")
            }
            JvmType::Double => {
                self.cb.emit_u8(op::DALOAD);
                TypeInfo::primitive(JvmType::Double, "D")
            }
            JvmType::Byte => {
                self.cb.emit_u8(op::BALOAD);
                TypeInfo::primitive(JvmType::Byte, "B")
            }
            JvmType::Boolean => {
                self.cb.emit_u8(op::BALOAD);
                TypeInfo::primitive(JvmType::Boolean, "Z")
            }
            JvmType::Short => {
                self.cb.emit_u8(op::SALOAD);
                TypeInfo::primitive(JvmType::Short, "S")
            }
            JvmType::Char => {
                self.cb.emit_u8(op::CALOAD);
                TypeInfo::primitive(JvmType::Char, "C")
            }
            _ => {
                self.cb.emit_u8(op::AALOAD);
                TypeInfo::reference("java/lang/Object")
            }
        }
    }

    fn emit_array_store_op(&mut self, elem: JvmType) {
        let opcode = match elem {
            JvmType::Int => op::IASTORE,
            JvmType::Long => op::LASTORE,
            JvmType::Float => op::FASTORE,
            JvmType::Double => op::DASTORE,
            JvmType::Byte | JvmType::Boolean => op::BASTORE,
            JvmType::Short => op::SASTORE,
            JvmType::Char => op::CASTORE,
            _ => op::AASTORE,
        };
        self.cb.emit_u8(opcode);
    }

    fn elem_type_info(elem: JvmType) -> TypeInfo {
        match elem {
            JvmType::Int => TypeInfo::primitive(JvmType::Int, "I"),
            JvmType::Long => TypeInfo::primitive(JvmType::Long, "J"),
            JvmType::Float => TypeInfo::primitive(JvmType::Float, "F"),
            JvmType::Double => TypeInfo::primitive(JvmType::Double, "D"),
            JvmType::Byte => TypeInfo::primitive(JvmType::Byte, "B"),
            JvmType::Boolean => TypeInfo::primitive(JvmType::Boolean, "Z"),
            JvmType::Short => TypeInfo::primitive(JvmType::Short, "S"),
            JvmType::Char => TypeInfo::primitive(JvmType::Char, "C"),
            _ => TypeInfo::reference("java/lang/Object"),
        }
    }

    fn emit_assignment(
        &mut self,
        target: ExprId,
        tok_op: TokenKind,
        value: ExprId,
    ) -> Result<(), CodegenError> {
        match *self.compiler.file.expr(target) {
            Expr::Ident(id) => {
                let name = self.compiler.file.str(id.name).to_string();
                if let Some(lv) = self.find_local(&name) {
                    if tok_op == TokenKind::Assign {
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &lv.info);
                        self.store_local(&lv);
                    } else if lv.info.jvm == JvmType::Ref {
                        // Safe compound assignment on Reference types: String concat, MutableCollection.add, operator plus/plusAssign, or unboxed numeric!
                        if tok_op == TokenKind::PlusAssign && lv.info.desc == "Ljava/lang/String;" {
                            self.load_local(&lv);
                            let vi = self.emit_expr(value)?;
                            self.emit_string_concat_pair(&lv.info, &vi);
                            self.store_local(&lv);
                        } else if tok_op == TokenKind::PlusAssign
                            && matches!(
                                lv.info.internal_class.as_deref(),
                                Some("java/util/List" | "java/util/ArrayList" | "java/util/Set" | "java/util/LinkedHashSet")
                            )
                        {
                            self.load_local(&lv);
                            let vi = self.emit_expr(value)?;
                            let _ = self.emit_box(&vi);
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/Collection",
                                "add",
                                "(Ljava/lang/Object;)Z",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                            self.cb.emit_u8(op::POP);
                        } else if let Some(ref cls_int) = lv.info.internal_class.clone() {
                            let op_assign_name = match tok_op {
                                TokenKind::PlusAssign => "plusAssign",
                                TokenKind::MinusAssign => "minusAssign",
                                TokenKind::StarAssign => "timesAssign",
                                TokenKind::SlashAssign => "divAssign",
                                TokenKind::PercentAssign => "remAssign",
                                _ => "plusAssign",
                            };
                            let op_bin_name = match tok_op {
                                TokenKind::PlusAssign => "plus",
                                TokenKind::MinusAssign => "minus",
                                TokenKind::StarAssign => "times",
                                TokenKind::SlashAssign => "div",
                                TokenKind::PercentAssign => "rem",
                                _ => "plus",
                            };
                            if let Some((owner, is_if, msig)) = self.compiler.find_class_method(cls_int, op_assign_name, 1) {
                                self.load_local(&lv);
                                let vi = self.emit_expr(value)?;
                                if let Some(p0) = msig.params.first() {
                                    self.coerce_to(&vi, p0);
                                }
                                if is_if {
                                    let slots = 1 + msig.params.first().map(|p| p.jvm.slots() as u8).unwrap_or(1);
                                    let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                    self.cb.emit_invoke_interface(m, slots);
                                } else {
                                    let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                }
                                self.emit_pop(&msig.ret);
                            } else if let Some((owner, is_if, msig)) = self.compiler.find_class_method(cls_int, op_bin_name, 1) {
                                self.load_local(&lv);
                                let vi = self.emit_expr(value)?;
                                if let Some(p0) = msig.params.first() {
                                    self.coerce_to(&vi, p0);
                                }
                                if is_if {
                                    let slots = 1 + msig.params.first().map(|p| p.jvm.slots() as u8).unwrap_or(1);
                                    let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                    self.cb.emit_invoke_interface(m, slots);
                                } else {
                                    let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                }
                                self.coerce_to(&msig.ret, &lv.info);
                                self.store_local(&lv);
                            } else {
                                let vg = self.guess_expr_type(value);
                                if tok_op == TokenKind::PlusAssign && (vg.jvm == JvmType::Ref || lv.info.nullable_prim.is_none()) {
                                    self.load_local(&lv);
                                    let vi = self.emit_expr(value)?;
                                    if vi.jvm == JvmType::Ref || lv.info.desc == "Ljava/lang/Object;" && vi.desc == "Ljava/lang/String;" {
                                        self.emit_string_concat_pair(&lv.info, &vi);
                                        self.store_local(&lv);
                                    } else {
                                        let num_ti = Self::elem_type_info(lv.info.nullable_prim.unwrap_or(vi.jvm));
                                        let vslot = self.alloc_temp(vi.clone());
                                        self.cb.emit_store(vi.jvm, vslot);
                                        self.coerce_to(&lv.info, &num_ti);
                                        self.cb.emit_load(vi.jvm, vslot);
                                        self.coerce_to(&vi, &num_ti);
                                        self.emit_arith_op(tok_op, num_ti.jvm);
                                        let boxed = self.emit_box(&num_ti);
                                        self.coerce_to(&boxed, &lv.info);
                                        self.store_local(&lv);
                                    }
                                } else {
                                    let prim = lv.info.nullable_prim.unwrap_or(if vg.is_primitive() { vg.jvm } else { JvmType::Int });
                                    let num_ti = Self::elem_type_info(prim);
                                    self.load_local(&lv);
                                    self.coerce_to(&lv.info, &num_ti);
                                    let vi = self.emit_expr(value)?;
                                    self.coerce_to(&vi, &num_ti);
                                    self.emit_arith_op(tok_op, num_ti.jvm);
                                    let boxed = self.emit_box(&num_ti);
                                    self.coerce_to(&boxed, &lv.info);
                                    self.store_local(&lv);
                                }
                            }
                        } else {
                            let vi = self.emit_expr(value)?;
                            self.emit_pop(&vi);
                        }
                    } else {
                        self.load_local(&lv);
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &lv.info);
                        self.emit_arith_op(tok_op, lv.info.jvm);
                        self.store_local(&lv);
                    }
                    return Ok(());
                }
                if let Some(ref this_cls) = self.this_internal.clone() {
                    if let Some((owner, fs)) = self.compiler.find_class_field(this_cls, &name) {
                        if fs.has_setter && tok_op == TokenKind::Assign {
                            self.emit_load_this();
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            let m = self.cf.cp.add_methodref(
                                &owner,
                                &format!("set${name}"),
                                &format!("({})V", fs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            return Ok(());
                        }
                        self.emit_load_this();
                        if tok_op == TokenKind::PlusAssign
                            && (fs.info.desc == "Ljava/lang/String;" || fs.info.desc == "Ljava/lang/Object;")
                        {
                            self.cb.emit_u8(op::DUP);
                            let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            let vi = self.emit_expr(value)?;
                            self.emit_string_concat_pair(&fs.info, &vi);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else if tok_op != TokenKind::Assign && fs.info.jvm == JvmType::Ref {
                            let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                            let num_ti = Self::elem_type_info(fs.info.nullable_prim.unwrap_or(JvmType::Int));
                            self.cb.emit_u8(op::DUP);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            self.coerce_to(&fs.info, &num_ti);
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &num_ti);
                            self.emit_arith_op(tok_op, num_ti.jvm);
                            let boxed = self.emit_box(&num_ti);
                            self.coerce_to(&boxed, &fs.info);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else if tok_op != TokenKind::Assign {
                            self.cb.emit_u8(op::DUP);
                            let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            self.emit_arith_op(tok_op, fs.info.jvm);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else {
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        }
                        return Ok(());
                    }
                }
                if let Some(top) = self.compiler.top_props.get(&name).cloned() {
                    if top.has_setter && tok_op == TokenKind::Assign {
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &top.info);
                        let m = self.cf.cp.add_methodref(
                            top.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal),
                            &format!("set${}", top.name),
                            &format!("({})V", top.info.desc),
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        return Ok(());
                    }
                    let fr = self
                        .cf
                        .cp
                        .add_fieldref(top.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal), &top.name, &top.info.desc);
                    if tok_op == TokenKind::PlusAssign
                        && (top.info.desc == "Ljava/lang/String;" || top.info.desc == "Ljava/lang/Object;")
                    {
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        let vi = self.emit_expr(value)?;
                        self.emit_string_concat_pair(&top.info, &vi);
                        self.cb.emit_op_u16(op::PUTSTATIC, fr);
                    } else if tok_op != TokenKind::Assign && top.info.jvm == JvmType::Ref {
                        let num_ti = Self::elem_type_info(top.info.nullable_prim.unwrap_or(JvmType::Int));
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        self.coerce_to(&top.info, &num_ti);
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &num_ti);
                        self.emit_arith_op(tok_op, num_ti.jvm);
                        let boxed = self.emit_box(&num_ti);
                        self.coerce_to(&boxed, &top.info);
                        self.cb.emit_op_u16(op::PUTSTATIC, fr);
                    } else if tok_op != TokenKind::Assign {
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &top.info);
                        self.emit_arith_op(tok_op, top.info.jvm);
                        self.cb.emit_op_u16(op::PUTSTATIC, fr);
                    } else {
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &top.info);
                        self.cb.emit_op_u16(op::PUTSTATIC, fr);
                    }
                    return Ok(());
                }
                if let Some(receiver) = self.find_local("this") {
                    if let Some(property) = self.compiler.extension_property(&name, &receiver.info)
                        .filter(|property| property.has_setter).cloned()
                    {
                        self.cb.emit_load(receiver.info.jvm, receiver.slot);
                        return self.emit_extension_set(&receiver.info, &property, tok_op, value);
                    }
                }
                let vi = self.emit_expr(value)?;
                self.emit_pop(&vi);
            }
            Expr::IndexAccess {
                receiver, indices, ..
            } => {
                let idxs = self.compiler.file.expr_ids(indices).to_vec();
                if idxs.is_empty() {
                    let vi = self.emit_expr(value)?;
                    self.emit_pop(&vi);
                    return Ok(());
                }
                let recv_info = self.emit_expr(receiver)?;
                if recv_info.internal_class.as_deref() == Some("java/util/Map")
                    || recv_info.internal_class.as_deref() == Some("java/util/HashMap")
                    || recv_info.internal_class.as_deref() == Some("java/util/LinkedHashMap")
                {
                    let ki = self.emit_expr(idxs[0])?;
                    let _ = self.emit_box(&ki);
                    let vi = self.emit_expr(value)?;
                    let _ = self.emit_box(&vi);
                    let m = self.cf.cp.add_interface_methodref(
                        "java/util/Map",
                        "put",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                    );
                    self.cb.emit_invoke_interface(m, 3);
                    self.cb.emit_u8(op::POP);
                    return Ok(());
                }
                let idx_info = self.emit_expr(idxs[0])?;
                self.coerce_to(&idx_info, &TypeInfo::primitive(JvmType::Int, "I"));
                if let Some(elem_jvm) = recv_info.array_elem {
                    let elem_ti = Self::elem_type_info(elem_jvm);
                    if tok_op != TokenKind::Assign {
                        self.cb.emit_u8(op::DUP2);
                        let cur_ti = self.emit_array_load(elem_jvm);
                        let vi = self.emit_expr(value)?;
                        if tok_op == TokenKind::PlusAssign
                            && (cur_ti.desc == "Ljava/lang/String;"
                                || (cur_ti.jvm == JvmType::Ref && vi.desc == "Ljava/lang/String;"))
                        {
                            self.emit_string_concat_pair(&cur_ti, &vi);
                        } else if cur_ti.jvm == JvmType::Ref {
                            let num_ti = if vi.is_primitive() { vi.clone() } else { TypeInfo::primitive(JvmType::Int, "I") };
                            let vslot = self.alloc_temp(vi.clone());
                            self.cb.emit_store(vi.jvm, vslot);
                            self.coerce_to(&cur_ti, &num_ti);
                            self.cb.emit_load(vi.jvm, vslot);
                            self.coerce_to(&vi, &num_ti);
                            self.emit_arith_op(tok_op, num_ti.jvm);
                            let _ = self.emit_box(&num_ti);
                        } else {
                            self.coerce_to(&vi, &elem_ti);
                            self.emit_arith_op(tok_op, elem_jvm);
                        }
                    } else {
                        let vi = self.emit_expr(value)?;
                        self.coerce_to(&vi, &elem_ti);
                    }
                    self.emit_array_store_op(elem_jvm);
                } else {
                    if tok_op != TokenKind::Assign {
                        self.cb.emit_u8(op::DUP2);
                        let mget = self.cf.cp.add_interface_methodref(
                            "java/util/List",
                            "get",
                            "(I)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(mget, 2);
                        let vg = self.guess_expr_type(value);
                        if tok_op == TokenKind::PlusAssign && vg.desc == "Ljava/lang/String;" {
                            let vi = self.emit_expr(value)?;
                            self.emit_string_concat_pair(&TypeInfo::reference("java/lang/Object"), &vi);
                        } else {
                            let num_ti = if vg.is_primitive() {
                                vg
                            } else {
                                TypeInfo::primitive(JvmType::Int, "I")
                            };
                            self.coerce_to(&TypeInfo::reference("java/lang/Object"), &num_ti);
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &num_ti);
                            self.emit_arith_op(tok_op, num_ti.jvm);
                            let _ = self.emit_box(&num_ti);
                        }
                    } else {
                        let vi = self.emit_expr(value)?;
                        let _ = self.emit_box(&vi);
                    }
                    let m = self.cf.cp.add_interface_methodref(
                        "java/util/List",
                        "set",
                        "(ILjava/lang/Object;)Ljava/lang/Object;",
                    );
                    self.cb.emit_invoke_interface(m, 3);
                    self.cb.emit_u8(op::POP);
                }
            }
            Expr::MemberAccess {
                receiver, member, ..
            } => {
                let mname = self.compiler.file.str(member.name).to_string();
                let recv_info = self.emit_expr(receiver)?;
                if let Some(ref cls_int) = recv_info.internal_class {
                    if let Some((owner, fs)) = self.compiler.find_class_field(cls_int, &mname) {
                        if fs.has_setter && tok_op == TokenKind::Assign {
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            let m = self.cf.cp.add_methodref(
                                &owner,
                                &format!("set${mname}"),
                                &format!("({})V", fs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            return Ok(());
                        }
                        let fr = self.cf.cp.add_fieldref(&owner, &mname, &fs.info.desc);
                        if tok_op == TokenKind::PlusAssign
                            && (fs.info.desc == "Ljava/lang/String;" || fs.info.desc == "Ljava/lang/Object;")
                        {
                            self.cb.emit_u8(op::DUP);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            let vi = self.emit_expr(value)?;
                            self.emit_string_concat_pair(&fs.info, &vi);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else if tok_op != TokenKind::Assign && fs.info.jvm == JvmType::Ref {
                            let num_ti = Self::elem_type_info(fs.info.nullable_prim.unwrap_or(JvmType::Int));
                            self.cb.emit_u8(op::DUP);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            self.coerce_to(&fs.info, &num_ti);
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &num_ti);
                            self.emit_arith_op(tok_op, num_ti.jvm);
                            let boxed = self.emit_box(&num_ti);
                            self.coerce_to(&boxed, &fs.info);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else if tok_op != TokenKind::Assign {
                            self.cb.emit_u8(op::DUP);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            self.emit_arith_op(tok_op, fs.info.jvm);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        } else {
                            let vi = self.emit_expr(value)?;
                            self.coerce_to(&vi, &fs.info);
                            self.cb.emit_op_u16(op::PUTFIELD, fr);
                        }
                        return Ok(());
                    }
                }
                if let Some(property) = self.compiler.extension_property(&mname, &recv_info)
                    .filter(|property| property.has_setter).cloned()
                {
                    return self.emit_extension_set(&recv_info, &property, tok_op, value);
                }
                let vi = self.emit_expr(value)?;
                self.emit_pop(&vi);
                self.emit_pop(&recv_info);
            }
            _ => {
                let vi = self.emit_expr(value)?;
                self.emit_pop(&vi);
            }
        }
        Ok(())
    }

    fn emit_extension_set(
        &mut self, receiver: &TypeInfo, property: &FieldSig, assignment: TokenKind, value: ExprId,
    ) -> Result<(), CodegenError> {
        let expected = property.extension_receiver.as_ref().unwrap();
        self.emit_property_receiver(receiver, expected);
        let receiver_slot = self.alloc_temp(expected.clone());
        self.cb.emit_store(expected.jvm, receiver_slot);
        let ty = &property.info;
        if assignment == TokenKind::Assign {
            let actual = self.emit_expr(value)?;
            if actual.is_never {
                return Ok(());
            }
            self.coerce_to(&actual, ty);
        } else {
            self.cb.emit_load(expected.jvm, receiver_slot);
            self.emit_static_property_read(property);
            if assignment == TokenKind::PlusAssign && ty.desc == "Ljava/lang/String;" {
                let actual = self.emit_expr(value)?;
                if actual.is_never {
                    return Ok(());
                }
                self.emit_string_concat_pair(ty, &actual);
            } else {
                let numeric = ty.nullable_prim.map(Self::elem_type_info).unwrap_or_else(|| ty.clone());
                self.coerce_to(ty, &numeric);
                let actual = self.emit_expr(value)?;
                if actual.is_never {
                    return Ok(());
                }
                self.coerce_to(&actual, &numeric);
                self.emit_arith_op(assignment, numeric.jvm);
                self.coerce_to(&numeric, ty);
            }
        }
        let result = self.alloc_temp(ty.clone());
        self.cb.emit_store(ty.jvm, result);
        self.cb.emit_load(expected.jvm, receiver_slot);
        self.cb.emit_load(ty.jvm, result);
        let owner = property.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal);
        let method = self.cf.cp.add_methodref(owner, &format!("set${}", property.name),
            &format!("({}{})V", expected.desc, ty.desc));
        self.cb.emit_op_u16(op::INVOKESTATIC, method);
        Ok(())
    }

    fn emit_arith_op(&mut self, tok_op: TokenKind, jvm: JvmType) {
        match (tok_op, jvm) {
            (TokenKind::PlusAssign, JvmType::Long) => self.cb.emit_u8(op::LADD),
            (TokenKind::PlusAssign, JvmType::Float) => self.cb.emit_u8(op::FADD),
            (TokenKind::PlusAssign, JvmType::Double) => self.cb.emit_u8(op::DADD),
            (TokenKind::PlusAssign, _) => self.cb.emit_u8(op::IADD),
            (TokenKind::MinusAssign, JvmType::Long) => self.cb.emit_u8(op::LSUB),
            (TokenKind::MinusAssign, JvmType::Float) => self.cb.emit_u8(op::FSUB),
            (TokenKind::MinusAssign, JvmType::Double) => self.cb.emit_u8(op::DSUB),
            (TokenKind::MinusAssign, _) => self.cb.emit_u8(op::ISUB),
            (TokenKind::StarAssign, JvmType::Long) => self.cb.emit_u8(op::LMUL),
            (TokenKind::StarAssign, JvmType::Float) => self.cb.emit_u8(op::FMUL),
            (TokenKind::StarAssign, JvmType::Double) => self.cb.emit_u8(op::DMUL),
            (TokenKind::StarAssign, _) => self.cb.emit_u8(op::IMUL),
            (TokenKind::SlashAssign, JvmType::Long) => self.cb.emit_u8(op::LDIV),
            (TokenKind::SlashAssign, JvmType::Float) => self.cb.emit_u8(op::FDIV),
            (TokenKind::SlashAssign, JvmType::Double) => self.cb.emit_u8(op::DDIV),
            (TokenKind::SlashAssign, _) => self.cb.emit_u8(op::IDIV),
            (TokenKind::PercentAssign, JvmType::Long) => self.cb.emit_u8(op::LREM),
            (TokenKind::PercentAssign, JvmType::Float) => self.cb.emit_u8(op::FREM),
            (TokenKind::PercentAssign, JvmType::Double) => self.cb.emit_u8(op::DREM),
            (TokenKind::PercentAssign, _) => self.cb.emit_u8(op::IREM),
            _ => {}
        }
        match jvm {
            JvmType::Byte => self.cb.emit_u8(op::I2B),
            JvmType::Short => self.cb.emit_u8(op::I2S),
            JvmType::Char => self.cb.emit_u8(op::I2C),
            _ => {}
        }
    }

    fn unwrap_parens(&self, mut eid: ExprId) -> ExprId {
        while let Expr::Parenthesized { inner, .. } = *self.compiler.file.expr(eid) {
            eid = inner;
        }
        eid
    }

    fn emit_for_loop(
        &mut self,
        loop_label: Option<String>,
        var_ident: Ident,
        destructuring_names: IdentSlice,
        iterable: ExprId,
        body: ExprId,
    ) -> Result<(), CodegenError> {
        self.locals.push(FastMap::default());
        let var_name = self.compiler.file.str(var_ident.name).to_string();
        let iter_e = self.unwrap_parens(iterable);

        // Fast path for `for ((idx, val) in container.withIndex())`
        if let Expr::Call { callee, args, .. } = *self.compiler.file.expr(iter_e) {
            if args.is_empty() {
                if let Expr::MemberAccess { receiver, member, .. } = *self.compiler.file.expr(callee) {
                    if self.compiler.file.str(member.name) == "withIndex" {
                        let c_ti = self.emit_expr(receiver)?;
                        let dnames = self.compiler.file.idents(destructuring_names).to_vec();
                        let idx_name = dnames.first().map(|d| self.compiler.file.str(d.name).to_string()).unwrap_or_else(|| "_".to_string());
                        let val_name = dnames.get(1).map(|d| self.compiler.file.str(d.name).to_string()).unwrap_or_else(|| "_".to_string());
                        if let Some(elem_jvm) = c_ti.array_elem {
                            let arr_slot = self.alloc_temp(c_ti);
                            self.cb.emit_store(JvmType::Ref, arr_slot);
                            let len_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_load(JvmType::Ref, arr_slot);
                            self.cb.emit_u8(op::ARRAYLENGTH);
                            self.cb.emit_store(JvmType::Int, len_slot);
                            let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_u8(op::ICONST_0);
                            self.cb.emit_store(JvmType::Int, i_slot);
                            let elem_ti = Self::elem_type_info(elem_jvm);
                            if idx_name != "_" {
                                let sl = self.alloc_local(&idx_name, TypeInfo::primitive(JvmType::Int, "I"));
                                self.cb.emit_u8(op::ICONST_0);
                                self.cb.emit_store(JvmType::Int, sl);
                            }
                            let val_slot_opt = if val_name != "_" {
                                Some(self.alloc_local(&val_name, elem_ti.clone()))
                            } else {
                                None
                            };
                            let top = self.cb.pc();
                            self.cb.emit_load(JvmType::Int, i_slot);
                            self.cb.emit_load(JvmType::Int, len_slot);
                            let exit_br = self.cb.emit_branch(op::IF_ICMPGE);
                            if idx_name != "_" {
                                if let Some(ilv) = self.find_local(&idx_name) {
                                    self.cb.emit_load(JvmType::Int, i_slot);
                                    self.cb.emit_store(JvmType::Int, ilv.slot);
                                }
                            }
                            if let Some(vsl) = val_slot_opt {
                                self.cb.emit_load(JvmType::Ref, arr_slot);
                                self.cb.emit_load(JvmType::Int, i_slot);
                                let _ = self.emit_array_load(elem_jvm);
                                self.cb.emit_store(elem_ti.jvm, vsl);
                            }
                            self.loop_stack.push(LoopTarget {
                                label: loop_label,
                                continue_pc: None,
                                continue_patches: Vec::new(),
                                break_patches: Vec::new(),
                            });
                            let bt = self.emit_expr_ctx(body, false)?;
                            self.emit_pop(&bt);
                            let lt = self.loop_stack.pop().unwrap();
                            for p in lt.continue_patches {
                                self.cb.patch_branch(p);
                            }
                            self.cb.emit_iinc_u16(i_slot, 1);
                            self.cb.emit_branch_to(op::GOTO, top);
                            self.cb.patch_branch(exit_br);
                            for bp in lt.break_patches {
                                self.cb.patch_branch(bp);
                            }
                            self.locals.pop();
                            return Ok(());
                        } else if c_ti.desc == "Ljava/lang/String;" {
                            let s_slot = self.alloc_temp(c_ti);
                            self.cb.emit_store(JvmType::Ref, s_slot);
                            let len_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_load(JvmType::Ref, s_slot);
                            let ml = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, ml);
                            self.cb.emit_store(JvmType::Int, len_slot);
                            let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_u8(op::ICONST_0);
                            self.cb.emit_store(JvmType::Int, i_slot);
                            let idx_slot_opt = if idx_name != "_" { Some(self.alloc_local(&idx_name, TypeInfo::primitive(JvmType::Int, "I"))) } else { None };
                            let val_slot_opt = if val_name != "_" { Some(self.alloc_local(&val_name, TypeInfo::primitive(JvmType::Char, "C"))) } else { None };
                            let top = self.cb.pc();
                            self.cb.emit_load(JvmType::Int, i_slot);
                            self.cb.emit_load(JvmType::Int, len_slot);
                            let exit_br = self.cb.emit_branch(op::IF_ICMPGE);
                            if let Some(isl) = idx_slot_opt {
                                self.cb.emit_load(JvmType::Int, i_slot);
                                self.cb.emit_store(JvmType::Int, isl);
                            }
                            if let Some(vsl) = val_slot_opt {
                                self.cb.emit_load(JvmType::Ref, s_slot);
                                self.cb.emit_load(JvmType::Int, i_slot);
                                let mc = self.cf.cp.add_methodref("java/lang/String", "charAt", "(I)C");
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, mc);
                                self.cb.emit_store(JvmType::Char, vsl);
                            }
                            self.loop_stack.push(LoopTarget {
                                label: loop_label,
                                continue_pc: None,
                                continue_patches: Vec::new(),
                                break_patches: Vec::new(),
                            });
                            let bt = self.emit_expr_ctx(body, false)?;
                            self.emit_pop(&bt);
                            let lt = self.loop_stack.pop().unwrap();
                            for p in lt.continue_patches {
                                self.cb.patch_branch(p);
                            }
                            self.cb.emit_iinc_u16(i_slot, 1);
                            self.cb.emit_branch_to(op::GOTO, top);
                            self.cb.patch_branch(exit_br);
                            for bp in lt.break_patches {
                                self.cb.patch_branch(bp);
                            }
                            self.locals.pop();
                            return Ok(());
                        } else {
                            // General Iterable.withIndex()
                            let m_it = self.cf.cp.add_interface_methodref("java/lang/Iterable", "iterator", "()Ljava/util/Iterator;");
                            self.cb.emit_invoke_interface(m_it, 1);
                            let it_slot = self.alloc_temp(TypeInfo::reference("java/util/Iterator"));
                            self.cb.emit_store(JvmType::Ref, it_slot);
                            let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_u8(op::ICONST_0);
                            self.cb.emit_store(JvmType::Int, i_slot);
                            let idx_slot_opt = if idx_name != "_" { Some(self.alloc_local(&idx_name, TypeInfo::primitive(JvmType::Int, "I"))) } else { None };
                            let val_slot_opt = if val_name != "_" { Some(self.alloc_local(&val_name, TypeInfo::reference("java/lang/Object"))) } else { None };
                            let top = self.cb.pc();
                            self.cb.emit_load(JvmType::Ref, it_slot);
                            let m_hn = self.cf.cp.add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
                            self.cb.emit_invoke_interface(m_hn, 1);
                            let exit_br = self.cb.emit_branch(op::IFEQ);
                            if let Some(isl) = idx_slot_opt {
                                self.cb.emit_load(JvmType::Int, i_slot);
                                self.cb.emit_store(JvmType::Int, isl);
                            }
                            self.cb.emit_load(JvmType::Ref, it_slot);
                            let m_nx = self.cf.cp.add_interface_methodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
                            self.cb.emit_invoke_interface(m_nx, 1);
                            if let Some(vsl) = val_slot_opt {
                                self.cb.emit_store(JvmType::Ref, vsl);
                            } else {
                                self.cb.emit_u8(op::POP);
                            }
                            self.loop_stack.push(LoopTarget {
                                label: loop_label,
                                continue_pc: None,
                                continue_patches: Vec::new(),
                                break_patches: Vec::new(),
                            });
                            let bt = self.emit_expr_ctx(body, false)?;
                            self.emit_pop(&bt);
                            let lt = self.loop_stack.pop().unwrap();
                            for p in lt.continue_patches {
                                self.cb.patch_branch(p);
                            }
                            self.cb.emit_iinc_u16(i_slot, 1);
                            self.cb.emit_branch_to(op::GOTO, top);
                            self.cb.patch_branch(exit_br);
                            for bp in lt.break_patches {
                                self.cb.patch_branch(bp);
                            }
                            self.locals.pop();
                            return Ok(());
                        }
                    }
                }
            }
        }

        // Parse range expressions:
        // `a..b`, `a..<b`, `a until b`, `a downTo b`, `(range) step s`, `(range).reversed()`, `x.indices`
        enum ProgressionOperation {
            Step(ExprId),
            Reverse,
        }
        let mut operations = Vec::new();
        let mut base_e = iter_e;
        loop {
            let cur = self.unwrap_parens(base_e);
            let Expr::Call { callee, args, .. } = *self.compiler.file.expr(cur) else {
                break;
            };
            let Expr::MemberAccess { receiver, member, .. } = *self.compiler.file.expr(callee) else {
                break;
            };
            let operation = match (self.compiler.file.str(member.name), args.len) {
                ("step", 1) => ProgressionOperation::Step(self.compiler.file.args(args)[0].value),
                ("reversed", 0) => ProgressionOperation::Reverse,
                _ => break,
            };
            operations.push(operation);
            base_e = receiver;
        }
        base_e = self.unwrap_parens(base_e);

        // (start_opt, end_opt, indices_recv_opt, inclusive, down_to)
        let range_spec: Option<(Option<ExprId>, Option<ExprId>, Option<ExprId>, bool, bool)> =
            match *self.compiler.file.expr(base_e) {
                Expr::Binary {
                    left,
                    op: BinaryOp::RangeTo,
                    right,
                    ..
                } => Some((Some(left), Some(right), None, true, false)),
                Expr::Binary {
                    left,
                    op: BinaryOp::RangeUntil,
                    right,
                    ..
                } => Some((Some(left), Some(right), None, false, false)),
                Expr::MemberAccess {
                    receiver, member, ..
                } if self.compiler.file.str(member.name) == "indices" => {
                    Some((None, None, Some(receiver), false, false))
                }
                Expr::Call { callee, args, .. } => {
                    if let Expr::MemberAccess {
                        receiver, member, ..
                    } = *self.compiler.file.expr(callee)
                    {
                        let mname = self.compiler.file.str(member.name);
                        if mname == "until" && args.len == 1 {
                            Some((
                                Some(receiver),
                                Some(self.compiler.file.args(args)[0].value),
                                None,
                                false,
                                false,
                            ))
                        } else if mname == "downTo" && args.len == 1 {
                            Some((
                                Some(receiver),
                                Some(self.compiler.file.args(args)[0].value),
                                None,
                                true,
                                true,
                            ))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };

        if let Some((start_e, end_e, indices_recv, inclusive, mut descending)) = range_spec {
            let long_type = Self::elem_type_info(JvmType::Long);
            let cursor = self.alloc_temp(long_type.clone());
            let last = self.alloc_temp(long_type.clone());
            let step = self.alloc_temp(long_type.clone());
            let element_type = if let Some(receiver) = indices_recv {
                self.cb.emit_u8(op::LCONST_0);
                self.cb.emit_store(JvmType::Long, cursor);
                let receiver_type = self.emit_expr(receiver)?;
                if receiver_type.is_never {
                    self.locals.pop();
                    return Ok(());
                }
                if receiver_type.array_elem.is_some() {
                    self.cb.emit_u8(op::ARRAYLENGTH);
                } else if receiver_type.desc == "Ljava/lang/String;" {
                    let length = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, length);
                } else if matches!(receiver_type.internal_class.as_deref(), Some("java/lang/CharSequence" | "java/lang/StringBuilder")) {
                    let length = self.cf.cp.add_interface_methodref("java/lang/CharSequence", "length", "()I");
                    self.cb.emit_invoke_interface(length, 1);
                } else {
                    let size = self.cf.cp.add_interface_methodref("java/util/Collection", "size", "()I");
                    self.cb.emit_invoke_interface(size, 1);
                }
                self.cb.emit_u8(op::I2L);
                self.cb.emit_store(JvmType::Long, last);
                Self::elem_type_info(JvmType::Int)
            } else {
                let start_type = self.emit_expr(start_e.unwrap())?;
                if start_type.is_never {
                    self.locals.pop();
                    return Ok(());
                }
                self.coerce_to(&start_type, &long_type);
                self.cb.emit_store(JvmType::Long, cursor);
                let end_type = self.emit_expr(end_e.unwrap())?;
                if end_type.is_never {
                    self.locals.pop();
                    return Ok(());
                }
                self.coerce_to(&end_type, &long_type);
                self.cb.emit_store(JvmType::Long, last);
                Self::elem_type_info(JvmCompiler::progression_kind(start_type.jvm, end_type.jvm))
            };
            if !inclusive {
                // A half-open range ending at Long.MIN_VALUE is empty. Normalize it
                // before subtracting one, so it also stays empty when reversed.
                let min_branch = if element_type.jvm == JvmType::Long {
                    self.cb.emit_load(JvmType::Long, last);
                    self.cb.emit_push_long(&mut self.cf.cp, i64::MIN);
                    self.cb.emit_u8(op::LCMP);
                    Some(self.cb.emit_branch(op::IFEQ))
                } else {
                    None
                };
                self.cb.emit_load(JvmType::Long, last);
                self.cb.emit_u8(op::LCONST_1);
                self.cb.emit_u8(op::LSUB);
                self.cb.emit_store(JvmType::Long, last);
                if let Some(branch) = min_branch {
                    let done = self.cb.emit_branch(op::GOTO);
                    self.cb.patch_branch(branch);
                    self.cb.emit_u8(op::LCONST_1);
                    self.cb.emit_store(JvmType::Long, cursor);
                    self.cb.emit_u8(op::LCONST_0);
                    self.cb.emit_store(JvmType::Long, last);
                    self.cb.patch_branch(done);
                }
            }
            self.cb.emit_u8(op::LCONST_1);
            if descending {
                self.cb.emit_u8(op::LNEG);
            }
            self.cb.emit_store(JvmType::Long, step);
            for operation in operations.into_iter().rev() {
                match operation {
                    ProgressionOperation::Reverse => {
                        self.cb.emit_load(JvmType::Long, cursor);
                        self.cb.emit_load(JvmType::Long, last);
                        self.cb.emit_store(JvmType::Long, cursor);
                        self.cb.emit_store(JvmType::Long, last);
                        self.cb.emit_load(JvmType::Long, step);
                        self.cb.emit_u8(op::LNEG);
                        self.cb.emit_store(JvmType::Long, step);
                        descending = !descending;
                    }
                    ProgressionOperation::Step(expr) => {
                        let actual = self.emit_expr(expr)?;
                        if actual.is_never {
                            self.locals.pop();
                            return Ok(());
                        }
                        self.coerce_to(&actual, &long_type);
                        self.compiler.needs_int_range_cls = true;
                        let runtime = format!("{}K3IntRange", self.compiler.pkg_prefix);
                        let check = self.cf.cp.add_methodref(&runtime, "checkStep", "(J)J");
                        self.cb.emit_op_u16(op::INVOKESTATIC, check);
                        if descending {
                            self.cb.emit_u8(op::LNEG);
                        }
                        self.cb.emit_store(JvmType::Long, step);
                        self.cb.emit_load(JvmType::Long, cursor);
                        self.cb.emit_load(JvmType::Long, last);
                        self.cb.emit_load(JvmType::Long, step);
                        let reachable_last = self.cf.cp.add_methodref(&runtime, "reachableLast", "(JJJ)J");
                        self.cb.emit_op_u16(op::INVOKESTATIC, reachable_last);
                        self.cb.emit_store(JvmType::Long, last);
                    }
                }
            }

            self.cb.emit_load(JvmType::Long, cursor);
            self.cb.emit_load(JvmType::Long, last);
            self.cb.emit_u8(op::LCMP);
            let empty = self.cb.emit_branch(if descending { op::IFLT } else { op::IFGT });
            let loop_top = self.cb.pc();
            let var_slot = self.alloc_local(&var_name, element_type.clone());
            self.cb.emit_load(JvmType::Long, cursor);
            self.coerce_to(&long_type, &element_type);
            self.cb.emit_store(element_type.jvm, var_slot);

            self.loop_stack.push(LoopTarget {
                label: loop_label,
                continue_pc: None,
                continue_patches: Vec::new(),
                break_patches: Vec::new(),
            });
            let body_type = self.emit_expr_ctx(body, false)?;
            self.emit_pop(&body_type);
            let target = self.loop_stack.pop().unwrap();
            for branch in target.continue_patches {
                self.cb.patch_branch(branch);
            }
            // The last reachable value may be MIN_VALUE or MAX_VALUE.
            self.cb.emit_load(JvmType::Long, cursor);
            self.cb.emit_load(JvmType::Long, last);
            self.cb.emit_u8(op::LCMP);
            let finished = self.cb.emit_branch(op::IFEQ);
            self.cb.emit_load(JvmType::Long, cursor);
            self.cb.emit_load(JvmType::Long, step);
            self.cb.emit_u8(op::LADD);
            self.cb.emit_store(JvmType::Long, cursor);
            self.cb.emit_branch_to(op::GOTO, loop_top);
            self.cb.patch_branch(empty);
            self.cb.patch_branch(finished);
            for branch in target.break_patches {
                self.cb.patch_branch(branch);
            }
            self.locals.pop();
            return Ok(());
        }

        // Collection / Array / String / Iterable iteration
        let iter_ty = self.emit_expr(iterable)?;
        if let Some(elem_jvm) = iter_ty.array_elem {
            let arr_slot = self.alloc_temp(iter_ty.clone());
            self.cb.emit_store(JvmType::Ref, arr_slot);
            let len_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
            self.cb.emit_load(JvmType::Ref, arr_slot);
            self.cb.emit_u8(op::ARRAYLENGTH);
            self.cb.emit_store(JvmType::Int, len_slot);
            let idx_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
            self.cb.emit_u8(op::ICONST_0);
            self.cb.emit_store(JvmType::Int, idx_slot);
            let elem_ti = Self::elem_type_info(elem_jvm);
            let var_slot = self.alloc_local(&var_name, elem_ti.clone());

            let top = self.cb.pc();
            self.cb.emit_load(JvmType::Int, idx_slot);
            self.cb.emit_load(JvmType::Int, len_slot);
            let exit_br = self.cb.emit_branch(op::IF_ICMPGE);
            self.cb.emit_load(JvmType::Ref, arr_slot);
            self.cb.emit_load(JvmType::Int, idx_slot);
            let _ = self.emit_array_load(elem_jvm);
            self.cb.emit_store(elem_ti.jvm, var_slot);

            // Support destructuring `for ((a, b) in arr)` on arrays of data classes / objects!
            if !destructuring_names.is_empty() && elem_jvm == JvmType::Ref {
                let dnames = self.compiler.file.idents(destructuring_names).to_vec();
                // Find any user data class with component1..N when element type is erased Object
                let cand_cls: Option<ClassMeta> = self
                    .compiler
                    .classes
                    .values()
                    .find(|cm| cm.is_data && cm.ctor_params.len() >= dnames.len())
                    .or_else(|| {
                        self.compiler
                            .classes
                            .values()
                            .find(|cm| cm.methods.contains_key("component1"))
                    })
                    .cloned();
                for (di, dn) in dnames.iter().enumerate() {
                    let sname = self.compiler.file.str(dn.name).to_string();
                    if sname == "_" {
                        continue;
                    }
                    let comp_name = format!("component{}", di + 1);
                    if let Some(ref cm) = cand_cls {
                        if let Some((owner, is_if, msig)) =
                            self.compiler.find_class_method(&cm.internal_name, &comp_name, 0)
                        {
                            let sl = self.alloc_local(&sname, msig.ret.clone());
                            self.cb.emit_load(JvmType::Ref, var_slot);
                            let cc = self.cf.cp.add_class(&owner);
                            self.cb.emit_op_u16(op::CHECKCAST, cc);
                            if is_if {
                                let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                self.cb.emit_invoke_interface(m, 1);
                            } else {
                                let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            }
                            self.cb.emit_store(msig.ret.jvm, sl);
                            continue;
                        }
                    }
                    let sl = self.alloc_local(&sname, TypeInfo::reference("java/lang/Object"));
                    self.cb.emit_u8(op::ACONST_NULL);
                    self.cb.emit_store(JvmType::Ref, sl);
                }
            }

            self.loop_stack.push(LoopTarget {
                label: loop_label,
                continue_pc: None,
                continue_patches: Vec::new(),
                break_patches: Vec::new(),
            });
            let bt = self.emit_expr_ctx(body, false)?;
            self.emit_pop(&bt);
            let lt = self.loop_stack.pop().unwrap();
            for p in lt.continue_patches {
                self.cb.patch_branch(p);
            }
            self.cb.emit_iinc_u16(idx_slot, 1);
            self.cb.emit_branch_to(op::GOTO, top);
            self.cb.patch_branch(exit_br);
            for bp in lt.break_patches {
                self.cb.patch_branch(bp);
            }
        } else if matches!(iter_ty.internal_class.as_deref(),
            Some("java/lang/String" | "java/lang/CharSequence" | "java/lang/StringBuilder"))
        {
            // Mutable character sequences can change length while the body runs.
            let text = self.alloc_temp(iter_ty);
            self.cb.emit_store(JvmType::Ref, text);
            let index = self.alloc_temp(Self::elem_type_info(JvmType::Int));
            self.cb.emit_u8(op::ICONST_0);
            self.cb.emit_store(JvmType::Int, index);
            let var_slot = self.alloc_local(&var_name, Self::elem_type_info(JvmType::Char));
            let top = self.cb.pc();
            self.cb.emit_load(JvmType::Int, index);
            self.cb.emit_load(JvmType::Ref, text);
            let len = self.cf.cp.add_interface_methodref("java/lang/CharSequence", "length", "()I");
            self.cb.emit_invoke_interface(len, 1);
            let exit_br = self.cb.emit_branch(op::IF_ICMPGE);
            self.cb.emit_load(JvmType::Ref, text);
            self.cb.emit_load(JvmType::Int, index);
            let char_at = self.cf.cp.add_interface_methodref("java/lang/CharSequence", "charAt", "(I)C");
            self.cb.emit_invoke_interface(char_at, 2);
            self.cb.emit_store(JvmType::Char, var_slot);

            self.loop_stack.push(LoopTarget {
                label: loop_label,
                continue_pc: None,
                continue_patches: Vec::new(),
                break_patches: Vec::new(),
            });
            let bt = self.emit_expr_ctx(body, false)?;
            self.emit_pop(&bt);
            let lt = self.loop_stack.pop().unwrap();
            for p in lt.continue_patches {
                self.cb.patch_branch(p);
            }
            self.cb.emit_iinc_u16(index, 1);
            self.cb.emit_branch_to(op::GOTO, top);
            self.cb.patch_branch(exit_br);
            for bp in lt.break_patches {
                self.cb.patch_branch(bp);
            }
        } else {
            // Check custom user `operator fun iterator()` FIRST, then fallback to `java/lang/Iterable`!
            let custom_iter = iter_ty
                .internal_class
                .as_deref()
                .and_then(|c| self.compiler.find_class_method(c, "iterator", 0));
            let range_element = JvmCompiler::progression_element(&iter_ty);
            let it_ti = if let Some((owner, is_if, msig)) = custom_iter {
                if is_if {
                    let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                    self.cb.emit_invoke_interface(m, 1);
                } else {
                    let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                msig.ret
            } else {
                let m_it = self.cf.cp.add_interface_methodref(
                    "java/lang/Iterable",
                    "iterator",
                    "()Ljava/util/Iterator;",
                );
                self.cb.emit_invoke_interface(m_it, 1);
                TypeInfo::reference("java/util/Iterator")
            };
            let it_slot = self.alloc_temp(it_ti.clone());
            self.cb.emit_store(JvmType::Ref, it_slot);
            let custom_has_next = it_ti
                .internal_class
                .as_deref()
                .and_then(|c| self.compiler.find_class_method(c, "hasNext", 0));
            let custom_next = it_ti
                .internal_class
                .as_deref()
                .and_then(|c| self.compiler.find_class_method(c, "next", 0));
            let elem_ti = if let Some(element) = range_element {
                Self::elem_type_info(element)
            } else if let Some((_, _, ref nsig)) = custom_next {
                nsig.ret.clone()
            } else {
                TypeInfo::reference("java/lang/Object")
            };
            let var_slot = self.alloc_local(&var_name, elem_ti.clone());

            let top = self.cb.pc();
            self.cb.emit_load(JvmType::Ref, it_slot);
            if let Some((owner, is_if, hsig)) = custom_has_next {
                if is_if {
                    let m = self.cf.cp.add_interface_methodref(&owner, &hsig.name, &hsig.desc);
                    self.cb.emit_invoke_interface(m, 1);
                } else {
                    let m = self.cf.cp.add_methodref(&owner, &hsig.name, &hsig.desc);
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                self.coerce_to(&hsig.ret, &TypeInfo::primitive(JvmType::Boolean, "Z"));
            } else {
                let m_hn = self
                    .cf
                    .cp
                    .add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
                self.cb.emit_invoke_interface(m_hn, 1);
            }
            let exit_br = self.cb.emit_branch(op::IFEQ);

            self.cb.emit_load(JvmType::Ref, it_slot);
            if let Some((owner, is_if, nsig)) = custom_next {
                if is_if {
                    let m = self.cf.cp.add_interface_methodref(&owner, &nsig.name, &nsig.desc);
                    self.cb.emit_invoke_interface(m, 1);
                } else {
                    let m = self.cf.cp.add_methodref(&owner, &nsig.name, &nsig.desc);
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
            } else {
                let m_nx = self
                    .cf
                    .cp
                    .add_interface_methodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
                self.cb.emit_invoke_interface(m_nx, 1);
                if range_element.is_some() {
                    self.coerce_to(&TypeInfo::reference("java/lang/Object"), &elem_ti);
                }
            }
            self.cb.emit_store(elem_ti.jvm, var_slot);

            // Handle destructuring `for ((a, b) in ...)`
            if !destructuring_names.is_empty() {
                let dnames = self.compiler.file.idents(destructuring_names).to_vec();
                for (di, dn) in dnames.iter().enumerate() {
                    let sname = self.compiler.file.str(dn.name).to_string();
                    if sname == "_" {
                        continue;
                    }
                    let comp_name = format!("component{}", di + 1);
                    if let Some(ref ecls) = elem_ti.internal_class {
                        if let Some((owner, is_if, msig)) = self.compiler.find_class_method(ecls, &comp_name, 0) {
                            let sl = self.alloc_local(&sname, msig.ret.clone());
                            self.cb.emit_load(JvmType::Ref, var_slot);
                            if is_if {
                                let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                self.cb.emit_invoke_interface(m, 1);
                            } else {
                                let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            }
                            self.cb.emit_store(msig.ret.jvm, sl);
                            continue;
                        }
                    }
                    let sl = self.alloc_local(&sname, TypeInfo::reference("java/lang/Object"));
                    self.cb.emit_load(JvmType::Ref, var_slot);
                    // Support Map.Entry (`getKey`/`getValue`) or fallback to null
                    let me_cls = self.cf.cp.add_class("java/util/Map$Entry");
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INSTANCEOF, me_cls);
                    let not_entry = self.cb.emit_branch(op::IFEQ);
                    self.cb.emit_op_u16(op::CHECKCAST, me_cls);
                    let mname = if di == 0 { "getKey" } else { "getValue" };
                    let m = self.cf.cp.add_interface_methodref(
                        "java/util/Map$Entry",
                        mname,
                        "()Ljava/lang/Object;",
                    );
                    self.cb.emit_invoke_interface(m, 1);
                    let done_d = self.cb.emit_branch(op::GOTO);
                    self.cb.patch_branch(not_entry);
                    self.cb.emit_u8(op::POP);
                    self.cb.emit_u8(op::ACONST_NULL);
                    self.cb.patch_branch(done_d);
                    self.cb.emit_store(JvmType::Ref, sl);
                }
            }

            self.loop_stack.push(LoopTarget {
                label: loop_label,
                continue_pc: Some(top),
                continue_patches: Vec::new(),
                break_patches: Vec::new(),
            });
            let bt = self.emit_expr_ctx(body, false)?;
            self.emit_pop(&bt);
            self.cb.emit_branch_to(op::GOTO, top);
            self.cb.patch_branch(exit_br);
            let lt = self.loop_stack.pop().unwrap();
            for bp in lt.break_patches {
                self.cb.patch_branch(bp);
            }
        }
        self.locals.pop();
        Ok(())
    }

    fn emit_while_loop(
        &mut self,
        loop_label: Option<String>,
        cond: ExprId,
        body: ExprId,
    ) -> Result<(), CodegenError> {
        let top = self.cb.pc();
        let ct = self.emit_expr(cond)?;
        self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Boolean, "Z"));
        let exit_br = self.cb.emit_branch(op::IFEQ);

        self.loop_stack.push(LoopTarget {
            label: loop_label,
            continue_pc: Some(top),
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
        });
        let bt = self.emit_expr_ctx(body, false)?;
        self.emit_pop(&bt);
        self.cb.emit_branch_to(op::GOTO, top);
        self.cb.patch_branch(exit_br);
        let lt = self.loop_stack.pop().unwrap();
        for bp in lt.break_patches {
            self.cb.patch_branch(bp);
        }
        Ok(())
    }

    fn emit_expr(&mut self, eid: ExprId) -> Result<TypeInfo, CodegenError> {
        self.emit_expr_ctx(eid, true)
    }

    fn emit_expr_ctx(&mut self, eid: ExprId, need_value: bool) -> Result<TypeInfo, CodegenError> {
        self.emit_expr_in_position(eid, need_value, false)
    }

    fn emit_expr_in_position(
        &mut self,
        eid: ExprId,
        need_value: bool,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let expr = *self.compiler.file.expr(eid);
        match expr {
            Expr::IntLit { raw, value, .. } => {
                let raw_s = self.compiler.file.str(raw);
                let is_long = raw_s.ends_with('L')
                    || raw_s.ends_with('l')
                    || value > i32::MAX as i64
                    || value < i32::MIN as i64;
                if is_long {
                    self.cb.emit_push_long(&mut self.cf.cp, value);
                    Ok(TypeInfo::primitive(JvmType::Long, "J"))
                } else {
                    self.cb.emit_push_int(&mut self.cf.cp, value);
                    Ok(TypeInfo::primitive(JvmType::Int, "I"))
                }
            }
            Expr::FloatLit { raw, value, .. } => {
                let raw_s = self.compiler.file.str(raw);
                if raw_s.ends_with('f') || raw_s.ends_with('F') {
                    self.cb.emit_push_float(&mut self.cf.cp, value as f32);
                    Ok(TypeInfo::primitive(JvmType::Float, "F"))
                } else {
                    self.cb.emit_push_double(&mut self.cf.cp, value);
                    Ok(TypeInfo::primitive(JvmType::Double, "D"))
                }
            }
            Expr::BoolLit { value, .. } => {
                self.cb
                    .emit_u8(if value { op::ICONST_1 } else { op::ICONST_0 });
                Ok(TypeInfo::primitive(JvmType::Boolean, "Z"))
            }
            Expr::CharLit { value, .. } => {
                self.cb.emit_push_int(&mut self.cf.cp, value as i64);
                Ok(TypeInfo::primitive(JvmType::Char, "C"))
            }
            Expr::StringLit { value, .. } => {
                let s = self.compiler.file.str(value).to_string();
                self.cb.emit_push_string(&mut self.cf.cp, &s);
                Ok(TypeInfo::reference("java/lang/String"))
            }
            Expr::NullLit { .. } => {
                self.cb.emit_u8(op::ACONST_NULL);
                Ok(TypeInfo::reference("java/lang/Object"))
            }
            Expr::StringTemplate { parts, .. } => {
                let sb_cls = "java/lang/StringBuilder";
                let sb_idx = self.cf.cp.add_class(sb_cls);
                let sb_init = self.cf.cp.add_methodref(sb_cls, "<init>", "()V");
                let sb_tostr = self
                    .cf
                    .cp
                    .add_methodref(sb_cls, "toString", "()Ljava/lang/String;");
                self.cb.emit_op_u16(op::NEW, sb_idx);
                self.cb.emit_u8(op::DUP);
                self.cb.emit_op_u16(op::INVOKESPECIAL, sb_init);
                for part in self.compiler.file.template_parts(parts).to_vec() {
                    match part {
                        StringTemplatePart::Literal(tid) => {
                            let s = self.compiler.file.str(tid).to_string();
                            self.cb.emit_push_string(&mut self.cf.cp, &s);
                            let app = self.cf.cp.add_methodref(
                                sb_cls,
                                "append",
                                "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, app);
                        }
                        StringTemplatePart::Expr(inner) => {
                            let pt = self.emit_expr(inner)?;
                            if pt.jvm == JvmType::Void {
                                self.cb.emit_push_string(&mut self.cf.cp, "kotlin.Unit");
                                let app = self.cf.cp.add_methodref(
                                    sb_cls,
                                    "append",
                                    "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
                                );
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, app);
                            } else {
                                let app = self.cf.cp.add_methodref(
                                    sb_cls,
                                    "append",
                                    Self::sb_append_desc(&pt),
                                );
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, app);
                            }
                        }
                    }
                }
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_tostr);
                Ok(TypeInfo::reference("java/lang/String"))
            }
            Expr::Ident(id) => {
                let name = self.compiler.file.str(id.name).to_string();
                if let Some(lv) = self.find_local(&name) {
                    self.load_local(&lv);
                    return Ok(lv.info);
                }
                if let Some(ref this_cls) = self.this_internal.clone() {
                    if let Some((owner, fs)) = self.compiler.find_class_field(this_cls, &name) {
                        self.emit_load_this();
                        if fs.has_getter {
                            let m = self.cf.cp.add_methodref(
                                &owner,
                                &format!("get${name}"),
                                &format!("(){}", fs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                        }
                        return Ok(fs.info);
                    }
                    // Inside a class, allow bare access to companion object's fields
                    if let Some(cm) = self.compiler.resolve_class_meta(this_cls).cloned() {
                        if let (Some(comp_int), Some(comp_name)) =
                            (&cm.companion_internal, &cm.companion_name)
                        {
                            if let Some((cowner, cfs)) =
                                self.compiler.find_class_field(comp_int, &name)
                            {
                                let cfref = self.cf.cp.add_fieldref(
                                    &cm.internal_name,
                                    comp_name,
                                    &format!("L{comp_int};"),
                                );
                                self.cb.emit_op_u16(op::GETSTATIC, cfref);
                                if cfs.has_getter {
                                    let m = self.cf.cp.add_methodref(
                                        &cowner,
                                        &format!("get${name}"),
                                        &format!("(){}", cfs.info.desc),
                                    );
                                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                } else {
                                    let fr = self.cf.cp.add_fieldref(&cowner, &name, &cfs.info.desc);
                                    self.cb.emit_op_u16(op::GETFIELD, fr);
                                }
                                return Ok(cfs.info);
                            }
                        }
                    }
                }
                if name == "size" {
                    if let Some(receiver) = self.find_local("this") {
                        let interface = match receiver.info.internal_class.as_deref() {
                            Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap") => Some("java/util/Map"),
                            Some("java/util/Collection" | "java/util/List" | "java/util/ArrayList"
                                | "java/util/Set" | "java/util/LinkedHashSet") => Some("java/util/Collection"),
                            _ => None,
                        };
                        if let Some(interface) = interface {
                            self.cb.emit_load(JvmType::Ref, receiver.slot);
                            let method = self.cf.cp.add_interface_methodref(interface, "size", "()I");
                            self.cb.emit_invoke_interface(method, 1);
                            return Ok(TypeInfo::primitive(JvmType::Int, "I"));
                        }
                    }
                }
                if let Some(top) = self.compiler.top_props.get(&name).cloned() {
                    self.emit_static_property_read(&top);
                    return Ok(top.info);
                }
                if let Some(receiver) = self.find_local("this") {
                    if let Some(property) = self.compiler.extension_property(&name, &receiver.info).cloned() {
                        self.cb.emit_load(receiver.info.jvm, receiver.slot);
                        self.emit_property_receiver(&receiver.info, property.extension_receiver.as_ref().unwrap());
                        self.emit_static_property_read(&property);
                        return Ok(property.info);
                    }
                }
                if matches!(name.as_str(), "Unit" | "EmptyCoroutineContext")
                    && !self.compiler.classes.contains_key(&name)
                {
                    let class = if name == "Unit" { "kotlin/Unit" } else { "kotlin/coroutines/EmptyCoroutineContext" };
                    let info = TypeInfo::reference(class);
                    let singleton = self.cf.cp.add_fieldref(class, "INSTANCE", &info.desc);
                    self.cb.emit_op_u16(op::GETSTATIC, singleton);
                    return Ok(info);
                }
                // Singleton `object Foo` -> `GETSTATIC Foo.INSTANCE`!
                if let Some(cm) = self.compiler.classes.get(&name).cloned() {
                    if cm.kind == ClassKind::Object {
                        let fref = self.cf.cp.add_fieldref(
                            &cm.internal_name,
                            "INSTANCE",
                            &format!("L{};", cm.internal_name),
                        );
                        self.cb.emit_op_u16(op::GETSTATIC, fref);
                        return Ok(TypeInfo::reference(&cm.internal_name));
                    }
                    // Class with companion object referenced as value (e.g., `val c = Foo`)
                    if let (Some(comp_int), Some(comp_name)) =
                        (&cm.companion_internal, &cm.companion_name)
                    {
                        let fref = self.cf.cp.add_fieldref(
                            &cm.internal_name,
                            comp_name,
                            &format!("L{comp_int};"),
                        );
                        self.cb.emit_op_u16(op::GETSTATIC, fref);
                        return Ok(TypeInfo::reference(comp_int));
                    }
                }
                // Kotlin `Unit` object value
                if name == "Unit" {
                    self.cb.emit_u8(op::ACONST_NULL);
                    return Ok(TypeInfo::reference("java/lang/Object"));
                }
                self.cb.emit_u8(op::ACONST_NULL);
                Ok(TypeInfo::reference("java/lang/Object"))
            }
            Expr::This { .. } => {
                if let Some(lv) = self.find_local("this") {
                    self.load_local(&lv);
                    return Ok(lv.info);
                }
                self.cb.emit_load(JvmType::Ref, 0);
                Ok(self
                    .this_internal
                    .as_deref()
                    .map(TypeInfo::reference)
                    .unwrap_or_else(|| TypeInfo::reference("java/lang/Object")))
            }
            Expr::Super { .. } => {
                self.cb.emit_load(JvmType::Ref, 0);
                let sup = self
                    .this_internal
                    .as_deref()
                    .and_then(|ti| self.compiler.resolve_class_meta(ti))
                    .map(|cm| cm.super_internal.clone())
                    .unwrap_or_else(|| "java/lang/Object".to_string());
                Ok(TypeInfo::reference(&sup))
            }
            Expr::Parenthesized { inner, .. } | Expr::Labeled { expr: inner, .. } => {
                self.emit_expr_in_position(inner, need_value, tail_position)
            }
            Expr::Block(bid) => self.emit_block_in_position(bid, need_value, tail_position),
            Expr::Unary {
                op: u_op, operand, ..
            } => self.emit_unary(u_op, operand),
            Expr::Binary {
                left,
                op: b_op,
                right,
                ..
            } => self.emit_binary(left, b_op, right, tail_position),
            Expr::Call {
                callee,
                type_args,
                args,
                trailing_lambda,
                ..
            } => self.emit_call(callee, type_args, args, trailing_lambda, tail_position),
            Expr::MemberAccess {
                receiver,
                member,
                is_safe,
                ..
            } => self.emit_member_access(receiver, member, is_safe),
            Expr::IndexAccess {
                receiver, indices, ..
            } => {
                let idxs = self.compiler.file.expr_ids(indices).to_vec();
                let recv_info = self.emit_expr(receiver)?;
                if idxs.is_empty() {
                    self.emit_pop(&recv_info);
                    self.cb.emit_u8(op::ACONST_NULL);
                    return Ok(TypeInfo::reference("java/lang/Object"));
                }
                // Check user class operator `fun get(...)` first!
                if let Some(ref cls_int) = recv_info.internal_class {
                    if let Some((owner, is_if, msig)) =
                        self.compiler.find_class_method(cls_int, "get", idxs.len())
                    {
                        for (i, &ie) in idxs.iter().enumerate() {
                            let ii = self.emit_expr(ie)?;
                            if let Some(want) = msig.params.get(i) {
                                self.coerce_to(&ii, want);
                            }
                        }
                        if is_if {
                            let mut slots = 1u8;
                            for p in &msig.params {
                                slots += p.jvm.slots() as u8;
                            }
                            let m = self
                                .cf
                                .cp
                                .add_interface_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_invoke_interface(m, slots);
                        } else {
                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        return Ok(msig.ret);
                    }
                    if matches!(
                        cls_int.as_str(),
                        "java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap"
                    ) {
                        let ki = self.emit_expr(idxs[0])?;
                        let _ = self.emit_box(&ki);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Map",
                            "get",
                            "(Ljava/lang/Object;)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        return Ok(TypeInfo::reference("java/lang/Object"));
                    }
                }
                let idx_info = self.emit_expr(idxs[0])?;
                self.coerce_to(&idx_info, &TypeInfo::primitive(JvmType::Int, "I"));
                if let Some(elem_jvm) = recv_info.array_elem {
                    return Ok(self.emit_array_load(elem_jvm));
                }
                if recv_info.desc == "Ljava/lang/String;" {
                    let m = self
                        .cf
                        .cp
                        .add_methodref("java/lang/String", "charAt", "(I)C");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    return Ok(TypeInfo::primitive(JvmType::Char, "C"));
                }
                let m = self.cf.cp.add_interface_methodref(
                    "java/util/List",
                    "get",
                    "(I)Ljava/lang/Object;",
                );
                self.cb.emit_invoke_interface(m, 2);
                Ok(TypeInfo::reference("java/lang/Object"))
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                let ct = self.emit_expr(condition)?;
                self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                let else_br = self.cb.emit_branch(op::IFEQ);
                if !need_value || else_branch.is_none() {
                    let then_ti = self.emit_expr_in_position(then_branch, false, tail_position)?;
                    self.emit_pop(&then_ti);
                    if let Some(eb) = else_branch {
                        let end_br = if !then_ti.is_never {
                            Some(self.cb.emit_branch(op::GOTO))
                        } else {
                            None
                        };
                        self.cb.patch_branch(else_br);
                        let else_ti = self.emit_expr_in_position(eb, false, tail_position)?;
                        self.emit_pop(&else_ti);
                        if let Some(ep) = end_br {
                            self.cb.patch_branch(ep);
                        }
                        if then_ti.is_never && else_ti.is_never {
                            return Ok(TypeInfo::never());
                        }
                    } else {
                        self.cb.patch_branch(else_br);
                    }
                    return Ok(TypeInfo::void());
                }
                let eb = else_branch.unwrap();
                let then_guess = self.guess_expr_type(then_branch);
                let else_guess = self.guess_expr_type(eb);
                let target_ti = JvmCompiler::unify_types(&then_guess, &else_guess);
                let use_val = target_ti.jvm != JvmType::Void && !target_ti.is_never;

                let then_ti = self.emit_expr_in_position(then_branch, use_val, tail_position)?;
                if !then_ti.is_never {
                    if use_val {
                        self.coerce_to(&then_ti, &target_ti);
                    } else {
                        self.emit_pop(&then_ti);
                    }
                }
                let end_br = if !then_ti.is_never {
                    Some(self.cb.emit_branch(op::GOTO))
                } else {
                    None
                };
                self.cb.patch_branch(else_br);
                let else_ti = self.emit_expr_in_position(eb, use_val, tail_position)?;
                if !else_ti.is_never {
                    if use_val {
                        self.coerce_to(&else_ti, &target_ti);
                    } else {
                        self.emit_pop(&else_ti);
                    }
                }
                if let Some(ep) = end_br {
                    self.cb.patch_branch(ep);
                }
                if then_ti.is_never && else_ti.is_never {
                    Ok(TypeInfo::never())
                } else if use_val {
                    Ok(target_ti)
                } else {
                    Ok(TypeInfo::void())
                }
            }
            Expr::When {
                subject,
                subject_var,
                entries,
                ..
            } => self.emit_when(subject, subject_var, entries, need_value, tail_position),
            Expr::TryCatch {
                try_block,
                catch_clauses,
                finally_block,
                ..
            } => {
                // A recursive call in a try, catch, or finally must remain a call.
                let tail_call = self.tail_call.take();
                let result = self.emit_try_catch(try_block, catch_clauses, finally_block, need_value);
                self.tail_call = tail_call;
                result
            }
            Expr::Return { value, label, .. } => {
                if let Some(v) = value {
                    let got = self.emit_expr_in_position(v, true, label.is_none())?;
                    if !got.is_never {
                        if self.ret_info.jvm == JvmType::Void {
                            self.emit_pop(&got);
                            self.emit_enclosing_finally_blocks()?;
                            self.cb.emit_u8(op::RETURN);
                        } else {
                            self.coerce_to(&got, self.ret_info);
                            if !self.finally_stack.is_empty() {
                                let tmp = self.alloc_temp(self.ret_info.clone());
                                self.cb.emit_store(self.ret_info.jvm, tmp);
                                self.emit_enclosing_finally_blocks()?;
                                self.cb.emit_load(self.ret_info.jvm, tmp);
                            }
                            self.cb.emit_return(self.ret_info.jvm);
                        }
                    }
                } else {
                    self.emit_enclosing_finally_blocks()?;
                    self.cb.emit_u8(op::RETURN);
                }
                Ok(TypeInfo::never())
            }
            Expr::Throw { value, .. } => {
                let got = self.emit_expr(value)?;
                if !got.is_never {
                    self.coerce_to(&got, &TypeInfo::reference("java/lang/Throwable"));
                    self.cb.emit_u8(op::ATHROW);
                }
                Ok(TypeInfo::never())
            }
            Expr::Break { label, .. } => {
                let target_idx = if let Some(lbl) = label {
                    let lname = self.compiler.file.str(lbl.name);
                    self.loop_stack
                        .iter()
                        .rposition(|l| l.label.as_deref() == Some(lname))
                } else {
                    self.loop_stack.len().checked_sub(1)
                };
                if let Some(idx) = target_idx {
                    let br = self.cb.emit_branch(op::GOTO);
                    self.loop_stack[idx].break_patches.push(br);
                    Ok(TypeInfo::never())
                } else {
                    Ok(TypeInfo::void())
                }
            }
            Expr::Continue { label, .. } => {
                let target_idx = if let Some(lbl) = label {
                    let lname = self.compiler.file.str(lbl.name);
                    self.loop_stack
                        .iter()
                        .rposition(|l| l.label.as_deref() == Some(lname))
                } else {
                    self.loop_stack.len().checked_sub(1)
                };
                if let Some(idx) = target_idx {
                    if let Some(pc) = self.loop_stack[idx].continue_pc {
                        self.cb.emit_branch_to(op::GOTO, pc);
                    } else {
                        let br = self.cb.emit_branch(op::GOTO);
                        self.loop_stack[idx].continue_patches.push(br);
                    }
                }
                Ok(TypeInfo::never())
            }
            Expr::IsCheck {
                expr: inner,
                negated,
                type_ref,
                ..
            } => {
                let got = self.emit_expr(inner)?;
                let _ = self.emit_box(&got);
                let target = self.compiler.type_ref_info(type_ref);
                let cls_name = Self::boxed_internal_name(&target);
                let cls_idx = self.cf.cp.add_class(&cls_name);
                self.cb.emit_op_u16(op::INSTANCEOF, cls_idx);
                if negated {
                    self.cb.emit_u8(op::ICONST_1);
                    self.cb.emit_u8(op::IXOR);
                }
                Ok(TypeInfo::primitive(JvmType::Boolean, "Z"))
            }
            Expr::AsCast {
                expr: inner,
                is_safe,
                type_ref,
                ..
            } => {
                let got = self.emit_expr(inner)?;
                let target = self.compiler.type_ref_info(type_ref);
                if is_safe {
                    let _ = self.emit_box(&got);
                    let cls_name = Self::boxed_internal_name(&target);
                    let c = self.cf.cp.add_class(&cls_name);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INSTANCEOF, c);
                    let ok_br = self.cb.emit_branch(op::IFNE);
                    self.cb.emit_u8(op::POP);
                    self.cb.emit_u8(op::ACONST_NULL);
                    let end_br = self.cb.emit_branch(op::GOTO);
                    self.cb.patch_branch(ok_br);
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                    self.cb.patch_branch(end_br);
                    let res = TypeInfo {
                        jvm: JvmType::Ref,
                        desc: format!("L{cls_name};"),
                        internal_class: Some(cls_name),
                        array_elem: target.array_elem,
                        nullable_prim: if target.is_primitive() {
                            Some(target.jvm)
                        } else {
                            None
                        },
                        is_never: false,
                    };
                    return Ok(res);
                }
                let is_nullable_target = self.compiler.type_can_be_null(type_ref);
                if let Some(ref cls) = target.internal_class {
                    let _ = self.emit_box(&got);
                    if !is_nullable_target {
                        // In Kotlin, `null as NonNullType` throws NullPointerException!
                        self.cb.emit_u8(op::DUP);
                        let nn_br = self.cb.emit_branch(op::IFNONNULL);
                        let npe = self.cf.cp.add_class("java/lang/NullPointerException");
                        let npe_init = self.cf.cp.add_methodref("java/lang/NullPointerException", "<init>", "()V");
                        self.cb.emit_op_u16(op::NEW, npe);
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_op_u16(op::INVOKESPECIAL, npe_init);
                        self.cb.emit_u8(op::ATHROW);
                        self.cb.patch_branch(nn_br);
                    }
                    let c = self.cf.cp.add_class(cls);
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                } else if target.array_elem.is_some() {
                    let c = self.cf.cp.add_class(&target.desc);
                    self.cb.emit_op_u16(op::CHECKCAST, c);
                } else {
                    self.coerce_to(&got, &target);
                }
                Ok(target)
            }
            Expr::Lambda { params, body, .. } => self.emit_lambda_object(params, body),
            Expr::AnonymousFun { params, body, .. } => match body {
                FunctionBody::Block(bid) => self.emit_lambda_object(params, bid),
                FunctionBody::Expr(eid) => self.emit_expr_lambda_object(params, eid),
            },
            Expr::ObjectLiteral {
                super_types,
                init_blocks,
                members,
                ..
            } => self.emit_object_literal(super_types, init_blocks, members),
            Expr::CallableRef {
                receiver_type,
                receiver_expr,
                member,
                is_class_ref,
                ..
            } => self.emit_callable_ref(receiver_type, receiver_expr, member, is_class_ref),
            Expr::AssignmentExpr {
                target,
                op: tok_op,
                value,
                ..
            } => {
                self.emit_assignment(target, tok_op, value)?;
                Ok(TypeInfo::void())
            }
        }
    }

    fn emit_enclosing_finally_blocks(&mut self) -> Result<(), CodegenError> {
        let saved = std::mem::take(self.finally_stack);
        let mut remaining = saved.clone();
        while let Some(fb) = remaining.pop() {
            *self.finally_stack = remaining.clone();
            let _ = self.emit_block(fb, false)?;
        }
        *self.finally_stack = saved;
        Ok(())
    }

    fn emit_try_catch(
        &mut self,
        try_block: BlockId,
        catch_slice: CatchSlice,
        finally_block: Option<BlockId>,
        need_value: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let catches = self.compiler.file.catch_clauses(catch_slice).to_vec();
        // Predict unified result type if used as expression
        let mut target_ti = if need_value {
            let stmts = self
                .compiler
                .file
                .stmts(self.compiler.file.block(try_block).statements);
            let mut acc = if let Some(Statement::Expr(last_e)) = stmts.last() {
                self.guess_expr_type(*last_e)
            } else {
                TypeInfo::void()
            };
            for cc in &catches {
                let cstmts = self
                    .compiler
                    .file
                    .stmts(self.compiler.file.block(cc.block).statements);
                if let Some(Statement::Expr(last_e)) = cstmts.last() {
                    let ct = self.guess_expr_type(*last_e);
                    acc = JvmCompiler::unify_types(&acc, &ct);
                }
            }
            acc
        } else {
            TypeInfo::void()
        };
        if target_ti.is_never {
            target_ti = TypeInfo::void();
        }
        let use_val = need_value && target_ti.jvm != JvmType::Void;
        let res_slot = if use_val {
            let s = self.alloc_temp(target_ti.clone());
            self.emit_default_zero(&target_ti);
            self.cb.emit_store(target_ti.jvm, s);
            Some(s)
        } else {
            None
        };

        if let Some(fb) = finally_block {
            self.finally_stack.push(fb);
        }

        let try_start = self.cb.pc() as u16;
        let try_ti = self.emit_block(try_block, use_val)?;
        if let Some(rs) = res_slot {
            if !try_ti.is_never {
                self.coerce_to(&try_ti, &target_ti);
                self.cb.emit_store(target_ti.jvm, rs);
            }
        } else {
            self.emit_pop(&try_ti);
        }
        let try_end = self.cb.pc() as u16;

        // Pop finally before emitting normal-exit finally inline so inner returns don't duplicate
        if finally_block.is_some() {
            self.finally_stack.pop();
        }
        if let Some(fb) = finally_block {
            if !try_ti.is_never {
                let _ = self.emit_block(fb, false)?;
            }
        }
        let mut end_patches = Vec::new();
        if !try_ti.is_never {
            end_patches.push(self.cb.emit_branch(op::GOTO));
        }

        // Emit each catch clause handler
        let mut catch_ranges: Vec<(u16, u16)> = Vec::new();
        for cc in &catches {
            let handler_pc = self.cb.pc() as u16;
            let ex_ti = self.compiler.type_ref_info(cc.param_type);
            let raw_cls = ex_ti
                .internal_class
                .as_deref()
                .unwrap_or("java/lang/Throwable");
            let ex_cls = if self.compiler.is_throwable_class(raw_cls) {
                raw_cls
            } else {
                "java/lang/Throwable"
            };
            let catch_idx = self.cf.cp.add_class(ex_cls);
            if try_end > try_start {
                self.cb.exception_table.push(ExceptionHandler {
                    start_pc: try_start,
                    end_pc: try_end,
                    handler_pc,
                    catch_type: catch_idx,
                });
            }
            self.locals.push(FastMap::default());
            let ex_name = self.compiler.file.str(cc.param_name.name).to_string();
            let ex_slot = self.alloc_local(&ex_name, TypeInfo::reference(ex_cls));
            self.cb.emit_store(JvmType::Ref, ex_slot);

            if let Some(fb) = finally_block {
                self.finally_stack.push(fb);
            }
            let c_start = self.cb.pc() as u16;
            let c_ti = self.emit_block(cc.block, use_val)?;
            if let Some(rs) = res_slot {
                if !c_ti.is_never {
                    self.coerce_to(&c_ti, &target_ti);
                    self.cb.emit_store(target_ti.jvm, rs);
                }
            } else {
                self.emit_pop(&c_ti);
            }
            let c_end = self.cb.pc() as u16;
            if c_end > c_start {
                catch_ranges.push((c_start, c_end));
            }
            if finally_block.is_some() {
                self.finally_stack.pop();
            }
            self.locals.pop();

            if let Some(fb) = finally_block {
                if !c_ti.is_never {
                    let _ = self.emit_block(fb, false)?;
                }
            }
            if !c_ti.is_never {
                end_patches.push(self.cb.emit_branch(op::GOTO));
            }
        }

        // Catch-all handler (`catch_type = 0`) to run `finally` on uncaught exception and rethrow!
        if let Some(fb) = finally_block {
            let any_handler_pc = self.cb.pc() as u16;
            let mut added = false;
            if try_end > try_start {
                self.cb.exception_table.push(ExceptionHandler {
                    start_pc: try_start,
                    end_pc: try_end,
                    handler_pc: any_handler_pc,
                    catch_type: 0,
                });
                added = true;
            }
            for (cs, ce) in catch_ranges {
                self.cb.exception_table.push(ExceptionHandler {
                    start_pc: cs,
                    end_pc: ce,
                    handler_pc: any_handler_pc,
                    catch_type: 0,
                });
                added = true;
            }
            if added {
                let ex_tmp = self.alloc_temp(TypeInfo::reference("java/lang/Throwable"));
                self.cb.emit_store(JvmType::Ref, ex_tmp);
                let _ = self.emit_block(fb, false)?;
                self.cb.emit_load(JvmType::Ref, ex_tmp);
                self.cb.emit_u8(op::ATHROW);
            }
        }

        for ep in end_patches {
            self.cb.patch_branch(ep);
        }
        if let Some(rs) = res_slot {
            self.cb.emit_load(target_ti.jvm, rs);
            Ok(target_ti)
        } else {
            Ok(TypeInfo::void())
        }
    }

    fn emit_object_literal(
        &mut self,
        super_types: SuperSlice,
        init_blocks: BlockSlice,
        members: DeclSlice,
    ) -> Result<TypeInfo, CodegenError> {
        let aid = self.compiler.anon_counter;
        self.compiler.anon_counter += 1;
        let anon_name = format!("{}$anon${aid}", self.compiler.main_internal);

        let mut super_internal = "java/lang/Object".to_string();
        let mut super_args: Vec<ValueArgument> = Vec::new();
        let mut interfaces = Vec::new();
        for sup in self.compiler.file.supers(super_types).to_vec() {
            let ti = self.compiler.type_ref_info(sup.type_ref);
            if let Some(ref si) = ti.internal_class {
                if let Some(sm) = self.compiler.resolve_class_meta(si) {
                    if sm.is_interface {
                        interfaces.push(si.clone());
                    } else {
                        super_internal = si.clone();
                        if let Some(a) = sup.args {
                            super_args = self.compiler.file.args(a).to_vec();
                        }
                    }
                } else if matches!(
                    si.as_str(),
                    "java/lang/Comparable"
                        | "java/lang/Iterable"
                        | "java/util/Iterator"
                        | "java/lang/Runnable"
                        | "java/lang/AutoCloseable"
                        | "java/io/Closeable"
                        | "java/lang/Cloneable"
                        | "java/io/Serializable"
                        | "java/util/Comparator"
                        | "java/util/function/Function"
                        | "java/util/function/Supplier"
                        | "java/util/function/Consumer"
                        | "java/util/function/Predicate"
                        | coroutines::CONTINUATION
                        | "kotlin/coroutines/jvm/internal/CoroutineStackFrame"
                ) {
                    interfaces.push(si.clone());
                }
            }
        }

        let mut cf = ClassFileBuilder::new(&anon_name, &super_internal, ACC_PUBLIC | ACC_SUPER);
        for iface in &interfaces {
            cf.add_interface(iface);
        }

        // Register fields and methods of anonymous object
        let mut fields = Vec::new();
        let mut methods: FastMap<String, Vec<MethodSig>> = FastMap::default();
        let member_ids = self.compiler.file.decl_ids(members).to_vec();
        for &mid in &member_ids {
            match *self.compiler.file.decl(mid) {
                Declaration::Property(p) => {
                    let pname = self.compiler.file.str(p.name.name).to_string();
                    let info = p
                        .type_ref
                        .map(|t| self.compiler.type_ref_info(t))
                        .or_else(|| p.initializer.map(|e| self.compiler.guess_expr_type(e)))
                        .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
                    cf.add_field(ACC_PUBLIC, &pname, &info.desc);
                    fields.push(FieldSig {
                        owner_internal: None,
                        extension_receiver: None,
                        name: pname,
                        info,
                        has_getter: p.getter.is_some(),
                        has_setter: p.setter.is_some(),
                    });
                }
                Declaration::Function(f) => {
                    let mname = self.compiler.file.str(f.name.name).to_string();
                    let mut params = Vec::new();
                    let mut pnames = Vec::new();
                    let mut pdefs = Vec::new();
                    for p in self.compiler.file.params(f.params) {
                        params.push(
                            p.type_ref
                                .map(|t| self.compiler.type_ref_info(t))
                                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object")),
                        );
                        pnames.push(self.compiler.file.str(p.name.name).to_string());
                        pdefs.push(p.default_value);
                    }
                    let ret = f
                        .return_type
                        .map(|t| self.compiler.type_ref_info(t))
                        .or_else(|| match f.body {
                            Some(FunctionBody::Expr(e)) => Some(self.compiler.guess_expr_type(e)),
                            _ => None,
                        })
                        .unwrap_or_else(TypeInfo::void);
                    let desc = JvmCompiler::build_desc(&params, &ret);
                    methods.entry(mname.clone()).or_default().push(MethodSig {
                        name: mname,
                        desc,
                        params,
                        param_names: pnames,
                        param_defaults: pdefs,
                        linked_defaults: None,
                        reflected_parameters: Vec::new(),
                        vararg_idx: None,
                        ret,
                        has_receiver: false,
                        is_static: false,
                        is_abstract: false,
                        owner_internal: Some(anon_name.clone()),
                    });
                }
                _ => {}
            }
        }

        let mut captures = Vec::new();
        let own_names: FastMap<String, ()> = fields.iter().map(|field| (field.name.clone(), ())).collect();
        for &id in &member_ids {
            let mut seen = own_names.clone();
            match *self.compiler.file.decl(id) {
                Declaration::Property(property) => {
                    if let Some(initializer) = property.initializer {
                        self.walk_expr_idents(initializer, &mut seen, &mut captures);
                    }
                }
                Declaration::Function(function) => {
                    for param in self.compiler.file.params(function.params) {
                        seen.insert(self.compiler.file.str(param.name.name).to_owned(), ());
                    }
                    match function.body {
                        Some(FunctionBody::Block(body)) => self.walk_block_idents(body, &mut seen, &mut captures),
                        Some(FunctionBody::Expr(expr)) => self.walk_expr_idents(expr, &mut seen, &mut captures),
                        None => {}
                    }
                }
                _ => {}
            }
        }
        for &body in self.compiler.file.block_ids(init_blocks) {
            self.walk_block_idents(body, &mut own_names.clone(), &mut captures);
        }
        for arg in &super_args {
            self.walk_expr_idents(arg.value, &mut FastMap::default(), &mut captures);
        }
        // Reified operands appear in the type AST rather than the expression walker.
        for scope in self.locals.iter().rev() {
            let mut type_bindings: Vec<_> = scope.iter().filter(|(name, _)| name.starts_with("$k3type$")).collect();
            type_bindings.sort_by_key(|(name, _)| *name);
            captures.extend(type_bindings.into_iter().map(|(name, local)| (name.clone(), local.clone())));
        }
        let mut seen = FastMap::default();
        captures.retain(|(name, _)| seen.insert(name.clone(), ()).is_none());
        let mut ctor_desc = String::from("(");
        for (index, (_, local)) in captures.iter().enumerate() {
            cf.add_field(ACC_PRIVATE | ACC_FINAL, &format!("cap${index}"), local.storage_desc());
            ctor_desc.push_str(local.storage_desc());
        }
        ctor_desc.push_str(")V");
        if !captures.is_empty() {
            self.compiler.anonymous_captures.insert(anon_name.clone(), captures.clone());
        }

        // Register meta so `this` field/method access works inside anonymous class
        let anon_meta = ClassMeta {
            name: anon_name.clone(),
            internal_name: anon_name.clone(),
            kind: ClassKind::Object,
            is_interface: false,
            is_data: false,
            is_abstract: false,
            super_internal: super_internal.clone(),
            super_name: None,
            interfaces: interfaces.clone(),
            ctor_desc: ctor_desc.clone(),
            ctor_params: Vec::new(),
            ctor_defaults: Vec::new(),
            linked_ctor_defaults: None,
            ctor_vararg_idx: None,
            secondary_ctors: Vec::new(),
            fields: fields.clone(),
            methods: methods.clone(),
            enum_entries: Vec::new(),
            companion_internal: None,
            companion_name: None,
            decl_id: None,
        };
        self.compiler
            .classes_by_internal
            .insert(anon_name.clone(), anon_name.clone());
        self.compiler.classes.insert(anon_name.clone(), anon_meta);

        // Emit `<init>`
        let mut init_cb = CodeBuilder::new();
        let mut init_locals = vec![FastMap::default()];
        init_locals[0].insert(
            "this".to_string(),
            LocalVar {
                slot: 0,
                info: TypeInfo::reference(&anon_name), cell: false
            },
        );
        let mut next_s = 1u16;
        for (name, local) in &captures {
            init_locals[0].insert(name.clone(), LocalVar { slot: next_s, info: local.info.clone(), cell: local.cell });
            next_s += local.storage_jvm().slots();
        }
        let mut max_l = next_s.max(4);
        let mut lp = Vec::new();
        let mut fn_s = Vec::new();
        let void_ret = TypeInfo::void();
        init_cb.emit_load(JvmType::Ref, 0);
        if let Some(sm) = self.compiler.resolve_class_meta(&super_internal).cloned() {
            let mut mg = MethodGen {
                compiler: self.compiler,
                cf: &mut cf,
                cb: &mut init_cb,
                locals: &mut init_locals,
                next_slot: &mut next_s,
                max_locals: &mut max_l,
                loop_stack: &mut lp,
                finally_stack: &mut fn_s,
                local_fns: FastMap::default(),
                this_internal: Some(anon_name.clone()),
                ret_info: &void_ret,
                tail_call: None,
            };
            let pt: Vec<TypeInfo> = sm.ctor_params.iter().map(|f| f.info.clone()).collect();
            let pn: Vec<String> = sm.ctor_params.iter().map(|f| f.name.clone()).collect();
            mg.emit_ordered_args(&super_args, None, &pt, &pn, &sm.ctor_defaults, sm.ctor_vararg_idx, 0)?;
            let s_init = mg.cf.cp.add_methodref(&sm.internal_name, "<init>", &sm.ctor_desc);
            mg.cb.emit_op_u16(op::INVOKESPECIAL, s_init);
        } else {
            let s_init = cf.cp.add_methodref(&super_internal, "<init>", "()V");
            init_cb.emit_op_u16(op::INVOKESPECIAL, s_init);
        }
        for (index, (name, local)) in captures.iter().enumerate() {
            let parameter = &init_locals[0][name];
            init_cb.emit_load(JvmType::Ref, 0);
            init_cb.emit_load(local.storage_jvm(), parameter.slot);
            let field = cf.cp.add_fieldref(&anon_name, &format!("cap${index}"), local.storage_desc());
            init_cb.emit_op_u16(op::PUTFIELD, field);
        }
        for &mid in &member_ids {
            if let Declaration::Property(p) = *self.compiler.file.decl(mid) {
                if let Some(init_e) = p.initializer {
                    let pname = self.compiler.file.str(p.name.name).to_string();
                    if let Some(fs) = fields.iter().find(|f| f.name == pname) {
                        let mut mg = MethodGen {
                            compiler: self.compiler,
                            cf: &mut cf,
                            cb: &mut init_cb,
                            locals: &mut init_locals,
                            next_slot: &mut next_s,
                            max_locals: &mut max_l,
                            loop_stack: &mut lp,
                            finally_stack: &mut fn_s,
                            local_fns: FastMap::default(),
                            this_internal: Some(anon_name.clone()),
                            ret_info: &void_ret,
                            tail_call: None,
                        };
                        mg.cb.emit_load(JvmType::Ref, 0);
                        let got = mg.emit_expr(init_e)?;
                        mg.coerce_to(&got, &fs.info);
                        let fr = mg.cf.cp.add_fieldref(&anon_name, &pname, &fs.info.desc);
                        mg.cb.emit_op_u16(op::PUTFIELD, fr);
                    }
                }
            }
        }
        for ib in self.compiler.file.block_ids(init_blocks).to_vec() {
            let mut mg = MethodGen {
                compiler: self.compiler,
                cf: &mut cf,
                cb: &mut init_cb,
                locals: &mut init_locals,
                next_slot: &mut next_s,
                max_locals: &mut max_l,
                loop_stack: &mut lp,
                finally_stack: &mut fn_s,
                local_fns: FastMap::default(),
                this_internal: Some(anon_name.clone()),
                ret_info: &void_ret,
                tail_call: None,
            };
            let _ = mg.emit_block(ib, false)?;
        }
        init_cb.emit_u8(op::RETURN);
        cf.add_method(ACC_PUBLIC, "<init>", &ctor_desc, Some(init_cb.finish(32, max_l.max(4))));

        // Emit methods + copy transitive super-interface default methods + bridges onto anonymous class!
        let mut anon_emitted: FastMap<(String, String), ()> = FastMap::default();
        for &mid in &member_ids {
            if let Declaration::Function(f) = *self.compiler.file.decl(mid) {
                let mname = self.compiler.file.str(f.name.name).to_string();
                if let Some(sig) = methods.get(&mname).and_then(|v| v.first()).cloned() {
                    if anon_emitted.contains_key(&(mname.clone(), sig.desc.clone())) {
                        continue;
                    }
                    anon_emitted.insert((mname.clone(), sig.desc.clone()), ());
                    let code_attr = self.compiler.compile_function_body(
                        &mut cf,
                        &f,
                        Some(&anon_name),
                        &sig,
                        None,
                    )?;
                    cf.add_method(ACC_PUBLIC, &mname, &sig.desc, Some(code_attr));
                }
            }
        }
        if let Some(class) = self.compiler.resolve_class_meta(&anon_name) {
            self.compiler.emit_continuation_context_bridge(&mut cf, class);
        }
        let all_ifaces = self
            .compiler
            .collect_all_super_interfaces(&interfaces, Some(&super_internal));
        for iface_int in &all_ifaces {
            if let Some(imeta) = self.compiler.resolve_class_meta(iface_int).cloned() {
                if let Some(Declaration::Class(ic)) = imeta.decl_id.map(|id| *self.compiler.file.decl(id)) {
                    let imembers = self.compiler.file.decl_ids(ic.members).to_vec();
                    let mut im_idx: FastMap<String, usize> = FastMap::default();
                    for &imid in &imembers {
                        if let Declaration::Function(ifn) = *self.compiler.file.decl(imid) {
                            let mname = self.compiler.file.str(ifn.name.name).to_string();
                            let idx = im_idx.entry(mname.clone()).or_insert(0);
                            let cur_idx = *idx;
                            *idx += 1;
                            if ifn.body.is_none() {
                                continue;
                            }
                            let Some(sig) = imeta.methods.get(&mname).and_then(|v| v.get(cur_idx)).cloned() else {
                                continue;
                            };
                            if anon_emitted.contains_key(&(mname.clone(), sig.desc.clone())) {
                                continue;
                            }
                            anon_emitted.insert((mname.clone(), sig.desc.clone()), ());
                            let code_attr = self.compiler.compile_function_body(
                                &mut cf,
                                &ifn,
                                Some(&anon_name),
                                &sig,
                                None,
                            )?;
                            cf.add_method(ACC_PUBLIC, &mname, &sig.desc, Some(code_attr));
                        }
                    }
                }
            }
        }
        // Emit bridge methods for anonymous object overriding generic/covariant super/interface methods
        let mut anc_sigs: Vec<MethodSig> = Vec::new();
        if let Some(sm) = self.compiler.resolve_class_meta(&super_internal).cloned() {
            for sigs in sm.methods.values() {
                anc_sigs.extend(sigs.iter().cloned());
            }
        }
        for iface_int in &all_ifaces {
            if let Some(im) = self.compiler.resolve_class_meta(iface_int) {
                for sigs in im.methods.values() {
                    anc_sigs.extend(sigs.iter().cloned());
                }
            }
        }
        for asig in anc_sigs {
            if anon_emitted.contains_key(&(asig.name.clone(), asig.desc.clone())) {
                continue;
            }
            if let Some(tsig) = methods
                .get(&asig.name)
                .and_then(|v| v.iter().find(|s| s.params.len() == asig.params.len() && s.desc != asig.desc))
                .cloned()
            {
                anon_emitted.insert((asig.name.clone(), asig.desc.clone()), ());
                let mut bcb = CodeBuilder::new();
                let mut blocals = vec![FastMap::default()];
                let mut bnext = 1u16;
                for p in &asig.params {
                    bnext += p.jvm.slots().max(1);
                }
                let mut bmax = bnext.max(4);
                let mut blp = Vec::new();
                let mut bfn = Vec::new();
                {
                    let mut bmg = MethodGen {
                        compiler: self.compiler,
                        cf: &mut cf,
                        cb: &mut bcb,
                        locals: &mut blocals,
                        next_slot: &mut bnext,
                        max_locals: &mut bmax,
                        loop_stack: &mut blp,
                        finally_stack: &mut bfn,
                        local_fns: FastMap::default(),
                        this_internal: Some(anon_name.clone()),
                        ret_info: &asig.ret,
                        tail_call: None,
                    };
                    bmg.cb.emit_load(JvmType::Ref, 0);
                    let mut pslot = 1u16;
                    for (ap, tp) in asig.params.iter().zip(tsig.params.iter()) {
                        bmg.cb.emit_load(ap.jvm, pslot);
                        bmg.coerce_to(ap, tp);
                        pslot += ap.jvm.slots().max(1);
                    }
                    let m = bmg.cf.cp.add_methodref(&anon_name, &tsig.name, &tsig.desc);
                    bmg.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    if asig.ret.jvm == JvmType::Void {
                        bmg.emit_pop(&tsig.ret);
                        bmg.cb.emit_u8(op::RETURN);
                    } else {
                        bmg.coerce_to(&tsig.ret, &asig.ret);
                        bmg.cb.emit_return(asig.ret.jvm);
                    }
                }
                cf.add_method(ACC_PUBLIC | 0x0040 | 0x1000, &asig.name, &asig.desc, Some(bcb.finish(32, bmax.max(4))));
            }
        }

        self.compiler.entries.push(JarEntry {
            name: format!("{anon_name}.class"),
            data: cf.to_bytes(),
        });

        let c_idx = self.cf.cp.add_class(&anon_name);
        let init_m = self.cf.cp.add_methodref(&anon_name, "<init>", &ctor_desc);
        self.cb.emit_op_u16(op::NEW, c_idx);
        self.cb.emit_u8(op::DUP);
        for (_, local) in &captures {
            self.cb.emit_load(local.storage_jvm(), local.slot);
        }
        self.cb.emit_op_u16(op::INVOKESPECIAL, init_m);
        Ok(TypeInfo::reference(&anon_name))
    }

    fn emit_callable_ref(
        &mut self,
        receiver_type: Option<TypeId>,
        receiver_expr: Option<ExprId>,
        member: Ident,
        is_class_ref: bool,
    ) -> Result<TypeInfo, CodegenError> {
        if is_class_ref {
            return self.emit_kotlin_class_literal(receiver_type, receiver_expr);
        }
        // `::foo`, `obj::foo`, `Foo::bar` callable reference -> generate Function wrapper with full arity, defaults & bound receiver!
        let mname = self.compiler.file.str(member.name).to_string();
        // Check if bound expression receiver (not a bare class/type name!)
        let mut bound_recv_ti: Option<TypeInfo> = None;
        let mut static_cls_name: Option<String> = None;
        if let Some(re) = receiver_expr {
            if let Expr::Ident(rid) = *self.compiler.file.expr(re) {
                let rname = self.compiler.file.str(rid.name);
                if let Some(cm) = self.compiler.classes.get(rname).cloned() {
                    if cm.kind == ClassKind::Object {
                        let fref = self.cf.cp.add_fieldref(&cm.internal_name, "INSTANCE", &format!("L{};", cm.internal_name));
                        self.cb.emit_op_u16(op::GETSTATIC, fref);
                        bound_recv_ti = Some(TypeInfo::reference(&cm.internal_name));
                    } else if let (Some(comp_int), Some(comp_name)) = (&cm.companion_internal, &cm.companion_name) {
                        if self.compiler.find_class_method(comp_int, &mname, 0).is_some()
                            || self.compiler.find_class_method(comp_int, &mname, 1).is_some()
                            || self.compiler.find_class_field(comp_int, &mname).is_some()
                        {
                            let fref = self.cf.cp.add_fieldref(&cm.internal_name, comp_name, &format!("L{comp_int};"));
                            self.cb.emit_op_u16(op::GETSTATIC, fref);
                            bound_recv_ti = Some(TypeInfo::reference(comp_int));
                        } else {
                            static_cls_name = Some(cm.internal_name.clone());
                        }
                    } else {
                        static_cls_name = Some(cm.internal_name.clone());
                    }
                } else if self.find_local(rname).is_some()
                    || self.compiler.top_props.contains_key(rname)
                    || self.this_internal.as_deref().and_then(|ti| self.compiler.find_class_field(ti, rname)).is_some()
                {
                    bound_recv_ti = Some(self.emit_expr(re)?);
                } else {
                    static_cls_name = Some(rname.to_string());
                }
            } else {
                // Arbitrary receiver expression (`provider()::render`, `1::foo`, etc.) -> evaluate ONCE right now!
                bound_recv_ti = Some(self.emit_expr(re)?);
            }
        }

        // Resolve target method/property:
        // (invoke_kind: 0=top_static, 1=virtual, 2=interface, 3=field_get, 4=top_prop_get, owner, name, desc, sig_opt, field_ti_opt)
        enum RefTarget {
            TopFn(MethodSig),
            MemberFn(String, bool, MethodSig),
            MemberField(String, FieldSig),
            TopProp(FieldSig),
            Ctor(ClassMeta),
        }
        let target: Option<RefTarget> = if let Some(ref bti) = bound_recv_ti {
            if let Some(ref ci) = bti.internal_class {
                if let Some((owner, is_if, msig)) = self
                    .compiler
                    .find_class_method(ci, &mname, 0)
                    .or_else(|| self.compiler.find_class_method(ci, &mname, 1))
                {
                    Some(RefTarget::MemberFn(owner, is_if, msig))
                } else if let Some((owner, fs)) = self.compiler.find_class_field(ci, &mname) {
                    Some(RefTarget::MemberField(owner, fs))
                } else {
                    self.compiler
                        .top_fns
                        .get(&mname)
                        .and_then(|v| {
                            v.iter()
                                .find(|s| s.has_receiver && s.params.first().is_some_and(|p| p.desc == bti.desc))
                                .or_else(|| v.iter().find(|s| s.has_receiver))
                                .or_else(|| v.first())
                        })
                        .cloned()
                        .map(RefTarget::TopFn)
                }
            } else {
                // Primitive bound receiver (`1::foo`, `true::foo`) -> match extension function by receiver JVM type!
                self.compiler
                    .top_fns
                    .get(&mname)
                    .and_then(|v| {
                        v.iter()
                            .find(|s| s.has_receiver && s.params.first().is_some_and(|p| p.jvm == bti.jvm))
                            .or_else(|| v.iter().find(|s| s.has_receiver))
                            .or_else(|| v.first())
                    })
                    .cloned()
                    .map(RefTarget::TopFn)
            }
        } else if let Some(ref sc) = static_cls_name {
            if let Some((owner, is_if, msig)) = self
                .compiler
                .find_class_method(sc, &mname, 0)
                .or_else(|| self.compiler.find_class_method(sc, &mname, 1))
            {
                Some(RefTarget::MemberFn(owner, is_if, msig))
            } else if let Some((owner, fs)) = self.compiler.find_class_field(sc, &mname) {
                Some(RefTarget::MemberField(owner, fs))
            } else {
                self.compiler
                    .top_fns
                    .get(&mname)
                    .and_then(|v| v.first())
                    .cloned()
                    .map(RefTarget::TopFn)
            }
        } else if let Some(sig) = self.compiler.top_fns.get(&mname).and_then(|v| v.first()).cloned() {
            Some(RefTarget::TopFn(sig))
        } else if let Some(tp) = self.compiler.top_props.get(&mname).cloned() {
            Some(RefTarget::TopProp(tp))
        } else if let Some(cm) = self.compiler.classes.get(&mname).cloned() {
            if !cm.is_interface && cm.kind != ClassKind::Object {
                Some(RefTarget::Ctor(cm))
            } else {
                None
            }
        } else {
            None
        };

        if let Some(tgt) = target {
            let rid = self.compiler.lambda_counter;
            self.compiler.lambda_counter += 1;
            let ref_cls = format!("{}$ref${rid}", self.compiler.main_internal);
            let bound = usize::from(bound_recv_ti.is_some());
            let metadata = match &tgt {
                RefTarget::TopFn(signature) => reflection::CallableReference {
                    owner: signature.owner_internal.clone().unwrap_or_else(|| self.compiler.main_internal.clone()),
                    name: signature.name.clone(),
                    signature: format!("{}{}", signature.name, signature.desc),
                    arity: signature.params.len().saturating_sub(bound * usize::from(signature.has_receiver)),
                    property: false, top_level: true,
                },
                RefTarget::MemberFn(owner, _, signature) => reflection::CallableReference {
                    owner: owner.clone(), name: signature.name.clone(),
                    signature: format!("{}{}", signature.name, signature.desc),
                    arity: signature.params.len() + 1 - bound, property: false, top_level: false,
                },
                RefTarget::Ctor(class) => reflection::CallableReference {
                    owner: class.internal_name.clone(), name: "<init>".to_owned(),
                    signature: format!("<init>{}", class.ctor_desc),
                    arity: class.ctor_params.len(), property: false, top_level: false,
                },
                RefTarget::TopProp(field) | RefTarget::MemberField(_, field) => {
                    let (owner, top_level) = match &tgt {
                        RefTarget::MemberField(owner, _) => (owner.clone(), false),
                        _ => (field.owner_internal.clone().unwrap_or_else(|| self.compiler.main_internal.clone()), true),
                    };
                    reflection::CallableReference {
                        owner, name: field.name.clone(), signature: format!("get${}(){}", field.name, field.info.desc),
                        arity: if top_level { 0 } else { 1 - bound }, property: true, top_level,
                    }
                }
            };
            let mut cf = ClassFileBuilder::new(&ref_cls, metadata.superclass(), ACC_PUBLIC | ACC_SUPER);
            cf.add_interface("java/util/function/Function");
            let mut ctor_desc = String::from("(");
            if let Some(ref bti) = bound_recv_ti {
                cf.add_field(ACC_PRIVATE | ACC_FINAL, "cap$recv", &bti.desc);
                ctor_desc.push_str(&bti.desc);
            }
            ctor_desc.push_str(")V");
            let mut init_cb = CodeBuilder::new();
            metadata.initialize(&mut cf, &mut init_cb, bound_recv_ti.as_ref());
            if let Some(ref bti) = bound_recv_ti {
                init_cb.emit_load(JvmType::Ref, 0);
                init_cb.emit_load(bti.jvm, 1);
                let fr = cf.cp.add_fieldref(&ref_cls, "cap$recv", &bti.desc);
                init_cb.emit_op_u16(op::PUTFIELD, fr);
            }
            init_cb.emit_u8(op::RETURN);
            cf.add_method(ACC_PUBLIC, "<init>", &ctor_desc, Some(init_cb.finish(8, 4)));

            let mut ap = CodeBuilder::new();
            let mut locals = vec![FastMap::default()];
            let mut ns = 2u16;
            let mut ml = 6u16;
            let mut lp = Vec::new();
            let mut fs_stack = Vec::new();
            let obj_ret = TypeInfo::reference("java/lang/Object");
            {
                let mut mg = MethodGen {
                    compiler: self.compiler,
                    cf: &mut cf,
                    cb: &mut ap,
                    locals: &mut locals,
                    next_slot: &mut ns,
                    max_locals: &mut ml,
                    loop_stack: &mut lp,
                    finally_stack: &mut fs_stack,
                    local_fns: FastMap::default(),
                    this_internal: None,
                    ret_info: &obj_ret,
                    tail_call: None,
                };
                match tgt {
                    RefTarget::TopFn(sig) => {
                        let start_idx = if let Some(ref bti) = bound_recv_ti {
                            if sig.has_receiver && !sig.params.is_empty() {
                                mg.cb.emit_load(JvmType::Ref, 0);
                                let fr = mg.cf.cp.add_fieldref(&ref_cls, "cap$recv", &bti.desc);
                                mg.cb.emit_op_u16(op::GETFIELD, fr);
                                mg.coerce_to(bti, &sig.params[0]);
                                1usize
                            } else {
                                0usize
                            }
                        } else {
                            0usize
                        };
                        let rem = sig.params.len().saturating_sub(start_idx);
                        if rem == 1 {
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &sig.params[start_idx]);
                        } else if rem > 1 {
                            // If runtime arg is Object[], unpack; otherwise pass arg as param[0] and defaults/zeros for rest!
                            let arr_c = mg.cf.cp.add_class("[Ljava/lang/Object;");
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.cb.emit_op_u16(op::INSTANCEOF, arr_c);
                            let not_arr = mg.cb.emit_branch(op::IFEQ);
                            // Array branch: unpack Object[]
                            let aslot = mg.alloc_temp(TypeInfo::array_of(JvmType::Ref));
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.cb.emit_op_u16(op::CHECKCAST, arr_c);
                            mg.cb.emit_store(JvmType::Ref, aslot);
                            let mut pslots = Vec::new();
                            for (i, p) in sig.params[start_idx..].iter().enumerate() {
                                let sl = mg.alloc_temp(p.clone());
                                mg.emit_default_zero(p);
                                mg.cb.emit_store(p.jvm, sl);
                                mg.cb.emit_load(JvmType::Ref, aslot);
                                mg.cb.emit_u8(op::ARRAYLENGTH);
                                mg.cb.emit_push_int(&mut mg.cf.cp, i as i64);
                                let skip_el = mg.cb.emit_branch(op::IF_ICMPLE);
                                mg.cb.emit_load(JvmType::Ref, aslot);
                                mg.cb.emit_push_int(&mut mg.cf.cp, i as i64);
                                mg.cb.emit_u8(op::AALOAD);
                                mg.coerce_to(&TypeInfo::reference("java/lang/Object"), p);
                                mg.cb.emit_store(p.jvm, sl);
                                let done_el = mg.cb.emit_branch(op::GOTO);
                                mg.cb.patch_branch(skip_el);
                                if let Some(def_e) = sig.param_defaults.get(i).copied().flatten() {
                                    let dv = mg.emit_expr(def_e)?;
                                    mg.coerce_to(&dv, p);
                                    mg.cb.emit_store(p.jvm, sl);
                                }
                                mg.cb.patch_branch(done_el);
                                pslots.push((sl, p.clone()));
                            }
                            let done_unpack = mg.cb.emit_branch(op::GOTO);
                            mg.cb.patch_branch(not_arr);
                            // Non-array branch: slot 1 is first param, remaining use defaults/zeros
                            for (i, (sl, p)) in pslots.iter().enumerate() {
                                if i == 0 {
                                    mg.cb.emit_load(JvmType::Ref, 1);
                                    mg.coerce_to(&TypeInfo::reference("java/lang/Object"), p);
                                    mg.cb.emit_store(p.jvm, *sl);
                                } else if let Some(def_e) = sig.param_defaults.get(i).copied().flatten() {
                                    let dv = mg.emit_expr(def_e)?;
                                    mg.coerce_to(&dv, p);
                                    mg.cb.emit_store(p.jvm, *sl);
                                } else {
                                    mg.emit_default_zero(p);
                                    mg.cb.emit_store(p.jvm, *sl);
                                }
                            }
                            mg.cb.patch_branch(done_unpack);
                            for (sl, p) in &pslots {
                                mg.cb.emit_load(p.jvm, *sl);
                            }
                        }
                        let owner = sig.owner_internal.as_deref().unwrap_or(&mg.compiler.main_internal);
                        let m = mg.cf.cp.add_methodref(owner, &sig.name, &sig.desc);
                        mg.cb.emit_op_u16(op::INVOKESTATIC, m);
                        if sig.ret.jvm == JvmType::Void {
                            mg.cb.emit_u8(op::ACONST_NULL);
                        } else {
                            let _ = mg.emit_box(&sig.ret);
                        }
                        mg.cb.emit_u8(op::ARETURN);
                    }
                    RefTarget::MemberFn(owner, is_if, sig) => {
                        if let Some(ref bti) = bound_recv_ti {
                            mg.cb.emit_load(JvmType::Ref, 0);
                            let fr = mg.cf.cp.add_fieldref(&ref_cls, "cap$recv", &bti.desc);
                            mg.cb.emit_op_u16(op::GETFIELD, fr);
                            mg.coerce_to(bti, &TypeInfo::reference(&owner));
                            for (i, p) in sig.params.iter().enumerate() {
                                if i == 0 {
                                    mg.cb.emit_load(JvmType::Ref, 1);
                                    mg.coerce_to(&TypeInfo::reference("java/lang/Object"), p);
                                } else if let Some(def_e) = sig.param_defaults.get(i).copied().flatten() {
                                    let dv = mg.emit_expr(def_e)?;
                                    mg.coerce_to(&dv, p);
                                } else {
                                    mg.emit_default_zero(p);
                                }
                            }
                        } else {
                            // Unbound `Foo::bar`: arg 0 is receiver!
                            if sig.params.is_empty() {
                                mg.cb.emit_load(JvmType::Ref, 1);
                                mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &TypeInfo::reference(&owner));
                            } else {
                                let arr_c = mg.cf.cp.add_class("[Ljava/lang/Object;");
                                mg.cb.emit_load(JvmType::Ref, 1);
                                mg.cb.emit_op_u16(op::CHECKCAST, arr_c);
                                let aslot = mg.alloc_temp(TypeInfo::array_of(JvmType::Ref));
                                mg.cb.emit_store(JvmType::Ref, aslot);
                                mg.cb.emit_load(JvmType::Ref, aslot);
                                mg.cb.emit_u8(op::ICONST_0);
                                mg.cb.emit_u8(op::AALOAD);
                                mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &TypeInfo::reference(&owner));
                                for (i, p) in sig.params.iter().enumerate() {
                                    mg.cb.emit_load(JvmType::Ref, aslot);
                                    mg.cb.emit_push_int(&mut mg.cf.cp, (i + 1) as i64);
                                    mg.cb.emit_u8(op::AALOAD);
                                    mg.coerce_to(&TypeInfo::reference("java/lang/Object"), p);
                                }
                            }
                        }
                        if is_if {
                            let mut slots = 1u8;
                            for p in &sig.params {
                                slots += p.jvm.slots() as u8;
                            }
                            let m = mg.cf.cp.add_interface_methodref(&owner, &sig.name, &sig.desc);
                            mg.cb.emit_invoke_interface(m, slots);
                        } else {
                            let m = mg.cf.cp.add_methodref(&owner, &sig.name, &sig.desc);
                            mg.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        if sig.ret.jvm == JvmType::Void {
                            mg.cb.emit_u8(op::ACONST_NULL);
                        } else {
                            let _ = mg.emit_box(&sig.ret);
                        }
                        mg.cb.emit_u8(op::ARETURN);
                    }
                    RefTarget::MemberField(owner, fs) => {
                        if let Some(ref bti) = bound_recv_ti {
                            mg.cb.emit_load(JvmType::Ref, 0);
                            let fr = mg.cf.cp.add_fieldref(&ref_cls, "cap$recv", &bti.desc);
                            mg.cb.emit_op_u16(op::GETFIELD, fr);
                            mg.coerce_to(bti, &TypeInfo::reference(&owner));
                        } else {
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &TypeInfo::reference(&owner));
                        }
                        if fs.has_getter {
                            let m = mg.cf.cp.add_methodref(&owner, &format!("get${}", fs.name), &format!("(){}", fs.info.desc));
                            mg.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let fr = mg.cf.cp.add_fieldref(&owner, &fs.name, &fs.info.desc);
                            mg.cb.emit_op_u16(op::GETFIELD, fr);
                        }
                        let _ = mg.emit_box(&fs.info);
                        mg.cb.emit_u8(op::ARETURN);
                    }
                    RefTarget::TopProp(tp) => {
                        let main_int = tp.owner_internal.as_deref().unwrap_or(&mg.compiler.main_internal).to_owned();
                        if tp.has_getter {
                            let m = mg.cf.cp.add_methodref(&main_int, &format!("get${}", tp.name), &format!("(){}", tp.info.desc));
                            mg.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            let fr = mg.cf.cp.add_fieldref(&main_int, &tp.name, &tp.info.desc);
                            mg.cb.emit_op_u16(op::GETSTATIC, fr);
                        }
                        let _ = mg.emit_box(&tp.info);
                        mg.cb.emit_u8(op::ARETURN);
                    }
                    RefTarget::Ctor(cm) => {
                        let cls_idx = mg.cf.cp.add_class(&cm.internal_name);
                        mg.cb.emit_op_u16(op::NEW, cls_idx);
                        mg.cb.emit_u8(op::DUP);
                        if cm.ctor_params.len() == 1 {
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &cm.ctor_params[0].info);
                        } else if cm.ctor_params.len() > 1 {
                            let arr_c = mg.cf.cp.add_class("[Ljava/lang/Object;");
                            mg.cb.emit_load(JvmType::Ref, 1);
                            mg.cb.emit_op_u16(op::CHECKCAST, arr_c);
                            let aslot = mg.alloc_temp(TypeInfo::array_of(JvmType::Ref));
                            mg.cb.emit_store(JvmType::Ref, aslot);
                            for (i, cp) in cm.ctor_params.iter().enumerate() {
                                mg.cb.emit_load(JvmType::Ref, aslot);
                                mg.cb.emit_push_int(&mut mg.cf.cp, i as i64);
                                mg.cb.emit_u8(op::AALOAD);
                                mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &cp.info);
                            }
                        }
                        let init = mg.cf.cp.add_methodref(&cm.internal_name, "<init>", &cm.ctor_desc);
                        mg.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        mg.cb.emit_u8(op::ARETURN);
                    }
                }
            }
            cf.add_method(
                ACC_PUBLIC,
                "apply",
                "(Ljava/lang/Object;)Ljava/lang/Object;",
                Some(ap.finish(32, ml.max(6))),
            );
            metadata.emit_invocation_bridges(&mut cf, &ref_cls);
            self.compiler.entries.push(JarEntry {
                name: format!("{ref_cls}.class"),
                data: cf.to_bytes(),
            });
            // Construct `$ref$N(cap$recv?)` (remember bound_recv_ti is ALREADY on stack if Some!)
            let cidx = self.cf.cp.add_class(&ref_cls);
            let im = self.cf.cp.add_methodref(&ref_cls, "<init>", &ctor_desc);
            if let Some(ref bti) = bound_recv_ti {
                let rtmp = self.alloc_temp(bti.clone());
                self.cb.emit_store(bti.jvm, rtmp);
                self.cb.emit_op_u16(op::NEW, cidx);
                self.cb.emit_u8(op::DUP);
                self.cb.emit_load(bti.jvm, rtmp);
                self.cb.emit_op_u16(op::INVOKESPECIAL, im);
            } else {
                self.cb.emit_op_u16(op::NEW, cidx);
                self.cb.emit_u8(op::DUP);
                self.cb.emit_op_u16(op::INVOKESPECIAL, im);
            }
            return Ok(TypeInfo::reference("java/util/function/Function"));
        }
        if let Some(ref bti) = bound_recv_ti {
            self.emit_pop(bti);
        }
        self.cb.emit_u8(op::ACONST_NULL);
        Ok(TypeInfo::reference("java/lang/Object"))
    }

    fn emit_unary(&mut self, u_op: UnaryOp, operand: ExprId) -> Result<TypeInfo, CodegenError> {
        match u_op {
            UnaryOp::PreInc | UnaryOp::PreDec | UnaryOp::PostInc | UnaryOp::PostDec => {
                let delta: i8 = if matches!(u_op, UnaryOp::PreInc | UnaryOp::PostInc) {
                    1
                } else {
                    -1
                };
                let is_post = matches!(u_op, UnaryOp::PostInc | UnaryOp::PostDec);
                let op_fn = if delta > 0 { "inc" } else { "dec" };
                match *self.compiler.file.expr(operand) {
                    Expr::Ident(id) => {
                        let name = self.compiler.file.str(id.name).to_string();
                        if let Some(lv) = self.find_local(&name) {
                            if is_post {
                                self.load_local(&lv);
                            }
                            if lv.info.jvm == JvmType::Int && !lv.cell {
                                self.cb.emit_iinc_u16(lv.slot, delta);
                            } else if lv.info.jvm == JvmType::Ref {
                                self.load_local(&lv);
                                if let Some(ref ci) = lv.info.internal_class {
                                    if let Some((owner, is_if, msig)) = self.compiler.find_class_method(ci, op_fn, 0) {
                                        if is_if {
                                            let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                            self.cb.emit_invoke_interface(m, 1);
                                        } else {
                                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                        }
                                        self.coerce_to(&msig.ret, &lv.info);
                                        self.store_local(&lv);
                                    } else {
                                        let num_ti = Self::elem_type_info(lv.info.nullable_prim.unwrap_or(JvmType::Int));
                                        self.coerce_to(&lv.info, &num_ti);
                                        self.cb.emit_u8(op::ICONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::IADD } else { op::ISUB });
                                        let boxed = self.emit_box(&num_ti);
                                        self.coerce_to(&boxed, &lv.info);
                                        self.store_local(&lv);
                                    }
                                } else {
                                    self.store_local(&lv);
                                }
                            } else {
                                self.load_local(&lv);
                                match lv.info.jvm {
                                    JvmType::Long => {
                                        self.cb.emit_u8(op::LCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::LADD } else { op::LSUB });
                                    }
                                    JvmType::Float => {
                                        self.cb.emit_u8(op::FCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::FADD } else { op::FSUB });
                                    }
                                    JvmType::Double => {
                                        self.cb.emit_u8(op::DCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::DADD } else { op::DSUB });
                                    }
                                    _ => {
                                        self.cb.emit_u8(op::ICONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::IADD } else { op::ISUB });
                                        if lv.info.jvm == JvmType::Byte {
                                            self.cb.emit_u8(op::I2B);
                                        } else if lv.info.jvm == JvmType::Short {
                                            self.cb.emit_u8(op::I2S);
                                        } else if lv.info.jvm == JvmType::Char {
                                            self.cb.emit_u8(op::I2C);
                                        }
                                    }
                                }
                                self.store_local(&lv);
                            }
                            if !is_post {
                                self.load_local(&lv);
                            }
                            return Ok(lv.info);
                        }
                        // Support `++topVar` / `topVar++`!
                        if let Some(top) = self.compiler.top_props.get(&name).cloned() {
                            let fr = self.cf.cp.add_fieldref(
                                top.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal),
                                &top.name,
                                &top.info.desc,
                            );
                            self.cb.emit_op_u16(op::GETSTATIC, fr);
                            let tmp = self.alloc_temp(top.info.clone());
                            if is_post {
                                if top.info.jvm.slots() == 2 {
                                    self.cb.emit_u8(op::DUP2);
                                } else {
                                    self.cb.emit_u8(op::DUP);
                                }
                                self.cb.emit_store(top.info.jvm, tmp);
                            }
                            if top.info.jvm == JvmType::Ref {
                                if let Some(ref ci) = top.info.internal_class {
                                    if let Some((owner, is_if, msig)) = self.compiler.find_class_method(ci, op_fn, 0) {
                                        if is_if {
                                            let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                                            self.cb.emit_invoke_interface(m, 1);
                                        } else {
                                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                        }
                                        self.coerce_to(&msig.ret, &top.info);
                                    }
                                }
                            } else {
                                match top.info.jvm {
                                    JvmType::Long => {
                                        self.cb.emit_u8(op::LCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::LADD } else { op::LSUB });
                                    }
                                    JvmType::Float => {
                                        self.cb.emit_u8(op::FCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::FADD } else { op::FSUB });
                                    }
                                    JvmType::Double => {
                                        self.cb.emit_u8(op::DCONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::DADD } else { op::DSUB });
                                    }
                                    _ => {
                                        self.cb.emit_u8(op::ICONST_1);
                                        self.cb.emit_u8(if delta > 0 { op::IADD } else { op::ISUB });
                                    }
                                }
                            }
                            if !is_post {
                                if top.info.jvm.slots() == 2 {
                                    self.cb.emit_u8(op::DUP2);
                                } else {
                                    self.cb.emit_u8(op::DUP);
                                }
                                self.cb.emit_store(top.info.jvm, tmp);
                            }
                            self.cb.emit_op_u16(op::PUTSTATIC, fr);
                            self.cb.emit_load(top.info.jvm, tmp);
                            return Ok(top.info);
                        }
                        // Support `++field` / `field++` on `this`!
                        if let Some(ref this_cls) = self.this_internal.clone() {
                            if let Some((owner, fs)) = self.compiler.find_class_field(this_cls, &name) {
                                let fr = self.cf.cp.add_fieldref(&owner, &name, &fs.info.desc);
                                let tmp = self.alloc_temp(fs.info.clone());
                                self.emit_load_this();
                                self.cb.emit_u8(op::DUP);
                                self.cb.emit_op_u16(op::GETFIELD, fr);
                                if is_post {
                                    if fs.info.jvm.slots() == 2 {
                                        self.cb.emit_u8(op::DUP2);
                                    } else {
                                        self.cb.emit_u8(op::DUP);
                                    }
                                    self.cb.emit_store(fs.info.jvm, tmp);
                                }
                                if fs.info.jvm == JvmType::Ref {
                                    if let Some(ref ci) = fs.info.internal_class {
                                        if let Some((mowner, is_if, msig)) = self.compiler.find_class_method(ci, op_fn, 0) {
                                            if is_if {
                                                let m = self.cf.cp.add_interface_methodref(&mowner, &msig.name, &msig.desc);
                                                self.cb.emit_invoke_interface(m, 1);
                                            } else {
                                                let m = self.cf.cp.add_methodref(&mowner, &msig.name, &msig.desc);
                                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                            }
                                            self.coerce_to(&msig.ret, &fs.info);
                                        }
                                    }
                                } else {
                                    match fs.info.jvm {
                                        JvmType::Long => {
                                            self.cb.emit_u8(op::LCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::LADD } else { op::LSUB });
                                        }
                                        JvmType::Float => {
                                            self.cb.emit_u8(op::FCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::FADD } else { op::FSUB });
                                        }
                                        JvmType::Double => {
                                            self.cb.emit_u8(op::DCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::DADD } else { op::DSUB });
                                        }
                                        _ => {
                                            self.cb.emit_u8(op::ICONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::IADD } else { op::ISUB });
                                        }
                                    }
                                }
                                if !is_post {
                                    if fs.info.jvm.slots() == 2 {
                                        self.cb.emit_u8(op::DUP2);
                                    } else {
                                        self.cb.emit_u8(op::DUP);
                                    }
                                    self.cb.emit_store(fs.info.jvm, tmp);
                                }
                                self.cb.emit_op_u16(op::PUTFIELD, fr);
                                self.cb.emit_load(fs.info.jvm, tmp);
                                return Ok(fs.info);
                            }
                        }
                    }
                    Expr::MemberAccess { receiver, member, .. } => {
                        let mname = self.compiler.file.str(member.name).to_string();
                        let rti = self.emit_expr(receiver)?;
                        if let Some(ref cls_int) = rti.internal_class {
                            if let Some((owner, fs)) = self.compiler.find_class_field(cls_int, &mname) {
                                let fr = self.cf.cp.add_fieldref(&owner, &mname, &fs.info.desc);
                                let tmp = self.alloc_temp(fs.info.clone());
                                self.cb.emit_u8(op::DUP);
                                self.cb.emit_op_u16(op::GETFIELD, fr);
                                if is_post {
                                    if fs.info.jvm.slots() == 2 {
                                        self.cb.emit_u8(op::DUP2);
                                    } else {
                                        self.cb.emit_u8(op::DUP);
                                    }
                                    self.cb.emit_store(fs.info.jvm, tmp);
                                }
                                if fs.info.jvm == JvmType::Ref {
                                    if let Some(ref ci) = fs.info.internal_class {
                                        if let Some((mowner, is_if, msig)) = self.compiler.find_class_method(ci, op_fn, 0) {
                                            if is_if {
                                                let m = self.cf.cp.add_interface_methodref(&mowner, &msig.name, &msig.desc);
                                                self.cb.emit_invoke_interface(m, 1);
                                            } else {
                                                let m = self.cf.cp.add_methodref(&mowner, &msig.name, &msig.desc);
                                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                            }
                                            self.coerce_to(&msig.ret, &fs.info);
                                        }
                                    }
                                } else {
                                    match fs.info.jvm {
                                        JvmType::Long => {
                                            self.cb.emit_u8(op::LCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::LADD } else { op::LSUB });
                                        }
                                        JvmType::Float => {
                                            self.cb.emit_u8(op::FCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::FADD } else { op::FSUB });
                                        }
                                        JvmType::Double => {
                                            self.cb.emit_u8(op::DCONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::DADD } else { op::DSUB });
                                        }
                                        _ => {
                                            self.cb.emit_u8(op::ICONST_1);
                                            self.cb.emit_u8(if delta > 0 { op::IADD } else { op::ISUB });
                                        }
                                    }
                                }
                                if !is_post {
                                    if fs.info.jvm.slots() == 2 {
                                        self.cb.emit_u8(op::DUP2);
                                    } else {
                                        self.cb.emit_u8(op::DUP);
                                    }
                                    self.cb.emit_store(fs.info.jvm, tmp);
                                }
                                self.cb.emit_op_u16(op::PUTFIELD, fr);
                                self.cb.emit_load(fs.info.jvm, tmp);
                                return Ok(fs.info);
                            }
                        }
                        return Ok(rti);
                    }
                    _ => {}
                }
                self.emit_expr(operand)
            }
            UnaryOp::Neg => {
                let ti = self.emit_expr(operand)?;
                match ti.jvm {
                    JvmType::Long => {
                        self.cb.emit_u8(op::LNEG);
                        Ok(ti)
                    }
                    JvmType::Float => {
                        self.cb.emit_u8(op::FNEG);
                        Ok(ti)
                    }
                    JvmType::Double => {
                        self.cb.emit_u8(op::DNEG);
                        Ok(ti)
                    }
                    JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char => {
                        self.cb.emit_u8(op::INEG);
                        Ok(TypeInfo::primitive(JvmType::Int, "I"))
                    }
                    _ => {
                        self.coerce_to(&ti, &TypeInfo::primitive(JvmType::Int, "I"));
                        self.cb.emit_u8(op::INEG);
                        Ok(TypeInfo::primitive(JvmType::Int, "I"))
                    }
                }
            }
            UnaryOp::Pos => {
                let ti = self.emit_expr(operand)?;
                if matches!(ti.jvm, JvmType::Byte | JvmType::Short) {
                    Ok(TypeInfo::primitive(JvmType::Int, "I"))
                } else {
                    Ok(ti)
                }
            }
            UnaryOp::Not => {
                let ti = self.emit_expr(operand)?;
                self.coerce_to(&ti, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                let true_br = self.cb.emit_branch(op::IFEQ);
                self.cb.emit_u8(op::ICONST_0);
                let end_br = self.cb.emit_branch(op::GOTO);
                self.cb.patch_branch(true_br);
                self.cb.emit_u8(op::ICONST_1);
                self.cb.patch_branch(end_br);
                Ok(TypeInfo::primitive(JvmType::Boolean, "Z"))
            }
            UnaryOp::NotNull => {
                let ti = self.emit_expr(operand)?;
                if ti.jvm == JvmType::Ref {
                    // Emit null check like Kotlin (`if (x == null) throw NullPointerException()`)
                    self.cb.emit_u8(op::DUP);
                    let ok_br = self.cb.emit_branch(op::IFNONNULL);
                    let npe = self.cf.cp.add_class("java/lang/NullPointerException");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/lang/NullPointerException", "<init>", "()V");
                    self.cb.emit_op_u16(op::NEW, npe);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                }
                if let Some(prim) = ti.nullable_prim {
                    let prim_ti = Self::elem_type_info(prim);
                    self.coerce_to(&ti, &prim_ti);
                    Ok(prim_ti)
                } else {
                    Ok(ti)
                }
            }
        }
    }

    fn emit_container_membership(&mut self, rt: &TypeInfo, rslot: u16, lt: &TypeInfo, lslot: u16) {
        let progression_element = JvmCompiler::progression_element(rt);
        let range_endpoint = rt.internal_class.as_deref().and_then(|name| {
            if name.ends_with("K3FloatingRange") {
                Some(JvmType::Double)
            } else if name.ends_with("K3ComparableRange") {
                Some(JvmType::Ref)
            } else if progression_element.is_some() {
                Some(JvmType::Long)
            } else {
                None
            }
        });
        if let Some(endpoint) = range_endpoint {
            self.cb.emit_load(lt.jvm, lslot);
            let null_branch = self.emit_membership_null_check(lt);
            let ty = Self::elem_type_info(endpoint);
            if lt.jvm == JvmType::Ref
                && (progression_element == Some(JvmType::Char) || lt.nullable_prim == Some(JvmType::Char))
            {
                let char_type = Self::elem_type_info(JvmType::Char);
                self.coerce_to(lt, &char_type);
                self.coerce_to(&char_type, &ty);
            } else {
                self.coerce_to(lt, &ty);
            }
            let vslot = self.alloc_temp(ty.clone());
            self.cb.emit_store(endpoint, vslot);
            self.cb.emit_load(JvmType::Ref, rslot);
            self.cb.emit_load(endpoint, vslot);
            let owner = rt.internal_class.as_deref().unwrap();
            let m = self.cf.cp.add_methodref(owner, "contains", &format!("({})Z", ty.desc));
            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
            self.emit_membership_null_result(null_branch, false);
        } else if rt.desc == "Ljava/lang/String;" {
            self.cb.emit_load(JvmType::Ref, rslot);
            self.cb.emit_load(lt.jvm, lslot);
            if matches!(lt.internal_class.as_deref(), Some("java/lang/String" | "java/lang/CharSequence")) {
                let m = self.cf.cp.add_methodref(
                    "java/lang/String",
                    "contains",
                    "(Ljava/lang/CharSequence;)Z",
                );
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
            } else {
                self.coerce_to(lt, &TypeInfo::primitive(JvmType::Int, "I"));
                let m = self.cf.cp.add_methodref("java/lang/String", "indexOf", "(I)I");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                let f = self.cb.emit_branch(op::IFLT);
                self.cb.emit_u8(op::ICONST_1);
                let e = self.cb.emit_branch(op::GOTO);
                self.cb.patch_branch(f);
                self.cb.emit_u8(op::ICONST_0);
                self.cb.patch_branch(e);
            }
        } else if let Some(elem_jvm) = rt.array_elem {
            // Linear scan over array
            let aslot = rslot;
            let islot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
            self.cb.emit_u8(op::ICONST_0);
            self.cb.emit_store(JvmType::Int, islot);
            let top = self.cb.pc();
            self.cb.emit_load(JvmType::Int, islot);
            self.cb.emit_load(JvmType::Ref, aslot);
            self.cb.emit_u8(op::ARRAYLENGTH);
            let not_found = self.cb.emit_branch(op::IF_ICMPGE);
            self.cb.emit_load(JvmType::Ref, aslot);
            self.cb.emit_load(JvmType::Int, islot);
            let et = self.emit_array_load(elem_jvm);
            let found_br = if et.jvm == JvmType::Ref {
                self.cb.emit_load(lt.jvm, lslot);
                let _ = self.emit_box(lt);
                let m = self.cf.cp.add_methodref(
                    "java/util/Objects",
                    "equals",
                    "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                );
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                self.cb.emit_branch(op::IFNE)
            } else {
                self.cb.emit_load(lt.jvm, lslot);
                self.coerce_to(lt, &et);
                match et.jvm {
                    JvmType::Long => {
                        self.cb.emit_u8(op::LCMP);
                        self.cb.emit_branch(op::IFEQ)
                    }
                    JvmType::Float => {
                        self.cb.emit_u8(op::FCMPL);
                        self.cb.emit_branch(op::IFEQ)
                    }
                    JvmType::Double => {
                        self.cb.emit_u8(op::DCMPL);
                        self.cb.emit_branch(op::IFEQ)
                    }
                    _ => self.cb.emit_branch(op::IF_ICMPEQ),
                }
            };
            self.cb.emit_iinc_u16(islot, 1);
            self.cb.emit_branch_to(op::GOTO, top);
            self.cb.patch_branch(found_br);
            self.cb.emit_u8(op::ICONST_1);
            let done = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(not_found);
            self.cb.emit_u8(op::ICONST_0);
            self.cb.patch_branch(done);
        } else if let Some((owner, is_interface, signature)) = rt
            .internal_class
            .as_deref()
            .and_then(|class| self.compiler.find_class_method(class, "contains", 1))
            .filter(|(_, _, sig)| sig.params.len() == 1)
        {
            self.cb.emit_load(JvmType::Ref, rslot);
            self.cb.emit_load(lt.jvm, lslot);
            self.coerce_to(lt, &signature.params[0]);
            if is_interface {
                let method = self.cf.cp.add_interface_methodref(&owner, &signature.name, &signature.desc);
                self.cb.emit_invoke_interface(method, 1 + signature.params[0].jvm.slots() as u8);
            } else {
                let method = self.cf.cp.add_methodref(&owner, &signature.name, &signature.desc);
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, method);
            }
            self.coerce_to(&signature.ret, &Self::elem_type_info(JvmType::Boolean));
        } else {
            self.cb.emit_load(JvmType::Ref, rslot);
            self.cb.emit_load(lt.jvm, lslot);
            let _ = self.emit_box(lt);
            let (owner, method) = match rt.internal_class.as_deref() {
                Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap") =>
                    ("java/util/Map", "containsKey"),
                _ => ("java/util/Collection", "contains"),
            };
            let m = self.cf.cp.add_interface_methodref(owner, method, "(Ljava/lang/Object;)Z");
            self.cb.emit_invoke_interface(m, 2);
        }
    }

    fn emit_progression_value(
        &mut self,
        element: JvmType,
        first: (&TypeInfo, u16),
        last: (&TypeInfo, u16),
        inclusive: bool,
        descending: bool,
    ) -> TypeInfo {
        self.compiler.require_progression(element);
        let range = self.compiler.progression_type(element);
        let class = range.internal_class.as_deref().unwrap();
        let value = Self::elem_type_info(element);
        if inclusive {
            let class_index = self.cf.cp.add_class(class);
            self.cb.emit_op_u16(op::NEW, class_index);
            self.cb.emit_u8(op::DUP);
        }
        for (source, slot) in [first, last] {
            self.cb.emit_load(source.jvm, slot);
            self.coerce_to(source, &value);
        }
        if inclusive {
            let step = if element == JvmType::Long {
                self.cb.emit_u8(op::LCONST_1);
                if descending {
                    self.cb.emit_u8(op::LNEG);
                }
                "J"
            } else {
                self.cb.emit_u8(if descending { op::ICONST_M1 } else { op::ICONST_1 });
                "I"
            };
            let init = self.cf.cp.add_methodref(class, "<init>", &format!("({0}{0}{step})V", value.desc));
            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        } else {
            let factory = self.cf.cp.add_methodref(class, "until", &format!("({0}{0}){1}", value.desc, range.desc));
            self.cb.emit_op_u16(op::INVOKESTATIC, factory);
        }
        range
    }

    fn emit_progression_call(
        &mut self,
        receiver: &TypeInfo,
        bound: ExprId,
        descending: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let first = self.alloc_temp(receiver.clone());
        self.cb.emit_store(receiver.jvm, first);
        let right = self.emit_expr(bound)?;
        if right.is_never {
            return Ok(right);
        }
        let last = self.alloc_temp(right.clone());
        self.cb.emit_store(right.jvm, last);
        let element = JvmCompiler::progression_kind(receiver.jvm, right.jvm);
        Ok(self.emit_progression_value(element, (receiver, first), (&right, last), descending, descending))
    }

    fn emit_progression_step(
        &mut self,
        receiver: &TypeInfo,
        value: ExprId,
    ) -> Result<TypeInfo, CodegenError> {
        let class = receiver.internal_class.as_deref().unwrap();
        let step = Self::elem_type_info(if JvmCompiler::progression_element(receiver) == Some(JvmType::Long) {
            JvmType::Long
        } else {
            JvmType::Int
        });
        let slot = self.alloc_temp(receiver.clone());
        self.cb.emit_store(JvmType::Ref, slot);
        let argument = self.emit_expr(value)?;
        if argument.is_never {
            return Ok(argument);
        }
        self.coerce_to(&argument, &step);
        let arg_slot = self.alloc_temp(step.clone());
        self.cb.emit_store(step.jvm, arg_slot);
        self.cb.emit_load(JvmType::Ref, slot);
        self.cb.emit_load(step.jvm, arg_slot);
        let method = self.cf.cp.add_methodref(class, "step", &format!("({}){}", step.desc, receiver.desc));
        self.cb.emit_op_u16(op::INVOKEVIRTUAL, method);
        Ok(receiver.clone())
    }

    fn emit_membership_null_check(&mut self, candidate: &TypeInfo) -> Option<usize> {
        if candidate.jvm != JvmType::Ref {
            return None;
        }
        self.cb.emit_u8(op::DUP);
        Some(self.cb.emit_branch(op::IFNULL))
    }

    fn emit_membership_null_result(&mut self, null_branch: Option<usize>, negated: bool) {
        if let Some(branch) = null_branch {
            let end = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(branch);
            self.cb.emit_u8(op::POP);
            self.cb.emit_u8(if negated { op::ICONST_1 } else { op::ICONST_0 });
            self.cb.patch_branch(end);
        }
    }

    fn emit_binary(
        &mut self,
        left: ExprId,
        b_op: BinaryOp,
        right: ExprId,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        // Short-circuit `&&`, `||`, Elvis `?:`
        if b_op == BinaryOp::And {
            let lt = self.emit_expr(left)?;
            self.coerce_to(&lt, &TypeInfo::primitive(JvmType::Boolean, "Z"));
            let false_br = self.cb.emit_branch(op::IFEQ);
            let rt = self.emit_expr_in_position(right, true, tail_position)?;
            if rt.is_never {
                self.cb.patch_branch(false_br);
                self.cb.emit_u8(op::ICONST_0);
                return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
            }
            self.coerce_to(&rt, &TypeInfo::primitive(JvmType::Boolean, "Z"));
            let end_br = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(false_br);
            self.cb.emit_u8(op::ICONST_0);
            self.cb.patch_branch(end_br);
            return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
        }
        if b_op == BinaryOp::Or {
            let lt = self.emit_expr(left)?;
            self.coerce_to(&lt, &TypeInfo::primitive(JvmType::Boolean, "Z"));
            let true_br = self.cb.emit_branch(op::IFNE);
            let rt = self.emit_expr_in_position(right, true, tail_position)?;
            if rt.is_never {
                self.cb.patch_branch(true_br);
                self.cb.emit_u8(op::ICONST_1);
                return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
            }
            self.coerce_to(&rt, &TypeInfo::primitive(JvmType::Boolean, "Z"));
            let end_br = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(true_br);
            self.cb.emit_u8(op::ICONST_1);
            self.cb.patch_branch(end_br);
            return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
        }
        if b_op == BinaryOp::Elvis {
            let lt = self.emit_expr(left)?;
            let boxed_lt = self.emit_box(&lt);
            self.cb.emit_u8(op::DUP);
            let null_br = self.cb.emit_branch(op::IFNULL);
            let tmp_slot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
            self.cb.emit_store(JvmType::Ref, tmp_slot);
            let end_br = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(null_br);
            self.cb.emit_u8(op::POP);
            let rhs_terminates = Self::expr_always_terminates(self.compiler.file, right);
            let rt = self.emit_expr_in_position(right, true, tail_position)?;
            let rt_ti = if rhs_terminates || rt.is_never {
                TypeInfo::never()
            } else {
                let _ = self.emit_box(&rt);
                self.cb.emit_store(JvmType::Ref, tmp_slot);
                rt
            };
            self.cb.patch_branch(end_br);
            self.cb.emit_load(JvmType::Ref, tmp_slot);
            if let Some(prim) = lt.nullable_prim {
                if rt_ti.is_never || rt_ti.jvm == prim {
                    let result = Self::elem_type_info(prim);
                    self.coerce_to(&TypeInfo::reference("java/lang/Object"), &result);
                    return Ok(result);
                }
                if rt_ti.nullable_prim == Some(prim)
                    || matches!(self.compiler.file.expr(self.unwrap_parens(right)), Expr::NullLit { .. })
                {
                    let class = Self::boxed_internal_name(&lt);
                    let index = self.cf.cp.add_class(&class);
                    self.cb.emit_op_u16(op::CHECKCAST, index);
                    return Ok(lt);
                }
                return Ok(TypeInfo::reference("java/lang/Object"));
            }
            if !rt_ti.is_never && rt_ti.is_primitive() {
                self.coerce_to(&TypeInfo::reference("java/lang/Object"), &rt_ti);
                return Ok(rt_ti);
            }
            if boxed_lt.desc == "Ljava/lang/String;" && (rt_ti.is_never || rt_ti.desc == "Ljava/lang/String;") {
                let c = self.cf.cp.add_class("java/lang/String");
                self.cb.emit_op_u16(op::CHECKCAST, c);
                return Ok(TypeInfo::reference("java/lang/String"));
            }
            return Ok(TypeInfo::reference("java/lang/Object"));
        }

        if matches!(b_op, BinaryOp::RangeTo | BinaryOp::RangeUntil) {
            let lt = self.emit_expr(left)?;
            if lt.is_never {
                return Ok(lt);
            }
            let lslot = self.alloc_temp(lt.clone());
            self.cb.emit_store(lt.jvm, lslot);
            let rt = self.emit_expr(right)?;
            if rt.is_never {
                return Ok(rt);
            }
            let rslot = self.alloc_temp(rt.clone());
            self.cb.emit_store(rt.jvm, rslot);
            let range = self.compiler.range_value_type(&lt, &rt);
            if let Some(element) = JvmCompiler::progression_element(&range) {
                return Ok(self.emit_progression_value(
                    element, (&lt, lslot), (&rt, rslot), b_op == BinaryOp::RangeTo, false,
                ));
            }
            let owner = range.internal_class.as_deref().unwrap();
            let endpoint = if owner.ends_with("K3FloatingRange") {
                self.compiler.needs_floating_range_cls = true;
                JvmType::Double
            } else {
                self.compiler.needs_comparable_range_cls = true;
                JvmType::Ref
            };
            let ty = Self::elem_type_info(endpoint);
            let class = self.cf.cp.add_class(owner);
            self.cb.emit_op_u16(op::NEW, class);
            self.cb.emit_u8(op::DUP);
            self.cb.emit_load(lt.jvm, lslot);
            self.coerce_to(&lt, &ty);
            self.cb.emit_load(rt.jvm, rslot);
            self.coerce_to(&rt, &ty);
            self.cb.emit_u8(if b_op == BinaryOp::RangeTo { op::ICONST_1 } else { op::ICONST_0 });
            let init = self.cf.cp.add_methodref(owner, "<init>", &format!("({0}{0}Z)V", ty.desc));
            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
            return Ok(range);
        }

        // `x in y` / `x !in y`
        if matches!(b_op, BinaryOp::In | BinaryOp::NotIn) {
            let negated = b_op == BinaryOp::NotIn;
            let r_unwrapped = self.unwrap_parens(right);
            // Membership evaluates the receiver before the argument. Both range endpoints
            // must be evaluated even if the lower comparison alone decides the result.
            let inline_range = match *self.compiler.file.expr(r_unwrapped) {
                Expr::Binary { left, op: BinaryOp::RangeTo, right, .. } =>
                    Some((left, right, true, false)),
                Expr::Binary { left, op: BinaryOp::RangeUntil, right, .. } =>
                    Some((left, right, false, false)),
                Expr::Call { callee, args, .. } if args.len == 1 => {
                    if let Expr::MemberAccess { receiver, member, .. } =
                        *self.compiler.file.expr(callee)
                    {
                        let bound = self.compiler.file.args(args)[0].value;
                        match self.compiler.file.str(member.name) {
                            "until" => Some((receiver, bound, false, false)),
                            "downTo" => Some((receiver, bound, true, true)),
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let comparable_or_floating = inline_range.is_some_and(|(first, last, _, _)| {
                let first_hint = self.guess_expr_type(first);
                let last_hint = self.guess_expr_type(last);
                JvmCompiler::progression_element(&self.compiler.range_value_type(&first_hint, &last_hint)).is_none()
            });
            if let Some((first, last, inclusive, descending)) = inline_range.filter(|_| !comparable_or_floating) {
                let first_hint = self.guess_expr_type(first);
                let last_hint = self.guess_expr_type(last);
                let candidate_hint = self.guess_expr_type(left);
                let candidate_jvm = candidate_hint.nullable_prim.unwrap_or(candidate_hint.jvm);
                let compare_jvm = [JvmType::Double, JvmType::Float, JvmType::Long]
                    .into_iter()
                    .find(|&jvm| [first_hint.jvm, last_hint.jvm, candidate_jvm].contains(&jvm))
                    .unwrap_or(JvmType::Int);
                let compare_type = Self::elem_type_info(compare_jvm);
                let first_type = self.emit_expr(first)?;
                if first_type.is_never {
                    return Ok(first_type);
                }
                self.coerce_to(&first_type, &compare_type);
                let first_slot = self.alloc_temp(compare_type.clone());
                self.cb.emit_store(compare_jvm, first_slot);
                let last_type = self.emit_expr(last)?;
                if last_type.is_never {
                    return Ok(last_type);
                }
                self.coerce_to(&last_type, &compare_type);
                let last_slot = self.alloc_temp(compare_type.clone());
                self.cb.emit_store(compare_jvm, last_slot);
                let candidate_type = self.emit_expr(left)?;
                if candidate_type.is_never {
                    return Ok(candidate_type);
                }
                let null_branch = self.emit_membership_null_check(&candidate_type);
                if candidate_type.jvm == JvmType::Ref
                    && (candidate_type.nullable_prim == Some(JvmType::Char)
                        || [first_type.jvm, last_type.jvm].contains(&JvmType::Char))
                {
                    let char_type = Self::elem_type_info(JvmType::Char);
                    self.coerce_to(&candidate_type, &char_type);
                    self.coerce_to(&char_type, &compare_type);
                } else {
                    self.coerce_to(&candidate_type, &compare_type);
                }
                let candidate_slot = self.alloc_temp(compare_type);
                self.cb.emit_store(compare_jvm, candidate_slot);
                let (lower, upper) = if descending {
                    (last_slot, first_slot)
                } else {
                    (first_slot, last_slot)
                };
                let mut absent = Vec::new();
                for (bound, lower_bound) in [(lower, true), (upper, false)] {
                    self.cb.emit_load(compare_jvm, candidate_slot);
                    self.cb.emit_load(compare_jvm, bound);
                    let failed = match (compare_jvm, lower_bound, inclusive) {
                        (JvmType::Int, true, _) => op::IF_ICMPLT,
                        (JvmType::Int, false, true) => op::IF_ICMPGT,
                        (JvmType::Int, false, false) => op::IF_ICMPGE,
                        (jvm, _, _) => {
                            self.cb.emit_u8(match (jvm, lower_bound) {
                                (JvmType::Float, true) => op::FCMPL,
                                (JvmType::Float, false) => op::FCMPG,
                                (JvmType::Double, true) => op::DCMPL,
                                (JvmType::Double, false) => op::DCMPG,
                                _ => op::LCMP,
                            });
                            if lower_bound { op::IFLT }
                            else if inclusive { op::IFGT }
                            else { op::IFGE }
                        }
                    };
                    absent.push(self.cb.emit_branch(failed));
                }
                self.cb.emit_u8(if negated { op::ICONST_0 } else { op::ICONST_1 });
                let end = self.cb.emit_branch(op::GOTO);
                for branch in absent {
                    self.cb.patch_branch(branch);
                }
                self.cb.emit_u8(if negated { op::ICONST_1 } else { op::ICONST_0 });
                self.cb.patch_branch(end);
                self.emit_membership_null_result(null_branch, negated);
                return Ok(Self::elem_type_info(JvmType::Boolean));
            }
            let rt = self.emit_expr(right)?;
            if rt.is_never {
                return Ok(rt);
            }
            let rslot = self.alloc_temp(rt.clone());
            self.cb.emit_store(rt.jvm, rslot);
            let lt = self.emit_expr(left)?;
            if lt.is_never {
                return Ok(lt);
            }
            let lslot = self.alloc_temp(lt.clone());
            self.cb.emit_store(lt.jvm, lslot);
            self.emit_container_membership(&rt, rslot, &lt, lslot);
            if negated {
                self.cb.emit_u8(op::ICONST_1);
                self.cb.emit_u8(op::IXOR);
            }
            return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
        }

        let lt = self.emit_expr(left)?;
        if lt.is_never {
            return Ok(TypeInfo::never());
        }
        let rt = self.emit_expr(right)?;
        if rt.is_never {
            return Ok(TypeInfo::never());
        }

        // String concatenation with `+` (works whenever `lt` is String or `Object + String`!)
        if b_op == BinaryOp::Add
            && (lt.desc == "Ljava/lang/String;"
                || (lt.desc == "Ljava/lang/Object;" && rt.desc == "Ljava/lang/String;"))
        {
            self.emit_string_concat_pair(&lt, &rt);
            return Ok(TypeInfo::reference("java/lang/String"));
        }
        // Dynamic `Object + Object` (e.g. generic/lambda return values like `{ "O" }.let { it() } + ...`):
        // If runtime lhs is String, concatenate with StringBuilder; else unbox both as Number and add!
        if b_op == BinaryOp::Add && lt.desc == "Ljava/lang/Object;" && rt.desc == "Ljava/lang/Object;" {
            let rslot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
            let lslot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
            self.cb.emit_store(JvmType::Ref, rslot);
            self.cb.emit_store(JvmType::Ref, lslot);
            let str_c = self.cf.cp.add_class("java/lang/String");
            self.cb.emit_load(JvmType::Ref, lslot);
            self.cb.emit_op_u16(op::INSTANCEOF, str_c);
            let not_str = self.cb.emit_branch(op::IFEQ);
            // String branch
            self.cb.emit_load(JvmType::Ref, lslot);
            self.cb.emit_load(JvmType::Ref, rslot);
            self.emit_string_concat_pair(
                &TypeInfo::reference("java/lang/Object"),
                &TypeInfo::reference("java/lang/Object"),
            );
            let done_add = self.cb.emit_branch(op::GOTO);
            // Numeric branch
            self.cb.patch_branch(not_str);
            self.cb.emit_load(JvmType::Ref, lslot);
            self.coerce_to(
                &TypeInfo::reference("java/lang/Object"),
                &TypeInfo::primitive(JvmType::Int, "I"),
            );
            self.cb.emit_load(JvmType::Ref, rslot);
            self.coerce_to(
                &TypeInfo::reference("java/lang/Object"),
                &TypeInfo::primitive(JvmType::Int, "I"),
            );
            self.cb.emit_u8(op::IADD);
            let _ = self.emit_box(&TypeInfo::primitive(JvmType::Int, "I"));
            self.cb.patch_branch(done_add);
            return Ok(TypeInfo::reference("java/lang/Object"));
        }

        // Comparisons & equality
        if matches!(
            b_op,
            BinaryOp::Eq
                | BinaryOp::NotEq
                | BinaryOp::RefEq
                | BinaryOp::RefNotEq
                | BinaryOp::Lt
                | BinaryOp::Gt
                | BinaryOp::LtEq
                | BinaryOp::GtEq
        ) {
            if ([lt.jvm, rt.jvm].iter().any(|jvm| matches!(jvm, JvmType::Ref | JvmType::Void)))
                && matches!(
                    b_op,
                    BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::RefEq | BinaryOp::RefNotEq
                )
            {
                let right_is_null = matches!(*self.compiler.file.expr(right), Expr::NullLit { .. });
                let left_is_null = matches!(*self.compiler.file.expr(left), Expr::NullLit { .. });
                if right_is_null {
                    self.cb.emit_u8(op::POP); // pop null literal
                    if lt.jvm != JvmType::Ref {
                        self.emit_pop(&lt);
                        self.cb.emit_u8(if matches!(b_op, BinaryOp::Eq | BinaryOp::RefEq) {
                            op::ICONST_0
                        } else {
                            op::ICONST_1
                        });
                        return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                    }
                    let br = self.cb.emit_branch(if matches!(b_op, BinaryOp::Eq | BinaryOp::RefEq) {
                        op::IFNULL
                    } else {
                        op::IFNONNULL
                    });
                    self.cb.emit_u8(op::ICONST_0);
                    let end = self.cb.emit_branch(op::GOTO);
                    self.cb.patch_branch(br);
                    self.cb.emit_u8(op::ICONST_1);
                    self.cb.patch_branch(end);
                    return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                } else if left_is_null {
                    if rt.jvm != JvmType::Ref {
                        self.emit_pop(&rt);
                        self.cb.emit_u8(op::POP);
                        self.cb.emit_u8(if matches!(b_op, BinaryOp::Eq | BinaryOp::RefEq) {
                            op::ICONST_0
                        } else {
                            op::ICONST_1
                        });
                        return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                    }
                    let tmp = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                    self.cb.emit_store(JvmType::Ref, tmp);
                    self.cb.emit_u8(op::POP);
                    self.cb.emit_load(JvmType::Ref, tmp);
                    let br = self.cb.emit_branch(if matches!(b_op, BinaryOp::Eq | BinaryOp::RefEq) {
                        op::IFNULL
                    } else {
                        op::IFNONNULL
                    });
                    self.cb.emit_u8(op::ICONST_0);
                    let end = self.cb.emit_branch(op::GOTO);
                    self.cb.patch_branch(br);
                    self.cb.emit_u8(op::ICONST_1);
                    self.cb.patch_branch(end);
                    return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                } else {
                    // Ensure BOTH sides are boxed refs!
                    let r_slot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                    let _ = self.emit_box(&rt);
                    self.cb.emit_store(JvmType::Ref, r_slot);
                    let _ = self.emit_box(&lt);
                    self.cb.emit_load(JvmType::Ref, r_slot);
                    if matches!(b_op, BinaryOp::RefEq | BinaryOp::RefNotEq) {
                        let br = self.cb.emit_branch(if b_op == BinaryOp::RefEq {
                            op::IF_ACMPEQ
                        } else {
                            op::IF_ACMPNE
                        });
                        self.cb.emit_u8(op::ICONST_0);
                        let end = self.cb.emit_branch(op::GOTO);
                        self.cb.patch_branch(br);
                        self.cb.emit_u8(op::ICONST_1);
                        self.cb.patch_branch(end);
                        return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                    }
                    let m = self.cf.cp.add_methodref(
                        "java/util/Objects",
                        "equals",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                    );
                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                    if b_op == BinaryOp::NotEq {
                        self.cb.emit_u8(op::ICONST_1);
                        self.cb.emit_u8(op::IXOR);
                    }
                    return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                }
            }

            // Comparable ordering on String/Comparable refs (`"a" < "b"`)
            if lt.desc == "Ljava/lang/String;" && rt.desc == "Ljava/lang/String;" {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/String", "compareTo", "(Ljava/lang/String;)I");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                let true_br = match b_op {
                    BinaryOp::Lt => self.cb.emit_branch(op::IFLT),
                    BinaryOp::Gt => self.cb.emit_branch(op::IFGT),
                    BinaryOp::LtEq => self.cb.emit_branch(op::IFLE),
                    BinaryOp::GtEq => self.cb.emit_branch(op::IFGE),
                    _ => self.cb.emit_branch(op::IFEQ),
                };
                self.cb.emit_u8(op::ICONST_0);
                let end = self.cb.emit_branch(op::GOTO);
                self.cb.patch_branch(true_br);
                self.cb.emit_u8(op::ICONST_1);
                self.cb.patch_branch(end);
                return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
            }

            // Numeric promotion: Double > Float > Long > Int
            let cmp_ti = if lt.jvm == JvmType::Double || rt.jvm == JvmType::Double {
                TypeInfo::primitive(JvmType::Double, "D")
            } else if lt.jvm == JvmType::Float || rt.jvm == JvmType::Float {
                TypeInfo::primitive(JvmType::Float, "F")
            } else if lt.jvm == JvmType::Long || rt.jvm == JvmType::Long {
                TypeInfo::primitive(JvmType::Long, "J")
            } else {
                TypeInfo::primitive(JvmType::Int, "I")
            };
            if lt.jvm != cmp_ti.jvm || rt.jvm != cmp_ti.jvm {
                let r_slot = self.alloc_temp(rt.clone());
                self.cb.emit_store(rt.jvm, r_slot);
                self.coerce_to(&lt, &cmp_ti);
                self.cb.emit_load(rt.jvm, r_slot);
                self.coerce_to(&rt, &cmp_ti);
            }

            let true_br = match cmp_ti.jvm {
                JvmType::Long => {
                    self.cb.emit_u8(op::LCMP);
                    match b_op {
                        BinaryOp::Eq | BinaryOp::RefEq => self.cb.emit_branch(op::IFEQ),
                        BinaryOp::NotEq | BinaryOp::RefNotEq => self.cb.emit_branch(op::IFNE),
                        BinaryOp::Lt => self.cb.emit_branch(op::IFLT),
                        BinaryOp::Gt => self.cb.emit_branch(op::IFGT),
                        BinaryOp::LtEq => self.cb.emit_branch(op::IFLE),
                        BinaryOp::GtEq => self.cb.emit_branch(op::IFGE),
                        _ => self.cb.emit_branch(op::IFEQ),
                    }
                }
                JvmType::Float => {
                    self.cb.emit_u8(if matches!(b_op, BinaryOp::Lt | BinaryOp::LtEq) {
                        op::FCMPG
                    } else {
                        op::FCMPL
                    });
                    match b_op {
                        BinaryOp::Eq | BinaryOp::RefEq => self.cb.emit_branch(op::IFEQ),
                        BinaryOp::NotEq | BinaryOp::RefNotEq => self.cb.emit_branch(op::IFNE),
                        BinaryOp::Lt => self.cb.emit_branch(op::IFLT),
                        BinaryOp::Gt => self.cb.emit_branch(op::IFGT),
                        BinaryOp::LtEq => self.cb.emit_branch(op::IFLE),
                        BinaryOp::GtEq => self.cb.emit_branch(op::IFGE),
                        _ => self.cb.emit_branch(op::IFEQ),
                    }
                }
                JvmType::Double => {
                    self.cb.emit_u8(if matches!(b_op, BinaryOp::Lt | BinaryOp::LtEq) {
                        op::DCMPG
                    } else {
                        op::DCMPL
                    });
                    match b_op {
                        BinaryOp::Eq | BinaryOp::RefEq => self.cb.emit_branch(op::IFEQ),
                        BinaryOp::NotEq | BinaryOp::RefNotEq => self.cb.emit_branch(op::IFNE),
                        BinaryOp::Lt => self.cb.emit_branch(op::IFLT),
                        BinaryOp::Gt => self.cb.emit_branch(op::IFGT),
                        BinaryOp::LtEq => self.cb.emit_branch(op::IFLE),
                        BinaryOp::GtEq => self.cb.emit_branch(op::IFGE),
                        _ => self.cb.emit_branch(op::IFEQ),
                    }
                }
                _ => match b_op {
                    BinaryOp::Eq | BinaryOp::RefEq => self.cb.emit_branch(op::IF_ICMPEQ),
                    BinaryOp::NotEq | BinaryOp::RefNotEq => self.cb.emit_branch(op::IF_ICMPNE),
                    BinaryOp::Lt => self.cb.emit_branch(op::IF_ICMPLT),
                    BinaryOp::Gt => self.cb.emit_branch(op::IF_ICMPGT),
                    BinaryOp::LtEq => self.cb.emit_branch(op::IF_ICMPLE),
                    BinaryOp::GtEq => self.cb.emit_branch(op::IF_ICMPGE),
                    _ => self.cb.emit_branch(op::IF_ICMPEQ),
                },
            };
            self.cb.emit_u8(op::ICONST_0);
            let end_br = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(true_br);
            self.cb.emit_u8(op::ICONST_1);
            self.cb.patch_branch(end_br);
            return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
        }

        // User-defined operator overloading (`plus`, `minus`, `times`, `div`, `rem`) on user classes!
        if let Some(ref cls_int) = lt.internal_class {
            let op_name = b_op.name();
            if let Some((owner, is_if, msig)) = self.compiler.find_class_method(cls_int, op_name, 1)
            {
                if let Some(p0) = msig.params.first() {
                    self.coerce_to(&rt, p0);
                }
                if is_if {
                    let slots = 1 + msig.params.first().map(|p| p.jvm.slots() as u8).unwrap_or(1);
                    let m = self
                        .cf
                        .cp
                        .add_interface_methodref(&owner, &msig.name, &msig.desc);
                    self.cb.emit_invoke_interface(m, slots);
                } else {
                    let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                }
                return Ok(msig.ret);
            }
        }

        // Arithmetic operators: Double > Float > Long > Int (with Char + Int -> Char!)
        let is_char_arith = lt.jvm == JvmType::Char
            && matches!(b_op, BinaryOp::Add | BinaryOp::Sub)
            && rt.jvm != JvmType::Char;
        let res_ti = if lt.jvm == JvmType::Double || rt.jvm == JvmType::Double {
            TypeInfo::primitive(JvmType::Double, "D")
        } else if lt.jvm == JvmType::Float || rt.jvm == JvmType::Float {
            TypeInfo::primitive(JvmType::Float, "F")
        } else if lt.jvm == JvmType::Long || rt.jvm == JvmType::Long {
            TypeInfo::primitive(JvmType::Long, "J")
        } else {
            TypeInfo::primitive(JvmType::Int, "I")
        };

        if lt.jvm != res_ti.jvm {
            let r_slot = self.alloc_temp(rt.clone());
            self.cb.emit_store(rt.jvm, r_slot);
            self.coerce_to(&lt, &res_ti);
            self.cb.emit_load(rt.jvm, r_slot);
            self.coerce_to(&rt, &res_ti);
        } else {
            self.coerce_to(&rt, &res_ti);
        }

        let opcode = match (b_op, res_ti.jvm) {
            (BinaryOp::Add, JvmType::Long) => op::LADD,
            (BinaryOp::Add, JvmType::Float) => op::FADD,
            (BinaryOp::Add, JvmType::Double) => op::DADD,
            (BinaryOp::Add, _) => op::IADD,
            (BinaryOp::Sub, JvmType::Long) => op::LSUB,
            (BinaryOp::Sub, JvmType::Float) => op::FSUB,
            (BinaryOp::Sub, JvmType::Double) => op::DSUB,
            (BinaryOp::Sub, _) => op::ISUB,
            (BinaryOp::Mul, JvmType::Long) => op::LMUL,
            (BinaryOp::Mul, JvmType::Float) => op::FMUL,
            (BinaryOp::Mul, JvmType::Double) => op::DMUL,
            (BinaryOp::Mul, _) => op::IMUL,
            (BinaryOp::Div, JvmType::Long) => op::LDIV,
            (BinaryOp::Div, JvmType::Float) => op::FDIV,
            (BinaryOp::Div, JvmType::Double) => op::DDIV,
            (BinaryOp::Div, _) => op::IDIV,
            (BinaryOp::Mod, JvmType::Long) => op::LREM,
            (BinaryOp::Mod, JvmType::Float) => op::FREM,
            (BinaryOp::Mod, JvmType::Double) => op::DREM,
            (BinaryOp::Mod, _) => op::IREM,
            _ => op::IADD,
        };
        self.cb.emit_u8(opcode);
        if is_char_arith {
            self.cb.emit_u8(op::I2C);
            return Ok(TypeInfo::primitive(JvmType::Char, "C"));
        }
        Ok(res_ti)
    }

    fn emit_property_receiver(&mut self, got: &TypeInfo, want: &TypeInfo) {
        if got.jvm == JvmType::Ref && want.jvm == JvmType::Ref && got.desc != want.desc
            && want.desc != "Ljava/lang/Object;"
        {
            let index = self.cf.cp.add_class(want.internal_class.as_deref().unwrap_or(&want.desc));
            self.cb.emit_op_u16(op::CHECKCAST, index);
        } else {
            self.coerce_to(got, want);
        }
    }

    fn emit_static_property_read(&mut self, property: &FieldSig) {
        let owner = property.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal);
        if property.has_getter {
            let params: Vec<_> = property.extension_receiver.iter().cloned().collect();
            let desc = JvmCompiler::build_desc(&params, &property.info);
            let method = self.cf.cp.add_methodref(owner, &format!("get${}", property.name), &desc);
            self.cb.emit_op_u16(op::INVOKESTATIC, method);
        } else {
            let field = self.cf.cp.add_fieldref(owner, &property.name, &property.info.desc);
            self.cb.emit_op_u16(op::GETSTATIC, field);
        }
    }

    fn emit_member_access(
        &mut self,
        receiver: ExprId,
        member: Ident,
        is_safe: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let mname = self.compiler.file.str(member.name).to_string();
        if !is_safe {
            if let Some((_, property)) = self.compiler.java_static_member(receiver, &mname, self.locals, &self.compiler.java_static_fields) {
                let property = property.clone();
                self.emit_static_property_read(&property);
                return Ok(property.info);
            }
            if let Some(qualified) = self.compiler.namespace_member(receiver, &mname, self.locals) {
                if let Some(property) = self.compiler.qualified_properties.get(&qualified).cloned() {
                    self.emit_static_property_read(&property);
                    return Ok(property.info);
                }
            }
        }
        // Static / companion / enum / primitive constant qualifiers (`Int.MAX_VALUE`, `Season.SPRING`, `Foo.Companion`, `Locale.US`, `Double.NaN`)
        if let Expr::Ident(id) = *self.compiler.file.expr(receiver) {
            let rname = self.compiler.file.str(id.name);
            match (rname, mname.as_str()) {
                ("Locale", "US") => {
                    let f = self
                        .cf
                        .cp
                        .add_fieldref("java/util/Locale", "US", "Ljava/util/Locale;");
                    self.cb.emit_op_u16(op::GETSTATIC, f);
                    return Ok(TypeInfo::reference("java/util/Locale"));
                }
                ("Int", "MAX_VALUE") | ("UInt", "MAX_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i32::MAX as i64);
                    return Ok(TypeInfo::primitive(JvmType::Int, "I"));
                }
                ("Int", "MIN_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i32::MIN as i64);
                    return Ok(TypeInfo::primitive(JvmType::Int, "I"));
                }
                ("UInt" | "UByte" | "UShort", "MIN_VALUE") => {
                    self.cb.emit_u8(op::ICONST_0);
                    return Ok(TypeInfo::primitive(JvmType::Int, "I"));
                }
                ("Byte", "MAX_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i8::MAX as i64);
                    return Ok(TypeInfo::primitive(JvmType::Byte, "B"));
                }
                ("Byte", "MIN_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i8::MIN as i64);
                    return Ok(TypeInfo::primitive(JvmType::Byte, "B"));
                }
                ("Short", "MAX_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i16::MAX as i64);
                    return Ok(TypeInfo::primitive(JvmType::Short, "S"));
                }
                ("Short", "MIN_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, i16::MIN as i64);
                    return Ok(TypeInfo::primitive(JvmType::Short, "S"));
                }
                ("Char", "MIN_VALUE") => {
                    self.cb.emit_u8(op::ICONST_0);
                    return Ok(TypeInfo::primitive(JvmType::Char, "C"));
                }
                ("Char", "MAX_VALUE") => {
                    self.cb.emit_push_int(&mut self.cf.cp, 0xFFFF);
                    return Ok(TypeInfo::primitive(JvmType::Char, "C"));
                }
                ("Long", "MAX_VALUE") | ("ULong", "MAX_VALUE") => {
                    self.cb.emit_push_long(&mut self.cf.cp, i64::MAX);
                    return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                }
                ("Long", "MIN_VALUE") => {
                    self.cb.emit_push_long(&mut self.cf.cp, i64::MIN);
                    return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                }
                ("ULong", "MIN_VALUE") => {
                    self.cb.emit_u8(op::LCONST_0);
                    return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                }
                ("Double", "MAX_VALUE") => {
                    self.cb.emit_push_double(&mut self.cf.cp, f64::MAX);
                    return Ok(TypeInfo::primitive(JvmType::Double, "D"));
                }
                ("Double", "MIN_VALUE") => {
                    self.cb.emit_push_double(&mut self.cf.cp, f64::from_bits(1));
                    return Ok(TypeInfo::primitive(JvmType::Double, "D"));
                }
                ("Double", "NaN") => {
                    self.cb.emit_push_double(&mut self.cf.cp, f64::NAN);
                    return Ok(TypeInfo::primitive(JvmType::Double, "D"));
                }
                ("Double", "POSITIVE_INFINITY") => {
                    self.cb.emit_push_double(&mut self.cf.cp, f64::INFINITY);
                    return Ok(TypeInfo::primitive(JvmType::Double, "D"));
                }
                ("Double", "NEGATIVE_INFINITY") => {
                    self.cb.emit_push_double(&mut self.cf.cp, f64::NEG_INFINITY);
                    return Ok(TypeInfo::primitive(JvmType::Double, "D"));
                }
                ("Float", "MAX_VALUE") => {
                    self.cb.emit_push_float(&mut self.cf.cp, f32::MAX);
                    return Ok(TypeInfo::primitive(JvmType::Float, "F"));
                }
                ("Float", "MIN_VALUE") => {
                    self.cb.emit_push_float(&mut self.cf.cp, f32::from_bits(1));
                    return Ok(TypeInfo::primitive(JvmType::Float, "F"));
                }
                ("Float", "NaN") => {
                    self.cb.emit_push_float(&mut self.cf.cp, f32::NAN);
                    return Ok(TypeInfo::primitive(JvmType::Float, "F"));
                }
                ("Float", "POSITIVE_INFINITY") => {
                    self.cb.emit_push_float(&mut self.cf.cp, f32::INFINITY);
                    return Ok(TypeInfo::primitive(JvmType::Float, "F"));
                }
                ("Float", "NEGATIVE_INFINITY") => {
                    self.cb.emit_push_float(&mut self.cf.cp, f32::NEG_INFINITY);
                    return Ok(TypeInfo::primitive(JvmType::Float, "F"));
                }
                _ => {}
            }
            // Enum constant access `Season.SPRING`
            if let Some(cm) = self.compiler.classes.get(rname).cloned() {
                if cm.kind == ClassKind::EnumClass && cm.enum_entries.iter().any(|e| e == &mname) {
                    let fr = self.cf.cp.add_fieldref(
                        &cm.internal_name,
                        &mname,
                        &format!("L{};", cm.internal_name),
                    );
                    self.cb.emit_op_u16(op::GETSTATIC, fr);
                    return Ok(TypeInfo::reference(&cm.internal_name));
                }
                // Nested object `Outer.NestedObj`
                let nested_key = format!("{rname}${mname}");
                if let Some(nm) = self.compiler.classes.get(&nested_key).cloned() {
                    if nm.kind == ClassKind::Object {
                        let fr = self.cf.cp.add_fieldref(
                            &nm.internal_name,
                            "INSTANCE",
                            &format!("L{};", nm.internal_name),
                        );
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        return Ok(TypeInfo::reference(&nm.internal_name));
                    }
                }
                // Explicit `Foo.Companion` or implicit `Foo.compField`
                if let (Some(comp_int), Some(comp_name)) =
                    (&cm.companion_internal, &cm.companion_name)
                {
                    if &mname == comp_name || mname == "Companion" {
                        let fr = self.cf.cp.add_fieldref(
                            &cm.internal_name,
                            comp_name,
                            &format!("L{comp_int};"),
                        );
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        return Ok(TypeInfo::reference(comp_int));
                    }
                    if let Some((cowner, cfs)) = self.compiler.find_class_field(comp_int, &mname) {
                        let fr = self.cf.cp.add_fieldref(
                            &cm.internal_name,
                            comp_name,
                            &format!("L{comp_int};"),
                        );
                        self.cb.emit_op_u16(op::GETSTATIC, fr);
                        if cfs.has_getter {
                            let m = self.cf.cp.add_methodref(
                                &cowner,
                                &format!("get${mname}"),
                                &format!("(){}", cfs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let f2 = self.cf.cp.add_fieldref(&cowner, &mname, &cfs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, f2);
                        }
                        return Ok(cfs.info);
                    }
                }
            }
        }
        if mname == "US" {
            let f = self
                .cf
                .cp
                .add_fieldref("java/util/Locale", "US", "Ljava/util/Locale;");
            self.cb.emit_op_u16(op::GETSTATIC, f);
            return Ok(TypeInfo::reference("java/util/Locale"));
        }

        let recv_info = self.emit_expr(receiver)?;
        // Safe navigation `recv?.member` -> if null, short-circuit to null!
        let safe_null_br = if is_safe && recv_info.jvm == JvmType::Ref {
            self.cb.emit_u8(op::DUP);
            Some(self.cb.emit_branch(op::IFNULL))
        } else {
            None
        };

        let mut res_ti = match mname.as_str() {
            "length" if recv_info.desc == "Ljava/lang/String;" => {
                let m = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                TypeInfo::primitive(JvmType::Int, "I")
            }
            "code" if recv_info.jvm == JvmType::Char => TypeInfo::primitive(JvmType::Int, "I"),
            "size" => {
                if recv_info.array_elem.is_some() {
                    self.cb.emit_u8(op::ARRAYLENGTH);
                    TypeInfo::primitive(JvmType::Int, "I")
                } else if matches!(
                    recv_info.internal_class.as_deref(),
                    Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")
                ) {
                    let m = self
                        .cf
                        .cp
                        .add_interface_methodref("java/util/Map", "size", "()I");
                    self.cb.emit_invoke_interface(m, 1);
                    TypeInfo::primitive(JvmType::Int, "I")
                } else if let Some(ref cls_int) = recv_info.internal_class {
                    if let Some((owner, fs)) = self.compiler.find_class_field(cls_int, "size") {
                        let fr = self.cf.cp.add_fieldref(&owner, "size", &fs.info.desc);
                        self.cb.emit_op_u16(op::GETFIELD, fr);
                        fs.info
                    } else {
                        let m = self
                            .cf
                            .cp
                            .add_interface_methodref("java/util/Collection", "size", "()I");
                        self.cb.emit_invoke_interface(m, 1);
                        TypeInfo::primitive(JvmType::Int, "I")
                    }
                } else {
                    let m = self
                        .cf
                        .cp
                        .add_interface_methodref("java/util/Collection", "size", "()I");
                    self.cb.emit_invoke_interface(m, 1);
                    TypeInfo::primitive(JvmType::Int, "I")
                }
            }
            "lastIndex" => {
                if recv_info.array_elem.is_some() {
                    self.cb.emit_u8(op::ARRAYLENGTH);
                } else if recv_info.desc == "Ljava/lang/String;" {
                    let m = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                } else {
                    let m = self
                        .cf
                        .cp
                        .add_interface_methodref("java/util/Collection", "size", "()I");
                    self.cb.emit_invoke_interface(m, 1);
                }
                self.cb.emit_u8(op::ICONST_1);
                self.cb.emit_u8(op::ISUB);
                TypeInfo::primitive(JvmType::Int, "I")
            }
            "indices" => {
                self.compiler.needs_int_range_cls = true;
                let rcls = format!("{}K3IntRange", self.compiler.pkg_prefix);
                let sz_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                if recv_info.array_elem.is_some() {
                    self.cb.emit_u8(op::ARRAYLENGTH);
                } else if recv_info.desc == "Ljava/lang/String;" {
                    let m = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                } else if matches!(recv_info.internal_class.as_deref(), Some("java/lang/CharSequence" | "java/lang/StringBuilder")) {
                    let length = self.cf.cp.add_interface_methodref("java/lang/CharSequence", "length", "()I");
                    self.cb.emit_invoke_interface(length, 1);
                } else {
                    let m = self
                        .cf
                        .cp
                        .add_interface_methodref("java/util/Collection", "size", "()I");
                    self.cb.emit_invoke_interface(m, 1);
                }
                self.cb.emit_u8(op::ICONST_1);
                self.cb.emit_u8(op::ISUB);
                self.cb.emit_store(JvmType::Int, sz_slot);
                let cidx = self.cf.cp.add_class(&rcls);
                let init = self.cf.cp.add_methodref(&rcls, "<init>", "(III)V");
                self.cb.emit_op_u16(op::NEW, cidx);
                self.cb.emit_u8(op::DUP);
                self.cb.emit_u8(op::ICONST_0);
                self.cb.emit_load(JvmType::Int, sz_slot);
                self.cb.emit_u8(op::ICONST_1);
                self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                TypeInfo::reference(&rcls)
            }
            "name" if recv_info.internal_class.as_deref().is_some_and(|c| {
                self.compiler
                    .resolve_class_meta(c)
                    .is_some_and(|m| m.kind == ClassKind::EnumClass)
            }) => {
                let m = self
                    .cf
                    .cp
                    .add_methodref("java/lang/Enum", "name", "()Ljava/lang/String;");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                TypeInfo::reference("java/lang/String")
            }
            "ordinal" if recv_info.internal_class.as_deref().is_some_and(|c| {
                self.compiler
                    .resolve_class_meta(c)
                    .is_some_and(|m| m.kind == ClassKind::EnumClass)
            }) => {
                let m = self.cf.cp.add_methodref("java/lang/Enum", "ordinal", "()I");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                TypeInfo::primitive(JvmType::Int, "I")
            }
            "context" if self.compiler.is_continuation(&recv_info) => {
                let method = self.cf.cp.add_interface_methodref(coroutines::CONTINUATION,
                    "getContext", "()Lkotlin/coroutines/CoroutineContext;");
                self.cb.emit_invoke_interface(method, 1);
                TypeInfo::reference(coroutines::CONTEXT)
            }
            "javaClass" => {
                let _ = self.emit_box(&recv_info);
                let method = self.cf.cp.add_methodref("java/lang/Object", "getClass", "()Ljava/lang/Class;");
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, method);
                TypeInfo::reference("java/lang/Class")
            }
            name if reflection::property(&recv_info, name).is_some() => {
                self.emit_reflection_property(reflection::property(&recv_info, name).unwrap())
            }
            "simpleName" if recv_info.desc == "Ljava/lang/Class;" => {
                let m = self.cf.cp.add_methodref(
                    "java/lang/Class",
                    "getSimpleName",
                    "()Ljava/lang/String;",
                );
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                TypeInfo::reference("java/lang/String")
            }
            "qualifiedName" | "java" if recv_info.desc == "Ljava/lang/Class;" => {
                if mname == "java" {
                    TypeInfo::reference("java/lang/Class")
                } else {
                    let m = self
                        .cf
                        .cp
                        .add_methodref("java/lang/Class", "getName", "()Ljava/lang/String;");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    TypeInfo::reference("java/lang/String")
                }
            }
            "first" | "last" | "step" | "start" | "endInclusive"
                if JvmCompiler::progression_element(&recv_info).is_some() =>
            {
                let class = recv_info.internal_class.as_deref().unwrap();
                let name = match mname.as_str() {
                    "start" => "first",
                    "endInclusive" => "last",
                    other => other,
                };
                let element = JvmCompiler::progression_element(&recv_info).unwrap();
                let field = Self::elem_type_info(if name == "step" && element == JvmType::Char {
                    JvmType::Int
                } else {
                    element
                });
                let member = self.cf.cp.add_fieldref(class, name, &field.desc);
                self.cb.emit_op_u16(op::GETFIELD, member);
                field
            }
            "keys" | "values" | "entries"
                if matches!(
                    recv_info.internal_class.as_deref(),
                    Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")
                ) =>
            {
                let (jname, jdesc, out_cls) = match mname.as_str() {
                    "keys" => ("keySet", "()Ljava/util/Set;", "java/util/Set"),
                    "values" => ("values", "()Ljava/util/Collection;", "java/util/List"),
                    _ => ("entrySet", "()Ljava/util/Set;", "java/util/Set"),
                };
                let m = self.cf.cp.add_interface_methodref("java/util/Map", jname, jdesc);
                self.cb.emit_invoke_interface(m, 1);
                TypeInfo::reference(out_cls)
            }
            "key" | "value" if recv_info.desc == "Ljava/util/Map$Entry;" => {
                let jname = if mname == "key" { "getKey" } else { "getValue" };
                let m = self.cf.cp.add_interface_methodref(
                    "java/util/Map$Entry",
                    jname,
                    "()Ljava/lang/Object;",
                );
                self.cb.emit_invoke_interface(m, 1);
                TypeInfo::reference("java/lang/Object")
            }
            "message"
                if recv_info
                    .internal_class
                    .as_deref()
                    .is_some_and(|c| c.contains("Exception") || c.contains("Throwable") || c.contains("Error")) =>
            {
                let m = self.cf.cp.add_methodref(
                    "java/lang/Throwable",
                    "getMessage",
                    "()Ljava/lang/String;",
                );
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                TypeInfo::reference("java/lang/String")
            }
            _ => {
                let mut found = None;
                if let Some(ref cls_int) = recv_info.internal_class {
                    if let Some((owner, fs)) = self.compiler.find_class_field(cls_int, &mname) {
                        if fs.has_getter {
                            let m = self.cf.cp.add_methodref(
                                &owner,
                                &format!("get${mname}"),
                                &format!("(){}", fs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let fr = self.cf.cp.add_fieldref(&owner, &mname, &fs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                        }
                        found = Some(fs.info);
                    }
                }
                if found.is_none() {
                    if let Some(property) = self.compiler.extension_property(&mname, &recv_info).cloned() {
                        self.emit_property_receiver(&recv_info, property.extension_receiver.as_ref().unwrap());
                        self.emit_static_property_read(&property);
                        found = Some(property.info);
                    }
                }
                if found.is_none() && recv_info.desc == "Ljava/lang/Object;" {
                    // Erased generic/lambda receiver (e.g. `(::A).let { it() }.result` or `list[0].name`):
                    // if a unique user class defines field `mname`, emit CHECKCAST + field access!
                    let mut matches_cls: Vec<(String, FieldSig)> = Vec::new();
                    for cm in self.compiler.classes.values() {
                        if let Some(fs) = cm.fields.iter().find(|f| f.name == mname) {
                            if !matches_cls.iter().any(|(o, _)| o == &cm.internal_name) {
                                matches_cls.push((cm.internal_name.clone(), fs.clone()));
                            }
                        }
                    }
                    if matches_cls.len() == 1 {
                        let (owner, fs) = matches_cls.remove(0);
                        let cc = self.cf.cp.add_class(&owner);
                        self.cb.emit_op_u16(op::CHECKCAST, cc);
                        if fs.has_getter {
                            let m = self.cf.cp.add_methodref(
                                &owner,
                                &format!("get${mname}"),
                                &format!("(){}", fs.info.desc),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let fr = self.cf.cp.add_fieldref(&owner, &mname, &fs.info.desc);
                            self.cb.emit_op_u16(op::GETFIELD, fr);
                        }
                        found = Some(fs.info);
                    }
                }
                if let Some(fi) = found {
                    fi
                } else {
                    self.emit_pop(&recv_info);
                    self.cb.emit_u8(op::ACONST_NULL);
                    TypeInfo::reference("java/lang/Object")
                }
            }
        };

        if let Some(null_br) = safe_null_br {
            let boxed = self.emit_box(&res_ti);
            let end_br = self.cb.emit_branch(op::GOTO);
            self.cb.patch_branch(null_br);
            self.cb.emit_u8(op::POP);
            self.cb.emit_u8(op::ACONST_NULL);
            self.cb.patch_branch(end_br);
            res_ti = TypeInfo {
                jvm: JvmType::Ref,
                desc: boxed.desc,
                internal_class: boxed.internal_class,
                array_elem: res_ti.array_elem,
                nullable_prim: if res_ti.is_primitive() {
                    Some(res_ti.jvm)
                } else {
                    None
                },
                is_never: false,
            };
        }
        Ok(res_ti)
    }

    fn emit_call(
        &mut self,
        callee: ExprId,
        type_args: TypeSlice,
        args_slice: ArgSlice,
        trailing_lambda: Option<ExprId>,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let args: Vec<ValueArgument> = self.compiler.file.args(args_slice).to_vec();

        if let Expr::Ident(id) = *self.compiler.file.expr(callee) {
            let fname = self.compiler.file.str(id.name).to_string();
            let argument_count = args.len() + usize::from(trailing_lambda.is_some());
            let declared_function = self.local_fns.contains_key(&fname)
                || self.compiler.top_fns.get(&fname).is_some_and(|overloads| {
                    overloads.iter().any(|sig| !sig.has_receiver
                        && JvmCompiler::accepts_arity(sig, argument_count, 0))
                })
                || self.this_internal.as_deref().is_some_and(|owner| {
                    self.compiler.find_class_method(owner, &fname, argument_count)
                        .is_some_and(|(_, _, sig)| JvmCompiler::accepts_arity(&sig, argument_count, 0))
                });
            match fname.as_str() {
                _ if declared_function => {}
                "suspendCoroutine" | "suspendCoroutineUninterceptedOrReturn"
                    if args.len() + usize::from(trailing_lambda.is_some()) == 1 =>
                {
                    let callback = trailing_lambda.or_else(|| args.first().map(|arg| arg.value)).unwrap();
                    if let Some(result) = self.emit_synchronous_suspension(
                        callback, fname == "suspendCoroutineUninterceptedOrReturn",
                    )? {
                        return Ok(result);
                    }
                }
                "Continuation" if args.len() == 1 && trailing_lambda.is_some() => {
                    return self.emit_callback_continuation(args[0].value, trailing_lambda.unwrap());
                }
                "Continuation" if args.len() == 2 && trailing_lambda.is_none() => {
                    return self.emit_callback_continuation(args[0].value, args[1].value);
                }
                "typeOf" if args.is_empty() && type_args.len() == 1 => {
                    let typ = self.compiler.file.type_ids(type_args)[0];
                    self.emit_reflected_type(typ, false, 0)?;
                    return Ok(TypeInfo::reference("kotlin/reflect/KType"));
                }
                "println" | "print" => {
                    let ps = self
                        .cf
                        .cp
                        .add_fieldref("java/lang/System", "out", "Ljava/io/PrintStream;");
                    self.cb.emit_op_u16(op::GETSTATIC, ps);
                    if args.is_empty() {
                        let m = self
                            .cf
                            .cp
                            .add_methodref("java/io/PrintStream", &fname, "()V");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    } else {
                        let ai = self.emit_expr(args[0].value)?;
                        if ai.jvm == JvmType::Void {
                            self.cb.emit_push_string(&mut self.cf.cp, "kotlin.Unit");
                            let m = self.cf.cp.add_methodref(
                                "java/io/PrintStream",
                                &fname,
                                "(Ljava/lang/String;)V",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let pdesc = match ai.jvm {
                                JvmType::Int | JvmType::Byte | JvmType::Short => "(I)V",
                                JvmType::Long => "(J)V",
                                JvmType::Float => "(F)V",
                                JvmType::Double => "(D)V",
                                JvmType::Boolean => "(Z)V",
                                JvmType::Char => "(C)V",
                                _ if ai.desc == "Ljava/lang/String;" => "(Ljava/lang/String;)V",
                                _ => "(Ljava/lang/Object;)V",
                            };
                            let m = self.cf.cp.add_methodref("java/io/PrintStream", &fname, pdesc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                    }
                    return Ok(TypeInfo::void());
                }
                "assertEquals" | "assertNotEquals" if args.len() >= 2 => {
                    let is_not = fname == "assertNotEquals";
                    let a0 = self.emit_expr(args[0].value)?;
                    let a1 = self.emit_expr(args[1].value)?;
                    let ok_br = if matches!(a0.jvm, JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char | JvmType::Boolean)
                        && matches!(a1.jvm, JvmType::Int | JvmType::Byte | JvmType::Short | JvmType::Char | JvmType::Boolean)
                    {
                        self.cb.emit_branch(if is_not { op::IF_ICMPNE } else { op::IF_ICMPEQ })
                    } else if (a0.jvm == JvmType::Long || a1.jvm == JvmType::Long) && a0.is_primitive() && a1.is_primitive() {
                        if a0.jvm != JvmType::Long {
                            let s1 = self.alloc_temp(a1.clone());
                            self.cb.emit_store(a1.jvm, s1);
                            self.coerce_to(&a0, &TypeInfo::primitive(JvmType::Long, "J"));
                            self.cb.emit_load(a1.jvm, s1);
                        }
                        self.coerce_to(&a1, &TypeInfo::primitive(JvmType::Long, "J"));
                        self.cb.emit_u8(op::LCMP);
                        self.cb.emit_branch(if is_not { op::IFNE } else { op::IFEQ })
                    } else if (a0.jvm == JvmType::Double || a1.jvm == JvmType::Double) && a0.is_primitive() && a1.is_primitive() {
                        if a0.jvm != JvmType::Double {
                            let s1 = self.alloc_temp(a1.clone());
                            self.cb.emit_store(a1.jvm, s1);
                            self.coerce_to(&a0, &TypeInfo::primitive(JvmType::Double, "D"));
                            self.cb.emit_load(a1.jvm, s1);
                        }
                        self.coerce_to(&a1, &TypeInfo::primitive(JvmType::Double, "D"));
                        let m = self.cf.cp.add_methodref("java/lang/Double", "compare", "(DD)I");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        self.cb.emit_branch(if is_not { op::IFNE } else { op::IFEQ })
                    } else if a0.jvm == JvmType::Float && a1.jvm == JvmType::Float {
                        let m = self.cf.cp.add_methodref("java/lang/Float", "compare", "(FF)I");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        self.cb.emit_branch(if is_not { op::IFNE } else { op::IFEQ })
                    } else {
                        let s1 = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                        let _ = self.emit_box(&a1);
                        self.cb.emit_store(JvmType::Ref, s1);
                        let _ = self.emit_box(&a0);
                        self.cb.emit_load(JvmType::Ref, s1);
                        let m = self.cf.cp.add_methodref(
                            "java/util/Objects",
                            "equals",
                            "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        self.cb.emit_branch(if is_not { op::IFEQ } else { op::IFNE })
                    };
                    let ae = self.cf.cp.add_class("java/lang/AssertionError");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/lang/AssertionError", "<init>", "(Ljava/lang/Object;)V");
                    self.cb.emit_op_u16(op::NEW, ae);
                    self.cb.emit_u8(op::DUP);
                    self.cb
                        .emit_push_string(&mut self.cf.cp, if is_not { "assertNotEquals failed" } else { "assertEquals failed" });
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                    return Ok(TypeInfo::void());
                }
                "assertTrue" | "assertFalse" | "assert" if !args.is_empty() => {
                    let want_false = fname == "assertFalse";
                    let c = self.emit_expr(args[0].value)?;
                    self.coerce_to(&c, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                    let ok_br = self
                        .cb
                        .emit_branch(if want_false { op::IFEQ } else { op::IFNE });
                    let ae = self.cf.cp.add_class("java/lang/AssertionError");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/lang/AssertionError", "<init>", "(Ljava/lang/Object;)V");
                    self.cb.emit_op_u16(op::NEW, ae);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_push_string(&mut self.cf.cp, "Assertion failed");
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                    return Ok(TypeInfo::void());
                }
                "assertNull" | "assertNotNull" if !args.is_empty() => {
                    let want_null = fname == "assertNull";
                    let v = self.emit_expr(args[0].value)?;
                    let _ = self.emit_box(&v);
                    let ok_br = self
                        .cb
                        .emit_branch(if want_null { op::IFNULL } else { op::IFNONNULL });
                    let ae = self.cf.cp.add_class("java/lang/AssertionError");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/lang/AssertionError", "<init>", "(Ljava/lang/Object;)V");
                    self.cb.emit_op_u16(op::NEW, ae);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_push_string(&mut self.cf.cp, "Null assertion failed");
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                    return Ok(TypeInfo::void());
                }
                "fail" | "TODO" => {
                    let ex_cls = if fname == "fail" {
                        "java/lang/AssertionError"
                    } else {
                        "java/lang/UnsupportedOperationException"
                    };
                    let cls = self.cf.cp.add_class(ex_cls);
                    let init = self.cf.cp.add_methodref(
                        ex_cls,
                        "<init>",
                        if fname == "fail" {
                            "(Ljava/lang/Object;)V"
                        } else {
                            "(Ljava/lang/String;)V"
                        },
                    );
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if let Some(a0) = args.first() {
                        let ai = self.emit_expr(a0.value)?;
                        self.coerce_to(&ai, &TypeInfo::reference("java/lang/String"));
                    } else {
                        self.cb.emit_push_string(&mut self.cf.cp, &fname);
                    }
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    return Ok(TypeInfo::never());
                }
                "checkNotNull" | "requireNotNull" if !args.is_empty() => {
                    let v = self.emit_expr(args[0].value)?;
                    let _ = self.emit_box(&v);
                    self.cb.emit_u8(op::DUP);
                    let ok_br = self.cb.emit_branch(op::IFNONNULL);
                    let ex_cls = if fname == "requireNotNull" {
                        "java/lang/IllegalArgumentException"
                    } else {
                        "java/lang/IllegalStateException"
                    };
                    let cls = self.cf.cp.add_class(ex_cls);
                    let init = self.cf.cp.add_methodref(ex_cls, "<init>", "(Ljava/lang/String;)V");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_push_string(&mut self.cf.cp, "Required value was null");
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                    return Ok(v);
                }
                "listOf" | "mutableListOf" | "emptyList" | "arrayListOf" | "ArrayList" => {
                    let cls = self.cf.cp.add_class("java/util/ArrayList");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if fname == "ArrayList" && args.len() == 1 {
                        let a0 = self.emit_expr(args[0].value)?;
                        if a0.jvm == JvmType::Int {
                            let init = self.cf.cp.add_methodref("java/util/ArrayList", "<init>", "(I)V");
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        } else {
                            let ccls = self.cf.cp.add_class("java/util/Collection");
                            self.cb.emit_op_u16(op::CHECKCAST, ccls);
                            let init = self.cf.cp.add_methodref("java/util/ArrayList", "<init>", "(Ljava/util/Collection;)V");
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        }
                        return Ok(TypeInfo::reference("java/util/List"));
                    }
                    let init = self.cf.cp.add_methodref("java/util/ArrayList", "<init>", "()V");
                    let add = self
                        .cf
                        .cp
                        .add_methodref("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z");
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    if fname != "ArrayList" {
                        let element = self.compiler.file.type_ids(type_args).first()
                            .map(|&id| self.compiler.type_ref_info(id))
                            .and_then(|info| {
                                let kind = info.nullable_prim.unwrap_or(info.jvm);
                                matches!(kind, JvmType::Byte | JvmType::Short | JvmType::Long)
                                    .then(|| Self::elem_type_info(kind))
                            });
                        for a in &args {
                            self.cb.emit_u8(op::DUP);
                            let ai = self.emit_expr(a.value)?;
                            let root = self.unwrap_parens(a.value);
                            let literal = match *self.compiler.file.expr(root) {
                                Expr::Unary { op: UnaryOp::Neg | UnaryOp::Pos, operand, .. } =>
                                    self.unwrap_parens(operand),
                                _ => root,
                            };
                            if let Some(expected) = element.as_ref().filter(|_| ai.jvm == JvmType::Int
                                && matches!(self.compiler.file.expr(literal), Expr::IntLit { .. }))
                            {
                                self.coerce_to(&ai, expected);
                                let _ = self.emit_box(expected);
                            } else {
                                let _ = self.emit_box(&ai);
                            }
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, add);
                            self.cb.emit_u8(op::POP);
                        }
                    }
                    return Ok(TypeInfo::reference("java/util/List"));
                }
                "buildString" if trailing_lambda.is_some() => {
                    let cls = self.cf.cp.add_class("java/lang/StringBuilder");
                    let init = self.cf.cp.add_methodref("java/lang/StringBuilder", "<init>", "()V");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    let sb_ti = TypeInfo::reference("java/lang/StringBuilder");
                    let sb_slot = self.alloc_temp(sb_ti.clone());
                    self.cb.emit_store(JvmType::Ref, sb_slot);
                    let bt = self.emit_inline_lambda_with_this(trailing_lambda.unwrap(), sb_slot, sb_ti)?;
                    self.emit_pop(&bt);
                    self.cb.emit_load(JvmType::Ref, sb_slot);
                    let ts = self.cf.cp.add_methodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, ts);
                    return Ok(TypeInfo::reference("java/lang/String"));
                }
                "buildList" if trailing_lambda.is_some() => {
                    let cls = self.cf.cp.add_class("java/util/ArrayList");
                    let init = self.cf.cp.add_methodref("java/util/ArrayList", "<init>", "()V");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    let l_ti = TypeInfo::reference("java/util/List");
                    let l_slot = self.alloc_temp(l_ti.clone());
                    self.cb.emit_store(JvmType::Ref, l_slot);
                    let bt = self.emit_inline_lambda_with_this(trailing_lambda.unwrap(), l_slot, l_ti.clone())?;
                    self.emit_pop(&bt);
                    self.cb.emit_load(JvmType::Ref, l_slot);
                    return Ok(l_ti);
                }
                "setOf" | "mutableSetOf" | "emptySet" | "hashSetOf" | "linkedSetOf" | "HashSet"
                | "LinkedHashSet" => {
                    let cls = self.cf.cp.add_class("java/util/LinkedHashSet");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/util/LinkedHashSet", "<init>", "()V");
                    let add = self.cf.cp.add_methodref(
                        "java/util/LinkedHashSet",
                        "add",
                        "(Ljava/lang/Object;)Z",
                    );
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    if !matches!(fname.as_str(), "HashSet" | "LinkedHashSet") {
                        for a in &args {
                            self.cb.emit_u8(op::DUP);
                            let ai = self.emit_expr(a.value)?;
                            let _ = self.emit_box(&ai);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, add);
                            self.cb.emit_u8(op::POP);
                        }
                    }
                    return Ok(TypeInfo::reference("java/util/Set"));
                }
                "mapOf" | "mutableMapOf" | "emptyMap" | "hashMapOf" | "linkedMapOf" | "HashMap"
                | "LinkedHashMap" => {
                    let cls = self.cf.cp.add_class("java/util/LinkedHashMap");
                    let init = self
                        .cf
                        .cp
                        .add_methodref("java/util/LinkedHashMap", "<init>", "()V");
                    let put = self.cf.cp.add_methodref(
                        "java/util/LinkedHashMap",
                        "put",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                    );
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    for a in &args {
                        // Recognize `k to v` infix Pair argument directly!
                        let pair_kv = match *self.compiler.file.expr(a.value) {
                            Expr::Call {
                                callee: pc,
                                args: pa,
                                ..
                            } if pa.len == 1 => {
                                if let Expr::MemberAccess {
                                    receiver, member, ..
                                } = *self.compiler.file.expr(pc)
                                {
                                    if self.compiler.file.str(member.name) == "to" {
                                        Some((receiver, self.compiler.file.args(pa)[0].value))
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some((ke, ve)) = pair_kv {
                            self.cb.emit_u8(op::DUP);
                            let ki = self.emit_expr(ke)?;
                            let _ = self.emit_box(&ki);
                            let vi = self.emit_expr(ve)?;
                            let _ = self.emit_box(&vi);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, put);
                            self.cb.emit_u8(op::POP);
                        }
                    }
                    return Ok(TypeInfo::reference("java/util/Map"));
                }
                "StringBuilder" => {
                    let cls = self.cf.cp.add_class("java/lang/StringBuilder");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if let Some(a0) = args.first() {
                        let ai = self.emit_expr(a0.value)?;
                        if ai.desc == "Ljava/lang/String;" {
                            let init = self.cf.cp.add_methodref(
                                "java/lang/StringBuilder",
                                "<init>",
                                "(Ljava/lang/String;)V",
                            );
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        } else {
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            let init = self.cf.cp.add_methodref(
                                "java/lang/StringBuilder",
                                "<init>",
                                "(I)V",
                            );
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        }
                    } else {
                        let init = self
                            .cf
                            .cp
                            .add_methodref("java/lang/StringBuilder", "<init>", "()V");
                        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    }
                    return Ok(TypeInfo::reference("java/lang/StringBuilder"));
                }
                "intArrayOf" | "longArrayOf" | "doubleArrayOf" | "floatArrayOf"
                | "booleanArrayOf" | "byteArrayOf" | "shortArrayOf" | "charArrayOf"
                | "arrayOf" | "emptyArray" => {
                    let elem = match fname.as_str() {
                        "intArrayOf" => JvmType::Int,
                        "longArrayOf" => JvmType::Long,
                        "doubleArrayOf" => JvmType::Double,
                        "floatArrayOf" => JvmType::Float,
                        "booleanArrayOf" => JvmType::Boolean,
                        "byteArrayOf" => JvmType::Byte,
                        "shortArrayOf" => JvmType::Short,
                        "charArrayOf" => JvmType::Char,
                        _ => JvmType::Ref,
                    };
                    return self.emit_new_array_with_elems(elem, &args);
                }
                "arrayOfNulls" => {
                    let sz = if let Some(a0) = args.first() {
                        let si = self.emit_expr(a0.value)?;
                        self.coerce_to(&si, &TypeInfo::primitive(JvmType::Int, "I"));
                        si
                    } else {
                        self.cb.emit_u8(op::ICONST_0);
                        TypeInfo::primitive(JvmType::Int, "I")
                    };
                    let _ = sz;
                    let c = self.cf.cp.add_class("java/lang/Object");
                    self.cb.emit_op_u16(op::ANEWARRAY, c);
                    return Ok(TypeInfo::array_of(JvmType::Ref));
                }
                "IntArray" | "LongArray" | "DoubleArray" | "FloatArray" | "BooleanArray"
                | "ByteArray" | "ShortArray" | "CharArray" | "Array" => {
                    let elem = match fname.as_str() {
                        "IntArray" => JvmType::Int,
                        "LongArray" => JvmType::Long,
                        "DoubleArray" => JvmType::Double,
                        "FloatArray" => JvmType::Float,
                        "BooleanArray" => JvmType::Boolean,
                        "ByteArray" => JvmType::Byte,
                        "ShortArray" => JvmType::Short,
                        "CharArray" => JvmType::Char,
                        _ => JvmType::Ref,
                    };
                    let sz_info = if let Some(a0) = args.first() {
                        self.emit_expr(a0.value)?
                    } else {
                        self.cb.emit_u8(op::ICONST_0);
                        TypeInfo::primitive(JvmType::Int, "I")
                    };
                    self.coerce_to(&sz_info, &TypeInfo::primitive(JvmType::Int, "I"));
                    let init_lam = trailing_lambda.or_else(|| args.get(1).map(|a| a.value));
                    let arr_ti = TypeInfo::array_of(elem);
                    let emit_alloc = |cb: &mut CodeBuilder, cp: &mut ConstantPool| match elem {
                        JvmType::Boolean => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(4);
                        }
                        JvmType::Char => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(5);
                        }
                        JvmType::Float => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(6);
                        }
                        JvmType::Double => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(7);
                        }
                        JvmType::Byte => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(8);
                        }
                        JvmType::Short => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(9);
                        }
                        JvmType::Int => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(10);
                        }
                        JvmType::Long => {
                            cb.emit_u8(op::NEWARRAY);
                            cb.emit_u8(11);
                        }
                        _ => {
                            let c = cp.add_class("java/lang/Object");
                            cb.emit_op_u16(op::ANEWARRAY, c);
                        }
                    };
                    if let Some(lam_id) = init_lam {
                        let len_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_store(JvmType::Int, len_slot);
                        emit_alloc(self.cb, &mut self.cf.cp);
                        let arr_slot = self.alloc_temp(arr_ti.clone());
                        self.cb.emit_store(JvmType::Ref, arr_slot);
                        let idx_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                        self.cb.emit_u8(op::ICONST_0);
                        self.cb.emit_store(JvmType::Int, idx_slot);

                        let top = self.cb.pc();
                        self.cb.emit_load(JvmType::Int, idx_slot);
                        self.cb.emit_load(JvmType::Int, len_slot);
                        let exit = self.cb.emit_branch(op::IF_ICMPGE);

                        self.cb.emit_load(JvmType::Ref, arr_slot);
                        self.cb.emit_load(JvmType::Int, idx_slot);
                        let elem_got = self.emit_inline_lambda_with_arg(
                            lam_id,
                            idx_slot,
                            TypeInfo::primitive(JvmType::Int, "I"),
                        )?;
                        let want_elem = Self::elem_type_info(elem);
                        self.coerce_to(&elem_got, &want_elem);
                        self.emit_array_store_op(elem);
                        self.cb.emit_iinc_u16(idx_slot, 1);
                        self.cb.emit_branch_to(op::GOTO, top);
                        self.cb.patch_branch(exit);
                        self.cb.emit_load(JvmType::Ref, arr_slot);
                        return Ok(arr_ti);
                    } else {
                        emit_alloc(self.cb, &mut self.cf.cp);
                        return Ok(arr_ti);
                    }
                }
                "repeat" if !args.is_empty() => {
                    let count_ti = self.emit_expr(args[0].value)?;
                    self.coerce_to(&count_ti, &TypeInfo::primitive(JvmType::Int, "I"));
                    let n_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                    self.cb.emit_store(JvmType::Int, n_slot);
                    let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                    self.cb.emit_u8(op::ICONST_0);
                    self.cb.emit_store(JvmType::Int, i_slot);
                    let top = self.cb.pc();
                    self.cb.emit_load(JvmType::Int, i_slot);
                    self.cb.emit_load(JvmType::Int, n_slot);
                    let exit = self.cb.emit_branch(op::IF_ICMPGE);
                    if let Some(lam) = trailing_lambda.or_else(|| args.get(1).map(|a| a.value)) {
                        let rt = self.emit_inline_lambda_with_arg(
                            lam,
                            i_slot,
                            TypeInfo::primitive(JvmType::Int, "I"),
                        )?;
                        self.emit_pop(&rt);
                    }
                    self.cb.emit_iinc_u16(i_slot, 1);
                    self.cb.emit_branch_to(op::GOTO, top);
                    self.cb.patch_branch(exit);
                    return Ok(TypeInfo::void());
                }
                "run" if trailing_lambda.is_some() && args.is_empty() => {
                    return self.emit_inline_lambda_zero_arg(trailing_lambda.unwrap());
                }
                "with" if !args.is_empty() && trailing_lambda.is_some() => {
                    let ri = self.emit_expr(args[0].value)?;
                    let rslot = self.alloc_temp(ri.clone());
                    self.cb.emit_store(ri.jvm, rslot);
                    return self.emit_inline_lambda_with_this(trailing_lambda.unwrap(), rslot, ri);
                }
                "maxOf" | "minOf" if args.len() >= 2 => {
                    let a = self.emit_expr(args[0].value)?;
                    let b = self.emit_expr(args[1].value)?;
                    let want = if a.jvm == JvmType::Double || b.jvm == JvmType::Double {
                        TypeInfo::primitive(JvmType::Double, "D")
                    } else if a.jvm == JvmType::Float || b.jvm == JvmType::Float {
                        TypeInfo::primitive(JvmType::Float, "F")
                    } else if a.jvm == JvmType::Long || b.jvm == JvmType::Long {
                        TypeInfo::primitive(JvmType::Long, "J")
                    } else {
                        TypeInfo::primitive(JvmType::Int, "I")
                    };
                    if a.jvm != want.jvm {
                        let bs = self.alloc_temp(b.clone());
                        self.cb.emit_store(b.jvm, bs);
                        self.coerce_to(&a, &want);
                        self.cb.emit_load(b.jvm, bs);
                    }
                    self.coerce_to(&b, &want);
                    let mname = if fname == "maxOf" { "max" } else { "min" };
                    let mdesc = format!("({}{}){}", want.desc, want.desc, want.desc);
                    let m = self.cf.cp.add_methodref("java/lang/Math", mname, &mdesc);
                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                    return Ok(want);
                }
                "error" => {
                    let cls = self.cf.cp.add_class("java/lang/IllegalStateException");
                    let init = self.cf.cp.add_methodref(
                        "java/lang/IllegalStateException",
                        "<init>",
                        "(Ljava/lang/String;)V",
                    );
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if let Some(a0) = args.first() {
                        let ai = self.emit_expr(a0.value)?;
                        let _ = self.emit_box(&ai);
                        let vof = self.cf.cp.add_methodref(
                            "java/lang/String",
                            "valueOf",
                            "(Ljava/lang/Object;)Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, vof);
                    } else {
                        self.cb.emit_push_string(&mut self.cf.cp, "error");
                    }
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    return Ok(TypeInfo::never());
                }
                "require" | "check" if !args.is_empty() => {
                    let cond_ti = self.emit_expr(args[0].value)?;
                    self.coerce_to(&cond_ti, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                    let ok_br = self.cb.emit_branch(op::IFNE);
                    let ex_name = if fname == "require" {
                        "java/lang/IllegalArgumentException"
                    } else {
                        "java/lang/IllegalStateException"
                    };
                    let cls = self.cf.cp.add_class(ex_name);
                    let init = self
                        .cf
                        .cp
                        .add_methodref(ex_name, "<init>", "(Ljava/lang/String;)V");
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if let Some(lam) = trailing_lambda {
                        let li = self.emit_inline_lambda_zero_arg(lam)?;
                        let _ = self.emit_box(&li);
                        let vof = self.cf.cp.add_methodref(
                            "java/lang/String",
                            "valueOf",
                            "(Ljava/lang/Object;)Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, vof);
                    } else {
                        self.cb
                            .emit_push_string(&mut self.cf.cp, "Requirement failed");
                    }
                    self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    self.cb.emit_u8(op::ATHROW);
                    self.cb.patch_branch(ok_br);
                    return Ok(TypeInfo::void());
                }
                // Standard Java Exception constructors (`Exception("msg")`, `RuntimeException()`, etc.)
                "Exception"
                | "RuntimeException"
                | "Throwable"
                | "Error"
                | "AssertionError"
                | "IllegalArgumentException"
                | "IllegalStateException"
                | "NullPointerException"
                | "ClassCastException"
                | "IndexOutOfBoundsException"
                | "UnsupportedOperationException"
                | "NoSuchElementException"
                | "ArithmeticException"
                | "NumberFormatException" => {
                    let ex_int = if fname == "NoSuchElementException" {
                        "java/util/NoSuchElementException".to_string()
                    } else {
                        format!("java/lang/{fname}")
                    };
                    let cls = self.cf.cp.add_class(&ex_int);
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                    if let Some(a0) = args.first() {
                        let ai = self.emit_expr(a0.value)?;
                        if fname == "AssertionError" {
                            let _ = self.emit_box(&ai);
                            let init = self.cf.cp.add_methodref(
                                &ex_int,
                                "<init>",
                                "(Ljava/lang/Object;)V",
                            );
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        } else {
                            self.coerce_to(&ai, &TypeInfo::reference("java/lang/String"));
                            let init = self.cf.cp.add_methodref(
                                &ex_int,
                                "<init>",
                                "(Ljava/lang/String;)V",
                            );
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        }
                    } else {
                        let init = self.cf.cp.add_methodref(&ex_int, "<init>", "()V");
                        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                    }
                    return Ok(TypeInfo::reference(&ex_int));
                }
                _ => {}
            }

            // Local function call (`fun helper(...)` defined inside enclosing function!)
            if let Some((lsig, captured)) = self.local_fns.get(&fname).cloned() {
                if tail_position && self.find_local(&fname).is_none()
                    && self.emit_tail_call(&lsig, &args, trailing_lambda, TailReceiver::Implicit)?
                {
                    return Ok(TypeInfo::never());
                }
                let user_param_count = lsig.params.len().saturating_sub(captured.len());
                self.emit_ordered_args(
                    &args,
                    trailing_lambda,
                    &lsig.params[..user_param_count],
                    &lsig.param_names[..user_param_count],
                    &lsig.param_defaults[..user_param_count],
                    lsig.vararg_idx,
                    0,
                )?;
                for (_, cap_lv) in &captured {
                    self.cb.emit_load(cap_lv.storage_jvm(), cap_lv.slot);
                }
                let owner = lsig
                    .owner_internal
                    .clone()
                    .unwrap_or_else(|| self.compiler.main_internal.clone());
                let m = self.cf.cp.add_methodref(&owner, &lsig.name, &lsig.desc);
                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                return Ok(lsig.ret);
            }

            // Local function-typed variable OR object with `operator fun invoke(...)` (`block()`, `fn(x)`, `obj()`)
            if let Some(lv) = self.find_local(&fname) {
                if let Some(ref ci) = lv.info.internal_class {
                    let total_args = args.len() + usize::from(trailing_lambda.is_some());
                    if let Some((owner, is_if, msig)) = self.compiler.find_class_method(ci, "invoke", total_args) {
                        self.load_local(&lv);
                        self.emit_ordered_args(
                            &args,
                            trailing_lambda,
                            &msig.params,
                            &msig.param_names,
                            &msig.param_defaults,
                            msig.vararg_idx,
                            0,
                        )?;
                        if is_if {
                            let mut slots = 1u8;
                            for p in &msig.params {
                                slots += p.jvm.slots() as u8;
                            }
                            let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_invoke_interface(m, slots);
                        } else {
                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        return Ok(msig.ret);
                    }
                    if ci == "java/util/function/Function" {
                        self.load_local(&lv);
                        if args.len() <= 1 {
                            if let Some(a0) = args.first() {
                                let ai = self.emit_expr(a0.value)?;
                                let _ = self.emit_box(&ai);
                            } else {
                                self.cb.emit_u8(op::ACONST_NULL);
                            }
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/function/Function",
                                "apply",
                                "(Ljava/lang/Object;)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                        } else {
                            self.emit_new_array_with_elems(JvmType::Ref, &args)?;
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/function/Function",
                                "apply",
                                "(Ljava/lang/Object;)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                        }
                        return Ok(TypeInfo::reference("java/lang/Object"));
                    }
                }
            }

            // Top-level property holding Function or object with `operator fun invoke(...)`!
            if let Some(tp) = self.compiler.top_props.get(&fname).cloned() {
                if let Some(ref ci) = tp.info.internal_class {
                    let total_args = args.len() + usize::from(trailing_lambda.is_some());
                    let main_int = tp.owner_internal.as_deref().unwrap_or(&self.compiler.main_internal).to_owned();
                    if let Some((owner, is_if, msig)) = self.compiler.find_class_method(ci, "invoke", total_args) {
                        if tp.has_getter {
                            let gm = self.cf.cp.add_methodref(&main_int, &format!("get${}", tp.name), &format!("(){}", tp.info.desc));
                            self.cb.emit_op_u16(op::INVOKESTATIC, gm);
                        } else {
                            let fr = self.cf.cp.add_fieldref(&main_int, &tp.name, &tp.info.desc);
                            self.cb.emit_op_u16(op::GETSTATIC, fr);
                        }
                        self.emit_ordered_args(
                            &args,
                            trailing_lambda,
                            &msig.params,
                            &msig.param_names,
                            &msig.param_defaults,
                            msig.vararg_idx,
                            0,
                        )?;
                        if is_if {
                            let mut slots = 1u8;
                            for p in &msig.params {
                                slots += p.jvm.slots() as u8;
                            }
                            let m = self.cf.cp.add_interface_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_invoke_interface(m, slots);
                        } else {
                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        return Ok(msig.ret);
                    }
                    if ci == "java/util/function/Function" {
                        if tp.has_getter {
                            let gm = self.cf.cp.add_methodref(&main_int, &format!("get${}", tp.name), &format!("(){}", tp.info.desc));
                            self.cb.emit_op_u16(op::INVOKESTATIC, gm);
                        } else {
                            let fr = self.cf.cp.add_fieldref(&main_int, &tp.name, &tp.info.desc);
                            self.cb.emit_op_u16(op::GETSTATIC, fr);
                        }
                        if args.len() <= 1 {
                            if let Some(a0) = args.first() {
                                let ai = self.emit_expr(a0.value)?;
                                let _ = self.emit_box(&ai);
                            } else {
                                self.cb.emit_u8(op::ACONST_NULL);
                            }
                        } else {
                            self.emit_new_array_with_elems(JvmType::Ref, &args)?;
                        }
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/function/Function",
                            "apply",
                            "(Ljava/lang/Object;)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        return Ok(TypeInfo::reference("java/lang/Object"));
                    }
                }
            }

            // Constructor call `ClassName(...)` OR SAM interface conversion `FunIFace { ... }`!
            if let Some(meta) = self.compiler.class_for_name(&fname).cloned() {
                if meta.is_interface {
                    let lam_opt = trailing_lambda.or_else(|| args.first().map(|a| a.value));
                    if let (Some(lam_e), Some(sam)) = (lam_opt, self.compiler.find_sam_method(&meta.internal_name)) {
                        if let Expr::Lambda { params, body, .. } = *self.compiler.file.expr(lam_e) {
                            return self.emit_lambda_object_sam(params, body, Some((meta.internal_name.clone(), sam)));
                        }
                    }
                }
                if !meta.is_interface && meta.kind != ClassKind::Object {
                    // Prefer secondary constructor if it matches exact arg count AND argument types better than primary!
                    let arg_guesses: Vec<TypeInfo> = args.iter().map(|a| self.guess_expr_type(a.value)).collect();
                    let primary_n = meta.ctor_params.len();
                    let primary_req = meta
                        .ctor_defaults
                        .iter()
                        .filter(|d| d.is_none())
                        .count();
                    let primary_arity_ok = (args.len() >= primary_req && args.len() <= primary_n)
                        || meta.ctor_vararg_idx.is_some();
                    let primary_types_match = primary_arity_ok
                        && args.len() == primary_n
                        && arg_guesses
                            .iter()
                            .zip(meta.ctor_params.iter())
                            .all(|(g, p)| g.desc == p.info.desc || p.info.desc == "Ljava/lang/Object;");
                    if !primary_types_match {
                        let sec_match = meta
                            .secondary_ctors
                            .iter()
                            .find(|(_, st, _, _)| {
                                st.len() == args.len()
                                    && arg_guesses
                                        .iter()
                                        .zip(st.iter())
                                        .all(|(g, p)| g.desc == p.desc || p.desc == "Ljava/lang/Object;")
                            })
                            .or_else(|| {
                                if !primary_arity_ok {
                                    meta.secondary_ctors.iter().find(|(_, st, _, _)| st.len() == args.len())
                                } else {
                                    None
                                }
                            })
                            .cloned();
                        if let Some((sdesc, stypes, snames, sdefs)) = sec_match {
                                                let cls = self.cf.cp.add_class(&meta.internal_name);
                    self.cb.emit_op_u16(op::NEW, cls);
                    self.cb.emit_u8(op::DUP);
                            self.emit_ordered_args(&args, trailing_lambda, &stypes, &snames, &sdefs, None, 0)?;
                            let init = self
                                .cf
                                .cp
                                .add_methodref(&meta.internal_name, "<init>", &sdesc);
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                            return Ok(TypeInfo::reference(&meta.internal_name));
                        }
                    }
                    return self.emit_primary_constructor(&meta, &args, trailing_lambda);
                }
            }

            // Instance method inside `this` (or enclosing class's companion, or `buildString`/`buildList` receiver!)
            if let Some(ref this_int) = self.this_internal.clone() {
                if this_int == "java/lang/StringBuilder" && matches!(fname.as_str(), "append" | "appendLine") {
                    self.emit_load_this();
                    if !args.is_empty() {
                        let ai = self.emit_expr(args[0].value)?;
                        let m = self.cf.cp.add_methodref("java/lang/StringBuilder", "append", Self::sb_append_desc(&ai));
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    }
                    if fname == "appendLine" {
                        self.cb.emit_push_int(&mut self.cf.cp, '\n' as i64);
                        let m2 = self.cf.cp.add_methodref("java/lang/StringBuilder", "append", "(C)Ljava/lang/StringBuilder;");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m2);
                    }
                    return Ok(TypeInfo::reference("java/lang/StringBuilder"));
                }
                if matches!(this_int.as_str(), "java/util/List" | "java/util/ArrayList" | "java/util/Set") && fname == "add" && !args.is_empty() {
                    self.emit_load_this();
                    let ai = self.emit_expr(args[0].value)?;
                    let _ = self.emit_box(&ai);
                    let m = self.cf.cp.add_interface_methodref("java/util/Collection", "add", "(Ljava/lang/Object;)Z");
                    self.cb.emit_invoke_interface(m, 2);
                    return Ok(TypeInfo::primitive(JvmType::Boolean, "Z"));
                }
                let total_args = args.len() + usize::from(trailing_lambda.is_some());
                if let Some((owner, is_if, sig)) =
                    self.compiler.find_selected_method(this_int, &fname, |methods| {
                        JvmCompiler::pick_typed_overload(methods, &args, total_args, false,
                            |expr| self.guess_expr_type(expr))
                    })
                {
                    if tail_position && self.find_local(&fname).is_none()
                        && self.compiler.has_unambiguous_method(&owner, &fname)
                        && self.emit_tail_call(&sig, &args, trailing_lambda, TailReceiver::Implicit)?
                    {
                        return Ok(TypeInfo::never());
                    }
                    self.emit_load_this();
                    self.emit_ordered_args(
                        &args,
                        trailing_lambda,
                        &sig.params,
                        &sig.param_names,
                        &sig.param_defaults,
                        sig.vararg_idx,
                        0,
                    )?;
                    if is_if {
                        let mut slots = 1u8;
                        for p in &sig.params {
                            slots += p.jvm.slots() as u8;
                        }
                        let m = self
                            .cf
                            .cp
                            .add_interface_methodref(&owner, &sig.name, &sig.desc);
                        self.cb.emit_invoke_interface(m, slots);
                    } else {
                        let m = self.cf.cp.add_methodref(&owner, &sig.name, &sig.desc);
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                    }
                    return Ok(sig.ret);
                }
                // Check companion object methods from inside class body
                if let Some(cm) = self.compiler.resolve_class_meta(this_int).cloned() {
                    if let (Some(comp_int), Some(comp_name)) =
                        (&cm.companion_internal, &cm.companion_name)
                    {
                        if let Some((cowner, _, csig)) =
                            self.compiler.find_class_method(comp_int, &fname, total_args)
                        {
                            let fr = self.cf.cp.add_fieldref(
                                &cm.internal_name,
                                comp_name,
                                &format!("L{comp_int};"),
                            );
                            self.cb.emit_op_u16(op::GETSTATIC, fr);
                            self.emit_ordered_args(
                                &args,
                                trailing_lambda,
                                &csig.params,
                                &csig.param_names,
                                &csig.param_defaults,
                                csig.vararg_idx,
                                0,
                            )?;
                            let m = self.cf.cp.add_methodref(&cowner, &csig.name, &csig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            return Ok(csig.ret);
                        }
                    }
                }
            }

            // Static top-level function call (with overloading, named args, defaults, varargs!)
            if let Some(list) = self.compiler.top_fns.get(&fname).cloned() {
                let total_args = args.len() + usize::from(trailing_lambda.is_some());
                if let Some(sig) = JvmCompiler::pick_typed_overload(&list, &args, total_args, false, |expr| self.guess_expr_type(expr)).cloned() {
                    if tail_position && list.len() == 1
                        && self.emit_tail_call(&sig, &args, trailing_lambda, TailReceiver::Implicit)?
                    {
                        return Ok(TypeInfo::never());
                    }
                    if sig.has_receiver {
                        if let Some(lv) = self.find_local("this") {
                            self.load_local(&lv);
                            if let Some(w0) = sig.params.first() {
                                self.coerce_to(&lv.info, w0);
                            }
                        } else if let Some(w0) = sig.params.first() {
                            self.emit_default_zero(w0);
                        }
                    }
                    self.emit_top_level_invocation(&sig, &args, trailing_lambda, type_args)?;
                    return Ok(sig.ret);
                }
            }
        }

        // Member call `receiver.method(...)` or `receiver?.method(...)`
        if let Expr::MemberAccess {
            receiver,
            member,
            is_safe,
            ..
        } = *self.compiler.file.expr(callee)
        {
            let mname = self.compiler.file.str(member.name).to_string();
            let total_args = args.len() + usize::from(trailing_lambda.is_some());

            if !is_safe {
                if let Some((class, overloads)) = self.compiler.java_static_member(
                    receiver, &mname, self.locals, &self.compiler.java_static_methods,
                ) {
                    if let Some(signature) = JvmCompiler::pick_typed_overload(overloads, &args, total_args, false, |expr| self.guess_expr_type(expr)).cloned() {
                        if class.is_interface {
                            let owner = class.internal_name.clone();
                            self.emit_ordered_args(&args, trailing_lambda, &signature.params, &signature.param_names,
                                &signature.param_defaults, signature.vararg_idx, 0)?;
                            let method = self.cf.cp.add_interface_methodref(&owner, &signature.name, &signature.desc);
                            self.cb.emit_op_u16(op::INVOKESTATIC, method);
                        } else {
                            self.emit_top_level_invocation(&signature, &args, trailing_lambda, type_args)?;
                        }
                        return Ok(signature.ret);
                    }
                }
                if let Some(qualified) = self.compiler.namespace_member(receiver, &mname, self.locals) {
                    let signature = self.compiler.qualified_functions.get(&qualified)
                        .and_then(|overloads| JvmCompiler::pick_typed_overload(overloads, &args, total_args, false, |expr| self.guess_expr_type(expr)))
                        .filter(|signature| !signature.has_receiver).cloned();
                    if let Some(signature) = signature {
                        self.emit_top_level_invocation(&signature, &args, trailing_lambda, type_args)?;
                        return Ok(signature.ret);
                    }
                    if let Some(class) = self.compiler.qualified_class(&qualified).cloned() {
                        if !class.is_interface && class.kind != ClassKind::Object {
                            return self.emit_primary_constructor(&class, &args, trailing_lambda);
                        }
                    }
                }
            }

            // Static / companion / enum / nested-class qualifiers!
            if let Expr::Ident(rid) = *self.compiler.file.expr(receiver) {
                let rname = self.compiler.file.str(rid.name);
                match (rname, mname.as_str()) {
                    ("Class", "forName") if args.len() == 1 && !self.compiler.classes.contains_key("Class") => {
                        let argument = self.emit_expr(args[0].value)?;
                        if argument.is_never {
                            return Ok(argument);
                        }
                        self.coerce_to(&argument, &TypeInfo::reference("java/lang/String"));
                        let load = self.cf.cp.add_methodref("java/lang/Class", "forName", "(Ljava/lang/String;)Ljava/lang/Class;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, load);
                        return Ok(TypeInfo::reference("java/lang/Class"));
                    }
                    ("Result", "success" | "failure") if args.len() == 1 && !self.compiler.classes.contains_key("Result") => {
                        let argument = self.emit_expr(args[0].value)?;
                        if argument.is_never {
                            return Ok(argument);
                        }
                        if mname == "failure" {
                            self.coerce_to(&argument, &TypeInfo::reference("java/lang/Throwable"));
                            let factory = self.cf.cp.add_methodref("kotlin/ResultKt", "createFailure", "(Ljava/lang/Throwable;)Ljava/lang/Object;");
                            self.cb.emit_op_u16(op::INVOKESTATIC, factory);
                        } else {
                            let _ = self.emit_box(&argument);
                        }
                        return Ok(TypeInfo::reference("java/lang/Object"));
                    }
                    ("System", "nanoTime") => {
                        let m = self.cf.cp.add_methodref("java/lang/System", "nanoTime", "()J");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                    }
                    ("System", "currentTimeMillis") => {
                        let m = self
                            .cf
                            .cp
                            .add_methodref("java/lang/System", "currentTimeMillis", "()J");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                    }
                    ("System", "getenv") if !args.is_empty() => {
                        let ai = self.emit_expr(args[0].value)?;
                        self.coerce_to(&ai, &TypeInfo::reference("java/lang/String"));
                        let m = self.cf.cp.add_methodref(
                            "java/lang/System",
                            "getenv",
                            "(Ljava/lang/String;)Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        return Ok(TypeInfo::reference("java/lang/String"));
                    }
                    ("Math", "floorDiv") if args.len() >= 2 => {
                        let a = self.emit_expr(args[0].value)?;
                        let b = self.emit_expr(args[1].value)?;
                        if a.jvm == JvmType::Long || b.jvm == JvmType::Long {
                            self.coerce_to(&b, &TypeInfo::primitive(JvmType::Long, "J"));
                            let m = self
                                .cf
                                .cp
                                .add_methodref("java/lang/Math", "floorDiv", "(JJ)J");
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            return Ok(TypeInfo::primitive(JvmType::Long, "J"));
                        }
                        self.coerce_to(&b, &TypeInfo::primitive(JvmType::Int, "I"));
                        let m = self
                            .cf
                            .cp
                            .add_methodref("java/lang/Math", "floorDiv", "(II)I");
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        return Ok(TypeInfo::primitive(JvmType::Int, "I"));
                    }
                    ("Math", "abs" | "max" | "min" | "sqrt" | "pow" | "floor" | "ceil")
                        if !args.is_empty() =>
                    {
                        if args.len() == 1 {
                            let a = self.emit_expr(args[0].value)?;
                            let want = if matches!(mname.as_str(), "sqrt" | "floor" | "ceil") {
                                TypeInfo::primitive(JvmType::Double, "D")
                            } else if matches!(a.jvm, JvmType::Long | JvmType::Float | JvmType::Double) {
                                a.clone()
                            } else {
                                TypeInfo::primitive(JvmType::Int, "I")
                            };
                            self.coerce_to(&a, &want);
                            let mdesc = format!("({}){}", want.desc, want.desc);
                            let m = self.cf.cp.add_methodref("java/lang/Math", &mname, &mdesc);
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            return Ok(want);
                        } else {
                            let a = self.emit_expr(args[0].value)?;
                            let b = self.emit_expr(args[1].value)?;
                            let want = if mname == "pow" || a.jvm == JvmType::Double || b.jvm == JvmType::Double {
                                TypeInfo::primitive(JvmType::Double, "D")
                            } else if a.jvm == JvmType::Float || b.jvm == JvmType::Float {
                                TypeInfo::primitive(JvmType::Float, "F")
                            } else if a.jvm == JvmType::Long || b.jvm == JvmType::Long {
                                TypeInfo::primitive(JvmType::Long, "J")
                            } else {
                                TypeInfo::primitive(JvmType::Int, "I")
                            };
                            if a.jvm != want.jvm {
                                let bs = self.alloc_temp(b.clone());
                                self.cb.emit_store(b.jvm, bs);
                                self.coerce_to(&a, &want);
                                self.cb.emit_load(b.jvm, bs);
                            }
                            self.coerce_to(&b, &want);
                            let mdesc = format!("({}{}){}", want.desc, want.desc, want.desc);
                            let m = self.cf.cp.add_methodref("java/lang/Math", &mname, &mdesc);
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            return Ok(want);
                        }
                    }
                    ("String", "format") => {
                        return self.emit_string_format(&args);
                    }
                    _ => {}
                }

                // Enum static methods `Season.values()` / `Season.valueOf("SPRING")`
                if let Some(cm) = self.compiler.classes.get(rname).cloned() {
                    if cm.kind == ClassKind::EnumClass {
                        if mname == "values" && args.is_empty() {
                            let desc = format!("()[L{};", cm.internal_name);
                            let m = self.cf.cp.add_methodref(&cm.internal_name, "values", &desc);
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            return Ok(TypeInfo::array_of(JvmType::Ref));
                        }
                        if mname == "valueOf" && args.len() == 1 {
                            let a0 = self.emit_expr(args[0].value)?;
                            self.coerce_to(&a0, &TypeInfo::reference("java/lang/String"));
                            let desc = format!("(Ljava/lang/String;)L{};", cm.internal_name);
                            let m = self
                                .cf
                                .cp
                                .add_methodref(&cm.internal_name, "valueOf", &desc);
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            return Ok(TypeInfo::reference(&cm.internal_name));
                        }
                    }
                    // Nested class constructor `Outer.Inner(...)`
                    let nested_key = format!("{rname}${mname}");
                    if let Some(nm) = self.compiler.classes.get(&nested_key).cloned() {
                        if !nm.is_interface && nm.kind != ClassKind::Object {
                            let cidx = self.cf.cp.add_class(&nm.internal_name);
                            self.cb.emit_op_u16(op::NEW, cidx);
                            self.cb.emit_u8(op::DUP);
                            let pt: Vec<TypeInfo> =
                                nm.ctor_params.iter().map(|f| f.info.clone()).collect();
                            let pn: Vec<String> =
                                nm.ctor_params.iter().map(|f| f.name.clone()).collect();
                            self.emit_ordered_args(
                                &args,
                                trailing_lambda,
                                &pt,
                                &pn,
                                &nm.ctor_defaults,
                                nm.ctor_vararg_idx,
                                0,
                            )?;
                            let init = self
                                .cf
                                .cp
                                .add_methodref(&nm.internal_name, "<init>", &nm.ctor_desc);
                            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                            return Ok(TypeInfo::reference(&nm.internal_name));
                        }
                    }
                    // Companion method call `Foo.create(...)`
                    if let (Some(comp_int), Some(comp_name)) =
                        (&cm.companion_internal, &cm.companion_name)
                    {
                        if let Some((cowner, _, csig)) =
                            self.compiler.find_class_method(comp_int, &mname, total_args)
                        {
                            let fr = self.cf.cp.add_fieldref(
                                &cm.internal_name,
                                comp_name,
                                &format!("L{comp_int};"),
                            );
                            self.cb.emit_op_u16(op::GETSTATIC, fr);
                            self.emit_ordered_args(
                                &args,
                                trailing_lambda,
                                &csig.params,
                                &csig.param_names,
                                &csig.param_defaults,
                                csig.vararg_idx,
                                0,
                            )?;
                            let m = self.cf.cp.add_methodref(&cowner, &csig.name, &csig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            return Ok(csig.ret);
                        }
                    }
                }
            }

            // `super.foo(...)` -> INVOKESPECIAL on superclass!
            if matches!(*self.compiler.file.expr(receiver), Expr::Super { .. }) {
                if let Some(ref this_int) = self.this_internal.clone() {
                    if let Some(cm) = self.compiler.resolve_class_meta(this_int).cloned() {
                        if let Some((owner, _, sig)) =
                            self.compiler
                                .find_class_method(&cm.super_internal, &mname, total_args)
                        {
                            self.cb.emit_load(JvmType::Ref, 0);
                            self.emit_ordered_args(
                                &args,
                                trailing_lambda,
                                &sig.params,
                                &sig.param_names,
                                &sig.param_defaults,
                                sig.vararg_idx,
                                0,
                            )?;
                            let m = self.cf.cp.add_methodref(&owner, &sig.name, &sig.desc);
                            self.cb.emit_op_u16(op::INVOKESPECIAL, m);
                            return Ok(sig.ret);
                        }
                    }
                }
            }

            // Exact compile-time Kotlin `trimIndent()` / `trimMargin()` on literal raw strings!
            if args.is_empty() && matches!(mname.as_str(), "trimIndent" | "trimMargin") {
                if let Expr::StringLit { value, .. } = *self.compiler.file.expr(self.unwrap_parens(receiver)) {
                    let raw = self.compiler.file.str(value);
                    let mut lines: Vec<&str> = raw.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
                    if lines.first().is_some_and(|l| l.trim().is_empty()) {
                        lines.remove(0);
                    }
                    if lines.last().is_some_and(|l| l.trim().is_empty()) {
                        lines.pop();
                    }
                    let result = if mname == "trimMargin" {
                        lines
                            .iter()
                            .map(|l| {
                                let t = l.trim_start();
                                t.strip_prefix('|').unwrap_or(l)
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        let min_indent = lines
                            .iter()
                            .filter(|l| !l.trim().is_empty())
                            .map(|l| l.len() - l.trim_start().len())
                            .min()
                            .unwrap_or(0);
                        lines
                            .iter()
                            .map(|l| {
                                if l.len() >= min_indent && !l.trim().is_empty() {
                                    &l[min_indent..]
                                } else if l.trim().is_empty() {
                                    ""
                                } else {
                                    l.trim_start()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    self.cb.emit_push_string(&mut self.cf.cp, &result);
                    return Ok(TypeInfo::reference("java/lang/String"));
                }
            }

            let recv_info = self.emit_expr(receiver)?;
            let safe_null_br = if is_safe && recv_info.jvm == JvmType::Ref {
                self.cb.emit_u8(op::DUP);
                Some(self.cb.emit_branch(op::IFNULL))
            } else {
                None
            };

            let mut call_res: Option<TypeInfo> = None;

            // FIRST: Check user class methods BEFORE generic Collection/List names like `add`/`get` (fixes all 5 panics!)
            if let Some(ref cls_int) = recv_info.internal_class {
                if let Some((owner, is_if, msig)) =
                    self.compiler.find_selected_method(cls_int, &mname, |methods| {
                        JvmCompiler::pick_typed_overload(methods, &args, total_args, false,
                            |expr| self.guess_expr_type(expr))
                    })
                {
                    if tail_position && !is_safe && self.is_current_dispatch_receiver(receiver)
                        && self.compiler.has_unambiguous_method(&owner, &mname)
                        && self.emit_tail_call(&msig, &args, trailing_lambda, TailReceiver::DispatchOnStack)?
                    {
                        return Ok(TypeInfo::never());
                    }
                    // Special handling for data class `copy(...)` with partial/named args: fill omitted fields from receiver!
                    if mname == "copy" {
                        if let Some(cm) = self.compiler.resolve_class_meta(&owner).cloned() {
                            if cm.is_data && args.len() < cm.ctor_params.len() {
                                let rslot = self.alloc_temp(recv_info.clone());
                                self.cb.emit_store(JvmType::Ref, rslot);
                                self.cb.emit_load(JvmType::Ref, rslot);
                                let mut bound: Vec<Option<ExprId>> = vec![None; cm.ctor_params.len()];
                                let mut pos = 0usize;
                                for a in &args {
                                    if let Some(nm) = a.name {
                                        let ns = self.compiler.file.str(nm.name);
                                        if let Some(idx) = cm.ctor_params.iter().position(|f| f.name == ns) {
                                            bound[idx] = Some(a.value);
                                        }
                                    } else {
                                        while pos < bound.len() && bound[pos].is_some() {
                                            pos += 1;
                                        }
                                        if pos < bound.len() {
                                            bound[pos] = Some(a.value);
                                            pos += 1;
                                        }
                                    }
                                }
                                for (pi, f) in cm.ctor_params.iter().enumerate() {
                                    if let Some(ae) = bound[pi] {
                                        let ai = self.emit_expr(ae)?;
                                        self.coerce_to(&ai, &f.info);
                                    } else {
                                        self.cb.emit_load(JvmType::Ref, rslot);
                                        let fr = self.cf.cp.add_fieldref(&owner, &f.name, &f.info.desc);
                                        self.cb.emit_op_u16(op::GETFIELD, fr);
                                    }
                                }
                                let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                                self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                call_res = Some(msig.ret.clone());
                            }
                        }
                    }
                    if call_res.is_none() {
                        self.emit_ordered_args(
                            &args,
                            trailing_lambda,
                            &msig.params,
                            &msig.param_names,
                            &msig.param_defaults,
                            msig.vararg_idx,
                            0,
                        )?;
                        if is_if {
                            let mut slots = 1u8;
                            for p in &msig.params {
                                slots += p.jvm.slots() as u8;
                            }
                            let m = self
                                .cf
                                .cp
                                .add_interface_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_invoke_interface(m, slots);
                        } else {
                            let m = self.cf.cp.add_methodref(&owner, &msig.name, &msig.desc);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        call_res = Some(msig.ret);
                    }
                }
            }

            // SECOND: Check user top-level extension functions `fun Receiver.mname(...)` (matching receiver type FIRST!)
            if call_res.is_none() {
                if let Some(list) = self.compiler.top_fns.get(&mname).cloned() {
                    let exact_recv: Vec<MethodSig> = list
                        .iter()
                        .filter(|s| {
                            s.has_receiver
                                && s.params.first().is_some_and(|p| p.desc == recv_info.desc)
                        })
                        .cloned()
                        .collect();
                    let chosen = if !exact_recv.is_empty() {
                        JvmCompiler::pick_typed_overload(&exact_recv, &args, total_args, true, |expr| self.guess_expr_type(expr)).cloned()
                    } else {
                        JvmCompiler::pick_typed_overload(&list, &args, total_args, true, |expr| self.guess_expr_type(expr)).cloned()
                    };
                    if let Some(ext_sig) = chosen {
                        if ext_sig.has_receiver {
                            if let Some(want0) = ext_sig.params.first() {
                                self.coerce_to(&recv_info, want0);
                            }
                            if tail_position && !is_safe && list.len() == 1
                                && self.emit_tail_call(&ext_sig, &args, trailing_lambda, TailReceiver::ExtensionOnStack)?
                            {
                                return Ok(TypeInfo::never());
                            }
                            self.emit_top_level_invocation(&ext_sig, &args, trailing_lambda, type_args)?;
                            call_res = Some(ext_sig.ret);
                        }
                    }
                }
            }

            // THIRD: Built-in Kotlin/JVM methods!
            if call_res.is_none() {
                call_res = match mname.as_str() {
                    "createCoroutine" | "startCoroutine"
                        if args.len() == 1 && recv_info.desc == "Ljava/util/function/Function;" =>
                    {
                        Some(self.emit_start_coroutine(&recv_info, &mname, args[0].value)?)
                    }
                    "resume" | "resumeWith" | "resumeWithException"
                        if args.len() == 1 && self.compiler.is_continuation(&recv_info) =>
                    {
                        Some(self.emit_resume_continuation(args[0].value, mname == "resumeWithException")?)
                    }
                    "getOrThrow" if args.is_empty() && recv_info.desc == "Ljava/lang/Object;" => {
                        self.cb.emit_u8(op::DUP);
                        let method = self.cf.cp.add_methodref("kotlin/ResultKt", "throwOnFailure", "(Ljava/lang/Object;)V");
                        self.cb.emit_op_u16(op::INVOKESTATIC, method);
                        Some(recv_info.clone())
                    }
                    "onFailure" if recv_info.desc == "Ljava/lang/Object;" && args.is_empty()
                        && trailing_lambda.is_some() =>
                    {
                        let result = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(JvmType::Ref, result);
                        self.cb.emit_load(JvmType::Ref, result);
                        let check = self.cf.cp.add_methodref("kotlin/Result", "exceptionOrNull-impl",
                            "(Ljava/lang/Object;)Ljava/lang/Throwable;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, check);
                        let throwable = TypeInfo::reference("java/lang/Throwable");
                        let error = self.alloc_temp(throwable.clone());
                        self.cb.emit_store(JvmType::Ref, error);
                        self.cb.emit_load(JvmType::Ref, error);
                        let success = self.cb.emit_branch(op::IFNULL);
                        let body = self.emit_inline_lambda_with_arg(trailing_lambda.unwrap(), error, throwable)?;
                        self.emit_pop(&body);
                        self.cb.patch_branch(success);
                        self.cb.emit_load(JvmType::Ref, result);
                        Some(recv_info.clone())
                    }
                    "exceptionOrNull" if args.is_empty() && recv_info.desc == "Ljava/lang/Object;" => {
                        let method = self.cf.cp.add_methodref("kotlin/Result", "exceptionOrNull-impl", "(Ljava/lang/Object;)Ljava/lang/Throwable;");
                        self.cb.emit_op_u16(op::INVOKESTATIC, method);
                        Some(TypeInfo::reference("java/lang/Throwable"))
                    }
                    "first" | "single" if args.is_empty() && trailing_lambda.is_some()
                        && matches!(recv_info.internal_class.as_deref(), Some("java/util/Collection" | "java/util/List"))
                        && reflection::reflected_element(self.compiler.file, receiver).is_some() =>
                    {
                        let element = reflection::reflected_element(self.compiler.file, receiver).unwrap();
                        Some(self.emit_reflection_selection(trailing_lambda.unwrap(), element, mname == "single")?)
                    }
                    "call" | "callBy" if reflection::accepts_callable(&recv_info)
                        && (mname == "call" || args.len() == 1) =>
                    {
                        let target = self.cf.cp.add_class("kotlin/reflect/KCallable");
                        self.cb.emit_op_u16(op::CHECKCAST, target);
                        let descriptor = if mname == "call" {
                            self.emit_new_array_with_elems(JvmType::Ref, &args)?;
                            "([Ljava/lang/Object;)Ljava/lang/Object;"
                        } else {
                            let map = self.emit_expr(args[0].value)?;
                            self.coerce_to(&map, &TypeInfo::reference("java/util/Map"));
                            "(Ljava/util/Map;)Ljava/lang/Object;"
                        };
                        let method = self.cf.cp.add_interface_methodref("kotlin/reflect/KCallable", &mname, descriptor);
                        self.cb.emit_invoke_interface(method, 2);
                        Some(TypeInfo::reference("java/lang/Object"))
                    }
                    "isInstance" if args.len() == 1 && recv_info.desc == "Lkotlin/reflect/KClass;" => {
                        let argument = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&argument);
                        let method = self.cf.cp.add_interface_methodref("kotlin/reflect/KClass", "isInstance", "(Ljava/lang/Object;)Z");
                        self.cb.emit_invoke_interface(method, 2);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "and" | "or" | "xor" | "shl" | "shr" | "ushr" if !args.is_empty() => {
                        let r_info = self.emit_expr(args[0].value)?;
                        let is_long = recv_info.jvm == JvmType::Long;
                        if matches!(mname.as_str(), "shl" | "shr" | "ushr") {
                            self.coerce_to(&r_info, &TypeInfo::primitive(JvmType::Int, "I"));
                        } else if is_long {
                            self.coerce_to(&r_info, &TypeInfo::primitive(JvmType::Long, "J"));
                        } else {
                            self.coerce_to(&r_info, &TypeInfo::primitive(JvmType::Int, "I"));
                        }
                        let op_byte = match (mname.as_str(), is_long) {
                            ("and", true) => op::LAND,
                            ("and", false) => op::IAND,
                            ("or", true) => op::LOR,
                            ("or", false) => op::IOR,
                            ("xor", true) => op::LXOR,
                            ("xor", false) => op::IXOR,
                            ("shl", true) => op::LSHL,
                            ("shl", false) => op::ISHL,
                            ("shr", true) => op::LSHR,
                            ("shr", false) => op::ISHR,
                            ("ushr", true) => op::LUSHR,
                            _ => op::IUSHR,
                        };
                        self.cb.emit_u8(op_byte);
                        Some(recv_info.clone())
                    }
                    "compareTo" if args.len() == 1 && recv_info.is_primitive() => {
                        let rhs_hint = self.guess_expr_type(args[0].value);
                        let (kind, owner) = if [recv_info.jvm, rhs_hint.jvm].contains(&JvmType::Double) {
                            (JvmType::Double, "java/lang/Double")
                        } else if [recv_info.jvm, rhs_hint.jvm].contains(&JvmType::Float) {
                            (JvmType::Float, "java/lang/Float")
                        } else if [recv_info.jvm, rhs_hint.jvm].contains(&JvmType::Long) {
                            (JvmType::Long, "java/lang/Long")
                        } else {
                            (JvmType::Int, "java/lang/Integer")
                        };
                        let operand = Self::elem_type_info(kind);
                        self.coerce_to(&recv_info, &operand);
                        let right = self.emit_expr(args[0].value)?;
                        self.coerce_to(&right, &operand);
                        let compare = self.cf.cp.add_methodref(owner, "compare", &format!("({0}{0})I", operand.desc));
                        self.cb.emit_op_u16(op::INVOKESTATIC, compare);
                        Some(Self::elem_type_info(JvmType::Int))
                    }
                    "inv" if args.is_empty() => {
                        if recv_info.jvm == JvmType::Long {
                            self.cb.emit_push_long(&mut self.cf.cp, -1);
                            self.cb.emit_u8(op::LXOR);
                            Some(TypeInfo::primitive(JvmType::Long, "J"))
                        } else {
                            self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Int, "I"));
                            self.cb.emit_u8(op::ICONST_M1);
                            self.cb.emit_u8(op::IXOR);
                            Some(TypeInfo::primitive(JvmType::Int, "I"))
                        }
                    }
                    "inc" | "dec" if args.is_empty() => {
                        let is_inc = mname == "inc";
                        match recv_info.jvm {
                            JvmType::Long => {
                                self.cb.emit_u8(op::LCONST_1);
                                self.cb.emit_u8(if is_inc { op::LADD } else { op::LSUB });
                                Some(recv_info.clone())
                            }
                            JvmType::Float => {
                                self.cb.emit_u8(op::FCONST_1);
                                self.cb.emit_u8(if is_inc { op::FADD } else { op::FSUB });
                                Some(recv_info.clone())
                            }
                            JvmType::Double => {
                                self.cb.emit_u8(op::DCONST_1);
                                self.cb.emit_u8(if is_inc { op::DADD } else { op::DSUB });
                                Some(recv_info.clone())
                            }
                            _ => {
                                self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Int, "I"));
                                self.cb.emit_u8(op::ICONST_1);
                                self.cb.emit_u8(if is_inc { op::IADD } else { op::ISUB });
                                Some(recv_info.clone())
                            }
                        }
                    }
                    "until" | "downTo" if args.len() == 1 => {
                        Some(self.emit_progression_call(&recv_info, args[0].value, mname == "downTo")?)
                    }
                    "step" if args.len() == 1 && JvmCompiler::progression_element(&recv_info).is_some() => {
                        Some(self.emit_progression_step(&recv_info, args[0].value)?)
                    }
                    "reversed"
                        if args.is_empty()
                            && JvmCompiler::progression_element(&recv_info).is_some() =>
                    {
                        let rcls = recv_info.internal_class.clone().unwrap();
                        let m = self
                            .cf
                            .cp
                            .add_methodref(&rcls, "reversed", &format!("()L{rcls};"));
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::reference(&rcls))
                    }
                    "toList"
                        if args.is_empty()
                            && JvmCompiler::progression_element(&recv_info).is_some() =>
                    {
                        let rcls = recv_info.internal_class.clone().unwrap();
                        let m = self
                            .cf
                            .cp
                            .add_methodref(&rcls, "toList", "()Ljava/util/List;");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::reference("java/util/List"))
                    }
                    "isEmpty" | "isNotEmpty" if args.is_empty() => {
                        let neg = mname == "isNotEmpty";
                        if JvmCompiler::progression_element(&recv_info).is_some()
                        {
                            let rcls = recv_info.internal_class.clone().unwrap();
                            let m = self.cf.cp.add_methodref(&rcls, "isEmpty", "()Z");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else if recv_info.desc == "Ljava/lang/String;" {
                            let m = self.cf.cp.add_methodref("java/lang/String", "isEmpty", "()Z");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else if recv_info.array_elem.is_some() {
                            self.cb.emit_u8(op::ARRAYLENGTH);
                            let z = self.cb.emit_branch(op::IFEQ);
                            self.cb.emit_u8(op::ICONST_0);
                            let e = self.cb.emit_branch(op::GOTO);
                            self.cb.patch_branch(z);
                            self.cb.emit_u8(op::ICONST_1);
                            self.cb.patch_branch(e);
                        } else if matches!(
                            recv_info.internal_class.as_deref(),
                            Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")
                        ) {
                            let m = self
                                .cf
                                .cp
                                .add_interface_methodref("java/util/Map", "isEmpty", "()Z");
                            self.cb.emit_invoke_interface(m, 1);
                        } else {
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/Collection",
                                "isEmpty",
                                "()Z",
                            );
                            self.cb.emit_invoke_interface(m, 1);
                        }
                        if neg {
                            self.cb.emit_u8(op::ICONST_1);
                            self.cb.emit_u8(op::IXOR);
                        }
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "toUInt" => {
                        self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Int, "I"));
                        let m = self.cf.cp.add_methodref(
                            "java/lang/Integer",
                            "toUnsignedLong",
                            "(I)J",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::primitive(JvmType::Long, "J"))
                    }
                    "toString" => {
                        match recv_info.jvm {
                            JvmType::Long => {
                                if let Some(a0) = args.first() {
                                    let r = self.emit_expr(a0.value)?;
                                    self.coerce_to(&r, &TypeInfo::primitive(JvmType::Int, "I"));
                                    let m = self.cf.cp.add_methodref(
                                        "java/lang/Long",
                                        "toString",
                                        "(JI)Ljava/lang/String;",
                                    );
                                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                                } else {
                                    let m = self.cf.cp.add_methodref(
                                        "java/lang/Long",
                                        "toString",
                                        "(J)Ljava/lang/String;",
                                    );
                                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                                }
                            }
                            JvmType::Double => {
                                let m = self.cf.cp.add_methodref(
                                    "java/lang/Double",
                                    "toString",
                                    "(D)Ljava/lang/String;",
                                );
                                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Float => {
                                let m = self.cf.cp.add_methodref(
                                    "java/lang/Float",
                                    "toString",
                                    "(F)Ljava/lang/String;",
                                );
                                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Int | JvmType::Byte | JvmType::Short => {
                                if let Some(a0) = args.first() {
                                    let r = self.emit_expr(a0.value)?;
                                    self.coerce_to(&r, &TypeInfo::primitive(JvmType::Int, "I"));
                                    let m = self.cf.cp.add_methodref(
                                        "java/lang/Integer",
                                        "toString",
                                        "(II)Ljava/lang/String;",
                                    );
                                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                                } else {
                                    let m = self.cf.cp.add_methodref(
                                        "java/lang/Integer",
                                        "toString",
                                        "(I)Ljava/lang/String;",
                                    );
                                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                                }
                            }
                            JvmType::Boolean => {
                                let m = self.cf.cp.add_methodref(
                                    "java/lang/Boolean",
                                    "toString",
                                    "(Z)Ljava/lang/String;",
                                );
                                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Char => {
                                let m = self.cf.cp.add_methodref(
                                    "java/lang/Character",
                                    "toString",
                                    "(C)Ljava/lang/String;",
                                );
                                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Ref => {
                                let m = self.cf.cp.add_methodref(
                                    "java/lang/String",
                                    "valueOf",
                                    "(Ljava/lang/Object;)Ljava/lang/String;",
                                );
                                self.cb.emit_op_u16(op::INVOKESTATIC, m);
                            }
                            JvmType::Void => {
                                self.cb.emit_push_string(&mut self.cf.cp, "kotlin.Unit");
                            }
                        }
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "toInt" => {
                        if recv_info.desc == "Ljava/lang/String;" {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Integer",
                                "parseInt",
                                "(Ljava/lang/String;)I",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Int, "I"));
                        }
                        Some(TypeInfo::primitive(JvmType::Int, "I"))
                    }
                    "toByte" => {
                        self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Byte, "B"));
                        Some(TypeInfo::primitive(JvmType::Byte, "B"))
                    }
                    "toShort" => {
                        self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Short, "S"));
                        Some(TypeInfo::primitive(JvmType::Short, "S"))
                    }
                    "toChar" => {
                        self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Char, "C"));
                        Some(TypeInfo::primitive(JvmType::Char, "C"))
                    }
                    "toLong" => {
                        if recv_info.desc == "Ljava/lang/String;" {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Long",
                                "parseLong",
                                "(Ljava/lang/String;)J",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Long, "J"));
                        }
                        Some(TypeInfo::primitive(JvmType::Long, "J"))
                    }
                    "toFloat" => {
                        if recv_info.desc == "Ljava/lang/String;" {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Float",
                                "parseFloat",
                                "(Ljava/lang/String;)F",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Float, "F"));
                        }
                        Some(TypeInfo::primitive(JvmType::Float, "F"))
                    }
                    "toDouble" => {
                        if recv_info.desc == "Ljava/lang/String;" {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Double",
                                "parseDouble",
                                "(Ljava/lang/String;)D",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            self.coerce_to(&recv_info, &TypeInfo::primitive(JvmType::Double, "D"));
                        }
                        Some(TypeInfo::primitive(JvmType::Double, "D"))
                    }
                    "toBoolean" if recv_info.desc == "Ljava/lang/String;" => {
                        let m = self.cf.cp.add_methodref(
                            "java/lang/Boolean",
                            "parseBoolean",
                            "(Ljava/lang/String;)Z",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "toIntOrNull" | "toLongOrNull" => {
                        let is_long = mname == "toLongOrNull";
                        let out_ti = self
                            .compiler
                            .name_to_type_info(if is_long { "Long" } else { "Int" }, true);
                        let str_slot = self.alloc_temp(TypeInfo::reference("java/lang/String"));
                        let res_slot = self.alloc_temp(out_ti.clone());
                        self.cb.emit_store(JvmType::Ref, str_slot);
                        self.cb.emit_u8(op::ACONST_NULL);
                        self.cb.emit_store(JvmType::Ref, res_slot);

                        let start_pc = self.cb.pc() as u16;
                        self.cb.emit_load(JvmType::Ref, str_slot);
                        if is_long {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Long",
                                "valueOf",
                                "(Ljava/lang/String;)Ljava/lang/Long;",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/Integer",
                                "valueOf",
                                "(Ljava/lang/String;)Ljava/lang/Integer;",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        }
                        self.cb.emit_store(JvmType::Ref, res_slot);
                        let end_pc = self.cb.pc() as u16;
                        let done_br = self.cb.emit_branch(op::GOTO);
                        let handler_pc = self.cb.pc() as u16;
                        self.cb.emit_u8(op::POP);
                        let nfe = self.cf.cp.add_class("java/lang/NumberFormatException");
                        self.cb.exception_table.push(ExceptionHandler {
                            start_pc,
                            end_pc,
                            handler_pc,
                            catch_type: nfe,
                        });
                        self.cb.patch_branch(done_br);
                        self.cb.emit_load(JvmType::Ref, res_slot);
                        Some(out_ti)
                    }
                    "isNaN" | "isInfinite" | "isFinite"
                        if matches!(recv_info.jvm, JvmType::Double | JvmType::Float) =>
                    {
                        let (cls, desc) = if recv_info.jvm == JvmType::Float {
                            ("java/lang/Float", "(F)Z")
                        } else {
                            ("java/lang/Double", "(D)Z")
                        };
                        let m = self.cf.cp.add_methodref(cls, &mname, desc);
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "append" if recv_info.desc == "Ljava/lang/StringBuilder;" && !args.is_empty() => {
                        let ai = self.emit_expr(args[0].value)?;
                        let m = self.cf.cp.add_methodref(
                            "java/lang/StringBuilder",
                            "append",
                            Self::sb_append_desc(&ai),
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::reference("java/lang/StringBuilder"))
                    }
                    "appendLine" if recv_info.desc == "Ljava/lang/StringBuilder;" => {
                        if !args.is_empty() {
                            let ai = self.emit_expr(args[0].value)?;
                            let m = self.cf.cp.add_methodref(
                                "java/lang/StringBuilder",
                                "append",
                                Self::sb_append_desc(&ai),
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        self.cb.emit_push_int(&mut self.cf.cp, '\n' as i64);
                        let m2 = self.cf.cp.add_methodref(
                            "java/lang/StringBuilder",
                            "append",
                            "(C)Ljava/lang/StringBuilder;",
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m2);
                        Some(TypeInfo::reference("java/lang/StringBuilder"))
                    }
                    "format" if recv_info.desc == "Ljava/lang/String;" => {
                        let fmt_slot = self.alloc_temp(TypeInfo::reference("java/lang/String"));
                        self.cb.emit_store(JvmType::Ref, fmt_slot);
                        let first_is_locale = args.first().is_some_and(|a| {
                            matches!(*self.compiler.file.expr(a.value), Expr::MemberAccess { .. })
                        });
                        if first_is_locale && !args.is_empty() {
                            let _ = self.emit_expr(args[0].value)?;
                            let loc_slot = self.alloc_temp(TypeInfo::reference("java/util/Locale"));
                            self.cb.emit_store(JvmType::Ref, loc_slot);
                            let _ = self.emit_new_array_with_elems(JvmType::Ref, &args[1..])?;
                            let arr_slot = self.alloc_temp(TypeInfo::array_of(JvmType::Ref));
                            self.cb.emit_store(JvmType::Ref, arr_slot);
                            self.cb.emit_load(JvmType::Ref, loc_slot);
                            self.cb.emit_load(JvmType::Ref, fmt_slot);
                            self.cb.emit_load(JvmType::Ref, arr_slot);
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "format",
                                "(Ljava/util/Locale;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        } else {
                            let _ = self.emit_new_array_with_elems(JvmType::Ref, &args)?;
                            let arr_slot = self.alloc_temp(TypeInfo::array_of(JvmType::Ref));
                            self.cb.emit_store(JvmType::Ref, arr_slot);
                            self.cb.emit_load(JvmType::Ref, fmt_slot);
                            self.cb.emit_load(JvmType::Ref, arr_slot);
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "format",
                                "(Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        }
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "trim" | "toUpperCase" | "uppercase" | "toLowerCase" | "lowercase"
                    | "trimIndent"
                        if recv_info.desc == "Ljava/lang/String;" && args.is_empty() =>
                    {
                        let jname = match mname.as_str() {
                            "uppercase" => "toUpperCase",
                            "lowercase" => "toLowerCase",
                            "trimIndent" => "stripIndent",
                            other => other,
                        };
                        let m = self.cf.cp.add_methodref(
                            "java/lang/String",
                            jname,
                            "()Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "substring" if recv_info.desc == "Ljava/lang/String;" && !args.is_empty() => {
                        let a0 = self.emit_expr(args[0].value)?;
                        self.coerce_to(&a0, &TypeInfo::primitive(JvmType::Int, "I"));
                        if args.len() >= 2 {
                            let a1 = self.emit_expr(args[1].value)?;
                            self.coerce_to(&a1, &TypeInfo::primitive(JvmType::Int, "I"));
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "substring",
                                "(II)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "substring",
                                "(I)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "startsWith" | "endsWith"
                        if recv_info.desc == "Ljava/lang/String;" && !args.is_empty() =>
                    {
                        let a0 = self.emit_expr(args[0].value)?;
                        self.coerce_to(&a0, &TypeInfo::reference("java/lang/String"));
                        let m = self.cf.cp.add_methodref(
                            "java/lang/String",
                            &mname,
                            "(Ljava/lang/String;)Z",
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "contains" if args.len() == 1 && recv_info.jvm == JvmType::Ref => {
                        let receiver_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(JvmType::Ref, receiver_slot);
                        let argument = self.emit_expr(args[0].value)?;
                        if argument.is_never {
                            return Ok(argument);
                        }
                        let argument_slot = self.alloc_temp(argument.clone());
                        self.cb.emit_store(argument.jvm, argument_slot);
                        self.emit_container_membership(&recv_info, receiver_slot, &argument, argument_slot);
                        Some(Self::elem_type_info(JvmType::Boolean))
                    }
                    "indexOf" | "lastIndexOf"
                        if recv_info.desc == "Ljava/lang/String;" && !args.is_empty() =>
                    {
                        let a0 = self.emit_expr(args[0].value)?;
                        if a0.jvm == JvmType::Char {
                            let m = self
                                .cf
                                .cp
                                .add_methodref("java/lang/String", &mname, "(I)I");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            self.coerce_to(&a0, &TypeInfo::reference("java/lang/String"));
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                &mname,
                                "(Ljava/lang/String;)I",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        Some(TypeInfo::primitive(JvmType::Int, "I"))
                    }
                    "replace" if recv_info.desc == "Ljava/lang/String;" && args.len() >= 2 => {
                        let a0 = self.emit_expr(args[0].value)?;
                        let a1 = self.emit_expr(args[1].value)?;
                        if a0.jvm == JvmType::Char && a1.jvm == JvmType::Char {
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "replace",
                                "(CC)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        } else {
                            let s1 = self.alloc_temp(TypeInfo::reference("java/lang/String"));
                            self.coerce_to(&a1, &TypeInfo::reference("java/lang/String"));
                            self.cb.emit_store(JvmType::Ref, s1);
                            self.coerce_to(&a0, &TypeInfo::reference("java/lang/String"));
                            self.cb.emit_load(JvmType::Ref, s1);
                            let m = self.cf.cp.add_methodref(
                                "java/lang/String",
                                "replace",
                                "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Ljava/lang/String;",
                            );
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        }
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "reversed" if recv_info.desc == "Ljava/lang/String;" && args.is_empty() => {
                        let sb = self.cf.cp.add_class("java/lang/StringBuilder");
                        let sslot = self.alloc_temp(TypeInfo::reference("java/lang/String"));
                        self.cb.emit_store(JvmType::Ref, sslot);
                        self.cb.emit_op_u16(op::NEW, sb);
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_load(JvmType::Ref, sslot);
                        let init = self.cf.cp.add_methodref(
                            "java/lang/StringBuilder",
                            "<init>",
                            "(Ljava/lang/String;)V",
                        );
                        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
                        let rev = self.cf.cp.add_methodref(
                            "java/lang/StringBuilder",
                            "reverse",
                            "()Ljava/lang/StringBuilder;",
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, rev);
                        let ts = self.cf.cp.add_methodref(
                            "java/lang/StringBuilder",
                            "toString",
                            "()Ljava/lang/String;",
                        );
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, ts);
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "toCharArray" if recv_info.desc == "Ljava/lang/String;" && args.is_empty() => {
                        let m = self
                            .cf
                            .cp
                            .add_methodref("java/lang/String", "toCharArray", "()[C");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(TypeInfo::array_of(JvmType::Char))
                    }
                    "until" | "downTo" if args.len() == 1 => {
                        Some(self.emit_progression_call(&recv_info, args[0].value, mname == "downTo")?)
                    }
                    "step" if args.len() == 1 && JvmCompiler::progression_element(&recv_info).is_some() => {
                        Some(self.emit_progression_step(&recv_info, args[0].value)?)
                    }
                    "reversed"
                        if args.is_empty()
                            && JvmCompiler::progression_element(&recv_info).is_some() =>
                    {
                        let rcls = recv_info.internal_class.clone().unwrap();
                        let m = self
                            .cf
                            .cp
                            .add_methodref(&rcls, "reversed", &format!("()L{rcls};"));
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                        Some(recv_info.clone())
                    }
                    "addAll" if !args.is_empty() && recv_info.jvm == JvmType::Ref => {
                        let a0 = self.emit_expr(args[0].value)?;
                        let ccls = self.cf.cp.add_class("java/util/Collection");
                        let _ = self.emit_box(&a0);
                        self.cb.emit_op_u16(op::CHECKCAST, ccls);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Collection",
                            "addAll",
                            "(Ljava/util/Collection;)Z",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "clear" if args.is_empty() && recv_info.desc == "Ljava/lang/StringBuilder;" => {
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_u8(op::ICONST_0);
                        let method = self.cf.cp.add_methodref("java/lang/StringBuilder", "setLength", "(I)V");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, method);
                        Some(recv_info.clone())
                    }
                    "clear" if args.is_empty() && matches!(recv_info.internal_class.as_deref(),
                        Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")) =>
                    {
                        let clear = self.cf.cp.add_interface_methodref("java/util/Map", "clear", "()V");
                        self.cb.emit_invoke_interface(clear, 1);
                        Some(TypeInfo::void())
                    }
                    "clear" if args.is_empty() && recv_info.jvm == JvmType::Ref => {
                        let m = self
                            .cf
                            .cp
                            .add_interface_methodref("java/util/Collection", "clear", "()V");
                        self.cb.emit_invoke_interface(m, 1);
                        Some(TypeInfo::void())
                    }
                    "remove" if args.len() == 1 && recv_info.jvm == JvmType::Ref => {
                        let a0 = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&a0);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Collection",
                            "remove",
                            "(Ljava/lang/Object;)Z",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "removeAt" if args.len() == 1 && recv_info.jvm == JvmType::Ref => {
                        let a0 = self.emit_expr(args[0].value)?;
                        self.coerce_to(&a0, &TypeInfo::primitive(JvmType::Int, "I"));
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/List",
                            "remove",
                            "(I)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::reference("java/lang/Object"))
                    }
                    "fold" if args.len() == 1 && trailing_lambda.is_some() => {
                        let lam_id = trailing_lambda.unwrap();
                        let recv_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(JvmType::Ref, recv_slot);
                        let init_ti = self.emit_expr(args[0].value)?;
                        let acc_slot = self.alloc_temp(init_ti.clone());
                        self.cb.emit_store(init_ti.jvm, acc_slot);
                        let (acc_name, el_name, lam_body) = match *self.compiler.file.expr(lam_id) {
                            Expr::Lambda { params, body, .. } => {
                                let ps = self.compiler.file.params(params);
                                let a = ps.first().map(|p| self.compiler.file.str(p.name.name).to_string()).unwrap_or_else(|| "acc".to_string());
                                let e = ps.get(1).map(|p| self.compiler.file.str(p.name.name).to_string()).unwrap_or_else(|| "it".to_string());
                                (a, e, Some(body))
                            }
                            _ => ("acc".to_string(), "it".to_string(), None),
                        };
                        if let Some(body) = lam_body {
                            if let Some(elem_jvm) = recv_info.array_elem {
                                let elem_ti = Self::elem_type_info(elem_jvm);
                                let len_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                                self.cb.emit_load(JvmType::Ref, recv_slot);
                                self.cb.emit_u8(op::ARRAYLENGTH);
                                self.cb.emit_store(JvmType::Int, len_slot);
                                let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                                self.cb.emit_u8(op::ICONST_0);
                                self.cb.emit_store(JvmType::Int, i_slot);
                                let el_slot = self.alloc_temp(elem_ti.clone());
                                let top = self.cb.pc();
                                self.cb.emit_load(JvmType::Int, i_slot);
                                self.cb.emit_load(JvmType::Int, len_slot);
                                let exit_br = self.cb.emit_branch(op::IF_ICMPGE);
                                self.cb.emit_load(JvmType::Ref, recv_slot);
                                self.cb.emit_load(JvmType::Int, i_slot);
                                let _ = self.emit_array_load(elem_jvm);
                                self.cb.emit_store(elem_ti.jvm, el_slot);
                                self.locals.push(FastMap::default());
                                self.locals.last_mut().unwrap().insert(acc_name, LocalVar { slot: acc_slot, info: init_ti.clone(), cell: false });
                                self.locals.last_mut().unwrap().insert(el_name, LocalVar { slot: el_slot, info: elem_ti, cell: false });
                                let res_ti = self.emit_block(body, true)?;
                                self.locals.pop();
                                self.coerce_to(&res_ti, &init_ti);
                                self.cb.emit_store(init_ti.jvm, acc_slot);
                                self.cb.emit_iinc_u16(i_slot, 1);
                                self.cb.emit_branch_to(op::GOTO, top);
                                self.cb.patch_branch(exit_br);
                            } else {
                                self.cb.emit_load(JvmType::Ref, recv_slot);
                                let ic = self.cf.cp.add_class("java/lang/Iterable");
                                self.cb.emit_op_u16(op::CHECKCAST, ic);
                                let mit = self.cf.cp.add_interface_methodref("java/lang/Iterable", "iterator", "()Ljava/util/Iterator;");
                                self.cb.emit_invoke_interface(mit, 1);
                                let it_slot = self.alloc_temp(TypeInfo::reference("java/util/Iterator"));
                                self.cb.emit_store(JvmType::Ref, it_slot);
                                let el_slot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                                let top = self.cb.pc();
                                self.cb.emit_load(JvmType::Ref, it_slot);
                                let mhn = self.cf.cp.add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
                                self.cb.emit_invoke_interface(mhn, 1);
                                let exit_br = self.cb.emit_branch(op::IFEQ);
                                self.cb.emit_load(JvmType::Ref, it_slot);
                                let mnx = self.cf.cp.add_interface_methodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
                                self.cb.emit_invoke_interface(mnx, 1);
                                self.cb.emit_store(JvmType::Ref, el_slot);
                                self.locals.push(FastMap::default());
                                self.locals.last_mut().unwrap().insert(acc_name, LocalVar { slot: acc_slot, info: init_ti.clone(), cell: false });
                                self.locals.last_mut().unwrap().insert(el_name, LocalVar { slot: el_slot, info: TypeInfo::reference("java/lang/Object"), cell: false });
                                let res_ti = self.emit_block(body, true)?;
                                self.locals.pop();
                                self.coerce_to(&res_ti, &init_ti);
                                self.cb.emit_store(init_ti.jvm, acc_slot);
                                self.cb.emit_branch_to(op::GOTO, top);
                                self.cb.patch_branch(exit_br);
                            }
                        }
                        self.cb.emit_load(init_ti.jvm, acc_slot);
                        Some(init_ti)
                    }
                    "iterator" if args.is_empty() && recv_info.jvm == JvmType::Ref => {
                        let ic = self.cf.cp.add_class("java/lang/Iterable");
                        self.cb.emit_op_u16(op::CHECKCAST, ic);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/lang/Iterable",
                            "iterator",
                            "()Ljava/util/Iterator;",
                        );
                        self.cb.emit_invoke_interface(m, 1);
                        Some(TypeInfo::reference("java/util/Iterator"))
                    }
                    "hasNext" if args.is_empty() && recv_info.jvm == JvmType::Ref => {
                        let ic = self.cf.cp.add_class("java/util/Iterator");
                        self.cb.emit_op_u16(op::CHECKCAST, ic);
                        let m = self
                            .cf
                            .cp
                            .add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
                        self.cb.emit_invoke_interface(m, 1);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "next" if args.is_empty() && recv_info.jvm == JvmType::Ref => {
                        let ic = self.cf.cp.add_class("java/util/Iterator");
                        self.cb.emit_op_u16(op::CHECKCAST, ic);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Iterator",
                            "next",
                            "()Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 1);
                        Some(TypeInfo::reference("java/lang/Object"))
                    }
                    "equals" if args.len() == 1 => {
                        let _ = self.emit_box(&recv_info);
                        let a0 = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&a0);
                        let m = self.cf.cp.add_methodref(
                            "java/util/Objects",
                            "equals",
                            "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "hashCode" if args.is_empty() => {
                        let _ = self.emit_box(&recv_info);
                        let m = self.cf.cp.add_methodref(
                            "java/util/Objects",
                            "hashCode",
                            "(Ljava/lang/Object;)I",
                        );
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::primitive(JvmType::Int, "I"))
                    }
                    "let" if trailing_lambda.is_some() => {
                        let lam_id = trailing_lambda.unwrap();
                        let val_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(recv_info.jvm, val_slot);
                        Some(self.emit_inline_lambda_with_arg(lam_id, val_slot, recv_info.clone())?)
                    }
                    "also" if trailing_lambda.is_some() => {
                        let lam_id = trailing_lambda.unwrap();
                        let val_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(recv_info.jvm, val_slot);
                        let rt =
                            self.emit_inline_lambda_with_arg(lam_id, val_slot, recv_info.clone())?;
                        self.emit_pop(&rt);
                        self.cb.emit_load(recv_info.jvm, val_slot);
                        Some(recv_info.clone())
                    }
                    "run" if trailing_lambda.is_some() => {
                        let lam_id = trailing_lambda.unwrap();
                        let val_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(recv_info.jvm, val_slot);
                        Some(self.emit_inline_lambda_with_this(
                            lam_id,
                            val_slot,
                            recv_info.clone(),
                        )?)
                    }
                    "apply" if trailing_lambda.is_some() => {
                        let lam_id = trailing_lambda.unwrap();
                        let val_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(recv_info.jvm, val_slot);
                        let rt = self.emit_inline_lambda_with_this(
                            lam_id,
                            val_slot,
                            recv_info.clone(),
                        )?;
                        self.emit_pop(&rt);
                        self.cb.emit_load(recv_info.jvm, val_slot);
                        Some(recv_info.clone())
                    }
                    "takeIf" | "takeUnless" if trailing_lambda.is_some() => {
                        let is_unless = mname == "takeUnless";
                        let lam_id = trailing_lambda.unwrap();
                        let val_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(recv_info.jvm, val_slot);
                        let cond =
                            self.emit_inline_lambda_with_arg(lam_id, val_slot, recv_info.clone())?;
                        self.coerce_to(&cond, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                        let fail_br = self
                            .cb
                            .emit_branch(if is_unless { op::IFNE } else { op::IFEQ });
                        self.cb.emit_load(recv_info.jvm, val_slot);
                        let boxed = self.emit_box(&recv_info);
                        let end_br = self.cb.emit_branch(op::GOTO);
                        self.cb.patch_branch(fail_br);
                        self.cb.emit_u8(op::ACONST_NULL);
                        self.cb.patch_branch(end_br);
                        Some(boxed)
                    }
                    "invoke" if recv_info.internal_class.as_deref() == Some("java/util/function/Function") => {
                        if args.len() <= 1 {
                            if let Some(a0) = args.first() {
                                let ai = self.emit_expr(a0.value)?;
                                let _ = self.emit_box(&ai);
                            } else {
                                self.cb.emit_u8(op::ACONST_NULL);
                            }
                        } else {
                            self.emit_new_array_with_elems(JvmType::Ref, &args)?;
                        }
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/function/Function",
                            "apply",
                            "(Ljava/lang/Object;)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::reference("java/lang/Object"))
                    }
                    "add" if !args.is_empty() => {
                        let ai = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&ai);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Collection",
                            "add",
                            "(Ljava/lang/Object;)Z",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "remove" if !args.is_empty() => {
                        let ai = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&ai);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Collection",
                            "remove",
                            "(Ljava/lang/Object;)Z",
                        );
                        self.cb.emit_invoke_interface(m, 2);
                        Some(TypeInfo::primitive(JvmType::Boolean, "Z"))
                    }
                    "clear" if args.is_empty() && recv_info.desc == "Ljava/lang/StringBuilder;" => {
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_u8(op::ICONST_0);
                        let method = self.cf.cp.add_methodref("java/lang/StringBuilder", "setLength", "(I)V");
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, method);
                        Some(recv_info.clone())
                    }
                    "clear" if args.is_empty() && matches!(recv_info.internal_class.as_deref(),
                        Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")) =>
                    {
                        let clear = self.cf.cp.add_interface_methodref("java/util/Map", "clear", "()V");
                        self.cb.emit_invoke_interface(clear, 1);
                        Some(TypeInfo::void())
                    }
                    "clear" if args.is_empty() => {
                        let m = self
                            .cf
                            .cp
                            .add_interface_methodref("java/util/Collection", "clear", "()V");
                        self.cb.emit_invoke_interface(m, 1);
                        Some(TypeInfo::void())
                    }
                    "put" if args.len() >= 2 => {
                        let k = self.emit_expr(args[0].value)?;
                        let _ = self.emit_box(&k);
                        let v = self.emit_expr(args[1].value)?;
                        let _ = self.emit_box(&v);
                        let m = self.cf.cp.add_interface_methodref(
                            "java/util/Map",
                            "put",
                            "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                        );
                        self.cb.emit_invoke_interface(m, 3);
                        Some(TypeInfo::reference("java/lang/Object"))
                    }
                    "get" if !args.is_empty() => {
                        if let Some(elem) = recv_info.array_elem {
                            let ai = self.emit_expr(args[0].value)?;
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            Some(self.emit_array_load(elem))
                        } else if recv_info.desc == "Ljava/lang/String;" {
                            let ai = self.emit_expr(args[0].value)?;
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            let m = self.cf.cp.add_methodref("java/lang/String", "charAt", "(I)C");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            Some(TypeInfo::primitive(JvmType::Char, "C"))
                        } else if matches!(
                            recv_info.internal_class.as_deref(),
                            Some("java/util/Map" | "java/util/HashMap" | "java/util/LinkedHashMap")
                        ) {
                            let ki = self.emit_expr(args[0].value)?;
                            let _ = self.emit_box(&ki);
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/Map",
                                "get",
                                "(Ljava/lang/Object;)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                            Some(TypeInfo::reference("java/lang/Object"))
                        } else {
                            let ai = self.emit_expr(args[0].value)?;
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/List",
                                "get",
                                "(I)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                            Some(TypeInfo::reference("java/lang/Object"))
                        }
                    }
                    "set" if args.len() >= 2 => {
                        if let Some(elem) = recv_info.array_elem {
                            let ai = self.emit_expr(args[0].value)?;
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            let vi = self.emit_expr(args[1].value)?;
                            self.coerce_to(&vi, &Self::elem_type_info(elem));
                            self.emit_array_store_op(elem);
                            Some(TypeInfo::void())
                        } else {
                            let ai = self.emit_expr(args[0].value)?;
                            self.coerce_to(&ai, &TypeInfo::primitive(JvmType::Int, "I"));
                            let vi = self.emit_expr(args[1].value)?;
                            let _ = self.emit_box(&vi);
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/List",
                                "set",
                                "(ILjava/lang/Object;)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 3);
                            Some(TypeInfo::reference("java/lang/Object"))
                        }
                    }
                    "first" if args.is_empty() => {
                        if let Some(elem) = recv_info.array_elem {
                            self.cb.emit_u8(op::ICONST_0);
                            Some(self.emit_array_load(elem))
                        } else if recv_info.desc == "Ljava/lang/String;" {
                            self.cb.emit_u8(op::ICONST_0);
                            let m = self.cf.cp.add_methodref("java/lang/String", "charAt", "(I)C");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                            Some(TypeInfo::primitive(JvmType::Char, "C"))
                        } else {
                            self.cb.emit_u8(op::ICONST_0);
                            let m = self.cf.cp.add_interface_methodref(
                                "java/util/List",
                                "get",
                                "(I)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(m, 2);
                            Some(TypeInfo::reference("java/lang/Object"))
                        }
                    }
                    "last" if args.is_empty() => {
                        if let Some(elem) = recv_info.array_elem {
                            self.cb.emit_u8(op::DUP);
                            self.cb.emit_u8(op::ARRAYLENGTH);
                            self.cb.emit_u8(op::ICONST_1);
                            self.cb.emit_u8(op::ISUB);
                            Some(self.emit_array_load(elem))
                        } else if recv_info.desc == "Ljava/lang/String;" {
                            self.cb.emit_u8(op::DUP);
                            let ml = self.cf.cp.add_methodref("java/lang/String", "length", "()I");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, ml);
                            self.cb.emit_u8(op::ICONST_1);
                            self.cb.emit_u8(op::ISUB);
                            let mc = self.cf.cp.add_methodref("java/lang/String", "charAt", "(I)C");
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, mc);
                            Some(TypeInfo::primitive(JvmType::Char, "C"))
                        } else {
                            self.cb.emit_u8(op::DUP);
                            let ms = self
                                .cf
                                .cp
                                .add_interface_methodref("java/util/List", "size", "()I");
                            self.cb.emit_invoke_interface(ms, 1);
                            self.cb.emit_u8(op::ICONST_1);
                            self.cb.emit_u8(op::ISUB);
                            let mg = self.cf.cp.add_interface_methodref(
                                "java/util/List",
                                "get",
                                "(I)Ljava/lang/Object;",
                            );
                            self.cb.emit_invoke_interface(mg, 2);
                            Some(TypeInfo::reference("java/lang/Object"))
                        }
                    }
                    "contentToString" if recv_info.array_elem.is_some() => {
                        let desc = format!("({})Ljava/lang/String;", recv_info.desc);
                        let m = self.cf.cp.add_methodref("java/util/Arrays", "toString", &desc);
                        self.cb.emit_op_u16(op::INVOKESTATIC, m);
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "joinToString" => {
                        // Emit simple join with separator (default ", ")
                        let sep_slot = self.alloc_temp(TypeInfo::reference("java/lang/String"));
                        let src_slot = self.alloc_temp(recv_info.clone());
                        self.cb.emit_store(JvmType::Ref, src_slot);
                        if let Some(a0) = args.first() {
                            let si = self.emit_expr(a0.value)?;
                            self.coerce_to(&si, &TypeInfo::reference("java/lang/String"));
                        } else {
                            self.cb.emit_push_string(&mut self.cf.cp, ", ");
                        }
                        self.cb.emit_store(JvmType::Ref, sep_slot);
                        let sb = self.cf.cp.add_class("java/lang/StringBuilder");
                        let sb_init = self.cf.cp.add_methodref("java/lang/StringBuilder", "<init>", "()V");
                        let sb_app_str = self.cf.cp.add_methodref("java/lang/StringBuilder", "append", "(Ljava/lang/String;)Ljava/lang/StringBuilder;");
                        let sb_app_obj = self.cf.cp.add_methodref("java/lang/StringBuilder", "append", "(Ljava/lang/Object;)Ljava/lang/StringBuilder;");
                        let sb_ts = self.cf.cp.add_methodref("java/lang/StringBuilder", "toString", "()Ljava/lang/String;");
                        self.cb.emit_op_u16(op::NEW, sb);
                        self.cb.emit_u8(op::DUP);
                        self.cb.emit_op_u16(op::INVOKESPECIAL, sb_init);
                        let sb_slot = self.alloc_temp(TypeInfo::reference("java/lang/StringBuilder"));
                        self.cb.emit_store(JvmType::Ref, sb_slot);
                        let i_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
                        self.cb.emit_u8(op::ICONST_0);
                        self.cb.emit_store(JvmType::Int, i_slot);
                        if let Some(elem) = recv_info.array_elem {
                            let top = self.cb.pc();
                            self.cb.emit_load(JvmType::Int, i_slot);
                            self.cb.emit_load(JvmType::Ref, src_slot);
                            self.cb.emit_u8(op::ARRAYLENGTH);
                            let exit = self.cb.emit_branch(op::IF_ICMPGE);
                            self.cb.emit_load(JvmType::Int, i_slot);
                            let no_sep = self.cb.emit_branch(op::IFEQ);
                            self.cb.emit_load(JvmType::Ref, sb_slot);
                            self.cb.emit_load(JvmType::Ref, sep_slot);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_app_str);
                            self.cb.emit_u8(op::POP);
                            self.cb.patch_branch(no_sep);
                            self.cb.emit_load(JvmType::Ref, sb_slot);
                            self.cb.emit_load(JvmType::Ref, src_slot);
                            self.cb.emit_load(JvmType::Int, i_slot);
                            let et = self.emit_array_load(elem);
                            let app = self.cf.cp.add_methodref("java/lang/StringBuilder", "append", Self::sb_append_desc(&et));
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, app);
                            self.cb.emit_u8(op::POP);
                            self.cb.emit_iinc_u16(i_slot, 1);
                            self.cb.emit_branch_to(op::GOTO, top);
                            self.cb.patch_branch(exit);
                        } else {
                            let it_m = self.cf.cp.add_interface_methodref("java/lang/Iterable", "iterator", "()Ljava/util/Iterator;");
                            self.cb.emit_load(JvmType::Ref, src_slot);
                            self.cb.emit_invoke_interface(it_m, 1);
                            let it_slot = self.alloc_temp(TypeInfo::reference("java/util/Iterator"));
                            self.cb.emit_store(JvmType::Ref, it_slot);
                            let top = self.cb.pc();
                            self.cb.emit_load(JvmType::Ref, it_slot);
                            let hn = self.cf.cp.add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
                            self.cb.emit_invoke_interface(hn, 1);
                            let exit = self.cb.emit_branch(op::IFEQ);
                            self.cb.emit_load(JvmType::Int, i_slot);
                            let no_sep = self.cb.emit_branch(op::IFEQ);
                            self.cb.emit_load(JvmType::Ref, sb_slot);
                            self.cb.emit_load(JvmType::Ref, sep_slot);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_app_str);
                            self.cb.emit_u8(op::POP);
                            self.cb.patch_branch(no_sep);
                            self.cb.emit_load(JvmType::Ref, sb_slot);
                            self.cb.emit_load(JvmType::Ref, it_slot);
                            let nx = self.cf.cp.add_interface_methodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
                            self.cb.emit_invoke_interface(nx, 1);
                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_app_obj);
                            self.cb.emit_u8(op::POP);
                            self.cb.emit_iinc_u16(i_slot, 1);
                            self.cb.emit_branch_to(op::GOTO, top);
                            self.cb.patch_branch(exit);
                        }
                        self.cb.emit_load(JvmType::Ref, sb_slot);
                        self.cb.emit_op_u16(op::INVOKEVIRTUAL, sb_ts);
                        Some(TypeInfo::reference("java/lang/String"))
                    }
                    "sortedBy" | "sortedByDescending" if matches!(
                        recv_info.internal_class.as_deref(),
                        Some("java/util/Collection" | "java/util/List" | "java/util/ArrayList"
                             | "java/util/Set" | "java/util/LinkedHashSet")
                    ) && (trailing_lambda.is_some() || args.len() == 1) => {
                        let selector = trailing_lambda.unwrap_or_else(|| args[0].value);
                        Some(self.emit_sorted_collection(&recv_info, selector, mname == "sortedByDescending")?)
                    }
                    "map" | "filter" | "forEach" if trailing_lambda.is_some() => {
                        Some(self.emit_collection_lambda_op(
                            recv_info.clone(),
                            &mname,
                            trailing_lambda.unwrap(),
                        )?)
                    }
                    _ => {
                        // Fallback: dynamic interface/class dispatch when static receiver was erased to java/lang/Object
                        if recv_info.internal_class.as_deref() == Some("java/lang/Object") {
                            let target_meta = self
                                .compiler
                                .classes
                                .values()
                                .find(|m| m.is_interface && m.methods.contains_key(&mname))
                                .cloned()
                                .or_else(|| {
                                    self.compiler
                                        .classes
                                        .values()
                                        .find(|m| m.methods.contains_key(&mname))
                                        .cloned()
                                });
                            if let Some(meta) = target_meta {
                                if let Some(list) = meta.methods.get(&mname) {
                                    if let Some(msig) =
                                        JvmCompiler::pick_overload(list, total_args, false).cloned()
                                    {
                                        let c = self.cf.cp.add_class(&meta.internal_name);
                                        self.cb.emit_op_u16(op::CHECKCAST, c);
                                        self.emit_ordered_args(
                                            &args,
                                            trailing_lambda,
                                            &msig.params,
                                            &msig.param_names,
                                            &msig.param_defaults,
                                            msig.vararg_idx,
                                            0,
                                        )?;
                                        if meta.is_interface {
                                            let mut slots = 1u8;
                                            for p in &msig.params {
                                                slots += p.jvm.slots() as u8;
                                            }
                                            let m = self.cf.cp.add_interface_methodref(
                                                &meta.internal_name,
                                                &msig.name,
                                                &msig.desc,
                                            );
                                            self.cb.emit_invoke_interface(m, slots);
                                        } else {
                                            let m = self.cf.cp.add_methodref(
                                                &meta.internal_name,
                                                &msig.name,
                                                &msig.desc,
                                            );
                                            self.cb.emit_op_u16(op::INVOKEVIRTUAL, m);
                                        }
                                        Some(msig.ret)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };
            }

            if let Some(mut rt) = call_res {
                if let Some(null_br) = safe_null_br {
                    if rt.jvm == JvmType::Void {
                        let end_br = self.cb.emit_branch(op::GOTO);
                        self.cb.patch_branch(null_br);
                        self.cb.emit_u8(op::POP);
                        self.cb.patch_branch(end_br);
                    } else {
                        let boxed = self.emit_box(&rt);
                        let end_br = self.cb.emit_branch(op::GOTO);
                        self.cb.patch_branch(null_br);
                        self.cb.emit_u8(op::POP);
                        self.cb.emit_u8(op::ACONST_NULL);
                        self.cb.patch_branch(end_br);
                        rt = TypeInfo {
                            jvm: JvmType::Ref,
                            desc: boxed.desc,
                            internal_class: boxed.internal_class,
                            array_elem: rt.array_elem,
                            nullable_prim: if rt.is_primitive() {
                                Some(rt.jvm)
                            } else {
                                None
                            },
                            is_never: false,
                        };
                    }
                }
                return Ok(rt);
            }

            // Unresolved method fallback: cleanly balance stack even with safe_null_br!
            if let Some(null_br) = safe_null_br {
                self.cb.patch_branch(null_br);
            }
            self.emit_pop(&recv_info);
            for a in args {
                let ai = self.emit_expr(a.value)?;
                self.emit_pop(&ai);
            }
            self.cb.emit_u8(op::ACONST_NULL);
            return Ok(TypeInfo::reference("java/lang/Object"));
        }

        // Calling an arbitrary expression returning a Function (`getLambda()(x)`, `({ x -> x + 1 })(5)`)!
        let cti = self.emit_expr(callee)?;
        if cti.internal_class.as_deref() == Some("java/util/function/Function") {
            if args.len() <= 1 {
                if let Some(a0) = args.first() {
                    let ai = self.emit_expr(a0.value)?;
                    let _ = self.emit_box(&ai);
                } else {
                    self.cb.emit_u8(op::ACONST_NULL);
                }
            } else {
                self.emit_new_array_with_elems(JvmType::Ref, &args)?;
            }
            let m = self.cf.cp.add_interface_methodref(
                "java/util/function/Function",
                "apply",
                "(Ljava/lang/Object;)Ljava/lang/Object;",
            );
            self.cb.emit_invoke_interface(m, 2);
            return Ok(TypeInfo::reference("java/lang/Object"));
        }
        self.emit_pop(&cti);
        for a in args {
            let ai = self.emit_expr(a.value)?;
            self.emit_pop(&ai);
        }
        self.cb.emit_u8(op::ACONST_NULL);
        Ok(TypeInfo::reference("java/lang/Object"))
    }

    fn emit_string_format(&mut self, args: &[ValueArgument]) -> Result<TypeInfo, CodegenError> {
        if args.is_empty() {
            self.cb.emit_push_string(&mut self.cf.cp, "");
            return Ok(TypeInfo::reference("java/lang/String"));
        }
        let first_is_locale = matches!(*self.compiler.file.expr(args[0].value), Expr::MemberAccess { .. });
        if first_is_locale && args.len() >= 2 {
            let loc_ti = self.emit_expr(args[0].value)?;
            let _ = loc_ti;
            let fmt_ti = self.emit_expr(args[1].value)?;
            self.coerce_to(&fmt_ti, &TypeInfo::reference("java/lang/String"));
            let varargs = &args[2..];
            self.cb.emit_push_int(&mut self.cf.cp, varargs.len() as i64);
            let obj_cls = self.cf.cp.add_class("java/lang/Object");
            self.cb.emit_op_u16(op::ANEWARRAY, obj_cls);
            for (idx, a) in varargs.iter().enumerate() {
                self.cb.emit_u8(op::DUP);
                self.cb.emit_push_int(&mut self.cf.cp, idx as i64);
                let ai = self.emit_expr(a.value)?;
                let _ = self.emit_box(&ai);
                self.cb.emit_u8(op::AASTORE);
            }
            let m = self.cf.cp.add_methodref(
                "java/lang/String",
                "format",
                "(Ljava/util/Locale;Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, m);
        } else {
            let fmt_ti = self.emit_expr(args[0].value)?;
            self.coerce_to(&fmt_ti, &TypeInfo::reference("java/lang/String"));
            let varargs = &args[1..];
            self.cb.emit_push_int(&mut self.cf.cp, varargs.len() as i64);
            let obj_cls = self.cf.cp.add_class("java/lang/Object");
            self.cb.emit_op_u16(op::ANEWARRAY, obj_cls);
            for (idx, a) in varargs.iter().enumerate() {
                self.cb.emit_u8(op::DUP);
                self.cb.emit_push_int(&mut self.cf.cp, idx as i64);
                let ai = self.emit_expr(a.value)?;
                let _ = self.emit_box(&ai);
                self.cb.emit_u8(op::AASTORE);
            }
            let m = self.cf.cp.add_methodref(
                "java/lang/String",
                "format",
                "(Ljava/lang/String;[Ljava/lang/Object;)Ljava/lang/String;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, m);
        }
        Ok(TypeInfo::reference("java/lang/String"))
    }

    fn emit_inline_lambda_with_arg(
        &mut self,
        lam_id: ExprId,
        arg_slot: u16,
        arg_info: TypeInfo,
    ) -> Result<TypeInfo, CodegenError> {
        if let Expr::Lambda { params, body, .. } = *self.compiler.file.expr(lam_id) {
            self.locals.push(FastMap::default());
            let ps = self.compiler.file.params(params).to_vec();
            if let Some(p0) = ps.first() {
                let pname = self.compiler.file.str(p0.name.name).to_string();
                self.locals.last_mut().unwrap().insert(
                    pname,
                    LocalVar {
                        slot: arg_slot,
                        info: arg_info, cell: false
                    },
                );
            } else {
                self.locals.last_mut().unwrap().insert(
                    "it".to_string(),
                    LocalVar {
                        slot: arg_slot,
                        info: arg_info, cell: false
                    },
                );
            }
            let rt = self.emit_block(body, true)?;
            self.locals.pop();
            return Ok(rt);
        }
        Ok(TypeInfo::void())
    }

    fn emit_sorted_collection(
        &mut self,
        receiver: &TypeInfo,
        selector: ExprId,
        descending: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let helper = format!("{}$CollectionSort", self.compiler.main_internal);
        let descriptor = "(Ljava/util/Collection;Ljava/util/function/Function;)Ljava/util/List;";
        if self
            .compiler
            .emitted_classes
            .insert(helper.clone(), ())
            .is_none()
        {
            // Static interface methods are valid in Java 8 classfiles. The
            // straight-line adapter needs no additional stack map frames.
            let mut cf = ClassFileBuilder::new(&helper, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);
            cf.set_major_version(52);
            let list = cf.cp.add_class("java/util/ArrayList");
            let copy =
                cf.cp
                    .add_methodref("java/util/ArrayList", "<init>", "(Ljava/util/Collection;)V");
            let natural = cf.cp.add_interface_methodref(
                "java/util/Comparator",
                "naturalOrder",
                "()Ljava/util/Comparator;",
            );
            let nulls = cf.cp.add_interface_methodref(
                "java/util/Comparator",
                "nullsFirst",
                "(Ljava/util/Comparator;)Ljava/util/Comparator;",
            );
            let comparing = cf.cp.add_interface_methodref(
                "java/util/Comparator",
                "comparing",
                "(Ljava/util/function/Function;Ljava/util/Comparator;)Ljava/util/Comparator;",
            );
            let reversed = cf.cp.add_interface_methodref(
                "java/util/Comparator",
                "reversed",
                "()Ljava/util/Comparator;",
            );
            let sort =
                cf.cp
                    .add_methodref("java/util/ArrayList", "sort", "(Ljava/util/Comparator;)V");
            for (name, descending) in [("sortedBy", false), ("sortedByDescending", true)] {
                let mut body = CodeBuilder::new();
                body.emit_op_u16(op::NEW, list);
                body.emit_u8(op::DUP);
                body.emit_load(JvmType::Ref, 0);
                body.emit_op_u16(op::INVOKESPECIAL, copy);
                body.emit_u8(op::DUP);
                body.emit_load(JvmType::Ref, 1);
                body.emit_op_u16(op::INVOKESTATIC, natural);
                body.emit_op_u16(op::INVOKESTATIC, nulls);
                body.emit_op_u16(op::INVOKESTATIC, comparing);
                if descending {
                    body.emit_invoke_interface(reversed, 1);
                }
                body.emit_op_u16(op::INVOKEVIRTUAL, sort);
                body.emit_u8(op::ARETURN);
                cf.add_method(
                    ACC_PUBLIC | ACC_STATIC,
                    name,
                    descriptor,
                    Some(body.finish(4, 2)),
                );
            }
            self.compiler.entries.push(JarEntry {
                name: format!("{helper}.class"),
                data: cf.to_bytes(),
            });
        }
        self.coerce_to(receiver, &TypeInfo::reference("java/util/Collection"));
        let selector_type = self.emit_expr(selector)?;
        self.coerce_to(
            &selector_type,
            &TypeInfo::reference("java/util/function/Function"),
        );
        let name = if descending {
            "sortedByDescending"
        } else {
            "sortedBy"
        };
        let method = self.cf.cp.add_methodref(&helper, name, descriptor);
        self.cb.emit_op_u16(op::INVOKESTATIC, method);
        Ok(TypeInfo::reference("java/util/List"))
    }

    fn emit_collection_lambda_op(
        &mut self,
        _recv_info: TypeInfo,
        kind: &str,
        lam_id: ExprId,
    ) -> Result<TypeInfo, CodegenError> {
        let src_slot = self.alloc_temp(TypeInfo::reference("java/util/List"));
        self.cb.emit_store(JvmType::Ref, src_slot);

        let out_slot = if kind != "forEach" {
            let cls = self.cf.cp.add_class("java/util/ArrayList");
            let init = self.cf.cp.add_methodref("java/util/ArrayList", "<init>", "()V");
            self.cb.emit_op_u16(op::NEW, cls);
            self.cb.emit_u8(op::DUP);
            self.cb.emit_op_u16(op::INVOKESPECIAL, init);
            let s = self.alloc_temp(TypeInfo::reference("java/util/List"));
            self.cb.emit_store(JvmType::Ref, s);
            Some(s)
        } else {
            None
        };

        let size_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
        self.cb.emit_load(JvmType::Ref, src_slot);
        let m_sz = self
            .cf
            .cp
            .add_interface_methodref("java/util/List", "size", "()I");
        self.cb.emit_invoke_interface(m_sz, 1);
        self.cb.emit_store(JvmType::Int, size_slot);

        let idx_slot = self.alloc_temp(TypeInfo::primitive(JvmType::Int, "I"));
        self.cb.emit_u8(op::ICONST_0);
        self.cb.emit_store(JvmType::Int, idx_slot);

        let elem_slot = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
        let top = self.cb.pc();
        self.cb.emit_load(JvmType::Int, idx_slot);
        self.cb.emit_load(JvmType::Int, size_slot);
        let exit = self.cb.emit_branch(op::IF_ICMPGE);

        self.cb.emit_load(JvmType::Ref, src_slot);
        self.cb.emit_load(JvmType::Int, idx_slot);
        let m_get = self.cf.cp.add_interface_methodref(
            "java/util/List",
            "get",
            "(I)Ljava/lang/Object;",
        );
        self.cb.emit_invoke_interface(m_get, 2);
        self.cb.emit_store(JvmType::Ref, elem_slot);

        let res_ti = self.emit_inline_lambda_with_arg(
            lam_id,
            elem_slot,
            TypeInfo::reference("java/lang/Object"),
        )?;

        match kind {
            "map" => {
                let boxed = self.emit_box(&res_ti);
                let _ = boxed;
                let tmp = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                self.cb.emit_store(JvmType::Ref, tmp);
                self.cb.emit_load(JvmType::Ref, out_slot.unwrap());
                self.cb.emit_load(JvmType::Ref, tmp);
                let m_add = self.cf.cp.add_interface_methodref(
                    "java/util/List",
                    "add",
                    "(Ljava/lang/Object;)Z",
                );
                self.cb.emit_invoke_interface(m_add, 2);
                self.cb.emit_u8(op::POP);
            }
            "filter" => {
                self.coerce_to(&res_ti, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                let skip = self.cb.emit_branch(op::IFEQ);
                self.cb.emit_load(JvmType::Ref, out_slot.unwrap());
                self.cb.emit_load(JvmType::Ref, elem_slot);
                let m_add = self.cf.cp.add_interface_methodref(
                    "java/util/List",
                    "add",
                    "(Ljava/lang/Object;)Z",
                );
                self.cb.emit_invoke_interface(m_add, 2);
                self.cb.emit_u8(op::POP);
                self.cb.patch_branch(skip);
            }
            _ => self.emit_pop(&res_ti),
        }

        self.cb.emit_iinc(idx_slot as u8, 1);
        self.cb.emit_branch_to(op::GOTO, top);
        self.cb.patch_branch(exit);

        if let Some(s) = out_slot {
            self.cb.emit_load(JvmType::Ref, s);
            Ok(TypeInfo::reference("java/util/List"))
        } else {
            Ok(TypeInfo::void())
        }
    }

    fn emit_inline_lambda_with_this(
        &mut self,
        lam_id: ExprId,
        this_slot: u16,
        this_info: TypeInfo,
    ) -> Result<TypeInfo, CodegenError> {
        if let Expr::Lambda { body, .. } = *self.compiler.file.expr(lam_id) {
            self.locals.push(FastMap::default());
            self.locals.last_mut().unwrap().insert(
                "this".to_string(),
                LocalVar {
                    slot: this_slot,
                    info: this_info.clone(), cell: false
                },
            );
            let prev_this = self.this_internal.clone();
            self.this_internal = this_info.internal_class.clone();
            let rt = self.emit_block(body, true)?;
            self.this_internal = prev_this;
            self.locals.pop();
            return Ok(rt);
        }
        Ok(TypeInfo::void())
    }

    fn emit_when(
        &mut self,
        subject: Option<ExprId>,
        subject_var: Option<Ident>,
        entries_slice: WhenEntrySlice,
        need_value: bool,
        tail_position: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let entries = self.compiler.file.when_entries(entries_slice).to_vec();
        self.locals.push(FastMap::default());
        let sub_slot = if let Some(s_id) = subject {
            let st = self.emit_expr(s_id)?;
            let slot = if let Some(sv) = subject_var {
                self.alloc_local(self.compiler.file.str(sv.name), st.clone())
            } else {
                self.alloc_temp(st.clone())
            };
            self.cb.emit_store(st.jvm, slot);
            Some((slot, st))
        } else {
            None
        };

        // Predict unified target type across all non-never branches!
        let target_ti = if need_value {
            let mut acc: Option<TypeInfo> = None;
            for ent in &entries {
                let g = self.guess_expr_type(ent.body);
                if g.is_never {
                    continue;
                }
                acc = Some(match acc {
                    None => g,
                    Some(prev) => JvmCompiler::unify_types(&prev, &g),
                });
            }
            acc.unwrap_or_else(TypeInfo::void)
        } else {
            TypeInfo::void()
        };
        let use_val = need_value && target_ti.jvm != JvmType::Void && !target_ti.is_never;
        let res_slot = if use_val {
            let s = self.alloc_temp(target_ti.clone());
            self.emit_default_zero(&target_ti);
            self.cb.emit_store(target_ti.jvm, s);
            Some(s)
        } else {
            None
        };

        let mut end_patches = Vec::new();
        let mut all_never = !entries.is_empty();
        let mut has_else = false;

        for entry in entries {
            if entry.is_else {
                has_else = true;
                let bt = self.emit_expr_in_position(entry.body, use_val, tail_position)?;
                if !bt.is_never {
                    all_never = false;
                    if let Some(rs) = res_slot {
                        self.coerce_to(&bt, &target_ti);
                        self.cb.emit_store(target_ti.jvm, rs);
                    } else {
                        self.emit_pop(&bt);
                    }
                    end_patches.push(self.cb.emit_branch(op::GOTO));
                }
                continue;
            }

            let conds = self.compiler.file.when_conds(entry.conditions).to_vec();
            let mut body_patches = Vec::new();
            for cond in conds {
                match cond {
                    WhenCondition::Expr(ce) => {
                        if let Some((slot, ref st)) = sub_slot {
                            if matches!(*self.compiler.file.expr(ce), Expr::NullLit { .. }) {
                                if st.jvm == JvmType::Ref {
                                    self.cb.emit_load(st.jvm, slot);
                                    body_patches.push(self.cb.emit_branch(op::IFNULL));
                                }
                            } else {
                                self.cb.emit_load(st.jvm, slot);
                                let ct = self.emit_expr(ce)?;
                                if matches!(
                                    st.jvm,
                                    JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char
                                ) && matches!(
                                    ct.jvm,
                                    JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char
                                ) {
                                    body_patches.push(self.cb.emit_branch(op::IF_ICMPEQ));
                                } else if st.jvm == JvmType::Long && ct.jvm == JvmType::Long {
                                    self.cb.emit_u8(op::LCMP);
                                    body_patches.push(self.cb.emit_branch(op::IFEQ));
                                } else if st.jvm == JvmType::Double || ct.jvm == JvmType::Double {
                                    let rtmp = self.alloc_temp(ct.clone());
                                    self.cb.emit_store(ct.jvm, rtmp);
                                    self.coerce_to(st, &TypeInfo::primitive(JvmType::Double, "D"));
                                    self.cb.emit_load(ct.jvm, rtmp);
                                    self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Double, "D"));
                                    self.cb.emit_u8(op::DCMPL);
                                    body_patches.push(self.cb.emit_branch(op::IFEQ));
                                } else if st.jvm == JvmType::Float || ct.jvm == JvmType::Float {
                                    let rtmp = self.alloc_temp(ct.clone());
                                    self.cb.emit_store(ct.jvm, rtmp);
                                    self.coerce_to(st, &TypeInfo::primitive(JvmType::Float, "F"));
                                    self.cb.emit_load(ct.jvm, rtmp);
                                    self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Float, "F"));
                                    self.cb.emit_u8(op::FCMPL);
                                    body_patches.push(self.cb.emit_branch(op::IFEQ));
                                } else {
                                    // Safely box both sides (popping `ct` first, then boxing `st`, then reloading `ct`)
                                    let rtmp = self.alloc_temp(TypeInfo::reference("java/lang/Object"));
                                    let _ = self.emit_box(&ct);
                                    self.cb.emit_store(JvmType::Ref, rtmp);
                                    let _ = self.emit_box(st);
                                    self.cb.emit_load(JvmType::Ref, rtmp);
                                    let m = self.cf.cp.add_methodref(
                                        "java/util/Objects",
                                        "equals",
                                        "(Ljava/lang/Object;Ljava/lang/Object;)Z",
                                    );
                                    self.cb.emit_op_u16(op::INVOKESTATIC, m);
                                    body_patches.push(self.cb.emit_branch(op::IFNE));
                                }
                            }
                        } else {
                            let ct = self.emit_expr(ce)?;
                            self.coerce_to(&ct, &TypeInfo::primitive(JvmType::Boolean, "Z"));
                            body_patches.push(self.cb.emit_branch(op::IFNE));
                        }
                    }
                    WhenCondition::Is { negated, type_ref } => {
                        if let Some((slot, ref st)) = sub_slot {
                            self.cb.emit_load(st.jvm, slot);
                            let _ = self.emit_box(st);
                            let ti = self.compiler.type_ref_info(type_ref);
                            let cname = Self::boxed_internal_name(&ti);
                            let cidx = self.cf.cp.add_class(&cname);
                            self.cb.emit_op_u16(op::INSTANCEOF, cidx);
                            body_patches.push(
                                self.cb
                                    .emit_branch(if negated { op::IFEQ } else { op::IFNE }),
                            );
                        }
                    }
                    WhenCondition::In { negated, range } => {
                        if let Some((slot, ref subject)) = sub_slot {
                            let rt = self.emit_expr(range)?;
                            if rt.is_never {
                                continue;
                            }
                            let range_slot = self.alloc_temp(rt.clone());
                            self.cb.emit_store(rt.jvm, range_slot);
                            self.emit_container_membership(&rt, range_slot, subject, slot);
                            body_patches.push(self.cb.emit_branch(if negated { op::IFEQ } else { op::IFNE }));
                        }
                    }
                }
            }

            let next_entry = self.cb.emit_branch(op::GOTO);
            for bp in body_patches {
                self.cb.patch_branch(bp);
            }
            let bt = self.emit_expr_in_position(entry.body, use_val, tail_position)?;
            if !bt.is_never {
                all_never = false;
                if let Some(rs) = res_slot {
                    self.coerce_to(&bt, &target_ti);
                    self.cb.emit_store(target_ti.jvm, rs);
                } else {
                    self.emit_pop(&bt);
                }
                end_patches.push(self.cb.emit_branch(op::GOTO));
            }
            self.cb.patch_branch(next_entry);
        }

        for ep in end_patches {
            self.cb.patch_branch(ep);
        }
        self.locals.pop();
        if all_never && has_else {
            Ok(TypeInfo::never())
        } else if let Some(rs) = res_slot {
            self.cb.emit_load(target_ti.jvm, rs);
            Ok(target_ti)
        } else {
            Ok(TypeInfo::void())
        }
    }

    fn boxed_internal_name(ti: &TypeInfo) -> String {
        if let Some(ref c) = ti.internal_class {
            return c.clone();
        }
        match ti.jvm {
            JvmType::Int => "java/lang/Integer".to_string(),
            JvmType::Long => "java/lang/Long".to_string(),
            JvmType::Double => "java/lang/Double".to_string(),
            JvmType::Float => "java/lang/Float".to_string(),
            JvmType::Boolean => "java/lang/Boolean".to_string(),
            JvmType::Char => "java/lang/Character".to_string(),
            JvmType::Byte => "java/lang/Byte".to_string(),
            JvmType::Short => "java/lang/Short".to_string(),
            _ => "java/lang/Object".to_string(),
        }
    }

    fn expr_always_terminates(file: &KtFile<'_>, eid: ExprId) -> bool {
        match *file.expr(eid) {
            Expr::Return { .. } | Expr::Throw { .. } | Expr::Break { .. } | Expr::Continue { .. } => true,
            Expr::Call { callee, .. } => {
                matches!(*file.expr(callee), Expr::Ident(id) if matches!(file.str(id.name), "error" | "TODO" | "fail"))
            }
            _ => false,
        }
    }

    fn emit_expr_lambda_object(
        &mut self,
        params: ParamSlice,
        expr_body: ExprId,
    ) -> Result<TypeInfo, CodegenError> {
        // Wrap expression body as synthetic block-like lambda
        let lam_id = self.compiler.lambda_counter;
        self.compiler.lambda_counter += 1;
        let lam_name = format!("{}$lambda${lam_id}", self.compiler.main_internal);
        let ps = self.compiler.file.params(params).to_vec();
        let mut param_names = Vec::new();
        for p in &ps {
            param_names.push(self.compiler.file.str(p.name.name).to_string());
        }
        let mut captured = Vec::new();
        let mut seen = FastMap::default();
        for pn in &param_names {
            seen.insert(pn.clone(), ());
        }
        self.walk_expr_idents(expr_body, &mut seen, &mut captured);

        let mut cf = ClassFileBuilder::new(&lam_name, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);
        cf.add_interface("java/util/function/Function");
        let mut ctor_desc = String::from("(");
        for (i, (_, lv)) in captured.iter().enumerate() {
            cf.add_field(ACC_PRIVATE | ACC_FINAL, &format!("cap${i}"), lv.storage_desc());
            ctor_desc.push_str(lv.storage_desc());
        }
        ctor_desc.push_str(")V");
        let mut init_cb = CodeBuilder::new();
        init_cb.emit_load(JvmType::Ref, 0);
        let oi = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        init_cb.emit_op_u16(op::INVOKESPECIAL, oi);
        let mut cslot = 1u16;
        for (i, (_, lv)) in captured.iter().enumerate() {
            init_cb.emit_load(JvmType::Ref, 0);
            init_cb.emit_load(lv.storage_jvm(), cslot);
            let fr = cf.cp.add_fieldref(&lam_name, &format!("cap${i}"), lv.storage_desc());
            init_cb.emit_op_u16(op::PUTFIELD, fr);
            cslot += lv.storage_jvm().slots().max(1);
        }
        init_cb.emit_u8(op::RETURN);
        cf.add_method(ACC_PUBLIC, "<init>", &ctor_desc, Some(init_cb.finish(16, cslot.max(2))));

        let mut apply_cb = CodeBuilder::new();
        let mut lam_locals = vec![FastMap::default()];
        lam_locals[0].insert("this".to_string(), LocalVar { slot: 0, info: TypeInfo::reference(&lam_name), cell: false });
        let mut next_slot = 2u16;
        if ps.len() <= 1 {
            let p0_name = ps.first().map(|p| self.compiler.file.str(p.name.name).to_string()).unwrap_or_else(|| "it".to_string());
            lam_locals[0].insert(p0_name, LocalVar { slot: 1, info: TypeInfo::reference("java/lang/Object"), cell: false });
        } else {
            let arr_c = cf.cp.add_class("[Ljava/lang/Object;");
            apply_cb.emit_load(JvmType::Ref, 1);
            apply_cb.emit_op_u16(op::CHECKCAST, arr_c);
            let aslot = next_slot;
            next_slot += 1;
            apply_cb.emit_store(JvmType::Ref, aslot);
            for (pi, p) in ps.iter().enumerate() {
                apply_cb.emit_load(JvmType::Ref, aslot);
                apply_cb.emit_push_int(&mut cf.cp, pi as i64);
                apply_cb.emit_u8(op::AALOAD);
                let psl = next_slot;
                next_slot += 1;
                apply_cb.emit_store(JvmType::Ref, psl);
                lam_locals[0].insert(
                    self.compiler.file.str(p.name.name).to_string(),
                    LocalVar { slot: psl, info: TypeInfo::reference("java/lang/Object"), cell: false },
                );
            }
        }
        for (i, (cname, lv)) in captured.iter().enumerate() {
            apply_cb.emit_load(JvmType::Ref, 0);
            let fr = cf.cp.add_fieldref(&lam_name, &format!("cap${i}"), lv.storage_desc());
            apply_cb.emit_op_u16(op::GETFIELD, fr);
            apply_cb.emit_store(lv.storage_jvm(), next_slot);
            lam_locals[0].insert(cname.clone(), LocalVar { slot: next_slot, info: lv.info.clone(), cell: lv.cell });
            next_slot += lv.storage_jvm().slots().max(1);
        }
        let mut max_locals = next_slot.max(4);
        let mut loop_stack = Vec::new();
        let mut fin_stack = Vec::new();
        let obj_ret = TypeInfo::reference("java/lang/Object");
        let mut lmg = MethodGen {
            compiler: self.compiler,
            cf: &mut cf,
            cb: &mut apply_cb,
            locals: &mut lam_locals,
            next_slot: &mut next_slot,
            max_locals: &mut max_locals,
            loop_stack: &mut loop_stack,
            finally_stack: &mut fin_stack,
            local_fns: FastMap::default(),
            this_internal: None,
            ret_info: &obj_ret,
            tail_call: None,
        };
        let rt = lmg.emit_expr(expr_body)?;
        if !rt.is_never {
            let _ = lmg.emit_box(&rt);
            lmg.cb.emit_u8(op::ARETURN);
        }
        if apply_cb.code.is_empty() || !apply_cb.last_was_terminator || apply_cb.max_branch_target >= apply_cb.pc() {
            apply_cb.emit_u8(op::ACONST_NULL);
            apply_cb.emit_u8(op::ARETURN);
        }
        cf.add_method(ACC_PUBLIC, "apply", "(Ljava/lang/Object;)Ljava/lang/Object;", Some(apply_cb.finish(64, max_locals.max(4))));
        self.compiler.entries.push(JarEntry { name: format!("{lam_name}.class"), data: cf.to_bytes() });

        let cidx = self.cf.cp.add_class(&lam_name);
        let init = self.cf.cp.add_methodref(&lam_name, "<init>", &ctor_desc);
        self.cb.emit_op_u16(op::NEW, cidx);
        self.cb.emit_u8(op::DUP);
        for (_, lv) in &captured {
            self.cb.emit_load(lv.storage_jvm(), lv.slot);
        }
        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        Ok(TypeInfo::reference("java/util/function/Function"))
    }

    fn emit_inline_lambda_zero_arg(&mut self, lam_id: ExprId) -> Result<TypeInfo, CodegenError> {
        if let Expr::Lambda { body, .. } = *self.compiler.file.expr(lam_id) {
            self.locals.push(FastMap::default());
            let rt = self.emit_block(body, true)?;
            self.locals.pop();
            return Ok(rt);
        }
        Ok(TypeInfo::void())
    }

    fn collect_captured_locals(&self, bid: BlockId, param_names: &[String], out: &mut Vec<(String, LocalVar)>) {
        let mut seen: FastMap<String, ()> = FastMap::default();
        for p in param_names {
            seen.insert(p.clone(), ());
        }
        self.walk_block_idents(bid, &mut seen, out);
    }

    fn walk_block_idents(
        &self,
        bid: BlockId,
        seen: &mut FastMap<String, ()>,
        out: &mut Vec<(String, LocalVar)>,
    ) {
        for &stmt in self.compiler.file.stmts(self.compiler.file.block(bid).statements) {
            match stmt {
                Statement::Declaration(did) => {
                    if let Declaration::Property(p) = *self.compiler.file.decl(did) {
                        if let Some(init) = p.initializer {
                            self.walk_expr_idents(init, seen, out);
                        }
                        seen.insert(self.compiler.file.str(p.name.name).to_string(), ());
                    }
                }
                Statement::Expr(e) => self.walk_expr_idents(e, seen, out),
                Statement::Assignment { target, value, .. } => {
                    self.walk_expr_idents(target, seen, out);
                    self.walk_expr_idents(value, seen, out);
                }
                Statement::For {
                    variable,
                    iterable,
                    body,
                    ..
                } => {
                    self.walk_expr_idents(iterable, seen, out);
                    seen.insert(self.compiler.file.str(variable.name).to_string(), ());
                    self.walk_expr_idents(body, seen, out);
                }
                Statement::While { condition, body, .. }
                | Statement::DoWhile { body, condition, .. } => {
                    self.walk_expr_idents(condition, seen, out);
                    self.walk_expr_idents(body, seen, out);
                }
            }
        }
    }

    fn walk_expr_idents(
        &self,
        eid: ExprId,
        seen: &mut FastMap<String, ()>,
        out: &mut Vec<(String, LocalVar)>,
    ) {
        match *self.compiler.file.expr(eid) {
            Expr::Ident(id) => {
                let name = self.compiler.file.str(id.name);
                if !seen.contains_key(name) {
                    if let Some(lv) = self.find_local(name) {
                        seen.insert(name.to_string(), ());
                        out.push((name.to_string(), lv));
                    }
                }
            }
            Expr::StringTemplate { parts, .. } => {
                for &part in self.compiler.file.template_parts(parts) {
                    if let StringTemplatePart::Expr(inner) = part {
                        self.walk_expr_idents(inner, seen, out);
                    }
                }
            }
            Expr::Binary { left, right, .. } => {
                self.walk_expr_idents(left, seen, out);
                self.walk_expr_idents(right, seen, out);
            }
            Expr::Unary { operand, .. } | Expr::Parenthesized { inner: operand, .. } => {
                self.walk_expr_idents(operand, seen, out);
            }
            Expr::Call {
                callee,
                args,
                trailing_lambda,
                ..
            } => {
                self.walk_expr_idents(callee, seen, out);
                for a in self.compiler.file.args(args) {
                    self.walk_expr_idents(a.value, seen, out);
                }
                if let Some(lam) = trailing_lambda {
                    self.walk_expr_idents(lam, seen, out);
                }
            }
            Expr::MemberAccess { receiver, .. } => self.walk_expr_idents(receiver, seen, out),
            Expr::IndexAccess { receiver, indices, .. } => {
                self.walk_expr_idents(receiver, seen, out);
                for &i in self.compiler.file.expr_ids(indices) {
                    self.walk_expr_idents(i, seen, out);
                }
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.walk_expr_idents(condition, seen, out);
                self.walk_expr_idents(then_branch, seen, out);
                if let Some(eb) = else_branch {
                    self.walk_expr_idents(eb, seen, out);
                }
            }
            Expr::When { subject, entries, .. } => {
                if let Some(s) = subject {
                    self.walk_expr_idents(s, seen, out);
                }
                for ent in self.compiler.file.when_entries(entries) {
                    for &c in self.compiler.file.when_conds(ent.conditions) {
                        match c {
                            WhenCondition::Expr(e) | WhenCondition::In { range: e, .. } => {
                                self.walk_expr_idents(e, seen, out)
                            }
                            _ => {}
                        }
                    }
                    self.walk_expr_idents(ent.body, seen, out);
                }
            }
            Expr::Lambda { params, body, .. } => {
                for p in self.compiler.file.params(params) {
                    seen.insert(self.compiler.file.str(p.name.name).to_string(), ());
                }
                if params.is_empty() {
                    seen.insert("it".to_string(), ());
                }
                self.walk_block_idents(body, seen, out);
            }
            Expr::Block(bid) => self.walk_block_idents(bid, seen, out),
            Expr::Return { value: Some(v), .. }
            | Expr::Throw { value: v, .. }
            | Expr::IsCheck { expr: v, .. }
            | Expr::AsCast { expr: v, .. } => self.walk_expr_idents(v, seen, out),
            _ => {}
        }
    }

    fn emit_lambda_object(&mut self, params: ParamSlice, body: BlockId) -> Result<TypeInfo, CodegenError> {
        self.emit_lambda_object_sam(params, body, None)
    }

    fn emit_lambda_object_sam(
        &mut self,
        params: ParamSlice,
        body: BlockId,
        sam_iface: Option<(String, MethodSig)>,
    ) -> Result<TypeInfo, CodegenError> {
        let lam_id = self.compiler.lambda_counter;
        self.compiler.lambda_counter += 1;
        let lam_name = format!("{}$lambda${lam_id}", self.compiler.main_internal);

        let ps = self.compiler.file.params(params).to_vec();
        let mut param_names = Vec::new();
        if ps.is_empty() {
            param_names.push("it".to_string());
        } else {
            for p in &ps {
                param_names.push(self.compiler.file.str(p.name.name).to_string());
            }
        }
        let mut captured = Vec::new();
        self.collect_captured_locals(body, &param_names, &mut captured);
        // Capture enclosing `this` if inside a class/extension method and not already captured!
        if let Some(ref this_int) = self.this_internal {
            if !captured.iter().any(|(n, _)| n == "this") {
                if let Some(tlv) = self.find_local("this") {
                    captured.push(("this".to_string(), tlv));
                } else {
                    captured.push((
                        "this".to_string(),
                        LocalVar {
                            slot: 0,
                            info: TypeInfo::reference(this_int), cell: false
                        },
                    ));
                }
            }
        }

        let mut cf = ClassFileBuilder::new(&lam_name, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);
        cf.add_interface("java/util/function/Function");
        if let Some((ref iface_int, _)) = sam_iface {
            cf.add_interface(iface_int);
        }

        let mut ctor_desc = String::from("(");
        for (i, (_, lv)) in captured.iter().enumerate() {
            let fname = format!("cap${i}");
            cf.add_field(ACC_PRIVATE | ACC_FINAL, &fname, lv.storage_desc());
            ctor_desc.push_str(lv.storage_desc());
        }
        ctor_desc.push_str(")V");

        // `<init>(caps...)V`
        let mut init_cb = CodeBuilder::new();
        init_cb.emit_load(JvmType::Ref, 0);
        let obj_init = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        init_cb.emit_op_u16(op::INVOKESPECIAL, obj_init);
        let mut cslot = 1u16;
        for (i, (_, lv)) in captured.iter().enumerate() {
            let fname = format!("cap${i}");
            init_cb.emit_load(JvmType::Ref, 0);
            init_cb.emit_load(lv.storage_jvm(), cslot);
            let fr = cf.cp.add_fieldref(&lam_name, &fname, lv.storage_desc());
            init_cb.emit_op_u16(op::PUTFIELD, fr);
            cslot += lv.storage_jvm().slots();
        }
        init_cb.emit_u8(op::RETURN);
        cf.add_method(ACC_PUBLIC, "<init>", &ctor_desc, Some(init_cb.finish(16, cslot.max(2))));

        // `apply(Object) -> Object`
        let mut apply_cb = CodeBuilder::new();
        let mut lam_locals = vec![FastMap::default()];
        let mut next_slot = 2u16;
        if let Some(p0) = ps.first() {
            let p0_ti = p0
                .type_ref
                .map(|t| self.compiler.type_ref_info(t))
                .unwrap_or_else(|| TypeInfo::reference("java/lang/Object"));
            if p0_ti.is_primitive() {
                // Unbox slot 1 into typed local!
                let psl = next_slot;
                next_slot += p0_ti.jvm.slots().max(1);
                let mut tmp_l = vec![FastMap::default()];
                let mut tmp_ns = next_slot;
                let mut tmp_ml = next_slot.max(4);
                let mut tmp_lp = Vec::new();
                let mut tmp_fn = Vec::new();
                let obj_ret = TypeInfo::reference("java/lang/Object");
                {
                    let mut tmp_mg = MethodGen {
                        compiler: self.compiler,
                        cf: &mut cf,
                        cb: &mut apply_cb,
                        locals: &mut tmp_l,
                        next_slot: &mut tmp_ns,
                        max_locals: &mut tmp_ml,
                        loop_stack: &mut tmp_lp,
                        finally_stack: &mut tmp_fn,
                        local_fns: FastMap::default(),
                        this_internal: None,
                        ret_info: &obj_ret,
                        tail_call: None,
                    };
                    tmp_mg.cb.emit_load(JvmType::Ref, 1);
                    tmp_mg.coerce_to(&TypeInfo::reference("java/lang/Object"), &p0_ti);
                    tmp_mg.cb.emit_store(p0_ti.jvm, psl);
                }
                lam_locals[0].insert(
                    self.compiler.file.str(p0.name.name).to_string(),
                    LocalVar { slot: psl, info: p0_ti, cell: false },
                );
            } else {
                lam_locals[0].insert(
                    self.compiler.file.str(p0.name.name).to_string(),
                    LocalVar { slot: 1, info: p0_ti, cell: false },
                );
            }
        } else {
            lam_locals[0].insert(
                "it".to_string(),
                LocalVar {
                    slot: 1,
                    info: TypeInfo::reference("java/lang/Object"), cell: false
                },
            );
        }
        if ps.len() > 1 {
            let arr_c = cf.cp.add_class("[Ljava/lang/Object;");
            apply_cb.emit_load(JvmType::Ref, 1);
            apply_cb.emit_op_u16(op::CHECKCAST, arr_c);
            let aslot = next_slot;
            next_slot += 1;
            apply_cb.emit_store(JvmType::Ref, aslot);
            for (pi, p) in ps.iter().enumerate() {
                apply_cb.emit_load(JvmType::Ref, aslot);
                apply_cb.emit_push_int(&mut cf.cp, pi as i64);
                apply_cb.emit_u8(op::AALOAD);
                let psl = next_slot;
                next_slot += 1;
                apply_cb.emit_store(JvmType::Ref, psl);
                lam_locals[0].insert(
                    self.compiler.file.str(p.name.name).to_string(),
                    LocalVar {
                        slot: psl,
                        info: TypeInfo::reference("java/lang/Object"), cell: false
                    },
                );
            }
        }
        for (i, (cname, lv)) in captured.iter().enumerate() {
            let fname = format!("cap${i}");
            apply_cb.emit_load(JvmType::Ref, 0);
            let fr = cf.cp.add_fieldref(&lam_name, &fname, lv.storage_desc());
            apply_cb.emit_op_u16(op::GETFIELD, fr);
            apply_cb.emit_store(lv.storage_jvm(), next_slot);
            lam_locals[0].insert(
                cname.clone(),
                LocalVar {
                    slot: next_slot,
                    info: lv.info.clone(), cell: lv.cell
                },
            );
            next_slot += lv.storage_jvm().slots().max(1);
        }
        let mut max_locals = next_slot.max(4);
        let mut loop_stack = Vec::new();
        let mut fin_stack = Vec::new();
        let obj_ret = TypeInfo::reference("java/lang/Object");
        let mut lmg = MethodGen {
            compiler: self.compiler,
            cf: &mut cf,
            cb: &mut apply_cb,
            locals: &mut lam_locals,
            next_slot: &mut next_slot,
            max_locals: &mut max_locals,
            loop_stack: &mut loop_stack,
            finally_stack: &mut fin_stack,
            local_fns: FastMap::default(),
            this_internal: self.this_internal.clone(),
            ret_info: &obj_ret,
            tail_call: None,
        };
        let rt = lmg.emit_block(body, true)?;
        if !rt.is_never {
            let _ = lmg.emit_box(&rt);
            lmg.cb.emit_u8(op::ARETURN);
        }
        if apply_cb.code.is_empty() || !apply_cb.last_was_terminator || apply_cb.max_branch_target >= apply_cb.pc() {
            apply_cb.emit_u8(op::ACONST_NULL);
            apply_cb.emit_u8(op::ARETURN);
        }
        cf.add_method(
            ACC_PUBLIC,
            "apply",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            Some(apply_cb.finish(64, max_locals.max(4))),
        );

        // If implementing a SAM `fun interface`, emit the SAM method delegating to `apply`!
        let ret_type = if let Some((iface_int, sam_sig)) = sam_iface {
            let mut scb = CodeBuilder::new();
            let mut slocals = vec![FastMap::default()];
            let mut snext = 1u16;
            for p in &sam_sig.params {
                snext += p.jvm.slots().max(1);
            }
            let mut smax = snext.max(4);
            let mut slp = Vec::new();
            let mut sfn = Vec::new();
            {
                let mut smg = MethodGen {
                    compiler: self.compiler,
                    cf: &mut cf,
                    cb: &mut scb,
                    locals: &mut slocals,
                    next_slot: &mut snext,
                    max_locals: &mut smax,
                    loop_stack: &mut slp,
                    finally_stack: &mut sfn,
                    local_fns: FastMap::default(),
                    this_internal: Some(lam_name.clone()),
                    ret_info: &sam_sig.ret,
                    tail_call: None,
                };
                smg.cb.emit_load(JvmType::Ref, 0);
                if sam_sig.params.is_empty() {
                    smg.cb.emit_u8(op::ACONST_NULL);
                } else if sam_sig.params.len() == 1 {
                    smg.cb.emit_load(sam_sig.params[0].jvm, 1);
                    let _ = smg.emit_box(&sam_sig.params[0]);
                } else {
                    smg.cb.emit_push_int(&mut smg.cf.cp, sam_sig.params.len() as i64);
                    let obj_c = smg.cf.cp.add_class("java/lang/Object");
                    smg.cb.emit_op_u16(op::ANEWARRAY, obj_c);
                    let mut pslot = 1u16;
                    for (pi, p) in sam_sig.params.iter().enumerate() {
                        smg.cb.emit_u8(op::DUP);
                        smg.cb.emit_push_int(&mut smg.cf.cp, pi as i64);
                        smg.cb.emit_load(p.jvm, pslot);
                        let _ = smg.emit_box(p);
                        smg.cb.emit_u8(op::AASTORE);
                        pslot += p.jvm.slots().max(1);
                    }
                }
                let apm = smg.cf.cp.add_methodref(&lam_name, "apply", "(Ljava/lang/Object;)Ljava/lang/Object;");
                smg.cb.emit_op_u16(op::INVOKEVIRTUAL, apm);
                if sam_sig.ret.jvm == JvmType::Void {
                    smg.cb.emit_u8(op::POP);
                    smg.cb.emit_u8(op::RETURN);
                } else {
                    smg.coerce_to(&TypeInfo::reference("java/lang/Object"), &sam_sig.ret);
                    smg.cb.emit_return(sam_sig.ret.jvm);
                }
            }
            cf.add_method(ACC_PUBLIC, &sam_sig.name, &sam_sig.desc, Some(scb.finish(32, smax.max(4))));
            TypeInfo::reference(&iface_int)
        } else {
            TypeInfo::reference("java/util/function/Function")
        };

        self.compiler.entries.push(JarEntry {
            name: format!("{lam_name}.class"),
            data: cf.to_bytes(),
        });

        let cidx = self.cf.cp.add_class(&lam_name);
        let init = self.cf.cp.add_methodref(&lam_name, "<init>", &ctor_desc);
        self.cb.emit_op_u16(op::NEW, cidx);
        self.cb.emit_u8(op::DUP);
        for (_, lv) in &captured {
            self.cb.emit_load(lv.storage_jvm(), lv.slot);
        }
        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        Ok(ret_type)
    }
}
