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

use super::generics;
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
    /// The module's imports. They come from the program when the source
    /// parses, and otherwise from its `grab` statements alone, so a module
    /// being edited still sees what it imports.
    pub imports: Vec<syntax::Import>,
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
                    index.upsert_module(path, source);
                }
            }
        }
        for (path, source) in overlays {
            index.upsert_module(path.clone(), source.clone());
        }
        index.load_dependencies();
        index.load_imported_modules();
        index
    }

    /// Index every file of the packages that the indexed files depend on, so that a
    /// name can be offered for import before any file imports its module.
    fn load_dependencies(&mut self) {
        let directories: std::collections::HashSet<PathBuf> =
            self.modules.keys().filter_map(|path| path.parent().map(Path::to_path_buf)).collect();
        let mut packages = std::collections::HashSet::new();
        for directory in directories {
            let file = directory.join("_.xen");
            packages.extend(super::project::dependencies_of(&self.projects(), &file).into_values());
        }
        for package in packages {
            for path in xenith_files(&package.join("src")) {
                if self.modules.contains_key(&canonical_or_original(&path)) {
                    continue;
                }
                if let Ok(source) = fs::read_to_string(&path) {
                    self.upsert_module(path, source);
                }
            }
        }
    }

    fn projects(&self) -> Vec<&Path> {
        self.roots.iter().map(PathBuf::as_path).collect()
    }

    /// The same resolution the compiler uses, so editor features follow
    /// `[dependencies]` in `xenith.toml` exactly as a build does.
    fn resolve_import_path(&self, from: &Path, import_path: &str) -> Option<PathBuf> {
        if import_path.starts_with("std::") {
            return None;
        }
        let path = super::project::resolve_import(&self.projects(), from, import_path).ok()?;
        Some(canonical_or_original(&path))
    }

    pub fn upsert(&mut self, path: PathBuf, source: String) {
        self.upsert_module(path, source);
        self.load_imported_modules();
    }

    /// Index every module the indexed ones import that is not indexed yet. A
    /// dependency usually lives outside the workspace folder, so walking the
    /// roots alone would miss it, and with it hover, completion and
    /// go-to-definition for everything it exports.
    fn load_imported_modules(&mut self) {
        let mut pending: Vec<PathBuf> = self.modules.keys().cloned().collect();
        while let Some(path) = pending.pop() {
            let Some(imports) = self.modules.get(&path).map(|module| module.imports.clone()) else {
                continue;
            };
            for import in &imports {
                let Some(target) = self.resolve_import_path(&path, &import.path) else {
                    continue;
                };
                if self.modules.contains_key(&target) {
                    continue;
                }
                if let Ok(source) = fs::read_to_string(&target) {
                    self.upsert_module(target.clone(), source);
                    pending.push(target);
                }
            }
        }
    }

    fn upsert_module(&mut self, path: PathBuf, source: String) {
        let path = canonical_or_original(&path);
        let analysis = Analysis::new(&path, &source);
        let (program, _) = syntax::parse_recovering(&path, &source);
        let imports = program.as_ref().map_or_else(
            || salvage_imports(&path, &analysis.tokens, &source),
            |program| program.imports.clone(),
        );
        self.modules.insert(
            path.clone(),
            IndexedModule {
                path,
                source,
                analysis,
                program,
                imports,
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
                        SymbolKind::FUNCTION
                            | SymbolKind::STRUCT
                            | SymbolKind::ENUM
                            | SymbolKind::CONSTANT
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

    /// Search project declarations using a case-insensitive substring or
    /// subsequence match, preferring exact and prefix matches.
    #[allow(deprecated)]
    pub fn workspace_symbols(&self, query: &str) -> Vec<SymbolInformation> {
        let query = query.trim().to_lowercase();
        let mut matches = Vec::new();
        for module in self.modules.values() {
            for symbol in &module.analysis.symbols {
                if !matches!(
                    symbol.kind,
                    SymbolKind::FUNCTION
                        | SymbolKind::STRUCT
                        | SymbolKind::ENUM
                        | SymbolKind::ENUM_MEMBER
                ) {
                    continue;
                }
                let name = symbol.name.to_lowercase();
                let Some(rank) = symbol_match_rank(&name, &query) else {
                    continue;
                };
                let container_name = if symbol.kind == SymbolKind::ENUM_MEMBER {
                    module
                        .analysis
                        .symbols
                        .iter()
                        .filter(|parent| {
                            parent.kind == SymbolKind::ENUM
                                && parent.full_span.start <= symbol.span.start
                                && symbol.span.end <= parent.full_span.end
                        })
                        .min_by_key(|parent| parent.full_span.end - parent.full_span.start)
                        .map(|parent| parent.name.clone())
                } else {
                    None
                };
                let Ok(uri) = Url::from_file_path(&module.path) else {
                    continue;
                };
                matches.push((
                    rank,
                    symbol.name.to_lowercase(),
                    SymbolInformation {
                        name: symbol.name.clone(),
                        kind: symbol.kind,
                        tags: None,
                        deprecated: None,
                        location: Location {
                            uri,
                            range: range(&module.source, symbol.span),
                        },
                        container_name,
                    },
                ));
            }
        }
        matches.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| {
                    left.2
                        .location
                        .uri
                        .as_str()
                        .cmp(right.2.location.uri.as_str())
                })
        });
        matches
            .into_iter()
            .take(200)
            .map(|(_, _, symbol)| symbol)
            .collect()
    }

    /// Return a reason when renaming this identity would introduce a name
    /// collision in its declaration or an importing module.
    pub fn rename_conflict(&self, id: &SymbolId, new_name: &str) -> Option<String> {
        let module = self.modules.get(&id.path)?;
        if id.kind == "ImportAlias" {
            let program = module.program.as_ref()?;
            let declaration_collision = module.analysis.symbols.iter().any(|other| {
                other.name == new_name
                    && matches!(
                        other.kind,
                        SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                    )
            });
            let import_collision = program.imports.iter().any(|import| {
                import.names.iter().any(|binding| {
                    binding.local == new_name
                        && import_name_spans(module, &import.path, binding)
                            .and_then(|(_, alias_span)| alias_span)
                            .is_none_or(|span| span.start != id.start || span.end != id.end)
                })
            });
            return (declaration_collision || import_collision)
                .then(|| format!("`{new_name}` is already imported or declared in this module"));
        }
        if id.kind == format!("{:?}", SymbolKind::VARIABLE) {
            let declaration = module
                .analysis
                .symbols
                .iter()
                .find(|symbol| symbol.span.start == id.start && symbol.span.end == id.end)?;
            let function = module
                .analysis
                .symbols
                .iter()
                .filter(|symbol| {
                    symbol.kind == SymbolKind::FUNCTION
                        && symbol.full_span.start <= declaration.span.start
                        && declaration.span.end <= symbol.full_span.end
                })
                .min_by_key(|symbol| symbol.full_span.end - symbol.full_span.start)?;
            let body_scope = function_body_scope(&module.analysis, function)?;
            let declaration_scope = if declaration.span.start < body_scope.start {
                body_scope
            } else {
                module.analysis.local_scope(declaration, function)?
            };
            let parameter_conflict = module.analysis.symbols.iter().any(|other| {
                other.kind == SymbolKind::VARIABLE
                    && other.name == new_name
                    && other.span != declaration.span
                    && function.full_span.start <= other.span.start
                    && other.span.end <= function.full_span.end
                    && (if other.span.start < body_scope.start {
                        body_scope
                    } else {
                        module
                            .analysis
                            .local_scope(other, function)
                            .unwrap_or(function.full_span)
                    }) == declaration_scope
            });
            return parameter_conflict
                .then(|| format!("`{new_name}` is already declared in this function scope"));
        }

        if id.kind == format!("{:?}", SymbolKind::FIELD) {
            let declaration = module
                .analysis
                .symbols
                .iter()
                .find(|symbol| symbol.span.start == id.start && symbol.span.end == id.end)?;
            let owner = module.analysis.symbols.iter().find(|owner| {
                owner.kind == SymbolKind::STRUCT
                    && owner.full_span.start <= declaration.span.start
                    && declaration.span.end <= owner.full_span.end
            })?;
            return module
                .analysis
                .symbols
                .iter()
                .any(|other| {
                    other.kind == SymbolKind::FIELD
                        && other.name == new_name
                        && other.span != declaration.span
                        && owner.full_span.start <= other.span.start
                        && other.span.end <= owner.full_span.end
                })
                .then(|| format!("struct `{}` already has a `{new_name}` field", owner.name));
        }

        let declaration = module
            .analysis
            .symbols
            .iter()
            .find(|symbol| symbol.span.start == id.start && symbol.span.end == id.end)?;
        let collision = module.analysis.symbols.iter().any(|other| {
            other.span != declaration.span
                && other.name == new_name
                && matches!(
                    other.kind,
                    SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                )
        });
        if collision {
            return Some(format!("`{new_name}` is already declared in this module"));
        }

        for importer in self.modules.values() {
            let Some(program) = &importer.program else {
                continue;
            };
            for import in &program.imports {
                let Some(target_path) = self.resolve_import_path(&importer.path, &import.path) else {
                    continue;
                };
                if target_path != id.path {
                    continue;
                }
                for binding in &import.names {
                    if binding.original != id.name {
                        continue;
                    }
                    let resulting_local = if binding.local == binding.original {
                        new_name
                    } else {
                        &binding.local
                    };
                    let collision =
                        importer.analysis.symbols.iter().any(|other| {
                            other.name == resulting_local
                                && matches!(
                                    other.kind,
                                    SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM
                                )
                        }) || import_names_conflict(program, import, binding, resulting_local);
                    if collision {
                        return Some(format!(
                            "renaming `{}` to `{new_name}` conflicts with `{resulting_local}` in `{}`",
                            id.name,
                            importer.path.display()
                        ));
                    }
                }
            }
        }
        None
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
            let (target, name) = self.offered(module, &import.path, name, 0)?;
            return function_in(target, &name).cloned();
        }
        self.function_named(module, name).map(|(_, function)| function.clone())
    }

    /// What `import` offers, as a list for completion.
    fn offered_items(
        &self,
        from: &IndexedModule,
        import_path: &str,
    ) -> Vec<(String, String, CompletionItemKind)> {
        let target = self.resolve_import_path(&from.path, import_path)
            .and_then(|path| self.modules.get(&path));
        let Some(target) = target else {
            return standard_items(import_path);
        };
        let mut items = target.program.as_ref().map(exported_items).unwrap_or_default();
        for import in &target.imports {
            for binding in &import.names {
                let declared = match self.offered(target, &import.path, &binding.original, 0) {
                    Some((owner, name)) => {
                        owner.program.as_ref().map(exported_items).unwrap_or_default()
                            .into_iter()
                            .find(|(item, _, _)| *item == name)
                    }
                    None => standard_items(&import.path)
                        .into_iter()
                        .find(|(item, _, _)| *item == binding.original),
                };
                if let Some((_, detail, kind)) = declared
                    && !items.iter().any(|(item, _, _)| *item == binding.local)
                {
                    items.push((binding.local.clone(), detail, kind));
                }
            }
        }
        items
    }

    /// The function that `value.name(...)` calls in `module`, for a value of type
    /// `receiver`: one that the file can use, or one that a module declaring the type
    /// exports. The compiler chooses the same way.
    fn method<'a>(
        &'a self,
        module: &'a IndexedModule,
        receiver: &Type,
        name: &str,
    ) -> Option<(&'a IndexedModule, &'a Function)> {
        let visible = self.function_named(module, name);
        if let Some((owner, function)) = visible
            && self.takes(owner, function, module, receiver)
        {
            return visible;
        }
        // `function Point::length(point: Point)` is called as `point.length()` too.
        if let Type::Named(ty) = receiver
            && let Some((owner, function, false)) = self.function_of_type(module, ty, name)
            && self.takes(owner, function, module, receiver)
        {
            return Some((owner, function));
        }
        self.type_owners(module, receiver)
            .into_iter()
            .find_map(|owner| {
                let function = function_in(owner, name)?;
                self.takes(owner, function, module, receiver).then_some((owner, function))
            })
    }

    /// The functions that can be called on a value of type `receiver`.
    fn methods(
        &self,
        module: &IndexedModule,
        receiver: &Type,
    ) -> Vec<(String, String, CompletionItemKind)> {
        let mut names: Vec<String> = Vec::new();
        if let Some(program) = &module.program {
            names.extend(program.functions.iter().map(|function| function.name.clone()));
        }
        names.extend(
            module.imports.iter().flat_map(|import| &import.names).map(|name| name.local.clone()),
        );
        for owner in self.type_owners(module, receiver) {
            let functions = owner.program.iter().flat_map(|program| &program.functions);
            names.extend(functions.filter(|item| item.exported || owner.path == module.path).map(|item| {
                item.name.rsplit("::").next().unwrap_or(&item.name).to_owned()
            }));
        }
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter_map(|name| {
                let (owner, function) = self.method(module, receiver, &name)?;
                self.takes(owner, function, module, receiver)
                    .then(|| (name, function_detail(function), CompletionItemKind::METHOD))
            })
            .collect()
    }

    fn takes(
        &self,
        owner: &IndexedModule,
        function: &Function,
        module: &IndexedModule,
        receiver: &Type,
    ) -> bool {
        function
            .params
            .first()
            .is_some_and(|parameter| self.same_type(owner, &parameter.ty, module, receiver))
    }

    /// Whether `pattern`, as written in `owner`, is or can be `actual`, as written in `module`.
    fn same_type(
        &self,
        owner: &IndexedModule,
        pattern: &Type,
        module: &IndexedModule,
        actual: &Type,
    ) -> bool {
        let same = |pattern: &Type, actual: &Type| self.same_type(owner, pattern, module, actual);
        match (pattern, actual) {
            (Type::Generic(_), _) => true,
            (Type::Named(pattern), Type::Named(actual)) => {
                let (pattern, patterns) = generics::parts(pattern).unwrap_or((pattern, Vec::new()));
                let (actual, actuals) = generics::parts(actual).unwrap_or((actual, Vec::new()));
                if patterns.len() != actuals.len()
                    || !patterns.iter().zip(&actuals).all(|(pattern, actual)| same(pattern, actual))
                {
                    return false;
                }
                match (self.declared_type(owner, pattern), self.declared_type(module, actual)) {
                    (Some((left, pattern)), Some((right, actual))) => {
                        left.path == right.path && pattern == actual
                    }
                    (None, None) => pattern == actual,
                    _ => false,
                }
            }
            (Type::List(pattern), Type::List(actual)) | (Type::Task(pattern), Type::Task(actual)) => {
                same(pattern, actual)
            }
            (Type::Map(key, value), Type::Map(actual_key, actual_value)) => {
                same(key, actual_key) && same(value, actual_value)
            }
            (Type::Tuple(patterns), Type::Tuple(actuals)) => {
                patterns.len() == actuals.len()
                    && patterns.iter().zip(actuals).all(|(pattern, actual)| same(pattern, actual))
            }
            _ => pattern == actual,
        }
    }

    /// The modules that declare a type, or the types it holds.
    fn type_owners<'a>(&'a self, module: &'a IndexedModule, ty: &Type) -> Vec<&'a IndexedModule> {
        match ty {
            Type::Named(name) => {
                let mut owners = Vec::new();
                if let Some((owner, name)) = self.declared_type(module, name) {
                    owners.push(owner);
                    // The functions next to the aliases that its fields use are its own too.
                    let structure = owner.program.iter().flat_map(|program| &program.structs).find(|item| item.name == name);
                    let fields = structure.iter().flat_map(|structure| &structure.fields);
                    owners.extend(fields.filter_map(|field| Some(self.alias(owner, &field.ty)?.0)));
                }
                let arguments = generics::parts(name).map(|(_, arguments)| arguments).unwrap_or_default();
                owners.extend(arguments.iter().flat_map(|argument| self.type_owners(module, argument)));
                owners
            }
            Type::List(element) | Type::Task(element) => self.type_owners(module, element),
            Type::Map(_, value) => self.type_owners(module, value),
            Type::Tuple(elements) => {
                elements.iter().flat_map(|element| self.type_owners(module, element)).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The alias that `ty` is written with, and the module that declares it.
    fn alias<'a>(
        &'a self,
        module: &'a IndexedModule,
        ty: &Type,
    ) -> Option<(&'a IndexedModule, &'a syntax::Alias)> {
        let Type::Named(name) = ty else { return None };
        let name = generics::base(name);
        let declared = |module: &'a IndexedModule, name: &str| {
            let aliases = module.program.iter().flat_map(|program| &program.aliases);
            Some((module, aliases.into_iter().find(|alias| alias.name == name)?))
        };
        declared(module, name).or_else(|| {
            module.imports.iter().find_map(|import| {
                let binding = import.names.iter().find(|binding| binding.local == name);
                let original = match binding {
                    Some(binding) => binding.original.as_str(),
                    None => name.strip_prefix(import.namespace.as_ref()?)?.strip_prefix("__")?,
                };
                let (owner, name) = self.offered(module, &import.path, original, 0)?;
                declared(owner, &name)
            })
        })
    }

    /// The type that `ty` stands for, with everything as `module` sees it.
    fn without_alias(&self, module: &IndexedModule, ty: &Type, depth: usize) -> Type {
        let Some((owner, alias)) = self.alias(module, ty).filter(|_| depth < 16) else {
            return ty.clone();
        };
        let arguments = match ty {
            Type::Named(name) => generics::parts(name).map(|(_, arguments)| arguments),
            _ => None,
        };
        let arguments = alias.type_params.iter().cloned().zip(arguments.unwrap_or_default()).collect();
        let target = generics::substitute(&self.seen_from(module, owner, &alias.target), &arguments);
        let Some(wanted) = &alias.field else {
            return self.without_alias(module, &target, depth + 1);
        };
        let field = || {
            let Type::Named(name) = &target else { return None };
            let (declares, name) = self.declared_type(module, name)?;
            let (_, wanted) = self.alias(owner, wanted)?;
            let structure = declares.program.as_ref()?.structs.iter().find(|item| item.name == name)?;
            let field = structure.fields.iter().find(|field| {
                self.alias(declares, &field.ty).is_some_and(|(_, alias)| std::ptr::eq(alias, wanted))
            })?;
            Some(self.seen_from(module, declares, &self.without_alias(declares, &field.ty, depth + 1)))
        };
        field().unwrap_or(target)
    }

    /// What the field of a value of type `ty` holds.
    fn field_of(&self, module: &IndexedModule, ty: &Type, field: &str) -> Option<Type> {
        let Type::Named(name) = ty else { return None };
        let (owner, actual) = self.declared_type(module, name)?;
        let structure = owner.program.as_ref()?.structs.iter().find(|item| item.name == actual)?;
        let field = structure.fields.iter().find(|item| item.name == field)?;
        let arguments = generics::parts(name).map(|(_, arguments)| arguments).unwrap_or_default();
        let arguments = structure.type_params.iter().cloned().zip(arguments).collect();
        let field = self.seen_from(module, owner, &self.without_alias(owner, &field.ty, 0));
        Some(generics::substitute(&field, &arguments))
    }

    /// What a call returns, as `module` sees it. `given` are the types of the first arguments.
    fn result_of(
        &self,
        module: &IndexedModule,
        owner: &IndexedModule,
        function: &Function,
        given: &[Type],
        mut known: HashMap<String, Type>,
    ) -> Type {
        for (parameter, actual) in function.params.iter().zip(given) {
            infer_generic_type(&self.seen_from(module, owner, &parameter.ty), actual, &mut known);
        }
        generics::substitute(&self.seen_from(module, owner, &called_result(function)), &known)
    }

    /// The function that `ty::name(...)` calls, and whether it is a generic one, which gets
    /// the type as its first type argument. The compiler chooses the same way.
    fn function_of_type<'a>(
        &'a self,
        module: &'a IndexedModule,
        ty: &str,
        name: &str,
    ) -> Option<(&'a IndexedModule, &'a Function, bool)> {
        if let Some((owner, declared)) = self.declared_type(module, ty) {
            let member = format!("{declared}::{name}");
            let mut functions = owner.program.iter().flat_map(|program| &program.functions);
            let own = owner.path == module.path;
            if let Some(function) = functions.find(|item| item.name == member && (item.exported || own)) {
                return Some((owner, function, false));
            }
        }
        let owners = self.type_owners(module, &Type::Named(ty.to_owned()));
        let candidates = owners.into_iter().filter_map(|owner| Some((owner, function_in(owner, name)?)));
        let (owner, function) = self
            .function_named(module, name)
            .into_iter()
            .chain(candidates)
            .find(|(_, function)| !function.type_params.is_empty())?;
        Some((owner, function, true))
    }

    /// The name of the type in `Name::member`, for the token `member`.
    fn type_before<'a>(module: &'a IndexedModule, index: usize) -> Option<&'a str> {
        let tokens = &module.analysis.tokens;
        let text = |back: usize| Some(tokens.get(index.checked_sub(back)?)?.text.as_str());
        (text(1)? == ":" && text(2)? == ":").then(|| text(3)).flatten()
    }

    /// What can follow `ty::`, for completion.
    pub fn type_members(&self, path: &Path, ty: &str) -> Vec<(String, String, CompletionItemKind)> {
        let Some(module) = self.modules.get(&canonical_or_original(path)) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        // Standard modules have no file, so they aren't among the modules.
        let standard = module.imports.iter().find_map(|import| {
            let binding = import.names.iter().find(|binding| binding.local == ty)?;
            Some((super::project::standard_module(import.path.strip_prefix("std::")?)?, &binding.original))
        });
        if let Some((program, name)) = standard {
            for function in program.functions.iter().filter(|item| item.exported) {
                if let Some(member) = function.name.strip_prefix(name.as_str()).and_then(|rest| rest.strip_prefix("::")) {
                    items.push((member.to_owned(), function_detail(function), CompletionItemKind::FUNCTION));
                }
            }
        }
        if let Some((owner, name)) = self.declared_type(module, ty)
            && let Some(program) = &owner.program
        {
            let variants = program.enums.iter().filter(|item| item.name == name).flat_map(|item| &item.variants);
            items.extend(variants.map(|variant| {
                (variant.name.clone(), variant_detail(&name, variant), CompletionItemKind::ENUM_MEMBER)
            }));
            let fields = program.structs.iter().filter(|item| item.name == name).flat_map(|item| &item.fields);
            items.extend(fields.map(|field| {
                let holds = display_type(&self.without_alias(owner, &field.ty, 0));
                (field.name.clone(), format!("Field<{name}, {holds}>"), CompletionItemKind::FIELD)
            }));
            let visible = program.functions.iter().filter(|item| item.exported || owner.path == module.path);
            let own = visible.filter_map(|function| {
                let member = function.name.strip_prefix(&name)?.strip_prefix("::")?;
                Some((member.to_owned(), function_detail(function), CompletionItemKind::FUNCTION))
            });
            items.extend(own);
        }
        // Generic functions that need to be told the type. The others are methods.
        let functions = std::iter::once(module)
            .chain(self.type_owners(module, &Type::Named(ty.to_owned())))
            .filter_map(|owner| Some((owner, owner.program.as_ref()?)))
            .flat_map(|(owner, program)| {
                program.functions.iter().filter(move |item| item.exported || owner.path == module.path)
            });
        let imported = module
            .imports
            .iter()
            .flat_map(|import| &import.names)
            .filter_map(|name| Some(self.function_named(module, &name.local)?.1));
        for function in functions.chain(imported) {
            let Some(first) = function.type_params.first() else { continue };
            let known = HashMap::from([(first.clone(), Type::Null)]);
            let told = function.params.iter().all(|item| generics::substitute(&item.ty, &known) == item.ty);
            if told && !function.name.contains("::") {
                items.push((function.name.clone(), function_detail(function), CompletionItemKind::FUNCTION));
            }
        }
        items.sort_by(|left, right| left.0.cmp(&right.0));
        items.dedup_by(|left, right| left.0 == right.0);
        items
    }

    /// `ty`, as written in `owner`, in a way that means the same in `module`, which may
    /// not have a name for it.
    fn seen_from(&self, module: &IndexedModule, owner: &IndexedModule, ty: &Type) -> Type {
        let inner = |ty: &Type| Box::new(self.seen_from(module, owner, ty));
        match ty {
            Type::Named(name) => {
                let (base, arguments) = generics::parts(name).unwrap_or((name, Vec::new()));
                let here = Type::Named(base.to_owned());
                let base = match self.declared_type(owner, base) {
                    Some((declares, name)) if !self.same_type(owner, &here, module, &here) => {
                        format!("{name}{DECLARED_IN}{}", declares.path.display())
                    }
                    _ => base.to_owned(),
                };
                if arguments.is_empty() {
                    return Type::Named(base);
                }
                let arguments: Vec<_> = arguments.iter().map(|argument| *inner(argument)).collect();
                Type::Named(generics::applied(&base, &arguments))
            }
            Type::List(element) => Type::List(inner(element)),
            Type::Task(result) => Type::Task(inner(result)),
            Type::Map(key, value) => Type::Map(inner(key), inner(value)),
            Type::Tuple(elements) => {
                Type::Tuple(elements.iter().map(|element| *inner(element)).collect())
            }
            _ => ty.clone(),
        }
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
                return self.offered_items(module, &import.path);
            }
            let Some(ty) = infer_member_receiver_type(self, module, receiver, offset) else {
                return Vec::new();
            };
            let mut methods = self.methods(module, &ty);
            let Type::Named(type_name) = ty else {
                methods.extend(builtin_methods(&ty));
                return methods;
            };
            let Some((owner, actual_type)) = self.declared_type(module, &type_name) else {
                return methods;
            };
            let Some(structure) = owner.program.as_ref().and_then(|program| {
                program
                    .structs
                    .iter()
                    .find(|structure| structure.name == actual_type)
            }) else {
                return methods;
            };
            return structure
                .fields
                .iter()
                .map(|field| {
                    (
                        field.name.clone(),
                        analyzer_type(&self.field_of(module, &Type::Named(type_name.clone()), &field.name).unwrap_or(field.ty.clone())),
                        CompletionItemKind::FIELD,
                    )
                })
                .chain(methods)
                .collect();
        }

        let mut items = module
            .analysis
            .symbols
            .iter()
            .filter(|symbol| {
                matches!(
                    symbol.kind,
                    SymbolKind::FUNCTION
                        | SymbolKind::STRUCT
                        | SymbolKind::ENUM
                        | SymbolKind::CONSTANT
                        | SymbolKind::INTERFACE
                ) && !is_type_function(symbol)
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
                let offered = self.offered_items(module, &import.path);
                for binding in &import.names {
                    if let Some((_, detail, kind)) =
                        offered.iter().find(|(name, _, _)| *name == binding.original)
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
            let called = module
                .analysis
                .tokens
                .get(index + 1)
                .is_some_and(|next| matches!(next.text.as_str(), "(" | "<"));
            if called
                && let Some(receiver) = index.checked_sub(2)
                && let Some(ty) =
                    infer_receiver_type(self, module, receiver, token.span.start, 0)
                && let Some((owner, function)) = self.method(module, &ty, &token.text)
            {
                let declaration = owner.analysis.symbols.iter().find(|symbol| {
                    symbol.kind == SymbolKind::FUNCTION && symbol.name == function.name
                })?;
                return Some(symbol_id(owner, declaration));
            }
            if namespace.is_some() {
                if let Some(Type::Named(type_name)) =
                    infer_receiver_type(self, module, index.saturating_sub(2), token.span.start, 0)
                {
                    if let Some((owner, actual_type)) = self.declared_type(module, &type_name)
                    {
                        return self.field_id(owner, &actual_type, &token.text);
                    }
                }
            }
            return None;
        }
        if module
            .analysis
            .tokens
            .get(index + 1)
            .is_some_and(|next| next.text == ":")
            && index
                .checked_sub(1)
                .is_some_and(|previous| matches!(module.analysis.tokens[previous].text.as_str(), "{" | ","))
        {
            if let Some(open) = enclosing_opener(&module.analysis.tokens, index)
                .filter(|open| module.analysis.tokens[*open].text == "{")
            {
                if let Some((owner, structure)) = self.literal_struct(module, open, 0) {
                    return self.field_id(owner, &structure, &token.text);
                }
            }
        }
        if token_is_struct_literal_field(&module.analysis.tokens, index) {
            if let Some((type_name, type_offset)) =
                struct_literal_type_before(&module.analysis.tokens, index)
            {
                if let Some(type_id) = self.resolve_named_symbol(module, &type_name, type_offset) {
                    if let Some((owner, type_symbol)) = self.definition(&type_id) {
                        return self.field_id(owner, &type_symbol.name, &token.text);
                    }
                }
                if let Some((owner, actual_type)) = self.declared_type(module, &type_name) {
                    return self.field_id(owner, &actual_type, &token.text);
                }
            }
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
        if let Some(ty) = Self::type_before(module, index) {
            let called = module.analysis.tokens.get(index + 1).is_some_and(|next| next.text == "(");
            if !called && let Some((owner, name)) = self.declared_type(module, ty) {
                return self.field_id(owner, &name, &token.text);
            }
            let (owner, function, _) = self.function_of_type(module, ty, &token.text)?;
            let detail = function_detail(function);
            let declaration = owner
                .analysis
                .symbols
                .iter()
                .find(|symbol| symbol.kind == SymbolKind::FUNCTION && symbol.detail == detail)?;
            return Some(symbol_id(owner, declaration));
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
                        target_name: Some(target.name),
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
                            SymbolKind::FUNCTION
                                | SymbolKind::STRUCT
                                | SymbolKind::ENUM
                                | SymbolKind::CONSTANT
                                | SymbolKind::INTERFACE
                        )
                        && !is_type_function(symbol)
                })
            })
            .map(|symbol| symbol_id(module, symbol))
            .or_else(|| self.variant_id(module, index))
    }

    /// The module that declares what `from` gets as `name` from an import, and its name
    /// there. A module also offers what it imports by name itself.
    fn offered<'a>(
        &'a self,
        from: &IndexedModule,
        import_path: &str,
        name: &str,
        depth: usize,
    ) -> Option<(&'a IndexedModule, String)> {
        let module = self.modules.get(&self.resolve_import_path(&from.path, import_path)?)?;
        let program = module.program.as_ref();
        if program.is_some_and(|program| exports(program, name)) {
            return Some((module, name.to_owned()));
        }
        if depth > 16 {
            return None;
        }
        module.imports.iter().find_map(|import| {
            let binding = import.names.iter().find(|binding| binding.local == name)?;
            self.offered(module, &import.path, &binding.original, depth + 1)
        })
    }

    fn imported_symbol(
        &self,
        from: &IndexedModule,
        import_path: &str,
        name: &str,
    ) -> Option<SymbolId> {
        let (module, name) = self.offered(from, import_path, name, 0)?;
        let name = name.as_str();
        let program = module.program.as_ref()?;
        let symbol = module.analysis.symbols.iter().find(|symbol| {
            symbol.name == name
                && match symbol.kind {
                    SymbolKind::FUNCTION => program
                        .functions
                        .iter()
                        .any(|item| item.name == name && item.exported),
                    SymbolKind::STRUCT => program
                        .structs
                        .iter()
                        .any(|item| item.name == name && item.exported),
                    SymbolKind::ENUM => program
                        .enums
                        .iter()
                        .any(|item| item.name == name && item.exported),
                    SymbolKind::CONSTANT => program
                        .constants
                        .iter()
                        .any(|item| item.name == name && item.exported),
                    SymbolKind::INTERFACE => program
                        .aliases
                        .iter()
                        .any(|item| item.name == name && item.exported),
                    _ => false,
                }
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
                SymbolKind::FUNCTION | SymbolKind::STRUCT | SymbolKind::ENUM | SymbolKind::CONSTANT | SymbolKind::INTERFACE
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

/// Between the name of a type and the path of the module that declares it.
const DECLARED_IN: &str = "$";

fn function_in<'a>(module: &'a IndexedModule, name: &str) -> Option<&'a Function> {
    let functions = &module.program.as_ref()?.functions;
    functions.iter().find(|item| item.name == name && item.exported)
}

/// A type together with the module whose names it is written in.
type TypeIn<'a> = (&'a IndexedModule, Type);

