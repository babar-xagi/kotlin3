use crate::ir_types::IrFile;
use k3_syntax::ast::ClassKind;

pub fn run_value_class_lowering(ir: &mut IrFile) {
    for cls in &mut ir.classes {
        if cls.kind == ClassKind::ValueClass && !cls.is_value_unboxed {
            if let Some(first_prop) = cls.properties.first() {
                cls.is_value_unboxed = true;
                cls.underlying_type = Some(first_prop.ir_type.clone());
                ir.stats.value_classes_unboxed += 1;
            }
        }
    }
}
