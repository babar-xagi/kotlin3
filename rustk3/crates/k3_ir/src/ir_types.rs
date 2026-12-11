use k3_fir::ConeKotlinType;
use k3_syntax::ast::ClassKind;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IrType {
    Unit,
    Boolean,
    Int,
    Long,
    Float,
    Double,
    Char,
    String,
    Any,
    Nothing,
    Class(std::string::String),
    Nullable(Box<IrType>),
    Array(Box<IrType>),
    Function,
}

impl IrType {
    pub fn from_cone(cone: &ConeKotlinType) -> Self {
        match cone {
            ConeKotlinType::Unit => Self::Unit,
            ConeKotlinType::Boolean => Self::Boolean,
            ConeKotlinType::Byte | ConeKotlinType::Short | ConeKotlinType::Int => Self::Int,
            ConeKotlinType::Long => Self::Long,
            ConeKotlinType::Float => Self::Float,
            ConeKotlinType::Double => Self::Double,
            ConeKotlinType::Char => Self::Char,
            ConeKotlinType::String => Self::String,
            ConeKotlinType::Any | ConeKotlinType::Number | ConeKotlinType::Error | ConeKotlinType::TypeVar(_) => {
                Self::Any
            }
            ConeKotlinType::Nothing => Self::Nothing,
            ConeKotlinType::Class { name, .. } => Self::Class(name.clone()),
            ConeKotlinType::Nullable(inner) => Self::Nullable(Box::new(Self::from_cone(inner))),
            ConeKotlinType::Array(inner) => Self::Array(Box::new(Self::from_cone(inner))),
            ConeKotlinType::Function { .. } => Self::Function,
        }
    }
}