/// Kept the same as what `syntax.rs` understands.
pub const KEYWORDS: &[&str] = &[
    "async", "await", "function", "fn", "struct", "enum", "let", "mut", "if", "else", "while", "for", "in",
    "return", "match", "grab", "from", "true", "false", "null", "const",
    "export", "external", "stop", "skip", "try", "catch", "panic", "as",
];

impl WorkspaceIndex {
    /// The struct or enum that `name` refers to when written in `from`: the
    /// module that declares it and its name there.
    fn declared_type<'a>(
        &'a self,
        from: &'a IndexedModule,
        name: &str,
    ) -> Option<(&'a IndexedModule, String)> {
        let declares = |module: &IndexedModule, name: &str| {
            module.program.as_ref().is_some_and(|program| {
                program.structs.iter().any(|item| item.name == name)
                    || program.enums.iter().any(|item| item.name == name)
            })
        };
        let name = generics::base(name);
        if let Some((name, path)) = name.split_once(DECLARED_IN) {
            return Some((self.modules.get(Path::new(path))?, name.to_owned()));
        }
        if declares(from, name) {
            return Some((from, name.to_owned()));
        }
        for import in &from.imports {
            let original = if let Some(binding) =
                import.names.iter().find(|binding| binding.local == name)
            {
                binding.original.clone()
            } else if let Some(rest) = import
                .namespace
                .as_ref()
                .and_then(|namespace| name.strip_prefix(&format!("{namespace}__")))
            {
                rest.to_owned()
            } else {
                continue;
            };
            let (target, original) = self.offered(from, &import.path, &original, 0)?;
            return declares(target, &original).then_some((target, original));
        }
        None
    }

    /// A function callable as `name` from `module`, with the module declaring it.
    fn function_named<'a>(
        &'a self,
        module: &'a IndexedModule,
        name: &str,
    ) -> Option<(&'a IndexedModule, &'a Function)> {
        if let Some(function) = module
            .program
            .as_ref()
            .and_then(|program| program.functions.iter().find(|item| item.name == name))
        {
            return Some((module, function));
        }
        for import in &module.imports {
            let Some(binding) = import.names.iter().find(|binding| binding.local == name) else {
                continue;
            };
            let (target, name) = self.offered(module, &import.path, &binding.original, 0)?;
            return Some((target, function_in(target, &name)?));
        }
        None
    }

    /// The type the expression starting at token `start` must have, read from
    /// what surrounds it: a struct literal field, a list or tuple element, a
    /// call argument, an annotated `let` or `const`, a `return`, or a closure
    /// body. It works on tokens, so it still answers while the buffer is being
    /// edited and does not parse.
    fn expected_type<'a>(
        &'a self,
        module: &'a IndexedModule,
        start: usize,
        depth: usize,
    ) -> Option<TypeIn<'a>> {
        if depth > 32 {
            return None;
        }
        let tokens = &module.analysis.tokens;
        let text = |index: usize| tokens.get(index).map(|token| token.text.as_str());
        let previous = tokens.get(start.checked_sub(1)?)?;
        match previous.text.as_str() {
            ":" => {
                let key = start.checked_sub(2)?;
                if !is_identifier(&tokens[key].text)
                    || !matches!(key.checked_sub(1).and_then(text), Some("{" | ","))
                {
                    return None;
                }
                let open = enclosing_opener(tokens, key)?;
                if tokens[open].text != "{" {
                    return None;
                }
                // The values there aren't those of the fields.
                if self.values_for_fields(module, open, depth + 1).is_some() {
                    return None;
                }
                let (owner, name) = self.literal_struct(module, open, depth + 1)?;
                let field = struct_in(owner, &name)?
                    .fields
                    .iter()
                    .find(|field| field.name == tokens[key].text)?;
                Some((owner, field.ty.clone()))
            }
            ">" if start >= 2 && text(start - 2) == Some("=") && adjacent(tokens, start - 2) => {
                // `fn(...) -> type => body`
                let arrow = start - 2;
                let from = (arrow.saturating_sub(64)..arrow).rev().find(|index| {
                    text(*index) == Some("-")
                        && text(index + 1) == Some(">")
                        && adjacent(tokens, *index)
                        && index.checked_sub(1).and_then(text) == Some(")")
                })?;
                Some((module, parse_type_between(tokens, from + 2, arrow)?))
            }
            "=" => {
                if start >= 2 && adjacent(tokens, start - 2) {
                    return None;
                }
                // `let name: type = value` and `const NAME: type = value`
                let colon = (start.saturating_sub(64)..start - 1)
                    .rev()
                    .take_while(|index| !matches!(text(*index), Some(";" | "{" | "}" | "=")))
                    .find(|index| text(*index) == Some(":"))?;
                if !matches!(
                    colon.checked_sub(2).and_then(text),
                    Some("let" | "mut" | "const")
                ) {
                    return None;
                }
                Some((module, parse_type_between(tokens, colon + 1, start - 1)?))
            }
            "return" => enclosing_return_type(tokens, start).map(|ty| (module, ty)),
            "[" => self.element_type(module, start - 1, depth),
            "(" => self.argument_type(module, start - 1, 0, depth),
            "," => {
                let open = enclosing_opener(tokens, start - 1)?;
                match tokens[open].text.as_str() {
                    "[" => self.element_type(module, open, depth),
                    "(" => {
                        let position = (open + 1..start)
                            .filter(|index| {
                                text(*index) == Some(",")
                                    && enclosing_opener(tokens, *index) == Some(open)
                            })
                            .count();
                        self.argument_type(module, open, position, depth)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn element_type<'a>(
        &'a self,
        module: &'a IndexedModule,
        open: usize,
        depth: usize,
    ) -> Option<TypeIn<'a>> {
        match self.expected_type(module, open, depth + 1)? {
            (owner, Type::List(item)) => Some((owner, *item)),
            _ => None,
        }
    }

    /// The type of the `position`th item in the parenthesis at `open`: a call
    /// argument, a variant payload or a tuple element.
    fn argument_type<'a>(
        &'a self,
        module: &'a IndexedModule,
        open: usize,
        position: usize,
        depth: usize,
    ) -> Option<TypeIn<'a>> {
        let tokens = &module.analysis.tokens;
        let callee = open
            .checked_sub(1)
            .map(|index| &tokens[index])
            .filter(|token| is_identifier(&token.text) && !KEYWORDS.contains(&token.text.as_str()));
        if let Some(callee) = callee {
            if open >= 2 && tokens[open - 2].text == "." {
                return None;
            }
            if let Some((owner, function)) = self.function_named(module, &callee.text) {
                return Some((owner, function.params.get(position)?.ty.clone()));
            }
            let (owner, Type::Named(name)) = self.expected_type(module, open - 1, depth + 1)?
            else {
                return None;
            };
            let (owner, name) = self.declared_type(owner, &name)?;
            let variant = enum_in(owner, &name)?
                .variants
                .iter()
                .find(|variant| variant.name == callee.text)?;
            return Some((owner, variant.payload.get(position)?.clone()));
        }
        match self.expected_type(module, open, depth + 1)? {
            (owner, Type::Tuple(items)) => Some((owner, items.get(position)?.clone())),
            (owner, other) if position == 0 => Some((owner, other)),
            _ => None,
        }
    }

    /// The struct whose fields the `{` token `open` gives values for, as a `Fields<User, V>` of
    /// `std::types` or an alias of it.
    fn values_for_fields<'a>(
        &'a self,
        module: &'a IndexedModule,
        open: usize,
        depth: usize,
    ) -> Option<(&'a IndexedModule, String)> {
        let (owner, ty) = self.argument_of_method(module, open).or_else(|| {
            let (owner, ty) = self.expected_type(module, open, depth + 1)?;
            Some((owner, self.owner_of_values(owner, &ty, 0)?))
        })?;
        let Type::Named(name) = ty else { return None };
        let (owner, name) = self.declared_type(owner, &name)?;
        struct_in(owner, &name)?;
        Some((owner, name))
    }

    /// `T` in `Fields<T, V>`, also behind aliases, for a type written in `module`.
    fn owner_of_values(&self, module: &IndexedModule, ty: &Type, depth: usize) -> Option<Type> {
        let Type::Named(name) = ty else { return None };
        let (base, arguments) = generics::parts(name)?;
        let binding = module.imports.iter().find_map(|import| {
            let binding = import.names.iter().find(|binding| binding.local == base)?;
            Some((import, &binding.original))
        });
        if let Some((import, original)) = binding
            && import.path == "std::types"
        {
            return (original == "Fields").then(|| arguments.into_iter().next())?;
        }
        if depth > 16 {
            return None;
        }
        let (owner, base) = match binding {
            Some((import, original)) => self.offered(module, &import.path, original, 0)?,
            None => (self.modules.get(&module.path)?, base.to_owned()),
        };
        let alias = owner.program.as_ref()?.aliases.iter().find(|alias| alias.name == base)?;
        let known = alias.type_params.iter().cloned().zip(arguments).collect();
        self.owner_of_values(owner, &generics::substitute(&alias.target, &known), depth + 1)
    }

    /// The struct of the receiver, where `open` starts an argument of `value.name(...)` that
    /// takes values for its fields.
    fn argument_of_method<'a>(&'a self, module: &'a IndexedModule, open: usize) -> Option<TypeIn<'a>> {
        let tokens = &module.analysis.tokens;
        let call = enclosing_opener(tokens, open)?;
        let dot = call.checked_sub(2)?;
        if tokens[call].text != "(" || tokens[dot].text != "." || !matches!(tokens[open - 1].text.as_str(), "(" | ",") {
            return None;
        }
        let commas = (call + 1..open)
            .filter(|index| tokens[*index].text == "," && enclosing_opener(tokens, *index) == Some(call))
            .count();
        let receiver = infer_receiver_type(self, module, dot.checked_sub(1)?, tokens[dot].span.start, 0)?;
        let (owner, function) = self.method(module, &receiver, &tokens[call - 1].text)?;
        let taken = self.owner_of_values(owner, &function.params.get(commas + 1)?.ty, 0)?;
        (taken == function.params[0].ty && matches!(taken, Type::Generic(_))).then_some((module, receiver))
    }

    /// The struct a literal opening at the `{` token `open` builds, whether it
    /// is named (`General { ... }`) or takes its type from where it stands.
    fn literal_struct<'a>(
        &'a self,
        module: &'a IndexedModule,
        open: usize,
        depth: usize,
    ) -> Option<(&'a IndexedModule, String)> {
        let tokens = &module.analysis.tokens;
        let (owner, name) = match open.checked_sub(1).map(|index| &tokens[index]) {
            // `return { ... }` takes its type from the function.
            Some(name) if is_identifier(&name.text) && name.text != "return" => {
                let declaration = open >= 2
                    && matches!(tokens[open - 2].text.as_str(), ">" | "struct" | "enum");
                if declaration || KEYWORDS.contains(&name.text.as_str()) {
                    return None;
                }
                let name = if open >= 3 && tokens[open - 2].text == "." {
                    format!("{}__{}", tokens[open - 3].text, name.text)
                } else {
                    name.text.clone()
                };
                (module, name)
            }
            _ if let Some(found) = self.values_for_fields(module, open, depth) => return Some(found),
            _ => match self.expected_type(module, open, depth + 1)? {
                (owner, Type::Named(name)) => (owner, name),
                _ => return None,
            },
        };
        let (owner, name) = self.declared_type(owner, &name)?;
        struct_in(owner, &name)?;
        Some((owner, name))
    }

    /// The fields to offer when the cursor at `offset` is where a field name
    /// goes in a struct literal, named or not. Fields already given are left out.
    pub fn literal_fields(
        &self,
        path: &Path,
        offset: usize,
    ) -> Option<Vec<(String, String, CompletionItemKind)>> {
        let module = self.modules.get(&canonical_or_original(path))?;
        let tokens = &module.analysis.tokens;
        let start = tokens.partition_point(|token| token.span.end <= offset);
        let previous = start.checked_sub(1)?;
        let open = match tokens[previous].text.as_str() {
            "{" => previous,
            "," => enclosing_opener(tokens, previous)?,
            _ => return None,
        };
        if tokens[open].text != "{" {
            return None;
        }
        let (owner, name) = self.literal_struct(module, open, 0)?;
        let close = matching_brace(tokens, open).unwrap_or(tokens.len());
        let given: Vec<&str> = (open + 1..close)
            .filter(|index| {
                tokens.get(index + 1).is_some_and(|token| token.text == ":")
                    && matches!(tokens[index - 1].text.as_str(), "{" | ",")
                    && enclosing_opener(tokens, *index) == Some(open)
                    && tokens[*index].span.start != offset
            })
            .map(|index| tokens[index].text.as_str())
            .collect();
        let left: Vec<_> = struct_in(owner, &name)?
            .fields
            .iter()
            .filter(|field| !given.contains(&field.name.as_str()))
            .collect();
        let mut offered: Vec<_> = left
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    format!("{}: {}", field.name, display_type(&field.ty)),
                    CompletionItemKind::FIELD,
                )
            })
            .collect();
        let has_spread = (open + 1..close).any(|index| {
            tokens[index].text == "."
                && matches!(tokens[index - 1].text.as_str(), "{" | ",")
                && enclosing_opener(tokens, index) == Some(open)
        });
        let builds = self.values_for_fields(module, open, 0).is_none();
        if builds && !has_spread && left.iter().any(|field| field.default.is_some()) {
            offered.push((SPREAD.into(), "the defaults of all other fields".into(), CompletionItemKind::SNIPPET));
        }
        Some(offered)
    }

    /// Whether the cursor at `offset` is the value after `name:` in a struct
    /// literal, rather than a type after `name:` in a declaration.
    pub fn in_literal_value(&self, path: &Path, offset: usize) -> bool {
        let Some(module) = self.modules.get(&canonical_or_original(path)) else {
            return false;
        };
        let tokens = &module.analysis.tokens;
        let start = tokens.partition_point(|token| token.span.end <= offset);
        start >= 3
            && tokens[start - 1].text == ":"
            && matches!(tokens[start - 3].text.as_str(), "{" | ",")
            && enclosing_opener(tokens, start - 2)
                .filter(|open| tokens[*open].text == "{")
                .and_then(|open| self.literal_struct(module, open, 0))
                .is_some()
    }

    /// The variants of the enum expected where the cursor at `offset` starts
    /// an expression, so `mods: [` offers `Super` and `Shift`.
    pub fn expected_variants(
        &self,
        path: &Path,
        offset: usize,
    ) -> Vec<(String, String, CompletionItemKind)> {
        let Some(module) = self.modules.get(&canonical_or_original(path)) else {
            return Vec::new();
        };
        let start = module
            .analysis
            .tokens
            .partition_point(|token| token.span.end <= offset);
        let Some((owner, Type::Named(name))) = self.expected_type(module, start, 0) else {
            return Vec::new();
        };
        let Some((owner, name)) = self.declared_type(owner, &name) else {
            return Vec::new();
        };
        let Some(enumeration) = enum_in(owner, &name) else {
            return Vec::new();
        };
        enumeration
            .variants
            .iter()
            .map(|variant| {
                (
                    variant.name.clone(),
                    variant_detail(&enumeration.name, variant),
                    CompletionItemKind::ENUM_MEMBER,
                )
            })
            .collect()
    }

    /// A bare variant such as `Left` resolved through the type expected where
    /// it stands, or failing that, through the enums the module can see.
    fn variant_id(&self, module: &IndexedModule, index: usize) -> Option<SymbolId> {
        let token = &module.analysis.tokens[index];
        if !is_identifier(&token.text) || KEYWORDS.contains(&token.text.as_str()) {
            return None;
        }
        if let Some((owner, Type::Named(name))) = self.expected_type(module, index, 0) {
            if let Some((owner, name)) = self.declared_type(owner, &name) {
                if let Some(id) = variant_symbol(owner, &name, &token.text) {
                    return Some(id);
                }
            }
        }
        let local = module
            .program
            .iter()
            .flat_map(|program| program.enums.iter().map(|item| (module, item)));
        let imported = module
            .imports
            .iter()
            .filter_map(|import| self.modules.get(&self.resolve_import_path(&module.path, &import.path)?))
            .filter_map(|target| Some((target, target.program.as_ref()?)))
            .flat_map(|(target, program)| {
                program
                    .enums
                    .iter()
                    .filter(|item| item.exported)
                    .map(move |item| (target, item))
            });
        local
            .chain(imported)
            .find_map(|(owner, item)| variant_symbol(owner, &item.name, &token.text))
    }

    /// The symbol a name inside a string interpolation such as `{TERMINAL}`
    /// refers to, for hover and go-to-definition.
    pub fn symbol_named(&self, path: &Path, name: &str, offset: usize) -> Option<SymbolId> {
        let module = self.modules.get(&canonical_or_original(path))?;
        if let Some(symbol) = module.analysis.definition(name, offset) {
            return Some(symbol_id(module, symbol));
        }
        for import in &module.imports {
            if let Some(binding) = import.names.iter().find(|binding| binding.local == name) {
                return self.imported_symbol(module, &import.path, &binding.original);
            }
        }
        None
    }
}

