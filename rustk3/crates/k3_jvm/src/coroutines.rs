use super::*;

pub(super) const CONTINUATION: &str = "kotlin/coroutines/Continuation";
pub(super) const CONTEXT: &str = "kotlin/coroutines/CoroutineContext";
const CONTEXT_DESC: &str = "Lkotlin/coroutines/CoroutineContext;";
const CONTINUATION_DESC: &str = "Lkotlin/coroutines/Continuation;";
const FUNCTION_DESC: &str = "Ljava/util/function/Function;";

impl JvmCompiler<'_> {
    fn coroutine_adapter(&self) -> String {
        format!("{}$CoroutineFunction", self.main_internal)
    }

    fn continuation_adapter(&self) -> String {
        format!("{}$CallbackContinuation", self.main_internal)
    }

    pub(super) fn emit_coroutine_adapters(&mut self) {
        let function = self.coroutine_adapter();
        let mut cf = ClassFileBuilder::new(
            &function,
            "java/lang/Object",
            ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
        );
        cf.add_interface("kotlin/jvm/functions/Function1");
        Self::emit_callback_constructor(&mut cf, &function, &[("body", FUNCTION_DESC)]);
        let mut invoke = CodeBuilder::new();
        let body = cf.cp.add_fieldref(&function, "body", FUNCTION_DESC);
        invoke.emit_load(JvmType::Ref, 0);
        invoke.emit_op_u16(op::GETFIELD, body);
        // Direct completion uses the backend's ordinary Function interface.
        // The JVM continuation lifecycle is owned by ContinuationKt.
        invoke.emit_u8(op::ACONST_NULL);
        let apply = cf.cp.add_interface_methodref(
            "java/util/function/Function",
            "apply",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
        );
        invoke.emit_invoke_interface(apply, 2);
        invoke.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "invoke",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            Some(invoke.finish(2, 2)),
        );
        self.entries.push(JarEntry {
            name: format!("{function}.class"),
            data: cf.to_bytes(),
        });

        let continuation = self.continuation_adapter();
        let mut cf = ClassFileBuilder::new(
            &continuation,
            "java/lang/Object",
            ACC_PUBLIC | ACC_FINAL | ACC_SUPER,
        );
        cf.add_interface(CONTINUATION);
        Self::emit_callback_constructor(
            &mut cf,
            &continuation,
            &[("context", CONTEXT_DESC), ("callback", FUNCTION_DESC)],
        );
        let mut context = CodeBuilder::new();
        context.emit_load(JvmType::Ref, 0);
        let field = cf.cp.add_fieldref(&continuation, "context", CONTEXT_DESC);
        context.emit_op_u16(op::GETFIELD, field);
        context.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "getContext",
            "()Lkotlin/coroutines/CoroutineContext;",
            Some(context.finish(1, 1)),
        );

        let mut resume = CodeBuilder::new();
        let callback = cf.cp.add_fieldref(&continuation, "callback", FUNCTION_DESC);
        let apply = cf.cp.add_interface_methodref(
            "java/util/function/Function",
            "apply",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
        );
        resume.emit_load(JvmType::Ref, 0);
        resume.emit_op_u16(op::GETFIELD, callback);
        resume.emit_load(JvmType::Ref, 1);
        resume.emit_invoke_interface(apply, 2);
        resume.emit_u8(op::POP);
        resume.emit_u8(op::RETURN);
        cf.add_method(
            ACC_PUBLIC,
            "resumeWith",
            "(Ljava/lang/Object;)V",
            Some(resume.finish(2, 2)),
        );
        self.entries.push(JarEntry {
            name: format!("{continuation}.class"),
            data: cf.to_bytes(),
        });
    }

    fn emit_callback_constructor(cf: &mut ClassFileBuilder, class: &str, fields: &[(&str, &str)]) {
        let mut code = CodeBuilder::new();
        let object_init = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        code.emit_load(JvmType::Ref, 0);
        code.emit_op_u16(op::INVOKESPECIAL, object_init);
        let mut desc = String::from("(");
        for (index, &(name, ty)) in fields.iter().enumerate() {
            cf.add_field(ACC_PRIVATE | ACC_FINAL, name, ty);
            let field = cf.cp.add_fieldref(class, name, ty);
            code.emit_load(JvmType::Ref, 0);
            code.emit_load(JvmType::Ref, index as u16 + 1);
            code.emit_op_u16(op::PUTFIELD, field);
            desc.push_str(ty);
        }
        desc.push_str(")V");
        code.emit_u8(op::RETURN);
        cf.add_method(
            ACC_PUBLIC,
            "<init>",
            &desc,
            Some(code.finish(2, fields.len() as u16 + 1)),
        );
    }

    pub(super) fn is_continuation(&self, info: &TypeInfo) -> bool {
        let Some(name) = info.internal_class.as_deref() else {
            return false;
        };
        if name == CONTINUATION {
            return true;
        }
        let Some(class) = self.resolve_class_meta(name) else {
            return false;
        };
        self.collect_all_super_interfaces(&class.interfaces, Some(&class.super_internal))
            .iter()
            .any(|name| name == CONTINUATION)
    }

    pub(super) fn emit_continuation_context_bridge(
        &self,
        cf: &mut ClassFileBuilder,
        class: &ClassMeta,
    ) {
        if class.is_interface
            || !self.is_continuation(&TypeInfo::reference(&class.internal_name))
            || class.methods.get("getContext").is_some_and(|methods| {
                methods
                    .iter()
                    .any(|m| m.desc == "()Lkotlin/coroutines/CoroutineContext;")
            })
        {
            return;
        }
        let Some(field) = class.fields.iter().find(|field| field.name == "context") else {
            return;
        };
        let mut code = CodeBuilder::new();
        code.emit_load(JvmType::Ref, 0);
        if field.has_getter {
            let getter = cf.cp.add_methodref(
                &class.internal_name,
                "get$context",
                &format!("(){}", field.info.desc),
            );
            code.emit_op_u16(op::INVOKEVIRTUAL, getter);
        } else {
            let reference = cf
                .cp
                .add_fieldref(&class.internal_name, "context", &field.info.desc);
            code.emit_op_u16(op::GETFIELD, reference);
        }
        if field.info.desc != CONTEXT_DESC
            && field.info.internal_class.as_deref()
                != Some("kotlin/coroutines/EmptyCoroutineContext")
        {
            let context = cf.cp.add_class(CONTEXT);
            code.emit_op_u16(op::CHECKCAST, context);
        }
        code.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "getContext",
            "()Lkotlin/coroutines/CoroutineContext;",
            Some(code.finish(1, 1)),
        );
    }
}

