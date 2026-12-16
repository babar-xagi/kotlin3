use super::*;

const KCLASS: &str = "kotlin/reflect/KClass";
const KTYPE: &str = "kotlin/reflect/KType";
const PROJECTION: &str = "kotlin/reflect/KTypeProjection";
const REFLECTION: &str = "kotlin/jvm/internal/Reflection";

pub(super) struct CallableReference {
    pub owner: String,
    pub name: String,
    pub signature: String,
    pub arity: usize,
    pub property: bool,
    pub top_level: bool,
}

impl CallableReference {
    pub(super) fn superclass(&self) -> &'static str {
        if self.property && self.arity == 0 {
            "kotlin/jvm/internal/PropertyReference0Impl"
        } else if self.property {
            "kotlin/jvm/internal/PropertyReference1Impl"
        } else {
            "kotlin/jvm/internal/FunctionReferenceImpl"
        }
    }

    pub(super) fn initialize(
        &self,
        cf: &mut ClassFileBuilder,
        code: &mut CodeBuilder,
        bound: Option<&TypeInfo>,
    ) {
        let mut descriptor = String::from("(");
        code.emit_load(JvmType::Ref, 0);
        if !self.property {
            code.emit_push_int(&mut cf.cp, self.arity as i64);
            descriptor.push('I');
        }
        if let Some(bound) = bound {
            code.emit_load(bound.jvm, 1);
            if bound.is_primitive() {
                let wrapper = MethodGen::boxed_internal_name(bound);
                let box_value = cf.cp.add_methodref(
                    &wrapper,
                    "valueOf",
                    &format!("({})L{wrapper};", bound.desc),
                );
                code.emit_op_u16(op::INVOKESTATIC, box_value);
            }
            descriptor.push_str("Ljava/lang/Object;");
        }
        let owner = cf.cp.add_class(&self.owner);
        code.emit_ldc(owner);
        code.emit_push_string(&mut cf.cp, &self.name);
        code.emit_push_string(&mut cf.cp, &self.signature);
        code.emit_u8(if self.top_level {
            op::ICONST_1
        } else {
            op::ICONST_0
        });
        descriptor.push_str("Ljava/lang/Class;Ljava/lang/String;Ljava/lang/String;I)V");
        let init = cf
            .cp
            .add_methodref(self.superclass(), "<init>", &descriptor);
        code.emit_op_u16(op::INVOKESPECIAL, init);
    }

    pub(super) fn emit_invocation_bridges(&self, cf: &mut ClassFileBuilder, class: &str) {
        let apply = cf
            .cp
            .add_methodref(class, "apply", "(Ljava/lang/Object;)Ljava/lang/Object;");
        let mut call = CodeBuilder::new();
        call.emit_load(JvmType::Ref, 1);
        call.emit_u8(op::ARRAYLENGTH);
        call.emit_push_int(&mut cf.cp, self.arity as i64);
        let valid = call.emit_branch(op::IF_ICMPEQ);
        let error = cf.cp.add_class("java/lang/IllegalArgumentException");
        let init = cf.cp.add_methodref(
            "java/lang/IllegalArgumentException",
            "<init>",
            "(Ljava/lang/String;)V",
        );
        call.emit_op_u16(op::NEW, error);
        call.emit_u8(op::DUP);
        call.emit_push_string(
            &mut cf.cp,
            &format!("Callable expects {} argument(s)", self.arity),
        );
        call.emit_op_u16(op::INVOKESPECIAL, init);
        call.emit_u8(op::ATHROW);
        call.patch_branch(valid);
        call.emit_load(JvmType::Ref, 0);
        match self.arity {
            0 => call.emit_u8(op::ACONST_NULL),
            1 => {
                call.emit_load(JvmType::Ref, 1);
                call.emit_u8(op::ICONST_0);
                call.emit_u8(op::AALOAD);
            }
            _ => call.emit_load(JvmType::Ref, 1),
        }
        call.emit_op_u16(op::INVOKEVIRTUAL, apply);
        call.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC | ACC_VARARGS,
            "call",
            "([Ljava/lang/Object;)Ljava/lang/Object;",
            Some(call.finish(3, 2)),
        );

        if self.property {
            let mut get = CodeBuilder::new();
            get.emit_load(JvmType::Ref, 0);
            let desc = if self.arity == 0 {
                get.emit_u8(op::ACONST_NULL);
                "()Ljava/lang/Object;"
            } else {
                get.emit_load(JvmType::Ref, 1);
                "(Ljava/lang/Object;)Ljava/lang/Object;"
            };
            get.emit_op_u16(op::INVOKEVIRTUAL, apply);
            get.emit_u8(op::ARETURN);
            cf.add_method(
                ACC_PUBLIC,
                "get",
                desc,
                Some(get.finish(2, self.arity as u16 + 1)),
            );
        }
    }
}