/// The imports of a module that does not parse, read by parsing each of its
/// `grab ... from "path"` statements on its own.
fn salvage_imports(path: &Path, tokens: &[NameToken], source: &str) -> Vec<syntax::Import> {
    let mut imports = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.text != "grab" {
            continue;
        }
        let Some(target) = tokens[index + 1..]
            .iter()
            .take(256)
            .position(|candidate| candidate.text == "from")
            .map(|offset| index + 1 + offset + 1)
            .and_then(|at| tokens.get(at))
            .filter(|candidate| candidate.text.starts_with('"'))
        else {
            continue;
        };
        let declaration = &source[token.span.start..target.span.end];
        if let (Some(program), _) = syntax::parse_recovering(path, declaration) {
            imports.extend(program.imports);
        }
    }
    imports
}

/// What fills in the rest of a struct literal.
pub const SPREAD: &str = "..Default::default()";

fn struct_in<'a>(module: &'a IndexedModule, name: &str) -> Option<&'a Struct> {
    module
        .program
        .as_ref()?
        .structs
        .iter()
        .find(|item| item.name == name)
}

fn enum_in<'a>(module: &'a IndexedModule, name: &str) -> Option<&'a Enum> {
    module
        .program
        .as_ref()?
        .enums
        .iter()
        .find(|item| item.name == name)
}

