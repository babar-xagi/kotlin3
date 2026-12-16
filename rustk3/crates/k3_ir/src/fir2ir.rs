use crate::ir_types::*;
use k3_fir::{ConeKotlinType, FirModule};
use k3_syntax::ast::*;

pub struct Fir2IrConverter<'a> {
    file: &'a KtFile<'a>,
    fir: &'a FirModule,
}

impl<'a> Fir2IrConverter<'a> {
    pub fn new(file: &'a KtFile<'a>, fir: &'a FirModule) -> Self {
        Self { file, fir }
    }

    pub fn convert(self) -> IrFile {
        let mut ir = IrFile {
            package_name: self.file.str(self.file.package_name).to_string(),
            file_name: self.fir.file_name.clone(),
            functions: Vec::new(),
            properties: Vec::new(),
            classes: Vec::new(),
            stats: IrLoweredStats::default(),
        };

        for &decl_id in self.file.decl_ids(self.file.declarations) {
            match *self.file.decl(decl_id) {
                Declaration::Function(f) => ir.functions.push(self.convert_function(&f)),
                Declaration::Property(p) => ir.properties.push(self.convert_property(&p)),
                Declaration::Class(c) => ir.classes.push(self.convert_class(&c)),
                Declaration::TypeAlias(_) => {}
            }
        }
        ir
    }

    fn type_of_expr(&self, eid: ExprId) -> IrType {
        self.fir
            .get_expr_type(eid)
            .map(IrType::from_cone)
            .unwrap_or(IrType::Any)
    }

    fn type_of_ref(&self, tr: TypeId) -> IrType {
        match *self.file.type_ref(tr) {
            TypeRef::Simple {
                name, is_nullable, ..
            }
            | TypeRef::Qualified {
                name, is_nullable, ..
            } => {
                let mut t = IrType::from_cone(&ConeKotlinType::from_kotlin_name(
                    self.file.str(name.name),
                ));
                if is_nullable {
                    t = IrType::Nullable(Box::new(t));
                }
                t
            }
            TypeRef::Function { .. } => IrType::Function,
            TypeRef::Nullable { inner, .. } => IrType::Nullable(Box::new(self.type_of_ref(inner))),
            TypeRef::DefinitelyNotNull { inner, .. } => match self.type_of_ref(inner) {
                IrType::Nullable(inner) => *inner,
                other => other,
            },
        }
    }

    fn convert_function(&self, f: &FunctionDecl) -> IrFunction {
        let params = self
            .file
            .params(f.params)
            .iter()
            .map(|p| IrParameter {
                name: self.file.str(p.name.name).to_string(),
                ir_type: p
                    .type_ref
                    .map(|t| self.type_of_ref(t))
                    .unwrap_or(IrType::Any),
                has_default: p.default_value.is_some(),
                is_continuation: false,
            })
            .collect();

        let return_type = f
            .return_type
            .map(|t| self.type_of_ref(t))
            .unwrap_or(IrType::Unit);

        let body = match f.body {
            Some(FunctionBody::Block(bid)) => self.convert_block(bid),
            Some(FunctionBody::Expr(eid)) => {
                vec![IrStatement::Return {
                    value: Some(self.convert_expr(eid)),
                }]
            }
            None => Vec::new(),
        };

        IrFunction {
            name: self.file.str(f.name.name).to_string(),
            params,
            return_type,
            body,
            is_suspend: f.is_suspend,
            is_inline: f.is_inline,
            has_continuation: false,
            suspension_points: 0,
            is_default_stub: false,
        }
    }

    fn convert_property(&self, p: &PropertyDecl) -> IrProperty {
        let initializer = p.initializer.map(|e| self.convert_expr(e));
        let ir_type = p
            .type_ref
            .map(|t| self.type_of_ref(t))
            .or_else(|| initializer.as_ref().map(|e| e.ir_type().clone()))
            .unwrap_or(IrType::Any);
        IrProperty {
            name: self.file.str(p.name.name).to_string(),
            is_mutable: p.is_var,
            ir_type,
            initializer,
        }
    }

