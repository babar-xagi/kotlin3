use crate::ast::*;
use crate::lexer::{Lexer, Token};
use crate::span::Span;
use crate::token::TokenKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ParseError at {}..{}: {}",
            self.span.start, self.span.end, self.message
        )
    }
}

impl std::error::Error for ParseError {}

pub struct Parser<'src> {
    source: &'src str,
    tokens: Vec<Token<'src>>,
    cursor: usize,
    paren_depth: u32,
    pools: AstPools,
    // Watermark-backed scratch stacks so nested recursive calls avoid heap Vec allocs.
    ident_scratch: Vec<Ident>,
    import_scratch: Vec<ImportDirective>,
    mod_scratch: Vec<Modifier>,
    type_id_scratch: Vec<TypeId>,
    type_param_scratch: Vec<TypeParam>,
    param_scratch: Vec<ValueParam>,
    arg_scratch: Vec<ValueArgument>,
    super_scratch: Vec<SuperTypeInvocation>,
    decl_id_scratch: Vec<DeclId>,
    stmt_scratch: Vec<Statement>,
    expr_id_scratch: Vec<ExprId>,
    when_entry_scratch: Vec<WhenEntry>,
    when_cond_scratch: Vec<WhenCondition>,
    template_scratch: Vec<StringTemplatePart>,
    catch_scratch: Vec<CatchClause>,
    block_id_scratch: Vec<BlockId>,
    enum_entry_scratch: Vec<EnumEntry>,
    secondary_ctor_scratch: Vec<SecondaryCtor>,
}

impl<'src> Parser<'src> {
    pub fn from_source(source: &'src str) -> Result<Self, ParseError> {
        let mut lexer = Lexer::new(source);
        let tokens = lexer.tokenize().map_err(|e| ParseError {
            message: format!("Lex error near '{}'", e.text),
            span: e.span,
        })?;
        Ok(Self::new(source, tokens))
    }

    pub fn new(source: &'src str, tokens: Vec<Token<'src>>) -> Self {
        let est = (tokens.len() / 3).max(8);
        Self {
            source,
            tokens,
            cursor: 0,
            paren_depth: 0,
            pools: AstPools {
                exprs: Vec::with_capacity(est),
                stmts: Vec::with_capacity(est / 2),
                idents: Vec::with_capacity(est / 2),
                ..Default::default()
            },
            ident_scratch: Vec::with_capacity(16),
            import_scratch: Vec::with_capacity(16),
            mod_scratch: Vec::with_capacity(8),
            type_id_scratch: Vec::with_capacity(8),
            type_param_scratch: Vec::with_capacity(8),
            param_scratch: Vec::with_capacity(16),
            arg_scratch: Vec::with_capacity(16),
            super_scratch: Vec::with_capacity(4),
            decl_id_scratch: Vec::with_capacity(32),
            stmt_scratch: Vec::with_capacity(32),
            expr_id_scratch: Vec::with_capacity(8),
            when_entry_scratch: Vec::with_capacity(16),
            when_cond_scratch: Vec::with_capacity(8),
            template_scratch: Vec::with_capacity(8),
            catch_scratch: Vec::with_capacity(4),
            block_id_scratch: Vec::with_capacity(4),
            enum_entry_scratch: Vec::with_capacity(8),
            secondary_ctor_scratch: Vec::with_capacity(4),
        }
    }

    #[inline(always)]
    fn is_at_end(&self) -> bool {
        self.cursor >= self.tokens.len()
    }