pub(super) fn accepts_callable(receiver: &TypeInfo) -> bool {
    matches!(
        receiver.internal_class.as_deref(),
        Some(
            "java/util/function/Function"
                | "kotlin/reflect/KCallable"
                | "kotlin/reflect/KFunction"
                | "kotlin/reflect/KProperty"
                | "kotlin/reflect/KProperty0"
                | "kotlin/reflect/KProperty1"
                | "kotlin/reflect/KMutableProperty0"
                | "kotlin/reflect/KMutableProperty1"
        )
    )
}

pub(super) fn reflected_element(file: &KtFile<'_>, receiver: ExprId) -> Option<TypeInfo> {
    if let Expr::MemberAccess { member, .. } = *file.expr(receiver) {
        let class = match file.str(member.name) {
            "members" => "kotlin/reflect/KCallable",
            "constructors" | "memberFunctions" | "declaredMemberFunctions" => {
                "kotlin/reflect/KFunction"
            }
            "memberProperties" | "declaredMemberProperties" => "kotlin/reflect/KProperty1",
            "typeParameters" => "kotlin/reflect/KTypeParameter",
            "arguments" => PROJECTION,
            _ => return None,
        };
        Some(TypeInfo::reference(class))
    } else {
        None
    }
}

pub(super) struct ReflectionProperty {
    owner: &'static str,
    getter: &'static str,
    result: &'static str,
    dispatch: ReflectionDispatch,
}

