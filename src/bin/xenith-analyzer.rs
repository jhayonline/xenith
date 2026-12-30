use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::sync::RwLock;
use tower_lsp::{Client, LanguageServer, LspService, Server, jsonrpc::Result, lsp_types::*};
use xenith::native::{NativeError, analyzer, check, hints, project, syntax};

#[derive(Clone)]
struct Document {
    text: String,
    version: i32,
}

struct Backend {
    client: Client,
    documents: Arc<RwLock<HashMap<Url, Document>>>,
    workspace_roots: Arc<RwLock<Vec<PathBuf>>>,
    checked_projects: Arc<RwLock<HashMap<PathBuf, check::TypedProgram>>>,
    workspace: Arc<RwLock<analyzer::WorkspaceIndex>>,
    hints: Arc<RwLock<HashMap<PathBuf, ProjectHints>>>,
}

/// The types the checker found for the names of a project.
#[derive(Default)]
struct ProjectHints {
    /// From the last check that passed: what a later check reuses.
    checked: hints::Hints,
    /// From the last check that came to the bodies of functions, passed or not.
    shown: hints::Hints,
}

impl Backend {
    async fn ensure_workspace(&self) {
        let documents = self.documents.read().await.clone();
        let mut roots = self.workspace_roots.read().await.clone();
        if roots.is_empty() {
            roots.extend(
                documents
                    .keys()
                    .filter_map(|uri| uri.to_file_path().ok())
                    .map(|path| project_root(&path)),
            );
        }
        if roots.is_empty() || self.workspace.read().await.covers_roots(&roots) {
            return;
        }
        let overlays: HashMap<_, _> = documents
            .iter()
            .filter_map(|(uri, document)| {
                uri.to_file_path()
                    .ok()
                    .map(|path| (path, document.text.clone()))
            })
            .collect();
        let index = tokio::task::spawn_blocking(move || {
            analyzer::WorkspaceIndex::from_roots(&roots, &overlays)
        })
        .await;
        if let Ok(index) = index {
            *self.workspace.write().await = index;
        }
    }

    async fn update_workspace_document(&self, uri: &Url, source: &str) {
        self.ensure_workspace().await;
        if let Ok(path) = uri.to_file_path() {
            self.workspace.write().await.upsert(path, source.to_owned());
        }
    }

    async fn source(&self, uri: &Url) -> Option<String> {
        if let Some(document) = self.documents.read().await.get(uri) {
            return Some(document.text.clone());
        }
        let path = uri.to_file_path().ok()?;
        tokio::fs::read_to_string(path).await.ok()
    }

    async fn refresh(&self, uri: Url, text: String, version: i32) {
        let current_path = uri.to_file_path().unwrap_or_default();
        if let Err(errors) = project::parse_module(&current_path, &text) {
            let items = errors
                .into_iter()
                .map(|error| to_lsp(&text, error))
                .collect();
            if self.documents.read().await.get(&uri).map(|doc| doc.version) == Some(version) {
                self.client
                    .publish_diagnostics(uri.clone(), items, Some(version))
                    .await;
            }
            // A helper module can have syntax errors while the project root still
            // needs rechecking so stale diagnostics elsewhere are cleared.
            if project_main_path(&current_path) == current_path {
                return;
            }
        }
        let cache_path = project_main_path(&current_path);
        let cache_key = cache_path.canonicalize().unwrap_or(cache_path.clone());
        let mut overlays: HashMap<PathBuf, String> = self
            .documents
            .read()
            .await
            .iter()
            .filter_map(|(document_uri, document)| {
                document_uri
                    .to_file_path()
                    .ok()
                    .map(|path| (path, document.text.clone()))
            })
            .collect();
        overlays.insert(current_path.clone(), text.clone());
        let diagnostic_uri = Url::from_file_path(&cache_path).unwrap_or_else(|_| uri.clone());
        let main_source = if let Some(source) = overlays.get(&cache_path) {
            source.clone()
        } else {
            tokio::fs::read_to_string(&cache_path)
                .await
                .unwrap_or_else(|_| text.clone())
        };
        let previous = self.checked_projects.read().await.get(&cache_key).cloned();
        let diagnostic_uri_for_check = diagnostic_uri.clone();
        let diagnostic_overlays = overlays.clone();
        let known = self.hints.read().await.get(&cache_key).map(|hints| hints.checked.clone());
        let ((mut diagnostic_sets, checked), found) = tokio::task::spawn_blocking(move || {
            let mut found = hints::Hints::default();
            let checked = diagnostics(
                &diagnostic_uri_for_check,
                &main_source,
                &diagnostic_overlays,
                previous.as_ref(),
                Some((known.as_ref(), &mut found)),
            );
            (checked, found)
        })
        .await
        .unwrap_or_default();
        if self.documents.read().await.get(&uri).map(|doc| doc.version) != Some(version) {
            return;
        }
        for (path, source) in &overlays {
            if !diagnostic_sets
                .iter()
                .any(|(existing, _, _)| normalize_path(existing) == normalize_path(path))
            {
                diagnostic_sets.push((path.clone(), source.clone(), Vec::new()));
            }
        }
        if checked.is_some() || !found.is_empty() {
            let mut hints = self.hints.write().await;
            let project = hints.entry(cache_key.clone()).or_default();
            if checked.is_some() {
                project.checked = found.clone();
            }
            project.shown = found;
        }
        if let Some(checked) = checked {
            self.checked_projects
                .write()
                .await
                .insert(cache_key, checked);
        }
        let documents = self.documents.read().await;
        for (path, _, items) in diagnostic_sets {
            let target_uri = documents
                .keys()
                .find(|document_uri| {
                    document_uri
                        .to_file_path()
                        .ok()
                        .is_some_and(|document_path| {
                            normalize_path(&document_path) == normalize_path(&path)
                        })
                })
                .cloned()
                .or_else(|| Url::from_file_path(&path).ok());
            let Some(target_uri) = target_uri else {
                continue;
            };
            let target_version = documents.get(&target_uri).map(|document| document.version);
            self.client
                .publish_diagnostics(target_uri, items, target_version)
                .await;
        }
        drop(documents);
        // The types beside the names are those of this check.
        let _ = self.client.inlay_hint_refresh().await;
    }
}

