use crate::span::Span;
use crate::token::{TokenKind, lookup_keyword};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Token<'src> {
    pub kind: TokenKind,
    pub text: &'src str,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LexError<'src> {
    pub span: Span,
    pub text: &'src str,
}

const IDENT_START: [bool; 256] = {
    let mut t = [false; 256];
    let mut b = b'a';
    while b <= b'z' {
        t[b as usize] = true;
        b += 1;
    }
    b = b'A';
    while b <= b'Z' {
        t[b as usize] = true;
        b += 1;
    }
    t[b'_' as usize] = true;
    t
};

const IDENT_CONT: [bool; 256] = {
    let mut t = IDENT_START;
    let mut b = b'0';
    while b <= b'9' {
        t[b as usize] = true;
        b += 1;
    }
    t
};

const HEX_DIGIT: [bool; 256] = {
    let mut t = [false; 256];
    let mut b = b'0';
    while b <= b'9' {
        t[b as usize] = true;
        b += 1;
    }
    b = b'a';
    while b <= b'f' {
        t[b as usize] = true;
        b += 1;
    }
    b = b'A';
    while b <= b'F' {
        t[b as usize] = true;
        b += 1;
    }
    t
};

pub struct Lexer<'src> {
    source: &'src str,
    bytes: &'src [u8],
    pos: usize,
    pub last_error: Option<LexError<'src>>,
}

impl<'src> Lexer<'src> {
    #[inline]
    pub fn new(source: &'src str) -> Self {
        Self {
            source,
            bytes: source.as_bytes(),
            pos: 0,
            last_error: None,
        }
    }

    pub fn tokenize(&mut self) -> Result<Vec<Token<'src>>, LexError<'src>> {
        let mut tokens = Vec::with_capacity((self.bytes.len() / 4).max(16));
        // Skip optional Unix shebang line at byte 0 (`#!/usr/bin/env kotlin`)
        if self.bytes.starts_with(b"#!") {
            let mut p = 2;
            while p < self.bytes.len() && self.bytes[p] != b'\n' {
                p += 1;
            }
            self.pos = p;
        }
        self.tokenize_mode(&mut tokens, None)?;
        Ok(tokens)
    }

