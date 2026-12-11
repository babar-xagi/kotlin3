use crate::ir_types::{IrExpression, IrFile, IrStatement};

pub fn run_function_inlining_lowering(ir: &mut IrFile) {
    for f in &mut ir.functions {
        count_inline_stmts(&f.body, &mut ir.stats.inlined_calls);
    }
    for cls in &mut ir.classes {
        for m in &mut cls.methods {
            count_inline_stmts(&m.body, &mut ir.stats.inlined_calls);
        }
    }
}

fn count_inline_stmts(stmts: &[IrStatement], count: &mut usize) {
    for s in stmts {
        match s {
            IrStatement::Var {
                initializer: Some(e),
                ..
            }
            | IrStatement::SetVar { value: e, .. }
            | IrStatement::Return { value: Some(e) }
            | IrStatement::Expr(e) => count_inline_expr(e, count),
            IrStatement::While { condition, body } => {
                count_inline_expr(condition, count);
                count_inline_stmts(body, count);
            }
            IrStatement::TryCatch {
                try_body,
                finally_body,
            } => {
                count_inline_stmts(try_body, count);
                count_inline_stmts(finally_body, count);
            }
            _ => {}
        }
    }
}

fn count_inline_expr(expr: &IrExpression, count: &mut usize) {
    match expr {
        IrExpression::Call {
            receiver,
            args,
            is_inline_candidate,
            ..
        } => {
            if *is_inline_candidate {
                *count += 1;
            }
            if let Some(r) = receiver {
                count_inline_expr(r, count);
            }
            for a in args {
                count_inline_expr(a, count);
            }
        }
        IrExpression::Block { statements, .. } => count_inline_stmts(statements, count),
        IrExpression::When {
            subject, branches, ..
        } => {
            if let Some(s) = subject {
                count_inline_expr(s, count);
            }
            for b in branches {
                if let Some(c) = &b.condition {
                    count_inline_expr(c, count);
                }
                count_inline_expr(&b.result, count);
            }
        }
        _ => {}
    }
}
