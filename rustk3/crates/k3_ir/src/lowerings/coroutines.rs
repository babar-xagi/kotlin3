use crate::ir_types::{IrFile, IrFunction, IrParameter, IrStatement, IrType, IrExpression};

pub fn run_add_continuation_lowering(ir: &mut IrFile) {
    for f in &mut ir.functions {
        transform_fn(f, &mut ir.stats.continuation_functions);
    }
    for cls in &mut ir.classes {
        for m in &mut cls.methods {
            transform_fn(m, &mut ir.stats.continuation_functions);
        }
    }
}

fn transform_fn(f: &mut IrFunction, counter: &mut usize) {
    if !f.is_suspend || f.has_continuation {
        return;
    }
    f.has_continuation = true;
    f.params.push(IrParameter {
        name: "$continuation".to_string(),
        ir_type: IrType::Class("kotlin.coroutines.Continuation".to_string()),
        has_default: false,
        is_continuation: true,
    });
    f.suspension_points = count_suspends_in_stmts(&f.body);
    *counter += 1;
}

fn count_suspends_in_stmts(stmts: &[IrStatement]) -> usize {
    let mut count = 0usize;
    for s in stmts {
        match s {
            IrStatement::Var { initializer: Some(e), .. }
            | IrStatement::SetVar { value: e, .. }
            | IrStatement::Return { value: Some(e) }
            | IrStatement::Expr(e) => count += count_suspends_in_expr(e),
            IrStatement::While { condition, body } => {
                count += count_suspends_in_expr(condition) + count_suspends_in_stmts(body);
            }
            IrStatement::TryCatch {
                try_body,
                finally_body,
            } => {
                count += count_suspends_in_stmts(try_body) + count_suspends_in_stmts(finally_body);
            }
            _ => {}
        }
    }
    count
}

fn count_suspends_in_expr(expr: &IrExpression) -> usize {
    match expr {
        IrExpression::Call {
            receiver,
            args,
            is_suspend_call,
            callee,
            ..
        } => {
            let mut n = usize::from(*is_suspend_call || callee == "delay");
            if let Some(r) = receiver {
                n += count_suspends_in_expr(r);
            }
            for a in args {
                n += count_suspends_in_expr(a);
            }
            n
        }
        IrExpression::Block { statements, .. } => count_suspends_in_stmts(statements),
        IrExpression::When {
            subject, branches, ..
        } => {
            let mut n = subject.as_ref().map_or(0, |s| count_suspends_in_expr(s));
            for b in branches {
                if let Some(c) = &b.condition {
                    n += count_suspends_in_expr(c);
                }
                n += count_suspends_in_expr(&b.result);
            }
            n
        }
        _ => 0,
    }
}