impl fmt::Display for IrType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => write!(f, "kotlin.Unit"),
            Self::Boolean => write!(f, "kotlin.Boolean"),
            Self::Int => write!(f, "kotlin.Int"),
            Self::Long => write!(f, "kotlin.Long"),
            Self::Float => write!(f, "kotlin.Float"),
            Self::Double => write!(f, "kotlin.Double"),
            Self::Char => write!(f, "kotlin.Char"),
            Self::String => write!(f, "kotlin.String"),
            Self::Any => write!(f, "kotlin.Any"),
            Self::Nothing => write!(f, "kotlin.Nothing"),
            Self::Class(name) => write!(f, "{name}"),
            Self::Nullable(inner) => write!(f, "{inner}?"),
            Self::Array(inner) => write!(f, "kotlin.Array<{inner}>"),
            Self::Function => write!(f, "kotlin.Function"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum IrConstValue {
    Int(i64),
    Double(f64),
    Boolean(bool),
    Char(u32),
    String(String),
    Null,
    Unit,
}

#[derive(Clone, Debug)]
pub struct IrParameter {
    pub name: String,
    pub ir_type: IrType,
    pub has_default: bool,
    pub is_continuation: bool,
}

#[derive(Clone, Debug)]
pub struct IrBranch {
    pub condition: Option<IrExpression>,
    pub result: IrExpression,
}

#[derive(Clone, Debug)]
pub enum IrExpression {
    Const {
        value: IrConstValue,
        ir_type: IrType,
    },
    GetVar {
        name: String,
        ir_type: IrType,
    },
    Call {
        callee: String,
        receiver: Option<Box<IrExpression>>,
        args: Vec<IrExpression>,
        ir_type: IrType,
        is_suspend_call: bool,
        is_inline_candidate: bool,
    },
    StringConcat {
        parts: Vec<IrExpression>,
    },
    When {
        subject: Option<Box<IrExpression>>,
        branches: Vec<IrBranch>,
        ir_type: IrType,
    },
    Block {
        statements: Vec<IrStatement>,
        ir_type: IrType,
    },
    FunctionExpr {
        params: Vec<IrParameter>,
        body: Vec<IrStatement>,
        return_type: IrType,
    },
    TypeOp {
        op: &'static str,
        operand: Box<IrExpression>,
        target_type: IrType,
    },
}

impl IrExpression {
    pub fn ir_type(&self) -> &IrType {
        match self {
            Self::Const { ir_type, .. }
            | Self::GetVar { ir_type, .. }
            | Self::Call { ir_type, .. }
            | Self::When { ir_type, .. }
            | Self::Block { ir_type, .. } => ir_type,
            Self::StringConcat { .. } => &IrType::String,
            Self::FunctionExpr { .. } => &IrType::Function,
            Self::TypeOp { op, target_type, .. } => {
                if *op == "INSTANCEOF" {
                    &IrType::Boolean
                } else {
                    target_type
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum IrStatement {
    Var {
        name: String,
        is_mutable: bool,
        ir_type: IrType,
        initializer: Option<IrExpression>,
    },
    SetVar {
        name: String,
        value: IrExpression,
    },
    Return {
        value: Option<IrExpression>,
    },
    Expr(IrExpression),
    While {
        condition: IrExpression,
        body: Vec<IrStatement>,
    },
    TryCatch {
        try_body: Vec<IrStatement>,
        finally_body: Vec<IrStatement>,
    },
}

#[derive(Clone, Debug)]
pub struct IrFunction {
    pub name: String,
    pub params: Vec<IrParameter>,
    pub return_type: IrType,
    pub body: Vec<IrStatement>,
    pub is_suspend: bool,
    pub is_inline: bool,
    pub has_continuation: bool,
    pub suspension_points: usize,
    pub is_default_stub: bool,
}

#[derive(Clone, Debug)]
pub struct IrProperty {
    pub name: String,
    pub is_mutable: bool,
    pub ir_type: IrType,
    pub initializer: Option<IrExpression>,
}

#[derive(Clone, Debug)]
pub struct IrClass {
    pub name: String,
    pub kind: ClassKind,
    pub is_value_unboxed: bool,
    pub underlying_type: Option<IrType>,
    pub methods: Vec<IrFunction>,
    pub properties: Vec<IrProperty>,
}

#[derive(Clone, Debug, Default)]
pub struct IrLoweredStats {
    pub continuation_functions: usize,
    pub default_stubs_generated: usize,
    pub inlined_calls: usize,
    pub value_classes_unboxed: usize,
}

#[derive(Clone, Debug)]
pub struct IrFile {
    pub package_name: String,
    pub file_name: String,
    pub functions: Vec<IrFunction>,
    pub properties: Vec<IrProperty>,
    pub classes: Vec<IrClass>,
    pub stats: IrLoweredStats,
}

pub fn format_ir_file(ir: &IrFile) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "FILE fqName:{} fileName:{}", ir.package_name, ir.file_name);
    for p in &ir.properties {
        let _ = writeln!(
            out,
            "  PROPERTY name:{} type:{} var:{}",
            p.name, p.ir_type, p.is_mutable
        );
    }
    for cls in &ir.classes {
        let _ = writeln!(
            out,
            "  CLASS {} name:{}{}",
            cls.kind.label().to_uppercase(),
            cls.name,
            if cls.is_value_unboxed { " [unboxed]" } else { "" }
        );
        for m in &cls.methods {
            let _ = writeln!(out, "    FUN name:{} -> {}", m.name, m.return_type);
        }
    }
    for f in &ir.functions {
        let mut flags = String::new();
        if f.is_suspend {
            flags.push_str(" suspend");
        }
        if f.is_inline {
            flags.push_str(" inline");
        }
        if f.has_continuation {
            flags.push_str(" [cont]");
        }
        if f.is_default_stub {
            flags.push_str(" [default-stub]");
        }
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{}:{}", p.name, p.ir_type))
            .collect();
        let _ = writeln!(
            out,
            "  FUN{flags} name:{} ({}) -> {}",
            f.name,
            params.join(", "),
            f.return_type
        );
    }
    let _ = writeln!(
        out,
        "LOWERINGS continuations={} default_stubs={} inlined={} value_unboxed={}",
        ir.stats.continuation_functions,
        ir.stats.default_stubs_generated,
        ir.stats.inlined_calls,
        ir.stats.value_classes_unboxed
    );
    out
}
