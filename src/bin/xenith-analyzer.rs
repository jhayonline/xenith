use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::sync::RwLock;
use tower_lsp::{Client, LanguageServer, LspService, Server, jsonrpc::Result, lsp_types::*};
use xenith::native::{NativeError, analyzer, check, project, syntax};

#[derive(Clone)]
struct Document {
    text: String,
    version: i32,
}

struct Backend {
    client: Client,
    documents: Arc<RwLock<HashMap<Url, Document>>>,
    workspace_roots: Arc<RwLock<Vec<PathBuf>>>,
}

impl Backend {
    async fn source(&self, uri: &Url) -> Option<String> {
        if let Some(document) = self.documents.read().await.get(uri) {
            return Some(document.text.clone());
        }
        let path = uri.to_file_path().ok()?;
        tokio::fs::read_to_string(path).await.ok()
    }

    async fn open_sources(&self, current_uri: &Url, current_text: &str) -> HashMap<Url, Document> {
        let mut documents = self.documents.read().await.clone();
        documents.insert(
            current_uri.clone(),
            Document {
                text: current_text.to_owned(),
                version: self
                    .documents
                    .read()
                    .await
                    .get(current_uri)
                    .map_or(0, |doc| doc.version),
            },
        );
        documents
    }

    fn project_program(uri: &Url, source: &str) -> Option<syntax::Program> {
        let path = uri.to_file_path().ok()?;
        project::load_program_with_source(&path, source)
            .ok()
            .map(|(program, _)| program)
    }

    async fn refresh(&self, uri: Url, text: String, version: i32) {
        let diagnostic_uri = uri.clone();
        let items = tokio::task::spawn_blocking(move || diagnostics(&diagnostic_uri, &text))
            .await
            .unwrap_or_default();
        if self.documents.read().await.get(&uri).map(|doc| doc.version) != Some(version) {
            return;
        }
        self.client
            .publish_diagnostics(uri, items, Some(version))
            .await;
    }
}

fn diagnostics(uri: &Url, source: &str) -> Vec<Diagnostic> {
    let path = uri
        .to_file_path()
        .unwrap_or_else(|_| PathBuf::from("<buffer>"));
    match syntax::parse(&path, source) {
        Ok(_) => {}
        Err(errors) => {
            return errors
                .into_iter()
                .map(|error| to_lsp(source, error))
                .collect();
        }
    }
    let (program, _) = match project::load_program_with_source(&path, source) {
        Ok(program) => program,
        Err(NativeError::Diagnostics {
            diagnostics: errors,
            ..
        }) => {
            return errors
                .into_iter()
                .map(|error| to_lsp(source, error))
                .collect();
        }
        Err(error) => {
            return vec![to_lsp(
                source,
                syntax::Diagnostic {
                    message: error.to_string(),
                    span: None,
                },
            )];
        }
    };
    match check::check(&program) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .map(|error| to_lsp(source, error))
            .collect(),
    }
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
    let span = error.span.unwrap_or_else(|| {
        let name = error
            .message
            .split_once('`')
            .and_then(|(_, tail)| tail.split_once('`').map(|(name, _)| name));
        name.and_then(|name| {
            analyzer::lex(source)
                .into_iter()
                .find(|token| token.text == name)
                .map(|token| token.span)
        })
        .unwrap_or(syntax::Span::new(0, 0))
    });
    Diagnostic {
        range: analyzer::range(source, span),
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some("xenith-analyzer".into()),
        message,
        code: Some(NumberOrString::String(code)),
        ..Default::default()
    }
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

