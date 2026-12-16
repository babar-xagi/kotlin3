#![forbid(unsafe_code)]

pub mod bytecode;
pub mod classfile;
pub mod codegen;
pub mod jar;

pub use codegen::{CodegenError, JvmModule, JvmSource, compile_modules, compile_modules_with_java, compile_to_jar};

#[cfg(test)]
mod tests {
    use super::*;
    use k3_fir::FirResolver;
    use k3_syntax::Parser;

    #[test]
    fn compile_hello_world_to_valid_jar() {
        let src = r#"
            fun main() {
                println("hello from rustk3 jvm")
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "Main.kt").resolve();
        let jar = compile_to_jar(&file, &fir, None).unwrap();
        assert_eq!(&jar[0..4], b"PK\x03\x04");
        assert!(jar.windows(8).any(|w| w == b"MANIFEST"));
    }

    #[test]
    fn compile_example_02_control_flow() {
        let src = include_str!("../../../../examples/02_control_flow/main.kt");
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "main.kt").resolve();
        let jar = compile_to_jar(&file, &fir, None).unwrap();
        assert!(jar.len() > 200);
    }

    #[test]
    fn compile_example_03_classes_and_interfaces() {
        let src = include_str!("../../../../examples/03_classes_and_interfaces/main.kt");
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "main.kt").resolve();
        let jar = compile_to_jar(&file, &fir, None).unwrap();
        assert!(jar.len() > 400);
    }

    #[test]
    fn compile_example_04_lambdas_and_collections() {
        let src = include_str!("../../../../examples/04_lambdas_and_collections/main.kt");
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        let fir = FirResolver::new(&file, "main.kt").resolve();
        let jar = compile_to_jar(&file, &fir, None).unwrap();
        assert!(jar.len() > 300);
    }
}
