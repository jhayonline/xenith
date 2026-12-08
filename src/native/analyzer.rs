//! Source indexes for the Xenith language server.
//!
//! The editor layer is backed by Xenith's parser and source spans. It provides
//! syntax-aware indexes and recovery for incomplete buffers, with project-wide
//! identities resolved through the workspace module index.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId {
    pub path: PathBuf,
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub kind: String,
    pub target_path: Option<PathBuf>,
    pub target_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct IndexedModule {
    pub path: PathBuf,
    pub source: String,
    pub analysis: Analysis,
    pub program: Option<Program>,
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceIndex {
    pub modules: HashMap<PathBuf, IndexedModule>,
    roots: std::collections::HashSet<PathBuf>,
}

impl WorkspaceIndex {
    pub fn from_roots(roots: &[PathBuf], overlays: &HashMap<PathBuf, String>) -> Self {
        let mut index = Self::default();
        for root in roots {
            index.roots.insert(canonical_or_original(root));
            for path in xenith_files(root) {
                let key = canonical_or_original(&path);
                let source = overlays
                    .get(&key)
                    .cloned()
                    .or_else(|| fs::read_to_string(&path).ok());
                if let Some(source) = source {
                    index.upsert(path, source);
                }
            }
        }
        for (path, source) in overlays {
            index.upsert(path.clone(), source.clone());
        }
        index
    }

    pub fn upsert(&mut self, path: PathBuf, source: String) {
        let path = canonical_or_original(&path);
        let analysis = Analysis::new(&path, &source);
        let program = syntax::parse(&path, &source).ok();
        self.modules.insert(
            path.clone(),
            IndexedModule {
                path,
                source,
                analysis,
                program,
            },
        );
    }

    pub fn covers_roots(&self, roots: &[PathBuf]) -> bool {
        roots
            .iter()
            .all(|root| self.roots.contains(&canonical_or_original(root)))
    }

    pub fn remove(&mut self, path: &Path) {
        self.modules.remove(&canonical_or_original(path));
    }

    pub fn symbol_at(&self, path: &Path, offset: usize) -> Option<SymbolId> {
        let path = canonical_or_original(path);
        let module = self.modules.get(&path)?;
        let token = module.analysis.token_at(offset)?;
        let index = module
            .analysis
            .tokens
            .iter()
            .position(|candidate| candidate.span == token.span)?;
        self.resolve_token(module, index)
    }

    pub fn definition(&self, id: &SymbolId) -> Option<(&IndexedModule, &Symbol)> {
        if id.kind == "ImportAlias" {
            let target_path = id.target_path.as_ref()?;
            let target_name = id.target_name.as_ref()?;
            let module = self.modules.get(target_path)?;
            let symbol = module.analysis.symbols.iter().find(|symbol| {
                symbol.name == *target_name
                    && matches!(
                        symbol.kind,
                        SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                    )
            })?;
            return Some((module, symbol));
        }
        let module = self.modules.get(&id.path)?;
        let symbol = module.analysis.symbols.iter().find(|symbol| {
            symbol.span.start == id.start && symbol.span.end == id.end && symbol.name == id.name
        })?;
        Some((module, symbol))
    }

    pub fn references(&self, id: &SymbolId) -> Vec<(PathBuf, Span)> {
        let mut locations = Vec::new();
        for module in self.modules.values() {
            for (index, token) in module.analysis.tokens.iter().enumerate() {
                if self.resolve_token(module, index).as_ref() == Some(id) {
                    locations.push((module.path.clone(), token.span));
                }
            }
        }
        locations
    }

    pub fn member_type(&self, path: &Path, receiver: &str, offset: usize) -> Option<Type> {
        let module = self.modules.get(&canonical_or_original(path))?;
        infer_variable_type(module, receiver, offset, Some(self))
    }

    pub fn function_for_name(
        &self,
        path: &Path,
        name: &str,
        namespace: Option<&str>,
    ) -> Option<Function> {
        let module = self.modules.get(&canonical_or_original(path))?;
        let program = module.program.as_ref()?;
        if let Some(namespace) = namespace {
            let import = program
                .imports
                .iter()
                .find(|import| import.namespace.as_deref() == Some(namespace))?;
            let target = self
                .modules
                .get(&resolve_import_path(&module.path, &import.path)?)?;
            return target
                .program
                .as_ref()?
                .functions
                .iter()
                .find(|function| function.name == name && function.exported)
                .cloned();
        }
        if let Some(function) = program
            .functions
            .iter()
            .find(|function| function.name == name)
        {
            return Some(function.clone());
        }
        for import in &program.imports {
            let Some(binding) = import.names.iter().find(|binding| binding.local == name) else {
                continue;
            };
            if let Some(path) = resolve_import_path(&module.path, &import.path) {
                if let Some(function) = self
                    .modules
                    .get(&path)?
                    .program
                    .as_ref()?
                    .functions
                    .iter()
                    .find(|function| function.name == binding.original && function.exported)
                {
                    return Some(function.clone());
                }
            }
        }
        None
    }

    pub fn completion_symbols(
        &self,
        path: &Path,
        receiver: Option<&str>,
        offset: usize,
    ) -> Vec<(String, String, CompletionItemKind)> {
        let Some(module) = self.modules.get(&canonical_or_original(path)) else {
            return Vec::new();
        };
        if let Some(receiver) = receiver {
            if let Some(import) = module.program.as_ref().and_then(|program| {
                program
                    .imports
                    .iter()
                    .find(|import| import.namespace.as_deref() == Some(receiver))
            }) {
                if let Some(target_path) = resolve_import_path(&module.path, &import.path) {
                    if let Some(target) = self.modules.get(&target_path) {
                        return exported_items(target);
                    }
                }
                return standard_items(&import.path);
            }
            let Some(Type::Named(type_name)) =
                infer_variable_type(module, receiver, offset, Some(self))
            else {
                return Vec::new();
            };
            let Some((owner, actual_type)) = self.resolve_type_module(module, &type_name) else {
                return Vec::new();
            };
            let Some(structure) = owner.program.as_ref().and_then(|program| {
                program
                    .structs
                    .iter()
                    .find(|structure| structure.name == actual_type)
            }) else {
                return Vec::new();
            };
            return structure
                .fields
                .iter()
                .map(|field| {
                    (
                        field.name.clone(),
                        analyzer_type(&field.ty),
                        CompletionItemKind::FIELD,
                    )
                })
                .collect();
        }

        let mut items = module
            .analysis
            .symbols
            .iter()
            .filter(|symbol| {
                matches!(
                    symbol.kind,
                    SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                )
            })
            .map(|symbol| {
                (
                    symbol.name.clone(),
                    symbol.detail.clone(),
                    completion_kind(symbol.kind),
                )
            })
            .collect::<Vec<_>>();
        if let Some(program) = &module.program {
            for import in &program.imports {
                if import.namespace.is_some() {
                    continue;
                }
                if let Some(target_path) = resolve_import_path(&module.path, &import.path) {
                    if let Some(target) = self.modules.get(&target_path) {
                        for binding in &import.names {
                            if let Some((_, detail, kind)) = exported_items(target)
                                .into_iter()
                                .find(|(name, _, _)| *name == binding.original)
                            {
                                items.push((binding.local.clone(), detail, kind));
                            }
                        }
                        continue;
                    }
                }
                let std = standard_items(&import.path);
                for binding in &import.names {
                    if let Some((_, detail, kind)) =
                        std.iter().find(|(name, _, _)| *name == binding.original)
                    {
                        items.push((binding.local.clone(), detail.clone(), *kind));
                    }
                }
            }
        }
        items.sort_by(|left, right| left.0.cmp(&right.0));
        items.dedup_by(|left, right| left.0 == right.0);
        items
    }

    fn resolve_token(&self, module: &IndexedModule, index: usize) -> Option<SymbolId> {
        let token = module.analysis.tokens.get(index)?;
        if let Some(declaration) = module
            .analysis
            .symbols
            .iter()
            .find(|symbol| symbol.span == token.span)
        {
            return Some(symbol_id(module, declaration));
        }
        let prev = index
            .checked_sub(1)
            .and_then(|i| module.analysis.tokens.get(i));
        if prev.is_some_and(|token| token.text == ".") {
            let namespace = index
                .checked_sub(2)
                .and_then(|i| module.analysis.tokens.get(i))
                .map(|t| t.text.as_str());
            if let Some(import) = module
                .program
                .as_ref()?
                .imports
                .iter()
                .find(|import| import.namespace.as_deref() == namespace)
            {
                return self.imported_symbol(module, &import.path, &token.text);
            }
            if let Some(receiver) = namespace {
                if let Some(Type::Named(type_name)) =
                    infer_variable_type(module, receiver, token.span.start, Some(self))
                {
                    if let Some((owner, actual_type)) = self.resolve_type_module(module, &type_name)
                    {
                        return self.field_id(owner, &actual_type, &token.text);
                    }
                }
            }
            return None;
        }
        if prev.is_some_and(|token| token.text == ":")
            && index
                .checked_sub(2)
                .and_then(|i| module.analysis.tokens.get(i))
                .is_some_and(|token| token.text == ":")
        {
            if let Some(enum_name) = index
                .checked_sub(3)
                .and_then(|i| module.analysis.tokens.get(i))
                .map(|token| token.text.as_str())
            {
                if let Some(enum_id) =
                    self.resolve_named_symbol(module, enum_name, token.span.start)
                {
                    if let Some((owner, enum_symbol)) = self.definition(&enum_id) {
                        if let Some(variant) = owner.analysis.symbols.iter().find(|symbol| {
                            symbol.kind == SymbolKind::ENUM_MEMBER
                                && symbol.name == token.text
                                && enum_symbol.full_span.start <= symbol.span.start
                                && symbol.span.end <= enum_symbol.full_span.end
                        }) {
                            return Some(symbol_id(owner, variant));
                        }
                    }
                }
            }
        }
        if let Some(symbol) = module.analysis.definition(&token.text, token.span.start) {
            if symbol.name == token.text && symbol.span == token.span {
                return Some(symbol_id(module, symbol));
            }
            // Lexical bindings take precedence over imported and module symbols.
            if symbol.kind == SymbolKind::VARIABLE {
                return Some(symbol_id(module, symbol));
            }
        }
        if let Some((import_path, original, local, original_span, alias_span)) =
            import_binding(module, token)
        {
            let target = self.imported_symbol(module, &import_path, &original)?;
            if let Some(alias_span) = alias_span {
                if token.span == alias_span || (local == token.text && token.span != original_span)
                {
                    return Some(SymbolId {
                        path: module.path.clone(),
                        start: alias_span.start,
                        end: alias_span.end,
                        name: local,
                        kind: "ImportAlias".into(),
                        target_path: Some(target.path),
                        target_name: Some(original),
                    });
                }
            }
            if token.span == original_span || local == original {
                return Some(target);
            }
        }
        module
            .analysis
            .symbols
            .iter()
            .find(|symbol| symbol.name == token.text && symbol.span == token.span)
            .or_else(|| {
                module.analysis.symbols.iter().find(|symbol| {
                    symbol.name == token.text
                        && matches!(
                            symbol.kind,
                            SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                        )
                })
            })
            .map(|symbol| symbol_id(module, symbol))
    }

    fn imported_symbol(
        &self,
        from: &IndexedModule,
        import_path: &str,
        name: &str,
    ) -> Option<SymbolId> {
        let path = resolve_import_path(&from.path, import_path)?;
        let module = self.modules.get(&path)?;
        let symbol = module.analysis.symbols.iter().find(|symbol| {
            symbol.name == name
                && matches!(
                    symbol.kind,
                    SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                )
        })?;
        Some(symbol_id(module, symbol))
    }

    fn resolve_named_symbol(
        &self,
        module: &IndexedModule,
        name: &str,
        offset: usize,
    ) -> Option<SymbolId> {
        if let Some(symbol) = module.analysis.definition(name, offset) {
            if matches!(
                symbol.kind,
                SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
            ) {
                return Some(symbol_id(module, symbol));
            }
        }
        for import in &module.program.as_ref()?.imports {
            if let Some(imported) = import.names.iter().find(|item| item.local == name) {
                return self.imported_symbol(module, &import.path, &imported.original);
            }
        }
        None
    }

    fn resolve_type_module<'a>(
        &'a self,
        from: &'a IndexedModule,
        type_name: &str,
    ) -> Option<(&'a IndexedModule, String)> {
        if from
            .program
            .as_ref()?
            .structs
            .iter()
            .any(|structure| structure.name == type_name)
        {
            return Some((from, type_name.to_owned()));
        }
        let program = from.program.as_ref()?;
        for import in &program.imports {
            if let Some(name) = import.names.iter().find(|name| name.local == type_name) {
                let path = resolve_import_path(&from.path, &import.path)?;
                return Some((self.modules.get(&path)?, name.original.clone()));
            }
            if let Some(namespace) = &import.namespace {
                if type_name.starts_with(&format!("{namespace}__")) {
                    let path = resolve_import_path(&from.path, &import.path)?;
                    return Some((
                        self.modules.get(&path)?,
                        type_name[namespace.len() + 2..].to_owned(),
                    ));
                }
            }
        }
        None
    }

    fn field_id(
        &self,
        owner: &IndexedModule,
        type_name: &str,
        field_name: &str,
    ) -> Option<SymbolId> {
        let program = owner.program.as_ref()?;
        let structure = program
            .structs
            .iter()
            .find(|structure| structure.name == type_name)?;
        let structure_symbol =
            owner.analysis.symbols.iter().find(|symbol| {
                symbol.kind == SymbolKind::STRUCT && symbol.name == structure.name
            })?;
        let _ = structure
            .fields
            .iter()
            .find(|field| field.name == field_name)?;
        owner
            .analysis
            .symbols
            .iter()
            .find(|symbol| {
                symbol.kind == SymbolKind::FIELD
                    && symbol.name == field_name
                    && structure_symbol.full_span.start <= symbol.span.start
                    && symbol.span.end <= structure_symbol.full_span.end
            })
            .map(|symbol| symbol_id(owner, symbol))
    }
}

