#![forbid(unsafe_code)]

pub mod cone_types;
pub mod dfa;
pub mod diagnostics;
pub mod resolution;
pub mod symbols;

pub use cone_types::ConeKotlinType;
pub use diagnostics::{DiagnosticBag, FirDiagnostic, Severity};
pub use resolution::{FirModule, FirResolver};
pub use symbols::{ClassSymbol, FirResolvePhase, FunctionSymbol, Mutability, ScopeId, VariableSymbol};
