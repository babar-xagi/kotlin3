use crate::cone_types::ConeKotlinType;
use k3_syntax::fast_hash::FastMap;
use k3_syntax::ast::ClassKind;
use k3_syntax::Span;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FirResolvePhase {
    RawFir,
    Imports,
    Types,
    Status,
    BodyResolve,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mutability {
    Val,
    Var,
}

#[derive(Clone, Debug)]
pub struct VariableSymbol {
    pub name: String,
    pub var_type: ConeKotlinType,
    pub mutability: Mutability,
    pub span: Span,
    pub is_parameter: bool,
}

#[derive(Clone, Debug)]
pub struct FunctionSymbol {
    pub name: String,
    pub receiver_type: Option<ConeKotlinType>,
    pub param_names: Vec<String>,
    pub param_types: Vec<ConeKotlinType>,
    pub return_type: ConeKotlinType,
    pub is_suspend: bool,
    pub is_inline: bool,
    pub is_abstract: bool,
    pub is_override: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ClassSymbol {
    pub name: String,
    pub kind: ClassKind,
    pub super_types: Vec<String>,
    pub primary_ctor_params: Vec<VariableSymbol>,
    pub methods: Vec<FunctionSymbol>,
    pub properties: Vec<VariableSymbol>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScopeId(pub usize);

#[derive(Default, Clone, Debug)]
pub struct Scope {
    pub parent: Option<ScopeId>,
    pub variables: FastMap<String, VariableSymbol>,
    pub functions: FastMap<String, Vec<FunctionSymbol>>,
    pub classes: FastMap<String, ClassSymbol>,
}

impl Scope {
    pub fn with_parent(parent: ScopeId) -> Self {
        Self {
            parent: Some(parent),
            variables: FastMap::default(),
            functions: FastMap::default(),
            classes: FastMap::default(),
        }
    }

    pub fn define_var(&mut self, sym: VariableSymbol) {
        self.variables.insert(sym.name.clone(), sym);
    }

    pub fn define_fun(&mut self, sym: FunctionSymbol) {
        self.functions
            .entry(sym.name.clone())
            .or_default()
            .push(sym);
    }

    pub fn define_class(&mut self, sym: ClassSymbol) {
        self.classes.insert(sym.name.clone(), sym);
    }
}