fn exported_items(module: &IndexedModule) -> Vec<(String, String, CompletionItemKind)> {
    let Some(program) = &module.program else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for function in program.functions.iter().filter(|item| item.exported) {
        items.push((
            function.name.clone(),
            function_detail(function),
            CompletionItemKind::FUNCTION,
        ));
    }
    for structure in program.structs.iter().filter(|item| item.exported) {
        items.push((
            structure.name.clone(),
            structure_detail(structure),
            CompletionItemKind::STRUCT,
        ));
    }
    for enumeration in program.enums.iter().filter(|item| item.exported) {
        items.push((
            enumeration.name.clone(),
            enum_detail(enumeration),
            CompletionItemKind::ENUM,
        ));
    }
    items
}

fn standard_items(path: &str) -> Vec<(String, String, CompletionItemKind)> {
    let names: &[(&str, CompletionItemKind)] = match path {
        "std::env" => &[
            ("get", CompletionItemKind::FUNCTION),
            ("set", CompletionItemKind::FUNCTION),
            ("unset", CompletionItemKind::FUNCTION),
            ("all", CompletionItemKind::FUNCTION),
            ("args", CompletionItemKind::FUNCTION),
            ("cwd", CompletionItemKind::FUNCTION),
            ("exit", CompletionItemKind::FUNCTION),
        ],
        "std::fs" => &[
            ("FsError", CompletionItemKind::STRUCT),
            ("read", CompletionItemKind::FUNCTION),
            ("write", CompletionItemKind::FUNCTION),
            ("append", CompletionItemKind::FUNCTION),
            ("read_bytes", CompletionItemKind::FUNCTION),
            ("write_bytes", CompletionItemKind::FUNCTION),
            ("remove", CompletionItemKind::FUNCTION),
            ("exists", CompletionItemKind::FUNCTION),
            ("list", CompletionItemKind::FUNCTION),
        ],
        "std::json" => &[
            ("Value", CompletionItemKind::STRUCT),
            ("JsonError", CompletionItemKind::STRUCT),
            ("parse", CompletionItemKind::FUNCTION),
            ("get", CompletionItemKind::FUNCTION),
            ("at", CompletionItemKind::FUNCTION),
            ("set", CompletionItemKind::FUNCTION),
            ("append", CompletionItemKind::FUNCTION),
            ("kind", CompletionItemKind::FUNCTION),
            ("as_string", CompletionItemKind::FUNCTION),
            ("as_i64", CompletionItemKind::FUNCTION),
            ("stringify", CompletionItemKind::FUNCTION),
            ("format", CompletionItemKind::FUNCTION),
        ],
        "std::db" => &[
            ("open", CompletionItemKind::FUNCTION),
            ("execute", CompletionItemKind::FUNCTION),
            ("prepare", CompletionItemKind::FUNCTION),
            ("bind_i64", CompletionItemKind::FUNCTION),
            ("bind_string", CompletionItemKind::FUNCTION),
            ("step", CompletionItemKind::FUNCTION),
            ("close", CompletionItemKind::FUNCTION),
        ],
        "std::io" => &[
            ("IoError", CompletionItemKind::STRUCT),
            ("read_stdin", CompletionItemKind::FUNCTION),
            ("write_stdout", CompletionItemKind::FUNCTION),
            ("write_stderr", CompletionItemKind::FUNCTION),
        ],
        "std::process" => &[
            ("ProcessError", CompletionItemKind::STRUCT),
            ("ProcessOutput", CompletionItemKind::STRUCT),
            ("run", CompletionItemKind::FUNCTION),
        ],
        "std::time" => &[
            ("unix_seconds", CompletionItemKind::FUNCTION),
            ("unix_millis", CompletionItemKind::FUNCTION),
            ("monotonic_millis", CompletionItemKind::FUNCTION),
            ("sleep_millis", CompletionItemKind::FUNCTION),
        ],
        "std::random" => &[
            ("integer", CompletionItemKind::FUNCTION),
            ("byte_array", CompletionItemKind::FUNCTION),
        ],
        "std::net" => &[
            ("bind", CompletionItemKind::FUNCTION),
            ("accept", CompletionItemKind::FUNCTION),
            ("read", CompletionItemKind::FUNCTION),
            ("write", CompletionItemKind::FUNCTION),
            ("connect", CompletionItemKind::FUNCTION),
            ("close", CompletionItemKind::FUNCTION),
        ],
        "std::outcome" => &[("Outcome", CompletionItemKind::ENUM)],
        _ => &[],
    };
    names
        .iter()
        .map(|(name, kind)| ((*name).to_owned(), format!("{} from {path}", name), *kind))
        .collect()
}