    #[inline(always)]
    fn slice(&self, start: usize, end: usize) -> &'src str {
        &self.source[start..end]
    }

    fn skip_trivia(&mut self) {
        let src = self.bytes;
        let n = src.len();
        let mut pos = self.pos;
        while pos < n {
            let c = src[pos];
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0c) {
                pos += 1;
                continue;
            }
            if c == b'/' && pos + 1 < n {
                let next = src[pos + 1];
                if next == b'/' {
                    pos += 2;
                    while pos < n && src[pos] != b'\n' && src[pos] != b'\r' {
                        pos += 1;
                    }
                    continue;
                } else if next == b'*' {
                    let mut i = pos + 2;
                    let mut depth = 1usize;
                    while i + 1 < n && depth > 0 {
                        if src[i] == b'/' && src[i + 1] == b'*' {
                            depth += 1;
                            i += 2;
                        } else if src[i] == b'*' && src[i + 1] == b'/' {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    if depth == 0 {
                        pos = i;
                        continue;
                    }
                }
            }
            break;
        }
        self.pos = pos;
    }

    #[inline(always)]
    fn advance_char_len(b: u8) -> usize {
        if b < 0x80 {
            1
        } else if b < 0xE0 {
            2
        } else if b < 0xF0 {
            3
        } else {
            4
        }
    }

    fn next_raw_token(&mut self) -> Result<Option<Token<'src>>, LexError<'src>> {
        self.skip_trivia();
        let src = self.bytes;
        let n = src.len();
        if self.pos >= n {
            return Ok(None);
        }

        let start = self.pos;
        let c = src[start];

        // Multi-dollar string prefix (`$$"..."` or `$$"""..."""`, Kotlin 2.1+)
        if c == b'$' {
            let mut d = start;
            while d < n && src[d] == b'$' {
                d += 1;
            }
            if d > start && d < n && src[d] == b'"' {
                if d + 2 < n && src[d + 1] == b'"' && src[d + 2] == b'"' {
                    self.pos = d + 3;
                    return Ok(Some(Token {
                        kind: TokenKind::TripleQuote,
                        text: self.slice(start, self.pos),
                        span: Span::new(start as u32, self.pos as u32),
                    }));
                }
                self.pos = d + 1;
                return Ok(Some(Token {
                    kind: TokenKind::Quote,
                    text: self.slice(start, self.pos),
                    span: Span::new(start as u32, self.pos as u32),
                }));
            }
        }

        // Triple quote or single quote
        if c == b'"' {
            if start + 2 < n && src[start + 1] == b'"' && src[start + 2] == b'"' {
                self.pos = start + 3;
                return Ok(Some(Token {
                    kind: TokenKind::TripleQuote,
                    text: self.slice(start, self.pos),
                    span: Span::new(start as u32, self.pos as u32),
                }));
            }
            self.pos = start + 1;
            return Ok(Some(Token {
                kind: TokenKind::Quote,
                text: self.slice(start, self.pos),
                span: Span::new(start as u32, self.pos as u32),
            }));
        }

        // Identifiers and Keywords (ASCII + non-ASCII Unicode letters)
        if IDENT_START[c as usize] || c >= 0x80 {
            let mut end = start + Self::advance_char_len(c).min(n - start);
            while end < n {
                let b = src[end];
                if IDENT_CONT[b as usize] {
                    end += 1;
                } else if b >= 0x80 {
                    end += Self::advance_char_len(b).min(n - end);
                } else {
                    break;
                }
            }
            let word = &src[start..end];
            if word == b"as" && end < n && src[end] == b'?' {
                self.pos = end + 1;
                return Ok(Some(Token {
                    kind: TokenKind::AsSafe,
                    text: self.slice(start, self.pos),
                    span: Span::new(start as u32, self.pos as u32),
                }));
            }
            self.pos = end;
            let kind = lookup_keyword(word);
            return Ok(Some(Token {
                kind,
                text: self.slice(start, end),
                span: Span::new(start as u32, end as u32),
            }));
        }

        // Backticked identifier
        if c == b'`' {
            let mut end = start + 1;
            while end < n && src[end] != b'`' && src[end] != b'\r' && src[end] != b'\n' {
                end += Self::advance_char_len(src[end]);
            }
            if end < n && src[end] == b'`' {
                end += 1;
                self.pos = end;
                return Ok(Some(Token {
                    kind: TokenKind::Identifier,
                    text: self.slice(start, end),
                    span: Span::new(start as u32, end as u32),
                }));
            }
        }

        // Numeric literals (including leading-dot floats like `.5` / `.5f`)
        if c.is_ascii_digit() || (c == b'.' && start + 1 < n && src[start + 1].is_ascii_digit()) {
            return Ok(Some(self.lex_number(start)));
        }

        // Character literal (including `\uXXXX` unicode escapes)
        if c == b'\'' {
            let mut i = start + 1;
            if i < n && src[i] == b'\\' {
                i += 1;
                if i < n && src[i] == b'u' {
                    i += 1;
                    let mut h = 0;
                    while h < 4 && i < n && HEX_DIGIT[src[i] as usize] {
                        i += 1;
                        h += 1;
                    }
                } else if i < n {
                    i += Self::advance_char_len(src[i]);
                }
            } else if i < n && src[i] != b'\'' && src[i] != b'\r' && src[i] != b'\n' {
                i += Self::advance_char_len(src[i]);
            }
            if i < n && src[i] == b'\'' && i > start + 1 {
                self.pos = i + 1;
                return Ok(Some(Token {
                    kind: TokenKind::CharLiteral,
                    text: self.slice(start, self.pos),
                    span: Span::new(start as u32, self.pos as u32),
                }));
            }
            self.pos = n.min(start + 1);
            let err = LexError {
                span: Span::new(start as u32, self.pos as u32),
                text: self.slice(start, self.pos),
            };
            self.last_error = Some(err);
            return Err(err);
        }

        let next = if start + 1 < n { src[start + 1] } else { 0 };
        let next2 = if start + 2 < n { src[start + 2] } else { 0 };

        let kind = match c {
            b'(' => {
                self.pos = start + 1;
                TokenKind::LParen
            }
            b')' => {
                self.pos = start + 1;
                TokenKind::RParen
            }
            b'{' => {
                self.pos = start + 1;
                TokenKind::LBrace
            }
            b'}' => {
                self.pos = start + 1;
                TokenKind::RBrace
            }
            b'[' => {
                self.pos = start + 1;
                TokenKind::LBracket
            }
            b']' => {
                self.pos = start + 1;
                TokenKind::RBracket
            }
            b',' => {
                self.pos = start + 1;
                TokenKind::Comma
            }
            b';' => {
                self.pos = start + 1;
                TokenKind::Semicolon
            }
            b'@' => {
                self.pos = start + 1;
                TokenKind::At
            }
            b'<' => {
                if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::LessEq
                } else {
                    self.pos = start + 1;
                    TokenKind::LAngle
                }
            }
            b'>' => {
                if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::GreaterEq
                } else {
                    self.pos = start + 1;
                    TokenKind::RAngle
                }
            }
            b'.' => {
                if next == b'.' && next2 == b'<' {
                    self.pos = start + 3;
                    TokenKind::DotDotLess
                } else if next == b'.' {
                    self.pos = start + 2;
                    TokenKind::DotDot
                } else {
                    self.pos = start + 1;
                    TokenKind::Dot
                }
            }
            b':' => {
                if next == b':' {
                    self.pos = start + 2;
                    TokenKind::ColonColon
                } else {
                    self.pos = start + 1;
                    TokenKind::Colon
                }
            }
            b'?' => {
                if next == b'.' {
                    self.pos = start + 2;
                    TokenKind::SafeNav
                } else if next == b':' {
                    self.pos = start + 2;
                    TokenKind::Elvis
                } else {
                    self.pos = start + 1;
                    TokenKind::Question
                }
            }
            b'=' => {
                if next == b'=' && next2 == b'=' {
                    self.pos = start + 3;
                    TokenKind::EqEqEq
                } else if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::EqEq
                } else if next == b'>' {
                    self.pos = start + 2;
                    TokenKind::DoubleArrow
                } else {
                    self.pos = start + 1;
                    TokenKind::Assign
                }
            }
            b'!' => {
                if next == b'=' && next2 == b'=' {
                    self.pos = start + 3;
                    TokenKind::ExclEqEq
                } else if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::ExclEq
                } else if next == b'!' {
                    self.pos = start + 2;
                    TokenKind::BangBang
                } else if next == b'i'
                    && next2 == b'n'
                    && (start + 3 >= n || !IDENT_CONT[src[start + 3] as usize])
                {
                    self.pos = start + 3;
                    TokenKind::NotIn
                } else if next == b'i'
                    && next2 == b's'
                    && (start + 3 >= n || !IDENT_CONT[src[start + 3] as usize])
                {
                    self.pos = start + 3;
                    TokenKind::NotIs
                } else {
                    self.pos = start + 1;
                    TokenKind::Excl
                }
            }
            b'+' => {
                if next == b'+' {
                    self.pos = start + 2;
                    TokenKind::PlusPlus
                } else if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::PlusAssign
                } else {
                    self.pos = start + 1;
                    TokenKind::Plus
                }
            }
            b'-' => {
                if next == b'-' {
                    self.pos = start + 2;
                    TokenKind::MinusMinus
                } else if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::MinusAssign
                } else if next == b'>' {
                    self.pos = start + 2;
                    TokenKind::Arrow
                } else {
                    self.pos = start + 1;
                    TokenKind::Minus
                }
            }
            b'*' => {
                if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::StarAssign
                } else {
                    self.pos = start + 1;
                    TokenKind::Star
                }
            }
            b'/' => {
                if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::SlashAssign
                } else {
                    self.pos = start + 1;
                    TokenKind::Slash
                }
            }
            b'%' => {
                if next == b'=' {
                    self.pos = start + 2;
                    TokenKind::PercentAssign
                } else {
                    self.pos = start + 1;
                    TokenKind::Percent
                }
            }
            b'&' => {
                if next == b'&' {
                    self.pos = start + 2;
                    TokenKind::AndAnd
                } else {
                    self.pos = start + 1;
                    TokenKind::Amp
                }
            }
            b'|' if next == b'|' => {
                self.pos = start + 2;
                TokenKind::OrOr
            }
            _ => {
                let clen = Self::advance_char_len(c).min(n - start);
                self.pos = start + clen;
                let err = LexError {
                    span: Span::new(start as u32, self.pos as u32),
                    text: self.slice(start, self.pos),
                };
                self.last_error = Some(err);
                return Err(err);
            }
        };

        Ok(Some(Token {
            kind,
            text: self.slice(start, self.pos),
            span: Span::new(start as u32, self.pos as u32),
        }))
    }

    fn lex_number(&mut self, start: usize) -> Token<'src> {
        let src = self.bytes;
        let n = src.len();

        if src[start] == b'0' && start + 1 < n && matches!(src[start + 1], b'x' | b'X') {
            let mut i = start + 2;
            let dstart = i;
            while i < n && (HEX_DIGIT[src[i] as usize] || src[i] == b'_') {
                i += 1;
            }
            if i > dstart {
                if i < n && matches!(src[i], b'u' | b'U') {
                    i += 1;
                }
                if i < n && matches!(src[i], b'l' | b'L') {
                    i += 1;
                }
                self.pos = i;
                return Token {
                    kind: TokenKind::IntegerLiteral,
                    text: self.slice(start, i),
                    span: Span::new(start as u32, i as u32),
                };
            }
        }

        if src[start] == b'0' && start + 1 < n && matches!(src[start + 1], b'b' | b'B') {
            let mut i = start + 2;
            let dstart = i;
            while i < n && matches!(src[i], b'0' | b'1' | b'_') {
                i += 1;
            }
            if i > dstart {
                if i < n && matches!(src[i], b'u' | b'U') {
                    i += 1;
                }
                if i < n && matches!(src[i], b'l' | b'L') {
                    i += 1;
                }
                self.pos = i;
                return Token {
                    kind: TokenKind::IntegerLiteral,
                    text: self.slice(start, i),
                    span: Span::new(start as u32, i as u32),
                };
            }
        }

        let mut i = start;
        let mut is_float = false;
        if src[i] == b'.' {
            is_float = true;
            i += 1;
            while i < n && (src[i].is_ascii_digit() || src[i] == b'_') {
                i += 1;
            }
        } else {
            while i < n && (src[i].is_ascii_digit() || src[i] == b'_') {
                i += 1;
            }
            if i + 1 < n && src[i] == b'.' && src[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < n && (src[i].is_ascii_digit() || src[i] == b'_') {
                    i += 1;
                }
            }
        }

        if i < n && matches!(src[i], b'e' | b'E') {
            let mut exp_i = i + 1;
            if exp_i < n && matches!(src[exp_i], b'+' | b'-') {
                exp_i += 1;
            }
            if exp_i < n && src[exp_i].is_ascii_digit() {
                is_float = true;
                i = exp_i;
                while i < n && (src[i].is_ascii_digit() || src[i] == b'_') {
                    i += 1;
                }
            }
        }

        if is_float || (i < n && matches!(src[i], b'f' | b'F')) {
            if i < n && matches!(src[i], b'f' | b'F') {
                i += 1;
            }
            self.pos = i;
            return Token {
                kind: TokenKind::FloatLiteral,
                text: self.slice(start, i),
                span: Span::new(start as u32, i as u32),
            };
        }

        if i < n && matches!(src[i], b'u' | b'U') {
            i += 1;
        }
        if i < n && matches!(src[i], b'l' | b'L') {
            i += 1;
        }
        self.pos = i;
        Token {
            kind: TokenKind::IntegerLiteral,
            text: self.slice(start, i),
            span: Span::new(start as u32, i as u32),
        }
    }

    fn tokenize_mode(
        &mut self,
        tokens: &mut Vec<Token<'src>>,
        mut brace_depth: Option<&mut usize>,
    ) -> Result<(), LexError<'src>> {
        while let Some(tok) = self.next_raw_token()? {
            match tok.kind {
                TokenKind::Quote => {
                    let prefix_dollars = tok.text.bytes().take_while(|&b| b == b'$').count();
                    self.handle_string(
                        tok.span.start as usize + prefix_dollars,
                        false,
                        prefix_dollars.max(1),
                        tokens,
                    )?;
                }
                TokenKind::TripleQuote => {
                    let prefix_dollars = tok.text.bytes().take_while(|&b| b == b'$').count();
                    self.handle_string(
                        tok.span.start as usize + prefix_dollars,
                        true,
                        prefix_dollars.max(1),
                        tokens,
                    )?;
                }
                TokenKind::LBrace => {
                    if let Some(d) = brace_depth.as_deref_mut() {
                        *d += 1;
                    }
                    tokens.push(tok);
                }
                TokenKind::RBrace => {
                    if let Some(d) = brace_depth.as_deref_mut() {
                        if *d == 0 {
                            return Ok(());
                        }
                        *d -= 1;
                    }
                    tokens.push(tok);
                }
                _ => tokens.push(tok),
            }
        }
        Ok(())
    }

    #[inline]
    fn is_triple_closing_at(src: &[u8], pos: usize) -> bool {
        // In Kotlin raw strings, `""""` has 1 content quote followed by closing `"""`.
        // So `pos` is the closing delimiter iff src[pos..pos+3] == `"""` AND src[pos+3] != `"`!
        pos + 3 <= src.len()
            && src[pos] == b'"'
            && src[pos + 1] == b'"'
            && src[pos + 2] == b'"'
            && (pos + 3 >= src.len() || src[pos + 3] != b'"')
    }

    #[inline]
    fn match_interp_dollars(src: &[u8], pos: usize, dollar_count: usize) -> bool {
        if pos + dollar_count >= src.len() {
            return false;
        }
        for k in 0..dollar_count {
            if src[pos + k] != b'$' {
                return false;
            }
        }
        let next = src[pos + dollar_count];
        next == b'{' || IDENT_START[next as usize] || next >= 0x80
    }

    fn handle_string(
        &mut self,
        quote_start: usize,
        is_triple: bool,
        dollar_count: usize,
        tokens: &mut Vec<Token<'src>>,
    ) -> Result<(), LexError<'src>> {
        let delim: &[u8] = if is_triple { b"\"\"\"" } else { b"\"" };
        let delim_len = delim.len();
        let content_start = quote_start + delim_len;
        let src = self.bytes;
        let len = src.len();

        let is_close = |p: usize| -> bool {
            if is_triple {
                Self::is_triple_closing_at(src, p)
            } else {
                p < len && src[p] == b'"'
            }
        };

        let mut has_interpolation = false;
        let mut i = content_start;
        let mut closing_pos: Option<usize> = None;

        while i < len {
            if is_close(i) {
                closing_pos = Some(i);
                break;
            }
            if !is_triple && src[i] == b'\\' {
                i += 1;
                if i < len {
                    i += Self::advance_char_len(src[i]);
                }
                continue;
            }
            if Self::match_interp_dollars(src, i, dollar_count) {
                has_interpolation = true;
                break;
            }
            i += Self::advance_char_len(src[i]);
        }

        if !has_interpolation {
            let close = match closing_pos {
                Some(p) => p,
                None => {
                    let mut found = None;
                    while i < len {
                        if is_close(i) {
                            found = Some(i);
                            break;
                        }
                        if !is_triple && src[i] == b'\\' {
                            i += 1;
                            if i < len {
                                i += Self::advance_char_len(src[i]);
                            }
                            continue;
                        }
                        i += Self::advance_char_len(src[i]);
                    }
                    found.unwrap_or(len)
                }
            };
            let end_pos = (close + delim_len).min(len);
            let kind = if is_triple {
                TokenKind::MultiLineStringLiteral
            } else {
                TokenKind::StringLiteral
            };
            tokens.push(Token {
                kind,
                text: self.slice(quote_start, end_pos),
                span: Span::new(quote_start as u32, end_pos as u32),
            });
            self.pos = end_pos;
            return Ok(());
        }

        tokens.push(Token {
            kind: TokenKind::StringStart,
            text: self.slice(quote_start, content_start),
            span: Span::new(quote_start as u32, content_start as u32),
        });

        let mut pos = content_start;
        while pos < len {
            if is_close(pos) {
                let end_pos = pos + delim_len;
                tokens.push(Token {
                    kind: TokenKind::StringEnd,
                    text: self.slice(pos, end_pos),
                    span: Span::new(pos as u32, end_pos as u32),
                });
                self.pos = end_pos;
                return Ok(());
            }

            if Self::match_interp_dollars(src, pos, dollar_count)
                && src[pos + dollar_count] == b'{'
            {
                let expr_start = pos + dollar_count + 1;
                tokens.push(Token {
                    kind: TokenKind::TemplateExprStart,
                    text: self.slice(pos, expr_start),
                    span: Span::new(pos as u32, expr_start as u32),
                });
                self.pos = expr_start;
                let mut depth = 0usize;
                self.tokenize_mode(tokens, Some(&mut depth))?;
                let rbrace_end = self.pos;
                let rbrace_start = rbrace_end.saturating_sub(1);
                tokens.push(Token {
                    kind: TokenKind::TemplateExprEnd,
                    text: self.slice(rbrace_start, rbrace_end),
                    span: Span::new(rbrace_start as u32, rbrace_end as u32),
                });
                pos = rbrace_end;
            } else if Self::match_interp_dollars(src, pos, dollar_count) {
                let start_id = pos + dollar_count;
                let mut end_id = start_id;
                while end_id < len {
                    let b = src[end_id];
                    if IDENT_CONT[b as usize] {
                        end_id += 1;
                    } else if b >= 0x80 {
                        end_id += Self::advance_char_len(b).min(len - end_id);
                    } else {
                        break;
                    }
                }
                tokens.push(Token {
                    kind: TokenKind::TemplateExprStart,
                    text: self.slice(pos, start_id),
                    span: Span::new(pos as u32, start_id as u32),
                });
                tokens.push(Token {
                    kind: TokenKind::Identifier,
                    text: self.slice(start_id, end_id),
                    span: Span::new(start_id as u32, end_id as u32),
                });
                tokens.push(Token {
                    kind: TokenKind::TemplateExprEnd,
                    text: "",
                    span: Span::new(end_id as u32, end_id as u32),
                });
                pos = end_id;
                self.pos = pos;
            } else {
                let start_lit = pos;
                while pos < len && !is_close(pos) {
                    if Self::match_interp_dollars(src, pos, dollar_count) {
                        break;
                    }
                    if !is_triple && src[pos] == b'\\' {
                        pos += 1;
                        if pos < len {
                            pos += Self::advance_char_len(src[pos]);
                        }
                    } else {
                        pos += Self::advance_char_len(src[pos]);
                    }
                }
                if pos > start_lit {
                    tokens.push(Token {
                        kind: TokenKind::StringContent,
                        text: self.slice(start_lit, pos),
                        span: Span::new(start_lit as u32, pos as u32),
                    });
                    self.pos = pos;
                }
            }
        }

        tokens.push(Token {
            kind: TokenKind::StringEnd,
            text: "",
            span: Span::new(quote_start as u32, pos as u32),
        });
        self.pos = pos;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Lexer;
    use crate::token::TokenKind;

    #[test]
    fn simple_function_lexing() {
        let source = r#"fun main(args: Array<String>) {
    val message = "Hello, Kotlin3!"
    println(message)
}"#;
        let mut lexer = Lexer::new(source);
        let tokens = lexer.tokenize().expect("lex failed");
        let expected = [
            TokenKind::Fun,
            TokenKind::Identifier,
            TokenKind::LParen,
            TokenKind::Identifier,
            TokenKind::Colon,
            TokenKind::Identifier,
            TokenKind::LAngle,
            TokenKind::Identifier,
            TokenKind::RAngle,
            TokenKind::RParen,
            TokenKind::LBrace,
            TokenKind::Val,
            TokenKind::Identifier,
            TokenKind::Assign,
            TokenKind::StringLiteral,
            TokenKind::Identifier,
            TokenKind::LParen,
            TokenKind::Identifier,
            TokenKind::RParen,
            TokenKind::RBrace,
        ];
        assert_eq!(tokens.len(), expected.len());
        for (tok, ek) in tokens.iter().zip(expected.iter()) {
            assert_eq!(tok.kind, *ek);
        }
    }

    #[test]
    fn operators_and_numbers_lexing() {
        let source = "1 + 2 * 3.14 == 7.28 && a?.b ?: 0";
        let mut lexer = Lexer::new(source);
        let tokens = lexer.tokenize().expect("lex failed");
        let expected = [
            TokenKind::IntegerLiteral,
            TokenKind::Plus,
            TokenKind::IntegerLiteral,
            TokenKind::Star,
            TokenKind::FloatLiteral,
            TokenKind::EqEq,
            TokenKind::FloatLiteral,
            TokenKind::AndAnd,
            TokenKind::Identifier,
            TokenKind::SafeNav,
            TokenKind::Identifier,
            TokenKind::Elvis,
            TokenKind::IntegerLiteral,
        ];
        assert_eq!(tokens.len(), expected.len());
        for (tok, ek) in tokens.iter().zip(expected.iter()) {
            assert_eq!(tok.kind, *ek);
        }
    }
}
