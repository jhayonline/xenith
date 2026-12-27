use super::{
    NativeError,
    syntax::{self, Diagnostic, Enum, Expr, Function, Program, Stmt, Struct, Type},
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub main_path: PathBuf,
    pub target_dir: PathBuf,
}

pub fn load_program(main_path: &Path) -> Result<(Program, Vec<PathBuf>), NativeError> {
    load_program_inner(main_path, &HashMap::new())
}

/// Load a project while using the editor's current buffer for its entry file.
/// Imported modules continue to come from disk, so unsaved edits are checked
/// against the same project graph used by the command-line compiler.
pub fn load_program_with_source(
    main_path: &Path,
    main_source: &str,
) -> Result<(Program, Vec<PathBuf>), NativeError> {
    load_program_with_sources(
        main_path,
        &HashMap::from([(main_path.to_path_buf(), main_source.to_owned())]),
    )
}

/// Load a project using unsaved editor buffers for any modules present in the
/// override map. Keys may be absolute paths; they are canonicalized when
/// modules are loaded.
pub fn load_program_with_sources(
    main_path: &Path,
    source_overrides: &HashMap<PathBuf, String>,
) -> Result<(Program, Vec<PathBuf>), NativeError> {
    load_program_inner(main_path, source_overrides)
}

fn load_program_inner(
    main_path: &Path,
    source_overrides: &HashMap<PathBuf, String>,
) -> Result<(Program, Vec<PathBuf>), NativeError> {
    let normalized_overrides: HashMap<_, _> = source_overrides
        .iter()
        .map(|(path, source)| {
            (
                path.canonicalize().unwrap_or_else(|_| path.clone()),
                source.clone(),
            )
        })
        .collect();
    let source_overrides = &normalized_overrides;
    if !main_path.is_file() && !source_overrides.contains_key(main_path) {
        return Err(NativeError::NotImplemented("missing src/main.xen".into()));
    }
    let mut visiting = HashSet::new();
    let mut loaded = HashSet::new();
    let mut cache = HashMap::new();
    let mut stack = Vec::new();
    let mut paths = Vec::new();
    let program = load_module(
        main_path,
        true,
        &mut visiting,
        &mut loaded,
        &mut cache,
        &mut stack,
        &mut paths,
        source_overrides,
    )?;
    Ok((program, paths))
}

/// Find the module an import names, as seen from the file that imports it.
///
/// An import whose first segment is declared under `[dependencies]` in the
/// importing file's own `xenith.toml` comes from that package: `"name"` is its
/// `src/lib.xen` and `"name/part"` its `src/part.xen`. Any other import is a
/// file next to the importer, as before. Each file resolves against the
/// manifest of the package it lives in, so a library's own dependencies and
/// relative imports keep working wherever it is installed.
///
/// The compiler and xenith-analyzer both resolve imports here, so editor
/// features always see the modules a build would load. `std::` imports are the
/// caller's to handle.
pub fn resolve_import(from: &Path, import_path: &str) -> Result<PathBuf, String> {
    let directory = from.parent().unwrap_or(Path::new("."));
    let local = directory.join(import_path).with_extension("xen");
    let manifest = find_manifest(directory);
    let head = import_path.split('/').next().unwrap_or(import_path);
    if let Some(manifest) = &manifest {
        let dependencies = manifest_dependencies(manifest)?;
        if let Some(package) = dependencies.get(head) {
            if !package.join("xenith.toml").is_file() {
                return Err(format!(
                    "dependency `{head}` points to {}, which is not a Xenith package (it has no xenith.toml)",
                    package.display()
                ));
            }
            let rest = &import_path[head.len()..].trim_start_matches('/');
            let module = if rest.is_empty() {
                package.join("src/lib.xen")
            } else {
                package.join("src").join(rest).with_extension("xen")
            };
            if !module.is_file() {
                return Err(format!(
                    "dependency `{head}` has no module `{import_path}` (expected {})",
                    module.display()
                ));
            }
            if local.is_file() {
                return Err(format!(
                    "`{import_path}` names both the dependency `{head}` in {} and the file {}; rename the file or the dependency",
                    manifest.display(),
                    local.display()
                ));
            }
            return Ok(module);
        }
    }
    if local.is_file() {
        return Ok(local);
    }
    Err(match manifest {
        Some(manifest) if !import_path.starts_with('.') => format!(
            "cannot find imported module `{import_path}`: there is no {} and no dependency `{head}` in {}",
            local.display(),
            manifest.display()
        ),
        _ => format!("cannot find imported module `{import_path}`"),
    })
}

/// The nearest `xenith.toml` at or above `directory`.
fn find_manifest(directory: &Path) -> Option<PathBuf> {
    let mut cursor = Some(directory);
    while let Some(current) = cursor {
        let manifest = current.join("xenith.toml");
        if manifest.is_file() {
            return Some(manifest);
        }
        cursor = current.parent();
    }
    None
}

/// The `[dependencies]` of a manifest, each resolved to its package directory.
/// Only path dependencies exist: `name = { path = "..." }`.
fn manifest_dependencies(manifest: &Path) -> Result<HashMap<String, PathBuf>, String> {
    let text = fs::read_to_string(manifest)
        .map_err(|error| format!("cannot read {}: {error}", manifest.display()))?;
    let table: toml::Table = text
        .parse()
        .map_err(|error| format!("{} is not valid TOML: {error}", manifest.display()))?;
    let Some(dependencies) = table.get("dependencies") else {
        return Ok(HashMap::new());
    };
    let Some(dependencies) = dependencies.as_table() else {
        return Err(format!("[dependencies] in {} must be a table", manifest.display()));
    };
    let base = manifest.parent().unwrap_or(Path::new("."));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut resolved = HashMap::new();
    for (name, entry) in dependencies {
        let path = entry
            .as_table()
            .and_then(|entry| entry.get("path"))
            .and_then(|path| path.as_str())
            .ok_or_else(|| {
                format!(
                    "dependency `{name}` in {} needs a path, like `{name} = {{ path = \"../{name}\" }}`",
                    manifest.display()
                )
            })?;
        resolved.insert(name.clone(), dependency_directory(path, base, home.as_deref()));
    }
    Ok(resolved)
}

/// A dependency path: absolute, under the home directory with `~/`, or
/// relative to the manifest that declares it.
fn dependency_directory(path: &str, manifest_directory: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/").or_else(|| (path == "~").then_some("")), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => manifest_directory.join(path),
    }
}