fn analyzer_type(ty: &Type) -> String {
    display_type(ty)
}

fn symbol_id(module: &IndexedModule, symbol: &Symbol) -> SymbolId {
    SymbolId {
        path: module.path.clone(),
        start: symbol.span.start,
        end: symbol.span.end,
        name: symbol.name.clone(),
        kind: format!("{:?}", symbol.kind),
        target_path: None,
        target_name: None,
    }
}

fn import_binding(
    module: &IndexedModule,
    token: &NameToken,
) -> Option<(String, String, String, Span, Option<Span>)> {
    let program = module.program.as_ref()?;
    for import in &program.imports {
        if import.namespace.is_some() {
            continue;
        }
        for binding in &import.names {
            let Some((original_span, alias_span)) =
                import_name_spans(module, &import.path, binding)
            else {
                continue;
            };
            if token.span == original_span {
                return Some((
                    import.path.clone(),
                    binding.original.clone(),
                    binding.local.clone(),
                    original_span,
                    alias_span,
                ));
            }
            if let Some(alias_span) = alias_span {
                if token.span == alias_span
                    || (token.text == binding.local && token.span != original_span)
                {
                    return Some((
                        import.path.clone(),
                        binding.original.clone(),
                        binding.local.clone(),
                        original_span,
                        Some(alias_span),
                    ));
                }
            } else if token.text == binding.local {
                return Some((
                    import.path.clone(),
                    binding.original.clone(),
                    binding.local.clone(),
                    original_span,
                    None,
                ));
            }
        }
    }
    None
}

