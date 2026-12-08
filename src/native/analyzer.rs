//! Source indexes for the Xenith language server.
//!
//! The editor layer is backed by Xenith's parser and source spans. It provides
//! syntax-aware indexes and recovery for incomplete buffers; workspace-wide
//! semantic identity remains a separate compiler infrastructure task.

use std::path::Path;

use tower_lsp::lsp_types::*;

use super::syntax::{self, Enum, Function, Program, Span, Struct, Type};

#[derive(Clone, Debug)]
pub struct NameToken {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub detail: String,
    pub kind: SymbolKind,
    pub span: Span,
    pub full_span: Span,
}

#[derive(Clone, Debug)]
pub struct Analysis {
    pub tokens: Vec<NameToken>,
    pub symbols: Vec<Symbol>,
    pub document_symbols: Vec<DocumentSymbol>,
}

impl Analysis {
    pub fn new(path: &Path, source: &str) -> Self {
        let tokens = lex(source);
        let Ok(program) = syntax::parse(path, source) else {
            return index_partial(&tokens, source);
        };
        index_program(&program, &tokens, source)
    }

    pub fn token_at(&self, offset: usize) -> Option<&NameToken> {
        self.tokens
            .iter()
            .find(|token| token.span.start <= offset && offset <= token.span.end)
    }

    pub fn definition(&self, name: &str, offset: usize) -> Option<&Symbol> {
        let function_scope = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == SymbolKind::FUNCTION
                    && symbol.full_span.start <= offset
                    && offset <= symbol.full_span.end
            })
            .min_by_key(|symbol| symbol.full_span.end - symbol.full_span.start);
        if let Some(scope) = function_scope {
            if let Some(local) = self
                .symbols
                .iter()
                .filter(|symbol| {
                    symbol.name == name
                        && matches!(symbol.kind, SymbolKind::VARIABLE)
                        && scope.full_span.start <= symbol.span.start
                        && symbol.span.start <= offset
                        && symbol.span.end <= scope.full_span.end
                        && self
                            .local_scope(symbol, scope)
                            .is_some_and(|span| span.start <= offset && offset <= span.end)
                })
                .max_by_key(|symbol| symbol.span.start)
            {
                return Some(local);
            }
        }
        self.symbols
            .iter()
            .filter(|symbol| {
                symbol.name == name
                    && symbol.kind != SymbolKind::VARIABLE
                    && symbol.kind != SymbolKind::FIELD
                    && symbol.kind != SymbolKind::ENUM_MEMBER
            })
            .min_by_key(|symbol| symbol.span.start.abs_diff(offset))
    }

    pub fn references(&self, name: &str) -> Vec<Span> {
        let Some(declaration) = self
            .symbols
            .iter()
            .filter(|symbol| symbol.name == name)
            .min_by_key(|symbol| symbol.span.start)
        else {
            return Vec::new();
        };
        self.references_to(declaration)
    }

    /// References bound to a particular declaration. Local references are
    /// resolved within their enclosing function and shadowing declarations.
    pub fn references_to(&self, declaration: &Symbol) -> Vec<Span> {
        let scope = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == SymbolKind::FUNCTION
                    && symbol.full_span.start <= declaration.span.start
                    && declaration.span.end <= symbol.full_span.end
            })
            .min_by_key(|symbol| symbol.full_span.end - symbol.full_span.start);
        self.tokens
            .iter()
            .enumerate()
            .filter_map(|(index, token)| {
                if token.text != declaration.name {
                    return None;
                }
                if token.span == declaration.span {
                    return Some(token.span);
                }
                // A name after `.` is a field/method member, not a lexical binding.
                if index > 0 && self.tokens[index - 1].text == "." {
                    return None;
                }
                if declaration.kind == SymbolKind::VARIABLE {
                    let scope = scope?;
                    let Some(declaration_scope) = self.local_scope(declaration, scope) else {
                        return None;
                    };
                    if !(declaration_scope.start <= token.span.start
                        && token.span.end <= declaration_scope.end)
                    {
                        return None;
                    }
                    let resolved = self
                        .symbols
                        .iter()
                        .filter(|other| {
                            other.name == declaration.name
                                && other.kind == SymbolKind::VARIABLE
                                && other.span.start <= token.span.start
                                && self.local_scope(other, scope).is_some_and(|other_scope| {
                                    other_scope.start <= token.span.start
                                        && token.span.end <= other_scope.end
                                })
                        })
                        .max_by_key(|other| other.span.start);
                    if resolved.is_none_or(|resolved| resolved.span != declaration.span) {
                        return None;
                    }
                }
                Some(token.span)
            })
            .collect()
    }

    fn local_scope(&self, symbol: &Symbol, function: &Symbol) -> Option<Span> {
        let mut result = function.full_span;
        let mut width = result.end.saturating_sub(result.start);
        for (open, token) in self.tokens.iter().enumerate() {
            if token.text != "{" || token.span.start >= symbol.span.start {
                continue;
            }
            let Some(close) = matching_brace(&self.tokens, open) else {
                continue;
            };
            let span = Span::new(token.span.start, self.tokens[close].span.end);
            let candidate_width = span.end.saturating_sub(span.start);
            if span.start <= symbol.span.start
                && symbol.span.end <= span.end
                && candidate_width < width
            {
                result = span;
                width = candidate_width;
            }
        }
        Some(result)
    }
}