fn xenith_files(root: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || matches!(name.as_ref(), "target" | "node_modules" | "vendor")
            {
                continue;
            }
            if path.is_dir() {
                visit(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "xen") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(root, &mut files);
    files
}

fn project_root(file: &Path) -> PathBuf {
    file.ancestors()
        .find(|path| path.join("xenith.toml").is_file())
        .map(Path::to_path_buf)
        .or_else(|| file.parent().map(Path::to_path_buf))
        .unwrap_or_default()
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
                    trigger_characters: Some(vec![".".into(), ":".into()]),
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
        self.refresh(uri, text, version).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.documents.write().await.remove(&uri);
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let path = uri.to_file_path().unwrap_or_default();
        let analysis = analyzer::Analysis::new(&path, &source);
        let program = Self::project_program(&uri, &source);
        let offset = analyzer::position_offset(&source, params.text_document_position.position);
        let current = analysis
            .token_at(offset)
            .filter(|token| analyzer::is_identifier(&token.text));
        let prefix = current
            .map(|token| {
                let end = offset.min(token.span.end);
                source[token.span.start..source.floor_char_boundary(end)].to_owned()
            })
            .unwrap_or_default();
        let replacement = current.map_or(
            Range::new(
                params.text_document_position.position,
                params.text_document_position.position,
            ),
            |token| analyzer::range(&source, token.span),
        );
        let mut candidates = analyzer::completion_words(&analysis);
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
        if let Some(program) = &program {
            let cursor_token_start = current.map_or(offset, |token| token.span.start);
            let before = analyzer::lex(&source)
                .into_iter()
                .filter(|token| token.span.end <= cursor_token_start)
                .collect::<Vec<_>>();
            let member_receiver = before
                .last()
                .filter(|token| token.text == ".")
                .and_then(|_| before.get(before.len().saturating_sub(2)))
                .map(|token| token.text.as_str());
            if let Some(receiver) = member_receiver {
                let mut receiver_type = None;
                for pair in before.windows(3).rev() {
                    if pair[0].text == receiver && pair[1].text == ":" {
                        receiver_type = Some(pair[2].text.as_str());
                        break;
                    }
                }
                if let Some(ty) = receiver_type {
                    candidates = program
                        .structs
                        .iter()
                        .find(|structure| structure.name == ty)
                        .map(|structure| {
                            structure
                                .fields
                                .iter()
                                .map(|field| {
                                    (
                                        field.name.clone(),
                                        analyzer::display_type(&field.ty),
                                        CompletionItemKind::FIELD,
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                } else {
                    candidates.clear();
                }
            }
            candidates.extend(program.functions.iter().map(|function| {
                (
                    function.name.clone(),
                    analyzer::function_detail(function),
                    CompletionItemKind::FUNCTION,
                )
            }));
            candidates.extend(program.structs.iter().map(|structure| {
                (
                    structure.name.clone(),
                    analyzer::structure_detail(structure),
                    CompletionItemKind::STRUCT,
                )
            }));
            candidates.extend(program.enums.iter().map(|enumeration| {
                (
                    enumeration.name.clone(),
                    analyzer::enum_detail(enumeration),
                    CompletionItemKind::ENUM,
                )
            }));
            if member_receiver.is_some() {
                candidates.retain(|(_, _, kind)| *kind == CompletionItemKind::FIELD);
            } else {
                candidates.sort_by(|left, right| left.0.cmp(&right.0));
                candidates.dedup_by(|left, right| left.0 == right.0);
            }
        }
        let active_function = analysis
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.kind == SymbolKind::FUNCTION
                    && symbol.full_span.start <= offset
                    && offset <= symbol.full_span.end
            })
            .min_by_key(|symbol| symbol.full_span.end - symbol.full_span.start);
        candidates.retain(|(label, _, kind)| {
            if type_context {
                return *kind == CompletionItemKind::TYPE_PARAMETER
                    || *kind == CompletionItemKind::STRUCT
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
        let items = candidates
            .into_iter()
            .filter(|(label, _, _)| label.starts_with(&prefix))
            .map(|(label, detail, kind)| CompletionItem {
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
            .collect();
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
        let program = Self::project_program(&position.text_document.uri, &source);
        let Some(token) = token_at(&analysis, &source, position.position) else {
            return Ok(None);
        };
        let contents = word_detail(&analysis, program.as_ref(), &token.text, token.span.start);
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
        let Some(token) = token_at(&analysis, &source, position.position) else {
            return Ok(None);
        };
        if let Some(symbol) = analysis.definition(&token.text, token.span.start) {
            return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                uri,
                range: analyzer::range(&source, symbol.span),
            })));
        }
        if let Some(program) = Self::project_program(&uri, &source) {
            for function in program
                .functions
                .iter()
                .filter(|function| function.name == token.text)
            {
                if function.file.starts_with("std::") || function.file == "project" {
                    continue;
                }
                let function_path = PathBuf::from(&function.file);
                let dependency = analyzer::Analysis::new(&function_path, &function.source);
                if let Some(symbol) = dependency
                    .symbols
                    .iter()
                    .filter(|symbol| symbol.kind == SymbolKind::FUNCTION)
                    .min_by_key(|symbol| symbol.full_span.start.abs_diff(function.span.start))
                {
                    if let Ok(target_uri) = Url::from_file_path(&function_path) {
                        return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                            uri: target_uri,
                            range: analyzer::range(&function.source, symbol.span),
                        })));
                    }
                }
            }
        }
        for (other_uri, document) in self.open_sources(&uri, &source).await {
            if other_uri == uri {
                continue;
            }
            let other_path = other_uri.to_file_path().unwrap_or_default();
            let other = analyzer::Analysis::new(&other_path, &document.text);
            if let Some(symbol) = other.definition(&token.text, usize::MAX) {
                return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                    uri: other_uri,
                    range: analyzer::range(&document.text, symbol.span),
                })));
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
        let definition = analysis.definition(&token.text, token.span.start).cloned();
        let include_declaration = params.context.include_declaration;
        let mut locations = Vec::new();
        for (document_uri, document) in self.open_sources(&uri, &source).await {
            let document_path = document_uri.to_file_path().unwrap_or_default();
            let document_analysis = analyzer::Analysis::new(&document_path, &document.text);
            let selected = if document_uri == uri {
                definition.as_ref()
            } else {
                None
            };
            let spans = selected
                .map(|symbol| document_analysis.references_to(symbol))
                .unwrap_or_default();
            locations.extend(
                spans
                    .into_iter()
                    .filter(|span| {
                        include_declaration
                            || !(document_uri == uri
                                && definition
                                    .as_ref()
                                    .is_some_and(|symbol| *span == symbol.span))
                    })
                    .map(|span| Location {
                        uri: document_uri.clone(),
                        range: analyzer::range(&document.text, span),
                    }),
            );
        }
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
        let Some(declaration) = analysis.definition(&token.text, token.span.start).cloned() else {
            return Ok(None);
        };
        let mut changes = HashMap::new();
        for (document_uri, document) in self.open_sources(&uri, &source).await {
            if document_uri != uri {
                continue;
            }
            let document_path = document_uri.to_file_path().unwrap_or_default();
            let document_analysis = analyzer::Analysis::new(&document_path, &document.text);
            let Some(target) = document_analysis
                .symbols
                .iter()
                .find(|symbol| symbol.span == declaration.span)
            else {
                continue;
            };
            let edits = document_analysis
                .references_to(target)
                .into_iter()
                .map(|span| TextEdit {
                    range: analyzer::range(&document.text, span),
                    new_text: params.new_name.clone(),
                })
                .collect::<Vec<_>>();
            if !edits.is_empty() {
                changes.insert(document_uri, edits);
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
        let keywords = [
            "function", "fn", "struct", "enum", "let", "mut", "if", "else", "while", "for", "in",
            "return", "match", "grab", "from", "true", "false", "null", "break", "continue",
        ];
        let mut tokens = Vec::new();
        for token in &analysis.tokens {
            if !analyzer::is_identifier(&token.text) {
                continue;
            }
            let kind = if keywords.contains(&token.text.as_str()) {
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
            } else if analysis
                .symbols
                .iter()
                .any(|symbol| symbol.span == token.span && symbol.kind == SymbolKind::VARIABLE)
            {
                Some(3)
            } else {
                None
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
        let active_parameter = tokens[open + 1..]
            .iter()
            .take_while(|t| t.span.start < offset)
            .filter(|t| t.text == ",")
            .count() as u32;
        let program = Self::project_program(&uri, &source);
        let Some(function) = program
            .as_ref()
            .and_then(|p| p.functions.iter().find(|f| f.name == callee.text))
        else {
            return Ok(None);
        };
        let label = analyzer::function_detail(function);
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

    #[allow(deprecated)]
    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> Result<Option<Vec<SymbolInformation>>> {
        let query = params.query.to_lowercase();
        let documents = self.documents.read().await.clone();
        let mut files: HashSet<PathBuf> = documents
            .keys()
            .filter_map(|uri| uri.to_file_path().ok())
            .collect();
        let mut roots: HashSet<PathBuf> =
            self.workspace_roots.read().await.iter().cloned().collect();
        roots.extend(files.iter().map(|file| project_root(file)));
        for root in roots {
            files.extend(xenith_files(&root));
        }
        let mut results = Vec::new();
        for path in files {
            let Ok(uri) = Url::from_file_path(&path) else {
                continue;
            };
            let source = documents
                .get(&uri)
                .map(|document| document.text.clone())
                .or_else(|| fs::read_to_string(&path).ok());
            let Some(source) = source else {
                continue;
            };
            for symbol in analyzer::Analysis::new(&path, &source).symbols {
                if !matches!(
                    symbol.kind,
                    SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                ) || !symbol.name.to_lowercase().contains(&query)
                {
                    continue;
                }
                results.push(SymbolInformation {
                    name: symbol.name,
                    kind: symbol.kind,
                    tags: None,
                    deprecated: None,
                    container_name: None,
                    location: Location {
                        uri: uri.clone(),
                        range: analyzer::range(&source, symbol.span),
                    },
                });
            }
        }
        Ok(Some(results))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = params.text_document.uri;
        let Some(source) = self.source(&uri).await else {
            return Ok(None);
        };
        let tokens = analyzer::lex(&source);
        let mut actions = Vec::new();
        for diagnostic in params.context.diagnostics {
            let Some((misspelled, replacement)) =
                xenith::native::error::typo_suggestion(&source, &diagnostic.message)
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
    })
    .finish();
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}