    fn convert_class(&self, c: &ClassDecl) -> IrClass {
        let mut properties = Vec::new();
        let mut methods = Vec::new();

        for p in self.file.params(c.primary_ctor_params) {
            if p.is_val || p.is_var {
                properties.push(IrProperty {
                    name: self.file.str(p.name.name).to_string(),
                    is_mutable: p.is_var,
                    ir_type: p
                        .type_ref
                        .map(|t| self.type_of_ref(t))
                        .unwrap_or(IrType::Any),
                    initializer: None,
                });
            }
        }
        for &m_id in self.file.decl_ids(c.members) {
            match *self.file.decl(m_id) {
                Declaration::Function(f) => methods.push(self.convert_function(&f)),
                Declaration::Property(p) => properties.push(self.convert_property(&p)),
                _ => {}
            }
        }

        IrClass {
            name: self.file.str(c.name.name).to_string(),
            kind: c.kind,
            is_value_unboxed: false,
            underlying_type: None,
            methods,
            properties,
        }
    }

    fn convert_block(&self, bid: BlockId) -> Vec<IrStatement> {
        let stmts = self.file.stmts(self.file.block(bid).statements);
        let mut out = Vec::with_capacity(stmts.len());
        for &s in stmts {
            out.push(self.convert_statement(s));
        }
        out
    }

    fn convert_statement(&self, stmt: Statement) -> IrStatement {
        match stmt {
            Statement::Declaration(d) => match *self.file.decl(d) {
                Declaration::Property(p) => {
                    let pr = self.convert_property(&p);
                    IrStatement::Var {
                        name: pr.name,
                        is_mutable: pr.is_mutable,
                        ir_type: pr.ir_type,
                        initializer: pr.initializer,
                    }
                }
                _ => IrStatement::Expr(IrExpression::Const {
                    value: IrConstValue::Unit,
                    ir_type: IrType::Unit,
                }),
            },
            Statement::Expr(e) => match *self.file.expr(e) {
                Expr::Return { value, .. } => IrStatement::Return {
                    value: value.map(|v| self.convert_expr(v)),
                },
                _ => IrStatement::Expr(self.convert_expr(e)),
            },
            Statement::Assignment { target, value, .. } => {
                let name = match *self.file.expr(target) {
                    Expr::Ident(id) => self.file.str(id.name).to_string(),
                    _ => "<target>".to_string(),
                };
                IrStatement::SetVar {
                    name,
                    value: self.convert_expr(value),
                }
            }
            Statement::For {
                variable,
                iterable,
                body,
                ..
            } => {
                let iter_expr = self.convert_expr(iterable);
                let body_expr = self.convert_expr(body);
                IrStatement::While {
                    condition: IrExpression::Call {
                        callee: "hasNext".to_string(),
                        receiver: Some(Box::new(iter_expr)),
                        args: vec![],
                        ir_type: IrType::Boolean,
                        is_suspend_call: false,
                        is_inline_candidate: false,
                    },
                    body: vec![
                        IrStatement::Var {
                            name: self.file.str(variable.name).to_string(),
                            is_mutable: false,
                            ir_type: IrType::Int,
                            initializer: None,
                        },
                        IrStatement::Expr(body_expr),
                    ],
                }
            }
            Statement::While {
                condition, body, ..
            }
            | Statement::DoWhile {
                body, condition, ..
            } => IrStatement::While {
                condition: self.convert_expr(condition),
                body: vec![IrStatement::Expr(self.convert_expr(body))],
            },
        }
    }