fn load_module(
    path: &Path,
    root: bool,
    visiting: &mut HashSet<PathBuf>,
    loaded: &mut HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, Program>,
    stack: &mut Vec<PathBuf>,
    paths: &mut Vec<PathBuf>,
    source_overrides: &HashMap<PathBuf, String>,
) -> Result<Program, NativeError> {
    let is_standard = path.to_string_lossy().starts_with("std::");
    let path = if is_standard {
        path.to_path_buf()
    } else {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    };
    if let Some(program) = cache.get(&path) {
        return Ok(program.clone());
    }
    if !visiting.insert(path.clone()) {
        let mut chain: Vec<String> = stack
            .iter()
            .map(|item| item.display().to_string())
            .collect();
        chain.push(path.display().to_string());
        return Err(NativeError::diagnostics(
            path,
            String::new(),
            vec![Diagnostic {
                message: format!("circular native module import: {}", chain.join(" -> ")),
                span: None,
            }],
        ));
    }
    stack.push(path.clone());
    let source = if is_standard {
        let path_name = path.to_string_lossy();
        let name = path_name.trim_start_matches("std::");
        standard_native_source(name)
            .ok_or_else(|| {
                NativeError::NotImplemented(format!("unknown standard module `{name}`"))
            })?
            .to_string()
    } else if let Some(source) = source_overrides.get(&path) {
        source.clone()
    } else {
        fs::read_to_string(&path).map_err(NativeError::io)?
    };
    let mut parsed = parse_module(&path, &source)
        .map_err(|e| NativeError::diagnostics(path.clone(), source.clone(), e))?;
    if !root {
        keep_private_declarations(&mut parsed, &path);
    }
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut functions = Vec::new();
    let mut constants: Vec<syntax::Constant> = Vec::new();
    let mut imported_names = HashSet::new();
    let mut imported_namespaces = HashSet::new();
    let mut standard_types = Vec::new();
    for import in &parsed.imports {
        let imported_path = if import.path.starts_with("std::") {
            PathBuf::from(&import.path)
        } else {
            resolve_import(&path, &import.path).map_err(|message| {
                NativeError::diagnostics(
                    path.clone(),
                    source.clone(),
                    vec![Diagnostic {
                        message,
                        span: None,
                    }],
                )
            })?
        };
        let dependency = load_module(
            &imported_path,
            false,
            visiting,
            loaded,
            cache,
            stack,
            paths,
            source_overrides,
        )?;
        if let Some(namespace) = &import.namespace {
            if !imported_namespaces.insert(namespace.clone()) {
                return Err(NativeError::diagnostics(
                    path.clone(),
                    source.clone(),
                    vec![Diagnostic {
                        message: format!("duplicate import namespace `{namespace}`"),
                        span: None,
                    }],
                ));
            }
            let exported_functions: HashSet<String> = dependency
                .functions
                .iter()
                .filter(|item| item.exported)
                .map(|item| item.name.clone())
                .collect();
            let exported_constants: HashSet<String> = dependency
                .constants
                .iter()
                .filter(|item| item.exported)
                .map(|item| item.name.clone())
                .collect();
            let exported_types: HashSet<String> = dependency
                .structs
                .iter()
                .filter(|item| item.exported)
                .map(|item| item.name.clone())
                .chain(
                    dependency
                        .enums
                        .iter()
                        .filter(|item| item.exported)
                        .map(|item| item.name.clone()),
                )
                .collect();
            let exported_values = exported_constants.union(&exported_functions).cloned().collect();
            for function in dependency.functions.iter().filter(|item| item.exported) {
                let mut function = namespace_function(
                    function.clone(),
                    namespace,
                    &exported_functions,
                    &exported_types,
                );
                rename_values(&mut function, namespace, &exported_values);
                functions.push(function);
            }
            for structure in dependency.structs.iter().filter(|item| item.exported) {
                structs.push(namespace_struct(
                    structure.clone(),
                    namespace,
                    &exported_types,
                ));
            }
            for enumeration in dependency.enums.iter().filter(|item| item.exported) {
                enums.push(namespace_enum(
                    enumeration.clone(),
                    namespace,
                    &exported_types,
                ));
            }
            for constant in dependency.constants.iter().filter(|item| item.exported) {
                let mut constant = constant.clone();
                constant.name = qualified_name(namespace, &constant.name);
                namespace_type(&mut constant.ty, namespace, &exported_types);
                namespace_expr(&mut constant.value, namespace, &HashSet::new(), &exported_types);
                rename_constants_in_value(&mut constant.value, namespace, &exported_constants);
                constants.push(constant);
            }
            continue;
        }
        for name in &import.names {
            if !imported_names.insert(name.local.clone()) {
                return Err(NativeError::diagnostics(
                    path.clone(),
                    source.clone(),
                    vec![Diagnostic {
                        message: format!("ambiguous imported name `{}`", name.local),
                        span: None,
                    }],
                ));
            }
            let function = dependency
                .functions
                .iter()
                .find(|f| f.name == name.original && f.exported)
                .cloned();
            let structure = dependency
                .structs
                .iter()
                .find(|s| s.name == name.original && s.exported)
                .cloned();
            let enumeration = dependency
                .enums
                .iter()
                .find(|e| e.name == name.original && e.exported)
                .cloned();
            if let Some(position) = dependency
                .constants
                .iter()
                .position(|c| c.name == name.original && c.exported)
            {
                // A constant may use the ones declared before it, so those come first,
                // as they would through a namespace import.
                for earlier in dependency.constants[..position].iter().filter(|item| item.exported) {
                    if !constants.iter().any(|item| item.name == earlier.name) {
                        constants.push(earlier.clone());
                    }
                }
                let mut constant = dependency.constants[position].clone();
                constant.name = name.local.clone();
                if !constants.iter().any(|existing| {
                    existing.name == constant.name
                        && existing.file == constant.file
                        && existing.span.start == constant.span.start
                }) {
                    constants.push(constant);
                }
                continue;
            }
            match (function, structure, enumeration) {
                // A diamond, where this file and a module it imports both
                // import the same declaration, brings it in twice: once here
                // and once through that module's transitive exports. The same
                // declaration under the same name is one declaration, not a
                // duplicate; a different one under that name still is.
                (Some(mut f), None, None) => {
                    f.name = name.local.clone();
                    if !functions.iter().any(|existing| {
                        existing.name == f.name
                            && existing.file == f.file
                            && existing.span.start == f.span.start
                    }) {
                        functions.push(f)
                    }
                }
                (None, Some(mut s), None) => {
                    s.name = name.local.clone();
                    let declaration = format!("{s:?}");
                    if !structs.iter().any(|existing| format!("{existing:?}") == declaration) {
                        structs.push(s)
                    }
                }
                (None, None, Some(mut e)) => {
                    e.name = name.local.clone();
                    let declaration = format!("{e:?}");
                    if !enums.iter().any(|existing| format!("{existing:?}") == declaration) {
                        enums.push(e)
                    }
                }
                _ => {
                    return Err(NativeError::diagnostics(
                        path.clone(),
                        source.clone(),
                        vec![Diagnostic {
                            message: format!(
                                "module `{}` does not export `{}`",
                                import.path, name.original
                            ),
                            span: None,
                        }],
                    ));
                }
            }
        }
        // Imported declarations may themselves call or reference exported
        // declarations from a source-file dependency. Keep those original
        // names in the flattened native program so transitive imports
        // type-check without making every standard-library helper visible at
        // the root import site.
        if !import.path.starts_with("std::") {
            for function in dependency.functions.iter().filter(|item| item.exported) {
                if !functions.iter().any(|item| item.name == function.name) {
                    functions.push(function.clone());
                }
            }
            for structure in dependency.structs.iter().filter(|item| item.exported) {
                if !structs.iter().any(|item| item.name == structure.name) {
                    structs.push(structure.clone());
                }
            }
            for enumeration in dependency.enums.iter().filter(|item| item.exported) {
                if !enums.iter().any(|item| item.name == enumeration.name) {
                    enums.push(enumeration.clone());
                }
            }
            for constant in dependency.constants.iter().filter(|item| item.exported) {
                if !constants.iter().any(|item| item.name == constant.name) {
                    constants.push(constant.clone());
                }
            }
        } else {
            let wanted: HashSet<&str> =
                import.names.iter().map(|name| name.original.as_str()).collect();
            standard_types.push(signature_types(&dependency, &wanted));
        }
    }
    // A standard function brings the types it takes and returns, so they don't have
    // to be imported to call it. Types that this file imports or declares come first.
    for (more_structs, more_enums) in standard_types {
        for structure in more_structs {
            let taken = structs.iter().chain(&parsed.structs).any(|item| item.name == structure.name)
                || enums.iter().chain(&parsed.enums).any(|item| item.name == structure.name);
            if !taken {
                structs.push(structure);
            }
        }
        for enumeration in more_enums {
            let taken = structs.iter().chain(&parsed.structs).any(|item| item.name == enumeration.name)
                || enums.iter().chain(&parsed.enums).any(|item| item.name == enumeration.name);
            if !taken {
                enums.push(enumeration);
            }
        }
    }
    if root {
        structs.extend(parsed.structs);
        enums.extend(parsed.enums);
        functions.extend(parsed.functions);
        constants.extend(parsed.constants);
    } else {
        structs.extend(parsed.structs.into_iter().filter(|item| item.exported));
        enums.extend(parsed.enums.into_iter().filter(|item| item.exported));
        functions.extend(parsed.functions.into_iter().filter(|item| item.exported));
        constants.extend(parsed.constants.into_iter().filter(|item| item.exported));
    }
    visiting.remove(&path);
    stack.pop();
    if loaded.insert(path.clone()) && !is_standard {
        paths.push(path.clone());
    }
    let program = Program {
        file: parsed.file,
        source: String::new(),
        imports: vec![],
        structs,
        enums,
        functions,
        constants,
    };
    cache.insert(path, program.clone());
    Ok(program)
}