fn diagnostics(
    uri: &Url,
    source: &str,
    overlays: &HashMap<PathBuf, String>,
    previous: Option<&check::TypedProgram>,
    hints: Option<(Option<&hints::Hints>, &mut hints::Hints)>,
) -> (
    Vec<(PathBuf, String, Vec<Diagnostic>)>,
    Option<check::TypedProgram>,
) {
    let path = uri
        .to_file_path()
        .unwrap_or_else(|_| PathBuf::from("<buffer>"));
    match project::parse_module(&path, source) {
        Ok(_) => {}
        Err(errors) => {
            return (vec![diagnostic_set(path, source, errors)], None);
        }
    }
    let (program, paths) = match project::load_program_with_sources(&path, overlays) {
        Ok(program) => program,
        Err(NativeError::Diagnostics {
            path: error_path,
            source: error_source,
            diagnostics: errors,
        }) => {
            return (
                vec![diagnostic_set(error_path, &error_source, errors)],
                None,
            );
        }
        Err(NativeError::DiagnosticsMany { entries }) => {
            return (
                entries
                    .into_iter()
                    .map(|(path, source, errors)| diagnostic_set(path, &source, errors))
                    .collect(),
                None,
            );
        }
        Err(error) => {
            return (
                vec![(
                    path.clone(),
                    source.to_owned(),
                    vec![to_lsp(
                        source,
                        syntax::Diagnostic {
                            message: error.to_string(),
                            span: None,
                        },
                    )],
                )],
                None,
            );
        }
    };
    let checked = check::check_incremental_with_files(&program, previous);
    // What the check found for the editor to show beside the code, and then the same for
    // generic functions as they are written, which a check of the program leaves out.
    if let Some((known, found)) = hints {
        let of_program = hints::take(known);
        check::check_generic_bodies(&program);
        *found = of_program.with(hints::take(None));
    }
    match checked {
        Ok(typed) => (
            paths
                .into_iter()
                .map(|path| (path, String::new(), Vec::new()))
                .collect(),
            Some(typed),
        ),
        Err(mut errors) => {
            // Files outside `src/main.xen` are modules, which only other files start.
            if path.file_name().is_none_or(|name| name != "main.xen") {
                errors.retain(|error| error.diagnostic.message != check::MISSING_MAIN);
            }
            let mut sets = project_error_diagnostic_sets(&paths, &path, source, overlays, errors);
            if sets.is_empty() {
                sets = paths
                    .into_iter()
                    .map(|path| (path, String::new(), Vec::new()))
                    .collect();
            }
            (sets, None)
        }
    }
}

fn project_error_diagnostic_sets(
    paths: &[PathBuf],
    main_path: &Path,
    main_source: &str,
    overlays: &HashMap<PathBuf, String>,
    errors: Vec<check::LocatedDiagnostic>,
) -> Vec<(PathBuf, String, Vec<Diagnostic>)> {
    let mut sources = HashMap::<PathBuf, String>::new();
    sources.insert(normalize_path(main_path), main_source.to_owned());
    for (path, source) in overlays {
        sources.insert(normalize_path(path), source.clone());
    }
    for path in paths {
        let key = normalize_path(path);
        if !sources.contains_key(&key)
            && let Ok(source) = std::fs::read_to_string(path)
        {
            sources.insert(key, source);
        }
    }

    let mut by_file = HashMap::<PathBuf, Vec<syntax::Diagnostic>>::new();
    for mut error in errors {
        let owner = error
            .file
            .as_deref()
            .map(Path::new)
            .map(normalize_path)
            .filter(|path| sources.contains_key(path));
        let target = owner.unwrap_or_else(|| {
            error.diagnostic.span = None;
            normalize_path(main_path)
        });
        by_file.entry(target).or_default().push(error.diagnostic);
    }

    let mut all_paths = paths
        .iter()
        .map(|path| normalize_path(path))
        .collect::<std::collections::BTreeSet<_>>();
    all_paths.insert(normalize_path(main_path));
    for path in by_file.keys() {
        all_paths.insert(path.clone());
    }
    all_paths
        .into_iter()
        .map(|path| {
            let source = sources
                .remove(&path)
                .or_else(|| std::fs::read_to_string(&path).ok())
                .unwrap_or_default();
            let diagnostics = by_file
                .remove(&path)
                .unwrap_or_default()
                .into_iter()
                .map(|error| to_lsp(&source, error))
                .collect();
            (path, source, diagnostics)
        })
        .collect()
}

fn diagnostic_set(
    path: PathBuf,
    source: &str,
    errors: Vec<syntax::Diagnostic>,
) -> (PathBuf, String, Vec<Diagnostic>) {
    let diagnostics = errors
        .into_iter()
        .map(|error| to_lsp(source, error))
        .collect();
    (path, source.to_owned(), diagnostics)
}

fn to_lsp(source: &str, error: syntax::Diagnostic) -> Diagnostic {
    let code = xenith::native::error::diagnostic_code(&error.message).to_owned();
    let mut message = error.message.clone();
    if let Some((explanation, suggestion)) = xenith::native::error::diagnostic_help(&error.message)
    {
        message.push_str(&format!("\n\nNote: {explanation}."));
        if let Some(suggestion) = suggestion {
            message.push_str(&format!("\nHelp: {suggestion}."));
        }
    }
    if let Some((misspelled, replacement)) =
        xenith::native::error::typo_suggestion(source, &error.message)
    {
        message.push_str(&format!(
            "\nHelp: did you mean `{replacement}` instead of `{misspelled}`?"
        ));
    }
    let span = error
        .span
        .unwrap_or_else(|| fallback_diagnostic_span(source, &error.message));
    Diagnostic {
        range: analyzer::range(source, span),
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some("xenith-analyzer".into()),
        message,
        code: Some(NumberOrString::String(code)),
        ..Default::default()
    }
}

fn fallback_diagnostic_span(source: &str, message: &str) -> syntax::Span {
    let tokens = analyzer::lex(source);
    let named = message
        .split_once('`')
        .and_then(|(_, tail)| tail.split_once('`').map(|(name, _)| name));
    let selected = if message.starts_with("return type mismatch") {
        tokens.iter().find(|token| token.text == "return")
    } else if message.contains("main") {
        tokens.iter().find(|token| token.text == "main")
    } else if message.contains("condition must be bool") {
        tokens
            .iter()
            .find(|token| matches!(token.text.as_str(), "if" | "while" | "for"))
    } else {
        named.and_then(|name| tokens.iter().rev().find(|token| token.text == name))
    };
    selected
        .or_else(|| tokens.first())
        .map(|token| token.span)
        .unwrap_or(syntax::Span::new(0, 0))
}

fn token_at<'a>(
    analysis: &'a analyzer::Analysis,
    source: &str,
    position: Position,
) -> Option<&'a analyzer::NameToken> {
    let offset = analyzer::position_offset(source, position);
    analysis
        .token_at(offset)
        .filter(|token| analyzer::is_identifier(&token.text))
}

/// The name under `offset` inside a `{...}` interpolation of a string
/// literal, as a token of its own, so hover, go-to-definition and completion
/// work there too. The name may be empty while it is being typed.
fn interpolated_name(
    analysis: &analyzer::Analysis,
    source: &str,
    offset: usize,
) -> Option<analyzer::NameToken> {
    let at = analysis.tokens.iter().position(|token| {
        token.text.starts_with('"') && token.span.start < offset && offset < token.span.end
    })?;
    if syntax::opens_raw(analysis.tokens[..at].iter().map(|token| token.text.as_str())) {
        return None;
    }
    let string = &analysis.tokens[at];
    let inside = &source[string.span.start + 1..offset];
    let open = inside.rfind('{')?;
    if inside[open..].contains('}') {
        return None;
    }
    let start = string.span.start + 1 + open + 1;
    let end = source[start..string.span.end]
        .find(|character: char| !(character == '_' || character.is_alphanumeric()))
        .map_or(string.span.end, |length| start + length);
    let text = &source[start..end];
    (text.is_empty() || analyzer::is_identifier(text)).then(|| analyzer::NameToken {
        text: text.to_owned(),
        span: syntax::Span::new(start, end),
    })
}