/// Recover declaration names when a buffer is temporarily syntactically
/// incomplete. This keeps basic navigation and completion alive while the
/// parser reports the actual syntax diagnostics.
fn index_partial(tokens: &[NameToken], source: &str) -> Analysis {
    let mut symbols = Vec::new();
    let mut document_symbols = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Some(name) = tokens
            .get(index + 1)
            .filter(|token| is_identifier(&token.text))
        else {
            continue;
        };
        match token.text.as_str() {
            "function" | "fn" => {
                let full_span = function_span(tokens, token.span.start, source.len());
                let detail = format!("function {}", name.text);
                symbols.push(Symbol {
                    name: name.text.clone(),
                    detail: detail.clone(),
                    kind: SymbolKind::FUNCTION,
                    span: name.span,
                    full_span,
                });
                document_symbols.push(document_symbol(
                    name.text.clone(),
                    detail,
                    SymbolKind::FUNCTION,
                    full_span,
                    name.span,
                    Vec::new(),
                ));
            }
            "struct" | "enum" => {
                let kind = if token.text == "struct" {
                    SymbolKind::STRUCT
                } else {
                    SymbolKind::ENUM
                };
                let full_span = block_span(tokens, name.span.end, source.len());
                let detail = format!("{} {}", token.text, name.text);
                symbols.push(Symbol {
                    name: name.text.clone(),
                    detail: detail.clone(),
                    kind,
                    span: name.span,
                    full_span,
                });
                document_symbols.push(document_symbol(
                    name.text.clone(),
                    detail,
                    kind,
                    full_span,
                    name.span,
                    Vec::new(),
                ));
            }
            "let" => {
                let binding = if name.text == "mut" {
                    tokens.get(index + 2)
                } else {
                    Some(name)
                };
                if let Some(binding) = binding.filter(|binding| is_identifier(&binding.text)) {
                    symbols.push(Symbol {
                        name: binding.text.clone(),
                        detail: binding.text.clone(),
                        kind: SymbolKind::VARIABLE,
                        span: binding.span,
                        full_span: binding.span,
                    });
                }
            }
            _ => {}
        }
    }
    Analysis {
        tokens: tokens.to_vec(),
        symbols,
        document_symbols,
    }
}