enum ReflectionDispatch {
    Interface,
    Virtual,
    Static(&'static str),
    JavaClass,
    Callable,
}

impl ReflectionProperty {
    pub(super) fn result_type(&self) -> TypeInfo {
        if self.result == "Z" {
            TypeInfo::primitive(JvmType::Boolean, "Z")
        } else {
            TypeInfo::reference(self.result)
        }
    }
}

pub(super) fn property(receiver: &TypeInfo, name: &str) -> Option<ReflectionProperty> {
    if accepts_callable(receiver) {
        let (getter, result) = match name {
            "name" => ("getName", "java/lang/String"),
            "parameters" => ("getParameters", "java/util/List"),
            "returnType" => ("getReturnType", KTYPE),
            "typeParameters" => ("getTypeParameters", "java/util/List"),
            "annotations" => ("getAnnotations", "java/util/List"),
            "visibility" => ("getVisibility", "kotlin/reflect/KVisibility"),
            "isFinal" => ("isFinal", "Z"),
            "isOpen" => ("isOpen", "Z"),
            "isAbstract" => ("isAbstract", "Z"),
            "isSuspend" => ("isSuspend", "Z"),
            _ => return None,
        };
        return Some(ReflectionProperty {
            owner: "kotlin/reflect/KCallable",
            getter,
            result,
            dispatch: ReflectionDispatch::Callable,
        });
    }
    let owner = receiver.internal_class.as_deref()?;
    let (owner, getter, result, dispatch) = match (owner, name) {
        (KTYPE, "classifier") => (
            KTYPE,
            "getClassifier",
            "kotlin/reflect/KClassifier",
            ReflectionDispatch::Interface,
        ),
        (KTYPE, "arguments") => (
            KTYPE,
            "getArguments",
            "java/util/List",
            ReflectionDispatch::Interface,
        ),
        (KTYPE, "isMarkedNullable") => (
            KTYPE,
            "isMarkedNullable",
            "Z",
            ReflectionDispatch::Interface,
        ),
        (PROJECTION, "type") => (PROJECTION, "getType", KTYPE, ReflectionDispatch::Virtual),
        (PROJECTION, "variance") => (
            PROJECTION,
            "getVariance",
            "kotlin/reflect/KVariance",
            ReflectionDispatch::Virtual,
        ),
        ("kotlin/reflect/KTypeParameter", "name") => (
            "kotlin/reflect/KTypeParameter",
            "getName",
            "java/lang/String",
            ReflectionDispatch::Interface,
        ),
        ("kotlin/reflect/KTypeParameter", "upperBounds") => (
            "kotlin/reflect/KTypeParameter",
            "getUpperBounds",
            "java/util/List",
            ReflectionDispatch::Interface,
        ),
        ("kotlin/reflect/KTypeParameter", "isReified") => (
            "kotlin/reflect/KTypeParameter",
            "isReified",
            "Z",
            ReflectionDispatch::Interface,
        ),
        (KCLASS, "java") => (
            "kotlin/jvm/internal/ClassBasedDeclarationContainer",
            "getJClass",
            "java/lang/Class",
            ReflectionDispatch::JavaClass,
        ),
        (KCLASS, "javaObjectType") => (
            "kotlin/jvm/JvmClassMappingKt",
            "getJavaObjectType",
            "java/lang/Class",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "javaPrimitiveType") => (
            "kotlin/jvm/JvmClassMappingKt",
            "getJavaPrimitiveType",
            "java/lang/Class",
            ReflectionDispatch::Static(KCLASS),
        ),
        ("java/lang/Class", "kotlin") => (
            REFLECTION,
            "getOrCreateKotlinClass",
            KCLASS,
            ReflectionDispatch::Static("java/lang/Class"),
        ),
        (KCLASS, "primaryConstructor") => (
            "kotlin/reflect/full/KClasses",
            "getPrimaryConstructor",
            "kotlin/reflect/KFunction",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "allSupertypes") => (
            "kotlin/reflect/full/KClasses",
            "getAllSupertypes",
            "java/util/Collection",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "superclasses") => (
            "kotlin/reflect/full/KClasses",
            "getSuperclasses",
            "java/util/List",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "memberFunctions") => (
            "kotlin/reflect/full/KClasses",
            "getMemberFunctions",
            "java/util/Collection",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "declaredMemberFunctions") => (
            "kotlin/reflect/full/KClasses",
            "getDeclaredMemberFunctions",
            "java/util/Collection",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "memberProperties") => (
            "kotlin/reflect/full/KClasses",
            "getMemberProperties",
            "java/util/Collection",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, "declaredMemberProperties") => (
            "kotlin/reflect/full/KClasses",
            "getDeclaredMemberProperties",
            "java/util/Collection",
            ReflectionDispatch::Static(KCLASS),
        ),
        (KCLASS, name) => {
            let (getter, result) = match name {
                "simpleName" => ("getSimpleName", "java/lang/String"),
                "qualifiedName" => ("getQualifiedName", "java/lang/String"),
                "members" => ("getMembers", "java/util/Collection"),
                "constructors" => ("getConstructors", "java/util/Collection"),
                "nestedClasses" => ("getNestedClasses", "java/util/Collection"),
                "objectInstance" => ("getObjectInstance", "java/lang/Object"),
                "typeParameters" => ("getTypeParameters", "java/util/List"),
                "supertypes" => ("getSupertypes", "java/util/List"),
                "sealedSubclasses" => ("getSealedSubclasses", "java/util/List"),
                "annotations" => ("getAnnotations", "java/util/List"),
                "visibility" => ("getVisibility", "kotlin/reflect/KVisibility"),
                "isFinal" => ("isFinal", "Z"),
                "isOpen" => ("isOpen", "Z"),
                "isAbstract" => ("isAbstract", "Z"),
                "isSealed" => ("isSealed", "Z"),
                "isData" => ("isData", "Z"),
                "isInner" => ("isInner", "Z"),
                "isCompanion" => ("isCompanion", "Z"),
                "isFun" => ("isFun", "Z"),
                "isValue" => ("isValue", "Z"),
                _ => return None,
            };
            (KCLASS, getter, result, ReflectionDispatch::Interface)
        }
        _ => return None,
    };
    Some(ReflectionProperty {
        owner,
        getter,
        result,
        dispatch,
    })
}

impl JvmCompiler<'_> {
    pub(super) fn emit_class_signature(
        &self,
        cf: &mut ClassFileBuilder,
        declaration: &ClassDecl,
        class: &ClassMeta,
    ) {
        let parameters = self.file.type_params(declaration.type_params);
        let parameter_names: Vec<_> = parameters
            .iter()
            .map(|param| self.file.str(param.name.name))
            .collect();
        let mut signature = String::new();
        if !parameters.is_empty() {
            signature.push('<');
            for (parameter, name) in parameters.iter().zip(&parameter_names) {
                signature.push_str(name);
                signature.push(':');
                if let Some(bound) = parameter.upper_bound {
                    signature.push_str(&self.generic_type_signature(bound, &parameter_names, 0));
                } else {
                    signature.push_str("Ljava/lang/Object;");
                }
            }
            signature.push('>');
        }
        let mut generic = !parameters.is_empty();
        for owner in std::iter::once(&class.super_internal).chain(&class.interfaces) {
            if let Some(sup) = self
                .file
                .supers(declaration.super_types)
                .iter()
                .find(|sup| self.type_ref_info(sup.type_ref).internal_class.as_ref() == Some(owner))
            {
                let ty = self.generic_type_signature(sup.type_ref, &parameter_names, 0);
                generic |= ty.contains('<');
                signature.push_str(&ty);
            } else {
                signature.push('L');
                signature.push_str(owner);
                signature.push(';');
            }
        }
        if generic {
            cf.set_signature(&signature);
        }
    }

    fn generic_type_signature(&self, id: TypeId, parameters: &[&str], depth: usize) -> String {
        if depth >= 24 {
            return "Ljava/lang/Object;".to_owned();
        }
        let arguments = match *self.file.type_ref(id) {
            TypeRef::Nullable { inner, .. } | TypeRef::DefinitelyNotNull { inner, .. } => {
                return self.generic_type_signature(inner, parameters, depth + 1);
            }
            TypeRef::Simple {
                name, type_args, ..
            } => {
                let name = self.file.str(name.name);
                if name == "*" {
                    return "*".to_owned();
                }
                if parameters.contains(&name) {
                    return format!("T{name};");
                }
                type_args
            }
            TypeRef::Qualified { type_args, .. } => type_args,
            TypeRef::Function { .. } => TypeSlice::EMPTY,
        };
        let ty = self.type_ref_info(id);
        let args = self.file.type_ids(arguments);
        if let Some(&element) = args.first().filter(|_| ty.array_elem.is_some()) {
            let element = self.generic_type_signature(element, parameters, depth + 1);
            return if element == "*" {
                ty.desc
            } else {
                format!("[{element}")
            };
        }
        if args.is_empty()
            || ty.jvm != JvmType::Ref
            || ty.internal_class.is_none()
            || ty.desc == "Ljava/lang/Object;"
        {
            return if ty.jvm == JvmType::Void {
                "Lkotlin/Unit;".to_owned()
            } else if ty.is_primitive() {
                format!("L{};", MethodGen::boxed_internal_name(&ty))
            } else {
                ty.desc
            };
        }
        let mut result = format!("L{}<", ty.internal_class.as_deref().unwrap());
        for &argument in args {
            match self.file.pools.type_projections.get(&argument) {
                Some(TypeVariance::In) => result.push('-'),
                Some(TypeVariance::Out) => result.push('+'),
                None => {}
            }
            result.push_str(&self.generic_type_signature(argument, parameters, depth + 1));
        }
        result.push_str(">;");
        result
    }