fn import_name_spans(
    module: &IndexedModule,
    import_path: &str,
    binding: &syntax::ImportName,
) -> Option<(Span, Option<Span>)> {
    let marker = format!("from \"{import_path}\"");
    let (marker_start, _) = module.source.match_indices(&marker).next()?;
    let grab_start = module.source[..marker_start].rfind("grab")?;
    let names: Vec<_> = module
        .analysis
        .tokens
        .iter()
        .filter(|token| token.span.start >= grab_start && token.span.start < marker_start)
        .collect();
    for (index, token) in names.iter().enumerate() {
        if token.text != binding.original {
            continue;
        }
        if names.get(index + 1).is_some_and(|token| token.text == "as") {
            let alias = names.get(index + 2)?;
            if alias.text == binding.local {
                return Some((token.span, Some(alias.span)));
            }
        } else if binding.original == binding.local {
            return Some((token.span, None));
        }
    }
    None
}

fn canonical_or_original(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_import_path(from: &Path, import_path: &str) -> Option<PathBuf> {
    if import_path.starts_with("std::") {
        return None;
    }
    let path = from.parent()?.join(import_path).with_extension("xen");
    Some(canonical_or_original(&path))
}

fn infer_variable_type(
    module: &IndexedModule,
    name: &str,
    offset: usize,
    workspace: Option<&WorkspaceIndex>,
) -> Option<Type> {
    let program = module.program.as_ref()?;
    let function = program.functions.iter().find(|function| {
        let span = function_span(
            &module.analysis.tokens,
            function.span.start,
            module.source.len(),
        );
        span.start <= offset && offset <= span.end
    })?;
    if let Some(parameter) = function
        .params
        .iter()
        .find(|parameter| parameter.name == name)
    {
        return Some(parameter.ty.clone());
    }
    let declaration = module.analysis.definition(name, offset)?;
    if declaration.kind != SymbolKind::VARIABLE {
        return None;
    }
    let index = module
        .analysis
        .tokens
        .iter()
        .position(|token| token.span == declaration.span)?;
    let tokens = &module.analysis.tokens;
    let after = &tokens[index + 1..];
    if after.first().is_some_and(|token| token.text == ":") {
        return after
            .get(1)
            .map(|token| primitive_or_named_type(&token.text));
    }
    let equals = after.iter().position(|token| token.text == "=")?;
    let expression_offset = after
        .get(equals + 1)
        .map_or(tokens[index].span.end, |token| token.span.start);
    let expression = module
        .source
        .get(tokens[index].span.end..)
        .unwrap_or_default()
        .trim_start();
    if expression.starts_with('"') {
        return Some(Type::String);
    }
    if expression.starts_with("true") || expression.starts_with("false") {
        return Some(Type::Bool);
    }
    if expression.starts_with('[') {
        let element = after
            .get(equals + 1)
            .map(|token| infer_expression_type(module, token, function, workspace))
            .unwrap_or(None)?;
        return Some(Type::List(Box::new(element)));
    }
    let next = after.get(equals + 1)?;
    if next
        .text
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        if expression.starts_with("0i32") || expression.starts_with("1i32") {
            return Some(Type::I32);
        }
        return Some(Type::I64);
    }
    let ty = infer_expression_type(module, next, function, workspace)?;
    let _ = expression_offset;
    Some(ty)
}