fn variant_symbol(owner: &IndexedModule, enum_name: &str, variant: &str) -> Option<SymbolId> {
    let enumeration = owner
        .analysis
        .symbols
        .iter()
        .find(|symbol| symbol.kind == SymbolKind::ENUM && symbol.name == enum_name)?;
    owner
        .analysis
        .symbols
        .iter()
        .find(|symbol| {
            symbol.kind == SymbolKind::ENUM_MEMBER
                && symbol.name == variant
                && enumeration.full_span.start <= symbol.span.start
                && symbol.span.end <= enumeration.full_span.end
        })
        .map(|symbol| symbol_id(owner, symbol))
}

fn variant_detail(enum_name: &str, variant: &syntax::EnumVariant) -> String {
    if variant.payload.is_empty() {
        format!("{enum_name}::{}", variant.name)
    } else {
        format!(
            "{enum_name}::{}({})",
            variant.name,
            variant
                .payload
                .iter()
                .map(display_type)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// Whether the token at `index` touches the next one, as the halves of `=>`,
/// `->` and `==` do.
fn adjacent(tokens: &[NameToken], index: usize) -> bool {
    tokens
        .get(index + 1)
        .is_some_and(|next| tokens[index].span.end == next.span.start)
}

/// The nearest bracket, parenthesis or brace opened before `index` and not
/// closed by then.
fn enclosing_opener(tokens: &[NameToken], index: usize) -> Option<usize> {
    let mut depth = 0usize;
    for at in (0..index).rev() {
        match tokens[at].text.as_str() {
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" => {
                if depth == 0 {
                    return Some(at);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// The declared result type of the function whose block body holds `start`.
fn enclosing_return_type(tokens: &[NameToken], start: usize) -> Option<Type> {
    let text = |index: usize| tokens.get(index).map(|token| token.text.as_str());
    for keyword in (0..start)
        .rev()
        .filter(|index| matches!(text(*index), Some("function" | "fn")))
    {
        let mut at = keyword + 1;
        if text(at).is_some_and(is_identifier) {
            at += 1;
        }
        // `function User::new(`
        if text(at) == Some(":") && text(at + 1) == Some(":") {
            at += 3;
        }
        if text(at) != Some("(") {
            continue;
        }
        let Some(close) = (at..tokens.len()).find(|index| {
            text(*index) == Some(")") && enclosing_opener(tokens, *index) == Some(at)
        }) else {
            continue;
        };
        at = close + 1;
        if text(at) != Some("-") || text(at + 1) != Some(">") {
            continue;
        }
        at += 2;
        let Some(ty) = parse_type_tokens(tokens, &mut at) else {
            continue;
        };
        if text(at) != Some("{") {
            continue;
        }
        if matching_brace(tokens, at).is_none_or(|end| at < start && start <= end) {
            return Some(ty);
        }
    }
    None
}

/// A type written in tokens `from..to`, which it must fill exactly.
fn parse_type_between(tokens: &[NameToken], from: usize, to: usize) -> Option<Type> {
    let mut at = from;
    let ty = parse_type_tokens(&tokens[..to.min(tokens.len())], &mut at)?;
    (at == to).then_some(ty)
}

fn parse_type_tokens(tokens: &[NameToken], at: &mut usize) -> Option<Type> {
    let text = |index: usize| tokens.get(index).map(|token| token.text.as_str());
    let name = text(*at)?.to_owned();
    *at += 1;
    let ty = match name.as_str() {
        "list" | "map" | "tuple" | "Task" if text(*at) == Some("<") => {
            *at += 1;
            let mut items = vec![parse_type_tokens(tokens, at)?];
            while text(*at) == Some(",") {
                *at += 1;
                items.push(parse_type_tokens(tokens, at)?);
            }
            if text(*at) != Some(">") {
                return None;
            }
            *at += 1;
            match (name.as_str(), items.len()) {
                ("list", 1) => Type::List(Box::new(items.remove(0))),
                ("Task", 1) => Type::Task(Box::new(items.remove(0))),
                ("map", 2) => {
                    let value = items.pop()?;
                    Type::Map(Box::new(items.pop()?), Box::new(value))
                }
                ("tuple", _) => Type::Tuple(items),
                _ => return None,
            }
        }
        "fn" if text(*at) == Some("(") => {
            *at += 1;
            let mut parameters = Vec::new();
            while text(*at) != Some(")") {
                parameters.push(parse_type_tokens(tokens, at)?);
                if text(*at) == Some(",") {
                    *at += 1;
                }
            }
            *at += 1;
            let result = if text(*at) == Some("-") && text(*at + 1) == Some(">") {
                *at += 2;
                parse_type_tokens(tokens, at)?
            } else {
                Type::Null
            };
            Type::Function(parameters, Box::new(result))
        }
        _ if text(*at) == Some("<") && name.starts_with(char::is_uppercase) => {
            let mut arguments = Vec::new();
            while text(*at) != Some(">") {
                *at += 1;
                arguments.push(parse_type_tokens(tokens, at)?);
                if !matches!(text(*at), Some("," | ">")) {
                    return None;
                }
            }
            *at += 1;
            Type::Named(generics::applied(&name, &arguments))
        }
        "null" => Type::Null,
        _ if is_identifier(&name) && !KEYWORDS.contains(&name.as_str()) => {
            if text(*at) == Some(".") && text(*at + 1).is_some_and(is_identifier) {
                let inner = text(*at + 1)?.to_owned();
                *at += 2;
                Type::Named(format!("{name}__{inner}"))
            } else {
                primitive_or_named_type(&name)
            }
        }
        _ => return None,
    };
    if text(*at) == Some("?") {
        *at += 1;
    }
    Some(ty)
}

/// The methods a list, string or map value offers: built-in operations that
/// take the value as their first argument.
fn builtin_methods(ty: &Type) -> Vec<(String, String, CompletionItemKind)> {
    let methods: &[(&str, &str)] = match ty {
        Type::List(_) => &[
            ("len", "len() -> i32"),
            ("append", "append(item) -> list"),
            ("map", "map(fn(item) -> U) -> list<U>"),
            ("filter", "filter(fn(item) -> bool) -> list"),
            ("flat_map", "flat_map(fn(item) -> list<U>) -> list<U>"),
            ("contains", "contains(item) -> bool"),
        ],
        Type::Map(_, _) => &[
            ("len", "len() -> i32"),
            ("contains", "contains(key) -> bool"),
            ("remove", "remove(key) -> i32"),
        ],
        Type::String => &[("len", "len() -> i32"), ("contains", "contains(part) -> bool")],
        Type::Bytes => &[("len", "len() -> i32"), ("contains", "contains(byte) -> bool")],
        _ => &[],
    };
    methods
        .iter()
        .map(|(name, detail)| ((*name).to_owned(), (*detail).to_owned(), CompletionItemKind::METHOD))
        .collect()
}

fn exports(program: &Program, name: &str) -> bool {
    program.functions.iter().any(|item| item.name == name && item.exported)
        || program.structs.iter().any(|item| item.name == name && item.exported)
        || program.enums.iter().any(|item| item.name == name && item.exported)
        || program.constants.iter().any(|item| item.name == name && item.exported)
        || program.aliases.iter().any(|item| item.name == name && item.exported)
}

/// Whether a symbol is a function such as `User::new`, which isn't known by its name alone.
fn is_type_function(symbol: &Symbol) -> bool {
    symbol.kind == SymbolKind::FUNCTION
        && symbol.detail.split('(').next().is_some_and(|before| before.contains("::"))
}

pub fn alias_detail(alias: &syntax::Alias) -> String {
    let generics = match alias.type_params.as_slice() {
        [] => String::new(),
        names => format!("<{}>", names.join(", ")),
    };
    let field = alias.field.iter().map(|field| format!("::{}", display_type(field))).collect::<String>();
    let constant = if alias.constant { "const " } else { "" };
    format!("type {}{generics} = {constant}{}{field}", alias.name, display_type(&alias.target))
}

fn exported_items(program: &Program) -> Vec<(String, String, CompletionItemKind)> {
    let mut items = Vec::new();
    for alias in program.aliases.iter().filter(|item| item.exported) {
        items.push((alias.name.clone(), alias_detail(alias), CompletionItemKind::INTERFACE));
    }
    for function in program.functions.iter().filter(|item| item.exported && !item.name.contains("::")) {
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
    for constant in program.constants.iter().filter(|item| item.exported) {
        items.push((
            constant.name.clone(),
            constant_detail(constant),
            CompletionItemKind::CONSTANT,
        ));
    }
    items
}

pub fn constant_detail(constant: &syntax::Constant) -> String {
    format!("const {}: {}", constant.name, display_type(&constant.ty))
}

/// A name that a file uses but doesn't have, and how to import it.
pub struct MissingImport {
    pub module: String,
    pub span: Span,
    pub text: String,
}

impl WorkspaceIndex {
    /// The ways to import `name` into the file at `path`: from the standard library, from a
    /// dependency, or from a file of the same package.
    pub fn missing_imports(&self, path: &Path, name: &str) -> Vec<MissingImport> {
        let path = canonical_or_original(path);
        let Some(from) = self.modules.get(&path) else {
            return Vec::new();
        };
        let mut modules: Vec<String> = Vec::new();
        let dependencies = super::project::dependencies_of(&self.projects(), &path);
        for module in self.modules.values().filter(|module| module.path != path) {
            for import in import_paths(&path, &module.path, &dependencies) {
                let same = self.resolve_import_path(&path, &import).as_ref() == Some(&module.path);
                if same && self.offered(from, &import, name, 0).is_some() {
                    modules.push(import);
                }
            }
        }
        modules.sort_by_key(|module| (module.len(), module.clone()));
        for (standard, _) in super::project::STANDARD_MODULES {
            let module = format!("std::{standard}");
            if standard_items(&module).iter().any(|(item, _, _)| item == name) {
                modules.push(module);
            }
        }
        modules.into_iter().map(|module| import_edit(from, module, name)).collect()
    }
}

/// A name or a module path to offer while typing, and what choosing it writes.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub label: String,
    pub detail: String,
    pub kind: CompletionItemKind,
    /// The module a name comes from, or what a module is for.
    pub module: String,
    /// The text to replace and what replaces it, when that is not the word being typed
    /// and the label.
    pub replace: Option<(Span, String)>,
    /// What choosing it writes elsewhere in the file: the import of the name.
    pub import: Option<(Span, String)>,
    /// Whether it fits what the statement already says, and so comes first.
    pub first: bool,
}

/// The parts of the `grab` statement that the cursor is in.
struct Grab {
    /// The names already listed between the braces, without the one being typed.
    listed: Vec<String>,
    open: Option<usize>,
    close: Option<usize>,
    from: Option<usize>,
    path: Option<usize>,
    /// Whether its `;` is written.
    ended: bool,
}

impl WorkspaceIndex {
    /// Every module that `from` can import, as the file would write its path. Shorter
    /// paths come first, so a name that a package offers itself is preferred to the same
    /// name in one of its files. Standard modules come before them all, so a name of
    /// theirs is offered from where it is declared and not from a file that imports it.
    fn importable_modules(&self, from: &IndexedModule) -> Vec<String> {
        let dependencies = super::project::dependencies_of(&self.projects(), &from.path);
        let mut modules: Vec<String> = Vec::new();
        for module in self.modules.values().filter(|module| module.path != from.path) {
            for import in import_paths(&from.path, &module.path, &dependencies) {
                // A dependency wins over a file of the same name, as in a build.
                let head = import.split('/').next().unwrap_or(&import);
                let package = dependencies.get(head).map(|package| canonical_or_original(package));
                let reached = match &package {
                    Some(package) => module.path.starts_with(package),
                    None => true,
                };
                let program = import == "main" || import.ends_with("/main");
                if reached && !program && !modules.contains(&import) {
                    modules.push(import);
                }
            }
        }
        modules.sort_by_key(|module| (module.len(), module.clone()));
        let standard = super::project::STANDARD_MODULES.iter().map(|(name, _)| format!("std::{name}"));
        standard.chain(modules).collect()
    }

    /// What tells two offers of a name apart: the module that declares it, which for a
    /// standard module is its `std::` path.
    fn declared_in(&self, from: &IndexedModule, import: &str, name: &str, depth: usize) -> (PathBuf, String) {
        let module = self.resolve_import_path(&from.path, import).and_then(|path| self.modules.get(&path));
        let Some(module) = module else {
            return (PathBuf::from(import), name.to_owned());
        };
        if depth > 16 || module.program.as_ref().is_some_and(|program| exports(program, name)) {
            return (module.path.clone(), name.to_owned());
        }
        module
            .imports
            .iter()
            .find_map(|next| {
                let binding = next.names.iter().find(|binding| binding.local == name)?;
                Some(self.declared_in(module, &next.path, &binding.original, depth + 1))
            })
            .unwrap_or_else(|| (module.path.clone(), name.to_owned()))
    }

    /// The names starting with `prefix` that the file at `path` does not have yet, each
    /// with the import that brings it in.
    pub fn importable(&self, path: &Path, prefix: &str) -> Vec<Suggestion> {
        let Some(from) = self.modules.get(&canonical_or_original(path)) else {
            return Vec::new();
        };
        if prefix.is_empty() {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        let mut suggestions = Vec::new();
        let has = |name: &str| {
            from.imports.iter().any(|import| import.names.iter().any(|binding| binding.local == name))
        };
        for module in self.importable_modules(from) {
            for (name, detail, kind) in self.offered_items(from, &module) {
                if !begins_with(&name, prefix) || has(&name) || !seen.insert((self.declared_in(from, &module, &name, 0), name.clone())) {
                    continue;
                }
                let import = import_edit(from, module.clone(), &name);
                suggestions.push(Suggestion {
                    label: name,
                    detail,
                    kind,
                    module: module.clone(),
                    replace: None,
                    import: Some((import.span, import.text)),
                    first: false,
                });
            }
        }
        // Those written as it was typed come first: `rou` is `router` before `Router`.
        suggestions.sort_by_key(|suggestion| !suggestion.label.starts_with(prefix));
        suggestions
    }

    /// What to offer at `offset` when it is inside a `grab` statement: the names of the
    /// module between the braces, and the modules between the quotes. `None` anywhere else.
    pub fn import_suggestions(&self, path: &Path, offset: usize) -> Option<Vec<Suggestion>> {
        let from = self.modules.get(&canonical_or_original(path))?;
        let tokens = &from.analysis.tokens;
        let grab = grab_around(tokens, offset)?;
        let word = tokens
            .iter()
            .find(|token| is_identifier(&token.text) && token.span.start <= offset && offset <= token.span.end);

        // Between the quotes: the modules, those that offer the listed names first.
        if let Some(path_token) = grab.path.map(|path| &tokens[path]).filter(|token| token.span.start < offset) {
            let start = path_token.span.start + 1;
            let rest = &from.source[start..];
            let length = rest.find(['"', '\n']).unwrap_or(rest.len());
            if offset > start + length {
                return None;
            }
            let closed = rest[length..].starts_with('"');
            let prefix = &from.source[start..offset];
            return Some(self.module_suggestions(from, &grab.listed, prefix, |module| {
                let quote = if closed { "" } else { "\"" };
                (Span::new(start, start + length), format!("{module}{quote}"))
            }));
        }
        if let Some(keyword) = grab.from.map(|from| &tokens[from]).filter(|token| token.span.end <= offset) {
            // After `from`, with the quotes still to come.
            if grab.path.is_some() || word.is_some() || offset == keyword.span.end {
                return Some(Vec::new());
            }
            return Some(self.module_suggestions(from, &grab.listed, "", |module| {
                (Span::new(offset, offset), format!("\"{module}\""))
            }));
        }
        if grab.close.is_some_and(|close| tokens[close].span.end <= offset) {
            // After the closing brace, where only `from` can follow.
            let typed = word.map_or("", |word| &from.source[word.span.start..offset]);
            if grab.from.is_some() || !"from".starts_with(typed) {
                return Some(Vec::new());
            }
            return Some(vec![Suggestion {
                label: "from".to_owned(),
                detail: "the module that the names come from".to_owned(),
                kind: CompletionItemKind::KEYWORD,
                module: String::new(),
                replace: None,
                import: None,
                first: true,
            }]);
        }
        let open = &tokens[grab.open?];
        if offset < open.span.end {
            return None;
        }

        // Between the braces. After `as` comes a new name, which nothing can suggest.
        let before = tokens.iter().rev().find(|token| token.span.end <= word.map_or(offset, |word| word.span.start));
        if before.is_some_and(|token| token.text == "as" || (is_identifier(&token.text) && token.text != "grab")) {
            return Some(Vec::new());
        }
        let prefix = word.map_or("", |word| &from.source[word.span.start..offset]);
        let fits = |name: &str| begins_with(name, prefix) && !grab.listed.iter().any(|listed| listed == name);
        if let Some(path_token) = grab.path.map(|path| &tokens[path]) {
            let module = path_token.text.trim_matches('"').to_owned();
            let mut items = self.offered_items(from, &module);
            items.sort_by_key(|(name, _, _)| !name.starts_with(prefix));
            return Some(
                items
                    .into_iter()
                    .filter(|(name, _, _)| fits(name))
                    .map(|(label, detail, kind)| Suggestion {
                        label,
                        detail,
                        kind,
                        module: module.clone(),
                        replace: None,
                        import: None,
                        first: false,
                    })
                    .collect(),
            );
        }

        // No module yet: every name of every module that also has the names already
        // listed, and choosing one writes the rest of the statement.
        let mut seen = std::collections::HashSet::new();
        let mut suggestions = Vec::new();
        for module in self.importable_modules(from) {
            let items = self.offered_items(from, &module);
            if !grab.listed.iter().all(|listed| items.iter().any(|(name, _, _)| name == listed)) {
                continue;
            }
            for (name, detail, kind) in items {
                if !fits(&name) || !seen.insert((self.declared_in(from, &module, &name, 0), name.clone())) {
                    continue;
                }
                let rest = format!("\"{module}\"{}", if grab.ended { "" } else { ";" });
                let (replace, import) = match (grab.close, grab.from) {
                    (Some(_), Some(keyword)) => {
                        let at = tokens[keyword].span.end;
                        (None, Some((Span::new(at, at), format!(" {rest}"))))
                    }
                    (Some(close), None) => {
                        let at = tokens[close].span.end;
                        (None, Some((Span::new(at, at), format!(" from {rest}"))))
                    }
                    (None, _) => {
                        let span = word.map_or(Span::new(offset, offset), |word| word.span);
                        (Some((span, format!("{name} }} from {rest}"))), None)
                    }
                };
                suggestions.push(Suggestion {
                    label: name,
                    detail,
                    kind,
                    module: module.clone(),
                    replace,
                    import,
                    first: false,
                });
            }
        }
        suggestions.sort_by_key(|suggestion| !suggestion.label.starts_with(prefix));
        Some(suggestions)
    }

    /// The modules whose path contains `typed`, each written into the span that `write`
    /// gives. Those that offer all of `listed` come first.
    fn module_suggestions(
        &self,
        from: &IndexedModule,
        listed: &[String],
        typed: &str,
        write: impl Fn(&str) -> (Span, String),
    ) -> Vec<Suggestion> {
        self.importable_modules(from)
            .into_iter()
            .filter(|module| module.contains(typed))
            .map(|module| {
                let items = self.offered_items(from, &module);
                let first = !listed.is_empty()
                    && listed.iter().all(|listed| items.iter().any(|(name, _, _)| name == listed));
                let purpose = module.strip_prefix("std::").and_then(|name| {
                    super::project::STANDARD_MODULES.iter().find(|(standard, _)| *standard == name)
                });
                let mut names = items.iter().take(8).map(|(name, _, _)| name.as_str()).collect::<Vec<_>>().join(", ");
                if items.len() > 8 {
                    names.push_str(", ...");
                }
                Suggestion {
                    detail: format!("grab {{ {names} }} from \"{module}\";"),
                    kind: CompletionItemKind::MODULE,
                    module: purpose.map_or_else(|| "module".to_owned(), |(_, purpose)| (*purpose).to_owned()),
                    replace: Some(write(&module)),
                    import: None,
                    first,
                    label: module,
                }
            })
            .collect()
    }
}

/// The `grab` statement that `offset` is in, if it is in one. A statement ends at its
/// `;`, or where the next declaration starts when the `;` is not written yet.
fn grab_around(tokens: &[NameToken], offset: usize) -> Option<Grab> {
    let start = tokens.iter().rposition(|token| token.text == "grab" && token.span.end <= offset)?;
    let ends = |token: &NameToken| {
        matches!(
            token.text.as_str(),
            ";" | "grab" | "export" | "function" | "struct" | "enum" | "const" | "type" | "async"
        )
    };
    let length = tokens[start + 1..].iter().position(ends).unwrap_or(tokens.len() - start - 1);
    let end = start + 1 + length;
    if tokens.get(end).is_some_and(|token| token.span.start < offset) {
        return None;
    }
    let find = |text: &str, after: usize| (after..end).find(|index| tokens[*index].text == text);
    let open = find("{", start + 1).filter(|open| *open == start + 1);
    let close = open.and_then(|open| find("}", open));
    let from = find("from", close.or(open).unwrap_or(start) + 1).filter(|_| close.is_some() || open.is_none());
    let path = from.map(|from| from + 1).filter(|path| *path < end && tokens[*path].text.starts_with('"'));
    let names = open.map_or(&tokens[0..0], |open| &tokens[open + 1..close.unwrap_or(end)]);
    let listed = names
        .iter()
        .enumerate()
        .filter(|(index, token)| {
            is_identifier(&token.text)
                && token.text != "as"
                && !(*index > 0 && names[index - 1].text == "as")
                && !(token.span.start <= offset && offset <= token.span.end)
        })
        .map(|(_, token)| token.text.clone())
        .collect();
    Some(Grab {
        listed,
        open,
        close,
        from,
        path,
        ended: tokens.get(end).is_some_and(|token| token.text == ";"),
    })
}

/// How the file at `from` can write the path of the module at `to`.
fn import_paths(from: &Path, to: &Path, dependencies: &HashMap<String, PathBuf>) -> Vec<String> {
    let written = |path: &Path| {
        let parts: Option<Vec<&str>> = path.iter().map(|part| part.to_str()).collect();
        parts.map(|parts| parts.join("/"))
    };
    let target = to.with_extension("");
    let mut paths = Vec::new();
    for (name, package) in dependencies {
        let Ok(rest) = target.strip_prefix(canonical_or_original(package).join("src")) else {
            continue;
        };
        if rest == Path::new("lib") {
            paths.push(name.clone());
        } else {
            paths.extend(written(rest).map(|rest| format!("{name}/{rest}")));
        }
    }
    let directory = from.parent().unwrap_or(Path::new("."));
    paths.extend(target.strip_prefix(directory).ok().and_then(written));
    paths
}

/// Whether `name` starts with what was typed. The case of the letters doesn't count, so
/// `circ` finds `Circle`.
pub fn begins_with(name: &str, typed: &str) -> bool {
    name.get(..typed.len()).is_some_and(|start| start.eq_ignore_ascii_case(typed))
}

fn import_edit(from: &IndexedModule, module: String, name: &str) -> MissingImport {
    let tokens = &from.analysis.tokens;
    let quoted = format!("\"{module}\"");
    // `grab { a } from "module"`, which only needs one more name.
    let known = tokens.windows(3).position(|next| {
        next[0].text == "}" && next[1].text == "from" && next[2].text == quoted
    });
    if let Some(brace) = known {
        let at = tokens[brace - 1].span.end;
        let comma = if tokens[brace - 1].text == "," { "" } else { "," };
        return MissingImport {
            module,
            span: Span::new(at, at),
            text: format!("{comma} {name}"),
        };
    }
    let line = format!("grab {{ {name} }} from {quoted};");
    let last = tokens.iter().rposition(|token| token.text == "grab");
    let end = last.and_then(|last| tokens[last..].iter().find(|token| token.text == ";"));
    let (at, text) = match end {
        Some(end) => (end.span.end, format!("\n{line}")),
        None => (tokens.first().map_or(0, |first| first.span.start), format!("{line}\n\n")),
    };
    MissingImport {
        module,
        span: Span::new(at, at),
        text,
    }
}

/// What a standard module exports, read from its own source.
fn standard_items(path: &str) -> Vec<(String, String, CompletionItemKind)> {
    // Parsed once: completion asks for every standard module on each key press.
    static ITEMS: std::sync::OnceLock<HashMap<&'static str, Vec<(String, String, CompletionItemKind)>>> =
        std::sync::OnceLock::new();
    let items = ITEMS.get_or_init(|| {
        super::project::STANDARD_MODULES
            .iter()
            .filter_map(|(name, _)| {
                let program = super::project::standard_module(name)?;
                Some((*name, exported_items(&program)))
            })
            .collect()
    });
    path.strip_prefix("std::")
        .and_then(|name| items.get(name))
        .cloned()
        .unwrap_or_default()
}

fn analyzer_type(ty: &Type) -> String {
    display_type(ty)
}

fn symbol_match_rank(name: &str, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(3);
    }
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if name.contains(query) {
        return Some(2);
    }
    let mut remaining = query.chars();
    let mut expected = remaining.next()?;
    for character in name.chars() {
        if character == expected {
            match remaining.next() {
                Some(next) => expected = next,
                None => return Some(3),
            }
        }
    }
    None
}

fn import_names_conflict(
    program: &Program,
    import: &syntax::Import,
    binding: &syntax::ImportName,
    resulting_name: &str,
) -> bool {
    program.imports.iter().any(|other_import| {
        other_import.names.iter().any(|other_binding| {
            other_binding.local == resulting_name
                && !(std::ptr::eq(other_import, import) && std::ptr::eq(other_binding, binding))
        })
    })
}

fn function_body_scope(analysis: &Analysis, function: &Symbol) -> Option<Span> {
    let open = analysis.tokens.iter().position(|token| {
        token.text == "{"
            && function.full_span.start <= token.span.start
            && token.span.start < function.full_span.end
    })?;
    let close = matching_brace(&analysis.tokens, open)?;
    Some(Span::new(
        analysis.tokens[open].span.start,
        analysis.tokens[close].span.end,
    ))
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
        let mut at = index + 2;
        if let Some(ty) = parse_type_tokens(tokens, &mut at) {
            return Some(ty);
        }
        return after
            .get(1)
            .map(|token| primitive_or_named_type(&token.text));
    }
    let equals = after.iter().position(|token| token.text == "=")?;
    let waits = after.get(equals + 1)?.text == "await";
    let result = |ty: Type| if waits { super::check::awaited(&ty) } else { Some(ty) };
    let next = after.get(equals + 1 + usize::from(waits))?;
    // `let name = value.first(...).second(...);`
    let first = index + equals + 2 + usize::from(waits);
    let end = (first..tokens.len()).find(|at| tokens[*at].text == ";");
    if let (Some(workspace), Some(last)) = (workspace, end.map(|end| end - 1))
        && tokens[last].text == ")"
        && chain_start(tokens, last) == Some(first)
        && let Some(ty) = infer_receiver_type(workspace, module, last, next.span.start, 0)
        && !matches!(ty, Type::Generic(_))
    {
        return result(ty);
    }
    result(infer_expression_type(module, next, function, workspace)?)
}

fn infer_member_receiver_type(
    workspace: &WorkspaceIndex,
    module: &IndexedModule,
    receiver: &str,
    offset: usize,
) -> Option<Type> {
    let tokens = &module.analysis.tokens;
    let before = tokens.partition_point(|token| token.span.start < offset);
    if let Some(dot) = tokens[..before].iter().rposition(|token| token.text == ".") {
        if let Some(receiver_index) = dot.checked_sub(1) {
            if tokens[receiver_index].text == receiver {
                return infer_receiver_type(workspace, module, receiver_index, offset, 0);
            }
        }
    }
    infer_variable_type(module, receiver, offset, Some(workspace))
}

fn infer_receiver_type(
    workspace: &WorkspaceIndex,
    module: &IndexedModule,
    index: usize,
    offset: usize,
    depth: usize,
) -> Option<Type> {
    if depth > 24 {
        return None;
    }
    let tokens = &module.analysis.tokens;
    let token = tokens.get(index)?;
    if token.text == ")" {
        let open = opening_parenthesis(tokens, index)?;
        if tokens.get(open + 1)?.text == "await" {
            let ty = infer_receiver_type(workspace, module, index - 1, offset, depth + 1)?;
            return super::check::awaited(&ty);
        }
        // The result of a call: `name(...)`, `value.name(...)` or `module.name(...)`.
        let callee = opening_parenthesis(tokens, index)?.checked_sub(1)?;
        let name = &tokens[callee].text;
        if callee < 2 || tokens[callee - 1].text != "." {
            if let Some(ty) = WorkspaceIndex::type_before(module, callee) {
                let (owner, function, generic) = workspace.function_of_type(module, ty, name)?;
                let first = function.type_params.first().filter(|_| generic);
                let known = first.map(|first| (first.clone(), Type::Named(ty.to_owned())));
                return Some(workspace.result_of(module, owner, function, &[], known.into_iter().collect()));
            }
            let (owner, function) = workspace.function_named(module, name)?;
            if !function.type_params.is_empty() {
                return None;
            }
            return Some(workspace.seen_from(module, owner, &called_result(function)));
        }
        let namespace = &tokens[callee - 2].text;
        if let Some(import) =
            module.imports.iter().find(|import| import.namespace.as_ref() == Some(namespace))
        {
            let (owner, name) = workspace.offered(module, &import.path, name, 0)?;
            return Some(workspace.seen_from(module, owner, &called_result(function_in(owner, &name)?)));
        }
        let receiver = infer_receiver_type(workspace, module, callee - 2, offset, depth + 1)?;
        let (owner, function) = workspace.method(module, &receiver, name)?;
        return Some(workspace.result_of(module, owner, function, &[receiver], HashMap::new()));
    }
    if index >= 2 && tokens[index - 1].text == "." {
        let base_type = infer_receiver_type(workspace, module, index - 2, offset, depth + 1)?;
        return workspace.field_of(module, &base_type, &token.text);
    }
    if let Some(ty) = WorkspaceIndex::type_before(module, index) {
        let ty = Type::Named(ty.to_owned());
        let holds = workspace.field_of(module, &ty, &token.text)?;
        return Some(Type::Named(generics::applied(super::names::FIELD, &[ty, holds])));
    }
    infer_variable_type(module, &token.text, offset, Some(workspace))
}

/// Where a value such as `router().routes.first(1)` starts, given its last token.
fn chain_start(tokens: &[NameToken], last: usize) -> Option<usize> {
    let mut at = last;
    loop {
        if tokens[at].text == ")" {
            at = opening_parenthesis(tokens, at)?.checked_sub(1)?;
        }
        if at < 2 || tokens[at - 1].text != "." {
            return Some(at);
        }
        at -= 2;
    }
}

/// The `(` that the `)` at `close` belongs to.
fn opening_parenthesis(tokens: &[NameToken], close: usize) -> Option<usize> {
    let mut depth = 0;
    (0..=close).rev().find(|index| {
        match tokens[*index].text.as_str() {
            ")" => depth += 1,
            "(" => depth -= 1,
            _ => {}
        }
        depth == 0
    })
}

fn token_is_struct_literal_field(tokens: &[NameToken], index: usize) -> bool {
    tokens.get(index + 1).is_some_and(|token| token.text == ":")
        && struct_literal_type_before(tokens, index).is_some()
}

fn struct_literal_type_before(tokens: &[NameToken], index: usize) -> Option<(String, usize)> {
    for open in (0..index).rev().filter(|open| tokens[*open].text == "{") {
        let Some(close) = matching_brace(tokens, open) else {
            continue;
        };
        if close <= index || open == 0 {
            continue;
        }
        let type_index = open - 1;
        if is_identifier(&tokens[type_index].text) {
            return Some((
                tokens[type_index].text.clone(),
                tokens[type_index].span.start,
            ));
        }
    }
    None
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
    if token.text.starts_with('"') {
        return Some(Type::String);
    }
    if matches!(token.text.as_str(), "true" | "false") {
        return Some(Type::Bool);
    }
    if token
        .text
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        // The type that it ends with, as in `255u8`, or the one of a plain number.
        let hexadecimal = token.text.starts_with("0x");
        let suffix = syntax::NUMBER_TYPES
            .iter()
            .filter(|(_, ty)| !(hexadecimal && ty.is_float()))
            .find(|(name, _)| token.text.ends_with(name))
            .map(|(_, ty)| ty.clone());
        let plain = if token.text.contains('.') { Type::F64 } else { Type::I32 };
        return Some(suffix.unwrap_or(plain));
    }
    if token.text.starts_with('\'') {
        return Some(Type::Char);
    }
    if token.text == "[" {
        let element = tokens.get(index + 1)?;
        return Some(Type::List(Box::new(infer_expression_type(
            module, element, function, workspace,
        )?)));
    }
    if token.text == "{" {
        let key = tokens.get(index + 1)?;
        let colon = tokens.get(index + 2)?;
        let value = tokens.get(index + 3)?;
        if colon.text != ":" {
            return None;
        }
        return Some(Type::Map(
            Box::new(infer_expression_type(module, key, function, workspace)?),
            Box::new(infer_expression_type(module, value, function, workspace)?),
        ));
    }
    if token.text == "await" {
        let task = tokens.get(index + 1)?;
        return super::check::awaited(&infer_expression_type(module, task, function, workspace)?);
    }
    if token.text == "(" {
        let first = tokens.get(index + 1)?;
        return infer_expression_type(module, first, function, workspace);
    }
    if matches!(token.text.as_str(), "-" | "!") {
        let operand = tokens.get(index + 1)?;
        return infer_expression_type(module, operand, function, workspace);
    }
    if tokens.get(index + 1).is_some_and(|next| next.text == "{") {
        return Some(Type::Named(token.text.clone()));
    }
    let namespace_call = tokens.get(index + 1).is_some_and(|next| next.text == ".")
        && tokens.get(index + 3).is_some_and(|next| next.text == "(");
    if tokens.get(index + 1).is_some_and(|next| next.text == "(") || namespace_call {
        let (callee_name, namespace, open) = if namespace_call {
            (
                tokens.get(index + 2)?.text.as_str(),
                Some(token.text.as_str()),
                index + 3,
            )
        } else {
            (token.text.as_str(), None, index + 1)
        };
        let called_function = workspace
            .and_then(|workspace| workspace.function_for_name(&module.path, callee_name, namespace))
            .or_else(|| {
                module
                    .program
                    .as_ref()?
                    .functions
                    .iter()
                    .find(|candidate| candidate.name == callee_name)
                    .cloned()
            })?;
        if called_function.type_params.is_empty() {
            return Some(called_result(&called_function));
        }
        let Some(workspace) = workspace else {
            return Some(called_result(&called_function));
        };
        let mut actual_arguments = Vec::new();
        let mut argument_start = open + 1;
        let mut depth = 0isize;
        let mut cursor = argument_start;
        while cursor < tokens.len() {
            let text = tokens[cursor].text.as_str();
            if depth == 0 && matches!(text, ")" | ",") {
                if argument_start < cursor {
                    actual_arguments.push(argument_start);
                }
                if text == ")" {
                    break;
                }
                argument_start = cursor + 1;
            } else if matches!(text, "(" | "[" | "{") {
                depth += 1;
            } else if matches!(text, ")" | "]" | "}") {
                depth -= 1;
            }
            cursor += 1;
        }
        let mut substitutions = HashMap::new();
        for (parameter, argument_index) in called_function.params.iter().zip(actual_arguments) {
            let Some(argument) = tokens.get(argument_index) else {
                continue;
            };
            let Some(actual_type) =
                infer_expression_type(module, argument, function, Some(workspace))
            else {
                continue;
            };
            if !infer_generic_type(&parameter.ty, &actual_type, &mut substitutions) {
                return None;
            }
        }
        return Some(generics::substitute(
            &called_result(&called_function),
            &substitutions,
        ));
    }
    if tokens.get(index + 1).is_some_and(|next| next.text == ".") {
        let mut ty = function
            .params
            .iter()
            .find(|parameter| parameter.name == token.text)
            .map(|parameter| parameter.ty.clone())
            .or_else(|| infer_variable_type(module, &token.text, token.span.start, workspace))?;
        let mut member = index + 1;
        while tokens.get(member).is_some_and(|next| next.text == ".") {
            let name = tokens.get(member + 1)?;
            ty = workspace?.field_of(module, &ty, &name.text)?;
            member += 2;
        }
        return Some(ty);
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

fn infer_generic_type(
    pattern: &Type,
    actual: &Type,
    substitutions: &mut HashMap<String, Type>,
) -> bool {
    match (pattern, actual) {
        (Type::Named(pattern), Type::Named(actual)) => {
            match (generics::parts(pattern), generics::parts(actual)) {
                (Some((pattern, patterns)), Some((actual, actuals))) => {
                    pattern == actual
                        && patterns.len() == actuals.len()
                        && patterns
                            .iter()
                            .zip(&actuals)
                            .all(|(pattern, actual)| infer_generic_type(pattern, actual, substitutions))
                }
                _ => pattern == actual,
            }
        }
        (Type::Generic(name), actual) => {
            if let Some(existing) = substitutions.get(name) {
                existing == actual
            } else {
                substitutions.insert(name.clone(), actual.clone());
                true
            }
        }
        (Type::List(pattern), Type::List(actual)) | (Type::Task(pattern), Type::Task(actual)) => {
            infer_generic_type(pattern, actual, substitutions)
        }
        (Type::Map(pattern_key, pattern_value), Type::Map(actual_key, actual_value)) => {
            infer_generic_type(pattern_key, actual_key, substitutions)
                && infer_generic_type(pattern_value, actual_value, substitutions)
        }
        (Type::Tuple(patterns), Type::Tuple(actuals)) if patterns.len() == actuals.len() => {
            patterns
                .iter()
                .zip(actuals)
                .all(|(pattern, actual)| infer_generic_type(pattern, actual, substitutions))
        }
        (Type::Function(patterns, pattern_result), Type::Function(actuals, actual_result))
            if patterns.len() == actuals.len() =>
        {
            patterns
                .iter()
                .zip(actuals)
                .all(|(pattern, actual)| infer_generic_type(pattern, actual, substitutions))
                && infer_generic_type(pattern_result, actual_result, substitutions)
        }
        _ => pattern == actual,
    }
}

fn primitive_or_named_type(name: &str) -> Type {
    match name {
        name if Type::number(name).is_some() => Type::number(name).expect("checked"),
        "char" => Type::Char,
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
        let (Some(program), _) = syntax::parse_recovering(path, source) else {
            return index_partial(&tokens, source);
        };
        index_program(&program, &tokens, source)
    }

    /// The token under `offset`, preferring a name when the offset sits
    /// between a name and punctuation: the start of `H` in `[(H` is `H`, not
    /// `(`, and the end of `con` in `emit(con)` is `con`, not `)`.
    pub fn token_at(&self, offset: usize) -> Option<&NameToken> {
        let containing = self
            .tokens
            .iter()
            .find(|token| token.span.start <= offset && offset < token.span.end);
        let ending = self.tokens.iter().find(|token| token.span.end == offset);
        match (containing, ending) {
            (Some(containing), Some(ending))
                if !is_identifier(&containing.text) && is_identifier(&ending.text) =>
            {
                Some(ending)
            }
            (Some(containing), _) => Some(containing),
            (None, ending) => ending,
        }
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
            "const" if tokens.get(index + 2).is_some_and(|token| token.text == ":") => {
                let detail = format!("const {}", name.text);
                symbols.push(Symbol {
                    name: name.text.clone(),
                    detail: detail.clone(),
                    kind: SymbolKind::CONSTANT,
                    span: name.span,
                    full_span: name.span,
                });
                document_symbols.push(document_symbol(
                    name.text.clone(),
                    detail,
                    SymbolKind::CONSTANT,
                    name.span,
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
                    let detail = variant_detail(&enumeration.name, variant);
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

    for alias in &program.aliases {
        let detail = alias_detail(alias);
        symbols.push(Symbol {
            name: alias.name.clone(),
            detail: detail.clone(),
            kind: SymbolKind::INTERFACE,
            span: alias.span,
            full_span: alias.span,
        });
        document_symbols.push(document_symbol(
            alias.name.clone(),
            detail,
            SymbolKind::INTERFACE,
            alias.span,
            alias.span,
            Vec::new(),
        ));
    }

    for constant in &program.constants {
        let detail = constant_detail(constant);
        symbols.push(Symbol {
            name: constant.name.clone(),
            detail: detail.clone(),
            kind: SymbolKind::CONSTANT,
            span: constant.span,
            full_span: constant.span,
        });
        document_symbols.push(document_symbol(
            constant.name.clone(),
            detail,
            SymbolKind::CONSTANT,
            constant.span,
            constant.span,
            Vec::new(),
        ));
    }

    for function in &program.functions {
        if let Some(name_span) = name_after(tokens, "function", &function.name, function.span.start)
            .or_else(|| name_after(tokens, "fn", &function.name, function.span.start))
        {
            let full_span = function_span(tokens, function.span.start, source.len());
            let detail = function_detail(function);
            symbols.push(Symbol {
                name: function.name.rsplit("::").next().unwrap_or(&function.name).to_owned(),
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

/// What a call of the function gives.
fn called_result(function: &Function) -> Type {
    if function.asynchronous {
        Type::Task(Box::new(function.result.clone()))
    } else {
        function.result.clone()
    }
}

/// Where the function starts, by its `function` or `fn`, whose body holds `offset`.
pub fn enclosing_function(tokens: &[NameToken], offset: usize) -> Option<usize> {
    let text = |index: usize| tokens.get(index).map_or("", |token| token.text.as_str());
    let position = tokens.iter().position(|token| token.span.start >= offset)?;
    (0..position).rev().filter(|index| matches!(text(*index), "function" | "fn")).find_map(|keyword| {
        let open = (keyword + 1..position).find(|index| text(*index) == "(")?;
        let close = (open..position).find(|index| {
            text(*index) == ")" && opening_parenthesis(tokens, *index) == Some(open)
        })?;
        let mut at = close + 3;
        parse_type_tokens(tokens, &mut at)?;
        let holds = if text(at) == "{" {
            matching_brace(tokens, at).is_none_or(|end| position < end)
        } else {
            // `=> value`, up to the end of what it is a part of.
            let mut depth = 0isize;
            text(at) == "=" && (at..position).all(|index| {
                match text(index) {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth -= 1,
                    _ => {}
                }
                depth >= 0 && (depth > 0 || !matches!(text(index), "," | ";"))
            })
        };
        (at <= position && holds).then_some(tokens[keyword].span.start)
    })
}

pub fn function_detail(function: &Function) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| {
            let mutable = if parameter.mutable { "mut " } else { "" };
            format!("{mutable}{}: {}", parameter.name, display_type(&parameter.ty))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let external = match (function.external, function.asynchronous) {
        (true, _) => "external ",
        (_, true) => "async ",
        _ => "",
    };
    let generics = if function.type_params.is_empty() {
        String::new()
    } else {
        format!("<{}>", function.type_params.join(", "))
    };
    format!(
        "{external}function {}{}({params}) -> {}",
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
        ty if ty.scalar_name().is_some() => ty.scalar_name().unwrap_or_default().into(),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number has a name"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 => unreachable!("a number has a name"),
        Type::F32 | Type::F64 | Type::Char => unreachable!("a number has a name"),
        Type::Bool => "bool".into(),
        Type::Null => "null".into(),
        Type::String => "string".into(),
        Type::Bytes => "bytes".into(),
        Type::List(inner) => format!("list<{}>", display_type(inner)),
        Type::Task(inner) => format!("Task<{}>", display_type(inner)),
        Type::Map(key, value) => format!("map<{}, {}>", display_type(key), display_type(value)),
        Type::Tuple(elements) => format!(
            "tuple<{}>",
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
        Type::Named(name) | Type::Generic(name) => match generics::parts(name) {
            Some((base, arguments)) => {
                let arguments = arguments.iter().map(display_type).collect::<Vec<_>>().join(", ");
                format!("{base}<{arguments}>")
            }
            None => name.clone(),
        },
    }
}

fn name_after(tokens: &[NameToken], keyword: &str, name: &str, start: usize) -> Option<Span> {
    if let Some((ty, name)) = name.split_once("::") {
        let found = tokens.windows(5).find(|five| {
            five[0].span.start >= start
                && five.iter().map(|token| token.text.as_str()).eq([keyword, ty, ":", ":", name])
        });
        return found.map(|five| five[4].span);
    }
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
            let raw = syntax::opens_raw(result.iter().map(|token: &NameToken| token.text.as_str()));
            let mut escaped = false;
            let mut end = start + character.len_utf8();
            for (_, next) in chars.by_ref() {
                end += next.len_utf8();
                if escaped {
                    escaped = false;
                } else if next == '\\' && !raw {
                    escaped = true;
                } else if next == '"' {
                    break;
                }
            }
            result.push(NameToken {
                text: source[start..end].to_owned(),
                span: Span::new(start, end),
            });
            continue;
        }
        // A `char` such as `'a'`. One that is never closed ends with its line.
        if character == '\'' {
            let mut escaped = false;
            let mut end = start + character.len_utf8();
            while let Some((_, next)) = chars.peek().copied() {
                if next == '\n' {
                    break;
                }
                chars.next();
                end += next.len_utf8();
                if escaped {
                    escaped = false;
                } else if next == '\\' {
                    escaped = true;
                } else if next == '\'' {
                    break;
                }
            }
            result.push(NameToken {
                text: source[start..end].to_owned(),
                span: Span::new(start, end),
            });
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
        } else if character.is_ascii_digit() {
            let mut end = start + character.len_utf8();
            while let Some((index, next)) = chars.peek().copied() {
                if next.is_ascii_alphanumeric() || next == '_' || next == '.' {
                    chars.next();
                    end = index + next.len_utf8();
                } else {
                    break;
                }
            }
            result.push(NameToken {
                text: source[start..end].to_owned(),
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
        (
            "async",
            "function that others run beside",
            CompletionItemKind::KEYWORD,
        ),
        (
            "await",
            "result of an async function",
            CompletionItemKind::KEYWORD,
        ),
        (
            "external",
            "function provided by the host",
            CompletionItemKind::KEYWORD,
        ),
        ("struct", "struct declaration", CompletionItemKind::KEYWORD),
        ("enum", "enum declaration", CompletionItemKind::KEYWORD),
        ("type", "another name for a type", CompletionItemKind::KEYWORD),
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
        ("i8", "8-bit integer, -128 to 127", CompletionItemKind::TYPE_PARAMETER),
        ("i16", "16-bit integer, -32768 to 32767", CompletionItemKind::TYPE_PARAMETER),
        ("i32", "32-bit integer, the type of a plain whole number", CompletionItemKind::TYPE_PARAMETER),
        ("i64", "64-bit integer", CompletionItemKind::TYPE_PARAMETER),
        ("i128", "128-bit integer", CompletionItemKind::TYPE_PARAMETER),
        ("u8", "8-bit integer without a sign, 0 to 255", CompletionItemKind::TYPE_PARAMETER),
        ("u16", "16-bit integer without a sign, 0 to 65535", CompletionItemKind::TYPE_PARAMETER),
        ("u32", "32-bit integer without a sign", CompletionItemKind::TYPE_PARAMETER),
        ("u64", "64-bit integer without a sign", CompletionItemKind::TYPE_PARAMETER),
        ("u128", "128-bit integer without a sign", CompletionItemKind::TYPE_PARAMETER),
        ("f32", "32-bit floating-point number, single precision", CompletionItemKind::TYPE_PARAMETER),
        (
            "f64",
            "64-bit floating-point number, the type of a plain number with a point",
            CompletionItemKind::TYPE_PARAMETER,
        ),
        ("char", "one Unicode character, written 'a'", CompletionItemKind::TYPE_PARAMETER),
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
            "serialize",
            "serialize(value) -> string: write a value as JSON",
            CompletionItemKind::FUNCTION,
        ),
        (
            "deserialize",
            "let user: User = deserialize(text): make a value from JSON, or raise an error",
            CompletionItemKind::FUNCTION,
        ),
        (
            "raw",
            "raw(\"...\") -> string: a text where `\\`, `{` and `}` stand for themselves",
            CompletionItemKind::FUNCTION,
        ),
        (
            "panic",
            "raise a runtime error",
            CompletionItemKind::FUNCTION,
        ),
        (
            "map",
            "map(items, fn(item) -> U) -> list<U>: transform each item",
            CompletionItemKind::FUNCTION,
        ),
        (
            "filter",
            "filter(items, fn(item) -> bool) -> list: keep matching items",
            CompletionItemKind::FUNCTION,
        ),
        (
            "flat_map",
            "flat_map(items, fn(item) -> list<U>) -> list<U>: join the lists each item gives",
            CompletionItemKind::FUNCTION,
        ),
        (
            "range",
            "range(start, end) -> list<i32>: start up to, not including, end",
            CompletionItemKind::FUNCTION,
        ),
        (
            "contains",
            "contains(collection, item) -> bool",
            CompletionItemKind::FUNCTION,
        ),
        ("const", "top-level constant", CompletionItemKind::KEYWORD),
        ("export", "export a declaration", CompletionItemKind::KEYWORD),
        ("try", "handle errors", CompletionItemKind::KEYWORD),
        ("catch", "error handler", CompletionItemKind::KEYWORD),
    ]
    .into_iter()
    .map(|(label, detail, kind)| (label.to_owned(), detail.to_owned(), kind))
    .collect::<Vec<_>>();
    words.extend(super::project::STANDARD_MODULES.iter().map(|(name, detail)| {
        (format!("std::{name}"), (*detail).to_owned(), CompletionItemKind::MODULE)
    }));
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
    } else if kind == SymbolKind::CONSTANT {
        CompletionItemKind::CONSTANT
    } else if kind == SymbolKind::INTERFACE {
        CompletionItemKind::INTERFACE
    } else {
        CompletionItemKind::TEXT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_char_is_one_token() {
        let tokens = |source: &str| lex(source).into_iter().map(|token| token.text).collect::<Vec<_>>();
        assert_eq!(tokens("let a = 'x';"), ["let", "a", "=", "'x'", ";"]);
        assert_eq!(tokens(r#"['"', '\'', '#', '🔥'] # 'c"#), ["[", r#"'"'"#, ",", r"'\''", ",", "'#'", ",", "'🔥'", "]"]);
        assert_eq!(tokens("let a = 'x\nlet b = 1;"), ["let", "a", "=", "'x", "let", "b", "=", "1", ";"]);
        assert!(completion_words(&Analysis::new(Path::new("main.xen"), "")).iter().any(|word| word.0 == "u128"));
        assert!(completion_words(&Analysis::new(Path::new("main.xen"), "")).iter().all(|word| word.0 != "float"));
    }

    #[test]
    fn a_raw_text_ends_at_the_next_quote() {
        let tokens = |source: &str| lex(source).into_iter().map(|token| token.text).collect::<Vec<_>>();
        assert_eq!(tokens(r#"raw("\d\") + a"#)[2..], [r#""\d\""#, ")", "+", "a"]);
        assert_eq!(tokens(r#"Rule { code: raw("a\") }"#)[6..], [r#""a\""#, ")", "}"]);
        assert_eq!(tokens(r#"Html::raw("a\"b") + a"#)[5..], [r#""a\"b""#, ")", "+", "a"]);
        assert!(completion_words(&Analysis::new(Path::new("main.xen"), "")).iter().any(|word| word.0 == "std::regex"));
        assert!(completion_words(&Analysis::new(Path::new("main.xen"), "")).iter().any(|word| word.0 == "raw"));
    }

    #[test]
    fn indexes_declarations_and_local_bindings() {
        let source = "struct User { name: string }\nfunction greet(user: User) -> string { let message = user.name; return message; }";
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
        let source = "function main() -> i32 { let value = 1; echo(value); if (true) { let value = 2; echo(value); } return value; }";
        let analysis = Analysis::new(Path::new("main.xen"), source);
        let declarations = analysis
            .symbols
            .iter()
            .filter(|symbol| symbol.name == "value")
            .collect::<Vec<_>>();
        assert_eq!(declarations.len(), 2);
        let first_refs = analysis.references_to(declarations[0]);
        let second_refs = analysis.references_to(declarations[1]);
        let inner_call = source.find("if (true)").unwrap_or_default();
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
        let main_source = "grab { transform as convert } from \"helper\";\nfunction main() -> i32 { return convert(1i64); }";
        let helper_source = "export function transform(value: i64) -> i64 { return value; }";
        let unrelated_source = "export function convert(value: i64) -> i64 { return value; }";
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
        let source = "struct User { name: string }\nfunction make_user() -> User { return User { name: \"Ada\" }; }\nfunction main() -> i32 { let first = User { name: \"Ada\" }; let second = make_user(); echo(first.name); echo(second.name); return 0; }";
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

    /// Each standard module parses, is offered by name, and offers what it exports.
    #[test]
    fn standard_modules_are_known_to_editors() {
        for (name, _) in crate::native::project::STANDARD_MODULES {
            let items = standard_items(&format!("std::{name}"));
            assert!(!items.is_empty(), "std::{name}");
        }
        let text = standard_items("std::text");
        let split = text.iter().find(|item| item.0 == "split").unwrap();
        assert_eq!(split.1, "function split(text: string, separator: string) -> list<string>");
        assert!(standard_items("std::nothing").is_empty());
    }

    /// A config module in the shape OsXLand uses: anonymous struct literals,
    /// bare variants, constants and a closure building a list.
    fn config_workspace() -> (tempfile::TempDir, PathBuf, String, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main.xen");
        let library = root.path().join("lib.xen");
        let library_source = "export enum Direction { Left, Right }\nexport enum Mod { Super, Shift }\nexport enum Action { Focus(Direction), Workspace(i32) }\nexport struct General { gaps_in: i32 = 8, gaps_out: i32 = 8 }\nexport struct Bind { mods: list<Mod>, key: string, action: Action }\nexport struct Config { general: General, binds: list<Bind> }\nexport function emit(config: Config) -> i32 { return 0; }\nexport const GAP: i32 = 4;";
        let main_source = "grab { Config, Bind, Direction, emit, GAP } from \"lib\";\nconst TERMINAL: string = \"Ghostty\";\nfunction main() -> i32 {\n    let sides: list<tuple<string, Direction>> = [(\"h\", Left), (\"l\", Right)];\n    echo(\"{TERMINAL}\");\n    return emit(Config {\n        general: { gaps_in: GAP, gaps_out: 10 },\n        binds: sides.flat_map(fn(side: tuple<string, Direction>) -> list<Bind> => [\n            { mods: [Super], key: side[0], action: Focus(side[1]) },\n        ]),\n    });\n}\n";
        std::fs::write(&main, main_source).unwrap();
        std::fs::write(&library, library_source).unwrap();
        (root, main, main_source.to_owned(), library)
    }

    #[test]
    fn anonymous_struct_literals_offer_and_resolve_their_fields() {
        let (root, main, source, library) = config_workspace();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let after_first = source.find("gaps_out: 10").unwrap();
        let fields = index.literal_fields(&main, after_first).unwrap();
        assert_eq!(fields.iter().map(|field| field.0.as_str()).collect::<Vec<_>>(), ["gaps_out", SPREAD]);
        let after_key = source.find("action: Focus").unwrap();
        let fields = index.literal_fields(&main, after_key).unwrap();
        assert_eq!(fields.iter().map(|field| field.0.as_str()).collect::<Vec<_>>(), ["action"]);
        let id = index.symbol_at(&main, source.find("gaps_in").unwrap()).unwrap();
        let (owner, symbol) = index.definition(&id).unwrap();
        assert_eq!((owner.path.clone(), symbol.detail.as_str()), (canonical_or_original(&library), "gaps_in: i32"));
    }

    #[test]
    fn bare_variants_take_their_enum_from_where_they_stand() {
        let (root, main, source, _) = config_workspace();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let detail = |needle: &str, skip: usize| {
            let id = index.symbol_at(&main, source.find(needle).unwrap() + skip).unwrap();
            index.definition(&id).unwrap().1.detail.clone()
        };
        assert_eq!(detail("Left)", 0), "Direction::Left");
        assert_eq!(detail("[Super]", 1), "Mod::Super");
        assert_eq!(detail("Focus(side", 0), "Action::Focus(Direction)");
        let variants = |needle: &str| {
            index
                .expected_variants(&main, source.find(needle).unwrap() + needle.len())
                .into_iter()
                .map(|variant| variant.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(variants("{ mods: ["), ["Super", "Shift"]);
        assert_eq!(variants("action: "), ["Focus", "Workspace"]);
        assert_eq!(variants("(\"h\", "), ["Left", "Right"]);
        assert!(index.in_literal_value(&main, source.find("Focus(side").unwrap()));
    }

    #[test]
    fn constants_are_symbols_across_modules_and_in_interpolations() {
        let (root, main, source, library) = config_workspace();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let id = index.symbol_named(&main, "TERMINAL", source.find("{TERMINAL}").unwrap()).unwrap();
        assert_eq!(index.definition(&id).unwrap().1.detail, "const TERMINAL: string");
        let id = index.symbol_at(&main, source.find("GAP,").unwrap()).unwrap();
        let (owner, symbol) = index.definition(&id).unwrap();
        assert_eq!((owner.path.clone(), symbol.detail.as_str()), (canonical_or_original(&library), "const GAP: i32"));
        let methods = index.completion_symbols(&main, Some("sides"), source.find("sides.flat_map").unwrap() + 6);
        assert!(methods.iter().any(|method| method.0 == "flat_map"));
    }

    #[test]
    fn an_unfinished_buffer_still_completes_from_its_imports() {
        let (root, main, _, _) = config_workspace();
        let mut index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let source = "grab { Config, Bind, emit } from \"lib\"\nfunction binds() -> list<Bind> {\n    return [{ mods: [Super, ], k\n";
        index.upsert(main.clone(), source.to_owned());
        assert!(index.modules[&canonical_or_original(&main)].program.is_none());
        let variants = index.expected_variants(&main, source.find("Super, ").unwrap() + 7);
        assert_eq!(variants.into_iter().map(|variant| variant.0).collect::<Vec<_>>(), ["Super", "Shift"]);
        let fields = index.literal_fields(&main, source.len() - 2).unwrap();
        assert_eq!(fields.into_iter().map(|field| field.0).collect::<Vec<_>>(), ["key", "action"]);
    }

    #[test]
    fn a_name_right_after_a_bracket_is_the_token_under_the_cursor() {
        let analysis = Analysis::new(Path::new("main.xen"), "let pairs = [(left, right)];");
        let offset = "let pairs = [(".len();
        assert_eq!(analysis.token_at(offset).unwrap().text, "left");
        assert_eq!(analysis.token_at(offset - 1).unwrap().text, "(");
        let end_of_left = offset + "left".len();
        assert_eq!(analysis.token_at(end_of_left).unwrap().text, "left");
    }

    #[test]
    fn workspace_type_inference_follows_imported_function_results() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main.xen");
        let helper = root.path().join("helper.xen");
        let main_source = "grab { User, make_user } from \"helper\";\nfunction main() -> i32 { let user = make_user(); echo(user.name); return 0i32; }";
        let helper_source = "export struct User { name: string }\nexport function make_user() -> User { return User { name: \"Ada\" }; }";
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

    #[test]
    fn workspace_type_inference_substitutes_imported_generic_results() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main.xen");
        let helper = root.path().join("helper.xen");
        let main_source = "grab { User, identity, choose } from \"helper\";\nfunction main() -> i32 { let original = User { name: \"Ada\" }; let copy = identity(original); let nested = identity(identity(original)); let numbers = identity([1i64, 2i64]); let invalid = choose(1i64, \"text\"); echo(copy.name); echo(nested.name); return 0i32; }";
        let helper_source = "export struct User { name: string }\nexport function identity<T>(value: T) -> T { return value; }\nexport function choose<T>(left: T, right: T) -> T { return left; }";
        std::fs::write(&main, main_source).unwrap();
        std::fs::write(&helper, helper_source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let use_offset = main_source.find("copy.name").unwrap();
        assert_eq!(
            index.member_type(&main, "copy", use_offset),
            Some(Type::Named("User".into()))
        );
        assert!(
            index
                .completion_symbols(&main, Some("copy"), use_offset)
                .iter()
                .any(|(name, _, _)| name == "name")
        );
        assert_eq!(
            index.member_type(&main, "numbers", use_offset),
            Some(Type::List(Box::new(Type::I64)))
        );
        assert_eq!(
            index.member_type(&main, "nested", use_offset),
            Some(Type::Named("User".into()))
        );
        assert_eq!(index.member_type(&main, "invalid", use_offset), None);
    }

    #[test]
    fn workspace_symbol_search_ranks_prefixes_and_includes_enum_variants() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.xen");
        let source = "export struct UserRecord { name: string }\nexport enum State { Ready, Failed }\nexport function use_record() -> i32 { return 0i32; }";
        std::fs::write(&path, source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let symbols = index.workspace_symbols("userR");
        assert_eq!(
            symbols.first().map(|symbol| symbol.name.as_str()),
            Some("UserRecord")
        );
        assert!(
            index
                .workspace_symbols("ur")
                .iter()
                .any(|symbol| symbol.name == "UserRecord")
        );
        assert!(index.workspace_symbols("ready").iter().any(|symbol| {
            symbol.name == "Ready" && symbol.container_name.as_deref() == Some("State")
        }));
    }

    #[test]
    fn rename_conflicts_are_detected_in_local_and_module_scopes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.xen");
        let source = "function alpha() -> i32 { let count = 1i32; let total = 2i32; return count; }\nfunction beta() -> i32 { return 0i32; }";
        std::fs::write(&path, source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());
        let local_id = index
            .symbol_at(&path, source.find("count").unwrap())
            .unwrap();
        assert!(index.rename_conflict(&local_id, "total").is_some());
        assert!(index.rename_conflict(&local_id, "amount").is_none());
        let function_id = index
            .symbol_at(&path, source.find("alpha").unwrap())
            .unwrap();
        assert!(index.rename_conflict(&function_id, "beta").is_some());
    }

    #[test]
    fn dependencies_outside_the_workspace_resolve_like_a_build() {
        // OsXLand's layout: the editor's workspace is the config folder, and
        // the osxland library it depends on is installed somewhere else.
        let directory = tempfile::tempdir().unwrap();
        let library = directory.path().join("Application Support/osxland");
        std::fs::create_dir_all(library.join("src")).unwrap();
        std::fs::write(library.join("xenith.toml"), "[package]\nname = \"osxland\"\n").unwrap();
        std::fs::write(
            library.join("src/lib.xen"),
            "export function gaps(value: i32) -> i32 { return value; }\n",
        )
        .unwrap();
        let config = directory.path().join("config");
        std::fs::create_dir_all(config.join("src")).unwrap();
        std::fs::write(
            config.join("xenith.toml"),
            format!(
                "[package]\nname = \"config\"\n\n[dependencies]\nosxland = {{ path = \"{}\" }}\n",
                library.display()
            ),
        )
        .unwrap();
        let main = config.join("src/main.xen");
        let source = "grab { gaps } from \"osxland\";\nfunction main() -> i32 { return gaps(4i32); }\n";
        std::fs::write(&main, source).unwrap();

        let index = WorkspaceIndex::from_roots(&[config.clone()], &HashMap::new());
        let id = index
            .symbol_at(&main, source.rfind("gaps").unwrap())
            .expect("the imported call resolves to a symbol");
        let (module, symbol) = index.definition(&id).expect("its definition is indexed");
        assert_eq!(module.path, library.join("src/lib.xen").canonicalize().unwrap());
        assert_eq!(symbol.name, "gaps");
    }

    #[test]
    fn fields_resolve_in_struct_literals_and_chained_accesses() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("main.xen");
        let source = "struct Address { city: string }\nstruct User { address: Address }\nfunction main() -> i32 { let user = User { address: Address { city: \"Accra\" } }; echo(user.address.city); return 0i32; }";
        std::fs::write(&path, source).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_path_buf()], &HashMap::new());

        let city_declaration = source.find("city: string").unwrap();
        let city_id = index.symbol_at(&path, city_declaration).unwrap();
        assert_eq!(index.references(&city_id).len(), 3);

        let use_offset = source.find("user.address.city").unwrap();
        assert_eq!(
            index.member_type(&path, "user", use_offset),
            Some(Type::Named("User".into()))
        );
        let completion_offset = source.find("user.address.").unwrap() + "user.address.".len();
        let city_items = index.completion_symbols(&path, Some("address"), completion_offset);
        assert!(city_items.iter().any(|(name, _, _)| name == "city"));
    }

    /// A package `web` that offers what its files declare through `lib.xen`, and a program.
    fn web_program(main: &str) -> (tempfile::TempDir, PathBuf, WorkspaceIndex) {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("web/xenith.toml", "[package]\nname = \"web\"\n");
        write("web/src/lib.xen", "grab { Request, query } from \"request\";\ngrab { Router, router, add } from \"router\";\n");
        write("web/src/request.xen", "export struct Request {\n    path: string\n}\nexport function query(request: Request, name: string) -> string { return name; }\nfunction secret(request: Request) -> i32 { return 1; }\n");
        write("web/src/router.xen", "grab { Request } from \"request\";\nexport struct Router {\n    last: Request\n}\nexport function router() -> Router { return Router { last: Request { path: \"\" } }; }\nexport function add(router: Router, path: string) -> Router { return router; }\n");
        write("app/xenith.toml", "[package]\nname = \"app\"\n[dependencies]\nweb = { path = \"../web\" }\n");
        write("app/src/rows.xen", "export struct Rows {\n    size: i32\n}\nexport function query(rows: Rows, name: string) -> i32 { return 1; }\n");
        write("app/src/main.xen", main);
        let path = root.path().join("app/src/main.xen");
        let index = WorkspaceIndex::from_roots(&[root.path().join("app")], &HashMap::new());
        (root, path, index)
    }

    #[test]
    fn methods_are_found_by_the_type_before_the_dot() {
        let main = "grab { router, Request } from \"web\";\ngrab { Rows } from \"rows\";\nfunction run(request: Request, rows: Rows) -> null {\n    let app = router().add(\"/\");\n    request.query(\"a\");\n    rows.query(\"b\");\n    app.add(\"/b\").last.query(\"c\");\n    echo(app.last.path);\n    return null;\n}\n";
        let (_root, path, index) = web_program(main);
        let module_of = |text: &str| {
            let offset = main.find(text).unwrap() + text.rfind('.').unwrap() + 1;
            let id = index.symbol_at(&path, offset)?;
            let (module, symbol) = index.definition(&id)?;
            assert_eq!(symbol.kind, SymbolKind::FUNCTION);
            Some(module.path.file_stem()?.to_str()?.to_owned())
        };
        assert_eq!(module_of("request.query").as_deref(), Some("request"));
        assert_eq!(module_of("rows.query").as_deref(), Some("rows"));
        assert_eq!(module_of("router().add").as_deref(), Some("router"));
        assert_eq!(module_of("last.query").as_deref(), Some("request"));

        let names = |receiver: &str, before: &str| -> Vec<String> {
            let offset = main.find(before).unwrap() + before.len();
            let items = index.completion_symbols(&path, Some(receiver), offset);
            items.into_iter().map(|(name, _, _)| name).collect()
        };
        assert_eq!(names("request", "request."), ["path", "query", "run"]);
        assert_eq!(names("app", "echo(app."), ["last", "add"]);
    }

    #[test]
    fn members_of_a_type_are_known() {
        let orm = "export type Key<T> = T;\nexport type BelongsTo<T> = T::Key;\nexport struct Select<T> {\n    limit: i32\n}\nexport struct Condition<T> {\n    sql: string\n}\nexport function find<T>() -> Select<T> { return Select<T> { limit: 1 }; }\nexport function filter<T>(query: Select<T>, condition: Condition<T>) -> Select<T> { return query; }\nexport function eq<T, V>(field: Field<T, V>, value: V) -> Condition<T> { return Condition<T> { sql: field.name }; }\nexport async function all<T>(query: Select<T>) -> list<T> { return []; }\n";
        let main = "grab { Key, BelongsTo } from \"orm\";\ngrab { Uuid } from \"std::uuid\";\nstruct User {\n    id: Key<i64>,\n    name: string\n}\nstruct Post {\n    user_id: BelongsTo<User>\n}\nfunction User::new(name: string) -> User { return User { id: 1, name: name }; }\nfunction main() -> i32 {\n    let query = User::find().filter(User::name.eq(\"Ama\"));\n    User::new(\"Ama\").name.len();\n    let post = Post { user_id: 1 };\n    echo(post.user_id);\n    return 0;\n}\n";
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
        fs::create_dir_all(root.path().join("src")).unwrap();
        fs::write(root.path().join("src/orm.xen"), orm).unwrap();
        let path = root.path().join("src/main.xen");
        fs::write(&path, main).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_owned()], &HashMap::new());

        let declared = |text: &str| {
            let offset = main.find(text).unwrap() + text.rfind([':', '.']).unwrap() + 1;
            let id = index.symbol_at(&path, offset).unwrap_or_else(|| panic!("{text}"));
            index.definition(&id).unwrap().1.detail.clone()
        };
        assert!(declared("User::find").starts_with("function find<T>("));
        assert!(declared("find().filter").starts_with("function filter<T>("));
        assert!(declared("name.eq").starts_with("function eq<T, V>("));
        assert_eq!(declared("(User::name"), "name: string");
        assert_eq!(declared("    User::new"), "function User::new(name: string) -> User");
        assert_eq!(declared("(\"Ama\").name"), "name: string");

        let members = index.type_members(&path, "User");
        let names: Vec<_> = members.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(names, ["find", "id", "name", "new"]);
        assert_eq!(members[1].1, "Field<User, i64>");
        let members = index.type_members(&path, "Uuid");
        let names: Vec<_> = members.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(names, ["from_text", "new", "to_text"]);
        let offered = |receiver: &str, before: &str| -> Vec<(String, String)> {
            let offset = main.find(before).unwrap() + before.len();
            let items = index.completion_symbols(&path, Some(receiver), offset);
            items.into_iter().map(|(name, detail, _)| (name, detail)).collect()
        };
        let query: Vec<_> = offered(")", "User::find().").into_iter().map(|(name, _)| name).collect();
        assert_eq!(query, ["limit", "all", "filter"]);
        assert_eq!(offered("post", "echo(post.")[0], ("user_id".to_owned(), "i64".to_owned()));
        assert!(index.completion_symbols(&path, None, main.len()).iter().all(|(name, _, _)| name != "new"));
    }

    #[test]
    fn values_for_fields_offer_the_fields() {
        let library = "grab { Fields } from \"std::types\";\nexport type Rules<T> = Fields<T, i32>;\nexport function validate<T>(data: T, rules: Rules<T>) -> T { return data; }\n";
        let main = "grab { validate, Rules } from \"lib\";\nstruct User {\n    name: string,\n    email: string = \"\"\n}\nfunction User::rules() -> Rules<User> {\n    return { name: 1, email: 2 };\n}\nfunction main() -> i32 {\n    let data: User = User { name: \"a\" };\n    let right = data.validate({ email: 3 });\n    return 0;\n}\n";
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("lib.xen"), library).unwrap();
        let path = root.path().join("main.xen");
        fs::write(&path, main).unwrap();
        let index = WorkspaceIndex::from_roots(&[root.path().to_owned()], &HashMap::new());

        let offered = |before: &str| -> Vec<String> {
            let offset = main.find(before).unwrap() + before.len();
            let fields = index.literal_fields(&path, offset).unwrap_or_else(|| panic!("{before}"));
            fields.into_iter().map(|field| field.0).collect()
        };
        assert_eq!(offered("name: 1, "), ["email"]);
        assert_eq!(offered("validate({ "), ["name", "email"]);
        let id = index.symbol_at(&path, main.find("email: 3").unwrap()).unwrap();
        assert_eq!(index.definition(&id).unwrap().1.detail, "email: string");
    }

    #[test]
    fn await_gives_the_type_of_the_result() {
        let main = "struct User {\n    name: string\n}\nasync function load(id: i32) -> User { return User { name: \"a\" }; }\nasync function main() -> i32 {\n    let user = await load(1);\n    let task = load(2);\n    let later = await task;\n    echo(user.name);\n    echo(later.name);\n    echo((await task).name);\n    echo(task.name);\n    return 0;\n}\n";
        let (_root, path, index) = web_program(main);
        let offers_name = |receiver: &str, before: &str| {
            let offset = main.find(before).unwrap() + before.len();
            let items = index.completion_symbols(&path, Some(receiver), offset);
            items.iter().any(|(name, _, _)| name == "name")
        };
        assert!(offers_name("user", "echo(user."));
        assert!(offers_name("later", "echo(later."));
        assert!(offers_name(")", "echo((await task)."));
        assert!(!offers_name("task", "echo(task."));

        let load = index.modules[&canonical_or_original(&path)].program.as_ref().unwrap();
        let load = load.functions.iter().find(|function| function.name == "load").unwrap();
        assert_eq!(function_detail(load), "async function load(id: i32) -> User");
    }

    #[test]
    fn a_name_that_is_not_imported_can_be() {
        let main = "# A program.\ngrab { Request } from \"web\";\n\nfunction main() -> i32 { return 0; }\n";
        let (_root, path, index) = web_program(main);
        let fixed = |name: &str| -> Vec<String> {
            index
                .missing_imports(&path, name)
                .into_iter()
                .map(|import| {
                    let mut text = main.to_owned();
                    text.insert_str(import.span.start, &import.text);
                    text.lines().skip(1).take_while(|line| !line.is_empty()).collect::<Vec<_>>().join("|")
                })
                .collect()
        };
        assert_eq!(
            fixed("router"),
            [
                "grab { Request, router } from \"web\";",
                "grab { Request } from \"web\";|grab { router } from \"web/router\";",
            ]
        );
        assert_eq!(
            fixed("Rows"),
            ["grab { Request } from \"web\";|grab { Rows } from \"rows\";"]
        );
        assert_eq!(fixed("split").len(), 1);
        assert!(fixed("split")[0].ends_with("grab { split } from \"std::text\";"));
        assert!(fixed("secret").is_empty());
    }
    /// The text after choosing a suggestion, with `word` as the range of the word that
    /// was being typed.
    fn chosen(source: &str, word: std::ops::Range<usize>, suggestion: &Suggestion) -> String {
        let (span, text) = suggestion
            .replace
            .clone()
            .unwrap_or((Span::new(word.start, word.end), suggestion.label.clone()));
        let mut edits = vec![(span, text)];
        edits.extend(suggestion.import.clone());
        edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        let mut text = source.to_owned();
        for (span, new) in edits {
            text.replace_range(span.start..span.end, &new);
        }
        text
    }

    #[test]
    fn a_name_being_typed_comes_with_its_import() {
        let main = "grab { Request } from \"web\";\n\nfunction main() -> i32 {\n    let app = rou;\n    return 0;\n}\n";
        let (_root, path, index) = web_program(main);
        let word = main.find("rou").unwrap()..main.find("rou").unwrap() + 3;
        let offered = index.importable(&path, "rou");
        // Once, from the package itself, and not again from the file that declares it. The
        // type whose name starts with the same letters in another case comes after it.
        assert_eq!(
            offered.iter().map(|item| (item.label.as_str(), item.module.as_str())).collect::<Vec<_>>(),
            [("router", "web"), ("Router", "web")]
        );
        assert!(chosen(main, word, &offered[0]).starts_with(
            "grab { Request, router } from \"web\";\n\nfunction main() -> i32 {\n    let app = router;"
        ));

        let types: Vec<_> = index.importable(&path, "Ro").into_iter().map(|item| (item.label, item.module)).collect();
        assert_eq!(
            types,
            [
                ("Router".to_owned(), "web".to_owned()),
                ("Rows".to_owned(), "rows".to_owned()),
                ("row".to_owned(), "std::db".to_owned()),
                ("rollback".to_owned(), "std::db".to_owned()),
                ("router".to_owned(), "web".to_owned())
            ]
        );
        let lower: Vec<_> = index.importable(&path, "rows").into_iter().map(|item| item.label).collect();
        assert_eq!(lower, ["Rows"]);
        let split = index.importable(&path, "spli");
        assert!(split.iter().any(|item| item.module == "std::text"));
        assert!(split[0].import.as_ref().unwrap().1.ends_with("grab { split } from \"std::text\";"));

        assert!(index.importable(&path, "Requ").iter().all(|item| item.label != "Request"));
        assert!(index.importable(&path, "secr").is_empty());
        assert!(index.importable(&path, "").is_empty());
    }

    #[test]
    fn a_grab_statement_offers_names_and_modules() {
        let rest = "\nfunction main() -> i32 { return 0; }\n";
        let offered = |grab: &str| {
            let offset = grab.find('|').unwrap();
            let main = format!("{}{rest}", grab.replace('|', ""));
            let (_root, path, index) = web_program(&main);
            let start = main[..offset].rfind(|character: char| !character.is_alphanumeric()).map_or(0, |at| at + 1);
            let suggestions = index.import_suggestions(&path, offset);
            (main, start..offset, suggestions)
        };
        let labels = |suggestions: &Option<Vec<Suggestion>>| {
            suggestions.as_ref().unwrap().iter().map(|item| item.label.clone()).collect::<Vec<_>>()
        };

        // The names of the module, without those already listed.
        let (_, _, names) = offered("grab { Request, | } from \"web\";");
        assert_eq!(labels(&names), ["query", "Router", "router", "add"]);
        let (_, _, names) = offered("grab { Request, ro| } from \"web\";");
        assert_eq!(labels(&names), ["router", "Router"]);
        let (_, _, alias) = offered("grab { Request as R| } from \"web\";");
        assert!(alias.unwrap().is_empty());

        // Without a module, a name writes the rest of the statement.
        let (main, word, names) = offered("grab { Rou| }");
        let names = names.unwrap();
        assert_eq!(names.iter().map(|item| item.label.as_str()).collect::<Vec<_>>(), ["Router", "router"]);
        assert!(chosen(&main, word, &names[0]).starts_with("grab { Router } from \"web\";\n"));
        let (main, word, names) = offered("grab { Rou|");
        assert!(chosen(&main, word, &names.unwrap()[0]).starts_with("grab { Router } from \"web\";\n"));
        let (main, word, names) = offered("grab { Rou| } from");
        assert!(chosen(&main, word, &names.unwrap()[0]).starts_with("grab { Router } from \"web\";\n"));
        // Only the modules that also have the names already there.
        let (_, _, names) = offered("grab { Rows, qu| }");
        let names = names.unwrap();
        assert_eq!(names.iter().map(|item| item.module.as_str()).collect::<Vec<_>>(), ["rows"]);

        // The modules, with those that have the listed names first.
        let (main, word, modules) = offered("grab { Rows } from \"|\";");
        let modules = modules.unwrap();
        let first: Vec<_> = modules.iter().filter(|item| item.first).map(|item| item.label.as_str()).collect();
        assert_eq!(first, ["rows"]);
        for module in ["web", "web/router", "web/request", "std::text"] {
            assert!(modules.iter().any(|item| item.label == module), "{module}");
        }
        assert!(!modules.iter().any(|item| item.label == "main"));
        let rows = modules.iter().find(|item| item.label == "rows").unwrap();
        assert!(chosen(&main, word, rows).starts_with("grab { Rows } from \"rows\";\n"));
        let (main, word, modules) = offered("grab { split } from \"std::te|");
        let modules = modules.unwrap();
        assert_eq!(labels(&Some(modules.clone())), ["std::text"]);
        assert!(chosen(&main, word, &modules[0]).starts_with("grab { split } from \"std::text\"\n"));
        let (main, word, modules) = offered("grab { router } from |");
        let web = modules.unwrap().into_iter().find(|item| item.label == "web").unwrap();
        assert!(web.first);
        assert!(chosen(&main, word, &web).starts_with("grab { router } from \"web\"\n"));

        let (_, _, keyword) = offered("grab { router } fr|");
        assert_eq!(labels(&keyword), ["from"]);

        // Past the statement, it is no longer asked.
        let (_, _, after) = offered("grab { router } from \"web\";\nfunction other() -> i32 { return ro|; }");
        assert!(after.is_none());
        let (_, _, after) = offered("grab { router } from \"web\"\nfunction other() -> i32 { return ro|; }");
        assert!(after.is_none());
    }
}