/// The types that the wanted functions and structs of a module mention, and the types
/// those mention in turn.
fn signature_types(module: &Program, wanted: &HashSet<&str>) -> (Vec<Struct>, Vec<Enum>) {
    let mut names = HashSet::new();
    for function in module.functions.iter().filter(|item| wanted.contains(item.name.as_str())) {
        function.params.iter().for_each(|parameter| type_names(&parameter.ty, &mut names));
        type_names(&function.result, &mut names);
    }
    for structure in module.structs.iter().filter(|item| wanted.contains(item.name.as_str())) {
        structure.fields.iter().for_each(|field| type_names(&field.ty, &mut names));
    }
    loop {
        let before = names.len();
        for structure in module.structs.iter().filter(|item| names.contains(&item.name)).collect::<Vec<_>>() {
            structure.fields.iter().for_each(|field| type_names(&field.ty, &mut names));
        }
        for enumeration in module.enums.iter().filter(|item| names.contains(&item.name)).collect::<Vec<_>>() {
            enumeration.variants.iter().flat_map(|variant| &variant.payload)
                .for_each(|payload| type_names(payload, &mut names));
        }
        if names.len() == before {
            break;
        }
    }
    (
        module.structs.iter().filter(|item| names.contains(&item.name)).cloned().collect(),
        module.enums.iter().filter(|item| names.contains(&item.name)).cloned().collect(),
    )
}

/// Collect the names in a type. `Outcome<i64, JsonError>` is written
/// `Outcome__i64__JsonError` and gives each part.
fn type_names(ty: &Type, names: &mut HashSet<String>) {
    match ty {
        Type::Named(name) => names.extend(name.split("__").map(str::to_owned)),
        Type::List(element) => type_names(element, names),
        Type::Map(key, value) => {
            type_names(key, names);
            type_names(value, names);
        }
        Type::Tuple(elements) => elements.iter().for_each(|element| type_names(element, names)),
        Type::Function(parameters, result) => {
            parameters.iter().for_each(|parameter| type_names(parameter, names));
            type_names(result, names);
        }
        _ => {}
    }
}

fn qualified_name(namespace: &str, name: &str) -> String {
    format!("{namespace}__{name}")
}

