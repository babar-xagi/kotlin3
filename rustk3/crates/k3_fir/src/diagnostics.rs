use k3_syntax::Span;
use std::fmt::Write;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FirDiagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
}

#[derive(Default, Clone, Debug)]
pub struct DiagnosticBag {
    pub diagnostics: Vec<FirDiagnostic>,
}

impl DiagnosticBag {
    pub fn error(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics.push(FirDiagnostic {
            code,
            severity: Severity::Error,
            message: message.into(),
            span,
        });
    }

    pub fn warning(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics.push(FirDiagnostic {
            code,
            severity: Severity::Warning,
            message: message.into(),
            span,
        });
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }

    pub fn format_all(&self, source: &str, file_path: &str) -> String {
        let mut out = String::new();
        for d in &self.diagnostics {
            let (line, col) = line_col(source, d.span.start);
            let _ = writeln!(
                out,
                "{file_path}:{line}:{col}: {} [{}]: {}",
                d.severity.label(),
                d.code,
                d.message
            );
        }
        out
    }
}

pub fn line_col(source: &str, byte_offset: u32) -> (usize, usize) {
    let limit = (byte_offset as usize).min(source.len());
    let prefix = &source.as_bytes()[..limit];
    let mut line = 1usize;
    let mut last_nl = 0usize;
    for (i, &b) in prefix.iter().enumerate() {
        if b == b'\n' {
            line += 1;
            last_nl = i + 1;
        }
    }
    (line, (limit - last_nl) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_bag_formatting() {
        let mut bag = DiagnosticBag::default();
        bag.error("E0030", "Val cannot be reassigned", Span::new(14, 15));
        assert!(bag.has_errors());
        assert_eq!(bag.error_count(), 1);
        let formatted = bag.format_all("fun main() {\n x = 2\n}", "main.kt");
        assert!(formatted.contains("main.kt:2:2: error [E0030]"));
    }
}