    fn reflected_named_class(&self, name: &str) -> Option<TypeInfo> {
        let common = match name.strip_prefix("kotlin.").unwrap_or(name) {
            "Unit" => "kotlin/Unit",
            "Nothing" => "java/lang/Void",
            "Annotation" => "java/lang/annotation/Annotation",
            "AnnotationRetention" => "kotlin/annotation/AnnotationRetention",
            "AnnotationTarget" => "kotlin/annotation/AnnotationTarget",
            "JvmName" => "kotlin/jvm/JvmName",
            "ReflectionFactoryImpl" => "kotlin/reflect/jvm/internal/ReflectionFactoryImpl",
            "Class" => "java/lang/Class",
            "UInt" => "kotlin/UInt",
            "ULong" => "kotlin/ULong",
            "UShort" => "kotlin/UShort",
            "UByte" => "kotlin/UByte",
            "UIntArray" => "kotlin/UIntArray",
            "ULongArray" => "kotlin/ULongArray",
            "UShortArray" => "kotlin/UShortArray",
            "UByteArray" => "kotlin/UByteArray",
            "IntRange" | "ranges.IntRange" => "kotlin/ranges/IntRange",
            "LongRange" | "ranges.LongRange" => "kotlin/ranges/LongRange",
            "CharRange" | "ranges.CharRange" => "kotlin/ranges/CharRange",
            "IntProgression" | "ranges.IntProgression" => "kotlin/ranges/IntProgression",
            "LongProgression" | "ranges.LongProgression" => "kotlin/ranges/LongProgression",
            "CharProgression" | "ranges.CharProgression" => "kotlin/ranges/CharProgression",
            "Map.Entry" | "MutableMap.MutableEntry" => "java/util/Map$Entry",
            "Int.Companion" => "kotlin/jvm/internal/IntCompanionObject",
            "Long.Companion" => "kotlin/jvm/internal/LongCompanionObject",
            "Short.Companion" => "kotlin/jvm/internal/ShortCompanionObject",
            "Byte.Companion" => "kotlin/jvm/internal/ByteCompanionObject",
            "Float.Companion" => "kotlin/jvm/internal/FloatCompanionObject",
            "Double.Companion" => "kotlin/jvm/internal/DoubleCompanionObject",
            "Char.Companion" => "kotlin/jvm/internal/CharCompanionObject",
            "Boolean.Companion" => "kotlin/jvm/internal/BooleanCompanionObject",
            "String.Companion" => "kotlin/jvm/internal/StringCompanionObject",
            _ => {
                if let Some(class) = self
                    .class_for_name(name)
                    .or_else(|| self.qualified_class(name))
                {
                    return Some(TypeInfo::reference(&class.internal_name));
                }
                if name.starts_with("java.") {
                    return Some(TypeInfo::reference(&name.replace('.', "/")));
                }
                let simple = name.strip_prefix("kotlin.").unwrap_or(name);
                if let Some(arity) = simple
                    .strip_prefix("Function")
                    .and_then(|n| n.parse::<u8>().ok())
                {
                    return Some(function_class(usize::from(arity)));
                }
                let raw = simple.strip_prefix("collections.").unwrap_or(simple);
                let looked_up = self.name_to_type_info(raw, false);
                return (looked_up.desc != "Ljava/lang/Object;" || matches!(raw, "Any" | "Object"))
                    .then_some(looked_up);
            }
        };
        Some(TypeInfo::reference(common))
    }
}

fn function_class(arity: usize) -> TypeInfo {
    if arity <= 22 {
        TypeInfo::reference(&format!("kotlin/jvm/functions/Function{arity}"))
    } else {
        TypeInfo::reference("kotlin/jvm/functions/FunctionN")
    }
}