fn namespace_type(ty: &mut Type, namespace: &str, exported_types: &HashSet<String>) {
    match ty {
        Type::Named(name) if exported_types.contains(name) => {
            *name = qualified_name(namespace, name);
        }
        Type::Named(name) => {
            if let Some(base) = exported_types
                .iter()
                .filter(|base| name.starts_with(&format!("{base}__")))
                .max_by_key(|base| base.len())
            {
                let suffix = name[base.len() + 2..]
                    .split("__")
                    .map(|part| {
                        if exported_types.contains(part) {
                            qualified_name(namespace, part)
                        } else {
                            part.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("__");
                *name = format!("{}__{suffix}", qualified_name(namespace, base));
            }
        }
        Type::List(element) => namespace_type(element, namespace, exported_types),
        Type::Map(key, value) => {
            namespace_type(key, namespace, exported_types);
            namespace_type(value, namespace, exported_types);
        }
        Type::Tuple(elements) => {
            for element in elements {
                namespace_type(element, namespace, exported_types);
            }
        }
        Type::Function(parameters, result) => {
            for parameter in parameters {
                namespace_type(parameter, namespace, exported_types);
            }
            namespace_type(result, namespace, exported_types);
        }
        _ => {}
    }
}

fn namespace_struct(
    mut structure: Struct,
    namespace: &str,
    exported_types: &HashSet<String>,
) -> Struct {
    structure.name = qualified_name(namespace, &structure.name);
    for field in &mut structure.fields {
        namespace_type(&mut field.ty, namespace, exported_types);
        // A default is a constant, so it names types and enum variants but
        // never functions.
        if let Some(default) = &mut field.default {
            namespace_expr(default, namespace, &HashSet::new(), exported_types);
        }
    }
    structure
}

fn namespace_enum(
    mut enumeration: Enum,
    namespace: &str,
    exported_types: &HashSet<String>,
) -> Enum {
    enumeration.name = qualified_name(namespace, &enumeration.name);
    for variant in &mut enumeration.variants {
        for payload in &mut variant.payload {
            namespace_type(payload, namespace, exported_types);
        }
    }
    enumeration
}

fn namespace_function(
    mut function: Function,
    namespace: &str,
    exported_functions: &HashSet<String>,
    exported_types: &HashSet<String>,
) -> Function {
    function.name = qualified_name(namespace, &function.name);
    for parameter in &mut function.params {
        namespace_type(&mut parameter.ty, namespace, exported_types);
    }
    namespace_type(&mut function.result, namespace, exported_types);
    namespace_statements(
        &mut function.body,
        namespace,
        exported_functions,
        exported_types,
    );
    function
}

fn namespace_statements(
    statements: &mut [Stmt],
    namespace: &str,
    exported_functions: &HashSet<String>,
    exported_types: &HashSet<String>,
) {
    for statement in statements {
        match statement {
            Stmt::While { condition, body } => {
                namespace_expr(condition, namespace, exported_functions, exported_types);
                namespace_statements(body, namespace, exported_functions, exported_types);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                namespace_statements(
                    std::slice::from_mut(init.as_mut()),
                    namespace,
                    exported_functions,
                    exported_types,
                );
                namespace_expr(condition, namespace, exported_functions, exported_types);
                namespace_statements(
                    std::slice::from_mut(step.as_mut()),
                    namespace,
                    exported_functions,
                    exported_types,
                );
                namespace_statements(body, namespace, exported_functions, exported_types);
            }
            Stmt::ForIn { iterable, body, .. } => {
                namespace_expr(iterable, namespace, exported_functions, exported_types);
                namespace_statements(body, namespace, exported_functions, exported_types);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                namespace_expr(condition, namespace, exported_functions, exported_types);
                namespace_statements(then_body, namespace, exported_functions, exported_types);
                namespace_statements(else_body, namespace, exported_functions, exported_types);
            }
            Stmt::Let { ty, value, .. } => {
                if let Some(ty) = ty {
                    namespace_type(ty, namespace, exported_types);
                }
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
            Stmt::Assign { value, .. } | Stmt::Return(value) | Stmt::Expr(value) => {
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
            Stmt::IndexAssign { base, index, value } => {
                namespace_expr(base, namespace, exported_functions, exported_types);
                namespace_expr(index, namespace, exported_functions, exported_types);
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
            Stmt::FieldAssign { target, value } => {
                namespace_expr(target, namespace, exported_functions, exported_types);
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
            Stmt::Panic { value, .. } => {
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
            Stmt::TryCatch {
                body, catch_body, ..
            } => {
                namespace_statements(body, namespace, exported_functions, exported_types);
                namespace_statements(catch_body, namespace, exported_functions, exported_types);
            }
            Stmt::Stop | Stmt::Skip => {}
        }
    }
}

fn namespace_expr(
    expression: &mut Expr,
    namespace: &str,
    exported_functions: &HashSet<String>,
    exported_types: &HashSet<String>,
) {
    match expression {
        Expr::Located(inner, _) => {
            namespace_expr(inner, namespace, exported_functions, exported_types);
        }
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let syntax::InterpolationPart::Expr(inner) = part {
                    namespace_expr(inner, namespace, exported_functions, exported_types);
                }
            }
        }
        Expr::Int(_, ty, _) => namespace_type(ty, namespace, exported_types),
        Expr::List(values, _) | Expr::Tuple(values) => {
            for value in values {
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
        }
        Expr::Map(entries, _) => {
            for (key, value) in entries {
                namespace_expr(key, namespace, exported_functions, exported_types);
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
        }
        Expr::Closure {
            params,
            result,
            body,
            ..
        } => {
            for parameter in params {
                namespace_type(&mut parameter.ty, namespace, exported_types);
            }
            namespace_type(result, namespace, exported_types);
            namespace_expr(body, namespace, exported_functions, exported_types);
        }
        Expr::Block(statements) => {
            namespace_statements(statements, namespace, exported_functions, exported_types);
        }
        Expr::EnumVariant {
            enum_name,
            arguments,
            ..
        } => {
            let mut enum_type = Type::Named(enum_name.clone());
            namespace_type(&mut enum_type, namespace, exported_types);
            if let Type::Named(name) = enum_type {
                *enum_name = name;
            }
            for argument in arguments {
                namespace_expr(argument, namespace, exported_functions, exported_types);
            }
        }
        Expr::Match { subject, arms } => {
            namespace_expr(subject, namespace, exported_functions, exported_types);
            for arm in arms {
                if let Some(enum_name) = &mut arm.enum_name {
                    let mut enum_type = Type::Named(enum_name.clone());
                    namespace_type(&mut enum_type, namespace, exported_types);
                    if let Type::Named(name) = enum_type {
                        *enum_name = name;
                    }
                }
                namespace_expr(&mut arm.body, namespace, exported_functions, exported_types);
            }
        }
        Expr::Call {
            name,
            type_arguments,
            arguments,
            ..
        } => {
            if exported_functions.contains(name) {
                *name = qualified_name(namespace, name);
            }
            for ty in type_arguments {
                namespace_type(ty, namespace, exported_types);
            }
            for argument in arguments {
                namespace_expr(argument, namespace, exported_functions, exported_types);
            }
        }
        Expr::StructLiteral { name, fields } => {
            if exported_types.contains(name) {
                *name = qualified_name(namespace, name);
            }
            for (_, value) in fields {
                namespace_expr(value, namespace, exported_functions, exported_types);
            }
        }
        Expr::Field { base, .. } => {
            namespace_expr(base, namespace, exported_functions, exported_types);
        }
        Expr::Index { base, index, .. } => {
            namespace_expr(base, namespace, exported_functions, exported_types);
            namespace_expr(index, namespace, exported_functions, exported_types);
        }
        Expr::Conditional { condition, then, otherwise } => {
            namespace_expr(condition, namespace, exported_functions, exported_types);
            namespace_expr(then, namespace, exported_functions, exported_types);
            namespace_expr(otherwise, namespace, exported_functions, exported_types);
        }
        Expr::Neg(value) | Expr::Not(value) => {
            namespace_expr(value, namespace, exported_functions, exported_types);
        }
        Expr::Logical(left, _, right)
        | Expr::Compare(left, _, right)
        | Expr::Binary(left, _, right, _) => {
            namespace_expr(left, namespace, exported_functions, exported_types);
            namespace_expr(right, namespace, exported_functions, exported_types);
        }
        Expr::Float(_)
        | Expr::Bool(_)
        | Expr::Null
        | Expr::String(_)
        | Expr::Name(_)
        | Expr::Bytes(_, _) => {}
    }
}

/// Rename uses of `values`, constants and functions that aren't called there, in a
/// function to `namespace__NAME`, except where a parameter or local of the same name
/// hides them.
fn rename_values(function: &mut Function, namespace: &str, values: &HashSet<String>) {
    let mut locals: HashSet<String> = function.params.iter().map(|param| param.name.clone()).collect();
    bound_names(&mut function.body, &mut locals);
    let visible: HashSet<&String> = values.iter().filter(|name| !locals.contains(*name)).collect();
    if visible.is_empty() {
        return;
    }
    super::check::visit_statement_roots_mut(&mut function.body, &mut |root| {
        super::check::visit_expr_post_mut(root, &mut |expression| {
            if let Expr::Name(name) = expression
                && visible.contains(name)
            {
                *name = qualified_name(namespace, name);
            }
        });
    });
}

fn rename_constants_in_value(value: &mut Expr, namespace: &str, constants: &HashSet<String>) {
    super::check::visit_expr_post_mut(value, &mut |expression| {
        if let Expr::Name(name) = expression
            && constants.contains(name)
        {
            *name = qualified_name(namespace, name);
        }
    });
}

/// Every name a function body binds: locals, loop variables, catch
/// bindings, closure parameters and match bindings.
pub(crate) fn bound_names(statements: &mut [Stmt], names: &mut HashSet<String>) {
    for statement in statements.iter_mut() {
        match statement {
            Stmt::Let { name, .. } => {
                names.insert(name.clone());
            }
            Stmt::ForIn { names: bound, body, .. } => {
                names.extend(bound.iter().cloned());
                bound_names(body, names);
            }
            Stmt::While { body, .. } => bound_names(body, names),
            Stmt::For { init, step, body, .. } => {
                bound_names(std::slice::from_mut(init.as_mut()), names);
                bound_names(std::slice::from_mut(step.as_mut()), names);
                bound_names(body, names);
            }
            Stmt::If { then_body, else_body, .. } => {
                bound_names(then_body, names);
                bound_names(else_body, names);
            }
            Stmt::TryCatch { body, binding, catch_body } => {
                names.insert(binding.clone());
                bound_names(body, names);
                bound_names(catch_body, names);
            }
            _ => {}
        }
    }
    super::check::visit_statement_roots_mut(statements, &mut |root| {
        super::check::visit_expr_post_mut(root, &mut |expression| match expression {
            Expr::Closure { params, .. } => names.extend(params.iter().map(|param| param.name.clone())),
            Expr::Block(statements) => bound_names(statements, names),
            Expr::Match { arms, .. } => names.extend(arms.iter().filter_map(|arm| arm.binding.clone())),
            _ => {}
        });
    });
}

/// A library module's private declarations are kept, under names no other
/// module can write or collide with, and are exported so they travel with
/// the exported declarations that use them. References inside the module
/// are renamed to match.
fn keep_private_declarations(program: &mut Program, path: &Path) {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    let namespace = format!("__private_{:x}", hasher.finish());
    let values: HashSet<String> = program
        .functions
        .iter()
        .filter(|item| !item.exported)
        .map(|item| item.name.clone())
        .collect();
    let private_constants: HashSet<String> = program
        .constants
        .iter()
        .filter(|item| !item.exported)
        .map(|item| item.name.clone())
        .collect();
    let types: HashSet<String> = program
        .structs
        .iter()
        .filter(|item| !item.exported)
        .map(|item| item.name.clone())
        .chain(program.enums.iter().filter(|item| !item.exported).map(|item| item.name.clone()))
        .collect();
    if values.is_empty() && types.is_empty() && private_constants.is_empty() {
        return;
    }
    let private_values = private_constants.union(&values).cloned().collect();
    for function in &mut program.functions {
        if !function.exported {
            function.name = qualified_name(&namespace, &function.name);
            function.exported = true;
        }
        for parameter in &mut function.params {
            namespace_type(&mut parameter.ty, &namespace, &types);
        }
        namespace_type(&mut function.result, &namespace, &types);
        namespace_statements(&mut function.body, &namespace, &values, &types);
        rename_values(function, &namespace, &private_values);
    }
    for structure in &mut program.structs {
        if !structure.exported {
            structure.name = qualified_name(&namespace, &structure.name);
            structure.exported = true;
        }
        for field in &mut structure.fields {
            namespace_type(&mut field.ty, &namespace, &types);
            if let Some(default) = &mut field.default {
                namespace_expr(default, &namespace, &values, &types);
            }
        }
    }
    for enumeration in &mut program.enums {
        if !enumeration.exported {
            enumeration.name = qualified_name(&namespace, &enumeration.name);
            enumeration.exported = true;
        }
        for variant in &mut enumeration.variants {
            for payload in &mut variant.payload {
                namespace_type(payload, &namespace, &types);
            }
        }
    }
    for constant in &mut program.constants {
        if !constant.exported {
            constant.name = qualified_name(&namespace, &constant.name);
            constant.exported = true;
        }
        namespace_type(&mut constant.ty, &namespace, &types);
        namespace_expr(&mut constant.value, &namespace, &values, &types);
        rename_constants_in_value(&mut constant.value, &namespace, &private_constants);
    }
}

/// The standard modules, for editors.
pub(super) const STANDARD_MODULES: &[(&str, &str)] = &[
    ("bytes", "building, searching and cutting bytes"),
    ("cli", "command line options"),
    ("config", "KEY=VALUE configuration files"),
    ("db", "SQLite database access"),
    ("env", "process arguments and environment"),
    ("fs", "filesystem operations"),
    ("io", "standard input and output"),
    ("json", "JSON parsing and serialization"),
    ("net", "TCP connections and servers"),
    ("outcome", "results that can be a failure"),
    ("process", "subprocess execution"),
    ("random", "random numbers and bytes"),
    ("task", "running several things at a time"),
    ("text", "splitting, searching and changing text"),
    ("time", "clocks and sleeping"),
    ("tls", "secure connections, for HTTPS"),
];

/// The declarations of a standard module.
pub(super) fn standard_module(name: &str) -> Option<Program> {
    let source = standard_native_source(name)?;
    syntax::parse(&PathBuf::from(format!("std::{name}")), source).ok()
}

fn standard_native_source(name: &str) -> Option<&'static str> {
    match name {
        "env" => Some(
            "export struct EnvError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function get(name: string) -> tuple<string, bool> { return env_get(name); }\n\
             export function set(name: string, value: string) -> null { return env_set(name, value); }\n\
             export function unset(name: string) -> null { return env_unset(name); }\n\
             export function all() -> map<string, string> { return env_vars(); }\n\
             export function args() -> list<string> { return env_args(); }\n\
             export function cwd() -> Outcome<string, EnvError> { let result: tuple<string, string> = env_cwd(); if (len(result[1]) != 0) { return Outcome<string, EnvError>::Fail(EnvError { code: \"XEN-ENV\", message: result[1], help: \"run Xenith from a directory that still exists and is accessible\" }); } return Outcome<string, EnvError>::Pass(result[0]); }\n\
             export function exit(code: i32) -> null { return env_exit(code); }",
        ),
        "cli" => Some(
            "export function parse(arguments: list<string>) -> tuple<list<string>, map<string, string>, list<string>> { return cli_parse(arguments); }\n\
             export function has_flag(flags: list<string>, name: string) -> bool { return contains(flags, name); }\n\
             export function option(options: map<string, string>, name: string, fallback: string) -> string { if (contains(options, name)) { return options[name]; } return fallback; }",
        ),
        "io" => Some(
            "export struct IoError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function read_stdin() -> Outcome<string, IoError> { let result: tuple<string, string> = io_read_stdin(); if (len(result[1]) != 0) { return Outcome<string, IoError>::Fail(IoError { code: \"XEN-IO\", message: result[1], help: \"check that standard input is available and readable\" }); } return Outcome<string, IoError>::Pass(result[0]); }\n\
             export function write_stdout(value: string) -> Outcome<null, IoError> { let error: string = io_write_stdout(value); if (len(error) != 0) { return Outcome<null, IoError>::Fail(IoError { code: \"XEN-IO\", message: error, help: \"check that standard output is open\" }); } return Outcome<null, IoError>::Pass(null); }\n\
             export function write_stderr(value: string) -> Outcome<null, IoError> { let error: string = io_write_stderr(value); if (len(error) != 0) { return Outcome<null, IoError>::Fail(IoError { code: \"XEN-IO\", message: error, help: \"check that standard error is open\" }); } return Outcome<null, IoError>::Pass(null); }\n\
             export function write_stdout_line(value: string) -> Outcome<null, IoError> { let error: string = io_write_stdout(\"{value}\\n\"); if (len(error) != 0) { return Outcome<null, IoError>::Fail(IoError { code: \"XEN-IO\", message: error, help: \"check that standard output is open\" }); } return Outcome<null, IoError>::Pass(null); }\n\
             export function write_stderr_line(value: string) -> Outcome<null, IoError> { let error: string = io_write_stderr(\"{value}\\n\"); if (len(error) != 0) { return Outcome<null, IoError>::Fail(IoError { code: \"XEN-IO\", message: error, help: \"check that standard error is open\" }); } return Outcome<null, IoError>::Pass(null); }",
        ),
        "process" => Some(
            "export struct ProcessOutput { status: i32, stdout: string, stderr: string }\n\
             export struct ProcessError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function run(program: string, arguments: list<string>) -> Outcome<ProcessOutput, ProcessError> { let result: tuple<i32, string, string, string> = process_run(program, arguments); if (len(result[3]) != 0) { return Outcome<ProcessOutput, ProcessError>::Fail(ProcessError { code: \"XEN-PROCESS\", message: result[3], help: \"check that the program exists and can be started\" }); } return Outcome<ProcessOutput, ProcessError>::Pass(ProcessOutput { status: result[0], stdout: result[1], stderr: result[2] }); }",
        ),
        "config" => Some(
            "export function load_config(path: string) -> i64 { return config_load(path); }\n\
             export function config_string(config: i64, key: string, fallback: string) -> string { return config_get_string(config, key, fallback); }\n\
             export function config_i32(config: i64, key: string, fallback: i32) -> i32 { return config_get_i32(config, key, fallback); }\n\
             export function config_i64(config: i64, key: string, fallback: i64) -> i64 { return config_get_i64(config, key, fallback); }\n\
             export function config_bool(config: i64, key: string, fallback: bool) -> bool { return config_get_bool(config, key, fallback); }\n\
             export function required_config(config: i64, key: string) -> string { return config_required(config, key); }\n\
             export function close_config(config: i64) -> null { return config_close(config); }",
        ),
        "fs" => Some(
            "export struct FsError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function read(path: string) -> Outcome<string, FsError> { let result: tuple<string, string> = fs_read(path); if (len(result[1]) != 0) { return Outcome<string, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path exists and is readable\" }); } return Outcome<string, FsError>::Pass(result[0]); }\n\
             export function write(path: string, contents: string) -> Outcome<null, FsError> { let error: string = fs_write(path, contents); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the parent directory exists and is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function append(path: string, contents: string) -> Outcome<null, FsError> { let error: string = fs_append(path, contents); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the path is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function read_bytes(path: string) -> Outcome<bytes, FsError> { let result: tuple<bytes, string> = fs_read_bytes(path); if (len(result[1]) != 0) { return Outcome<bytes, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path exists and is readable\" }); } return Outcome<bytes, FsError>::Pass(result[0]); }\n\
             export function write_bytes(path: string, contents: bytes) -> Outcome<null, FsError> { let error: string = fs_write_bytes(path, contents); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the parent directory exists and is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function append_bytes(path: string, contents: bytes) -> Outcome<null, FsError> { let error: string = fs_append_bytes(path, contents); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the path is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function remove(path: string) -> Outcome<null, FsError> { let error: string = fs_remove(path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the path exists and can be removed\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function exists(path: string) -> bool { return fs_exists(path); }\n\
             export function is_file(path: string) -> bool { return fs_is_file(path); }\n\
             export function is_dir(path: string) -> bool { return fs_is_dir(path); }\n\
             export function size(path: string) -> Outcome<i64, FsError> { let result: tuple<i64, string> = fs_size(path); if (len(result[1]) != 0) { return Outcome<i64, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path exists and its size can be read\" }); } return Outcome<i64, FsError>::Pass(result[0]); }\n\
             export function list_dir(path: string) -> Outcome<list<string>, FsError> { let result: tuple<list<string>, string> = fs_list(path); if (len(result[1]) != 0) { return Outcome<list<string>, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path is a readable directory\" }); } return Outcome<list<string>, FsError>::Pass(result[0]); }\n\
             export function create_dir(path: string) -> Outcome<null, FsError> { let error: string = fs_create_dir(path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the parent directory exists and is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function remove_dir(path: string) -> Outcome<null, FsError> { let error: string = fs_remove_dir(path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the directory exists and is empty\" }); } return Outcome<null, FsError>::Pass(null); }",
        ),
        "db" => Some(
            "export function open(path: string) -> i64 { return db_open(path); }\n\
             export function execute(handle: i64, sql: string) -> null { let error: string = db_exec(handle, sql); if (len(error) != 0) { panic(error); } return null; }\n\
             export function prepare(handle: i64, sql: string) -> i64 { return db_prepare(handle, sql); }\n\
             export function bind_i64(statement: i64, index: i32, value: i64) -> null { return db_bind_i64(statement, index, value); }\n\
             export function bind_float(statement: i64, index: i32, value: float) -> null { return db_bind_float(statement, index, value); }\n\
             export function bind_string(statement: i64, index: i32, value: string) -> null { return db_bind_string(statement, index, value); }\n\
             export function bind_bool(statement: i64, index: i32, value: bool) -> null { return db_bind_bool(statement, index, value); }\n\
             export function bind_null(statement: i64, index: i32) -> null { return db_bind_null(statement, index); }\n\
             export function step(statement: i64) -> bool { return db_step(statement); }\n\
             export function column_i64(statement: i64, column: i32) -> i64 { return db_column_i64(statement, column); }\n\
             export function column_float(statement: i64, column: i32) -> float { return db_column_float(statement, column); }\n\
             export function column_string(statement: i64, column: i32) -> string { return db_column_string(statement, column); }\n\
             export function column_is_null(statement: i64, column: i32) -> bool { return db_column_is_null(statement, column); }\n\
             export function column_count(statement: i64) -> i32 { return db_column_count(statement); }\n\
             export function reset(statement: i64) -> null { return db_reset(statement); }\n\
             export function finalize(statement: i64) -> null { return db_finalize(statement); }\n\
             export function error_detail(error: string) -> tuple<string, string> { return db_error_detail(error); }\n\
             export function store(handle: i64, table: string) -> i64 { return db_store(handle, table); }\n\
             export function find(store: i64, id: i64) -> string { let result: tuple<string, string> = db_find(store, id); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function find_map(store: i64, id: i64) -> map<string, string> { return db_find_map(store, id); }\n\
             export function as_i64(row: map<string, string>, key: string) -> i64 { return db_map_i64(row, key); }\n\
             export function as_i32(row: map<string, string>, key: string) -> i32 { return db_map_i32(row, key); }\n\
             export function as_bool(row: map<string, string>, key: string) -> bool { return db_map_bool(row, key); }\n\
             export function as_string(row: map<string, string>, key: string) -> string { return db_map_string(row, key); }\n\
             export function set_i32(row: map<string, string>, key: string, value: i32) -> null { return db_set_i32(row, key, value); }\n\
             export function set_i64(row: map<string, string>, key: string, value: i64) -> null { return db_set_i64(row, key, value); }\n\
             export function set_bool(row: map<string, string>, key: string, value: bool) -> null { return db_set_bool(row, key, value); }\n\
             export function set_string(row: map<string, string>, key: string, value: string) -> null { return db_set_string(row, key, value); }\n\
             export function insert(store: i64, row: map<string, string>) -> i64 { return db_insert(store, row); }\n\
             export function delete(store: i64, id: i64) -> null { let error: string = db_delete(store, id); if (len(error) != 0) { panic(error); } return null; }\n\
             export function update(store: i64, id: i64, row: map<string, string>) -> null { let error: string = db_update(store, id, row); if (len(error) != 0) { panic(error); } return null; }\n\
             export function all(store: i64) -> list<map<string, string>> { return db_all(store); }\n\
             export function filter(store: i64, column: string, value: string) -> list<map<string, string>> { return db_filter(store, column, value); }\n\
             export function order(store: i64, column: string, descending: bool) -> list<map<string, string>> { return db_order(store, column, descending); }\n\
             export function page(store: i64, limit: i64, offset: i64) -> list<map<string, string>> { return db_page(store, limit, offset); }\n\
             export function query(store: i64, filter_column: string, filter_value: string, order_column: string, descending: bool, limit: i64, offset: i64) -> list<map<string, string>> { return db_query(store, filter_column, filter_value, order_column, descending, limit, offset); }\n\
             export function begin(handle: i64) -> null { let error: string = db_begin(handle); if (len(error) != 0) { panic(error); } return null; }\n\
             export function commit(handle: i64) -> null { let error: string = db_commit(handle); if (len(error) != 0) { panic(error); } return null; }\n\
             export function rollback(handle: i64) -> null { let error: string = db_rollback(handle); if (len(error) != 0) { panic(error); } return null; }\n\
             export function close(handle: i64) -> null { return db_close(handle); }",
        ),
        "json" => Some(
            "export struct Value { raw: string }\n\
             export struct JsonError { code: string, message: string, help: string }\n\
             export function encode<T>(value: T) -> string { return json_encode(value); }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function parse(value: string) -> Outcome<Value, JsonError> { let error: string = json_validate(value); if (len(error) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: error, help: \"check the JSON syntax and the requested value\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: value }); }\n\
             export function parse_or_panic(value: string) -> Value { let error: string = json_validate(value); if (len(error) != 0) { panic(error); } return Value { raw: value }; }\n\
             export function get(value: Value, key: string) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_get(value.raw, key); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the value is an object and contains this key\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function get_or_panic(value: Value, key: string) -> Value { let result: tuple<string, string> = json_get(value.raw, key); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function at(value: Value, index: i64) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_at(value.raw, index); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the value is an array and the index is in range\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function at_or_panic(value: Value, index: i64) -> Value { let result: tuple<string, string> = json_at(value.raw, index); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function create_object() -> Value { return Value { raw: json_object_new() }; }\n\
             export function create_array() -> Value { return Value { raw: json_array_new() }; }\n\
             export function string_value(value: string) -> Value { return Value { raw: json_escape(value) }; }\n\
             export function integer(value: i64) -> Value { return Value { raw: \"{value}\" }; }\n\
             export function float_value(value: float) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_float_text(value); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"provide a finite floating-point value\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function float_value_or_panic(value: float) -> Value { let result: tuple<string, string> = json_float_text(value); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function boolean_value(value: bool) -> Value { if (value) { return Value { raw: \"true\" }; } else { return Value { raw: \"false\" }; } }\n\
             export function null_value() -> Value { return Value { raw: \"null\" }; }\n\
             export function set(value: Value, key: string, child: Value) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_object_set(value.raw, key, child.raw); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"set requires a JSON object; use an array operation for arrays\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function set_or_panic(value: Value, key: string, child: Value) -> Value { let result: tuple<string, string> = json_object_set(value.raw, key, child.raw); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function remove(value: Value, key: string) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_object_remove(value.raw, key); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"remove requires an object containing the requested key\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function remove_or_panic(value: Value, key: string) -> Value { let result: tuple<string, string> = json_object_remove(value.raw, key); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function append(value: Value, child: Value) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_array_append(value.raw, child.raw); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"append requires a JSON array\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function append_or_panic(value: Value, child: Value) -> Value { let result: tuple<string, string> = json_array_append(value.raw, child.raw); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function set_at(value: Value, index: i64, child: Value) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_array_set(value.raw, index, child.raw); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"set_at requires an array and an in-range index\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function set_at_or_panic(value: Value, index: i64, child: Value) -> Value { let result: tuple<string, string> = json_array_set(value.raw, index, child.raw); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function remove_at(value: Value, index: i64) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_array_remove(value.raw, index); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"remove_at requires an array and an in-range index\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function remove_at_or_panic(value: Value, index: i64) -> Value { let result: tuple<string, string> = json_array_remove(value.raw, index); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function length(value: Value) -> Outcome<i64, JsonError> { let result: tuple<i64, string> = json_size(value.raw); if (len(result[1]) != 0) { return Outcome<i64, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"length is available for JSON arrays and objects\" }); } return Outcome<i64, JsonError>::Pass(result[0]); }\n\
             export function length_or_panic(value: Value) -> i64 { let result: tuple<i64, string> = json_size(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function keys(value: Value) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_keys(value.raw); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"keys requires a JSON object\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function keys_or_panic(value: Value) -> Value { let result: tuple<string, string> = json_keys(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
             export function kind(value: Value) -> Outcome<string, JsonError> { let result: tuple<string, string> = json_kind(value.raw); if (len(result[1]) != 0) { return Outcome<string, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"ensure the Value contains valid JSON text\" }); } return Outcome<string, JsonError>::Pass(result[0]); }\n\
             export function kind_or_panic(value: Value) -> string { let result: tuple<string, string> = json_kind(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function is_null(value: Value) -> Outcome<bool, JsonError> { let result: tuple<string, string> = json_kind(value.raw); if (len(result[1]) != 0) { return Outcome<bool, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"ensure the Value contains valid JSON text\" }); } return Outcome<bool, JsonError>::Pass(result[0] == \"null\"); }\n\
             export function is_null_or_panic(value: Value) -> bool { let result: tuple<string, string> = json_kind(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0] == \"null\"; }\n\
             export function as_string(value: Value) -> Outcome<string, JsonError> { let result: tuple<string, string> = json_string(value.raw); if (len(result[1]) != 0) { return Outcome<string, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON value is a string\" }); } return Outcome<string, JsonError>::Pass(result[0]); }\n\
             export function as_string_or_panic(value: Value) -> string { let result: tuple<string, string> = json_string(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function as_i64(value: Value) -> Outcome<i64, JsonError> { let result: tuple<i64, string> = json_i64(value.raw); if (len(result[1]) != 0) { return Outcome<i64, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON value is an integer in the i64 range\" }); } return Outcome<i64, JsonError>::Pass(result[0]); }\n\
             export function as_i64_or_panic(value: Value) -> i64 { let result: tuple<i64, string> = json_i64(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function as_float(value: Value) -> Outcome<float, JsonError> { let result: tuple<float, string> = json_float(value.raw); if (len(result[1]) != 0) { return Outcome<float, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON value is a number\" }); } return Outcome<float, JsonError>::Pass(result[0]); }\n\
             export function as_float_or_panic(value: Value) -> float { let result: tuple<float, string> = json_float(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function as_boolean(value: Value) -> Outcome<bool, JsonError> { let result: tuple<bool, string> = json_bool(value.raw); if (len(result[1]) != 0) { return Outcome<bool, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON value is true or false\" }); } return Outcome<bool, JsonError>::Pass(result[0]); }\n\
             export function as_boolean_or_panic(value: Value) -> bool { let result: tuple<bool, string> = json_bool(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function stringify(value: Value) -> Outcome<string, JsonError> { let result: tuple<string, string> = json_format(value.raw); if (len(result[1]) != 0) { return Outcome<string, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"ensure the Value contains valid JSON text before formatting\" }); } return Outcome<string, JsonError>::Pass(result[0]); }\n\
             export function stringify_or_panic(value: Value) -> string { let result: tuple<string, string> = json_format(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function validate(value: string) -> Outcome<null, JsonError> { let error: string = json_validate(value); if (len(error) != 0) { return Outcome<null, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: error, help: \"check the JSON syntax and ensure there is only one complete value\" }); } return Outcome<null, JsonError>::Pass(null); }\n\
             export function validate_or_panic(value: string) -> null { let error: string = json_validate(value); if (len(error) != 0) { panic(error); } return null; }\n\
             export function escape(value: string) -> string { return json_escape(value); }\n\
             export function format(value: string) -> Outcome<string, JsonError> { let result: tuple<string, string> = json_format(value); if (len(result[1]) != 0) { return Outcome<string, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the input is one complete valid JSON value\" }); } return Outcome<string, JsonError>::Pass(result[0]); }\n\
             export function format_or_panic(value: string) -> string { let result: tuple<string, string> = json_format(value); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function object(value: string) -> Outcome<map<string, string>, JsonError> { let result: tuple<map<string, string>, string> = json_object(value); if (len(result[1]) != 0) { return Outcome<map<string, string>, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the input is a JSON object\" }); } return Outcome<map<string, string>, JsonError>::Pass(result[0]); }\n\
             export function object_or_panic(value: string) -> map<string, string> { let result: tuple<map<string, string>, string> = json_object(value); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function string(value: string) -> Outcome<string, JsonError> { let result: tuple<string, string> = json_string(value); if (len(result[1]) != 0) { return Outcome<string, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON input is a string value\" }); } return Outcome<string, JsonError>::Pass(result[0]); }\n\
             export function string_or_panic(value: string) -> string { let result: tuple<string, string> = json_string(value); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function i64(value: string) -> Outcome<i64, JsonError> { let result: tuple<i64, string> = json_i64(value); if (len(result[1]) != 0) { return Outcome<i64, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON input is an integer in the i64 range\" }); } return Outcome<i64, JsonError>::Pass(result[0]); }\n\
             export function i64_or_panic(value: string) -> i64 { let result: tuple<i64, string> = json_i64(value); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function boolean(value: string) -> Outcome<bool, JsonError> { let result: tuple<bool, string> = json_bool(value); if (len(result[1]) != 0) { return Outcome<bool, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"use the JSON literal true or false\" }); } return Outcome<bool, JsonError>::Pass(result[0]); }\n\
             export function boolean_or_panic(value: string) -> bool { let result: tuple<bool, string> = json_bool(value); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }",
        ),
        "time" => Some(
            "export function unix_seconds() -> i64 { return time_unix_seconds(); }\n\
             export function unix_millis() -> i64 { return time_unix_millis(); }\n\
             export function monotonic_millis() -> i64 { return time_monotonic_millis(); }\n\
             export function sleep_millis(milliseconds: i64) -> null { return time_sleep_millis(milliseconds); }",
        ),
        "random" => Some(
            "export function integer(minimum: i64, maximum: i64) -> i64 { return random_integer(minimum, maximum); }\n\
             export function byte_array(length: i64) -> bytes { return random_bytes(length); }",
        ),
        "outcome" => Some("export enum Outcome<T, E> { Pass(T), Fail(E) }"),
        "text" => Some(
            "export struct TextError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function join(parts: list<string>, separator: string) -> string { return host_text_join(parts, separator); }\n\
             export function split(text: string, separator: string) -> list<string> { return host_text_split(text, separator); }\n\
             export function index_of(text: string, part: string) -> Option<i32> { let index = host_text_index_of(text, part, 0); if (index < 0) return None; return Some(index); }\n\
             export function index_of_from(text: string, part: string, start: i32) -> Option<i32> { let index = host_text_index_of(text, part, start); if (index < 0) return None; return Some(index); }\n\
             export function slice(text: string, start: i32, end: i32) -> string { return host_text_slice(text, start, end); }\n\
             export function trim(text: string) -> string { return host_text_trim(text); }\n\
             export function starts_with(text: string, part: string) -> bool { return host_text_starts_with(text, part); }\n\
             export function ends_with(text: string, part: string) -> bool { return host_text_ends_with(text, part); }\n\
             export function lower(text: string) -> string { return host_text_lower(text); }\n\
             export function upper(text: string) -> string { return host_text_upper(text); }\n\
             export function replace(text: string, part: string, replacement: string) -> string { return host_text_replace(text, part, replacement); }\n\
             export function parse_i64(text: string) -> Option<i64> { let result = host_text_parse_i64(text); if (result[1]) return Some(result[0]); return None; }\n\
             export function parse_float(text: string) -> Option<float> { let result = host_text_parse_float(text); if (result[1]) return Some(result[0]); return None; }\n\
             export function from_bytes(data: bytes) -> Outcome<string, TextError> { let result = host_text_from_bytes(data); if (result[1]) return Outcome<string, TextError>::Pass(result[0]); return Outcome<string, TextError>::Fail(TextError { code: \"XEN-TEXT\", message: \"the bytes are not UTF-8 text\", help: \"check that the data is text, and that no character was cut off\" }); }",
        ),
        "bytes" => Some(
            "export function from_list(values: list<i32>) -> bytes { return host_bytes_from_list(values); }\n\
             export function slice(data: bytes, start: i32, end: i32) -> bytes { return host_bytes_slice(data, start, end); }\n\
             export function index_of(data: bytes, part: bytes) -> Option<i32> { let index = host_bytes_index_of(data, part, 0); if (index < 0) return None; return Some(index); }\n\
             export function index_of_from(data: bytes, part: bytes, start: i32) -> Option<i32> { let index = host_bytes_index_of(data, part, start); if (index < 0) return None; return Some(index); }",
        ),
        "task" => Some(
            "export function spawn(work: fn() -> null) -> i64 { return host_task_spawn(work); }\n\
             export function wait(task: i64) -> null { return host_task_wait(task); }\n\
             export function wait_all() -> null { return host_task_wait_all(); }\n\
             export function pause() -> null { return host_task_pause(); }\n\
             export function workers(count: i32) -> i32 { return host_task_workers(count); }\n\
             export function processors() -> i32 { return host_task_processors(); }",
        ),
        "tls" => Some(
            "export struct TlsError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function server(certificate: string, key: string) -> Outcome<i64, TlsError> { let result = host_tls_server(certificate, key); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"give the paths of a PEM certificate chain and its private key\" }); }\n\
             export function secure(server: i64, connection: i64) -> Outcome<null, TlsError> { let problem = host_tls_secure(server, connection); if (len(problem) == 0) return Outcome<null, TlsError>::Pass(null); return Outcome<null, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"close the connection: the client may not use TLS, or not trust the certificate\" }); }\n\
             export function connect(address: string, host: string) -> Outcome<i64, TlsError> { let result = host_tls_connect(address, host, \"\"); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"check the host name, and that the server has a certificate for it\" }); }\n\
             export function connect_trusting(address: string, host: string, certificates: string) -> Outcome<i64, TlsError> { let result = host_tls_connect(address, host, certificates); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"check the host name, and that the file has the certificate that signed the server's\" }); }",
        ),
        "net" => Some(
            "export function bind(address: string, backlog: i64) -> i64 { return tcp_bind(address, backlog); }\n\
             export function accept(listener: i64) -> i64 { return tcp_accept(listener); }\n\
             export function read(connection: i64, maximum: i64) -> bytes { let result: tuple<bytes, string> = tcp_read(connection, maximum); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
             export function write(connection: i64, data: bytes) -> null { let error: string = tcp_write(connection, data); if (len(error) != 0) { panic(error); } return null; }\n\
             export function close(connection: i64) -> null { return tcp_close(connection); }\n\
             export function connect(address: string) -> i64 { return tcp_connect(address); }\n\
             export function timeout(connection: i64, read_ms: i64, write_ms: i64) -> null { let error: string = tcp_timeout(connection, read_ms, write_ms); if (len(error) != 0) { panic(error); } return null; }\n\
             export function local_address(listener: i64) -> string { return tcp_local(listener); }\n\
             export function peer_address(connection: i64) -> string { return tcp_peer(connection); }\n\
             export function poller() -> i64 { return tcp_poller(); }\n\
             export function watch(waiter: i64, socket: i64) -> null { return tcp_watch(waiter, socket); }\n\
             export function unwatch(waiter: i64, socket: i64) -> null { return tcp_unwatch(waiter, socket); }\n\
             export function ready(waiter: i64, maximum: i64, timeout_ms: i64) -> list<i64> { return tcp_ready(waiter, maximum, timeout_ms); }",
        ),
        _ => None,
    }
}
impl Project {
    pub fn discover(start: &Path) -> Result<Self, NativeError> {
        let mut cursor = if start.is_file() {
            start.parent().unwrap_or(start)
        } else {
            start
        };
        loop {
            if cursor.join("xenith.toml").is_file() {
                let project = Self::at(cursor);
                check_edition(&project.manifest_path)?;
                return Ok(project);
            }
            cursor = cursor.parent().ok_or(NativeError::ProjectNotFound)?;
        }
    }
    fn at(root: &Path) -> Self {
        Self {
            root: root.into(),
            manifest_path: root.join("xenith.toml"),
            main_path: root.join("src/main.xen"),
            target_dir: root.join("target"),
        }
    }
}
/// This compiler's version, as `xenith --version` prints it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The newest language edition this compiler understands. A change that could
/// stop an existing program from compiling ships behind a new edition, so a
/// project keeps compiling with every later compiler of its edition.
pub const EDITION: &str = "2028";

/// The first edition in which `;` and the parentheses around conditions are required.
const PUNCTUATION_EDITION: u32 = 2028;

/// Parse a file by the rules of the edition its package is written for. A file without
/// a package, or in one that names no edition, follows the newest rules.
pub fn parse_module(path: &Path, source: &str) -> Result<syntax::Program, Vec<syntax::Diagnostic>> {
    let (program, mut errors) = syntax::parse_recovering(path, source);
    if !errors.is_empty() && edition_of(path).is_some_and(|year| year < PUNCTUATION_EDITION) {
        errors.retain(|error| {
            ![syntax::MISSING_SEMICOLON, syntax::MISSING_PARENTHESES]
                .contains(&error.message.as_str())
        });
    }
    match program {
        Some(program) if errors.is_empty() => Ok(program),
        _ => Err(errors),
    }
}

fn edition_of(path: &Path) -> Option<u32> {
    let manifest = path
        .ancestors()
        .skip(1)
        .map(|folder| folder.join("xenith.toml"))
        .find(|manifest| manifest.is_file())?;
    let table: toml::Table = fs::read_to_string(manifest).ok()?.parse().ok()?;
    table.get("package")?.get("edition")?.as_str()?.parse().ok()
}

/// Refuse a project written for an edition newer than this compiler, so an
/// old compiler says so instead of failing on syntax it has never seen.
fn check_edition(manifest: &Path) -> Result<(), NativeError> {
    let text = fs::read_to_string(manifest).map_err(NativeError::io)?;
    let table: toml::Table = text
        .parse()
        .map_err(|error| NativeError::usage(format!("{} is not valid TOML: {error}", manifest.display())))?;
    let Some(edition) = table.get("package").and_then(|package| package.get("edition")) else {
        return Ok(());
    };
    let newest: u32 = EDITION.parse().expect("EDITION is a year");
    match edition.as_str().and_then(|edition| edition.parse::<u32>().ok()) {
        Some(year) if year <= newest => Ok(()),
        Some(year) => Err(NativeError::usage(format!(
            "{} is for Xenith edition {year}, but xenith {VERSION} supports editions up to {EDITION}\nhelp: update xenith to build this project",
            manifest.display()
        ))),
        None => Err(NativeError::usage(format!(
            "edition in {} must be a year in quotes, like `edition = \"{EDITION}\"`",
            manifest.display()
        ))),
    }
}

pub fn create_project(path: &Path, name: &str) -> Result<Project, NativeError> {
    if !valid_name(name) {
        return Err(NativeError::InvalidPackageName(name.into()));
    }
    let root = path.join(name);
    if root.exists() {
        return Err(NativeError::AlreadyExists(root.display().to_string()));
    }
    fs::create_dir_all(root.join("src")).map_err(NativeError::io)?;
    fs::write(
        root.join("xenith.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"{EDITION}\"\n"),
    )
    .map_err(NativeError::io)?;
    fs::write(
        root.join("src/main.xen"),
        "fn main() -> i32 {\n    return 0;\n}\n",
    )
    .map_err(NativeError::io)?;
    Ok(Project::at(&root))
}
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod dependency_path_tests {
    use super::dependency_directory;
    use std::path::Path;

    #[test]
    fn dependency_paths_expand_home_and_resolve_relative_to_the_manifest() {
        let manifest = Path::new("/work/config");
        let home = Some(Path::new("/Users/jhay"));
        assert_eq!(
            dependency_directory("~/Library/Application Support/OsXLand/xenith/osxland", manifest, home),
            Path::new("/Users/jhay/Library/Application Support/OsXLand/xenith/osxland")
        );
        assert_eq!(dependency_directory("../lib", manifest, home), Path::new("/work/config/../lib"));
        assert_eq!(dependency_directory("/opt/osxland", manifest, home), Path::new("/opt/osxland"));
        assert_eq!(dependency_directory("~user/lib", manifest, home), Path::new("/work/config/~user/lib"));
    }
}
