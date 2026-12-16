use crate::fast_hash::FastMap;
use crate::span::Span;
use crate::token::TokenKind;

/// Compact 8-byte UTF-8 slice handle pointing either into `KtFile::source`
/// (zero-copy) or into `AstPools::extra_str` (pool bit = 0x8000_0000).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextId {
    start: u32,
    len_and_flag: u32,
}

const POOL_FLAG: u32 = 0x8000_0000;
const LEN_MASK: u32 = 0x7FFF_FFFF;

impl TextId {
    pub const EMPTY: Self = Self {
        start: 0,
        len_and_flag: 0,
    };

    #[inline(always)]
    pub const fn from_source(start: u32, len: u32) -> Self {
        Self {
            start,
            len_and_flag: len & LEN_MASK,
        }
    }

    #[inline(always)]
    pub const fn from_pool(start: u32, len: u32) -> Self {
        Self {
            start,
            len_and_flag: (len & LEN_MASK) | POOL_FLAG,
        }
    }

    #[inline(always)]
    pub const fn is_pool(self) -> bool {
        (self.len_and_flag & POOL_FLAG) != 0
    }

    #[inline(always)]
    pub const fn range(self) -> (usize, usize) {
        (self.start as usize, (self.len_and_flag & LEN_MASK) as usize)
    }

    #[inline(always)]
    pub const fn is_empty(self) -> bool {
        (self.len_and_flag & LEN_MASK) == 0
    }
}

macro_rules! define_id {
    ($name:ident) => {
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name(pub u32);
    };
}

macro_rules! define_slice {
    ($name:ident) => {
        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub struct $name {
            pub start: u32,
            pub len: u32,
        }
        impl $name {
            pub const EMPTY: Self = Self { start: 0, len: 0 };
            #[inline(always)]
            pub const fn is_empty(self) -> bool {
                self.len == 0
            }
            #[inline(always)]
            pub const fn len(self) -> usize {
                self.len as usize
            }
        }
    };
}

define_id!(ExprId);
define_id!(TypeId);
define_id!(BlockId);
define_id!(DeclId);

