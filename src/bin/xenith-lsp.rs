use std::path::PathBuf;
use tower_lsp::{Client, LanguageServer, LspService, Server, jsonrpc::Result, lsp_types::*};
use xenith::native::{check, syntax};

struct Backend {
    client: Client,
}

fn position(source: &str, offset: usize) -> Position {
    let offset = offset.min(source.len());
    let prefix = &source[..source.floor_char_boundary(offset)];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let character = prefix[line_start..].encode_utf16().count();
    Position::new(line as u32, character as u32)
}

fn diagnostics(uri: &Url, source: &str) -> Vec<Diagnostic> {
    let path = uri
        .to_file_path()
        .unwrap_or_else(|_| PathBuf::from("<buffer>"));
    let program = match syntax::parse(&path, source) {
        Ok(program) => program,
        Err(errors) => {
            return errors
                .into_iter()
                .map(|error| to_lsp(source, error))
                .collect();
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
    let range = error.span.map_or_else(
        || Range::default(),
        |span| {
            Range::new(
                position(source, span.start),
                position(source, span.end.max(span.start + 1)),
            )
        },
    );
    Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some("xenith".into()),
        message: error.message,
        ..Default::default()
    }
}

impl Backend {
    async fn refresh(&self, uri: Url, text: String, version: i32) {
        let items = diagnostics(&uri, &text);
        self.client
            .publish_diagnostics(uri, items, Some(version))
            .await;
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, _: InitializeParams) -> Result<InitializeResult> {
        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "xenith-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "xenith-lsp ready")
            .await;
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let document = params.text_document;
        self.refresh(document.uri, document.text, document.version)
            .await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        if let Some(change) = params.content_changes.into_iter().next() {
            self.refresh(
                params.text_document.uri,
                change.text,
                params.text_document.version,
            )
            .await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri;
        self.client.publish_diagnostics(uri, Vec::new(), None).await;
    }
}

#[tokio::main]
async fn main() {
    let (service, socket) = LspService::build(|client| Backend { client }).finish();
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}
