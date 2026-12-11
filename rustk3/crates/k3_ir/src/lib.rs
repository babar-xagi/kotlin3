#![forbid(unsafe_code)]

pub mod fir2ir;
pub mod ir_types;
pub mod lowerings;

pub use fir2ir::Fir2IrConverter;
pub use ir_types::{format_ir_file, IrClass, IrConstValue, IrExpression, IrFile, IrFunction, IrLoweredStats, IrProperty, IrStatement, IrType};
pub use lowerings::LoweringPipeline;

#[cfg(test)]
mod tests {
    use super::*;
    use k3_fir::FirResolver;
    use k3_syntax::Parser;

    #[test]
    fn lower_suspend_and_default_args() {
        let src = r#"
            value class UserId(val id: Int)
            suspend fun greet(name: String = "world"): String = "Hi $name"
            fun main() {
                val items = listOf(1, 2, 3)
                val doubled = items.map { it }
                println(doubled)
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "test.kt").resolve();
        let mut ir = Fir2IrConverter::new(&file, &fir).convert();
        LoweringPipeline::run(&mut ir);
        assert!(ir.functions.iter().any(|f| f.name == "greet$default"));
        assert_eq!(ir.stats.continuation_functions, 1);
        assert_eq!(ir.stats.default_stubs_generated, 1);
        assert_eq!(ir.stats.value_classes_unboxed, 1);
        assert_eq!(ir.stats.inlined_calls, 1);
    }

    #[test]
    fn format_ir_contains_lowerings() {
        let src = r#"
            package demo
            fun add(a: Int, b: Int): Int = a + b
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "demo.kt").resolve();
        let mut ir = Fir2IrConverter::new(&file, &fir).convert();
        LoweringPipeline::run(&mut ir);
        let text = format_ir_file(&ir);
        assert!(text.contains("FILE fqName:demo"));
        assert!(text.contains("FUN name:add"));
        assert!(text.contains("LOWERINGS"));
    }

    #[test]
    fn convert_if_and_string_template_to_ir() {
        let src = r#"
            fun msg(x: Int): String = if (x > 0) "pos:$x" else "neg"
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "m.kt").resolve();
        let ir = Fir2IrConverter::new(&file, &fir).convert();
        assert_eq!(ir.functions.len(), 1);
        match &ir.functions[0].body[0] {
            IrStatement::Return { value: Some(IrExpression::When { branches, .. }) } => {
                assert_eq!(branches.len(), 2);
            }
            other => panic!("expected lowered when expression, got {other:?}"),
        }
    }
}
