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
             export function cwd() -> string { let result: tuple<string, string> = env_cwd(); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function exit(code: i32) -> null { return env_exit(code) }",
        ),
        "cli" => Some(
            "export function parse(arguments: list<string>) -> tuple<list<string>, map<string, string>, list<string>> { return cli_parse(arguments) }\n\
             export function has_flag(flags: list<string>, name: string) -> bool { return contains(flags, name) }\n\
             export function option(options: map<string, string>, name: string, fallback: string) -> string { if (contains(options, name)) { return options[name] } return fallback }",
        ),
        "io" => Some(
            "export function read_stdin() -> string { let result: tuple<string, string> = io_read_stdin(); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function write_stdout(value: string) -> null { let error: string = io_write_stdout(value); if (len(error) != 0) { panic(error) } return null }\n\
             export function write_stderr(value: string) -> null { let error: string = io_write_stderr(value); if (len(error) != 0) { panic(error) } return null }\n\
             export function write_stdout_line(value: string) -> null { let error: string = io_write_stdout(\"{value}\\n\"); if (len(error) != 0) { panic(error) } return null }\n\
             export function write_stderr_line(value: string) -> null { let error: string = io_write_stderr(\"{value}\\n\"); if (len(error) != 0) { panic(error) } return null }",
        ),
        "process" => Some(
            "export function run(program: string, arguments: list<string>) -> tuple<i32, string, string> { let result: tuple<i32, string, string, string> = process_run(program, arguments); if (len(result[3]) != 0) { panic(result[3]) } return (result[0], result[1], result[2]) }",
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
            "export function read(path: string) -> string { let result: tuple<string, string> = fs_read(path); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function write(path: string, contents: string) -> null { let error: string = fs_write(path, contents); if (len(error) != 0) { panic(error) } return null }\n\
             export function append(path: string, contents: string) -> null { let error: string = fs_append(path, contents); if (len(error) != 0) { panic(error) } return null }\n\
             export function read_bytes(path: string) -> bytes { let result: tuple<bytes, string> = fs_read_bytes(path); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function write_bytes(path: string, contents: bytes) -> null { let error: string = fs_write_bytes(path, contents); if (len(error) != 0) { panic(error) } return null }\n\
             export function append_bytes(path: string, contents: bytes) -> null { let error: string = fs_append_bytes(path, contents); if (len(error) != 0) { panic(error) } return null }\n\
             export function remove(path: string) -> null { let error: string = fs_remove(path); if (len(error) != 0) { panic(error) } return null }\n\
             export function exists(path: string) -> bool { return fs_exists(path) }\n\
             export function is_file(path: string) -> bool { return fs_is_file(path) }\n\
             export function is_dir(path: string) -> bool { return fs_is_dir(path) }\n\
             export function size(path: string) -> i64 { let result: tuple<i64, string> = fs_size(path); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function list_dir(path: string) -> list<string> { let result: tuple<list<string>, string> = fs_list(path); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function create_dir(path: string) -> null { let error: string = fs_create_dir(path); if (len(error) != 0) { panic(error) } return null }\n\
             export function remove_dir(path: string) -> null { let error: string = fs_remove_dir(path); if (len(error) != 0) { panic(error) } return null }",
        ),
        "db" => Some(
            "export function open(path: string) -> i64 { return db_open(path) }\n\
             export function execute(handle: i64, sql: string) -> null { let error: string = db_exec(handle, sql); if (len(error) != 0) { panic(error) } return null }\n\
             export function prepare(handle: i64, sql: string) -> i64 { return db_prepare(handle, sql) }\n\
             export function bind_i64(statement: i64, index: i32, value: i64) -> null { return db_bind_i64(statement, index, value) }\n\
             export function bind_float(statement: i64, index: i32, value: float) -> null { return db_bind_float(statement, index, value) }\n\
             export function bind_string(statement: i64, index: i32, value: string) -> null { return db_bind_string(statement, index, value) }\n\
             export function bind_bool(statement: i64, index: i32, value: bool) -> null { return db_bind_bool(statement, index, value) }\n\
             export function bind_null(statement: i64, index: i32) -> null { return db_bind_null(statement, index) }\n\
             export function step(statement: i64) -> bool { return db_step(statement) }\n\
             export function column_i64(statement: i64, column: i32) -> i64 { return db_column_i64(statement, column) }\n\
             export function column_float(statement: i64, column: i32) -> float { return db_column_float(statement, column) }\n\
             export function column_string(statement: i64, column: i32) -> string { return db_column_string(statement, column) }\n\
             export function column_is_null(statement: i64, column: i32) -> bool { return db_column_is_null(statement, column) }\n\
             export function column_count(statement: i64) -> i32 { return db_column_count(statement) }\n\
             export function reset(statement: i64) -> null { return db_reset(statement) }\n\
             export function finalize(statement: i64) -> null { return db_finalize(statement) }\n\
             export function error_detail(error: string) -> tuple<string, string> { return db_error_detail(error) }\n\
             export function store(handle: i64, table: string) -> i64 { return db_store(handle, table) }\n\
             export function find(store: i64, id: i64) -> string { let result: tuple<string, string> = db_find(store, id); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function find_map(store: i64, id: i64) -> map<string, string> { return db_find_map(store, id) }\n\
             export function as_i64(row: map<string, string>, key: string) -> i64 { return db_map_i64(row, key) }\n\
             export function as_i32(row: map<string, string>, key: string) -> i32 { return db_map_i32(row, key) }\n\
             export function as_bool(row: map<string, string>, key: string) -> bool { return db_map_bool(row, key) }\n\
             export function as_string(row: map<string, string>, key: string) -> string { return db_map_string(row, key) }\n\
             export function set_i32(row: map<string, string>, key: string, value: i32) -> null { return db_set_i32(row, key, value) }\n\
             export function set_i64(row: map<string, string>, key: string, value: i64) -> null { return db_set_i64(row, key, value) }\n\
             export function set_bool(row: map<string, string>, key: string, value: bool) -> null { return db_set_bool(row, key, value) }\n\
             export function set_string(row: map<string, string>, key: string, value: string) -> null { return db_set_string(row, key, value) }\n\
             export function insert(store: i64, row: map<string, string>) -> i64 { return db_insert(store, row) }\n\
             export function delete(store: i64, id: i64) -> null { let error: string = db_delete(store, id); if (len(error) != 0) { panic(error) } return null }\n\
             export function update(store: i64, id: i64, row: map<string, string>) -> null { let error: string = db_update(store, id, row); if (len(error) != 0) { panic(error) } return null }\n\
             export function all(store: i64) -> list<map<string, string>> { return db_all(store) }\n\
             export function filter(store: i64, column: string, value: string) -> list<map<string, string>> { return db_filter(store, column, value) }\n\
             export function order(store: i64, column: string, descending: bool) -> list<map<string, string>> { return db_order(store, column, descending) }\n\
             export function page(store: i64, limit: i64, offset: i64) -> list<map<string, string>> { return db_page(store, limit, offset) }\n\
             export function query(store: i64, filter_column: string, filter_value: string, order_column: string, descending: bool, limit: i64, offset: i64) -> list<map<string, string>> { return db_query(store, filter_column, filter_value, order_column, descending, limit, offset) }\n\
             export function begin(handle: i64) -> null { let error: string = db_begin(handle); if (len(error) != 0) { panic(error) } return null }\n\
             export function commit(handle: i64) -> null { let error: string = db_commit(handle); if (len(error) != 0) { panic(error) } return null }\n\
             export function rollback(handle: i64) -> null { let error: string = db_rollback(handle); if (len(error) != 0) { panic(error) } return null }\n\
             export function close(handle: i64) -> null { return db_close(handle) }",
        ),
        "json" => Some(
            "export struct Value { raw: string }\n\
             export function parse(value: string) -> Value { let error: string = json_validate(value); if (len(error) != 0) { panic(error) } return Value { raw: value } }\n\
             export function get(value: Value, key: string) -> Value { let result: tuple<string, string> = json_get(value.raw, key); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function at(value: Value, index: i64) -> Value { let result: tuple<string, string> = json_at(value.raw, index); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function create_object() -> Value { return Value { raw: json_object_new() } }\n\
             export function create_array() -> Value { return Value { raw: json_array_new() } }\n\
             export function string_value(value: string) -> Value { return Value { raw: json_escape(value) } }\n\
             export function integer(value: i64) -> Value { return Value { raw: \"{value}\" } }\n\
             export function float_value(value: float) -> Value { let result: tuple<string, string> = json_float_text(value); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function boolean_value(value: bool) -> Value { if (value) { return Value { raw: \"true\" } } else { return Value { raw: \"false\" } } }\n\
             export function null_value() -> Value { return Value { raw: \"null\" } }\n\
             export function set(value: Value, key: string, child: Value) -> Value { let result: tuple<string, string> = json_object_set(value.raw, key, child.raw); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function remove(value: Value, key: string) -> Value { let result: tuple<string, string> = json_object_remove(value.raw, key); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function append(value: Value, child: Value) -> Value { let result: tuple<string, string> = json_array_append(value.raw, child.raw); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function set_at(value: Value, index: i64, child: Value) -> Value { let result: tuple<string, string> = json_array_set(value.raw, index, child.raw); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function remove_at(value: Value, index: i64) -> Value { let result: tuple<string, string> = json_array_remove(value.raw, index); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function length(value: Value) -> i64 { let result: tuple<i64, string> = json_size(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function keys(value: Value) -> Value { let result: tuple<string, string> = json_keys(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return Value { raw: result[0] } }\n\
             export function kind(value: Value) -> string { let result: tuple<string, string> = json_kind(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function is_null(value: Value) -> bool { return kind(value) == \"null\" }\n\
             export function as_string(value: Value) -> string { let result: tuple<string, string> = json_string(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function as_i64(value: Value) -> i64 { let result: tuple<i64, string> = json_i64(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function as_float(value: Value) -> float { let result: tuple<float, string> = json_float(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function as_boolean(value: Value) -> bool { let result: tuple<bool, string> = json_bool(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function stringify(value: Value) -> string { let result: tuple<string, string> = json_format(value.raw); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function validate(value: string) -> null { let error: string = json_validate(value); if (len(error) != 0) { panic(error) } return null }\n\
             export function escape(value: string) -> string { return json_escape(value) }\n\
             export function format(value: string) -> string { let result: tuple<string, string> = json_format(value); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function object(value: string) -> map<string, string> { let result: tuple<map<string, string>, string> = json_object(value); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function string(value: string) -> string { let result: tuple<string, string> = json_string(value); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function i64(value: string) -> i64 { let result: tuple<i64, string> = json_i64(value); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function boolean(value: string) -> bool { let result: tuple<bool, string> = json_bool(value); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }",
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
             export function read(connection: i64, maximum: i64) -> bytes { let result: tuple<bytes, string> = tcp_read(connection, maximum); if (len(result[1]) != 0) { panic(result[1]) } return result[0] }\n\
             export function write(connection: i64, data: bytes) -> null { let error: string = tcp_write(connection, data); if (len(error) != 0) { panic(error) } return null }\n\
             export function close(connection: i64) -> null { return tcp_close(connection) }\n\
             export function connect(address: string) -> i64 { return tcp_connect(address) }\n\
             export function timeout(connection: i64, read_ms: i64, write_ms: i64) -> null { let error: string = tcp_timeout(connection, read_ms, write_ms); if (len(error) != 0) { panic(error) } return null }\n\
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