/// Completion items for `candidates` starting with `prefix`, with
/// `preferred` ones (the variants the position expects) listed first.
fn completion_items(
    candidates: Vec<(String, String, CompletionItemKind)>,
    prefix: &str,
    replacement: Range,
    preferred: &[String],
) -> Vec<CompletionItem> {
    candidates
        .into_iter()
        .filter(|(label, _, _)| analyzer::begins_with(label, prefix))
        .map(|(label, detail, kind)| CompletionItem {
            sort_text: Some(format!(
                "{}{label}",
                if preferred.contains(&label) { 0 } else if label == analyzer::SPREAD { 2 } else { 1 }
            )),
            preselect: preferred.contains(&label).then_some(true),
            label: label.clone(),
            kind: Some(kind),
            detail: Some(detail.clone()),
            documentation: Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: format!("```xenith\n{detail}\n```"),
            })),
            filter_text: Some(label.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: replacement,
                new_text: label,
            })),
            ..Default::default()
        })
        .collect()
}

/// A completion item for a name that comes with an import, or for a part of a `grab`
/// statement. `typed` is the range of the word under the cursor.
fn suggestion_item(source: &str, typed: Range, suggestion: analyzer::Suggestion, rank: u8) -> CompletionItem {
    let analyzer::Suggestion { label, detail, kind, module, replace, import, first } = suggestion;
    let edit = |(span, new_text): (syntax::Span, String)| TextEdit {
        range: analyzer::range(source, span),
        new_text,
    };
    let note = if import.is_some() || (replace.is_some() && kind != CompletionItemKind::MODULE) {
        format!("\n\nImports it from `{module}`.")
    } else {
        String::new()
    };
    CompletionItem {
        sort_text: Some(format!("{}{label}", if first { 0 } else { rank })),
        preselect: first.then_some(true),
        kind: Some(kind),
        label_details: (!module.is_empty()).then(|| CompletionItemLabelDetails {
            detail: None,
            description: Some(module),
        }),
        documentation: Some(Documentation::MarkupContent(MarkupContent {
            kind: MarkupKind::Markdown,
            value: format!("```xenith\n{detail}\n```{note}"),
        })),
        detail: Some(detail),
        filter_text: Some(label.clone()),
        text_edit: Some(CompletionTextEdit::Edit(replace.map(edit).unwrap_or(TextEdit {
            range: typed,
            new_text: label.clone(),
        }))),
        additional_text_edits: import.map(|import| vec![edit(import)]),
        label,
        ..Default::default()
    }
}

fn word_detail(
    analysis: &analyzer::Analysis,
    program: Option<&syntax::Program>,
    name: &str,
    offset: usize,
) -> Option<String> {
    if let Some(symbol) = analysis.definition(name, offset) {
        return Some(format!("```xenith\n{}\n```", symbol.detail));
    }
    if let Some(program) = program {
        if let Some(function) = program
            .functions
            .iter()
            .find(|function| function.name == name)
        {
            return Some(format!(
                "```xenith\n{}\n```",
                analyzer::function_detail(function)
            ));
        }
        if let Some(structure) = program
            .structs
            .iter()
            .find(|structure| structure.name == name)
        {
            return Some(format!(
                "```xenith\n{}\n```",
                analyzer::structure_detail(structure)
            ));
        }
        if let Some(enumeration) = program
            .enums
            .iter()
            .find(|enumeration| enumeration.name == name)
        {
            return Some(format!(
                "```xenith\n{}\n```",
                analyzer::enum_detail(enumeration)
            ));
        }
    }
    analyzer::completion_words(analysis)
        .into_iter()
        .find(|(candidate, _, _)| candidate == name)
        .map(|(_, detail, _)| format!("`{name}`\n\n{detail}"))
}

fn valid_new_name(name: &str) -> bool {
    analyzer::is_identifier(name)
        && !matches!(
            name,
            "function"
                | "fn"
                | "async"
                | "await"
                | "struct"
                | "enum"
                | "let"
                | "mut"
                | "if"
                | "else"
                | "while"
                | "for"
                | "in"
                | "return"
                | "match"
                | "try"
                | "catch"
                | "true"
                | "false"
                | "null"
        )
}

fn project_root(file: &Path) -> PathBuf {
    file.ancestors()
        .find(|path| path.join("xenith.toml").is_file())
        .map(Path::to_path_buf)
        .or_else(|| file.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

fn project_main_path(file: &Path) -> PathBuf {
    file.ancestors()
        .find(|path| path.join("xenith.toml").is_file())
        .map(|root| root.join("src/main.xen"))
        // A package that others use has no main file.
        .filter(|main| main.is_file())
        .unwrap_or_else(|| file.to_path_buf())
}

/// Adds a missing `;`, `async` or `await`, or the parentheses around a condition.
fn insertion_fix(uri: &Url, source: &str, tokens: &[analyzer::NameToken], diagnostic: &Diagnostic) -> Option<CodeActionOrCommand> {
    let insert = |position, text: &str| TextEdit {
        range: Range::new(position, position),
        new_text: text.into(),
    };
    let Range { start, end } = diagnostic.range;
    let (title, edits) = if diagnostic.message.starts_with(syntax::MISSING_SEMICOLON) {
        ("Add `;`", vec![insert(end, ";")])
    } else if diagnostic.message.starts_with(syntax::MISSING_PARENTHESES) {
        ("Add parentheses", vec![insert(start, "("), insert(end, ")")])
    } else if diagnostic.message.starts_with(syntax::MISSING_ASYNC) {
        let token = tokens.iter().find(|token| analyzer::range(source, token.span).start == start)?;
        let function = analyzer::enclosing_function(tokens, token.span.start)?;
        let start = analyzer::range(source, syntax::Span::new(function, function)).start;
        ("Make the function `async`", vec![insert(start, "async ")])
    } else if xenith::native::error::needs_await(diagnostic.message.lines().next()?) {
        ("Add `await`", vec![insert(start, "await ")])
    } else {
        return None;
    };
    Some(CodeActionOrCommand::CodeAction(CodeAction {
        title: title.into(),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit {
            changes: Some(HashMap::from([(uri.clone(), edits)])),
            ..Default::default()
        }),
        is_preferred: Some(true),
        ..Default::default()
    }))
}

/// Makes a key that looks like a field a text, or the value of the variable.
fn key_fixes(uri: &Url, source: &str, tokens: &[analyzer::NameToken], diagnostic: &Diagnostic) -> Vec<CodeActionOrCommand> {
    let start = diagnostic.range.start;
    let Some(token) = tokens.iter().find(|token| analyzer::range(source, token.span).start == start) else {
        return Vec::new();
    };
    let name = &token.text;
    [
        (format!("Use the text `\"{name}\"` as the key"), format!("\"{name}\"")),
        (format!("Use the value of `{name}` as the key"), format!("({name})")),
    ]
    .into_iter()
    .map(|(title, new_text)| {
        let edit = TextEdit {
            range: analyzer::range(source, token.span),
            new_text,
        };
        CodeActionOrCommand::CodeAction(CodeAction {
            title,
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![diagnostic.clone()]),
            edit: Some(WorkspaceEdit {
                changes: Some(HashMap::from([(uri.clone(), vec![edit])])),
                ..Default::default()
            }),
            ..Default::default()
        })
    })
    .collect()
}