fn infer_expression_type(
    module: &IndexedModule,
    token: &NameToken,
    function: &Function,
    workspace: Option<&WorkspaceIndex>,
) -> Option<Type> {
    let tokens = &module.analysis.tokens;
    let index = tokens
        .iter()
        .position(|candidate| candidate.span == token.span)?;
    if tokens.get(index + 1).is_some_and(|next| next.text == "{") {
        return Some(Type::Named(token.text.clone()));
    }
    if tokens.get(index + 1).is_some_and(|next| next.text == "(") {
        return workspace
            .and_then(|workspace| workspace.function_for_name(&module.path, &token.text, None))
            .map(|function| function.result)
            .or_else(|| {
                module
                    .program
                    .as_ref()?
                    .functions
                    .iter()
                    .find(|candidate| candidate.name == token.text)
                    .map(|candidate| candidate.result.clone())
            });
    }
    if let Some(parameter) = function
        .params
        .iter()
        .find(|parameter| parameter.name == token.text)
    {
        return Some(parameter.ty.clone());
    }
    infer_variable_type(module, &token.text, token.span.start, workspace)
}

fn primitive_or_named_type(name: &str) -> Type {
    match name {
        "i32" => Type::I32,
        "i64" => Type::I64,
        "float" => Type::Float,
        "bool" => Type::Bool,
        "string" => Type::String,
        "bytes" => Type::Bytes,
        _ => Type::Named(name.to_owned()),
    }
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

pub fn function_source(source: &str, start: usize) -> Option<&str> {
    let tokens = lex(source);
    let function = tokens.iter().position(|token| {
        token.span.start == start && matches!(token.text.as_str(), "function" | "fn")
    })?;
    let open = tokens
        .iter()
        .enumerate()
        .skip(function + 1)
        .find(|(_, token)| token.text == "{")
        .map(|(index, _)| index)?;
    let close = matching_brace(&tokens, open)?;
    source.get(start..tokens[close].span.end)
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

    #[test]
    fn workspace_symbol_identity_tracks_imports_not_same_spelling() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main.xen");
        let helper = root.path().join("helper.xen");
        let unrelated = root.path().join("unrelated.xen");
        let main_source = "grab { transform as convert } from \"helper\"\nfunction main() -> i32 { return convert(1i64) }";
        let helper_source = "export function transform(value: i64) -> i64 { return value }";
        let unrelated_source = "export function convert(value: i64) -> i64 { return value }";
        std::fs::write(&main, main_source).unwrap();
        std::fs::write(&helper, helper_source).unwrap();
        std::fs::write(&unrelated, unrelated_source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let use_start = main_source.rfind("convert").unwrap();
        let module = index.modules.get(&main.canonicalize().unwrap()).unwrap();
        let token = module.analysis.token_at(use_start).unwrap();
        assert!(
            import_name_spans(
                module,
                "helper",
                &module.program.as_ref().unwrap().imports[0].names[0]
            )
            .is_some()
        );
        assert!(import_binding(module, token).is_some());
        let alias_id = index.symbol_at(&main, use_start).unwrap();
        assert_eq!(alias_id.kind, "ImportAlias");
        assert_eq!(alias_id.target_path, Some(helper.canonicalize().unwrap()));
        assert_eq!(index.references(&alias_id).len(), 2);

        let original_import_name = main_source.find("transform").unwrap();
        let imported_id = index.symbol_at(&main, original_import_name).unwrap();
        assert_eq!(imported_id.path, helper.canonicalize().unwrap());
        let imported_locations = index.references(&imported_id);
        assert_eq!(imported_locations.len(), 2);
        assert!(
            imported_locations
                .iter()
                .all(|(path, _)| path != &unrelated.canonicalize().unwrap())
        );
        let (definition_module, _) = index.definition(&alias_id).unwrap();
        assert_eq!(definition_module.path, helper.canonicalize().unwrap());
    }

    #[test]
    fn workspace_type_inference_handles_annotated_values_literals_and_calls() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.xen");
        let source = "struct User { name: string }\nfunction make_user() -> User { return User { name: \"Ada\" } }\nfunction main() -> i32 { let first = User { name: \"Ada\" } let second = make_user() echo(first.name) echo(second.name) return 0 }";
        std::fs::write(&path, source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let first_use = source.find("first.name").unwrap();
        let second_use = source.find("second.name").unwrap();
        assert_eq!(
            index.member_type(&path, "first", first_use),
            Some(Type::Named("User".into()))
        );
        assert_eq!(
            index.member_type(&path, "second", second_use),
            Some(Type::Named("User".into()))
        );
    }

    #[test]
    fn workspace_type_inference_follows_imported_function_results() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main.xen");
        let helper = root.path().join("helper.xen");
        let main_source = "grab { User, make_user } from \"helper\"\nfunction main() -> i32 { let user = make_user() echo(user.name) return 0i32 }";
        let helper_source = "export struct User { name: string }\nexport function make_user() -> User { return User { name: \"Ada\" } }";
        std::fs::write(&main, main_source).unwrap();
        std::fs::write(&helper, helper_source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let use_offset = main_source.find("user.name").unwrap();
        assert_eq!(
            index.member_type(&main, "user", use_offset),
            Some(Type::Named("User".into()))
        );
        assert!(
            index
                .completion_symbols(&main, Some("user"), use_offset)
                .iter()
                .any(|(name, _, kind)| name == "name" && *kind == CompletionItemKind::FIELD)
        );
    }
}