    fn convert_expr(&self, eid: ExprId) -> IrExpression {
        let ir_type = self.type_of_expr(eid);
        match *self.file.expr(eid) {
            Expr::IntLit { value, .. } => IrExpression::Const {
                value: IrConstValue::Int(value),
                ir_type: IrType::Int,
            },
            Expr::FloatLit { value, .. } => IrExpression::Const {
                value: IrConstValue::Double(value),
                ir_type: IrType::Double,
            },
            Expr::BoolLit { value, .. } => IrExpression::Const {
                value: IrConstValue::Boolean(value),
                ir_type: IrType::Boolean,
            },
            Expr::CharLit { value, .. } => IrExpression::Const {
                value: IrConstValue::Char(value),
                ir_type: IrType::Char,
            },
            Expr::StringLit { value, .. } => IrExpression::Const {
                value: IrConstValue::String(self.file.str(value).to_string()),
                ir_type: IrType::String,
            },
            Expr::StringTemplate { parts, .. } => {
                let converted = self
                    .file
                    .template_parts(parts)
                    .iter()
                    .map(|p| match *p {
                        StringTemplatePart::Literal(tid) => IrExpression::Const {
                            value: IrConstValue::String(self.file.str(tid).to_string()),
                            ir_type: IrType::String,
                        },
                        StringTemplatePart::Expr(inner) => self.convert_expr(inner),
                    })
                    .collect();
                IrExpression::StringConcat { parts: converted }
            }
            Expr::NullLit { .. } => IrExpression::Const {
                value: IrConstValue::Null,
                ir_type: IrType::Nullable(Box::new(IrType::Nothing)),
            },
            Expr::Ident(id) => IrExpression::GetVar {
                name: self.file.str(id.name).to_string(),
                ir_type,
            },
            Expr::This { .. } => IrExpression::GetVar {
                name: "this".to_string(),
                ir_type,
            },
            Expr::Super { .. } => IrExpression::GetVar {
                name: "super".to_string(),
                ir_type,
            },
            Expr::Binary {
                left, op, right, ..
            } => IrExpression::Call {
                callee: op.name().to_string(),
                receiver: Some(Box::new(self.convert_expr(left))),
                args: vec![self.convert_expr(right)],
                ir_type,
                is_suspend_call: false,
                is_inline_candidate: false,
            },
            Expr::Unary { op, operand, .. } => IrExpression::Call {
                callee: format!("{op:?}"),
                receiver: Some(Box::new(self.convert_expr(operand))),
                args: vec![],
                ir_type,
                is_suspend_call: false,
                is_inline_candidate: false,
            },
            Expr::Call {
                callee,
                args,
                trailing_lambda,
                ..
            } => {
                let mut ir_args: Vec<IrExpression> = self
                    .file
                    .args(args)
                    .iter()
                    .map(|a| self.convert_expr(a.value))
                    .collect();
                if let Some(lam) = trailing_lambda {
                    ir_args.push(self.convert_expr(lam));
                }
                let (name, receiver) = match *self.file.expr(callee) {
                    Expr::Ident(id) => (self.file.str(id.name).to_string(), None),
                    Expr::MemberAccess {
                        receiver, member, ..
                    } => (
                        self.file.str(member.name).to_string(),
                        Some(Box::new(self.convert_expr(receiver))),
                    ),
                    _ => ("<invoke>".to_string(), None),
                };
                let is_inline_candidate = matches!(
                    name.as_str(),
                    "map" | "filter" | "forEach" | "let" | "apply" | "also" | "run" | "measure"
                );
                IrExpression::Call {
                    callee: name,
                    receiver,
                    args: ir_args,
                    ir_type,
                    is_suspend_call: false,
                    is_inline_candidate,
                }
            }
            Expr::MemberAccess {
                receiver, member, ..
            } => IrExpression::Call {
                callee: format!("get_{}", self.file.str(member.name)),
                receiver: Some(Box::new(self.convert_expr(receiver))),
                args: vec![],
                ir_type,
                is_suspend_call: false,
                is_inline_candidate: false,
            },
            Expr::IndexAccess {
                receiver, indices, ..
            } => IrExpression::Call {
                callee: "get".to_string(),
                receiver: Some(Box::new(self.convert_expr(receiver))),
                args: self
                    .file
                    .expr_ids(indices)
                    .iter()
                    .map(|&idx| self.convert_expr(idx))
                    .collect(),
                ir_type,
                is_suspend_call: false,
                is_inline_candidate: false,
            },
            Expr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                let mut branches = vec![IrBranch {
                    condition: Some(self.convert_expr(condition)),
                    result: self.convert_expr(then_branch),
                }];
                if let Some(eb) = else_branch {
                    branches.push(IrBranch {
                        condition: None,
                        result: self.convert_expr(eb),
                    });
                }
                IrExpression::When {
                    subject: None,
                    branches,
                    ir_type,
                }
            }
            Expr::When {
                subject, entries, ..
            } => {
                let ir_sub = subject.map(|s| Box::new(self.convert_expr(s)));
                let branches = self
                    .file
                    .when_entries(entries)
                    .iter()
                    .map(|e| {
                        let cond = if e.is_else {
                            None
                        } else {
                            self.file.when_conds(e.conditions).first().map(|c| match *c {
                                WhenCondition::Expr(ce) => self.convert_expr(ce),
                                WhenCondition::In { range, .. } => self.convert_expr(range),
                                WhenCondition::Is { type_ref, .. } => IrExpression::TypeOp {
                                    op: "INSTANCEOF",
                                    operand: Box::new(IrExpression::GetVar {
                                        name: "<subject>".to_string(),
                                        ir_type: IrType::Any,
                                    }),
                                    target_type: self.type_of_ref(type_ref),
                                },
                            })
                        };
                        IrBranch {
                            condition: cond,
                            result: self.convert_expr(e.body),
                        }
                    })
                    .collect();
                IrExpression::When {
                    subject: ir_sub,
                    branches,
                    ir_type,
                }
            }
            Expr::Lambda { params, body, .. } => IrExpression::FunctionExpr {
                params: self
                    .file
                    .params(params)
                    .iter()
                    .map(|p| IrParameter {
                        name: self.file.str(p.name.name).to_string(),
                        ir_type: p
                            .type_ref
                            .map(|t| self.type_of_ref(t))
                            .unwrap_or(IrType::Any),
                        has_default: false,
                        is_continuation: false,
                    })
                    .collect(),
                body: self.convert_block(body),
                return_type: IrType::Any,
            },
            Expr::Block(bid) => IrExpression::Block {
                statements: self.convert_block(bid),
                ir_type,
            },
            Expr::Return { .. } | Expr::Throw { .. } | Expr::Break { .. } | Expr::Continue { .. } => {
                IrExpression::Const {
                    value: IrConstValue::Unit,
                    ir_type: IrType::Nothing,
                }
            }
            Expr::IsCheck { expr, type_ref, .. } => IrExpression::TypeOp {
                op: "INSTANCEOF",
                operand: Box::new(self.convert_expr(expr)),
                target_type: self.type_of_ref(type_ref),
            },
            Expr::AsCast { expr, type_ref, .. } => IrExpression::TypeOp {
                op: "CAST",
                operand: Box::new(self.convert_expr(expr)),
                target_type: self.type_of_ref(type_ref),
            },
            Expr::Parenthesized { inner, .. } => self.convert_expr(inner),
            Expr::TryCatch {
                try_block,
                finally_block,
                ..
            } => IrExpression::Block {
                statements: vec![IrStatement::TryCatch {
                    try_body: self.convert_block(try_block),
                    finally_body: finally_block
                        .map(|fb| self.convert_block(fb))
                        .unwrap_or_default(),
                }],
                ir_type,
            },
            Expr::AssignmentExpr { .. }
            | Expr::ObjectLiteral { .. }
            | Expr::CallableRef { .. }
            | Expr::AnonymousFun { .. } => IrExpression::Const {
                value: IrConstValue::Unit,
                ir_type,
            },
            Expr::Labeled { expr: inner, .. } => self.convert_expr(inner),
        }
    }
}