impl MethodGen<'_, '_, '_> {
    fn emit_jvm_class(&mut self, typ: &TypeInfo) {
        if typ.is_primitive() {
            let wrapper = Self::boxed_internal_name(typ);
            let field = self
                .cf
                .cp
                .add_fieldref(&wrapper, "TYPE", "Ljava/lang/Class;");
            self.cb.emit_op_u16(op::GETSTATIC, field);
        } else {
            let name = typ.internal_class.as_deref().unwrap_or(&typ.desc);
            let constant = self.cf.cp.add_class(name);
            self.cb.emit_ldc(constant);
        }
    }

    fn reflected_type_class(&self, id: TypeId, depth: usize) -> TypeInfo {
        let file = self.compiler.file;
        if depth >= 24 {
            return TypeInfo::reference("java/lang/Object");
        }
        let (explicit, arguments) = match *file.type_ref(id) {
            TypeRef::Simple {
                name, type_args, ..
            } => {
                let name = file.str(name.name);
                if let Some(&alias) = self.compiler.type_aliases.get(name) {
                    return self.reflected_type_class(alias, depth + 1);
                }
                (name.to_owned(), type_args)
            }
            TypeRef::Qualified { type_args, .. } => (
                self.compiler.qualified_type_name(id).unwrap_or_default(),
                type_args,
            ),
            TypeRef::Nullable { inner, .. } | TypeRef::DefinitelyNotNull { inner, .. } => {
                return self.reflected_type_class(inner, depth + 1);
            }
            TypeRef::Function {
                receiver, params, ..
            } => return function_class(params.len() + usize::from(receiver.is_some())),
        };
        if matches!(explicit.as_str(), "Array" | "kotlin.Array") {
            let mut array = TypeInfo::array_of(JvmType::Ref);
            if let Some(&arg) = file.type_ids(arguments).first() {
                let element = self.reflected_type_class(arg, depth + 1);
                if element.array_elem.is_some() {
                    array.desc = format!("[{}", element.desc);
                } else {
                    array.desc = format!("[L{};", Self::boxed_internal_name(&element));
                }
            }
            return array;
        }
        self.compiler
            .reflected_named_class(&explicit)
            .unwrap_or_else(|| self.compiler.type_ref_info(id))
    }

    fn reflected_binding(&self, name: &str) -> Option<LocalVar> {
        self.find_local(&format!("$k3type${name}"))
    }

    fn nullable_type_value(&mut self) {
        let nullable = self
            .cf
            .cp
            .add_interface_methodref(KTYPE, "isMarkedNullable", "()Z");
        self.cb.emit_u8(op::DUP);
        self.cb.emit_invoke_interface(nullable, 1);
        let unchanged = self.cb.emit_branch(op::IFNE);
        let value = self.alloc_temp(TypeInfo::reference(KTYPE));
        self.cb.emit_store(JvmType::Ref, value);
        self.cb.emit_load(JvmType::Ref, value);
        let classifier = self.cf.cp.add_interface_methodref(
            KTYPE,
            "getClassifier",
            "()Lkotlin/reflect/KClassifier;",
        );
        self.cb.emit_invoke_interface(classifier, 1);
        self.emit_reflection_property(ReflectionProperty {
            owner: "kotlin/jvm/internal/ClassBasedDeclarationContainer",
            getter: "getJClass",
            result: "java/lang/Class",
            dispatch: ReflectionDispatch::JavaClass,
        });
        self.cb.emit_load(JvmType::Ref, value);
        let arguments =
            self.cf
                .cp
                .add_interface_methodref(KTYPE, "getArguments", "()Ljava/util/List;");
        self.cb.emit_invoke_interface(arguments, 1);
        self.cb.emit_u8(op::ICONST_0);
        let elem = self.cf.cp.add_class(PROJECTION);
        self.cb.emit_op_u16(op::ANEWARRAY, elem);
        let into_array = self.cf.cp.add_interface_methodref(
            "java/util/List",
            "toArray",
            "([Ljava/lang/Object;)[Ljava/lang/Object;",
        );
        self.cb.emit_invoke_interface(into_array, 2);
        let array = self.cf.cp.add_class("[Lkotlin/reflect/KTypeProjection;");
        self.cb.emit_op_u16(op::CHECKCAST, array);
        let mark = self.cf.cp.add_methodref(
            REFLECTION,
            "nullableTypeOf",
            "(Ljava/lang/Class;[Lkotlin/reflect/KTypeProjection;)Lkotlin/reflect/KType;",
        );
        self.cb.emit_op_u16(op::INVOKESTATIC, mark);
        self.cb.patch_branch(unchanged);
    }

    fn uses_reflected_binding(&self, typ: TypeId, depth: usize) -> bool {
        if depth >= 24 {
            return false;
        }
        let file = self.compiler.file;
        match *file.type_ref(typ) {
            TypeRef::Simple {
                name, type_args, ..
            } => {
                let name = file.str(name.name);
                self.reflected_binding(name).is_some()
                    || self
                        .compiler
                        .type_aliases
                        .get(name)
                        .is_some_and(|&alias| self.uses_reflected_binding(alias, depth + 1))
                    || file
                        .type_ids(type_args)
                        .iter()
                        .any(|&arg| self.uses_reflected_binding(arg, depth + 1))
            }
            TypeRef::Qualified { type_args, .. } => file
                .type_ids(type_args)
                .iter()
                .any(|&arg| self.uses_reflected_binding(arg, depth + 1)),
            TypeRef::Nullable { inner, .. } | TypeRef::DefinitelyNotNull { inner, .. } => {
                self.uses_reflected_binding(inner, depth + 1)
            }
            TypeRef::Function { .. } => false,
        }
    }

    fn emit_type_classifier_class(
        &mut self,
        typ: TypeId,
        depth: usize,
    ) -> Result<(), CodegenError> {
        let file = self.compiler.file;
        let argument = match *file.type_ref(typ) {
            TypeRef::Simple {
                name, type_args, ..
            }
            | TypeRef::Qualified {
                name, type_args, ..
            } if file.str(name.name) == "Array" => file.type_ids(type_args).first().copied(),
            _ => None,
        };
        if let Some(argument) = argument.filter(|&arg| self.uses_reflected_binding(arg, 0)) {
            self.emit_reflected_type(argument, false, depth + 1)?;
            let classifier = self.cf.cp.add_interface_methodref(
                KTYPE,
                "getClassifier",
                "()Lkotlin/reflect/KClassifier;",
            );
            self.cb.emit_invoke_interface(classifier, 1);
            let kclass = self.cf.cp.add_class(KCLASS);
            self.cb.emit_op_u16(op::CHECKCAST, kclass);
            let object_class = self.cf.cp.add_methodref(
                "kotlin/jvm/JvmClassMappingKt",
                "getJavaObjectType",
                "(Lkotlin/reflect/KClass;)Ljava/lang/Class;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, object_class);
            self.cb.emit_u8(op::ICONST_0);
            let array = self.cf.cp.add_methodref(
                "java/lang/reflect/Array",
                "newInstance",
                "(Ljava/lang/Class;I)Ljava/lang/Object;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, array);
            let get =
                self.cf
                    .cp
                    .add_methodref("java/lang/Object", "getClass", "()Ljava/lang/Class;");
            self.cb.emit_op_u16(op::INVOKEVIRTUAL, get);
        } else {
            let class = self.reflected_type_class(typ, 0);
            self.emit_jvm_class(&class);
        }
        Ok(())
    }

    pub(super) fn emit_reflected_type(
        &mut self,
        id: TypeId,
        inherited_nullable: bool,
        depth: usize,
    ) -> Result<(), CodegenError> {
        if depth >= 24 {
            return Err(CodegenError {
                message: "Reflected type nesting is too deep".into(),
            });
        }
        let file = self.compiler.file;
        let (nullable, arguments, mutable, nothing) = match *file.type_ref(id) {
            TypeRef::Nullable { inner, .. } => {
                return self.emit_reflected_type(inner, true, depth + 1);
            }
            TypeRef::DefinitelyNotNull { inner, .. } => {
                return self.emit_reflected_type(inner, false, depth + 1);
            }
            TypeRef::Simple {
                name,
                is_nullable,
                type_args,
                ..
            }
            | TypeRef::Qualified {
                name,
                is_nullable,
                type_args,
                ..
            } => {
                let name = file.str(name.name);
                if let Some(parameter) = self
                    .reflected_binding(name)
                    .filter(|_| matches!(file.type_ref(id), TypeRef::Simple { .. }))
                {
                    self.load_local(&parameter);
                    if inherited_nullable || is_nullable {
                        self.nullable_type_value();
                    }
                    return Ok(());
                }
                if matches!(file.type_ref(id), TypeRef::Simple { .. }) {
                    if let Some(&alias) = self.compiler.type_aliases.get(name) {
                        return self.emit_reflected_type(
                            alias,
                            inherited_nullable || is_nullable,
                            depth + 1,
                        );
                    }
                }
                let mutable = matches!(
                    name,
                    "MutableIterable"
                        | "MutableIterator"
                        | "MutableCollection"
                        | "MutableList"
                        | "MutableListIterator"
                        | "MutableSet"
                        | "MutableMap"
                        | "MutableEntry"
                );
                (
                    inherited_nullable || is_nullable,
                    file.type_ids(type_args).to_vec(),
                    mutable,
                    name == "Nothing",
                )
            }
            TypeRef::Function {
                is_nullable,
                receiver,
                params,
                return_type,
                ..
            } => {
                let arguments = receiver
                    .into_iter()
                    .chain(file.type_ids(params).iter().copied())
                    .chain(std::iter::once(return_type))
                    .collect();
                (inherited_nullable || is_nullable, arguments, false, false)
            }
        };
        self.emit_type_classifier_class(id, depth)?;
        let has_arguments = !arguments.is_empty();
        if has_arguments {
            let elem = self.cf.cp.add_class(PROJECTION);
            self.cb
                .emit_push_int(&mut self.cf.cp, arguments.len() as i64);
            self.cb.emit_op_u16(op::ANEWARRAY, elem);
            let array = self.alloc_temp(TypeInfo::array_of(JvmType::Ref));
            self.cb.emit_store(JvmType::Ref, array);
            for (index, argument) in arguments.into_iter().enumerate() {
                let star = matches!(file.type_ref(argument), TypeRef::Simple { name, .. } if file.str(name.name) == "*");
                if star {
                    let field = self.cf.cp.add_fieldref(
                        PROJECTION,
                        "star",
                        "Lkotlin/reflect/KTypeProjection;",
                    );
                    self.cb.emit_op_u16(op::GETSTATIC, field);
                } else {
                    self.emit_reflected_type(argument, false, depth + 1)?;
                    let projection = match file.pools.type_projections.get(&argument) {
                        Some(TypeVariance::In) => "contravariant",
                        Some(TypeVariance::Out) => "covariant",
                        None => "invariant",
                    };
                    let factory = self.cf.cp.add_methodref(
                        PROJECTION,
                        projection,
                        "(Lkotlin/reflect/KType;)Lkotlin/reflect/KTypeProjection;",
                    );
                    self.cb.emit_op_u16(op::INVOKESTATIC, factory);
                }
                let element = self.alloc_temp(TypeInfo::reference(PROJECTION));
                self.cb.emit_store(JvmType::Ref, element);
                self.cb.emit_load(JvmType::Ref, array);
                self.cb.emit_push_int(&mut self.cf.cp, index as i64);
                self.cb.emit_load(JvmType::Ref, element);
                self.cb.emit_u8(op::AASTORE);
            }
            self.cb.emit_load(JvmType::Ref, array);
        }
        let desc = if !has_arguments {
            "(Ljava/lang/Class;)Lkotlin/reflect/KType;"
        } else {
            "(Ljava/lang/Class;[Lkotlin/reflect/KTypeProjection;)Lkotlin/reflect/KType;"
        };
        let factory = self.cf.cp.add_methodref(
            REFLECTION,
            if nullable { "nullableTypeOf" } else { "typeOf" },
            desc,
        );
        self.cb.emit_op_u16(op::INVOKESTATIC, factory);
        if mutable || nothing {
            let mark = self.cf.cp.add_methodref(
                REFLECTION,
                if mutable {
                    "mutableCollectionType"
                } else {
                    "nothingType"
                },
                "(Lkotlin/reflect/KType;)Lkotlin/reflect/KType;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, mark);
        }
        Ok(())
    }

    pub(super) fn emit_inferred_reflected_type(&mut self, typ: &TypeInfo) {
        let nullable = typ.nullable_prim.is_some() || typ.desc == "Ljava/lang/Object;";
        if let Some(primitive) = typ.nullable_prim {
            self.emit_jvm_class(&Self::elem_type_info(primitive));
        } else {
            self.emit_jvm_class(typ);
        }
        let method = self.cf.cp.add_methodref(
            REFLECTION,
            if nullable { "nullableTypeOf" } else { "typeOf" },
            "(Ljava/lang/Class;)Lkotlin/reflect/KType;",
        );
        self.cb.emit_op_u16(op::INVOKESTATIC, method);
    }

    pub(super) fn emit_kotlin_class_literal(
        &mut self,
        explicit: Option<TypeId>,
        receiver: Option<ExprId>,
    ) -> Result<TypeInfo, CodegenError> {
        if let Some(explicit) = explicit {
            let class = self.reflected_type_class(explicit, 0);
            self.emit_jvm_class(&class);
        } else if let Some(receiver) = receiver {
            let file = self.compiler.file;
            let declared = if let Expr::Ident(id) = *file.expr(receiver) {
                let name = file.str(id.name);
                let instance = self.find_local(name).is_some()
                    || self.compiler.top_props.contains_key(name)
                    || self
                        .this_internal
                        .as_deref()
                        .is_some_and(|class| self.compiler.find_class_field(class, name).is_some());
                if instance {
                    None
                } else if let Some(parameter) = self.reflected_binding(name) {
                    self.load_local(&parameter);
                    let classifier = self.cf.cp.add_interface_methodref(
                        KTYPE,
                        "getClassifier",
                        "()Lkotlin/reflect/KClassifier;",
                    );
                    self.cb.emit_invoke_interface(classifier, 1);
                    let kclass = self.cf.cp.add_class(KCLASS);
                    self.cb.emit_op_u16(op::CHECKCAST, kclass);
                    return Ok(TypeInfo::reference(KCLASS));
                } else {
                    Some(
                        self.compiler
                            .reflected_named_class(name)
                            .unwrap_or_else(|| self.compiler.name_to_type_info(name, false)),
                    )
                }
            } else {
                self.compiler
                    .java_class_qualifier(receiver, self.locals)
                    .map(|class| TypeInfo::reference(&class.internal_name))
                    .or_else(|| {
                        self.compiler
                            .qualified_name(receiver, self.locals)
                            .and_then(|qualified| self.compiler.reflected_named_class(&qualified))
                    })
            };
            if let Some(class) = declared {
                self.emit_jvm_class(&class);
            } else {
                let value = self.emit_expr(receiver)?;
                if value.is_never {
                    return Ok(value);
                }
                if value.is_primitive() {
                    self.emit_pop(&value);
                    self.emit_jvm_class(&value);
                } else {
                    let _ = self.emit_box(&value);
                    let get_class = self.cf.cp.add_methodref(
                        "java/lang/Object",
                        "getClass",
                        "()Ljava/lang/Class;",
                    );
                    self.cb.emit_op_u16(op::INVOKEVIRTUAL, get_class);
                }
            }
        } else {
            self.emit_jvm_class(&TypeInfo::reference("java/lang/Object"));
        }
        let wrap = self.cf.cp.add_methodref(
            REFLECTION,
            "getOrCreateKotlinClass",
            "(Ljava/lang/Class;)Lkotlin/reflect/KClass;",
        );
        self.cb.emit_op_u16(op::INVOKESTATIC, wrap);
        Ok(TypeInfo::reference(KCLASS))
    }

    pub(super) fn emit_reflection_selection(
        &mut self,
        lambda: ExprId,
        element: TypeInfo,
        single: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let iterator = self.cf.cp.add_interface_methodref(
            "java/lang/Iterable",
            "iterator",
            "()Ljava/util/Iterator;",
        );
        let has_next = self
            .cf
            .cp
            .add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
        let next = self.cf.cp.add_interface_methodref(
            "java/util/Iterator",
            "next",
            "()Ljava/lang/Object;",
        );
        self.cb.emit_invoke_interface(iterator, 1);
        let cursor = self.alloc_temp(TypeInfo::reference("java/util/Iterator"));
        self.cb.emit_store(JvmType::Ref, cursor);
        let candidate = self.alloc_temp(element.clone());
        let selected = self.alloc_temp(element.clone());
        self.cb.emit_u8(op::ACONST_NULL);
        self.cb.emit_store(JvmType::Ref, selected);
        let loop_head = self.cb.pc();
        self.cb.emit_load(JvmType::Ref, cursor);
        self.cb.emit_invoke_interface(has_next, 1);
        let empty = self.cb.emit_branch(op::IFEQ);
        self.cb.emit_load(JvmType::Ref, cursor);
        self.cb.emit_invoke_interface(next, 1);
        self.coerce_to(&TypeInfo::reference("java/lang/Object"), &element);
        self.cb.emit_store(JvmType::Ref, candidate);
        let result = self.emit_inline_lambda_with_arg(lambda, candidate, element.clone())?;
        self.coerce_to(&result, &TypeInfo::primitive(JvmType::Boolean, "Z"));
        self.cb.emit_branch_to(op::IFEQ, loop_head);
        let found = if single {
            self.cb.emit_load(JvmType::Ref, selected);
            let unique = self.cb.emit_branch(op::IFNULL);
            self.emit_selection_error(
                "java/lang/IllegalArgumentException",
                "More than one member matches the predicate.",
            );
            self.cb.patch_branch(unique);
            self.cb.emit_load(JvmType::Ref, candidate);
            self.cb.emit_store(JvmType::Ref, selected);
            self.cb.emit_branch_to(op::GOTO, loop_head);
            None
        } else {
            self.cb.emit_load(JvmType::Ref, candidate);
            Some(self.cb.emit_branch(op::GOTO))
        };
        self.cb.patch_branch(empty);
        self.cb.emit_load(JvmType::Ref, selected);
        let present = self.cb.emit_branch(op::IFNONNULL);
        self.emit_selection_error(
            "java/util/NoSuchElementException",
            "No member matches the predicate.",
        );
        self.cb.patch_branch(present);
        self.cb.emit_load(JvmType::Ref, selected);
        if let Some(found) = found {
            self.cb.patch_branch(found);
        }
        Ok(element)
    }

    fn emit_selection_error(&mut self, error: &str, message: &str) {
        let class = self.cf.cp.add_class(error);
        let init = self
            .cf
            .cp
            .add_methodref(error, "<init>", "(Ljava/lang/String;)V");
        self.cb.emit_op_u16(op::NEW, class);
        self.cb.emit_u8(op::DUP);
        self.cb.emit_push_string(&mut self.cf.cp, message);
        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        self.cb.emit_u8(op::ATHROW);
    }

    pub(super) fn emit_reflection_property(&mut self, property: ReflectionProperty) -> TypeInfo {
        let result = property.result_type();
        match property.dispatch {
            ReflectionDispatch::Interface
            | ReflectionDispatch::JavaClass
            | ReflectionDispatch::Callable => {
                if matches!(
                    property.dispatch,
                    ReflectionDispatch::JavaClass | ReflectionDispatch::Callable
                ) {
                    let cast = self.cf.cp.add_class(property.owner);
                    self.cb.emit_op_u16(op::CHECKCAST, cast);
                }
                let get = self.cf.cp.add_interface_methodref(
                    property.owner,
                    property.getter,
                    &format!("(){}", result.desc),
                );
                self.cb.emit_invoke_interface(get, 1);
            }
            ReflectionDispatch::Virtual => {
                let get = self.cf.cp.add_methodref(
                    property.owner,
                    property.getter,
                    &format!("(){}", result.desc),
                );
                self.cb.emit_op_u16(op::INVOKEVIRTUAL, get);
            }
            ReflectionDispatch::Static(input) => {
                let get = self.cf.cp.add_methodref(
                    property.owner,
                    property.getter,
                    &format!("(L{input};){}", result.desc),
                );
                self.cb.emit_op_u16(op::INVOKESTATIC, get);
            }
        }
        result
    }
}