fn index_program(program: &Program, tokens: &[NameToken], source: &str) -> Analysis {
    let mut symbols = Vec::new();
    let mut document_symbols = Vec::new();

    for structure in &program.structs {
        if let Some(name_span) = name_after(tokens, "struct", &structure.name, 0) {
            let full_span = block_span(tokens, name_span.start, source.len());
            let mut children = Vec::new();
            for field in &structure.fields {
                if let Some(span) = name_in_block(tokens, &structure.name, &field.name) {
                    symbols.push(Symbol {
                        name: field.name.clone(),
                        detail: format!("{}: {}", field.name, display_type(&field.ty)),
                        kind: SymbolKind::FIELD,
                        span,
                        full_span: span,
                    });
                    children.push(document_symbol(
                        field.name.clone(),
                        format!("{}", display_type(&field.ty)),
                        SymbolKind::FIELD,
                        span,
                        span,
                        Vec::new(),
                    ));
                }
            }
            symbols.push(Symbol {
                name: structure.name.clone(),
                detail: structure_detail(structure),
                kind: SymbolKind::STRUCT,
                span: name_span,
                full_span,
            });
            document_symbols.push(document_symbol(
                structure.name.clone(),
                structure_detail(structure),
                SymbolKind::STRUCT,
                full_span,
                name_span,
                children,
            ));
        }
    }

    for enumeration in &program.enums {
        if let Some(name_span) = name_after(tokens, "enum", &enumeration.name, 0) {
            let full_span = block_span(tokens, name_span.start, source.len());
            let mut children = Vec::new();
            for variant in &enumeration.variants {
                if let Some(span) = name_in_block(tokens, &enumeration.name, &variant.name) {
                    let detail = if variant.payload.is_empty() {
                        variant.name.clone()
                    } else {
                        format!(
                            "{}({})",
                            variant.name,
                            variant
                                .payload
                                .iter()
                                .map(display_type)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    symbols.push(Symbol {
                        name: variant.name.clone(),
                        detail: detail.clone(),
                        kind: SymbolKind::ENUM_MEMBER,
                        span,
                        full_span: span,
                    });
                    children.push(document_symbol(
                        variant.name.clone(),
                        detail,
                        SymbolKind::ENUM_MEMBER,
                        span,
                        span,
                        Vec::new(),
                    ));
                }
            }
            let detail = enum_detail(enumeration);
            symbols.push(Symbol {
                name: enumeration.name.clone(),
                detail: detail.clone(),
                kind: SymbolKind::ENUM,
                span: name_span,
                full_span,
            });
            document_symbols.push(document_symbol(
                enumeration.name.clone(),
                detail,
                SymbolKind::ENUM,
                full_span,
                name_span,
                children,
            ));
        }
    }

    for function in &program.functions {
        if let Some(name_span) = name_after(tokens, "function", &function.name, function.span.start)
            .or_else(|| name_after(tokens, "fn", &function.name, function.span.start))
        {
            let full_span = function_span(tokens, function.span.start, source.len());
            let detail = function_detail(function);
            symbols.push(Symbol {
                name: function.name.clone(),
                detail: detail.clone(),
                kind: SymbolKind::FUNCTION,
                span: name_span,
                full_span,
            });
            document_symbols.push(document_symbol(
                function.name.clone(),
                detail,
                SymbolKind::FUNCTION,
                full_span,
                name_span,
                Vec::new(),
            ));

            for parameter in &function.params {
                if let Some(span) = parameter_span(tokens, name_span, &parameter.name) {
                    symbols.push(Symbol {
                        name: parameter.name.clone(),
                        detail: format!("{}: {}", parameter.name, display_type(&parameter.ty)),
                        kind: SymbolKind::VARIABLE,
                        span,
                        full_span: span,
                    });
                }
            }
        }
    }

    // Bindings are useful completion and navigation targets even when the
    // parser does not yet expose a full scope tree for expressions.
    for index in 0..tokens.len() {
        if tokens[index].text != "let" {
            continue;
        }
        let name_index =
            index + usize::from(tokens.get(index + 1).is_some_and(|t| t.text == "mut")) + 1;
        if let Some(token) = tokens
            .get(name_index)
            .filter(|token| is_identifier(&token.text))
        {
            if !symbols
                .iter()
                .any(|symbol| symbol.name == token.text && symbol.span == token.span)
            {
                symbols.push(Symbol {
                    name: token.text.clone(),
                    detail: token.text.clone(),
                    kind: SymbolKind::VARIABLE,
                    span: token.span,
                    full_span: token.span,
                });
            }
        }
    }

    Analysis {
        tokens: tokens.to_vec(),
        symbols,
        document_symbols,
    }
}

#[allow(deprecated)]
fn document_symbol(
    name: String,
    detail: String,
    kind: SymbolKind,
    full_span: Span,
    selection_span: Span,
    children: Vec<DocumentSymbol>,
) -> DocumentSymbol {
    DocumentSymbol {
        name,
        detail: Some(detail),
        kind,
        tags: None,
        deprecated: None,
        range: Range::default(),
        selection_range: Range::default(),
        children: Some(children),
    }
    .with_spans(full_span, selection_span)
}

trait WithSpans {
    fn with_spans(self, full: Span, selection: Span) -> Self;
}

impl WithSpans for DocumentSymbol {
    fn with_spans(mut self, full: Span, selection: Span) -> Self {
        self.range = Range::new(
            Position::new(0, full.start as u32),
            Position::new(0, full.end as u32),
        );
        self.selection_range = Range::new(
            Position::new(0, selection.start as u32),
            Position::new(0, selection.end as u32),
        );
        self
    }
}

pub fn set_document_symbol_ranges(symbols: &mut [DocumentSymbol], source: &str) {
    for symbol in symbols {
        let name_start = symbol.selection_range.start.character as usize;
        let name_end = symbol.selection_range.end.character as usize;
        let full_start = symbol.range.start.character as usize;
        let full_end = symbol.range.end.character as usize;
        symbol.selection_range = Range::new(
            offset_position(source, name_start),
            offset_position(source, name_end),
        );
        symbol.range = Range::new(
            offset_position(source, full_start),
            offset_position(source, full_end),
        );
        if let Some(children) = &mut symbol.children {
            set_document_symbol_ranges(children, source);
        }
    }
}

pub fn function_detail(function: &Function) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, display_type(&parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let generics = if function.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", function.type_params.join(", "))
    };
    format!(
        "function {}{}({params}) -> {}",
        function.name,
        generics,
        display_type(&function.result)
    )
}

pub fn structure_detail(structure: &Struct) -> String {
    let generics = if structure.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", structure.type_params.join(", "))
    };
    format!("struct {}{}", structure.name, generics)
}

