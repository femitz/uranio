use std::collections::HashMap;

use ariadne::{Cache, Color, Config, Label, Report, ReportKind, Source};

use crate::span::{FileId, SourceMap, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelStyle {
    Primary,
    Secondary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticLabel {
    pub span: Span,
    pub message: String,
    pub style: LabelStyle,
}

/// Diagnóstico estruturado compatível com todas as fases do compilador
/// (Lexer, Parser, TypeCheck, MIR e Borrow Checker NLL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub primary_span: Span,
    pub labels: Vec<DiagnosticLabel>,
    pub notes: Vec<String>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, primary_span: Span) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message: message.into(),
            primary_span,
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, primary_span: Span) -> Self {
        Self {
            code,
            severity: Severity::Warning,
            message: message.into(),
            primary_span,
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn with_label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(DiagnosticLabel {
            span,
            message: message.into(),
            style: LabelStyle::Primary,
        });
        self
    }

    pub fn with_secondary_label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(DiagnosticLabel {
            span,
            message: message.into(),
            style: LabelStyle::Secondary,
        });
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Renderiza o diagnóstico para uma `String` (com ou sem cores ANSI).
    pub fn render_to_string(&self, source_map: &SourceMap, color: bool) -> String {
        render_single(self, source_map, color)
    }

    /// Imprime o diagnóstico formatado no stderr com cores ANSI.
    pub fn eprint(&self, source_map: &SourceMap) {
        let mut stderr = std::io::stderr();
        write_single(self, source_map, true, &mut stderr);
    }
}

/// Renderiza uma lista de diagnósticos para uma `String`.
pub fn render_diagnostics(
    diagnostics: &[Diagnostic],
    source_map: &SourceMap,
    color: bool,
) -> String {
    let mut out = String::new();
    for diag in diagnostics {
        out.push_str(&render_single(diag, source_map, color));
    }
    out
}

pub fn render_single(diag: &Diagnostic, source_map: &SourceMap, color: bool) -> String {
    let mut buffer = Vec::new();
    write_single(diag, source_map, color, &mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

pub fn eprint_diagnostics(diagnostics: &[Diagnostic], source_map: &SourceMap) {
    let mut stderr = std::io::stderr();
    for diag in diagnostics {
        write_single(diag, source_map, true, &mut stderr);
    }
}

fn write_single<W: std::io::Write>(
    diag: &Diagnostic,
    source_map: &SourceMap,
    color: bool,
    writer: &mut W,
) {
    let kind = match diag.severity {
        Severity::Error => ReportKind::Error,
        Severity::Warning => ReportKind::Warning,
    };

    let config = Config::default().with_color(color);
    let primary_range = span_to_char_range(source_map, diag.primary_span);
    let mut builder = Report::build(kind, (diag.primary_span.file_id, primary_range.clone()))
        .with_config(config)
        .with_code(diag.code)
        .with_message(&diag.message);

    if diag.labels.is_empty() {
        let primary_color = match diag.severity {
            Severity::Error => Color::Red,
            Severity::Warning => Color::Yellow,
        };
        builder = builder.with_label(
            Label::new((diag.primary_span.file_id, primary_range))
                .with_message(&diag.message)
                .with_color(primary_color),
        );
    } else {
        for label in &diag.labels {
            let label_color = match (diag.severity, label.style) {
                (Severity::Error, LabelStyle::Primary) => Color::Red,
                (Severity::Warning, LabelStyle::Primary) => Color::Yellow,
                (_, LabelStyle::Secondary) => Color::Blue,
            };
            let range = span_to_char_range(source_map, label.span);
            builder = builder.with_label(
                Label::new((label.span.file_id, range))
                    .with_message(&label.message)
                    .with_color(label_color),
            );
        }
    }

    for note in &diag.notes {
        builder = builder.with_note(note);
    }
    if let Some(help) = &diag.help {
        builder = builder.with_help(help);
    }

    let cache = SourceMapCache::new(source_map);
    let _ = builder.finish().write(cache, writer);
}

/// Converte um `Span` em byte-offsets para offsets de caracteres (`char`),
/// que é o sistema de coordenadas usado pelo `ariadne` (essencial para UTF-8/acentos).
fn span_to_char_range(source_map: &SourceMap, span: Span) -> std::ops::Range<usize> {
    let src = &source_map.get(span.file_id).source;
    let start_byte = span.start.min(src.len());
    let end_byte = span.end.min(src.len());
    let start = src[..start_byte].chars().count();
    let end = src[..end_byte].chars().count();
    start..end
}

struct SourceMapCache<'a> {
    source_map: &'a SourceMap,
    sources: HashMap<FileId, Source<String>>,
}

impl<'a> SourceMapCache<'a> {
    fn new(source_map: &'a SourceMap) -> Self {
        Self {
            source_map,
            sources: HashMap::new(),
        }
    }
}

impl<'a> Cache<FileId> for SourceMapCache<'a> {
    type Storage = String;

    fn fetch(
        &mut self,
        id: &FileId,
    ) -> Result<&Source<Self::Storage>, impl std::fmt::Debug> {
        let source = self
            .sources
            .entry(*id)
            .or_insert_with(|| Source::from(self.source_map.get(*id).source.clone()));
        Ok::<_, ()>(source)
    }

    fn display<'b>(&self, id: &'b FileId) -> Option<impl std::fmt::Display + 'b> {
        Some(self.source_map.get(*id).name.clone())
    }
}