impl MethodGen<'_, '_, '_> {
    pub(super) fn emit_synchronous_suspension(
        &mut self,
        lambda: ExprId,
        unintercepted: bool,
    ) -> Result<Option<TypeInfo>, CodegenError> {
        let file = self.compiler.file;
        let Expr::Lambda { params, body, .. } = *file.expr(self.unwrap_parens(lambda)) else {
            return Ok(None);
        };
        let parameter = match file.params(params) {
            [] => "it",
            [parameter] => file.str(parameter.name.name),
            _ => return Ok(None),
        };
        let block = file.block(body);
        let mut statements = file.stmts(block.statements);
        if unintercepted {
            let Some((Statement::Expr(marker), rest)) = statements.split_last() else {
                return Ok(None);
            };
            if !matches!(file.expr(self.unwrap_parens(*marker)), Expr::Ident(id)
                if file.str(id.name) == "COROUTINE_SUSPENDED")
            {
                return Ok(None);
            }
            statements = rest;
        }
        let Some((Statement::Expr(resume), prefix)) = statements.split_last() else {
            return Ok(None);
        };
        let Expr::Call {
            callee,
            args,
            trailing_lambda: None,
            ..
        } = *file.expr(self.unwrap_parens(*resume))
        else {
            return Ok(None);
        };
        let [argument] = file.args(args) else {
            return Ok(None);
        };
        let Expr::MemberAccess {
            receiver,
            member,
            is_safe: false,
            ..
        } = *file.expr(callee)
        else {
            return Ok(None);
        };
        let name = file.str(member.name);
        if !matches!(name, "resume" | "resumeWithException")
            || !matches!(file.expr(receiver), Expr::Ident(id) if file.str(id.name) == parameter)
            || self.compiler.top_fns.contains_key(name)
        {
            return Ok(None);
        }

        // Inline only a single, unconditional resume with no other access to
        // the continuation. A callback that can escape still needs a JVM
        // state machine.
        let mut uses = file.pools.exprs.iter().filter(|expr| {
            matches!(expr, Expr::Ident(id) if file.str(id.name) == parameter
                && id.span.start >= block.span.start && id.span.end <= block.span.end)
        });
        if uses.next().is_none() || uses.next().is_some() {
            return Ok(None);
        }
        self.locals.push(FastMap::default());
        let result = (|| {
            for &statement in prefix {
                let result = self.emit_statement(statement, false, false)?;
                if result.is_never {
                    return Ok(result);
                }
            }
            let result = self.emit_expr(argument.value)?;
            if name == "resumeWithException" && !result.is_never {
                self.coerce_to(&result, &TypeInfo::reference("java/lang/Throwable"));
                self.cb.emit_u8(op::ATHROW);
                return Ok(TypeInfo::never());
            }
            Ok(result)
        })();
        self.locals.pop();
        result.map(Some)
    }

    pub(super) fn emit_start_coroutine(
        &mut self,
        receiver: &TypeInfo,
        name: &str,
        completion: ExprId,
    ) -> Result<TypeInfo, CodegenError> {
        let body = self.alloc_temp(receiver.clone());
        self.cb.emit_store(receiver.jvm, body);
        let completion_type = self.emit_expr(completion)?;
        if completion_type.is_never {
            return Ok(completion_type);
        }
        let completion = self.alloc_temp(completion_type.clone());
        self.cb.emit_store(completion_type.jvm, completion);
        self.compiler.needs_coroutine_adapters = true;
        let adapter = self.compiler.coroutine_adapter();
        let class = self.cf.cp.add_class(&adapter);
        let init = self
            .cf
            .cp
            .add_methodref(&adapter, "<init>", "(Ljava/util/function/Function;)V");
        self.cb.emit_op_u16(op::NEW, class);
        self.cb.emit_u8(op::DUP);
        self.cb.emit_load(receiver.jvm, body);
        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        self.cb.emit_load(completion_type.jvm, completion);
        let cast = self.cf.cp.add_class(CONTINUATION);
        self.cb.emit_op_u16(op::CHECKCAST, cast);
        let result = if name == "createCoroutine" {
            TypeInfo::reference(CONTINUATION)
        } else {
            TypeInfo::void()
        };
        let desc = format!(
            "(Lkotlin/jvm/functions/Function1;{CONTINUATION_DESC}){}",
            result.desc
        );
        let call = self
            .cf
            .cp
            .add_methodref("kotlin/coroutines/ContinuationKt", name, &desc);
        self.cb.emit_op_u16(op::INVOKESTATIC, call);
        Ok(result)
    }

    pub(super) fn emit_callback_continuation(
        &mut self,
        context: ExprId,
        callback: ExprId,
    ) -> Result<TypeInfo, CodegenError> {
        let context_type = self.emit_expr(context)?;
        if context_type.is_never {
            return Ok(context_type);
        }
        let context_slot = self.alloc_temp(context_type.clone());
        self.cb.emit_store(context_type.jvm, context_slot);
        let callback_type = self.emit_expr(callback)?;
        if callback_type.is_never {
            return Ok(callback_type);
        }
        let callback_slot = self.alloc_temp(callback_type.clone());
        self.cb.emit_store(callback_type.jvm, callback_slot);
        self.compiler.needs_coroutine_adapters = true;
        let adapter = self.compiler.continuation_adapter();
        let class = self.cf.cp.add_class(&adapter);
        let init = self.cf.cp.add_methodref(
            &adapter,
            "<init>",
            &format!("({CONTEXT_DESC}{FUNCTION_DESC})V"),
        );
        self.cb.emit_op_u16(op::NEW, class);
        self.cb.emit_u8(op::DUP);
        self.cb.emit_load(context_type.jvm, context_slot);
        let context = self.cf.cp.add_class(CONTEXT);
        self.cb.emit_op_u16(op::CHECKCAST, context);
        self.cb.emit_load(callback_type.jvm, callback_slot);
        let function = self.cf.cp.add_class("java/util/function/Function");
        self.cb.emit_op_u16(op::CHECKCAST, function);
        self.cb.emit_op_u16(op::INVOKESPECIAL, init);
        Ok(TypeInfo::reference(CONTINUATION))
    }

    pub(super) fn emit_resume_continuation(
        &mut self,
        argument: ExprId,
        with_exception: bool,
    ) -> Result<TypeInfo, CodegenError> {
        let slot = self.alloc_temp(TypeInfo::reference(CONTINUATION));
        self.cb.emit_store(JvmType::Ref, slot);
        let argument = self.emit_expr(argument)?;
        if argument.is_never {
            return Ok(argument);
        }
        if with_exception {
            self.coerce_to(&argument, &TypeInfo::reference("java/lang/Throwable"));
            let failure = self.cf.cp.add_methodref(
                "kotlin/ResultKt",
                "createFailure",
                "(Ljava/lang/Throwable;)Ljava/lang/Object;",
            );
            self.cb.emit_op_u16(op::INVOKESTATIC, failure);
        } else {
            let _ = self.emit_box(&argument);
        }
        self.cb.emit_load(JvmType::Ref, slot);
        self.cb.emit_u8(op::SWAP);
        let method =
            self.cf
                .cp
                .add_interface_methodref(CONTINUATION, "resumeWith", "(Ljava/lang/Object;)V");
        self.cb.emit_invoke_interface(method, 2);
        Ok(TypeInfo::void())
    }
}
