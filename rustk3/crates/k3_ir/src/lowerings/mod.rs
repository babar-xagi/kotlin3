pub mod coroutines;
pub mod default_args;
pub mod inlining;
pub mod value_classes;

use crate::ir_types::IrFile;

pub struct LoweringPipeline;

impl LoweringPipeline {
    pub fn run(ir: &mut IrFile) {
        coroutines::run_add_continuation_lowering(ir);
        default_args::run_default_argument_stub_lowering(ir);
        value_classes::run_value_class_lowering(ir);
        inlining::run_function_inlining_lowering(ir);
    }
}