    #[inline(always)]
    fn peek(&self) -> Option<&Token<'src>> {
        self.tokens.get(self.cursor)
    }

    #[inline(always)]
    fn peek_at(&self, offset: usize) -> Option<&Token<'src>> {
        self.tokens.get(self.cursor + offset)
    }

    #[inline(always)]
    fn peek_kind(&self) -> Option<TokenKind> {
        self.tokens.get(self.cursor).map(|t| t.kind)
    }

    #[inline(always)]
    fn check(&self, kind: TokenKind) -> bool {
        self.peek_kind() == Some(kind)
    }

    #[inline(always)]
    fn advance(&mut self) -> Token<'src> {
        let tok = self.tokens[self.cursor];
        self.cursor += 1;
        tok
    }

    #[inline]
    fn match_token(&mut self, kind: TokenKind) -> bool {
        if self.check(kind) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    fn current_span(&self) -> Span {
        if let Some(tok) = self.peek() {
            tok.span
        } else if let Some(last) = self.tokens.last() {
            Span::new(last.span.end, last.span.end)
        } else {
            Span::empty(0)
        }
    }

    fn expect(&mut self, kind: TokenKind, message: &str) -> Result<Token<'src>, ParseError> {
        if let Some(tok) = self.peek().copied() {
            if tok.kind == kind {
                self.cursor += 1;
                return Ok(tok);
            }
            return Err(ParseError {
                message: format!("{message}, got '{}'", tok.text),
                span: tok.span,
            });
        }
        Err(ParseError {
            message: format!("{message}, got EOF"),
            span: self.current_span(),
        })
    }

    #[inline]
    fn skip_semicolons(&mut self) {
        while self.match_token(TokenKind::Semicolon) {}
    }

    #[inline]
    fn has_newline_between(&self, prev_end: u32, next_start: u32) -> bool {
        let s = (prev_end as usize).min(self.source.len());
        let e = (next_start as usize).min(self.source.len());
        s <= e && self.source.as_bytes()[s..e].contains(&b'\n')
    }

    #[inline]
    fn text_from_tok_slice(&self, span: Span) -> TextId {
        TextId::from_source(span.start, span.end - span.start)
    }

    fn unescape_kotlin_str(&mut self, raw: &'src str, span: Span) -> TextId {
        if !raw.contains('\\') {
            return TextId::from_source(span.start, span.end - span.start);
        }
        let start = self.pools.extra_str.len() as u32;
        let bytes = raw.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 1;
                match bytes[i] {
                    b'n' => self.pools.extra_str.push('\n'),
                    b'r' => self.pools.extra_str.push('\r'),
                    b't' => self.pools.extra_str.push('\t'),
                    b'b' => self.pools.extra_str.push('\x08'),
                    b'\\' => self.pools.extra_str.push('\\'),
                    b'"' => self.pools.extra_str.push('"'),
                    b'\'' => self.pools.extra_str.push('\''),
                    b'$' => self.pools.extra_str.push('$'),
                    b'u' if i + 4 < bytes.len() => {
                        if let Ok(code) = u32::from_str_radix(&raw[i + 1..i + 5], 16)
                            && let Some(ch) = char::from_u32(code)
                        {
                            self.pools.extra_str.push(ch);
                            i += 4;
                        } else {
                            self.pools.extra_str.push('u');
                        }
                    }
                    other => self.pools.extra_str.push(other as char),
                }
                i += 1;
            } else {
                let ch = raw[i..].chars().next().unwrap();
                self.pools.extra_str.push(ch);
                i += ch.len_utf8();
            }
        }
        let len = (self.pools.extra_str.len() as u32) - start;
        TextId::from_pool(start, len)
    }

    #[inline]
    fn alloc_expr(&mut self, expr: Expr) -> ExprId {
        let id = ExprId(self.pools.exprs.len() as u32);
        self.pools.exprs.push(expr);
        id
    }

    #[inline]
    fn alloc_type(&mut self, ty: TypeRef) -> TypeId {
        let id = TypeId(self.pools.types.len() as u32);
        self.pools.types.push(ty);
        id
    }

    #[inline]
    fn alloc_block(&mut self, block: Block) -> BlockId {
        let id = BlockId(self.pools.blocks.len() as u32);
        self.pools.blocks.push(block);
        id
    }

    #[inline]
    fn alloc_decl(&mut self, decl: Declaration) -> DeclId {
        let id = DeclId(self.pools.decls.len() as u32);
        self.pools.decls.push(decl);
        id
    }

    fn commit_idents(&mut self, mark: usize) -> IdentSlice {
        let start = self.pools.idents.len() as u32;
        let len = (self.ident_scratch.len() - mark) as u32;
        self.pools.idents.extend(self.ident_scratch.drain(mark..));
        IdentSlice { start, len }
    }

    fn commit_imports(&mut self, mark: usize) -> ImportSlice {
        let start = self.pools.imports.len() as u32;
        let len = (self.import_scratch.len() - mark) as u32;
        self.pools.imports.extend(self.import_scratch.drain(mark..));
        ImportSlice { start, len }
    }

    fn commit_mods(&mut self, mark: usize) -> ModSlice {
        let start = self.pools.modifiers.len() as u32;
        let len = (self.mod_scratch.len() - mark) as u32;
        self.pools.modifiers.extend(self.mod_scratch.drain(mark..));
        ModSlice { start, len }
    }

    fn commit_type_ids(&mut self, mark: usize) -> TypeSlice {
        let start = self.pools.type_ids.len() as u32;
        let len = (self.type_id_scratch.len() - mark) as u32;
        self.pools.type_ids.extend(self.type_id_scratch.drain(mark..));
        TypeSlice { start, len }
    }

    fn commit_type_params(&mut self, mark: usize) -> TypeParamSlice {
        let start = self.pools.type_params.len() as u32;
        let len = (self.type_param_scratch.len() - mark) as u32;
        self.pools
            .type_params
            .extend(self.type_param_scratch.drain(mark..));
        TypeParamSlice { start, len }
    }

    fn commit_params(&mut self, mark: usize) -> ParamSlice {
        let start = self.pools.params.len() as u32;
        let len = (self.param_scratch.len() - mark) as u32;
        self.pools.params.extend(self.param_scratch.drain(mark..));
        ParamSlice { start, len }
    }

    fn commit_args(&mut self, mark: usize) -> ArgSlice {
        let start = self.pools.args.len() as u32;
        let len = (self.arg_scratch.len() - mark) as u32;
        self.pools.args.extend(self.arg_scratch.drain(mark..));
        ArgSlice { start, len }
    }

    fn commit_supers(&mut self, mark: usize) -> SuperSlice {
        let start = self.pools.supers.len() as u32;
        let len = (self.super_scratch.len() - mark) as u32;
        self.pools.supers.extend(self.super_scratch.drain(mark..));
        SuperSlice { start, len }
    }

    fn commit_decl_ids(&mut self, mark: usize) -> DeclSlice {
        let start = self.pools.decl_ids.len() as u32;
        let len = (self.decl_id_scratch.len() - mark) as u32;
        self.pools
            .decl_ids
            .extend(self.decl_id_scratch.drain(mark..));
        DeclSlice { start, len }
    }

    fn commit_stmts(&mut self, mark: usize) -> StmtSlice {
        let start = self.pools.stmts.len() as u32;
        let len = (self.stmt_scratch.len() - mark) as u32;
        self.pools.stmts.extend(self.stmt_scratch.drain(mark..));
        StmtSlice { start, len }
    }

    fn commit_expr_ids(&mut self, mark: usize) -> ExprSlice {
        let start = self.pools.expr_ids.len() as u32;
        let len = (self.expr_id_scratch.len() - mark) as u32;
        self.pools
            .expr_ids
            .extend(self.expr_id_scratch.drain(mark..));
        ExprSlice { start, len }
    }

    fn commit_when_entries(&mut self, mark: usize) -> WhenEntrySlice {
        let start = self.pools.when_entries.len() as u32;
        let len = (self.when_entry_scratch.len() - mark) as u32;
        self.pools
            .when_entries
            .extend(self.when_entry_scratch.drain(mark..));
        WhenEntrySlice { start, len }
    }

    fn commit_when_conds(&mut self, mark: usize) -> WhenCondSlice {
        let start = self.pools.when_conds.len() as u32;
        let len = (self.when_cond_scratch.len() - mark) as u32;
        self.pools
            .when_conds
            .extend(self.when_cond_scratch.drain(mark..));
        WhenCondSlice { start, len }
    }

    fn commit_template_parts(&mut self, mark: usize) -> TemplatePartSlice {
        let start = self.pools.template_parts.len() as u32;
        let len = (self.template_scratch.len() - mark) as u32;
        self.pools
            .template_parts
            .extend(self.template_scratch.drain(mark..));
        TemplatePartSlice { start, len }
    }

    fn commit_catches(&mut self, mark: usize) -> CatchSlice {
        let start = self.pools.catch_clauses.len() as u32;
        let len = (self.catch_scratch.len() - mark) as u32;
        self.pools
            .catch_clauses
            .extend(self.catch_scratch.drain(mark..));
        CatchSlice { start, len }
    }

    fn commit_block_ids(&mut self, mark: usize) -> BlockSlice {
        let start = self.pools.block_ids.len() as u32;
        let len = (self.block_id_scratch.len() - mark) as u32;
        self.pools
            .block_ids
            .extend(self.block_id_scratch.drain(mark..));
        BlockSlice { start, len }
    }

    fn commit_enum_entries(&mut self, mark: usize) -> EnumEntrySlice {
        let start = self.pools.enum_entries.len() as u32;
        let len = (self.enum_entry_scratch.len() - mark) as u32;
        self.pools
            .enum_entries
            .extend(self.enum_entry_scratch.drain(mark..));
        EnumEntrySlice { start, len }
    }

    fn commit_secondary_ctors(&mut self, mark: usize) -> SecondaryCtorSlice {
        let start = self.pools.secondary_ctors.len() as u32;
        let len = (self.secondary_ctor_scratch.len() - mark) as u32;
        self.pools
            .secondary_ctors
            .extend(self.secondary_ctor_scratch.drain(mark..));
        SecondaryCtorSlice { start, len }
    }

    fn skip_balanced(&mut self, open: TokenKind, close: TokenKind) {
        if !self.check(open) {
            return;
        }
        let mut depth = 0u32;
        while let Some(tok) = self.peek() {
            if tok.kind == open {
                depth += 1;
                self.cursor += 1;
            } else if tok.kind == close {
                self.cursor += 1;
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            } else {
                self.cursor += 1;
            }
        }
    }

    fn skip_single_annotation_entry(&mut self) {
        // Qualified annotation name: `pkg.sub.Ann`
        if let Some(tok) = self.peek() {
            if Self::is_ident_or_soft_keyword(tok.kind) {
                self.cursor += 1;
                while self.match_token(TokenKind::Dot) {
                    if self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind)) {
                        self.cursor += 1;
                    } else {
                        break;
                    }
                }
            }
        }
        // Optional type arguments: `@Ann<Int>`
        if self.check(TokenKind::LAngle) {
            self.skip_balanced(TokenKind::LAngle, TokenKind::RAngle);
        }
        // Optional value arguments: `@Ann(a, b)`
        if self.check(TokenKind::LParen) {
            self.skip_balanced(TokenKind::LParen, TokenKind::RParen);
        }
    }

    fn skip_annotations(&mut self) {
        while self.check(TokenKind::At) {
            self.cursor += 1;
            // Handle `@[Ann1 Ann2]`
            if self.check(TokenKind::LBracket) {
                self.skip_balanced(TokenKind::LBracket, TokenKind::RBracket);
                continue;
            }
            // Handle `@useSite:Ann` or `@useSite:[Ann1 Ann2]`
            if self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
                && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::Colon)
            {
                self.cursor += 2;
                if self.check(TokenKind::LBracket) {
                    self.skip_balanced(TokenKind::LBracket, TokenKind::RBracket);
                    continue;
                }
            }
            self.skip_single_annotation_entry();
        }
    }

    fn skip_context_params_if_present(&mut self) -> bool {
        // Kotlin 2.2+ `context(a: A, b: B)` before declaration or function type
        if let Some(tok) = self.peek().copied() {
            if tok.kind == TokenKind::Identifier
                && tok.text == "context"
                && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LParen)
            {
                let saved = self.cursor;
                self.cursor += 1;
                self.skip_balanced(TokenKind::LParen, TokenKind::RParen);
                // Only treat as context receiver/parameter list if followed by a declaration/modifier/type starter
                if let Some(after) = self.peek().copied() {
                    if matches!(
                        after.kind,
                        TokenKind::Fun
                            | TokenKind::Val
                            | TokenKind::Var
                            | TokenKind::Class
                            | TokenKind::Interface
                            | TokenKind::Object
                            | TokenKind::TypeAlias
                            | TokenKind::At
                            | TokenKind::LParen
                            | TokenKind::Constructor
                            | TokenKind::Get
                            | TokenKind::Set
                    ) || Self::is_modifier_keyword(after.kind)
                        || (after.kind == TokenKind::Identifier && after.text == "context")
                    {
                        return true;
                    }
                }
                self.cursor = saved;
            }
        }
        false
    }

    fn synthetic_ident(&mut self, name: &str, span: Span) -> Ident {
        let start = self.pools.extra_str.len() as u32;
        self.pools.extra_str.push_str(name);
        Ident {
            name: TextId::from_pool(start, name.len() as u32),
            span,
        }
    }

    fn parse_where_clause_if_present(&mut self) -> Result<(), ParseError> {
        if !self.match_token(TokenKind::Where) {
            return Ok(());
        }
        loop {
            self.skip_annotations();
            let _ = self.parse_ident()?;
            self.expect(TokenKind::Colon, "Expected ':' in where constraint")?;
            let _ = self.parse_type_ref()?;
            if !self.match_token(TokenKind::Comma) {
                break;
            }
            if matches!(
                self.peek_kind(),
                Some(TokenKind::LBrace | TokenKind::Assign | TokenKind::Semicolon | TokenKind::RBrace) | None
            ) {
                break;
            }
        }
        Ok(())
    }

    const fn is_ident_or_soft_keyword(k: TokenKind) -> bool {
        matches!(
            k,
            TokenKind::Identifier
                | TokenKind::By
                | TokenKind::Catch
                | TokenKind::Constructor
                | TokenKind::Delegate
                | TokenKind::Dynamic
                | TokenKind::Field
                | TokenKind::File
                | TokenKind::Finally
                | TokenKind::Get
                | TokenKind::Import
                | TokenKind::Init
                | TokenKind::Param
                | TokenKind::Property
                | TokenKind::Receiver
                | TokenKind::Set
                | TokenKind::SetParam
                | TokenKind::Where
                | TokenKind::Actual
                | TokenKind::Abstract
                | TokenKind::Annotation
                | TokenKind::Companion
                | TokenKind::Const
                | TokenKind::Crossinline
                | TokenKind::Data
                | TokenKind::Enum
                | TokenKind::Expect
                | TokenKind::External
                | TokenKind::Final
                | TokenKind::Infix
                | TokenKind::Inline
                | TokenKind::Inner
                | TokenKind::Internal
                | TokenKind::Lateinit
                | TokenKind::Noinline
                | TokenKind::Open
                | TokenKind::Operator
                | TokenKind::Out
                | TokenKind::Override
                | TokenKind::Private
                | TokenKind::Protected
                | TokenKind::Public
                | TokenKind::Reified
                | TokenKind::Sealed
                | TokenKind::Suspend
                | TokenKind::Tailrec
                | TokenKind::Vararg
                | TokenKind::Value
        )
    }

    const fn is_modifier_keyword(k: TokenKind) -> bool {
        matches!(
            k,
            TokenKind::Public
                | TokenKind::Private
                | TokenKind::Protected
                | TokenKind::Internal
                | TokenKind::Open
                | TokenKind::Abstract
                | TokenKind::Final
                | TokenKind::Sealed
                | TokenKind::Override
                | TokenKind::Suspend
                | TokenKind::Inline
                | TokenKind::Noinline
                | TokenKind::Crossinline
                | TokenKind::Reified
                | TokenKind::Operator
                | TokenKind::Infix
                | TokenKind::Tailrec
                | TokenKind::External
                | TokenKind::Lateinit
                | TokenKind::Const
                | TokenKind::Vararg
                | TokenKind::Data
                | TokenKind::Enum
                | TokenKind::Inner
                | TokenKind::Annotation
                | TokenKind::Companion
                | TokenKind::Value
                | TokenKind::Actual
                | TokenKind::Expect
                | TokenKind::Out
        )
    }

    fn parse_ident(&mut self) -> Result<Ident, ParseError> {
        let Some(tok) = self.peek().copied() else {
            return Err(ParseError {
                message: "Expected identifier, got EOF".to_string(),
                span: self.current_span(),
            });
        };
        if Self::is_ident_or_soft_keyword(tok.kind) {
            self.cursor += 1;
            let raw = tok.text;
            let name = if raw.len() >= 2 && raw.starts_with('`') && raw.ends_with('`') {
                TextId::from_source(tok.span.start + 1, (tok.span.end - tok.span.start) - 2)
            } else {
                TextId::from_source(tok.span.start, tok.span.end - tok.span.start)
            };
            return Ok(Ident {
                name,
                span: tok.span,
            });
        }
        Err(ParseError {
            message: format!("Expected identifier, got '{}'", tok.text),
            span: tok.span,
        })
    }

    fn parse_qualified_name(&mut self) -> Result<(IdentSlice, TextId), ParseError> {
        let mark = self.ident_scratch.len();
        let first = self.parse_ident()?;
        self.ident_scratch.push(first);
        while self.match_token(TokenKind::Dot) {
            if self.check(TokenKind::Star) {
                self.cursor -= 1;
                break;
            }
            match self.parse_ident() {
                Ok(seg) => self.ident_scratch.push(seg),
                Err(err) => {
                    self.ident_scratch.truncate(mark);
                    return Err(err);
                }
            }
        }
        let count = self.ident_scratch.len() - mark;
        let text_id = if count == 1 {
            first.name
        } else {
            let start = self.pools.extra_str.len() as u32;
            for idx in 0..count {
                if idx > 0 {
                    self.pools.extra_str.push('.');
                }
                let id = self.ident_scratch[mark + idx];
                let (s, l) = id.name.range();
                if id.name.is_pool() {
                    // Copy out range without overlapping borrow
                    let owned = self.pools.extra_str[s..s + l].to_string();
                    self.pools.extra_str.push_str(&owned);
                } else {
                    self.pools.extra_str.push_str(&self.source[s..s + l]);
                }
            }
            let len = (self.pools.extra_str.len() as u32) - start;
            TextId::from_pool(start, len)
        };
        let slice = self.commit_idents(mark);
        Ok((slice, text_id))
    }

    fn file_jvm_name(&mut self, start: usize) -> Option<TextId> {
        let header = &self.tokens[start..self.cursor];
        let literal = header.windows(3).enumerate().find_map(|(index, prefix)| {
            if prefix[0].kind != TokenKind::At || prefix[1].kind != TokenKind::File
                || prefix[2].kind != TokenKind::Colon
            {
                return None;
            }
            let mut body = &header[index + 3..];
            while body.get(1).is_some_and(|token| token.kind == TokenKind::Dot) {
                body = &body[2..];
            }
            let [name, open, literal, close, ..] = body else { return None };
            (name.text == "JvmName" && open.kind == TokenKind::LParen
                && literal.kind == TokenKind::StringLiteral && close.kind == TokenKind::RParen)
                .then_some(*literal)
        })?;
        let span = Span::new(literal.span.start + 1, literal.span.end - 1);
        let raw = &self.source[span.start as usize..span.end as usize];
        let value = self.unescape_kotlin_str(raw, span);
        let (start, length) = value.range();
        let name = if value.is_pool() {
            &self.pools.extra_str[start..start + length]
        } else {
            &self.source[start..start + length]
        };
        (!name.is_empty() && !name.contains(['.', '/', ';', '[', '\0'])).then_some(value)
    }

    pub fn parse_file(mut self) -> Result<KtFile<'src>, ParseError> {
        let start_span = self.current_span();
        let header = self.cursor;
        self.skip_annotations();
        let jvm_name = self.file_jvm_name(header);
        self.skip_semicolons();

        let (package_segments, package_name) = if self.match_token(TokenKind::Package) {
            let res = self.parse_qualified_name()?;
            self.skip_semicolons();
            res
        } else {
            (IdentSlice::EMPTY, TextId::EMPTY)
        };

        let import_mark = self.import_scratch.len();
        while self.check(TokenKind::Import) {
            let imp = self.parse_import_directive()?;
            self.import_scratch.push(imp);
            self.skip_semicolons();
        }
        let imports = self.commit_imports(import_mark);

        let decl_mark = self.decl_id_scratch.len();
        while !self.is_at_end() {
            self.skip_annotations();
            self.skip_semicolons();
            if self.is_at_end() {
                break;
            }
            let decl_id = self.parse_top_level_declaration()?;
            self.decl_id_scratch.push(decl_id);
            self.skip_semicolons();
        }
        let declarations = self.commit_decl_ids(decl_mark);

        let end_span = if let Some(last) = self.tokens.last() {
            last.span
        } else {
            start_span
        };

        Ok(KtFile {
            source: self.source,
            package_name,
            jvm_name,
            package_segments,
            imports,
            declarations,
            span: Span::merge(start_span, end_span),
            pools: self.pools,
        })
    }

    fn parse_import_directive(&mut self) -> Result<ImportDirective, ParseError> {
        let start = self.expect(TokenKind::Import, "Expected 'import'")?.span;
        let (path, _) = self.parse_qualified_name()?;
        let mut is_wildcard = false;
        let mut end = path
            .is_empty()
            .then_some(start)
            .unwrap_or_else(|| self.pools.idents[(path.start + path.len - 1) as usize].span);
        if self.match_token(TokenKind::Dot) {
            let star = self.expect(TokenKind::Star, "Expected '*' after '.' in import")?;
            is_wildcard = true;
            end = star.span;
        }
        let alias = if self.match_token(TokenKind::As) {
            let a = self.parse_ident()?;
            end = a.span;
            Some(a)
        } else {
            None
        };
        Ok(ImportDirective {
            path,
            is_wildcard,
            alias,
            span: Span::merge(start, end),
        })
    }

    fn parse_modifiers(&mut self) -> ModSlice {
        let mark = self.mod_scratch.len();
        while let Some(tok) = self.peek().copied() {
            if tok.kind == TokenKind::At {
                self.skip_annotations();
                continue;
            }
            if self.skip_context_params_if_present() {
                continue;
            }
            // Kotlin 1.4+ `fun interface` (SAM interface): treat `fun` as modifier when followed by `interface`
            if tok.kind == TokenKind::Fun
                && self.peek_at(1).is_some_and(|n| n.kind == TokenKind::Interface)
            {
                self.cursor += 1;
                self.mod_scratch.push(Modifier {
                    kind: tok.kind,
                    span: tok.span,
                });
                continue;
            }
            let next_is_ident_follower = self.peek_at(1).is_some_and(|n| {
                matches!(
                    n.kind,
                    TokenKind::Colon
                        | TokenKind::Assign
                        | TokenKind::Comma
                        | TokenKind::RParen
                        | TokenKind::Dot
                        | TokenKind::SafeNav
                        | TokenKind::LAngle
                        | TokenKind::RAngle
                        | TokenKind::LBracket
                        | TokenKind::Semicolon
                        | TokenKind::In
                        | TokenKind::LParen
                        | TokenKind::LBrace
                        | TokenKind::RBrace
                )
            });
            if Self::is_modifier_keyword(tok.kind) && !next_is_ident_follower {
                self.cursor += 1;
                self.mod_scratch.push(Modifier {
                    kind: tok.kind,
                    span: tok.span,
                });
            } else {
                break;
            }
        }
        self.commit_mods(mark)
    }

    fn parse_top_level_declaration(&mut self) -> Result<DeclId, ParseError> {
        let modifiers = self.parse_modifiers();
        self.parse_declaration_after_modifiers(modifiers)
    }

    fn parse_declaration_after_modifiers(
        &mut self,
        modifiers: ModSlice,
    ) -> Result<DeclId, ParseError> {
        let Some(tok) = self.peek().copied() else {
            return Err(ParseError {
                message: "Expected declaration, got EOF".to_string(),
                span: self.current_span(),
            });
        };
        match tok.kind {
            TokenKind::Fun => self.parse_function_decl(modifiers),
            TokenKind::Val | TokenKind::Var => self.parse_property_decl(modifiers),
            TokenKind::Class | TokenKind::Interface | TokenKind::Object => {
                self.parse_class_decl(modifiers)
            }
            TokenKind::TypeAlias => self.parse_type_alias_decl(modifiers),
            _ => Err(ParseError {
                message: format!("Expected declaration, got '{}'", tok.text),
                span: tok.span,
            }),
        }
    }

    fn parse_type_params(&mut self) -> Result<TypeParamSlice, ParseError> {
        if !self.match_token(TokenKind::LAngle) {
            return Ok(TypeParamSlice::EMPTY);
        }
        let mark = self.type_param_scratch.len();
        while !self.check(TokenKind::RAngle) && !self.is_at_end() {
            let mut is_reified = false;
            loop {
                self.skip_annotations();
                if matches!(
                    self.peek_kind(),
                    Some(TokenKind::Reified | TokenKind::In | TokenKind::Out)
                ) {
                    is_reified |= self.check(TokenKind::Reified);
                    self.cursor += 1;
                } else {
                    break;
                }
            }
            let name = self.parse_ident()?;
            let upper_bound = if self.match_token(TokenKind::Colon) {
                Some(self.parse_type_ref()?)
            } else {
                None
            };
            let end_span = upper_bound
                .map(|t| self.pools.types[t.0 as usize].span())
                .unwrap_or(name.span);
            self.type_param_scratch.push(TypeParam {
                name,
                is_reified,
                upper_bound,
                span: Span::merge(name.span, end_span),
            });
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RAngle, "Expected '>' after type parameters")?;
        Ok(self.commit_type_params(mark))
    }

    fn parse_function_type_params(&mut self) -> Result<TypeSlice, ParseError> {
        self.expect(TokenKind::LParen, "Expected '(' in function type")?;
        let param_mark = self.type_id_scratch.len();
        while !self.check(TokenKind::RParen) && !self.is_at_end() {
            self.skip_annotations();
            if self.peek_kind() == Some(TokenKind::Vararg) {
                self.cursor += 1;
            }
            // Optional named function-type parameter: `x: Int`
            if self
                .peek_at(1)
                .is_some_and(|t| t.kind == TokenKind::Colon)
                && self
                    .peek()
                    .is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
            {
                self.cursor += 2;
            }
            let ty = self.parse_type_ref()?;
            self.type_id_scratch.push(ty);
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "Expected ')' in function type")?;
        Ok(self.commit_type_ids(param_mark))
    }

    fn parse_type_ref(&mut self) -> Result<TypeId, ParseError> {
        let start_span = self.current_span();
        // Leading type modifiers/annotations: `@Ann`, `suspend`, `context(...)`
        loop {
            if self.check(TokenKind::At) {
                self.skip_annotations();
                continue;
            }
            if self.skip_context_params_if_present() {
                continue;
            }
            if self.check(TokenKind::Suspend)
                && self.peek_at(1).is_some_and(|t| {
                    matches!(t.kind, TokenKind::LParen | TokenKind::At)
                        || Self::is_ident_or_soft_keyword(t.kind)
                })
            {
                self.cursor += 1;
                continue;
            }
            break;
        }

        let mut current = if self.check(TokenKind::LParen) {
            let saved = self.cursor;
            let params = self.parse_function_type_params()?;
            if self.match_token(TokenKind::Arrow) {
                let return_type = self.parse_type_ref()?;
                let end_span = self.pools.types[return_type.0 as usize].span();
                self.alloc_type(TypeRef::Function {
                    receiver: None,
                    params,
                    return_type,
                    is_nullable: false,
                    span: Span::merge(start_span, end_span),
                })
            } else if params.len == 1 {
                let inner = self.pools.type_ids[params.start as usize];
                let mut cur = inner;
                while self.match_token(TokenKind::Question) {
                    let s = self.tokens[self.cursor - 1].span;
                    cur = self.alloc_type(TypeRef::Nullable {
                        inner: cur,
                        span: Span::merge(start_span, s),
                    });
                }
                cur
            } else {
                let _ = saved;
                return Err(ParseError {
                    message: "Expected '->' after parameter types".to_string(),
                    span: self.current_span(),
                });
            }
        } else {
            let name = self.parse_ident()?;
            let type_args = self.parse_type_args_if_present()?;
            let mut is_nullable = false;
            let mut end_span = if !type_args.is_empty() {
                let last_id = self.pools.type_ids[(type_args.start + type_args.len - 1) as usize];
                self.pools.types[last_id.0 as usize].span()
            } else {
                name.span
            };
            while self.match_token(TokenKind::Question) {
                is_nullable = true;
                end_span = self.tokens[self.cursor - 1].span;
            }
            let mut cur = self.alloc_type(TypeRef::Simple {
                name,
                type_args,
                is_nullable,
                span: Span::merge(start_span, end_span),
            });

            while self.check(TokenKind::Dot)
                && self
                    .peek_at(1)
                    .is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
            {
                self.cursor += 1;
                let seg = self.parse_ident()?;
                let seg_args = self.parse_type_args_if_present()?;
                let mut seg_null = false;
                while self.match_token(TokenKind::Question) {
                    seg_null = true;
                }
                let seg_end = if seg_null {
                    self.tokens[self.cursor - 1].span
                } else if !seg_args.is_empty() {
                    let last_id =
                        self.pools.type_ids[(seg_args.start + seg_args.len - 1) as usize];
                    self.pools.types[last_id.0 as usize].span()
                } else {
                    seg.span
                };
                cur = self.alloc_type(TypeRef::Qualified {
                    qualifier: cur,
                    name: seg,
                    type_args: seg_args,
                    is_nullable: seg_null,
                    span: Span::merge(start_span, seg_end),
                });
            }
            cur
        };

        // Receiver function type: `Receiver.(A, B) -> R` or `Receiver?.(A) -> R`
        if (self.check(TokenKind::Dot) || self.check(TokenKind::SafeNav))
            && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LParen)
        {
            let is_safe = self.advance().kind == TokenKind::SafeNav;
            let receiver = if is_safe {
                let s = self.tokens[self.cursor - 1].span;
                self.alloc_type(TypeRef::Nullable {
                    inner: current,
                    span: Span::merge(start_span, s),
                })
            } else {
                current
            };
            let params = self.parse_function_type_params()?;
            self.expect(TokenKind::Arrow, "Expected '->' in receiver function type")?;
            let return_type = self.parse_type_ref()?;
            let end_span = self.pools.types[return_type.0 as usize].span();
            current = self.alloc_type(TypeRef::Function {
                receiver: Some(receiver),
                params,
                return_type,
                is_nullable: false,
                span: Span::merge(start_span, end_span),
            });
        }

        // Definitely non-nullable type: `T & Any`
        if self.match_token(TokenKind::Amp) {
            let right = self.parse_type_ref()?;
            current = self.alloc_type(TypeRef::DefinitelyNotNull {
                inner: current,
                span: Span::merge(start_span, self.pools.types[right.0 as usize].span()),
            });
        }

        while self.match_token(TokenKind::Question) {
            let s = self.tokens[self.cursor - 1].span;
            current = self.alloc_type(TypeRef::Nullable {
                inner: current,
                span: Span::merge(start_span, s),
            });
        }

        Ok(current)
    }

    fn parse_type_args_if_present(&mut self) -> Result<TypeSlice, ParseError> {
        if !self.match_token(TokenKind::LAngle) {
            return Ok(TypeSlice::EMPTY);
        }
        let mark = self.type_id_scratch.len();
        while !self.check(TokenKind::RAngle) && !self.is_at_end() {
            self.skip_annotations();
            let mut variance = None;
            if let Some(tok) = self.peek().copied() {
                if matches!(tok.kind, TokenKind::In | TokenKind::Out) {
                    variance = Some(if tok.kind == TokenKind::In { TypeVariance::In } else { TypeVariance::Out });
                    self.cursor += 1;
                    self.skip_annotations();
                } else if tok.kind == TokenKind::Star {
                    let star = self.advance();
                    let ty = self.alloc_type(TypeRef::Simple {
                        name: Ident {
                            name: self.text_from_tok_slice(star.span),
                            span: star.span,
                        },
                        type_args: TypeSlice::EMPTY,
                        is_nullable: false,
                        span: star.span,
                    });
                    self.type_id_scratch.push(ty);
                    if !self.match_token(TokenKind::Comma) {
                        break;
                    }
                    continue;
                }
            }
            let ty = self.parse_type_ref()?;
            if let Some(variance) = variance {
                self.pools.type_projections.insert(ty, variance);
            }
            self.type_id_scratch.push(ty);
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RAngle, "Expected '>' after type arguments")?;
        Ok(self.commit_type_ids(mark))
    }

    fn parse_value_params(&mut self, allow_val_var: bool) -> Result<ParamSlice, ParseError> {
        self.expect(TokenKind::LParen, "Expected '('")?;
        let mark = self.param_scratch.len();
        while !self.check(TokenKind::RParen) && !self.is_at_end() {
            let p_start = self.current_span();
            let mods = self.parse_modifiers();
            let mut is_vararg = false;
            for m in &self.pools.modifiers[mods.start as usize..(mods.start + mods.len) as usize] {
                if m.kind == TokenKind::Vararg {
                    is_vararg = true;
                }
            }
            let mut is_val = false;
            let mut is_var = false;
            if allow_val_var {
                if self.match_token(TokenKind::Val) {
                    is_val = true;
                } else if self.match_token(TokenKind::Var) {
                    is_var = true;
                }
            }
            let name = self.parse_ident()?;
            let mut end_span = name.span;
            let type_ref = if self.match_token(TokenKind::Colon) {
                let ty = self.parse_type_ref()?;
                end_span = self.pools.types[ty.0 as usize].span();
                Some(ty)
            } else {
                None
            };
            let default_value = if self.match_token(TokenKind::Assign) {
                let e = self.parse_expr_paren_scope()?;
                end_span = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
                Some(e)
            } else {
                None
            };
            self.param_scratch.push(ValueParam {
                modifiers: mods,
                is_val,
                is_var,
                is_vararg,
                name,
                destructuring: IdentSlice::EMPTY,
                type_ref,
                default_value,
                span: Span::merge(p_start, end_span),
            });
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "Expected ')' after parameters")?;
        Ok(self.commit_params(mark))
    }

    fn has_modifier(&self, mods: ModSlice, kind: TokenKind) -> bool {
        self.pools.modifiers[mods.start as usize..(mods.start + mods.len) as usize]
            .iter()
            .any(|m| m.kind == kind)
    }

    fn parse_receiver_and_name(
        &mut self,
        is_function: bool,
    ) -> Result<(Option<TypeId>, Ident), ParseError> {
        let saved_cursor = self.cursor;
        let saved_types = self.pools.types.len();
        let saved_type_ids = self.pools.type_ids.len();
        if let Ok(candidate_ty) = self.parse_type_ref() {
            // Handle `fun Foo.bar()` and `fun Foo?.bar()` (where `?.` lexed as `SafeNav`)
            if self.match_token(TokenKind::Dot) {
                if let Ok(name) = self.parse_ident() {
                    return Ok((Some(candidate_ty), name));
                }
            } else if self.match_token(TokenKind::SafeNav) {
                let s = self.tokens[self.cursor - 1].span;
                let nullable_recv = self.alloc_type(TypeRef::Nullable {
                    inner: candidate_ty,
                    span: Span::merge(self.pools.types[candidate_ty.0 as usize].span(), s),
                });
                if let Ok(name) = self.parse_ident() {
                    return Ok((Some(nullable_recv), name));
                }
            }
            if let TypeRef::Qualified {
                qualifier,
                name,
                type_args,
                is_nullable: false,
                ..
            } = self.pools.types[candidate_ty.0 as usize]
            {
                let valid_next = if is_function {
                    self.check(TokenKind::LParen) || self.check(TokenKind::LAngle)
                } else {
                    matches!(
                        self.peek_kind(),
                        Some(
                            TokenKind::Colon
                                | TokenKind::Assign
                                | TokenKind::By
                                | TokenKind::Get
                                | TokenKind::Set
                                | TokenKind::Where
                                | TokenKind::At
                        )
                    ) || self.peek_kind().is_some_and(Self::is_modifier_keyword)
                };
                if type_args.is_empty() && valid_next {
                    return Ok((Some(qualifier), name));
                }
            }
        }
        self.cursor = saved_cursor;
        self.pools.types.truncate(saved_types);
        self.pools.type_ids.truncate(saved_type_ids);
        let name = self.parse_ident()?;
        Ok((None, name))
    }

    fn parse_function_decl(&mut self, modifiers: ModSlice) -> Result<DeclId, ParseError> {
        let fun_tok = self.expect(TokenKind::Fun, "Expected 'fun'")?;
        let type_params = self.parse_type_params()?;
        let (receiver_type, name) = self.parse_receiver_and_name(true)?;
        let params = self.parse_value_params(false)?;
        let mut end_span = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .map(|t| t.span)
            .unwrap_or(name.span);

        let return_type = if self.match_token(TokenKind::Colon) {
            let ty = self.parse_type_ref()?;
            end_span = self.pools.types[ty.0 as usize].span();
            Some(ty)
        } else {
            None
        };

        self.parse_where_clause_if_present()?;

        let body = if self.check(TokenKind::LBrace) {
            let blk = self.parse_block()?;
            end_span = self.pools.blocks[blk.0 as usize].span;
            Some(FunctionBody::Block(blk))
        } else if self.match_token(TokenKind::Assign) {
            let expr = self.parse_expr()?;
            end_span = self.pools.exprs[expr.0 as usize].lookup_span(&KtFileView(&self.pools));
            Some(FunctionBody::Expr(expr))
        } else {
            None
        };

        let is_suspend = self.has_modifier(modifiers, TokenKind::Suspend);
        let is_inline = self.has_modifier(modifiers, TokenKind::Inline);

        Ok(self.alloc_decl(Declaration::Function(FunctionDecl {
            modifiers,
            is_suspend,
            is_inline,
            type_params,
            receiver_type,
            name,
            params,
            return_type,
            body,
            span: Span::merge(fun_tok.span, end_span),
        })))
    }

    fn parse_destructuring_idents(
        &mut self,
        open: TokenKind,
        close: TokenKind,
    ) -> Result<(IdentSlice, Span), ParseError> {
        let lp = self.expect(open, "Expected '(' or '[' for destructuring")?;
        let mark = self.ident_scratch.len();
        while !self.check(close) && !self.is_at_end() {
            self.skip_annotations();
            let _ = self.match_token(TokenKind::Val) || self.match_token(TokenKind::Var);
            let id = self.parse_ident()?;
            if self.match_token(TokenKind::Colon) {
                let _ = self.parse_type_ref()?;
            }
            // Kotlin 2.3+ name-based destructuring: `(val a = propName)`
            if self.match_token(TokenKind::Assign) {
                let _ = self.parse_ident()?;
            }
            self.ident_scratch.push(id);
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        let rp = self.expect(close, "Expected ')' or ']' after destructuring")?;
        Ok((self.commit_idents(mark), Span::merge(lp.span, rp.span)))
    }

    fn looks_like_paren_receiver_type(&self) -> bool {
        if !self.check(TokenKind::LParen) {
            return false;
        }
        let mut i = self.cursor;
        let mut depth = 0usize;
        while let Some(tok) = self.tokens.get(i) {
            match tok.kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        let mut j = i + 1;
                        while self.tokens.get(j).is_some_and(|t| t.kind == TokenKind::Question) {
                            j += 1;
                        }
                        return self.tokens.get(j).is_some_and(|t| {
                            matches!(t.kind, TokenKind::Dot | TokenKind::SafeNav | TokenKind::Arrow)
                        });
                    }
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_property_decl(&mut self, modifiers: ModSlice) -> Result<DeclId, ParseError> {
        let kw = self.advance();
        let is_var = kw.kind == TokenKind::Var;
        let type_params = self.parse_type_params()?;

        // Handle destructuring declaration: `val (a, b) = pair` or Kotlin 2.3 `val [a, b] = pair`
        if (self.check(TokenKind::LParen) && !self.looks_like_paren_receiver_type())
            || self.check(TokenKind::LBracket)
        {
            let (open, close) = if self.check(TokenKind::LBracket) {
                (TokenKind::LBracket, TokenKind::RBracket)
            } else {
                (TokenKind::LParen, TokenKind::RParen)
            };
            let (destructuring_names, dspan) = self.parse_destructuring_idents(open, close)?;
            let mut end_span = dspan;
            let name = if !destructuring_names.is_empty() {
                self.pools.idents[destructuring_names.start as usize]
            } else {
                self.synthetic_ident("_destruct", dspan)
            };
            let initializer = if self.match_token(TokenKind::Assign) {
                let e = self.parse_expr()?;
                end_span = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
                Some(e)
            } else {
                None
            };
            return Ok(self.alloc_decl(Declaration::Property(PropertyDecl {
                modifiers,
                is_var,
                type_params,
                receiver_type: None,
                name,
                destructuring_names,
                type_ref: None,
                initializer,
                delegate: None,
                getter: None,
                setter_param: None,
                setter: None,
                span: Span::merge(kw.span, end_span),
            })));
        }

        let (receiver_type, name) = self.parse_receiver_and_name(false)?;
        let mut end_span = name.span;
        let type_ref = if self.match_token(TokenKind::Colon) {
            let ty = self.parse_type_ref()?;
            end_span = self.pools.types[ty.0 as usize].span();
            Some(ty)
        } else {
            None
        };

        self.parse_where_clause_if_present()?;

        let mut initializer = None;
        let mut delegate = None;
        if self.match_token(TokenKind::Assign) {
            let e = self.parse_expr()?;
            end_span = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
            initializer = Some(e);
        } else if self.match_token(TokenKind::By) {
            let e = self.parse_expr()?;
            end_span = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
            delegate = Some(e);
        }

        // Optional explicit backing field (`field: T = expr` / `field = expr`) and accessors (`get()` / `set(v)`)
        let mut getter = None;
        let mut setter_param = None;
        let mut setter = None;
        for _ in 0..3 {
            let saved = self.cursor;
            let _ = self.match_token(TokenKind::Semicolon);
            let acc_mods = self.parse_modifiers();
            let _ = acc_mods;
            if self.check(TokenKind::Field)
                && self
                    .peek_at(1)
                    .is_some_and(|t| matches!(t.kind, TokenKind::Colon | TokenKind::Assign))
            {
                self.cursor += 1;
                if self.match_token(TokenKind::Colon) {
                    let ty = self.parse_type_ref()?;
                    end_span = self.pools.types[ty.0 as usize].span();
                }
                if self.match_token(TokenKind::Assign) {
                    let e = self.parse_expr()?;
                    end_span = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
                    if initializer.is_none() {
                        initializer = Some(e);
                    }
                }
                continue;
            }
            if self.check(TokenKind::Get) {
                let after = self.peek_at(1).map(|t| t.kind);
                if matches!(after, Some(TokenKind::LParen)) {
                    let g_tok = self.advance();
                    self.expect(TokenKind::LParen, "Expected '(' after get")?;
                    let rp = self.expect(TokenKind::RParen, "Expected ')' after get(")?;
                    end_span = rp.span;
                    if self.match_token(TokenKind::Colon) {
                        let ty = self.parse_type_ref()?;
                        end_span = self.pools.types[ty.0 as usize].span();
                    }
                    if self.check(TokenKind::LBrace) {
                        let blk = self.parse_block()?;
                        end_span = self.pools.blocks[blk.0 as usize].span;
                        getter = Some(FunctionBody::Block(blk));
                    } else if self.match_token(TokenKind::Assign) {
                        let e = self.parse_expr()?;
                        end_span =
                            self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
                        getter = Some(FunctionBody::Expr(e));
                    } else {
                        let _ = g_tok;
                    }
                    continue;
                } else if !matches!(
                    after,
                    Some(
                        TokenKind::Assign
                            | TokenKind::Dot
                            | TokenKind::SafeNav
                            | TokenKind::LBracket
                            | TokenKind::PlusAssign
                            | TokenKind::MinusAssign
                    )
                ) && self.peek_at(0).is_some()
                {
                    // Modifier-only getter e.g. `@JvmName("x") get`
                    let g_tok = self.advance();
                    end_span = g_tok.span;
                    continue;
                }
            } else if self.check(TokenKind::Set) {
                let after = self.peek_at(1).map(|t| t.kind);
                if matches!(after, Some(TokenKind::LParen)) {
                    self.advance();
                    self.expect(TokenKind::LParen, "Expected '(' after set")?;
                    self.skip_annotations();
                    let _ = self.parse_modifiers();
                    let pname = if !self.check(TokenKind::RParen) {
                        let id = self.parse_ident()?;
                        if self.match_token(TokenKind::Colon) {
                            let _ = self.parse_type_ref()?;
                        }
                        Some(id)
                    } else {
                        None
                    };
                    let rp = self.expect(TokenKind::RParen, "Expected ')' after set parameter")?;
                    end_span = rp.span;
                    setter_param = pname;
                    if self.match_token(TokenKind::Colon) {
                        let _ = self.parse_type_ref()?;
                    }
                    if self.check(TokenKind::LBrace) {
                        let blk = self.parse_block()?;
                        end_span = self.pools.blocks[blk.0 as usize].span;
                        setter = Some(FunctionBody::Block(blk));
                    } else if self.match_token(TokenKind::Assign) {
                        let e = self.parse_expr()?;
                        end_span =
                            self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
                        setter = Some(FunctionBody::Expr(e));
                    }
                    continue;
                } else if !matches!(
                    after,
                    Some(
                        TokenKind::Assign
                            | TokenKind::Dot
                            | TokenKind::SafeNav
                            | TokenKind::LBracket
                            | TokenKind::PlusAssign
                            | TokenKind::MinusAssign
                    )
                ) {
                    // Visibility-only setter e.g. `private set`
                    let s_tok = self.advance();
                    end_span = s_tok.span;
                    continue;
                }
            }
            self.cursor = saved;
            break;
        }

        Ok(self.alloc_decl(Declaration::Property(PropertyDecl {
            modifiers,
            is_var,
            type_params,
            receiver_type,
            name,
            destructuring_names: IdentSlice::EMPTY,
            type_ref,
            initializer,
            delegate,
            getter,
            setter_param,
            setter,
            span: Span::merge(kw.span, end_span),
        })))
    }

    fn parse_secondary_ctor(&mut self, modifiers: ModSlice) -> Result<SecondaryCtor, ParseError> {
        let kw = self.expect(TokenKind::Constructor, "Expected 'constructor'")?;
        let params = self.parse_value_params(false)?;
        let mut end_span = self.tokens[self.cursor - 1].span;
        let mut delegate_is_super = false;
        let mut delegate_args = None;
        if self.match_token(TokenKind::Colon) {
            if self.match_token(TokenKind::Super) {
                delegate_is_super = true;
            } else {
                self.expect(TokenKind::This, "Expected 'this' or 'super' in constructor delegation")?;
            }
            let args = self.parse_value_args()?;
            end_span = self.tokens[self.cursor - 1].span;
            delegate_args = Some(args);
        }
        let body = if self.check(TokenKind::LBrace) {
            let b = self.parse_block()?;
            end_span = self.pools.blocks[b.0 as usize].span;
            Some(b)
        } else {
            None
        };
        Ok(SecondaryCtor {
            modifiers,
            params,
            delegate_is_super,
            delegate_args,
            body,
            span: Span::merge(kw.span, end_span),
        })
    }

    fn parse_class_decl(&mut self, modifiers: ModSlice) -> Result<DeclId, ParseError> {
        let kw = self.advance();
        let kind = match kw.kind {
            TokenKind::Interface => ClassKind::Interface,
            TokenKind::Object => ClassKind::Object,
            _ => {
                if self.has_modifier(modifiers, TokenKind::Data) {
                    ClassKind::DataClass
                } else if self.has_modifier(modifiers, TokenKind::Enum) {
                    ClassKind::EnumClass
                } else if self.has_modifier(modifiers, TokenKind::Annotation) {
                    ClassKind::AnnotationClass
                } else if self.has_modifier(modifiers, TokenKind::Value)
                    || self.has_modifier(modifiers, TokenKind::Inline)
                {
                    ClassKind::ValueClass
                } else {
                    ClassKind::Class
                }
            }
        };

        let is_companion = self.has_modifier(modifiers, TokenKind::Companion);
        let name = if kind == ClassKind::Object
            && is_companion
            && matches!(
                self.peek_kind(),
                Some(TokenKind::LBrace | TokenKind::Colon | TokenKind::Semicolon | TokenKind::RBrace)
                    | None
            ) {
            self.synthetic_ident("Companion", kw.span)
        } else {
            self.parse_ident()?
        };
        let mut end_span = name.span;
        let type_params = self.parse_type_params()?;

        // Primary constructor: optional modifiers/annotations + `constructor(...)` OR direct `(...)`
        let primary_ctor_params = {
            let saved = self.cursor;
            let _ctor_mods = self.parse_modifiers();
            if self.match_token(TokenKind::Constructor) {
                let p = self.parse_value_params(true)?;
                end_span = self.tokens[self.cursor - 1].span;
                p
            } else if self.cursor == saved && self.check(TokenKind::LParen) {
                let p = self.parse_value_params(true)?;
                end_span = self.tokens[self.cursor - 1].span;
                p
            } else {
                self.cursor = saved;
                ParamSlice::EMPTY
            }
        };

        let super_types = if self.match_token(TokenKind::Colon) {
            let sup = self.parse_super_types()?;
            if !sup.is_empty() {
                end_span = self.pools.supers[(sup.start + sup.len - 1) as usize].span;
            }
            sup
        } else {
            SuperSlice::EMPTY
        };

        self.parse_where_clause_if_present()?;

        let mut enum_entries = EnumEntrySlice::EMPTY;
        let mut init_blocks = BlockSlice::EMPTY;
        let mut secondary_ctors = SecondaryCtorSlice::EMPTY;

        let members = if self.match_token(TokenKind::LBrace) {
            // Enum entries come first before optional `;`
            if kind == ClassKind::EnumClass {
                let emark = self.enum_entry_scratch.len();
                while !self.check(TokenKind::RBrace)
                    && !self.check(TokenKind::Semicolon)
                    && !self.is_at_end()
                {
                    self.skip_annotations();
                    if self.check(TokenKind::RBrace) || self.check(TokenKind::Semicolon) {
                        break;
                    }
                    let e_name = self.parse_ident()?;
                    let mut e_end = e_name.span;
                    let e_args = if self.check(TokenKind::LParen) {
                        let a = self.parse_value_args()?;
                        e_end = self.tokens[self.cursor - 1].span;
                        a
                    } else {
                        ArgSlice::EMPTY
                    };
                    let e_members = if self.match_token(TokenKind::LBrace) {
                        let mm = self.decl_id_scratch.len();
                        while !self.check(TokenKind::RBrace) && !self.is_at_end() {
                            self.skip_annotations();
                            self.skip_semicolons();
                            if self.check(TokenKind::RBrace) {
                                break;
                            }
                            if self.match_token(TokenKind::Init) {
                                if self.check(TokenKind::LBrace) {
                                    let _ = self.parse_block()?;
                                }
                                continue;
                            }
                            let md = self.parse_top_level_declaration()?;
                            self.decl_id_scratch.push(md);
                            self.skip_semicolons();
                        }
                        let rb = self.expect(TokenKind::RBrace, "Expected '}' after enum entry body")?;
                        e_end = rb.span;
                        self.commit_decl_ids(mm)
                    } else {
                        DeclSlice::EMPTY
                    };
                    self.enum_entry_scratch.push(EnumEntry {
                        name: e_name,
                        args: e_args,
                        members: e_members,
                        span: Span::merge(e_name.span, e_end),
                    });
                    if !self.match_token(TokenKind::Comma) {
                        break;
                    }
                }
                enum_entries = self.commit_enum_entries(emark);
                let _ = self.match_token(TokenKind::Semicolon);
            }

            let mark = self.decl_id_scratch.len();
            let init_mark = self.block_id_scratch.len();
            let sctor_mark = self.secondary_ctor_scratch.len();
            while !self.check(TokenKind::RBrace) && !self.is_at_end() {
                self.skip_annotations();
                self.skip_semicolons();
                if self.check(TokenKind::RBrace) {
                    break;
                }
                if self.check(TokenKind::Init) && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LBrace) {
                    self.cursor += 1;
                    let blk = self.parse_block()?;
                    self.block_id_scratch.push(blk);
                    self.skip_semicolons();
                    continue;
                }
                // Kotlin 2.4+ companion block: `companion { ... }`
                if self.check(TokenKind::Companion)
                    && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LBrace)
                {
                    self.cursor += 2;
                    while !self.check(TokenKind::RBrace) && !self.is_at_end() {
                        self.skip_annotations();
                        self.skip_semicolons();
                        if self.check(TokenKind::RBrace) {
                            break;
                        }
                        let d = self.parse_top_level_declaration()?;
                        self.decl_id_scratch.push(d);
                        self.skip_semicolons();
                    }
                    self.expect(TokenKind::RBrace, "Expected '}' after companion block")?;
                    self.skip_semicolons();
                    continue;
                }
                let m_mods = self.parse_modifiers();
                if self.check(TokenKind::Constructor) {
                    let sc = self.parse_secondary_ctor(m_mods)?;
                    self.secondary_ctor_scratch.push(sc);
                    self.skip_semicolons();
                    continue;
                }
                if self.check(TokenKind::Init) && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LBrace) {
                    self.cursor += 1;
                    let blk = self.parse_block()?;
                    self.block_id_scratch.push(blk);
                    self.skip_semicolons();
                    continue;
                }
                // Kotlin 2.4+ modified companion block: `private companion { ... }`
                if self.has_modifier(m_mods, TokenKind::Companion) && self.check(TokenKind::LBrace) {
                    self.cursor += 1;
                    while !self.check(TokenKind::RBrace) && !self.is_at_end() {
                        self.skip_annotations();
                        self.skip_semicolons();
                        if self.check(TokenKind::RBrace) {
                            break;
                        }
                        let d = self.parse_top_level_declaration()?;
                        self.decl_id_scratch.push(d);
                        self.skip_semicolons();
                    }
                    self.expect(TokenKind::RBrace, "Expected '}' after companion block")?;
                    self.skip_semicolons();
                    continue;
                }
                let d = self.parse_declaration_after_modifiers(m_mods)?;
                self.decl_id_scratch.push(d);
                self.skip_semicolons();
            }
            let rbrace = self.expect(TokenKind::RBrace, "Expected '}' after class body")?;
            end_span = rbrace.span;
            init_blocks = self.commit_block_ids(init_mark);
            secondary_ctors = self.commit_secondary_ctors(sctor_mark);
            self.commit_decl_ids(mark)
        } else {
            DeclSlice::EMPTY
        };

        Ok(self.alloc_decl(Declaration::Class(ClassDecl {
            modifiers,
            kind,
            name,
            type_params,
            primary_ctor_params,
            super_types,
            enum_entries,
            init_blocks,
            secondary_ctors,
            members,
            span: Span::merge(kw.span, end_span),
        })))
    }

    fn parse_super_types(&mut self) -> Result<SuperSlice, ParseError> {
        let mark = self.super_scratch.len();
        loop {
            let ty = self.parse_type_ref()?;
            let ty_span = self.pools.types[ty.0 as usize].span();
            let mut end_span = ty_span;
            let mut args = None;
            let mut delegate_by = None;
            if self.check(TokenKind::LParen) {
                let a = self.parse_value_args()?;
                end_span = self.tokens[self.cursor - 1].span;
                args = Some(a);
            } else if self.match_token(TokenKind::By) {
                let d = self.parse_expr()?;
                end_span = self.pools.exprs[d.0 as usize].lookup_span(&KtFileView(&self.pools));
                delegate_by = Some(d);
            }
            self.super_scratch.push(SuperTypeInvocation {
                type_ref: ty,
                args,
                delegate_by,
                span: Span::merge(ty_span, end_span),
            });
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        Ok(self.commit_supers(mark))
    }

    fn parse_type_alias_decl(&mut self, modifiers: ModSlice) -> Result<DeclId, ParseError> {
        let kw = self.expect(TokenKind::TypeAlias, "Expected 'typealias'")?;
        let name = self.parse_ident()?;
        let type_params = self.parse_type_params()?;
        self.expect(TokenKind::Assign, "Expected '=' in typealias")?;
        let target = self.parse_type_ref()?;
        let end_span = self.pools.types[target.0 as usize].span();
        Ok(self.alloc_decl(Declaration::TypeAlias(TypeAliasDecl {
            modifiers,
            name,
            type_params,
            target,
            span: Span::merge(kw.span, end_span),
        })))
    }

    fn parse_block(&mut self) -> Result<BlockId, ParseError> {
        let lbrace = self.expect(TokenKind::LBrace, "Expected '{'")?;
        let mark = self.stmt_scratch.len();
        while !self.check(TokenKind::RBrace) && !self.is_at_end() {
            self.skip_semicolons();
            if self.check(TokenKind::RBrace) {
                break;
            }
            let stmt = self.parse_statement()?;
            self.stmt_scratch.push(stmt);
            self.skip_semicolons();
        }
        let rbrace = self.expect(TokenKind::RBrace, "Expected '}'")?;
        let statements = self.commit_stmts(mark);
        Ok(self.alloc_block(Block {
            statements,
            span: Span::merge(lbrace.span, rbrace.span),
        }))
    }

    fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        self.skip_annotations();
        // Labeled statement: `loop@ for (...)`, `loop@ while (...)`, `loop@ do ...`
        let loop_label = if self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
            && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::At)
            && self.peek_at(2).is_some_and(|t| {
                matches!(t.kind, TokenKind::For | TokenKind::While | TokenKind::Do)
            })
        {
            let lbl = self.parse_ident()?;
            self.cursor += 1; // '@'
            Some(lbl)
        } else {
            None
        };
        if let Some(tok) = self.peek().copied() {
            match tok.kind {
                TokenKind::Val
                | TokenKind::Var
                | TokenKind::Class
                | TokenKind::Interface
                | TokenKind::TypeAlias => {
                    let decl = self.parse_declaration_after_modifiers(ModSlice::EMPTY)?;
                    return Ok(Statement::Declaration(decl));
                }
                TokenKind::Object => {
                    // `object : Super {}` or `object {}` is an expression, NOT a named object declaration!
                    if self
                        .peek_at(1)
                        .is_some_and(|n| Self::is_ident_or_soft_keyword(n.kind))
                    {
                        let decl = self.parse_declaration_after_modifiers(ModSlice::EMPTY)?;
                        return Ok(Statement::Declaration(decl));
                    }
                }
                TokenKind::Fun => {
                    // Distinguish local named function `fun foo()` / `fun <T> foo()` / `fun interface`
                    // from anonymous function expression `fun(x: Int) = ...`
                    let is_anon_fun = self.peek_at(1).is_some_and(|n| n.kind == TokenKind::LParen);
                    if !is_anon_fun {
                        let decl = self.parse_top_level_declaration()?;
                        return Ok(Statement::Declaration(decl));
                    }
                }
                TokenKind::For => return self.parse_for_statement(loop_label),
                TokenKind::While => return self.parse_while_statement(loop_label),
                TokenKind::Do => return self.parse_do_while_statement(loop_label),
                _ if (Self::is_modifier_keyword(tok.kind)
                    || (tok.kind == TokenKind::Identifier && tok.text == "context"))
                    && self.looks_like_local_decl_start() =>
                {
                    let decl = self.parse_top_level_declaration()?;
                    return Ok(Statement::Declaration(decl));
                }
                _ => {}
            }
        }

        let expr = self.parse_expr()?;
        if let Some(op_tok) = self.peek().copied() {
            if matches!(
                op_tok.kind,
                TokenKind::Assign
                    | TokenKind::PlusAssign
                    | TokenKind::MinusAssign
                    | TokenKind::StarAssign
                    | TokenKind::SlashAssign
                    | TokenKind::PercentAssign
            ) {
                self.cursor += 1;
                let value = self.parse_expr()?;
                let left_span = self.pools.exprs[expr.0 as usize].lookup_span(&KtFileView(&self.pools));
                let right_span =
                    self.pools.exprs[value.0 as usize].lookup_span(&KtFileView(&self.pools));
                return Ok(Statement::Assignment {
                    target: expr,
                    op: op_tok.kind,
                    value,
                    span: Span::merge(left_span, right_span),
                });
            }
        }
        Ok(Statement::Expr(expr))
    }

    fn looks_like_local_decl_start(&self) -> bool {
        let mut i = self.cursor;
        while let Some(tok) = self.tokens.get(i) {
            if tok.kind == TokenKind::At {
                i += 1;
                if self.tokens.get(i).is_some_and(|t| t.kind == TokenKind::LBracket) {
                    let mut d = 0usize;
                    while let Some(t2) = self.tokens.get(i) {
                        if t2.kind == TokenKind::LBracket { d += 1; }
                        else if t2.kind == TokenKind::RBracket { d -= 1; i += 1; if d == 0 { break; } continue; }
                        i += 1;
                    }
                    continue;
                }
                if self.tokens.get(i).is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind)) {
                    i += 1;
                    if self.tokens.get(i).is_some_and(|t| t.kind == TokenKind::Colon) {
                        i += 1;
                        if self.tokens.get(i).is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind)) { i += 1; }
                    }
                    if self.tokens.get(i).is_some_and(|t| t.kind == TokenKind::LParen) {
                        let mut d = 0usize;
                        while let Some(t2) = self.tokens.get(i) {
                            if t2.kind == TokenKind::LParen { d += 1; }
                            else if t2.kind == TokenKind::RParen { d -= 1; i += 1; if d == 0 { break; } continue; }
                            i += 1;
                        }
                    }
                }
                continue;
            }
            if tok.kind == TokenKind::Identifier
                && tok.text == "context"
                && self.tokens.get(i + 1).is_some_and(|t| t.kind == TokenKind::LParen)
            {
                i += 1;
                let mut d = 0usize;
                while let Some(t2) = self.tokens.get(i) {
                    if t2.kind == TokenKind::LParen { d += 1; }
                    else if t2.kind == TokenKind::RParen { d -= 1; i += 1; if d == 0 { break; } continue; }
                    i += 1;
                }
                continue;
            }
            if Self::is_modifier_keyword(tok.kind) {
                i += 1;
                continue;
            }
            return matches!(
                tok.kind,
                TokenKind::Fun
                    | TokenKind::Val
                    | TokenKind::Var
                    | TokenKind::Class
                    | TokenKind::Interface
                    | TokenKind::Object
                    | TokenKind::TypeAlias
            );
        }
        false
    }

    fn parse_branch_expr(&mut self) -> Result<ExprId, ParseError> {
        self.skip_annotations();
        // Empty control body: `for (i in 1..5);` or `while (cond());` or `if (c) ; else ...`
        if self.check(TokenKind::Semicolon) {
            let s = self.advance().span;
            let blk = self.alloc_block(Block {
                statements: StmtSlice::EMPTY,
                span: s,
            });
            return Ok(self.alloc_expr(Expr::Block(blk)));
        }
        // Statement-form loop inside braceless `if`/`else`/`for`/`while`/`when`
        if matches!(
            self.peek_kind(),
            Some(TokenKind::For | TokenKind::While | TokenKind::Do)
        ) || (self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
            && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::At)
            && self.peek_at(2).is_some_and(|t| {
                matches!(t.kind, TokenKind::For | TokenKind::While | TokenKind::Do)
            }))
        {
            let stmt = self.parse_statement()?;
            let s = match stmt {
                Statement::For { span, .. }
                | Statement::While { span, .. }
                | Statement::DoWhile { span, .. } => span,
                _ => self.current_span(),
            };
            let mark = self.stmt_scratch.len();
            self.stmt_scratch.push(stmt);
            let stmts = self.commit_stmts(mark);
            let blk = self.alloc_block(Block {
                statements: stmts,
                span: s,
            });
            return Ok(self.alloc_expr(Expr::Block(blk)));
        }
        if self.check(TokenKind::LBrace) && !self.looks_like_lambda_header_at(self.cursor + 1) {
            let b = self.parse_block()?;
            return Ok(self.alloc_expr(Expr::Block(b)));
        }
        let target = self.parse_expr()?;
        if let Some(op_tok) = self.peek().copied() {
            if matches!(
                op_tok.kind,
                TokenKind::Assign
                    | TokenKind::PlusAssign
                    | TokenKind::MinusAssign
                    | TokenKind::StarAssign
                    | TokenKind::SlashAssign
                    | TokenKind::PercentAssign
            ) {
                self.cursor += 1;
                let value = self.parse_expr()?;
                let left_span =
                    self.pools.exprs[target.0 as usize].lookup_span(&KtFileView(&self.pools));
                let right_span =
                    self.pools.exprs[value.0 as usize].lookup_span(&KtFileView(&self.pools));
                return Ok(self.alloc_expr(Expr::AssignmentExpr {
                    target,
                    op: op_tok.kind,
                    value,
                    span: Span::merge(left_span, right_span),
                }));
            }
        }
        Ok(target)
    }

    fn parse_for_statement(&mut self, label: Option<Ident>) -> Result<Statement, ParseError> {
        let kw = self.expect(TokenKind::For, "Expected 'for'")?;
        self.expect(TokenKind::LParen, "Expected '(' after 'for'")?;
        self.skip_annotations();
        let (variable, destructuring_names) = if self.check(TokenKind::LParen) || self.check(TokenKind::LBracket) {
            let (open, close) = if self.check(TokenKind::LBracket) {
                (TokenKind::LBracket, TokenKind::RBracket)
            } else {
                (TokenKind::LParen, TokenKind::RParen)
            };
            let (dnames, dspan) = self.parse_destructuring_idents(open, close)?;
            let first = if !dnames.is_empty() {
                self.pools.idents[dnames.start as usize]
            } else {
                self.synthetic_ident("_it", dspan)
            };
            (first, dnames)
        } else {
            let v = self.parse_ident()?;
            if self.match_token(TokenKind::Colon) {
                let _ = self.parse_type_ref()?;
            }
            (v, IdentSlice::EMPTY)
        };
        self.expect(TokenKind::In, "Expected 'in' in for loop")?;
        let iterable = self.parse_expr_paren_scope()?;
        self.expect(TokenKind::RParen, "Expected ')' after for header")?;
        let body = if matches!(self.peek_kind(), Some(TokenKind::RBrace) | None) {
            let blk = self.alloc_block(Block {
                statements: StmtSlice::EMPTY,
                span: kw.span,
            });
            self.alloc_expr(Expr::Block(blk))
        } else {
            self.parse_branch_expr()?
        };
        let end_span = self.pools.exprs[body.0 as usize].lookup_span(&KtFileView(&self.pools));
        Ok(Statement::For {
            label,
            variable,
            destructuring_names,
            iterable,
            body,
            span: Span::merge(kw.span, end_span),
        })
    }

    fn parse_while_statement(&mut self, label: Option<Ident>) -> Result<Statement, ParseError> {
        let kw = self.expect(TokenKind::While, "Expected 'while'")?;
        self.expect(TokenKind::LParen, "Expected '(' after 'while'")?;
        let condition = self.parse_expr_paren_scope()?;
        self.expect(TokenKind::RParen, "Expected ')' after while condition")?;
        let body = if matches!(self.peek_kind(), Some(TokenKind::RBrace) | None) {
            let blk = self.alloc_block(Block {
                statements: StmtSlice::EMPTY,
                span: kw.span,
            });
            self.alloc_expr(Expr::Block(blk))
        } else {
            self.parse_branch_expr()?
        };
        let end_span = self.pools.exprs[body.0 as usize].lookup_span(&KtFileView(&self.pools));
        Ok(Statement::While {
            label,
            condition,
            body,
            span: Span::merge(kw.span, end_span),
        })
    }

    fn parse_do_while_statement(&mut self, label: Option<Ident>) -> Result<Statement, ParseError> {
        let kw = self.expect(TokenKind::Do, "Expected 'do'")?;
        let body = self.parse_branch_expr()?;
        self.expect(TokenKind::While, "Expected 'while' after do body")?;
        self.expect(TokenKind::LParen, "Expected '('")?;
        let condition = self.parse_expr_paren_scope()?;
        let rp = self.expect(TokenKind::RParen, "Expected ')'")?;
        Ok(Statement::DoWhile {
            label,
            body,
            condition,
            span: Span::merge(kw.span, rp.span),
        })
    }

    #[inline]
    pub fn parse_expr(&mut self) -> Result<ExprId, ParseError> {
        self.parse_expr_bp(0)
    }

    #[inline]
    fn parse_expr_paren_scope(&mut self) -> Result<ExprId, ParseError> {
        self.paren_depth += 1;
        let res = self.parse_expr();
        self.paren_depth -= 1;
        res
    }

    fn infix_bp(kind: TokenKind) -> Option<(u8, u8)> {
        // Official Kotlin operator precedence (lowest -> highest):
        // || < && < == != === !== < < > <= >= < in !in is !is < ?: < infix(13,14) < .. ..< < + - < * / % < as as?
        match kind {
            TokenKind::OrOr => Some((1, 2)),
            TokenKind::AndAnd => Some((3, 4)),
            TokenKind::EqEq | TokenKind::ExclEq | TokenKind::EqEqEq | TokenKind::ExclEqEq => {
                Some((5, 6))
            }
            TokenKind::LAngle | TokenKind::RAngle | TokenKind::LessEq | TokenKind::GreaterEq => {
                Some((7, 8))
            }
            TokenKind::In | TokenKind::NotIn | TokenKind::Is | TokenKind::NotIs => Some((9, 10)),
            TokenKind::Elvis => Some((11, 12)),
            // infix calls use (13, 14)
            TokenKind::DotDot | TokenKind::DotDotLess => Some((15, 16)),
            TokenKind::Plus | TokenKind::Minus => Some((17, 18)),
            TokenKind::Star | TokenKind::Slash | TokenKind::Percent => Some((19, 20)),
            TokenKind::As | TokenKind::AsSafe => Some((21, 22)),
            _ => None,
        }
    }

    #[inline]
    fn is_infix_ident_token(kind: TokenKind) -> bool {
        // Any plain identifier or non-clause soft keyword can be a Kotlin `infix` call!
        matches!(
            kind,
            TokenKind::Identifier
                | TokenKind::Get
                | TokenKind::Set
                | TokenKind::Field
                | TokenKind::File
                | TokenKind::Data
                | TokenKind::Value
                | TokenKind::Param
                | TokenKind::Property
                | TokenKind::Receiver
                | TokenKind::SetParam
                | TokenKind::Delegate
                | TokenKind::Dynamic
                | TokenKind::Out
                | TokenKind::Inner
                | TokenKind::Open
                | TokenKind::Inline
                | TokenKind::Operator
                | TokenKind::Infix
        )
    }

    #[inline]
    fn can_start_infix_rhs(kind: TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::IntegerLiteral
                | TokenKind::FloatLiteral
                | TokenKind::CharLiteral
                | TokenKind::StringLiteral
                | TokenKind::MultiLineStringLiteral
                | TokenKind::StringStart
                | TokenKind::True
                | TokenKind::False
                | TokenKind::Null
                | TokenKind::This
                | TokenKind::Super
                | TokenKind::LParen
                | TokenKind::LBrace
                | TokenKind::Minus
                | TokenKind::Plus
                | TokenKind::Excl
                | TokenKind::PlusPlus
                | TokenKind::MinusMinus
                | TokenKind::If
                | TokenKind::When
                | TokenKind::Try
                | TokenKind::Object
                | TokenKind::ColonColon
                | TokenKind::Fun
        ) || Self::is_ident_or_soft_keyword(kind)
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<ExprId, ParseError> {
        let mut lhs = self.parse_unary_or_postfix()?;

        while let Some(tok) = self.peek().copied() {
            // Kotlin infix call on same line (both std infix like `until`/`downTo`/`to`/`shl` AND user-defined `infix fun`)
            if Self::is_infix_ident_token(tok.kind)
                && self.peek_at(1).is_some_and(|n| Self::can_start_infix_rhs(n.kind))
            {
                let lhs_end = self.pools.exprs[lhs.0 as usize]
                    .lookup_span(&KtFileView(&self.pools))
                    .end;
                if !self.has_newline_between(lhs_end, tok.span.start) {
                    let (l_bp, r_bp) = (13, 14);
                    if l_bp < min_bp {
                        break;
                    }
                    let op_tok = self.advance();
                    let rhs = self.parse_expr_bp(r_bp)?;
                    let lhs_span =
                        self.pools.exprs[lhs.0 as usize].lookup_span(&KtFileView(&self.pools));
                    let rhs_span =
                        self.pools.exprs[rhs.0 as usize].lookup_span(&KtFileView(&self.pools));
                    let callee = self.alloc_expr(Expr::MemberAccess {
                        receiver: lhs,
                        member: Ident {
                            name: self.text_from_tok_slice(op_tok.span),
                            span: op_tok.span,
                        },
                        is_safe: false,
                        span: Span::merge(lhs_span, op_tok.span),
                    });
                    let arg_mark = self.arg_scratch.len();
                    self.arg_scratch.push(ValueArgument {
                        name: None,
                        is_spread: false,
                        value: rhs,
                        span: rhs_span,
                    });
                    let args = self.commit_args(arg_mark);
                    lhs = self.alloc_expr(Expr::Call {
                        callee,
                        type_args: TypeSlice::EMPTY,
                        args,
                        trailing_lambda: None,
                        span: Span::merge(lhs_span, rhs_span),
                    });
                    continue;
                }
            }

            let Some((l_bp, r_bp)) = Self::infix_bp(tok.kind) else {
                break;
            };
            if self.paren_depth == 0 {
                let lhs_end = self.pools.exprs[lhs.0 as usize]
                    .lookup_span(&KtFileView(&self.pools))
                    .end;
                if self.has_newline_between(lhs_end, tok.span.start)
                    && matches!(
                        tok.kind,
                        TokenKind::Is
                            | TokenKind::NotIs
                            | TokenKind::In
                            | TokenKind::NotIn
                            | TokenKind::As
                            | TokenKind::AsSafe
                            | TokenKind::Plus
                            | TokenKind::Minus
                            | TokenKind::LAngle
                    )
                {
                    break;
                }
            }
            if l_bp < min_bp {
                break;
            }

            let op_tok = self.advance();
            let lhs_span = self.pools.exprs[lhs.0 as usize].lookup_span(&KtFileView(&self.pools));

            if matches!(op_tok.kind, TokenKind::Is | TokenKind::NotIs) {
                let type_ref = self.parse_type_ref()?;
                let end_span = self.pools.types[type_ref.0 as usize].span();
                lhs = self.alloc_expr(Expr::IsCheck {
                    expr: lhs,
                    negated: op_tok.kind == TokenKind::NotIs,
                    type_ref,
                    span: Span::merge(lhs_span, end_span),
                });
                continue;
            }

            if matches!(op_tok.kind, TokenKind::As | TokenKind::AsSafe) {
                let type_ref = self.parse_type_ref()?;
                let end_span = self.pools.types[type_ref.0 as usize].span();
                lhs = self.alloc_expr(Expr::AsCast {
                    expr: lhs,
                    is_safe: op_tok.kind == TokenKind::AsSafe,
                    type_ref,
                    span: Span::merge(lhs_span, end_span),
                });
                continue;
            }

            let rhs = self.parse_expr_bp(r_bp)?;
            let rhs_span = self.pools.exprs[rhs.0 as usize].lookup_span(&KtFileView(&self.pools));
            let bin_op = match op_tok.kind {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Mod,
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::ExclEq => BinaryOp::NotEq,
                TokenKind::EqEqEq => BinaryOp::RefEq,
                TokenKind::ExclEqEq => BinaryOp::RefNotEq,
                TokenKind::LAngle => BinaryOp::Lt,
                TokenKind::RAngle => BinaryOp::Gt,
                TokenKind::LessEq => BinaryOp::LtEq,
                TokenKind::GreaterEq => BinaryOp::GtEq,
                TokenKind::AndAnd => BinaryOp::And,
                TokenKind::OrOr => BinaryOp::Or,
                TokenKind::DotDot => BinaryOp::RangeTo,
                TokenKind::DotDotLess => BinaryOp::RangeUntil,
                TokenKind::Elvis => BinaryOp::Elvis,
                TokenKind::In => BinaryOp::In,
                TokenKind::NotIn => BinaryOp::NotIn,
                _ => unreachable!(),
            };
            lhs = self.alloc_expr(Expr::Binary {
                left: lhs,
                op: bin_op,
                right: rhs,
                span: Span::merge(lhs_span, rhs_span),
            });
        }

        Ok(lhs)
    }

    fn parse_unary_or_postfix(&mut self) -> Result<ExprId, ParseError> {
        if let Some(tok) = self.peek().copied() {
            let op = match tok.kind {
                TokenKind::Minus => Some(UnaryOp::Neg),
                TokenKind::Plus => Some(UnaryOp::Pos),
                TokenKind::Excl => Some(UnaryOp::Not),
                TokenKind::PlusPlus => Some(UnaryOp::PreInc),
                TokenKind::MinusMinus => Some(UnaryOp::PreDec),
                _ => None,
            };
            if let Some(unary_op) = op {
                self.cursor += 1;
                let operand = self.parse_unary_or_postfix()?;
                let end_span =
                    self.pools.exprs[operand.0 as usize].lookup_span(&KtFileView(&self.pools));
                return Ok(self.alloc_expr(Expr::Unary {
                    op: unary_op,
                    operand,
                    span: Span::merge(tok.span, end_span),
                }));
            }
        }
        self.parse_postfix()
    }

    fn looks_like_generic_call_args(&self) -> bool {
        if !self.check(TokenKind::LAngle) {
            return false;
        }
        let mut i = self.cursor + 1;
        let mut depth = 1u32;
        while let Some(tok) = self.tokens.get(i) {
            match tok.kind {
                TokenKind::LAngle => depth += 1,
                TokenKind::RAngle => {
                    depth -= 1;
                    if depth == 0 {
                        return self.tokens.get(i + 1).is_some_and(|n| {
                            matches!(
                                n.kind,
                                TokenKind::LParen
                                    | TokenKind::LBrace
                                    | TokenKind::ColonColon
                                    | TokenKind::Question
                            )
                        });
                    }
                }
                TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Assign | TokenKind::EqEq => {
                    return false;
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_postfix(&mut self) -> Result<ExprId, ParseError> {
        let mut expr = self.parse_primary()?;

        while let Some(tok) = self.peek().copied() {
            let lhs_span = self.pools.exprs[expr.0 as usize].lookup_span(&KtFileView(&self.pools));
            match tok.kind {
                TokenKind::Dot | TokenKind::SafeNav => {
                    let is_safe = tok.kind == TokenKind::SafeNav;
                    self.cursor += 1;
                    let member = self.parse_ident()?;
                    expr = self.alloc_expr(Expr::MemberAccess {
                        receiver: expr,
                        member,
                        is_safe,
                        span: Span::merge(lhs_span, member.span),
                    });
                }
                // Callable & class references: `Foo::bar`, `Foo::class`, `obj::method`, `Int?::class`
                TokenKind::ColonColon => {
                    self.cursor += 1;
                    let (member, is_class_ref) = if self.check(TokenKind::Class) {
                        let c_tok = self.advance();
                        (
                            Ident {
                                name: self.text_from_tok_slice(c_tok.span),
                                span: c_tok.span,
                            },
                            true,
                        )
                    } else {
                        (self.parse_ident()?, false)
                    };
                    expr = self.alloc_expr(Expr::CallableRef {
                        receiver_type: None,
                        receiver_expr: Some(expr),
                        member,
                        is_class_ref,
                        span: Span::merge(lhs_span, member.span),
                    });
                }
                // Nullable type class/callable reference: `String?::class`, `Foo?::bar`
                TokenKind::Question
                    if self
                        .peek_at(1)
                        .is_some_and(|n| n.kind == TokenKind::ColonColon) =>
                {
                    self.cursor += 2; // consume `?` and `::`
                    let (member, is_class_ref) = if self.check(TokenKind::Class) {
                        let c_tok = self.advance();
                        (
                            Ident {
                                name: self.text_from_tok_slice(c_tok.span),
                                span: c_tok.span,
                            },
                            true,
                        )
                    } else {
                        (self.parse_ident()?, false)
                    };
                    expr = self.alloc_expr(Expr::CallableRef {
                        receiver_type: None,
                        receiver_expr: Some(expr),
                        member,
                        is_class_ref,
                        span: Span::merge(lhs_span, member.span),
                    });
                }
                TokenKind::LParen
                    if !self.has_newline_between(lhs_span.end, tok.span.start) =>
                {
                    let args = self.parse_value_args()?;
                    let mut end_span = self.tokens[self.cursor - 1].span;
                    let trailing_lambda = if !self.has_newline_between(end_span.end, self.current_span().start)
                        && (self.check(TokenKind::LBrace)
                            || (self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
                                && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::At)
                                && self.peek_at(2).is_some_and(|t| t.kind == TokenKind::LBrace)))
                    {
                        let lam = if self.check(TokenKind::LBrace) {
                            self.parse_lambda_expr()?
                        } else {
                            let lbl = self.parse_ident()?;
                            self.cursor += 1; // '@'
                            let inner = self.parse_lambda_expr()?;
                            let ispan = self.pools.exprs[inner.0 as usize].lookup_span(&KtFileView(&self.pools));
                            self.alloc_expr(Expr::Labeled {
                                label: lbl,
                                expr: inner,
                                span: Span::merge(lbl.span, ispan),
                            })
                        };
                        end_span = self.pools.exprs[lam.0 as usize].lookup_span(&KtFileView(&self.pools));
                        Some(lam)
                    } else {
                        None
                    };
                    expr = self.alloc_expr(Expr::Call {
                        callee: expr,
                        type_args: TypeSlice::EMPTY,
                        args,
                        trailing_lambda,
                        span: Span::merge(lhs_span, end_span),
                    });
                }
                TokenKind::LAngle
                    if !self.has_newline_between(lhs_span.end, tok.span.start)
                        && self.looks_like_generic_call_args() =>
                {
                    let type_args = self.parse_type_args_if_present()?;
                    // Generic class/callable reference: `List<Int>::class`, `List<Int>?::class`
                    if self.check(TokenKind::ColonColon)
                        || (self.check(TokenKind::Question)
                            && self.peek_at(1).is_some_and(|n| n.kind == TokenKind::ColonColon))
                    {
                        let _ = self.match_token(TokenKind::Question);
                        self.cursor += 1; // '::'
                        let (member, is_class_ref) = if self.check(TokenKind::Class) {
                            let c_tok = self.advance();
                            (
                                Ident {
                                    name: self.text_from_tok_slice(c_tok.span),
                                    span: c_tok.span,
                                },
                                true,
                            )
                        } else {
                            (self.parse_ident()?, false)
                        };
                        expr = self.alloc_expr(Expr::CallableRef {
                            receiver_type: None,
                            receiver_expr: Some(expr),
                            member,
                            is_class_ref,
                            span: Span::merge(lhs_span, member.span),
                        });
                        continue;
                    }
                    let args = if self.check(TokenKind::LParen) {
                        self.parse_value_args()?
                    } else {
                        ArgSlice::EMPTY
                    };
                    let mut end_span = self.tokens[self.cursor - 1].span;
                    let trailing_lambda = if self.check(TokenKind::LBrace) {
                        let lam = self.parse_lambda_expr()?;
                        end_span = self.pools.exprs[lam.0 as usize].lookup_span(&KtFileView(&self.pools));
                        Some(lam)
                    } else {
                        None
                    };
                    expr = self.alloc_expr(Expr::Call {
                        callee: expr,
                        type_args,
                        args,
                        trailing_lambda,
                        span: Span::merge(lhs_span, end_span),
                    });
                }
                TokenKind::LBrace
                    if !self.has_newline_between(lhs_span.end, tok.span.start)
                        && matches!(
                            self.pools.exprs[expr.0 as usize],
                            Expr::Ident(_)
                                | Expr::MemberAccess { .. }
                                | Expr::Call { .. }
                                | Expr::IndexAccess { .. }
                                | Expr::Parenthesized { .. }
                        ) =>
                {
                    let lam = self.parse_lambda_expr()?;
                    let end_span = self.pools.exprs[lam.0 as usize].lookup_span(&KtFileView(&self.pools));
                    expr = self.alloc_expr(Expr::Call {
                        callee: expr,
                        type_args: TypeSlice::EMPTY,
                        args: ArgSlice::EMPTY,
                        trailing_lambda: Some(lam),
                        span: Span::merge(lhs_span, end_span),
                    });
                }
                TokenKind::LBracket
                    if !self.has_newline_between(lhs_span.end, tok.span.start) =>
                {
                    self.cursor += 1;
                    self.paren_depth += 1;
                    let mark = self.expr_id_scratch.len();
                    while !self.check(TokenKind::RBracket) && !self.is_at_end() {
                        let idx = match self.parse_expr() {
                            Ok(v) => v,
                            Err(e) => {
                                self.paren_depth -= 1;
                                return Err(e);
                            }
                        };
                        self.expr_id_scratch.push(idx);
                        if !self.match_token(TokenKind::Comma) {
                            break;
                        }
                    }
                    self.paren_depth -= 1;
                    let rb = self.expect(TokenKind::RBracket, "Expected ']'")?;
                    let indices = self.commit_expr_ids(mark);
                    expr = self.alloc_expr(Expr::IndexAccess {
                        receiver: expr,
                        indices,
                        span: Span::merge(lhs_span, rb.span),
                    });
                }
                TokenKind::PlusPlus | TokenKind::MinusMinus
                    if !self.has_newline_between(lhs_span.end, tok.span.start) =>
                {
                    let op_tok = self.advance();
                    let op = match op_tok.kind {
                        TokenKind::PlusPlus => UnaryOp::PostInc,
                        TokenKind::MinusMinus => UnaryOp::PostDec,
                        _ => unreachable!(),
                    };
                    expr = self.alloc_expr(Expr::Unary {
                        op,
                        operand: expr,
                        span: Span::merge(lhs_span, op_tok.span),
                    });
                }
                TokenKind::BangBang => {
                    let op_tok = self.advance();
                    expr = self.alloc_expr(Expr::Unary {
                        op: UnaryOp::NotNull,
                        operand: expr,
                        span: Span::merge(lhs_span, op_tok.span),
                    });
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_value_args(&mut self) -> Result<ArgSlice, ParseError> {
        self.expect(TokenKind::LParen, "Expected '('")?;
        let mark = self.arg_scratch.len();
        while !self.check(TokenKind::RParen) && !self.is_at_end() {
            let start = self.current_span();
            let mut is_spread = false;
            if self.match_token(TokenKind::Star) {
                is_spread = true;
            }
            let name = if !is_spread
                && self.peek().is_some_and(|t| Self::is_ident_or_soft_keyword(t.kind))
                && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::Assign)
            {
                let id = self.parse_ident()?;
                self.cursor += 1;
                Some(id)
            } else {
                None
            };
            let value = self.parse_expr_paren_scope()?;
            let end_span = self.pools.exprs[value.0 as usize].lookup_span(&KtFileView(&self.pools));
            self.arg_scratch.push(ValueArgument {
                name,
                is_spread,
                value,
                span: Span::merge(start, end_span),
            });
            if !self.match_token(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "Expected ')' after arguments")?;
        Ok(self.commit_args(mark))
    }

    fn parse_int_value(raw: &str) -> i64 {
        let mut buf = [0u8; 128];
        let mut n = 0usize;
        let bytes = raw.as_bytes();
        let mut end = bytes.len();
        if end > 0 && matches!(bytes[end - 1], b'l' | b'L') {
            end -= 1;
        }
        if end > 0 && matches!(bytes[end - 1], b'u' | b'U') {
            end -= 1;
        }
        let (radix, start) = if end >= 2 && bytes[0] == b'0' && matches!(bytes[1], b'x' | b'X') {
            (16, 2)
        } else if end >= 2 && bytes[0] == b'0' && matches!(bytes[1], b'b' | b'B') {
            (2, 2)
        } else {
            (10, 0)
        };
        for &b in &bytes[start..end] {
            if b != b'_' && n < buf.len() {
                buf[n] = b;
                n += 1;
            }
        }
        let clean = std::str::from_utf8(&buf[..n]).unwrap_or("0");
        u64::from_str_radix(clean, radix).unwrap_or(0) as i64
    }

    fn parse_float_value(raw: &str) -> f64 {
        let mut buf = [0u8; 128];
        let mut n = 0usize;
        let bytes = raw.as_bytes();
        let mut end = bytes.len();
        if end > 0 && matches!(bytes[end - 1], b'f' | b'F') {
            end -= 1;
        }
        for &b in &bytes[..end] {
            if b != b'_' && n < buf.len() {
                buf[n] = b;
                n += 1;
            }
        }
        std::str::from_utf8(&buf[..n])
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0)
    }

    fn parse_primary(&mut self) -> Result<ExprId, ParseError> {
        // Annotated expression: `@Suppress("...") expr`
        if self.check(TokenKind::At) {
            self.skip_annotations();
        }
        let Some(tok) = self.peek().copied() else {
            return Err(ParseError {
                message: "Expected expression, got EOF".to_string(),
                span: self.current_span(),
            });
        };

        // Labeled expression: `label@{ ... }`, `label@if (...) ...`, `label@fun(...)`
        if Self::is_ident_or_soft_keyword(tok.kind)
            && self
                .peek_at(1)
                .is_some_and(|n| n.kind == TokenKind::At && n.span.start == tok.span.end)
        {
            let label = self.parse_ident()?;
            self.cursor += 1; // '@'
            let expr = self.parse_expr()?;
            let end_span = self.pools.exprs[expr.0 as usize].lookup_span(&KtFileView(&self.pools));
            return Ok(self.alloc_expr(Expr::Labeled {
                label,
                expr,
                span: Span::merge(label.span, end_span),
            }));
        }

        // Prefix callable reference: `::foo`
        if tok.kind == TokenKind::ColonColon {
            self.cursor += 1;
            let (member, is_class_ref) = if self.check(TokenKind::Class) {
                let c_tok = self.advance();
                (
                    Ident {
                        name: self.text_from_tok_slice(c_tok.span),
                        span: c_tok.span,
                    },
                    true,
                )
            } else {
                (self.parse_ident()?, false)
            };
            return Ok(self.alloc_expr(Expr::CallableRef {
                receiver_type: None,
                receiver_expr: None,
                member,
                is_class_ref,
                span: Span::merge(tok.span, member.span),
            }));
        }

        // Anonymous function expression: `fun(x: Int): Int = ...`, `fun Receiver.(x: Int) { ... }`, `suspend fun(...)`
        if tok.kind == TokenKind::Fun
            || (tok.kind == TokenKind::Suspend
                && self.peek_at(1).is_some_and(|n| n.kind == TokenKind::Fun))
        {
            if tok.kind == TokenKind::Suspend {
                self.cursor += 1;
            }
            return self.parse_anonymous_fun();
        }

        match tok.kind {
            TokenKind::IntegerLiteral => {
                self.cursor += 1;
                let value = Self::parse_int_value(tok.text);
                Ok(self.alloc_expr(Expr::IntLit {
                    raw: self.text_from_tok_slice(tok.span),
                    value,
                    span: tok.span,
                }))
            }
            TokenKind::FloatLiteral => {
                self.cursor += 1;
                let value = Self::parse_float_value(tok.text);
                Ok(self.alloc_expr(Expr::FloatLit {
                    raw: self.text_from_tok_slice(tok.span),
                    value,
                    span: tok.span,
                }))
            }
            TokenKind::True | TokenKind::False => {
                self.cursor += 1;
                Ok(self.alloc_expr(Expr::BoolLit {
                    value: tok.kind == TokenKind::True,
                    span: tok.span,
                }))
            }
            TokenKind::Null => {
                self.cursor += 1;
                Ok(self.alloc_expr(Expr::NullLit { span: tok.span }))
            }
            TokenKind::CharLiteral => {
                self.cursor += 1;
                let inner = tok
                    .text
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''))
                    .unwrap_or(tok.text);
                let ch_val = if inner.starts_with('\\') && inner.len() >= 2 {
                    match inner.as_bytes()[1] {
                        b'n' => '\n' as u32,
                        b'r' => '\r' as u32,
                        b't' => '\t' as u32,
                        b'\\' => '\\' as u32,
                        b'\'' => '\'' as u32,
                        b'"' => '"' as u32,
                        b'b' => 0x08,
                        b'u' if inner.len() >= 6 => {
                            u32::from_str_radix(&inner[2..6], 16).unwrap_or(0)
                        }
                        other => other as u32,
                    }
                } else {
                    inner.chars().next().map(|c| c as u32).unwrap_or(0)
                };
                Ok(self.alloc_expr(Expr::CharLit {
                    value: ch_val,
                    span: tok.span,
                }))
            }
            TokenKind::StringLiteral => {
                self.cursor += 1;
                let inner_start = tok.span.start + 1;
                let inner_end = tok.span.end.saturating_sub(1).max(inner_start);
                let inner_span = Span::new(inner_start, inner_end);
                let raw = &self.source[inner_start as usize..inner_end as usize];
                let value = self.unescape_kotlin_str(raw, inner_span);
                Ok(self.alloc_expr(Expr::StringLit {
                    value,
                    span: tok.span,
                }))
            }
            TokenKind::MultiLineStringLiteral => {
                self.cursor += 1;
                let inner_start = tok.span.start + 3;
                let inner_end = tok.span.end.saturating_sub(3).max(inner_start);
                let value = TextId::from_source(inner_start, inner_end - inner_start);
                Ok(self.alloc_expr(Expr::StringLit {
                    value,
                    span: tok.span,
                }))
            }
            TokenKind::StringStart => self.parse_string_template(),
            TokenKind::This => {
                self.cursor += 1;
                let mut end_span = tok.span;
                let label = if self
                    .peek()
                    .is_some_and(|n| n.kind == TokenKind::At && n.span.start == tok.span.end)
                {
                    self.cursor += 1;
                    let id = self.parse_ident()?;
                    end_span = id.span;
                    Some(id)
                } else {
                    None
                };
                Ok(self.alloc_expr(Expr::This {
                    label,
                    span: Span::merge(tok.span, end_span),
                }))
            }
            TokenKind::Super => {
                self.cursor += 1;
                let mut end_span = tok.span;
                // Optional `super<Base>` qualifier
                if self.check(TokenKind::LAngle) {
                    let _ = self.parse_type_args_if_present()?;
                    end_span = self.tokens[self.cursor - 1].span;
                }
                let label = if self
                    .peek()
                    .is_some_and(|n| n.kind == TokenKind::At && n.span.start == end_span.end)
                {
                    self.cursor += 1;
                    let id = self.parse_ident()?;
                    end_span = id.span;
                    Some(id)
                } else {
                    None
                };
                Ok(self.alloc_expr(Expr::Super {
                    label,
                    span: Span::merge(tok.span, end_span),
                }))
            }
            TokenKind::If => self.parse_if_expr(),
            TokenKind::When => self.parse_when_expr(),
            TokenKind::Try => self.parse_try_expr(),
            TokenKind::Return => self.parse_return_expr(),
            TokenKind::Throw => {
                self.cursor += 1;
                let value = self.parse_expr()?;
                let end_span = self.pools.exprs[value.0 as usize].lookup_span(&KtFileView(&self.pools));
                Ok(self.alloc_expr(Expr::Throw {
                    value,
                    span: Span::merge(tok.span, end_span),
                }))
            }
            TokenKind::Break => {
                self.cursor += 1;
                let mut end_span = tok.span;
                let label = if self
                    .peek()
                    .is_some_and(|n| n.kind == TokenKind::At && n.span.start == tok.span.end)
                {
                    self.cursor += 1;
                    let id = self.parse_ident()?;
                    end_span = id.span;
                    Some(id)
                } else {
                    None
                };
                Ok(self.alloc_expr(Expr::Break {
                    label,
                    span: Span::merge(tok.span, end_span),
                }))
            }
            TokenKind::Continue => {
                self.cursor += 1;
                let mut end_span = tok.span;
                let label = if self
                    .peek()
                    .is_some_and(|n| n.kind == TokenKind::At && n.span.start == tok.span.end)
                {
                    self.cursor += 1;
                    let id = self.parse_ident()?;
                    end_span = id.span;
                    Some(id)
                } else {
                    None
                };
                Ok(self.alloc_expr(Expr::Continue {
                    label,
                    span: Span::merge(tok.span, end_span),
                }))
            }
            // Collection literal `[a, b]` (mostly inside annotations or Kotlin array literals)
            TokenKind::LBracket => {
                self.cursor += 1;
                self.paren_depth += 1;
                let mark = self.arg_scratch.len();
                while !self.check(TokenKind::RBracket) && !self.is_at_end() {
                    let v = match self.parse_expr() {
                        Ok(x) => x,
                        Err(e) => {
                            self.paren_depth -= 1;
                            self.arg_scratch.truncate(mark);
                            return Err(e);
                        }
                    };
                    let vspan = self.pools.exprs[v.0 as usize].lookup_span(&KtFileView(&self.pools));
                    self.arg_scratch.push(ValueArgument {
                        name: None,
                        is_spread: false,
                        value: v,
                        span: vspan,
                    });
                    if !self.match_token(TokenKind::Comma) {
                        break;
                    }
                }
                self.paren_depth -= 1;
                let rb = self.expect(TokenKind::RBracket, "Expected ']'")?;
                let args = self.commit_args(mark);
                let callee_id = self.synthetic_ident("arrayOf", tok.span);
                let callee = self.alloc_expr(Expr::Ident(callee_id));
                Ok(self.alloc_expr(Expr::Call {
                    callee,
                    type_args: TypeSlice::EMPTY,
                    args,
                    trailing_lambda: None,
                    span: Span::merge(tok.span, rb.span),
                }))
            }
            TokenKind::Object => self.parse_object_literal(),
            TokenKind::LParen => {
                self.cursor += 1;
                let inner = self.parse_expr_paren_scope()?;
                let rp = self.expect(TokenKind::RParen, "Expected ')'")?;
                Ok(self.alloc_expr(Expr::Parenthesized {
                    inner,
                    span: Span::merge(tok.span, rp.span),
                }))
            }
            TokenKind::LBrace => self.parse_lambda_expr(),
            _ if Self::is_ident_or_soft_keyword(tok.kind) => {
                let id = self.parse_ident()?;
                Ok(self.alloc_expr(Expr::Ident(id)))
            }
            _ => Err(ParseError {
                message: format!("Expected expression, got '{}'", tok.text),
                span: tok.span,
            }),
        }
    }

    fn parse_string_template(&mut self) -> Result<ExprId, ParseError> {
        let start_tok = self.expect(TokenKind::StringStart, "Expected string start")?;
        let is_triple = start_tok.text == "\"\"\"";
        let mark = self.template_scratch.len();
        while !self.check(TokenKind::StringEnd) && !self.is_at_end() {
            if self.check(TokenKind::StringContent) {
                let tok = self.advance();
                let tid = if is_triple {
                    self.text_from_tok_slice(tok.span)
                } else {
                    self.unescape_kotlin_str(tok.text, tok.span)
                };
                self.template_scratch.push(StringTemplatePart::Literal(tid));
            } else if self.match_token(TokenKind::TemplateExprStart) {
                let e = self.parse_expr()?;
                self.expect(
                    TokenKind::TemplateExprEnd,
                    "Expected end of template expression",
                )?;
                self.template_scratch.push(StringTemplatePart::Expr(e));
            } else {
                break;
            }
        }
        let end_tok = self.expect(TokenKind::StringEnd, "Expected closing quote")?;
        let parts = self.commit_template_parts(mark);
        Ok(self.alloc_expr(Expr::StringTemplate {
            parts,
            span: Span::merge(start_tok.span, end_tok.span),
        }))
    }

    fn parse_if_expr(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::If, "Expected 'if'")?;
        self.expect(TokenKind::LParen, "Expected '(' after 'if'")?;
        let condition = self.parse_expr_paren_scope()?;
        self.expect(TokenKind::RParen, "Expected ')' after if condition")?;
        let then_branch = self.parse_branch_expr()?;
        let mut end_span =
            self.pools.exprs[then_branch.0 as usize].lookup_span(&KtFileView(&self.pools));
        let else_branch = if self.match_token(TokenKind::Else) {
            let eb = self.parse_branch_expr()?;
            end_span = self.pools.exprs[eb.0 as usize].lookup_span(&KtFileView(&self.pools));
            Some(eb)
        } else {
            None
        };
        Ok(self.alloc_expr(Expr::If {
            condition,
            then_branch,
            else_branch,
            span: Span::merge(kw.span, end_span),
        }))
    }

    fn parse_anonymous_fun(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::Fun, "Expected 'fun'")?;
        let _type_params = self.parse_type_params()?;
        let receiver_type = if !self.check(TokenKind::LParen) {
            let ty = self.parse_type_ref()?;
            if self.match_token(TokenKind::SafeNav) {
                let s = self.tokens[self.cursor - 1].span;
                Some(self.alloc_type(TypeRef::Nullable {
                    inner: ty,
                    span: Span::merge(self.pools.types[ty.0 as usize].span(), s),
                }))
            } else {
                self.expect(TokenKind::Dot, "Expected '.' after anonymous function receiver")?;
                Some(ty)
            }
        } else {
            None
        };
        let params = self.parse_value_params(false)?;
        let return_type = if self.match_token(TokenKind::Colon) {
            Some(self.parse_type_ref()?)
        } else {
            None
        };
        let (body, end_span) = if self.check(TokenKind::LBrace) {
            let blk = self.parse_block()?;
            let s = self.pools.blocks[blk.0 as usize].span;
            (FunctionBody::Block(blk), s)
        } else {
            self.expect(TokenKind::Assign, "Expected '{' or '=' in anonymous function")?;
            let e = self.parse_expr()?;
            let s = self.pools.exprs[e.0 as usize].lookup_span(&KtFileView(&self.pools));
            (FunctionBody::Expr(e), s)
        };
        Ok(self.alloc_expr(Expr::AnonymousFun {
            receiver_type,
            params,
            return_type,
            body,
            span: Span::merge(kw.span, end_span),
        }))
    }

    fn parse_when_expr(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::When, "Expected 'when'")?;
        let mut subject_var = None;
        let subject = if self.match_token(TokenKind::LParen) {
            self.skip_annotations();
            if self.match_token(TokenKind::Val) {
                let v = self.parse_ident()?;
                if self.match_token(TokenKind::Colon) {
                    let _ = self.parse_type_ref()?;
                }
                self.expect(TokenKind::Assign, "Expected '=' in when subject variable")?;
                subject_var = Some(v);
            }
            let s = self.parse_expr_paren_scope()?;
            self.expect(TokenKind::RParen, "Expected ')' after when subject")?;
            Some(s)
        } else {
            None
        };
        self.expect(TokenKind::LBrace, "Expected '{' after when")?;
        let entry_mark = self.when_entry_scratch.len();
        while !self.check(TokenKind::RBrace) && !self.is_at_end() {
            self.skip_semicolons();
            if self.check(TokenKind::RBrace) {
                break;
            }
            let entry_start = self.current_span();
            let mut is_else = false;
            let cond_mark = self.when_cond_scratch.len();
            if self.match_token(TokenKind::Else) {
                is_else = true;
            } else {
                loop {
                    if self.check(TokenKind::Arrow) {
                        break; // allow trailing comma before `->`
                    }
                    let cond = if self.match_token(TokenKind::Is) {
                        let tr = self.parse_type_ref()?;
                        WhenCondition::Is {
                            negated: false,
                            type_ref: tr,
                        }
                    } else if self.match_token(TokenKind::NotIs) {
                        let tr = self.parse_type_ref()?;
                        WhenCondition::Is {
                            negated: true,
                            type_ref: tr,
                        }
                    } else if self.match_token(TokenKind::In) {
                        let r = self.parse_expr()?;
                        WhenCondition::In {
                            negated: false,
                            range: r,
                        }
                    } else if self.match_token(TokenKind::NotIn) {
                        let r = self.parse_expr()?;
                        WhenCondition::In {
                            negated: true,
                            range: r,
                        }
                    } else {
                        let e = self.parse_expr()?;
                        WhenCondition::Expr(e)
                    };
                    self.when_cond_scratch.push(cond);
                    if !self.match_token(TokenKind::Comma) {
                        break;
                    }
                }
            }
            let conditions = self.commit_when_conds(cond_mark);
            // Kotlin 2.1+ guard conditions: `is Foo if x > 0 -> ...`
            if self.match_token(TokenKind::If) {
                let _guard = self.parse_expr()?;
            }
            self.expect(TokenKind::Arrow, "Expected '->' in when branch")?;
            let body = self.parse_branch_expr()?;
            let end_span = self.pools.exprs[body.0 as usize].lookup_span(&KtFileView(&self.pools));
            self.when_entry_scratch.push(WhenEntry {
                conditions,
                is_else,
                body,
                span: Span::merge(entry_start, end_span),
            });
            self.skip_semicolons();
        }
        let rbrace = self.expect(TokenKind::RBrace, "Expected '}' after when")?;
        let entries = self.commit_when_entries(entry_mark);
        Ok(self.alloc_expr(Expr::When {
            subject,
            subject_var,
            entries,
            span: Span::merge(kw.span, rbrace.span),
        }))
    }

    fn parse_try_expr(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::Try, "Expected 'try'")?;
        let try_block = self.parse_block()?;
        let mut end_span = self.pools.blocks[try_block.0 as usize].span;
        let catch_mark = self.catch_scratch.len();
        while self.match_token(TokenKind::Catch) {
            let c_start = self.tokens[self.cursor - 1].span;
            self.expect(TokenKind::LParen, "Expected '(' after catch")?;
            self.skip_annotations();
            let param_name = self.parse_ident()?;
            self.expect(TokenKind::Colon, "Expected ':' in catch parameter")?;
            let param_type = self.parse_type_ref()?;
            let _ = self.match_token(TokenKind::Comma);
            self.expect(TokenKind::RParen, "Expected ')' after catch parameter")?;
            let block = self.parse_block()?;
            end_span = self.pools.blocks[block.0 as usize].span;
            self.catch_scratch.push(CatchClause {
                param_name,
                param_type,
                block,
                span: Span::merge(c_start, end_span),
            });
        }
        let catch_clauses = self.commit_catches(catch_mark);
        let finally_block = if self.match_token(TokenKind::Finally) {
            let b = self.parse_block()?;
            end_span = self.pools.blocks[b.0 as usize].span;
            Some(b)
        } else {
            None
        };
        Ok(self.alloc_expr(Expr::TryCatch {
            try_block,
            catch_clauses,
            finally_block,
            span: Span::merge(kw.span, end_span),
        }))
    }

    fn parse_return_expr(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::Return, "Expected 'return'")?;
        let mut end_span = kw.span;
        let label = if self
            .peek()
            .is_some_and(|n| n.kind == TokenKind::At && n.span.start == kw.span.end)
        {
            self.cursor += 1;
            let id = self.parse_ident()?;
            end_span = id.span;
            Some(id)
        } else {
            None
        };
        let mut value = None;
        if let Some(next) = self.peek() {
            let same_line = !self.has_newline_between(end_span.end, next.span.start);
            if same_line
                && !matches!(
                    next.kind,
                    TokenKind::RBrace
                        | TokenKind::RParen
                        | TokenKind::RBracket
                        | TokenKind::Semicolon
                        | TokenKind::Comma
                        | TokenKind::Else
                )
            {
                let v = self.parse_expr()?;
                end_span = self.pools.exprs[v.0 as usize].lookup_span(&KtFileView(&self.pools));
                value = Some(v);
            }
        }
        Ok(self.alloc_expr(Expr::Return {
            label,
            value,
            span: Span::merge(kw.span, end_span),
        }))
    }

    fn parse_object_literal(&mut self) -> Result<ExprId, ParseError> {
        let kw = self.expect(TokenKind::Object, "Expected 'object'")?;
        let super_types = if self.match_token(TokenKind::Colon) {
            self.parse_super_types()?
        } else {
            SuperSlice::EMPTY
        };
        let (init_blocks, members, end_span) = if self.match_token(TokenKind::LBrace) {
            let mark = self.decl_id_scratch.len();
            let init_mark = self.block_id_scratch.len();
            while !self.check(TokenKind::RBrace) && !self.is_at_end() {
                self.skip_annotations();
                self.skip_semicolons();
                if self.check(TokenKind::RBrace) {
                    break;
                }
                if self.check(TokenKind::Init)
                    && self.peek_at(1).is_some_and(|t| t.kind == TokenKind::LBrace)
                {
                    self.cursor += 1;
                    let blk = self.parse_block()?;
                    self.block_id_scratch.push(blk);
                    self.skip_semicolons();
                    continue;
                }
                let d = self.parse_top_level_declaration()?;
                self.decl_id_scratch.push(d);
                self.skip_semicolons();
            }
            let rb = self.expect(TokenKind::RBrace, "Expected '}'")?;
            (
                self.commit_block_ids(init_mark),
                self.commit_decl_ids(mark),
                rb.span,
            )
        } else {
            (BlockSlice::EMPTY, DeclSlice::EMPTY, kw.span)
        };
        Ok(self.alloc_expr(Expr::ObjectLiteral {
            super_types,
            init_blocks,
            members,
            span: Span::merge(kw.span, end_span),
        }))
    }

    fn looks_like_lambda_header_at(&self, mut i: usize) -> bool {
        if self.tokens.get(i).is_some_and(|t| t.kind == TokenKind::Arrow) {
            return true;
        }
        let mut paren_depth = 0u32;
        let mut angle_depth = 0u32;
        while let Some(tok) = self.tokens.get(i) {
            match tok.kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => {
                    if paren_depth == 0 {
                        return false;
                    }
                    paren_depth -= 1;
                }
                TokenKind::LAngle => angle_depth += 1,
                TokenKind::RAngle => {
                    if angle_depth == 0 {
                        return false;
                    }
                    angle_depth -= 1;
                }
                TokenKind::Arrow if paren_depth == 0 && angle_depth == 0 => return true,
                TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::Semicolon
                | TokenKind::Assign
                | TokenKind::Return
                | TokenKind::Fun
                | TokenKind::Val
                | TokenKind::Var
                | TokenKind::If
                | TokenKind::When
                | TokenKind::For
                | TokenKind::While
                | TokenKind::Try => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_lambda_expr(&mut self) -> Result<ExprId, ParseError> {
        let lbrace = self.expect(TokenKind::LBrace, "Expected '{'")?;
        let params = if self.looks_like_lambda_header_at(self.cursor) {
            let mark = self.param_scratch.len();
            while !self.check(TokenKind::Arrow) && !self.is_at_end() {
                self.skip_annotations();
                if self.check(TokenKind::Arrow) {
                    break;
                }
                let (name, destructuring, mut end_span) = if self.check(TokenKind::LParen) || self.check(TokenKind::LBracket) {
                    let (open, close) = if self.check(TokenKind::LBracket) {
                        (TokenKind::LBracket, TokenKind::RBracket)
                    } else {
                        (TokenKind::LParen, TokenKind::RParen)
                    };
                    let (dnames, dspan) = self.parse_destructuring_idents(open, close)?;
                    let first = if !dnames.is_empty() {
                        self.pools.idents[dnames.start as usize]
                    } else {
                        self.synthetic_ident("_p", dspan)
                    };
                    (first, dnames, dspan)
                } else {
                    let id = self.parse_ident()?;
                    (id, IdentSlice::EMPTY, id.span)
                };
                let type_ref = if self.match_token(TokenKind::Colon) {
                    let ty = self.parse_type_ref()?;
                    end_span = self.pools.types[ty.0 as usize].span();
                    Some(ty)
                } else {
                    None
                };
                self.param_scratch.push(ValueParam {
                    modifiers: ModSlice::EMPTY,
                    is_val: false,
                    is_var: false,
                    is_vararg: false,
                    name,
                    destructuring,
                    type_ref,
                    default_value: None,
                    span: Span::merge(name.span, end_span),
                });
                if !self.match_token(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::Arrow, "Expected '->' in lambda")?;
            self.commit_params(mark)
        } else {
            ParamSlice::EMPTY
        };

        let stmt_mark = self.stmt_scratch.len();
        while !self.check(TokenKind::RBrace) && !self.is_at_end() {
            self.skip_semicolons();
            if self.check(TokenKind::RBrace) {
                break;
            }
            let stmt = self.parse_statement()?;
            self.stmt_scratch.push(stmt);
            self.skip_semicolons();
        }
        let rbrace = self.expect(TokenKind::RBrace, "Expected '}' closing lambda")?;
        let stmts = self.commit_stmts(stmt_mark);
        let blk_span = Span::merge(lbrace.span, rbrace.span);
        let body = self.alloc_block(Block {
            statements: stmts,
            span: blk_span,
        });
        Ok(self.alloc_expr(Expr::Lambda {
            params,
            body,
            span: blk_span,
        }))
    }
}

/// Internal zero-cost view adapter used during span queries while building pools.
struct KtFileView<'a>(&'a AstPools);

trait SpanLookup {
    fn lookup_span(&self, v: &KtFileView<'_>) -> Span;
}

impl SpanLookup for Expr {
    #[inline]
    fn lookup_span(&self, v: &KtFileView<'_>) -> Span {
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
            Self::Block(bid) => v.0.blocks[bid.0 as usize].span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_package_imports_and_function() {
        let src = r#"
            package com.example
            import k3.runtime.*
            fun main() {
                val x = 1 + 2 * 3
                println("hello $x")
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        assert_eq!(file.str(file.package_name), "com.example");
        assert_eq!(file.imports(file.imports).len(), 1);
        assert!(file.imports(file.imports)[0].is_wildcard);
        assert_eq!(file.decl_ids(file.declarations).len(), 1);
    }

    #[test]
    fn parse_data_class_and_interface() {
        let src = r#"
            interface Greeter { fun greet(): String }
            data class Person(val name: String, val age: Int = 20) : Greeter {
                override fun greet(): String = "Hi $name"
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        assert_eq!(file.decl_ids(file.declarations).len(), 2);
        match file.decl(file.decl_ids(file.declarations)[1]) {
            Declaration::Class(cls) => {
                assert_eq!(cls.kind, ClassKind::DataClass);
                assert_eq!(file.params(cls.primary_ctor_params).len(), 2);
                assert_eq!(file.supers(cls.super_types).len(), 1);
            }
            _ => panic!("expected class"),
        }
    }

    #[test]
    fn parse_when_and_lambdas() {
        let src = r#"
            fun classify(x: Any?): String {
                val list = listOf(1, 2, 3)
                val doubled = list.map { n -> n * 2 }
                return when (x) {
                    null -> "null"
                    is Int -> "int"
                    in 1..10 -> "range"
                    else -> "other"
                }
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        assert_eq!(file.decl_ids(file.declarations).len(), 1);
    }

    #[test]
    fn parse_generic_vs_comparison_disambiguation() {
        let src = r#"
            fun <T> id(x: T): T = x
            fun test(): Boolean {
                val a = id<Int>(42)
                return a < 100 && a > 0
            }
        "#;
        let file = Parser::from_source(src).unwrap().parse_file().unwrap();
        assert_eq!(file.decl_ids(file.declarations).len(), 2);
    }
}