pub fn enum_detail(enumeration: &Enum) -> String {
    let generics = if enumeration.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", enumeration.type_params.join(", "))
    };
    format!("enum {}{}", enumeration.name, generics)
}

pub fn display_type(ty: &Type) -> String {
    match ty {
        Type::I32 => "i32".into(),
        Type::I64 => "i64".into(),
        Type::Float => "float".into(),
        Type::Bool => "bool".into(),
        Type::Null => "null".into(),
        Type::String => "string".into(),
        Type::Bytes => "bytes".into(),
        Type::List(inner) => format!("list<{}>", display_type(inner)),
        Type::Map(key, value) => format!("map<{}, {}>", display_type(key), display_type(value)),
        Type::Tuple(elements) => format!(
            "({})",
            elements
                .iter()
                .map(display_type)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Type::Function(parameters, result) => format!(
            "fn({}) -> {}",
            parameters
                .iter()
                .map(display_type)
                .collect::<Vec<_>>()
                .join(", "),
            display_type(result)
        ),
        Type::Named(name) | Type::Generic(name) => name.clone(),
    }
}

fn name_after(tokens: &[NameToken], keyword: &str, name: &str, start: usize) -> Option<Span> {
    tokens
        .windows(2)
        .find(|pair| pair[0].text == keyword && pair[0].span.start >= start && pair[1].text == name)
        .map(|pair| pair[1].span)
}

fn name_in_block(tokens: &[NameToken], block_name: &str, name: &str) -> Option<Span> {
    let start = tokens
        .windows(2)
        .find(|pair| {
            (pair[0].text == "struct" || pair[0].text == "enum") && pair[1].text == block_name
        })
        .map(|pair| pair[1].span.end)?;
    let open = tokens
        .iter()
        .position(|token| token.span.start >= start && token.text == "{")?;
    let close = matching_brace(tokens, open)?;
    tokens[open + 1..close]
        .iter()
        .find(|token| token.text == name)
        .map(|token| token.span)
}

fn parameter_span(tokens: &[NameToken], function_name: Span, name: &str) -> Option<Span> {
    let name_index = tokens
        .iter()
        .position(|token| token.span == function_name)?;
    let open = tokens
        .iter()
        .enumerate()
        .skip(name_index + 1)
        .find(|(_, token)| token.text == "(")
        .map(|(index, _)| index)?;
    let close = tokens
        .iter()
        .enumerate()
        .skip(open + 1)
        .find(|(_, token)| token.text == ")")
        .map(|(index, _)| index)?;
    tokens[open + 1..close]
        .iter()
        .find(|token| token.text == name)
        .map(|token| token.span)
}

fn function_span(tokens: &[NameToken], start: usize, source_end: usize) -> Span {
    let open = tokens
        .iter()
        .position(|token| token.span.start >= start && token.text == "{");
    open.and_then(|index| {
        matching_brace(tokens, index).map(|end| Span::new(start, tokens[end].span.end))
    })
    .unwrap_or(Span::new(start, source_end))
}

fn block_span(tokens: &[NameToken], after_name: usize, source_end: usize) -> Span {
    let open = tokens
        .iter()
        .position(|token| token.span.start >= after_name && token.text == "{");
    open.and_then(|index| {
        matching_brace(tokens, index).map(|end| Span::new(after_name, tokens[end].span.end))
    })
    .unwrap_or(Span::new(after_name, source_end))
}

fn matching_brace(tokens: &[NameToken], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.text.as_str() {
            "{" => depth += 1,
            "}" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|character| character == '_' || character.is_alphabetic())
        && chars.all(|character| character == '_' || character.is_alphanumeric())
}

pub fn lex(source: &str) -> Vec<NameToken> {
    let mut result = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some((start, character)) = chars.next() {
        if character.is_whitespace() {
            continue;
        }
        if character == '#' {
            while let Some((_, next)) = chars.next() {
                if next == '\n' {
                    break;
                }
            }
            continue;
        }
        if character == '"' {
            let mut escaped = false;
            for (_, next) in chars.by_ref() {
                if escaped {
                    escaped = false;
                } else if next == '\\' {
                    escaped = true;
                } else if next == '"' {
                    break;
                }
            }
            continue;
        }
        let end = if character == '_' || character.is_alphabetic() {
            let mut end = start + character.len_utf8();
            while let Some((index, next)) = chars.peek().copied() {
                if next == '_' || next.is_alphanumeric() {
                    chars.next();
                    end = index + next.len_utf8();
                } else {
                    break;
                }
            }
            let text = source[start..end].to_owned();
            result.push(NameToken {
                text,
                span: Span::new(start, end),
            });
            continue;
        } else {
            start + character.len_utf8()
        };
        result.push(NameToken {
            text: character.to_string(),
            span: Span::new(start, end),
        });
    }
    result
}

pub fn position_offset(source: &str, position: Position) -> usize {
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (index, byte) in source.bytes().enumerate() {
        if line == position.line {
            break;
        }
        if byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |length| line_start + length);
    let mut units = 0u32;
    let mut offset = line_start;
    for (relative, character) in source[line_start..line_end].char_indices() {
        let width = character.len_utf16() as u32;
        if units + width > position.character {
            break;
        }
        units += width;
        offset = line_start + relative + character.len_utf8();
    }
    offset.min(line_end)
}

pub fn offset_position(source: &str, offset: usize) -> Position {
    let offset = source.floor_char_boundary(offset.min(source.len()));
    let prefix = &source[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    Position::new(
        line as u32,
        source[line_start..offset].encode_utf16().count() as u32,
    )
}

pub fn range(source: &str, span: Span) -> Range {
    Range::new(
        offset_position(source, span.start),
        offset_position(source, span.end),
    )
}

pub fn completion_words(analysis: &Analysis) -> Vec<(String, String, CompletionItemKind)> {
    let mut words = vec![
        (
            "function",
            "function declaration",
            CompletionItemKind::KEYWORD,
        ),
        ("struct", "struct declaration", CompletionItemKind::KEYWORD),
        ("enum", "enum declaration", CompletionItemKind::KEYWORD),
        ("let", "local binding", CompletionItemKind::KEYWORD),
        ("mut", "mutable binding", CompletionItemKind::KEYWORD),
        ("if", "conditional", CompletionItemKind::KEYWORD),
        ("else", "conditional branch", CompletionItemKind::KEYWORD),
        ("while", "loop", CompletionItemKind::KEYWORD),
        ("for", "loop", CompletionItemKind::KEYWORD),
        ("in", "iteration clause", CompletionItemKind::KEYWORD),
        (
            "return",
            "return from function",
            CompletionItemKind::KEYWORD,
        ),
        ("match", "pattern match", CompletionItemKind::KEYWORD),
        ("grab", "import declaration", CompletionItemKind::KEYWORD),
        ("from", "import source", CompletionItemKind::KEYWORD),
        ("i32", "32-bit integer", CompletionItemKind::TYPE_PARAMETER),
        ("i64", "64-bit integer", CompletionItemKind::TYPE_PARAMETER),
        (
            "float",
            "64-bit floating-point number",
            CompletionItemKind::TYPE_PARAMETER,
        ),
        ("bool", "boolean", CompletionItemKind::TYPE_PARAMETER),
        ("string", "UTF-8 string", CompletionItemKind::TYPE_PARAMETER),
        (
            "bytes",
            "byte collection",
            CompletionItemKind::TYPE_PARAMETER,
        ),
        ("null", "null value", CompletionItemKind::TYPE_PARAMETER),
        ("list", "list type", CompletionItemKind::TYPE_PARAMETER),
        ("map", "map type", CompletionItemKind::TYPE_PARAMETER),
        (
            "echo",
            "write a value to standard output",
            CompletionItemKind::FUNCTION,
        ),
        (
            "len",
            "get the length of a collection",
            CompletionItemKind::FUNCTION,
        ),
        (
            "append",
            "append an item to a list",
            CompletionItemKind::FUNCTION,
        ),
        (
            "panic",
            "raise a runtime error",
            CompletionItemKind::FUNCTION,
        ),
        (
            "std::env",
            "process arguments and environment",
            CompletionItemKind::MODULE,
        ),
        (
            "std::fs",
            "filesystem operations",
            CompletionItemKind::MODULE,
        ),
        (
            "std::json",
            "JSON parsing and serialization",
            CompletionItemKind::MODULE,
        ),
        (
            "std::db",
            "SQLite database access",
            CompletionItemKind::MODULE,
        ),
        (
            "std::io",
            "standard input and output",
            CompletionItemKind::MODULE,
        ),
        (
            "std::process",
            "subprocess execution",
            CompletionItemKind::MODULE,
        ),
    ]
    .into_iter()
    .map(|(label, detail, kind)| (label.to_owned(), detail.to_owned(), kind))
    .collect::<Vec<_>>();
    words.extend(analysis.symbols.iter().map(|symbol| {
        (
            symbol.name.clone(),
            symbol.detail.clone(),
            completion_kind(symbol.kind),
        )
    }));
    words.sort_by(|left, right| left.0.cmp(&right.0));
    words.dedup_by(|left, right| left.0 == right.0);
    words
}

fn completion_kind(kind: SymbolKind) -> CompletionItemKind {
    if kind == SymbolKind::FUNCTION {
        CompletionItemKind::FUNCTION
    } else if kind == SymbolKind::STRUCT {
        CompletionItemKind::STRUCT
    } else if kind == SymbolKind::ENUM {
        CompletionItemKind::ENUM
    } else if kind == SymbolKind::ENUM_MEMBER {
        CompletionItemKind::ENUM_MEMBER
    } else if kind == SymbolKind::FIELD {
        CompletionItemKind::FIELD
    } else if kind == SymbolKind::VARIABLE {
        CompletionItemKind::VARIABLE
    } else {
        CompletionItemKind::TEXT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_declarations_and_local_bindings() {
        let source = "struct User { name: string }\nfunction greet(user: User) -> string { let message = user.name return message }";
        let analysis = Analysis::new(Path::new("main.xen"), source);
        assert!(
            analysis
                .symbols
                .iter()
                .any(|symbol| symbol.name == "User" && symbol.kind == SymbolKind::STRUCT)
        );
        assert!(
            analysis
                .symbols
                .iter()
                .any(|symbol| symbol.name == "greet" && symbol.detail.contains("user: User"))
        );
        assert!(
            analysis
                .symbols
                .iter()
                .any(|symbol| symbol.name == "message" && symbol.kind == SymbolKind::VARIABLE)
        );
        assert_eq!(analysis.document_symbols.len(), 2);
    }

    #[test]
    fn positions_convert_utf16_columns_and_unicode_offsets() {
        let source = "let name = \"😀\"\nfunction main() -> i32 { return 0 }";
        let position = Position::new(1, 9);
        let offset = position_offset(source, position);
        assert_eq!(offset_position(source, offset), position);
    }

    #[test]
    fn local_resolution_does_not_cross_shadowing_bindings() {
        let source = "function main() -> i32 { let value = 1 echo(value) if true { let value = 2 echo(value) } return value }";
        let analysis = Analysis::new(Path::new("main.xen"), source);
        let declarations = analysis
            .symbols
            .iter()
            .filter(|symbol| symbol.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(declarations.len(), 2);
        let first_refs = analysis.references_to(declarations[0]);
        let second_refs = analysis.references_to(declarations[1]);
        let inner_call = source.find("if true").unwrap_or_default();
        let inner_use =
            source[inner_call..].find("echo(value)").unwrap_or_default() + inner_call + 5;
        let after_block_use = source.rfind("value").unwrap_or_default();
        assert!(!first_refs.iter().any(|span| span.start == inner_use));
        assert!(first_refs.iter().any(|span| span.start == after_block_use));
        assert!(second_refs.iter().any(|span| span.start == inner_use));
        assert!(!second_refs.iter().any(|span| span.start == after_block_use));
    }

    #[test]
    fn partial_index_keeps_declarations_during_syntax_errors() {
        let source = "function convert(input: string) -> string { let result = input\n";
        let analysis = Analysis::new(Path::new("main.xen"), source);
        assert!(
            analysis
                .symbols
                .iter()
                .any(|symbol| symbol.name == "convert")
        );
        assert!(
            analysis
                .symbols
                .iter()
                .any(|symbol| symbol.name == "result")
        );
        assert_eq!(analysis.document_symbols.len(), 1);
    }
}
