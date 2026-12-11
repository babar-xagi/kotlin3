use crate::ir_types::{IrFile, IrFunction, IrParameter, IrType};

pub fn run_default_argument_stub_lowering(ir: &mut IrFile) {
    let mut stubs = Vec::new();
    for f in &ir.functions {
        if f.params.iter().any(|p| p.has_default) && !f.is_default_stub {
            let mut stub_params = f.params.clone();
            stub_params.push(IrParameter {
                name: "$mask".to_string(),
                ir_type: IrType::Int,
                has_default: false,
                is_continuation: false,
            });
            stub_params.push(IrParameter {
                name: "$handler".to_string(),
                ir_type: IrType::Nullable(Box::new(IrType::Any)),
                has_default: false,
                is_continuation: false,
            });
            stubs.push(IrFunction {
                name: format!("{}$default", f.name),
                params: stub_params,
                return_type: f.return_type.clone(),
                body: Vec::new(),
                is_suspend: f.is_suspend,
                is_inline: false,
                has_continuation: f.has_continuation,
                suspension_points: 0,
                is_default_stub: true,
            });
            ir.stats.default_stubs_generated += 1;
        }
    }
    ir.functions.extend(stubs);
}