/// Writes the type `float`, which is no more, as `f64`, which it was, or as `f32`.
fn float_fixes(uri: &Url, source: &str, tokens: &[analyzer::NameToken], diagnostic: &Diagnostic) -> Vec<CodeActionOrCommand> {
    let written = tokens.iter().find(|token| {
        let range = analyzer::range(source, token.span);
        token.text == "float" && range.start <= diagnostic.range.end && range.end >= diagnostic.range.start
    });
    let Some(token) = written else {
        return Vec::new();
    };
    let fix = |name: &str, preferred: bool| {
        let edit = TextEdit {
            range: analyzer::range(source, token.span),
            new_text: name.to_owned(),
        };
        CodeActionOrCommand::CodeAction(CodeAction {
            title: format!("Replace `float` with `{name}`"),
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![diagnostic.clone()]),
            edit: Some(WorkspaceEdit {
                changes: Some(HashMap::from([(uri.clone(), vec![edit])])),
                ..Default::default()
            }),
            is_preferred: Some(preferred),
            ..Default::default()
        })
    };
    vec![fix("f64", true), fix("f32", false)]
}

/// Imports a name that the file uses without having it.
fn import_fix(
    uri: &Url,
    source: &str,
    diagnostic: &Diagnostic,
    name: &str,
    import: analyzer::MissingImport,
) -> CodeActionOrCommand {
    let edit = TextEdit {
        range: analyzer::range(source, import.span),
        new_text: import.text,
    };
    CodeActionOrCommand::CodeAction(CodeAction {
        title: format!("Import `{name}` from `{}`", import.module),
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit {
            changes: Some(HashMap::from([(uri.clone(), vec![edit])])),
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// What to show after the name at `index`, which has the type `ty`: nothing if the name
/// is no longer one without a type. Every name whose type is not written gets it.
fn type_hint(tokens: &[analyzer::NameToken], index: usize, span: syntax::Span, ty: &str) -> Option<String> {
    tokens.get(index).filter(|token| token.span == span && analyzer::is_identifier(&token.text))?;
    let next = tokens.get(index + 1)?.text.as_str();
    if !matches!(next, "=" | "in" | "," | ")") {
        return None;
    }
    // A name the compiler made up for a type has no place in source.
    if ty.contains(['@', '$', '~']) || ty.contains("__") {
        return None;
    }
    const LONGEST: usize = 48;
    if ty.chars().count() > LONGEST {
        let start: String = ty.chars().take(LONGEST - 1).collect();
        return Some(format!(": {start}…"));
    }
    Some(format!(": {ty}"))
}

/// Where to write the name of each parameter in the call whose `(` is at `open`: before
/// the argument it takes. An argument that says the name itself gets none.
fn parameter_hints<'a>(tokens: &[analyzer::NameToken], open: usize, parameters: &'a [String]) -> Vec<(usize, &'a str)> {
    let Ok(open) = tokens.binary_search_by_key(&open, |token| token.span.start) else {
        return Vec::new();
    };
    if tokens[open].text != "(" || open == 0 {
        return Vec::new();
    }
    // Each argument, from its first token to its last.
    let mut arguments: Vec<(usize, usize)> = Vec::new();
    let (mut depth, mut first, mut closed) = (0usize, open + 1, false);
    for (index, token) in tokens.iter().enumerate().skip(open + 1) {
        match token.text.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "," if depth == 0 => {
                if first < index {
                    arguments.push((first, index - 1));
                }
                first = index + 1;
                if token.text == ")" {
                    closed = true;
                    break;
                }
            }
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
    }
    // One argument alone is rarely in doubt, and a name before each would be in the way.
    if !closed || arguments.len() != parameters.len() || arguments.len() < 2 {
        return Vec::new();
    }
    let plain = |name: &str| name.replace('_', "").to_lowercase();
    // `set_status(201, text)` says what the first is, and `rename(user, name)` both.
    let function = tokens[..open].iter().rev().find(|token| analyzer::is_identifier(&token.text));
    let function = function.map(|token| plain(&token.text)).unwrap_or_default();
    arguments
        .into_iter()
        .zip(parameters)
        .filter(|((_, last), parameter)| {
            let parameter = plain(parameter);
            let said = analyzer::is_identifier(&tokens[*last].text) && plain(&tokens[*last].text).ends_with(&parameter);
            !said && !function.ends_with(&parameter)
        })
        .map(|((first, _), parameter)| (tokens[first].span.start, parameter.as_str()))
        .collect()
}

fn normalize_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let mut roots = Vec::new();
        if let Some(folders) = params.workspace_folders {
            roots.extend(
                folders
                    .into_iter()
                    .filter_map(|folder| folder.uri.to_file_path().ok()),
            );
        }
        if roots.is_empty() {
            if let Some(uri) = params.root_uri {
                if let Ok(path) = uri.to_file_path() {
                    roots.push(path);
                }
            }
        }
        *self.workspace_roots.write().await = roots;
        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "xenith-analyzer".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::INCREMENTAL,
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".into(), ":".into(), "\"".into(), "/".into()]),
                    ..Default::default()
                }),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".into(), ",".into()]),
                    retrigger_characters: Some(vec![",".into()]),
                    ..Default::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                inlay_hint_provider: Some(OneOf::Left(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            legend: SemanticTokensLegend {
                                token_types: vec![
                                    SemanticTokenType::KEYWORD,
                                    SemanticTokenType::FUNCTION,
                                    SemanticTokenType::TYPE,
                                    SemanticTokenType::VARIABLE,
                                    SemanticTokenType::PROPERTY,
                                    SemanticTokenType::ENUM_MEMBER,
                                    SemanticTokenType::VARIABLE,
                                ],
                                token_modifiers: vec![],
                            },
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            range: Some(false),
                            work_done_progress_options: Default::default(),
                        },
                    ),
                ),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "xenith-analyzer ready")
            .await;
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let document = params.text_document;
        self.documents.write().await.insert(
            document.uri.clone(),
            Document {
                text: document.text.clone(),
                version: document.version,
            },
        );
        self.update_workspace_document(&document.uri, &document.text)
            .await;
        self.refresh(document.uri, document.text, document.version)
            .await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        let version = params.text_document.version;
        let mut text = self
            .documents
            .read()
            .await
            .get(&uri)
            .map(|document| document.text.clone());
        let Some(mut text) = text.take() else {
            return;
        };
        for change in params.content_changes {
            if let Some(range) = change.range {
                let start = analyzer::position_offset(&text, range.start);
                let end = analyzer::position_offset(&text, range.end).max(start);
                let start = text.floor_char_boundary(start.min(text.len()));
                let end = text.floor_char_boundary(end.min(text.len()));
                text.replace_range(start..end, &change.text);
            } else {
                text = change.text;
            }
        }
        self.documents.write().await.insert(
            uri.clone(),
            Document {
                text: text.clone(),
                version,
            },
        );
        self.update_workspace_document(&uri, &text).await;
        self.refresh(uri, text, version).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.documents.write().await.remove(&uri);
        if let Ok(path) = uri.to_file_path() {
            if let Ok(source) = tokio::fs::read_to_string(&path).await {
                self.update_workspace_document(&uri, &source).await;
            } else {
                self.workspace.write().await.remove(&path);
            }
        }
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let offset = analyzer::position_offset(&source, params.text_document_position.position);
        let current = analysis
            .token_at(offset)
            .filter(|token| analyzer::is_identifier(&token.text));
        let interpolated = interpolated_name(&analysis, &source, offset);
        let prefix = interpolated
            .as_ref()
            .map(|token| source[token.span.start..offset].to_owned())
            .or_else(|| {
                current.map(|token| {
                    let end = offset.min(token.span.end);
                    source[token.span.start..source.floor_char_boundary(end)].to_owned()
                })
            })
            .unwrap_or_default();
        let replacement = interpolated.as_ref().or(current).map_or(
            Range::new(
                params.text_document_position.position,
                params.text_document_position.position,
            ),
            |token| analyzer::range(&source, token.span),
        );
        self.ensure_workspace().await;
        let in_grab = self.workspace.read().await.import_suggestions(&path, offset);
        if let Some(suggestions) = in_grab.filter(|_| interpolated.is_none()) {
            let items = suggestions
                .into_iter()
                .map(|suggestion| suggestion_item(&source, replacement, suggestion, 1))
                .collect();
            return Ok(Some(CompletionResponse::Array(items)));
        }
        // A quote or a slash asks only for the modules of a `grab` statement.
        let asked_by = params.context.as_ref().and_then(|context| context.trigger_character.as_deref());
        if matches!(asked_by, Some("\"" | "/")) {
            return Ok(None);
        }
        let before_cursor_token = analyzer::lex(&source)
            .into_iter()
            .filter(|token| token.span.end <= current.map_or(offset, |token| token.span.start))
            .collect::<Vec<_>>();
        let type_context = before_cursor_token.last().is_some_and(|token| {
            matches!(token.text.as_str(), ":" | "->" | "<" | ",")
                && before_cursor_token
                    .iter()
                    .rev()
                    .skip(1)
                    .take(3)
                    .any(|previous| {
                        matches!(previous.text.as_str(), ":" | "->" | "list" | "map" | "<")
                    })
        }) || before_cursor_token
            .last()
            .is_some_and(|token| matches!(token.text.as_str(), ":" | "->"));
        let cursor_token_start = current.map_or(offset, |token| token.span.start);
        let type_context = type_context
            && !self
                .workspace
                .read()
                .await
                .in_literal_value(&path, cursor_token_start);
        let before = analyzer::lex(&source)
            .into_iter()
            .filter(|token| token.span.end <= cursor_token_start)
            .collect::<Vec<_>>();
        let member_receiver = before
            .last()
            .filter(|token| token.text == ".")
            .and_then(|_| before.get(before.len().saturating_sub(2)))
            .map(|token| token.text.as_str());
        let member_receiver = member_receiver.filter(|_| interpolated.is_none());
        let cursor_offset = interpolated
            .as_ref()
            .map_or(cursor_token_start, |token| token.span.start);
        if interpolated.is_none() && member_receiver.is_none() {
            let fields = self
                .workspace
                .read()
                .await
                .literal_fields(&path, cursor_token_start);
            if let Some(fields) = fields {
                return Ok(Some(CompletionResponse::Array(completion_items(
                    fields,
                    &prefix,
                    replacement,
                    &[],
                ))));
            }
        }
        let preferred = if interpolated.is_none() && member_receiver.is_none() {
            self.workspace
                .read()
                .await
                .expected_variants(&path, cursor_token_start)
        } else {
            Vec::new()
        };
        // `User::`, where only what belongs to the type can follow.
        let type_receiver = match before.as_slice() {
            [.., ty, first, second] if first.text == ":" && second.text == ":" => Some(ty.text.as_str()),
            _ => None,
        };
        if let Some(ty) = type_receiver.filter(|_| interpolated.is_none()) {
            let members = self.workspace.read().await.type_members(&path, ty);
            if !members.is_empty() {
                return Ok(Some(CompletionResponse::Array(completion_items(members, &prefix, replacement, &[]))));
            }
        }
        let mut candidates = analyzer::completion_words(&analysis);
        let scoped =
            self.workspace
                .read()
                .await
                .completion_symbols(&path, member_receiver, cursor_offset);
        if member_receiver.is_some() {
            candidates = scoped;
        } else {
            candidates.extend(scoped);
        }
        let preferred_labels: Vec<String> = preferred
            .iter()
            .map(|(label, _, _)| label.clone())
            .collect();
        candidates.retain(|(label, _, _)| !preferred_labels.contains(label));
        candidates.extend(preferred);
        candidates.sort_by(|left, right| left.0.cmp(&right.0));
        candidates.dedup_by(|left, right| left.0 == right.0);
        let active_function = analysis
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == SymbolKind::FUNCTION
                    && symbol.full_span.start <= offset
                    && offset <= symbol.full_span.end
            })
            .min_by_key(|symbol| symbol.full_span.end - symbol.full_span.start);
        let type_context = type_context && preferred_labels.is_empty();
        candidates.retain(|(label, _, kind)| {
            if type_context {
                return *kind == CompletionItemKind::TYPE_PARAMETER
                    || *kind == CompletionItemKind::STRUCT
                    || *kind == CompletionItemKind::INTERFACE
                    || *kind == CompletionItemKind::ENUM;
            }
            if *kind != CompletionItemKind::VARIABLE {
                return true;
            }
            let Some(scope) = active_function else {
                return false;
            };
            analysis.symbols.iter().any(|symbol| {
                symbol.name == *label
                    && symbol.kind == SymbolKind::VARIABLE
                    && scope.full_span.start <= symbol.span.start
                    && symbol.span.start <= offset
                    && symbol.span.end <= scope.full_span.end
            })
        });
        // Names that are not here yet, each with the import that brings it in. They come
        // after everything the file already has.
        let importable = if member_receiver.is_none() {
            self.workspace.read().await.importable(&path, &prefix)
        } else {
            Vec::new()
        };
        let importable: Vec<_> = importable
            .into_iter()
            .filter(|suggestion| {
                let is_type = matches!(
                    suggestion.kind,
                    CompletionItemKind::STRUCT | CompletionItemKind::INTERFACE | CompletionItemKind::ENUM
                );
                (!type_context || is_type) && !candidates.iter().any(|(label, _, _)| *label == suggestion.label)
            })
            .collect();
        let mut items = completion_items(candidates, &prefix, replacement, &preferred_labels);
        items.extend(
            importable
                .into_iter()
                .map(|suggestion| {
                    // Those written as it was typed come before those in another case.
                    let rank = if suggestion.label.starts_with(&prefix) { 5 } else { 6 };
                    suggestion_item(&source, replacement, suggestion, rank)
                }),
        );
        Ok(Some(CompletionResponse::Array(items)))
    }

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let position = params.text_document_position_params;
        let Some(source) = self.source(&position.text_document.uri).await else {
            return Ok(None);
        };
        let path = position
            .text_document
            .uri
            .to_file_path()
            .unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let offset = analyzer::position_offset(&source, position.position);
        let Some(token) = token_at(&analysis, &source, position.position)
            .cloned()
            .or_else(|| interpolated_name(&analysis, &source, offset))
        else {
            return Ok(None);
        };
        self.ensure_workspace().await;
        let contents = {
            let workspace = self.workspace.read().await;
            workspace
                .symbol_at(&path, token.span.start)
                .filter(|id| id.name == token.text)
                .or_else(|| workspace.symbol_named(&path, &token.text, token.span.start))
                .and_then(|id| {
                    workspace
                        .definition(&id)
                        .map(|(_, symbol)| format!("```xenith\n{}\n```", symbol.detail))
                })
        }
        .or_else(|| word_detail(&analysis, None, &token.text, token.span.start));
        Ok(contents.map(|value| Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            range: Some(analyzer::range(&source, token.span)),
        }))
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let position = params.text_document_position_params;
        let uri = position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let offset = analyzer::position_offset(&source, position.position);
        let Some(token) = token_at(&analysis, &source, position.position)
            .cloned()
            .or_else(|| interpolated_name(&analysis, &source, offset))
        else {
            return Ok(None);
        };
        self.ensure_workspace().await;
        let found = {
            let workspace = self.workspace.read().await;
            workspace
                .symbol_at(&path, token.span.start)
                .filter(|id| id.name == token.text)
                .or_else(|| workspace.symbol_named(&path, &token.text, token.span.start))
        };
        if let Some(id) = found {
            if let Some((module, symbol)) = self.workspace.read().await.definition(&id) {
                if let Ok(target_uri) = Url::from_file_path(&module.path) {
                    return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                        uri: target_uri,
                        range: analyzer::range(&module.source, symbol.span),
                    })));
                }
            }
        }
        Ok(None)
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let position = params.text_document_position;
        let uri = position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let Some(token) = token_at(&analysis, &source, position.position) else {
            return Ok(Some(Vec::new()));
        };
        self.ensure_workspace().await;
        let workspace = self.workspace.read().await;
        let Some(id) = workspace.symbol_at(&path, token.span.start) else {
            return Ok(Some(Vec::new()));
        };
        let include_declaration = params.context.include_declaration;
        let locations = workspace
            .references(&id)
            .into_iter()
            .filter_map(|(path, span)| {
                if !include_declaration
                    && path == id.path
                    && span.start == id.start
                    && span.end == id.end
                {
                    return None;
                }
                let module = workspace.modules.get(&path)?;
                Some(Location {
                    uri: Url::from_file_path(&path).ok()?,
                    range: analyzer::range(&module.source, span),
                })
            })
            .collect();
        Ok(Some(locations))
    }

    async fn rename(&self, params: RenameParams) -> Result<Option<WorkspaceEdit>> {
        if !valid_new_name(&params.new_name) {
            return Ok(None);
        }
        let position = params.text_document_position;
        let uri = position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let Some(token) = token_at(&analysis, &source, position.position) else {
            return Ok(None);
        };
        self.ensure_workspace().await;
        let workspace = self.workspace.read().await;
        let Some(id) = workspace.symbol_at(&path, token.span.start) else {
            return Ok(None);
        };
        if workspace.rename_conflict(&id, &params.new_name).is_some() {
            return Ok(None);
        }
        let mut changes = HashMap::new();
        for (path, span) in workspace.references(&id) {
            if let Some(module) = workspace.modules.get(&path) {
                if let Ok(document_uri) = Url::from_file_path(&path) {
                    changes
                        .entry(document_uri)
                        .or_insert_with(Vec::new)
                        .push(TextEdit {
                            range: analyzer::range(&module.source, span),
                            new_text: params.new_name.clone(),
                        });
                }
            }
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }))
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let mut symbols = analyzer::Analysis::new(&path, &source).document_symbols;
        analyzer::set_document_symbol_ranges(&mut symbols, &source);
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        let uri = params.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let keywords = analyzer::KEYWORDS;
        self.ensure_workspace().await;
        let workspace = self.workspace.read().await;
        let mut tokens = Vec::new();
        for token in &analysis.tokens {
            if !analyzer::is_identifier(&token.text) {
                continue;
            }
            let kind =
                if keywords.contains(&token.text.as_str()) {
                    Some(0)
                } else if analysis
                    .symbols
                    .iter()
                    .any(|symbol| symbol.span == token.span && symbol.kind == SymbolKind::FUNCTION)
                {
                    Some(1)
                } else if analysis.symbols.iter().any(|symbol| {
                    symbol.span == token.span
                        && matches!(symbol.kind, SymbolKind::STRUCT | SymbolKind::ENUM)
                }) {
                    Some(2)
                } else if analysis
                    .symbols
                    .iter()
                    .any(|symbol| symbol.span == token.span && symbol.kind == SymbolKind::FIELD)
                {
                    Some(4)
                } else if analysis.symbols.iter().any(|symbol| {
                    symbol.span == token.span
                        && matches!(symbol.kind, SymbolKind::VARIABLE | SymbolKind::CONSTANT)
                }) {
                    Some(3)
                } else if analysis.symbols.iter().any(|symbol| {
                    symbol.span == token.span && symbol.kind == SymbolKind::ENUM_MEMBER
                }) {
                    Some(5)
                } else {
                    // Uses: bare variants and constants resolve through the project.
                    workspace.symbol_at(&path, token.span.start).and_then(|id| {
                        if id.kind == format!("{:?}", SymbolKind::ENUM_MEMBER) {
                            Some(5)
                        } else if id.kind == format!("{:?}", SymbolKind::CONSTANT) {
                            Some(6)
                        } else {
                            None
                        }
                    })
                };
            let Some(kind) = kind else {
                continue;
            };
            let start = analyzer::offset_position(&source, token.span.start);
            let end = analyzer::offset_position(&source, token.span.end);
            tokens.push((start, end, kind));
        }
        let mut data = Vec::new();
        let mut previous_line = 0;
        let mut previous_column = 0;
        for (start, end, kind) in tokens {
            let delta_line = start.line - previous_line;
            let delta_start = if delta_line == 0 {
                start.character - previous_column
            } else {
                start.character
            };
            data.push(SemanticToken {
                delta_line,
                delta_start,
                length: end.character.saturating_sub(start.character),
                token_type: kind,
                token_modifiers_bitset: 0,
            });
            previous_line = start.line;
            previous_column = start.character;
        }
        Ok(Some(SemanticTokensResult::Tokens(SemanticTokens {
            result_id: None,
            data,
        })))
    }

    async fn signature_help(&self, params: SignatureHelpParams) -> Result<Option<SignatureHelp>> {
        let position = params.text_document_position_params;
        let uri = position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let offset = analyzer::position_offset(&source, position.position);
        let tokens = analyzer::lex(&source);
        let mut depth = 0i32;
        let mut open = None;
        let end = tokens.partition_point(|token| token.span.start < offset);
        for (index, token) in tokens[..end].iter().enumerate().rev() {
            match token.text.as_str() {
                ")" => depth += 1,
                "(" if depth == 0 => {
                    open = Some(index);
                    break;
                }
                "(" => depth -= 1,
                _ => {}
            }
        }
        let Some(open) = open else {
            return Ok(None);
        };
        let Some(callee) = tokens
            .get(open.wrapping_sub(1))
            .filter(|t| analyzer::is_identifier(&t.text))
        else {
            return Ok(None);
        };
        let namespace = if open >= 2 && tokens[open - 2].text == "." {
            open.checked_sub(3).map(|index| tokens[index].text.as_str())
        } else {
            None
        };
        let active_parameter = tokens[open + 1..]
            .iter()
            .take_while(|t| t.span.start < offset)
            .filter(|t| t.text == ",")
            .count() as u32;
        self.ensure_workspace().await;
        let Some(function) = self.workspace.read().await.function_for_name(
            &uri.to_file_path().unwrap_or_default(),
            &callee.text,
            namespace,
        ) else {
            return Ok(None);
        };
        let label = analyzer::function_detail(&function);
        let parameters = function
            .params
            .iter()
            .map(|parameter| ParameterInformation {
                label: ParameterLabel::Simple(format!(
                    "{}: {}",
                    parameter.name,
                    analyzer::display_type(&parameter.ty)
                )),
                documentation: None,
            })
            .collect();
        Ok(Some(SignatureHelp {
            signatures: vec![SignatureInformation {
                label,
                documentation: None,
                parameters: Some(parameters),
                active_parameter: Some(active_parameter),
            }],
            active_signature: Some(0),
            active_parameter: Some(active_parameter),
        }))
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> Result<Option<Vec<SymbolInformation>>> {
        self.ensure_workspace().await;
        Ok(Some(
            self.workspace.read().await.workspace_symbols(&params.query),
        ))
    }

    async fn inlay_hint(&self, params: InlayHintParams) -> Result<Option<Vec<InlayHint>>> {
        let uri = params.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let project = normalize_path(&project_main_path(&path));
        let file = normalize_path(&path);
        let found = match self.hints.read().await.get(&project) {
            Some(hints) => hints.shown.in_file(|other| normalize_path(other) == file, &source),
            None => return Ok(None),
        };
        let hints::InFile { types: found, calls } = found;
        let tokens = analyzer::lex(&source);
        self.ensure_workspace().await;
        let workspace = self.workspace.read().await;
        let (from, to) = (
            analyzer::position_offset(&source, params.range.start),
            analyzer::position_offset(&source, params.range.end),
        );
        let mut items = Vec::new();
        for (span, shown) in found {
            if span.end < from || span.start > to {
                continue;
            }
            let Ok(index) = tokens.binary_search_by_key(&span.start, |token| token.span.start) else {
                continue;
            };
            let ty = match shown {
                hints::Shown::Sure(ty) => ty,
                hints::Shown::Either(found, general) => {
                    let name = &tokens[index].text;
                    let Some(read) = workspace.member_type(&path, name, span.end) else {
                        continue;
                    };
                    let read = analyzer::display_type(&read);
                    if read == analyzer::display_type(&general) {
                        general
                    } else if read == analyzer::display_type(&found) {
                        found
                    } else {
                        continue;
                    }
                }
            };
            let Some(label) = type_hint(&tokens, index, span, &hints::written(&ty)) else {
                continue;
            };
            items.push(InlayHint {
                position: analyzer::offset_position(&source, span.end),
                label: InlayHintLabel::String(label),
                kind: Some(InlayHintKind::TYPE),
                text_edits: None,
                tooltip: None,
                padding_left: None,
                padding_right: None,
                data: None,
            });
        }
        for (open, parameters) in calls {
            if open < from || open > to {
                continue;
            }
            for (at, name) in parameter_hints(&tokens, open, &parameters) {
                items.push(InlayHint {
                    position: analyzer::offset_position(&source, at),
                    label: InlayHintLabel::String(format!("{name}:")),
                    kind: Some(InlayHintKind::PARAMETER),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: Some(true),
                    data: None,
                });
            }
        }
        Ok(Some(items))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = params.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let tokens = analyzer::lex(&source);
        let path = uri.to_file_path().unwrap_or_default();
        self.ensure_workspace().await;
        let mut actions = Vec::new();
        for diagnostic in params.context.diagnostics {
            if let Some(action) = insertion_fix(&uri, &source, &tokens, &diagnostic) {
                actions.push(action);
                continue;
            }
            let first_line = diagnostic.message.lines().next().unwrap_or_default();
            if first_line.contains(syntax::NO_FLOAT) {
                actions.extend(float_fixes(&uri, &source, &tokens, &diagnostic));
                continue;
            }
            if first_line.contains("` is written like a field, but this is a map") {
                actions.extend(key_fixes(&uri, &source, &tokens, &diagnostic));
                continue;
            }
            let missing = xenith::native::error::missing_name(first_line)
                .map(|name| name.rsplit("__").next().unwrap_or(name));
            if let Some(name) = missing {
                let imports = self.workspace.read().await.missing_imports(&path, name);
                for import in imports {
                    actions.push(import_fix(&uri, &source, &diagnostic, name, import));
                }
            }
            let Some((misspelled, replacement)) =
                xenith::native::error::typo_suggestion(&source, first_line)
            else {
                continue;
            };
            let Some(token) = tokens.iter().find(|token| {
                token.text == misspelled
                    && analyzer::range(&source, token.span).start <= diagnostic.range.end
                    && analyzer::range(&source, token.span).end >= diagnostic.range.start
            }) else {
                continue;
            };
            let edit = WorkspaceEdit {
                changes: Some(HashMap::from([(
                    uri.clone(),
                    vec![TextEdit {
                        range: analyzer::range(&source, token.span),
                        new_text: replacement.clone(),
                    }],
                )])),
                ..Default::default()
            };
            actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Replace `{misspelled}` with `{replacement}`"),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![diagnostic]),
                edit: Some(edit),
                is_preferred: Some(true),
                ..Default::default()
            }));
        }
        Ok(Some(actions))
    }
}