define_slice!(IdentSlice);
define_slice!(ImportSlice);
define_slice!(ModSlice);
define_slice!(TypeSlice);
define_slice!(TypeParamSlice);
define_slice!(ParamSlice);
define_slice!(ArgSlice);
define_slice!(SuperSlice);
define_slice!(DeclSlice);
define_slice!(StmtSlice);
define_slice!(ExprSlice);
define_slice!(WhenEntrySlice);
define_slice!(WhenCondSlice);
define_slice!(TemplatePartSlice);
define_slice!(CatchSlice);
define_slice!(BlockSlice);
define_slice!(EnumEntrySlice);
define_slice!(SecondaryCtorSlice);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    pub name: TextId,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Modifier {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ImportDirective {
    pub path: IdentSlice,
    pub is_wildcard: bool,
    pub alias: Option<Ident>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TypeVariance {
    In,
    Out,
}

#[derive(Copy, Clone, Debug)]
pub enum TypeRef {
    Simple {
        name: Ident,
        type_args: TypeSlice,
        is_nullable: bool,
        span: Span,
    },
    Qualified {
        qualifier: TypeId,
        name: Ident,
        type_args: TypeSlice,
        is_nullable: bool,
        span: Span,
    },
    Function {
        receiver: Option<TypeId>,
        params: TypeSlice,
        return_type: TypeId,
        is_nullable: bool,
        span: Span,
    },
    Nullable {
        inner: TypeId,
        span: Span,
    },
    DefinitelyNotNull {
        inner: TypeId,
        span: Span,
    },
}

impl TypeRef {
    #[inline]
    pub const fn span(&self) -> Span {
        match *self {
            Self::Simple { span, .. }
            | Self::Qualified { span, .. }
            | Self::Function { span, .. }
            | Self::Nullable { span, .. }
            | Self::DefinitelyNotNull { span, .. } => span,
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct TypeParam {
    pub name: Ident,
    pub is_reified: bool,
    pub upper_bound: Option<TypeId>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct ValueParam {
    pub modifiers: ModSlice,
    pub is_val: bool,
    pub is_var: bool,
    pub is_vararg: bool,
    pub name: Ident,
    pub destructuring: IdentSlice,
    pub type_ref: Option<TypeId>,
    pub default_value: Option<ExprId>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct SuperTypeInvocation {
    pub type_ref: TypeId,
    pub args: Option<ArgSlice>,
    pub delegate_by: Option<ExprId>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct EnumEntry {
    pub name: Ident,
    pub args: ArgSlice,
    pub members: DeclSlice,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct SecondaryCtor {
    pub modifiers: ModSlice,
    pub params: ParamSlice,
    pub delegate_is_super: bool,
    pub delegate_args: Option<ArgSlice>,
    pub body: Option<BlockId>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct ValueArgument {
    pub name: Option<Ident>,
    pub is_spread: bool,
    pub value: ExprId,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClassKind {
    Class,
    Interface,
    Object,
    EnumClass,
    DataClass,
    AnnotationClass,
    ValueClass,
}

impl ClassKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Object => "object",
            Self::EnumClass => "enum class",
            Self::DataClass => "data class",
            Self::AnnotationClass => "annotation class",
            Self::ValueClass => "value class",
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct ClassDecl {
    pub modifiers: ModSlice,
    pub kind: ClassKind,
    pub name: Ident,
    pub type_params: TypeParamSlice,
    pub primary_ctor_params: ParamSlice,
    pub super_types: SuperSlice,
    pub enum_entries: EnumEntrySlice,
    pub init_blocks: BlockSlice,
    pub secondary_ctors: SecondaryCtorSlice,
    pub members: DeclSlice,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub enum FunctionBody {
    Block(BlockId),
    Expr(ExprId),
}

#[derive(Copy, Clone, Debug)]
pub struct FunctionDecl {
    pub modifiers: ModSlice,
    pub is_suspend: bool,
    pub is_inline: bool,
    pub type_params: TypeParamSlice,
    pub receiver_type: Option<TypeId>,
    pub name: Ident,
    pub params: ParamSlice,
    pub return_type: Option<TypeId>,
    pub body: Option<FunctionBody>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct PropertyDecl {
    pub modifiers: ModSlice,
    pub is_var: bool,
    pub type_params: TypeParamSlice,
    pub receiver_type: Option<TypeId>,
    pub name: Ident,
    pub destructuring_names: IdentSlice,
    pub type_ref: Option<TypeId>,
    pub initializer: Option<ExprId>,
    pub delegate: Option<ExprId>,
    pub getter: Option<FunctionBody>,
    pub setter_param: Option<Ident>,
    pub setter: Option<FunctionBody>,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct TypeAliasDecl {
    pub modifiers: ModSlice,
    pub name: Ident,
    pub type_params: TypeParamSlice,
    pub target: TypeId,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub enum Declaration {
    Function(FunctionDecl),
    Property(PropertyDecl),
    Class(ClassDecl),
    TypeAlias(TypeAliasDecl),
}

impl Declaration {
    #[inline]
    pub const fn span(&self) -> Span {
        match self {
            Self::Function(d) => d.span,
            Self::Property(d) => d.span,
            Self::Class(d) => d.span,
            Self::TypeAlias(d) => d.span,
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Block {
    pub statements: StmtSlice,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub enum Statement {
    Declaration(DeclId),
    Expr(ExprId),
    Assignment {
        target: ExprId,
        op: TokenKind,
        value: ExprId,
        span: Span,
    },
    For {
        label: Option<Ident>,
        variable: Ident,
        destructuring_names: IdentSlice,
        iterable: ExprId,
        body: ExprId,
        span: Span,
    },
    While {
        label: Option<Ident>,
        condition: ExprId,
        body: ExprId,
        span: Span,
    },
    DoWhile {
        label: Option<Ident>,
        body: ExprId,
        condition: ExprId,
        span: Span,
    },
}

#[derive(Copy, Clone, Debug)]
pub enum StringTemplatePart {
    Literal(TextId),
    Expr(ExprId),
}

#[derive(Copy, Clone, Debug)]
pub enum WhenCondition {
    Expr(ExprId),
    Is { negated: bool, type_ref: TypeId },
    In { negated: bool, range: ExprId },
}

#[derive(Copy, Clone, Debug)]
pub struct WhenEntry {
    pub conditions: WhenCondSlice,
    pub is_else: bool,
    pub body: ExprId,
    pub span: Span,
}

#[derive(Copy, Clone, Debug)]
pub struct CatchClause {
    pub param_name: Ident,
    pub param_type: TypeId,
    pub block: BlockId,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    NotEq,
    RefEq,
    RefNotEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    And,
    Or,
    RangeTo,
    RangeUntil,
    Elvis,
    In,
    NotIn,
}

impl BinaryOp {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Add => "plus",
            Self::Sub => "minus",
            Self::Mul => "times",
            Self::Div => "div",
            Self::Mod => "rem",
            Self::Eq => "equals",
            Self::NotEq => "notEquals",
            Self::RefEq => "refEquals",
            Self::RefNotEq => "refNotEquals",
            Self::Lt => "lt",
            Self::Gt => "gt",
            Self::LtEq => "lte",
            Self::GtEq => "gte",
            Self::And => "and",
            Self::Or => "or",
            Self::RangeTo => "rangeTo",
            Self::RangeUntil => "rangeUntil",
            Self::Elvis => "elvis",
            Self::In => "contains",
            Self::NotIn => "notContains",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Pos,
    Not,
    PreInc,
    PreDec,
    PostInc,
    PostDec,
    NotNull,
}

#[derive(Copy, Clone, Debug)]
pub enum Expr {
    IntLit {
        raw: TextId,
        value: i64,
        span: Span,
    },
    FloatLit {
        raw: TextId,
        value: f64,
        span: Span,
    },
    BoolLit {
        value: bool,
        span: Span,
    },
    CharLit {
        value: u32,
        span: Span,
    },
    StringLit {
        value: TextId,
        span: Span,
    },
    StringTemplate {
        parts: TemplatePartSlice,
        span: Span,
    },
    NullLit {
        span: Span,
    },
    Ident(Ident),
    This {
        label: Option<Ident>,
        span: Span,
    },
    Super {
        label: Option<Ident>,
        span: Span,
    },
    Binary {
        left: ExprId,
        op: BinaryOp,
        right: ExprId,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        operand: ExprId,
        span: Span,
    },
    Call {
        callee: ExprId,
        type_args: TypeSlice,
        args: ArgSlice,
        trailing_lambda: Option<ExprId>,
        span: Span,
    },
    MemberAccess {
        receiver: ExprId,
        member: Ident,
        is_safe: bool,
        span: Span,
    },
    IndexAccess {
        receiver: ExprId,
        indices: ExprSlice,
        span: Span,
    },
    If {
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        span: Span,
    },
    When {
        subject: Option<ExprId>,
        subject_var: Option<Ident>,
        entries: WhenEntrySlice,
        span: Span,
    },
    Lambda {
        params: ParamSlice,
        body: BlockId,
        span: Span,
    },
    Block(BlockId),
    Return {
        label: Option<Ident>,
        value: Option<ExprId>,
        span: Span,
    },
    Throw {
        value: ExprId,
        span: Span,
    },
    Break {
        label: Option<Ident>,
        span: Span,
    },
    Continue {
        label: Option<Ident>,
        span: Span,
    },
    IsCheck {
        expr: ExprId,
        negated: bool,
        type_ref: TypeId,
        span: Span,
    },
    AsCast {
        expr: ExprId,
        is_safe: bool,
        type_ref: TypeId,
        span: Span,
    },
    Parenthesized {
        inner: ExprId,
        span: Span,
    },
    TryCatch {
        try_block: BlockId,
        catch_clauses: CatchSlice,
        finally_block: Option<BlockId>,
        span: Span,
    },
    AssignmentExpr {
        target: ExprId,
        op: TokenKind,
        value: ExprId,
        span: Span,
    },
    ObjectLiteral {
        super_types: SuperSlice,
        init_blocks: BlockSlice,
        members: DeclSlice,
        span: Span,
    },
    CallableRef {
        receiver_type: Option<TypeId>,
        receiver_expr: Option<ExprId>,
        member: Ident,
        is_class_ref: bool,
        span: Span,
    },
    Labeled {
        label: Ident,
        expr: ExprId,
        span: Span,
    },
    AnonymousFun {
        receiver_type: Option<TypeId>,
        params: ParamSlice,
        return_type: Option<TypeId>,
        body: FunctionBody,
        span: Span,
    },
}

impl Expr {
    #[inline]
    pub fn span(&self, file: &KtFile<'_>) -> Span {
        match *self {
            Self::IntLit { span, .. }
            | Self::FloatLit { span, .. }
            | Self::BoolLit { span, .. }
            | Self::CharLit { span, .. }
            | Self::StringLit { span, .. }
            | Self::StringTemplate { span, .. }
            | Self::NullLit { span }
            | Self::This { span, .. }
            | Self::Super { span, .. }
            | Self::Binary { span, .. }
            | Self::Unary { span, .. }
            | Self::Call { span, .. }
            | Self::MemberAccess { span, .. }
            | Self::IndexAccess { span, .. }
            | Self::If { span, .. }
            | Self::When { span, .. }
            | Self::Lambda { span, .. }
            | Self::Return { span, .. }
            | Self::Throw { span, .. }
            | Self::Break { span, .. }
            | Self::Continue { span, .. }
            | Self::IsCheck { span, .. }
            | Self::AsCast { span, .. }
            | Self::Parenthesized { span, .. }
            | Self::TryCatch { span, .. }
            | Self::AssignmentExpr { span, .. }
            | Self::ObjectLiteral { span, .. }
            | Self::CallableRef { span, .. }
            | Self::Labeled { span, .. }
            | Self::AnonymousFun { span, .. } => span,
            Self::Ident(id) => id.span,
            Self::Block(bid) => file.block(bid).span,
        }
    }
}

#[derive(Default)]
pub struct AstPools {
    pub extra_str: String,
    pub idents: Vec<Ident>,
    pub imports: Vec<ImportDirective>,
    pub modifiers: Vec<Modifier>,
    pub types: Vec<TypeRef>,
    pub type_projections: FastMap<TypeId, TypeVariance>,
    pub type_ids: Vec<TypeId>,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<ValueParam>,
    pub args: Vec<ValueArgument>,
    pub supers: Vec<SuperTypeInvocation>,
    pub decls: Vec<Declaration>,
    pub decl_ids: Vec<DeclId>,
    pub blocks: Vec<Block>,
    pub stmts: Vec<Statement>,
    pub exprs: Vec<Expr>,
    pub expr_ids: Vec<ExprId>,
    pub when_entries: Vec<WhenEntry>,
    pub when_conds: Vec<WhenCondition>,
    pub template_parts: Vec<StringTemplatePart>,
    pub catch_clauses: Vec<CatchClause>,
    pub block_ids: Vec<BlockId>,
    pub enum_entries: Vec<EnumEntry>,
    pub secondary_ctors: Vec<SecondaryCtor>,
}

pub struct KtFile<'src> {
    pub source: &'src str,
    pub package_name: TextId,
    pub jvm_name: Option<TextId>,
    pub package_segments: IdentSlice,
    pub imports: ImportSlice,
    pub declarations: DeclSlice,
    pub span: Span,
    pub pools: AstPools,
}

impl<'src> KtFile<'src> {
    #[inline(always)]
    pub fn str(&self, id: TextId) -> &str {
        let (s, l) = id.range();
        if id.is_pool() {
            &self.pools.extra_str[s..s + l]
        } else {
            &self.source[s..s + l]
        }
    }

    #[inline(always)]
    pub fn expr(&self, id: ExprId) -> &Expr {
        &self.pools.exprs[id.0 as usize]
    }

    #[inline(always)]
    pub fn type_ref(&self, id: TypeId) -> &TypeRef {
        &self.pools.types[id.0 as usize]
    }

    #[inline(always)]
    pub fn block(&self, id: BlockId) -> &Block {
        &self.pools.blocks[id.0 as usize]
    }

    #[inline(always)]
    pub fn decl(&self, id: DeclId) -> &Declaration {
        &self.pools.decls[id.0 as usize]
    }

    #[inline(always)]
    pub fn idents(&self, s: IdentSlice) -> &[Ident] {
        &self.pools.idents[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn imports(&self, s: ImportSlice) -> &[ImportDirective] {
        &self.pools.imports[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn modifiers(&self, s: ModSlice) -> &[Modifier] {
        &self.pools.modifiers[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn type_ids(&self, s: TypeSlice) -> &[TypeId] {
        &self.pools.type_ids[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn type_params(&self, s: TypeParamSlice) -> &[TypeParam] {
        &self.pools.type_params[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn params(&self, s: ParamSlice) -> &[ValueParam] {
        &self.pools.params[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn args(&self, s: ArgSlice) -> &[ValueArgument] {
        &self.pools.args[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn supers(&self, s: SuperSlice) -> &[SuperTypeInvocation] {
        &self.pools.supers[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn decl_ids(&self, s: DeclSlice) -> &[DeclId] {
        &self.pools.decl_ids[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn stmts(&self, s: StmtSlice) -> &[Statement] {
        &self.pools.stmts[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn expr_ids(&self, s: ExprSlice) -> &[ExprId] {
        &self.pools.expr_ids[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn when_entries(&self, s: WhenEntrySlice) -> &[WhenEntry] {
        &self.pools.when_entries[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn when_conds(&self, s: WhenCondSlice) -> &[WhenCondition] {
        &self.pools.when_conds[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn template_parts(&self, s: TemplatePartSlice) -> &[StringTemplatePart] {
        &self.pools.template_parts[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn catch_clauses(&self, s: CatchSlice) -> &[CatchClause] {
        &self.pools.catch_clauses[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn block_ids(&self, s: BlockSlice) -> &[BlockId] {
        &self.pools.block_ids[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn enum_entries(&self, s: EnumEntrySlice) -> &[EnumEntry] {
        &self.pools.enum_entries[s.start as usize..(s.start + s.len) as usize]
    }

    #[inline(always)]
    pub fn secondary_ctors(&self, s: SecondaryCtorSlice) -> &[SecondaryCtor] {
        &self.pools.secondary_ctors[s.start as usize..(s.start + s.len) as usize]
    }
}
