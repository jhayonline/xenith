use super::{
    NativeError,
    syntax::{self, Diagnostic, Program},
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
    if !main_path.is_file() {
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
    )?;
    Ok((program, paths))
}

fn load_module(
    path: &Path,
    root: bool,
    visiting: &mut HashSet<PathBuf>,
    loaded: &mut HashSet<PathBuf>,
    cache: &mut HashMap<PathBuf, Program>,
    stack: &mut Vec<PathBuf>,
    paths: &mut Vec<PathBuf>,
) -> Result<Program, NativeError> {
    let is_standard = path.to_string_lossy().starts_with("std::");
    let path = if is_standard {
        path.to_path_buf()
    } else {
        path.canonicalize().map_err(NativeError::io)?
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
    } else {
        fs::read_to_string(&path).map_err(NativeError::io)?
    };
    let parsed = syntax::parse(&path, &source)
        .map_err(|e| NativeError::diagnostics(path.clone(), source.clone(), e))?;
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut functions = Vec::new();
    let mut imported_names = HashSet::new();
    let mut imported_namespaces = HashSet::new();
    for import in &parsed.imports {
        let imported_path = if import.path.starts_with("std::") {
            PathBuf::from(&import.path)
        } else {
            path.parent()
                .unwrap()
                .join(&import.path)
                .with_extension("xen")
        };
        if !import.path.starts_with("std::") && !imported_path.is_file() {
            return Err(NativeError::diagnostics(
                path.clone(),
                source.clone(),
                vec![Diagnostic {
                    message: format!("cannot find imported module `{}`", import.path),
                    span: None,
                }],
            ));
        }
        let dependency = load_module(&imported_path, false, visiting, loaded, cache, stack, paths)?;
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
            for function in dependency.functions.iter().filter(|item| item.exported) {
                let mut function = function.clone();
                function.name = format!("{namespace}__{}", function.name);
                functions.push(function);
            }
            for structure in dependency.structs.iter().filter(|item| item.exported) {
                let mut structure = structure.clone();
                structure.name = format!("{namespace}__{}", structure.name);
                structs.push(structure);
            }
            for enumeration in dependency.enums.iter().filter(|item| item.exported) {
                let mut enumeration = enumeration.clone();
                enumeration.name = format!("{namespace}__{}", enumeration.name);
                enums.push(enumeration);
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
            match (function, structure, enumeration) {
                (Some(mut f), None, None) => {
                    f.name = name.local.clone();
                    functions.push(f)
                }
                (None, Some(mut s), None) => {
                    s.name = name.local.clone();
                    structs.push(s)
                }
                (None, None, Some(mut e)) => {
                    e.name = name.local.clone();
                    enums.push(e)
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
        }
    }
    if root {
        structs.extend(parsed.structs);
        enums.extend(parsed.enums);
        functions.extend(parsed.functions);
    } else {
        structs.extend(parsed.structs.into_iter().filter(|item| item.exported));
        enums.extend(parsed.enums.into_iter().filter(|item| item.exported));
        functions.extend(parsed.functions.into_iter().filter(|item| item.exported));
    }
    visiting.remove(&path);
    stack.pop();
    if loaded.insert(path.clone()) && !is_standard {
        paths.push(path.clone());
    }
    let program = Program {
        file: "project".into(),
        source: String::new(),
        imports: vec![],
        structs,
        enums,
        functions,
    };
    cache.insert(path, program.clone());
    Ok(program)
}

fn standard_native_source(name: &str) -> Option<&'static str> {
    match name {
        "env" => Some(
            "export function get(name: string) -> tuple<string, bool> { return env_get(name) }\n\
             export function set(name: string, value: string) -> null { return env_set(name, value) }\n\
             export function unset(name: string) -> null { return env_unset(name) }\n\
             export function all() -> map<string, string> { return env_vars() }\n\
             export function args() -> list<string> { return env_args() }\n\
             export function cwd() -> tuple<string, string> { return env_cwd() }\n\
             export function exit(code: i32) -> null { return env_exit(code) }",
        ),
        "config" => Some(
            "export function load_config(path: string) -> i64 { return config_load(path) }\n\
             export function config_string(config: i64, key: string, fallback: string) -> string { return config_get_string(config, key, fallback) }\n\
             export function config_i32(config: i64, key: string, fallback: i32) -> i32 { return config_get_i32(config, key, fallback) }\n\
             export function config_i64(config: i64, key: string, fallback: i64) -> i64 { return config_get_i64(config, key, fallback) }\n\
             export function config_bool(config: i64, key: string, fallback: bool) -> bool { return config_get_bool(config, key, fallback) }\n\
             export function required_config(config: i64, key: string) -> string { return config_required(config, key) }\n\
             export function close_config(config: i64) -> null { return config_close(config) }",
        ),
        "fs" => Some(
            "export function read(path: string) -> tuple<string, string> { return fs_read(path) }\n\
             export function write(path: string, contents: string) -> string { return fs_write(path, contents) }\n\
             export function append(path: string, contents: string) -> string { return fs_append(path, contents) }\n\
             export function read_bytes(path: string) -> tuple<bytes, string> { return fs_read_bytes(path) }\n\
             export function write_bytes(path: string, contents: bytes) -> string { return fs_write_bytes(path, contents) }\n\
             export function append_bytes(path: string, contents: bytes) -> string { return fs_append_bytes(path, contents) }\n\
             export function remove(path: string) -> string { return fs_remove(path) }\n\
             export function exists(path: string) -> bool { return fs_exists(path) }\n\
             export function is_file(path: string) -> bool { return fs_is_file(path) }\n\
             export function is_dir(path: string) -> bool { return fs_is_dir(path) }\n\
             export function size(path: string) -> tuple<i64, string> { return fs_size(path) }\n\
             export function list_dir(path: string) -> tuple<list<string>, string> { return fs_list(path) }\n\
             export function create_dir(path: string) -> string { return fs_create_dir(path) }\n\
             export function remove_dir(path: string) -> string { return fs_remove_dir(path) }",
        ),
        "db" => Some(
            "export function open(path: string) -> i64 { return db_open(path) }\n\
             export function pool_new(path: string, minimum: i64, maximum: i64) -> i64 { return db_pool_new(path, minimum, maximum) }\n\
             export function pool_acquire(pool: i64) -> i64 { return db_pool_acquire(pool) }\n\
             export function pool_release(pool: i64, handle: i64) -> null { return db_pool_release(pool, handle) }\n\
             export function pool_close(pool: i64) -> null { return db_pool_close(pool) }\n\
             export function schema(table: string) -> i64 { return db_schema(table) }\n\
             export function field(schema: i64, name: string, kind: string) -> string { return db_field(schema, name, kind) }\n\
             export function nullable(schema: i64, name: string) -> string { return db_nullable(schema, name) }\n\
             export function default_value(schema: i64, name: string, value: string) -> string { return db_default(schema, name, value) }\n\
             export function unique(schema: i64, name: string) -> string { return db_unique(schema, name) }\n\
             export function index(schema: i64, name: string) -> string { return db_index(schema, name) }\n\
             export function migrate(handle: i64, name: string, schema: i64) -> string { return db_migrate(handle, name, schema) }\n\
             export function schema_close(schema: i64) -> null { return db_schema_close(schema) }\n\
             export function execute(handle: i64, sql: string) -> string { return db_exec(handle, sql) }\n\
             export function error_detail(error: string) -> tuple<string, string> { return db_error_detail(error) }\n\
             export function store(handle: i64, table: string) -> i64 { return db_store(handle, table) }\n\
             export function find(store: i64, id: i64) -> tuple<string, string> { return db_find(store, id) }\n\
             export function find_map(store: i64, id: i64) -> map<string, string> { return db_find_map(store, id) }\n\
             export function find_model(store: i64, id: i64, model: map<string, string>) -> map<string, string> { return db_find_model(store, id, model) }\n\
             export function related(store: i64, foreign_key: string, id: i64) -> list<map<string, string>> { return db_related(store, foreign_key, id) }\n\
             export function as_i64(row: map<string, string>, key: string) -> i64 { return db_map_i64(row, key) }\n\
             export function as_i32(row: map<string, string>, key: string) -> i32 { return db_map_i32(row, key) }\n\
             export function as_bool(row: map<string, string>, key: string) -> bool { return db_map_bool(row, key) }\n\
             export function as_string(row: map<string, string>, key: string) -> string { return db_map_string(row, key) }\n\
             export function set_i32(row: map<string, string>, key: string, value: i32) -> null { return db_set_i32(row, key, value) }\n\
             export function set_i64(row: map<string, string>, key: string, value: i64) -> null { return db_set_i64(row, key, value) }\n\
             export function set_bool(row: map<string, string>, key: string, value: bool) -> null { return db_set_bool(row, key, value) }\n\
             export function set_string(row: map<string, string>, key: string, value: string) -> null { return db_set_string(row, key, value) }\n\
             export function validate(schema: map<string, string>, row: map<string, string>) -> string { return db_validate(schema, row) }\n\
             export function insert_validated(store: i64, schema: map<string, string>, row: map<string, string>) -> i64 { return db_insert_validated(store, schema, row) }\n\
             export function insert_model(store: i64, model: map<string, string>, row: map<string, string>) -> i64 { return db_insert_model(store, model, row) }\n\
             export function update_validated(store: i64, id: i64, schema: map<string, string>, row: map<string, string>) -> string { return db_update_validated(store, id, schema, row) }\n\
             export function update_model(store: i64, id: i64, model: map<string, string>, row: map<string, string>) -> string { return db_update_model(store, id, model, row) }\n\
             export function insert(store: i64, row: map<string, string>) -> i64 { return db_insert(store, row) }\n\
             export function delete(store: i64, id: i64) -> string { return db_delete(store, id) }\n\
             export function update(store: i64, id: i64, row: map<string, string>) -> string { return db_update(store, id, row) }\n\
             export function all(store: i64) -> list<map<string, string>> { return db_all(store) }\n\
             export function filter(store: i64, column: string, value: string) -> list<map<string, string>> { return db_filter(store, column, value) }\n\
             export function order(store: i64, column: string, descending: bool) -> list<map<string, string>> { return db_order(store, column, descending) }\n\
             export function page(store: i64, limit: i64, offset: i64) -> list<map<string, string>> { return db_page(store, limit, offset) }\n\
             export function query(store: i64, filter_column: string, filter_value: string, order_column: string, descending: bool, limit: i64, offset: i64) -> list<map<string, string>> { return db_query(store, filter_column, filter_value, order_column, descending, limit, offset) }\n\
             export function begin(handle: i64) -> string { return db_begin(handle) }\n\
             export function commit(handle: i64) -> string { return db_commit(handle) }\n\
             export function rollback(handle: i64) -> string { return db_rollback(handle) }\n\
             export function close(handle: i64) -> null { return db_close(handle) }",
        ),
        "json" => Some(
            "export function validate(value: string) -> string { return json_validate(value) }\n\
             export function escape(value: string) -> string { return json_escape(value) }\n\
             export function object(value: string) -> tuple<map<string, string>, string> { return json_object(value) }\n\
             export function string(value: string) -> tuple<string, string> { return json_string(value) }\n\
             export function i64(value: string) -> tuple<i64, string> { return json_i64(value) }\n\
             export function bool(value: string) -> tuple<bool, string> { return json_bool(value) }",
        ),
        "time" => Some(
            "export function unix_seconds() -> i64 { return time_unix_seconds() }\n\
             export function unix_millis() -> i64 { return time_unix_millis() }\n\
             export function monotonic_millis() -> i64 { return time_monotonic_millis() }\n\
             export function sleep_millis(milliseconds: i64) -> null { return time_sleep_millis(milliseconds) }",
        ),
        "random" => Some(
            "export function integer(minimum: i64, maximum: i64) -> i64 { return random_integer(minimum, maximum) }\n\
             export function byte_array(length: i64) -> bytes { return random_bytes(length) }",
        ),
        "net" => Some(
            "export function bind(address: string, backlog: i64) -> i64 { return tcp_bind(address, backlog) }\n\
             export function accept(listener: i64) -> i64 { return tcp_accept(listener) }\n\
             export function read(connection: i64, maximum: i64) -> tuple<bytes, string> { return tcp_read(connection, maximum) }\n\
             export function write(connection: i64, data: bytes) -> string { return tcp_write(connection, data) }\n\
             export function close(connection: i64) -> null { return tcp_close(connection) }\n\
             export function connect(address: string) -> i64 { return tcp_connect(address) }\n\
             export function timeout(connection: i64, read_ms: i64, write_ms: i64) -> string { return tcp_timeout(connection, read_ms, write_ms) }\n\
             export function local_address(listener: i64) -> string { return tcp_local(listener) }\n\
             export function peer_address(connection: i64) -> string { return tcp_peer(connection) }",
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
                return Ok(Self::at(cursor));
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
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2027\"\n"),
    )
    .map_err(NativeError::io)?;
    fs::write(
        root.join("src/main.xen"),
        "fn main() -> i32 {\n    return 0\n}\n",
    )
    .map_err(NativeError::io)?;
    Ok(Project::at(&root))
}
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}