#[tokio::main]
async fn main() {
    let (service, socket) = LspService::build(|client| Backend {
        client,
        documents: Arc::new(RwLock::new(HashMap::new())),
        workspace_roots: Arc::new(RwLock::new(Vec::new())),
        checked_projects: Arc::new(RwLock::new(HashMap::new())),
        workspace: Arc::new(RwLock::new(analyzer::WorkspaceIndex::default())),
        hints: Arc::new(RwLock::new(HashMap::new())),
    })
    .finish();
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_becomes_an_f64_or_an_f32() {
        let source = "function half(value: float) -> f64 { return value / 2.0; }";
        let errors = syntax::parse(Path::new("main.xen"), source).unwrap_err();
        assert_eq!(errors.len(), 1);
        let diagnostic = to_lsp(source, errors.into_iter().next().unwrap());
        assert!(diagnostic.message.contains(syntax::NO_FLOAT), "{}", diagnostic.message);

        let uri = Url::parse("file:///main.xen").unwrap();
        let fixes = float_fixes(&uri, source, &analyzer::lex(source), &diagnostic);
        let written: Vec<_> = fixes
            .iter()
            .map(|fix| {
                let CodeActionOrCommand::CodeAction(action) = fix else {
                    panic!("a fix is a code action");
                };
                let edits = &action.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri];
                (edits[0].new_text.clone(), edits[0].range.start.character, action.is_preferred)
            })
            .collect();
        assert_eq!(written, [("f64".to_owned(), 21, Some(true)), ("f32".to_owned(), 21, Some(false))]);
    }

    #[test]
    fn a_type_is_shown_wherever_it_is_not_written() {
        let shown = |source: &str, ty: &str| {
            let tokens = analyzer::lex(source);
            let index = tokens.iter().position(|token| token.text == "name").unwrap();
            type_hint(&tokens, index, tokens[index].span, ty)
        };

        assert_eq!(shown("let name = lower(text);", "string"), Some(": string".into()));
        assert_eq!(shown("for (name in names) echo(name);", "string"), Some(": string".into()));
        assert_eq!(shown("let name: string = lower(text);", "string"), None);
        assert_eq!(shown("let name = \"Ada\";", "string"), Some(": string".into()));
        assert_eq!(shown("let name = User { id: 1 };", "User"), Some(": User".into()));
        assert_eq!(shown("let name = await User::find(db);", "User"), Some(": User".into()));
        assert_eq!(shown("let name = fn(n: i32) -> i32 => n;", "fn(i32) -> i32"), Some(": fn(i32) -> i32".into()));
    }

    #[test]
    fn parameters_are_named_where_the_arguments_do_not_say_them() {
        let named = |source: &str, parameters: &[&str]| {
            let tokens = analyzer::lex(source);
            let parameters: Vec<String> = parameters.iter().map(|name| name.to_string()).collect();
            let hints = parameter_hints(&tokens, source.find('(').unwrap(), &parameters);
            hints.into_iter().map(|(at, name)| format!("{name}: {}", &source[at..at + 1])).collect::<Vec<_>>()
        };

        assert_eq!(named("fail(404, \"no such order\");", &["status", "message"]), ["status: 4", "message: \""]);
        assert_eq!(named("slice(text, 0, len(text));", &["text", "start", "end"]), ["start: 0", "end: l"]);
        assert_eq!(named("place(tx, order.user_id, [1, 2]);", &["db", "user_id", "items"]), ["db: t", "items: ["]);
        assert_eq!(named("set_status(201, reply);", &["status", "response"]), ["response: r"]);
        // One argument, or a number of them that the function does not take.
        assert!(named("trim(given);", &["text"]).is_empty());
        assert!(named("fail(404);", &["status", "message"]).is_empty());
    }

    #[test]
    fn project_type_errors_keep_the_imported_file_location() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let main = src.join("main.xen");
        let helper = src.join("helper.xen");
        std::fs::write(
            &main,
            "grab { bad } from \"helper\";\nfunction main() -> i32 { return bad(1i64); }",
        )
        .unwrap();
        let helper_source = "export function bad(value: i64) -> i32 { return value; }";
        std::fs::write(&helper, helper_source).unwrap();

        let (program, paths) = project::load_program(&main).unwrap();
        let errors = check::check_incremental_with_files(&program, None).unwrap_err();
        let sets = project_error_diagnostic_sets(
            &paths,
            &main,
            &std::fs::read_to_string(&main).unwrap(),
            &HashMap::new(),
            errors,
        );
        let helper_path = helper.canonicalize().unwrap();
        assert!(sets.iter().any(|(path, _, diagnostics)| {
            normalize_path(path) == helper_path
                && diagnostics.iter().any(|diagnostic| {
                    diagnostic.range.start.character as usize
                        == helper_source.rfind("value").unwrap()
                        && diagnostic.range.end.character as usize
                            == helper_source.rfind("value").unwrap() + "value".len()
                })
        }));
    }

    #[test]
    fn packages_without_a_main_file_are_checked_too() {
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("src/lib.xen");
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(root.path().join("xenith.toml"), "[package]\nname = \"lib\"\n").unwrap();
        let messages = |source: &str| {
            std::fs::write(&library, source).unwrap();
            assert_eq!(project_main_path(&library), library);
            let uri = Url::from_file_path(&library).unwrap();
            let (sets, _) = diagnostics(&uri, source, &HashMap::new(), None, None);
            let found = sets.into_iter().flat_map(|(_, _, found)| found);
            found.map(|found| found.message).collect::<Vec<_>>()
        };
        assert_eq!(messages("export external function beep() -> null;"), [""; 0]);
        assert_eq!(
            messages("export function one() -> i32 { return 1; }"),
            [""; 0]
        );
        let found = messages("export function one() -> i32 { return missing; }");
        assert!(found.iter().any(|message| message.starts_with("unknown name")));
    }

    #[test]
    fn missing_punctuation_can_be_added() {
        let source = "function main() -> i32 { if true { } return 0 }";
        let uri = Url::parse("file:///main.xen").unwrap();
        let errors = syntax::parse(Path::new("main.xen"), source).unwrap_err();
        let added: Vec<_> = errors
            .into_iter()
            .flat_map(|error| {
                let action = insertion_fix(&uri, source, &analyzer::lex(source), &to_lsp(source, error)).unwrap();
                let CodeActionOrCommand::CodeAction(action) = action else {
                    unreachable!()
                };
                action.edit.unwrap().changes.unwrap().remove(&uri).unwrap()
            })
            .map(|edit| (edit.range.start.character, edit.new_text))
            .collect();
        assert_eq!(
            added,
            [(28, "(".into()), (32, ")".into()), (45, ";".into())]
        );
    }

    #[test]
    fn a_bare_key_can_become_a_text_or_a_value() {
        let source = "function main() -> i32 { let name = \"a\"; let ages = { name: 1 }; return 0; }";
        let uri = Url::parse("file:///main.xen").unwrap();
        let program = syntax::parse(Path::new("main.xen"), source).unwrap();
        let error = xenith::native::check::check(&program).unwrap_err().into_iter().next().unwrap();
        let fixed: Vec<_> = key_fixes(&uri, source, &analyzer::lex(source), &to_lsp(source, error))
            .into_iter()
            .map(|action| {
                let CodeActionOrCommand::CodeAction(action) = action else {
                    unreachable!()
                };
                let edit = action.edit.unwrap().changes.unwrap().remove(&uri).unwrap().remove(0);
                let (start, end) = (edit.range.start.character as usize, edit.range.end.character as usize);
                format!("{}{}{}", &source[..start], edit.new_text, &source[end..])
            })
            .collect();
        assert_eq!(
            fixed,
            [source.replace("{ name:", "{ \"name\":"), source.replace("{ name:", "{ (name):")]
        );
    }

    #[test]
    fn async_and_await_can_be_added() {
        let fixed = |source: &str| {
            let uri = Url::parse("file:///main.xen").unwrap();
            let error = match syntax::parse(Path::new("main.xen"), source) {
                Err(errors) => errors.into_iter().next().unwrap(),
                Ok(program) => xenith::native::check::check(&program).unwrap_err().into_iter().next().unwrap(),
            };
            let action = insertion_fix(&uri, source, &analyzer::lex(source), &to_lsp(source, error)).unwrap();
            let CodeActionOrCommand::CodeAction(action) = action else {
                unreachable!()
            };
            let edits = action.edit.unwrap().changes.unwrap().remove(&uri).unwrap();
            let at = edits[0].range.start.character as usize;
            format!("{}{}{}", &source[..at], edits[0].new_text, &source[at..])
        };
        let load = "async function load(n: i32) -> i32 { return n; } ";
        let expect = |before: &str, after: &str| {
            assert_eq!(fixed(&format!("{load}{before}")), format!("{load}{after}"));
        };
        expect(
            "function main() -> i32 { return await load(0); }",
            "async function main() -> i32 { return await load(0); }",
        );
        expect(
            "function main() -> i32 { let f = fn(n: i32) -> i32 => await load(n); return 0; }",
            "function main() -> i32 { let f = async fn(n: i32) -> i32 => await load(n); return 0; }",
        );
        expect(
            "function main() -> i32 { let f = fn(n: i32) -> i32 => n; return await load(0); }",
            "async function main() -> i32 { let f = fn(n: i32) -> i32 => n; return await load(0); }",
        );
        expect(
            "async function main() -> i32 { let n: i32 = load(0); return n; }",
            "async function main() -> i32 { let n: i32 = await load(0); return n; }",
        );
    }

    #[test]
    fn inline_type_errors_include_plain_explanation_and_fix_direction() {
        let source = "function main() -> i32 { return \"bad\"; }";
        let message = "return type mismatch in `main`: expected `i32`, found `string`";
        let diagnostic = to_lsp(
            source,
            syntax::Diagnostic {
                message: message.into(),
                span: None,
            },
        );
        assert!(
            diagnostic
                .message
                .contains("the function promises to return")
        );
        assert!(diagnostic.message.contains("make the returned value match"));
        assert_eq!(
            diagnostic.code,
            Some(NumberOrString::String("XEN2001".into()))
        );
        assert!(diagnostic.range.start.character > source.find("main").unwrap() as u32);
    }
}
